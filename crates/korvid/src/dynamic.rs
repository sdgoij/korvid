//! Dev-only dynamic plugin loading (ADR 024).
//!
//! This module is the one audited `unsafe` boundary for loading a plugin
//! `cdylib` into the running host. It is compiled only with the
//! `dynamic-plugin` feature (enabled by the CLI, never by packaged hosts or
//! the stock runner). The plugin is a separate, minimal C-ABI crate
//! (`korvid-plugin`) that does not link GPUI, Slag or this crate.

#![allow(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use korvid_plugin::{
    ABI_VERSION, AbiStatus, Callback, HostOps, KIND_BOOLEAN, KIND_NULL, KIND_NUMBER, KIND_OBJECT, KIND_OTHER,
    KIND_STRING, KIND_UNDEFINED, LaunchCallback, LaunchOps, ModuleBeginResult, PluginMetadata, RawCall,
    RawLaunchContext, RegisterTable, host_fingerprint,
};
use libloading::{Library, Symbol};
use slag::{Context as JsContext, ErrorKind, FunctionCall, HostFn, JsError, JsValue};

use crate::host_builder::{HostBuilder, HostFactory, HostModule};

type RegisterFn = unsafe extern "C" fn(*const RegisterTable, *mut c_void) -> AbiStatus;
type MetadataFn = unsafe extern "C" fn() -> *const PluginMetadata;

static HOST_OPS: HostOps = HostOps {
    version: ABI_VERSION,
    value_undefined,
    value_null,
    value_boolean,
    value_number,
    value_string,
    value_kind,
    value_as_boolean,
    value_as_number,
    value_as_string,
    value_type_name,
};

static LAUNCH_OPS: LaunchOps = LaunchOps {
    version: ABI_VERSION,
    set_global: launch_set_global,
};

static REGISTER_TABLE: RegisterTable = RegisterTable {
    version: ABI_VERSION,
    register_fn: host_register_fn,
    module_begin: host_module_begin,
    module_export_fn: host_module_export_fn,
    module_commit: host_module_commit,
    module_abort: host_module_abort,
    on_launch: host_on_launch,
};

fn read_str(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    // SAFETY: the plugin promises `ptr`/`len` describe readable bytes for the
    // duration of this call.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    String::from_utf8_lossy(bytes).into_owned()
}

extern "C" fn value_undefined() -> u64 {
    JsValue::undefined().to_bits()
}

extern "C" fn value_null() -> u64 {
    JsValue::null().to_bits()
}

extern "C" fn value_boolean(value: bool) -> u64 {
    JsValue::boolean(value).to_bits()
}

extern "C" fn value_number(value: f64) -> u64 {
    JsValue::number(value).to_bits()
}

extern "C" fn value_string(ptr: *const u8, len: usize) -> u64 {
    JsValue::string(read_str(ptr, len)).to_bits()
}

extern "C" fn value_kind(bits: u64) -> u32 {
    let value = JsValue::from_bits(bits);
    if value.is_undefined() {
        KIND_UNDEFINED
    } else if value.is_null() {
        KIND_NULL
    } else if value.is_boolean() {
        KIND_BOOLEAN
    } else if value.is_number() {
        KIND_NUMBER
    } else if value.is_string() {
        KIND_STRING
    } else if value.is_object() {
        KIND_OBJECT
    } else {
        KIND_OTHER
    }
}

extern "C" fn value_as_boolean(bits: u64, out: *mut bool) -> bool {
    let Some(value) = JsValue::from_bits(bits).as_boolean() else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the plugin passes a writable out pointer when it asks for
        // the coercion result.
        unsafe { *out = value };
    }
    true
}

extern "C" fn value_as_number(bits: u64, out: *mut f64) -> bool {
    let Some(value) = JsValue::from_bits(bits).as_number() else {
        return false;
    };
    if !out.is_null() {
        // SAFETY: the plugin passes a writable out pointer when it asks for
        // the coercion result.
        unsafe { *out = value };
    }
    true
}

extern "C" fn value_as_string(bits: u64) -> korvid_plugin::AbiString {
    match JsValue::from_bits(bits).as_string() {
        Some(text) => korvid_plugin::AbiString::from_text(&text),
        None => korvid_plugin::AbiString::EMPTY,
    }
}

