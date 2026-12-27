//! The example `[full] host` crate: native globals, a built-in ES module and a
//! launch hook, all registered on the `HostBuilder`.

use korvid::HostBuilder;
use korvid::slag::JsValue;

pub fn register(host: &mut HostBuilder) -> korvid::HostResult {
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
