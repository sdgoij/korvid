//! Audited dynamic loader for prebuilt `.node` addons (ADR 027).
//!
//! This is the only place the Node-API bridge opens a native library. The path
//! is required to be absolute and is materialized from a verified native asset
//! by the host before the call; on Windows the search path is restricted to the
//! addon's own directory plus `System32`, and on Unix the library is opened by
//! absolute path with no `LD_LIBRARY_PATH` resolution.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

use std::path::Path;

use libloading::Library;

use super::abi::{NAPI_GENERIC_FAILURE, NapiEnvPtr, NapiValue};
use super::bridge::{self, NapiEnv};
use super::supported_version;

type RegisterFn = unsafe extern "C" fn(NapiEnvPtr, NapiValue) -> NapiValue;
type VersionFn = unsafe extern "C" fn() -> i32;

/// Load the addon at `path` and register it with `exports_handle`.
///
/// Returns the exports handle produced by `napi_register_module_v1` (or the
/// legacy `napi_module_register` initializer). The loaded library stays mapped
/// in `env` for the life of the process.
pub(crate) fn load_addon(
    env: *mut NapiEnv,
    path: &Path,
    exports_handle: NapiValue,
) -> Result<NapiValue, (i32, String)> {
    if !path.is_absolute() {
        return Err((
            NAPI_GENERIC_FAILURE,
            format!("addon path `{}` must be absolute", path.display()),
        ));
    }
    let library = load_library(path).map_err(|message| (NAPI_GENERIC_FAILURE, message))?;

    let requested = {
        let version: Option<VersionFn> = unsafe { library.get(b"node_api_module_get_api_version_v1\0") }
            .ok()
            .map(|symbol| *symbol);
        match version {
            Some(get_version) => unsafe { get_version() },
            None => 0,
        }
    };
    let supported = supported_version().unwrap_or(8) as i32;
    if requested > supported {
        return Err((
            NAPI_GENERIC_FAILURE,
            format!(
                "addon `{}` requests Node-API {requested}; this bridge supports Node-API {supported}",
                path.display()
            ),
        ));
    }

    let register: Option<RegisterFn> = unsafe { library.get(b"napi_register_module_v1\0") }
        .ok()
        .map(|symbol| *symbol);
    if let Some(register) = register {
        let _ = bridge::take_legacy_module();
        let result = unsafe { register(env as NapiEnvPtr, exports_handle) };
        bridge::keep_library(env, library);
        return Ok(result);
    }

    let legacy = bridge::take_legacy_module();
    if !legacy.is_null() {
        let module = unsafe { &*legacy };
        if let Some(register) = module.nm_register_func {
            let result = unsafe { register(env as NapiEnvPtr, exports_handle) };
            bridge::keep_library(env, library);
            return Ok(result);
        }
    }

    Err((
        NAPI_GENERIC_FAILURE,
        format!(
            "addon `{}` has neither `napi_register_module_v1` nor `napi_module_register`",
            path.display()
        ),
    ))
}

#[cfg(target_os = "windows")]
fn load_library(path: &Path) -> Result<Library, String> {
    use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};

    // SAFETY: the path is absolute and came from the verified asset table; the
    // search flags restrict dependency resolution to the addon directory and
    // System32, and loading runs the addon's initializers as intended (ADR 027).
    let loaded = unsafe {
        libloading::os::windows::Library::load_with_flags(
            path,
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
        )
    }
    .map_err(|error| format!("cannot load native addon `{}`: {error}", path.display()))?;
    Ok(Library::from(loaded))
}

#[cfg(not(target_os = "windows"))]
fn load_library(path: &Path) -> Result<Library, String> {
    // SAFETY: the path is absolute and came from the verified asset table;
    // loading runs the addon's initializers as intended (ADR 027).
    unsafe { Library::new(path) }.map_err(|error| format!("cannot load native addon `{}`: {error}", path.display()))
}
