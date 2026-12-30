//! `HostBuilder`: the extension surface a host plugin uses to add native
//! globals, built-in ES modules and launch hooks before an app runs.
//!
//! Everything registered here runs on GPUI's UI thread, like the rest of the
//! host. Callbacks receive Slag's `FunctionCall`/`JsValue` directly so a host
//! crate does not need a second ABI.

use std::collections::HashSet;
use std::sync::Arc;

use slag::{Context, FunctionCall, HostFn, JsError, JsValue};

use crate::native::NativeAssets;
use crate::net::NetTransport;

/// The result of a host registration call: an error message for diagnostics.
pub type HostResult = Result<(), String>;

/// Builds a fresh [`HostBuilder`] for one realm; dev reload calls it again so
/// plugin registrations are reinstalled on the new realm (ADR 016).
pub type HostFactory = std::rc::Rc<dyn Fn() -> Result<HostBuilder, String>>;

/// A project's Rust extension (ADR 015): the trait a host plugin implements to
/// add globals, built-in ES modules and launch hooks before an app runs.
///
/// `#[korvid::plugin]` on the implementing type exports the `korvid_plugin()`
/// symbol the generated host crate calls; the stock runner uses [`NullPlugin`].
pub trait HostPlugin {
    fn register(&self, host: &mut HostBuilder) -> HostResult;
}

/// The stock runner's plugin: it adds nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct NullPlugin;

impl HostPlugin for NullPlugin {
    fn register(&self, _host: &mut HostBuilder) -> HostResult {
        Ok(())
    }
}

pub(crate) struct HostFnDef {
    pub(crate) name: String,
    pub(crate) arity: u32,
    pub(crate) callback: HostFn,
}

/// A built-in ES module being assembled for `HostBuilder::register_module`.
pub struct HostModule {
    pub(crate) specifier: String,
    pub(crate) exports: Vec<HostFnDef>,
}

impl HostModule {
    /// A module being assembled; the caller validates the specifier first.
    pub(crate) fn new(specifier: String) -> Self {
        Self {
            specifier,
            exports: Vec::new(),
        }
    }

    /// Export a native function under `name` (an ASCII JavaScript identifier).
    pub fn export_fn<F>(&mut self, name: impl Into<String>, arity: u32, callback: F) -> HostResult
    where
        F: Fn(&FunctionCall<'_>) -> Result<JsValue, JsError> + 'static,
    {
        let name = name.into();
        self.validate_export_name(&name)?;
        self.push_export(name, arity, Box::new(callback));
        Ok(())
    }

    pub(crate) fn validate_export_name(&self, name: &str) -> HostResult {
        if !is_valid_identifier(name) {
            return Err(format!("export name `{name}` is not a valid JavaScript identifier"));
        }
        if self.exports.iter().any(|export| export.name == name) {
            return Err(format!("host module `{}` already exports `{name}`", self.specifier));
        }
        Ok(())
    }

    pub(crate) fn push_export(&mut self, name: String, arity: u32, callback: HostFn) {
        self.exports.push(HostFnDef { name, arity, callback });
    }
}

/// A callback run against the Slag context after the JS prelude loads.
pub(crate) type LaunchHook = Box<dyn FnOnce(&mut Context) -> HostResult>;

/// A callback receiving the bundle's admitted native assets before JS runs.
pub(crate) type NativeAssetsHook = Box<dyn FnOnce(NativeAssets) -> HostResult>;

/// Collects a host crate's native surface for one app run.
#[derive(Default)]
pub struct HostBuilder {
    pub(crate) globals: Vec<HostFnDef>,
    pub(crate) modules: Vec<HostModule>,
    pub(crate) launch_hooks: Vec<LaunchHook>,
    pub(crate) native_assets_hooks: Vec<NativeAssetsHook>,
    pub(crate) net_transport: Option<Arc<dyn NetTransport>>,
}

impl HostBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a global function on `globalThis` (for example
    /// `host.register_fn("host_platform", 0, |_call| Ok(korvid::slag::JsValue::string(std::env::consts::OS)))?`).
    pub fn register_fn<F>(&mut self, name: impl Into<String>, arity: u32, callback: F) -> HostResult
    where
        F: Fn(&FunctionCall<'_>) -> Result<JsValue, JsError> + 'static,
    {
        let name = name.into();
        self.validate_global_name(&name)?;
        self.push_global(name, arity, Box::new(callback));
        Ok(())
    }

    pub(crate) fn validate_global_name(&self, name: &str) -> HostResult {
        if !is_valid_identifier(name) {
            return Err(format!("global `{name}` is not a valid JavaScript identifier"));
        }
        if name.starts_with("__korvid") {
            return Err(format!("global `{name}` is reserved for the Korvid bridge"));
        }
        if self.globals.iter().any(|global| global.name == name) {
            return Err(format!("global `{name}` is already registered"));
        }
        Ok(())
    }

    pub(crate) fn push_global(&mut self, name: String, arity: u32, callback: HostFn) {
        self.globals.push(HostFnDef { name, arity, callback });
    }

    /// Register a built-in ES module importable as `specifier`. A project that
    /// carries a host plugin may import any bare specifier; the plugin decides
    /// which modules exist (ADR 015).
    pub fn register_module(
        &mut self,
        specifier: impl Into<String>,
        build: impl FnOnce(&mut HostModule) -> HostResult,
    ) -> HostResult {
        let specifier = specifier.into();
        self.validate_module_specifier(&specifier)?;
        let mut module = HostModule::new(specifier);
        build(&mut module)?;
        self.push_module(module);
        Ok(())
    }

    pub(crate) fn validate_module_specifier(&self, specifier: &str) -> HostResult {
        if !is_valid_module_specifier(specifier) {
            return Err(format!("`{specifier}` is not a valid host module specifier"));
        }
        if self.modules.iter().any(|module| module.specifier == specifier) {
            return Err(format!("host module `{specifier}` is already registered"));
        }
        Ok(())
    }

    pub(crate) fn push_module(&mut self, module: HostModule) {
        self.modules.push(module);
    }

    /// Install a custom network transport (ADR 021). Tests use a deterministic
    /// fake; host plugins may supply their own client. Defaults to the built-in
    /// blocking transport when `[capabilities] net` is enabled.
    pub fn net_transport(&mut self, transport: Arc<dyn NetTransport>) -> HostResult {
        if self.net_transport.is_some() {
            return Err("network transport is already set".to_owned());
        }
        self.net_transport = Some(transport);
        Ok(())
    }

    /// Install a hook that runs once with the Slag `Context` after the prelude
    /// is evaluated and before the app's entry module is compiled.
    pub fn on_launch<F>(&mut self, hook: F) -> HostResult
    where
        F: FnOnce(&mut Context) -> HostResult + 'static,
    {
        self.launch_hooks.push(Box::new(hook));
        Ok(())
    }

    /// Install a hook that runs once per realm with the bundle's admitted
    /// native assets before JS evaluation (ADR 027). Adapters use it to locate
    /// and materialize packaged shared libraries for their host functions.
    pub fn on_native_assets<F>(&mut self, hook: F) -> HostResult
    where
        F: FnOnce(NativeAssets) -> HostResult + 'static,
    {
        self.native_assets_hooks.push(Box::new(hook));
        Ok(())
    }

    pub(crate) fn module_specifiers(&self) -> HashSet<String> {
        self.modules.iter().map(|module| module.specifier.clone()).collect()
    }

    /// Merge registrations built by the plugin bridge into this builder,
    /// keeping the same validation as direct registration.
    pub(crate) fn append_from(&mut self, other: HostBuilder) -> HostResult {
        let HostBuilder {
            globals,
            modules,
            launch_hooks,
            native_assets_hooks,
            net_transport,
        } = other;
        for global in globals {
            self.validate_global_name(&global.name)?;
            self.push_global(global.name, global.arity, global.callback);
        }
        for module in modules {
            self.validate_module_specifier(&module.specifier)?;
            self.push_module(module);
        }
        if let Some(transport) = net_transport {
            self.net_transport(transport)?;
        }
        self.launch_hooks.extend(launch_hooks);
        self.native_assets_hooks.extend(native_assets_hooks);
        Ok(())
    }
}

pub(crate) fn is_valid_identifier(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
        return false;
    }
    characters.all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '$')
}

