//! Headless child-process tests: the real host bridge drives
//! `node:child_process` with platform shells and checks events and gating.

use std::time::{Duration, Instant};

use korvid::{Bundle, FsCapability, Headless, ProcessCapability, RunnerError};
use serde_json::Value;

/// Wall-clock ceiling for a test waiting on a real child process or shell
/// script. The deadline is a hang guard, not a performance assertion.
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
                "process test did not settle: got `{current}`, expected `{expected}`"
            ));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
fn shell(script: &str) -> (String, Vec<String>) {
    ("sh".to_owned(), vec!["-c".to_owned(), script.to_owned()])
}

#[cfg(windows)]
fn shell(script: &str) -> (String, Vec<String>) {
    ("cmd.exe".to_owned(), vec!["/C".to_owned(), script.to_owned()])
}

fn js_strings(values: &[String]) -> String {
    let encoded = values
        .iter()
        .map(|value| serde_json::to_string(value).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{encoded}]")
}

fn spawn_app(program: &str, args: &[String], capability: ProcessCapability) -> Result<Headless, RunnerError> {
    let main = format!(
        r#"
import {{ div }} from "korvid";
import {{ spawn }} from "node:child_process";

export default async function main(app) {{
  let out = "pending";
  const child = spawn({program}, {args});
  let stdout = "";
  let stderr = "";
  child.stdout.on("data", (chunk) => {{
    stdout += chunk.toString();
  }});
  child.stderr.on("data", (chunk) => {{
    stderr += chunk.toString();
  }});
  child.on("error", (error) => {{
    out = "error=" + error.message;
  }});
  child.on("exit", (code, signal) => {{
    out = "exit=" + code + "," + signal;
  }});
  child.on("close", (code) => {{
    out += "|close=" + code + "|out=" + stdout.trim() + "|err=" + stderr.trim();
  }});
  await app.openWindow({{}}, () => div().child(out));
}}
"#,
        program = serde_json::to_string(program).unwrap_or_default(),
        args = js_strings(args),
    );
    Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .with_process(capability),
    )
}

#[test]
fn spawn_streams_stdout_stderr_and_emits_exit_then_close() -> Result<(), String> {
    #[cfg(unix)]
    let script = "printf hello; printf oops >&2; exit 3";
    #[cfg(windows)]
    let script = "echo hello& echo oops 1>&2& exit /b 3";
    let (program, args) = shell(script);
    let app = spawn_app(&program, &args, ProcessCapability::Unrestricted).map_err(|error| error.to_string())?;
    wait_for(&app, "exit=3,null|close=3|out=hello|err=oops")
}

const STDIN_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const child = spawn(__PROGRAM__, __ARGS__);
  let stdout = "";
  child.stdout.on("data", (chunk) => {
    stdout += chunk.toString();
  });
  child.on("error", (error) => {
    out = "error=" + error.message;
  });
  child.on("close", (code) => {
    out = "close=" + code + "|out=" + stdout.trim();
  });
  child.stdin.write("ping\n");
  child.stdin.end();
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn stdin_writes_reach_the_child_and_close_on_end() -> Result<(), String> {
    #[cfg(unix)]
    let script = "cat";
    #[cfg(windows)]
    let script = "more";
    let (program, args) = shell(script);
    let source = STDIN_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "close=0|out=ping")
}

