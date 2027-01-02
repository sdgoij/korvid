//! The JS prelude running on a real Slag `Context` with a fake native
//! bridge. No GPUI and no display: this exercises builders, hooks, component
//! rendering, handler dispatch and the window promise protocol.

use std::collections::BTreeSet;
use std::error::Error;

use serde_json::Value;
use slag::{Context, JsError, JsValue, ModuleNamespacePhase, ModuleSourceKind};

/// The prelude source with the injected `navigator` constants (the same source
/// the runtime host and the CLI compile path use).
fn prelude() -> &'static str {
    korvid::prelude_source()
}
const CONVERT: &str = include_str!("../src/convert.rs");
const DTS: &str = include_str!("../../../types/korvid.d.ts");

const FAKE_BRIDGE: &str = r#"
globalThis.__calls = {
  opens: [],
  notifies: [],
  frames: [],
  windowActions: [],
  appActions: [],
  clipboardWrites: [],
  measureRequests: [],
};
globalThis.__element_bounds = {
  1: {
    box: {
      origin: { x: 12, y: 34 },
      size: { width: 56, height: 78 },
    },
  },
};
globalThis.__window_info = {
  1: {
    title: "Counter",
    bounds: { origin: { x: 10, y: 20 }, size: { width: 400, height: 300 } },
    viewportSize: { width: 400, height: 300 },
    isActive: true,
  },
};
globalThis.__clipboard = null;
globalThis.__storage = { local: {}, session: {} };
globalThis.__fetch_requests = [];
globalThis.__fetch_aborted = [];
globalThis.__fetch_next = 1;
globalThis.__active_window = 1;
globalThis.__async_context = 0;
globalThis.__assets = {
  "assets/logo.png": { base64: "AQID", text: null },
  "assets/note.txt": { base64: "aGVsbG8=", text: "hello" },
  "assets/raw.bin": { base64: "AP/+", text: null },
  "icons/check.svg": { base64: "PHN2Zy8+", text: "<svg/>" },
};
globalThis.__korvid = {
  openWindow(windowId, optionsJson) {
    globalThis.__calls.opens.push([windowId, optionsJson]);
  },
  notify(windowId) {
    globalThis.__calls.notifies.push(windowId);
  },
  requestFrame() {
    globalThis.__calls.frames.push(true);
  },
  windowAction(windowId, action, value) {
    globalThis.__calls.windowActions.push([windowId, action, value]);
  },
  appAction(action, value) {
    globalThis.__calls.appActions.push([action, value]);
  },
  windowInfo(windowId) {
    const info = globalThis.__window_info[windowId];
    return info === undefined ? null : JSON.stringify(info);
  },
  elementBounds(windowId, elementId) {
    const bounds = globalThis.__element_bounds;
    const window = bounds === undefined ? undefined : bounds[windowId];
    const value = window === undefined ? undefined : window[elementId];
    return value === undefined ? null : JSON.stringify(value);
  },
  requestMeasure(windowId) {
    globalThis.__calls.measureRequests.push(windowId);
    return globalThis.__measure_request_scheduled !== false;
  },
  clipboardRead() {
    return globalThis.__clipboard;
  },
  clipboardWrite(text) {
    globalThis.__calls.clipboardWrites.push(text);
    globalThis.__clipboard = text;
  },
  storageGet(area, key) {
    const values = globalThis.__storage[area];
    return Object.prototype.hasOwnProperty.call(values, key) ? values[key] : null;
  },
  storageSet(area, key, value) {
    globalThis.__storage[area][key] = value;
  },
  storageRemove(area, key) {
    delete globalThis.__storage[area][key];
  },
  storageClear(area) {
    globalThis.__storage[area] = {};
  },
  storageKeys(area) {
    return JSON.stringify(Object.keys(globalThis.__storage[area]).sort());
  },
  fetchStart(requestJson) {
    const id = globalThis.__fetch_next++;
    globalThis.__fetch_requests.push([id, requestJson]);
    return id;
  },
  fetchAbort(id) {
    globalThis.__fetch_aborted.push(id);
  },
  activeWindow() {
    return globalThis.__active_window;
  },
  asyncContextCurrent() {
    return globalThis.__async_context;
  },
  asyncContextSet(id) {
    const previous = globalThis.__async_context;
    globalThis.__async_context = id;
    return previous;
  },
  monotonicNow() {
    return globalThis.__now_ms === undefined ? 0 : globalThis.__now_ms;
  },
  cryptoRandomBytes(count) {
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const bytes = [];
    for (let i = 0; i < count; i++) {
      bytes.push((i * 7 + 3) & 0xff);
    }
    let out = "";
    for (let i = 0; i < bytes.length; i += 3) {
      const a = bytes[i];
      const b = i + 1 < bytes.length ? bytes[i + 1] : 0;
      const c = i + 2 < bytes.length ? bytes[i + 2] : 0;
      out += alphabet[a >> 2] + alphabet[((a & 3) << 4) | (b >> 4)];
      out += i + 1 < bytes.length ? alphabet[((b & 15) << 2) | (c >> 6)] : "=";
      out += i + 2 < bytes.length ? alphabet[c & 63] : "=";
    }
    return out;
  },
  cryptoHash(algorithm, inputBase64) {
    // A deterministic stand-in for the real host hash: not cryptographic, but
    // sensitive to the algorithm name and the input, with each algorithm's
    // real digest length. The real vectors (SHA-256 of "abc", RFC 4231 HMAC)
    // are asserted against the real bridge in tests/headless.rs.
    const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const name = String(algorithm).toUpperCase();
    const length = name === "SHA-1" ? 20 : name === "SHA-256" ? 32 : name === "SHA-384" ? 48 : 64;
    const input = [];
    for (let i = 0; i < inputBase64.length; i += 4) {
      const a = alphabet.indexOf(inputBase64[i]);
      const b = alphabet.indexOf(inputBase64[i + 1]);
      const c = inputBase64[i + 2] === "=" ? -1 : alphabet.indexOf(inputBase64[i + 2]);
      const d = inputBase64[i + 3] === "=" ? -1 : alphabet.indexOf(inputBase64[i + 3]);
      input.push((a << 2) | (b >> 4));
      if (c >= 0) input.push(((b & 15) << 4) | (c >> 2));
      if (d >= 0) input.push(((c & 3) << 6) | d);
    }
    let state = 0x811c9dc5;
    for (let i = 0; i < name.length; i++) {
      state = Math.imul(state ^ name.charCodeAt(i), 0x01000193) >>> 0;
    }
    for (let i = 0; i < input.length; i++) {
      state = Math.imul(state ^ input[i], 0x01000193) >>> 0;
    }
    const out = [];
    for (let i = 0; i < length; i++) {
      state = Math.imul(state ^ i, 0x01000193) >>> 0;
      out.push((state >>> 24) & 0xff);
    }
    let text = "";
    for (let i = 0; i < out.length; i += 3) {
      const b0 = out[i];
      const b1 = i + 1 < out.length ? out[i + 1] : 0;
      const b2 = i + 2 < out.length ? out[i + 2] : 0;
      text += alphabet[b0 >> 2] + alphabet[((b0 & 3) << 4) | (b1 >> 4)];
      text += i + 1 < out.length ? alphabet[((b1 & 15) << 2) | (b2 >> 6)] : "=";
      text += i + 2 < out.length ? alphabet[b2 & 63] : "=";
    }
    return text;
  },
  processArgv() {
    return JSON.stringify(globalThis.__process_argv === undefined ? ["korvid", "test"] : globalThis.__process_argv);
  },
  processCwd() {
    return "/work";
  },
  processPlatform() {
    return "linux";
  },
  processArch() {
    return "x64";
  },
  processVersion() {
    return "0.1.0";
  },
  processNapiVersion() {
    return "8";
  },
  processPid() {
    return 1234;
  },
  assetList() {
    return JSON.stringify(Object.keys(globalThis.__assets).sort());
  },
  assetHas(path) {
    return globalThis.__assets[path] !== undefined;
  },
  assetReadBase64(path) {
    const asset = globalThis.__assets[path];
    return asset === undefined ? null : asset.base64;
  },
  assetReadText(path) {
    const asset = globalThis.__assets[path];
    return asset === undefined ? null : asset.text;
  },
};
"#;

fn add_node_modules(context: &mut Context) {
    for (specifier, source) in [
        ("node:assert", include_str!("../src/node/assert.js")),
        ("node:async_hooks", include_str!("../src/node/async_hooks.js")),
        ("node:buffer", include_str!("../src/node/buffer.js")),
        ("node:events", include_str!("../src/node/events.js")),
        ("node:fs", include_str!("../src/node/fs.js")),
        ("node:fs/promises", include_str!("../src/node/fs_promises.js")),
        ("node:http", include_str!("../src/node/http.js")),
        ("node:https", include_str!("../src/node/https.js")),
        ("node:net", include_str!("../src/node/net.js")),
        ("node:path", include_str!("../src/node/path.js")),
        ("node:process", include_str!("../src/node/process.js")),
        ("node:stream", include_str!("../src/node/stream.js")),
        ("node:tls", include_str!("../src/node/tls.js")),
        ("node:url", include_str!("../src/node/url.js")),
        ("node:util", include_str!("../src/node/util.js")),
    ] {
        context.add_module_source(specifier, source.as_bytes(), ModuleSourceKind::Js);
    }
}

fn context() -> Result<Context, Box<dyn Error>> {
    let mut context = Context::new()?;
    context.eval(FAKE_BRIDGE)?;
    context.add_module_source("korvid", prelude().as_bytes(), ModuleSourceKind::Js);
    context.add_module_source(
        "korvid/react",
        include_str!("../src/react_module.js").as_bytes(),
        ModuleSourceKind::Js,
    );
    context.add_module_source(
        "korvid/kit",
        include_str!("../src/kit_module.js").as_bytes(),
        ModuleSourceKind::Js,
    );
    context.add_module_source(
        "korvid/dom",
        include_str!("../src/dom_module.js").as_bytes(),
        ModuleSourceKind::Js,
    );
    add_node_modules(&mut context);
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

fn dispatch_json(context: &mut Context, window_id: u64, handler_id: u64, event: &str) -> Result<(), Box<dyn Error>> {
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

fn render_items(
    context: &mut Context,
    window_id: u64,
    handler_id: u64,
    start: u64,
    end: u64,
) -> Result<Value, Box<dyn Error>> {
    let text = call_global(
        context,
        "__korvid_render_item",
        &[
            JsValue::number(window_id as f64),
            JsValue::number(handler_id as f64),
            JsValue::number(start as f64),
            JsValue::number(end as f64),
        ],
    )?
    .as_string()
    .ok_or("render items did not return JSON")?;
    Ok(serde_json::from_str(&text)?)
}

fn dispatch(context: &mut Context, window_id: u64, handler_id: u64) -> Result<(), Box<dyn Error>> {
    let event = r#"{"button":"left","position":{"x":1.0,"y":2.0},"modifiers":{"alt":false,"control":false,"shift":true,"platform":false,"function":false},"clickCount":1}"#;
    dispatch_json(context, window_id, handler_id, event)
}

fn flush_effects(context: &mut Context, window_id: u64) -> Result<(), Box<dyn Error>> {
    call_global(context, "__korvid_flush_effects", &[JsValue::number(window_id as f64)])?;
    Ok(())
}

fn handler_id(node: &Value) -> Result<u64, Box<dyn Error>> {
    event_id(node, "click")
}

fn event_id(node: &Value, name: &str) -> Result<u64, Box<dyn Error>> {
    node["events"][name]
        .as_u64()
        .ok_or_else(|| format!("node has no {name} handler id").into())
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

const INPUT_APP: &str = r#"
import { div, input, useState } from "korvid";

function App() {
  const [value, setValue] = useState("start");
  const [submitted, setSubmitted] = useState("none");
  return div()
    .child(
      input()
        .id("name")
        .value(value)
        .placeholder("Your name")
        .onInput((event) => setValue(event.value + ":" + event.selection.start + "-" + event.selection.end))
        .onSubmit((event) => setSubmitted(event.value)),
    )
    .child("value=" + value)
    .child("submitted=" + submitted);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn input_renders_its_descriptor_and_dispatches_events() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, INPUT_APP)?;
    let tree = render(&mut context, 1)?;
    let field = &tree["children"][0];
    assert_eq!(field["type"], "input");
    assert_eq!(field["id"], "name");
    assert_eq!(field["props"]["value"], "start");
    assert_eq!(field["props"]["placeholder"], "Your name");
    assert_eq!(field["focusable"]["tabIndex"], Value::Null);
    assert_eq!(field["style"]["flex"], true);
    assert_eq!(field["style"]["flexRow"], true);
    assert_eq!(field["style"]["itemsCenter"], true);
    assert_eq!(field["style"]["w"], 200.0);
    assert_eq!(field["children"], serde_json::json!([]));

    let input_handler = event_id(field, "input")?;
    dispatch_json(
        &mut context,
        1,
        input_handler,
        r#"{"value":"typist","selection":{"start":6,"end":6}}"#,
    )?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][1], "value=typist:6-6");
    let submit_handler = event_id(&tree["children"][0], "submit")?;
    dispatch_json(
        &mut context,
        1,
        submit_handler,
        r#"{"value":"typist","selection":{"start":6,"end":6}}"#,
    )?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][2], "submitted=typist");
    Ok(())
}

const BAD_INPUT: &str = r#"
import { input } from "korvid";
export function both() { return input().value("a").defaultValue("b"); }
export function badValue() { return input().value(1); }
export function badDefault() { return input().defaultValue(null); }
export function badPlaceholder() { return input().placeholder(3); }
export function badDisabled() { return input().disabled("yes"); }
"#;

#[test]
fn input_builder_validates_its_arguments() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let namespace = evaluate(&mut context, "bad_input.js", BAD_INPUT)?;
    let cases = [
        ("both", "both value and defaultValue"),
        ("badValue", "input.value expects a string"),
        ("badDefault", "input.defaultValue expects a string"),
        ("badPlaceholder", "input.placeholder expects a string"),
        ("badDisabled", "input.disabled expects a boolean"),
    ];
    for (name, expected) in cases {
        let function = context.get_property(namespace.clone(), JsValue::string(name))?;
        let error = match context.call(&function, &JsValue::undefined(), &[]) {
            Ok(_) => panic!("input.{name} must throw"),
            Err(error) => error,
        };
        let message = describe(&mut context, &error);
        assert!(message.contains(expected), "{name}: unexpected error: {message}");
    }
    Ok(())
}

const A11Y_APP: &str = r#"
import { div } from "korvid";

function App() {
  return div()
    .id("surface")
    .role("region")
    .accessibilityId("main-surface")
    .ariaLabel("Main")
    .ariaDescription("The main area")
    .ariaKeyshortcuts("Ctrl+M")
    .ariaActiveDescendant()
    .ariaSelected(true)
    .ariaExpanded(false)
    .ariaToggled("mixed")
    .ariaValue("half")
    .ariaPlaceholder("type here")
    .ariaNumericValue(2.5)
    .ariaNumericValueStep(0.5)
    .ariaMinNumericValue(0)
    .ariaMaxNumericValue(10)
    .ariaOrientation("vertical")
    .ariaLevel(2)
    .ariaPositionInSet(1)
    .ariaSizeOfSet(4)
    .ariaRowIndex(0)
    .ariaColumnIndex(1)
    .ariaRowCount(3)
    .ariaColumnCount(2)
    .onA11yAction("expand", () => {})
    .onA11yAction("increment", (event, ctx) => {
      void event.action;
      void event.data;
      void ctx;
    })
    .child(div().id("plain"));
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn accessibility_builders_reach_the_descriptor() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, A11Y_APP)?;
    let tree = render(&mut context, 1)?;
    let accessibility = &tree["accessibility"];
    assert_eq!(accessibility["role"], "region");
    assert_eq!(accessibility["accessibilityId"], "main-surface");
    assert_eq!(accessibility["label"], "Main");
    assert_eq!(accessibility["description"], "The main area");
    assert_eq!(accessibility["keyshortcuts"], "Ctrl+M");
    assert_eq!(accessibility["activeDescendant"], true);
    assert_eq!(accessibility["selected"], true);
    assert_eq!(accessibility["expanded"], false);
    assert_eq!(accessibility["toggled"], "mixed");
    assert_eq!(accessibility["value"], "half");
    assert_eq!(accessibility["placeholder"], "type here");
    assert_eq!(accessibility["numericValue"], 2.5);
    assert_eq!(accessibility["numericValueStep"], 0.5);
    assert_eq!(accessibility["minNumericValue"], 0.0);
    assert_eq!(accessibility["maxNumericValue"], 10.0);
    assert_eq!(accessibility["orientation"], "vertical");
    assert_eq!(accessibility["level"], 2);
    assert_eq!(accessibility["positionInSet"], 1);
    assert_eq!(accessibility["sizeOfSet"], 4);
    assert_eq!(accessibility["rowIndex"], 0);
    assert_eq!(accessibility["columnIndex"], 1);
    assert_eq!(accessibility["rowCount"], 3);
    assert_eq!(accessibility["columnCount"], 2);
    assert!(tree["a11yActions"]["expand"].is_number());
    assert!(tree["a11yActions"]["increment"].is_number());
    assert!(tree["children"][0].get("accessibility").is_none());
    assert!(tree["children"][0].get("a11yActions").is_none());
    Ok(())
}

const BAD_A11Y: &str = r#"
import { div } from "korvid";
export function badRole() { return div().role(3); }
export function badLabel() { return div().ariaLabel(4); }
export function badSelected() { return div().ariaSelected("yes"); }
export function badToggled() { return div().ariaToggled("maybe"); }
export function badOrientation() { return div().ariaOrientation("diagonal"); }
export function badLevel() { return div().ariaLevel(-1); }
export function badFraction() { return div().ariaRowCount(1.5); }
export function badNumeric() { return div().ariaNumericValue(Infinity); }
export function badId() { return div().accessibilityId(5); }
export function badAction() { return div().onA11yAction(3, () => {}); }
export function badActionHandler() { return div().onA11yAction("expand", 4); }
"#;

#[test]
fn accessibility_builders_validate_their_arguments() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let namespace = evaluate(&mut context, "bad_a11y.js", BAD_A11Y)?;
    let cases = [
        ("badRole", "role expects a string"),
        ("badLabel", "ariaLabel expects a string"),
        ("badSelected", "ariaSelected expects a boolean"),
        ("badToggled", "ariaToggled expects a boolean or \"mixed\""),
        (
            "badOrientation",
            "ariaOrientation expects \"horizontal\" or \"vertical\"",
        ),
        ("badLevel", "ariaLevel expects a non-negative integer"),
        ("badFraction", "ariaRowCount expects a non-negative integer"),
        ("badNumeric", "ariaNumericValue expects a finite number"),
        ("badId", "accessibilityId expects a string"),
        ("badAction", "onA11yAction expects a string"),
        ("badActionHandler", "onA11yAction expects a function"),
    ];
    for (name, expected) in cases {
        let function = context.get_property(namespace.clone(), JsValue::string(name))?;
        let error = match context.call(&function, &JsValue::undefined(), &[]) {
            Ok(_) => panic!("{name} must throw"),
            Err(error) => error,
        };
        let message = describe(&mut context, &error);
        assert!(message.contains(expected), "{name}: unexpected error: {message}");
    }
    Ok(())
}

const UNIFORM_LIST_APP: &str = r#"
import { createEntity, div, h, uniformList, useEffect, useState } from "korvid";

const total = createEntity(10);

function Row(props) {
  const [clicks, setClicks] = useState(0);
  const value = total.get();
  useEffect(() => {
    globalThis.__list_effects.push(props.index);
  }, []);
  return div()
    .id("row-" + props.index)
    .child("row " + props.index + " clicks " + clicks + " total " + value)
    .onClick(() => setClicks((n) => n + 1));
}

function App() {
  return div()
    .child(
      uniformList()
        .id("rows")
        .h(100)
        .count(5)
        .renderItem((index) => h(Row, { index }))
        .decorate((info) => div().child("deco-" + info.visibleStart)),
    )
    .child(div().id("bump").onClick(() => total.set((n) => n + 1)).child("bump"));
}

export default async function main(app) {
  globalThis.__list_effects = [];
  await app.openWindow({}, App);
}
"#;

#[test]
fn uniform_list_renders_visible_items_and_keeps_item_state() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, UNIFORM_LIST_APP)?;
    let tree = render(&mut context, 1)?;
    let list = &tree["children"][0];
    assert_eq!(list["type"], "uniformList");
    assert_eq!(list["id"], "rows");
    assert_eq!(list["props"]["count"], 5);
    assert!(list["props"]["decorate"].is_u64());
    assert_eq!(list["children"], serde_json::json!([]));
    let render_handler = list["props"]["renderItem"]
        .as_u64()
        .ok_or("list has no renderItem handler id")?;

    let items = render_items(&mut context, 1, render_handler, 0, 2)?;
    let items = items.as_array().ok_or("items are not an array")?;
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["id"], "row-0");
    assert_eq!(items[0]["children"][0], "row 0 clicks 0 total 10");
    assert_eq!(items[1]["children"][0], "row 1 clicks 0 total 10");
    assert!(items[0]["path"].as_str().ok_or("item path")?.contains(".i0"));

    let again = render_items(&mut context, 1, render_handler, 0, 2)?;
    assert_eq!(again[0]["id"], "row-0");
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__list_effects")?,
        serde_json::json!([0, 1])
    );

    let click = event_id(&items[0], "click")?;
    dispatch(&mut context, 1, click)?;
    let tree = render(&mut context, 1)?;
    let render_handler = tree["children"][0]["props"]["renderItem"]
        .as_u64()
        .ok_or("renderItem id")?;
    let items = render_items(&mut context, 1, render_handler, 0, 1)?;
    assert_eq!(items[0]["children"][0], "row 0 clicks 1 total 10");
    assert_eq!(
        global_json(&mut context, "globalThis.__list_effects")?,
        serde_json::json!([0, 1])
    );

    context.eval("globalThis.__calls.notifies.length = 0")?;
    let bump = event_id(&tree["children"][1], "click")?;
    dispatch(&mut context, 1, bump)?;
    let notifies = calls(&mut context, "notifies")?;
    let notifies = notifies.as_array().ok_or("notifies is not an array")?;
    assert!(
        !notifies.is_empty() && notifies.iter().all(|id| *id == serde_json::json!(1)),
        "item frames must keep their entity dependency: {notifies:?}"
    );
    let tree = render(&mut context, 1)?;
    let render_handler = tree["children"][0]["props"]["renderItem"]
        .as_u64()
        .ok_or("renderItem id")?;
    let items = render_items(&mut context, 1, render_handler, 0, 1)?;
    assert_eq!(items[0]["children"][0], "row 0 clicks 1 total 11");
    Ok(())
}

const LIST_ERRORS_APP: &str = r#"
import { div, uniformList } from "korvid";

