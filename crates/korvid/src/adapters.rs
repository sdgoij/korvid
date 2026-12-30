//! Built-in npm package adapters (ADR 027, docs/native-packages.md).
//!
//! A built-in adapter replaces a package's JavaScript entry with a Korvid
//! module and declares the package version range it implements. The catalog is
//! shared by the CLI (`check`/`build`) and the runtime so both agree on the
//! adapter IDs, ranges and module specifiers.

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
pub const BUILTIN_ADAPTERS: &[BuiltinAdapter] = &[BuiltinAdapter {
    id: "utf8-validate",
    package: "utf-8-validate",
    version_range: "^6.0.0",
    module_specifier: "korvid/adapter/utf-8-validate",
    asset_patterns: &[],
}];

/// The built-in adapter module sources keyed by module specifier.
pub const ADAPTER_MODULE_SOURCES: &[(&str, &str)] = &[(
    "korvid/adapter/utf-8-validate",
    include_str!("adapters/utf8_validate.js"),
)];

/// Built-in loader shims (ADR 027) keyed by module specifier.
pub const LOADER_MODULE_SOURCES: &[(&str, &str)] = &[("korvid/napi-loader", include_str!("napi_loader.js"))];

/// Whether `specifier` names a built-in native-loader shim.
pub fn is_loader_module(specifier: &str) -> bool {
    LOADER_MODULE_SOURCES.iter().any(|(name, _)| *name == specifier)
}

/// Look up a built-in adapter by its ID.
pub fn builtin(id: &str) -> Option<&'static BuiltinAdapter> {
    BUILTIN_ADAPTERS.iter().find(|adapter| adapter.id == id)
}

/// Whether `specifier` names a built-in adapter module.
pub fn is_adapter_module(specifier: &str) -> bool {
    ADAPTER_MODULE_SOURCES.iter().any(|(name, _)| *name == specifier)
}
