//! The example host plugin crate: native globals, a built-in ES module and a
//! launch hook, written once against `korvid-plugin`.
//!
//! The same [`korvid_plugin::Plugin`] implementation serves both the generated
//! static host (via `korvid`'s blanket `HostPlugin` adapter) and
//! `korvid dev --dynamic-plugin` (the dev-only C-ABI cdylib, ADR 024). The
//! `korvid` dependency is optional and only pins the host runtime for the
//! generated static host; the plugin source never links GPUI or Slag.

use korvid_plugin::{Plugin, PluginHost};

pub struct HostDemo;

impl Plugin for HostDemo {
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {
        host.register_fn("host_platform", 0, |call| Ok(call.value_string(std::env::consts::OS)))?;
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