function App() {
  if (globalThis.__list_mode === "noCount") {
    return uniformList().renderItem(() => div());
  }
  if (globalThis.__list_mode === "noRenderer") {
    return uniformList().count(2);
  }
  return div();
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

const BAD_UNIFORM_LIST: &str = r#"
import { uniformList } from "korvid";
export function badCountNegative() { return uniformList().count(-1); }
export function badCountFraction() { return uniformList().count(1.5); }
export function badCountType() { return uniformList().count("3"); }
export function badRender() { return uniformList().count(1).renderItem(5); }
export function badDecorate() { return uniformList().count(1).renderItem(() => div()).decorate(5); }
"#;

#[test]
fn uniform_list_requires_count_render_item_and_valid_arguments() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, LIST_ERRORS_APP)?;
    for (mode, expected) in [
        ("noCount", "requires count(...)"),
        ("noRenderer", "requires renderItem(...)"),
    ] {
        context.eval(&format!("globalThis.__list_mode = \"{mode}\""))?;
        let error = expect_error(render(&mut context, 1));
        let message = match error.downcast_ref::<JsError>() {
            Some(js_error) => describe(&mut context, js_error),
            None => error.to_string(),
        };
        assert!(message.contains(expected), "{mode}: unexpected error: {message}");
    }

    let namespace = evaluate(&mut context, "bad_list.js", BAD_UNIFORM_LIST)?;
    let cases = [
        ("badCountNegative", "uniformList.count expects a non-negative integer"),
        ("badCountFraction", "uniformList.count expects a non-negative integer"),
        ("badCountType", "uniformList.count expects a non-negative integer"),
        ("badRender", "uniformList.renderItem expects a function"),
        ("badDecorate", "uniformList.decorate expects a function"),
    ];
    for (name, expected) in cases {
        let function = context.get_property(namespace.clone(), JsValue::string(name))?;
        let error = match context.call(&function, &JsValue::undefined(), &[]) {
            Ok(_) => panic!("{name} must throw"),
            Err(error) => error,
        };
        let message = describe(&mut context, &error);
        assert!(message.contains(expected), "{name}: unexpected error: {message}");
    }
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

fn global_json(context: &mut Context, expression: &str) -> Result<Value, Box<dyn Error>> {
    let text = context
        .eval(&format!("JSON.stringify({expression})"))?
        .as_string()
        .ok_or("value did not serialize to a string")?;
    Ok(serde_json::from_str(&text)?)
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
    for expected in [
        "div",
        "domView",
        "h",
        "hFlex",
        "text",
        "uniformList",
        "useState",
        "vFlex",
        "px",
        "rem",
        "rgb",
    ] {
        assert!(
            runtime_names.iter().any(|name| name == expected),
            "the prelude is missing the {expected} export"
        );
    }
    Ok(())
}

fn schema_style_methods() -> BTreeSet<String> {
    let module = match contract::korvid::CONTRACT
        .modules
        .iter()
        .find(|module| module.name == "korvid")
    {
        Some(module) => module,
        None => panic!("the contract has no korvid module"),
    };
    let mut names = BTreeSet::new();
    for decl in module.decls {
        if let contract::Decl::Interface {
            name: "Style", members, ..
        } = decl
        {
            for member in *members {
                if let contract::Member::Method { name, .. } = member {
                    names.insert((*name).to_owned());
                }
            }
        }
    }
    names
}

fn prelude_style_methods() -> BTreeSet<String> {
    let source = prelude();
    let marker = "const styleMethods = {";
    let start = match source.find(marker) {
        Some(index) => index + marker.len(),
        None => panic!("prelude has no styleMethods table"),
    };
    let rest = &source[start..];
    let end = match rest.find("\n};") {
        Some(index) => index,
        None => panic!("styleMethods table is unterminated"),
    };
    let mut names = BTreeSet::new();
    for line in rest[..end].lines() {
        if !line.starts_with("  ") {
            continue;
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("//") {
            continue;
        }
        let Some(open) = trimmed.find('(') else {
            continue;
        };
        let name = &trimmed[..open];
        if !name.is_empty()
            && name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
        {
            names.insert(name.to_owned());
        }
    }
    names
}

fn schema_role_names() -> BTreeSet<String> {
    let module = match contract::korvid::CONTRACT
        .modules
        .iter()
        .find(|module| module.name == "korvid")
    {
        Some(module) => module,
        None => panic!("the contract has no korvid module"),
    };
    let mut names = BTreeSet::new();
    for decl in module.decls {
        if let contract::Decl::StringUnion {
            name: "Role", variants, ..
        } = decl
        {
            for variant in *variants {
                names.insert((*variant).to_owned());
            }
        }
    }
    names
}

fn convert_role_names() -> BTreeSet<String> {
    let marker = "const ROLE_TABLE: &[(&str, Role)] = &[";
    let start = match CONVERT.find(marker) {
        Some(index) => index + marker.len(),
        None => panic!("convert.rs has no ROLE_TABLE"),
    };
    let rest = &CONVERT[start..];
    let end = match rest.find("\n];") {
        Some(index) => index,
        None => panic!("ROLE_TABLE is unterminated"),
    };
    let mut names = BTreeSet::new();
    for line in rest[..end].lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("(\"") else {
            continue;
        };
        let Some((name, _)) = rest.split_once("\"") else {
            continue;
        };
        names.insert(name.to_owned());
    }
    names
}

fn convert_style_methods() -> BTreeSet<String> {
    let marker = "fn decode_style(";
    let start = match CONVERT.find(marker) {
        Some(index) => index,
        None => panic!("convert.rs has no decode_style"),
    };
    let rest = &CONVERT[start..];
    let end = match rest[1..].find("\nfn ") {
        Some(index) => index + 1,
        None => rest.len(),
    };
    let mut names = BTreeSet::new();
    for line in rest[..end].lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix('"') else {
            continue;
        };
        let Some((key, after)) = rest.split_once('"') else {
            continue;
        };
        if after.trim_start().starts_with("=>") {
            names.insert(key.to_owned());
        }
    }
    names
}

#[test]
fn style_methods_match_the_contract_schema_and_converter() {
    let schema = schema_style_methods();
    assert!(!schema.is_empty(), "the Style schema has no methods");
    let prelude = prelude_style_methods();
    assert_eq!(
        schema, prelude,
        "prelude.js styleMethods drifted from crates/contract/src/korvid.rs"
    );
    let converter = convert_style_methods();
    assert_eq!(
        schema, converter,
        "convert.rs style keys drifted from crates/contract/src/korvid.rs"
    );
}

#[test]
fn roles_match_the_contract_schema_and_converter() {
    let schema = schema_role_names();
    assert!(!schema.is_empty(), "the Role schema has no variants");
    assert_eq!(
        schema,
        convert_role_names(),
        "convert.rs ROLE_TABLE drifted from crates/contract/src/korvid.rs"
    );
}

fn schema_a11y_action_names() -> BTreeSet<String> {
    let module = match contract::korvid::CONTRACT
        .modules
        .iter()
        .find(|module| module.name == "korvid")
    {
        Some(module) => module,
        None => panic!("the contract has no korvid module"),
    };
    let mut names = BTreeSet::new();
    for decl in module.decls {
        if let contract::Decl::StringUnion {
            name: "A11yAction",
            variants,
            ..
        } = decl
        {
            for variant in *variants {
                names.insert((*variant).to_owned());
            }
        }
    }
    names
}

fn convert_a11y_action_names() -> BTreeSet<String> {
    let marker = "const A11Y_ACTION_TABLE: &[(&str, A11yAction)] = &[";
    let start = match CONVERT.find(marker) {
        Some(index) => index + marker.len(),
        None => panic!("convert.rs has no A11Y_ACTION_TABLE"),
    };
    let rest = &CONVERT[start..];
    let end = match rest.find("\n];") {
        Some(index) => index,
        None => panic!("A11Y_ACTION_TABLE is unterminated"),
    };
    rest[..end].split('"').skip(1).step_by(2).map(str::to_owned).collect()
}

#[test]
fn a11y_actions_match_the_contract_schema_and_converter() {
    let schema = schema_a11y_action_names();
    assert!(!schema.is_empty(), "the A11yAction schema has no variants");
    assert_eq!(
        schema,
        convert_a11y_action_names(),
        "convert.rs A11Y_ACTION_TABLE drifted from crates/contract/src/korvid.rs"
    );
}

#[test]
fn react_module_exports_are_declared_in_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import * as ns from "korvid/react";
globalThis.__korvid_react_probe = Object.keys(ns).sort();
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let runtime_names: Vec<String> = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__korvid_react_probe)")?
            .as_string()
            .ok_or("probe text")?,
    )?;
    assert_eq!(runtime_names, ["createHostConfig", "createReactRenderer"]);
    let declared = declared_value_names(DTS);
    for name in &runtime_names {
        assert!(
            declared.contains(name),
            "the react adapter exports `{name}` but types/korvid.d.ts does not declare it"
        );
    }
    Ok(())
}

#[test]
fn test_module_exports_are_declared_in_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";
globalThis.__korvid_test_probe = Object.keys(globalThis.__korvid_test).sort();
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let runtime_names: Vec<String> = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__korvid_test_probe)")?
            .as_string()
            .ok_or("probe text")?,
    )?;
    assert_eq!(runtime_names, ["dispatch", "expect", "render", "test"]);
    let declared = declared_value_names(DTS);
    for name in &runtime_names {
        assert!(
            declared.contains(name),
            "the test runtime exports `{name}` but types/korvid.d.ts does not declare it"
        );
    }
    Ok(())
}

#[test]
fn dom_module_exports_are_declared_in_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import * as ns from "korvid/dom";
globalThis.__korvid_dom_probe = Object.keys(ns).sort();
"#;
    evaluate(&mut context, "probe-dom.js", probe)?;
    let runtime_names: Vec<String> = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__korvid_dom_probe)")?
            .as_string()
            .ok_or("probe text")?,
    )?;
    assert_eq!(
        runtime_names,
        [
            "Comment",
            "Document",
            "Element",
            "Node",
            "Text",
            "document",
            "domView",
            "setViewport",
            "window"
        ]
    );
    let declared = declared_value_names(DTS);
    for name in &runtime_names {
        assert!(
            declared.contains(name),
            "the dom module exports `{name}` but types/korvid.d.ts does not declare it"
        );
    }
    Ok(())
}

#[test]
fn kit_module_exports_are_declared_in_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import * as ns from "korvid/kit";
globalThis.__korvid_kit_probe = Object.keys(ns).sort();
"#;
    evaluate(&mut context, "probe-kit.js", probe)?;
    let runtime_names: Vec<String> = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__korvid_kit_probe)")?
            .as_string()
            .ok_or("probe text")?,
    )?;
    assert_eq!(runtime_names, ["getTheme", "kit", "onThemeChange", "setTheme"]);
    let declared = declared_value_names(DTS);
    for name in &runtime_names {
        assert!(
            declared.contains(name),
            "the kit module exports `{name}` but types/korvid.d.ts does not declare it"
        );
    }
    Ok(())
}

const KIT_COMPONENTS_APP: &str = r#"
import { div, kit as baseKit, useState } from "korvid";
import { kit } from "korvid/kit";

function App() {
  const [checked, setChecked] = useState(false);
  const [clicks, setClicks] = useState(0);
  return div()
    .id("root")
    .child(kit("Label", { text: "Hello", secondary: "world" }).id("title"))
    .child(kit("Icon", { path: "icons/check.svg", size: "sm" }).id("icon"))
    .child(
      kit("Button", { label: "Save", variant: "primary", icon: "icons/check.svg" })
        .id("save")
        .onClick(() => setClicks((n) => n + 1)),
    )
    .child(
      kit("Checkbox", { label: "Enable", checked, onChange: (event) => setChecked(event.checked) }).id("check"),
    )
    .child(
      kit("Switch", { label: "Mode", checked }).id("mode").onChange((event) => setChecked(event.checked)),
    )
    .child("same=" + (baseKit === kit) + ";checked=" + checked + ";clicks=" + clicks);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_builder_serializes_component_nodes_and_dispatches_events() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_COMPONENTS_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let label = &tree["children"][0];
    assert_eq!(label["type"], "kit");
    assert_eq!(label["id"], "title");
    assert_eq!(label["props"]["component"], "Label");
    assert_eq!(label["props"]["text"], "Hello");
    assert_eq!(label["props"]["secondary"], "world");
    let icon = &tree["children"][1];
    assert_eq!(icon["props"]["component"], "Icon");
    assert_eq!(icon["props"]["path"], "icons/check.svg");
    let button = &tree["children"][2];
    assert_eq!(button["props"]["component"], "Button");
    assert_eq!(button["props"]["variant"], "primary");
    let click = handler_id(button)?;
    let checkbox = &tree["children"][3];
    assert_eq!(checkbox["props"]["component"], "Checkbox");
    assert_eq!(checkbox["props"]["checked"], false);
    let change = event_id(checkbox, "change")?;
    let switch = &tree["children"][4];
    assert_eq!(switch["props"]["component"], "Switch");
    assert_eq!(tree["children"][5], "same=true;checked=false;clicks=0");

    dispatch(&mut context, 1, click)?;
    dispatch_json(&mut context, 1, change, r#"{"checked":true}"#)?;
    let updated = render(&mut context, 1)?;
    assert_eq!(updated["children"][3]["props"]["checked"], true);
    assert_eq!(updated["children"][4]["props"]["checked"], true);
    assert_eq!(updated["children"][5], "same=true;checked=true;clicks=1");
    Ok(())
}

#[test]
fn kit_builder_validates_components_and_props() -> Result<(), Box<dyn Error>> {
    let empty = start_app_error(
        r#"import { kit } from "korvid";
export default function main() {
  kit("");
}"#,
    )?;
    assert!(empty.contains("non-empty string"), "{empty}");
    let component_prop = start_app_error(
        r#"import { kit } from "korvid";
export default function main() {
  kit("Button", { component: "Label" });
}"#,
    )?;
    assert!(component_prop.contains("first argument"), "{component_prop}");
    let non_function = start_app_error(
        r#"import { kit } from "korvid";
export default function main() {
  kit("Button", { onClick: 1 });
}"#,
    )?;
    assert!(non_function.contains("expects a function"), "{non_function}");
    let bad_props = start_app_error(
        r#"import { kit } from "korvid";
export default function main() {
  kit("Button", 5);
}"#,
    )?;
    assert!(bad_props.contains("object or null"), "{bad_props}");
    Ok(())
}

const KIT_FIELDS_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [name, setName] = useState("");
  const [notes, setNotes] = useState("initial");
  const [submitted, setSubmitted] = useState("none");
  return div()
    .id("root")
    .child(
      kit("Input", { value: name, placeholder: "Name" })
        .id("name")
        .onInput((event) => setName(event.value))
        .onSubmit((event) => setSubmitted(event.value)),
    )
    .child(
      kit("Textarea", { defaultValue: "draft", placeholder: "Notes" })
        .id("notes")
        .onInput((event) => setNotes(event.value)),
    )
    .child("name=" + name + ";notes=" + notes + ";submitted=" + submitted);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_fields_serialize_props_and_dispatch_input_and_submit() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_FIELDS_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let input = &tree["children"][0];
    assert_eq!(input["type"], "kit");
    assert_eq!(input["props"]["component"], "Input");
    assert_eq!(input["props"]["value"], "");
    assert_eq!(input["props"]["placeholder"], "Name");
    let input_handler = event_id(input, "input")?;
    let submit_handler = event_id(input, "submit")?;
    let textarea = &tree["children"][1];
    assert_eq!(textarea["props"]["component"], "Textarea");
    assert_eq!(textarea["props"]["defaultValue"], "draft");
    assert_eq!(textarea["props"]["placeholder"], "Notes");
    let textarea_handler = event_id(textarea, "input")?;
    assert_eq!(tree["children"][2], "name=;notes=initial;submitted=none");

    let payload = r#"{"value":"Ada","selection":{"start":3,"end":3}}"#;
    dispatch_json(&mut context, 1, input_handler, payload)?;
    dispatch_json(&mut context, 1, submit_handler, payload)?;
    dispatch_json(&mut context, 1, textarea_handler, payload)?;
    let updated = render(&mut context, 1)?;
    assert_eq!(updated["children"][2], "name=Ada;notes=Ada;submitted=Ada");
    assert_eq!(updated["children"][0]["props"]["value"], "Ada");
    Ok(())
}

const KIT_SELECT_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [value, setValue] = useState(null);
  const options = [
    { value: "one", label: "One" },
    { value: "two", label: "Two", disabled: true },
  ];
  return div()
    .id("root")
    .child(
      kit("Select", { options, value, placeholder: "Pick", searchable: true })
        .id("pick")
        .onChange((event) => setValue(event.value)),
    )
    .child(
      kit("Combobox", { options, value, cleanable: true })
        .id("combo")
        .onChange((event) => setValue(event.value)),
    )
    .child("value=" + value);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_selectors_serialize_options_and_dispatch_change() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_SELECT_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let select = &tree["children"][0];
    assert_eq!(select["type"], "kit");
    assert_eq!(select["props"]["component"], "Select");
    assert_eq!(select["props"]["placeholder"], "Pick");
    assert_eq!(select["props"]["searchable"], true);
    assert_eq!(select["props"]["options"][0]["value"], "one");
    assert_eq!(select["props"]["options"][0]["label"], "One");
    assert_eq!(select["props"]["options"][1]["disabled"], true);
    assert!(select["props"]["value"].is_null(), "{select}");
    let select_change = event_id(select, "change")?;
    let combobox = &tree["children"][1];
    assert_eq!(combobox["props"]["component"], "Combobox");
    assert_eq!(combobox["props"]["cleanable"], true);
    assert_eq!(combobox["props"]["options"].as_array().map(Vec::len), Some(2));
    assert!(event_id(combobox, "change").is_ok(), "combobox has a change handler");
    assert_eq!(tree["children"][2], "value=null");

    dispatch_json(&mut context, 1, select_change, r#"{"value":"two"}"#)?;
    let updated = render(&mut context, 1)?;
    assert_eq!(updated["children"][2], "value=two");
    assert_eq!(updated["children"][0]["props"]["value"], "two");
    assert_eq!(updated["children"][1]["props"]["value"], "two");

    let combobox_change = event_id(&updated["children"][1], "change")?;
    dispatch_json(&mut context, 1, combobox_change, r#"{"value":null}"#)?;
    let cleared = render(&mut context, 1)?;
    assert_eq!(cleared["children"][2], "value=null");
    Ok(())
}

const KIT_OVERLAYS_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [log, setLog] = useState("none");
  return div()
    .id("root")
    .child(
      kit("Tooltip", { label: "Help", text: "Shows help" })
        .id("tip")
        .onClick(() => setLog("tip-click")),
    )
    .child(
      kit("Popover", { label: "More", anchor: "bottomCenter", arrow: true })
        .id("pop")
        .child("Popup body")
        .onChange((event) => setLog("pop:" + event.open)),
    )
    .child(
      kit("Dialog", {
        label: "Delete",
        title: "Confirm",
        text: "Really?",
        confirm: true,
        okText: "Delete",
      })
        .id("dlg")
        .onConfirm(() => setLog("ok"))
        .onCancel(() => setLog("cancel"))
        .onClose(() => setLog("close")),
    )
    .child(
      kit("Notification", {
        label: "Notify",
        message: "Saved",
        title: "Done",
        kind: "success",
        placement: "bottomRight",
      })
        .id("note")
        .onClick(() => setLog("note-click"))
        .onClose(() => setLog("note-close")),
    )
    .child("log=" + log);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_overlays_serialize_trigger_props_and_dispatch_events() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_OVERLAYS_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let tooltip = &tree["children"][0];
    assert_eq!(tooltip["type"], "kit");
    assert_eq!(tooltip["props"]["component"], "Tooltip");
    assert_eq!(tooltip["props"]["text"], "Shows help");
    let tip_click = event_id(&tree["children"][0], "click")?;
    let popover = &tree["children"][1];
    assert_eq!(popover["props"]["component"], "Popover");
    assert_eq!(popover["props"]["anchor"], "bottomCenter");
    assert_eq!(popover["props"]["arrow"], true);
    assert_eq!(popover["children"][0], "Popup body");
    assert!(event_id(popover, "change").is_ok(), "popover has a change handler");
    let dialog = &tree["children"][2];
    assert_eq!(dialog["props"]["component"], "Dialog");
    assert_eq!(dialog["props"]["title"], "Confirm");
    assert_eq!(dialog["props"]["confirm"], true);
    assert_eq!(dialog["props"]["okText"], "Delete");
    assert!(event_id(dialog, "confirm").is_ok(), "dialog has a confirm handler");
    assert!(event_id(dialog, "cancel").is_ok(), "dialog has a cancel handler");
    assert!(event_id(dialog, "close").is_ok(), "dialog has a close handler");
    let notification = &tree["children"][3];
    assert_eq!(notification["props"]["component"], "Notification");
    assert_eq!(notification["props"]["message"], "Saved");
    assert_eq!(notification["props"]["kind"], "success");
    assert_eq!(notification["props"]["placement"], "bottomRight");
    assert!(
        event_id(notification, "click").is_ok(),
        "notification has a click handler"
    );
    assert!(
        event_id(notification, "close").is_ok(),
        "notification has a close handler"
    );
    assert_eq!(tree["children"][4], "log=none");

    dispatch(&mut context, 1, tip_click)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][4], "log=tip-click");
    let pop_change = event_id(&tree["children"][1], "change")?;
    dispatch_json(&mut context, 1, pop_change, r#"{"open":true}"#)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][4], "log=pop:true");
    let dialog_confirm = event_id(&tree["children"][2], "confirm")?;
    dispatch_json(&mut context, 1, dialog_confirm, "{}")?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][4], "log=ok");
    let dialog_close = event_id(&tree["children"][2], "close")?;
    dispatch_json(&mut context, 1, dialog_close, "{}")?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][4], "log=close");
    let note_click = event_id(&tree["children"][3], "click")?;
    dispatch_json(&mut context, 1, note_click, "{}")?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][4], "log=note-click");
    let note_close = event_id(&tree["children"][3], "close")?;
    dispatch_json(&mut context, 1, note_close, "{}")?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][4], "log=note-close");
    Ok(())
}

const KIT_MARKDOWN_APP: &str = r##"
import { div, kit } from "korvid";

function App() {
  return div()
    .id("root")
    .child(
      kit("Markdown", { text: "# Hello\n\n**bold**", selectable: false, scrollable: true }).id("md"),
    );
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"##;

#[test]
fn kit_markdown_serializes_props() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_MARKDOWN_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let markdown = &tree["children"][0];
    assert_eq!(markdown["type"], "kit");
    assert_eq!(markdown["props"]["component"], "Markdown");
    assert_eq!(markdown["props"]["text"], "# Hello\n\n**bold**");
    assert_eq!(markdown["props"]["selectable"], false);
    assert_eq!(markdown["props"]["scrollable"], true);
    Ok(())
}

