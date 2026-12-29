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

/// Decode `bytes` and erase TypeScript syntax when `path` is a TS module, or
/// transform CommonJS to ESM when `common_js` is true under `env`.
pub(crate) fn load<'a>(
    path: &str,
    bytes: &'a [u8],
    common_js: bool,
    env: ts::NodeEnv,
) -> Result<ModuleSource<'a>, SourceError> {
    let source = std::str::from_utf8(bytes).map_err(|error| SourceError::Utf8(error.to_string()))?;
    if ts::is_ts_path(path) {
        let transpiled = ts::transpile(path, source).map_err(SourceError::Ts)?;
        Ok(ModuleSource {
            code: Cow::Owned(transpiled.code),
            map: transpiled.map,
        })
    } else if common_js {
        let transformed = ts::transform_common_js_with_env(path, source, env).map_err(SourceError::Ts)?;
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