const CALLBACKS_MAIN: &str = r#"
import { div } from "korvid";
import { exec, execFile } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  let execResult = "";
  let fileResult = "";
  exec(__EXEC_COMMAND__, (error, stdout, stderr) => {
    execResult = (error === null ? "ok" : "err=" + error.code) + "|" + stdout.trim() + "|" + stderr.trim();
    check();
  });
  execFile(__PROGRAM__, __ARGS__, (error, stdout, stderr) => {
    fileResult = (error === null ? "ok" : "err=" + error.code) + "|" + stdout.trim() + "|" + stderr.trim();
    check();
  });
  function check() {
    if (execResult !== "" && fileResult !== "") {
      out = execResult + ";" + fileResult;
    }
  }
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn exec_and_exec_file_callbacks_receive_output() -> Result<(), String> {
    #[cfg(unix)]
    let (exec_command, program, script) = ("printf exec-out", "sh", "printf file-out");
    #[cfg(windows)]
    let (exec_command, program, script) = ("echo exec-out", "cmd.exe", "echo file-out");
    let (_, args) = shell(script);
    let source = CALLBACKS_MAIN
        .replace(
            "__EXEC_COMMAND__",
            &serde_json::to_string(exec_command).unwrap_or_default(),
        )
        .replace("__PROGRAM__", &serde_json::to_string(program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "ok|exec-out|;ok|file-out|")
}

const DISABLED_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  try {
    spawn(__PROGRAM__, __ARGS__);
    out = "spawned";
  } catch (error) {
    out = "error=" + error.message;
  }
  await app.openWindow({}, () => div().child(out));
}
"#;

const MISSING_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const child = spawn("definitely-not-a-real-command-xyz", []);
  let errored = false;
  child.on("error", (error) => {
    errored = error.message.indexOf("cannot spawn") !== -1;
  });
  child.on("close", () => {
    out = "errored=" + errored;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn spawn_failures_emit_the_error_event() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", MISSING_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "errored=true")
}

#[test]
fn spawn_is_refused_when_process_capability_is_disabled() -> Result<(), String> {
    let (program, args) = shell("echo no");
    let source = DISABLED_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", source))
        .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "error=korvid: process spawning is disabled: set `[capabilities] process` in korvid.toml",
    )
}

const ALLOWLIST_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  let allowed = "pending";
  let denied = "pending";
  const child = spawn(__PROGRAM__, __ARGS__);
  child.on("error", (error) => {
    allowed = "error=" + error.message;
    check();
  });
  child.on("close", (code) => {
    allowed = "exit=" + code;
    check();
  });
  try {
    spawn("__DENIED__", []);
    denied = "spawned";
  } catch (error) {
    denied = "error=" + error.message;
  }
  function check() {
    if (allowed !== "pending") {
      out = allowed + "|" + denied;
    }
  }
  await app.openWindow({}, () => div().child(out));
  check();
}
"#;

#[test]
fn process_allowlist_matches_executable_basenames() -> Result<(), String> {
    #[cfg(unix)]
    let (program, args, allowed_name, denied) = (
        "sh".to_owned(),
        vec!["-c".to_owned(), "exit 0".to_owned()],
        "sh",
        "definitely-not-allowed",
    );
    #[cfg(windows)]
    let (program, args, allowed_name, denied) = (
        "cmd.exe".to_owned(),
        vec!["/C".to_owned(), "exit 0".to_owned()],
        "cmd.exe",
        "definitely-not-allowed",
    );
    let source = ALLOWLIST_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args))
        .replace("__DENIED__", denied);
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::AllowList(vec![allowed_name.to_owned()])),
    )
    .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "exit=0|error=korvid: spawning `definitely-not-allowed` is not allowed by [capabilities] process",
    )
}

const KILL_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const child = spawn(__PROGRAM__, __ARGS__);
  let killed = false;
  child.on("spawn", () => {
    killed = child.kill();
  });
  child.on("exit", (code, signal) => {
    out = "killed=" + killed + "|exited=" + (code !== null || signal !== null);
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

const FORK_MAIN: &str = r#"
import { div } from "korvid";
import { fork } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  try {
    fork("src/child.js");
    out = "spawned";
  } catch (error) {
    out = "error=" + error.message;
  }
  await app.openWindow({}, () => div().child(out));
}
"#;

const FORK_CHILD: &str = r#"
process.on("message", () => {});
"#;

#[test]
fn fork_is_refused_when_process_capability_is_disabled() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", FORK_MAIN)
            .add_source("src/child.js", FORK_CHILD),
    )
    .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "error=korvid: process spawning is disabled: set `[capabilities] process` in korvid.toml",
    )
}