const KIT_COMPOSITE_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [selected, setSelected] = useState("none");
  const [toggled, setToggled] = useState("none");
  const [source, setSource] = useState("none");
  return div()
    .id("root")
    .child(
      kit("Chart", {
        kind: "line",
        data: [
          { label: "A", value: 1 },
          { label: "B", value: 2 },
        ],
        yAxis: true,
      }).id("chart"),
    )
    .child(
      kit("Table", {
        columns: [
          { key: "name", label: "Name" },
          { key: "age", label: "Age", align: "right" },
        ],
        rows: [{ name: "Ada", age: 36 }, ["Grace", 85]],
        caption: "People",
      }).id("table"),
    )
    .child(
      kit("Tree", {
        items: [
          { id: "src", label: "src", expanded: true, children: [{ id: "main" }] },
          { id: "readme" },
        ],
        defaultSelected: "main",
      })
        .id("tree")
        .onSelect((event) => setSelected(event.id === null ? "null" : event.id))
        .onToggle((event) => setToggled(event.id + ":" + event.expanded)),
    )
    .child(
      kit("CodeEditor", { defaultValue: "let x = 1;", language: "javascript", lineNumbers: false })
        .id("editor")
        .onInput((event) => setSource(event.value)),
    )
    .child("selected=" + selected + ";toggled=" + toggled + ";source=" + source);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_composite_components_serialize_props_and_dispatch_events() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_COMPOSITE_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let chart = &tree["children"][0];
    assert_eq!(chart["type"], "kit");
    assert_eq!(chart["props"]["component"], "Chart");
    assert_eq!(chart["props"]["kind"], "line");
    assert_eq!(chart["props"]["data"][1]["value"], 2);
    assert_eq!(chart["props"]["yAxis"], true);

    let table = &tree["children"][1];
    assert_eq!(table["props"]["component"], "Table");
    assert_eq!(table["props"]["columns"][1]["align"], "right");
    assert_eq!(table["props"]["rows"][0]["name"], "Ada");
    assert_eq!(table["props"]["rows"][1][0], "Grace");
    assert_eq!(table["props"]["caption"], "People");

    let tree_node = &tree["children"][2];
    assert_eq!(tree_node["props"]["component"], "Tree");
    assert_eq!(tree_node["props"]["items"][0]["children"][0]["id"], "main");
    assert_eq!(tree_node["props"]["defaultSelected"], "main");
    let select = event_id(tree_node, "select")?;
    let toggle = event_id(tree_node, "toggle")?;

    let editor = &tree["children"][3];
    assert_eq!(editor["props"]["component"], "CodeEditor");
    assert_eq!(editor["props"]["defaultValue"], "let x = 1;");
    assert_eq!(editor["props"]["language"], "javascript");
    assert_eq!(editor["props"]["lineNumbers"], false);
    let input = event_id(editor, "input")?;
    assert_eq!(tree["children"][4], "selected=none;toggled=none;source=none");

    dispatch_json(&mut context, 1, select, r#"{"id":"readme","ids":["readme"]}"#)?;
    dispatch_json(&mut context, 1, toggle, r#"{"id":"src","expanded":false}"#)?;
    dispatch_json(&mut context, 1, input, r#"{"value":"let x = 2;"}"#)?;
    let updated = render(&mut context, 1)?;
    assert_eq!(
        updated["children"][4],
        "selected=readme;toggled=src:false;source=let x = 2;"
    );
    Ok(())
}

const KIT_DOCK_APP: &str = r#"
import { div, h, kit, useState } from "korvid";

function Files() {
  return div().child("Files body");
}

function App() {
  const [layout, setLayout] = useState("none");
  return div()
    .id("root")
    .child(
      kit("Dock", {
        panels: [
          { id: "files", title: "Files" },
          { id: "editor", title: "Editor", closable: false, visible: true },
        ],
        layout: {
          center: {
            split: "horizontal",
            sizes: [120, null],
            children: [{ tabs: ["files"], active: 0 }, { tabs: ["editor"] }],
          },
        },
      })
        .id("dock")
        .child(h(Files))
        .child(div().child("Editor body"))
        .onLayout((event) => setLayout(event.layout.bottom === undefined ? "center-only" : "with-bottom")),
    )
    .child("layout=" + layout);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_dock_serializes_panels_layout_and_dispatches_layout() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_DOCK_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let dock = &tree["children"][0];
    assert_eq!(dock["type"], "kit");
    assert_eq!(dock["props"]["component"], "Dock");
    assert_eq!(dock["props"]["panels"][0]["id"], "files");
    assert_eq!(dock["props"]["panels"][1]["closable"], false);
    assert_eq!(dock["props"]["layout"]["center"]["split"], "horizontal");
    assert_eq!(dock["props"]["layout"]["center"]["sizes"][0], 120);
    assert_eq!(dock["children"].as_array().map(Vec::len), Some(2));
    assert_eq!(dock["children"][0]["children"][0], "Files body");
    let layout_event = event_id(dock, "layout")?;
    assert_eq!(tree["children"][1], "layout=none");

    dispatch_json(
        &mut context,
        1,
        layout_event,
        r#"{"layout":{"center":{"tabs":["files","editor"],"active":1}}}"#,
    )?;
    let updated = render(&mut context, 1)?;
    assert_eq!(updated["children"][1], "layout=center-only");
    Ok(())
}

const KIT_LAYOUT_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [sizes, setSizes] = useState("none");
  const [areas, setAreas] = useState("none");
  return div()
    .id("root")
    .child(
      kit("Resizable", { orientation: "horizontal", sizes: [120, 80] })
        .id("split")
        .child(div().child("Left"))
        .child(div().child("Right"))
        .onResize((event) => setSizes(event.sizes.join(","))),
    )
    .child(
      kit("Grid", {
        columns: 4,
        areas: [
          { id: "a", col: 0, row: 0, colSpan: 2 },
          { id: "b", col: 2, row: 0, locked: true },
        ],
      })
        .id("grid")
        .child(div().child("A"))
        .child(div().child("B"))
        .onChange((event) => setAreas(event.areas.map((area) => area.id).join(","))),
    )
    .child("sizes=" + sizes + ";areas=" + areas);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn kit_resizable_and_grid_serialize_layout_and_dispatch_events() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, KIT_LAYOUT_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let resizable = &tree["children"][0];
    assert_eq!(resizable["type"], "kit");
    assert_eq!(resizable["props"]["component"], "Resizable");
    assert_eq!(resizable["props"]["orientation"], "horizontal");
    assert_eq!(resizable["props"]["sizes"][0], 120);
    assert_eq!(resizable["props"]["sizes"][1], 80);
    assert_eq!(resizable["children"].as_array().map(Vec::len), Some(2));
    let resize = event_id(resizable, "resize")?;
    let grid = &tree["children"][1];
    assert_eq!(grid["props"]["component"], "Grid");
    assert_eq!(grid["props"]["columns"], 4);
    assert_eq!(grid["props"]["areas"][0]["id"], "a");
    assert_eq!(grid["props"]["areas"][0]["colSpan"], 2);
    assert_eq!(grid["props"]["areas"][1]["locked"], true);
    assert_eq!(grid["children"].as_array().map(Vec::len), Some(2));
    assert_eq!(tree["children"][2], "sizes=none;areas=none");

    dispatch_json(&mut context, 1, resize, r#"{"sizes":[150,50]}"#)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][2], "sizes=150,50;areas=none");
    let grid_change = event_id(&tree["children"][1], "change")?;
    dispatch_json(
        &mut context,
        1,
        grid_change,
        r#"{"areas":[{"id":"a","col":0,"row":0,"colSpan":3,"rowSpan":1,"locked":false},{"id":"b","col":3,"row":0,"colSpan":1,"rowSpan":1,"locked":true}]}"#,
    )?;
    let updated = render(&mut context, 1)?;
    assert_eq!(updated["children"][2], "sizes=150,50;areas=a,b");
    Ok(())
}

const REACT_KIT_PROBE: &str = r#"
import "korvid";
import { createReactRenderer } from "korvid/react";

let hostConfig = null;
const reconciler = {
  createContainer(container) {
    return { container: container };
  },
  updateContainerSync(element, root) {
    const container = root.container;
    container.children.length = 0;
    if (element === null || element === undefined) {
      return;
    }
    function mount(node, parent) {
      if (typeof node === "string" || typeof node === "number") {
        const text = hostConfig.createTextInstance(String(node));
        if (parent === container) {
          hostConfig.appendChildToContainer(parent, text);
        } else {
          hostConfig.appendChild(parent, text);
        }
        return;
      }
      const instance = hostConfig.createInstance(node.type, node.props || {}, container);
      if (parent === container) {
        hostConfig.appendChildToContainer(parent, instance);
      } else {
        hostConfig.appendChild(parent, instance);
      }
      for (const child of node.children || []) {
        mount(child, instance);
      }
    }
    mount(element, container);
  },
  flushSyncFromReconciler(callback) {
    return callback();
  },
  flushPassiveEffects() {},
  injectIntoDevTools() {
    return true;
  },
};

const renderer = createReactRenderer((config) => {
  hostConfig = config;
  return reconciler;
});

const element = {
  type: "div",
  props: { style: { flex: true, flexCol: true } },
  children: [
    { type: "Button", props: { id: "save", label: "Save", variant: "primary", onClick() {} }, children: [] },
    { type: "Checkbox", props: { id: "check", label: "Enable", checked: true, onChange() {} }, children: [] },
    {
      type: "Input",
      props: { id: "name", value: "Ada", placeholder: "Name", onInput() {}, onChange() {} },
      children: [],
    },
    {
      type: "Select",
      props: { id: "pick", options: [{ value: "a", label: "A" }], value: "a", onChange() {} },
      children: [],
    },
    {
      type: "Dialog",
      props: { id: "dlg", label: "Delete", title: "Confirm", onConfirm() {}, onClose() {} },
      children: [],
    },
    { type: "kit", props: { component: "Label", text: "Hello" }, children: [] },
    {
      type: "Resizable",
      props: { id: "split", orientation: "horizontal", sizes: [100, 50] },
      children: [
        { type: "div", props: {}, children: ["Left"] },
        { type: "div", props: {}, children: ["Right"] },
      ],
    },
    {
      type: "Tree",
      props: { id: "tree", items: [{ id: "a", label: "A" }], onSelect() {}, onToggle() {} },
      children: [],
    },
    {
      type: "CodeEditor",
      props: { id: "editor", defaultValue: "x", language: "javascript", onInput() {} },
      children: [],
    },
    { type: "Chart", props: { id: "chart", kind: "bar", data: [{ label: "A", value: 1 }] }, children: [] },
    {
      type: "Table",
      props: { id: "table", columns: [{ key: "a" }], rows: [["1"]] },
      children: [],
    },
    {
      type: "Dock",
      props: {
        id: "dock",
        panels: [{ id: "files", title: "Files" }],
        layout: { center: { tabs: ["files"] } },
        onLayout() {},
      },
      children: [{ type: "div", props: {}, children: ["Files"] }],
    },
  ],
};
globalThis.__kitReactTree = renderer.component(element).__korvidWindowRenderer.render(1);

function renderError(node) {
  try {
    renderer.component(node).__korvidWindowRenderer.render(9);
    return "";
  } catch (error) {
    return String(error && error.message ? error.message : error);
  }
}

globalThis.__kitReactErrors = {
  unknownProp: renderError({ type: "Button", props: { label: "x", bogus: 1 }, children: [] }),
  children: renderError({ type: "Button", props: { label: "x" }, children: ["no"] }),
  unknownComponent: renderError({ type: "kit", props: { component: "Nope" }, children: [] }),
  badEvent: renderError({ type: "Button", props: { label: "x", onChange() {} }, children: [] }),
};
"#;

#[test]
fn react_adapter_maps_kit_host_types_to_kit_descriptors() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    evaluate(&mut context, "kit-probe.js", REACT_KIT_PROBE)?;
    let tree: Value = global_json(&mut context, "globalThis.__kitReactTree")?;
    let children = match tree["children"].as_array() {
        Some(children) => children,
        None => return Err("kit react probe tree has no children".into()),
    };
    let button = &children[0];
    assert_eq!(button["type"], "kit");
    assert_eq!(button["props"]["component"], "Button");
    assert_eq!(button["props"]["label"], "Save");
    assert_eq!(button["props"]["variant"], "primary");
    assert!(
        button["props"]["onClick"].is_null(),
        "event props must not leak into kit props"
    );
    assert!(event_id(button, "click").is_ok(), "button click event bound");

    let checkbox = &children[1];
    assert_eq!(checkbox["props"]["component"], "Checkbox");
    assert_eq!(checkbox["props"]["checked"], true);
    assert!(event_id(checkbox, "change").is_ok(), "checkbox change event bound");

    let input = &children[2];
    assert_eq!(input["props"]["component"], "Input");
    assert_eq!(input["props"]["value"], "Ada");
    assert!(event_id(input, "input").is_ok(), "input event bound");

    let select = &children[3];
    assert_eq!(select["props"]["component"], "Select");
    assert_eq!(select["props"]["options"][0]["value"], "a");
    assert!(event_id(select, "change").is_ok(), "select change event bound");

    let dialog = &children[4];
    assert_eq!(dialog["props"]["component"], "Dialog");
    assert_eq!(dialog["props"]["title"], "Confirm");
    assert!(event_id(dialog, "confirm").is_ok(), "dialog confirm event bound");
    assert!(event_id(dialog, "close").is_ok(), "dialog close event bound");
    assert!(event_id(dialog, "cancel").is_err(), "no cancel handler was given");

    let label = &children[5];
    assert_eq!(label["type"], "kit");
    assert_eq!(label["props"]["component"], "Label");
    assert_eq!(label["props"]["text"], "Hello");

    let resizable = &children[6];
    assert_eq!(resizable["props"]["component"], "Resizable");
    assert_eq!(resizable["props"]["orientation"], "horizontal");
    assert_eq!(resizable["props"]["sizes"][0], 100);
    assert_eq!(resizable["children"].as_array().map(Vec::len), Some(2));

    let tree = &children[7];
    assert_eq!(tree["type"], "kit");
    assert_eq!(tree["props"]["component"], "Tree");
    assert_eq!(tree["props"]["items"][0]["id"], "a");
    assert!(event_id(tree, "select").is_ok(), "tree select event bound");
    assert!(event_id(tree, "toggle").is_ok(), "tree toggle event bound");
    assert!(tree["props"]["onSelect"].is_null(), "select prop must not leak");

    let editor = &children[8];
    assert_eq!(editor["props"]["component"], "CodeEditor");
    assert_eq!(editor["props"]["defaultValue"], "x");
    assert!(event_id(editor, "input").is_ok(), "editor input event bound");

    let chart = &children[9];
    assert_eq!(chart["props"]["component"], "Chart");
    assert_eq!(chart["props"]["kind"], "bar");
    assert_eq!(chart["props"]["data"][0]["value"], 1);

    let table = &children[10];
    assert_eq!(table["props"]["component"], "Table");
    assert_eq!(table["props"]["columns"][0]["key"], "a");
    assert_eq!(table["props"]["rows"][0][0], "1");

    let dock = &children[11];
    assert_eq!(dock["type"], "kit");
    assert_eq!(dock["props"]["component"], "Dock");
    assert_eq!(dock["props"]["panels"][0]["id"], "files");
    assert_eq!(dock["props"]["layout"]["center"]["tabs"][0], "files");
    assert!(event_id(dock, "layout").is_ok(), "dock layout event bound");
    assert!(dock["props"]["onLayout"].is_null(), "onLayout must not leak");
    assert_eq!(dock["children"].as_array().map(Vec::len), Some(1));

    let errors: Value = global_json(&mut context, "globalThis.__kitReactErrors")?;
    assert!(
        errors["unknownProp"]
            .as_str()
            .unwrap_or("")
            .contains("unsupported prop `bogus`"),
        "{errors}"
    );
    assert!(
        errors["children"]
            .as_str()
            .unwrap_or("")
            .contains("cannot have children"),
        "{errors}"
    );
    assert!(
        errors["unknownComponent"]
            .as_str()
            .unwrap_or("")
            .contains("unknown kit component"),
        "{errors}"
    );
    assert!(
        errors["badEvent"].as_str().unwrap_or("").contains("not supported"),
        "{errors}"
    );
    Ok(())
}

const STYLED_EVENTS_APP: &str = r#"
import { div, red, blue, green, hsla } from "korvid";

function Box() {
  const record = (name) => (event) => globalThis.__events.push(name + ":" + JSON.stringify(event));
  return div()
    .id("box")
    .group("card")
    .focusable(2)
    .hover((s) => s.bg(red()))
    .active((s) => s.bg(blue()))
    .focus((s) => s.borderColor(green()))
    .focusVisible((s) => s.bg(hsla(0.5, 1, 0.5, 0.25)))
    .groupHover("card", (s) => s.opacity(0.5))
    .onClick(record("click"))
    .onAuxClick(record("auxClick"))
    .onMouseDown(record("mouseDown"))
    .onMouseUp(record("mouseUp"))
    .onMouseMove(record("mouseMove"))
    .onMouseExit(() => globalThis.__events.push("mouseExit:ctx"))
    .onHover(record("hover"))
    .onScroll(record("scroll"))
    .onKeyDown(record("keyDown"))
    .onKeyUp(record("keyUp"))
    .onFocus(() => globalThis.__events.push("focus:ctx"))
    .onBlur(() => globalThis.__events.push("blur:ctx"));
}

export default async function main(app) {
  globalThis.__events = [];
  await app.openWindow({}, Box);
}
"#;

#[test]
fn state_styles_focusable_group_and_events_reach_the_descriptor() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, STYLED_EVENTS_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["id"], "box");
    assert_eq!(tree["group"], "card");
    assert_eq!(tree["focusable"]["tabIndex"], 2);
    let hover_h = tree["states"]["hover"]["bg"]["h"].as_f64().ok_or("hover bg h")?;
    assert!(hover_h.abs() < 1e-6, "hover bg h = {hover_h}");
    assert_eq!(tree["states"]["hover"]["bg"]["l"], 0.5);
    let active_h = tree["states"]["active"]["bg"]["h"].as_f64().ok_or("active bg h")?;
    assert!((active_h - 0.6666666667).abs() < 1e-6, "active bg h = {active_h}");
    assert_eq!(tree["states"]["focus"]["borderColor"]["l"], 0.25);
    assert_eq!(tree["states"]["focusVisible"]["bg"]["a"], 0.25);
    assert_eq!(tree["states"]["groupHover"]["card"]["opacity"], 0.5);

    let names = [
        "click",
        "auxClick",
        "mouseDown",
        "mouseUp",
        "mouseMove",
        "mouseExit",
        "hover",
        "scroll",
        "keyDown",
        "keyUp",
        "focus",
        "blur",
    ];
    let mut last = 0;
    for name in names {
        let id = event_id(&tree, name)?;
        assert!(id > last, "{name} handler id should increase");
        last = id;
        let payload = match name {
            "hover" => "\"true\"",
            "click" | "auxClick" => {
                r#"{"button":"left","position":{"x":1.0,"y":2.0},"modifiers":{"alt":false,"control":false,"shift":false,"platform":false,"function":false},"clickCount":1}"#
            }
            _ => "{}",
        };
        dispatch_json(&mut context, 1, id, payload)?;
    }
    let events = global_json(&mut context, "globalThis.__events")?;
    let events = events.as_array().ok_or("events is not an array")?;
    let texts: Vec<&str> = events.iter().filter_map(Value::as_str).collect();
    for prefix in [
        "click:",
        "auxClick:",
        "mouseDown:",
        "mouseUp:",
        "mouseMove:",
        "scroll:",
        "keyDown:",
        "keyUp:",
    ] {
        assert!(
            texts.iter().any(|text| text.starts_with(prefix)),
            "missing {prefix} handler call in {texts:?}"
        );
    }
    assert!(texts.contains(&"hover:\"true\""), "{texts:?}");
    assert!(texts.contains(&"mouseExit:ctx"), "{texts:?}");
    assert!(texts.contains(&"focus:ctx"), "{texts:?}");
    assert!(texts.contains(&"blur:ctx"), "{texts:?}");
    Ok(())
}

const HOOKS_APP: &str = r#"
import { div, useReducer, useRef, useMemo, useCallback, useState, useEffect } from "korvid";

function App() {
  const [count, dispatch] = useReducer((state, action) => (action === "inc" ? state + 1 : state), 10);
  const ref = useRef(0);
  ref.current += 1;
  const memo = useMemo(() => {
    globalThis.__memo_calls += 1;
    return { doubled: count * 2 };
  }, [count]);
  const callback = useCallback(() => "cb:" + count, [count]);
  const [tick, setTick] = useState(0);
  useEffect(() => {
    globalThis.__hook_log.push("run:" + tick);
    return () => globalThis.__hook_log.push("cleanup:" + tick);
  }, [tick]);
  if (globalThis.__last_ref !== undefined) {
    globalThis.__ref_same = globalThis.__last_ref === ref;
    globalThis.__cb_same = globalThis.__last_cb === callback;
  }
  globalThis.__last_ref = ref;
  globalThis.__last_cb = callback;
  return div()
    .child("count=" + count + ",memo=" + memo.doubled + ",tick=" + tick + ",ref=" + ref.current)
    .child(div().id("inc").onClick(() => dispatch("inc")))
    .child(div().id("tick").onClick(() => setTick((value) => value + 1)));
}

export default async function main(app) {
  globalThis.__memo_calls = 0;
  globalThis.__hook_log = [];
  await app.openWindow({}, App);
}
"#;

#[test]
fn hooks_use_reducer_ref_memo_callback_and_effects() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, HOOKS_APP)?;
    resolve_open(&mut context, 1)?;

    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "count=10,memo=20,tick=0,ref=1");
    assert_eq!(global_json(&mut context, "globalThis.__memo_calls")?, 1);
    assert_eq!(
        global_json(&mut context, "globalThis.__hook_log")?,
        serde_json::json!([])
    );
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__hook_log")?,
        serde_json::json!(["run:0"])
    );

    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "count=10,memo=20,tick=0,ref=2");
    assert_eq!(global_json(&mut context, "globalThis.__memo_calls")?, 1);
    assert_eq!(global_json(&mut context, "globalThis.__ref_same")?, true);
    assert_eq!(global_json(&mut context, "globalThis.__cb_same")?, true);
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__hook_log")?,
        serde_json::json!(["run:0"])
    );

    let inc = event_id(&tree["children"][1], "click")?;
    dispatch(&mut context, 1, inc)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "count=11,memo=22,tick=0,ref=3");
    assert_eq!(global_json(&mut context, "globalThis.__memo_calls")?, 2);
    assert_eq!(global_json(&mut context, "globalThis.__ref_same")?, true);
    assert_eq!(global_json(&mut context, "globalThis.__cb_same")?, false);
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__hook_log")?,
        serde_json::json!(["run:0"])
    );

    let tick = event_id(&tree["children"][2], "click")?;
    dispatch(&mut context, 1, tick)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "count=11,memo=22,tick=1,ref=4");
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__hook_log")?,
        serde_json::json!(["run:0", "cleanup:0", "run:1"])
    );
    Ok(())
}

const UNMOUNT_APP: &str = r#"
import { div, h, useState, useEffect } from "korvid";

function Child() {
  useEffect(() => {
    globalThis.__log.push("child:run");
    return () => globalThis.__log.push("child:cleanup");
  }, []);
  return div().id("child").child("child");
}

function App() {
  const [show, setShow] = useState(true);
  return div()
    .child(show ? h(Child) : "gone")
    .child(div().id("toggle").onClick(() => setShow((value) => !value)));
}

