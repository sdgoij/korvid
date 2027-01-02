//! The headless test renderer: the real Slag host and JS prelude running
//! without a GPUI window, driven through the public `korvid::Headless` API.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use korvid::{
    Bundle, FileKind, FsCapability, Headless, HostBuilder, NetCapability, NetError, NetRequest, NetResponse,
    NetTransport, RunnerError, StorageCapability,
};
use serde_json::Value;

/// Ceiling for a headless test's poll loop waiting on real host events
/// (sockets, timers, watchers, workers). The loop polls every 5 ms, so the
/// deadline is a hang detector, not a performance assertion: on a loaded CI
/// runner a freshly spawned worker thread can take a while to be scheduled.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(20);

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

fn handler(tree: &Value, index: usize, event: &str) -> Result<u64, String> {
    tree["children"][index]["events"][event]
        .as_u64()
        .ok_or_else(|| format!("child {index} has no {event} handler: {tree}"))
}

fn launch(source: &str) -> Result<Headless, RunnerError> {
    Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", source))
}

const COUNTER_APP: &str = r#"
import { div, useEffect, useWindow, useState } from "korvid";

function Counter() {
  const window = useWindow();
  const [count, setCount] = useState(0);
  const [ready, setReady] = useState(false);
  useEffect(() => {
    setReady(true);
  }, []);
  return div()
    .id("root")
    .size(400, 300)
    .child("title=" + window.title)
    .child("size=" + window.bounds.size.width + "x" + window.viewportSize.height)
    .child("active=" + window.isActive)
    .child("ready=" + ready)
    .child("count=" + count)
    .child(div().id("inc").onClick(() => setCount((n) => n + 1)));
}

export default async function main(app) {
  const win = await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
  win.setTitle("Renamed");
}
"#;

const KIT_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [on, setOn] = useState(false);
  return div()
    .id("root")
    .child(
      kit("Checkbox", { label: "Enable", checked: on })
        .id("check")
        .onChange((event) => setOn(event.checked)),
    )
    .child("on=" + on);
}

export default async function main(app) {
  await app.openWindow({ title: "Kit", width: 400, height: 300 }, App);
}
"#;

