//! Host-side adapter for [`korvid_plugin::Plugin`] implementations (ADR 024).
//!
//! One plugin implementation serves both the linked static host and the
//! dev-only dynamic cdylib. This module implements the host-owned
//! registration/value/launch tables the plugin-facing C ABI calls and exposes
//! a blanket [`HostPlugin`] implementation so the generated static host can
//! keep calling `run_packaged_with_plugin(<plugin>::korvid_plugin())` without
//! a second trait implementation.
//!
//! Audited FFI boundary: `unsafe` is confined to this module and the dynamic
//! loader in `dynamic.rs`, with a `SAFETY:` note at each call.

#![allow(unsafe_code)]

use std::any::Any;
use std::collections::HashMap;
use std::ffi::c_void;
use std::rc::Rc;

use korvid_plugin::{
    ABI_VERSION, AbiBytes, AbiStatus, AbiString, Callback, HostOps, KIND_BOOLEAN, KIND_NULL, KIND_NUMBER, KIND_OBJECT,
    KIND_OTHER, KIND_STRING, KIND_UNDEFINED, LaunchCallback, LaunchOps, ModuleBeginResult, NativeAssetOps,
    NativeAssetsCallback, RawCall, RawLaunchContext, RegisterTable,
};
use slag::{Context as JsContext, ErrorKind, FunctionCall, HostFn, JsError, JsValue};

use crate::host_builder::{HostBuilder, HostModule, HostPlugin, HostResult};

pub(crate) static HOST_OPS: HostOps = HostOps {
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

static NATIVE_ASSET_OPS: NativeAssetOps = NativeAssetOps {
    version: ABI_VERSION,
    list: native_assets_list,
    read: native_assets_read,
    materialize: native_assets_materialize,
};

pub(crate) static REGISTER_TABLE: RegisterTable = RegisterTable {
    version: ABI_VERSION,
    register_fn: host_register_fn,
    module_begin: host_module_begin,
    module_export_fn: host_module_export_fn,
    module_commit: host_module_commit,
    module_abort: host_module_abort,
    on_launch: host_on_launch,
    on_native_assets: host_on_native_assets,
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
    // SAFETY: the callback comes from a plugin whose ABI matches this host,
    // and `handle` keeps any loaded library alive for the whole call.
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

/// Owned plugin callback state plus an optional owner keeping loaded code
/// mapped (a `LoadedPlugin` for dynamic plugins; `None` for static plugins).
struct CallbackHandle {
    callback: Callback,
    _owner: Option<Rc<dyn Any>>,
}

impl Drop for CallbackHandle {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.callback.drop_userdata {
            // SAFETY: `userdata` was allocated by the plugin for this callback
            // and `_owner` keeps its code loaded until this returns.
            unsafe { drop_fn(self.callback.userdata) };
        }
    }
}

struct LaunchHandle {
    callback: LaunchCallback,
    _owner: Option<Rc<dyn Any>>,
}

impl Drop for LaunchHandle {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.callback.drop_userdata {
            // SAFETY: `userdata` was allocated by the plugin for this hook and
            // `_owner` keeps its code loaded until this returns.
            unsafe { drop_fn(self.callback.userdata) };
        }
    }
}

struct NativeAssetsHandle {
    callback: NativeAssetsCallback,
    _owner: Option<Rc<dyn Any>>,
}

impl Drop for NativeAssetsHandle {
    fn drop(&mut self) {
        if let Some(drop_fn) = self.callback.drop_userdata {
            // SAFETY: `userdata` was allocated by the plugin for this hook and
            // `_owner` keeps its code loaded until this returns.
            unsafe { drop_fn(self.callback.userdata) };
        }
    }
}

/// One plugin registration in progress against a [`HostBuilder`].
pub(crate) struct RegistrationState {
    host: HostBuilder,
    pending: HashMap<u64, HostModule>,
    next_module_id: u64,
    owner: Option<Rc<dyn Any>>,
}

impl RegistrationState {
    pub(crate) fn new(host: HostBuilder, owner: Option<Rc<dyn Any>>) -> Self {
        Self {
            host,
            pending: HashMap::new(),
            next_module_id: 1,
            owner,
        }
    }

    pub(crate) fn finish(self, status: AbiStatus) -> Result<HostBuilder, String> {
        status.into_result()?;
        if !self.pending.is_empty() {
            return Err(format!(
                "plugin left {} unfinished module registration(s)",
                self.pending.len()
            ));
        }
        Ok(self.host)
    }
}

fn registration_state<'a>(host: *mut c_void) -> Option<&'a mut RegistrationState> {
    if host.is_null() {
        None
    } else {
        // SAFETY: every `RegisterTable` call is made synchronously by
        // `register_static_plugin` or the dynamic loader with a pointer to
        // their live stack state.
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
        _owner: state.owner.as_ref().map(Rc::clone),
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
        _owner: state.owner.as_ref().map(Rc::clone),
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
        _owner: state.owner.as_ref().map(Rc::clone),
    });
    let hook = move |context: &mut JsContext| invoke_launch(&handle, context);
    match state.host.on_launch(hook) {
        Ok(()) => AbiStatus::OK,
        Err(message) => AbiStatus::from_result(Err(message)),
    }
}

