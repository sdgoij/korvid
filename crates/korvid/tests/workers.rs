//! Worker-thread headless tests: the main realm spawns worker threads running
//! the real host, prelude and node bridge, and the pumps exchange messages.

use std::time::{Duration, Instant};

use korvid::{Bundle, Headless, RunnerError};
use serde_json::Value;

/// Wall-clock ceiling for a test waiting on a real worker thread. The deadline
/// is a hang guard, not a performance assertion.
const WAIT_TIMEOUT: Duration = Duration::from_secs(20);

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

fn launch(main: &str, worker: &str) -> Result<Headless, RunnerError> {
    Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .add_source("src/worker.js", worker),
    )
}

fn launch_main(main: &str) -> Result<Headless, RunnerError> {
    Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", main))
}

fn wait_for(app: &Headless, expected: &str) -> Result<(), String> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if current == expected {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!(
                "worker test did not settle: got `{current}`, expected `{expected}`"
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

const ECHO_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  let exitCode = -1;
  const worker = new Worker("src/worker.js", { workerData: { hello: "world" } });
  worker.on("message", (message) => {
    out = message;
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  worker.on("exit", (code) => {
    exitCode = code;
  });
  worker.postMessage("ping");
  await app.openWindow({}, () => div().child("out=" + out + "|exit=" + exitCode));
}
"#;

const ECHO_WORKER: &str = r#"
import { isMainThread, parentPort, workerData } from "node:worker_threads";

parentPort.on("message", (message) => {
  parentPort.postMessage(
    "echo:" + message + "|data=" + workerData.hello + "|main=" + isMainThread,
  );
});
"#;

#[test]
fn worker_echoes_messages_with_worker_data() -> Result<(), String> {
    let app = launch(ECHO_MAIN, ECHO_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "out=echo:ping|data=world|main=false|exit=-1")
}

const ERROR_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("error", (error) => {
    out = (error.message.indexOf("worker boom") !== -1 ? "boom" : error.message);
  });
  worker.on("exit", (code) => {
    out = out + "|exit=" + code;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const ERROR_WORKER: &str = r#"
throw new Error("worker boom");
"#;

#[test]
fn worker_entry_errors_emit_error_and_exit_code_one() -> Result<(), String> {
    let app = launch(ERROR_MAIN, ERROR_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "boom|exit=1")
}

const NATURAL_EXIT_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("exit", (code) => {
    out = out + "|exit=" + code;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const NATURAL_EXIT_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.postMessage("done");
"#;

#[test]
fn worker_exits_with_code_zero_after_its_script_finishes() -> Result<(), String> {
    let app = launch(NATURAL_EXIT_MAIN, NATURAL_EXIT_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "done|exit=0")
}

const TERMINATE_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let ready = false;
  let exitCode = -1;
  let terminatedCode = -1;
  const worker = new Worker("./worker.js");
  worker.on("message", (message) => {
    if (message === "ready" && !ready) {
      ready = true;
      worker.terminate().then((code) => {
        terminatedCode = code;
      });
    }
  });
  worker.on("exit", (code) => {
    exitCode = code;
  });
  await app.openWindow({}, () =>
    div().child("ready=" + ready + "|exit=" + exitCode + "|terminated=" + terminatedCode),
  );
}
"#;

const TERMINATE_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.postMessage("ready");
parentPort.on("message", () => {});
"#;

#[test]
fn worker_terminate_resolves_with_exit_code() -> Result<(), String> {
    let app = launch(TERMINATE_MAIN, TERMINATE_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "ready=true|exit=1|terminated=1")
}

const CHANNEL_MAIN: &str = r#"
import { div } from "korvid";
import { MessageChannel, Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  const channel = new MessageChannel();
  channel.port1.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  await app.openWindow({}, () => div().child("out=" + out));
  worker.postMessage({ port: channel.port2 }, [channel.port2]);
  channel.port1.postMessage("ping");
}
"#;

const CHANNEL_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  const port = message.port;
  port.on("message", (value) => {
    port.postMessage("channel:" + value);
  });
});
"#;

#[test]
fn message_channel_ports_transfer_to_workers() -> Result<(), String> {
    let app = launch(CHANNEL_MAIN, CHANNEL_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "out=channel:ping")
}

const IN_MAIN_CHANNEL_MAIN: &str = r#"
import { div } from "korvid";
import { MessageChannel } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const { port1, port2 } = new MessageChannel();
  const extra = { list: [1, 2, 3], text: "ok", bytes: new Uint8Array([1, 2, 3]) };
  port2.on("message", (message) => {
    out =
      message.list.join(",") +
      "|" +
      message.text +
      "|" +
      Array.from(message.bytes).join(",");
  });
  port1.postMessage(extra);
  await app.openWindow({}, () => div().child("out=" + out));
}
"#;

#[test]
fn message_channel_delivers_cloned_values_in_one_realm() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", IN_MAIN_CHANNEL_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "out=1,2,3|ok|1,2,3")
}

const UNREF_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("exit", (code) => {
    out = out + "|exit=" + code;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const UNREF_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", () => {});
parentPort.unref();
parentPort.postMessage("ready");
"#;

#[test]
fn unreferenced_parent_port_lets_the_worker_exit() -> Result<(), String> {
    let app = launch(UNREF_MAIN, UNREF_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "ready|exit=0")
}

const ONMESSAGE_MAIN: &str = r#"
import { div } from "korvid";
import { MessageChannel } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const { port1, port2 } = new MessageChannel();
  port2.onmessage = (event) => {
    out = String(event.data);
  };
  port1.postMessage("onmessage");
  await app.openWindow({}, () => div().child("out=" + out));
}
"#;

const EXIT_CODE_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  let message = "none";
  let code = -1;
  function check() {
    if (message !== "none" && code !== -1) {
      out = message + "|exit=" + code;
    }
  }
  const worker = new Worker("src/worker.js");
  worker.on("message", (value) => {
    message = String(value);
    check();
  });
  worker.on("exit", (exitCode) => {
    code = exitCode;
    check();
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const EXIT_CODE_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

process.on("exit", (code) => {
  parentPort.postMessage("hook:" + code);
});
process.exit(5);
"#;

#[test]
fn worker_process_exit_sets_the_exit_code_and_runs_exit_hooks() -> Result<(), String> {
    let app = launch(EXIT_CODE_MAIN, EXIT_CODE_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "hook:5|exit=5")
}

const NESTED_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const NESTED_WORKER: &str = r#"
import { Worker, parentPort } from "node:worker_threads";

const leaf = new Worker("src/leaf.js");
leaf.on("message", (message) => {
  parentPort.postMessage("nested:" + message);
});
leaf.on("error", (error) => {
  parentPort.postMessage("error:" + error.message);
});
"#;

const NESTED_LEAF: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.postMessage("leaf-ready");
"#;

#[test]
fn nested_workers_relay_messages_to_the_main_realm() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", NESTED_MAIN)
            .add_source("src/worker.js", NESTED_WORKER)
            .add_source("src/leaf.js", NESTED_LEAF),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "nested:leaf-ready")
}

#[test]
fn message_channel_supports_the_onmessage_property() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", ONMESSAGE_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "out=onmessage")
}

const RECEIVE_MESSAGE_MAIN: &str = r#"
import { div } from "korvid";
import { MessageChannel, receiveMessageOnPort } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const channel = new MessageChannel();
  channel.port1.postMessage({ value: 42, bytes: new Uint8Array([1, 2]) });
  await app.openWindow({}, () => div().child(out));
  const first = receiveMessageOnPort(channel.port2);
  const second = receiveMessageOnPort(channel.port2);
  out =
    first === undefined
      ? "missing"
      : "value=" +
        first.message.value +
        "|bytes=" +
        Array.from(first.message.bytes).join(",") +
        "|second=" +
        (second === undefined);
  channel.port1.close();
  channel.port2.close();
}
"#;

#[test]
fn receive_message_on_port_reads_a_queued_message() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", RECEIVE_MESSAGE_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "value=42|bytes=1,2|second=true")
}