#[test]
fn kit_nodes_render_as_descriptors_and_route_change_events() -> Result<(), String> {
    let app = launch(KIT_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    let checkbox = &tree["children"][0];
    assert_eq!(checkbox["type"], "kit");
    assert_eq!(checkbox["props"]["component"], "Checkbox");
    assert_eq!(checkbox["props"]["label"], "Enable");
    assert_eq!(checkbox["props"]["checked"], false);
    assert_eq!(texts(&tree), vec!["on=false"]);
    let change = handler(&tree, 0, "change")?;
    app.dispatch(1, change, r#"{"checked":true}"#)?;
    let after = parse(&app.render(1)?);
    assert_eq!(after["children"][0]["props"]["checked"], true);
    assert_eq!(texts(&after), vec!["on=true"]);
    Ok(())
}

#[test]
fn renders_clicks_pumps_effects_and_applies_window_actions() -> Result<(), String> {
    let app = launch(COUNTER_APP).map_err(|error| error.to_string())?;
    assert_eq!(app.window_ids(), vec![1]);

    let first = parse(&app.render(1)?);
    assert_eq!(
        texts(&first),
        vec!["title=Renamed", "size=400x300", "active=true", "ready=false", "count=0"],
        "unexpected first tree: {first}"
    );

    let second = parse(&app.render(1)?);
    assert_eq!(
        texts(&second),
        vec!["title=Renamed", "size=400x300", "active=true", "ready=true", "count=0"],
        "the effect did not reach the next render: {second}"
    );

    let inc = handler(&second, 5, "click")?;
    app.click(1, inc)?;

    let after = parse(&app.render(1)?);
    assert_eq!(
        texts(&after),
        vec!["title=Renamed", "size=400x300", "active=true", "ready=true", "count=1"],
        "the click did not reach JS state: {after}"
    );
    Ok(())
}

const GLOBALS_APP: &str = r#"
import { div, useApp, useState } from "korvid";

let summary = "";

function Panel() {
  const app = useApp();
  const [delta, setDelta] = useState("none");
  const remaining = app.windows().map((window) => String(window.id)).join(",");
  const active = app.activeWindow();
  return div()
    .child(summary)
    .child("remaining=" + remaining)
    .child("active=" + (active === null ? "none" : String(active.id)))
    .child("delta=" + delta)
    .child(div().id("scroll").onScroll((event) => setDelta(event.deltaX + "," + event.deltaY)));
}

export default async function main(app) {
  await app.openWindow({ title: "One", width: 300, height: 200 }, Panel);
  const second = await app.openWindow({ title: "Two", width: 500, height: 400 }, Panel);
  summary =
    "opened=" +
    app.windows().length +
    ";activeBefore=" +
    app.activeWindow().id +
    ";secondTitle=" +
    second.title;
  second.close();
}
"#;

#[test]
fn window_handles_follow_open_close_and_activation() -> Result<(), String> {
    let app = launch(GLOBALS_APP).map_err(|error| error.to_string())?;
    assert_eq!(app.window_ids(), vec![1]);

    let tree = parse(&app.render(1)?);
    assert_eq!(
        texts(&tree),
        vec![
            "opened=2;activeBefore=2;secondTitle=Two",
            "remaining=1",
            "active=1",
            "delta=none"
        ],
        "unexpected tree: {tree}"
    );

    let scroll = handler(&tree, 4, "scroll")?;
    app.dispatch(
        1,
        scroll,
        r#"{"position":{"x":1.0,"y":2.0},"deltaX":3.0,"deltaY":-4.0,"modifiers":{"alt":false,"control":false,"shift":false,"platform":false,"function":false}}"#,
    )?;
    let after = parse(&app.render(1)?);
    assert_eq!(
        texts(&after),
        vec![
            "opened=2;activeBefore=2;secondTitle=Two",
            "remaining=1",
            "active=1",
            "delta=3,-4"
        ],
        "the scroll payload did not reach JS: {after}"
    );
    Ok(())
}

#[test]
fn startup_bundle_and_render_errors_are_returned() {
    match launch("export default 42;") {
        Ok(_) => panic!("a non-function default export must fail"),
        Err(RunnerError::Startup(message)) => {
            assert!(message.contains("must default-export a function"), "{message}");
        }
        Err(other) => panic!("expected a startup error, got {other}"),
    }

    let missing_entry = Bundle::new("src/main.js").add_source("src/other.js", "export default function main() {}");
    match Headless::launch(&missing_entry) {
        Ok(_) => panic!("a missing entry must fail"),
        Err(RunnerError::InvalidBundle(message)) => {
            assert!(message.contains("src/main.js"), "{message}");
        }
        Err(other) => panic!("expected an invalid bundle error, got {other}"),
    }

    let app = match launch(
        r#"
export default async function main(app) {
  await app.openWindow({}, () => {
    throw new Error("render boom");
  });
}
"#,
    ) {
        Ok(app) => app,
        Err(error) => panic!("launch failed: {error}"),
    };
    let error = match app.render(1) {
        Ok(_) => panic!("a throwing component must fail the render"),
        Err(error) => error,
    };
    assert!(error.contains("render boom"), "{error}");

    let unknown = match app.render(99) {
        Ok(_) => panic!("an unknown window must fail the render"),
        Err(error) => error,
    };
    assert!(unknown.contains("unknown window 99"), "{unknown}");
}

#[test]
fn handler_errors_are_returned_by_dispatch() -> Result<(), String> {
    let app = launch(
        r#"
import { div } from "korvid";

function App() {
  return div().child(
    div()
      .id("boom")
      .onClick(() => {
        throw new Error("handler boom");
      }),
  );
}

export default async function main(app) {
  await app.openWindow({}, App);
}
"#,
    )
    .map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    let id = handler(&tree, 0, "click")?;
    let error = match app.click(1, id) {
        Ok(()) => panic!("a throwing handler must fail the dispatch"),
        Err(error) => error,
    };
    assert!(error.contains("handler boom"), "{error}");
    Ok(())
}

const NODE_APP: &str = r#"
import { div } from "korvid";
import { posix } from "node:path";
import { Buffer } from "node:buffer";

export default async function main(app) {
  await app.openWindow({}, () =>
    div().child(
      posix.join("x", "y") +
        "|" +
        Buffer.from("hi").toString("hex") +
        "|" +
        typeof process.platform +
        "|" +
        typeof process.cwd,
    ),
  );
}
"#;

#[test]
fn node_builtins_load_through_the_host_module_resolver() -> Result<(), String> {
    let app = launch(NODE_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["x/y|6869|string|function"]);
    Ok(())
}

const NODE_ZLIB_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import zlib, {
  constants,
  deflateSync,
  inflateSync,
  deflateRawSync,
  inflateRawSync,
  gzipSync,
  gunzipSync,
  createDeflateRaw,
  createInflateRaw,
} from "node:zlib";

export default async function main(app) {
  const text = "hello hello hello hello";
  const syncOk =
    inflateSync(deflateSync(text)).toString() === text &&
    inflateRawSync(deflateRawSync(text)).toString() === text &&
    gunzipSync(gzipSync(text)).toString() === text &&
    typeof zlib.createDeflateRaw === "function";

  const chunks = [];
  const inflate = createInflateRaw();
  inflate.on("data", (chunk) => chunks.push(Buffer.from(chunk)));
  const deflate = createDeflateRaw();
  deflate.on("data", (chunk) => inflate.write(chunk));
  deflate.write("hello ");
  deflate.write("world");
  deflate.flush(constants.Z_SYNC_FLUSH, () => {
    inflate.write(Buffer.from([0, 0, 0xff, 0xff]));
    inflate.flush(() => {
      globalThis.__zlib_stream_out = Buffer.concat(chunks).toString();
      deflate.close();
      inflate.close();
    });
  });

  await app.openWindow({}, () =>
    div().child("sync=" + syncOk + "|stream=" + globalThis.__zlib_stream_out),
  );
}
"#;

#[test]
fn node_zlib_round_trips_sync_and_raw_streams() -> Result<(), String> {
    let app = launch(NODE_ZLIB_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["sync=true|stream=hello world"]);
    Ok(())
}

const NODE_OS_APP: &str = r#"
import { div } from "korvid";
import os, {
  EOL,
  arch,
  availableParallelism,
  constants,
  cpus,
  devNull,
  endianness,
  freemem,
  homedir,
  hostname,
  loadavg,
  machine,
  networkInterfaces,
  platform,
  release,
  tmpdir,
  totalmem,
  type,
  uptime,
  userInfo,
  version,
} from "node:os";

export default async function main(app) {
  const user = userInfo();
  const info = [
    platform() === os.platform() && platform() === process.platform,
    arch() === os.arch() && arch() === process.arch,
    type().length > 0,
    release().length > 0,
    version().length > 0,
    hostname().length > 0,
    homedir().length > 0,
    tmpdir().length > 0,
    totalmem() > 0,
    freemem() > 0 && freemem() <= totalmem(),
    uptime() > 0,
    loadavg().length === 3,
    cpus().length > 0 &&
      typeof cpus()[0].model === "string" &&
      typeof cpus()[0].speed === "number" &&
      typeof cpus()[0].times.idle === "number",
    endianness() === "LE" || endianness() === "BE",
    machine().length > 0,
    availableParallelism() >= 1,
    typeof user.username === "string" && typeof user.uid === "number" && typeof user.homedir === "string",
    Object.keys(networkInterfaces()).length === 0,
    typeof constants.signals === "object" && typeof constants.signals.SIGTERM === "number",
    EOL === (process.platform === "win32" ? "\r\n" : "\n"),
    os.EOL === EOL,
    os.devNull === devNull && devNull.length > 0,
  ];
  const failed = info.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_os_reports_host_facts() -> Result<(), String> {
    let app = launch(NODE_OS_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_TIMERS_APP: &str = r#"
import { div } from "korvid";
import {
  clearImmediate,
  clearInterval,
  clearTimeout,
  queueMicrotask,
  setImmediate,
  setInterval,
  setTimeout,
} from "node:timers";

export default async function main(app) {
  let out = "pending";
  const seen = new Set();
  let intervalCount = 0;
  const timeout = setTimeout((a, b) => seen.add("timeout:" + a + b), 0, "x", "y");
  const refOk =
    typeof timeout.ref === "function" &&
    timeout.unref() === timeout &&
    timeout.hasRef() === false &&
    timeout.ref().hasRef() === true &&
    timeout[Symbol.toPrimitive]() === timeout._id;
  const cancelled = setTimeout(() => seen.add("cancelled"), 0);
  clearTimeout(cancelled);
  const immediate = setImmediate((value) => seen.add("immediate:" + value), 7);
  const immediateCancelled = setImmediate(() => seen.add("immediate-cancelled"));
  clearImmediate(immediateCancelled);
  queueMicrotask(() => seen.add("microtask"));
  const interval = setInterval(() => {
    intervalCount++;
    clearInterval(interval);
  }, 0);
  const refreshTimer = setTimeout(() => seen.add("refresh"), 0);
  refreshTimer.refresh();
  await app.openWindow({}, () => div().child(out));
  await new Promise((resolve) => setTimeout(resolve, 10));
  const ok = [
    seen.has("timeout:xy"),
    seen.has("immediate:7"),
    seen.has("microtask"),
    seen.has("refresh"),
    intervalCount === 1,
    !seen.has("cancelled"),
    !seen.has("immediate-cancelled"),
    refOk,
    timeout.destroy() === timeout,
    immediate.destroy() === immediate,
  ];
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  out = failed.length === 0 ? "ok" : "failed:" + failed.join(",") + ":" + Array.from(seen).sort().join(",");
}
"#;

#[test]
fn node_timers_wrap_slag_timers_with_node_objects() -> Result<(), String> {
    let app = launch(NODE_TIMERS_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "ok" {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("timers test did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_PERF_HOOKS_APP: &str = r#"
import { div } from "korvid";
import perf, { PerformanceObserver, performance } from "node:perf_hooks";

export default async function main(app) {
  performance.clearMarks();
  performance.clearMeasures();
  const mark = performance.mark("start", { detail: { a: 1 } });
  performance.mark("end");
  const measure = performance.measure("span", "start", "end");
  const observer = new PerformanceObserver(() => {});
  observer.observe({ entryTypes: ["mark"] });
  const records = observer.takeRecords();
  observer.disconnect();
  const ok = [
    typeof performance.now() === "number" && performance.now() > 0,
    typeof performance.timeOrigin === "number" && performance.timeOrigin > 0,
    mark.entryType === "mark" && mark.detail.a === 1,
    measure.entryType === "measure" && measure.duration >= 0,
    performance.getEntriesByType("mark").length === 2,
    performance.getEntriesByName("start").length === 1,
    performance.getEntriesByName("span", "measure").length === 1,
    Array.isArray(records) && records.length === 0,
    perf.performance === performance && typeof PerformanceObserver === "function",
  ];
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  performance.clearMarks();
  performance.clearMeasures();
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_perf_hooks_exposes_marks_and_measures() -> Result<(), String> {
    let app = launch(NODE_PERF_HOOKS_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_TTY_APP: &str = r#"
import { div } from "korvid";
import { ReadStream, WriteStream, isatty } from "node:tty";

export default async function main(app) {
  const read = new ReadStream(0);
  const write = new WriteStream(1);
  const ok = [
    isatty(-1) === false,
    isatty(12345) === false,
    typeof isatty(1) === "boolean",
    read.isTTY === isatty(0),
    write.isTTY === isatty(1),
    read.setRawMode(true) === read && read.isRaw === true,
    read.setRawMode(false) === read && read.isRaw === false,
    write.getWindowSize().join(",") === "80,24",
    write instanceof WriteStream && read instanceof ReadStream,
    process.stdout.isTTY === isatty(1),
    process.stderr.isTTY === isatty(2),
    process.stdin.isTTY === isatty(0),
  ];
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_tty_detects_terminals_and_wraps_streams() -> Result<(), String> {
    let app = launch(NODE_TTY_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_MODULE_APP: &str = r#"
import { div } from "korvid";
import Module, {
  builtinModules,
  createRequire,
  isBuiltin,
  syncBuiltinESMExports,
} from "node:module";

export default async function main(app) {
  const require = createRequire(__FILE__);
  const first = require("./data.json");
  const second = require("./data");
  const cached = require.cache[require.resolve("./data.json")];
  let builtinCode = "";
  try {
    require("node:path");
  } catch (error) {
    builtinCode = error.code;
  }
  let missingCode = "";
  try {
    require("./missing.json");
  } catch (error) {
    missingCode = error.code;
  }
  let relativeTypeError = false;
  try {
    createRequire("relative.js");
  } catch (error) {
    relativeTypeError = error instanceof TypeError;
  }
  const ok = [
    first.answer === 42,
    first === second,
    cached === first,
    Object.keys(require.cache).length === 1,
    require.resolve("./data.json") === require.resolve("./data"),
    isBuiltin("node:path") && isBuiltin("path") && !isBuiltin("nope"),
    Module.isBuiltin("node:module") && Module.builtinModules === builtinModules,
    builtinModules.includes("fs") && !builtinModules.includes("node:fs"),
    builtinCode === "ERR_KORVID_SYNC_REQUIRE",
    missingCode === "MODULE_NOT_FOUND",
    relativeTypeError,
    require.main === undefined,
    typeof syncBuiltinESMExports === "function",
    typeof import.meta.url === "string" && import.meta.url.startsWith("file://"),
  ];
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_module_creates_require_for_json_modules() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let data = dir.path().join("data.json");
    std::fs::write(&data, b"{\"answer\":42}").map_err(|error| format!("write data.json: {error}"))?;
    let filename = dir.path().join("entry.js");
    let filename = filename.to_str().ok_or("non-UTF-8 temp path")?;
    let literal = serde_json::to_string(filename).map_err(|error| error.to_string())?;
    let source = NODE_MODULE_APP.replace("__FILE__", &literal);
    let app = launch(&source).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_DNS_APP: &str = r#"
import { div } from "korvid";
import dns, {
  ADDRCONFIG,
  ALL,
  Resolver,
  V4MAPPED,
  getDefaultResultOrder,
  getServers,
  lookup,
  lookupService,
  promises as dnsPromises,
  resolve,
  resolve4,
  resolve6,
  resolveCname,
  setDefaultResultOrder,
  setServers,
} from "node:dns";

function runLookup(hostname, options) {
  return new Promise((resolvePromise) => {
    lookup(hostname, options, (error, address, family) => {
      resolvePromise({ error, address, family });
    });
  });
}

function settle(invoke) {
  return new Promise((resolvePromise) => {
    invoke((error, addresses) => resolvePromise({ error, addresses }));
  });
}

export default async function main(app) {
  const ok = [];
  const literal = await runLookup("127.0.0.1");
  ok.push(literal.error === null && literal.address === "127.0.0.1" && literal.family === 4);
  const mismatch = await runLookup("127.0.0.1", { family: 6 });
  ok.push(mismatch.error !== null && mismatch.error.code === "ENOTFOUND" && mismatch.address === undefined);
  const local = await runLookup("localhost", { family: 4 });
  ok.push(local.error === null && local.family === 4 && typeof local.address === "string");
  const all = await runLookup("localhost", { family: 4, all: true });
  ok.push(
    all.error === null &&
      Array.isArray(all.address) &&
      all.address.length > 0 &&
      all.address.every((entry) => entry.family === 4 && typeof entry.address === "string"),
  );
  const promised = await dnsPromises.lookup("localhost", { family: 4 });
  ok.push(promised.family === 4 && typeof promised.address === "string");
  const promisedAll = await dnsPromises.lookup("localhost", { family: 4, all: true });
  ok.push(Array.isArray(promisedAll) && promisedAll.length > 0);
  const ipv4 = await settle((done) => resolve4("127.0.0.1", done));
  ok.push(!ipv4.error && ipv4.addresses.length === 1 && ipv4.addresses[0] === "127.0.0.1");
  const ipv6 = await settle((done) => resolve6("::1", done));
  ok.push(!ipv6.error && ipv6.addresses.length === 1 && ipv6.addresses[0] === "::1");
  const resolvedA = await settle((done) => resolve("127.0.0.1", "A", done));
  ok.push(!resolvedA.error && resolvedA.addresses[0] === "127.0.0.1");
  const promisedResolve = await dnsPromises.resolve("::1", "AAAA");
  ok.push(Array.isArray(promisedResolve) && promisedResolve[0] === "::1");
  const mx = await settle((done) => resolve("localhost", "MX", done));
  ok.push(mx.error !== null && mx.error.code === "ERR_KORVID_UNSUPPORTED_DNS_RRTYPE");
  const cname = await settle((done) => resolveCname("localhost", done));
  ok.push(cname.error !== null && cname.error.code === "ERR_KORVID_UNSUPPORTED_DNS_RRTYPE");
  const unsupportedPromise = await dnsPromises.resolveMx("localhost").then(
    () => null,
    (error) => error,
  );
  ok.push(unsupportedPromise !== null && unsupportedPromise.code === "ERR_KORVID_UNSUPPORTED_DNS_RRTYPE");
  let rrtypeCode = "";
  try {
    resolve("localhost", "BOGUS", () => {});
  } catch (error) {
    rrtypeCode = error.code;
  }
  ok.push(rrtypeCode === "ERR_INVALID_ARG_VALUE");
  let serversCode = "";
  try {
    setServers(["1.1.1.1"]);
  } catch (error) {
    serversCode = error.code;
  }
  ok.push(serversCode === "ERR_KORVID_UNSUPPORTED_DNS");
  const servers = getServers();
  ok.push(Array.isArray(servers) && servers.every((server) => typeof server === "string"));
  ok.push(getDefaultResultOrder() === "verbatim");
  setDefaultResultOrder("ipv4first");
  ok.push(getDefaultResultOrder() === "ipv4first");
  setDefaultResultOrder("verbatim");
  const serviceError = await settle((done) => lookupService("127.0.0.1", 80, done));
  ok.push(serviceError.error !== null && serviceError.error.code === "ERR_KORVID_UNSUPPORTED_DNS");
  const resolverResult = await new Promise((resolvePromise) => {
    const resolver = new Resolver();
    resolver.resolve4("127.0.0.1", (error, addresses) => resolvePromise({ error, addresses }));
  });
  ok.push(!resolverResult.error && resolverResult.addresses[0] === "127.0.0.1");
  const ttlError = await settle((done) => resolve4("127.0.0.1", { ttl: true }, done));
  ok.push(ttlError.error !== null && ttlError.error.code === "ERR_KORVID_UNSUPPORTED_DNS_OPTION");
  ok.push(ADDRCONFIG === 32 && V4MAPPED === 8 && ALL === 16 && typeof dns.lookup === "function");
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_dns_resolves_hostnames_through_the_system_resolver() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_DNS_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "ok" {
            return Ok(());
        }
        if current.starts_with("failed:") {
            return Err(format!("dns checks failed: {current}"));
        }
        if Instant::now() > deadline {
            return Err(format!("dns test did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_DNS_DENIED_APP: &str = r#"
import { div } from "korvid";
import { lookup } from "node:dns";

export default async function main(app) {
  let message = "";
  let code = "";
  await new Promise((resolvePromise) => {
    lookup("localhost", (error) => {
      if (error) {
        message = error.message;
        code = error.code || "";
      }
      resolvePromise();
    });
  });
  await app.openWindow({}, () =>
    div().child("disabled=" + message.includes("network access is disabled") + "|code=" + code),
  );
}
"#;

#[test]
fn node_dns_respects_the_network_capability() -> Result<(), String> {
    let app = launch(NODE_DNS_DENIED_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "disabled=true|code=" {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("dns capability did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_VM_APP: &str = r#"
import { div } from "korvid";
import vm, {
  Script,
  compileFunction,
  createContext,
  isContext,
  runInContext,
  runInNewContext,
  runInThisContext,
} from "node:vm";

export default async function main(app) {
  const ok = [];
  const moduleLocal = 5;
  ok.push(runInThisContext("1 + 2") === 3);
  ok.push(runInThisContext("typeof moduleLocal") === "undefined");
  ok.push(runInThisContext("globalThis.__korvid_vm_global = 7; __korvid_vm_global") === 7);
  delete globalThis.__korvid_vm_global;
  let thrown = "";
  try {
    runInThisContext("throw new Error('boom')");
  } catch (error) {
    thrown = error.message;
  }
  ok.push(thrown === "boom");
  let syntax = "";
  try {
    runInThisContext("(");
  } catch (error) {
    syntax = error.name;
  }
  ok.push(syntax === "SyntaxError");
  const sandbox = createContext({ a: 2, b: 3 });
  ok.push(isContext(sandbox) === true && isContext({}) === false && isContext(null) === false);
  ok.push(runInContext("a + b", sandbox) === 5);
  ok.push(runInContext("c = a * b", sandbox) === 6 && sandbox.c === 6);
  ok.push(runInContext("this.d = a + 1", sandbox) === 3 && sandbox.d === 3);
  ok.push(runInContext("Math.max(a, b)", sandbox) === 3);
  const fresh = { x: 4 };
  ok.push(runInNewContext("x + 1", fresh) === 5 && isContext(fresh));
  ok.push(runInNewContext("y = x * 2; y", fresh) === 8 && fresh.y === 8);
  ok.push(runInNewContext("Math.max(1, 9)") === 9);
  const script = new Script("answer = a * 10; answer", { filename: "answer.js" });
  ok.push(script.runInContext(sandbox) === 20 && sandbox.answer === 20);
  ok.push(new Script("1 + 42").runInThisContext() === 43);
  ok.push(new Script("a + b").runInNewContext({ a: 1, b: 2 }) === 3);
  const cached = script.createCachedData();
  ok.push(cached instanceof Uint8Array && cached.length === 0);
  ok.push(compileFunction("return a + b", ["a", "b"])(1, 2) === 3);
  sandbox.x = 21;
  const compiled = compileFunction("return x + 1", [], { parsingContext: sandbox });
  ok.push(compiled() === 22 && compiled.length === 0);
  let timeoutCode = "";
  try {
    runInThisContext("1", { timeout: 10 });
  } catch (error) {
    timeoutCode = error.code;
  }
  ok.push(timeoutCode === "ERR_KORVID_UNSUPPORTED_VM_OPTION");
  let contextCode = "";
  try {
    runInContext("1", {});
  } catch (error) {
    contextCode = error.code;
  }
  ok.push(contextCode === "ERR_INVALID_ARG_TYPE");
  let codeType = "";
  try {
    runInThisContext(42);
  } catch (error) {
    codeType = error.code;
  }
  ok.push(codeType === "ERR_INVALID_ARG_TYPE");
  ok.push(typeof vm.createContext === "function" && vm.Script === Script);
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_vm_runs_scripts_in_sandbox_contexts() -> Result<(), String> {
    let app = launch(NODE_VM_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_STRING_DECODER_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import stringDecoderDefault, { StringDecoder } from "node:string_decoder";

export default async function main(app) {
  const ok = [];
  const euro = Buffer.from("€", "utf8");
  const decoder = new StringDecoder("utf8");
  let text = decoder.write(euro.subarray(0, 2));
  text += decoder.write(euro.subarray(2));
  text += decoder.write(Buffer.from(" ok"));
  ok.push(text === "€ ok");
  const partial = new StringDecoder("utf8");
  ok.push(partial.write(euro.subarray(0, 1)) === "" && partial.end() === "\ufffd");
  const bom = new StringDecoder("utf8");
  const withBom = bom.write(Buffer.from([0xef, 0xbb, 0xbf, 0x61])) + bom.end();
  ok.push(withBom === "\ufeffa");
  const utf16 = new StringDecoder("utf16le");
  const wideBytes = Buffer.from("hi", "utf16le");
  let wide = utf16.write(wideBytes.subarray(0, 3));
  wide += utf16.write(wideBytes.subarray(3));
  wide += utf16.end();
  ok.push(wide === "hi");
  ok.push(new StringDecoder("ucs2").encoding === "utf16le");
  const base64 = new StringDecoder("base64");
  const raw = Buffer.from([0x01, 0x02, 0x03, 0x04]);
  let encoded = base64.write(raw.subarray(0, 2));
  ok.push(encoded === "");
  encoded += base64.write(raw.subarray(2));
  encoded += base64.end();
  ok.push(encoded === raw.toString("base64"));
  ok.push(new StringDecoder("latin1").write(Buffer.from([0x61, 0xff])) === "aÿ");
  ok.push(new StringDecoder("hex").write(Buffer.from([0xab, 0xcd])) === "abcd");
  let unknownCode = "";
  try {
    new StringDecoder("nope");
  } catch (error) {
    unknownCode = error.code;
  }
  ok.push(unknownCode === "ERR_UNKNOWN_ENCODING");
  const reuse = new StringDecoder("utf8");
  ok.push(reuse.write(euro.subarray(0, 2)) === "" && reuse.end() === "\ufffd");
  ok.push(reuse.write(Buffer.from("x")) + reuse.end() === "x");
  ok.push(stringDecoderDefault.StringDecoder === StringDecoder);
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_string_decoder_handles_split_sequences() -> Result<(), String> {
    let app = launch(NODE_STRING_DECODER_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_DIAGNOSTICS_CHANNEL_APP: &str = r#"
import { div } from "korvid";
import dc, {
  Channel,
  channel,
  hasSubscribers,
  subscribe,
  tracingChannel,
  unsubscribe,
} from "node:diagnostics_channel";

export default async function main(app) {
  const ok = [];
  const events = [];
  const ch = channel("korvid:test");
  ok.push(ch instanceof Channel && ch === channel("korvid:test") && dc.channel("korvid:test") === ch);
  ok.push(ch.name === "korvid:test" && ch.hasSubscribers === false && hasSubscribers("korvid:test") === false);
  const listener = (message, name) => events.push(name + ":" + message);
  ok.push(subscribe("korvid:test", listener) === true);
  ok.push(subscribe("korvid:test", listener) === false);
  ok.push(hasSubscribers("korvid:test") === true && ch.hasSubscribers === true);
  ch.publish("one");
  ok.push(events.join(",") === "korvid:test:one");
  ok.push(unsubscribe("korvid:test", listener) === true && ch.hasSubscribers === false);
  ok.push(unsubscribe("korvid:test", listener) === false);
  ch.publish("ignored");
  ok.push(events.length === 1);
  let nameCode = "";
  try {
    channel(5);
  } catch (error) {
    nameCode = error.code;
  }
  ok.push(nameCode === "ERR_INVALID_ARG_TYPE");
  let listenerCode = "";
  try {
    ch.subscribe("not a function");
  } catch (error) {
    listenerCode = error.code;
  }
  ok.push(listenerCode === "ERR_INVALID_ARG_TYPE");
  const trace = tracingChannel("korvid:trace");
  ok.push(trace.name === "korvid:trace" && trace.hasSubscribers === false);
  const traceEvents = [];
  const context = { id: 7 };
  const traceHandlers = {
    start: (ctx) => traceEvents.push("start:" + ctx.id),
    end: (ctx) => traceEvents.push("end:" + ctx.result),
    error: (ctx) => traceEvents.push("error:" + ctx.error.message),
  };
  trace.subscribe(traceHandlers);
  ok.push(trace.hasSubscribers === true);
  const value = trace.traceSync((a) => a * 2, context, undefined, 21);
  ok.push(value === 42 && context.result === 42 && traceEvents.join(",") === "start:7,end:42");
  let errorMessage = "";
  try {
    trace.traceSync(() => {
      throw new Error("nope");
    }, { id: 8 });
  } catch (error) {
    errorMessage = error.message;
  }
  ok.push(errorMessage === "nope" && traceEvents.includes("error:nope"));
  ok.push((await trace.tracePromise(() => Promise.resolve(9), { id: 9 })) === 9);
  let rejected = "";
  try {
    await trace.tracePromise(() => Promise.reject(new Error("bad")), { id: 10 });
  } catch (error) {
    rejected = error.message;
  }
  ok.push(rejected === "bad" && traceEvents.includes("error:bad"));
  ok.push(trace.unsubscribe(traceHandlers) === true && trace.hasSubscribers === false);
  const callbackEvents = [];
  const callbackTrace = tracingChannel("korvid:callback");
  callbackTrace.subscribe({
    start: () => callbackEvents.push("start"),
    asyncStart: () => callbackEvents.push("asyncStart"),
    end: (ctx) => callbackEvents.push("end:" + ctx.result),
    asyncEnd: () => callbackEvents.push("asyncEnd"),
  });
  let seen = 0;
  const returned = callbackTrace.traceCallback(
    (input, callback) => {
      callback(null, input + 1);
      return "returned";
    },
    1,
    {},
    undefined,
    4,
    (error, result) => {
      void error;
      seen = result;
    },
  );
  ok.push(
    returned === "returned" &&
      seen === 5 &&
      callbackEvents.join(",") === "start,asyncStart,end:null,asyncEnd",
  );
  ok.push(dc.tracingChannel === tracingChannel && dc.hasSubscribers === hasSubscribers);
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_diagnostics_channel_publishes_and_traces() -> Result<(), String> {
    let app = launch(NODE_DIAGNOSTICS_CHANNEL_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_DGRAM_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import dgram, { Socket, createSocket } from "node:dgram";

export default async function main(app) {
  const ok = [];
  const errors = [];
  let out = "pending";
  await app.openWindow({}, () => div().child(out));
  const receiver = createSocket("udp4");
  const sender = createSocket({ type: "udp4" });
  receiver.on("error", (error) => errors.push("receiver:" + error.message));
  sender.on("error", (error) => errors.push("sender:" + error.message));
  const bound = await new Promise((resolvePromise) => {
    receiver.bind(0, "127.0.0.1", () => {
      resolvePromise({
        address: receiver.address(),
        socket: receiver instanceof Socket && dgram.createSocket === createSocket,
      });
    });
  });
  ok.push(
    bound.address.address === "127.0.0.1" &&
      bound.address.family === "IPv4" &&
      bound.address.port > 0 &&
      bound.socket,
  );
  const port = bound.address.port;
  const received = new Promise((resolvePromise) => {
    receiver.once("message", (message, rinfo) => resolvePromise({ message, rinfo }));
  });
  const sent = await new Promise((resolvePromise) => {
    sender.send(Buffer.from("ping"), port, "127.0.0.1", (error, bytes) =>
      resolvePromise({ error, bytes }),
    );
  });
  ok.push(sent.error === null && sent.bytes === 4);
  ok.push(
    sender.address().family === "IPv4" &&
      sender.address().port > 0 &&
      sender.address().port !== port,
  );
  const incoming = await received;
  ok.push(
    incoming.message.toString() === "ping" &&
      incoming.rinfo.address === "127.0.0.1" &&
      incoming.rinfo.family === "IPv4" &&
      incoming.rinfo.port === sender.address().port &&
      incoming.rinfo.size === 4,
  );
  const connectedReceived = new Promise((resolvePromise) => {
    receiver.once("message", (message) => resolvePromise(message.toString()));
  });
  await new Promise((resolvePromise) => sender.connect(port, "127.0.0.1", resolvePromise));
  ok.push(sender.remoteAddress().port === port && sender.remoteAddress().address === "127.0.0.1");
  const connectedSend = await new Promise((resolvePromise) => {
    sender.send("pong", (error, bytes) => resolvePromise({ error, bytes }));
  });
  ok.push(connectedSend.error === null && connectedSend.bytes === 4);
  ok.push((await connectedReceived) === "pong");
  const duplicate = createSocket("udp4");
  const bindError = await new Promise((resolvePromise) => {
    duplicate.once("error", (error) => resolvePromise(error));
    duplicate.bind(port, "127.0.0.1");
  });
  ok.push(bindError.code === "EADDRINUSE");
  duplicate.close();
  let unsupportedCode = "";
  try {
    sender.setBroadcast(true);
  } catch (error) {
    unsupportedCode = error.code;
  }
  ok.push(unsupportedCode === "ERR_KORVID_UNSUPPORTED_DGRAM");
  const senderClosed = await new Promise((resolvePromise) => {
    let closed = false;
    sender.once("close", () => {
      closed = true;
    });
    sender.close(() => resolvePromise(closed));
  });
  ok.push(senderClosed);
  const receiverClosed = await new Promise((resolvePromise) => {
    let closed = false;
    receiver.once("close", () => {
      closed = true;
    });
    receiver.close(() => resolvePromise(closed));
  });
  ok.push(receiverClosed && errors.length === 0);
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  out = failed.length === 0 ? "ok" : "failed:" + failed.join(",") + "|" + errors.join(";");
}
"#;

#[test]
fn node_dgram_sends_and_receives_datagrams() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_DGRAM_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "ok" {
            return Ok(());
        }
        if current.starts_with("failed:") {
            return Err(format!("dgram checks failed: {current}"));
        }
        if Instant::now() > deadline {
            return Err(format!("dgram test did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_DGRAM_DENIED_APP: &str = r#"
import { div } from "korvid";
import dgram from "node:dgram";

export default async function main(app) {
  const socket = dgram.createSocket("udp4");
  let bindMessage = "";
  socket.once("error", (error) => {
    bindMessage = error.message;
  });
  socket.bind(0, "127.0.0.1");
  const sendError = await new Promise((resolvePromise) => {
    socket.send("hello", 9, "127.0.0.1", (error) => resolvePromise(error));
  });
  socket.close();
  await app.openWindow({}, () =>
    div().child(
      "bind=" + bindMessage.includes("network listening is disabled") +
        "|send=" + (sendError && sendError.message.includes("network access is disabled")),
    ),
  );
}
"#;

#[test]
fn node_dgram_respects_the_network_capabilities() -> Result<(), String> {
    let app = launch(NODE_DGRAM_DENIED_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "bind=true|send=true" {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("dgram capability did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_V8_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import v8, {
  cachedDataVersionTag,
  deserialize,
  getHeapCodeStatistics,
  getHeapSpaceStatistics,
  getHeapStatistics,
  serialize,
  setFlagsFromString,
} from "node:v8";

export default async function main(app) {
  const ok = [];
  const original = {
    a: 1,
    list: [1, "two", null],
    map: new Map([["k", 42]]),
    date: new Date(123),
    bytes: new Uint8Array([1, 2, 3]),
  };
  original.self = original;
  const encoded = serialize(original);
  const decoded = deserialize(encoded);
  ok.push(encoded instanceof Uint8Array && encoded.length > 0);
  ok.push(
    decoded !== original &&
      decoded.self === decoded &&
      decoded.a === 1 &&
      decoded.list[1] === "two" &&
      decoded.map.get("k") === 42 &&
      decoded.date instanceof Date &&
      decoded.date.getTime() === 123 &&
      decoded.bytes[2] === 3,
  );
  ok.push(deserialize(serialize(undefined)) === undefined);
  let cloneName = "";
  try {
    serialize(() => {});
  } catch (error) {
    cloneName = error.name;
  }
  ok.push(cloneName === "DataCloneError");
  let invalidCode = "";
  try {
    deserialize(Buffer.from("not json"));
  } catch (error) {
    invalidCode = error.code;
  }
  ok.push(invalidCode === "ERR_INVALID_ARG_VALUE");
  let typeName = "";
  try {
    deserialize("text");
  } catch (error) {
    typeName = error.name;
  }
  ok.push(typeName === "TypeError");
  const stats = getHeapStatistics();
  ok.push(
    stats.total_heap_size > 0 &&
      stats.used_heap_size > 0 &&
      stats.does_zap_garbage === false &&
      stats.number_of_native_contexts >= 1,
  );
  ok.push(Array.isArray(getHeapSpaceStatistics()));
  const codeStats = getHeapCodeStatistics();
  ok.push(codeStats.bytecode_and_metadata_size === 0 && codeStats.code_and_metadata_size === 0);
  ok.push(typeof cachedDataVersionTag() === "number");
  setFlagsFromString("--no-op");
  ok.push(typeof v8.serialize === "function" && v8.getHeapStatistics === getHeapStatistics);
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_v8_serializes_and_reads_heap_statistics() -> Result<(), String> {
    let app = launch(NODE_V8_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_CRYPTO_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import crypto, {
  createHash,
  randomBytes,
  randomFillSync,
  randomUUID,
  timingSafeEqual,
} from "node:crypto";

export default async function main(app) {
  const sha1 = createHash("sha1").update("abc").digest("hex");
  const sha256 = createHash("sha256").update("a").update("bc").digest("hex");
  const nonce = randomBytes(16);
  const filled = Buffer.alloc(4);
  randomFillSync(filled, 0, 4);
  const uuid = randomUUID();
  const ok =
    typeof crypto.createHash === "function" &&
    sha1 === "a9993e364706816aba3e25717850c26c9cd0d89d" &&
    sha256 === "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" &&
    nonce.length === 16 &&
    filled.length === 4 &&
    /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(uuid) &&
    timingSafeEqual(Buffer.from("ab"), Buffer.from("ab")) &&
    !timingSafeEqual(Buffer.from("ab"), Buffer.from("ac"));
  await app.openWindow({}, () =>
    div().child("crypto=" + ok + "|sha1=" + createHash("SHA-1").update("abc").digest("hex")),
  );
}
"#;

#[test]
fn node_crypto_hashes_and_generates_random_bytes() -> Result<(), String> {
    let app = launch(NODE_CRYPTO_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(
        texts(&tree),
        vec!["crypto=true|sha1=a9993e364706816aba3e25717850c26c9cd0d89d"]
    );
    Ok(())
}

const WEB_CRYPTO_SUBTLE_APP: &str = r#"
import { div } from "korvid";

const encoder = new TextEncoder();
const hex = (buffer) => {
  const bytes = new Uint8Array(buffer);
  let out = "";
  for (let i = 0; i < bytes.length; i++) {
    out += (bytes[i] < 16 ? "0" : "") + bytes[i].toString(16);
  }
  return out;
};

async function hmac(hash, key, text) {
  const imported = await crypto.subtle.importKey(
    "raw",
    key,
    { name: "HMAC", hash },
    true,
    ["sign", "verify"],
  );
  const signature = await crypto.subtle.sign({ name: "HMAC" }, imported, encoder.encode(text));
  const verified = await crypto.subtle.verify(
    { name: "HMAC" },
    imported,
    signature,
    encoder.encode(text),
  );
  const rejected = await crypto.subtle.verify(
    { name: "HMAC" },
    imported,
    signature,
    encoder.encode(text + "!"),
  );
  return { imported, signature, hex: hex(signature), verified, rejected };
}

export default async function main(app) {
  const digests = [
    hex(await crypto.subtle.digest("SHA-1", encoder.encode("abc"))),
    hex(await crypto.subtle.digest("SHA-256", encoder.encode("abc"))),
    hex(await crypto.subtle.digest("SHA-384", encoder.encode("abc"))),
    hex(await crypto.subtle.digest("SHA-512", encoder.encode("abc"))),
  ];
  // RFC 4231 test case 1 (20-byte 0x0b key, "Hi There") for every hash, and
  // the RFC 2202 SHA-1 case 1.
  const blockKey = new Uint8Array(20).fill(0x0b);
  const case1 = [];
  for (const hash of ["SHA-1", "SHA-256", "SHA-384", "SHA-512"]) {
    case1.push((await hmac(hash, blockKey, "Hi There")).hex);
  }
  // Keys larger than the block size are hashed down first (RFC 2202 case 6
  // for SHA-1's 64-byte block, RFC 4231 case 6 for SHA-256's).
  const longKeySha1 = await hmac(
    "SHA-1",
    new Uint8Array(80).fill(0xaa),
    "Test Using Larger Than Block-Size Key - Hash Key First",
  );
  const longKeySha256 = await hmac(
    "SHA-256",
    new Uint8Array(131).fill(0xaa),
    "Test Using Larger Than Block-Size Key - Hash Key First",
  );
  // The well-known HMAC-SHA-256 of a 3-byte key, plus JWK export/import.
  const fox = await hmac("SHA-256", encoder.encode("key"), "The quick brown fox jumps over the lazy dog");
  const jwk = await crypto.subtle.exportKey("jwk", fox.imported);
  const reimported = await crypto.subtle.importKey(
    "jwk",
    jwk,
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["verify"],
  );
  const jwkVerified = await crypto.subtle.verify(
    { name: "HMAC" },
    reimported,
    fox.signature,
    encoder.encode("The quick brown fox jumps over the lazy dog"),
  );
  const raw = hex(await crypto.subtle.exportKey("raw", fox.imported));
  const generated = await crypto.subtle.generateKey(
    { name: "HMAC", hash: "SHA-256" },
    true,
    ["sign", "verify"],
  );
  const generatedMac = await crypto.subtle.sign({ name: "HMAC" }, generated, encoder.encode("x"));
  const generatedOk = await crypto.subtle.verify(
    { name: "HMAC" },
    generated,
    generatedMac,
    encoder.encode("x"),
  );
  await app.openWindow({}, () =>
    div().child([
      digests.join(","),
      case1.join(","),
      longKeySha1.hex,
      longKeySha256.hex,
      fox.hex,
      String(fox.verified) + ":" + String(fox.rejected),
      raw,
      jwk.kty + ":" + jwk.alg + ":" + jwk.ext + ":" + jwk.key_ops.join(","),
      String(jwkVerified),
      generated.algorithm.length + ":" + generated.algorithm.hash.name + ":" + generatedOk,
      String(generated instanceof CryptoKey),
    ].join("|")),
  );
}
"#;

#[test]
fn web_crypto_subtle_digests_and_hmac_match_the_reference_vectors() -> Result<(), String> {
    let app = launch(WEB_CRYPTO_SUBTLE_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    let expected = concat!(
        "a9993e364706816aba3e25717850c26c9cd0d89d",
        ",ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ",cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7",
        ",ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f|",
        "b617318655057264e28bc0b6fb378c8ef146be00",
        ",b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ",afd03944d84895626b0825f4ab46907f15f9dadbe4101ec682aa034c7cebc59cfaea9ea9076ede7f4af152e8b2fa9cb6",
        ",87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854|",
        "aa4ae5e15272d00e95705637ce8a3b55ed402112|",
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54|",
        "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8|",
        "true:false|",
        "6b6579|",
        "oct:HS256:true:sign,verify|",
        "true|",
        "512:SHA-256:true|",
        "true",
    );
    assert_eq!(texts(&tree), vec![expected]);
    Ok(())
}

const NODE_CRYPTO_HMAC_APP: &str = r#"
import { div } from "korvid";
import crypto, { createHmac } from "node:crypto";

const LARGE_MESSAGE = "Test Using Larger Than Block-Size Key - Hash Key First";

export default async function main(app) {
  // Streamed in two updates; key is a UTF-8 string.
  const quick = createHmac("sha256", "key")
    .update("The quick brown fox ")
    .update("jumps over the lazy dog")
    .digest("hex");
  // RFC 2202 case 1 (SHA-1) and RFC 4231 case 1 (SHA-256/SHA-512), the
  // payload passed as bytes.
  const blockKey = new Uint8Array(20).fill(0x0b);
  const hiThere = new TextEncoder().encode("Hi There");
  const case1 = [
    createHmac("sha1", blockKey).update(hiThere).digest("hex"),
    createHmac("sha256", blockKey).update(hiThere).digest("hex"),
    createHmac("sha512", blockKey).update(hiThere).digest("hex"),
  ];
  // Keys longer than the hash block size are hashed down first: RFC 2202
  // case 6 (SHA-1's 64-byte block) and RFC 4231 case 6 (SHA-256's).
  const longSha1 = createHmac("sha1", new Uint8Array(80).fill(0xaa))
    .update(LARGE_MESSAGE)
    .digest("hex");
  const longSha256 = createHmac("sha256", new Uint8Array(131).fill(0xaa))
    .update(LARGE_MESSAGE)
    .digest("hex");
  // A copy finishes independently of the original and agrees with it.
  const base = createHmac("sha256", "key").update("The quick brown fox ");
  const copy = base.copy();
  base.update("jumps over the lazy dog");
  copy.update("jumps over the lazy dog");
  const copyAgrees = base.digest("hex") === copy.digest("hex");
  let doubleDigest = "";
  try {
    base.digest();
  } catch (error) {
    doubleDigest = error.message;
  }
  const encoded = createHmac("sha256", "key").update("x").digest("base64");
  const raw = createHmac("sha256", "key").update("x").digest();
  await app.openWindow({}, () =>
    div().child([
      quick,
      case1.join(","),
      longSha1,
      longSha256,
      String(copyAgrees) + ":" + doubleDigest,
      encoded,
      raw.length + ":" + (raw instanceof Uint8Array) + ":" + raw.toString("hex"),
      String(typeof crypto.createHmac === "function"),
    ].join("|")),
  );
}
"#;

#[test]
fn node_crypto_create_hmac_matches_the_reference_vectors() -> Result<(), String> {
    let app = launch(NODE_CRYPTO_HMAC_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    let expected = concat!(
        "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8|",
        "b617318655057264e28bc0b6fb378c8ef146be00",
        ",b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
        ",87aa7cdea5ef619d4ff0b4241a1d6cb02379f4e2ce4ec2787ad0b30545e17cdedaa833b7d6b8a702038b274eaea3f4e4be9d914eeb61f1702e696c203a126854|",
        "aa4ae5e15272d00e95705637ce8a3b55ed402112|",
        "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54|",
        "true:crypto: digest already called|",
        "T8O36vNNfllKb1HZUXulQ6v0EGeydYf/2CujWE5NPN0=|",
        "32:true:4fc3b7eaf34d7e594a6f51d9517ba543abf41067b27587ffd82ba3584e4d3cdd|",
        "true",
    );
    assert_eq!(texts(&tree), vec![expected]);
    Ok(())
}

const NODE_QUERYSTRING_APP: &str = r#"
import { div } from "korvid";
import querystring, { escape, unescape, parse, stringify } from "node:querystring";

export default async function main(app) {
  const parsed = parse("a=1&b=x+y&b=2&c=%E2%9C%93");
  const ok =
    typeof querystring.parse === "function" &&
    parsed.a === "1" &&
    parsed.b[0] === "x y" &&
    parsed.b[1] === "2" &&
    parsed.c === "\u2713" &&
    stringify({ a: 1, b: ["x", "2"], c: "a b" }) === "a=1&b=x&b=2&c=a%20b" &&
    escape("a b/c") === "a%20b%2Fc" &&
    unescape("a%20b%2Fc") === "a b/c";
  await app.openWindow({}, () => div().child("querystring=" + ok));
}
"#;

#[test]
fn node_querystring_parses_and_serializes() -> Result<(), String> {
    let app = launch(NODE_QUERYSTRING_APP).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["querystring=true"]);
    Ok(())
}

const NODE_NET_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import net from "node:net";

export default async function main(app) {
  const socket = net.connect({ host: "127.0.0.1", port: __PORT__ });
  let out = "";
  let closed = false;
  let failure = "";
  socket.on("connect", () => {
    socket.write("ping");
  });
  socket.on("data", (chunk) => {
    out += Buffer.from(chunk).toString();
  });
  socket.on("error", (error) => {
    failure = error.message;
  });
  socket.on("close", () => {
    closed = true;
  });
  await app.openWindow({}, () =>
    div().child("net=" + out + "|closed=" + closed + "|error=" + failure),
  );
}
"#;

#[test]
fn node_net_connects_writes_and_reads_through_the_socket_workers() -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let server = std::thread::spawn(move || -> Result<(), std::io::Error> {
        let (mut stream, _) = listener.accept()?;
        let mut buffer = [0u8; 16];
        let length = stream.read(&mut buffer)?;
        let mut reply = b"echo:".to_vec();
        reply.extend_from_slice(&buffer[..length]);
        stream.write_all(&reply)?;
        stream.flush()?;
        Ok(())
    });
    let source = NODE_NET_APP.replace("__PORT__", &port.to_string());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "net=echo:ping|closed=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("socket did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .map_err(|error| format!("echo server panicked: {error:?}"))?
        .map_err(|error| error.to_string())?;
    Ok(())
}

const NODE_NET_DENIED_APP: &str = r#"
import { div } from "korvid";
import net from "node:net";

export default async function main(app) {
  const socket = net.connect({ host: "127.0.0.1", port: 9 });
  let failure = "";
  let closed = false;
  socket.on("error", (error) => {
    failure = error.message;
  });
  socket.on("close", () => {
    closed = true;
  });
  await app.openWindow({}, () => div().child("error=" + failure + "|closed=" + closed));
}
"#;

#[test]
fn node_net_respects_the_disabled_network_capability() -> Result<(), String> {
    let app = launch(NODE_NET_DENIED_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.contains("network access is disabled") && current.ends_with("closed=true") {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("capability error did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_NET_SERVER_DENIED_APP: &str = r#"
import { div } from "korvid";
import net from "node:net";

export default async function main(app) {
  let failure = "";
  const server = net.createServer(() => {});
  server.on("error", (error) => {
    failure = error.message;
  });
  server.listen(0, "127.0.0.1");
  await app.openWindow({}, () => div().child("error=" + failure));
}
"#;

#[test]
fn node_net_server_respects_the_disabled_network_capability() -> Result<(), String> {
    let app = launch(NODE_NET_SERVER_DENIED_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.contains("listening is disabled") {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("listen capability error did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn net_listen_can_be_disabled_while_net_is_unrestricted() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_NET_SERVER_DENIED_APP)
        .with_net(NetCapability::Unrestricted)
        .with_net_listen(NetCapability::Disabled);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.contains("network listening is disabled") {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("net_listen denial did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[test]
fn net_listen_allowlist_checks_the_bind_host() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_NET_SERVER_DENIED_APP)
        .with_net(NetCapability::Unrestricted)
        .with_net_listen(NetCapability::AllowList(vec!["allowed.example".to_owned()]));
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.contains("listening on `127.0.0.1` is not allowed by [capabilities] net_listen") {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("net_listen allowlist error did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NET_LISTEN_ONLY_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import net from "node:net";

export default async function main(app) {
  let port = 0;
  let received = "";
  let outbound = "";
  let failure = "";
  const server = net.createServer((socket) => {
    socket.on("data", (chunk) => {
      received += Buffer.from(chunk).toString();
      socket.write(chunk);
    });
    socket.on("error", (error) => {
      failure += "server:" + error.message;
    });
  });
  server.on("error", (error) => {
    failure += "listen:" + error.message;
  });
  server.on("listening", () => {
    port = server.address().port;
    const client = net.connect({ host: "127.0.0.1", port });
    client.on("error", (error) => {
      outbound = error.message;
    });
  });
  server.listen(0, "127.0.0.1");
  await app.openWindow({}, () =>
    div().child(
      "port=" + port + "|received=" + received +
        "|outbound=" + outbound + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn net_listen_works_without_outbound_network_access() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NET_LISTEN_ONLY_APP)
        .with_net(NetCapability::Disabled)
        .with_net_listen(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let mut connected = false;
    let mut raw_client: Option<std::net::TcpStream> = None;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if !connected
            && current.contains("network access is disabled")
            && let Some(port) = current
                .split("port=")
                .nth(1)
                .and_then(|rest| rest.split('|').next())
                .and_then(|value| value.parse::<u16>().ok())
            && port > 0
        {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
                .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?;
            stream.write_all(b"ping").map_err(|error| error.to_string())?;
            stream.flush().map_err(|error| error.to_string())?;
            raw_client = Some(stream);
            connected = true;
        }
        if connected && current.contains("received=ping") && current.ends_with("error=") {
            drop(raw_client);
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("net_listen separation did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NET_SERVER_CLOSE_APP: &str = r#"
import { div } from "korvid";
import net from "node:net";

export default async function main(app) {
  let port = 0;
  let connections = 0;
  let closed = false;
  let failure = "";
  const server = net.createServer((socket) => {
    connections += 1;
    server.close();
    socket.on("error", (error) => {
      failure += "socket:" + error.message;
    });
  });
  server.on("error", (error) => {
    failure += "server:" + error.message;
  });
  server.on("close", () => {
    closed = true;
  });
  server.on("listening", () => {
    port = server.address().port;
  });
  server.listen(0, "127.0.0.1");
  await app.openWindow({}, () =>
    div().child(
      "port=" + port + "|connections=" + connections + "|closed=" + closed + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn net_server_close_waits_for_open_connections() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NET_SERVER_CLOSE_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let mut client: Option<std::net::TcpStream> = None;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if client.is_none() {
            if let Some(port) = current
                .split("port=")
                .nth(1)
                .and_then(|rest| rest.split('|').next())
                .and_then(|value| value.parse::<u16>().ok())
                && port > 0
            {
                client = Some(
                    std::net::TcpStream::connect(("127.0.0.1", port))
                        .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?,
                );
            }
        } else if current.contains("connections=1") {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("net server close did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let held_deadline = Instant::now() + Duration::from_millis(250);
    while Instant::now() < held_deadline {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.contains("closed=true") {
            return Err(format!("server close fired before the connection closed: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(client.take());
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.contains("closed=true") && current.ends_with("error=") {
            break;
        }
        if Instant::now() > deadline + SETTLE_TIMEOUT {
            return Err(format!("net server close never fired: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const HTTP_HEADERS_TIMEOUT_APP: &str = r#"
import { div } from "korvid";
import http from "node:http";

export default async function main(app) {
  let port = 0;
  const server = http.createServer((req, res) => {
    res.writeHead(200, { "Content-Length": 0 });
    res.end();
  });
  server.headersTimeout = 30;
  server.on("listening", () => {
    port = server.address().port;
  });
  server.listen(0, "127.0.0.1");
  await app.openWindow({}, () => div().child("port=" + port));
}
"#;

#[test]
fn http_server_headers_timeout_closes_idle_connections() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", HTTP_HEADERS_TIMEOUT_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let port = loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if let Some(found) = current.split("port=").nth(1).and_then(|rest| rest.parse::<u16>().ok())
            && found > 0
        {
            break found;
        }
        if Instant::now() > deadline {
            return Err(format!("http timeout server did not listen: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut client = std::net::TcpStream::connect(("127.0.0.1", port))
        .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?;
    client
        .set_read_timeout(Some(Duration::from_millis(25)))
        .map_err(|error| error.to_string())?;
    let mut buffer = [0u8; 16];
    let closed_deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let _ = app.render(1)?;
        match std::io::Read::read(&mut client, &mut buffer) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) => {}
            Err(_) => return Ok(()),
        }
        if Instant::now() > closed_deadline {
            return Err("http headers timeout did not close the idle socket".to_owned());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const TLS_CERT: &[u8] = include_bytes!("fixtures/tls-cert.der");
const TLS_KEY: &[u8] = include_bytes!("fixtures/tls-key.der");
const TLS_CA_CERT: &[u8] = include_bytes!("fixtures/tls-ca.der");
const TLS_LEAF_CERT: &[u8] = include_bytes!("fixtures/tls-leaf-cert.der");
const TLS_LEAF_KEY: &[u8] = include_bytes!("fixtures/tls-leaf-key.der");
const TLS_SERVER_P12: &[u8] = include_bytes!("fixtures/tls-server.p12");
const TLS_CLIENT_P12: &[u8] = include_bytes!("fixtures/tls-client.p12");

fn spawn_tls_echo_server() -> Result<(u16, std::thread::JoinHandle<Result<(), String>>), String> {
    spawn_tls_echo_server_with(TLS_CERT, TLS_KEY)
}

fn spawn_tls_echo_server_with(
    cert: &[u8],
    key: &[u8],
) -> Result<(u16, std::thread::JoinHandle<Result<(), String>>), String> {
    let certificate = CertificateDer::from(cert.to_vec());
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.to_vec()));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|error| error.to_string())?
        .with_no_client_auth()
        .with_single_cert(vec![certificate], key)
        .map_err(|error| error.to_string())?;
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (tcp, _) = listener.accept().map_err(|error| error.to_string())?;
        let connection = rustls::ServerConnection::new(config).map_err(|error| error.to_string())?;
        let mut stream = rustls::StreamOwned::new(connection, tcp);
        let mut buffer = [0u8; 16];
        let length = stream.read(&mut buffer).map_err(|error| error.to_string())?;
        let mut reply = b"tls:".to_vec();
        reply.extend_from_slice(&buffer[..length]);
        stream.write_all(&reply).map_err(|error| error.to_string())?;
        stream.flush().map_err(|error| error.to_string())?;
        stream.conn.send_close_notify();
        stream.flush().map_err(|error| error.to_string())?;
        Ok(())
    });
    Ok((port, server))
}

const NODE_TLS_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import tls from "node:tls";

export default async function main(app) {
  const socket = tls.connect({
    host: "127.0.0.1",
    port: __PORT__,
    rejectUnauthorized: false,
  });
  let out = "";
  let secure = false;
  let closed = false;
  let failure = "";
  socket.on("secureConnect", () => {
    secure = true;
    socket.write("ping");
  });
  socket.on("data", (chunk) => {
    out += Buffer.from(chunk).toString();
  });
  socket.on("error", (error) => {
    failure = error.message;
  });
  socket.on("close", () => {
    closed = true;
  });
  await app.openWindow({}, () =>
    div().child("tls=" + out + "|secure=" + secure + "|closed=" + closed + "|error=" + failure),
  );
}
"#;

#[test]
fn node_tls_connects_and_round_trips_with_verification_disabled() -> Result<(), String> {
    let (port, server) = spawn_tls_echo_server()?;
    let source = NODE_TLS_APP.replace("__PORT__", &port.to_string());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "tls=tls:ping|secure=true|closed=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("tls socket did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .map_err(|error| format!("tls server panicked: {error:?}"))??;
    Ok(())
}

const NODE_TLS_UNTRUSTED_APP: &str = r#"
import { div } from "korvid";
import tls from "node:tls";

export default async function main(app) {
  const socket = tls.connect({ host: "127.0.0.1", port: __PORT__ });
  let failure = "";
  let secure = false;
  let closed = false;
  socket.on("secureConnect", () => {
    secure = true;
  });
  socket.on("error", (error) => {
    failure = error.message;
  });
  socket.on("close", () => {
    closed = true;
  });
  await app.openWindow({}, () =>
    div().child("secure=" + secure + "|closed=" + closed + "|error=" + failure),
  );
}
"#;

#[test]
fn node_tls_rejects_an_untrusted_self_signed_certificate_by_default() -> Result<(), String> {
    let (port, server) = spawn_tls_echo_server()?;
    let source = NODE_TLS_UNTRUSTED_APP.replace("__PORT__", &port.to_string());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.starts_with("secure=false|closed=true|error=") && !current.ends_with("error=") {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("tls rejection did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = server.join();
    Ok(())
}

const NODE_TLS_CUSTOM_CA_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import tls from "node:tls";

export default async function main(app) {
  const system = tls.getCACertificates("system");
  let bundledError = "";
  try {
    tls.getCACertificates("bundled");
  } catch (error) {
    bundledError = error.message;
  }
  let out = "";
  let secure = false;
  let closed = false;
  let failure = "";
  const socket = tls.connect({
    host: "127.0.0.1",
    port: __PORT__,
    ca: [__CERT__],
  });
  socket.on("secureConnect", () => {
    secure = true;
    socket.write("ping");
  });
  socket.on("data", (chunk) => {
    out += Buffer.from(chunk).toString();
  });
  socket.on("error", (error) => {
    failure = error.message;
  });
  socket.on("close", () => {
    closed = true;
  });
  await app.openWindow({}, () =>
    div().child(
      "tls=" + out +
        "|secure=" + secure +
        "|closed=" + closed +
        "|error=" + failure +
        "|system=" + Array.isArray(system) +
        "|bundled=" + (bundledError.length > 0),
    ),
  );
}
"#;

#[test]
fn node_tls_trusts_a_custom_ca_and_exposes_system_roots() -> Result<(), String> {
    let (port, server) = spawn_tls_echo_server_with(TLS_LEAF_CERT, TLS_LEAF_KEY)?;
    let cert = serde_json::to_string(&pem_block("CERTIFICATE", TLS_CA_CERT)).map_err(|error| error.to_string())?;
    let source = NODE_TLS_CUSTOM_CA_APP
        .replace("__PORT__", &port.to_string())
        .replace("__CERT__", &cert);
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "tls=tls:ping|secure=true|closed=true|error=|system=true|bundled=true" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("tls custom ca did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .map_err(|error| format!("custom ca server panicked: {error:?}"))??;
    Ok(())
}

const NODE_TLS_PFX_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import https from "node:https";

export default async function main(app) {
  const state = {
    status: 0,
    body: "",
    authorized: false,
    wrongPassError: "",
    closed: false,
    failure: "",
  };
  const clientP12 = Buffer.from(__CLIENT_P12__, "base64");
  const server = https.createServer(
    {
      pfx: Buffer.from(__SERVER_P12__, "base64"),
      passphrase: "korvid-server",
      ca: __CA__,
      requestCert: true,
    },
    (req, res) => {
      state.authorized = Boolean(req.socket && req.socket.authorized);
      const payload = "secured";
      res.writeHead(200, { "Content-Type": "text/plain", "Content-Length": payload.length });
      res.end(payload);
    },
  );
  server.on("close", () => {
    state.closed = true;
  });
  server.on("error", (error) => {
    state.failure += "listen:" + error.message;
  });
  server.on("listening", () => {
    const port = server.address().port;
    const wrong = https.get(
      {
        host: "127.0.0.1",
        port,
        path: "/secure",
        ca: __CA__,
        pfx: clientP12,
        passphrase: "wrong-pass",
      },
      (res) => {
        state.failure += "wrong:unexpected-response";
        res.resume();
      },
    );
    wrong.on("error", (error) => {
      state.wrongPassError = error.message.includes("PKCS#12") ? "pkcs12" : error.message;
    });
    const request = https.get(
      {
        host: "127.0.0.1",
        port,
        path: "/secure",
        ca: __CA__,
        pfx: clientP12,
        passphrase: "korvid-pass",
      },
      (res) => {
        state.status = res.statusCode;
        res.on("data", (chunk) => {
          state.body += Buffer.from(chunk).toString();
        });
        res.on("end", () => {
          server.close();
        });
      },
    );
    request.on("error", (error) => {
      state.failure += "request:" + error.message;
    });
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "status=" + state.status +
        "|body=" + state.body +
        "|authorized=" + state.authorized +
        "|wrongPassError=" + state.wrongPassError +
        "|closed=" + state.closed +
        "|failure=" + state.failure,
    ),
  );
}
"#;

#[test]
fn node_tls_pfx_authenticates_client_and_server() -> Result<(), String> {
    let ca = serde_json::to_string(&pem_block("CERTIFICATE", TLS_CA_CERT)).map_err(|error| error.to_string())?;
    let server_p12 = serde_json::to_string(&base64::engine::general_purpose::STANDARD.encode(TLS_SERVER_P12))
        .map_err(|error| error.to_string())?;
    let client_p12 = serde_json::to_string(&base64::engine::general_purpose::STANDARD.encode(TLS_CLIENT_P12))
        .map_err(|error| error.to_string())?;
    let source = NODE_TLS_PFX_APP
        .replace("__CA__", &ca)
        .replace("__SERVER_P12__", &server_p12)
        .replace("__CLIENT_P12__", &client_p12);
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "status=200|body=secured|authorized=true|wrongPassError=pkcs12|closed=true|failure=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("tls pfx did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn read_http_headers(stream: &mut std::net::TcpStream) -> Result<String, String> {
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = stream.read(&mut byte).map_err(|error| error.to_string())?;
        if read == 0 {
            return Err("connection closed before request headers".to_owned());
        }
        bytes.push(byte[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            break;
        }
        if bytes.len() > 64 * 1024 {
            return Err("request headers are too large".to_owned());
        }
    }
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

const NODE_HTTP_GET_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";

export default async function main(app) {
  let status = 0;
  let body = "";
  let done = false;
  let failure = "";
  const req = http.get({ host: "127.0.0.1", port: __PORT__, path: "/hello" }, (res) => {
    status = res.statusCode;
    res.on("data", (chunk) => {
      body += Buffer.from(chunk).toString();
    });
    res.on("end", () => {
      done = true;
    });
  });
  req.on("error", (error) => {
    failure = error.message;
  });
  await app.openWindow({}, () =>
    div().child("status=" + status + "|body=" + body + "|done=" + done + "|error=" + failure),
  );
}
"#;

#[test]
fn node_http_get_reads_a_response() -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut stream, _) = listener.accept().map_err(|error| error.to_string())?;
        let request = read_http_headers(&mut stream)?;
        if !request.starts_with("GET /hello HTTP/1.1\r\n") {
            return Err(format!("unexpected request: {request}"));
        }
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello",
            )
            .map_err(|error| error.to_string())?;
        stream.flush().map_err(|error| error.to_string())?;
        Ok(())
    });
    let source = NODE_HTTP_GET_APP.replace("__PORT__", &port.to_string());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "status=200|body=hello|done=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("http response did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .map_err(|error| format!("http server panicked: {error:?}"))??;
    Ok(())
}

const NODE_HTTP_UPGRADE_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";

export default async function main(app) {
  let upgraded = false;
  let headText = "";
  let received = "";
  let failure = "";
  const req = http.request({
    host: "127.0.0.1",
    port: __PORT__,
    path: "/ws",
    headers: { Connection: "Upgrade", Upgrade: "websocket" },
  });
  req.on("upgrade", (res, socket, head) => {
    upgraded = true;
    headText = Buffer.from(head).toString();
    socket.on("data", (chunk) => {
      received += Buffer.from(chunk).toString();
    });
    socket.write("ping");
  });
  req.on("error", (error) => {
    failure = error.message;
  });
  req.end();
  await app.openWindow({}, () =>
    div().child(
      "upgraded=" + upgraded + "|head=" + headText + "|received=" + received + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn node_http_upgrade_hands_over_the_socket_and_head_bytes() -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut stream, _) = listener.accept().map_err(|error| error.to_string())?;
        let request = read_http_headers(&mut stream)?;
        if !request.starts_with("GET /ws HTTP/1.1\r\n") {
            return Err(format!("unexpected request: {request}"));
        }
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\nhead")
            .map_err(|error| error.to_string())?;
        stream.flush().map_err(|error| error.to_string())?;
        let mut ping = [0u8; 4];
        stream.read_exact(&mut ping).map_err(|error| error.to_string())?;
        if &ping != b"ping" {
            return Err(format!("unexpected upgrade payload: {ping:?}"));
        }
        stream.write_all(b"pong").map_err(|error| error.to_string())?;
        stream.flush().map_err(|error| error.to_string())?;
        Ok(())
    });
    let source = NODE_HTTP_UPGRADE_APP.replace("__PORT__", &port.to_string());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "upgraded=true|head=head|received=pong|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("http upgrade did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .map_err(|error| format!("upgrade server panicked: {error:?}"))??;
    Ok(())
}

const NODE_NET_BACKPRESSURE_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import net from "node:net";

export default async function main(app) {
  let ok = null;
  let drained = false;
  let received = 0;
  const socket = net.connect({ host: "127.0.0.1", port: __PORT__ });
  socket.on("drain", () => {
    drained = true;
  });
  socket.on("connect", () => {
    ok = socket.write("x".repeat(20000));
  });
  socket.on("data", (chunk) => {
    received += Buffer.from(chunk).length;
  });
  await app.openWindow({}, () =>
    div().child("ok=" + ok + "|drained=" + drained + "|received=" + received),
  );
}
"#;

#[test]
fn node_net_write_reports_backpressure_and_emits_drain() -> Result<(), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    let server = std::thread::spawn(move || -> Result<(), String> {
        let (mut stream, _) = listener.accept().map_err(|error| error.to_string())?;
        let mut payload = vec![0u8; 20_000];
        stream.read_exact(&mut payload).map_err(|error| error.to_string())?;
        stream.write_all(&payload).map_err(|error| error.to_string())?;
        stream.flush().map_err(|error| error.to_string())?;
        Ok(())
    });
    let source = NODE_NET_BACKPRESSURE_APP.replace("__PORT__", &port.to_string());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "ok=false|drained=true|received=20000" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("backpressure did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    server
        .join()
        .map_err(|error| format!("echo server panicked: {error:?}"))??;
    Ok(())
}

const NODE_NET_SERVER_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import net from "node:net";

export default async function main(app) {
  let listening = false;
  let hasPort = false;
  let received = "";
  let serverClosed = false;
  let clientClosed = false;
  let failure = "";

  const server = net.createServer((socket) => {
    socket.on("data", (chunk) => {
      socket.write(chunk);
    });
    socket.on("error", (error) => {
      failure += "server:" + error.message;
    });
  });
  server.on("error", (error) => {
    failure += "listen:" + error.message;
  });
  server.on("listening", () => {
    listening = true;
    const port = server.address().port;
    hasPort = Number.isInteger(port) && port > 0;
    const client = net.connect({ host: "127.0.0.1", port }, () => {
      client.write("ping");
    });
    client.on("data", (chunk) => {
      received += Buffer.from(chunk).toString();
      client.end();
    });
    client.on("close", () => {
      clientClosed = true;
      server.close();
    });
    client.on("error", (error) => {
      failure += "client:" + error.message;
    });
  });
  server.on("close", () => {
    serverClosed = true;
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "listening=" + listening + "|port=" + hasPort + "|received=" + received +
        "|serverClosed=" + serverClosed + "|clientClosed=" + clientClosed + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn node_net_server_accepts_and_echoes_connections() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_NET_SERVER_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "listening=true|port=true|received=ping|serverClosed=true|clientClosed=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("net server did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_HTTP_SERVER_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";

export default async function main(app) {
  let status = 0;
  let body = "";
  let upgraded = false;
  let echoed = "";
  let closed = false;
  let failure = "";

  const server = http.createServer((req, res) => {
    if (req.url === "/hello") {
      const payload = "hi " + req.method;
      res.writeHead(200, {
        "Content-Type": "text/plain",
        "Content-Length": payload.length,
      });
      res.end(payload);
      return;
    }
    const text = http.STATUS_CODES[426];
    res.writeHead(426, { "Content-Length": text.length, "Content-Type": "text/plain" });
    res.end(text);
  });
  server.on("upgrade", (req, socket, head) => {
    void head;
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
    );
    socket.on("data", (chunk) => {
      socket.write(chunk);
    });
  });
  server.on("error", (error) => {
    failure += "listen:" + error.message;
  });
  server.on("close", () => {
    closed = true;
  });
  server.on("listening", () => {
    const port = server.address().port;
    const req = http.get({ host: "127.0.0.1", port, path: "/hello" }, (res) => {
      status = res.statusCode;
      res.on("data", (chunk) => {
        body += Buffer.from(chunk).toString();
      });
      res.on("end", () => {
        const up = http.request({
          host: "127.0.0.1",
          port,
          path: "/ws",
          headers: { Connection: "Upgrade", Upgrade: "websocket" },
        });
        up.on("upgrade", (response, socket, head) => {
          upgraded = response.statusCode === 101 && Buffer.from(head).toString() === "";
          socket.on("data", (chunk) => {
            echoed += Buffer.from(chunk).toString();
            if (echoed === "ping") {
              socket.end();
              server.close();
            }
          });
          socket.write("ping");
        });
        up.on("error", (error) => {
          failure += "up:" + error.message;
        });
        up.end();
      });
    });
    req.on("error", (error) => {
      failure += "get:" + error.message;
    });
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "status=" + status + "|body=" + body + "|upgraded=" + upgraded +
        "|echoed=" + echoed + "|closed=" + closed + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn node_http_server_answers_requests_and_upgrades() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_HTTP_SERVER_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "status=200|body=hi GET|upgraded=true|echoed=ping|closed=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("http server did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_HTTP_CLIENT_STREAM_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";
import { Duplex } from "node:stream";

export default async function main(app) {
  const writes = [];
  let status = 0;
  let body = "";
  let done = false;
  let failure = "";
  const socket = new Duplex({
    read() {},
    write(chunk, encoding, callback) {
      writes.push(Buffer.from(chunk));
      callback();
    },
  });
  socket._connected = true;
  socket._connecting = false;
  const req = http.request(
    {
      host: "example.test",
      port: 80,
      path: "/upload",
      method: "POST",
      createConnection: () => socket,
    },
    (res) => {
      status = res.statusCode;
      res.on("data", (chunk) => {
        body += Buffer.from(chunk).toString();
      });
      res.on("end", () => {
        done = true;
      });
    },
  );
  req.on("error", (error) => {
    failure = error.message;
  });
  req.write("first");
  const streamed = Buffer.concat(writes).toString("latin1");
  const headEnd = streamed.indexOf("\r\n\r\n");
  const head = headEnd === -1 ? streamed : streamed.slice(0, headEnd);
  const early = headEnd === -1 ? "" : streamed.slice(headEnd + 4);
  req.write("second");
  req.end();
  const all = Buffer.concat(writes).toString("latin1");
  const bodyStart = all.indexOf("\r\n\r\n");
  const finalBody = bodyStart === -1 ? "" : all.slice(bodyStart + 4);
  socket.push(Buffer.from("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok"));
  await app.openWindow({}, () =>
    div().child(
      "chunked=" + /transfer-encoding: chunked/i.test(head) +
        "|noLength=" + !/content-length/i.test(head) +
        "|early=" + (early === "5\r\nfirst\r\n") +
        "|final=" + (finalBody === "5\r\nfirst\r\n6\r\nsecond\r\n0\r\n\r\n") +
        "|status=" + status + "|body=" + body + "|done=" + done + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn node_http_request_streams_chunks_before_end() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js").add_source("src/main.js", NODE_HTTP_CLIENT_STREAM_APP);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "chunked=true|noLength=true|early=true|final=true|status=200|body=ok|done=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("http streamed request did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_HTTP_STREAM_BODY_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";

export default async function main(app) {
  let serverFraming = "";
  let noLength = false;
  let serverBody = "";
  let clientBody = "";
  let lengthHeader = "";
  let serverFixed = "";
  let clientFixed = "";
  let closed = false;
  let failure = "";
  let state = "";

  const server = http.createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => {
      body += Buffer.from(chunk).toString();
    });
    req.on("end", () => {
      if (req.url === "/chunked") {
        serverFraming = String(req.headers["transfer-encoding"] || "");
        noLength = req.headers["content-length"] === undefined;
        serverBody = body;
      } else {
        lengthHeader = String(req.headers["content-length"] || "");
        serverFixed = body;
      }
      res.writeHead(200, { "Content-Type": "text/plain", "Content-Length": String(body.length) });
      res.end(body);
    });
  });
  server.on("error", (error) => {
    failure += "listen:" + error.message;
  });
  server.on("close", () => {
    closed = true;
  });
  const startFixed = (port) => {
    const sized = http.request(
      {
        host: "127.0.0.1",
        port,
        path: "/sized",
        method: "POST",
        headers: { "Content-Length": 4 },
      },
      (res) => {
        res.on("data", (chunk) => {
          clientFixed += Buffer.from(chunk).toString();
        });
        res.on("end", () => {
          state =
            "chunked=" + serverFraming +
            "|noLength=" + noLength +
            "|serverBody=" + serverBody +
            "|clientBody=" + clientBody +
            "|length=" + lengthHeader +
            "|serverFixed=" + serverFixed +
            "|clientFixed=" + clientFixed +
            "|error=" + failure;
          server.close();
        });
      },
    );
    sized.on("error", (error) => {
      failure += "sized:" + error.message;
    });
    sized.write("ab");
    sized.write("cd");
    sized.end();
  };
  server.on("listening", () => {
    const port = server.address().port;
    const streamed = http.request(
      { host: "127.0.0.1", port, path: "/chunked", method: "POST" },
      (res) => {
        res.on("data", (chunk) => {
          clientBody += Buffer.from(chunk).toString();
        });
        res.on("end", () => {
          startFixed(port);
        });
      },
    );
    streamed.on("error", (error) => {
      failure += "chunked:" + error.message;
    });
    streamed.write("hello ");
    streamed.write("world");
    streamed.end();
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () => div().child(state + "|closed=" + closed));
}
"#;

#[test]
fn node_http_streams_chunked_request_bodies_to_server() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_HTTP_STREAM_BODY_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current
            == "chunked=chunked|noLength=true|serverBody=hello world|clientBody=hello world|length=4|serverFixed=abcd|clientFixed=abcd|error=|closed=true"
        {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("http stream body did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_WEBSOCKET_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";
import { createHash } from "node:crypto";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

function serverFrame(opcode, payload) {
  const bytes = Buffer.from(payload);
  const length = bytes.length;
  if (length < 126) {
    return Buffer.concat([Buffer.from([0x80 | opcode, length]), bytes]);
  }
  const head = Buffer.alloc(4);
  head[0] = 0x80 | opcode;
  head[1] = 126;
  head[2] = (length >> 8) & 0xff;
  head[3] = length & 0xff;
  return Buffer.concat([head, bytes]);
}

export default async function main(app) {
  const state = {
    opened: false,
    protocol: "",
    early: "",
    messages: "",
    long: 0,
    binary: "",
    pong: "",
    ready: -1,
    close: "",
    closed: false,
    errors: "",
    deniedError: false,
    denied: "",
    serverClosed: false,
    failure: "",
  };
  const server = http.createServer((req, res) => {
    res.writeHead(404, { "Content-Length": 0 });
    res.end();
  });
  server.on("close", () => {
    state.serverClosed = true;
  });
  server.on("error", (error) => {
    state.failure += "listen:" + error.message;
  });
  server.on("upgrade", (req, socket, head) => {
    if (req.url !== "/chat") {
      socket.destroy();
      return;
    }
    const key = String(req.headers["sec-websocket-key"] || "");
    const accept = createHash("sha1").update(key + GUID).digest("base64");
    const protocol = String(req.headers["sec-websocket-protocol"] || "");
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\n" +
        "Upgrade: websocket\r\n" +
        "Connection: Upgrade\r\n" +
        "Sec-WebSocket-Accept: " + accept + "\r\n" +
        "Sec-WebSocket-Protocol: " + protocol + "\r\n\r\n",
    );
    let buffer = Buffer.from(head || []);
    const sendFrame = (opcode, payload) => socket.write(serverFrame(opcode, payload));
    const handle = (opcode, payload) => {
      if (opcode === 1) {
        const text = payload.toString();
        if (text === "hello") {
          sendFrame(1, Buffer.from("echo:hello"));
          sendFrame(2, Buffer.from([1, 2, 3]));
          sendFrame(9, Buffer.from("hb"));
        } else if (text.length > 100) {
          state.long = text.length;
        } else {
          state.messages += text + ";";
        }
      } else if (opcode === 10) {
        state.pong = payload.toString();
        sendFrame(1, Buffer.from("done"));
      } else if (opcode === 8) {
        sendFrame(8, payload);
        socket.end();
      } else if (opcode === 9) {
        sendFrame(10, payload);
      }
    };
    const drain = () => {
      while (buffer.length >= 2) {
        const first = buffer[0];
        const second = buffer[1];
        const opcode = first & 0x0f;
        const masked = (second & 0x80) !== 0;
        let length = second & 0x7f;
        let offset = 2;
        if (length === 126) {
          if (buffer.length < 4) return;
          length = (buffer[2] << 8) | buffer[3];
          offset = 4;
        } else if (length === 127) {
          if (buffer.length < 10) return;
          length = buffer[6] * 0x1000000 + (buffer[7] << 16) + (buffer[8] << 8) + buffer[9];
          offset = 10;
        }
        let mask = null;
        if (masked) {
          if (buffer.length < offset + 4) return;
          mask = [buffer[offset], buffer[offset + 1], buffer[offset + 2], buffer[offset + 3]];
          offset += 4;
        }
        if (buffer.length < offset + length) return;
        const payload = Buffer.alloc(length);
        for (let index = 0; index < length; index++) {
          const value = buffer[offset + index];
          payload[index] = masked ? value ^ mask[index & 3] : value;
        }
        buffer = buffer.subarray(offset + length);
        handle(opcode, payload);
      }
    };
    socket.on("data", (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      drain();
    });
    drain();
  });
  const openDenied = (port) => {
    const denied = new WebSocket("ws://127.0.0.1:" + port + "/denied");
    denied.onerror = () => {
      state.deniedError = true;
    };
    denied.onclose = (event) => {
      state.denied = event.code + ":" + event.wasClean;
      server.close();
    };
  };
  server.on("listening", () => {
    const port = server.address().port;
    const ws = new WebSocket("ws://127.0.0.1:" + port + "/chat", ["chat"]);
    ws.binaryType = "arraybuffer";
    try {
      ws.send("early");
    } catch (error) {
      state.early = error.name;
    }
    ws.onopen = () => {
      state.opened = true;
      state.protocol = ws.protocol;
      ws.send("hello");
      ws.send("x".repeat(300));
    };
    ws.onerror = () => {
      state.errors += "e";
    };
    ws.onmessage = (event) => {
      if (typeof event.data === "string") {
        state.messages += event.data + ";";
        if (event.data === "done") {
          ws.close(1000, "bye");
        }
      } else {
        state.binary = Array.from(new Uint8Array(event.data)).join(",");
      }
    };
    ws.onclose = (event) => {
      state.closed = true;
      state.close = event.code + ":" + event.reason + ":" + event.wasClean;
      state.ready = ws.readyState;
      openDenied(port);
    };
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "opened=" + state.opened +
        "|protocol=" + state.protocol +
        "|early=" + state.early +
        "|messages=" + state.messages +
        "|binary=" + state.binary +
        "|long=" + state.long +
        "|pong=" + state.pong +
        "|ready=" + state.ready +
        "|close=" + state.close +
        "|closed=" + state.closed +
        "|errors=" + state.errors +
        "|deniedError=" + state.deniedError +
        "|denied=" + state.denied +
        "|serverClosed=" + state.serverClosed +
        "|failure=" + state.failure,
    ),
  );
}
"#;

#[test]
fn node_websocket_client_round_trip() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_WEBSOCKET_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let expected = "opened=true|protocol=chat|early=InvalidStateError|messages=echo:hello;done;|binary=1,2,3|long=300|pong=hb|ready=3|close=1000:bye:true|closed=true|errors=|deniedError=true|denied=1006:false|serverClosed=true|failure=";
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == expected {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("websocket client did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_EVENTSOURCE_APP: &str = r#"
import { div } from "korvid";
import http from "node:http";

export default async function main(app) {
  const state = {
    opened: false,
    first: "",
    custom: "",
    ready: -1,
    closed: false,
    deniedErrors: 0,
    deniedMessage: false,
    deniedReady: -1,
    badScheme: "",
    serverClosed: false,
    failure: "",
  };
  const server = http.createServer((req, res) => {
    if (req.url === "/events") {
      res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-cache" });
      res.write(": comment\nretry: 25\nid: 42\ndata: first\n\nevent: custom\ndata: sec");
      setTimeout(() => {
        res.write("ond\n\n");
      }, 20);
      return;
    }
    res.writeHead(404, { "Content-Type": "text/plain", "Content-Length": 4 });
    res.end("nope");
  });
  server.on("close", () => {
    state.serverClosed = true;
  });
  server.on("error", (error) => {
    state.failure += "listen:" + error.message;
  });
  try {
    new EventSource("ftp://example.com/events");
  } catch (error) {
    state.badScheme = error.name;
  }
  server.on("listening", () => {
    const port = server.address().port;
    const es = new EventSource("http://127.0.0.1:" + port + "/events");
    es.onopen = () => {
      state.opened = true;
    };
    es.onmessage = (event) => {
      state.first = event.data + ":" + event.lastEventId;
    };
    es.addEventListener("custom", (event) => {
      state.custom = event.data + ":" + event.lastEventId;
      state.ready = es.readyState;
      es.close();
      state.closed = es.readyState === EventSource.CLOSED;
      const denied = new EventSource("http://127.0.0.1:" + port + "/deny");
      denied.onerror = () => {
        state.deniedErrors += 1;
      };
      denied.onmessage = () => {
        state.deniedMessage = true;
      };
      // Wait on the observable state rather than a fixed delay: under
      // parallel test load a 50ms timer can fire before the 404 response is
      // pumped, which made this test flake. The deadline still fails the test
      // (deniedReady stays CONNECTING) if a terminal error never arrives.
      const denyDeadline = Date.now() + 1000;
      const settleDenied = () => {
        if (denied.readyState !== EventSource.CLOSED && Date.now() < denyDeadline) {
          setTimeout(settleDenied, 5);
          return;
        }
        state.deniedReady = denied.readyState;
        denied.close();
        server.close();
      };
      settleDenied();
    });
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "opened=" + state.opened +
        "|first=" + state.first +
        "|custom=" + state.custom +
        "|ready=" + state.ready +
        "|closed=" + state.closed +
        "|deniedErrors=" + state.deniedErrors +
        "|deniedMessage=" + state.deniedMessage +
        "|deniedReady=" + state.deniedReady +
        "|badScheme=" + state.badScheme +
        "|serverClosed=" + state.serverClosed +
        "|failure=" + state.failure,
    ),
  );
}
"#;

#[test]
fn node_eventsource_streams_server_events() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_EVENTSOURCE_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let expected = "opened=true|first=first:42|custom=second:42|ready=1|closed=true|deniedErrors=1|deniedMessage=false|deniedReady=2|badScheme=SyntaxError|serverClosed=true|failure=";
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == expected {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("eventsource did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_HTTP_AGENT_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import http from "node:http";

export default async function main(app) {
  const state = {
    connections: 0,
    requests: 0,
    sequential: "",
    concurrent: "",
    connectionsAtEnd: 0,
    order: "",
    closed: false,
    failure: "",
  };
  const server = http.createServer((req, res) => {
    state.requests += 1;
    state.order += req.url + ":" + state.connections + ";";
    const payload = req.url;
    res.writeHead(200, { "Content-Type": "text/plain", "Content-Length": payload.length });
    res.end(payload);
  });
  server.on("connection", () => {
    state.connections += 1;
  });
  server.on("close", () => {
    state.closed = true;
  });
  server.on("error", (error) => {
    state.failure += "listen:" + error.message;
  });
  server.on("listening", () => {
    const port = server.address().port;
    const agent = new http.Agent({ keepAlive: true, maxSockets: 1 });
    const send = (path, done) => {
      const req = http.request({ host: "127.0.0.1", port, path, agent }, (res) => {
        let body = "";
        res.on("data", (chunk) => {
          body += Buffer.from(chunk).toString();
        });
        res.on("end", () => {
          done(body);
        });
      });
      req.on("error", (error) => {
        state.failure += path + ":" + error.message;
        done("error");
      });
      req.end();
    };
    send("/a", (first) => {
      state.sequential += first;
      send("/b", (second) => {
        state.sequential += second;
        send("/c", (third) => {
          state.sequential += third;
          const results = [];
          const collect = (value) => {
            results.push(value);
            if (results.length === 2) {
              state.concurrent = results.slice().sort().join(",");
              state.connectionsAtEnd = state.connections;
              agent.destroy();
              server.close();
            }
          };
          send("/d", collect);
          send("/e", collect);
        });
      });
    });
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "connections=" + state.connections +
        "|requests=" + state.requests +
        "|sequential=" + state.sequential +
        "|concurrent=" + state.concurrent +
        "|connectionsAtEnd=" + state.connectionsAtEnd +
        "|order=" + state.order +
        "|closed=" + state.closed +
        "|failure=" + state.failure,
    ),
  );
}
"#;

#[test]
fn node_http_agent_pools_keep_alive_connections() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_HTTP_AGENT_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    let expected = "connections=1|requests=5|sequential=/a/b/c|concurrent=/d,/e|connectionsAtEnd=1|order=/a:1;/b:1;/c:1;/d:1;/e:1;|closed=true|failure=";
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == expected {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("http agent did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const TLS_CLIENT_CERT: &[u8] = include_bytes!("fixtures/tls-client-cert.der");
const TLS_CLIENT_KEY: &[u8] = include_bytes!("fixtures/tls-client-key.der");

fn pem_block(label: &str, der: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

const NODE_HTTPS_SERVER_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import https from "node:https";

export default async function main(app) {
  let status = 0;
  let body = "";
  let upgraded = false;
  let echoed = "";
  let closed = false;
  let failure = "";
  const server = https.createServer({ cert: __CERT__, key: __KEY__ }, (req, res) => {
    const text = "secure " + req.method + " " + req.url;
    res.writeHead(200, { "Content-Type": "text/plain", "Content-Length": text.length });
    res.end(text);
  });
  server.on("upgrade", (req, socket, head) => {
    void req;
    void head;
    socket.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n",
    );
    socket.on("data", (chunk) => {
      socket.write(chunk);
    });
  });
  server.on("error", (error) => {
    failure += "listen:" + error.message;
  });
  server.on("close", () => {
    closed = true;
  });
  server.on("listening", () => {
    const port = server.address().port;
    const req = https.get(
      { host: "127.0.0.1", port, path: "/tls", rejectUnauthorized: false },
      (res) => {
        status = res.statusCode;
        res.on("data", (chunk) => {
          body += Buffer.from(chunk).toString();
        });
        res.on("end", () => {
          const up = https.request({
            host: "127.0.0.1",
            port,
            path: "/wss",
            rejectUnauthorized: false,
            headers: { Connection: "Upgrade", Upgrade: "websocket" },
          });
          up.on("upgrade", (response, socket, head) => {
            upgraded = response.statusCode === 101 && Buffer.from(head).toString() === "";
            socket.on("data", (chunk) => {
              echoed += Buffer.from(chunk).toString();
              if (echoed === "ping") {
                socket.end();
                server.close();
              }
            });
            socket.write("ping");
          });
          up.on("error", (error) => {
            failure += "up:" + error.message;
          });
          up.end();
        });
      },
    );
    req.on("error", (error) => {
      failure += "get:" + error.message;
    });
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "status=" + status + "|body=" + body + "|upgraded=" + upgraded +
        "|echoed=" + echoed + "|closed=" + closed + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn node_https_server_answers_requests_and_upgrades() -> Result<(), String> {
    let cert = serde_json::to_string(&pem_block("CERTIFICATE", TLS_CERT)).map_err(|error| error.to_string())?;
    let key = serde_json::to_string(&pem_block("PRIVATE KEY", TLS_KEY)).map_err(|error| error.to_string())?;
    let source = NODE_HTTPS_SERVER_APP
        .replace("__CERT__", &cert)
        .replace("__KEY__", &key);
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "status=200|body=secure GET /tls|upgraded=true|echoed=ping|closed=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("https server did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const NODE_MTLS_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import https from "node:https";

export default async function main(app) {
  let status = 0;
  let body = "";
  let rejected = false;
  let failure = "";
  const cert = __CERT__;
  const key = __KEY__;
  const clientCert = __CLIENT_CERT__;
  const clientKey = __CLIENT_KEY__;
  const server = https.createServer({ cert, key, ca: cert, requestCert: true }, (req, res) => {
    const text = "authorized=" + req.socket.authorized + "|encrypted=" + req.socket.encrypted;
    res.writeHead(200, { "Content-Type": "text/plain", "Content-Length": text.length });
    res.end(text);
  });
  server.on("error", (error) => {
    failure += "listen:" + error.message;
  });
  server.on("listening", () => {
    const port = server.address().port;
    const req = https.get(
      { host: "127.0.0.1", port, path: "/mtls", rejectUnauthorized: false, cert: clientCert, key: clientKey },
      (res) => {
        status = res.statusCode;
        res.on("data", (chunk) => {
          body += Buffer.from(chunk).toString();
        });
        res.on("end", () => {
          const bad = https.get(
            { host: "127.0.0.1", port, path: "/mtls", rejectUnauthorized: false },
            () => {
              failure += "unexpected-response";
            },
          );
          bad.on("error", () => {
            rejected = true;
            server.close();
          });
        });
      },
    );
    req.on("error", (error) => {
      failure += "get:" + error.message;
    });
  });
  server.listen(0, "127.0.0.1");

  await app.openWindow({}, () =>
    div().child(
      "status=" + status + "|body=" + body + "|rejected=" + rejected + "|error=" + failure,
    ),
  );
}
"#;

#[test]
fn node_https_server_requires_a_client_certificate_when_configured() -> Result<(), String> {
    let cert = serde_json::to_string(&pem_block("CERTIFICATE", TLS_CERT)).map_err(|error| error.to_string())?;
    let key = serde_json::to_string(&pem_block("PRIVATE KEY", TLS_KEY)).map_err(|error| error.to_string())?;
    let client_cert =
        serde_json::to_string(&pem_block("CERTIFICATE", TLS_CLIENT_CERT)).map_err(|error| error.to_string())?;
    let client_key =
        serde_json::to_string(&pem_block("PRIVATE KEY", TLS_CLIENT_KEY)).map_err(|error| error.to_string())?;
    let source = NODE_MTLS_APP
        .replace("__CERT__", &cert)
        .replace("__KEY__", &key)
        .replace("__CLIENT_CERT__", &client_cert)
        .replace("__CLIENT_KEY__", &client_key);
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", &source)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "status=200|body=authorized=true|encrypted=true|rejected=true|error=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("mtls server did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const FRAMES_APP: &str = r#"
import { div, useEffect, useState } from "korvid";

function Frames() {
  const [frames, setFrames] = useState([]);
  useEffect(() => {
    let cancelled = false;
    let count = 0;
    const tick = (timestamp) => {
      if (cancelled) return;
      count += 1;
      const label = typeof timestamp === "number" && timestamp >= 0 ? "ok" : "bad";
      setFrames((previous) => previous.concat(label));
      if (count < 2) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    const canceled = requestAnimationFrame(() => {
      setFrames((previous) => previous.concat("canceled"));
    });
    cancelAnimationFrame(canceled);
    return () => {
      cancelled = true;
    };
  }, []);
  return div().child("frames=" + frames.join(","));
}

export default async function main(app) {
  await app.openWindow({}, Frames);
}
"#;

#[test]
fn animation_frames_run_before_the_next_headless_render() -> Result<(), String> {
    let app = launch(FRAMES_APP).map_err(|error| error.to_string())?;
    let first = parse(&app.render(1)?);
    assert_eq!(texts(&first), vec!["frames="], "unexpected first frame: {first}");
    let second = parse(&app.render(1)?);
    assert_eq!(texts(&second), vec!["frames=ok"], "unexpected second frame: {second}");
    let third = parse(&app.render(1)?);
    assert_eq!(texts(&third), vec!["frames=ok,ok"], "unexpected third frame: {third}");
    let fourth = parse(&app.render(1)?);
    assert_eq!(
        texts(&fourth),
        vec!["frames=ok,ok"],
        "unexpected fourth frame: {fourth}"
    );
    Ok(())
}

const CAPABILITIES_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  await app.openWindow({}, () =>
    div()
      .child("argv=" + process.argv.join(","))
      .child("fs=" + typeof fs),
  );
}
"#;

const STORAGE_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  await app.openWindow({}, () => {
    let local = null;
    let session = null;
    let error = "";
    try {
      local = localStorage.getItem("count");
      session = sessionStorage.getItem("tab");
      if (local === null) {
        localStorage.setItem("count", "1");
      }
      sessionStorage.setItem("tab", "kept");
      const stored = localStorage.getItem("count");
      const tab = sessionStorage.getItem("tab");
      return div()
        .child("types=" + typeof Storage + "," + typeof localStorage + "," + typeof sessionStorage)
        .child("initialLocal=" + local)
        .child("initialSession=" + session)
        .child("local=" + stored)
        .child("session=" + tab);
    } catch (caught) {
      error = caught.message;
      return div()
        .child("types=" + typeof Storage + "," + typeof localStorage + "," + typeof sessionStorage)
        .child("error=" + error);
    }
  });
}
"#;

#[test]
fn storage_capability_gates_and_persists_web_storage() -> Result<(), String> {
    let disabled = Bundle::new("src/main.js").add_source("src/main.js", STORAGE_APP);
    let app = Headless::launch(&disabled).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    let disabled_texts = texts(&tree);
    assert_eq!(disabled_texts[0], "types=function,object,object");
    assert!(
        disabled_texts
            .iter()
            .any(|text| text.contains("localStorage is disabled")),
        "unexpected disabled tree: {tree}"
    );

    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let capability = StorageCapability::Persistent(dir.path().to_path_buf());
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", STORAGE_APP)
        .with_storage(capability);
    let first = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let first = texts(&parse(&first.render(1)?));
    assert_eq!(
        first,
        vec![
            "types=function,object,object",
            "initialLocal=null",
            "initialSession=null",
            "local=1",
            "session=kept",
        ]
    );
    let second = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let second = texts(&parse(&second.render(1)?));
    assert_eq!(
        second,
        vec![
            "types=function,object,object",
            "initialLocal=1",
            "initialSession=null",
            "local=1",
            "session=kept",
        ]
    );
    let stored = std::fs::read_to_string(dir.path().join("storage.json"))
        .map_err(|error| format!("read storage file: {error}"))?;
    assert!(stored.contains("\"count\""), "unexpected storage file: {stored}");
    Ok(())
}

struct FakeNet {
    requests: Mutex<Vec<NetRequest>>,
    responses: Mutex<VecDeque<Result<NetResponse, NetError>>>,
}

impl FakeNet {
    fn new(responses: Vec<Result<NetResponse, NetError>>) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            responses: Mutex::new(responses.into()),
        })
    }

    fn recorded(&self) -> Vec<NetRequest> {
        match self.requests.lock() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }
}

impl NetTransport for FakeNet {
    fn send(&self, request: NetRequest) -> Result<NetResponse, NetError> {
        match self.requests.lock() {
            Ok(mut guard) => guard.push(request),
            Err(poisoned) => poisoned.into_inner().push(request),
        }
        let next = match self.responses.lock() {
            Ok(mut guard) => guard.pop_front(),
            Err(poisoned) => poisoned.into_inner().pop_front(),
        };
        next.unwrap_or_else(|| {
            Ok(NetResponse {
                status: 200,
                status_text: "OK".to_owned(),
                headers: Vec::new(),
                body: Vec::new(),
            })
        })
    }
}

fn net_response(status: u16, headers: &[(&str, &str)], body: &str) -> Result<NetResponse, NetError> {
    Ok(NetResponse {
        status,
        status_text: "".to_owned(),
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        body: body.as_bytes().to_vec(),
    })
}

const FETCH_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  let summary = "";
  try {
    const response = await fetch("https://api.example.com/v1/items?q=1", {
      method: "POST",
      headers: { "X-Test": "value", "Content-Type": "application/json" },
      body: JSON.stringify({ hello: "world" }),
    });
    const text = await response.text();
    summary = [
      "status=" + response.status,
      "ok=" + response.ok,
      "url=" + response.url,
      "redirected=" + response.redirected,
      "answer=" + response.headers.get("x-answer"),
      "text=" + text,
    ].join("|");
  } catch (error) {
    summary = "error=" + error.name + ":" + error.message;
  }
  await app.openWindow({}, () => div().child(summary));
}
"#;

fn launch_with_net(source: &str, capability: NetCapability, net: Arc<FakeNet>) -> Result<Headless, String> {
    let mut host = HostBuilder::new();
    host.net_transport(net)?;
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", source)
        .with_net(capability);
    Headless::launch_with_host(&bundle, host).map_err(|error| error.to_string())
}

#[test]
fn fetch_round_trips_through_an_injected_transport() -> Result<(), String> {
    let net = FakeNet::new(vec![net_response(201, &[("x-answer", "42")], "pong")]);
    let app = launch_with_net(
        FETCH_APP,
        NetCapability::AllowList(vec!["api.example.com".to_owned()]),
        net.clone(),
    )?;
    let tree = parse(&app.render(1)?);
    assert_eq!(
        texts(&tree),
        vec!["status=201|ok=true|url=https://api.example.com/v1/items?q=1|redirected=false|answer=42|text=pong"]
    );
    let requests = net.recorded();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].url, "https://api.example.com/v1/items?q=1");
    assert!(
        requests[0].headers.contains(&("x-test".to_owned(), "value".to_owned())),
        "missing x-test header: {:?}",
        requests[0].headers
    );
    assert!(
        requests[0]
            .headers
            .contains(&("content-type".to_owned(), "application/json".to_owned())),
        "missing content-type header: {:?}",
        requests[0].headers
    );
    assert_eq!(requests[0].body, br#"{"hello":"world"}"#);
    Ok(())
}

#[test]
fn fetch_enforces_the_capability_and_redirects() -> Result<(), String> {
    let disabled_net = FakeNet::new(Vec::new());
    let app = launch_with_net(FETCH_APP, NetCapability::Disabled, disabled_net.clone())?;
    let tree = parse(&app.render(1)?);
    let summary = texts(&tree).join("");
    assert!(summary.starts_with("error=TypeError:"), "{summary}");
    assert!(summary.contains("network access is disabled"), "{summary}");
    assert!(disabled_net.recorded().is_empty());

    let denied_net = FakeNet::new(Vec::new());
    let app = launch_with_net(
        FETCH_APP,
        NetCapability::AllowList(vec!["other.example".to_owned()]),
        denied_net.clone(),
    )?;
    let tree = parse(&app.render(1)?);
    let summary = texts(&tree).join("");
    assert!(
        summary.contains("network access to `api.example.com` is not allowed"),
        "{summary}"
    );
    assert!(denied_net.recorded().is_empty());

    let redirect_net = FakeNet::new(vec![
        net_response(302, &[("location", "https://evil.example/next")], ""),
        net_response(200, &[], "should not be reached"),
    ]);
    let app = launch_with_net(
        FETCH_APP,
        NetCapability::AllowList(vec!["api.example.com".to_owned()]),
        redirect_net.clone(),
    )?;
    let tree = parse(&app.render(1)?);
    let summary = texts(&tree).join("");
    assert!(
        summary.contains("network access to `evil.example` is not allowed"),
        "{summary}"
    );
    assert_eq!(redirect_net.recorded().len(), 1);

    let allowed_net = FakeNet::new(vec![
        net_response(302, &[("location", "/moved")], ""),
        net_response(200, &[("x-answer", "42")], "done"),
    ]);
    let app = launch_with_net(
        FETCH_APP,
        NetCapability::AllowList(vec!["api.example.com".to_owned()]),
        allowed_net.clone(),
    )?;
    let tree = parse(&app.render(1)?);
    let summary = texts(&tree).join("");
    assert!(
        summary.contains("status=200")
            && summary.contains("url=https://api.example.com/moved")
            && summary.contains("redirected=true")
            && summary.contains("text=done"),
        "{summary}"
    );
    let requests = allowed_net.recorded();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].url, "https://api.example.com/moved");
    Ok(())
}

#[test]
fn fetch_reports_transport_failures_and_aborts() -> Result<(), String> {
    let failing_net = FakeNet::new(vec![Err(NetError::Timeout("timed out".to_owned()))]);
    let app = launch_with_net(
        FETCH_APP,
        NetCapability::AllowList(vec!["api.example.com".to_owned()]),
        failing_net,
    )?;
    let tree = parse(&app.render(1)?);
    let summary = texts(&tree).join("");
    assert!(summary.contains("error=TypeError:fetch failed: timed out"), "{summary}");

    let abort_app = r#"
import { div } from "korvid";

export default async function main(app) {
  let summary = "";
  const controller = new AbortController();
  controller.abort();
  try {
    await fetch("https://api.example.com/v1/items", { signal: controller.signal });
    summary = "resolved";
  } catch (error) {
    summary = "abort=" + error.name;
  }
  await app.openWindow({}, () => div().child(summary));
}
"#;
    let abort_net = FakeNet::new(Vec::new());
    let app = launch_with_net(
        abort_app,
        NetCapability::AllowList(vec!["api.example.com".to_owned()]),
        abort_net.clone(),
    )?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["abort=AbortError"]);
    assert!(abort_net.recorded().is_empty());
    Ok(())
}

#[test]
fn bundles_apply_capabilities_and_argv() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", CAPABILITIES_APP)
        .with_argv(vec!["demo".to_owned(), "--flag".to_owned()]);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["argv=demo,--flag", "fs=object"]);

    let disabled = Bundle::new("src/main.js")
        .add_source("src/main.js", CAPABILITIES_APP)
        .with_fs(FsCapability::Disabled)
        .with_argv(vec!["demo".to_owned()]);
    let app = Headless::launch(&disabled).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["argv=demo", "fs=undefined"]);

    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => return Err(format!("temp dir: {error}")),
    };
    let missing = dir.path().join("missing");
    let rooted = Bundle::new("src/main.js")
        .add_source("src/main.js", CAPABILITIES_APP)
        .with_fs(FsCapability::Rooted(missing.clone()));
    match Headless::launch(&rooted) {
        Ok(_) => return Err("a missing fs root must fail".to_owned()),
        Err(RunnerError::Capability(message)) => {
            assert!(message.contains("fs rooted at"), "{message}");
        }
        Err(other) => return Err(format!("expected a capability error, got {other}")),
    }

    if let Err(error) = std::fs::write(dir.path().join("note.txt"), "confined") {
        return Err(format!("write fixture: {error}"));
    }
    let rooted_app = r#"
import { div } from "korvid";

export default async function main(app) {
  await app.openWindow({}, () => div().child("note=" + fs.readFileSync("note.txt", "utf8")));
}
"#;
    let rooted = Bundle::new("src/main.js")
        .add_source("src/main.js", rooted_app)
        .with_fs(FsCapability::Rooted(dir.path().to_path_buf()));
    let app = Headless::launch(&rooted).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["note=confined"]);
    Ok(())
}

const NODE_FS_MUTATIONS_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import fs, { promises } from "node:fs";

export default async function main(app) {
  const ok = [];
  const binary = Buffer.from([0, 255, 1, 2, 128]);
  fs.writeFileSync("data.bin", binary);
  const readBack = fs.readFileSync("data.bin");
  ok.push(readBack.length === 5 && readBack[1] === 255 && readBack[4] === 128);
  fs.appendFileSync("data.bin", Buffer.from([7]));
  ok.push(fs.statSync("data.bin").size === 6);
  fs.writeFileSync("note.txt", "hello");
  fs.copyFileSync("note.txt", "copy.txt");
  fs.renameSync("copy.txt", "renamed.txt");
  ok.push(fs.readFileSync("renamed.txt", "utf8") === "hello");
  fs.mkdirSync("nested/a/b", { recursive: true });
  fs.writeFileSync("nested/a/b/deep.txt", "deep");
  const deepStats = fs.statSync("nested/a/b/deep.txt");
  ok.push(deepStats.isFile() && deepStats.mtimeMs > 0 && deepStats.size === 4);
  ok.push(fs.realpathSync("renamed.txt").endsWith("renamed.txt"));
  if (process.platform !== "win32") {
    fs.symlinkSync("note.txt", "link.txt");
    ok.push(fs.readlinkSync("link.txt") === "note.txt");
    ok.push(fs.lstatSync("link.txt").isSymbolicLink() === true);
    ok.push(fs.statSync("link.txt").isFile() === true);
  } else {
    ok.push(true, true, true);
  }
  fs.linkSync("note.txt", "hard.txt");
  ok.push(fs.readFileSync("hard.txt", "utf8") === "hello");
  fs.chmodSync("note.txt", 0o600);
  ok.push(process.platform === "win32" || (fs.statSync("note.txt").mode & 0o777) === 0o600);
  fs.rmSync("renamed.txt");
  ok.push(fs.existsSync("renamed.txt") === false);
  let missingCode = "";
  try {
    fs.unlinkSync("renamed.txt");
  } catch (error) {
    missingCode = error.code;
  }
  ok.push(missingCode === "ENOENT");
  fs.rmSync("nested", { recursive: true });
  ok.push(fs.existsSync("nested") === false);
  let escapeCode = "";
  try {
    fs.writeFileSync("../escape.txt", "nope");
  } catch (error) {
    escapeCode = error.code;
  }
  ok.push(escapeCode === "EACCES");
  await promises.appendFile("note.txt", "!");
  ok.push((await promises.readFile("note.txt", "utf8")) === "hello!");
  const mkdirError = await new Promise((resolvePromise) => {
    fs.mkdir("callback-dir", (error) => resolvePromise(error));
  });
  ok.push(mkdirError === null && fs.existsSync("callback-dir"));
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  await app.openWindow({}, () => div().child(failed.length === 0 ? "ok" : "failed:" + failed.join(",")));
}
"#;

#[test]
fn node_fs_supports_binary_writes_and_mutations() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_FS_MUTATIONS_APP)
        .with_fs(FsCapability::Rooted(dir.path().to_path_buf()));
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = parse(&app.render(1)?);
    assert_eq!(texts(&tree), vec!["ok"]);
    Ok(())
}

const NODE_READLINE_APP: &str = r#"
import { div } from "korvid";
import { PassThrough } from "node:stream";
import {
  Interface,
  clearLine,
  clearScreenDown,
  createInterface,
  cursorTo,
  moveCursor,
} from "node:readline";
import readlinePromises from "node:readline/promises";

function pipe() {
  const input = new PassThrough();
  const output = new PassThrough();
  let text = "";
  output.on("data", (chunk) => {
    text += chunk.toString();
  });
  return { input, output, text: () => text };
}

export default async function main(app) {
  const ok = [];
  let out = "pending";
  await app.openWindow({}, () => div().child(out));
  const first = pipe();
  const rl = createInterface({ input: first.input, output: first.output, prompt: "$ " });
  ok.push(rl instanceof Interface);
  const lines = [];
  rl.on("line", (line) => lines.push(line));
  let closed = false;
  rl.once("close", () => {
    closed = true;
  });
  first.input.write("alpha\r");
  first.input.write("\nbeta\n");
  first.input.write("gamma");
  first.input.end();
  await new Promise((resolve) => {
    if (closed) {
      resolve();
      return;
    }
    rl.once("close", resolve);
  });
  ok.push(lines.join(",") === "alpha,beta,gamma" && closed);
  const second = pipe();
  const rl2 = createInterface({ input: second.input, output: second.output, prompt: "> " });
  const answerPromise = rl2.question("name? ");
  second.input.write("zed\n");
  const answer = await answerPromise;
  ok.push(answer === "zed" && second.text().includes("name? "));
  const third = pipe();
  const rl3 = createInterface({ input: third.input, output: third.output });
  const callbackAnswer = await new Promise((resolve) => {
    rl3.question("cb? ", (value) => resolve(value));
    third.input.write("cb-answer\n");
  });
  ok.push(callbackAnswer === "cb-answer" && third.text().includes("cb? "));
  rl3.setPrompt("$ ");
  ok.push(rl3.getPrompt() === "$ ");
  rl3.prompt();
  rl3.write("typed\n");
  ok.push(third.text().endsWith("$ typed\n"));
  rl2.close();
  rl3.close();
  let closeCode = "";
  try {
    await rl2.question("late? ");
  } catch (error) {
    closeCode = error.code;
  }
  ok.push(closeCode === "ERR_USE_AFTER_CLOSE");
  const fourth = pipe();
  const rl4 = createInterface({ input: fourth.input });
  const iterator = rl4[Symbol.asyncIterator]();
  fourth.input.write("one\ntwo\n");
  fourth.input.end();
  const firstLine = await iterator.next();
  const secondLine = await iterator.next();
  const finished = await iterator.next();
  ok.push(firstLine.value === "one" && secondLine.value === "two" && finished.done === true);
  const fifth = pipe();
  const rl5 = readlinePromises.createInterface({ input: fifth.input, output: fifth.output });
  const promised = rl5.question("p? ");
  fifth.input.write("promised\n");
  ok.push((await promised) === "promised" && rl5 instanceof readlinePromises.Interface);
  rl5.close();
  const sixth = pipe();
  clearLine(sixth.output, 0);
  clearScreenDown(sixth.output);
  cursorTo(sixth.output, 2, 3);
  moveCursor(sixth.output, 2, -1);
  ok.push(
    sixth.text().includes("\x1b[2K") &&
      sixth.text().includes("\x1b[0J") &&
      sixth.text().includes("\x1b[4;3H") &&
      sixth.text().includes("\x1b[2C") &&
      sixth.text().includes("\x1b[1A"),
  );
  const seventh = pipe();
  const rl7 = createInterface({ input: seventh.input });
  const controller = new AbortController();
  const aborted = rl7.question("abort? ", { signal: controller.signal });
  controller.abort();
  let abortCode = "";
  try {
    await aborted;
  } catch (error) {
    abortCode = error.code;
  }
  ok.push(abortCode === "ABORT_ERR");
  rl7.close();
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  out = failed.length === 0 ? "ok" : "failed:" + failed.join(",");
}
"#;

#[test]
fn node_readline_reads_lines_and_answers_questions() -> Result<(), String> {
    let app = launch(NODE_READLINE_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "ok" {
            return Ok(());
        }
        if current.starts_with("failed:") {
            return Err(format!("readline checks failed: {current}"));
        }
        if Instant::now() > deadline {
            return Err(format!("readline test did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_FS_WATCH_APP: &str = r#"
import { div } from "korvid";
import fs from "node:fs";

export default async function main(app) {
  let out = "pending";
  let watcher = null;
  const events = [];
  watcher = fs.watch(".", (eventType, filename) => {
    events.push(eventType + ":" + filename);
    if (typeof filename === "string" && filename.endsWith("watched.txt")) {
      watcher.close();
      out = "ok:" + events.join(",");
    }
  });
  let missingCode = "";
  try {
    fs.watch("missing.txt");
  } catch (error) {
    missingCode = error.code;
  }
  await app.openWindow({}, () => div().child(missingCode === "ENOENT" ? out : "failed:" + missingCode));
  fs.writeFileSync("watched.txt", "one");
}
"#;

#[test]
fn node_fs_watch_delivers_change_events() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_FS_WATCH_APP)
        .with_fs(FsCapability::Rooted(dir.path().to_path_buf()));
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current.starts_with("ok:") && current.contains("watched.txt") {
            return Ok(());
        }
        if current.starts_with("failed:") {
            return Err(format!("fs.watch failed: {current}"));
        }
        if Instant::now() > deadline {
            return Err(format!("fs.watch did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const NODE_FS_HANDLES_APP: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import fs, { promises } from "node:fs";

export default async function main(app) {
  const ok = [];
  let out = "pending";
  await app.openWindow({}, () => div().child(out));
  try {
  const fd = fs.openSync("handles.txt", "w+");
  ok.push(typeof fd === "number");
  ok.push(fs.writeSync(fd, Buffer.from([1, 2, 3, 255])) === 4);
  ok.push(fs.fstatSync(fd).size === 4);
  const readBuffer = Buffer.alloc(4);
  const bytesRead = fs.readSync(fd, readBuffer, 0, 4, 0);
  ok.push(bytesRead === 4 && readBuffer[0] === 1 && readBuffer[3] === 255);
  fs.ftruncateSync(fd, 2);
  ok.push(fs.fstatSync(fd).size === 2);
  fs.closeSync(fd);
  let badCode = "";
  try {
    fs.closeSync(fd);
  } catch (error) {
    badCode = error.code;
  }
  ok.push(badCode === "EBADF");
  const appendFd = fs.openSync("handles.txt", "a");
  fs.writeSync(appendFd, "AB");
  fs.closeSync(appendFd);
  const raw = fs.readFileSync("handles.txt");
  ok.push(raw.length === 4 && raw[0] === 1 && raw[1] === 2 && raw[2] === 65 && raw[3] === 66);
  const handle = await promises.open("handle.txt", "w+");
  await handle.writeFile("payload");
  ok.push((await handle.stat()).size === 7);
  await handle.write(Buffer.from("XY"));
  await handle.close();
  const reader = await promises.open("handle.txt", "r");
  ok.push((await reader.readFile("utf8")) === "payloadXY");
  const buffer = Buffer.alloc(7);
  const result = await reader.read(buffer, 0, 7, 0);
  ok.push(result.bytesRead === 7 && buffer.toString() === "payload");
  await reader.close();
  let closedError = "";
  try {
    await reader.close();
  } catch (error) {
    closedError = error.code;
  }
  ok.push(closedError === "EBADF");
  const whole = await new Promise((resolve, reject) => {
    const stream = fs.createReadStream("handle.txt");
    let text = "";
    stream.on("error", reject);
    stream.on("data", (chunk) => {
      text += chunk.toString();
    });
    stream.on("end", () => resolve(text));
  });
  ok.push(whole === "payloadXY");
  fs.writeFileSync("range.txt", "abcdef");
  const ranged = await new Promise((resolve, reject) => {
    const stream = fs.createReadStream("range.txt", {
      start: 1,
      end: 3,
      highWaterMark: 2,
      encoding: "utf8",
    });
    let text = "";
    stream.on("error", reject);
    stream.on("data", (chunk) => {
      text += chunk;
    });
    stream.on("end", () => resolve(text));
  });
  ok.push(ranged === "bcd");
  const finishInfo = await new Promise((resolve, reject) => {
    const stream = fs.createWriteStream("stream.txt");
    let opened = false;
    stream.on("error", reject);
    stream.on("open", () => {
      opened = true;
    });
    stream.on("finish", () => resolve({ opened, bytes: stream.bytesWritten }));
    stream.write("hello ");
    stream.end("world");
  });
  ok.push(
    finishInfo.opened &&
      finishInfo.bytes === 11 &&
      fs.readFileSync("stream.txt", "utf8") === "hello world",
  );
  fs.writeFileSync("positioned.txt", "0123456789");
  await new Promise((resolve, reject) => {
    const stream = fs.createWriteStream("positioned.txt", { flags: "r+", start: 2 });
    stream.on("error", reject);
    stream.on("finish", resolve);
    stream.end("XX");
  });
  ok.push(fs.readFileSync("positioned.txt", "utf8") === "01XX456789");
  const failed = ok.map((value, index) => (value ? "" : String(index))).filter((value) => value !== "");
  out = failed.length === 0 ? "ok" : "failed:" + failed.join(",");
  } catch (error) {
    out = "failed:threw:" + (error && error.message ? error.message : String(error));
  }
}
"#;

#[test]
fn node_fs_handles_and_streams() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", NODE_FS_HANDLES_APP)
        .with_fs(FsCapability::Rooted(dir.path().to_path_buf()));
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "ok" {
            return Ok(());
        }
        if current.starts_with("failed:") {
            return Err(format!("fs handle checks failed: {current}"));
        }
        if Instant::now() > deadline {
            return Err(format!("fs handle test did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const ASSETS_APP: &str = include_str!("../../../examples/assets/src/main.js");

fn assets_bundle() -> Bundle {
    Bundle::new("src/main.js")
        .add_source("src/main.js", ASSETS_APP)
        .add_file(
            "assets/logo.png",
            FileKind::Bytes,
            include_bytes!("../../../examples/assets/assets/logo.png").to_vec(),
        )
        .add_file(
            "assets/icon.svg",
            FileKind::Text,
            include_str!("../../../examples/assets/assets/icon.svg")
                .as_bytes()
                .to_vec(),
        )
        .add_file(
            "assets/message.txt",
            FileKind::Text,
            include_str!("../../../examples/assets/assets/message.txt")
                .as_bytes()
                .to_vec(),
        )
}

#[test]
fn assets_example_renders_and_clicks_headlessly() -> Result<(), String> {
    let app = Headless::launch(&assets_bundle()).map_err(|error| error.to_string())?;
    assert_eq!(app.window_ids(), vec![1]);

    let tree = parse(&app.render(1)?);
    assert_eq!(tree["type"], "div");
    let children = tree["children"].as_array().ok_or("root has no children")?;
    assert_eq!(children.len(), 4, "unexpected children: {tree}");
    assert_eq!(children[0]["type"], "text");
    assert_eq!(children[0]["children"][0], "Korvid assets example");

    let row = children[1]["children"].as_array().ok_or("row has no children")?;
    assert_eq!(row.len(), 4, "unexpected row: {tree}");
    assert_eq!(row[0]["type"], "img");
    assert_eq!(row[0]["props"]["src"], "assets/logo.png");
    assert_eq!(row[0]["props"]["objectFit"], "contain");
    assert_eq!(row[1]["type"], "svg");
    assert_eq!(row[1]["props"]["path"], "assets/icon.svg");
    assert_eq!(row[2]["type"], "svg");
    assert_eq!(row[2]["props"]["path"], "icons/search.svg");
    assert_eq!(row[3]["type"], "text");
    let message = row[3]["children"][0].as_str().ok_or("message is not text")?;
    assert_eq!(message.trim(), "Loaded from the snapshot!");

    assert_eq!(children[2]["type"], "canvas");
    assert!(
        children[2]["props"]["paint"].as_u64().is_some(),
        "canvas paint id: {tree}"
    );
    assert_eq!(children[3]["id"], "toggle");
    assert_eq!(children[3]["children"][0], "Clicks: 0");

    let toggle = children[3]["events"]["click"]
        .as_u64()
        .ok_or("toggle has no click handler")?;
    app.click(1, toggle)?;
    let after = parse(&app.render(1)?);
    assert_eq!(after["children"][3]["children"][0], "Clicks: 1");
    Ok(())
}

const ASYNC_HOOKS_SOCKET_APP: &str = r#"
import { div } from "korvid";
import net from "node:net";
import { AsyncLocalStorage } from "node:async_hooks";

const als = new AsyncLocalStorage();
const errors = [];
let completed = 0;

function check(label, expected) {
  const value = als.getStore();
  if (value !== expected) {
    errors.push(label + ":" + value);
  }
  completed += 1;
}

export default async function main(app) {
  const server = net.createServer((socket) => {
    check("connection", "server");
    socket.on("data", (chunk) => {
      check("server-data", "server");
      socket.write(chunk);
    });
  });
  server.on("listening", () => {
    check("listening", "server");
    const port = server.address().port;
    als.run("client", () => {
      const client = net.connect({ host: "127.0.0.1", port });
      client.on("connect", () => {
        check("connect", "client");
        client.write("ping");
      });
      client.on("data", () => {
        check("client-data", "client");
        client.end();
        server.close();
      });
    });
  });
  als.run("server", () => {
    server.listen(0, "127.0.0.1");
  });
  await app.openWindow({}, () =>
    div().child("completed=" + completed + "|errors=" + errors.join(",")),
  );
}
"#;

#[test]
fn node_async_hooks_context_follows_socket_events() -> Result<(), String> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", ASYNC_HOOKS_SOCKET_APP)
        .with_net(NetCapability::Unrestricted);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "completed=5|errors=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("socket context did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

const ASYNC_HOOKS_APP: &str = r#"
import { div } from "korvid";
import { AsyncLocalStorage, AsyncResource } from "node:async_hooks";

const als = new AsyncLocalStorage();
const errors = [];
let completed = 0;

function check(label, expected) {
  const value = als.getStore();
  if (value !== expected) {
    errors.push(label + ":" + value);
  }
  completed += 1;
}

als.run("A", () => {
  check("sync", "A");
  Promise.resolve().then(() => check("promise", "A"));
  setTimeout(() => check("timer", "A"), 0);
  queueMicrotask(() => check("microtask", "A"));
  const resource = new AsyncResource("test");
  resource.runInAsyncScope(() => check("resource", "A"));
  als.run("B", () => {
    check("nested-sync", "B");
    Promise.resolve().then(() => check("nested-promise", "B"));
  });
  (async () => {
    await null;
    check("await", "A");
  })();
});

if (als.getStore() !== undefined) {
  errors.push("outside:" + als.getStore());
}

export default async function main(app) {
  await app.openWindow({}, () =>
    div().child("completed=" + completed + "|errors=" + errors.join(",")),
  );
}
"#;

#[test]
fn node_async_hooks_propagates_async_local_storage() -> Result<(), String> {
    let app = launch(ASYNC_HOOKS_APP).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == "completed=8|errors=" {
            break;
        }
        if Instant::now() > deadline {
            return Err(format!("async_hooks did not settle: {current}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}
