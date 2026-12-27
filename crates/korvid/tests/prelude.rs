//! The JS prelude running on a real Slag `Context` with a fake native
//! bridge. No GPUI and no display: this exercises builders, hooks, component
//! rendering, handler dispatch and the window promise protocol.

use std::collections::BTreeSet;
use std::error::Error;

use serde_json::Value;
use slag::{Context, JsError, JsValue, ModuleNamespacePhase, ModuleSourceKind};

const PRELUDE: &str = include_str!("../src/prelude.js");
const DTS: &str = include_str!("../../../types/korvid.d.ts");

const FAKE_BRIDGE: &str = r#"
globalThis.__calls = {
  opens: [],
  notifies: [],
  windowActions: [],
  appActions: [],
};
globalThis.__korvid = {
  openWindow(windowId, optionsJson) {
    globalThis.__calls.opens.push([windowId, optionsJson]);
  },
  notify(windowId) {
    globalThis.__calls.notifies.push(windowId);
  },
  windowAction(windowId, action, value) {
    globalThis.__calls.windowActions.push([windowId, action, value]);
  },
  appAction(action, value) {
    globalThis.__calls.appActions.push([action, value]);
  },
};
"#;

fn context() -> Result<Context, Box<dyn Error>> {
    let mut context = Context::new()?;
    context.eval(FAKE_BRIDGE)?;
    context.add_module_source("korvid", PRELUDE.as_bytes(), ModuleSourceKind::Js);
    Ok(context)
}