export default async function main(app) {
  globalThis.__log = [];
  await app.openWindow({}, App);
}
"#;

#[test]
fn effects_clean_up_on_unmount_and_window_close() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, UNMOUNT_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__log")?,
        serde_json::json!(["child:run"])
    );

    let toggle = event_id(&tree["children"][1], "click")?;
    dispatch(&mut context, 1, toggle)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "gone");
    assert_eq!(
        global_json(&mut context, "globalThis.__log")?,
        serde_json::json!(["child:run", "child:cleanup"])
    );

    let toggle = event_id(&tree["children"][1], "click")?;
    dispatch(&mut context, 1, toggle)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0]["id"], "child");
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__log")?,
        serde_json::json!(["child:run", "child:cleanup", "child:run"])
    );
    call_global(&mut context, "__korvid_window_gone", &[JsValue::number(1.0)])?;
    assert_eq!(
        global_json(&mut context, "globalThis.__log")?,
        serde_json::json!(["child:run", "child:cleanup", "child:run", "child:cleanup"])
    );
    let error = expect_error(call_global(&mut context, "__korvid_render", &[JsValue::number(1.0)]));
    let message = match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(&mut context, js_error),
        None => error.to_string(),
    };
    assert!(message.contains("unknown window 1"), "{message}");
    Ok(())
}

const CONTEXT_APP: &str = r#"
import { div, h, createContext, useContext, useApp, useWindow } from "korvid";

const Theme = createContext("light");

function Reader() {
  const theme = useContext(Theme);
  const app = useApp();
  const window = useWindow();
  return div()
    .child(theme + ":" + (app === globalThis.__expected_app) + ":" + (window === globalThis.__expected_window));
}

export default async function main(app) {
  globalThis.__expected_app = app;
  const window = await app.openWindow({}, () =>
    div().children([
      h(Theme.Provider, { value: "dark" }, h(Reader)),
      h(Theme.Provider, { value: "blue" }, h(Reader)),
      h(Reader),
    ]),
  );
  globalThis.__expected_window = window;
}
"#;

#[test]
fn context_provides_values_and_use_app_window_return_live_handles() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, CONTEXT_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = match render(&mut context, 1) {
        Ok(tree) => tree,
        Err(error) => {
            let message = match error.downcast_ref::<JsError>() {
                Some(js_error) => describe(&mut context, js_error),
                None => error.to_string(),
            };
            panic!("context render failed: {message}");
        }
    };
    let children = tree["children"].as_array().ok_or("children array")?;
    assert_eq!(children.len(), 3);
    assert_eq!(children[0]["children"][0], "dark:true:true");
    assert_eq!(children[1]["children"][0], "blue:true:true");
    assert_eq!(children[2]["children"][0], "light:true:true");
    Ok(())
}

const ENTITY_APP: &str = r#"
import { div, h, createEntity, useState } from "korvid";

const store = createEntity({ count: 0 });

function Reader() {
  const value = store.get();
  return div().id("reader").child("entity=" + value.count);
}

function App() {
  const [show, setShow] = useState(true);
  return div()
    .child(show ? h(Reader) : "hidden")
    .child(div().id("toggle").onClick(() => setShow((value) => !value)));
}

export default async function main(app) {
  globalThis.__store = store;
  await app.openWindow({}, App);
}
"#;

#[test]
fn entities_notify_only_the_windows_that_read_them() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, ENTITY_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "entity=0");

    context.eval("globalThis.__store.set({ count: 1 })")?;
    assert_eq!(calls(&mut context, "notifies")?, serde_json::json!([1]));
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "entity=1");

    context.eval(
        "globalThis.__seen = []; globalThis.__unsub = globalThis.__store.subscribe((value) => globalThis.__seen.push(value.count));",
    )?;
    context.eval("globalThis.__store.update((current) => { current.count = 2; })")?;
    assert_eq!(global_json(&mut context, "globalThis.__seen")?, serde_json::json!([2]));
    assert_eq!(calls(&mut context, "notifies")?, serde_json::json!([1, 1]));
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "entity=2");

    context.eval("globalThis.__unsub()")?;
    context.eval("globalThis.__store.set({ count: 3 })")?;
    assert_eq!(global_json(&mut context, "globalThis.__seen")?, serde_json::json!([2]));
    assert_eq!(calls(&mut context, "notifies")?, serde_json::json!([1, 1, 1]));

    context.eval("globalThis.__store.get()")?;
    let toggle = event_id(&tree["children"][1], "click")?;
    dispatch(&mut context, 1, toggle)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "hidden");
    let before = calls(&mut context, "notifies")?;
    context.eval("globalThis.__store.set({ count: 4 })")?;
    assert_eq!(calls(&mut context, "notifies")?, before);
    Ok(())
}

const HANDLES_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const before = app.windows().length;
  const win = await app.openWindow({ title: "Win" }, () =>
    div().id("box").focusable().child("handles").onClick(() => {}),
  );
  const snapshot = {
    id: win.id,
    title: win.title,
    bounds: win.bounds,
    viewportSize: win.viewportSize,
    isActive: win.isActive,
  };
  win.activate();
  win.focus("box");
  win.setTitle("Renamed");
  win.refresh();
  win.scrollListToItem("rows", 12, { strategy: "top", offset: 1, strict: true });
  const active = app.activeWindow();
  const handles = {
    before,
    snapshot,
    activeId: active === null ? null : active.id,
    activeSame: active === win,
    windows: app.windows().map((window) => window.id),
    windowsSame: app.windows()[0] === win,
    clipboardBefore: app.clipboard.readText(),
  };
  app.clipboard.writeText("copied");
  handles.clipboardAfter = app.clipboard.readText();
  globalThis.__handles = handles;
  const errors = [];
  try {
    win.focus(123);
  } catch (error) {
    errors.push(error.message);
  }
  try {
    app.clipboard.writeText(123);
  } catch (error) {
    errors.push(error.message);
  }
  try {
    win.scrollListToItem("rows", -1);
  } catch (error) {
    errors.push(error.message);
  }
  try {
    win.scrollListToItem("rows", 0, { strategy: "sideways" });
  } catch (error) {
    errors.push(error.message);
  }
  globalThis.__handle_errors = errors;
}
"#;

#[test]
fn window_and_app_handles_match_the_contract() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, HANDLES_APP)?;
    resolve_open(&mut context, 1)?;
    let handles = global_json(&mut context, "globalThis.__handles")?;
    assert_eq!(handles["before"], 0);
    assert_eq!(handles["snapshot"]["id"], 1);
    assert_eq!(handles["snapshot"]["title"], "Counter");
    assert_eq!(handles["snapshot"]["bounds"]["origin"]["x"], 10.0);
    assert_eq!(handles["snapshot"]["bounds"]["origin"]["y"], 20.0);
    assert_eq!(handles["snapshot"]["bounds"]["size"]["width"], 400.0);
    assert_eq!(handles["snapshot"]["bounds"]["size"]["height"], 300.0);
    assert_eq!(handles["snapshot"]["viewportSize"]["width"], 400.0);
    assert_eq!(handles["snapshot"]["viewportSize"]["height"], 300.0);
    assert_eq!(handles["snapshot"]["isActive"], true);
    assert_eq!(handles["activeId"], 1);
    assert_eq!(handles["activeSame"], true);
    assert_eq!(handles["windows"], serde_json::json!([1]));
    assert_eq!(handles["windowsSame"], true);
    assert!(handles["clipboardBefore"].is_null());
    assert_eq!(handles["clipboardAfter"], "copied");

    assert_eq!(calls(&mut context, "clipboardWrites")?, serde_json::json!(["copied"]));
    assert_eq!(
        calls(&mut context, "windowActions")?,
        serde_json::json!([
            [1, "activate", ""],
            [1, "focus", "box"],
            [1, "setTitle", "Renamed"],
            [1, "refresh", ""],
            [
                1,
                "scrollListToItem",
                "{\"elementId\":\"rows\",\"index\":12,\"strategy\":\"top\",\"offset\":1,\"strict\":true}"
            ],
        ])
    );
    let errors = global_json(&mut context, "globalThis.__handle_errors")?;
    let errors = errors.as_array().ok_or("errors array")?;
    assert_eq!(errors.len(), 4);
    assert!(
        errors[0]
            .as_str()
            .is_some_and(|text| text.contains("element id string"))
    );
    assert!(
        errors[1]
            .as_str()
            .is_some_and(|text| text.contains("writeText expects a string"))
    );
    assert!(
        errors[2]
            .as_str()
            .is_some_and(|text| text.contains("index expects a non-negative integer"))
    );
    assert!(errors[3].as_str().is_some_and(|text| text.contains("strategy expects")));
    Ok(())
}

const MEASURE_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const win = await app.openWindow({ title: "Measure" }, () => div().id("box"));
  globalThis.__measure_window = win;
  globalThis.__measure_sync = win.elementBounds("box");
  globalThis.__measure_missing = win.elementBounds("missing");
  globalThis.__measure_calls = [];
  win.measure("box", (bounds) => globalThis.__measure_calls.push(bounds));
  win.measure("missing", (bounds) => globalThis.__measure_calls.push(bounds));
  const errors = [];
  try {
    win.elementBounds(123);
  } catch (error) {
    errors.push(error.message);
  }
  try {
    win.measure("box", null);
  } catch (error) {
    errors.push(error.message);
  }
  try {
    win.measure(123, () => {});
  } catch (error) {
    errors.push(error.message);
  }
  globalThis.__measure_errors = errors;
}
"#;

#[test]
fn window_measure_reports_element_bounds() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, MEASURE_APP)?;
    resolve_open(&mut context, 1)?;
    let sync = global_json(&mut context, "globalThis.__measure_sync")?;
    assert_eq!(sync["origin"]["x"], 12.0);
    assert_eq!(sync["origin"]["y"], 34.0);
    assert_eq!(sync["size"]["width"], 56.0);
    assert_eq!(sync["size"]["height"], 78.0);
    assert!(global_json(&mut context, "globalThis.__measure_missing")?.is_null());
    assert_eq!(
        global_json(&mut context, "globalThis.__measure_calls")?,
        serde_json::json!([])
    );
    assert_eq!(calls(&mut context, "measureRequests")?, serde_json::json!([1, 1]));

    call_global(&mut context, "__korvid_measurements", &[JsValue::number(1.0)])?;
    let measured = global_json(&mut context, "globalThis.__measure_calls")?;
    let measured = measured.as_array().ok_or("measure calls array")?;
    assert_eq!(measured.len(), 2);
    assert_eq!(measured[0]["size"]["width"], 56.0);
    assert!(measured[1].is_null());

    let errors = global_json(&mut context, "globalThis.__measure_errors")?;
    let errors = errors.as_array().ok_or("measure errors array")?;
    assert_eq!(errors.len(), 3);
    assert!(
        errors[0]
            .as_str()
            .is_some_and(|text| text.contains("element id string"))
    );
    assert!(
        errors[1]
            .as_str()
            .is_some_and(|text| text.contains("callback function"))
    );
    assert!(
        errors[2]
            .as_str()
            .is_some_and(|text| text.contains("element id string"))
    );
    Ok(())
}

const MEASURE_IMMEDIATE_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const win = await app.openWindow({ title: "Measure" }, () => div().id("box"));
  globalThis.__immediate = "not-called";
  win.measure("box", (bounds) => {
    globalThis.__immediate = bounds;
  });
}
"#;

#[test]
fn window_measure_runs_immediately_without_a_live_frame_loop() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    context.eval("globalThis.__measure_request_scheduled = false")?;
    start_app(&mut context, MEASURE_IMMEDIATE_APP)?;
    resolve_open(&mut context, 1)?;
    let immediate = global_json(&mut context, "globalThis.__immediate")?;
    assert_eq!(immediate["origin"]["y"], 34.0);
    assert_eq!(calls(&mut context, "measureRequests")?, serde_json::json!([1]));
    Ok(())
}

const MISSING_DEPS_APP: &str = r#"
import { div, useMemo } from "korvid";

function Broken() {
  useMemo(() => 1);
  return div();
}

export default async function main(app) {
  await app.openWindow({}, Broken);
}
"#;

#[test]
fn memo_hooks_require_a_dependencies_array() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, MISSING_DEPS_APP)?;
    resolve_open(&mut context, 1)?;
    let error = expect_error(call_global(&mut context, "__korvid_render", &[JsValue::number(1.0)]));
    let message = match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(&mut context, js_error),
        None => error.to_string(),
    };
    assert!(
        message.contains("useMemo expects an array of dependencies"),
        "{message}"
    );
    Ok(())
}

const DUPLICATE_ID_APP: &str = r#"
import { div } from "korvid";

function App() {
  return div()
    .child(div().id("dup"))
    .child(div().id("dup"));
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn duplicate_explicit_element_ids_are_rejected() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, DUPLICATE_ID_APP)?;
    resolve_open(&mut context, 1)?;
    let error = expect_error(call_global(&mut context, "__korvid_render", &[JsValue::number(1.0)]));
    let message = match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(&mut context, js_error),
        None => error.to_string(),
    };
    assert!(message.contains("duplicate element id \"dup\""), "{message}");
    Ok(())
}

const ASSETS_APP: &str = r#"
import { assets } from "korvid";

export default async function main() {
  const raw = assets.read("assets/raw.bin");
  const hello = assets.read("assets/note.txt");
  globalThis.__assets_probe = {
    list: assets.list(),
    hasNote: assets.has("assets/note.txt"),
    hasMissing: assets.has("assets/missing.txt"),
    text: assets.readText("assets/note.txt"),
    raw: [raw.length, raw[0], raw[1], raw[2]],
    rawIsBytes: raw instanceof Uint8Array,
    hello: [hello.length, hello[0]],
  };
  const errors = [];
  const capture = (fn) => {
    try {
      fn();
    } catch (error) {
      errors.push(error.message);
    }
  };
  capture(() => assets.read("assets/missing.txt"));
  capture(() => assets.readText("assets/missing.txt"));
  capture(() => assets.read(5));
  capture(() => assets.has(null));
  capture(() => assets.readText(5));
  capture(() => assets.has(undefined));
  globalThis.__assets_errors = errors;
}
"#;

#[test]
fn assets_read_has_list_and_refuse_missing_paths() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, ASSETS_APP)?;
    let probe = global_json(&mut context, "globalThis.__assets_probe")?;
    assert_eq!(
        probe["list"],
        serde_json::json!([
            "assets/logo.png",
            "assets/note.txt",
            "assets/raw.bin",
            "icons/check.svg"
        ])
    );
    assert_eq!(probe["hasNote"], true);
    assert_eq!(probe["hasMissing"], false);
    assert_eq!(probe["text"], "hello");
    assert_eq!(probe["raw"], serde_json::json!([3, 0, 255, 254]));
    assert_eq!(probe["rawIsBytes"], true);
    assert_eq!(probe["hello"], serde_json::json!([5, 104]));

    let errors = global_json(&mut context, "globalThis.__assets_errors")?;
    let errors = errors.as_array().ok_or("errors array")?;
    assert_eq!(errors.len(), 6, "unexpected errors: {errors:?}");
    let missing = "korvid: asset \"assets/missing.txt\" is not in the snapshot";
    assert_eq!(errors[0], missing);
    assert_eq!(errors[1], missing);
    assert!(
        errors[2]
            .as_str()
            .ok_or("message")?
            .contains("assets.read expects a string"),
        "{}",
        errors[2]
    );
    assert!(
        errors[3]
            .as_str()
            .ok_or("message")?
            .contains("assets.has expects a string"),
        "{}",
        errors[3]
    );
    assert!(
        errors[4]
            .as_str()
            .ok_or("message")?
            .contains("assets.readText expects a string"),
        "{}",
        errors[4]
    );
    assert!(
        errors[5]
            .as_str()
            .ok_or("message")?
            .contains("assets.has expects a string"),
        "{}",
        errors[5]
    );
    Ok(())
}

const MEDIA_APP: &str = r#"
import { canvas, div, img, path, rgb, svg } from "korvid";

function App() {
  return div()
    .id("root")
    .child(img("assets/logo.png").objectFit("cover"))
    .child(svg("icons/check.svg"))
    .child(svg().externalPath("/tmp/icon.svg"))
    .child(svg().data(new Uint8Array([1, 2, 3])))
    .child(
      canvas({
        paint(bounds, painter, ctx) {
          globalThis.__paint_ctx = { app: typeof ctx.app, window: typeof ctx.window };
          painter.paintRect(
            { origin: { x: 10, y: 20 }, size: { width: 30, height: 40 } },
            { background: rgb(0xff0000), cornerRadii: 4, borderWidths: { top: 1, left: 2 } },
          );
          painter.paintPath(
            bounds,
            path()
              .moveTo(0, 0)
              .lineTo(10, 0)
              .curveTo(10, 10, 5, 0)
              .cubicBezierTo(0, 10, 2, 4, 3, 5)
              .close()
              .build(),
            rgb(0x00ff00),
          );
        },
      }),
    );
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn img_svg_and_canvas_reach_the_descriptor() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, MEDIA_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    let children = tree["children"].as_array().ok_or("children array")?;
    assert_eq!(children.len(), 5);
    assert_eq!(children[0]["type"], "img");
    assert_eq!(children[0]["props"]["src"], "assets/logo.png");
    assert_eq!(children[0]["props"]["objectFit"], "cover");
    assert_eq!(children[1]["type"], "svg");
    assert_eq!(children[1]["props"]["path"], "icons/check.svg");
    assert_eq!(children[2]["props"]["externalPath"], "/tmp/icon.svg");
    assert_eq!(children[3]["props"]["data"], "AQID");
    assert_eq!(children[4]["type"], "canvas");
    let paint_id = children[4]["props"]["paint"].as_u64().ok_or("paint handler id")?;

    let ops_json = call_global(
        &mut context,
        "__korvid_paint_canvas",
        &[
            JsValue::number(paint_id as f64),
            JsValue::string(r#"{"origin":{"x":0.0,"y":0.0},"size":{"width":100.0,"height":50.0}}"#),
        ],
    )?
    .as_string()
    .ok_or("paint ops string")?;
    let ops: Value = serde_json::from_str(&ops_json)?;
    let ops = ops.as_array().ok_or("ops array")?;
    assert_eq!(ops.len(), 2, "unexpected paint ops: {ops:?}");
    assert_eq!(ops[0]["op"], "rect");
    assert_eq!(ops[0]["bounds"]["origin"]["x"], 10.0);
    assert_eq!(ops[0]["bounds"]["size"]["height"], 40.0);
    assert_eq!(ops[0]["style"]["background"]["r"], 1.0);
    assert_eq!(ops[0]["style"]["background"]["g"], 0.0);
    assert_eq!(ops[0]["style"]["cornerRadii"], 4.0);
    assert_eq!(ops[0]["style"]["borderWidths"]["left"], 2.0);
    assert_eq!(ops[1]["op"], "path");
    assert_eq!(ops[1]["bounds"]["size"]["width"], 100.0);
    assert_eq!(
        ops[1]["path"],
        serde_json::json!([
            ["M", 0, 0],
            ["L", 10, 0],
            ["Q", 10, 10, 5, 0],
            ["C", 0, 10, 2, 4, 3, 5],
            ["Z"]
        ])
    );
    assert_eq!(ops[1]["color"]["r"], 0.0);
    assert_eq!(ops[1]["color"]["g"], 1.0);
    assert_eq!(ops[1]["color"]["b"], 0.0);
    assert_eq!(ops[1]["color"]["a"], 1.0);

    let ctx = global_json(&mut context, "globalThis.__paint_ctx")?;
    assert_eq!(ctx["app"], "object");
    assert_eq!(ctx["window"], "object");

    let unknown = call_global(
        &mut context,
        "__korvid_paint_canvas",
        &[JsValue::number(9999.0), JsValue::string("{}")],
    )?
    .as_string()
    .ok_or("unknown handler ops string")?;
    assert_eq!(unknown, "[]");
    Ok(())
}

const MEDIA_ERRORS_APP: &str = r#"
import { canvas, img, path, red, svg } from "korvid";

export default async function main(app) {
  const messages = [];
  const capture = (fn) => {
    try {
      fn();
    } catch (error) {
      messages.push(error.message);
    }
  };
  capture(() => img(5));
  capture(() => img("assets/logo.png").objectFit("bogus"));
  capture(() => svg("icons/check.svg").data("not bytes"));
  capture(() => canvas({}));
  capture(() => path().moveTo("a", 0));
  capture(() => path().curveTo(1, 2, 3));
  globalThis.__media_errors = messages;

  await app.openWindow(
    {},
    () =>
      canvas({
        paint(bounds, painter) {
          const paintErrors = [];
          try {
            painter.paintRect(null, {});
          } catch (error) {
            paintErrors.push(error.message);
          }
          try {
            painter.paintPath(bounds, {}, red());
          } catch (error) {
            paintErrors.push(error.message);
          }
          globalThis.__paint_errors = paintErrors;
          painter.paintRect(bounds, {});
        },
      }),
  );
}
"#;

#[test]
fn media_constructors_and_painter_validate_arguments() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, MEDIA_ERRORS_APP)?;
    resolve_open(&mut context, 1)?;
    let messages = global_json(&mut context, "globalThis.__media_errors")?;
    let messages = messages.as_array().ok_or("messages array")?;
    let texts: Vec<&str> = messages.iter().filter_map(Value::as_str).collect();
    assert_eq!(texts.len(), 6, "unexpected messages: {texts:?}");
    assert!(texts[0].contains("img expects a string"), "{}", texts[0]);
    assert!(
        texts[1].contains("objectFit expects cover, contain, fill, none or scale-down"),
        "{}",
        texts[1]
    );
    assert!(texts[2].contains("svg.data expects a Uint8Array"), "{}", texts[2]);
    assert!(
        texts[3].contains("canvas expects an options object with a paint function"),
        "{}",
        texts[3]
    );
    assert!(texts[4].contains("moveTo x expects a finite number"), "{}", texts[4]);
    assert!(
        texts[5].contains("curveTo ctrlY expects a finite number"),
        "{}",
        texts[5]
    );

    let tree = render(&mut context, 1)?;
    let paint_id = tree["props"]["paint"].as_u64().ok_or("paint handler id")?;
    let ops_json = call_global(
        &mut context,
        "__korvid_paint_canvas",
        &[
            JsValue::number(paint_id as f64),
            JsValue::string(r#"{"origin":{"x":0.0,"y":0.0},"size":{"width":10.0,"height":10.0}}"#),
        ],
    )?
    .as_string()
    .ok_or("paint ops string")?;
    let ops: Value = serde_json::from_str(&ops_json)?;
    assert_eq!(ops[0]["style"], serde_json::json!({}));

    let paint_errors = global_json(&mut context, "globalThis.__paint_errors")?;
    let paint_errors = paint_errors.as_array().ok_or("paint errors array")?;
    let paint_texts: Vec<&str> = paint_errors.iter().filter_map(Value::as_str).collect();
    assert_eq!(paint_texts.len(), 2, "unexpected paint errors: {paint_texts:?}");
    assert!(
        paint_texts[0].contains("painter.paintRect expects a bounds object"),
        "{}",
        paint_texts[0]
    );
    assert!(
        paint_texts[1].contains("painter.paintPath expects a path from path().build()"),
        "{}",
        paint_texts[1]
    );
    Ok(())
}