const TRANSFER_CHANNEL_MAIN: &str = r#"
import { div } from "korvid";
import { MessageChannel } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const channel = new MessageChannel();
  const buffer = new ArrayBuffer(4);
  new Uint8Array(buffer).set([1, 2, 3, 4]);
  channel.port2.on("message", (message) => {
    out = "detached=" + (buffer.byteLength === 0) + "|bytes=" + Array.from(new Uint8Array(message.buffer)).join(",");
  });
  channel.port1.postMessage({ buffer: buffer }, [buffer]);
  await app.openWindow({}, () => div().child(out));
  channel.port1.close();
  channel.port2.close();
}
"#;

#[test]
fn message_port_transfers_an_array_buffer_and_detaches_the_source() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", TRANSFER_CHANNEL_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "detached=true|bytes=1,2,3,4")
}

const TRANSFER_WORKER_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    out = String(message);
  });
  const buffer = new ArrayBuffer(4);
  new Uint8Array(buffer).set([9, 8, 7, 6]);
  worker.postMessage({ buffer: buffer, note: "x" }, [buffer]);
  const detached = buffer.byteLength === 0;
  await app.openWindow({}, () => div().child(out + "|detached=" + detached));
}
"#;

const TRANSFER_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  const bytes = Array.from(new Uint8Array(message.buffer)).join(",");
  parentPort.postMessage("note=" + message.note + "|bytes=" + bytes + "|len=" + message.buffer.byteLength);
});
"#;

