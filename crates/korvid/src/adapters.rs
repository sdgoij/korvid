//! Built-in npm package adapters (ADR 027, docs/native-packages.md).
//!
//! A built-in adapter replaces a package's JavaScript entry with a Korvid
//! module and declares the package version range it implements. The catalog is
//! shared by the CLI (`check`/`build`) and the runtime so both agree on the
//! adapter IDs, ranges and module specifiers.

use std::collections::BTreeSet;

/// One built-in package adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinAdapter {
    /// The ID used in `adapter = "builtin:<id>"`.
    pub id: &'static str,
    /// The npm package this adapter implements.
    pub package: &'static str,
    /// The npm version range this adapter supports.
    pub version_range: &'static str,
    /// The built-in module specifier that replaces the package entry.
    pub module_specifier: &'static str,
    /// Package-relative asset globs the adapter needs beyond `include`.
    pub asset_patterns: &'static [&'static str],
}

/// The adapters compiled into the stock runner.
pub const BUILTIN_ADAPTERS: &[BuiltinAdapter] = &[
    BuiltinAdapter {
        id: "utf8-validate",
        package: "utf-8-validate",
        version_range: "^6.0.0",
        module_specifier: "korvid/adapter/utf-8-validate",
        asset_patterns: &[],
    },
    BuiltinAdapter {
        id: "bufferutil",
        package: "bufferutil",
        version_range: "^4.0.1",
        module_specifier: "korvid/adapter/bufferutil",
        asset_patterns: &[],
    },
];

/// The built-in adapter module sources keyed by module specifier.
pub const ADAPTER_MODULE_SOURCES: &[(&str, &str)] = &[
    (
        "korvid/adapter/utf-8-validate",
        include_str!("adapters/utf8_validate.js"),
    ),
    ("korvid/adapter/bufferutil", include_str!("adapters/bufferutil.js")),
];

/// Built-in loader shims (ADR 027) keyed by module specifier.
pub const LOADER_MODULE_SOURCES: &[(&str, &str)] = &[("korvid/napi-loader", include_str!("napi_loader.js"))];

/// Prefix for per-package `bindings` loader shims. The rest of the specifier
/// is the package's virtual-store root, which the shim has baked in because the
/// `bindings` package normally derives its module root from a stack trace.
pub const BINDINGS_SHIM_PREFIX: &str = "korvid/napi-bindings/";

/// Whether `specifier` names a built-in native-loader shim.
pub fn is_loader_module(specifier: &str) -> bool {
    specifier == "korvid/napi-loader"
        || specifier
            .strip_prefix(BINDINGS_SHIM_PREFIX)
            .is_some_and(|root| !root.is_empty())
}

/// The built-in `bindings` shim specifier for a package's virtual root (no
/// trailing slash), e.g.
/// `korvid/napi-bindings/node_modules/.korvid/pkg@1.0.0/node_modules/pkg`.
pub fn bindings_shim_specifier(package_root: &str) -> String {
    format!("{BINDINGS_SHIM_PREFIX}{}", package_root.trim_end_matches('/'))
}

/// The package virtual root encoded in a `bindings` shim specifier.
pub fn bindings_shim_root(specifier: &str) -> Option<&str> {
    specifier
        .strip_prefix(BINDINGS_SHIM_PREFIX)
        .filter(|root| !root.is_empty())
}

