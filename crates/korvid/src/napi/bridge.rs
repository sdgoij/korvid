//! The Node-API 8 bridge: handle scopes, values, properties, functions,
//! errors, references, promises and environment state (ADR 027).
//!
//! Every exported function runs on the realm's thread while a host callback
//! frame is live. Values cross the C boundary as opaque handles into a JS
//! array rooted on the realm's global object, so the collector sees and moves
//! them like any other JS value.

#![allow(unsafe_code)]
#![allow(clippy::missing_safety_doc)]

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_void};
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use slag::{CallbackWindow, ErrorKind, FunctionCall, HostFn, JsError, JsObject, JsValue, PromiseHandles};

use super::abi::*;
use super::loader;

thread_local! {
    static FRAME: Cell<*const Frame> = const { Cell::new(ptr::null()) };
    static LEGACY_MODULE: Cell<*const NapiModule> = const { Cell::new(ptr::null()) };
}

struct Frame {
    call: usize,
    #[allow(dead_code)]
    env: *mut NapiEnv,
}

pub(crate) struct FrameGuard {
    previous: *const Frame,
    frame: *mut Frame,
}

impl FrameGuard {
    pub(crate) fn enter(call: &FunctionCall<'_>, env: *mut NapiEnv) -> Self {
        let frame = Box::into_raw(Box::new(Frame {
            call: call as *const FunctionCall<'_> as usize,
            env,
        }));
        let previous = FRAME.with(|slot| slot.replace(frame));
        Self { previous, frame }
    }
}

impl Drop for FrameGuard {
    fn drop(&mut self) {
        FRAME.with(|slot| slot.set(self.previous));
        unsafe {
            drop(Box::from_raw(self.frame));
        }
    }
}

/// The Slag embedding surface the bridge calls through: [`FunctionCall`] for
/// evaluation/calls and a [`CallbackWindow`] for property and promise
/// operations. The window guard keeps the callback agent published for the
/// lifetime of the bridge call.
struct Api<'a, 'c> {
    call: &'a FunctionCall<'c>,
    window: CallbackWindow,
}

impl<'a, 'c> Api<'a, 'c> {
    fn new(call: &'a FunctionCall<'c>) -> BResult<Self> {
        let token = CallbackWindow::token();
        let Some(window) = CallbackWindow::admit(token) else {
            return status_error(NAPI_GENERIC_FAILURE, "no active callback window");
        };
        Ok(Self { call, window })
    }

    fn this(&self) -> JsValue {
        self.call.this()
    }

    fn length(&self) -> usize {
        self.call.length()
    }

    fn is_construct(&self) -> bool {
        self.call.is_construct()
    }

    fn new_target(&self) -> JsValue {
        self.call.new_target()
    }

    fn arg(&self, index: usize) -> Option<JsValue> {
        self.call.arg(index)
    }

    fn to_string(&self, value: &JsValue) -> Result<String, JsError> {
        self.call.to_string(value)
    }

    fn eval(&self, source: &str) -> Result<JsValue, JsError> {
        self.call.eval(source)
    }

    fn call(&self, function: &JsValue, this: &JsValue, args: &[JsValue]) -> Result<JsValue, JsError> {
        self.call.call(function, this, args)
    }

    fn construct(&self, constructor: &JsValue, args: &[JsValue]) -> Result<JsValue, JsError> {
        self.call.construct(constructor, args)
    }

    fn create_object(&self) -> Result<JsObject, JsError> {
        self.window.create_object()
    }

    fn create_array(&self, values: &[JsValue]) -> Result<JsValue, JsError> {
        self.window.create_array(values)
    }

    fn create_array_with_length(&self, length: u32) -> Result<JsValue, JsError> {
        self.window.create_array_with_length(length)
    }

    fn create_function(&self, name: &str, arity: u32, callback: HostFn) -> Result<JsValue, JsError> {
        self.call.create_function(name, arity, callback)
    }

    fn define_accessor(
        &self,
        target: &JsObject,
        key: &str,
        get: Option<HostFn>,
        set: Option<HostFn>,
    ) -> Result<(), JsError> {
        self.call.define_accessor(target, key, get, set)
    }

    fn set_property(&self, object: JsValue, key: JsValue, value: JsValue) -> Result<(), JsError> {
        self.window.set_property(object, key, value)
    }

    fn get_property(&self, object: JsValue, key: JsValue) -> Result<JsValue, JsError> {
        self.window.get_property(object, key)
    }

    fn own_property_kind(&self, object: JsValue, key: JsValue) -> Result<Option<slag::OwnProperty>, JsError> {
        self.window.own_property_kind(object, key)
    }

    fn has_property(&self, object: JsValue, key: JsValue) -> Result<bool, JsError> {
        self.window.has_property(object, key)
    }

    fn delete_property(&self, object: JsValue, key: JsValue) -> Result<bool, JsError> {
        self.window.delete_property(object, key)
    }

    fn promise_capability(&self) -> Result<PromiseHandles, JsError> {
        self.window.promise_capability()
    }

    fn promise_settle(&self, function: JsValue, value: JsValue) -> Result<bool, JsError> {
        self.window.promise_settle(function, value)
    }
}

pub(crate) fn supported_version() -> Option<u32> {
    super::ensure_linked();
    #[cfg(feature = "napi10")]
    {
        Some(10)
    }
    #[cfg(all(feature = "napi9", not(feature = "napi10")))]
    {
        Some(9)
    }
    #[cfg(all(feature = "napi8", not(any(feature = "napi9", feature = "napi10"))))]
    {
        Some(8)
    }
    #[cfg(not(feature = "napi8"))]
    {
        None
    }
}

/// The legacy `napi_module_register` entry point stores its module here while
/// a library is being loaded; the loader drains it when no
/// `napi_register_module_v1` export exists.
pub(crate) fn take_legacy_module() -> *const NapiModule {
    LEGACY_MODULE.with(|slot| slot.replace(ptr::null()))
}

#[allow(dead_code)]
struct WrapRecord {
    native: *mut c_void,
    finalize: NapiFinalize,
    hint: *mut c_void,
}

#[allow(dead_code)]
struct FinalizerRecord {
    object_id: u64,
    data: *mut c_void,
    finalize: NapiFinalize,
    hint: *mut c_void,
}

struct CleanupHook {
    function: NapiCleanupHook,
    arg: *mut c_void,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RefKind {
    /// Object, function, external or symbol: the reference keeps the value
    /// alive; a weak reference may become inaccessible after collection.
    Weak,
    /// Node-API 10 reference to a non-object value: the value is released when
    /// the reference count reaches zero and cannot be accessed afterwards.
    ReleasedAtZero,
}

pub(crate) struct NapiEnv {
    pub(crate) id: u32,
    last_error: Option<CString>,
    last_error_info: NapiExtendedErrorInfo,
    pub(crate) pending_exception: Option<JsError>,
    instance_data: *mut c_void,
    instance_finalize: NapiFinalize,
    instance_hint: *mut c_void,
    cleanup_hooks: Vec<CleanupHook>,
    pub(crate) next_handle: usize,
    pub(crate) scope_starts: Vec<usize>,
    ref_counts: Vec<u32>,
    ref_kinds: Vec<RefKind>,
    next_ref: usize,
    /// `globalThis.__korvid_napi_handles[id]` / `__korvid_napi_refs[id]`, kept
    /// as raw handles on the traced globals. Reaching them through a cached
    /// value instead of an `eval` per handle keeps handle operations from
    /// running a script boundary (which can collect and reap values a bridge
    /// call is still holding in Rust locals).
    handles: JsValue,
    refs: JsValue,
    wraps: HashMap<u64, WrapRecord>,
    finalizers: Vec<FinalizerRecord>,
    externals: HashMap<u64, *mut c_void>,
    type_tags: HashMap<u64, NapiTypeTag>,
    external_memory: i64,
    /// The highest requested Node-API version among addons loaded into this
    /// realm (legacy/low requests clamp to 8). Per-reference and
    /// per-threadsafe-function behaviour captures the version at creation.
    requested_version: u32,
    /// Every loaded addon's `file://` URL; `module_file_name` indexes the most
    /// recent one, returned by `node_api_get_module_file_name`.
    #[allow(dead_code)]
    module_file_names: Vec<CString>,
    #[allow(dead_code)]
    module_file_name: Option<usize>,
    async_cleanup_hooks: Vec<*mut AsyncCleanupHook>,
    tearing_down: AtomicBool,
    pub(crate) libraries: Vec<libloading::Library>,
}

pub(crate) enum BridgeError {
    Status(i32, String),
    Exception(JsError),
}

impl BridgeError {
    fn into_status(self, env: *mut NapiEnv) -> i32 {
        match self {
            BridgeError::Status(status, message) => {
                unsafe {
                    set_last_error(env, status, message);
                }
                status
            }
            BridgeError::Exception(error) => {
                unsafe {
                    (*env).pending_exception = Some(error);
                }
                NAPI_PENDING_EXCEPTION
            }
        }
    }