fn is_valid_module_specifier(specifier: &str) -> bool {
    if specifier.is_empty()
        || specifier == "korvid"
        || specifier.starts_with("korvid/")
        || specifier.starts_with("node:")
    {
        return false;
    }
    specifier.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '$'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number() -> Result<JsValue, JsError> {
        Ok(JsValue::number(1.0))
    }

    #[test]
    fn registers_globals_modules_and_hooks() -> Result<(), String> {
        let mut host = HostBuilder::new();
        host.register_fn("host_platform", 0, |_call| number())?;
        host.register_module("my_native", |module| {
            module.export_fn("one", 0, |_call| number())?;
            module.export_fn("two", 1, |_call| number())?;
            Ok(())
        })?;
        host.on_launch(|_context| Ok(()))?;
        assert_eq!(host.globals.len(), 1);
        assert_eq!(host.modules.len(), 1);
        assert_eq!(host.modules[0].exports.len(), 2);
        assert_eq!(host.launch_hooks.len(), 1);
        assert!(host.module_specifiers().contains("my_native"));
        Ok(())
    }

    #[test]
    fn rejects_invalid_and_duplicate_registrations() {
        let mut host = HostBuilder::new();
        assert!(host.register_fn("", 0, |_call| number()).is_err());
        assert!(host.register_fn("not valid", 0, |_call| number()).is_err());
        assert!(host.register_fn("1st", 0, |_call| number()).is_err());
        assert!(host.register_fn("__korvid_host", 0, |_call| number()).is_err());
        assert!(host.register_fn("host_platform", 0, |_call| number()).is_ok());
        let duplicate = match host.register_fn("host_platform", 0, |_call| number()) {
            Ok(()) => panic!("duplicate global must fail"),
            Err(error) => error,
        };
        assert!(duplicate.contains("already registered"), "{duplicate}");

        for specifier in [
            "",
            "korvid",
            "korvid/test",
            "node:path",
            "./native",
            "../native",
            "a//b",
            "a/../b",
            "a b",
        ] {
            let result = host.register_module(specifier, |_module| Ok(()));
            assert!(result.is_err(), "`{specifier}` should be rejected");
        }
        assert!(host.register_module("my_native", |_module| Ok(())).is_ok());
        let duplicate = match host.register_module("my_native", |_module| Ok(())) {
            Ok(()) => panic!("duplicate module must fail"),
            Err(error) => error,
        };
        assert!(duplicate.contains("already registered"), "{duplicate}");

        let bad_export = match host.register_module("other", |module| module.export_fn("a-b", 0, |_call| number())) {
            Ok(()) => panic!("an invalid export name must fail"),
            Err(error) => error,
        };
        assert!(bad_export.contains("not a valid JavaScript identifier"), "{bad_export}");
        let duplicate_export = match host.register_module("third", |module| {
            module.export_fn("value", 0, |_call| number())?;
            module.export_fn("value", 0, |_call| number())
        }) {
            Ok(()) => panic!("a duplicate export must fail"),
            Err(error) => error,
        };
        assert!(duplicate_export.contains("already exports"), "{duplicate_export}");
    }
}