extern "C" fn host_on_native_assets(host: *mut c_void, callback: NativeAssetsCallback) -> AbiStatus {
    let Some(state) = registration_state(host) else {
        return AbiStatus::from_result(Err("missing plugin registration host state".to_owned()));
    };
    let handle = Rc::new(NativeAssetsHandle {
        callback,
        _owner: state.owner.as_ref().map(Rc::clone),
    });
    let hook = move |assets: crate::native::NativeAssets| invoke_native_assets(&handle, &assets);
    match state.host.on_native_assets(hook) {
        Ok(()) => AbiStatus::OK,
        Err(message) => AbiStatus::from_result(Err(message)),
    }
}

fn invoke_native_assets(handle: &NativeAssetsHandle, assets: &crate::native::NativeAssets) -> HostResult {
    let raw = assets as *const crate::native::NativeAssets as *mut c_void;
    // SAFETY: `raw` points to `assets` for the duration of this call and the
    // ops table is host-owned and static.
    let status = unsafe { (handle.callback.function)(handle.callback.userdata, raw, &NATIVE_ASSET_OPS) };
    status.into_result()
}

unsafe fn native_assets_from_handle<'a>(handle: *mut c_void) -> Option<&'a crate::native::NativeAssets> {
    if handle.is_null() {
        None
    } else {
        // SAFETY: the handle is the pointer passed by `invoke_native_assets`
        // and is only used while that hook is on the stack.
        Some(unsafe { &*(handle as *const crate::native::NativeAssets) })
    }
}

extern "C" fn native_assets_list(handle: *mut c_void) -> AbiString {
    let Some(assets) = (unsafe { native_assets_from_handle(handle) }) else {
        return AbiString::EMPTY;
    };
    let mut text = String::new();
    for asset in assets.list() {
        text.push_str(&format!("{}\t{}\t{}\n", asset.kind.code(), asset.package, asset.path));
    }
    AbiString::from_text(&text)
}

extern "C" fn native_assets_read(
    handle: *mut c_void,
    path_ptr: *const u8,
    path_len: usize,
    out: *mut AbiBytes,
) -> AbiStatus {
    let Some(assets) = (unsafe { native_assets_from_handle(handle) }) else {
        return AbiStatus::from_result(Err("missing native assets handle".to_owned()));
    };
    if out.is_null() {
        return AbiStatus::from_result(Err("native assets read output pointer is null".to_owned()));
    }
    let path = read_str(path_ptr, path_len);
    // SAFETY: `out` is a valid non-null pointer passed by the plugin.
    unsafe { *out = AbiBytes::EMPTY };
    match assets.read(&path) {
        Ok(Some(bytes)) => {
            // SAFETY: as above.
            unsafe { *out = AbiBytes::from_bytes(&bytes) };
            AbiStatus::OK
        }
        Ok(None) => AbiStatus::OK,
        Err(message) => AbiStatus::from_result(Err(message)),
    }
}

extern "C" fn native_assets_materialize(
    handle: *mut c_void,
    path_ptr: *const u8,
    path_len: usize,
    out: *mut AbiString,
) -> AbiStatus {
    let Some(assets) = (unsafe { native_assets_from_handle(handle) }) else {
        return AbiStatus::from_result(Err("missing native assets handle".to_owned()));
    };
    if out.is_null() {
        return AbiStatus::from_result(Err("native assets materialize output pointer is null".to_owned()));
    }
    let path = read_str(path_ptr, path_len);
    // SAFETY: `out` is a valid non-null pointer passed by the plugin.
    unsafe { *out = AbiString::EMPTY };
    match assets.materialize(&path) {
        Ok(Some(materialized)) => {
            let text = materialized.to_string_lossy().into_owned();
            // SAFETY: as above.
            unsafe { *out = AbiString::from_text(&text) };
            AbiStatus::OK
        }
        Ok(None) => AbiStatus::OK,
        Err(message) => AbiStatus::from_result(Err(message)),
    }
}

/// Run a statically linked [`korvid_plugin::Plugin`] registration into a fresh
/// [`HostBuilder`].
pub(crate) fn register_static_plugin<P: korvid_plugin::Plugin + ?Sized>(
    plugin: &P,
    host: HostBuilder,
) -> Result<HostBuilder, String> {
    let mut state = RegistrationState::new(host, None);
    let host_ptr: *mut RegistrationState = &mut state;
    let status = korvid_plugin::register_plugin_ref(plugin, &REGISTER_TABLE, host_ptr.cast::<c_void>());
    state.finish(status)
}

/// One [`korvid_plugin::Plugin`] implementation is a [`HostPlugin`] too, so the
/// generated static host (and `korvid::dev` / `run_tests`) needs no second
/// implementation or adapter type.
impl<P: korvid_plugin::Plugin + ?Sized> HostPlugin for P {
    fn register(&self, host: &mut HostBuilder) -> HostResult {
        let registered = register_static_plugin(self, HostBuilder::new())?;
        host.append_from(registered)
    }
}