fn expect_error<T>(result: Result<T, Box<dyn Error>>) -> Box<dyn Error> {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

fn describe(context: &mut Context, error: &JsError) -> String {
    match error.value {
        Some(value) => context.describe_thrown(&JsValue::from(value)),
        None => error.to_string(),
    }
}

fn evaluate(context: &mut Context, name: &str, source: &str) -> Result<JsValue, Box<dyn Error>> {
    let module = context.compile_module(name, Some(name), source)?;
    context.register_module(name, &module)?;
    context.instantiate_module(&module)?;
    context.evaluate_module(&module)?;
    Ok(context.module_namespace(&module, ModuleNamespacePhase::Evaluation)?)
}

fn call_global(context: &mut Context, name: &str, args: &[JsValue]) -> Result<JsValue, Box<dyn Error>> {
    let function = context.eval(&format!("globalThis.{name}"))?;
    Ok(context.call(&function, &JsValue::undefined(), args)?)
}

fn start_app(context: &mut Context, source: &str) -> Result<(), Box<dyn Error>> {
    let namespace = evaluate(context, "app.js", source)?;
    let main = context.get_property(namespace, JsValue::string("default"))?;
    call_global(context, "__korvid_run_main", &[main])?;
    Ok(())
}

fn calls(context: &mut Context, key: &str) -> Result<Value, Box<dyn Error>> {
    let text = context
        .eval(&format!("JSON.stringify(globalThis.__calls.{key})"))?
        .as_string()
        .ok_or("calls did not serialize to a string")?;
    Ok(serde_json::from_str(&text)?)
}

fn resolve_open(context: &mut Context, window_id: u64) -> Result<(), Box<dyn Error>> {
    call_global(context, "__korvid_resolve_open", &[JsValue::number(window_id as f64)])?;
    Ok(())
}

fn render(context: &mut Context, window_id: u64) -> Result<Value, Box<dyn Error>> {
    let text = call_global(context, "__korvid_render", &[JsValue::number(window_id as f64)])?
        .as_string()
        .ok_or("render did not return JSON")?;
    Ok(serde_json::from_str(&text)?)
}

fn dispatch(context: &mut Context, window_id: u64, handler_id: u64) -> Result<(), Box<dyn Error>> {
    let event = r#"{"button":"left","position":{"x":1.0,"y":2.0},"modifiers":{"alt":false,"control":false,"shift":true,"platform":false,"function":false},"clickCount":1}"#;
    call_global(
        context,
        "__korvid_dispatch",
        &[
            JsValue::number(window_id as f64),
            JsValue::number(handler_id as f64),
            JsValue::string(event),
        ],
    )?;
    Ok(())
}

fn handler_id(node: &Value) -> Result<u64, Box<dyn Error>> {
    node["events"]["click"]
        .as_u64()
        .ok_or_else(|| "node has no click handler id".into())
}

const COUNTER_APP: &str = r#"
import { div, useState } from "korvid";

function Counter() {
  const [count, setCount] = useState(0);
  return div()
    .flex().flexCol().gap(8).p(16)
    .child("Count: " + count)
    .child(
      div()
        .id("increment")
        .cursorPointer()
        .child("+")
        .onClick(() => setCount((n) => n + 1)),
    );
}

export default async function main(app) {
  const win = await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
  win.setTitle("Renamed");
}
"#;

#[test]
fn counter_renders_clicks_and_rerenders() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, COUNTER_APP)?;

    let opens = calls(&mut context, "opens")?;
    let opens = opens.as_array().ok_or("opens is not an array")?;
    assert_eq!(opens.len(), 1, "one window was requested");
    assert_eq!(opens[0][0], 1);
    let options_json = opens[0][1].as_str().ok_or("options are JSON text")?;
    let options: Value = serde_json::from_str(options_json)?;
    assert_eq!(options["title"], "Counter");
    assert_eq!(options["width"], 400);
    assert_eq!(options["height"], 300);

    // The window promise is still pending; resolving it runs the continuation
    // after `await`, which calls win.setTitle.
    resolve_open(&mut context, 1)?;
    let window_actions = calls(&mut context, "windowActions")?;
    assert_eq!(window_actions[0][0], 1);
    assert_eq!(window_actions[0][1], "setTitle");
    assert_eq!(window_actions[0][2], "Renamed");

    let tree = render(&mut context, 1)?;
    assert_eq!(tree["type"], "div");
    assert_eq!(tree["style"]["flex"], true);
    assert_eq!(tree["style"]["flexCol"], true);
    assert_eq!(tree["style"]["gap"], 8.0);
    assert_eq!(tree["style"]["p"], 16.0);
    assert!(
        tree["id"].as_str().is_some_and(|id| id.starts_with("w1")),
        "an element without an explicit id gets a derived path id"
    );
    let children = tree["children"].as_array().ok_or("children array")?;
    assert_eq!(children[0], "Count: 0");
    let increment = &children[1];
    assert_eq!(increment["id"], "increment");
    assert_eq!(increment["style"]["cursorPointer"], true);
    assert_eq!(increment["children"][0], "+");

    let first_handler = handler_id(increment)?;
    dispatch(&mut context, 1, first_handler)?;
    let notifies = calls(&mut context, "notifies")?;
    assert_eq!(notifies, serde_json::json!([1]));

    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "Count: 1");
    let second_handler = handler_id(&tree["children"][1])?;
    assert_ne!(first_handler, second_handler, "handler ids are never reused");

    // A callback from the previous frame must not invoke the new handler.
    dispatch(&mut context, 1, first_handler)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "Count: 1");
    assert_eq!(calls(&mut context, "notifies")?, serde_json::json!([1]));

    let current_handler = handler_id(&tree["children"][1])?;
    dispatch(&mut context, 1, current_handler)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "Count: 2");
    Ok(())
}

const KEYED_LIST_APP: &str = r#"
import { div, h, useState } from "korvid";

function Item(props) {
  if (Object.prototype.hasOwnProperty.call(props, "key")) {
    throw new Error("key leaked into props");
  }
  const [count, setCount] = useState(0);
  return div()
    .id("item-" + props.label)
    .child(props.label + ":" + count)
    .onClick(() => setCount((n) => n + 1));
}