#[test]
fn web_basics_provide_encoding_base64_and_performance() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

function hex(bytes, count) {
  const length = count === undefined ? bytes.length : count;
  let out = "";
  for (let index = 0; index < length; index++) {
    out += (bytes[index] < 16 ? "0" : "") + bytes[index].toString(16);
  }
  return out;
}

const encoder = new TextEncoder();
const utf8 = encoder.encode("Aé€😀");
const lone = encoder.encode("\ud800");
const intoBuffer = new Uint8Array(4);
const intoFull = encoder.encodeInto("€", intoBuffer);
const intoTiny = encoder.encodeInto("€x", new Uint8Array(2));
const intoPair = encoder.encodeInto("😀a", new Uint8Array(4));
const intoAscii = encoder.encodeInto("ab", new Uint8Array(1));

const decoder = new TextDecoder();
const unicode = decoder.decode(utf8);
const withBom = new Uint8Array([0xef, 0xbb, 0xbf, 0x61]);
const bomDefault = decoder.decode(withBom);
const bomKept = new TextDecoder(" UTF-8 ", { ignoreBOM: true }).decode(withBom);
const invalid = decoder.decode(new Uint8Array([0x61, 0xff, 0x62]));
let fatalError = "";
try {
  new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array([0xff]));
} catch (error) {
  fatalError = error.name + ":" + (error instanceof TypeError);
}
const streamDecoder = new TextDecoder();
const streamA = streamDecoder.decode(new Uint8Array([0xe2, 0x82]), { stream: true });
const streamB = streamDecoder.decode(new Uint8Array([0xac]), { stream: true });
const streamDone = streamDecoder.decode(new Uint8Array([0x21]));
let badLabel = "";
try {
  new TextDecoder("windows-1252");
} catch (error) {
  badLabel = error.name;
}
const view = new DataView(new ArrayBuffer(2));
view.setUint8(0, 0x68);
view.setUint8(1, 0x69);
const arrayBufferText = decoder.decode(new Uint8Array([0x68, 0x69]).buffer);

globalThis.__now_ms = 12.5;
const nowA = performance.now();
globalThis.__now_ms = 13.25;
const nowB = performance.now();
const timeOrigin = performance.timeOrigin;

globalThis.__web_probe = {
  types: [
    typeof TextEncoder,
    typeof TextDecoder,
    typeof atob,
    typeof btoa,
    typeof performance,
    typeof performance.now,
  ],
  enumerable: [
    Object.keys(globalThis).indexOf("TextEncoder") !== -1,
    Object.keys(globalThis).indexOf("atob") !== -1,
    Object.keys(globalThis).indexOf("performance") !== -1,
  ],
  encoding: encoder.encoding,
  decoderEncoding: decoder.encoding,
  utf8: hex(utf8),
  lone: hex(lone),
  intoFull: [intoFull.read, intoFull.written, hex(intoBuffer, intoFull.written)],
  intoTiny: [intoTiny.read, intoTiny.written],
  intoPair: [intoPair.read, intoPair.written],
  intoAscii: [intoAscii.read, intoAscii.written],
  unicode: unicode,
  bomDefault: bomDefault,
  bomKept: [bomKept.length, bomKept.charCodeAt(0)],
  invalid: invalid,
  fatalError: fatalError,
  stream: [streamA, streamB, streamDone],
  badLabel: badLabel,
  dataView: decoder.decode(view),
  arrayBuffer: arrayBufferText,
  base64: [
    btoa("hello"),
    btoa("\u00ff"),
    atob("aGVsbG8="),
    atob("aGVs bG8"),
    atob("YQ=="),
    atob("YQ"),
    atob(""),
  ],
  base64Errors: (() => {
    const names = [];
    const attempts = [
      () => btoa("\u0100"),
      () => atob("!!!!"),
      () => atob("a"),
      () => atob("YQ="),
    ];
    for (const attempt of attempts) {
      try {
        attempt();
        names.push("none");
      } catch (error) {
        names.push(error.name);
      }
    }
    return names;
  })(),
  performance: [nowA, nowB, Math.abs(timeOrigin - (Date.now() - 13.25)) < 2000],
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__web_probe")?;
    assert_eq!(
        probe["types"],
        serde_json::json!(["function", "function", "function", "function", "object", "function"])
    );
    assert_eq!(probe["enumerable"], serde_json::json!([false, false, false]));
    assert_eq!(probe["encoding"], "utf-8");
    assert_eq!(probe["decoderEncoding"], "utf-8");
    assert_eq!(probe["utf8"], "41c3a9e282acf09f9880");
    assert_eq!(probe["lone"], "efbfbd");
    assert_eq!(probe["intoFull"], serde_json::json!([1, 3, "e282ac"]));
    assert_eq!(probe["intoTiny"], serde_json::json!([0, 0]));
    assert_eq!(probe["intoPair"], serde_json::json!([2, 4]));
    assert_eq!(probe["intoAscii"], serde_json::json!([1, 1]));
    assert_eq!(probe["unicode"], "Aé€😀");
    assert_eq!(probe["bomDefault"], "a");
    assert_eq!(probe["bomKept"], serde_json::json!([2, 0xfeff]));
    assert_eq!(probe["invalid"], "a\u{fffd}b");
    assert_eq!(probe["fatalError"], "TypeError:true");
    assert_eq!(probe["stream"], serde_json::json!(["", "€", "!"]));
    assert_eq!(probe["badLabel"], "RangeError");
    assert_eq!(probe["dataView"], "hi");
    assert_eq!(probe["arrayBuffer"], "hi");
    assert_eq!(
        probe["base64"],
        serde_json::json!(["aGVsbG8=", "/w==", "hello", "hello", "a", "a", ""])
    );
    assert_eq!(
        probe["base64Errors"],
        serde_json::json!([
            "InvalidCharacterError",
            "InvalidCharacterError",
            "InvalidCharacterError",
            "InvalidCharacterError"
        ])
    );
    assert_eq!(probe["performance"], serde_json::json!([12.5, 13.25, true]));
    Ok(())
}

#[test]
fn web_crypto_fills_typed_arrays_and_makes_uuids() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const bytes = new Uint8Array(4);
const returned = crypto.getRandomValues(bytes);

// A view over a larger buffer fills only its own range.
const big = new Uint8Array(8);
const view = big.subarray(2, 6);
crypto.getRandomValues(view);

// The words view sees the same bytes the filler produced.
const words = new Uint32Array(1);
crypto.getRandomValues(words);

// An empty array is accepted and stays empty.
const empty = new Uint8Array(0);
crypto.getRandomValues(empty);

// BigInt64Array is an integer TypedArray too, when the engine has it.
const bigintFilled = typeof BigInt64Array === "function" ? (() => {
  const values = new BigInt64Array(1);
  crypto.getRandomValues(values);
  return new Uint8Array(values.buffer).join(",");
})() : "absent";

const rejected = [];
for (const attempt of [
  () => crypto.getRandomValues(new Float32Array(1)),
  () => crypto.getRandomValues(new Float64Array(1)),
  () => crypto.getRandomValues(new DataView(new ArrayBuffer(4))),
  () => crypto.getRandomValues(new ArrayBuffer(4)),
  () => crypto.getRandomValues([1, 2, 3, 4]),
  () => crypto.getRandomValues(),
]) {
  try {
    attempt();
    rejected.push("none");
  } catch (error) {
    rejected.push(error.name + ":" + (error instanceof TypeError));
  }
}

let quota = "";
try {
  crypto.getRandomValues(new Uint8Array(65537));
} catch (error) {
  quota = error.name;
}

const uuid = crypto.randomUUID();
const uuidVersion = uuid.slice(14, 15);
const uuidVariant = uuid.slice(19, 20);
const unbound = crypto.getRandomValues;
const unboundBytes = new Uint8Array(4);
unbound(unboundBytes);

globalThis.__crypto_probe = {
  types: [typeof crypto, typeof crypto.getRandomValues, typeof crypto.randomUUID],
  enumerable: Object.keys(globalThis).indexOf("crypto") !== -1,
  returnedSame: returned === bytes,
  bytes: Array.from(bytes),
  view: [Array.from(big.subarray(0, 2)), Array.from(view), Array.from(big.subarray(6))],
  words: Array.from(new Uint8Array(words.buffer)),
  emptyLength: empty.length,
  bigintFilled,
  rejected,
  quota,
  uuid,
  uuidShape: [uuid.length, uuidVersion, uuidVariant],
  unboundBytes: Array.from(unboundBytes),
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__crypto_probe")?;
    assert_eq!(probe["types"], serde_json::json!(["object", "function", "function"]));
    assert_eq!(probe["enumerable"], false);
    assert_eq!(probe["returnedSame"], true);
    // The fake bridge fills byte i with (i * 7 + 3) & 0xff: 3, 10, 17, 24.
    assert_eq!(probe["bytes"], serde_json::json!([3, 10, 17, 24]));
    assert_eq!(probe["view"], serde_json::json!([[0, 0], [3, 10, 17, 24], [0, 0]]));
    assert_eq!(probe["words"], serde_json::json!([3, 10, 17, 24]));
    assert_eq!(probe["emptyLength"], 0);
    assert_eq!(probe["bigintFilled"], "3,10,17,24,31,38,45,52");
    assert_eq!(probe["rejected"], serde_json::json!(vec!["TypeError:true"; 6]));
    assert_eq!(probe["quota"], "QuotaExceededError");
    assert_eq!(probe["uuid"], "030a1118-1f26-4d34-bb42-4950575e656c");
    assert_eq!(probe["uuidShape"], serde_json::json!([36, "4", "b"]));
    assert_eq!(probe["unboundBytes"], serde_json::json!([3, 10, 17, 24]));
    Ok(())
}

#[test]
fn web_crypto_subtle_digests_and_hmac_keys() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const encoder = new TextEncoder();
const map = (bytes) => Array.from(new Uint8Array(bytes));

const digestA = await crypto.subtle.digest("SHA-256", encoder.encode("abc"));
const digestB = await crypto.subtle.digest({ name: "sha-256" }, encoder.encode("abc"));
const digestOther = await crypto.subtle.digest("SHA-256", encoder.encode("abd"));
const digestLengths = {};
for (const name of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]) {
  digestLengths[name] = (await crypto.subtle.digest(name, new Uint8Array(0))).byteLength;
}

const usages = ["sign", "verify"];
const key = await crypto.subtle.importKey(
  "raw",
  encoder.encode("secret"),
  { name: "HMAC", hash: "SHA-256" },
  true,
  usages,
);
const keyShape = [
  key.type,
  key.extractable,
  key.algorithm.name,
  key.algorithm.length,
  key.algorithm.hash.name,
  key.usages.join(","),
  key instanceof CryptoKey,
  typeof CryptoKey,
];
const exportedBytes = new Uint8Array(await crypto.subtle.exportKey("raw", key));
const jwk = await crypto.subtle.exportKey("jwk", key);
const importedJwk = await crypto.subtle.importKey(
  "jwk",
  jwk,
  { name: "HMAC", hash: "SHA-256" },
  false,
  ["verify"],
);

const signature = await crypto.subtle.sign({ name: "HMAC" }, key, encoder.encode("message"));
const signatureAgain = await crypto.subtle.sign("HMAC", key, encoder.encode("message"));
const signatureOther = await crypto.subtle.sign(
  { name: "HMAC", hash: "SHA-1" },
  key,
  encoder.encode("messagf"),
);
const signatureViaJwk = await crypto.subtle.verify(
  { name: "HMAC" },
  importedJwk,
  signature,
  encoder.encode("message"),
);
const verifyOther = await crypto.subtle.verify(
  { name: "HMAC" },
  importedJwk,
  signature,
  encoder.encode("messagf"),
);
const verifyShort = await crypto.subtle.verify(
  { name: "HMAC" },
  importedJwk,
  new Uint8Array(3),
  encoder.encode("message"),
);
const verifyTampered = await crypto.subtle.verify(
  { name: "HMAC" },
  importedJwk,
  new Uint8Array(signature).map((byte, index) => (index === 0 ? byte ^ 1 : byte)),
  encoder.encode("message"),
);

const generated = await crypto.subtle.generateKey(
  { name: "HMAC", hash: "SHA-384" },
  false,
  ["sign"],
);
const generatedShort = await crypto.subtle.generateKey(
  { name: "HMAC", hash: "SHA-256", length: 64 },
  true,
  ["verify"],
);

const signOnly = await crypto.subtle.importKey(
  "raw",
  encoder.encode("k"),
  { name: "HMAC", hash: "SHA-256" },
  false,
  ["sign"],
);
const verifyOnly = await crypto.subtle.importKey(
  "raw",
  encoder.encode("k"),
  { name: "HMAC", hash: "SHA-256" },
  false,
  ["verify"],
);

const errors = [];
for (const attempt of [
  () => crypto.subtle.digest("MD5", new Uint8Array(1)),
  () => crypto.subtle.digest({ name: "SHA-999" }, new Uint8Array(1)),
  () => crypto.subtle.digest(42, new Uint8Array(1)),
  () => crypto.subtle.digest("SHA-256", "abc"),
  () => crypto.subtle.importKey("raw", new Uint8Array(0), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
  () => crypto.subtle.importKey("raw", new Uint8Array(4), { name: "HMAC", hash: "SHA-256" }, false, ["encrypt"]),
  () => crypto.subtle.importKey("raw", new Uint8Array(4), { name: "HMAC", hash: "SHA-256" }, false, []),
  () => crypto.subtle.importKey("raw", new Uint8Array(4), { name: "HMAC" }, false, ["sign"]),
  () => crypto.subtle.importKey("spki", new Uint8Array(4), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
  () => crypto.subtle.importKey("jwk", { kty: "RSA", k: "AQIDBA" }, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
  () => crypto.subtle.importKey("jwk", { kty: "oct", k: "!!!" }, { name: "HMAC", hash: "SHA-256" }, false, ["sign"]),
  () => crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256", length: 63 }, true, ["sign"]),
  () => crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, true, []),
  () => crypto.subtle.generateKey({ name: "HMAC", hash: "SHA-256" }, true, ["encrypt"]),
  () => crypto.subtle.sign({ name: "HMAC" }, verifyOnly, new Uint8Array(1)),
  () => crypto.subtle.verify({ name: "HMAC" }, signOnly, new Uint8Array(32), new Uint8Array(1)),
  () => crypto.subtle.sign({ name: "AES-GCM" }, signOnly, new Uint8Array(1)),
  () => crypto.subtle.exportKey("raw", generated),
  () => crypto.subtle.exportKey("pkcs8", key),
  () => crypto.subtle.exportKey("raw", {}),
  () => Promise.resolve(new CryptoKey()),
]) {
  try {
    await attempt();
    errors.push("none");
  } catch (error) {
    errors.push(error.name);
  }
}

globalThis.__subtle_probe = {
  digest: map(digestA),
  digestRepeat: map(digestB),
  digestLENGTHS: digestLengths,
  digestDiffers: map(digestA).join(",") !== map(digestOther).join(","),
  digestArrayBuffer: digestA instanceof ArrayBuffer,
  keyShape,
  exported: map(exportedBytes),
  jwk: [jwk.kty, jwk.alg, jwk.ext, jwk.key_ops.join(","), jwk.k],
  signatureLength: signature.byteLength,
  signatureRepeat: map(signature).join(",") === map(signatureAgain).join(","),
  signatureDiffers: map(signature).join(",") !== map(signatureOther).join(","),
  verify: [signatureViaJwk, verifyOther, verifyShort, verifyTampered],
  generated: [generated.algorithm.length, generated.algorithm.hash.name, generated.usages.join(","), generated.extractable, generated instanceof CryptoKey],
  generatedShort: [generatedShort.algorithm.length, generatedShort.extractable],
  errors,
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__subtle_probe")?;
    let digest = probe["digest"].as_array().ok_or("digest bytes")?;
    assert_eq!(digest.len(), 32, "SHA-256 is 32 bytes");
    assert_eq!(
        probe["digestRepeat"], probe["digest"],
        "the algorithm name/object forms agree"
    );
    assert_eq!(probe["digestDiffers"], true);
    assert_eq!(probe["digestArrayBuffer"], true);
    assert_eq!(
        probe["digestLENGTHS"],
        serde_json::json!({"SHA-1": 20, "SHA-256": 32, "SHA-384": 48, "SHA-512": 64}),
        "each digest has its algorithm's length"
    );
    assert_eq!(
        probe["keyShape"],
        serde_json::json!(["secret", true, "HMAC", 48, "SHA-256", "sign,verify", true, "function"])
    );
    let secret: Vec<u8> = b"secret".to_vec();
    assert_eq!(probe["exported"], serde_json::json!(secret));
    let jwk = probe["jwk"].as_array().ok_or("jwk")?;
    let expected_head = serde_json::json!(["oct", "HS256", true, "sign,verify"]);
    let expected_head = expected_head.as_array().ok_or("jwk head")?;
    assert_eq!(&jwk[..4], &expected_head[..]);
    assert_eq!(
        jwk[4].as_str(),
        Some("c2VjcmV0"),
        "base64url of `secret` without padding"
    );
    assert_eq!(probe["signatureLength"], 32);
    assert_eq!(probe["signatureRepeat"], true);
    assert_eq!(probe["signatureDiffers"], true);
    assert_eq!(
        probe["verify"],
        serde_json::json!([true, false, false, false]),
        "verify accepts the MAC and rejects a wrong message, a short signature and a tampered byte"
    );
    assert_eq!(
        probe["generated"],
        serde_json::json!([1024, "SHA-384", "sign", false, true]),
        "generateKey defaults to the hash block size in bits"
    );
    assert_eq!(probe["generatedShort"], serde_json::json!([64, true]));
    assert_eq!(
        probe["errors"],
        serde_json::json!([
            "NotSupportedError",
            "NotSupportedError",
            "TypeError",
            "TypeError",
            "DataError",
            "SyntaxError",
            "SyntaxError",
            "TypeError",
            "NotSupportedError",
            "DataError",
            "DataError",
            "NotSupportedError",
            "SyntaxError",
            "SyntaxError",
            "InvalidAccessError",
            "InvalidAccessError",
            "NotSupportedError",
            "InvalidAccessError",
            "NotSupportedError",
            "TypeError",
            "TypeError",
        ])
    );
    Ok(())
}

#[test]
fn web_animation_frames_dispatch_in_order_and_schedule_the_next_frame() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const order = [];
let secondId = 0;
requestAnimationFrame((timestamp) => {
  order.push(["first", typeof timestamp, timestamp]);
  cancelAnimationFrame(secondId);
  requestAnimationFrame((nextTimestamp) => {
    order.push(["next", nextTimestamp]);
  });
});
secondId = requestAnimationFrame(() => {
  order.push(["cancelled"]);
});
const canceledId = requestAnimationFrame(() => {
  order.push(["canceled-before"]);
});
cancelAnimationFrame(canceledId);
let badCallback = "";
try {
  requestAnimationFrame(null);
} catch (error) {
  badCallback = error instanceof TypeError ? error.message : "other";
}

globalThis.__raf_probe = {
  before: order.slice(),
  types: [
    typeof requestAnimationFrame,
    typeof cancelAnimationFrame,
    Object.keys(globalThis).indexOf("requestAnimationFrame") !== -1,
    Object.keys(globalThis).indexOf("cancelAnimationFrame") !== -1,
  ],
  badCallback: badCallback,
};
globalThis.__korvid_animation_frame(10.5);
globalThis.__raf_after_first = order.slice();
globalThis.__korvid_animation_frame(21.5);
globalThis.__raf_after_second = order.slice();
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__raf_probe")?;
    assert_eq!(probe["before"], serde_json::json!([]));
    assert_eq!(
        probe["types"],
        serde_json::json!(["function", "function", false, false])
    );
    assert!(
        probe["badCallback"]
            .as_str()
            .unwrap_or_default()
            .contains("requestAnimationFrame expects a function"),
        "unexpected callback error: {}",
        probe["badCallback"]
    );
    let frames = calls(&mut context, "frames")?;
    let frame_count = frames.as_array().map(Vec::len).unwrap_or(0);
    assert_eq!(
        frame_count, 2,
        "each frame request should reach the bridge once: {frames}"
    );
    let first = global_json(&mut context, "globalThis.__raf_after_first")?;
    assert_eq!(first, serde_json::json!([["first", "number", 10.5]]));
    let second = global_json(&mut context, "globalThis.__raf_after_second")?;
    assert_eq!(second, serde_json::json!([["first", "number", 10.5], ["next", 21.5]]));
    Ok(())
}

#[test]
fn resize_observer_reports_initial_and_changed_sizes() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const box = { width: 10, height: 20 };
const target = {
  getBoundingClientRect() {
    return { x: 1, y: 2, width: box.width, height: box.height };
  },
};
const calls = [];
const observer = new ResizeObserver((entries, self) => {
  calls.push({
    self: self === observer,
    sizes: entries.map((entry) => [entry.contentRect.width, entry.contentRect.height, entry.contentRect.right, entry.contentRect.bottom]),
  });
});
observer.observe(target);
globalThis.__korvid_animation_frame(16);
globalThis.__korvid_animation_frame(32);
box.width = 30;
globalThis.__korvid_animation_frame(48);
observer.unobserve(target);
box.height = 40;
globalThis.__korvid_animation_frame(64);

let badCallback = "";
try {
  new ResizeObserver(null);
} catch (error) {
  badCallback = error instanceof TypeError ? error.message : "other";
}
let badTarget = "";
try {
  new ResizeObserver(() => {}).observe(null);
} catch (error) {
  badTarget = error instanceof TypeError ? error.message : "other";
}

const elementObserver = new ResizeObserver((entries) => {
  globalThis.__resize_from_bounds = entries.map((entry) => [entry.contentRect.width, entry.contentRect.height]);
});
elementObserver.observe({ windowId: 1, elementId: "box" });
globalThis.__korvid_animation_frame(80);
elementObserver.disconnect();

globalThis.__resize_probe = {
  type: typeof ResizeObserver,
  calls: calls,
  badCallback: badCallback,
  badTarget: badTarget,
  fromBounds: globalThis.__resize_from_bounds,
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__resize_probe")?;
    assert_eq!(probe["type"], "function");
    assert_eq!(
        probe["calls"],
        serde_json::json!([
            { "self": true, "sizes": [[10, 20, 11, 22]] },
            { "self": true, "sizes": [[30, 20, 31, 22]] },
        ])
    );
    assert!(
        probe["badCallback"]
            .as_str()
            .unwrap_or_default()
            .contains("ResizeObserver expects a callback function"),
        "unexpected callback error: {}",
        probe["badCallback"]
    );
    assert!(
        probe["badTarget"]
            .as_str()
            .unwrap_or_default()
            .contains("ResizeObserver.observe expects"),
        "unexpected target error: {}",
        probe["badTarget"]
    );
    assert_eq!(probe["fromBounds"], serde_json::json!([[56, 78]]));
    Ok(())
}

#[test]
fn web_storage_converts_values_and_reports_keys() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

localStorage.setItem("b", 2);
localStorage.setItem("a", 1);
localStorage.setItem("n", null);
sessionStorage.setItem("a", "session");
const before = {
  types: [typeof Storage, typeof localStorage, typeof sessionStorage],
  a: localStorage.getItem("a"),
  b: localStorage.getItem("b"),
  n: localStorage.getItem("n"),
  missing: localStorage.getItem("missing"),
  session: localStorage.getItem("a") === "1" ? null : "wrong",
  sessionValue: sessionStorage.getItem("a"),
  length: localStorage.length,
  keys: [localStorage.key(0), localStorage.key(1), localStorage.key(2), localStorage.key(3), localStorage.key(-1)],
};
localStorage.removeItem("b");
sessionStorage.removeItem("a");
const afterRemove = {
  b: localStorage.getItem("b"),
  length: localStorage.length,
  session: sessionStorage.getItem("a"),
};
localStorage.clear();
sessionStorage.clear();
let notConstructable = "";
try {
  new Storage();
} catch (error) {
  notConstructable = error instanceof TypeError ? error.message : "other";
}
let symbolRejected = "";
try {
  localStorage.setItem(Symbol("key"), "value");
} catch (error) {
  symbolRejected = error instanceof TypeError ? error.message : "other";
}
globalThis.__storage_probe = {
  before: before,
  afterRemove: afterRemove,
  cleared: localStorage.length,
  notConstructable: notConstructable,
  symbolRejected: symbolRejected,
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__storage_probe")?;
    assert_eq!(
        probe["before"]["types"],
        serde_json::json!(["function", "object", "object"])
    );
    assert_eq!(probe["before"]["a"], "1");
    assert_eq!(probe["before"]["b"], "2");
    assert_eq!(probe["before"]["n"], "null");
    assert_eq!(probe["before"]["missing"], serde_json::Value::Null);
    assert_eq!(probe["before"]["session"], serde_json::Value::Null);
    assert_eq!(probe["before"]["sessionValue"], "session");
    assert_eq!(probe["before"]["length"], 3);
    assert_eq!(probe["before"]["keys"], serde_json::json!(["a", "b", "n", null, null]));
    assert_eq!(probe["afterRemove"]["b"], serde_json::Value::Null);
    assert_eq!(probe["afterRemove"]["length"], 2);
    assert_eq!(probe["afterRemove"]["session"], serde_json::Value::Null);
    assert_eq!(probe["cleared"], 0);
    assert!(
        probe["notConstructable"]
            .as_str()
            .unwrap_or_default()
            .contains("not constructable")
    );
    assert!(
        probe["symbolRejected"]
            .as_str()
            .unwrap_or_default()
            .contains("expects a string")
    );
    Ok(())
}

#[test]
fn fetch_sends_requests_and_settles_responses() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const headers = new Headers({ "X-Test": " one " });
headers.append("X-Test", "two");
const request = new Request("https://api.example.com/data?x=1", {
  method: "post",
  headers: headers,
  body: "hello",
});
const clone = request.clone();
globalThis.__fetch_probe_request = {
  url: request.url,
  method: request.method,
  header: request.headers.get("x-test"),
  contentType: request.headers.get("content-type"),
  bodyLength: request.body === null ? -1 : request.body.length,
  bodyText: new TextDecoder().decode(request.body),
  clone: [clone.url, clone.method, clone.headers.get("x-test")],
};
globalThis.__fetch_probe_result = null;
fetch(request).then(async (response) => {
  const copy = response.clone();
  const text = await response.text();
  let secondRead = "";
  try {
    await response.text();
  } catch (error) {
    secondRead = error instanceof TypeError ? error.message : "other";
  }
  const copyText = await copy.text();
  globalThis.__fetch_probe_result = {
    status: response.status,
    ok: response.ok,
    url: response.url,
    redirected: response.redirected,
    answer: response.headers.get("x-answer"),
    cookies: response.headers.getSetCookie(),
    text: text,
    copyText: copyText,
    used: response.bodyUsed,
    secondRead: secondRead,
  };
});

const controller = new AbortController();
const aborted = fetch("https://api.example.com/abort", { signal: controller.signal });
globalThis.__fetch_abort_result = null;
aborted.then(
  () => {
    globalThis.__fetch_abort_result = "resolved";
  },
  (error) => {
    globalThis.__fetch_abort_result = error.name + ":" + error.message;
  },
);
globalThis.__abort_fetch = () => controller.abort();
"#;
    evaluate(&mut context, "probe.js", probe)?;

    let requests = global_json(&mut context, "globalThis.__fetch_requests")?;
    assert_eq!(requests.as_array().map(Vec::len), Some(2));
    let first = serde_json::from_str::<Value>(requests[0][1].as_str().ok_or("fetch request payload is not a string")?)?;
    assert_eq!(first["method"], "POST");
    assert_eq!(first["url"], "https://api.example.com/data?x=1");
    assert_eq!(first["redirect"], "follow");
    assert_eq!(first["body"], "aGVsbG8=");
    assert_eq!(
        first["headers"],
        serde_json::json!([
            ["x-test", "one"],
            ["x-test", "two"],
            ["content-type", "text/plain;charset=UTF-8"],
        ])
    );
    let probe_request = global_json(&mut context, "globalThis.__fetch_probe_request")?;
    assert_eq!(probe_request["url"], "https://api.example.com/data?x=1");
    assert_eq!(probe_request["method"], "POST");
    assert_eq!(probe_request["contentType"], "text/plain;charset=UTF-8");
    assert_eq!(probe_request["bodyLength"], 5);
    assert_eq!(probe_request["bodyText"], "hello");
    assert_eq!(
        probe_request["clone"],
        serde_json::json!(["https://api.example.com/data?x=1", "POST", "one, two"])
    );

    let result_json = serde_json::json!({
        "status": 201,
        "statusText": "Created",
        "url": "https://api.example.com/final",
        "redirected": true,
        "headers": [["x-answer", "42"], ["set-cookie", "a=1"], ["set-cookie", "b=2"]],
        "body": "aGVsbG8=",
    })
    .to_string();
    call_global(
        &mut context,
        "__korvid_fetch_settle",
        &[
            JsValue::number(requests[0][0].as_u64().unwrap_or(0) as f64),
            JsValue::string(result_json),
        ],
    )?;
    context.run_jobs()?;
    let result = global_json(&mut context, "globalThis.__fetch_probe_result")?;
    assert_eq!(result["status"], 201);
    assert_eq!(result["ok"], true);
    assert_eq!(result["url"], "https://api.example.com/final");
    assert_eq!(result["redirected"], true);
    assert_eq!(result["answer"], "42");
    assert_eq!(result["cookies"], serde_json::json!(["a=1", "b=2"]));
    assert_eq!(result["text"], "hello");
    assert_eq!(result["copyText"], "hello");
    assert_eq!(result["used"], true);
    assert!(
        result["secondRead"]
            .as_str()
            .unwrap_or_default()
            .contains("body already used")
    );

    call_global(&mut context, "__abort_fetch", &[])?;
    context.run_jobs()?;
    let aborted = global_json(&mut context, "globalThis.__fetch_aborted")?;
    assert_eq!(aborted, serde_json::json!([requests[1][0].as_u64().unwrap_or(0)]));
    let abort_result = context
        .eval("globalThis.__fetch_abort_result")?
        .as_string()
        .unwrap_or_default();
    assert!(abort_result.starts_with("AbortError:"), "{abort_result}");
    Ok(())
}