const FORK_MISSING_MAIN: &str = r#"
import { div } from "korvid";
import { fork } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  try {
    fork("src/missing.js");
    out = "spawned";
  } catch (error) {
    out = "error=" + error.message;
  }
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn fork_reports_a_missing_bundle_module_before_spawning() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", FORK_MISSING_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "error=fork: Cannot find module 'src/missing.js' in the bundle")
}

const SPAWN_SYNC_MAIN: &str = r#"
import { div } from "korvid";
import { spawnSync } from "node:child_process";

export default async function main(app) {
  const result = spawnSync(__PROGRAM__, __ARGS__);
  let out =
    "status=" +
    result.status +
    "|signal=" +
    result.signal +
    "|out=" +
    result.stdout.toString().trim() +
    "|err=" +
    result.stderr.toString().trim();
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn spawn_sync_returns_status_and_output() -> Result<(), String> {
    #[cfg(unix)]
    let script = "printf sync-out; printf sync-err >&2; exit 4";
    #[cfg(windows)]
    let script = "echo sync-out& echo sync-err 1>&2& exit /b 4";
    let (program, args) = shell(script);
    let source = SPAWN_SYNC_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "status=4|signal=null|out=sync-out|err=sync-err")
}

const SPAWN_SYNC_INPUT_MAIN: &str = r#"
import { div } from "korvid";
import { spawnSync } from "node:child_process";

export default async function main(app) {
  const result = spawnSync(__PROGRAM__, __ARGS__, { input: "ping\n" });
  const out = "status=" + result.status + "|out=" + result.stdout.toString().trim();
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn spawn_sync_feeds_input_through_stdin() -> Result<(), String> {
    #[cfg(unix)]
    let script = "cat";
    #[cfg(windows)]
    let script = "more";
    let (program, args) = shell(script);
    let source = SPAWN_SYNC_INPUT_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "status=0|out=ping")
}

const EXEC_SYNC_MAIN: &str = r#"
import { div } from "korvid";
import { execFileSync, execSync } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const ok = execSync(__COMMAND__).trim();
  let failed = "none";
  try {
    execFileSync(__PROGRAM__, __ARGS__);
  } catch (error) {
    failed = "status=" + error.status;
  }
  out = "ok=" + ok + "|failed=" + failed;
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn exec_sync_and_exec_file_sync_return_output_and_throw_on_failure() -> Result<(), String> {
    #[cfg(unix)]
    let (command, program, script) = ("printf exec-sync", "sh", "exit 7");
    #[cfg(windows)]
    let (command, program, script) = ("echo exec-sync", "cmd.exe", "exit /b 7");
    let (_, args) = shell(script);
    let source = EXEC_SYNC_MAIN
        .replace("__COMMAND__", &serde_json::to_string(command).unwrap_or_default())
        .replace("__PROGRAM__", &serde_json::to_string(program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "ok=exec-sync|failed=status=7")
}

const SPAWN_SYNC_DISABLED_MAIN: &str = r#"
import { div } from "korvid";
import { spawnSync } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  try {
    spawnSync("definitely-not-a-real-command-xyz", []);
    out = "ran";
  } catch (error) {
    out = "error=" + error.message;
  }
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn spawn_sync_is_refused_when_process_capability_is_disabled() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", SPAWN_SYNC_DISABLED_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "error=korvid: process spawning is disabled: set `[capabilities] process` in korvid.toml",
    )
}