#[test]
fn worker_receives_a_transferred_array_buffer() -> Result<(), String> {
    let app = launch(TRANSFER_WORKER_MAIN, TRANSFER_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "note=x|bytes=9,8,7,6|len=4|detached=true")
}

const EVAL_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker(
    "import { parentPort, workerData } from \"node:worker_threads\";\nparentPort.on(\"message\", (message) => parentPort.postMessage(\"eval:\" + message + \"|data=\" + workerData.value));",
    { eval: true, workerData: { value: 7 } },
  );
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  await app.openWindow({}, () => div().child(out));
  worker.postMessage("ping");
}
"#;

#[test]
fn eval_worker_runs_the_inline_module() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", EVAL_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "eval:ping|data=7")
}

const DATA_URL_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const source = "import { parentPort } from \"node:worker_threads\";\nparentPort.on(\"message\", (message) => parentPort.postMessage(\"data:\" + message));";
  let invalid = "none";
  try {
    new Worker("data:text/plain,hello");
  } catch (error) {
    invalid = error.name;
  }
  const worker = new Worker(new URL("data:text/javascript," + encodeURIComponent(source)));
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  await app.openWindow({}, () => div().child(invalid + "|" + out));
  worker.postMessage("pong");
}
"#;

#[test]
fn data_url_worker_runs_the_decoded_module() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", DATA_URL_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "TypeError|data:pong")
}

const LIMITS_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const errors = [];
  for (const resourceLimits of [{ stackSizeMb: 0 }, { stackSizeMb: "big" }, 5]) {
    try {
      new Worker("src/worker.js", { resourceLimits: resourceLimits });
      errors.push("none");
    } catch (error) {
      errors.push(error.name);
    }
  }
  const worker = new Worker("src/worker.js", {
    resourceLimits: { stackSizeMb: 16, maxOldGenerationSizeMb: 64 },
  });
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  await app.openWindow({}, () => div().child(errors.join(",") + "|" + out));
  worker.postMessage("limits");
}
"#;

const LIMITS_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  parentPort.postMessage("limits:" + message);
});
"#;

#[test]
fn worker_resource_limits_validate_and_apply_the_stack_size() -> Result<(), String> {
    let app = launch(LIMITS_MAIN, LIMITS_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "RangeError,TypeError,TypeError|limits:limits")
}

const HEAP_LIMIT_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const errors = [];
  for (const resourceLimits of [{ maxOldGenerationSizeMb: 0 }, { maxOldGenerationSizeMb: "big" }]) {
    try {
      new Worker("src/worker.js", { resourceLimits: resourceLimits });
      errors.push("none");
    } catch (error) {
      errors.push(error.name);
    }
  }
  let exitCode = -1;
  const worker = new Worker("src/worker.js", { resourceLimits: { maxOldGenerationSizeMb: 4 } });
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", () => {
    out = "error";
  });
  worker.on("exit", (code) => {
    exitCode = code;
  });
  await app.openWindow({}, () => div().child(errors.join(",") + "|" + out + "|" + exitCode));
}
"#;

const HEAP_LIMIT_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

const items = [];
for (let index = 0; index < 2000000; index += 1) {
  items.push({ index: index, text: "x".repeat(64) + index });
}
parentPort.postMessage("done:" + items.length);
"#;

#[test]
fn worker_resource_limits_enforce_the_old_generation_heap() -> Result<(), String> {
    let app = launch(HEAP_LIMIT_MAIN, HEAP_LIMIT_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "RangeError,TypeError|error|1")
}