#[test]
fn response_constructors_expose_buffered_bodies() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const response = new Response(JSON.stringify({ ok: 1 }), {
  status: 201,
  statusText: "Created",
  headers: { "X-Test": "yes" },
});
const binary = new Response(new Uint8Array([1, 2, 3, 4]));
globalThis.__response_probe = {
  status: response.status,
  statusText: response.statusText,
  ok: response.ok,
  header: response.headers.get("x-test"),
  type: response.type,
  body: response.body,
  url: response.url,
  redirected: response.redirected,
};
globalThis.__response_json = null;
response.json().then((value) => {
  globalThis.__response_json = value;
});
globalThis.__response_ab = null;
binary.arrayBuffer().then((buffer) => {
  globalThis.__response_ab = Array.from(new Uint8Array(buffer));
});
let badStatus = "";
try {
  new Response("x", { status: 99 });
} catch (error) {
  badStatus = error.name;
}
globalThis.__response_bad_status = badStatus;
"#;
    evaluate(&mut context, "probe.js", probe)?;
    context.run_jobs()?;
    let probe = global_json(&mut context, "globalThis.__response_probe")?;
    assert_eq!(probe["status"], 201);
    assert_eq!(probe["statusText"], "Created");
    assert_eq!(probe["ok"], true);
    assert_eq!(probe["header"], "yes");
    assert_eq!(probe["type"], "basic");
    assert_eq!(probe["body"], serde_json::Value::Null);
    assert_eq!(probe["url"], "");
    assert_eq!(probe["redirected"], false);
    assert_eq!(
        global_json(&mut context, "globalThis.__response_json")?,
        serde_json::json!({ "ok": 1 })
    );
    assert_eq!(
        global_json(&mut context, "globalThis.__response_ab")?,
        serde_json::json!([1, 2, 3, 4])
    );
    assert_eq!(
        global_json(&mut context, "globalThis.__response_bad_status")?,
        "RangeError"
    );
    Ok(())
}

#[test]
fn navigator_clipboard_bridges_the_host_clipboard() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r#"
import "korvid";

const write = navigator.clipboard.writeText("from navigator");
globalThis.__clipboard_probe = {
  types: [
    typeof navigator,
    typeof navigator.clipboard,
    typeof navigator.clipboard.readText,
    typeof navigator.clipboard.writeText,
    Object.keys(globalThis).indexOf("navigator") !== -1,
  ],
  promises: [write instanceof Promise, navigator.clipboard.readText() instanceof Promise],
};
globalThis.__clipboard_roundtrip = null;
write.then(() => navigator.clipboard.readText()).then((text) => {
  globalThis.__clipboard_roundtrip = text;
});
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__clipboard_probe")?;
    assert_eq!(
        probe["types"],
        serde_json::json!(["object", "object", "function", "function", false])
    );
    assert_eq!(probe["promises"], serde_json::json!([true, true]));
    context.run_jobs()?;
    assert_eq!(
        calls(&mut context, "clipboardWrites")?,
        serde_json::json!(["from navigator"])
    );
    assert_eq!(
        context.eval("globalThis.__clipboard_roundtrip")?.as_string().as_deref(),
        Some("from navigator")
    );
    context.eval(
        "globalThis.__clipboard = null; globalThis.__clipboard_empty = null; navigator.clipboard.readText().then((text) => { globalThis.__clipboard_empty = text; });",
    )?;
    context.run_jobs()?;
    assert_eq!(
        context.eval("globalThis.__clipboard_empty")?.as_string().as_deref(),
        Some("")
    );
    Ok(())
}

#[test]
fn navigator_fields_are_static_data_with_the_injected_build_constants() -> Result<(), Box<dyn Error>> {
    // The prelude source injects the host version and platform so module
    // evaluation is host-free (ADR 017); the same values are seen at build
    // time and at runtime.
    let source = prelude();
    assert!(
        !source.contains("__KORVID_PRELUDE"),
        "prelude still has an uninjected token"
    );
    let mut context = context()?;
    let probe = r#"
import "korvid";

const descriptors = ["userAgent", "platform", "language", "languages", "maxTouchPoints"];
globalThis.__navigator_probe = {
  userAgent: navigator.userAgent,
  platform: navigator.platform,
  language: navigator.language,
  languages: Array.from(navigator.languages),
  maxTouchPoints: navigator.maxTouchPoints,
  getters: descriptors.filter((name) => typeof Object.getOwnPropertyDescriptor(navigator, name).get === "function"),
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__navigator_probe")?;
    assert_eq!(
        probe["userAgent"],
        serde_json::json!(format!("Korvid/{}", korvid::prelude_source::HOST_VERSION))
    );
    assert_eq!(
        probe["platform"],
        serde_json::json!(korvid::prelude_source::NAVIGATOR_PLATFORM)
    );
    assert_eq!(probe["language"], serde_json::json!("en-US"));
    assert_eq!(probe["languages"], serde_json::json!(["en-US"]));
    assert_eq!(probe["maxTouchPoints"], serde_json::json!(0));
    assert_eq!(probe["getters"], serde_json::json!([]));
    assert!(
        source.contains(&format!(
            "userAgent: \"Korvid/{}\"",
            korvid::prelude_source::HOST_VERSION
        )),
        "the prelude must carry the injected userAgent constant"
    );
    assert!(
        source.contains(&format!("platform: \"{}\"", korvid::prelude_source::NAVIGATOR_PLATFORM)),
        "the prelude must carry the injected platform constant"
    );
    assert!(!source.contains("function navigatorPlatform()"));
    Ok(())
}

#[test]
fn process_fields_are_static_data_with_the_injected_build_constants() -> Result<(), Box<dyn Error>> {
    // `process.platform`/`arch`/`version`/`versions` are read at top level by
    // packages (xterm's Node detection), so they must not reach the bridge
    // during build-time module evaluation (ADR 017).
    let source = prelude();
    assert!(
        !source.contains("__KORVID_PRELUDE"),
        "prelude still has an uninjected token"
    );
    let mut context = context()?;
    let probe = r#"
import "korvid";

const names = ["platform", "arch", "version"];
globalThis.__process_probe = {
  platform: process.platform,
  arch: process.arch,
  version: process.version,
  korvid: process.versions.korvid,
  versionsSame: process.versions === process.versions,
  getters: names.filter((name) => typeof Object.getOwnPropertyDescriptor(process, name).get === "function"),
};
"#;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__process_probe")?;
    assert_eq!(
        probe["platform"],
        serde_json::json!(korvid::prelude_source::PROCESS_PLATFORM)
    );
    assert_eq!(probe["arch"], serde_json::json!(korvid::prelude_source::PROCESS_ARCH));
    assert_eq!(
        probe["version"],
        serde_json::json!(format!("v{}", korvid::prelude_source::HOST_VERSION))
    );
    assert_eq!(probe["korvid"], serde_json::json!(korvid::prelude_source::HOST_VERSION));
    assert_eq!(probe["versionsSame"], serde_json::json!(true));
    assert_eq!(probe["getters"], serde_json::json!([]));
    assert!(
        source.contains(&format!("value: \"{}\"", korvid::prelude_source::PROCESS_PLATFORM)),
        "the prelude must carry the injected process.platform constant"
    );
    assert!(
        source.contains(&format!("value: \"{}\"", korvid::prelude_source::PROCESS_ARCH)),
        "the prelude must carry the injected process.arch constant"
    );
    let _ = source;
    Ok(())
}

#[test]
fn web_core_objects_support_urls_events_and_structured_clone() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r##"
import "korvid";

const parsed = new URL("https://user:pass@Example.COM:8443/a/../b?x=1#frag");
const base = new URL("https://example.com/a/b/d?old=1#old");
const invalidURL = (() => {
  try {
    new URL("not a url");
    return "none";
  } catch (error) {
    return error.name;
  }
})();

const liveURL = new URL("https://x.test/?a=1&b=2");
const liveParams = liveURL.searchParams;
liveParams.set("a", "3");
liveParams.append("c", "4 5");
liveParams.delete("b");
const afterMutation = liveURL.href;
liveURL.search = "?z=9&z=8";
const afterSearch = [liveParams.get("z"), liveParams.getAll("z").join(","), liveURL.href].join("|");

const params = new URLSearchParams("?a=1&a=2&b=hello+world&c=%E2%82%AC");
const paramProbe = [
  params.size,
  params.get("a"),
  params.getAll("a").join(","),
  params.get("b"),
  params.get("c"),
  params.has("a", "2"),
  params.has("a", "3"),
];
params.delete("a", "1");
params.append("d", "x");
const sorted = new URLSearchParams([["b", "2"], ["a", "1"], ["c", "3"]]);
sorted.sort();
const fromObject = new URLSearchParams({ x: "1", y: "2 3" }).toString();
const iterator = sorted.entries();
const firstEntry = iterator.next();
const secondEntry = iterator.next();
const forEachValues = [];
new URLSearchParams("k=1&k=2").forEach((value, name) => forEachValues.push(name + "=" + value));

const original = { a: 1, b: [true, null, "x"], c: undefined, d: new Date(1234), e: /ab+/gi };
original.self = original;
const copy = structuredClone(original);
const map = new Map([["k", { v: 1 }]]);
const set = new Set([1, "two"]);
const mapCopy = structuredClone(map);
const setCopy = structuredClone(set);
const bytes = new Uint8Array([1, 2, 3]);
const bytesCopy = structuredClone(bytes);
const transferBuffer = new ArrayBuffer(4);
new Uint8Array(transferBuffer).set([5, 6, 7, 8]);
const transferredCopy = structuredClone(transferBuffer, { transfer: [transferBuffer] });
const duplicateBuffer = new ArrayBuffer(1);
const transferErrors = [];
for (const options of [
  { transfer: [transferBuffer] },
  { transfer: [1] },
  { transfer: [duplicateBuffer, duplicateBuffer] },
]) {
  try {
    structuredClone(new ArrayBuffer(1), options);
    transferErrors.push("none");
  } catch (error) {
    transferErrors.push(error.name);
  }
}
const cloneErrors = [];
for (const value of [() => {}, Symbol("x")]) {
  try {
    structuredClone(value);
    cloneErrors.push("none");
  } catch (error) {
    cloneErrors.push(error.name);
  }
}
const sharedBuffer = new SharedArrayBuffer(4);
const sharedCopy = structuredClone(sharedBuffer);
const sharedView = new Uint8Array(sharedBuffer);
const sharedViewCopy = structuredClone(sharedView);
sharedViewCopy[1] = 7;

const target = new EventTarget();
const order = [];
function first(event) {
  order.push("first:" + event.type + ":" + (event.target === target) + ":" + (event.currentTarget === target));
  event.preventDefault();
}
const handlerObject = {
  handleEvent(event) {
    order.push("handle:" + event.detail);
  },
};
target.addEventListener("ping", first, { once: true });
target.addEventListener("ping", first);
target.addEventListener("ping", handlerObject);
const custom = new CustomEvent("ping", { detail: 42, cancelable: true, bubbles: true });
const firstDispatch = target.dispatchEvent(custom);
const secondDispatch = target.dispatchEvent(new CustomEvent("ping", { detail: 7 }));
target.removeEventListener("ping", handlerObject);
target.dispatchEvent(new CustomEvent("ping", { detail: 9 }));
const stopTarget = new EventTarget();
const stopOrder = [];
stopTarget.addEventListener("stop", () => {
  stopOrder.push("one");
});
stopTarget.addEventListener("stop", (event) => {
  stopOrder.push("two");
  event.stopImmediatePropagation();
  stopOrder.push("three");
});
stopTarget.addEventListener("stop", () => stopOrder.push("four"));
stopTarget.dispatchEvent(new Event("stop"));
let nonEventError = "";
try {
  target.dispatchEvent({});
} catch (error) {
  nonEventError = error.name;
}

const controller = new AbortController();
const signal = controller.signal;
const abortLog = [];
signal.addEventListener("abort", (event) => {
  abortLog.push("listener:" + (event.target === signal));
});
signal.onabort = (event) => {
  abortLog.push("onabort:" + event.type);
};
const beforeAbort = [signal.aborted, signal.reason === undefined];
controller.abort("cancel");
controller.abort("second");
const afterAbort = [signal.aborted, signal.reason, abortLog.join("|")];
let thrown = "";
try {
  signal.throwIfAborted();
} catch (error) {
  thrown = String(error);
}
const staticSignal = AbortSignal.abort("static");
let illegal = "";
try {
  new AbortSignal();
} catch (error) {
  illegal = error.name;
}
const reasonless = new AbortController();
reasonless.abort();
const removeController = new AbortController();
const removeTarget = new EventTarget();
let stoppedCalls = 0;
removeTarget.addEventListener("x", () => stoppedCalls++, { signal: removeController.signal });
removeTarget.dispatchEvent(new Event("x"));
removeController.abort();
removeTarget.dispatchEvent(new Event("x"));

globalThis.__core_probe = {
  parsed: [
    parsed.href,
    parsed.protocol,
    parsed.username,
    parsed.password,
    parsed.hostname,
    parsed.port,
    parsed.host,
    parsed.pathname,
    parsed.search,
    parsed.hash,
    parsed.origin,
    parsed.toString(),
  ],
  defaultPort: new URL("http://example.com:80/x").href,
  explicitPort: new URL("http://example.com:81/x").port,
  relative: [
    new URL("../c?q=1", base).href,
    new URL("/root", base).href,
    new URL("?y=2", base).href,
    new URL("#z", base).href,
    new URL("", base).href,
    new URL("//other.test/p", base).href,
  ],
  invalidURL: invalidURL,
  canParse: [URL.canParse("https://x.test/p"), URL.canParse("nope")],
  urlParse: URL.parse("nope") === null && URL.parse("https://x.test/p").hostname === "x.test",
  live: [afterMutation, afterSearch],
  params: paramProbe,
  paramsAfter: params.toString(),
  sorted: sorted.toString(),
  fromObject: fromObject,
  iterator: [firstEntry.value, secondEntry.value, iterator.next().done],
  forEach: forEachValues.join(","),
  clone: [
    copy !== original,
    copy.self === copy,
    copy.b[0] === true && copy.b[1] === null && copy.b[2] === "x",
    "c" in copy && copy.c === undefined,
    copy.d instanceof Date && copy.d.getTime() === 1234,
    copy.e instanceof RegExp && copy.e.source === "ab+" && copy.e.flags === "gi",
    mapCopy.get("k").v === 1 && mapCopy.get("k") !== map.get("k"),
    setCopy.has(1) && setCopy.has("two") && setCopy.size === 2,
    bytesCopy !== bytes && bytesCopy[0] === 1 && bytesCopy[2] === 3,
    structuredClone(10n) === 10n,
  ],
  cloneErrors: cloneErrors,
  shared: [
    sharedCopy instanceof SharedArrayBuffer,
    sharedCopy === sharedBuffer,
    sharedViewCopy !== sharedView && sharedViewCopy.buffer === sharedView.buffer,
    new Uint8Array(sharedCopy)[1] === 7 && sharedView[1] === 7,
  ],
  cloneTransfer: [
    transferBuffer.byteLength,
    transferBuffer.detached,
    transferredCopy.byteLength,
    new Uint8Array(transferredCopy).join(","),
    transferErrors.join(","),
  ],
  event: [
    order.join("|"),
    firstDispatch,
    secondDispatch,
    custom.type,
    custom.bubbles,
    custom.cancelable,
    custom.defaultPrevented,
    custom.target === target,
    custom.currentTarget === null,
    custom.eventPhase,
    new Event("x").type,
  ],
  stopOrder: stopOrder.join(","),
  nonEventError: nonEventError,
  abort: [
    beforeAbort[0],
    beforeAbort[1],
    afterAbort[0],
    afterAbort[1],
    afterAbort[2],
    thrown,
    staticSignal.aborted,
    staticSignal.reason,
    illegal,
    reasonless.signal.reason.name,
    stoppedCalls,
  ],
};
"##;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__core_probe")?;
    assert_eq!(
        probe["parsed"],
        serde_json::json!([
            "https://user:pass@example.com:8443/b?x=1#frag",
            "https:",
            "user",
            "pass",
            "example.com",
            "8443",
            "example.com:8443",
            "/b",
            "?x=1",
            "#frag",
            "https://example.com:8443",
            "https://user:pass@example.com:8443/b?x=1#frag"
        ])
    );
    assert_eq!(probe["defaultPort"], "http://example.com/x");
    assert_eq!(probe["explicitPort"], "81");
    assert_eq!(
        probe["relative"],
        serde_json::json!([
            "https://example.com/a/c?q=1",
            "https://example.com/root",
            "https://example.com/a/b/d?y=2",
            "https://example.com/a/b/d?old=1#z",
            "https://example.com/a/b/d?old=1",
            "https://other.test/p"
        ])
    );
    assert_eq!(probe["invalidURL"], "TypeError");
    assert_eq!(probe["canParse"], serde_json::json!([true, false]));
    assert_eq!(probe["urlParse"], true);
    assert_eq!(
        probe["live"],
        serde_json::json!(["https://x.test/?a=3&c=4+5", "9|9,8|https://x.test/?z=9&z=8"])
    );
    assert_eq!(
        probe["params"],
        serde_json::json!([4, "1", "1,2", "hello world", "€", true, false])
    );
    assert_eq!(probe["paramsAfter"], "a=2&b=hello+world&c=%E2%82%AC&d=x");
    assert_eq!(probe["sorted"], "a=1&b=2&c=3");
    assert_eq!(probe["fromObject"], "x=1&y=2+3");
    assert_eq!(probe["iterator"], serde_json::json!([["a", "1"], ["b", "2"], false]));
    assert_eq!(probe["forEach"], "k=1,k=2");
    assert_eq!(
        probe["clone"],
        serde_json::json!([true, true, true, true, true, true, true, true, true, true])
    );
    assert_eq!(
        probe["cloneErrors"],
        serde_json::json!(["DataCloneError", "DataCloneError"])
    );
    assert_eq!(probe["shared"], serde_json::json!([true, true, true, true]));
    assert_eq!(
        probe["cloneTransfer"],
        serde_json::json!([0, true, 4, "5,6,7,8", "DataCloneError,DataCloneError,DataCloneError"])
    );
    assert_eq!(
        probe["event"],
        serde_json::json!([
            "first:ping:true:true|handle:42|handle:7",
            false,
            true,
            "ping",
            true,
            true,
            true,
            true,
            true,
            0,
            "x"
        ])
    );
    assert_eq!(probe["stopOrder"], "one,two,three");
    assert_eq!(probe["nonEventError"], "TypeError");
    assert_eq!(
        probe["abort"],
        serde_json::json!([
            false,
            true,
            true,
            "cancel",
            "listener:true|onabort:abort",
            "cancel",
            true,
            "static",
            "TypeError",
            "AbortError",
            1
        ])
    );
    Ok(())
}