extern "C" fn value_type_name(bits: u64) -> korvid_plugin::AbiString {
    korvid_plugin::AbiString::from_text(JsValue::from_bits(bits).type_name())
}

fn invoke_callback(handle: &CallbackHandle, call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let args: Vec<u64> = call.args().iter().map(JsValue::to_bits).collect();
    let raw = RawCall {
        ops: &HOST_OPS,
        this: call.this().to_bits(),
        args: args.as_ptr(),
        argc: args.len(),
    };
    // SAFETY: the plugin metadata fingerprint matched this host, the callback
    // came from the loaded library, and `handle` keeps that library alive for
    // the whole call.
    let result = unsafe { (handle.callback.function)(handle.callback.userdata, &raw) };
    if result.error.is_null() {
        Ok(JsValue::from_bits(result.value))
    } else {
        Err(JsError::new(ErrorKind::Error, result.error.into_string()))
    }
}

fn invoke_launch(handle: &LaunchHandle, context: &mut JsContext) -> Result<(), String> {
    let raw = RawLaunchContext {
        ops: &HOST_OPS,
        launch_ops: &LAUNCH_OPS,
        host: (context as *mut JsContext).cast::<c_void>(),
    };
    // SAFETY: same invariants as `invoke_callback`; `raw` only lives for this
    // synchronous hook call.
    let status = unsafe { (handle.callback.function)(handle.callback.userdata, &raw) };
    status.into_result()
}

extern "C" fn launch_set_global(host: *mut c_void, name: *const u8, name_len: usize, value: u64) -> AbiStatus {
    if host.is_null() {
        return AbiStatus::from_result(Err("launch context is null".to_owned()));
    }
    // SAFETY: `host` is the `&mut JsContext` passed by `invoke_launch` and is
    // only valid for the duration of this synchronous launch hook.
    let context = unsafe { &mut *(host.cast::<JsContext>()) };
    let name = read_str(name, name_len);
    AbiStatus::from_result(
        context
            .set_global(&name, JsValue::from_bits(value))
            .map_err(|error| error.message.clone()),
    )
}

/// Owned plugin callback state plus a handle to the library that allocated it.
struct CallbackHandle {
    callback: Callback,
    _library: Arc<LoadedPlugin>,
}

impl Drop for CallbackHandle {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.callback.drop_userdata {
            // SAFETY: `userdata` was allocated by the plugin for this callback
            // and `_library` keeps its code loaded.
            unsafe { drop_fn(self.callback.userdata) };
        }
    }
}

struct LaunchHandle {
    callback: LaunchCallback,
    _library: Arc<LoadedPlugin>,
}

impl Drop for LaunchHandle {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.callback.drop_userdata {
            // SAFETY: `userdata` was allocated by the plugin for this hook and
            // `_library` keeps its code loaded.
            unsafe { drop_fn(self.callback.userdata) };
        }
    }
}

struct RegistrationState {
    host: HostBuilder,
    pending: HashMap<u64, HostModule>,
    next_module_id: u64,
    library: Arc<LoadedPlugin>,
}

fn registration_state<'a>(host: *mut c_void) -> Option<&'a mut RegistrationState> {
    if host.is_null() {
        None
    } else {
        // SAFETY: every `RegisterTable` call is made synchronously by
        // `LoadedPlugin::register` with a pointer to its live stack state.
        Some(unsafe { &mut *(host.cast::<RegistrationState>()) })
    }
}

