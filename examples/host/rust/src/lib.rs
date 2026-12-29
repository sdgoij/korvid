//! The example host plugin crate: native globals, a built-in ES module and a
//! launch hook, registered through `HostPlugin` and exported by `#[korvid::plugin]`.
//!
//! The same surface is also registered against the dev-only dynamic ABI
//! (`korvid-plugin`, ADR 024) so `korvid dev --dynamic-plugin` can reload the
//! plugin in process. The static `korvid` dependency is optional behind the
//! default `static-host` feature: the dynamic wrapper disables default features
//! and builds only the `korvid-plugin` surface, skipping GPUI/Slag entirely.

#[cfg_attr(feature = "static-host", korvid::plugin)]
pub struct HostDemo;

#[cfg(feature = "static-host")]
mod static_host {
    use super::HostDemo;
    use korvid::slag::JsValue;
    use korvid::{HostBuilder, HostPlugin, HostResult};

    impl HostPlugin for HostDemo {
        fn register(&self, host: &mut HostBuilder) -> HostResult {
            host.register_fn("host_platform", 0, |_call| Ok(JsValue::string(std::env::consts::OS)))?;
            host.register_fn("host_arch", 0, |_call| Ok(JsValue::string(std::env::consts::ARCH)))?;
            host.register_module("host_info", |module| {
                module.export_fn("host_pid", 0, |_call| {
                    Ok(JsValue::number(f64::from(std::process::id())))
                })?;
                Ok(())
            })?;
            host.on_launch(|context| {
                context
                    .set_global("host_launch_note", JsValue::string("installed by the host launch hook"))
                    .map_err(|error| error.message.clone())
            })?;
            Ok(())
        }
    }
}

impl korvid_plugin::Plugin for HostDemo {
    fn register(&self, host: &mut korvid_plugin::PluginHost) -> Result<(), String> {
        host.register_fn("host_platform", 0, |call| {
            Ok(call.value_string(std::env::consts::OS))
        })?;
        host.register_fn("host_arch", 0, |call| Ok(call.value_string(std::env::consts::ARCH)))?;
        host.register_module("host_info", |module| {
            module.export_fn("host_pid", 0, |call| {
                Ok(call.value_number(f64::from(std::process::id())))
            })?;
            Ok(())
        })?;
        host.on_launch(|context| {
            let value = context.value_string("installed by the host launch hook");
            context.set_global("host_launch_note", value)
        })?;
        Ok(())
    }
}

korvid_plugin::export_plugin!(HostDemo, HostDemo);