/// Source for a per-package `bindings` loader shim. The package root is baked
/// in; selection uses the admitted addon for that root through the host bridge
/// (`napiLoadAddon`), or the build-time holder map in compiled builds.
pub fn bindings_shim_source(package_root: &str) -> String {
    let directory = package_root.trim_end_matches('/');
    let literal = serde_json::to_string(directory).unwrap_or_else(|_| "\"\"".to_owned());
    format!(
        "const __korvid_bindings_directory = {literal};\n\nexport default function bindings() {{\n  if (globalThis.__korvid_build_stubs_active === true) {{\n    const buildAddons = globalThis.__korvid_build_addons;\n    const path = buildAddons !== null && buildAddons !== undefined ? buildAddons[__korvid_bindings_directory] : undefined;\n    if (typeof path !== \"string\") {{\n      throw new Error(\"korvid: no admitted .node addon exists for package directory `\" + __korvid_bindings_directory + \"`\");\n    }}\n    const holder = {{}};\n    const holders = (globalThis.__korvid_addon_holders ??= Object.create(null));\n    holders[path] = holder;\n    return holder;\n  }}\n  const loader = globalThis.__korvid?.napiLoadAddon;\n  if (typeof loader !== \"function\") {{\n    throw new Error(\"korvid: Node-API addon loading is not available in this runner\");\n  }}\n  return loader(__korvid_bindings_directory);\n}}\n"
    )
}

/// Every per-package `bindings` shim referenced by a resolved import table:
/// `(module specifier, module source)`, deterministically ordered.
pub fn bindings_shim_sources(resolved_imports: &crate::ResolvedImports) -> Vec<(String, String)> {
    let mut targets = BTreeSet::new();
    for target in resolved_imports.root.values() {
        if bindings_shim_root(target).is_some() {
            targets.insert(target.as_str());
        }
    }
    for package in &resolved_imports.packages {
        for target in package.imports.values() {
            if bindings_shim_root(target).is_some() {
                targets.insert(target.as_str());
            }
        }
    }
    targets
        .into_iter()
        .filter_map(|target| {
            let root = bindings_shim_root(target)?;
            Some((target.to_owned(), bindings_shim_source(root)))
        })
        .collect()
}

/// Look up a built-in adapter by its ID.
pub fn builtin(id: &str) -> Option<&'static BuiltinAdapter> {
    BUILTIN_ADAPTERS.iter().find(|adapter| adapter.id == id)
}

/// Look up the built-in adapter for a package name (used when an optional
/// peer dependency is absent from the lockfile).
pub fn builtin_for_package(package: &str) -> Option<&'static BuiltinAdapter> {
    BUILTIN_ADAPTERS.iter().find(|adapter| adapter.package == package)
}

/// Whether `specifier` names a built-in adapter module.
pub fn is_adapter_module(specifier: &str) -> bool {
    ADAPTER_MODULE_SOURCES.iter().any(|(name, _)| *name == specifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bindings_shim_specifiers_round_trip_the_package_root() {
        let root = "node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg";
        let specifier = bindings_shim_specifier(root);
        assert_eq!(bindings_shim_root(&specifier), Some(root));
        assert!(is_loader_module(&specifier));
        assert!(!is_loader_module("korvid/napi-bindings/"));
        assert_eq!(bindings_shim_root("korvid/napi-loader"), None);
        assert!(bindings_shim_source(root).contains(root));
    }

    #[test]
    fn bindings_shim_sources_collects_every_referenced_shim_once() {
        let first = "node_modules/.korvid/a@1.0.0/node_modules/a";
        let second = "node_modules/.korvid/b@1.0.0/node_modules/b";
        let resolved = crate::ResolvedImports {
            root: std::collections::BTreeMap::from([
                ("bindings".to_owned(), bindings_shim_specifier(first)),
                ("plain".to_owned(), "src/plain.js".to_owned()),
            ]),
            packages: vec![crate::ResolvedPackageImports {
                prefix: "node_modules/.korvid/a@1.0.0/node_modules/a/".to_owned(),
                imports: std::collections::BTreeMap::from([("bindings".to_owned(), bindings_shim_specifier(second))]),
            }],
        };
        let sources = bindings_shim_sources(&resolved);
        assert_eq!(sources.len(), 2);
        assert!(
            sources
                .iter()
                .any(|(specifier, _)| specifier == &bindings_shim_specifier(first))
        );
        assert!(
            sources
                .iter()
                .any(|(specifier, _)| specifier == &bindings_shim_specifier(second))
        );
    }
}