function App() {
  return div().children([
    h(Item, { key: "a", label: "a" }),
    h(Item, { key: "b", label: "b" }),
  ]);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn keyed_components_keep_their_own_state() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KEYED_LIST_APP)?;
    resolve_open(&mut context, 1)?;

    let tree = render(&mut context, 1)?;
    let items = tree["children"].as_array().ok_or("items array")?;
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "item-a");
    assert_eq!(items[0]["children"][0], "a:0");
    assert_eq!(items[1]["id"], "item-b");
    assert_eq!(items[1]["children"][0], "b:0");

    let a_handler = handler_id(&items[0])?;
    dispatch(&mut context, 1, a_handler)?;

    let tree = render(&mut context, 1)?;
    let items = tree["children"].as_array().ok_or("items array")?;
    assert_eq!(items[0]["children"][0], "a:1");
    assert_eq!(items[1]["children"][0], "b:0");

    let b_handler = handler_id(&items[1])?;
    dispatch(&mut context, 1, b_handler)?;
    let tree = render(&mut context, 1)?;
    let items = tree["children"].as_array().ok_or("items array")?;
    assert_eq!(items[0]["children"][0], "a:1");
    assert_eq!(items[1]["children"][0], "b:1");
    Ok(())
}

const BROKEN_APP: &str = r#"
import { div } from "korvid";

function Broken() {
  throw new Error("boom during render");
}

export default async function main(app) {
  await app.openWindow({}, Broken);
}
"#;

#[test]
fn render_errors_propagate_with_their_message() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, BROKEN_APP)?;
    resolve_open(&mut context, 1)?;
    let error = expect_error(call_global(&mut context, "__korvid_render", &[JsValue::number(1.0)]));
    let message = match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(&mut context, js_error),
        None => error.to_string(),
    };
    assert!(message.contains("boom during render"), "unexpected error: {message}");
    Ok(())
}

const HOOK_OUTSIDE_RENDER: &str = r#"
import { useState } from "korvid";

export function bad() {
  return useState(0);
}
"#;

#[test]
fn hooks_outside_render_throw_a_clear_error() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let namespace = evaluate(&mut context, "bad.js", HOOK_OUTSIDE_RENDER)?;
    let bad = context.get_property(namespace, JsValue::string("bad"))?;
    let error = match context.call(&bad, &JsValue::undefined(), &[]) {
        Ok(_) => panic!("useState outside render must throw"),
        Err(error) => error,
    };
    let message = describe(&mut context, &error);
    assert!(
        message.contains("useState can only be called while a component is rendering"),
        "unexpected error: {message}"
    );
    Ok(())
}

const INVALID_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const results = [];
  try {
    await app.openWindow({}, "not a function");
  } catch (error) {
    results.push("component: " + error.message);
  }
  try {
    await app.openWindow("not an object", () => div());
  } catch (error) {
    results.push("options: " + error.message);
  }
  globalThis.__results = results;
}
"#;

#[test]
fn open_window_rejects_bad_arguments_without_reaching_the_host() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, INVALID_APP)?;
    let results = context.eval("JSON.stringify(globalThis.__results)")?;
    let results: Vec<String> = serde_json::from_str(&results.as_string().ok_or("results text")?)?;
    assert_eq!(results.len(), 2, "both calls rejected: {results:?}");
    assert!(results[0].contains("component function"), "{}", results[0]);
    assert!(results[1].contains("options object"), "{}", results[1]);
    assert_eq!(
        calls(&mut context, "opens")?,
        serde_json::json!([]),
        "no bad openWindow reached the native bridge"
    );
    Ok(())
}

const HELPERS_APP: &str = r#"
import {
  blue,
  black,
  div,
  green,
  hFlex,
  hsla,
  percent,
  px,
  red,
  relative,
  rem,
  rgb,
  rgba,
  text,
  transparentBlack,
  transparentWhite,
  vFlex,
  white,
  yellow,
  auto,
} from "korvid";

function Capture() {
  globalThis.__captured = {
    px: px(3),
    rem: rem(2),
    relative: relative(0.5),
    percent: percent(25),
    auto: auto,
    rgb: rgb(0x4f46e5),
    rgba: rgba(0x11223344),
    hsla: hsla(0.5, 1, 0.5, 0.25).withAlpha(0.25).withOpacity(0.5),
    red: red(),
    green: green(),
    blue: blue(),
    yellow: yellow(),
    black: black(),
    white: white(),
    transparentBlack: transparentBlack(),
    transparentWhite: transparentWhite(),
  };
  return hFlex().child([null, false, true, undefined, "a", 2, [vFlex().child(text("hi"))]]);
}

export default async function main(app) {
  await app.openWindow({}, Capture);
}
"#;