#[test]
fn node_builtins_provide_path_events_util_buffer_assert_and_process() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r##"
import "korvid";
import path, { posix, win32 } from "node:path";
import DefaultEventEmitter, { EventEmitter, once } from "node:events";
import util, { inspect, format, isDeepStrictEqual } from "node:util";
import { Buffer } from "node:buffer";
import assert, { AssertionError } from "node:assert";
import processDefault, { cwd as processCwd } from "node:process";
import nodeUrl from "node:url";

const pathProbe = [
  posix.join("a", "b", "..", "c"),
  posix.normalize("/foo/bar//baz/asdf/quux/.."),
  posix.resolve("/foo/bar", "../baz"),
  posix.relative("/data/orandea/test/aaa", "/data/orandea/impl/bbb"),
  posix.dirname("/foo/bar/"),
  posix.basename("/foo/bar/baz.txt", ".txt"),
  posix.extname("/foo/bar/index.js"),
  JSON.stringify(posix.parse("/home/user/file.txt")),
  posix.format({ dir: "/home/user", base: "file.txt" }),
  posix.isAbsolute("/x"),
  posix.isAbsolute("x"),
  win32.join("C:\\foo", "bar", "..\\baz"),
  win32.normalize("C:/foo//bar/../baz"),
  win32.resolve("C:\\foo\\bar", "..\\baz"),
  win32.dirname("C:\\foo\\bar\\baz.txt"),
  win32.basename("C:\\foo\\bar\\baz.txt", ".txt"),
  win32.extname("C:\\foo\\bar\\baz.txt"),
  win32.isAbsolute("C:\\foo"),
  win32.isAbsolute("foo"),
  path.sep,
];

globalThis.__process_argv = ["app.js", "--x"];
processDefault.env.TEST = "1";
const processProbe = [
  processDefault === process,
  processDefault.argv.join(","),
  processDefault.platform,
  processDefault.arch,
  processDefault.cwd(),
  processCwd(),
  processDefault.version,
  processDefault.versions.korvid,
  processDefault.pid,
  processDefault.env.TEST,
  typeof processDefault.nextTick,
];

const utf8 = Buffer.from("héllo");
const before = utf8.toString("utf8");
const hex = utf8.toString("hex");
const sliced = utf8.slice(0, 2);
sliced[0] = 0x48;
const mutated = utf8[0] === 0x48;
const nums = Buffer.alloc(8);
nums.writeUInt32LE(0x12345678, 0);
nums.writeUInt16BE(0xabcd, 4);
const bufferProbe = [
  before,
  hex,
  Buffer.from("6869", "hex").toString("utf8"),
  Buffer.from("aGk=", "base64").toString("utf8"),
  Buffer.from("hi").toString("base64"),
  Buffer.alloc(4, 1).toString("hex"),
  Buffer.concat([Buffer.from("a"), Buffer.from("b")]).toString("utf8"),
  Buffer.isBuffer(utf8) && Buffer.isEncoding("utf8") && !Buffer.isEncoding("bogus"),
  Buffer.byteLength("hé", "utf8"),
  [nums.readUInt32LE(0), nums.readUInt16BE(4)].join(","),
  mutated,
  Buffer.compare(Buffer.from("a"), Buffer.from("b")),
  Buffer.from("foo").includes("oo"),
];

const emitter = new EventEmitter();
const log = [];
emitter.on("x", (a, b) => log.push("on:" + a + b));
emitter.once("x", (a) => log.push("once:" + a));
const firstEmit = emitter.emit("x", 1, 2);
const secondEmit = emitter.emit("x", 3, 4);
emitter.removeAllListeners("x");
const thirdEmit = emitter.emit("x", 5, 6);
let errorThrown = "";
try {
  emitter.emit("error", new Error("boom"));
} catch (error) {
  errorThrown = error.message;
}
const pending = once(emitter, "done");
const eventsProbe = [
  log.join("|"),
  firstEmit,
  secondEmit,
  thirdEmit,
  errorThrown,
  typeof pending.then,
  DefaultEventEmitter === EventEmitter,
];
emitter.emit("done", 1, 2);

let assertOk = true;
try {
  assert.ok(true);
  assert.strictEqual(1, 1);
  assert.deepStrictEqual({ a: [1] }, { a: [1] });
  assert.throws(() => {
    throw new TypeError("boom");
  }, TypeError);
  assert.doesNotThrow(() => {});
} catch (error) {
  assertOk = false;
}
const assertionFailure = (() => {
  try {
    assert.strictEqual(1, 2);
    return "none";
  } catch (error) {
    return [error instanceof AssertionError, error.name, error.code, error.operator].join("|");
  }
})();

const utilProbe = [
  format("%s:%d:%j", "x", 3, { a: 1 }),
  format("a", "b", 2),
  inspect({ a: 1, b: [1, 2] }),
  util.types.isDate(new Date()) && util.types.isRegExp(/x/) && !util.types.isDate(1),
  util.types.isTypedArray(new Uint8Array(1)),
  isDeepStrictEqual({ a: [1, { b: 2 }] }, { a: [1, { b: 2 }] }),
  isDeepStrictEqual({ a: 1 }, { a: 2 }),
  typeof util.promisify(function (callback) {
    callback(null, 1);
  }),
];

const urlProbe = [
  nodeUrl.URL === URL,
  nodeUrl.parse("https://example.com/a?b=1").hostname,
  nodeUrl.parse("https://example.com/a?b=1&b=2", true).query.b.join(","),
  nodeUrl.format({ protocol: "https:", slashes: true, host: "example.com", pathname: "/a", search: "?b=1" }),
  nodeUrl.resolve("https://example.com/a/b", "../c"),
  nodeUrl.fileURLToPath(new URL("file:///tmp/a%20b")),
  nodeUrl.pathToFileURL("/tmp/a b").href,
];

globalThis.__node_probe = {
  path: pathProbe,
  process: processProbe,
  buffer: bufferProbe,
  events: eventsProbe,
  assert: [assertOk, assertionFailure],
  util: utilProbe,
  url: urlProbe,
};
"##;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__node_probe")?;
    let sep = if korvid::prelude_source::PROCESS_PLATFORM == "win32" {
        "\\"
    } else {
        "/"
    };
    assert_eq!(
        probe["path"],
        serde_json::json!([
            "a/c",
            "/foo/bar/baz/asdf",
            "/foo/baz",
            "../../impl/bbb",
            "/foo",
            "baz",
            ".js",
            "{\"root\":\"/\",\"dir\":\"/home/user\",\"base\":\"file.txt\",\"ext\":\".txt\",\"name\":\"file\"}",
            "/home/user/file.txt",
            true,
            false,
            "C:\\foo\\baz",
            "C:\\foo\\baz",
            "C:\\foo\\baz",
            "C:\\foo\\bar",
            "baz",
            ".txt",
            true,
            false,
            sep
        ])
    );
    assert_eq!(
        probe["process"],
        serde_json::json!([
            true,
            "app.js,--x",
            korvid::prelude_source::PROCESS_PLATFORM,
            korvid::prelude_source::PROCESS_ARCH,
            "/work",
            "/work",
            format!("v{}", korvid::prelude_source::HOST_VERSION),
            korvid::prelude_source::HOST_VERSION,
            1234,
            "1",
            "function"
        ])
    );
    assert_eq!(
        probe["buffer"],
        serde_json::json!([
            "héllo",
            "68c3a96c6c6f",
            "hi",
            "hi",
            "aGk=",
            "01010101",
            "ab",
            true,
            3,
            "305419896,43981",
            true,
            -1,
            true
        ])
    );
    assert_eq!(
        probe["events"],
        serde_json::json!(["on:12|once:1|on:34", true, true, false, "boom", "function", true])
    );
    assert_eq!(
        probe["assert"],
        serde_json::json!([true, "true|AssertionError|ERR_ASSERTION|strictEqual"])
    );
    assert_eq!(
        probe["util"],
        serde_json::json!([
            "x:3:{\"a\":1}",
            "a \"b\" 2",
            "{ a: 1, b: [ 1, 2 ] }",
            true,
            true,
            true,
            false,
            "function"
        ])
    );
    let file_path = if korvid::prelude_source::PROCESS_PLATFORM == "win32" {
        "\\tmp\\a b"
    } else {
        "/tmp/a b"
    };
    assert_eq!(
        probe["url"],
        serde_json::json!([
            true,
            "example.com",
            "1,2",
            "https://example.com/a?b=1",
            "https://example.com/c",
            file_path,
            "file:///tmp/a%20b"
        ])
    );
    Ok(())
}

#[test]
fn node_stream_supports_readable_writable_duplex_transform_and_pipeline() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r##"
import "korvid";
import stream, { Readable, Writable, Duplex, Transform, PassThrough, pipeline, finished } from "node:stream";

const results = [];

const source = new Readable({ read() {} });
const sourceChunks = [];
source.on("data", (chunk) => sourceChunks.push(String(chunk)));
source.on("end", () => results.push("readable:" + sourceChunks.join(",")));
source.push("a");
source.push("b");
source.push(null);

const written = [];
const writable = new Writable({
  write(chunk, encoding, callback) {
    written.push(String(chunk));
    callback();
  },
});
writable.write("x");
writable.end("y", () => results.push("writable:" + written.join(",")));

const duplexChunks = [];
const duplex = new Duplex({
  read() {},
  write(chunk, encoding, callback) {
    this.push(String(chunk).toUpperCase());
    callback();
  },
});
duplex.on("data", (chunk) => duplexChunks.push(String(chunk)));
duplex.on("end", () => results.push("duplex:" + duplexChunks.join(",")));
duplex.write("a");
duplex.end("b");

const transformed = [];
const transform = new Transform({
  transform(chunk, encoding, callback) {
    callback(null, String(chunk).toUpperCase());
  },
});
transform.on("data", (chunk) => transformed.push(String(chunk)));
transform.on("end", () => results.push("transform:" + transformed.join("")));
transform.write("c");
transform.end("d");

const pipelineChunks = [];
const pipelineSource = new Readable({ read() {} });
const pass = new PassThrough();
const pipelineSink = new Writable({
  write(chunk, encoding, callback) {
    pipelineChunks.push(String(chunk));
    callback();
  },
});
pipeline(pipelineSource, pass, pipelineSink, (error) => {
  results.push("pipeline:" + (error ? "err" : "ok") + ":" + pipelineChunks.join(","));
});
pipelineSource.push("p");
pipelineSource.push(null);

let finishedCalled = false;
const finishedSource = new Readable({ read() {} });
finished(finishedSource, (error) => {
  finishedCalled = true;
  results.push("finished:" + (error ? "err" : "ok"));
});
finishedSource.on("data", () => {});
finishedSource.push(null);

results.push("default:" + (stream.Readable === Readable) + ":" + finishedCalled);
globalThis.__stream_probe = results;
"##;
    evaluate(&mut context, "probe.js", probe)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__stream_probe")?,
        serde_json::json!([
            "readable:a,b",
            "writable:x,y",
            "duplex:A,B",
            "transform:CD",
            "pipeline:ok:p",
            "finished:ok",
            "default:true:true"
        ])
    );
    Ok(())
}

#[test]
fn node_stream_readable_mode_and_socket_writable_flags_match_node() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r##"
import "korvid";
import { Readable } from "node:stream";
import DefaultEventEmitter, { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { Socket } from "node:net";

const results = [];
const stream = new Readable({ read() {} });
const reads = [];
stream.on("readable", () => {
  let chunk;
  while ((chunk = stream.read()) !== null) {
    reads.push(String(chunk));
  }
});
stream.push("a");
stream.push("b");
stream.push(null);

Promise.resolve().then(() => {
  results.push("readable:" + reads.join(","));

  const fake = new Socket({ writable: false });
  results.push("fake-writable:" + fake.writable);
  fake.readable = true;
  results.push("fake-readable:" + fake.readable);
  let replayed = "";
  fake.on("end", () => {
    results.push("fake-data:" + replayed);
    results.push(
      "events-default:" + typeof DefaultEventEmitter.once + ":" + (DefaultEventEmitter.EventEmitter === EventEmitter),
    );
    globalThis.__stream_readable_probe = results;
  });
  fake.on("data", (chunk) => {
    replayed += String(chunk);
  });
  fake.push(Buffer.from("replay"));
  fake.push(null);
});
"##;
    evaluate(&mut context, "probe.js", probe)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__stream_readable_probe")?,
        serde_json::json!([
            "readable:ab",
            "fake-writable:false",
            "fake-readable:true",
            "fake-data:replay",
            "events-default:function:true"
        ])
    );
    Ok(())
}

#[test]
fn node_fs_wraps_the_manifest_gated_fs_global() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let mut context = Context::new()?;
    context.eval(FAKE_BRIDGE)?;
    context.install_fs_in(Some(dir.path()))?;
    context.add_module_source("korvid", prelude().as_bytes(), ModuleSourceKind::Js);
    add_node_modules(&mut context);
    let probe = r##"
import "korvid";
import fs, { existsSync, readFileSync, writeFileSync } from "node:fs";
import { readFile as readFileAsync, writeFile as writeFileAsync } from "node:fs/promises";

writeFileSync("note.txt", "hello");
const bytes = readFileSync("note.txt");
const text = readFileSync("note.txt", "utf8");
writeFileAsync("async.txt", "later")
  .then(() => readFileAsync("async.txt", "utf8"))
  .then((value) => {
    globalThis.__fs_async_text = value;
  });

globalThis.__fs_probe = {
  exists: existsSync("note.txt") && existsSync("missing.txt") === false,
  isBuffer: bytes instanceof Uint8Array && bytes.constructor.name === "Buffer",
  text: text,
  bytesText: bytes.toString("utf8"),
  names: fs.readdirSync(".").includes("note.txt"),
  stat: (() => {
    const stats = fs.statSync("note.txt");
    return stats.isFile() && stats.size === 5;
  })(),
};
"##;
    evaluate(&mut context, "probe.js", probe)?;
    let probe = global_json(&mut context, "globalThis.__fs_probe")?;
    assert_eq!(
        probe,
        serde_json::json!({
            "exists": true,
            "isBuffer": true,
            "text": "hello",
            "bytesText": "hello",
            "names": true,
            "stat": true
        })
    );
    context.run_jobs()?;
    assert_eq!(
        context.eval("globalThis.__fs_async_text")?.as_string().as_deref(),
        Some("later")
    );
    Ok(())
}

#[test]
fn node_fs_reports_the_disabled_capability() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    let probe = r##"
import "korvid";
import { readFileSync } from "node:fs";
let message = "";
try {
  readFileSync("note.txt", "utf8");
} catch (error) {
  message = error.message;
}
globalThis.__fs_disabled = message;
"##;
    evaluate(&mut context, "probe.js", probe)?;
    let message = context
        .eval("globalThis.__fs_disabled")?
        .as_string()
        .unwrap_or_default();
    assert!(message.contains("capabilities.fs is disabled"), "{message}");
    Ok(())
}

fn js_error_message(context: &mut Context, error: Box<dyn Error>) -> String {
    match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(context, js_error),
        None => error.to_string(),
    }
}

fn evaluate_prelude(context: &mut Context) -> Result<(), Box<dyn Error>> {
    evaluate(context, "hot-prelude.js", "import \"korvid\";")?;
    Ok(())
}

#[test]
fn hot_update_hooks_register_handlers_boundaries_and_stable_modules() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    evaluate_prelude(&mut context)?;
    assert_eq!(
        call_global(&mut context, "__korvid_hot_active", &[])?.as_boolean(),
        Some(false)
    );
    context.eval(
        r#"
        globalThis.__hotRuns = 0;
        __korvid_hot_register_handler(() => {
          globalThis.__hotRuns = globalThis.__hotRuns + 1;
        });
        __korvid_hot_boundary("src/App.js");
        __korvid_hot_boundary("src/Panel.js");
        __korvid_hot_stable("src/vendor.js");
        "#,
    )?;
    assert_eq!(
        call_global(&mut context, "__korvid_hot_active", &[])?.as_boolean(),
        Some(true)
    );
    let boundaries: Value = serde_json::from_str(
        call_global(&mut context, "__korvid_hot_boundaries", &[])?
            .as_string()
            .ok_or("boundaries did not return a string")?
            .as_str(),
    )?;
    assert_eq!(boundaries, serde_json::json!(["src/App.js", "src/Panel.js"]));
    let stable: Value = serde_json::from_str(
        call_global(&mut context, "__korvid_hot_stable_modules", &[])?
            .as_string()
            .ok_or("stable modules did not return a string")?
            .as_str(),
    )?;
    assert_eq!(stable, serde_json::json!(["src/vendor.js"]));
    call_global(&mut context, "__korvid_hot_apply", &[])?;
    assert_eq!(context.eval("globalThis.__hotRuns")?.as_number(), Some(1.0));

    let missing = context.eval("__korvid_hot_boundary(5)");
    assert!(missing.is_err(), "a non-string module id must be refused");
    Ok(())
}

#[test]
fn react_adapter_fast_refresh_installs_the_hook_and_registers_the_hot_handler() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    evaluate_prelude(&mut context)?;
    let probe = r#"
import "korvid";
import { createReactRenderer } from "korvid/react";

globalThis.__refreshOrder = [];
globalThis.__refreshApplied = 0;
const reconciler = {
  createContainer() { return {}; },
  updateContainerSync() {},
  flushSyncFromReconciler(callback) { return callback(); },
  flushPassiveEffects() {},
  injectIntoDevTools() {
    globalThis.__refreshOrder.push("inject");
    return true;
  },
};
const runtime = {
  injectIntoGlobalHook(global) {
    globalThis.__refreshOrder.push("hook");
    global.__REACT_DEVTOOLS_GLOBAL_HOOK__ = { inject() { return 1; } };
  },
  performReactRefresh() {
    globalThis.__refreshApplied = globalThis.__refreshApplied + 1;
    return true;
  },
};
globalThis.__reactRenderer = createReactRenderer(() => reconciler, { fastRefresh: runtime });
globalThis.__reactRendererInjected = globalThis.__reactRenderer.injectIntoDevTools();
let invalidRefreshMessage = "";
try {
  createReactRenderer(() => reconciler, { fastRefresh: {} });
} catch (error) {
  invalidRefreshMessage = error.message;
}
globalThis.__invalidRefreshMessage = invalidRefreshMessage;

// A refresh preamble may have injected the hook before the adapter runs;
// the adapter must not wrap the DevTools hook a second time.
globalThis.__refreshOrder2 = [];
const runtime2 = {
  injectIntoGlobalHook() {
    globalThis.__refreshOrder2.push("hook");
  },
  performReactRefresh() {
    return true;
  },
};
globalThis.__korvid_fast_refresh_injected = runtime2;
const reconciler2 = {
  createContainer() { return {}; },
  updateContainerSync() {},
  flushSyncFromReconciler(callback) { return callback(); },
  flushPassiveEffects() {},
  injectIntoDevTools() {
    globalThis.__refreshOrder2.push("inject");
    return true;
  },
};
const renderer2 = createReactRenderer(() => reconciler2, { fastRefresh: runtime2 });
renderer2.injectIntoDevTools();
"#;
    evaluate(&mut context, "adapter-probe.js", probe)?;
    assert_eq!(
        call_global(&mut context, "__korvid_hot_active", &[])?.as_boolean(),
        Some(true),
        "the adapter registered a hot-apply handler"
    );
    let order: Value = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__refreshOrder)")?
            .as_string()
            .ok_or("order text")?,
    )?;
    assert_eq!(order, serde_json::json!(["hook", "inject"]));
    let order2: Value = serde_json::from_str(
        &context
            .eval("JSON.stringify(globalThis.__refreshOrder2)")?
            .as_string()
            .ok_or("order2 text")?,
    )?;
    assert_eq!(order2, serde_json::json!(["inject"]));
    assert_eq!(
        context.eval("globalThis.__reactRendererInjected")?.as_boolean(),
        Some(true)
    );
    call_global(&mut context, "__korvid_hot_apply", &[])?;
    assert_eq!(context.eval("globalThis.__refreshApplied")?.as_number(), Some(1.0));
    let invalid = context
        .eval("globalThis.__invalidRefreshMessage")?
        .as_string()
        .unwrap_or_default();
    assert!(invalid.contains("injectIntoGlobalHook"), "{invalid}");
    Ok(())
}