const YOUNG_LIMIT_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const errors = [];
  for (const resourceLimits of [{ maxYoungGenerationSizeMb: 0 }, { maxYoungGenerationSizeMb: "big" }]) {
    try {
      new Worker("src/worker.js", { resourceLimits: resourceLimits });
      errors.push("none");
    } catch (error) {
      errors.push(error.name);
    }
  }
  let exitCode = -1;
  const worker = new Worker("src/worker.js", { resourceLimits: { maxYoungGenerationSizeMb: 1 } });
  worker.on("message", (message) => {
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  worker.on("exit", (code) => {
    exitCode = code;
  });
  await app.openWindow({}, () => div().child(errors.join(",") + "|" + out + "|" + exitCode));
}
"#;

const YOUNG_LIMIT_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

let total = 0;
for (let round = 0; round < 40; round += 1) {
  const batch = [];
  for (let index = 0; index < 500; index += 1) {
    batch.push({ index: index, text: "y".repeat(32) + index });
  }
  total += batch.length;
}
parentPort.postMessage("done:" + total);
"#;

#[test]
fn worker_resource_limits_enforce_the_young_generation_ceiling() -> Result<(), String> {
    let app = launch(YOUNG_LIMIT_MAIN, YOUNG_LIMIT_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "RangeError,TypeError|done:20000|0")
}

const CYCLIC_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    out =
      "self=" +
      (message.self === message) +
      "|a=" +
      (message.a === message.b) +
      "|a.self=" +
      (message.a.self === message) +
      "|value=" +
      message.a.value;
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  const shared = { value: 3 };
  const message = { self: null, a: shared, b: shared };
  message.self = message;
  shared.self = message;
  worker.postMessage(message);
  await app.openWindow({}, () => div().child(out));
}
"#;

const CYCLIC_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  parentPort.postMessage(message);
});
"#;

#[test]
fn worker_messages_preserve_cycles_and_shared_references() -> Result<(), String> {
    let app = launch(CYCLIC_MAIN, CYCLIC_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "self=true|a=true|a.self=true|value=3")
}

const DATAVIEW_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    const view = message.view;
    const bytes =
      view instanceof DataView
        ? Array.from(new Uint8Array(view.buffer, view.byteOffset, view.byteLength)).join(",")
        : "not-dataview";
    out =
      "view=" +
      bytes +
      "|error=" +
      message.error.message +
      "|cause=" +
      message.error.cause.code +
      "|causeSelf=" +
      (message.error.cause.error === message.error);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  const buffer = new ArrayBuffer(3);
  new Uint8Array(buffer).set([4, 5, 6]);
  const error = new Error("boom");
  error.cause = { code: 7, error: error };
  worker.postMessage({ view: new DataView(buffer), error: error });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn worker_messages_preserve_dataviews_and_error_causes() -> Result<(), String> {
    let app = launch(DATAVIEW_MAIN, CYCLIC_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "view=4,5,6|error=boom|cause=7|causeSelf=true")
}

const SHARED_TO_WORKER_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const sab = new SharedArrayBuffer(8);
  const view = new Int32Array(sab);
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    out = message + "|main=" + Atomics.load(view, 0) + "," + Atomics.load(view, 1);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  worker.postMessage({ sab: sab, view: view });
  await app.openWindow({}, () => div().child(out));
}
"#;

const SHARED_TO_WORKER_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  const sab = message.sab;
  const view = message.view;
  const same = view.buffer === sab;
  const isSab = sab instanceof SharedArrayBuffer;
  const isView = view instanceof Int32Array;
  view[0] = 41;
  Atomics.add(view, 0, 1);
  Atomics.store(view, 1, 7);
  parentPort.postMessage(
    "same=" +
      same +
      "|sab=" +
      isSab +
      "|view=" +
      isView +
      "|worker=" +
      Atomics.load(view, 0) +
      "," +
      Atomics.load(view, 1),
  );
});
"#;

#[test]
fn shared_array_buffer_sent_to_a_worker_shares_memory() -> Result<(), String> {
    let app = launch(SHARED_TO_WORKER_MAIN, SHARED_TO_WORKER_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "same=true|sab=true|view=true|worker=42,7|main=42,7")
}

const SHARED_FROM_WORKER_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    if (typeof message === "object" && message !== null && message.sab !== undefined) {
      const view = new Int32Array(message.sab);
      Atomics.store(view, 1, 9);
      out = "got=" + (message.sab instanceof SharedArrayBuffer);
      worker.postMessage({ sab: message.sab });
    } else {
      out = "got=true|read=" + message;
    }
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  worker.postMessage("start");
  await app.openWindow({}, () => div().child(out));
}
"#;

