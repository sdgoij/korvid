//! One module-source loader shared by `check` and `compile` (ADR 025).

use std::borrow::Cow;

use ts::{SourceMap, TsError};

/// A failure turning a project file into JavaScript source.
pub(crate) enum SourceError {
    Utf8(String),
    Ts(TsError),
}

/// JavaScript text plus, for TypeScript inputs, the map back to the source.
pub(crate) struct ModuleSource<'a> {
    pub(crate) code: Cow<'a, str>,
    pub(crate) map: Option<SourceMap>,
}

/// Whether `specifier`, imported by `importer`, is something the module loader
/// links: a relative path, a built-in/host module, or an entry in the
/// project's resolved import table.
pub(crate) fn resolves(project: &crate::project::Project, importer: &str, specifier: &str) -> bool {
    if specifier.starts_with("./") || specifier.starts_with("../") {
        return true;
    }
    if specifier == "korvid"
        || specifier == "korvid/react"
        || specifier == "korvid/kit"
        || specifier == "korvid/dom"
        || specifier == "korvid/test"
        || korvid::adapters::is_adapter_module(specifier)
        || korvid::adapters::is_loader_module(specifier)
    {
        return true;
    }
    if crate::paths::is_node_builtin(specifier) {
        return true;
    }
    if !specifier.starts_with("node:") && crate::paths::is_node_builtin(&format!("node:{specifier}")) {
        return true;
    }
    if project.manifest.module_aliases(false).contains_key(specifier) {
        return true;
    }
    project.resolved_imports.resolve(Some(importer), specifier).is_some()
}

/// Decode `bytes` and erase TypeScript syntax when `path` is a TS module, or
/// transform CommonJS to ESM when `common_js` is true under `env`.
///
/// `resolves` answers whether a `require` specifier links in this project; a
/// guarded `require` of an unresolvable module becomes a catchable runtime
/// throw instead of an import.
pub(crate) fn load<'a>(
    path: &str,
    bytes: &'a [u8],
    common_js: bool,
    env: ts::NodeEnv,
    resolves: &dyn Fn(&str) -> bool,
) -> Result<ModuleSource<'a>, SourceError> {
    let source = std::str::from_utf8(bytes).map_err(|error| SourceError::Utf8(error.to_string()))?;
    if ts::is_ts_path(path) {
        let transpiled = ts::transpile(path, source).map_err(SourceError::Ts)?;
        Ok(ModuleSource {
            code: Cow::Owned(transpiled.code),
            map: transpiled.map,
        })
    } else if common_js {
        let transformed =
            ts::transform_common_js_with_options(path, source, env, &ts::CjsTransformOptions { resolves })
                .map_err(SourceError::Ts)?;
        Ok(ModuleSource {
            code: Cow::Owned(transformed.code),
            map: None,
        })
    } else {
        Ok(ModuleSource {
            code: Cow::Borrowed(source),
            map: None,
        })
    }
}

/// Map a Slag UTF-16 offset in generated JavaScript back to the original
/// source when a TypeScript map is present.
pub(crate) fn map_position(source: &str, offset: u32, map: Option<&SourceMap>) -> ts::Position {
    let generated = ts::position_at_utf16(source, offset);
    map.and_then(|map| map.original_position(generated))
        .unwrap_or(generated)
}