extern "C" fn host_register_fn(
    host: *mut c_void,
    name_ptr: *const u8,
    name_len: usize,
    arity: u32,
    callback: Callback,
) -> AbiStatus {
    let Some(state) = registration_state(host) else {
        return AbiStatus::from_result(Err("missing plugin registration host state".to_owned()));
    };
    let name = read_str(name_ptr, name_len);
    let handle = Rc::new(CallbackHandle {
        callback,
        _library: Arc::clone(&state.library),
    });
    if let Err(message) = state.host.validate_global_name(&name) {
        return AbiStatus::from_result(Err(message));
    }
    let host_callback: HostFn = Box::new(move |call: &FunctionCall<'_>| invoke_callback(&handle, call));
    state.host.push_global(name, arity, host_callback);
    AbiStatus::OK
}

extern "C" fn host_module_begin(
    host: *mut c_void,
    specifier_ptr: *const u8,
    specifier_len: usize,
) -> ModuleBeginResult {
    let Some(state) = registration_state(host) else {
        return ModuleBeginResult {
            module_id: 0,
            status: AbiStatus::from_result(Err("missing plugin registration host state".to_owned())),
        };
    };
    let specifier = read_str(specifier_ptr, specifier_len);
    if let Err(message) = state.host.validate_module_specifier(&specifier) {
        return ModuleBeginResult {
            module_id: 0,
            status: AbiStatus::from_result(Err(message)),
        };
    }
    if state.pending.values().any(|module| module.specifier == specifier) {
        return ModuleBeginResult {
            module_id: 0,
            status: AbiStatus::from_result(Err(format!("host module `{specifier}` is already registered"))),
        };
    }
    let module_id = state.next_module_id;
    state.next_module_id += 1;
    state.pending.insert(module_id, HostModule::new(specifier));
    ModuleBeginResult {
        module_id,
        status: AbiStatus::OK,
    }
}

extern "C" fn host_module_export_fn(
    host: *mut c_void,
    module_id: u64,
    name_ptr: *const u8,
    name_len: usize,
    arity: u32,
    callback: Callback,
) -> AbiStatus {
    let Some(state) = registration_state(host) else {
        return AbiStatus::from_result(Err("missing plugin registration host state".to_owned()));
    };
    let name = read_str(name_ptr, name_len);
    let handle = Rc::new(CallbackHandle {
        callback,
        _library: Arc::clone(&state.library),
    });
    let host_callback: HostFn = Box::new(move |call: &FunctionCall<'_>| invoke_callback(&handle, call));
    let Some(module) = state.pending.get_mut(&module_id) else {
        return AbiStatus::from_result(Err(format!("unknown host module id {module_id}")));
    };
    if let Err(message) = module.validate_export_name(&name) {
        return AbiStatus::from_result(Err(message));
    }
    module.push_export(name, arity, host_callback);
    AbiStatus::OK
}

extern "C" fn host_module_commit(host: *mut c_void, module_id: u64) -> AbiStatus {
    let Some(state) = registration_state(host) else {
        return AbiStatus::from_result(Err("missing plugin registration host state".to_owned()));
    };
    let Some(module) = state.pending.remove(&module_id) else {
        return AbiStatus::from_result(Err(format!("unknown host module id {module_id}")));
    };
    if let Err(message) = state.host.validate_module_specifier(&module.specifier) {
        return AbiStatus::from_result(Err(message));
    }
    state.host.push_module(module);
    AbiStatus::OK
}

extern "C" fn host_module_abort(host: *mut c_void, module_id: u64) {
    if let Some(state) = registration_state(host) {
        drop(state.pending.remove(&module_id));
    }
}

extern "C" fn host_on_launch(host: *mut c_void, callback: LaunchCallback) -> AbiStatus {
    let Some(state) = registration_state(host) else {
        return AbiStatus::from_result(Err("missing plugin registration host state".to_owned()));
    };
    let handle = Rc::new(LaunchHandle {
        callback,
        _library: Arc::clone(&state.library),
    });
    let hook = move |context: &mut JsContext| invoke_launch(&handle, context);
    match state.host.on_launch(hook) {
        Ok(()) => AbiStatus::OK,
        Err(message) => AbiStatus::from_result(Err(message)),
    }
}

/// A loaded plugin library and its verified registration entry point. The
/// library stays loaded for as long as any callback or launch hook references
/// it; old libraries are kept for the dev session (ADR 024).
struct LoadedPlugin {
    _library: Library,
    register: RegisterFn,
}

impl LoadedPlugin {
    fn load(path: &Path) -> Result<Arc<Self>, String> {
        // SAFETY: this is the audited dynamic-loading boundary of ADR 024.
        // The CLI builds the library from the project's own plugin crate with
        // the host toolchain and the loader verifies its fingerprint before
        // calling in; loading runs the library's initializers.
        let library = unsafe { Library::new(path) }
            .map_err(|error| format!("cannot load plugin library `{}`: {error}", path.display()))?;

        let metadata = {
            let symbol: Symbol<'_, MetadataFn> =
                unsafe { library.get(b"korvid_plugin_metadata\0") }.map_err(|error| {
                    format!(
                        "plugin library `{}` has no `korvid_plugin_metadata` export: {error}",
                        path.display()
                    )
                })?;
            // SAFETY: the exported function returns a pointer to static
            // metadata owned by the loaded library.
            let pointer = unsafe { symbol() };
            if pointer.is_null() {
                return Err(format!("plugin library `{}` returned null metadata", path.display()));
            }
            // SAFETY: non-null metadata pointer belongs to the loaded library.
            unsafe { &*pointer }
        };
        let actual = metadata.fingerprint();
        let expected = host_fingerprint();
        if let Some(message) = expected.mismatch(&actual) {
            return Err(format!("{message} (plugin `{}`)", path.display()));
        }

        let register = {
            let symbol: Symbol<'_, RegisterFn> =
                unsafe { library.get(b"korvid_plugin_register\0") }.map_err(|error| {
                    format!(
                        "plugin library `{}` has no `korvid_plugin_register` export: {error}",
                        path.display()
                    )
                })?;
            *symbol
        };
        Ok(Arc::new(Self {
            _library: library,
            register,
        }))
    }

    fn register(self: &Arc<Self>) -> Result<HostBuilder, String> {
        let mut state = RegistrationState {
            host: HostBuilder::new(),
            pending: HashMap::new(),
            next_module_id: 1,
            library: Arc::clone(self),
        };
        let host: *mut RegistrationState = &mut state;
        // SAFETY: the fingerprint matched, the registration table is
        // host-owned and static, and `host` points to live stack state for
        // the synchronous registration call.
        let status = unsafe { (self.register)(&REGISTER_TABLE, host.cast::<c_void>()) };
        status.into_result()?;
        if !state.pending.is_empty() {
            return Err(format!(
                "plugin left {} unfinished module registration(s)",
                state.pending.len()
            ));
        }
        Ok(state.host)
    }
}

#[derive(Default)]
struct LoadedState {
    current_path: Option<PathBuf>,
    current: Option<Arc<LoadedPlugin>>,
    /// Keep old libraries mapped for the session so callbacks from an older
    /// realm never have their code unmapped (ADR 024).
    _all: Vec<Arc<LoadedPlugin>>,
}

impl LoadedState {
    fn plugin_for(&mut self, path: &Path) -> Result<Arc<LoadedPlugin>, String> {
        if self.current_path.as_deref() == Some(path)
            && let Some(current) = &self.current
        {
            return Ok(Arc::clone(current));
        }
        let plugin = LoadedPlugin::load(path)?;
        self.current_path = Some(path.to_path_buf());
        self.current = Some(Arc::clone(&plugin));
        self._all.push(Arc::clone(&plugin));
        Ok(plugin)
    }
}

/// The dev session's dynamic plugin source: a path the CLI's watcher updates
/// after each rebuild, plus the factory that loads the current library when
/// the realm is prepared or reloaded.
#[derive(Clone)]
pub struct DynamicPlugin {
    path: Arc<Mutex<PathBuf>>,
}

impl DynamicPlugin {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Arc::new(Mutex::new(path.into())),
        }
    }

    /// Point the factory at a newly built library. The next factory call (on
    /// the UI thread during a reload) verifies and loads it.
    pub fn set_path(&self, path: impl Into<PathBuf>) {
        if let Ok(mut guard) = self.path.lock() {
            *guard = path.into();
        }
    }

    /// Build the [`HostFactory`] the dev session calls for each realm. The
    /// returned closure is UI-thread confined; the `DynamicPlugin` itself can
    /// be shared with the CLI's watcher thread via `set_path`.
    pub fn factory(&self) -> HostFactory {
        let path = Arc::clone(&self.path);
        let state = Rc::new(RefCell::new(LoadedState::default()));
        Rc::new(move || {
            let next_path = {
                let guard = path
                    .lock()
                    .map_err(|_| "dynamic plugin path lock is poisoned".to_owned())?;
                guard.clone()
            };
            let plugin = {
                let mut loaded = state.borrow_mut();
                loaded.plugin_for(&next_path)?
            };
            plugin.register()
        })
    }
}