#[test]
fn elements_units_and_colours_match_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, HELPERS_APP)?;
    resolve_open(&mut context, 1)?;

    let tree = render(&mut context, 1)?;
    assert_eq!(tree["style"]["flex"], true);
    assert_eq!(tree["style"]["flexRow"], true);
    let children = tree["children"].as_array().ok_or("children array")?;
    assert_eq!(children.len(), 3, "null/false/true/undefined skipped, arrays flattened");
    assert_eq!(children[0], "a");
    assert_eq!(children[1], "2");
    assert_eq!(children[2]["type"], "div");
    assert_eq!(children[2]["style"]["flexCol"], true);
    let inner = &children[2]["children"][0];
    assert_eq!(inner["type"], "text");
    assert_eq!(inner["children"][0], "hi");

    let captured: Value = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__captured)")?
            .as_string()
            .ok_or("captured text")?,
    )?;
    assert_eq!(captured["px"], 3.0);
    assert_eq!(captured["rem"], serde_json::json!({"unit": "rem", "value": 2}));
    assert_eq!(
        captured["relative"],
        serde_json::json!({"unit": "relative", "value": 0.5})
    );
    assert_eq!(
        captured["percent"],
        serde_json::json!({"unit": "relative", "value": 0.25})
    );
    assert_eq!(captured["auto"], serde_json::json!({"unit": "auto"}));

    let close = |value: &Value, expected: f64| -> Result<(), Box<dyn Error>> {
        let actual = value.as_f64().ok_or("expected a number")?;
        assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
        Ok(())
    };
    close(&captured["rgb"]["r"], 79.0 / 255.0)?;
    close(&captured["rgb"]["g"], 70.0 / 255.0)?;
    close(&captured["rgb"]["b"], 229.0 / 255.0)?;
    close(&captured["rgb"]["a"], 1.0)?;
    close(&captured["rgba"]["r"], 0x11 as f64 / 255.0)?;
    close(&captured["rgba"]["a"], 0x44 as f64 / 255.0)?;
    close(&captured["hsla"]["a"], 0.125)?;

    assert_eq!(captured["red"]["h"], 0.0);
    assert_eq!(captured["red"]["s"], 1.0);
    assert_eq!(captured["red"]["l"], 0.5);
    close(&captured["green"]["h"], 0.3333333333)?;
    close(&captured["green"]["l"], 0.25)?;
    close(&captured["blue"]["h"], 0.6666666667)?;
    close(&captured["yellow"]["h"], 0.1666666667)?;
    assert_eq!(captured["black"]["l"], 0.0);
    assert_eq!(captured["white"]["l"], 1.0);
    assert_eq!(captured["transparentBlack"]["a"], 0.0);
    assert_eq!(captured["transparentWhite"]["l"], 1.0);
    assert_eq!(captured["transparentWhite"]["a"], 0.0);
    Ok(())
}

fn declared_value_names(dts: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for line in dts.lines() {
        let line = line.trim_start();
        let rest = line
            .strip_prefix("export function ")
            .or_else(|| line.strip_prefix("export const "));
        if let Some(rest) = rest {
            let name: String = rest
                .chars()
                .take_while(|character| character.is_ascii_alphanumeric() || *character == '_' || *character == '$')
                .collect();
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }
    names
}

#[test]
fn runtime_exports_are_declared_in_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import * as ns from "korvid";
globalThis.__korvid_probe = Object.keys(ns).sort();
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let runtime_names: Vec<String> = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__korvid_probe)")?
            .as_string()
            .ok_or("probe text")?,
    )?;
    let declared = declared_value_names(DTS);
    assert!(!declared.is_empty(), "the d.ts parser found no exports");
    for name in &runtime_names {
        assert!(
            declared.contains(name),
            "the prelude exports `{name}` but types/korvid.d.ts does not declare it"
        );
    }
    for expected in ["div", "h", "hFlex", "text", "useState", "vFlex", "px", "rem", "rgb"] {
        assert!(
            runtime_names.iter().any(|name| name == expected),
            "the prelude is missing the {expected} export"
        );
    }
    Ok(())
}