    fn into_js_error(self, env: *mut NapiEnv) -> JsError {
        match self {
            BridgeError::Status(status, message) => {
                if !env.is_null() {
                    unsafe {
                        set_last_error(env, status, message.clone());
                    }
                }
                JsError::new(ErrorKind::Error, message)
            }
            BridgeError::Exception(error) => error,
        }
    }
}

type BResult<T> = Result<T, BridgeError>;

unsafe fn set_last_error(env: *mut NapiEnv, status: i32, message: impl Into<String>) {
    let env = unsafe { &mut *env };
    let message = message.into().replace('\0', "");
    env.last_error = CString::new(message).ok();
    env.last_error_info = NapiExtendedErrorInfo {
        error_message: env.last_error.as_ref().map_or(ptr::null(), |error| error.as_ptr()),
        engine_reserved: ptr::null_mut(),
        engine_error_code: 0,
        error_code: status,
    };
}

fn status_error<T>(status: i32, message: impl Into<String>) -> BResult<T> {
    Err(BridgeError::Status(status, message.into()))
}

fn with_env<R>(env: NapiEnvPtr, f: impl FnOnce(&Api<'_, '_>, *mut NapiEnv) -> BResult<R>) -> Result<R, i32> {
    if env.is_null() {
        return Err(NAPI_INVALID_ARG);
    }
    let env_ptr = env as *mut NapiEnv;
    let frame = FRAME.with(|slot| slot.get());
    if frame.is_null() {
        unsafe {
            set_last_error(
                env_ptr,
                NAPI_GENERIC_FAILURE,
                "Node-API call outside an active callback frame",
            );
        }
        return Err(NAPI_GENERIC_FAILURE);
    }
    let call_ptr = unsafe { (*frame).call } as *const FunctionCall<'static>;
    let call: &FunctionCall<'static> = unsafe { &*call_ptr };
    let _window_guard = call.enter_callback_window();
    let api = match Api::new(call) {
        Ok(api) => api,
        Err(error) => return Err(error.into_status(env_ptr)),
    };
    match f(&api, env_ptr) {
        Ok(value) => Ok(value),
        Err(error) => Err(error.into_status(env_ptr)),
    }
}

fn status<T>(result: Result<T, i32>) -> i32 {
    match result {
        Ok(_) => NAPI_OK,
        Err(error) => error,
    }
}

fn env_id(env: *mut NapiEnv) -> u32 {
    unsafe { (*env).id }
}

fn eval_js(call: &Api<'_, '_>, env: *mut NapiEnv, expression: &str) -> BResult<JsValue> {
    let id = env_id(env);
    let source = format!(
        "(() => {{ const __h = (globalThis.__korvid_napi_handles[{id}] ??= []); const __r = (globalThis.__korvid_napi_refs[{id}] ??= []); return ({expression}); }})()"
    );
    call.eval(&source).map_err(BridgeError::Exception)
}

fn handles_array(env: *mut NapiEnv) -> JsValue {
    unsafe { (*env).handles.clone() }
}

fn refs_array(env: *mut NapiEnv) -> JsValue {
    unsafe { (*env).refs.clone() }
}

fn slot_to_handle(slot: usize) -> NapiValue {
    (slot + 1) as NapiValue
}

fn handle_slot(handle: NapiValue) -> BResult<usize> {
    if handle.is_null() {
        return status_error(NAPI_INVALID_ARG, "napi_value is null");
    }
    Ok(handle as usize - 1)
}

fn store_handle(call: &Api<'_, '_>, env: *mut NapiEnv, value: JsValue) -> BResult<NapiValue> {
    let slot = unsafe { (*env).next_handle };
    let array = handles_array(env);
    call.set_property(array, JsValue::string(slot.to_string()), value)
        .map_err(BridgeError::Exception)?;
    unsafe {
        (*env).next_handle = slot + 1;
    }
    Ok(slot_to_handle(slot))
}

fn load_handle(call: &Api<'_, '_>, env: *mut NapiEnv, handle: NapiValue) -> BResult<JsValue> {
    let slot = handle_slot(handle)?;
    let array = handles_array(env);
    call.get_property(array, JsValue::string(slot.to_string()))
        .map_err(BridgeError::Exception)
}

fn store_out(call: &Api<'_, '_>, env: *mut NapiEnv, out: *mut NapiValue, value: JsValue) -> BResult<()> {
    if out.is_null() {
        return status_error(NAPI_INVALID_ARG, "result pointer is null");
    }
    let handle = store_handle(call, env, value)?;
    unsafe {
        *out = handle;
    }
    Ok(())
}

fn store_bool_out(out: *mut bool, value: bool) -> BResult<()> {
    if out.is_null() {
        return status_error(NAPI_INVALID_ARG, "result pointer is null");
    }
    unsafe {
        *out = value;
    }
    Ok(())
}

fn truncate_handles(call: &Api<'_, '_>, env: *mut NapiEnv, start: usize) -> BResult<()> {
    let array = handles_array(env);
    call.set_property(array, JsValue::string("length"), JsValue::number(start as f64))
        .map_err(BridgeError::Exception)?;
    unsafe {
        (*env).next_handle = start;
    }
    Ok(())
}

fn store_ref_slot(call: &Api<'_, '_>, env: *mut NapiEnv, slot: usize, value: JsValue) -> BResult<()> {
    let array = refs_array(env);
    call.set_property(array, JsValue::string(slot.to_string()), value)
        .map_err(BridgeError::Exception)
}

fn load_ref_slot(call: &Api<'_, '_>, env: *mut NapiEnv, slot: usize) -> BResult<JsValue> {
    let array = refs_array(env);
    call.get_property(array, JsValue::string(slot.to_string()))
        .map_err(BridgeError::Exception)
}

pub(crate) fn create_env(call: &FunctionCall<'_>) -> BResult<*mut NapiEnv> {
    super::ensure_linked();
    static NEXT_ENV: AtomicU32 = AtomicU32::new(1);
    let _window_guard = call.enter_callback_window();
    let api = Api::new(call)?;
    let id = NEXT_ENV.fetch_add(1, Ordering::Relaxed);
    let source = format!(
        "(() => {{ globalThis.__korvid_napi_handles ??= {{}}; globalThis.__korvid_napi_handles[{id}] = []; globalThis.__korvid_napi_refs ??= {{}}; globalThis.__korvid_napi_refs[{id}] = []; }})()"
    );
    api.eval(&source).map_err(BridgeError::Exception)?;
    let handles = api
        .eval(&format!("globalThis.__korvid_napi_handles[{id}]"))
        .map_err(BridgeError::Exception)?;
    let refs = api
        .eval(&format!("globalThis.__korvid_napi_refs[{id}]"))
        .map_err(BridgeError::Exception)?;
    let env = Box::new(NapiEnv {
        id,
        last_error: None,
        last_error_info: NapiExtendedErrorInfo {
            error_message: ptr::null(),
            engine_reserved: ptr::null_mut(),
            engine_error_code: 0,
            error_code: NAPI_OK,
        },
        pending_exception: None,
        instance_data: ptr::null_mut(),
        instance_finalize: None,
        instance_hint: ptr::null_mut(),
        cleanup_hooks: Vec::new(),
        next_handle: 0,
        scope_starts: vec![0],
        ref_counts: Vec::new(),
        ref_kinds: Vec::new(),
        next_ref: 0,
        handles,
        refs,
        wraps: HashMap::new(),
        finalizers: Vec::new(),
        externals: HashMap::new(),
        type_tags: HashMap::new(),
        external_memory: 0,
        requested_version: 8,
        module_file_names: Vec::new(),
        module_file_name: None,
        async_cleanup_hooks: Vec::new(),
        tearing_down: AtomicBool::new(false),
        libraries: Vec::new(),
    });
    Ok(Box::into_raw(env))
}

pub(crate) fn enter_root_scope(env: *mut NapiEnv) -> usize {
    unsafe {
        let start = (*env).next_handle;
        (*env).scope_starts.push(start);
        start
    }
}

fn leave_scope(call: &Api<'_, '_>, env: *mut NapiEnv, start: usize) {
    let _ = truncate_handles(call, env, start);
    unsafe {
        let env = &mut *env;
        if env.scope_starts.len() > 1 {
            env.scope_starts.pop();
        }
    }
}

/// Load an addon for `path` with `exports` as its initial exports object.
pub(crate) fn load_and_register(
    call: &FunctionCall<'_>,
    env: *mut NapiEnv,
    path: &std::path::Path,
) -> BResult<JsValue> {
    let _guard = FrameGuard::enter(call, env);
    let _window_guard = call.enter_callback_window();
    let api = Api::new(call)?;
    let exports = api.create_object().map_err(BridgeError::Exception)?.as_value();
    let exports_handle = store_handle(&api, env, exports.clone())?;
    let result =
        loader::load_addon(env, path, exports_handle).map_err(|(status, message)| BridgeError::Status(status, message));
    match result {
        Ok(handle) => {
            if unsafe { (*env).pending_exception.is_some() } {
                let error = unsafe { (*env).pending_exception.take() };
                return Err(BridgeError::Exception(match error {
                    Some(error) => error,
                    None => JsError::new(ErrorKind::Error, "Node-API addon threw".to_owned()),
                }));
            }
            if handle.is_null() {
                Ok(exports)
            } else {
                load_handle(&api, env, handle)
            }
        }
        Err(error) => Err(error),
    }
}

/// Create (or reuse) the realm's `napi_env` and load `path` through the
/// Node-API bridge, returning the addon's exports object.
pub(crate) fn load_addon_module(
    call: &FunctionCall<'_>,
    env_slot: &mut Option<usize>,
    path: &std::path::Path,
) -> Result<JsValue, JsError> {
    let env = match *env_slot {
        Some(pointer) => pointer as *mut NapiEnv,
        None => match create_env(call) {
            Ok(pointer) => {
                *env_slot = Some(pointer as usize);
                pointer
            }
            Err(error) => return Err(error.into_js_error(ptr::null_mut())),
        },
    };
    match load_and_register(call, env, path) {
        Ok(value) => Ok(value),
        Err(error) => Err(error.into_js_error(env)),
    }
}

/// Look up a loaded library in the env's keep-alive list.
pub(crate) fn keep_library(env: *mut NapiEnv, library: libloading::Library) {
    unsafe {
        (*env).libraries.push(library);
    }
}

/// Record the addon's requested Node-API version and `file://` module path on
/// the realm's environment before its register function runs (ADR 027,
/// docs/napi-9-10.md).
pub(crate) fn configure_addon(env: *mut NapiEnv, path: &Path, requested_version: i32) -> Result<(), (i32, String)> {
    let url = url::Url::from_file_path(path).map_err(|()| {
        (
            NAPI_GENERIC_FAILURE,
            format!("addon path `{}` is not an absolute file path", path.display()),
        )
    })?;
    let file_name = CString::new(url.as_str()).map_err(|_| {
        (
            NAPI_GENERIC_FAILURE,
            format!("addon path `{}` contains an interior nul byte", path.display()),
        )
    })?;
    unsafe {
        let env = &mut *env;
        env.requested_version = env.requested_version.max(requested_version.max(8) as u32);
        env.module_file_names.push(file_name);
        env.module_file_name = Some(env.module_file_names.len() - 1);
    }
    Ok(())
}

/// Called by the generated stubs for Node-API functions this bridge does not
/// implement yet: record a named last error and fail the call.
#[allow(dead_code)]
pub(crate) unsafe fn unsupported_export(name: &'static str) -> i32 {
    let frame = FRAME.with(|slot| slot.get());
    let env = if frame.is_null() {
        ptr::null_mut()
    } else {
        unsafe { (*frame).env }
    };
    let message = format!("{name} is not implemented in this Node-API bridge");
    if !env.is_null() {
        unsafe {
            set_last_error(env, NAPI_GENERIC_FAILURE, message);
        }
    }
    NAPI_GENERIC_FAILURE
}

unsafe fn read_bytes(ptr: *const c_char, length: usize) -> Option<Vec<u8>> {
    if ptr.is_null() {
        return None;
    }
    if length == NAPI_AUTO_LENGTH {
        Some(unsafe { CStr::from_ptr(ptr) }.to_bytes().to_vec())
    } else {
        Some(unsafe { std::slice::from_raw_parts(ptr as *const u8, length) }.to_vec())
    }
}

unsafe fn read_utf8(ptr: *const c_char, length: usize) -> Option<String> {
    unsafe { read_bytes(ptr, length) }.map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

fn latin1_string(str: *const c_char, length: usize) -> BResult<JsValue> {
    let Some(bytes) = (unsafe { read_bytes(str, length) }) else {
        return status_error(NAPI_INVALID_ARG, "string pointer is null");
    };
    let text: String = bytes.iter().map(|byte| char::from(*byte)).collect();
    Ok(JsValue::string(text))
}

unsafe fn read_utf16_units(str: *const u16, length: usize) -> Option<Vec<u16>> {
    if str.is_null() {
        return None;
    }
    if length == NAPI_AUTO_LENGTH {
        let mut units = Vec::new();
        let mut cursor = str;
        unsafe {
            while *cursor != 0 {
                units.push(*cursor);
                cursor = cursor.add(1);
            }
        }
        Some(units)
    } else {
        Some(unsafe { std::slice::from_raw_parts(str, length).to_vec() })
    }
}

fn utf16_string(str: *const u16, length: usize) -> BResult<JsValue> {
    let Some(units) = (unsafe { read_utf16_units(str, length) }) else {
        return status_error(NAPI_INVALID_ARG, "string pointer is null");
    };
    Ok(JsValue::string(String::from_utf16_lossy(&units)))
}

unsafe fn to_string_value(call: &Api<'_, '_>, env: *mut NapiEnv, handle: NapiValue) -> BResult<String> {
    let value = load_handle(call, env, handle)?;
    call.to_string(&value).map_err(BridgeError::Exception)
}

unsafe fn make_error(
    call: &Api<'_, '_>,
    env: *mut NapiEnv,
    kind: &str,
    code: Option<String>,
    message: &str,
) -> BResult<JsValue> {
    let message = serde_json::to_string(message).unwrap_or_else(|_| "\"\"".to_owned());
    let source = match code {
        Some(code) => {
            let code = serde_json::to_string(&code).unwrap_or_else(|_| "\"\"".to_owned());
            format!("(() => {{ const error = new {kind}({message}); error.code = {code}; return error; }})()")
        }
        None => format!("new {kind}({message})"),
    };
    eval_js(call, env, &source)
}

unsafe fn set_pending_error(env: *mut NapiEnv, value: JsValue, message: String) {
    let error = JsError::new(ErrorKind::Error, message).with_value(value.into_value());
    unsafe {
        (*env).pending_exception = Some(error);
    }
}

unsafe fn callback_function(
    env: *mut NapiEnv,
    callback: Option<unsafe extern "C" fn(NapiEnvPtr, NapiCallbackInfo) -> NapiValue>,
    data: *mut c_void,
) -> BResult<slag::HostFn> {
    let Some(callback) = callback else {
        return status_error(NAPI_INVALID_ARG, "napi_callback is null");
    };
    let env = env as usize;
    Ok(Box::new(
        move |inner_call: &FunctionCall<'_>| -> Result<JsValue, JsError> {
            let env_ptr = env as *mut NapiEnv;
            let _frame = FrameGuard::enter(inner_call, env_ptr);
            let _window_guard = inner_call.enter_callback_window();
            let api = Api::new(inner_call).map_err(|error| error.into_js_error(env_ptr))?;
            let start = enter_root_scope(env_ptr);
            let result = (|| -> Result<JsValue, JsError> {
                let this_handle =
                    store_handle(&api, env_ptr, api.this()).map_err(|error| error.into_js_error(env_ptr))?;
                let mut args = Vec::with_capacity(api.length());
                for index in 0..api.length() {
                    let value = api.arg(index).unwrap_or_else(JsValue::undefined);
                    args.push(store_handle(&api, env_ptr, value).map_err(|error| error.into_js_error(env_ptr))?);
                }
                let new_target = if api.is_construct() {
                    Some(store_handle(&api, env_ptr, api.new_target()).map_err(|error| error.into_js_error(env_ptr))?)
                } else {
                    None
                };
                let mut info = CallbackInfo {
                    this_handle,
                    args,
                    data,
                    new_target,
                };
                let result_handle =
                    unsafe { callback(env_ptr as NapiEnvPtr, (&mut info as *mut CallbackInfo).cast::<c_void>()) };
                if let Some(error) = unsafe { (*env_ptr).pending_exception.take() } {
                    return Err(error);
                }
                if result_handle.is_null() {
                    return Ok(JsValue::undefined());
                }
                load_handle(&api, env_ptr, result_handle).map_err(|error| error.into_js_error(env_ptr))
            })();
            leave_scope(&api, env_ptr, start);
            result
        },
    ))
}

struct CallbackInfo {
    this_handle: NapiValue,
    args: Vec<NapiValue>,
    data: *mut c_void,
    new_target: Option<NapiValue>,
}

// ---------------------------------------------------------------------------
// Errors, values, primitives
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_last_error_info(env: NapiEnvPtr, result: *mut *const NapiExtendedErrorInfo) -> i32 {
    if env.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    let env_ptr = env as *mut NapiEnv;
    unsafe {
        set_last_error(env_ptr, NAPI_OK, "");
        *result = &raw const (*env_ptr).last_error_info;
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_undefined(env: NapiEnvPtr, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        store_out(call, env, result, JsValue::undefined())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_null(env: NapiEnvPtr, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| store_out(call, env, result, JsValue::null())))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_boolean(env: NapiEnvPtr, value: bool, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        store_out(call, env, result, JsValue::boolean(value))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_global(env: NapiEnvPtr, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = eval_js(call, env, "globalThis")?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_object(env: NapiEnvPtr, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = call.create_object().map_err(BridgeError::Exception)?.as_value();
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_array(env: NapiEnvPtr, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = call.create_array(&[]).map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_array_with_length(env: NapiEnvPtr, length: usize, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let length = u32::try_from(length)
            .map_err(|_| BridgeError::Status(NAPI_INVALID_ARG, "array length out of range".to_owned()))?;
        let value = call.create_array_with_length(length).map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_int32(env: NapiEnvPtr, value: i32, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        store_out(call, env, result, JsValue::number(f64::from(value)))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_uint32(env: NapiEnvPtr, value: u32, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        store_out(call, env, result, JsValue::number(f64::from(value)))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_int64(env: NapiEnvPtr, value: i64, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        store_out(call, env, result, JsValue::number(value as f64))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_double(env: NapiEnvPtr, value: f64, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        store_out(call, env, result, JsValue::number(value))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_utf8(
    env: NapiEnvPtr,
    str: *const c_char,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let Some(text) = (unsafe { read_utf8(str, length) }) else {
            return status_error(NAPI_INVALID_ARG, "string pointer is null");
        };
        store_out(call, env, result, JsValue::string(text))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_latin1(
    env: NapiEnvPtr,
    str: *const c_char,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = latin1_string(str, length)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_string_utf16(
    env: NapiEnvPtr,
    str: *const u16,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = utf16_string(str, length)?;
        store_out(call, env, result, value)
    }))
}

#[cfg(feature = "napi10")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_latin1(
    env: NapiEnvPtr,
    str: *const c_char,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    unsafe { napi_create_string_latin1(env, str, length, result) }
}

#[cfg(feature = "napi10")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_utf8(
    env: NapiEnvPtr,
    str: *const c_char,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    unsafe { napi_create_string_utf8(env, str, length, result) }
}

#[cfg(feature = "napi10")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_property_key_utf16(
    env: NapiEnvPtr,
    str: *const u16,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    unsafe { napi_create_string_utf16(env, str, length, result) }
}

#[cfg(feature = "napi10")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_string_latin1(
    env: NapiEnvPtr,
    str: *mut c_char,
    length: usize,
    finalize_callback: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiValue,
    copied: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = latin1_string(str as *const c_char, length)?;
        if !copied.is_null() {
            unsafe {
                *copied = true;
            }
        }
        if let Some(finalize) = finalize_callback {
            unsafe {
                finalize(env as NapiEnvPtr, str.cast::<c_void>(), finalize_hint);
            }
        }
        store_out(call, env, result, value)
    }))
}

#[cfg(feature = "napi10")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_external_string_utf16(
    env: NapiEnvPtr,
    str: *mut u16,
    length: usize,
    finalize_callback: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiValue,
    copied: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = utf16_string(str as *const u16, length)?;
        if !copied.is_null() {
            unsafe {
                *copied = true;
            }
        }
        if let Some(finalize) = finalize_callback {
            unsafe {
                finalize(env as NapiEnvPtr, str.cast::<c_void>(), finalize_hint);
            }
        }
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_int64(env: NapiEnvPtr, value: i64, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = eval_js(call, env, &format!("{value}n"))?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_uint64(env: NapiEnvPtr, value: u64, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = eval_js(call, env, &format!("{value}n"))?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_function(
    env: NapiEnvPtr,
    utf8name: *const c_char,
    length: usize,
    callback: NapiCallback,
    data: *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let name = unsafe { read_utf8(utf8name, length) }.unwrap_or_else(|| "anonymous".to_owned());
        let arity = if length == NAPI_AUTO_LENGTH {
            name.len() as u32
        } else {
            u32::try_from(length).unwrap_or(0)
        };
        let function = unsafe { callback_function(env, callback, data) }?;
        let value = call
            .create_function(&name, arity, function)
            .map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

unsafe fn create_error_common(
    env: NapiEnvPtr,
    code: NapiValue,
    message: NapiValue,
    result: *mut NapiValue,
    kind: &str,
) -> i32 {
    status(with_env(env, |call, env| {
        let code = if code.is_null() {
            None
        } else {
            Some(unsafe { to_string_value(call, env, code) }?)
        };
        let message = if message.is_null() {
            String::new()
        } else {
            unsafe { to_string_value(call, env, message) }?
        };
        let error = unsafe { make_error(call, env, kind, code, &message) }?;
        store_out(call, env, result, error)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_error(
    env: NapiEnvPtr,
    code: NapiValue,
    msg: NapiValue,
    result: *mut NapiValue,
) -> i32 {
    unsafe { create_error_common(env, code, msg, result, "Error") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_type_error(
    env: NapiEnvPtr,
    code: NapiValue,
    msg: NapiValue,
    result: *mut NapiValue,
) -> i32 {
    unsafe { create_error_common(env, code, msg, result, "TypeError") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_range_error(
    env: NapiEnvPtr,
    code: NapiValue,
    msg: NapiValue,
    result: *mut NapiValue,
) -> i32 {
    unsafe { create_error_common(env, code, msg, result, "RangeError") }
}

#[cfg(feature = "napi9")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_syntax_error(
    env: NapiEnvPtr,
    code: NapiValue,
    msg: NapiValue,
    result: *mut NapiValue,
) -> i32 {
    unsafe { create_error_common(env, code, msg, result, "SyntaxError") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_typeof(env: NapiEnvPtr, value: NapiValue, result: *mut i32) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let external = value
            .as_object()
            .is_some_and(|object| unsafe { (*env).externals.contains_key(&object.id()) });
        let kind = if value.is_undefined() {
            NAPI_UNDEFINED
        } else if value.is_null() {
            NAPI_NULL
        } else if value.is_boolean() {
            NAPI_BOOLEAN
        } else if value.is_number() {
            NAPI_NUMBER
        } else if value.is_string() {
            NAPI_STRING
        } else if value.is_big_int() {
            NAPI_BIGINT
        } else if external {
            NAPI_EXTERNAL
        } else if value.is_callable() {
            NAPI_FUNCTION
        } else if value.is_object() {
            NAPI_OBJECT
        } else if value.type_name() == "symbol" {
            NAPI_SYMBOL
        } else {
            return status_error(
                NAPI_GENERIC_FAILURE,
                format!("unsupported value type `{}`", value.type_name()),
            );
        };
        unsafe {
            *result = kind;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bool(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, value)?;
        let Some(boolean) = value.as_boolean() else {
            return status_error(NAPI_BOOLEAN_EXPECTED, "value is not a boolean");
        };
        store_bool_out(result, boolean)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_int32(env: NapiEnvPtr, value: NapiValue, result: *mut i32) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(number) = value.as_number() else {
            return status_error(NAPI_NUMBER_EXPECTED, "value is not a number");
        };
        unsafe {
            *result = number as i32;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_uint32(env: NapiEnvPtr, value: NapiValue, result: *mut u32) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(number) = value.as_number() else {
            return status_error(NAPI_NUMBER_EXPECTED, "value is not a number");
        };
        unsafe {
            *result = number as u32;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_int64(env: NapiEnvPtr, value: NapiValue, result: *mut i64) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(number) = value.as_number() else {
            return status_error(NAPI_NUMBER_EXPECTED, "value is not a number");
        };
        unsafe {
            *result = number as i64;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_double(env: NapiEnvPtr, value: NapiValue, result: *mut f64) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(number) = value.as_number() else {
            return status_error(NAPI_NUMBER_EXPECTED, "value is not a number");
        };
        unsafe {
            *result = number;
        }
        Ok(())
    }))
}

fn write_string_out(bytes: &[u8], buf: *mut c_char, bufsize: usize, result: *mut usize) -> BResult<()> {
    if !result.is_null() {
        unsafe {
            *result = bytes.len();
        }
    }
    if buf.is_null() || bufsize == 0 {
        return Ok(());
    }
    let copy_len = bytes.len().min(bufsize - 1);
    unsafe {
        ptr::copy_nonoverlapping(bytes.as_ptr(), buf.cast::<u8>(), copy_len);
        *buf.add(copy_len) = 0;
        if !result.is_null() {
            *result = copy_len;
        }
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_utf8(
    env: NapiEnvPtr,
    value: NapiValue,
    buf: *mut c_char,
    bufsize: usize,
    result: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, value)?;
        let Some(text) = value.as_string() else {
            return status_error(NAPI_STRING_EXPECTED, "value is not a string");
        };
        // Node's length query returns the byte length, not the UTF-16 length.
        write_string_out(text.as_bytes(), buf, bufsize, result)
    }))
}

fn write_utf16_out(units: &[u16], buf: *mut u16, bufsize: usize, result: *mut usize) -> BResult<()> {
    if !result.is_null() {
        unsafe {
            *result = units.len();
        }
    }
    if buf.is_null() || bufsize == 0 {
        return Ok(());
    }
    let copy_len = units.len().min(bufsize - 1);
    unsafe {
        ptr::copy_nonoverlapping(units.as_ptr(), buf, copy_len);
        *buf.add(copy_len) = 0;
        if !result.is_null() {
            *result = copy_len;
        }
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_utf16(
    env: NapiEnvPtr,
    value: NapiValue,
    buf: *mut u16,
    bufsize: usize,
    result: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, value)?;
        let Some(text) = value.as_string() else {
            return status_error(NAPI_STRING_EXPECTED, "value is not a string");
        };
        let units: Vec<u16> = text.encode_utf16().collect();
        write_utf16_out(&units, buf, bufsize, result)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_symbol(env: NapiEnvPtr, description: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let symbol = if description.is_null() {
            eval_js(call, env, "Symbol()")?
        } else {
            let slot = handle_slot(description)?;
            let handle = load_handle(call, env, description)?;
            if !handle.is_string() {
                return status_error(NAPI_STRING_EXPECTED, "symbol description is not a string");
            }
            eval_js(call, env, &format!("Symbol(__h[{slot}])"))?
        };
        store_out(call, env, result, symbol)
    }))
}

#[cfg(feature = "napi9")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_symbol_for(
    env: NapiEnvPtr,
    utf8description: *const c_char,
    length: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let Some(description) = (unsafe { read_utf8(utf8description, length) }) else {
            return status_error(NAPI_INVALID_ARG, "symbol description is null");
        };
        let literal = serde_json::to_string(&description).unwrap_or_else(|_| "\"\"".to_owned());
        let symbol = eval_js(call, env, &format!("Symbol.for({literal})"))?;
        store_out(call, env, result, symbol)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_string_latin1(
    env: NapiEnvPtr,
    value: NapiValue,
    buf: *mut c_char,
    bufsize: usize,
    result: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, value)?;
        let Some(text) = value.as_string() else {
            return status_error(NAPI_STRING_EXPECTED, "value is not a string");
        };
        let bytes: Vec<u8> = text
            .chars()
            .map(|character| {
                let code = u32::from(character);
                if code <= 0xFF { code as u8 } else { b'?' }
            })
            .collect();
        write_string_out(&bytes, buf, bufsize, result)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_int64(
    env: NapiEnvPtr,
    value: NapiValue,
    result: *mut i64,
    lossless: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let slot = handle_slot(value)?;
        let value = load_handle(call, env, value)?;
        if !value.is_big_int() {
            return status_error(NAPI_BIGINT_EXPECTED, "value is not a bigint");
        }
        let text = eval_js(call, env, &format!("BigInt.asIntN(64, __h[{slot}]).toString()"))?;
        let text = text.as_string().unwrap_or_default();
        let Ok(converted) = text.parse::<i64>() else {
            return status_error(NAPI_GENERIC_FAILURE, "bigint is out of range");
        };
        if !lossless.is_null() {
            let exact = eval_js(call, env, &format!("BigInt.asIntN(64, __h[{slot}]) === __h[{slot}]"))?;
            unsafe {
                *lossless = exact.as_boolean().unwrap_or(false);
            }
        }
        unsafe {
            *result = converted;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_uint64(
    env: NapiEnvPtr,
    value: NapiValue,
    result: *mut u64,
    lossless: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let slot = handle_slot(value)?;
        let value = load_handle(call, env, value)?;
        if !value.is_big_int() {
            return status_error(NAPI_BIGINT_EXPECTED, "value is not a bigint");
        }
        let text = eval_js(call, env, &format!("BigInt.asUintN(64, __h[{slot}]).toString()"))?;
        let text = text.as_string().unwrap_or_default();
        let Ok(converted) = text.parse::<u64>() else {
            return status_error(NAPI_GENERIC_FAILURE, "bigint is out of range");
        };
        if !lossless.is_null() {
            let exact = eval_js(call, env, &format!("BigInt.asUintN(64, __h[{slot}]) === __h[{slot}]"))?;
            unsafe {
                *lossless = exact.as_boolean().unwrap_or(false);
            }
        }
        unsafe {
            *result = converted;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_bigint_words(
    env: NapiEnvPtr,
    sign_bit: i32,
    word_count: usize,
    words: *const u64,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        if sign_bit != 0 && sign_bit != 1 {
            return status_error(NAPI_INVALID_ARG, "sign_bit must be 0 or 1");
        }
        if words.is_null() && word_count > 0 {
            return status_error(NAPI_INVALID_ARG, "words pointer is null");
        }
        let slices = if word_count == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(words, word_count) }
        };
        let mut hex = String::with_capacity(word_count * 16);
        for word in slices.iter().rev() {
            hex.push_str(&format!("{word:016x}"));
        }
        let hex = hex.trim_start_matches('0');
        let literal = if hex.is_empty() {
            "0n".to_owned()
        } else if sign_bit == 0 {
            format!("BigInt(\"0x{hex}\")")
        } else {
            format!("-BigInt(\"0x{hex}\")")
        };
        let value = eval_js(call, env, &literal)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_bigint_words(
    env: NapiEnvPtr,
    value: NapiValue,
    sign_bit: *mut i32,
    word_count: *mut usize,
    words: *mut u64,
) -> i32 {
    status(with_env(env, |call, env| {
        if word_count.is_null() {
            return status_error(NAPI_INVALID_ARG, "word_count pointer is null");
        }
        let slot = handle_slot(value)?;
        let handle = load_handle(call, env, value)?;
        if !handle.is_big_int() {
            return status_error(NAPI_BIGINT_EXPECTED, "value is not a bigint");
        }
        let sign = eval_js(call, env, &format!("__h[{slot}] < 0n"))?;
        let negative = sign.as_boolean().unwrap_or(false);
        let magnitude = eval_js(
            call,
            env,
            &format!("(__h[{slot}] < 0n ? -__h[{slot}] : __h[{slot}]).toString(16)"),
        )?;
        let hex = magnitude.as_string().unwrap_or_else(|| "0".to_owned());
        let hex = hex.trim_start_matches('0');
        let mut required_words: Vec<u64> = Vec::new();
        if !hex.is_empty() {
            let mut padded = String::new();
            let remainder = hex.len() % 16;
            if remainder != 0 {
                padded.extend(std::iter::repeat_n('0', 16 - remainder));
            }
            padded.push_str(hex);
            for chunk in padded.as_bytes().chunks(16).rev() {
                let chunk = std::str::from_utf8(chunk).unwrap_or("0");
                required_words.push(u64::from_str_radix(chunk, 16).unwrap_or(0));
            }
        }
        if required_words.is_empty() {
            required_words.push(0);
        }
        if !sign_bit.is_null() {
            unsafe {
                *sign_bit = i32::from(negative);
            }
        }
        let capacity = unsafe { *word_count };
        if !words.is_null() {
            let to_write = capacity.min(required_words.len());
            for (index, word) in required_words.iter().take(to_write).enumerate() {
                unsafe {
                    *words.add(index) = *word;
                }
            }
        }
        unsafe {
            *word_count = required_words.len();
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_string(env: NapiEnvPtr, value: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let coerced = eval_js(call, env, &format!("String(__h[{slot}])"))?;
        store_out(call, env, result, coerced)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_number(env: NapiEnvPtr, value: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let coerced = eval_js(call, env, &format!("Number(__h[{slot}])"))?;
        store_out(call, env, result, coerced)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_bool(env: NapiEnvPtr, value: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let coerced = eval_js(call, env, &format!("Boolean(__h[{slot}])"))?;
        store_out(call, env, result, coerced)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_coerce_to_object(env: NapiEnvPtr, value: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let coerced = eval_js(call, env, &format!("Object(__h[{slot}])"))?;
        store_out(call, env, result, coerced)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_strict_equals(env: NapiEnvPtr, lhs: NapiValue, rhs: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let left = handle_slot(lhs)?;
        let right = handle_slot(rhs)?;
        let equal = eval_js(call, env, &format!("__h[{left}] === __h[{right}]"))?;
        store_bool_out(result, equal.as_boolean().unwrap_or(false))
    }))
}

// ---------------------------------------------------------------------------
// Objects, properties, arrays
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_property(
    env: NapiEnvPtr,
    object: NapiValue,
    key: NapiValue,
    value: NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let key = load_handle(call, env, key)?;
        let value = load_handle(call, env, value)?;
        call.set_property(object, key, value).map_err(BridgeError::Exception)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_property(
    env: NapiEnvPtr,
    object: NapiValue,
    key: NapiValue,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let key = load_handle(call, env, key)?;
        let value = call.get_property(object, key).map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_property(
    env: NapiEnvPtr,
    object: NapiValue,
    key: NapiValue,
    result: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let key = load_handle(call, env, key)?;
        let value = call.has_property(object, key).map_err(BridgeError::Exception)?;
        store_bool_out(result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_own_property(
    env: NapiEnvPtr,
    object: NapiValue,
    key: NapiValue,
    result: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let object = load_handle(call, env, object)?;
        if !object.is_object() {
            return status_error(NAPI_OBJECT_EXPECTED, "value is not an object");
        }
        let key = load_handle(call, env, key)?;
        let own = call
            .own_property_kind(object, key)
            .map_err(BridgeError::Exception)?
            .is_some();
        store_bool_out(result, own)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_instanceof(
    env: NapiEnvPtr,
    object: NapiValue,
    constructor: NapiValue,
    result: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let object_slot = handle_slot(object)?;
        let object_value = load_handle(call, env, object)?;
        if !object_value.is_object() {
            return status_error(NAPI_OBJECT_EXPECTED, "value is not an object");
        }
        let constructor_slot = handle_slot(constructor)?;
        let constructor_value = load_handle(call, env, constructor)?;
        if !constructor_value.is_callable() {
            return status_error(NAPI_FUNCTION_EXPECTED, "constructor is not a function");
        }
        let instance = eval_js(
            call,
            env,
            &format!("__h[{object_slot}] instanceof __h[{constructor_slot}]"),
        )?;
        store_bool_out(result, instance.as_boolean().unwrap_or(false))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_property(
    env: NapiEnvPtr,
    object: NapiValue,
    key: NapiValue,
    result: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let key = load_handle(call, env, key)?;
        let deleted = call.delete_property(object, key).map_err(BridgeError::Exception)?;
        if !result.is_null() {
            store_bool_out(result, deleted)?;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_named_property(
    env: NapiEnvPtr,
    object: NapiValue,
    utf8name: *const c_char,
    value: NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let Some(name) = (unsafe { read_utf8(utf8name, NAPI_AUTO_LENGTH) }) else {
            return status_error(NAPI_INVALID_ARG, "property name is null");
        };
        let object = load_handle(call, env, object)?;
        let value = load_handle(call, env, value)?;
        call.set_property(object, JsValue::string(name), value)
            .map_err(BridgeError::Exception)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_named_property(
    env: NapiEnvPtr,
    object: NapiValue,
    utf8name: *const c_char,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let Some(name) = (unsafe { read_utf8(utf8name, NAPI_AUTO_LENGTH) }) else {
            return status_error(NAPI_INVALID_ARG, "property name is null");
        };
        let object = load_handle(call, env, object)?;
        let value = call
            .get_property(object, JsValue::string(name))
            .map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_named_property(
    env: NapiEnvPtr,
    object: NapiValue,
    utf8name: *const c_char,
    result: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        let Some(name) = (unsafe { read_utf8(utf8name, NAPI_AUTO_LENGTH) }) else {
            return status_error(NAPI_INVALID_ARG, "property name is null");
        };
        let object = load_handle(call, env, object)?;
        let value = call
            .has_property(object, JsValue::string(name))
            .map_err(BridgeError::Exception)?;
        store_bool_out(result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_element(env: NapiEnvPtr, object: NapiValue, index: u32, value: NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let value = load_handle(call, env, value)?;
        call.set_property(object, JsValue::string(index.to_string()), value)
            .map_err(BridgeError::Exception)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_element(
    env: NapiEnvPtr,
    object: NapiValue,
    index: u32,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let value = call
            .get_property(object, JsValue::string(index.to_string()))
            .map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_has_element(env: NapiEnvPtr, object: NapiValue, index: u32, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let value = call
            .has_property(object, JsValue::string(index.to_string()))
            .map_err(BridgeError::Exception)?;
        store_bool_out(result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_element(env: NapiEnvPtr, object: NapiValue, index: u32, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let object = load_handle(call, env, object)?;
        let deleted = call
            .delete_property(object, JsValue::string(index.to_string()))
            .map_err(BridgeError::Exception)?;
        if !result.is_null() {
            store_bool_out(result, deleted)?;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_property_names(env: NapiEnvPtr, object: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(object)?;
        let names = eval_js(call, env, &format!("Object.keys(__h[{slot}])"))?;
        store_out(call, env, result, names)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_all_property_names(
    env: NapiEnvPtr,
    object: NapiValue,
    key_mode: i32,
    key_filter: u32,
    _key_conversion: i32,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(object)?;
        let include_prototypes = key_mode == 2;
        let enumerable = key_filter & (1 << 1) != 0;
        let expression = if include_prototypes {
            "Object.getOwnPropertyNames(__h[{slot}])"
        } else if enumerable {
            "Object.keys(__h[{slot}])"
        } else {
            "Object.getOwnPropertyNames(__h[{slot}])"
        };
        let names = eval_js(call, env, &expression.replace("{slot}", &slot.to_string()))?;
        store_out(call, env, result, names)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_define_properties(
    env: NapiEnvPtr,
    object: NapiValue,
    property_count: usize,
    properties: *const NapiPropertyDescriptor,
) -> i32 {
    status(with_env(env, |call, env| {
        if properties.is_null() && property_count > 0 {
            return status_error(NAPI_INVALID_ARG, "properties pointer is null");
        }
        let object_value = load_handle(call, env, object)?;
        let Some(target) = object_value.as_object() else {
            return status_error(NAPI_OBJECT_EXPECTED, "target is not an object");
        };
        let descriptors = unsafe { std::slice::from_raw_parts(properties, property_count) };
        for descriptor in descriptors {
            unsafe { define_descriptor(call, env, &target, descriptor) }?;
        }
        Ok(())
    }))
}

unsafe fn define_descriptor(
    call: &Api<'_, '_>,
    env: *mut NapiEnv,
    target: &slag::JsObject,
    descriptor: &NapiPropertyDescriptor,
) -> BResult<()> {
    let key = if !descriptor.utf8name.is_null() {
        unsafe { read_utf8(descriptor.utf8name, NAPI_AUTO_LENGTH) }.unwrap_or_default()
    } else if !descriptor.name.is_null() {
        unsafe { to_string_value(call, env, descriptor.name) }?
    } else {
        return status_error(NAPI_INVALID_ARG, "property descriptor has no name");
    };
    let writable = descriptor.attributes & NAPI_WRITABLE != 0;
    let enumerable = descriptor.attributes & NAPI_ENUMERABLE != 0;
    let configurable = descriptor.attributes & NAPI_CONFIGURABLE != 0;
    if let Some(method) = descriptor.method {
        let function = unsafe { callback_function(env, Some(method), descriptor.data) }?;
        let value = call
            .create_function(&key, 0, function)
            .map_err(BridgeError::Exception)?;
        target
            .define(&key, value, writable, enumerable, configurable)
            .map_err(BridgeError::Exception)?;
    } else if descriptor.getter.is_some() || descriptor.setter.is_some() {
        let getter = match descriptor.getter {
            Some(getter) => Some(unsafe { callback_function(env, Some(getter), descriptor.data) }?),
            None => None,
        };
        let setter = match descriptor.setter {
            Some(setter) => Some(unsafe { callback_function(env, Some(setter), descriptor.data) }?),
            None => None,
        };
        call.define_accessor(target, &key, getter, setter)
            .map_err(BridgeError::Exception)?;
    } else if !descriptor.value.is_null() {
        let value = load_handle(call, env, descriptor.value)?;
        target
            .define(&key, value, writable, enumerable, configurable)
            .map_err(BridgeError::Exception)?;
    } else {
        target
            .define(&key, JsValue::undefined(), writable, enumerable, configurable)
            .map_err(BridgeError::Exception)?;
    }
    Ok(())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_prototype(env: NapiEnvPtr, object: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(object)?;
        let prototype = eval_js(call, env, &format!("Object.getPrototypeOf(__h[{slot}])"))?;
        store_out(call, env, result, prototype)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_array(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_array = eval_js(call, env, &format!("Array.isArray(__h[{slot}])"))?;
        store_bool_out(result, is_array.as_boolean().unwrap_or(false))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_array_length(env: NapiEnvPtr, value: NapiValue, result: *mut u32) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let slot = handle_slot(value)?;
        let length = eval_js(call, env, &format!("(__h[{slot}].length | 0)"))?;
        let length = length.as_number().unwrap_or(0.0) as u32;
        unsafe {
            *result = length;
        }
        Ok(())
    }))
}

// ---------------------------------------------------------------------------
// Externals, dates, buffers, type tags and scripts
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external(
    env: NapiEnvPtr,
    data: *mut c_void,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let object = call.create_object().map_err(BridgeError::Exception)?;
        let id = object.id();
        unsafe {
            let env_ref = &mut *env;
            env_ref.externals.insert(id, data);
            if finalize_cb.is_some() {
                env_ref.finalizers.push(FinalizerRecord {
                    object_id: id,
                    data,
                    finalize: finalize_cb,
                    hint: finalize_hint,
                });
            }
        }
        store_out(call, env, result, object.as_value())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_value_external(env: NapiEnvPtr, value: NapiValue, result: *mut *mut c_void) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(object) = value.as_object() else {
            return status_error(NAPI_INVALID_ARG, "value is not an external");
        };
        let Some(pointer) = (unsafe { (*env).externals.get(&object.id()).copied() }) else {
            return status_error(NAPI_INVALID_ARG, "value is not an external");
        };
        unsafe {
            *result = pointer;
        }
        Ok(())
    }))
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_external_buffer_common(
    env: *mut NapiEnv,
    call: &Api<'_, '_>,
    source: *const c_void,
    length: usize,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiValue,
    array_buffer: bool,
) -> BResult<()> {
    if result.is_null() {
        return status_error(NAPI_INVALID_ARG, "result pointer is null");
    }
    if source.is_null() && length > 0 {
        return status_error(NAPI_INVALID_ARG, "data pointer is null");
    }
    let constructor = if array_buffer { "ArrayBuffer" } else { "Uint8Array" };
    let value = eval_js(call, env, &format!("new {constructor}({length})"))?;
    let Some((pointer, byte_length)) = (unsafe { buffer_pointer_and_length(&value) }) else {
        return status_error(NAPI_GENERIC_FAILURE, "cannot allocate external buffer");
    };
    let copy_len = byte_length.min(length);
    if !source.is_null() && copy_len > 0 {
        unsafe {
            ptr::copy_nonoverlapping(source.cast::<u8>(), pointer, copy_len);
        }
    }
    if finalize_cb.is_some()
        && let Some(object) = value.as_object()
    {
        unsafe {
            (*env).finalizers.push(FinalizerRecord {
                object_id: object.id(),
                data: source.cast_mut(),
                finalize: finalize_cb,
                hint: finalize_hint,
            });
        }
    }
    store_out(call, env, result, value)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external_arraybuffer(
    env: NapiEnvPtr,
    data: *mut c_void,
    byte_length: usize,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| unsafe {
        create_external_buffer_common(env, call, data, byte_length, finalize_cb, finalize_hint, result, true)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_external_buffer(
    env: NapiEnvPtr,
    length: usize,
    data: *mut c_void,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| unsafe {
        create_external_buffer_common(env, call, data, length, finalize_cb, finalize_hint, result, false)
    }))
}

fn js_number_literal(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_owned()
    } else if value == f64::INFINITY {
        "Infinity".to_owned()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".to_owned()
    } else {
        format!("{value:?}")
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_date(env: NapiEnvPtr, time: f64, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = eval_js(call, env, &format!("new Date({})", js_number_literal(time)))?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_date(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_date = eval_js(call, env, &format!("__h[{slot}] instanceof Date"))?;
        store_bool_out(result, is_date.as_boolean().unwrap_or(false))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_date_value(env: NapiEnvPtr, value: NapiValue, result: *mut f64) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let slot = handle_slot(value)?;
        let is_date = eval_js(call, env, &format!("__h[{slot}] instanceof Date"))?;
        if !is_date.as_boolean().unwrap_or(false) {
            return status_error(NAPI_DATE_EXPECTED, "value is not a Date");
        }
        let time = eval_js(call, env, &format!("__h[{slot}].getTime()"))?;
        let Some(time) = time.as_number() else {
            return status_error(NAPI_GENERIC_FAILURE, "Date value is not a number");
        };
        unsafe {
            *result = time;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_detach_arraybuffer(env: NapiEnvPtr, arraybuffer: NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(arraybuffer)?;
        let value = load_handle(call, env, arraybuffer)?;
        if slag::typed_array_info(&value).is_some() {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "value is not an ArrayBuffer");
        }
        let Some(info) = slag::buffer_info(&value) else {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "value is not an ArrayBuffer");
        };
        if info.is_shared {
            return status_error(
                NAPI_DETACHABLE_ARRAYBUFFER_EXPECTED,
                "SharedArrayBuffer cannot be detached",
            );
        }
        if info.detached {
            return Ok(());
        }
        if info.has_detach_key {
            return status_error(
                NAPI_DETACHABLE_ARRAYBUFFER_EXPECTED,
                "ArrayBuffer has a detach key and cannot be detached",
            );
        }
        let _ = eval_js(call, env, &format!("__h[{slot}].transfer()"))?;
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_detached_arraybuffer(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        if slag::typed_array_info(&value).is_some() {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "value is not an ArrayBuffer");
        }
        let Some(info) = slag::buffer_info(&value) else {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "value is not an ArrayBuffer");
        };
        store_bool_out(result, info.detached)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_type_tag_object(env: NapiEnvPtr, value: NapiValue, type_tag: *const NapiTypeTag) -> i32 {
    status(with_env(env, |call, env| {
        if type_tag.is_null() {
            return status_error(NAPI_INVALID_ARG, "type_tag pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(object) = value.as_object() else {
            return status_error(NAPI_OBJECT_EXPECTED, "value is not an object");
        };
        let tag = unsafe { *type_tag };
        if unsafe { (*env).type_tags.insert(object.id(), tag) }.is_some() {
            return status_error(NAPI_INVALID_ARG, "object already has a type tag");
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_check_object_type_tag(
    env: NapiEnvPtr,
    value: NapiValue,
    type_tag: *const NapiTypeTag,
    result: *mut bool,
) -> i32 {
    status(with_env(env, |call, env| {
        if type_tag.is_null() || result.is_null() {
            return status_error(NAPI_INVALID_ARG, "pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let Some(object) = value.as_object() else {
            return status_error(NAPI_OBJECT_EXPECTED, "value is not an object");
        };
        let tag = unsafe { *type_tag };
        let matched = unsafe { (*env).type_tags.get(&object.id()) }.is_some_and(|stored| *stored == tag);
        store_bool_out(result, matched)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_run_script(env: NapiEnvPtr, script: NapiValue, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let script = load_handle(call, env, script)?;
        let Some(source) = script.as_string() else {
            return status_error(NAPI_STRING_EXPECTED, "script is not a string");
        };
        let value = call.eval(&source).map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_adjust_external_memory(
    env: NapiEnvPtr,
    change_in_bytes: i64,
    adjusted_value: *mut i64,
) -> i32 {
    status(with_env(env, |_call, env| {
        let env_ref = unsafe { &mut *env };
        env_ref.external_memory = env_ref.external_memory.saturating_add(change_in_bytes);
        if !adjusted_value.is_null() {
            unsafe {
                *adjusted_value = env_ref.external_memory;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_fatal_exception(env: NapiEnvPtr, err: NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, err)?;
        let message = call
            .to_string(&value)
            .unwrap_or_else(|_| "uncaught Node-API exception".to_owned());
        unsafe {
            (*env).pending_exception = Some(JsError::new(ErrorKind::Error, message).with_value(value.into_value()));
        }
        Ok(())
    }))
}

// ---------------------------------------------------------------------------
// Functions and callbacks
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_call_function(
    env: NapiEnvPtr,
    recv: NapiValue,
    func: NapiValue,
    argc: usize,
    argv: *const NapiValue,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if argv.is_null() && argc > 0 {
            return status_error(NAPI_INVALID_ARG, "argv pointer is null");
        }
        let function = load_handle(call, env, func)?;
        let this = if recv.is_null() {
            JsValue::undefined()
        } else {
            load_handle(call, env, recv)?
        };
        let handles = if argc == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(argv, argc).to_vec() }
        };
        let mut args = Vec::with_capacity(handles.len());
        for handle in handles {
            args.push(load_handle(call, env, handle)?);
        }
        let value = call.call(&function, &this, &args).map_err(BridgeError::Exception)?;
        if result.is_null() {
            Ok(())
        } else {
            store_out(call, env, result, value)
        }
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_new_instance(
    env: NapiEnvPtr,
    constructor: NapiValue,
    argc: usize,
    argv: *const NapiValue,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if argv.is_null() && argc > 0 {
            return status_error(NAPI_INVALID_ARG, "argv pointer is null");
        }
        let constructor = load_handle(call, env, constructor)?;
        let handles = if argc == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(argv, argc).to_vec() }
        };
        let mut args = Vec::with_capacity(handles.len());
        for handle in handles {
            args.push(load_handle(call, env, handle)?);
        }
        let value = call.construct(&constructor, &args).map_err(BridgeError::Exception)?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_cb_info(
    env: NapiEnvPtr,
    cbinfo: NapiCallbackInfo,
    argc: *mut usize,
    argv: *mut NapiValue,
    this_arg: *mut NapiValue,
    data: *mut *mut c_void,
) -> i32 {
    if env.is_null() || cbinfo.is_null() {
        return NAPI_INVALID_ARG;
    }
    status(with_env(env, |call, env| {
        let info = unsafe { &*(cbinfo as *const CallbackInfo) };
        let actual = info.args.len();
        if !argc.is_null() {
            let requested = unsafe { *argc };
            if !argv.is_null() {
                let copied = requested.min(actual);
                for (index, handle) in info.args.iter().take(copied).enumerate() {
                    unsafe {
                        *argv.add(index) = *handle;
                    }
                }
                if requested > actual {
                    // Node fills unused argv slots with `undefined`; NAPI-RS and
                    // node-addon-api rely on that when reading optional args.
                    let undefined = store_handle(call, env, JsValue::undefined())?;
                    for index in copied..requested {
                        unsafe {
                            *argv.add(index) = undefined;
                        }
                    }
                }
            }
            unsafe {
                *argc = actual;
            }
        } else if !argv.is_null() {
            return status_error(NAPI_INVALID_ARG, "argc pointer is null");
        }
        if !this_arg.is_null() {
            unsafe {
                *this_arg = info.this_handle;
            }
        }
        if !data.is_null() {
            unsafe {
                *data = info.data;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_new_target(env: NapiEnvPtr, cbinfo: NapiCallbackInfo, result: *mut NapiValue) -> i32 {
    if env.is_null() || cbinfo.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    let info = unsafe { &*(cbinfo as *const CallbackInfo) };
    unsafe {
        *result = info.new_target.unwrap_or(ptr::null_mut());
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_define_class(
    env: NapiEnvPtr,
    utf8name: *const c_char,
    length: usize,
    constructor: NapiCallback,
    data: *mut c_void,
    property_count: usize,
    properties: *const NapiPropertyDescriptor,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        if properties.is_null() && property_count > 0 {
            return status_error(NAPI_INVALID_ARG, "properties pointer is null");
        }
        let Some(name) = (unsafe { read_utf8(utf8name, length) }) else {
            return status_error(NAPI_INVALID_ARG, "class name is null");
        };
        let Some(constructor) = constructor else {
            return status_error(NAPI_INVALID_ARG, "constructor callback is null");
        };
        let host_fn = unsafe { callback_function(env, Some(constructor), data) }?;
        let host_value = call
            .create_function("__korvid_napi_ctor", 0, host_fn)
            .map_err(BridgeError::Exception)?;
        let host_handle = store_handle(call, env, host_value)?;
        let host_slot = handle_slot(host_handle)?;
        let name_literal = serde_json::to_string(&name).unwrap_or_else(|_| "\"\"".to_owned());
        let source = format!(
            "(function() {{ const __host = __h[{host_slot}]; function __Ctor(...args) {{ if (new.target === undefined) {{ return __host.apply(this, args); }} const result = __host.apply(this, args); if (result !== null && (typeof result === \"object\" || typeof result === \"function\")) {{ return result; }} return this; }} Object.defineProperty(__Ctor, \"name\", {{ value: {name_literal}, configurable: true }}); return __Ctor; }})()"
        );
        let constructor_value = eval_js(call, env, &source)?;
        let Some(constructor_object) = constructor_value.as_object() else {
            return status_error(NAPI_GENERIC_FAILURE, "cannot create class constructor");
        };
        let prototype_value = call
            .get_property(constructor_value.clone(), JsValue::string("prototype"))
            .map_err(BridgeError::Exception)?;
        let Some(prototype_object) = prototype_value.as_object() else {
            return status_error(NAPI_GENERIC_FAILURE, "class constructor has no prototype");
        };
        if property_count > 0 {
            let descriptors = unsafe { std::slice::from_raw_parts(properties, property_count) };
            for descriptor in descriptors {
                let target = if descriptor.attributes & NAPI_STATIC != 0 {
                    &constructor_object
                } else {
                    &prototype_object
                };
                unsafe { define_descriptor(call, env, target, descriptor) }?;
            }
        }
        store_out(call, env, result, constructor_value)
    }))
}

// ---------------------------------------------------------------------------
// Async work, threadsafe functions and callback scopes
// ---------------------------------------------------------------------------

struct AsyncWorkState {
    env: usize,
    execute: Option<unsafe extern "C" fn(NapiEnvPtr, *mut c_void)>,
    complete: Option<unsafe extern "C" fn(NapiEnvPtr, i32, *mut c_void)>,
    data: usize,
    started: AtomicBool,
    cancelled: AtomicBool,
    done: AtomicBool,
    completed: AtomicBool,
    status: AtomicI32,
}

struct AsyncWorkHandle {
    state: Arc<AsyncWorkState>,
}

struct AsyncContext {
    _private: u8,
}

struct CallbackScope {
    _private: u8,
}

struct AsyncCleanupHook {
    hook: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    arg: usize,
    env: usize,
    removed: AtomicBool,
}

struct TsfnState {
    env: usize,
    requested_version: u32,
    func_slot: Option<usize>,
    call_js_cb: Option<unsafe extern "C" fn(NapiEnvPtr, NapiValue, *mut c_void, *mut c_void)>,
    context: usize,
    finalize_cb: NapiFinalize,
    finalize_data: usize,
    queue: Mutex<VecDeque<usize>>,
    space: Condvar,
    threads: AtomicUsize,
    closing: AtomicBool,
    finalized: AtomicBool,
    referenced: AtomicBool,
    max_queue_size: usize,
    realm_thread: std::thread::ThreadId,
}

struct TsfnHandle {
    state: Arc<TsfnState>,
}

fn lock_queue<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Give the pump host function to the realm and start a 1 ms timer loop that
/// re-arms itself while the pump returns `true`.
fn schedule_poll(call: &Api<'_, '_>, env: *mut NapiEnv, pump: HostFn) -> BResult<()> {
    let pump_value = call
        .create_function("__korvid_napi_pump", 0, pump)
        .map_err(BridgeError::Exception)?;
    let pump_handle = store_handle(call, env, pump_value)?;
    let slot = handle_slot(pump_handle)?;
    let source = format!(
        "(() => {{ const __pump = __h[{slot}]; const __tick = () => {{ if (__pump()) {{ setTimeout(__tick, 1); }} }}; setTimeout(__tick, 1); }})()"
    );
    let _ = eval_js(call, env, &source)?;
    Ok(())
}

fn poll_async_work(state: &AsyncWorkState, call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let env_ptr = state.env as *mut NapiEnv;
    let _frame = FrameGuard::enter(call, env_ptr);
    let _window = call.enter_callback_window();
    let api = Api::new(call).map_err(|error| error.into_js_error(env_ptr))?;
    if !state.done.load(Ordering::SeqCst) {
        return Ok(JsValue::boolean(true));
    }
    if state.completed.swap(true, Ordering::SeqCst) {
        return Ok(JsValue::boolean(false));
    }
    if let Some(complete) = state.complete {
        let status = state.status.load(Ordering::SeqCst);
        let start = enter_root_scope(env_ptr);
        unsafe {
            complete(env_ptr as NapiEnvPtr, status, state.data as *mut c_void);
        }
        leave_scope(&api, env_ptr, start);
        if let Some(error) = unsafe { (*env_ptr).pending_exception.take() } {
            return Err(error);
        }
    }
    Ok(JsValue::boolean(false))
}

/// Hand a Node-API 10 threadsafe-function uncaught exception to the realm's
/// `process.on('uncaughtException')` listeners. Returns whether a listener
/// was dispatched; with none the caller keeps the diagnostic fallback.
fn dispatch_uncaught_exception(api: &Api<'_, '_>, env: *mut NapiEnv, error: &JsError) -> bool {
    let value = match error.value {
        Some(value) => JsValue::from(value),
        None => match unsafe { make_error(api, env, "Error", None, &error.message) } {
            Ok(value) => value,
            Err(_) => return false,
        },
    };
    let handle = match store_handle(api, env, value) {
        Ok(handle) => handle,
        Err(_) => return false,
    };
    let Ok(slot) = handle_slot(handle) else {
        return false;
    };
    let source = format!(
        "globalThis.__korvidDispatchUncaughtException ? globalThis.__korvidDispatchUncaughtException(__h[{slot}]) : false"
    );
    match eval_js(api, env, &source) {
        Ok(value) => value.as_boolean().unwrap_or(false),
        Err(_) => false,
    }
}

fn poll_threadsafe_function(state: &TsfnState, call: &FunctionCall<'_>) -> Result<JsValue, JsError> {
    let env_ptr = state.env as *mut NapiEnv;
    let _frame = FrameGuard::enter(call, env_ptr);
    let _window = call.enter_callback_window();
    let api = Api::new(call).map_err(|error| error.into_js_error(env_ptr))?;
    loop {
        let item = {
            let mut queue = lock_queue(&state.queue);
            let item = queue.pop_front();
            if item.is_some() {
                state.space.notify_one();
            }
            item
        };
        let Some(data) = item else {
            break;
        };
        let start = enter_root_scope(env_ptr);
        let outcome = (|| -> Result<(), JsError> {
            if let Some(call_js_cb) = state.call_js_cb {
                let js_callback = match state.func_slot {
                    Some(slot) => {
                        let value = load_ref_slot(&api, env_ptr, slot).map_err(|error| error.into_js_error(env_ptr))?;
                        store_handle(&api, env_ptr, value).map_err(|error| error.into_js_error(env_ptr))?
                    }
                    None => ptr::null_mut(),
                };
                unsafe {
                    call_js_cb(
                        env_ptr as NapiEnvPtr,
                        js_callback,
                        state.context as *mut c_void,
                        data as *mut c_void,
                    );
                }
                if let Some(error) = unsafe { (*env_ptr).pending_exception.take() } {
                    return Err(error);
                }
            } else if let Some(slot) = state.func_slot {
                let function = load_ref_slot(&api, env_ptr, slot).map_err(|error| error.into_js_error(env_ptr))?;
                let _ = api.call(&function, &JsValue::undefined(), &[])?;
            }
            Ok(())
        })();
        leave_scope(&api, env_ptr, start);
        if let Err(error) = outcome {
            let handled = state.requested_version >= 10 && dispatch_uncaught_exception(&api, env_ptr, &error);
            if !handled {
                eprintln!(
                    "korvid: uncaught error in a threadsafe function callback: {}",
                    error.message
                );
            }
        }
    }
    let closing = state.closing.load(Ordering::SeqCst);
    let queue_empty = lock_queue(&state.queue).is_empty();
    if closing && queue_empty {
        if !state.finalized.swap(true, Ordering::SeqCst) {
            if let Some(finalize) = state.finalize_cb {
                unsafe {
                    finalize(
                        env_ptr as NapiEnvPtr,
                        state.finalize_data as *mut c_void,
                        ptr::null_mut(),
                    );
                }
                if let Some(error) = unsafe { (*env_ptr).pending_exception.take() } {
                    eprintln!(
                        "korvid: uncaught error in a threadsafe function finalizer: {}",
                        error.message
                    );
                }
            }
            if let Some(slot) = state.func_slot {
                let _ = store_ref_slot(&api, env_ptr, slot, JsValue::undefined());
                let env_ref = unsafe { &mut *env_ptr };
                if let Some(count) = env_ref.ref_counts.get_mut(slot) {
                    *count = 0;
                }
            }
        }
        return Ok(JsValue::boolean(false));
    }
    Ok(JsValue::boolean(true))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_async_init(
    env: NapiEnvPtr,
    _async_resource: NapiValue,
    _async_resource_name: NapiValue,
    result: *mut *mut c_void,
) -> i32 {
    if env.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    let context = Box::new(AsyncContext { _private: 0 });
    unsafe {
        *result = Box::into_raw(context).cast::<c_void>();
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_async_destroy(env: NapiEnvPtr, async_context: *mut c_void) -> i32 {
    if env.is_null() || async_context.is_null() {
        return NAPI_INVALID_ARG;
    }
    drop(unsafe { Box::from_raw(async_context as *mut AsyncContext) });
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_make_callback(
    env: NapiEnvPtr,
    _async_context: *mut c_void,
    recv: NapiValue,
    func: NapiValue,
    argc: usize,
    argv: *const NapiValue,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if argv.is_null() && argc > 0 {
            return status_error(NAPI_INVALID_ARG, "argv pointer is null");
        }
        let function = load_handle(call, env, func)?;
        let this = if recv.is_null() {
            JsValue::undefined()
        } else {
            load_handle(call, env, recv)?
        };
        let handles = if argc == 0 {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(argv, argc).to_vec() }
        };
        let mut args = Vec::with_capacity(handles.len());
        for handle in handles {
            args.push(load_handle(call, env, handle)?);
        }
        let value = call.call(&function, &this, &args).map_err(BridgeError::Exception)?;
        if result.is_null() {
            Ok(())
        } else {
            store_out(call, env, result, value)
        }
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_callback_scope(
    env: NapiEnvPtr,
    _resource_object: NapiValue,
    _context: *mut c_void,
    result: *mut *mut c_void,
) -> i32 {
    if env.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    let scope = Box::new(CallbackScope { _private: 0 });
    unsafe {
        *result = Box::into_raw(scope).cast::<c_void>();
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_callback_scope(env: NapiEnvPtr, scope: *mut c_void) -> i32 {
    if env.is_null() || scope.is_null() {
        return NAPI_INVALID_ARG;
    }
    drop(unsafe { Box::from_raw(scope as *mut CallbackScope) });
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_async_work(
    env: NapiEnvPtr,
    _async_resource: NapiValue,
    _async_resource_name: NapiValue,
    execute: Option<unsafe extern "C" fn(NapiEnvPtr, *mut c_void)>,
    complete: Option<unsafe extern "C" fn(NapiEnvPtr, i32, *mut c_void)>,
    data: *mut c_void,
    result: *mut *mut c_void,
) -> i32 {
    if env.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    let state = Arc::new(AsyncWorkState {
        env: env as usize,
        execute,
        complete,
        data: data as usize,
        started: AtomicBool::new(false),
        cancelled: AtomicBool::new(false),
        done: AtomicBool::new(false),
        completed: AtomicBool::new(false),
        status: AtomicI32::new(NAPI_OK),
    });
    let handle = Box::new(AsyncWorkHandle { state });
    unsafe {
        *result = Box::into_raw(handle).cast::<c_void>();
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_async_work(env: NapiEnvPtr, work: *mut c_void) -> i32 {
    if env.is_null() || work.is_null() {
        return NAPI_INVALID_ARG;
    }
    drop(unsafe { Box::from_raw(work as *mut AsyncWorkHandle) });
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_queue_async_work(env: NapiEnvPtr, work: *mut c_void) -> i32 {
    status(with_env(env, |call, env| {
        if work.is_null() {
            return status_error(NAPI_INVALID_ARG, "async work is null");
        }
        let state = unsafe { Arc::clone(&(*work.cast::<AsyncWorkHandle>()).state) };
        let worker_state = Arc::clone(&state);
        let spawned = std::thread::Builder::new()
            .name("napi-async-work".to_owned())
            .spawn(move || {
                if worker_state.cancelled.load(Ordering::SeqCst) {
                    worker_state.status.store(NAPI_CANCELLED, Ordering::SeqCst);
                } else {
                    worker_state.started.store(true, Ordering::SeqCst);
                    if worker_state.cancelled.load(Ordering::SeqCst) {
                        worker_state.status.store(NAPI_CANCELLED, Ordering::SeqCst);
                    } else {
                        if let Some(execute) = worker_state.execute {
                            unsafe {
                                execute(worker_state.env as NapiEnvPtr, worker_state.data as *mut c_void);
                            }
                        }
                        worker_state.status.store(NAPI_OK, Ordering::SeqCst);
                    }
                }
                worker_state.done.store(true, Ordering::SeqCst);
            });
        if spawned.is_err() {
            return status_error(NAPI_GENERIC_FAILURE, "cannot start async work thread");
        }
        let pump_state = Arc::clone(&state);
        schedule_poll(
            call,
            env,
            Box::new(move |call: &FunctionCall<'_>| poll_async_work(&pump_state, call)),
        )?;
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_cancel_async_work(env: NapiEnvPtr, work: *mut c_void) -> i32 {
    if env.is_null() || work.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*work.cast::<AsyncWorkHandle>() };
    if handle.state.started.load(Ordering::SeqCst) {
        return NAPI_GENERIC_FAILURE;
    }
    handle.state.cancelled.store(true, Ordering::SeqCst);
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_threadsafe_function(
    env: NapiEnvPtr,
    func: NapiValue,
    _async_resource: NapiValue,
    _async_resource_name: NapiValue,
    max_queue_size: usize,
    initial_thread_count: usize,
    thread_finalize_data: *mut c_void,
    thread_finalize_cb: NapiFinalize,
    context: *mut c_void,
    call_js_cb: Option<unsafe extern "C" fn(NapiEnvPtr, NapiValue, *mut c_void, *mut c_void)>,
    result: *mut *mut c_void,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        if func.is_null() && call_js_cb.is_none() {
            return status_error(NAPI_INVALID_ARG, "threadsafe function needs func or call_js_cb");
        }
        let func_slot = if func.is_null() {
            None
        } else {
            let value = load_handle(call, env, func)?;
            if call_js_cb.is_none() && !value.is_callable() {
                return status_error(NAPI_FUNCTION_EXPECTED, "threadsafe function callback is not callable");
            }
            let env_ref = unsafe { &mut *env };
            let slot = next_ref_slot(env_ref);
            env_ref.ref_counts.push(1);
            env_ref.ref_kinds.push(RefKind::Weak);
            store_ref_slot(call, env, slot, value)?;
            Some(slot)
        };
        let state = Arc::new(TsfnState {
            env: env as usize,
            requested_version: unsafe { (*env).requested_version },
            func_slot,
            call_js_cb,
            context: context as usize,
            finalize_cb: thread_finalize_cb,
            finalize_data: thread_finalize_data as usize,
            queue: Mutex::new(VecDeque::new()),
            space: Condvar::new(),
            threads: AtomicUsize::new(initial_thread_count),
            closing: AtomicBool::new(initial_thread_count == 0),
            finalized: AtomicBool::new(false),
            referenced: AtomicBool::new(true),
            max_queue_size,
            realm_thread: std::thread::current().id(),
        });
        let pump_state = Arc::clone(&state);
        schedule_poll(
            call,
            env,
            Box::new(move |call: &FunctionCall<'_>| poll_threadsafe_function(&pump_state, call)),
        )?;
        let handle = Box::new(TsfnHandle {
            state: Arc::clone(&state),
        });
        unsafe {
            *result = Box::into_raw(handle).cast::<c_void>();
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_threadsafe_function_context(func: *mut c_void, result: *mut *mut c_void) -> i32 {
    if func.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*func.cast::<TsfnHandle>() };
    unsafe {
        *result = handle.state.context as *mut c_void;
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_call_threadsafe_function(func: *mut c_void, data: *mut c_void, is_blocking: i32) -> i32 {
    if func.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*func.cast::<TsfnHandle>() };
    let state = &handle.state;
    if state.closing.load(Ordering::SeqCst) || state.finalized.load(Ordering::SeqCst) {
        return NAPI_CLOSING;
    }
    let realm_thread = std::thread::current().id() == state.realm_thread;
    let mut queue = lock_queue(&state.queue);
    if state.max_queue_size > 0 && queue.len() >= state.max_queue_size {
        if is_blocking != 0 && !realm_thread {
            while queue.len() >= state.max_queue_size && !state.closing.load(Ordering::SeqCst) {
                let (guard, _timeout) = match state.space.wait_timeout(queue, std::time::Duration::from_millis(50)) {
                    Ok(pair) => pair,
                    Err(poisoned) => poisoned.into_inner(),
                };
                queue = guard;
            }
            if state.closing.load(Ordering::SeqCst) {
                return NAPI_CLOSING;
            }
        } else {
            return NAPI_QUEUE_FULL;
        }
    }
    if state.closing.load(Ordering::SeqCst) {
        return NAPI_CLOSING;
    }
    queue.push_back(data as usize);
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_acquire_threadsafe_function(func: *mut c_void) -> i32 {
    if func.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*func.cast::<TsfnHandle>() };
    let state = &handle.state;
    if state.closing.load(Ordering::SeqCst) || state.finalized.load(Ordering::SeqCst) {
        return NAPI_CLOSING;
    }
    state.threads.fetch_add(1, Ordering::SeqCst);
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_release_threadsafe_function(func: *mut c_void, mode: i32) -> i32 {
    if func.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*func.cast::<TsfnHandle>() };
    let state = &handle.state;
    let previous = state.threads.fetch_sub(1, Ordering::SeqCst);
    if previous == 0 {
        state.threads.store(0, Ordering::SeqCst);
        return NAPI_INVALID_ARG;
    }
    if mode != 0 || previous <= 1 {
        state.closing.store(true, Ordering::SeqCst);
    }
    state.space.notify_all();
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_ref_threadsafe_function(env: NapiEnvPtr, func: *mut c_void) -> i32 {
    if env.is_null() || func.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*func.cast::<TsfnHandle>() };
    handle.state.referenced.store(true, Ordering::SeqCst);
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_unref_threadsafe_function(env: NapiEnvPtr, func: *mut c_void) -> i32 {
    if env.is_null() || func.is_null() {
        return NAPI_INVALID_ARG;
    }
    let handle = unsafe { &*func.cast::<TsfnHandle>() };
    handle.state.referenced.store(false, Ordering::SeqCst);
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_async_cleanup_hook(
    env: NapiEnvPtr,
    hook: Option<unsafe extern "C" fn(*mut c_void, *mut c_void)>,
    arg: *mut c_void,
    remove_handle: *mut *mut c_void,
) -> i32 {
    if env.is_null() || hook.is_none() {
        return NAPI_INVALID_ARG;
    }
    let handle = Box::new(AsyncCleanupHook {
        hook,
        arg: arg as usize,
        env: env as usize,
        removed: AtomicBool::new(false),
    });
    let pointer = Box::into_raw(handle);
    unsafe {
        (*env.cast::<NapiEnv>()).async_cleanup_hooks.push(pointer);
    }
    if !remove_handle.is_null() {
        unsafe {
            *remove_handle = pointer.cast::<c_void>();
        }
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_async_cleanup_hook(remove_handle: *mut c_void) -> i32 {
    if remove_handle.is_null() {
        return NAPI_INVALID_ARG;
    }
    let pointer = remove_handle as *mut AsyncCleanupHook;
    let handle = unsafe { &*pointer };
    handle.removed.store(true, Ordering::SeqCst);
    let env = handle.env as *mut NapiEnv;
    if !env.is_null() {
        let env_ref = unsafe { &mut *env };
        env_ref.async_cleanup_hooks.retain(|candidate| *candidate != pointer);
        if env_ref.tearing_down.load(Ordering::SeqCst) {
            return NAPI_OK;
        }
    }
    drop(unsafe { Box::from_raw(pointer) });
    NAPI_OK
}

/// Tear down an environment: run cleanup hooks, instance/wrap/standalone
/// finalizers, and keep loaded addon libraries process-global (ADR 027).
/// Callbacks run without an active JS frame; they receive the env for
/// compatibility but Node-API calls that need a callback frame fail cleanly.
pub(crate) fn destroy_env(pointer: usize) {
    let env = pointer as *mut NapiEnv;
    if env.is_null() {
        return;
    }
    let env_ref = unsafe { &mut *env };
    env_ref.tearing_down.store(true, Ordering::SeqCst);
    let cleanup_hooks = std::mem::take(&mut env_ref.cleanup_hooks);
    for hook in cleanup_hooks {
        if let Some(function) = hook.function {
            unsafe {
                function(hook.arg);
            }
        }
    }
    let async_hooks = std::mem::take(&mut env_ref.async_cleanup_hooks);
    for record in async_hooks {
        let handle = unsafe { &*record };
        if !handle.removed.load(Ordering::SeqCst)
            && let Some(function) = handle.hook
        {
            unsafe {
                function(record.cast::<c_void>(), handle.arg as *mut c_void);
            }
        }
        drop(unsafe { Box::from_raw(record) });
    }
    if let Some(finalize) = env_ref.instance_finalize.take() {
        unsafe {
            finalize(env as NapiEnvPtr, env_ref.instance_data, env_ref.instance_hint);
        }
    }
    let wraps = std::mem::take(&mut env_ref.wraps);
    for (_, record) in wraps {
        if let Some(finalize) = record.finalize {
            unsafe {
                finalize(env as NapiEnvPtr, record.native, record.hint);
            }
        }
    }
    let finalizers = std::mem::take(&mut env_ref.finalizers);
    for record in finalizers {
        if let Some(finalize) = record.finalize {
            unsafe {
                finalize(env as NapiEnvPtr, record.data, record.hint);
            }
        }
    }
    let libraries = std::mem::take(&mut env_ref.libraries);
    std::mem::forget(libraries);
}

// ---------------------------------------------------------------------------
// Version and environment
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_version(env: NapiEnvPtr, result: *mut u32) -> i32 {
    status(with_env(env, |_call, _env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        unsafe {
            *result = supported_version().unwrap_or(8);
        }
        Ok(())
    }))
}

#[cfg(feature = "napi9")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_get_module_file_name(env: NapiEnvPtr, result: *mut *const c_char) -> i32 {
    if env.is_null() {
        return NAPI_INVALID_ARG;
    }
    let env_ptr = env as *mut NapiEnv;
    if result.is_null() {
        unsafe {
            set_last_error(env_ptr, NAPI_INVALID_ARG, "result pointer is null");
        }
        return NAPI_INVALID_ARG;
    }
    let env_ref = unsafe { &*env_ptr };
    let pointer = env_ref
        .module_file_name
        .and_then(|index| env_ref.module_file_names.get(index))
        .map_or(c"".as_ptr(), |name| name.as_ptr());
    unsafe {
        *result = pointer;
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_node_version(env: NapiEnvPtr, version: *mut *const NapiNodeVersion) -> i32 {
    status(with_env(env, |_call, _env| {
        if version.is_null() {
            return status_error(NAPI_INVALID_ARG, "version pointer is null");
        }
        static NODE_VERSION_8: NapiNodeVersion = NapiNodeVersion {
            major: 20,
            minor: 0,
            patch: 0,
            release: c"20.0.0".as_ptr(),
        };
        static NODE_VERSION_9: NapiNodeVersion = NapiNodeVersion {
            major: 20,
            minor: 3,
            patch: 0,
            release: c"20.3.0".as_ptr(),
        };
        static NODE_VERSION_10: NapiNodeVersion = NapiNodeVersion {
            major: 22,
            minor: 14,
            patch: 0,
            release: c"22.14.0".as_ptr(),
        };
        let node_version = match supported_version().unwrap_or(8) {
            10 => &NODE_VERSION_10,
            9 => &NODE_VERSION_9,
            _ => &NODE_VERSION_8,
        };
        unsafe {
            *version = node_version;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_uv_event_loop(env: NapiEnvPtr, loop_ptr: *mut *mut c_void) -> i32 {
    status(with_env(env, |_call, env| -> BResult<()> {
        unsafe {
            set_last_error(
                env,
                NAPI_GENERIC_FAILURE,
                "napi_get_uv_event_loop is not supported: this runner has no libuv event loop; use an adapter",
            );
        }
        if !loop_ptr.is_null() {
            unsafe {
                *loop_ptr = ptr::null_mut();
            }
        }
        Err(BridgeError::Status(
            NAPI_GENERIC_FAILURE,
            "no libuv event loop".to_owned(),
        ))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_set_instance_data(
    env: NapiEnvPtr,
    data: *mut c_void,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
) -> i32 {
    status(with_env(env, |_call, env| {
        let env_ref = unsafe { &mut *env };
        if let Some(finalize) = env_ref.instance_finalize {
            unsafe {
                finalize(env as NapiEnvPtr, env_ref.instance_data, env_ref.instance_hint);
            }
        }
        env_ref.instance_data = data;
        env_ref.instance_finalize = finalize_cb;
        env_ref.instance_hint = finalize_hint;
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_instance_data(env: NapiEnvPtr, data: *mut *mut c_void) -> i32 {
    status(with_env(env, |_call, env| {
        if data.is_null() {
            return status_error(NAPI_INVALID_ARG, "data pointer is null");
        }
        unsafe {
            *data = (*env).instance_data;
        }
        Ok(())
    }))
}

// ---------------------------------------------------------------------------
// Buffers, array buffers and views
// ---------------------------------------------------------------------------

unsafe fn buffer_pointer_and_length(value: &JsValue) -> Option<(*mut u8, usize)> {
    if let Some(view) = slag::typed_array_info(value) {
        let buffer = JsValue::from(view.buffer);
        let info = slag::buffer_info(&buffer)?;
        if info.detached {
            return None;
        }
        let pointer = unsafe { info.block.data_ptr().add(view.byte_offset) };
        return Some((pointer, view.byte_length));
    }
    let info = slag::buffer_info(value)?;
    if info.detached {
        return None;
    }
    Some((info.block.data_ptr(), info.byte_length))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_buffer(
    env: NapiEnvPtr,
    length: usize,
    data: *mut *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = eval_js(call, env, &format!("new Uint8Array({length})"))?;
        if let Some((pointer, _)) = unsafe { buffer_pointer_and_length(&value) } {
            if !data.is_null() {
                unsafe {
                    *data = pointer.cast::<c_void>();
                }
            }
        } else if !data.is_null() {
            unsafe {
                *data = ptr::null_mut();
            }
        }
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_buffer_copy(
    env: NapiEnvPtr,
    length: usize,
    data: *const c_void,
    result_data: *mut *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = eval_js(call, env, &format!("new Uint8Array({length})"))?;
        if let Some((pointer, byte_length)) = unsafe { buffer_pointer_and_length(&value) } {
            let copy_len = byte_length.min(length);
            if !data.is_null() && copy_len > 0 {
                unsafe {
                    std::ptr::copy_nonoverlapping(data.cast::<u8>(), pointer, copy_len);
                }
            }
            if !result_data.is_null() {
                unsafe {
                    *result_data = pointer.cast::<c_void>();
                }
            }
        }
        store_out(call, env, result, value)
    }))
}

#[cfg(feature = "napi10")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_create_buffer_from_arraybuffer(
    env: NapiEnvPtr,
    arraybuffer: NapiValue,
    byte_offset: usize,
    byte_length: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, arraybuffer)?;
        let Some(info) = slag::buffer_info(&value) else {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "value is not an ArrayBuffer");
        };
        if info.detached {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "ArrayBuffer is detached");
        }
        let in_bounds = match byte_offset.checked_add(byte_length) {
            Some(end) => end <= info.byte_length,
            None => false,
        };
        if !in_bounds {
            let message = format!(
                "byte range [{byte_offset}, +{byte_length}) exceeds ArrayBuffer length {}",
                info.byte_length
            );
            let value = unsafe { make_error(call, env, "RangeError", None, &message) }?;
            let error = JsError::new(ErrorKind::RangeError, message).with_value(value.into_value());
            return Err(BridgeError::Exception(error));
        }
        let slot = handle_slot(arraybuffer)?;
        let view = eval_js(
            call,
            env,
            &format!("new Uint8Array(__h[{slot}], {byte_offset}, {byte_length})"),
        )?;
        store_out(call, env, result, view)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_buffer_info(
    env: NapiEnvPtr,
    value: NapiValue,
    data: *mut *mut c_void,
    length: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, value)?;
        let Some((pointer, byte_length)) = (unsafe { buffer_pointer_and_length(&value) }) else {
            return status_error(NAPI_INVALID_ARG, "value is not a buffer or typed array");
        };
        if !data.is_null() {
            unsafe {
                *data = pointer.cast::<c_void>();
            }
        }
        if !length.is_null() {
            unsafe {
                *length = byte_length;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_buffer(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_buffer = eval_js(call, env, &format!("ArrayBuffer.isView(__h[{slot}])"))?;
        store_bool_out(result, is_buffer.as_boolean().unwrap_or(false))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_arraybuffer(
    env: NapiEnvPtr,
    byte_length: usize,
    data: *mut *mut c_void,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = eval_js(call, env, &format!("new ArrayBuffer({byte_length})"))?;
        if let Some(info) = slag::buffer_info(&value)
            && !data.is_null()
        {
            unsafe {
                *data = info.block.data_ptr().cast::<c_void>();
            }
        }
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_arraybuffer_info(
    env: NapiEnvPtr,
    arraybuffer: NapiValue,
    data: *mut *mut c_void,
    byte_length: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, arraybuffer)?;
        let Some(info) = slag::buffer_info(&value) else {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "value is not an ArrayBuffer");
        };
        if !data.is_null() {
            unsafe {
                *data = info.block.data_ptr().cast::<c_void>();
            }
        }
        if !byte_length.is_null() {
            unsafe {
                *byte_length = info.byte_length;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_arraybuffer(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_buffer = eval_js(call, env, &format!("__h[{slot}] instanceof ArrayBuffer"))?;
        store_bool_out(result, is_buffer.as_boolean().unwrap_or(false))
    }))
}

fn typed_array_constructor(kind: i32) -> Option<&'static str> {
    match kind {
        NAPI_INT8_ARRAY => Some("Int8Array"),
        NAPI_UINT8_ARRAY => Some("Uint8Array"),
        NAPI_UINT8_CLAMPED_ARRAY => Some("Uint8ClampedArray"),
        NAPI_INT16_ARRAY => Some("Int16Array"),
        NAPI_UINT16_ARRAY => Some("Uint16Array"),
        NAPI_INT32_ARRAY => Some("Int32Array"),
        NAPI_UINT32_ARRAY => Some("Uint32Array"),
        NAPI_FLOAT32_ARRAY => Some("Float32Array"),
        NAPI_FLOAT64_ARRAY => Some("Float64Array"),
        NAPI_BIGINT64_ARRAY => Some("BigInt64Array"),
        NAPI_BIGUINT64_ARRAY => Some("BigUint64Array"),
        _ => None,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_typedarray(
    env: NapiEnvPtr,
    kind: i32,
    length: usize,
    arraybuffer: NapiValue,
    byte_offset: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let Some(constructor) = typed_array_constructor(kind) else {
            return status_error(NAPI_INVALID_ARG, "unknown typed array kind");
        };
        let slot = handle_slot(arraybuffer)?;
        let value = eval_js(
            call,
            env,
            &format!("new {constructor}(__h[{slot}], {byte_offset}, {length})"),
        )?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_typedarray_info(
    env: NapiEnvPtr,
    typedarray: NapiValue,
    kind: *mut i32,
    length: *mut usize,
    data: *mut *mut c_void,
    arraybuffer: *mut NapiValue,
    byte_offset: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, typedarray)?;
        let Some(view) = slag::typed_array_info(&value) else {
            return status_error(NAPI_INVALID_ARG, "value is not a typed array");
        };
        let buffer = JsValue::from(view.buffer);
        let Some(info) = slag::buffer_info(&buffer) else {
            return status_error(NAPI_ARRAYBUFFER_EXPECTED, "typed array has no buffer");
        };
        if !kind.is_null() {
            let element = format!("{:?}", view.element_type);
            let mapped = match element.as_str() {
                "Int8" => NAPI_INT8_ARRAY,
                "Uint8" => NAPI_UINT8_ARRAY,
                "Uint8Clamped" => NAPI_UINT8_CLAMPED_ARRAY,
                "Int16" => NAPI_INT16_ARRAY,
                "Uint16" => NAPI_UINT16_ARRAY,
                "Int32" => NAPI_INT32_ARRAY,
                "Uint32" => NAPI_UINT32_ARRAY,
                "Float32" => NAPI_FLOAT32_ARRAY,
                "Float64" => NAPI_FLOAT64_ARRAY,
                "BigInt64" => NAPI_BIGINT64_ARRAY,
                "BigUint64" => NAPI_BIGUINT64_ARRAY,
                _ => NAPI_UINT8_ARRAY,
            };
            unsafe {
                *kind = mapped;
            }
        }
        if !length.is_null() {
            unsafe {
                *length = view.length;
            }
        }
        if !data.is_null() {
            unsafe {
                *data = info.block.data_ptr().add(view.byte_offset).cast::<c_void>();
            }
        }
        if !byte_offset.is_null() {
            unsafe {
                *byte_offset = view.byte_offset;
            }
        }
        if !arraybuffer.is_null() {
            let handle = store_handle(call, env, buffer)?;
            unsafe {
                *arraybuffer = handle;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_typedarray(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_view = eval_js(
            call,
            env,
            &format!("ArrayBuffer.isView(__h[{slot}]) && !(__h[{slot}] instanceof DataView)"),
        )?;
        store_bool_out(result, is_view.as_boolean().unwrap_or(false))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_dataview(
    env: NapiEnvPtr,
    length: usize,
    arraybuffer: NapiValue,
    byte_offset: usize,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(arraybuffer)?;
        let value = eval_js(
            call,
            env,
            &format!("new DataView(__h[{slot}], {byte_offset}, {length})"),
        )?;
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_dataview_info(
    env: NapiEnvPtr,
    dataview: NapiValue,
    bytelength: *mut usize,
    data: *mut *mut c_void,
    arraybuffer: *mut NapiValue,
    byte_offset: *mut usize,
) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, dataview)?;
        let Some(object) = value.as_object() else {
            return status_error(NAPI_INVALID_ARG, "value is not a DataView");
        };
        let buffer = object.get("buffer").map_err(BridgeError::Exception)?;
        let offset = object
            .get("byteOffset")
            .map_err(BridgeError::Exception)?
            .as_number()
            .unwrap_or(0.0) as usize;
        let length = object
            .get("byteLength")
            .map_err(BridgeError::Exception)?
            .as_number()
            .unwrap_or(0.0) as usize;
        if let Some(info) = slag::buffer_info(&buffer)
            && !data.is_null()
        {
            unsafe {
                *data = info.block.data_ptr().add(offset).cast::<c_void>();
            }
        }
        if !bytelength.is_null() {
            unsafe {
                *bytelength = length;
            }
        }
        if !byte_offset.is_null() {
            unsafe {
                *byte_offset = offset;
            }
        }
        if !arraybuffer.is_null() {
            let handle = store_handle(call, env, buffer)?;
            unsafe {
                *arraybuffer = handle;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_dataview(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_view = eval_js(call, env, &format!("__h[{slot}] instanceof DataView"))?;
        store_bool_out(result, is_view.as_boolean().unwrap_or(false))
    }))
}

// ---------------------------------------------------------------------------
// Promises
// ---------------------------------------------------------------------------

struct Deferred {
    resolve_slot: usize,
    reject_slot: usize,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_promise(
    env: NapiEnvPtr,
    deferred: *mut NapiDeferred,
    promise: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if deferred.is_null() || promise.is_null() {
            return status_error(NAPI_INVALID_ARG, "pointer is null");
        }
        let handles = call.promise_capability().map_err(BridgeError::Exception)?;
        let env_ref = unsafe { &mut *env };
        let resolve_slot = next_ref_slot(env_ref);
        let reject_slot = next_ref_slot(env_ref);
        env_ref.ref_counts.extend([0, 0]);
        env_ref.ref_kinds.extend([RefKind::Weak, RefKind::Weak]);
        store_ref_slot(call, env, resolve_slot, handles.resolve)?;
        store_ref_slot(call, env, reject_slot, handles.reject)?;
        let deferred_ptr = Box::into_raw(Box::new(Deferred {
            resolve_slot,
            reject_slot,
        }));
        unsafe {
            *deferred = deferred_ptr.cast::<c_void>();
        }
        store_out(call, env, promise, handles.promise)
    }))
}

fn next_ref_slot(env: &mut NapiEnv) -> usize {
    let slot = env.next_ref;
    env.next_ref += 1;
    slot
}

unsafe fn settle_deferred(env: NapiEnvPtr, deferred: NapiDeferred, value: NapiValue, resolve: bool) -> i32 {
    status(with_env(env, |call, env| {
        if deferred.is_null() {
            return status_error(NAPI_INVALID_ARG, "deferred pointer is null");
        }
        let deferred = unsafe { &*(deferred as *const Deferred) };
        let value = load_handle(call, env, value)?;
        let settler_slot = if resolve {
            deferred.resolve_slot
        } else {
            deferred.reject_slot
        };
        let settler = load_ref_slot(call, env, settler_slot)?;
        call.promise_settle(settler, value).map_err(BridgeError::Exception)?;
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_resolve_deferred(env: NapiEnvPtr, deferred: NapiDeferred, resolution: NapiValue) -> i32 {
    unsafe { settle_deferred(env, deferred, resolution, true) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reject_deferred(env: NapiEnvPtr, deferred: NapiDeferred, rejection: NapiValue) -> i32 {
    unsafe { settle_deferred(env, deferred, rejection, false) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_promise(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_promise = eval_js(
            call,
            env,
            &format!("(typeof Promise !== 'undefined') && (__h[{slot}] instanceof Promise)"),
        )?;
        store_bool_out(result, is_promise.as_boolean().unwrap_or(false))
    }))
}

// ---------------------------------------------------------------------------
// Handle scopes and references
// ---------------------------------------------------------------------------

struct HandleScope {
    start: usize,
}

struct EscapableScope {
    start: usize,
    escaped: bool,
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_handle_scope(env: NapiEnvPtr, result: *mut NapiHandleScope) -> i32 {
    status(with_env(env, |_call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let env_ref = unsafe { &mut *env };
        let start = env_ref.next_handle;
        env_ref.scope_starts.push(start);
        let scope = Box::into_raw(Box::new(HandleScope { start }));
        unsafe {
            *result = scope.cast::<c_void>();
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_handle_scope(env: NapiEnvPtr, scope: NapiHandleScope) -> i32 {
    status(with_env(env, |call, env| {
        if scope.is_null() {
            return status_error(NAPI_INVALID_ARG, "scope pointer is null");
        }
        let scope = unsafe { Box::from_raw(scope as *mut HandleScope) };
        let env_ref = unsafe { &mut *env };
        if env_ref.scope_starts.last().copied() != Some(scope.start) {
            return status_error(NAPI_HANDLE_SCOPE_MISMATCH, "handle scopes closed out of order");
        }
        env_ref.scope_starts.pop();
        truncate_handles(call, env, scope.start)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_open_escapable_handle_scope(
    env: NapiEnvPtr,
    result: *mut NapiEscapableHandleScope,
) -> i32 {
    status(with_env(env, |_call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let env_ref = unsafe { &mut *env };
        let start = env_ref.next_handle;
        env_ref.scope_starts.push(start);
        let scope = Box::into_raw(Box::new(EscapableScope { start, escaped: false }));
        unsafe {
            *result = scope.cast::<c_void>();
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_close_escapable_handle_scope(env: NapiEnvPtr, scope: NapiEscapableHandleScope) -> i32 {
    status(with_env(env, |call, env| {
        if scope.is_null() {
            return status_error(NAPI_INVALID_ARG, "scope pointer is null");
        }
        let scope = unsafe { Box::from_raw(scope as *mut EscapableScope) };
        let env_ref = unsafe { &mut *env };
        if env_ref.scope_starts.last().copied() != Some(scope.start) {
            return status_error(NAPI_HANDLE_SCOPE_MISMATCH, "handle scopes closed out of order");
        }
        env_ref.scope_starts.pop();
        if scope.escaped {
            Ok(())
        } else {
            truncate_handles(call, env, scope.start)
        }
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_escape_handle(
    env: NapiEnvPtr,
    scope: NapiEscapableHandleScope,
    escapee: NapiValue,
    result: *mut NapiValue,
) -> i32 {
    status(with_env(env, |call, env| {
        if scope.is_null() || result.is_null() {
            return status_error(NAPI_INVALID_ARG, "pointer is null");
        }
        let scope_ref = unsafe { &mut *(scope as *mut EscapableScope) };
        if scope_ref.escaped {
            return status_error(NAPI_ESCAPE_CALLED_TWICE, "escape already called on this scope");
        }
        let value = load_handle(call, env, escapee)?;
        truncate_handles(call, env, scope_ref.start)?;
        let escaped = store_handle(call, env, value)?;
        scope_ref.escaped = true;
        unsafe {
            *result = escaped;
        }
        Ok(())
    }))
}

fn ref_slot(reference: NapiRef) -> BResult<usize> {
    if reference.is_null() {
        return status_error(NAPI_INVALID_ARG, "napi_ref is null");
    }
    Ok(reference as usize - 1)
}

fn weak_reference_capable(env: *mut NapiEnv, value: &JsValue) -> bool {
    let external = value
        .as_object()
        .is_some_and(|object| unsafe { (*env).externals.contains_key(&object.id()) });
    external || value.is_callable() || value.is_object() || value.type_name() == "symbol"
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_create_reference(
    env: NapiEnvPtr,
    value: NapiValue,
    initial_refcount: u32,
    result: *mut NapiRef,
) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = load_handle(call, env, value)?;
        let weak_capable = weak_reference_capable(env, &value);
        let env_ref = unsafe { &mut *env };
        if env_ref.requested_version < 10 && !weak_capable {
            return status_error(
                NAPI_INVALID_ARG,
                "napi_create_reference requires an object, function, external or symbol before Node-API 10",
            );
        }
        let kind = if weak_capable {
            RefKind::Weak
        } else {
            RefKind::ReleasedAtZero
        };
        let slot = next_ref_slot(env_ref);
        env_ref.ref_counts.push(initial_refcount);
        env_ref.ref_kinds.push(kind);
        let stored = if kind == RefKind::ReleasedAtZero && initial_refcount == 0 {
            JsValue::undefined()
        } else {
            value
        };
        store_ref_slot(call, env, slot, stored)?;
        unsafe {
            *result = (slot + 1) as NapiRef;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_delete_reference(env: NapiEnvPtr, reference: NapiRef) -> i32 {
    status(with_env(env, |call, env| {
        let slot = ref_slot(reference)?;
        let array = refs_array(env);
        call.set_property(array, JsValue::string(slot.to_string()), JsValue::undefined())
            .map_err(BridgeError::Exception)?;
        let env_ref = unsafe { &mut *env };
        if let Some(count) = env_ref.ref_counts.get_mut(slot) {
            *count = 0;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reference_ref(env: NapiEnvPtr, reference: NapiRef, result: *mut u32) -> i32 {
    status(with_env(env, |_call, env| {
        let slot = ref_slot(reference)?;
        let env_ref = unsafe { &mut *env };
        let kind = env_ref.ref_kinds.get(slot).copied().unwrap_or(RefKind::Weak);
        let Some(count) = env_ref.ref_counts.get_mut(slot) else {
            return status_error(NAPI_INVALID_ARG, "unknown napi_ref");
        };
        if kind == RefKind::ReleasedAtZero && *count == 0 {
            return status_error(NAPI_GENERIC_FAILURE, "reference value has been released");
        }
        *count = count.saturating_add(1);
        if !result.is_null() {
            unsafe {
                *result = *count;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_reference_unref(env: NapiEnvPtr, reference: NapiRef, result: *mut u32) -> i32 {
    status(with_env(env, |call, env| {
        let slot = ref_slot(reference)?;
        let env_ref = unsafe { &mut *env };
        let kind = env_ref.ref_kinds.get(slot).copied().unwrap_or(RefKind::Weak);
        let new_count = {
            let Some(count) = env_ref.ref_counts.get_mut(slot) else {
                return status_error(NAPI_INVALID_ARG, "unknown napi_ref");
            };
            if *count == 0 {
                return status_error(NAPI_GENERIC_FAILURE, "reference count is already zero");
            }
            *count -= 1;
            *count
        };
        if new_count == 0 && kind == RefKind::ReleasedAtZero {
            store_ref_slot(call, env, slot, JsValue::undefined())?;
        }
        if !result.is_null() {
            unsafe {
                *result = new_count;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_reference_value(env: NapiEnvPtr, reference: NapiRef, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let slot = ref_slot(reference)?;
        let env_ref = unsafe { &*env };
        let kind = env_ref.ref_kinds.get(slot).copied().unwrap_or(RefKind::Weak);
        let count = env_ref.ref_counts.get(slot).copied().unwrap_or(0);
        if kind == RefKind::ReleasedAtZero && count == 0 {
            unsafe {
                *result = ptr::null_mut();
            }
            return Ok(());
        }
        let value = load_ref_slot(call, env, slot)?;
        store_out(call, env, result, value)
    }))
}

// ---------------------------------------------------------------------------
// Exceptions and errors
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw(env: NapiEnvPtr, error: NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let value = load_handle(call, env, error)?;
        let message = value
            .as_string()
            .unwrap_or_else(|| "Node-API threw a JS value".to_owned());
        unsafe {
            set_pending_error(env, value, message);
        }
        Ok(())
    }))
}

unsafe fn throw_error_common(env: NapiEnvPtr, code: *const c_char, msg: *const c_char, kind: &str) -> i32 {
    status(with_env(env, |call, env| {
        let code = if code.is_null() {
            None
        } else {
            Some(unsafe { read_utf8(code, NAPI_AUTO_LENGTH) }.unwrap_or_default())
        };
        let message = if msg.is_null() {
            String::new()
        } else {
            unsafe { read_utf8(msg, NAPI_AUTO_LENGTH) }.unwrap_or_default()
        };
        let error = unsafe { make_error(call, env, kind, code, &message) }?;
        unsafe {
            set_pending_error(env, error, message);
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_error(env: NapiEnvPtr, code: *const c_char, msg: *const c_char) -> i32 {
    unsafe { throw_error_common(env, code, msg, "Error") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_type_error(env: NapiEnvPtr, code: *const c_char, msg: *const c_char) -> i32 {
    unsafe { throw_error_common(env, code, msg, "TypeError") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_throw_range_error(env: NapiEnvPtr, code: *const c_char, msg: *const c_char) -> i32 {
    unsafe { throw_error_common(env, code, msg, "RangeError") }
}

#[cfg(feature = "napi9")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn node_api_throw_syntax_error(env: NapiEnvPtr, code: *const c_char, msg: *const c_char) -> i32 {
    unsafe { throw_error_common(env, code, msg, "SyntaxError") }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_error(env: NapiEnvPtr, value: NapiValue, result: *mut bool) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(value)?;
        let is_error = eval_js(call, env, &format!("__h[{slot}] instanceof Error"))?;
        store_bool_out(result, is_error.as_boolean().unwrap_or(false))
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_is_exception_pending(env: NapiEnvPtr, result: *mut bool) -> i32 {
    if env.is_null() || result.is_null() {
        return NAPI_INVALID_ARG;
    }
    unsafe {
        *result = (*(env as *mut NapiEnv)).pending_exception.is_some();
    }
    NAPI_OK
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_get_and_clear_last_exception(env: NapiEnvPtr, result: *mut NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let value = match unsafe { (*env).pending_exception.take() } {
            Some(error) => match error.value {
                Some(value) => JsValue::from(value),
                None => eval_js(call, env, &format!("new Error({:?})", error.message))?,
            },
            None => JsValue::undefined(),
        };
        store_out(call, env, result, value)
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_fatal_error(
    location: *const c_char,
    location_len: usize,
    message: *const c_char,
    message_len: usize,
) {
    let location = unsafe { read_utf8(location, location_len) }.unwrap_or_default();
    let message = unsafe { read_utf8(message, message_len) }.unwrap_or_default();
    eprintln!("Node-API fatal error at {location}: {message}");
    std::process::abort();
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_module_register(module: *mut NapiModule) {
    LEGACY_MODULE.with(|slot| slot.set(module as *const NapiModule));
}

// ---------------------------------------------------------------------------
// Wrapping, finalizers and cleanup hooks
// ---------------------------------------------------------------------------

fn object_id(call: &Api<'_, '_>, env: *mut NapiEnv, value: NapiValue) -> BResult<u64> {
    let value = load_handle(call, env, value)?;
    let Some(object) = value.as_object() else {
        return status_error(NAPI_OBJECT_EXPECTED, "value is not an object");
    };
    Ok(object.id())
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_wrap(
    env: NapiEnvPtr,
    js_object: NapiValue,
    native_object: *mut c_void,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiRef,
) -> i32 {
    status(with_env(env, |call, env| {
        let id = object_id(call, env, js_object)?;
        unsafe {
            let env_ref = &mut *env;
            if env_ref.wraps.contains_key(&id) {
                return status_error(NAPI_INVALID_ARG, "object is already wrapped");
            }
            env_ref.wraps.insert(
                id,
                WrapRecord {
                    native: native_object,
                    finalize: finalize_cb,
                    hint: finalize_hint,
                },
            );
        }
        if !result.is_null() {
            let value = load_handle(call, env, js_object)?;
            let env_ref = unsafe { &mut *env };
            let slot = next_ref_slot(env_ref);
            env_ref.ref_counts.push(1);
            env_ref.ref_kinds.push(RefKind::Weak);
            store_ref_slot(call, env, slot, value)?;
            unsafe {
                *result = (slot + 1) as NapiRef;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_unwrap(env: NapiEnvPtr, js_object: NapiValue, result: *mut *mut c_void) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let id = object_id(call, env, js_object)?;
        let Some(record) = (unsafe { (*env).wraps.get(&id) }) else {
            return status_error(NAPI_INVALID_ARG, "object is not wrapped");
        };
        unsafe {
            *result = record.native;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_wrap(env: NapiEnvPtr, js_object: NapiValue, result: *mut *mut c_void) -> i32 {
    status(with_env(env, |call, env| {
        if result.is_null() {
            return status_error(NAPI_INVALID_ARG, "result pointer is null");
        }
        let id = object_id(call, env, js_object)?;
        let Some(record) = (unsafe { (*env).wraps.remove(&id) }) else {
            return status_error(NAPI_INVALID_ARG, "object is not wrapped");
        };
        unsafe {
            *result = record.native;
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_finalizer(
    env: NapiEnvPtr,
    js_object: NapiValue,
    finalize_data: *mut c_void,
    finalize_cb: NapiFinalize,
    finalize_hint: *mut c_void,
    result: *mut NapiRef,
) -> i32 {
    status(with_env(env, |call, env| {
        let id = object_id(call, env, js_object)?;
        unsafe {
            (*env).finalizers.push(FinalizerRecord {
                object_id: id,
                data: finalize_data,
                finalize: finalize_cb,
                hint: finalize_hint,
            });
        }
        if !result.is_null() {
            let value = load_handle(call, env, js_object)?;
            let env_ref = unsafe { &mut *env };
            let slot = next_ref_slot(env_ref);
            env_ref.ref_counts.push(1);
            env_ref.ref_kinds.push(RefKind::Weak);
            store_ref_slot(call, env, slot, value)?;
            unsafe {
                *result = (slot + 1) as NapiRef;
            }
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_add_env_cleanup_hook(env: NapiEnvPtr, fun: NapiCleanupHook, arg: *mut c_void) -> i32 {
    status(with_env(env, |_call, env| {
        if fun.is_none() {
            return status_error(NAPI_INVALID_ARG, "cleanup hook is null");
        }
        unsafe {
            (*env).cleanup_hooks.push(CleanupHook { function: fun, arg });
        }
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_remove_env_cleanup_hook(env: NapiEnvPtr, fun: NapiCleanupHook, arg: *mut c_void) -> i32 {
    status(with_env(env, |_call, env| {
        let hooks = unsafe { &mut (*env).cleanup_hooks };
        let Some(position) = hooks
            .iter()
            .position(|hook| hook.function.map(|f| f as usize) == fun.map(|f| f as usize) && hook.arg == arg)
        else {
            return status_error(NAPI_INVALID_ARG, "cleanup hook is not registered");
        };
        hooks.remove(position);
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_object_freeze(env: NapiEnvPtr, object: NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(object)?;
        let _ = eval_js(call, env, &format!("Object.freeze(__h[{slot}])"))?;
        Ok(())
    }))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn napi_object_seal(env: NapiEnvPtr, object: NapiValue) -> i32 {
    status(with_env(env, |call, env| {
        let slot = handle_slot(object)?;
        let _ = eval_js(call, env, &format!("Object.seal(__h[{slot}])"))?;
        Ok(())
    }))
}