const PROCESS_KILL_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  let killed = false;
  let esrch = "none";
  const child = spawn(__PROGRAM__, __ARGS__);
  child.on("spawn", () => {
    let alive = false;
    try {
      alive = process.kill(child.pid, 0);
      killed = process.kill(child.pid);
    } catch (error) {
      out = "error=" + error.message;
    }
    try {
      process.kill(2147483647);
    } catch (error) {
      esrch = error.code;
    }
    out = "alive=" + alive + "|killed=" + killed + "|esrch=" + esrch;
  });
  child.on("exit", () => {
    out = out + "|exited=true";
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn process_kill_terminates_a_tracked_child() -> Result<(), String> {
    #[cfg(unix)]
    let (program, args) = ("sh".to_owned(), vec!["-c".to_owned(), "sleep 10".to_owned()]);
    #[cfg(windows)]
    let (program, args) = (
        "cmd.exe".to_owned(),
        vec!["/C".to_owned(), "ping -n 10 127.0.0.1 > NUL".to_owned()],
    );
    let source = PROCESS_KILL_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "alive=true|killed=true|esrch=ESRCH|exited=true")
}

#[cfg(unix)]
const KILL_SIGNAL_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const child = spawn("sh", ["-c", "sleep 10"]);
  let killed = false;
  child.on("spawn", () => {
    killed = child.kill("SIGTERM");
  });
  child.on("exit", (code, signal) => {
    out = "killed=" + killed + "|code=" + code + "|signal=" + signal;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn child_kill_forwards_the_requested_unix_signal() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", KILL_SIGNAL_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "killed=true|code=null|signal=SIGTERM")
}

#[cfg(unix)]
const GROUP_KILL_MAIN: &str = r#"
import { div } from "korvid";
import { spawn } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const child = spawn("sh", ["-c", "sleep 10 & wait"], { detached: true });
  let alive = false;
  let killed = false;
  child.on("spawn", () => {
    alive = process.kill(-child.pid, 0);
    killed = process.kill(-child.pid, "SIGTERM");
  });
  child.on("exit", (code, signal) => {
    out = "alive=" + alive + "|killed=" + killed + "|signal=" + signal;
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn negative_pid_signals_a_detached_process_group() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", GROUP_KILL_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "alive=true|killed=true|signal=SIGTERM")
}

#[cfg(unix)]
#[test]
fn realm_teardown_terminates_children_with_sigterm_first() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let marker = dir.path().join("terminated.txt");
    let script = format!(
        "trap 'echo term > {}; kill $! 2>/dev/null; exit 0' TERM; echo ready; sleep 10 & wait",
        marker.display()
    );
    let main = format!(
        r#"
import {{ div }} from "korvid";
import {{ spawn }} from "node:child_process";

export default async function main(app) {{
  let out = "pending";
  const child = spawn("sh", ["-c", {}]);
  child.stdout.on("data", (chunk) => {{
    if (chunk.toString().indexOf("ready") !== -1) {{
      out = "ready";
    }}
  }});
  await app.openWindow({{}}, () => div().child(out));
}}
"#,
        serde_json::to_string(&script).unwrap_or_default()
    );
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "ready")?;
    drop(app);
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while !marker.is_file() {
        if Instant::now() > deadline {
            return Err("child did not run its SIGTERM trap on realm teardown".to_owned());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

#[cfg(windows)]
/// Whether `tasklist` reports `pid` as a live process.
fn windows_process_alive(pid: u32) -> bool {
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output();
    let Ok(output) = output else {
        return false;
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace().any(|token| token == pid.to_string())
}

/// A `cmd.exe` batch that starts a long-sleeping PowerShell grandchild (which
/// writes its own pid to `grandchild.pid`) and then blocks in `ping`, so the
/// direct child and its grandchild are both alive until the tree is killed.
#[cfg(windows)]
fn windows_tree_helper(dir: &std::path::Path) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
    let marker = dir.join("grandchild.pid");
    let script = dir.join("sleepy.ps1");
    let batch = dir.join("spawn.bat");
    std::fs::write(
        &script,
        format!(
            "Set-Content -Path '{}' -Value $PID -Encoding Ascii\nStart-Sleep -Seconds 60\n",
            marker.display()
        ),
    )
    .map_err(|error| error.to_string())?;
    std::fs::write(
        &batch,
        format!(
            "@echo off\r\nstart \"\" /B powershell -NoProfile -ExecutionPolicy Bypass -File \"{}\"\r\nping -n 60 127.0.0.1 > NUL\r\n",
            script.display()
        ),
    )
    .map_err(|error| error.to_string())?;
    Ok((batch, marker))
}

/// Read the grandchild pid the helper writes, waiting for the file to appear.
#[cfg(windows)]
fn read_grandchild_pid(marker: &std::path::Path) -> Result<u32, String> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    loop {
        if let Ok(text) = std::fs::read_to_string(marker)
            && let Ok(pid) = text.trim().parse::<u32>()
        {
            return Ok(pid);
        }
        if Instant::now() > deadline {
            return Err("the grandchild did not record its pid".to_owned());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Wait until `pid` is gone (or fail after five seconds).
#[cfg(windows)]
fn wait_windows_process_gone(pid: u32) -> Result<(), String> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while windows_process_alive(pid) {
        if Instant::now() > deadline {
            return Err(format!("process {pid} survived its process tree kill"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn realm_teardown_kills_the_whole_process_tree_on_windows() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let (batch, marker) = windows_tree_helper(dir.path())?;
    let args = vec!["/C".to_owned(), batch.to_string_lossy().into_owned()];
    let main = format!(
        r#"
import {{ div }} from "korvid";
import {{ spawn }} from "node:child_process";

export default async function main(app) {{
  let out = "pending";
  const child = spawn("cmd.exe", {});
  child.on("spawn", () => {{
    out = "spawned";
  }});
  await app.openWindow({{}}, () => div().child(out));
}}
"#,
        js_strings(&args)
    );
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "spawned")?;
    let grandchild = read_grandchild_pid(&marker)?;
    if !windows_process_alive(grandchild) {
        return Err("the grandchild exited before teardown".to_owned());
    }
    drop(app);
    wait_windows_process_gone(grandchild)
}

#[cfg(windows)]
const EXEC_TIMEOUT_WINDOWS_MAIN: &str = r#"
import { div } from "korvid";
import { execFile } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  execFile("cmd.exe", __ARGS__, { timeout: 400, killSignal: "SIGTERM" }, (error, stdout, stderr) => {
    out =
      error === null
        ? "none"
        : "killed=" + error.killed + "|signal=" + error.signal + "|stdout=" + String(stdout) + "|stderr=" + String(stderr);
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(windows)]
#[test]
fn exec_timeout_kills_a_command_the_shell_forked_on_windows() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let (batch, marker) = windows_tree_helper(dir.path())?;
    let args = vec!["/C".to_owned(), batch.to_string_lossy().into_owned()];
    let main = EXEC_TIMEOUT_WINDOWS_MAIN.replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    let grandchild = read_grandchild_pid(&marker)?;
    wait_for(&app, "killed=true|signal=null|stdout=|stderr=")?;
    wait_windows_process_gone(grandchild)
}

#[cfg(unix)]
#[test]
fn realm_teardown_kills_the_whole_process_tree() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let marker = dir.path().join("pids.txt");
    let script = format!("trap '' TERM; sleep 60 & echo $$ $! > {}; wait", marker.display());
    let main = format!(
        r#"
import {{ div }} from "korvid";
import {{ spawn }} from "node:child_process";

export default async function main(app) {{
  let out = "pending";
  const child = spawn("sh", ["-c", {}]);
  child.on("spawn", () => {{
    out = "spawned";
  }});
  await app.openWindow({{}}, () => div().child(out));
}}
"#,
        serde_json::to_string(&script).unwrap_or_default()
    );
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "spawned")?;
    let deadline = Instant::now() + WAIT_TIMEOUT;
    let pids = loop {
        if let Ok(text) = std::fs::read_to_string(&marker) {
            let pids: Vec<i32> = text.split_whitespace().filter_map(|part| part.parse().ok()).collect();
            if pids.len() == 2 {
                break pids;
            }
        }
        if Instant::now() > deadline {
            return Err("the child did not record its process ids".to_owned());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    drop(app);
    let deadline = Instant::now() + WAIT_TIMEOUT;
    for pid in pids {
        let target = rustix::process::Pid::from_raw(pid).ok_or_else(|| "invalid child pid".to_owned())?;
        while rustix::process::test_kill_process(target).is_ok() {
            if Instant::now() > deadline {
                return Err(format!("process {pid} survived realm teardown"));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

const PROCESS_KILL_DISABLED_MAIN: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  let out = "pending";
  try {
    process.kill(1);
    out = "killed";
  } catch (error) {
    out = "error=" + error.message;
  }
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn process_kill_is_refused_when_process_capability_is_disabled() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", PROCESS_KILL_DISABLED_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "error=korvid: process control is disabled: set `[capabilities] process` in korvid.toml",
    )
}

const PROCESS_IDENTITY_MAIN: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const out = "pid=" + (process.pid > 0) + "|ppid=" + (process.ppid > 0);
  await app.openWindow({}, () => div().child(out));
}
"#;

#[test]
fn process_pid_and_ppid_report_positive_ids() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", PROCESS_IDENTITY_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "pid=true|ppid=true")
}

#[test]
fn kill_terminates_a_running_child() -> Result<(), String> {
    #[cfg(unix)]
    let (program, args) = ("sh".to_owned(), vec!["-c".to_owned(), "sleep 10".to_owned()]);
    #[cfg(windows)]
    let (program, args) = (
        "cmd.exe".to_owned(),
        vec!["/C".to_owned(), "ping -n 10 127.0.0.1 > NUL".to_owned()],
    );
    let source = KILL_MAIN
        .replace("__PROGRAM__", &serde_json::to_string(&program).unwrap_or_default())
        .replace("__ARGS__", &js_strings(&args));
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", source)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "killed=true|exited=true")
}

#[cfg(unix)]
const PROCESS_SIGNAL_MAIN: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  let out = "listening";
  process.on("SIGUSR1", (signal) => {
    out = "signal=" + signal;
    process.removeAllListeners("SIGUSR1");
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn process_signal_listeners_receive_os_signals() -> Result<(), String> {
    let app = Headless::launch(&Bundle::new("src/main.js").add_source("src/main.js", PROCESS_SIGNAL_MAIN))
        .map_err(|error| error.to_string())?;
    wait_for(&app, "listening")?;
    let pid = i32::try_from(std::process::id()).map_err(|_| "the process id does not fit in i32".to_owned())?;
    let target = rustix::process::Pid::from_raw(pid).ok_or_else(|| "invalid process id".to_owned())?;
    rustix::process::kill_process(target, rustix::process::Signal::USR1).map_err(|error| format!("kill: {error}"))?;
    wait_for(&app, "signal=SIGUSR1")
}

const PROCESS_CHDIR_MAIN: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  let invalid = "none";
  try {
    process.chdir(5);
  } catch (error) {
    invalid = error.name;
  }
  let out = "none";
  try {
    process.chdir(".");
  } catch (error) {
    out = "error=" + error.code + "|" + error.message;
  }
  await app.openWindow({}, () => div().child(invalid + "|" + out));
}
"#;

#[test]
fn process_chdir_is_refused_when_fs_capability_is_disabled() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", PROCESS_CHDIR_MAIN)
            .with_fs(FsCapability::Disabled),
    )
    .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "TypeError|error=EPERM|korvid: process.chdir is not available (capabilities.fs is disabled)",
    )
}

#[test]
fn process_chdir_is_confined_to_the_fs_root() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    let root = dir.path().join("root");
    let outside = dir.path().join("outside");
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&outside).map_err(|error| error.to_string())?;
    let target = serde_json::to_string(&outside.to_string_lossy().into_owned()).unwrap_or_default();
    let main = format!(
        r#"
import {{ div }} from "korvid";

export default async function main(app) {{
  let out = "none";
  try {{
    process.chdir({target});
  }} catch (error) {{
    out = "error=" + error.code + "|" + error.message;
  }}
  await app.openWindow({{}}, () => div().child(out));
}}
"#
    );
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .with_fs(FsCapability::Rooted(root)),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "error=EACCES|process.chdir: directory is outside the fs root")
}

#[cfg(unix)]
const EXEC_TIMEOUT_MAIN: &str = r#"
import { div } from "korvid";
import { exec } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  exec("sleep 30", { timeout: 100, killSignal: "SIGTERM" }, (error, stdout, stderr) => {
    out =
      error === null
        ? "none"
        : "killed=" +
          error.killed +
          "|signal=" +
          error.signal +
          "|nullCode=" +
          (error.code === null || error.code === undefined) +
          "|stdout=" +
          String(stdout) +
          "|stderr=" +
          String(stderr);
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn exec_timeout_kills_the_child_with_the_requested_signal() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", EXEC_TIMEOUT_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "killed=true|signal=SIGTERM|nullCode=true|stdout=|stderr=")
}

#[cfg(unix)]
const EXEC_TIMEOUT_FORKED_MAIN: &str = r#"
import { div } from "korvid";
import { exec } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  exec("sleep 30 & wait", { timeout: 100, killSignal: "SIGTERM" }, (error, stdout, stderr) => {
    out =
      error === null
        ? "none"
        : "killed=" + error.killed + "|signal=" + error.signal + "|stdout=" + String(stdout) + "|stderr=" + String(stderr);
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn exec_timeout_kills_a_command_the_shell_forked() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", EXEC_TIMEOUT_FORKED_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "killed=true|signal=SIGTERM|stdout=|stderr=")
}

#[cfg(unix)]
const EXEC_ABORT_MAIN: &str = r#"
import { div } from "korvid";
import { execFile } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  const controller = new AbortController();
  execFile(
    "sh",
    ["-c", "sleep 30"],
    { signal: controller.signal, killSignal: "SIGKILL" },
    (error, stdout, stderr) => {
      let cause = "none";
      if (error !== null && error.cause !== undefined) {
        cause = error.cause !== null && typeof error.cause === "object" && "name" in error.cause ? String(error.cause.name) : String(error.cause);
      }
      out =
        error === null
          ? "none"
          : "name=" +
            error.name +
            "|code=" +
            error.code +
            "|killed=" +
            error.killed +
            "|signal=" +
            error.signal +
            "|cause=" +
            cause +
            "|stdout=" +
            String(stdout) +
            "|stderr=" +
            String(stderr);
    },
  );
  controller.abort();
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn exec_file_honours_an_abort_signal() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", EXEC_ABORT_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(
        &app,
        "name=AbortError|code=ABORT_ERR|killed=true|signal=SIGKILL|cause=AbortError|stdout=|stderr=",
    )
}

#[cfg(unix)]
const EXEC_ENCODING_MAIN: &str = r#"
import { div } from "korvid";
import { Buffer } from "node:buffer";
import { execFile } from "node:child_process";

export default async function main(app) {
  let out = "pending";
  execFile("sh", ["-c", "printf hi; printf err >&2"], { encoding: "hex" }, (error, stdout, stderr) => {
    out = "hex=" + stdout + "|" + stderr;
    execFile("sh", ["-c", "printf ok"], { encoding: "buffer" }, (error2, buffer) => {
      out += "|buffer=" + Buffer.isBuffer(buffer) + ":" + buffer.toString("utf8");
    });
  });
  await app.openWindow({}, () => div().child(out));
}
"#;

#[cfg(unix)]
#[test]
fn exec_file_decodes_output_with_the_encoding_option() -> Result<(), String> {
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", EXEC_ENCODING_MAIN)
            .with_process(ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    wait_for(&app, "hex=6869|657272|buffer=true:ok")
}
