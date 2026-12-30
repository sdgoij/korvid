//! The safe plugin-side registration builder and the C-ABI trampolines.
//!
//! Audited FFI boundary (ADR 024): the trampoline pointer conversions carry
//! `SAFETY:` notes.
#![allow(unsafe_code)]

use std::any::Any;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::call::{PluginCall, PluginContext, PluginNativeAssets, PluginValue, launch_parts, raw_call_parts};
use crate::ffi::{
    ABI_VERSION, AbiStatus, AbiString, Callback, LaunchCallback, NativeAssetOps, NativeAssetsCallback, RawCall,
    RawLaunchContext, RawResult, RegisterTable,
};

/// What a dynamic plugin implements; mirrors `korvid::HostPlugin` without
/// linking the host crate or its runtime dependencies.
pub trait Plugin {
    fn register(&self, host: &mut PluginHost) -> Result<(), String>;
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => match payload.downcast::<&'static str>() {
            Ok(message) => (*message).to_owned(),
            Err(_) => "plugin panicked".to_owned(),
        },
    }
}

fn error_string(message: String) -> AbiString {
    AbiString::from_text(&if message.is_empty() {
        "plugin error".to_owned()
    } else {
        message
    })
}

/// The plugin-side registration handle passed into [`Plugin::register`].
pub struct PluginHost {
    table: *const RegisterTable,
    host: *mut c_void,
}

impl PluginHost {
    pub(crate) fn from_raw(table: *const RegisterTable, host: *mut c_void) -> Result<Self, String> {
        if table.is_null() {
            return Err("plugin registration table is null".to_owned());
        }
        if host.is_null() {
            return Err("plugin registration host handle is null".to_owned());
        }
        // SAFETY: the host passes a valid table for the duration of the
        // registration call.
        let table_ref = unsafe { &*table };
        if table_ref.version != ABI_VERSION {
            return Err(format!(
                "plugin ABI mismatch: host table version {}, plugin version {ABI_VERSION}",
                table_ref.version
            ));
        }
        Ok(Self { table, host })
    }

    fn table(&self) -> &RegisterTable {
        // SAFETY: `from_raw` validated the pointer and it is valid for the
        // whole registration call.
        unsafe { &*self.table }
    }