const SHARED_FROM_WORKER_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  if (message === "start") {
    const sab = new SharedArrayBuffer(8);
    const view = new Int32Array(sab);
    view[0] = 5;
    parentPort.postMessage({ sab: sab });
    return;
  }
  const back = new Int32Array(message.sab);
  parentPort.postMessage(
    "same=" +
      (Atomics.load(back, 0) === 5) +
      "|main=" +
      Atomics.load(back, 1) +
      "|sab=" +
      (message.sab instanceof SharedArrayBuffer),
  );
});
"#;

#[test]
fn shared_array_buffer_sent_from_a_worker_shares_memory() -> Result<(), String> {
    let app = launch(SHARED_FROM_WORKER_MAIN, SHARED_FROM_WORKER_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "got=true|read=same=true|main=9|sab=true")
}

const WAIT_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const sab = new SharedArrayBuffer(4);
  const view = new Int32Array(sab);
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    if (message === "waiting") {
      Atomics.store(view, 0, 1);
      Atomics.notify(view, 0);
      return;
    }
    out = String(message);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  worker.postMessage({ sab: sab });
  await app.openWindow({}, () => div().child(out));
}
"#;

const WAIT_WORKER: &str = r#"
import { parentPort } from "node:worker_threads";

parentPort.on("message", (message) => {
  const view = new Int32Array(message.sab);
  parentPort.postMessage("waiting");
  let result = "not-waited";
  while (Atomics.load(view, 0) === 0) {
    result = Atomics.wait(view, 0, 0, 3000);
  }
  const woke = result === "ok" || result === "not-waited" ? "ok" : result;
  parentPort.postMessage("done|wait=" + woke + "|value=" + Atomics.load(view, 0));
});
"#;

#[test]
fn worker_realms_can_wait_on_a_shared_array_buffer() -> Result<(), String> {
    let app = launch(WAIT_MAIN, WAIT_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "done|wait=ok|value=1")
}

const SHARED_WORKER_DATA_MAIN: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  const sab = new SharedArrayBuffer(4);
  const view = new Int32Array(sab);
  const worker = new Worker("src/worker.js", { workerData: { sab: sab, view: view } });
  worker.on("message", (message) => {
    out = message + "|main=" + Atomics.load(view, 0);
  });
  worker.on("error", (error) => {
    out = "error:" + error.message;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const SHARED_WORKER_DATA_WORKER: &str = r#"
import { parentPort, workerData } from "node:worker_threads";

const same = workerData.view.buffer === workerData.sab;
const isSab = workerData.sab instanceof SharedArrayBuffer;
Atomics.store(workerData.view, 0, 13);
parentPort.postMessage("same=" + same + "|sab=" + isSab);
"#;

#[test]
fn shared_array_buffer_in_worker_data_shares_memory() -> Result<(), String> {
    let app = launch(SHARED_WORKER_DATA_MAIN, SHARED_WORKER_DATA_WORKER).map_err(|error| error.to_string())?;
    wait_for(&app, "same=true|sab=true|main=13")
}

const STRUCTURED_CLONE_SHARED_MAIN: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const sab = new SharedArrayBuffer(8);
  const copy = structuredClone(sab);
  const view = new Int32Array(sab);
  const viewCopy = structuredClone(view);
  viewCopy[1] = 11;
  let out =
    "sab=" +
    (copy instanceof SharedArrayBuffer) +
    "|distinct=" +
    (copy !== sab) +
    "|viewShared=" +
    (viewCopy !== view && viewCopy.buffer !== sab && viewCopy.buffer instanceof SharedArrayBuffer) +
    "|memory=" +
    (new Int32Array(copy)[1] === 11 && view[1] === 11);
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn structured_clone_of_a_shared_array_buffer_shares_memory() -> Result<(), String> {
    let app = launch_main(STRUCTURED_CLONE_SHARED_MAIN).map_err(|error| error.to_string())?;
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        let tree = parse(&app.render(1)?);
        let current = texts(&tree).join("|");
        if !current.is_empty() && current != "pending" {
            if current != "sab=true|distinct=true|viewShared=true|memory=true" {
                return Err(format!("unexpected structuredClone result: `{current}`"));
            }
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(format!("structuredClone test did not settle: got `{current}`"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
