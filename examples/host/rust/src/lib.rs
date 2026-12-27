//! The example host plugin crate: native globals, a built-in ES module and a
//! launch hook, registered through `HostPlugin` and exported by `#[korvid::plugin]`.

use korvid::slag::JsValue;
use korvid::{HostBuilder, HostPlugin, HostResult};

#[korvid::plugin]
pub struct HostDemo;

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