    /// Register a global function on `globalThis`.
    pub fn register_fn<F>(&mut self, name: &str, arity: u32, callback: F) -> Result<(), String>
    where
        F: Fn(&PluginCall<'_>) -> Result<PluginValue, String> + 'static,
    {
        let boxed = Box::into_raw(Box::new(callback));
        let raw_callback = Callback {
            function: call_trampoline::<F>,
            userdata: boxed.cast::<c_void>(),
            drop_userdata: Some(drop_box::<F>),
        };
        (self.table().register_fn)(self.host, name.as_ptr(), name.len(), arity, raw_callback).into_result()
    }

    /// Register a built-in ES module importable as `specifier`.
    pub fn register_module(
        &mut self,
        specifier: &str,
        build: impl FnOnce(&mut PluginModule) -> Result<(), String>,
    ) -> Result<(), String> {
        let begin = (self.table().module_begin)(self.host, specifier.as_ptr(), specifier.len());
        begin.status.into_result()?;
        let mut module = PluginModule {
            table: self.table,
            host: self.host,
            module_id: begin.module_id,
            active: true,
        };
        match build(&mut module) {
            Ok(()) => module.commit(),
            Err(error) => {
                module.abort();
                Err(error)
            }
        }
    }

    /// Install a hook that runs once with the Slag context after the prelude.
    pub fn on_launch<F>(&mut self, hook: F) -> Result<(), String>
    where
        F: FnOnce(&mut PluginContext<'_>) -> Result<(), String> + 'static,
    {
        let boxed = Box::into_raw(Box::new(Some(hook)));
        let raw_callback = LaunchCallback {
            function: launch_trampoline::<F>,
            userdata: boxed.cast::<c_void>(),
            drop_userdata: Some(drop_box::<Option<F>>),
        };
        (self.table().on_launch)(self.host, raw_callback).into_result()
    }

    /// Install a hook that receives the bundle's admitted native assets before
    /// the app runs. The view is only valid inside the hook.
    pub fn on_native_assets<F>(&mut self, hook: F) -> Result<(), String>
    where
        F: FnOnce(&PluginNativeAssets<'_>) -> Result<(), String> + 'static,
    {
        let boxed = Box::into_raw(Box::new(Some(hook)));
        let raw_callback = NativeAssetsCallback {
            function: native_assets_trampoline::<F>,
            userdata: boxed.cast::<c_void>(),
            drop_userdata: Some(drop_box::<Option<F>>),
        };
        (self.table().on_native_assets)(self.host, raw_callback).into_result()
    }
}

/// A module registration in progress; dropping without committing aborts it.
pub struct PluginModule {
    table: *const RegisterTable,
    host: *mut c_void,
    module_id: u64,
    active: bool,
}

impl PluginModule {
    fn table(&self) -> &RegisterTable {
        // SAFETY: the table is valid for the registration call that owns this
        // builder.
        unsafe { &*self.table }
    }

    /// Export a native function from this module.
    pub fn export_fn<F>(&mut self, name: &str, arity: u32, callback: F) -> Result<(), String>
    where
        F: Fn(&PluginCall<'_>) -> Result<PluginValue, String> + 'static,
    {
        let boxed = Box::into_raw(Box::new(callback));
        let raw_callback = Callback {
            function: call_trampoline::<F>,
            userdata: boxed.cast::<c_void>(),
            drop_userdata: Some(drop_box::<F>),
        };
        (self.table().module_export_fn)(
            self.host,
            self.module_id,
            name.as_ptr(),
            name.len(),
            arity,
            raw_callback,
        )
        .into_result()
    }

    fn commit(mut self) -> Result<(), String> {
        self.active = false;
        (self.table().module_commit)(self.host, self.module_id).into_result()
    }

    fn abort(&mut self) {
        if self.active {
            self.active = false;
            (self.table().module_abort)(self.host, self.module_id);
        }
    }
}

impl Drop for PluginModule {
    fn drop(&mut self) {
        self.abort();
    }
}

unsafe extern "C" fn drop_box<T>(ptr: *mut c_void) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr` came from `Box::into_raw(Box::new(T))` in this crate.
    unsafe { drop(Box::from_raw(ptr as *mut T)) };
}

unsafe extern "C" fn call_trampoline<F>(userdata: *mut c_void, call: *const RawCall) -> RawResult
where
    F: Fn(&PluginCall<'_>) -> Result<PluginValue, String> + 'static,
{
    if userdata.is_null() {
        return RawResult {
            value: 0,
            error: error_string("plugin callback userdata is null".to_owned()),
        };
    }
    // SAFETY: `userdata` is the Box<F> created by `PluginHost::register_fn` or
    // `PluginModule::export_fn`, live for the callback duration.
    let callback = unsafe { &*(userdata as *const F) };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let Some((ops, this, args)) = raw_call_parts(call) else {
            return Err("plugin callback received an invalid call frame".to_owned());
        };
        callback(&PluginCall::new(ops, this, args))
    }));
    match outcome {
        Ok(Ok(value)) => RawResult {
            value: value.bits(),
            error: AbiString::EMPTY,
        },
        Ok(Err(message)) => RawResult {
            value: 0,
            error: error_string(message),
        },
        Err(payload) => RawResult {
            value: 0,
            error: error_string(panic_message(payload)),
        },
    }
}

unsafe extern "C" fn launch_trampoline<F>(userdata: *mut c_void, raw: *const RawLaunchContext) -> AbiStatus
where
    F: FnOnce(&mut PluginContext<'_>) -> Result<(), String> + 'static,
{
    if userdata.is_null() {
        return AbiStatus::from_result(Err("plugin launch hook userdata is null".to_owned()));
    }
    // SAFETY: `userdata` is the Box<Option<F>> created by `PluginHost::on_launch`.
    let slot = unsafe { &mut *(userdata as *mut Option<F>) };
    let Some(hook) = slot.take() else {
        return AbiStatus::from_result(Err("plugin launch hook was called twice".to_owned()));
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let Some((ops, launch_ops, host)) = launch_parts(raw) else {
            return Err("plugin launch hook received an invalid context".to_owned());
        };
        let mut context = PluginContext::new(ops, launch_ops, host);
        hook(&mut context)
    }));
    match outcome {
        Ok(result) => AbiStatus::from_result(result),
        Err(payload) => AbiStatus::from_result(Err(panic_message(payload))),
    }
}

unsafe extern "C" fn native_assets_trampoline<F>(
    userdata: *mut c_void,
    handle: *mut c_void,
    ops: *const NativeAssetOps,
) -> AbiStatus
where
    F: FnOnce(&PluginNativeAssets<'_>) -> Result<(), String> + 'static,
{
    if userdata.is_null() {
        return AbiStatus::from_result(Err("native assets hook userdata is null".to_owned()));
    }
    if ops.is_null() {
        return AbiStatus::from_result(Err("native assets hook ops table is null".to_owned()));
    }
    // SAFETY: `userdata` is the Box<Option<F>> created by
    // `PluginHost::on_native_assets`.
    let slot = unsafe { &mut *(userdata as *mut Option<F>) };
    let Some(hook) = slot.take() else {
        return AbiStatus::from_result(Err("native assets hook was called twice".to_owned()));
    };
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: the host passes a valid ops table for the hook duration.
        let assets = PluginNativeAssets::new(handle, unsafe { &*ops })?;
        hook(&assets)
    }));
    match outcome {
        Ok(result) => AbiStatus::from_result(result),
        Err(payload) => AbiStatus::from_result(Err(panic_message(payload))),
    }
}

/// Called by the generated `__korvid_plugin_register` function (and by the
/// static host adapter) to run a plugin's registration against a host table.
pub fn register_plugin<T: Plugin>(plugin: T, table: *const RegisterTable, host: *mut c_void) -> AbiStatus {
    register_plugin_ref(&plugin, table, host)
}

/// Like [`register_plugin`], borrowing the plugin instead of taking ownership.
/// The static host adapter uses this to run one [`Plugin`] implementation for
/// both linked and dynamic plugins (ADR 024).
pub fn register_plugin_ref<P: Plugin + ?Sized>(
    plugin: &P,
    table: *const RegisterTable,
    host: *mut c_void,
) -> AbiStatus {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut host = PluginHost::from_raw(table, host)?;
        plugin.register(&mut host)
    }));
    match outcome {
        Ok(result) => AbiStatus::from_result(result),
        Err(payload) => AbiStatus::from_result(Err(panic_message(payload))),
    }
}

/// Export the plugin entry points for `$ty`: the `korvid_plugin()`
/// constructor the generated static host calls (adapted through `korvid`'s
/// blanket `HostPlugin` implementation) and `__korvid_plugin_register` for
/// the generated dynamic wrapper.
///
/// One implementation of the [`Plugin`] trait therefore serves both the
/// linked static host and the dev-only dynamic cdylib (ADR 024).
#[macro_export]
macro_rules! export_plugin {
    ($ty:ty) => {
        $crate::export_plugin!($ty, <$ty as ::core::default::Default>::default());
    };
    ($ty:ty, $value:expr) => {
        /// The project's plugin instance for the generated static host.
        /// Generated by `korvid_plugin::export_plugin!`; not called directly.
        #[doc(hidden)]
        pub fn korvid_plugin() -> $ty {
            let plugin: $ty = $value;
            plugin
        }

        #[doc(hidden)]
        pub fn __korvid_plugin_register(
            table: *const $crate::RegisterTable,
            host: *mut ::std::ffi::c_void,
        ) -> $crate::AbiStatus {
            let plugin = korvid_plugin();
            $crate::register_plugin::<$ty>(plugin, table, host)
        }
    };
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::*;
    use crate::ffi::{AbiString, HostOps};

    struct EmptyPlugin;

    impl Plugin for EmptyPlugin {
        fn register(&self, _host: &mut PluginHost) -> Result<(), String> {
            Ok(())
        }
    }

    struct PanickingPlugin;

    impl Plugin for PanickingPlugin {
        fn register(&self, _host: &mut PluginHost) -> Result<(), String> {
            panic!("register boom");
        }
    }

    extern "C" fn dummy_register(_: *mut c_void, _: *const u8, _: usize, _: u32, _: Callback) -> AbiStatus {
        AbiStatus::OK
    }

    extern "C" fn dummy_module_begin(_: *mut c_void, _: *const u8, _: usize) -> crate::ffi::ModuleBeginResult {
        crate::ffi::ModuleBeginResult {
            module_id: 0,
            status: AbiStatus::OK,
        }
    }

    extern "C" fn dummy_module_export(
        _: *mut c_void,
        _: u64,
        _: *const u8,
        _: usize,
        _: u32,
        _: Callback,
    ) -> AbiStatus {
        AbiStatus::OK
    }

    extern "C" fn dummy_module_commit(_: *mut c_void, _: u64) -> AbiStatus {
        AbiStatus::OK
    }

    extern "C" fn dummy_module_abort(_: *mut c_void, _: u64) {}

    extern "C" fn dummy_on_launch(_: *mut c_void, _: LaunchCallback) -> AbiStatus {
        AbiStatus::OK
    }

    extern "C" fn dummy_on_native_assets(_: *mut c_void, _: NativeAssetsCallback) -> AbiStatus {
        AbiStatus::OK
    }

    static DUMMY_TABLE: RegisterTable = RegisterTable {
        version: ABI_VERSION,
        register_fn: dummy_register,
        module_begin: dummy_module_begin,
        module_export_fn: dummy_module_export,
        module_commit: dummy_module_commit,
        module_abort: dummy_module_abort,
        on_launch: dummy_on_launch,
        on_native_assets: dummy_on_native_assets,
    };

    extern "C" fn dummy_undefined() -> u64 {
        0
    }

    extern "C" fn dummy_null() -> u64 {
        0
    }

    extern "C" fn dummy_boolean(_: bool) -> u64 {
        0
    }

    extern "C" fn dummy_number(_: f64) -> u64 {
        0
    }

    extern "C" fn dummy_string(_: *const u8, _: usize) -> u64 {
        0
    }

    extern "C" fn dummy_kind(_: u64) -> u32 {
        0
    }

    extern "C" fn dummy_as_boolean(_: u64, _: *mut bool) -> bool {
        false
    }

    extern "C" fn dummy_as_number(_: u64, _: *mut f64) -> bool {
        false
    }

    extern "C" fn dummy_as_string(_: u64) -> AbiString {
        AbiString::EMPTY
    }

    extern "C" fn dummy_type_name(_: u64) -> AbiString {
        AbiString::EMPTY
    }

    static DUMMY_OPS: HostOps = HostOps {
        version: ABI_VERSION,
        value_undefined: dummy_undefined,
        value_null: dummy_null,
        value_boolean: dummy_boolean,
        value_number: dummy_number,
        value_string: dummy_string,
        value_kind: dummy_kind,
        value_as_boolean: dummy_as_boolean,
        value_as_number: dummy_as_number,
        value_as_string: dummy_as_string,
        value_type_name: dummy_type_name,
    };

    fn panicking_callback(_call: &PluginCall<'_>) -> Result<PluginValue, String> {
        panic!("callback boom");
    }

    type TestCallback = fn(&PluginCall<'_>) -> Result<PluginValue, String>;

    #[test]
    fn rejection_of_a_null_table_is_an_error_status() {
        let status = register_plugin(EmptyPlugin, std::ptr::null(), std::ptr::null_mut());
        assert!(!status.is_ok());
        assert!(status.into_result().is_err());
    }

    mod macro_export {
        use super::{Plugin, PluginHost};

        pub struct Demo;

        impl Plugin for Demo {
            fn register(&self, _host: &mut PluginHost) -> Result<(), String> {
                Ok(())
            }
        }

        crate::export_plugin!(Demo, Demo);
    }

    #[test]
    fn export_plugin_generates_the_static_host_constructor() {
        let _plugin: macro_export::Demo = macro_export::korvid_plugin();
    }

    #[test]
    fn a_panic_during_registration_becomes_an_error_status() {
        let host = std::ptr::dangling_mut::<c_void>();
        let status = register_plugin(PanickingPlugin, &DUMMY_TABLE, host);
        assert!(!status.is_ok());
        let message = status.into_result().err().unwrap_or_default();
        assert!(message.contains("register boom"), "{message}");
    }

    #[test]
    fn a_panic_in_a_callback_becomes_an_error_result() {
        let raw = RawCall {
            ops: &DUMMY_OPS,
            this: 0,
            args: std::ptr::null(),
            argc: 0,
        };
        let boxed: Box<TestCallback> = Box::new(panicking_callback);
        let userdata = Box::into_raw(boxed).cast::<c_void>();
        let result = unsafe { call_trampoline::<TestCallback>(userdata, &raw) };
        drop(unsafe { Box::from_raw(userdata.cast::<TestCallback>()) });
        assert!(!result.error.is_null());
        let message = result.error.into_string();
        assert!(message.contains("callback boom"), "{message}");
    }
}
