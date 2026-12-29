//! `HostBuilder` through the real host and prelude (headless): native globals,
//! built-in ES modules and launch hooks.

use korvid::slag::JsValue;
use korvid::{Bundle, Headless, HostBuilder, HostResult, RunnerError};
use serde_json::Value;

const HOST_APP: &str = r#"
import { div, useState } from "korvid";
import { double, label } from "my_native";

function HostApp() {
  const [count, setCount] = useState(0);
  return div()
    .child("platform=" + host_platform())
    .child("note=" + host_note)
    .child("double=" + double(21))
    .child("label=" + label())
    .child("count=" + count)
    .child(div().id("inc").onClick(() => setCount((n) => n + 1)));
}

export default async function main(app) {
  await app.openWindow({}, HostApp);
}
"#;

fn bundle() -> Bundle {
    Bundle::new("src/main.js")
        .add_source("src/main.js", HOST_APP)
        .with_fs(korvid::FsCapability::Disabled)
}

fn host() -> Result<HostBuilder, String> {
    let mut host = HostBuilder::new();
    host.register_fn("host_platform", 0, |_call| Ok(JsValue::string("test-os")))?;
    host.register_module("my_native", |module| {
        module.export_fn("double", 1, |call| {
            let value = call.arg(0).and_then(|argument| argument.as_number()).unwrap_or(0.0);
            Ok(JsValue::number(value * 2.0))
        })?;
        module.export_fn("label", 0, |_call| Ok(JsValue::string("from-module")))?;
        Ok(())
    })?;
    host.on_launch(|context| {
        context
            .set_global("host_note", JsValue::string("launched"))
            .map_err(|error| error.message.clone())
    })?;
    Ok(host)
}

fn parse(json: &str) -> Value {
    match serde_json::from_str(json) {
        Ok(value) => value,
        Err(error) => panic!("tree is not valid JSON: {error}: {json}"),
    }
}

fn texts(tree: &Value) -> Vec<String> {
    match tree["children"].as_array() {
        Some(children) => children.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        None => Vec::new(),
    }
}

#[test]
fn host_globals_modules_and_launch_hooks_reach_the_app() -> Result<(), String> {
    let app = Headless::launch_with_host(&bundle(), host()?).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(
        texts(&tree),
        vec![
            "platform=test-os",
            "note=launched",
            "double=42",
            "label=from-module",
            "count=0"
        ],
        "unexpected tree: {tree}"
    );
    let increment = tree["children"][5]["events"]["click"]
        .as_u64()
        .ok_or("missing click handler")?;
    app.click(1, increment)?;
    let after = parse(&app.render(1)?);
    assert_eq!(texts(&after)[4], "count=1");
    Ok(())
}

#[test]
fn unregistered_host_module_fails_to_link() {
    let error = match Headless::launch(&bundle()) {
        Ok(_) => panic!("an unresolved host module must fail the link"),
        Err(RunnerError::Entry(message)) => message,
        Err(other) => panic!("expected an entry error, got {other}"),
    };
    assert!(error.contains("my_native"), "{error}");
}

#[test]
fn launch_hook_errors_are_reported() {
    let mut broken = HostBuilder::new();
    if let Err(error) = broken.on_launch(|_context| Err("hook refused".to_owned())) {
        panic!("on_launch failed: {error}");
    }
    match Headless::launch_with_host(&bundle(), broken) {
        Ok(_) => panic!("a failing launch hook must fail startup"),
        Err(RunnerError::Host(message)) => {
            assert!(message.contains("launch hook failed: hook refused"), "{message}");
        }
        Err(other) => panic!("expected a host error, got {other}"),
    }
}

#[test]
fn host_result_alias_is_usable_from_a_host_crate() {
    fn register(host: &mut HostBuilder) -> HostResult {
        host.register_fn("host_platform", 0, |_call| Ok(JsValue::string("test-os")))?;
        Ok(())
    }
    let mut host = HostBuilder::new();
    assert!(register(&mut host).is_ok());
    let mut duplicate = HostBuilder::new();
    assert!(register(&mut duplicate).is_ok());
    assert!(register(&mut duplicate).is_err());
}

struct UnifiedPlugin;

impl korvid_plugin::Plugin for UnifiedPlugin {
    fn register(&self, host: &mut korvid_plugin::PluginHost) -> Result<(), String> {
        host.register_fn("host_platform", 0, |call| Ok(call.value_string("test-os")))?;
        host.register_module("my_native", |module| {
            module.export_fn("double", 1, |call| {
                let value = call.arg(0).and_then(|arg| call.number_of(arg)).unwrap_or(0.0);
                Ok(call.value_number(value * 2.0))
            })?;
            module.export_fn("label", 0, |call| Ok(call.value_string("from-module")))?;
            Ok(())
        })?;
        host.on_launch(|context| {
            let value = context.value_string("launched");
            context.set_global("host_note", value)
        })?;
        Ok(())
    }
}

#[test]
fn one_plugin_implementation_serves_the_static_host_adapter() -> Result<(), String> {
    let mut host = HostBuilder::new();
    <UnifiedPlugin as korvid::HostPlugin>::register(&UnifiedPlugin, &mut host)?;
    let app = Headless::launch_with_host(&bundle(), host).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(
        texts(&tree),
        vec![
            "platform=test-os",
            "note=launched",
            "double=42",
            "label=from-module",
            "count=0"
        ],
        "unexpected tree: {tree}"
    );
    Ok(())
}