/// Validate a plugin library without keeping the returned [`HostBuilder`]
/// (used by the CLI to decide whether to fall back to the static baseline).
pub fn verify_library(path: &Path) -> Result<(), String> {
    let plugin = LoadedPlugin::load(path)?;
    drop(plugin.register()?);
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn library_name() -> &'static str {
        if cfg!(windows) {
            "mtest_dyn_plugin.dll"
        } else if cfg!(target_os = "macos") {
            "libmtest_dyn_plugin.dylib"
        } else {
            "libmtest_dyn_plugin.so"
        }
    }

    fn plugin_api_path() -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("plugin");
        let path = path.canonicalize().unwrap_or(path);
        let text = path.to_string_lossy().replace('\\', "/");
        text.strip_prefix("//?/").unwrap_or(&text).to_owned()
    }

    fn write(path: &Path, content: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        std::fs::write(path, content).map_err(|error| format!("write {}: {error}", path.display()))
    }

    fn source(marker: &str) -> String {
        format!(
            r#"use std::ffi::c_void;

use korvid_plugin::{{Plugin, PluginHost}};

struct Demo;

impl Plugin for Demo {{
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {{
        host.register_fn("dyn_value", 0, |call| Ok(call.value_string("{marker}")))?;
        Ok(())
    }}
}}

korvid_plugin::export_plugin!(Demo, Demo);

#[unsafe(no_mangle)]
pub extern "C" fn korvid_plugin_metadata() -> *const korvid_plugin::PluginMetadata {{
    korvid_plugin::metadata_pointer()
}}

#[unsafe(no_mangle)]
pub extern "C" fn korvid_plugin_register(
    table: *const korvid_plugin::RegisterTable,
    host: *mut c_void,
) -> korvid_plugin::AbiStatus {{
    __korvid_plugin_register(table, host)
}}
"#
        )
    }

    /// Build a tiny cdylib plugin crate under `root` and copy the artifact to
    /// `root/loaded/<label>/`. Shared by dynamic-plugin unit/GPUI tests.
    pub(crate) fn build_test_plugin(root: &Path, label: &str, marker: &str) -> Result<PathBuf, String> {
        let manifest = format!(
            "[workspace]\n\n[package]\nname = \"mtest-dyn-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[lib]\nname = \"mtest_dyn_plugin\"\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nkorvid-plugin = {{ path = {:?} }}\n",
            plugin_api_path()
        );
        write(&root.join("Cargo.toml"), &manifest)?;
        write(&root.join("src").join("lib.rs"), &source(marker))?;
        let target_dir = root.join("target");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let output = Command::new(cargo)
            .args(["build", "--offline", "--quiet", "--manifest-path"])
            .arg(root.join("Cargo.toml"))
            .arg("--lib")
            .arg("--target-dir")
            .arg(&target_dir)
            .output()
            .map_err(|error| format!("cannot run cargo: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "cargo build failed:\n{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let artifact = target_dir.join("debug").join(library_name());
        if !artifact.is_file() {
            return Err(format!("cargo did not produce `{}`", artifact.display()));
        }
        let loaded_dir = root.join("loaded").join(label);
        std::fs::create_dir_all(&loaded_dir).map_err(|error| format!("create {}: {error}", loaded_dir.display()))?;
        let destination = loaded_dir.join(library_name());
        std::fs::copy(&artifact, &destination).map_err(|error| format!("copy plugin library: {error}"))?;
        Ok(destination)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use korvid_plugin::Fingerprint;

    #[test]
    fn mismatched_metadata_is_reported_before_registration() {
        let expected = Fingerprint::host();
        let mut actual = expected.clone();
        actual.plugin_api_version = "9.9.9".to_owned();
        let message = expected.mismatch(&actual).unwrap_or_default();
        assert!(message.contains("plugin API version"), "{message}");
        assert!(message.contains("expected"), "{message}");
    }

    #[test]
    fn missing_library_path_is_a_clean_error() {
        let error = match LoadedPlugin::load(Path::new("does-not-exist-korvid-plugin.dll")) {
            Ok(_) => panic!("a missing library must fail"),
            Err(error) => error,
        };
        assert!(error.contains("cannot load plugin library"), "{error}");
    }
}