fn hot_export(context: &mut Context) -> Result<String, Box<dyn Error>> {
    let value = match call_global(context, "__korvid_hot_export", &[]) {
        Ok(value) => value,
        Err(error) => return Err(js_error_message(context, error).into()),
    };
    value
        .as_string()
        .ok_or_else(|| "hot export did not return a string".into())
}

fn hot_import(context: &mut Context, snapshot: &str) -> Result<(), Box<dyn Error>> {
    if let Err(error) = call_global(context, "__korvid_hot_import", &[JsValue::string(snapshot)]) {
        return Err(js_error_message(context, error).into());
    }
    Ok(())
}

fn hot_teardown(context: &mut Context) -> Result<(), Box<dyn Error>> {
    call_global(context, "__korvid_hot_teardown", &[])?;
    Ok(())
}

fn capture_warnings(context: &mut Context) -> Result<(), Box<dyn Error>> {
    context.eval(
        r#"
globalThis.__warnings = [];
if (typeof console !== "undefined" && console !== null) {
  console.warn = function () {
    let message = "";
    for (let index = 0; index < arguments.length; index++) {
      if (index > 0) message += " ";
      message += String(arguments[index]);
    }
    globalThis.__warnings.push(message);
  };
}
"#,
    )?;
    Ok(())
}

const HOT_HOOKS_APP_V1: &str = r#"
import { div, h, createContext, useContext, useState, useReducer, useRef, useMemo, useEffect } from "korvid";

const Theme = createContext("default");

function ThemeReader() {
  const theme = useContext(Theme);
  return div().id("theme").child("theme=" + theme);
}

function App() {
  const [count, setCount] = useState(10);
  const [reduced, dispatch] = useReducer((state, action) => state + action, 1);
  const ref = useRef({ hits: 0 });
  const memo = useMemo(() => "v1-memo=" + count, [count]);
  useEffect(() => {
    globalThis.__effects.push("run");
    return () => globalThis.__effects.push("cleanup");
  }, []);
  return div()
    .id("app")
    .child(div().id("count").child("count=" + count))
    .child(div().id("reduced").child("reduced=" + reduced))
    .child(div().id("ref").child("ref=" + ref.current.hits))
    .child(div().id("memo").child(memo))
    .child(h(Theme.Provider, { value: "v1" }, h(ThemeReader)))
    .child(
      div()
        .id("inc")
        .onClick(() => {
          setCount((n) => n + 1);
          dispatch(2);
          ref.current.hits += 1;
        }),
    );
}

export default async function main(app) {
  globalThis.__effects = [];
  await app.openWindow({}, App);
}
"#;

const HOT_HOOKS_APP_V2: &str = r#"
import { div, h, createContext, useContext, useState, useReducer, useRef, useMemo, useEffect } from "korvid";

const Theme = createContext("default");

function ThemeReader() {
  const theme = useContext(Theme);
  return div().id("theme").child("theme=" + theme);
}

function App() {
  const [count, setCount] = useState(100);
  const [reduced, dispatch] = useReducer((state, action) => state + action, 50);
  const ref = useRef({ hits: 77 });
  const memo = useMemo(() => "v2-memo=" + count, [count]);
  useEffect(() => {
    globalThis.__effects.push("run");
    return () => globalThis.__effects.push("cleanup");
  }, []);
  return div()
    .id("app")
    .child(div().id("count").child("count=" + count))
    .child(div().id("reduced").child("reduced=" + reduced))
    .child(div().id("ref").child("ref=" + ref.current.hits))
    .child(div().id("memo").child(memo))
    .child(h(Theme.Provider, { value: "v2" }, h(ThemeReader)))
    .child(
      div()
        .id("inc")
        .onClick(() => {
          setCount((n) => n + 1);
          dispatch(2);
          ref.current.hits += 1;
        }),
    );
}

export default async function main(app) {
  globalThis.__effects = [];
  await app.openWindow({}, App);
}
"#;

#[test]
fn hot_snapshot_restores_hook_state_and_rebuilds_derived_state() -> Result<(), Box<dyn Error>> {
    let mut old = context()?;
    start_app(&mut old, HOT_HOOKS_APP_V1)?;
    resolve_open(&mut old, 1)?;
    let tree = render(&mut old, 1)?;
    flush_effects(&mut old, 1)?;
    assert_eq!(
        global_json(&mut old, "globalThis.__effects")?,
        serde_json::json!(["run"])
    );
    let inc = event_id(&tree["children"][5], "click")?;
    dispatch(&mut old, 1, inc)?;
    let tree = render(&mut old, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "count=11");
    assert_eq!(tree["children"][1]["children"][0], "reduced=3");
    assert_eq!(tree["children"][2]["children"][0], "ref=1");
    assert_eq!(tree["children"][3]["children"][0], "v1-memo=11");
    assert_eq!(tree["children"][4]["children"][0], "theme=v1");

    let snapshot = hot_export(&mut old)?;
    assert!(snapshot.contains("\"version\":1"), "{snapshot}");

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_HOOKS_APP_V2)?;
    resolve_open(&mut new, 1)?;
    let tree = render(&mut new, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "count=11");
    assert_eq!(tree["children"][1]["children"][0], "reduced=3");
    assert_eq!(tree["children"][2]["children"][0], "ref=1");
    assert_eq!(tree["children"][3]["children"][0], "v2-memo=11");
    assert_eq!(tree["children"][4]["children"][0], "theme=v2");
    assert_eq!(global_json(&mut new, "globalThis.__effects")?, serde_json::json!([]));
    flush_effects(&mut new, 1)?;
    assert_eq!(
        global_json(&mut new, "globalThis.__effects")?,
        serde_json::json!(["run"])
    );
    Ok(())
}

const HOT_MISMATCH_APP_V1: &str = r#"
import { div, useState } from "korvid";

function App() {
  const [count] = useState(7);
  return div().id("count").child("count=" + count);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

const HOT_MISMATCH_APP_V2: &str = r#"
import { div, useRef, useState } from "korvid";

function App() {
  const ref = useRef({ value: 5 });
  const [count] = useState(100);
  return div()
    .child(div().id("count").child("count=" + count))
    .child(div().id("ref").child("ref=" + ref.current.value));
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn hot_snapshot_restarts_a_frame_from_the_first_hook_kind_mismatch() -> Result<(), Box<dyn Error>> {
    let mut old = context()?;
    start_app(&mut old, HOT_MISMATCH_APP_V1)?;
    resolve_open(&mut old, 1)?;
    let tree = render(&mut old, 1)?;
    assert_eq!(tree["children"][0], "count=7");
    let snapshot = hot_export(&mut old)?;

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_MISMATCH_APP_V2)?;
    resolve_open(&mut new, 1)?;
    let tree = render(&mut new, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "count=100");
    assert_eq!(tree["children"][1]["children"][0], "ref=5");
    Ok(())
}

const HOT_SKIP_APP_V1: &str = r#"
import { div, useState } from "korvid";

function App() {
  const [count] = useState(10);
  const [fn] = useState(() => () => {});
  const [cyclic] = useState(() => {
    const value = { name: "loop" };
    value.self = value;
    return value;
  });
  return div().id("out").child("count=" + count + ",fn=" + typeof fn + ",cyclic=" + (cyclic && cyclic.self === cyclic));
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

const HOT_SKIP_APP_V2: &str = r#"
import { div, useState } from "korvid";

function App() {
  const [count] = useState(99);
  const [fn] = useState("initial");
  const [cyclic] = useState("fresh");
  return div().id("out").child("count=" + count + ",fn=" + fn + ",cyclic=" + cyclic);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn hot_snapshot_skips_non_serializable_hooks_with_a_warning() -> Result<(), Box<dyn Error>> {
    let mut old = context()?;
    capture_warnings(&mut old)?;
    start_app(&mut old, HOT_SKIP_APP_V1)?;
    resolve_open(&mut old, 1)?;
    let tree = render(&mut old, 1)?;
    assert_eq!(tree["children"][0], "count=10,fn=function,cyclic=true");

    let snapshot = hot_export(&mut old)?;
    let warnings = global_json(&mut old, "globalThis.__warnings")?;
    let warnings = warnings.as_array().ok_or("warnings array")?;
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .is_some_and(|text| text.contains("cannot serialize function"))),
        "{warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|warning| warning.as_str().is_some_and(|text| text.contains("cyclic value"))),
        "{warnings:?}"
    );

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_SKIP_APP_V2)?;
    resolve_open(&mut new, 1)?;
    let tree = render(&mut new, 1)?;
    assert_eq!(tree["children"][0], "count=10,fn=initial,cyclic=fresh");
    Ok(())
}

const HOT_CODEC_APP_V1: &str = r#"
import { div, useState } from "korvid";

function describe(value) {
  return [
    value.undef === undefined && "undef" in value,
    Number.isNaN(value.nan),
    value.infinity === Infinity,
    value.negInfinity === -Infinity,
    Object.is(value.negZero, -0),
    value.date instanceof Date && value.date.getTime() === 1234,
    value.map instanceof Map && value.map.get("k") === 2,
    value.set instanceof Set && value.set.has("x"),
    Array.isArray(value.array) && value.array.length === 3 && value.array[0] === 1 && value.array[1] === "two" && value.array[2] === null,
    value.object !== null && typeof value.object === "object" && value.object.nested === "ok",
  ].join(",");
}

function App() {
  const [value] = useState(() => ({
    undef: undefined,
    nan: NaN,
    infinity: Infinity,
    negInfinity: -Infinity,
    negZero: -0,
    date: new Date(1234),
    map: new Map([["k", 2]]),
    set: new Set(["x"]),
    array: [1, "two", null],
    object: { nested: "ok" },
  }));
  return div().id("out").child(describe(value));
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

const HOT_CODEC_APP_V2: &str = r#"
import { div, useState } from "korvid";

function describe(value) {
  return [
    value.undef === undefined && "undef" in value,
    Number.isNaN(value.nan),
    value.infinity === Infinity,
    value.negInfinity === -Infinity,
    Object.is(value.negZero, -0),
    value.date instanceof Date && value.date.getTime() === 1234,
    value.map instanceof Map && value.map.get("k") === 2,
    value.set instanceof Set && value.set.has("x"),
    Array.isArray(value.array) && value.array.length === 3 && value.array[0] === 1 && value.array[1] === "two" && value.array[2] === null,
    value.object !== null && typeof value.object === "object" && value.object.nested === "ok",
  ].join(",");
}

function App() {
  const [value] = useState(() => ({}));
  return div().id("out").child(describe(value));
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn hot_snapshot_round_trips_supported_data_types() -> Result<(), Box<dyn Error>> {
    let expected = "true,true,true,true,true,true,true,true,true,true";
    let mut old = context()?;
    start_app(&mut old, HOT_CODEC_APP_V1)?;
    resolve_open(&mut old, 1)?;
    let tree = render(&mut old, 1)?;
    assert_eq!(tree["children"][0], expected);
    let snapshot = hot_export(&mut old)?;

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_CODEC_APP_V2)?;
    resolve_open(&mut new, 1)?;
    let tree = render(&mut new, 1)?;
    assert_eq!(tree["children"][0], expected);
    Ok(())
}

const HOT_ENTITY_APP_V1: &str = r#"
import { div, createEntity } from "korvid";

const store = createEntity({ count: 0 }, { key: "store" });
const scratch = createEntity(0);

function App() {
  return div()
    .id("app")
    .child(div().id("store").child("store=" + store.get().count))
    .child(div().id("scratch").child("scratch=" + scratch.get()));
}

export default async function main(app) {
  globalThis.__store = store;
  globalThis.__scratch = scratch;
  await app.openWindow({}, App);
}
"#;

const HOT_ENTITY_APP_V2: &str = r#"
import { div, createEntity } from "korvid";

const store = createEntity({ count: 100 }, { key: "store" });
const scratch = createEntity(50);

function App() {
  return div()
    .id("app")
    .child(div().id("store").child("store=" + store.get().count))
    .child(div().id("scratch").child("scratch=" + scratch.get()));
}

export default async function main(app) {
  globalThis.__store = store;
  globalThis.__scratch = scratch;
  await app.openWindow({}, App);
}
"#;

#[test]
fn hot_snapshot_restores_keyed_entities_and_resets_unkeyed_ones() -> Result<(), Box<dyn Error>> {
    let mut old = context()?;
    start_app(&mut old, HOT_ENTITY_APP_V1)?;
    resolve_open(&mut old, 1)?;
    let tree = render(&mut old, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "store=0");
    assert_eq!(tree["children"][1]["children"][0], "scratch=0");
    old.eval("globalThis.__store.set({ count: 5 }); globalThis.__scratch.set(9);")?;
    let tree = render(&mut old, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "store=5");
    assert_eq!(tree["children"][1]["children"][0], "scratch=9");
    let snapshot = hot_export(&mut old)?;

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_ENTITY_APP_V2)?;
    resolve_open(&mut new, 1)?;
    let tree = render(&mut new, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "store=5");
    assert_eq!(tree["children"][1]["children"][0], "scratch=50");
    new.eval("globalThis.__store.set({ count: 6 })")?;
    let tree = render(&mut new, 1)?;
    assert_eq!(tree["children"][0]["children"][0], "store=6");
    Ok(())
}

fn start_app_error(source: &str) -> Result<String, Box<dyn Error>> {
    let mut context = context()?;
    let error = expect_error(start_app(&mut context, source));
    let message = match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(&mut context, js_error),
        None => error.to_string(),
    };
    Ok(message)
}

#[test]
fn keyed_entity_keys_are_validated_and_unique() -> Result<(), Box<dyn Error>> {
    let duplicate = start_app_error(
        r#"import { createEntity } from "korvid";
export default function main() {
  createEntity(0, { key: "dup" });
  createEntity(0, { key: "dup" });
}"#,
    )?;
    assert!(duplicate.contains("duplicate entity key"), "{duplicate}");
    let empty = start_app_error(
        r#"import { createEntity } from "korvid";
export default function main() {
  createEntity(0, { key: "" });
}"#,
    )?;
    assert!(empty.contains("non-empty string"), "{empty}");
    let non_string = start_app_error(
        r#"import { createEntity } from "korvid";
export default function main() {
  createEntity(0, { key: 3 });
}"#,
    )?;
    assert!(non_string.contains("non-empty string"), "{non_string}");
    let bad_options = start_app_error(
        r#"import { createEntity } from "korvid";
export default function main() {
  createEntity(0, "key");
}"#,
    )?;
    assert!(bad_options.contains("options object"), "{bad_options}");
    Ok(())
}

const HOT_MALFORMED_APP: &str = r#"
import { div, useState } from "korvid";

function App() {
  const [count] = useState(42);
  return div().id("out").child("count=" + count);
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

#[test]
fn malformed_or_unknown_hot_snapshots_are_ignored() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    evaluate_prelude(&mut context)?;
    capture_warnings(&mut context)?;
    hot_import(&mut context, "not json")?;
    hot_import(&mut context, r#"{"version":2,"frames":{},"entities":{}}"#)?;
    let warnings = global_json(&mut context, "globalThis.__warnings")?;
    let warnings = warnings.as_array().ok_or("warnings array")?;
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(
        warnings
            .iter()
            .any(|warning| warning.as_str().is_some_and(|text| text.contains("malformed snapshot"))),
        "{warnings:?}"
    );
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .is_some_and(|text| text.contains("unsupported snapshot version 2"))),
        "{warnings:?}"
    );
    start_app(&mut context, HOT_MALFORMED_APP)?;
    resolve_open(&mut context, 1)?;
    let tree = render(&mut context, 1)?;
    assert_eq!(tree["children"][0], "count=42");
    Ok(())
}

const HOT_TEARDOWN_APP: &str = r#"
import { div, useEffect } from "korvid";

function App() {
  useEffect(() => {
    globalThis.__log.push("run");
    return () => globalThis.__log.push("cleanup");
  }, []);
  return div().id("app").child("app");
}

export default async function main(app) {
  globalThis.__log = [];
  await app.openWindow({}, App);
}
"#;

const HOT_LIST_APP_V1: &str = r#"
import { div, h, uniformList, useState } from "korvid";

function Row(props) {
  const [clicks, setClicks] = useState(0);
  return div()
    .id("row-" + props.index)
    .child("row " + props.index + " clicks " + clicks)
    .onClick(() => setClicks((n) => n + 1));
}

function App() {
  return div().child(
    uniformList()
      .id("rows")
      .h(100)
      .count(5)
      .renderItem((index) => h(Row, { index })),
  );
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

const HOT_LIST_APP_V2: &str = r#"
import { div, h, uniformList, useState } from "korvid";

function Row(props) {
  const [clicks, setClicks] = useState(100);
  return div()
    .id("row-" + props.index)
    .child("row " + props.index + " clicks " + clicks)
    .onClick(() => setClicks((n) => n + 1));
}

function App() {
  return div().child(
    uniformList()
      .id("rows")
      .h(100)
      .count(5)
      .renderItem((index) => h(Row, { index })),
  );
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#;

fn list_render_handler(tree: &Value) -> Result<u64, Box<dyn Error>> {
    tree["children"][0]["props"]["renderItem"]
        .as_u64()
        .ok_or_else(|| "uniformList has no renderItem handler".into())
}

#[test]
fn hot_snapshot_restores_uniform_list_item_state_and_prunes_unclaimed_items() -> Result<(), Box<dyn Error>> {
    let mut old = context()?;
    start_app(&mut old, HOT_LIST_APP_V1)?;
    let tree = render(&mut old, 1)?;
    let handler = list_render_handler(&tree)?;
    let items = render_items(&mut old, 1, handler, 0, 4)?;
    let items = items.as_array().ok_or("items are not an array")?;
    assert_eq!(items[0]["children"][0], "row 0 clicks 0");
    assert_eq!(items[3]["children"][0], "row 3 clicks 0");

    let click0 = event_id(&items[0], "click")?;
    dispatch(&mut old, 1, click0)?;
    let click3 = event_id(&items[3], "click")?;
    dispatch(&mut old, 1, click3)?;
    dispatch(&mut old, 1, click3)?;
    let tree = render(&mut old, 1)?;
    let handler = list_render_handler(&tree)?;
    let items = render_items(&mut old, 1, handler, 0, 4)?;
    assert_eq!(items[0]["children"][0], "row 0 clicks 1");
    assert_eq!(items[3]["children"][0], "row 3 clicks 2");
    let snapshot = hot_export(&mut old)?;
    assert!(snapshot.contains("\"item\":true"), "{snapshot}");

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_LIST_APP_V2)?;
    let tree = render(&mut new, 1)?;
    let handler = list_render_handler(&tree)?;
    let items = render_items(&mut new, 1, handler, 0, 2)?;
    assert_eq!(items[0]["children"][0], "row 0 clicks 1");
    assert_eq!(items[1]["children"][0], "row 1 clicks 0");

    // The second root render follows the first item round, so unclaimed item
    // frames from the snapshot (rows 2 and 3) are dropped and mount fresh.
    let tree = render(&mut new, 1)?;
    let handler = list_render_handler(&tree)?;
    let items = render_items(&mut new, 1, handler, 2, 4)?;
    assert_eq!(items[0]["children"][0], "row 2 clicks 100");
    assert_eq!(items[1]["children"][0], "row 3 clicks 100");
    Ok(())
}

const HOT_WINDOWS_APP_V1: &str = r#"
import { div, h, useState } from "korvid";

function Counter(props) {
  const [count, setCount] = useState(0);
  return div()
    .size(300, 200)
    .child("window=" + props.name + " count=" + count)
    .child(div().id("inc-" + props.name).onClick(() => setCount((n) => n + 1)));
}

export default function main(app) {
  app.openWindow({ title: "One" }, () => h(Counter, { name: "one" }));
  app.openWindow({ title: "Two" }, () => h(Counter, { name: "two" }));
}
"#;

const HOT_WINDOWS_APP_V2: &str = r#"
import { div, h, useState } from "korvid";

function Counter(props) {
  const [count, setCount] = useState(100);
  return div()
    .size(300, 200)
    .child("window=" + props.name + " count=" + count)
    .child(div().id("inc-" + props.name).onClick(() => setCount((n) => n + 1)));
}

export default function main(app) {
  app.openWindow({ title: "One" }, () => h(Counter, { name: "one" }));
  app.openWindow({ title: "Two" }, () => h(Counter, { name: "two" }));
}
"#;

#[test]
fn hot_snapshot_restores_multiple_windows_by_open_order_and_prunes_unopened_ones() -> Result<(), Box<dyn Error>> {
    let mut old = context()?;
    start_app(&mut old, HOT_WINDOWS_APP_V1)?;
    let first = render(&mut old, 1)?;
    assert_eq!(first["children"][0], "window=one count=0");
    let inc = event_id(&first["children"][1], "click")?;
    dispatch(&mut old, 1, inc)?;
    let second = render(&mut old, 2)?;
    assert_eq!(second["children"][0], "window=two count=0");
    let inc = event_id(&second["children"][1], "click")?;
    dispatch(&mut old, 2, inc)?;
    dispatch(&mut old, 2, inc)?;
    let first = render(&mut old, 1)?;
    assert_eq!(first["children"][0], "window=one count=1");
    let second = render(&mut old, 2)?;
    assert_eq!(second["children"][0], "window=two count=2");
    let snapshot = hot_export(&mut old)?;

    let mut new = context()?;
    evaluate_prelude(&mut new)?;
    hot_import(&mut new, &snapshot)?;
    start_app(&mut new, HOT_WINDOWS_APP_V2)?;
    let first = render(&mut new, 1)?;
    assert_eq!(first["children"][0], "window=one count=1");
    let second = render(&mut new, 2)?;
    assert_eq!(second["children"][0], "window=two count=2");

    let mut pruned = context()?;
    evaluate_prelude(&mut pruned)?;
    hot_import(&mut pruned, &snapshot)?;
    call_global(&mut pruned, "__korvid_hot_prune_windows", &[JsValue::string("[1]")])?;
    start_app(&mut pruned, HOT_WINDOWS_APP_V2)?;
    let first = render(&mut pruned, 1)?;
    assert_eq!(first["children"][0], "window=one count=1");
    let second = render(&mut pruned, 2)?;
    assert_eq!(
        second["children"][0], "window=two count=100",
        "state for windows the new main did not open must be dropped"
    );
    Ok(())
}

#[test]
fn hot_teardown_runs_effect_cleanups_and_clears_windows() -> Result<(), Box<dyn Error>> {
    let mut context = context()?;
    start_app(&mut context, HOT_TEARDOWN_APP)?;
    resolve_open(&mut context, 1)?;
    render(&mut context, 1)?;
    flush_effects(&mut context, 1)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__log")?,
        serde_json::json!(["run"])
    );
    hot_teardown(&mut context)?;
    assert_eq!(
        global_json(&mut context, "globalThis.__log")?,
        serde_json::json!(["run", "cleanup"])
    );
    let error = expect_error(render(&mut context, 1));
    let message = match error.downcast_ref::<JsError>() {
        Some(js_error) => describe(&mut context, js_error),
        None => error.to_string(),
    };
    assert!(message.contains("unknown window 1"), "{message}");
    Ok(())
}
