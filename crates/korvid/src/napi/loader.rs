//! Audited dynamic loader for prebuilt `.node` addons (ADR 027).
//!
//! This is the only place the Node-API bridge opens a native library. The path
//! is required to be absolute and is materialized from a verified native asset
//! by the host before the call; on Windows the search path is restricted to the
//! addon's own directory plus `System32`, and on Unix the library is opened by
//! absolute path with no `LD_LIBRARY_PATH` resolution.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use libloading::Library;

use super::abi::{NAPI_GENERIC_FAILURE, NapiEnvPtr, NapiModule, NapiValue};
use super::bridge::{self, NapiEnv};
use super::supported_version;

type RegisterFn = unsafe extern "C" fn(NapiEnvPtr, NapiValue) -> NapiValue;
type VersionFn = unsafe extern "C" fn() -> i32;

/// Legacy `napi_module_register` modules only run their CRT initializer once
/// per process, on the first `dlopen`/`LoadLibrary` of the addon. Later realms
/// (reload, compiled runs in the same process) get the already-mapped library
/// and must reuse the registered module to call its init function again.
static LEGACY_MODULES: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();

fn legacy_module_key(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn cached_legacy_module(path: &Path) -> *const NapiModule {
    let modules = LEGACY_MODULES.get_or_init(|| Mutex::new(HashMap::new()));
    let modules = modules.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    modules
        .get(&legacy_module_key(path))
        .map_or(std::ptr::null(), |pointer| *pointer as *const NapiModule)
}

fn remember_legacy_module(path: &Path, module: *const NapiModule) {
    let modules = LEGACY_MODULES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut modules = modules.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    modules.insert(legacy_module_key(path), module as usize);
}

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
    bridge::configure_addon(env, path, requested)?;

    let register: Option<RegisterFn> = unsafe { library.get(b"napi_register_module_v1\0") }
        .ok()
        .map(|symbol| *symbol);
    if let Some(register) = register {
        let _ = bridge::take_legacy_module();
        let result = unsafe { register(env as NapiEnvPtr, exports_handle) };
        bridge::keep_library(env, library);
        return Ok(result);
    }

    let legacy = match bridge::take_legacy_module() {
        fresh if !fresh.is_null() => {
            remember_legacy_module(path, fresh);
            fresh
        }
        _ => cached_legacy_module(path),
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_module_registration_is_remembered_per_path() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let first = dir.path().join("first.node");
        let second = dir.path().join("second.node");
        std::fs::write(&first, b"").map_err(|error| error.to_string())?;
        std::fs::write(&second, b"").map_err(|error| error.to_string())?;
        let module = NapiModule {
            nm_version: 1,
            nm_flags: 0,
            nm_filename: std::ptr::null(),
            nm_register_func: None,
            nm_modname: std::ptr::null(),
            nm_priv: std::ptr::null_mut(),
            reserved: [std::ptr::null_mut(); 4],
        };
        assert!(cached_legacy_module(&first).is_null());
        remember_legacy_module(&first, &module);
        assert!(std::ptr::eq(cached_legacy_module(&first), &module));
        assert!(cached_legacy_module(&second).is_null());
        Ok(())
    }
}
