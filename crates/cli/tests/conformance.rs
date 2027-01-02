//! Conformance across the two halves of snapshot format v1: the CLI encodes a
//! project and `korvid::snapshot` (the runner's decoder) reads it back.

use std::path::{Path, PathBuf};

use cli::build;
use cli::check;
use cli::compile;
use cli::project::{FileKind, Project};
use cli::snapshot;
use korvid::slag::JsValue;
use korvid::snapshot::{Snapshot, SnapshotFs, SnapshotNet, SnapshotStorage};
use korvid::{Bundle, Headless, HostBuilder, HostPlugin, NativeAssetKind, NativeLibrary};

/// A test builder with the example host plugin's surface (the plugin crate is
/// a standalone workspace since ADR 015, so tests do not link it directly).
fn register_host_demo(host: &mut HostBuilder) -> Result<(), String> {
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

fn write(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        panic!("create {}: {error}", parent.display());
    }
    if let Err(error) = std::fs::write(&path, bytes) {
        panic!("write {}: {error}", path.display());
    }
}

fn fixture_project() -> Result<tempfile::TempDir, String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\nversion = \"0.3.0\"\nentry = \"src/main.js\"\n\n[capabilities]\nfs = \"data\"\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nimport \"./util.js\";\nexport default function main(app) { return div(); }\n",
    );
    write(dir.path(), "src/util.js", b"export const value = 1;\n");
    write(dir.path(), "src/data.json", b"{\"n\": 7}");
    write(dir.path(), "assets/note.txt", b"hello");
    write(dir.path(), "assets/logo.png", &[0x89, b'P', b'N', b'G']);
    write(dir.path(), "assets/empty.wasm", b"\x00asm\x01\x00\x00\x00");
    Ok(dir)
}

#[test]
fn cli_snapshot_round_trips_through_the_runner_decoder() -> Result<(), String> {
    let dir = fixture_project()?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let target = "aarch64-apple-darwin";
    let snapshot = snapshot::encode_snapshot(&project, target, None).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];

    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.name, "demo");
    assert_eq!(parsed.version, "0.3.0");
    assert_eq!(parsed.entry, "src/main.js");
    assert_eq!(parsed.fs, SnapshotFs::Rooted("data".to_owned()));
    let paths: Vec<&str> = parsed.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "assets/empty.wasm",
            "assets/logo.png",
            "assets/note.txt",
            "src/data.json",
            "src/main.js",
            "src/util.js"
        ]
    );
    let kinds: Vec<korvid::FileKind> = parsed.files.iter().map(|file| file.kind).collect();
    assert_eq!(
        kinds,
        vec![
            korvid::FileKind::Bytes,
            korvid::FileKind::Bytes,
            korvid::FileKind::Bytes,
            korvid::FileKind::Json,
            korvid::FileKind::Js,
            korvid::FileKind::Js,
        ]
    );
    assert_eq!(parsed.files[2].bytes, b"hello");
    assert_eq!(parsed.files[0].bytes, b"\x00asm\x01\x00\x00\x00");
    Ok(())
}

#[test]
fn cli_build_artifact_is_runner_payload_footer_and_loads_from_the_tail() -> Result<(), String> {
    let dir = fixture_project()?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let target = "x86_64-pc-windows-msvc";
    let runner = b"RUNNER-BYTES-PREFIX";
    let built = build::build_with_runner(&project, target, None, runner).map_err(|error| error.to_string())?;
    assert_eq!(built.path, dir.path().join("dist").join("demo.exe"));

    let bytes = std::fs::read(&built.path).map_err(|error| error.to_string())?;
    assert_eq!(&bytes[..runner.len()], runner);
    assert_eq!(bytes.len(), runner.len() + built.payload_len + snapshot::FOOTER_LEN);
    assert_eq!(built.output_len, bytes.len());

    let loaded = Snapshot::load_file(&built.path).map_err(|error| error.to_string())?;
    assert_eq!(loaded.entry, "src/main.js");
    assert_eq!(loaded.files.len(), 4, "JavaScript sources are compiled away");
    let paths: Vec<&str> = loaded.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(
        paths,
        vec![
            "assets/empty.wasm",
            "assets/logo.png",
            "assets/note.txt",
            "src/data.json"
        ]
    );
    assert!(loaded.program.is_some(), "the payload carries a compiled program");
    Ok(())
}

#[test]
fn compiled_payload_round_trips_and_launches_headlessly() -> Result<(), String> {
    let dir = fixture_project()?;
    std::fs::create_dir_all(dir.path().join("data")).map_err(|error| error.to_string())?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "aarch64-apple-darwin", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.program.as_deref(), Some(program.as_slice()));
    assert_eq!(parsed.files.len(), 4);
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    assert!(bundle.program().is_some());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    assert!(app.window_ids().is_empty());
    Ok(())
}

#[test]
fn compiled_snapshot_fork_child_runs_from_its_own_snapshot() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"forked\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\nprocess = true\n",
    );
    write(dir.path(), "src/main.js", b"export default function main() {}\n");
    write(
        dir.path(),
        "src/child.js",
        b"process.on(\"message\", (message) => {\n  process.send(\"compiled:\" + message + \"|argv=\" + process.argv.slice(2).join(\",\"));\n});\n",
    );
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let built =
        build::build_project(&project, &build::BuildOptions::default(), None).map_err(|error| error.to_string())?;
    let artifact =
        serde_json::to_string(&built.path.to_string_lossy().into_owned()).map_err(|error| error.to_string())?;
    let main = format!(
        r#"
import {{ div }} from "korvid";
import {{ fork }} from "node:child_process";

export default async function main(app) {{
  let out = "pending";
  const child = fork("src/child.js", ["arg1"], {{ execPath: {artifact} }});
  child.on("spawn", () => child.send("ping"));
  child.on("message", (message) => {{ out = String(message); }});
  child.on("error", (error) => {{ out = "error:" + error.message; }});
  await app.openWindow({{}}, () => div().child(out));
}}
"#
    );
    let app = Headless::launch(
        &Bundle::new("src/main.js")
            .add_source("src/main.js", main)
            .add_source("src/child.js", "process.on(\"message\", () => {});\n")
            .with_process(korvid::ProcessCapability::Unrestricted),
    )
    .map_err(|error| error.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let tree = app.render(1).map_err(|error| error.to_string())?;
        if tree.contains("compiled:ping|argv=arg1") {
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("compiled fork child did not answer: {tree}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn compiled_snapshot_worker_runs_from_the_restored_program() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"workerprobe\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\n",
    );
    write(
        dir.path(),
        "src/main.js",
        br#"import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default async function main(app) {
  let out = "pending";
  let evalOut = "pending";
  const worker = new Worker("src/worker.js", { workerData: { hello: "compiled" } });
  worker.on("message", (message) => { out = String(message); });
  worker.on("error", (error) => { out = "error:" + error.message; });
  const evalWorker = new Worker(
    'import { parentPort, workerData } from "node:worker_threads";\nparentPort.on("message", (message) => parentPort.postMessage("eval:" + message + "|data=" + workerData.value));',
    { eval: true, workerData: { value: 9 } },
  );
  evalWorker.on("message", (message) => { evalOut = String(message); });
  evalWorker.on("error", (error) => { evalOut = "error:" + error.message; });
  await app.openWindow({}, () => div().child(out + "|" + evalOut));
  worker.postMessage("ping");
  evalWorker.postMessage("ping");
}
"#,
    );
    write(
        dir.path(),
        "src/worker.js",
        b"import { isMainThread, parentPort, workerData } from \"node:worker_threads\";\n\nparentPort.on(\"message\", (message) => {\n  parentPort.postMessage(\"worker:\" + message + \"|data=\" + workerData.hello + \"|main=\" + isMainThread);\n});\n",
    );
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        let tree = app.render(1).map_err(|error| error.to_string())?;
        if tree.contains("worker:ping|data=compiled|main=false") && tree.contains("eval:ping|data=9") {
            return Ok(());
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("compiled worker did not answer: {tree}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn compiled_node_builtins_round_trip_and_launch() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = false\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nimport path from \"node:path\";\nimport { Buffer } from \"node:buffer\";\nimport os from \"node:os\";\nimport { setTimeout as timerSetTimeout } from \"node:timers\";\nimport { performance as perfPerformance } from \"node:perf_hooks\";\nimport { isatty as ttyIsatty } from \"node:tty\";\nimport { isBuiltin as moduleIsBuiltin } from \"node:module\";\nimport { lookup as dnsLookup } from \"node:dns\";\nimport { runInThisContext as vmRunInThisContext } from \"node:vm\";\nimport { StringDecoder as ConformanceStringDecoder } from \"node:string_decoder\";\nimport { channel as diagnosticsChannel } from \"node:diagnostics_channel\";\nimport dgram from \"node:dgram\";\nimport { createReadStream as fsCreateReadStream, mkdirSync as fsMkdirSync, watch as fsWatch } from \"node:fs\";\nimport { createInterface as readlineCreate } from \"node:readline\";\nimport readlinePromises from \"node:readline/promises\";\nimport v8 from \"node:v8\";\nimport process from \"node:process\";\nexport default async function main(app) {\n  const osOk = [os.platform() === process.platform, os.arch() === process.arch, os.EOL.length === (process.platform === \"win32\" ? 2 : 1), typeof timerSetTimeout === \"function\", typeof perfPerformance.now() === \"number\", ttyIsatty(12345) === false, moduleIsBuiltin(\"node:path\") === true, moduleIsBuiltin(\"nope\") === false, typeof dnsLookup === \"function\", vmRunInThisContext(\"1 + 1\") === 2, new ConformanceStringDecoder(\"utf8\").write(\"ok\") === \"ok\", diagnosticsChannel(\"korvid:compiled\").hasSubscribers === false, typeof dgram.createSocket === \"function\", typeof fsMkdirSync === \"function\", typeof readlineCreate === \"function\", typeof readlinePromises.createInterface === \"function\", typeof fsWatch === \"function\", typeof fsCreateReadStream === \"function\", v8.deserialize(v8.serialize({ a: 1 })).a === 1, typeof v8.getHeapStatistics === \"function\"].join(\",\");\n  await app.openWindow({}, () => div().child(path.posix.join(\"a\", \"b\") + \"|\" + Buffer.from(\"ok\").toString(\"hex\") + \"|\" + process.argv.join(\",\") + \"|\" + osOk));\n}\n",
    );
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), vec!["compiled".to_owned(), "--flag".to_owned()]);
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = app.render(1).map_err(|error| error.to_string())?;
    assert!(
        tree.contains(
            "a/b|6f6b|compiled,--flag|true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true,true"
        ),
        "unexpected tree: {tree}"
    );
    Ok(())
}

#[test]
fn compiled_napi_loader_shim_is_a_builtin_not_a_host_module() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = false\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nimport { loadPackageAddon } from \"korvid/napi-loader\";\nexport default async function main(app) {\n  await app.openWindow({}, () => div().child(typeof loadPackageAddon));\n}\n",
    );
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = app.render(1).map_err(|error| error.to_string())?;
    assert!(tree.contains("function"), "unexpected tree: {tree}");
    Ok(())
}

#[test]
fn compiled_web_host_apis_round_trip_and_launch() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = false\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div, useEffect, useState } from \"korvid\";\n\nfunction App() {\n  const [frame, setFrame] = useState(\"waiting\");\n  useEffect(() => {\n    requestAnimationFrame(() => {\n      navigator.clipboard\n        .writeText(\"copied\")\n        .then(() => navigator.clipboard.readText())\n        .then((text) => setFrame(\"frame:\" + text));\n    });\n  }, []);\n  return div().child(frame + \"|\" + typeof navigator.clipboard.writeText);\n}\n\nexport default async function main(app) {\n  await app.openWindow({}, App);\n}\n",
    );
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let first = app.render(1).map_err(|error| error.to_string())?;
    assert!(first.contains("waiting|function"), "unexpected first tree: {first}");
    let second = app.render(1).map_err(|error| error.to_string())?;
    assert!(
        second.contains("frame:copied|function"),
        "unexpected second tree: {second}"
    );
    Ok(())
}

#[test]
fn new_fs_and_disabled_fs_capabilities_round_trip() -> Result<(), String> {
    for (manifest_fs, expected) in [("true", SnapshotFs::Full), ("false", SnapshotFs::Disabled)] {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let manifest = format!(
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = {manifest_fs}\n"
        );
        write(dir.path(), "korvid.toml", manifest.as_bytes());
        write(dir.path(), "src/main.js", b"export default function main() {}\n");
        let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
        let snapshot = snapshot::encode_snapshot(&project, "t", None).map_err(|error| error.to_string())?;
        let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
        let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
        assert_eq!(parsed.fs, expected);
    }
    Ok(())
}

#[test]
fn compiled_storage_capability_round_trips_and_persists() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = false\nstorage = \"data\"\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nexport default async function main(app) {\n  await app.openWindow({}, () => {\n    const before = localStorage.getItem(\"greeting\");\n    localStorage.setItem(\"greeting\", before === null ? \"hello\" : before);\n    return div().child(\"stored=\" + localStorage.getItem(\"greeting\") + \"|before=\" + before);\n  });\n}\n",
    );
    let mut project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.storage, SnapshotStorage::Rooted("data".to_owned()));
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let first = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = first.render(1).map_err(|error| error.to_string())?;
    assert!(
        tree.contains("stored=hello|before=null"),
        "unexpected first tree: {tree}"
    );
    let second = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = second.render(1).map_err(|error| error.to_string())?;
    assert!(
        tree.contains("stored=hello|before=hello"),
        "unexpected second tree: {tree}"
    );
    assert!(
        dir.path().join("data").join("storage.json").is_file(),
        "storage file was not written"
    );

    project.manifest.capabilities.storage = cli::manifest::StorageSetting::Disabled;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.storage, SnapshotStorage::Disabled);
    Ok(())
}

#[test]
fn compiled_net_capability_round_trips_and_blocks_disallowed_hosts() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = false\nnet = \"api.example.com\"\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nexport default async function main(app) {\n  let result = \"\";\n  try {\n    await fetch(\"https://evil.example/data\");\n    result = \"resolved\";\n  } catch (error) {\n    result = error.name + \":\" + error.message;\n  }\n  await app.openWindow({}, () => div().child(result));\n}\n",
    );
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.net, SnapshotNet::AllowList(vec!["api.example.com".to_owned()]));
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let tree = app.render(1).map_err(|error| error.to_string())?;
    assert!(tree.contains("TypeError"), "unexpected tree: {tree}");
    assert!(tree.contains("evil.example"), "unexpected tree: {tree}");
    assert!(tree.contains("not allowed"), "unexpected tree: {tree}");
    Ok(())
}

#[test]
fn changing_a_file_changes_the_payload_but_identical_inputs_do_not() -> Result<(), String> {
    let dir = fixture_project()?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let first = snapshot::encode_snapshot(&project, "t", None).map_err(|error| error.to_string())?;
    let second = snapshot::encode_snapshot(&project, "t", None).map_err(|error| error.to_string())?;
    assert_eq!(first, second);

    write(dir.path(), "assets/note.txt", b"different length");
    let changed = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let third = snapshot::encode_snapshot(&changed, "t", None).map_err(|error| error.to_string())?;
    assert_ne!(first, third);
    Ok(())
}

#[test]
fn example_projects_check_cleanly() -> Result<(), String> {
    let repository = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let (_react_cache, react_store) = react_npm_fixture_store()?;
    let (_wiki_cache, wiki_store) = wiki_npm_fixture_store()?;
    let expected = [
        ("examples/counter", "counter", 1, FileKind::Js),
        ("examples/assets", "assets", 4, FileKind::Js),
        ("examples/host", "host-demo", 1, FileKind::Js),
        ("examples/input", "input-demo", 1, FileKind::Js),
        ("examples/list", "list-demo", 1, FileKind::Js),
        ("examples/kit", "kit-demo", 1, FileKind::Js),
        ("examples/dock", "dock-demo", 1, FileKind::Js),
        // Six app files: main.js, db.js, markdown.js, wikipedia.js, images.js
        // and image-adapter.js.
        ("examples/wiki", "wiki-demo", 6, FileKind::Js),
        ("examples/typescript", "typescript-demo", 2, FileKind::Js),
        // Eight app files (src/*.js/.jsx including refresh.js and
        // refresh.prod.js) plus eight reachable production package files:
        // react/react-reconciler/scheduler/react-refresh entries and their
        // production CJS branches.
        ("examples/react", "react-demo", 16, FileKind::Js),
    ];
    for (relative, name, file_count, entry_kind) in expected {
        let root = repository.join(relative);
        let (report, project) = match relative {
            "examples/react" => (
                check::check_with_store(&root, &react_store).map_err(|error| format!("{relative}: {error}"))?,
                Project::load_with_store_env(&root, &react_store, cli::NodeEnv::Production)
                    .map_err(|error| format!("{relative}: {error}"))?,
            ),
            "examples/wiki" => (
                check::check_with_store(&root, &wiki_store).map_err(|error| format!("{relative}: {error}"))?,
                Project::load_with_store(&root, &wiki_store).map_err(|error| format!("{relative}: {error}"))?,
            ),
            _ => (
                check::check(&root).map_err(|error| format!("{relative}: {error}"))?,
                Project::load(&root).map_err(|error| format!("{relative}: {error}"))?,
            ),
        };
        assert_eq!(report.name, name, "{relative}");
        assert_eq!(report.files, file_count, "{relative}");
        assert!(report.payload_len > 0, "{relative}");
        let entry = project
            .files
            .iter()
            .find(|file| file.path == project.entry())
            .ok_or_else(|| format!("{relative}: entry missing"))?;
        assert_eq!(entry.kind, entry_kind, "{relative}");
    }
    Ok(())
}

#[test]
fn compiled_host_payload_loads_with_host_modules() -> Result<(), String> {
    let root = repository().join("examples").join("host");
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(&root, Vec::new());
    let mut host = HostBuilder::new();
    register_host_demo(&mut host).map_err(|error| format!("register failed: {error}"))?;
    let app = Headless::launch_with_host(&bundle, host).map_err(|error| error.to_string())?;
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the host demo must open a window".to_owned())?;
    let tree = app.render(window)?;
    assert!(tree.contains(&format!("platform: {}", std::env::consts::OS)), "{tree}");
    assert!(tree.contains(&format!("pid: {}", std::process::id())), "{tree}");
    assert!(tree.contains("hook: installed by the host launch hook"), "{tree}");
    Ok(())
}

#[test]
fn compiled_react_example_renders_headlessly() -> Result<(), String> {
    let (_cache, store) = react_npm_fixture_store()?;
    let root = repository().join("examples").join("react");
    let project =
        Project::load_with_store_env(&root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(&root, Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the react example must open a window".to_owned())?;
    let tree = app.render(window)?;
    assert!(tree.contains("React on Korvid"), "{tree}");
    assert!(tree.contains("korvid/react adapter"), "{tree}");
    Ok(())
}

#[test]
fn kit_module_compiles_and_runs_headlessly() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"kit-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    );
    write(
        dir.path(),
        "src/main.js",
        br##"import { div } from "korvid";
import { getTheme, onThemeChange, setTheme } from "korvid/kit";

export default async function main(app) {
  let changes = 0;
  onThemeChange(() => {
    changes += 1;
  });
  setTheme({ mode: "dark", accent: "#4f8cff", scrollbar: "always" });
  const theme = getTheme();
  await app.openWindow({ title: "Kit", width: 400, height: 300 }, () =>
    div()
      .id("scroller")
      .size(400, 300)
      .overflowYScroll()
      .child(div().size(400, 600).child("theme=" + theme.mode + ":" + theme.accent + ":changes=" + changes)),
  );
}
"##,
    );
    check::check(dir.path()).map_err(|error| format!("check failed: {error}"))?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the kit project must open a window".to_owned())?;
    let tree = app.render(window)?;
    assert!(tree.contains("theme=dark:#4f8cff:changes=1"), "{tree}");
    Ok(())
}

#[test]
fn dom_module_compiles_and_runs_headlessly() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"dom-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    );
    write(
        dir.path(),
        "src/main.js",
        br##"import { div } from "korvid";
import { setViewport } from "korvid/dom";

export default async function main(app) {
  setViewport(400, 300);
  const style = document.createElement("style");
  style.textContent = "body { margin: 0; } #box { width: 120px; height: 40px; background-color: #112233; }";
  document.head.appendChild(style);
  const box = document.createElement("div");
  box.id = "box";
  document.body.appendChild(box);
  const rect = box.getBoundingClientRect();
  const color = getComputedStyle(box).getPropertyValue("background-color");
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, () =>
    div().child("rect=" + [rect.x, rect.y, rect.width, rect.height].join(",")).child("color=" + color),
  );
}
"##,
    );
    check::check(dir.path()).map_err(|error| format!("check failed: {error}"))?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the dom project must open a window".to_owned())?;
    let tree = app.render(window)?;
    assert!(tree.contains("rect=0,0,120,40"), "{tree}");
    assert!(tree.contains("color=rgb(17, 34, 51)"), "{tree}");
    Ok(())
}

#[test]
fn module_top_level_navigator_reads_compile_and_match_runtime() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"nav-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    );
    write(
        dir.path(),
        "src/main.js",
        br##"import { div } from "korvid";
import { userAgent, platform, language, touchPoints, processPlatform, processArch, processVersion, processKorvid } from "./probe.js";

export default async function main(app) {
  await app.openWindow({ title: "nav", width: 400, height: 300 }, () =>
    div()
      .child("ua=" + userAgent)
      .child("platform=" + platform)
      .child("language=" + language)
      .child("touch=" + touchPoints)
      .child("nodePlatform=" + processPlatform)
      .child("nodeArch=" + processArch)
      .child("nodeVersion=" + processVersion)
      .child("nodeKorvid=" + processKorvid),
  );
}
"##,
    );
    write(
        dir.path(),
        "src/probe.js",
        br##"// Top-level navigator/process reads evaluate at build time (host-free, ADR 017).
export const userAgent = navigator.userAgent;
export const platform = navigator.platform;
export const language = navigator.language.toLowerCase();
export const touchPoints = navigator.maxTouchPoints;
export const processPlatform = process.platform;
export const processArch = process.arch;
export const processVersion = process.version;
export const processKorvid = process.versions.korvid;
"##,
    );
    check::check(dir.path()).map_err(|error| format!("check failed: {error}"))?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the navigator project must open a window".to_owned())?;
    let tree = app.render(window)?;
    let user_agent = format!("ua=Korvid/{}", korvid::prelude_source::HOST_VERSION);
    let platform = format!("platform={}", korvid::prelude_source::NAVIGATOR_PLATFORM);
    assert!(tree.contains(&user_agent), "{tree}");
    assert!(tree.contains(&platform), "{tree}");
    assert!(tree.contains("language=en-us"), "{tree}");
    assert!(tree.contains("touch=0"), "{tree}");
    let node_platform = format!("nodePlatform={}", korvid::prelude_source::PROCESS_PLATFORM);
    let node_arch = format!("nodeArch={}", korvid::prelude_source::PROCESS_ARCH);
    let node_version = format!("nodeVersion=v{}", korvid::prelude_source::HOST_VERSION);
    let node_korvid = format!("nodeKorvid={}", korvid::prelude_source::HOST_VERSION);
    assert!(tree.contains(&node_platform), "{tree}");
    assert!(tree.contains(&node_arch), "{tree}");
    assert!(tree.contains(&node_version), "{tree}");
    assert!(tree.contains(&node_korvid), "{tree}");
    Ok(())
}

#[test]
fn module_top_level_match_media_compiles_and_syncs_to_the_runtime_viewport() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"media-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    );
    write(
        dir.path(),
        "src/main.js",
        br##"import { div } from "korvid";
import { setViewport } from "korvid/dom";
import { list, changes } from "./probe.js";

export default async function main(app) {
  // The build-time list evaluated against the default 800x600 viewport;
  // resizing to 400x300 flips (min-width: 600px) and dispatches change.
  const before = list.matches;
  setViewport(400, 300);
  await app.openWindow({ title: "media", width: 400, height: 300 }, () =>
    div()
      .child("before=" + before)
      .child("after=" + list.matches)
      .child("media=" + list.media)
      .child("changes=" + changes.length)
      .child("changeMatches=" + (changes[0] && changes[0].matches)),
  );
}
"##,
    );
    write(
        dir.path(),
        "src/probe.js",
        br##"// Top-level matchMedia evaluates at build time against the default
// 800x600 viewport (host-free, ADR 017) and is carried in the snapshot.
export const list = window.matchMedia("(min-width: 600px)");
export const changes = [];
list.addListener((event) => changes.push({ matches: event.matches, media: event.media }));
"##,
    );
    check::check(dir.path()).map_err(|error| format!("check failed: {error}"))?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "x86_64-pc-windows-msvc", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let app = Headless::launch(&bundle).map_err(|error| error.to_string())?;
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the media project must open a window".to_owned())?;
    let tree = app.render(window)?;
    assert!(tree.contains("before=true"), "{tree}");
    assert!(tree.contains("after=false"), "{tree}");
    assert!(tree.contains("media=(min-width: 600px)"), "{tree}");
    assert!(tree.contains("changes=1"), "{tree}");
    assert!(tree.contains("changeMatches=false"), "{tree}");
    Ok(())
}

#[test]
fn compiled_errors_keep_project_relative_paths() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nfs = false\n",
    );
    write(
        dir.path(),
        "src/main.js",
        b"export default function main(app) {\n  throw new Error(\"boom\");\n}\n",
    );
    let source_bundle = korvid::Bundle::new("src/main.js").add_source(
        "src/main.js",
        "export default function main(app) {\n  throw new Error(\"boom\");\n}\n",
    );
    let source_error = Headless::launch(&source_bundle)
        .map(|_| String::new())
        .unwrap_or_else(|error| error.to_string());
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(dir.path(), Vec::new());
    let error = match Headless::launch(&bundle) {
        Ok(_) => return Err("main() throwing must fail startup".to_owned()),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("boom"), "{error}");
    assert!(error.contains("2:"), "{error}");
    assert_eq!(
        error.replace("boom", ""),
        source_error.replace("boom", ""),
        "compiled stack matches source stack"
    );
    Ok(())
}

fn to_korvid_kind(kind: FileKind) -> korvid::FileKind {
    match kind {
        FileKind::Js => korvid::FileKind::Js,
        FileKind::Json => korvid::FileKind::Json,
        FileKind::Text => korvid::FileKind::Text,
        FileKind::Bytes => korvid::FileKind::Bytes,
    }
}

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn disk_config(root: &Path, project: &Project) -> korvid::DiskConfig {
    let mut includes = project.manifest.build.include.clone();
    for test in cli::project::TEST_INCLUDES {
        if !includes.iter().any(|include| include == *test) {
            includes.push((*test).to_owned());
        }
    }
    korvid::DiskConfig {
        root: root.to_path_buf(),
        name: project.manifest.package.name.clone(),
        entry: project.manifest.package.entry.clone(),
        includes,
        fs: None,
        storage: None,
        net: None,
        net_listen: None,
        process: None,
        modules: project.manifest.module_aliases(true),
        resolved_imports: project.resolved_imports.clone(),
        package_roots: project
            .package_roots
            .iter()
            .map(|root| korvid::disk::DiskPackageRoot {
                prefix: root.prefix.clone(),
                dir: root.dir.clone(),
                files: root.files.clone(),
                package_type: root.package_type.clone(),
                esm_files: root.esm_files.clone(),
            })
            .collect(),
        node_env: project.node_env.into(),
        watch: false,
        native_assets: project.native_assets.iter().map(|entry| entry.asset.clone()).collect(),
    }
}

#[test]
fn example_tests_run_through_the_headless_test_runner() -> Result<(), String> {
    let (_react_cache, react_store) = react_npm_fixture_store()?;
    for (relative, expected_passed) in [
        ("examples/counter", 3),
        ("examples/input", 2),
        ("examples/list", 3),
        ("examples/kit", 2),
        ("examples/dock", 2),
        ("examples/typescript", 2),
        ("examples/react", 19),
    ] {
        let root = repository().join(relative);
        let project = if relative == "examples/react" {
            Project::load_with_store(&root, &react_store)
        } else {
            Project::load(&root)
        }
        .map_err(|error| format!("{relative}: {error}"))?;
        let tests = cli::project::discover_test_files(&root).map_err(|error| error.to_string())?;
        check::verify_project(&project).map_err(|error| error.to_string())?;
        check::verify_test_files(&project, &tests).map_err(|error| error.to_string())?;
        let test_module = tests
            .iter()
            .find(|file| cli::project::is_test_module(&file.path))
            .ok_or_else(|| format!("{relative}: no test module discovered"))?;
        let test_path = test_module.path.clone();
        let bundle = disk_config(&root, &project)
            .load_bundle(Vec::new())
            .map_err(|error| error.to_string())?;
        assert!(
            bundle.files().iter().any(|file| file.path == test_path),
            "{relative}: the disk bundle carries the test module"
        );
        let host = HostBuilder::new();
        let report = korvid::testing::run_tests(&bundle, host).map_err(|error| error.to_string())?;
        assert_eq!(report.files, 1, "{relative}");
        assert_eq!(
            report.failed(),
            0,
            "{relative}: {}",
            korvid::testing::format_report(&report)
        );
        assert_eq!(
            report.passed(),
            expected_passed,
            "{relative}: {}",
            korvid::testing::format_report(&report)
        );
    }
    Ok(())
}

#[test]
fn typescript_fixture_checks_compiles_and_runs_from_disk() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("fixtures")
        .join("typescript");
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let report = check::check(&root).map_err(|error| error.to_string())?;
    assert_eq!(report.name, "typescript-fixture");
    assert_eq!(report.tests, 1);
    let declaration = project
        .files
        .iter()
        .find(|file| file.path == "src/types.d.ts")
        .ok_or_else(|| "the fixture carries its declaration asset".to_owned())?;
    assert_eq!(declaration.kind, FileKind::Bytes);

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert!(
        parsed.files.iter().all(|file| file.kind != korvid::FileKind::Js),
        "compiled snapshots carry no JS/TS module entries"
    );
    assert!(
        parsed.files.iter().any(|file| file.path == "src/types.d.ts"),
        "declaration assets stay in the snapshot"
    );
    let compiled_bundle = parsed.into_bundle(&root, Vec::new());
    Headless::launch(&compiled_bundle).map_err(|error| error.to_string())?;

    // A source payload stores transpiled JavaScript under the original TS key.
    let source_payload = snapshot::encode_payload(&project, "t", None).map_err(|error| error.to_string())?;
    let source_snapshot = Snapshot::parse(&source_payload).map_err(|error| error.to_string())?;
    let main = source_snapshot
        .files
        .iter()
        .find(|file| file.path == "src/main.ts")
        .ok_or_else(|| "the source payload carries src/main.ts".to_owned())?;
    assert_eq!(main.kind, korvid::FileKind::Js);
    let main_source = std::str::from_utf8(&main.bytes).map_err(|error| error.to_string())?;
    assert!(!main_source.contains(": unknown"), "{main_source}");
    assert!(main_source.contains("export default function main"), "{main_source}");

    let disk_bundle = disk_config(&root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    Headless::launch(&disk_bundle).map_err(|error| error.to_string())?;
    let report = korvid::testing::run_tests(&disk_bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 1);
    assert_eq!(report.failed(), 0, "{}", korvid::testing::format_report(&report));
    assert_eq!(report.passed(), 1, "{}", korvid::testing::format_report(&report));
    Ok(())
}

#[test]
fn typescript_template_scaffolds_and_runs_its_tests() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path().join("typescript-template");
    let created = cli::commands::init_with_template(&root, cli::commands::InitTemplate::TypeScript)
        .map_err(|error| error.to_string())?;
    assert!(created.contains(&PathBuf::from("src/main.ts")));
    assert!(created.contains(&PathBuf::from("tests/counter.test.ts")));
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let report = check::check(&root).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 3);
    assert_eq!(report.tests, 1);
    let bundle = disk_config(&root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let ran = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(
        ran.failed(),
        0,
        "typescript template: {}",
        korvid::testing::format_report(&ran)
    );
    assert_eq!(
        ran.passed(),
        2,
        "typescript template: {}",
        korvid::testing::format_report(&ran)
    );
    Ok(())
}

#[test]
fn react_template_scaffolds_and_runs_its_test() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path().join("react-template");
    let created = cli::commands::init_with_template(&root, cli::commands::InitTemplate::React)
        .map_err(|error| error.to_string())?;
    assert!(created.contains(&PathBuf::from("src/app.jsx")));
    assert!(created.contains(&PathBuf::from("src/refresh.js")));
    assert!(created.contains(&PathBuf::from("src/refresh.prod.js")));
    assert!(created.contains(&PathBuf::from("korvid.lock")));
    assert!(
        !created.iter().any(|path| path.starts_with("src/vendor")),
        "the template must not scaffold vendor files: {created:?}"
    );
    assert!(!root.join("src/vendor").exists());
    assert!(root.join("korvid.lock").is_file());
    let manifest = cli::manifest::Manifest::load(&root).map_err(|error| error.to_string())?;
    let dependencies: Vec<(&str, &str)> = manifest
        .dependencies
        .iter()
        .map(|(name, spec)| (name.as_str(), spec.version.as_str()))
        .collect();
    assert_eq!(
        dependencies,
        vec![
            ("react", "19.3.1"),
            ("react-reconciler", "0.34.0"),
            ("react-refresh", "0.17.0"),
            ("scheduler", "0.28.0")
        ]
    );
    let modules: Vec<(&str, &str)> = manifest
        .modules
        .iter()
        .map(|(name, target)| (name.as_str(), target.as_str()))
        .collect();
    assert_eq!(modules, vec![("korvid-refresh", "src/refresh.prod.js")]);
    let dev_modules: Vec<(&str, &str)> = manifest
        .dev
        .modules
        .iter()
        .map(|(name, target)| (name.as_str(), target.as_str()))
        .collect();
    assert_eq!(dev_modules, vec![("korvid-refresh", "src/refresh.js")]);
    let renderer = std::fs::read_to_string(root.join("src/renderer.js")).map_err(|error| error.to_string())?;
    assert!(renderer.contains(REACT_RECONCILER_DEFAULT_IMPORT), "{renderer}");
    assert!(!renderer.contains(REACT_RECONCILER_NAMED_IMPORT), "{renderer}");
    assert!(
        renderer.contains("import RefreshRuntime from \"korvid-refresh\";"),
        "{renderer}"
    );
    assert!(!renderer.contains("react-refresh/runtime"), "{renderer}");
    let refresh = std::fs::read_to_string(root.join("src/refresh.js")).map_err(|error| error.to_string())?;
    assert!(refresh.contains("react-refresh/runtime"), "{refresh}");
    let refresh_prod = std::fs::read_to_string(root.join("src/refresh.prod.js")).map_err(|error| error.to_string())?;
    assert!(refresh_prod.contains("export default null"), "{refresh_prod}");

    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    extract_react_npm_fixture(&store)?;
    let project = Project::load_with_store(&root, &store).map_err(|error| error.to_string())?;
    assert_eq!(project.node_env, cli::NodeEnv::Development);
    check::verify_project(&project).map_err(|error| error.to_string())?;
    compile::compile_project(&project).map_err(|error| error.to_string())?;
    let report = check::check_with_store(&root, &store).map_err(|error| error.to_string())?;
    // Seven app/asset files plus eight reachable React package files (entry and
    // production CJS branch each; dead development branches are pruned).
    assert_eq!(report.files, 15);
    assert_eq!(report.tests, 1);
    let virtual_paths: Vec<&str> = project
        .files
        .iter()
        .filter(|file| file.path.starts_with("node_modules/.korvid/"))
        .map(|file| file.path.as_str())
        .collect();
    for expected in [
        "node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/runtime.js",
        "node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/cjs/react-refresh-runtime.development.js",
    ] {
        assert!(
            virtual_paths.contains(&expected),
            "missing reachable package file {expected} in {virtual_paths:?}"
        );
    }
    assert!(
        !virtual_paths.contains(
            &"node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/cjs/react-refresh-runtime.production.js"
        ),
        "statically dead react-refresh production runtime must not be bundled: {virtual_paths:?}"
    );
    let production =
        Project::load_with_store_env(&root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(production.node_env, cli::NodeEnv::Production);
    let production_paths: Vec<&str> = production
        .files
        .iter()
        .filter(|file| file.path.starts_with("node_modules/.korvid/"))
        .map(|file| file.path.as_str())
        .collect();
    assert!(
        production_paths.contains(
            &"node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/cjs/react-refresh-runtime.production.js"
        ),
        "production graph must include react-refresh's production branch: {production_paths:?}"
    );
    assert!(
        !production_paths.contains(
            &"node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/cjs/react-refresh-runtime.development.js"
        ),
        "statically dead react-refresh development runtime must not be bundled in production: {production_paths:?}"
    );
    assert!(production.files.iter().any(|file| file.path == "src/refresh.js"));
    assert!(production.files.iter().any(|file| file.path == "src/refresh.prod.js"));
    let bundle = disk_config(&root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let ran = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(ran.files, 1, "react template: {}", korvid::testing::format_report(&ran));
    assert_eq!(
        ran.failed(),
        0,
        "react template: {}",
        korvid::testing::format_report(&ran)
    );
    assert_eq!(
        ran.passed(),
        2,
        "react template: {}",
        korvid::testing::format_report(&ran)
    );
    Ok(())
}

#[test]
fn example_host_tests_use_the_host_crate_modules() -> Result<(), String> {
    let root = repository().join("examples").join("host");
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let tests = cli::project::discover_test_files(&root).map_err(|error| error.to_string())?;
    check::verify_project(&project).map_err(|error| error.to_string())?;
    check::verify_test_files(&project, &tests).map_err(|error| error.to_string())?;
    let bundle = disk_config(&root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let mut host = HostBuilder::new();
    register_host_demo(&mut host).map_err(|error| format!("register failed: {error}"))?;
    let report = korvid::testing::run_tests(&bundle, host).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 1);
    assert_eq!(report.failed(), 0, "{}", korvid::testing::format_report(&report));
    assert_eq!(report.passed(), 1, "{}", korvid::testing::format_report(&report));
    Ok(())
}

#[test]
fn example_host_crate_registers_through_the_headless_host() -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("host");
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let mut bundle = Bundle::new(project.entry());
    for file in &project.files {
        bundle = bundle.add_file(file.path.clone(), to_korvid_kind(file.kind), file.bytes.clone());
    }
    let mut host = HostBuilder::new();
    register_host_demo(&mut host).map_err(|error| format!("register failed: {error}"))?;
    let app = Headless::launch_with_host(&bundle, host).map_err(|error| error.to_string())?;
    let tree = app.render(1)?;
    assert!(tree.contains(&format!("platform: {}", std::env::consts::OS)), "{tree}");
    assert!(tree.contains(&format!("arch: {}", std::env::consts::ARCH)), "{tree}");
    assert!(tree.contains(&format!("pid: {}", std::process::id())), "{tree}");
    assert!(tree.contains("hook: installed by the host launch hook"), "{tree}");
    assert!(tree.contains("Clicks: 0"), "{tree}");
    Ok(())
}

fn string_map(entries: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
    entries
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn package_integrity(name: &str, version: &str) -> String {
    deps::sri_sha512(format!("{name}@{version}").as_bytes())
}

fn locked_package(name: &str, version: &str, dependencies: &[(&str, &str)], dev: bool) -> deps::LockedPackage {
    deps::LockedPackage {
        name: name.to_owned(),
        version: version.to_owned(),
        resolved: format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"),
        integrity: package_integrity(name, version),
        dependencies: string_map(dependencies),
        dev,
        optional: false,
        os: None,
        cpu: None,
        libc: None,
    }
}

const ADDON_SOURCE: &str = r##"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#define KORVID_EXPORT __declspec(dllexport)
static void *korvid_lookup(const char *name) {
  return (void *)GetProcAddress(GetModuleHandleA(NULL), name);
}
#else
#include <dlfcn.h>
#define KORVID_EXPORT __attribute__((visibility("default")))
static void *korvid_lookup(const char *name) { return dlsym(RTLD_DEFAULT, name); }
#endif

typedef void *napi_env;
typedef void *napi_value;
typedef void *napi_callback_info;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
typedef struct {
  const char *utf8name;
  napi_value name;
  napi_callback method;
  napi_callback getter;
  napi_callback setter;
  napi_value value;
  uint32_t attributes;
  void *data;
} napi_property_descriptor;
typedef struct {
  uint64_t lower;
  uint64_t upper;
} napi_type_tag;

struct api {
  int (*create_string_utf8)(napi_env, const char *, size_t, napi_value *);
  int (*get_value_string_utf16)(napi_env, napi_value, uint16_t *, size_t, size_t *);
  int (*create_symbol)(napi_env, napi_value, napi_value *);
  int (*type_of)(napi_env, napi_value, int *);
  int (*create_object)(napi_env, napi_value *);
  int (*set_named_property)(napi_env, napi_value, const char *, napi_value);
  int (*get_named_property)(napi_env, napi_value, const char *, napi_value *);
  int (*has_own_property)(napi_env, napi_value, napi_value, bool *);
  int (*create_bigint_words)(napi_env, int, size_t, const uint64_t *, napi_value *);
  int (*get_value_bigint_words)(napi_env, napi_value, int *, size_t *, uint64_t *);
  int (*create_date)(napi_env, double, napi_value *);
  int (*is_date)(napi_env, napi_value, bool *);
  int (*get_date_value)(napi_env, napi_value, double *);
  int (*create_external)(napi_env, void *, void *, void *, napi_value *);
  int (*get_value_external)(napi_env, napi_value, void **);
  int (*create_external_arraybuffer)(napi_env, void *, size_t, void *, void *, napi_value *);
  int (*get_arraybuffer_info)(napi_env, napi_value, void **, size_t *);
  int (*create_external_buffer)(napi_env, size_t, void *, void *, void *, napi_value *);
  int (*get_buffer_info)(napi_env, napi_value, void **, size_t *);
  int (*create_arraybuffer)(napi_env, size_t, void **, napi_value *);
  int (*detach_arraybuffer)(napi_env, napi_value);
  int (*is_detached_arraybuffer)(napi_env, napi_value, bool *);
  int (*type_tag_object)(napi_env, napi_value, const napi_type_tag *);
  int (*check_object_type_tag)(napi_env, napi_value, const napi_type_tag *, bool *);
  int (*run_script)(napi_env, napi_value, napi_value *);
  int (*adjust_external_memory)(napi_env, int64_t, int64_t *);
  int (*define_class)(napi_env, const char *, size_t, napi_callback, void *, size_t,
                      const napi_property_descriptor *, napi_value *);
  int (*new_instance)(napi_env, napi_value, size_t, const napi_value *, napi_value *);
  int (*instanceof)(napi_env, napi_value, napi_value, bool *);
  int (*call_function)(napi_env, napi_value, napi_value, size_t, const napi_value *, napi_value *);
  int (*get_value_int32)(napi_env, napi_value, int32_t *);
  int (*create_int32)(napi_env, int32_t, napi_value *);
  int (*create_function)(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
  int (*get_cb_info)(napi_env, napi_callback_info, size_t *, napi_value *, napi_value *, void **);
  int (*create_promise)(napi_env, void **, napi_value *);
  int (*resolve_deferred)(napi_env, void *, napi_value);
  int (*create_async_work)(napi_env, napi_value, napi_value, void *, void *, void *, void **);
  int (*delete_async_work)(napi_env, void *);
  int (*queue_async_work)(napi_env, void *);
  int (*cancel_async_work)(napi_env, void *);
  int (*create_threadsafe_function)(napi_env, napi_value, napi_value, napi_value, size_t, size_t,
                                    void *, void *, void *, void *, void **);
  int (*get_threadsafe_function_context)(void *, void **);
  int (*call_threadsafe_function)(void *, void *, int);
  int (*acquire_threadsafe_function)(void *);
  int (*release_threadsafe_function)(void *, int);
  int (*ref_threadsafe_function)(napi_env, void *);
  int (*unref_threadsafe_function)(napi_env, void *);
  int (*async_init)(napi_env, napi_value, napi_value, void **);
  int (*async_destroy)(napi_env, void *);
  int (*make_callback)(napi_env, void *, napi_value, napi_value, size_t, const napi_value *, napi_value *);
  int (*open_callback_scope)(napi_env, napi_value, void *, void **);
  int (*close_callback_scope)(napi_env, void *);
  int (*add_async_cleanup_hook)(napi_env, void *, void *, void **);
  int (*remove_async_cleanup_hook)(void *);
  int (*get_value_string_utf8)(napi_env, napi_value, char *, size_t, size_t *);
  int (*add_env_cleanup_hook)(napi_env, void (*)(void *), void *);
  int (*add_finalizer)(napi_env, napi_value, void *, void *, void *, void **);
};

static struct api *g_api;

static int load_api(struct api *api) {
#define LOAD(field, name)                                                   \
  do {                                                                      \
    *(void **)(&api->field) = korvid_lookup(name);                          \
    if (!api->field) return -1;                                             \
  } while (0)
  LOAD(create_string_utf8, "napi_create_string_utf8");
  LOAD(get_value_string_utf16, "napi_get_value_string_utf16");
  LOAD(create_symbol, "napi_create_symbol");
  LOAD(type_of, "napi_typeof");
  LOAD(create_object, "napi_create_object");
  LOAD(set_named_property, "napi_set_named_property");
  LOAD(get_named_property, "napi_get_named_property");
  LOAD(has_own_property, "napi_has_own_property");
  LOAD(create_bigint_words, "napi_create_bigint_words");
  LOAD(get_value_bigint_words, "napi_get_value_bigint_words");
  LOAD(create_date, "napi_create_date");
  LOAD(is_date, "napi_is_date");
  LOAD(get_date_value, "napi_get_date_value");
  LOAD(create_external, "napi_create_external");
  LOAD(get_value_external, "napi_get_value_external");
  LOAD(create_external_arraybuffer, "napi_create_external_arraybuffer");
  LOAD(get_arraybuffer_info, "napi_get_arraybuffer_info");
  LOAD(create_external_buffer, "napi_create_external_buffer");
  LOAD(get_buffer_info, "napi_get_buffer_info");
  LOAD(create_arraybuffer, "napi_create_arraybuffer");
  LOAD(detach_arraybuffer, "napi_detach_arraybuffer");
  LOAD(is_detached_arraybuffer, "napi_is_detached_arraybuffer");
  LOAD(type_tag_object, "napi_type_tag_object");
  LOAD(check_object_type_tag, "napi_check_object_type_tag");
  LOAD(run_script, "napi_run_script");
  LOAD(adjust_external_memory, "napi_adjust_external_memory");
  LOAD(define_class, "napi_define_class");
  LOAD(new_instance, "napi_new_instance");
  LOAD(instanceof, "napi_instanceof");
  LOAD(call_function, "napi_call_function");
  LOAD(get_value_int32, "napi_get_value_int32");
  LOAD(create_int32, "napi_create_int32");
  LOAD(create_function, "napi_create_function");
  LOAD(get_cb_info, "napi_get_cb_info");
  LOAD(create_promise, "napi_create_promise");
  LOAD(resolve_deferred, "napi_resolve_deferred");
  LOAD(create_async_work, "napi_create_async_work");
  LOAD(delete_async_work, "napi_delete_async_work");
  LOAD(queue_async_work, "napi_queue_async_work");
  LOAD(cancel_async_work, "napi_cancel_async_work");
  LOAD(create_threadsafe_function, "napi_create_threadsafe_function");
  LOAD(get_threadsafe_function_context, "napi_get_threadsafe_function_context");
  LOAD(call_threadsafe_function, "napi_call_threadsafe_function");
  LOAD(acquire_threadsafe_function, "napi_acquire_threadsafe_function");
  LOAD(release_threadsafe_function, "napi_release_threadsafe_function");
  LOAD(ref_threadsafe_function, "napi_ref_threadsafe_function");
  LOAD(unref_threadsafe_function, "napi_unref_threadsafe_function");
  LOAD(async_init, "napi_async_init");
  LOAD(async_destroy, "napi_async_destroy");
  LOAD(make_callback, "napi_make_callback");
  LOAD(open_callback_scope, "napi_open_callback_scope");
  LOAD(close_callback_scope, "napi_close_callback_scope");
  LOAD(add_async_cleanup_hook, "napi_add_async_cleanup_hook");
  LOAD(remove_async_cleanup_hook, "napi_remove_async_cleanup_hook");
  LOAD(get_value_string_utf8, "napi_get_value_string_utf8");
  LOAD(add_env_cleanup_hook, "napi_add_env_cleanup_hook");
  LOAD(add_finalizer, "napi_add_finalizer");
#undef LOAD
  return 0;
}

static napi_value add_callback(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2];
  if (g_api->get_cb_info(env, info, &argc, argv, NULL, NULL) != 0 || argc < 2) return NULL;
  int32_t left = 0;
  int32_t right = 0;
  if (g_api->get_value_int32(env, argv[0], &left) != 0) return NULL;
  if (g_api->get_value_int32(env, argv[1], &right) != 0) return NULL;
  napi_value result = NULL;
  if (g_api->create_int32(env, left + right, &result) != 0) return NULL;
  return result;
}

static napi_value seven_callback(napi_env env, napi_callback_info info) {
  (void)info;
  napi_value result = NULL;
  if (g_api->create_int32(env, 7, &result) != 0) return NULL;
  return result;
}

static napi_value ctor_callback(napi_env env, napi_callback_info info) {
  (void)env;
  (void)info;
  return NULL;
}

struct async_job {
  int32_t left;
  int32_t right;
  int32_t result;
  void *deferred;
  void *work;
};

static void async_execute(napi_env env, void *data) {
  (void)env;
  struct async_job *job = (struct async_job *)data;
  job->result = job->left + job->right;
}

static void async_complete(napi_env env, int status, void *data) {
  struct async_job *job = (struct async_job *)data;
  if (status == 0) {
    napi_value value = NULL;
    if (g_api->create_int32(env, job->result, &value) == 0) {
      g_api->resolve_deferred(env, job->deferred, value);
    }
  }
  g_api->delete_async_work(env, job->work);
  free(job);
}

static napi_value async_add_callback(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2];
  if (g_api->get_cb_info(env, info, &argc, argv, NULL, NULL) != 0 || argc < 2) return NULL;
  int32_t left = 0;
  int32_t right = 0;
  if (g_api->get_value_int32(env, argv[0], &left) != 0) return NULL;
  if (g_api->get_value_int32(env, argv[1], &right) != 0) return NULL;
  struct async_job *job = (struct async_job *)calloc(1, sizeof(*job));
  if (!job) return NULL;
  job->left = left;
  job->right = right;
  napi_value promise = NULL;
  if (g_api->create_promise(env, &job->deferred, &promise) != 0) {
    free(job);
    return NULL;
  }
  if (g_api->create_async_work(env, NULL, NULL, async_execute, async_complete, job, &job->work) != 0) {
    free(job);
    return NULL;
  }
  if (g_api->queue_async_work(env, job->work) != 0) {
    free(job);
    return NULL;
  }
  return promise;
}

typedef struct {
  void *deferred;
  int32_t result;
} tsfn_job;

static void tsfn_call_js(napi_env env, napi_value js_callback, void *context, void *data) {
  (void)js_callback;
  tsfn_job *job = (tsfn_job *)data;
  if (job == NULL || context != job) {
    free(job);
    return;
  }
  napi_value value = NULL;
  if (g_api->create_int32(env, job->result, &value) == 0) {
    g_api->resolve_deferred(env, job->deferred, value);
  }
  free(job);
}

static napi_value tsfn_add_callback(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2];
  if (g_api->get_cb_info(env, info, &argc, argv, NULL, NULL) != 0 || argc < 2) return NULL;
  int32_t left = 0;
  int32_t right = 0;
  if (g_api->get_value_int32(env, argv[0], &left) != 0) return NULL;
  if (g_api->get_value_int32(env, argv[1], &right) != 0) return NULL;
  tsfn_job *job = (tsfn_job *)calloc(1, sizeof(*job));
  if (!job) return NULL;
  job->result = left + right;
  napi_value promise = NULL;
  if (g_api->create_promise(env, &job->deferred, &promise) != 0) {
    free(job);
    return NULL;
  }
  void *tsfn = NULL;
  if (g_api->create_threadsafe_function(env, NULL, NULL, NULL, 0, 1, NULL, NULL, job, tsfn_call_js, &tsfn) != 0) {
    free(job);
    return NULL;
  }
  void *context = NULL;
  if (g_api->get_threadsafe_function_context(tsfn, &context) != 0 || context != job) {
    free(job);
    return NULL;
  }
  g_api->unref_threadsafe_function(env, tsfn);
  g_api->ref_threadsafe_function(env, tsfn);
  if (g_api->call_threadsafe_function(tsfn, job, 0) != 0) {
    free(job);
    return NULL;
  }
  if (g_api->release_threadsafe_function(tsfn, 0) != 0) {
    free(job);
    return NULL;
  }
  return promise;
}

static void cleanup_dummy(void *handle, void *data) {
  (void)handle;
  (void)data;
}

struct teardown_probe {
  char *hook_path;
  char *final_path;
};

static void write_marker(const char *path, const char *text) {
  FILE *file = fopen(path, "wb");
  if (file) {
    fputs(text, file);
    fclose(file);
  }
}

static void cleanup_probe_cb(void *arg) {
  struct teardown_probe *probe = (struct teardown_probe *)arg;
  if (probe) {
    write_marker(probe->hook_path, "hook");
    free(probe->hook_path);
  }
}

static void finalizer_probe_cb(napi_env env, void *data, void *hint) {
  (void)env;
  (void)hint;
  struct teardown_probe *probe = (struct teardown_probe *)data;
  if (probe) {
    write_marker(probe->final_path, "finalizer");
    free(probe->final_path);
    free(probe);
  }
}

static napi_value teardown_probe_callback(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2];
  if (g_api->get_cb_info(env, info, &argc, argv, NULL, NULL) != 0 || argc < 2) return NULL;
  char *paths[2] = {NULL, NULL};
  for (int index = 0; index < 2; index++) {
    size_t length = 0;
    if (g_api->get_value_string_utf8(env, argv[index], NULL, 0, &length) != 0) return NULL;
    paths[index] = (char *)malloc(length + 1);
    if (!paths[index]) return NULL;
    if (g_api->get_value_string_utf8(env, argv[index], paths[index], length + 1, NULL) != 0) return NULL;
  }
  struct teardown_probe *probe = (struct teardown_probe *)calloc(1, sizeof(*probe));
  if (!probe) return NULL;
  probe->hook_path = paths[0];
  probe->final_path = paths[1];
  if (g_api->add_env_cleanup_hook(env, cleanup_probe_cb, probe) != 0) return NULL;
  napi_value target = NULL;
  if (g_api->create_object(env, &target) != 0) return NULL;
  if (g_api->add_finalizer(env, target, probe, finalizer_probe_cb, NULL, NULL) != 0) return NULL;
  return NULL;
}

static int selftest(struct api *api, napi_env env) {
  napi_value v = NULL, v2 = NULL, s = NULL, num = NULL;
  bool flag = false;
  int64_t memory = 0;
  int kind = 0;
  int32_t int_value = 0;
  uint16_t units[16];
  size_t count = 0;
  double date_value = 0;
  void *pointer = NULL;
  size_t length = 0;

  if (api->adjust_external_memory(env, 100, &memory) != 0 || memory < 100) return 1;

  if (api->create_string_utf8(env, "h\xc3\xa9llo", (size_t)-1, &s) != 0) return 2;
  if (api->get_value_string_utf16(env, s, NULL, 0, &count) != 0 || count != 5) return 3;
  if (api->get_value_string_utf16(env, s, units, 16, &count) != 0 || count != 5 || units[0] != 'h' ||
      units[1] != 0xe9 || units[5] != 0) {
    return 4;
  }

  if (api->create_symbol(env, s, &v) != 0) return 5;
  if (api->type_of(env, v, &kind) != 0 || kind != 5) return 6;
  if (api->create_symbol(env, NULL, &v) != 0) return 7;

  uint64_t words[2] = {0x1122334455667788ULL, 1ULL};
  if (api->create_bigint_words(env, 0, 2, words, &v) != 0) return 8;
  count = 2;
  kind = -1;
  uint64_t out[2] = {0, 0};
  if (api->get_value_bigint_words(env, v, &kind, &count, out) != 0 || kind != 0 || count != 2 ||
      out[0] != words[0] || out[1] != words[1]) {
    return 9;
  }
  if (api->create_bigint_words(env, 1, 1, words, &v) != 0) return 10;
  count = 1;
  kind = -1;
  if (api->get_value_bigint_words(env, v, &kind, &count, out) != 0 || kind != 1 || count != 1 ||
      out[0] != words[0]) {
    return 11;
  }

  if (api->create_object(env, &v) != 0) return 12;
  if (api->create_string_utf8(env, "own", (size_t)-1, &s) != 0) return 13;
  if (api->create_int32(env, 1, &num) != 0) return 14;
  if (api->set_named_property(env, v, "own", num) != 0) return 15;
  if (api->has_own_property(env, v, s, &flag) != 0 || !flag) return 16;
  if (api->create_string_utf8(env, "missing", (size_t)-1, &s) != 0) return 17;
  if (api->has_own_property(env, v, s, &flag) != 0 || flag) return 18;

  if (api->create_date(env, 1700000000000.0, &v) != 0) return 19;
  if (api->is_date(env, v, &flag) != 0 || !flag) return 20;
  if (api->get_date_value(env, v, &date_value) != 0 || date_value != 1700000000000.0) return 21;
  if (api->create_object(env, &v2) != 0) return 22;
  if (api->is_date(env, v2, &flag) != 0 || flag) return 23;

  int marker = 7;
  if (api->create_external(env, &marker, NULL, NULL, &v) != 0) return 24;
  if (api->type_of(env, v, &kind) != 0 || kind != 8) return 25;
  if (api->get_value_external(env, v, &pointer) != 0 || pointer != &marker) return 26;

  char extbuf[4] = {'a', 'b', 'c', 'd'};
  if (api->create_external_buffer(env, 4, extbuf, NULL, NULL, &v) != 0) return 27;
  pointer = NULL;
  length = 0;
  if (api->get_buffer_info(env, v, &pointer, &length) != 0 || length != 4 || pointer == NULL) return 28;
  if (api->create_external_arraybuffer(env, extbuf, 4, NULL, NULL, &v) != 0) return 29;
  pointer = NULL;
  length = 0;
  if (api->get_arraybuffer_info(env, v, &pointer, &length) != 0 || length != 4 || pointer == NULL) return 30;

  if (api->create_arraybuffer(env, 8, &pointer, &v) != 0) return 31;
  if (api->is_detached_arraybuffer(env, v, &flag) != 0 || flag) return 32;
  if (api->detach_arraybuffer(env, v) != 0) return 33;
  if (api->is_detached_arraybuffer(env, v, &flag) != 0 || !flag) return 34;

  napi_type_tag tag = {0x1234, 0x5678};
  napi_type_tag other = {0x1234, 0x5679};
  if (api->create_object(env, &v) != 0) return 35;
  if (api->type_tag_object(env, v, &tag) != 0) return 36;
  if (api->check_object_type_tag(env, v, &tag, &flag) != 0 || !flag) return 37;
  if (api->check_object_type_tag(env, v, &other, &flag) != 0 || flag) return 38;

  if (api->create_string_utf8(env, "1 + 2", (size_t)-1, &s) != 0) return 39;
  if (api->run_script(env, s, &v) != 0) return 40;
  if (api->get_value_int32(env, v, &int_value) != 0 || int_value != 3) return 41;

  napi_property_descriptor descriptor = {0};
  descriptor.utf8name = "seven";
  descriptor.method = seven_callback;
  descriptor.attributes = (1u << 0) | (1u << 2) | (1u << 10);
  if (api->define_class(env, "Counter", (size_t)-1, ctor_callback, NULL, 1, &descriptor, &v) != 0) return 42;
  if (api->get_named_property(env, v, "seven", &v2) != 0) return 43;
  if (api->call_function(env, v, v2, 0, NULL, &num) != 0) return 44;
  if (api->get_value_int32(env, num, &int_value) != 0 || int_value != 7) return 45;
  napi_value instance = NULL;
  if (api->new_instance(env, v, 0, NULL, &instance) != 0) return 46;
  if (api->instanceof(env, instance, v, &flag) != 0 || !flag) return 47;

  void *async_context = NULL;
  if (api->async_init(env, NULL, NULL, &async_context) != 0 || async_context == NULL) return 48;
  void *scope = NULL;
  if (api->open_callback_scope(env, NULL, async_context, &scope) != 0 || scope == NULL) return 49;
  if (api->close_callback_scope(env, scope) != 0) return 50;
  if (api->create_object(env, &v) != 0) return 51;
  if (api->create_string_utf8(env, "(function (x) { return x + 1; })", (size_t)-1, &s) != 0) return 52;
  if (api->run_script(env, s, &v2) != 0) return 53;
  if (api->create_int32(env, 4, &num) != 0) return 54;
  napi_value make_result = NULL;
  if (api->make_callback(env, async_context, v, v2, 1, &num, &make_result) != 0) return 55;
  if (api->get_value_int32(env, make_result, &int_value) != 0 || int_value != 5) return 56;
  if (api->async_destroy(env, async_context) != 0) return 57;
  void *cleanup_handle = NULL;
  if (api->add_async_cleanup_hook(env, cleanup_dummy, NULL, &cleanup_handle) != 0 || cleanup_handle == NULL) return 58;
  if (api->remove_async_cleanup_hook(cleanup_handle) != 0) return 59;
  return 0;
}

static struct api g_api_storage;

KORVID_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  g_api = &g_api_storage;
  if (load_api(g_api) != 0) return NULL;
  napi_value greeting = NULL;
  g_api->create_string_utf8(env, "hello from addon", 16, &greeting);
  g_api->set_named_property(env, exports, "greeting", greeting);
  napi_value add = NULL;
  g_api->create_function(env, "add", 2, add_callback, NULL, &add);
  g_api->set_named_property(env, exports, "add", add);
  napi_value async_add = NULL;
  g_api->create_function(env, "asyncAdd", 2, async_add_callback, NULL, &async_add);
  g_api->set_named_property(env, exports, "asyncAdd", async_add);
  napi_value tsfn_add = NULL;
  g_api->create_function(env, "tsfnAdd", 2, tsfn_add_callback, NULL, &tsfn_add);
  g_api->set_named_property(env, exports, "tsfnAdd", tsfn_add);
  napi_value teardown_probe = NULL;
  g_api->create_function(env, "teardownProbe", 2, teardown_probe_callback, NULL, &teardown_probe);
  g_api->set_named_property(env, exports, "teardownProbe", teardown_probe);
  int failed = selftest(g_api, env);
  char report[32];
  if (failed == 0) {
    snprintf(report, sizeof(report), "ok");
  } else {
    snprintf(report, sizeof(report), "fail:%d", failed);
  }
  napi_value selftest_value = NULL;
  g_api->create_string_utf8(env, report, (size_t)-1, &selftest_value);
  g_api->set_named_property(env, exports, "selftest", selftest_value);
  return exports;
}
"##;

#[cfg(not(feature = "napi10"))]
const NAPI9_ADDON_SOURCE: &str = r##"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#ifdef _WIN32
#include <windows.h>
#define KORVID_EXPORT __declspec(dllexport)
static void *korvid_lookup(const char *name) {
  return (void *)GetProcAddress(GetModuleHandleA(NULL), name);
}
#else
#include <dlfcn.h>
#define KORVID_EXPORT __attribute__((visibility("default")))
static void *korvid_lookup(const char *name) { return dlsym(RTLD_DEFAULT, name); }
#endif

typedef void *napi_env;
typedef void *napi_value;
typedef void *napi_callback_info;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);

struct api {
  int (*create_string_utf8)(napi_env, const char *, size_t, napi_value *);
  int (*create_int32)(napi_env, int32_t, napi_value *);
  int (*set_named_property)(napi_env, napi_value, const char *, napi_value);
  int (*create_function)(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
  int (*get_version)(napi_env, uint32_t *);
  int (*symbol_for)(napi_env, const char *, size_t, napi_value *);
  int (*create_syntax_error)(napi_env, napi_value, napi_value, napi_value *);
  int (*throw_syntax_error)(napi_env, const char *, const char *);
  int (*get_module_file_name)(napi_env, const char **);
  int (*create_reference)(napi_env, napi_value, uint32_t, void **);
};

static struct api *g_api;

static int load_api(struct api *api) {
#define LOAD(field, name)                                                   \
  do {                                                                      \
    *(void **)(&api->field) = korvid_lookup(name);                          \
    if (!api->field) return -1;                                             \
  } while (0)
  LOAD(create_string_utf8, "napi_create_string_utf8");
  LOAD(create_int32, "napi_create_int32");
  LOAD(set_named_property, "napi_set_named_property");
  LOAD(create_function, "napi_create_function");
  LOAD(get_version, "napi_get_version");
  LOAD(symbol_for, "node_api_symbol_for");
  LOAD(create_syntax_error, "node_api_create_syntax_error");
  LOAD(throw_syntax_error, "node_api_throw_syntax_error");
  LOAD(get_module_file_name, "node_api_get_module_file_name");
  LOAD(create_reference, "napi_create_reference");
#undef LOAD
  return 0;
}

static napi_value throw_syntax_callback(napi_env env, napi_callback_info info) {
  (void)info;
  g_api->throw_syntax_error(env, "ERR_SYNTAX", "bad syntax");
  return NULL;
}

KORVID_EXPORT int32_t node_api_module_get_api_version_v1(void) { return 9; }

static struct api g_api_storage;

KORVID_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  g_api = &g_api_storage;
  if (load_api(g_api) != 0) return NULL;
  uint32_t version = 0;
  if (g_api->get_version(env, &version) != 0) return NULL;
  napi_value version_value = NULL;
  if (g_api->create_int32(env, (int32_t)version, &version_value) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "napiVersion", version_value) != 0) return NULL;

  napi_value symbol = NULL;
  if (g_api->symbol_for(env, "korvid.registry", (size_t)-1, &symbol) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "registrySymbol", symbol) != 0) return NULL;

  napi_value code = NULL;
  napi_value message = NULL;
  napi_value syntax_error = NULL;
  if (g_api->create_string_utf8(env, "ERR_SYNTAX", (size_t)-1, &code) != 0) return NULL;
  if (g_api->create_string_utf8(env, "bad syntax", (size_t)-1, &message) != 0) return NULL;
  if (g_api->create_syntax_error(env, code, message, &syntax_error) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "syntaxError", syntax_error) != 0) return NULL;

  napi_value throw_syntax = NULL;
  if (g_api->create_function(env, "throwSyntax", 0, throw_syntax_callback, NULL, &throw_syntax) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "throwSyntax", throw_syntax) != 0) return NULL;

  const char *file_name = NULL;
  if (g_api->get_module_file_name(env, &file_name) != 0 || file_name == NULL) return NULL;
  napi_value file_value = NULL;
  if (g_api->create_string_utf8(env, file_name, (size_t)-1, &file_value) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "moduleFileName", file_value) != 0) return NULL;

  napi_value primitive_string = NULL;
  if (g_api->create_string_utf8(env, "primitive", (size_t)-1, &primitive_string) != 0) return NULL;
  void *primitive_ref = NULL;
  int primitive_ref_status = g_api->create_reference(env, primitive_string, 1, &primitive_ref);
  napi_value rejected_value = NULL;
  if (g_api->create_int32(env, primitive_ref_status != 0 ? 1 : 0, &rejected_value) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "primitiveRefRejected", rejected_value) != 0) return NULL;
  return exports;
}
"##;

const NAPI10_ADDON_SOURCE: &str = r##"
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#ifdef _WIN32
#include <windows.h>
#define KORVID_EXPORT __declspec(dllexport)
static void *korvid_lookup(const char *name) {
  return (void *)GetProcAddress(GetModuleHandleA(NULL), name);
}
#else
#include <dlfcn.h>
#define KORVID_EXPORT __attribute__((visibility("default")))
static void *korvid_lookup(const char *name) { return dlsym(RTLD_DEFAULT, name); }
#endif

typedef void *napi_env;
typedef void *napi_value;
typedef void *napi_callback_info;
typedef napi_value (*napi_callback)(napi_env, napi_callback_info);
typedef void (*napi_basic_finalize)(void *, void *, void *);
typedef void (*napi_threadsafe_function_call_js)(napi_env, napi_value, void *, void *);
typedef struct {
  uint32_t major;
  uint32_t minor;
  uint32_t patch;
  const char *release;
} napi_node_version;

struct api {
  int (*create_string_utf8)(napi_env, const char *, size_t, napi_value *);
  int (*create_int32)(napi_env, int32_t, napi_value *);
  int (*set_named_property)(napi_env, napi_value, const char *, napi_value);
  int (*set_property)(napi_env, napi_value, napi_value, napi_value);
  int (*create_function)(napi_env, const char *, size_t, napi_callback, void *, napi_value *);
  int (*create_arraybuffer)(napi_env, size_t, void **, napi_value *);
  int (*get_version)(napi_env, uint32_t *);
  int (*get_node_version)(napi_env, const napi_node_version **);
  int (*create_external_string_latin1)(napi_env, char *, size_t, napi_basic_finalize, void *, napi_value *, bool *);
  int (*create_external_string_utf16)(napi_env, uint16_t *, size_t, napi_basic_finalize, void *, napi_value *, bool *);
  int (*create_property_key_latin1)(napi_env, const char *, size_t, napi_value *);
  int (*create_property_key_utf8)(napi_env, const char *, size_t, napi_value *);
  int (*create_property_key_utf16)(napi_env, const uint16_t *, size_t, napi_value *);
  int (*create_buffer_from_arraybuffer)(napi_env, napi_value, size_t, size_t, napi_value *);
  int (*create_reference)(napi_env, napi_value, uint32_t, void **);
  int (*reference_ref)(napi_env, void *, uint32_t *);
  int (*reference_unref)(napi_env, void *, uint32_t *);
  int (*get_reference_value)(napi_env, void *, napi_value *);
  int (*create_threadsafe_function)(napi_env, napi_value, napi_value, napi_value, size_t, size_t, void *, void *, void *, napi_threadsafe_function_call_js, void **);
  int (*call_threadsafe_function)(void *, void *, int);
  int (*throw_error)(napi_env, const char *, const char *);
};

static struct api *g_api;
static int g_finalized = 0;
static void *g_tsfn = NULL;

static int load_api(struct api *api) {
#define LOAD(field, name)                                                   \
  do {                                                                      \
    *(void **)(&api->field) = korvid_lookup(name);                          \
    if (!api->field) return -1;                                             \
  } while (0)
  LOAD(create_string_utf8, "napi_create_string_utf8");
  LOAD(create_int32, "napi_create_int32");
  LOAD(set_named_property, "napi_set_named_property");
  LOAD(set_property, "napi_set_property");
  LOAD(create_function, "napi_create_function");
  LOAD(create_arraybuffer, "napi_create_arraybuffer");
  LOAD(get_version, "napi_get_version");
  LOAD(get_node_version, "napi_get_node_version");
  LOAD(create_external_string_latin1, "node_api_create_external_string_latin1");
  LOAD(create_external_string_utf16, "node_api_create_external_string_utf16");
  LOAD(create_property_key_latin1, "node_api_create_property_key_latin1");
  LOAD(create_property_key_utf8, "node_api_create_property_key_utf8");
  LOAD(create_property_key_utf16, "node_api_create_property_key_utf16");
  LOAD(create_buffer_from_arraybuffer, "node_api_create_buffer_from_arraybuffer");
  LOAD(create_reference, "napi_create_reference");
  LOAD(reference_ref, "napi_reference_ref");
  LOAD(reference_unref, "napi_reference_unref");
  LOAD(get_reference_value, "napi_get_reference_value");
  LOAD(create_threadsafe_function, "napi_create_threadsafe_function");
  LOAD(call_threadsafe_function, "napi_call_threadsafe_function");
  LOAD(throw_error, "napi_throw_error");
#undef LOAD
  return 0;
}

static bool set_int(struct api *api, napi_env env, napi_value object, const char *key, int32_t value) {
  napi_value number = NULL;
  if (api->create_int32(env, value, &number) != 0) return false;
  return api->set_named_property(env, object, key, number) == 0;
}

static void count_finalize(void *env, void *data, void *hint) {
  (void)env;
  (void)hint;
  g_finalized += 1;
  free(data);
}

static napi_value oob_buffer_callback(napi_env env, napi_callback_info info) {
  (void)info;
  napi_value arraybuffer = NULL;
  if (g_api->create_arraybuffer(env, 4, NULL, &arraybuffer) != 0) return NULL;
  napi_value view = NULL;
  g_api->create_buffer_from_arraybuffer(env, arraybuffer, 3, 2, &view);
  return NULL;
}

static void tsfn_throw_js(napi_env env, napi_value js_callback, void *context, void *data) {
  (void)js_callback;
  (void)context;
  (void)data;
  g_api->throw_error(env, "ERR_TSFN", "uncaught from tsfn");
}

static napi_value trigger_uncaught_callback(napi_env env, napi_callback_info info) {
  (void)info;
  if (g_tsfn != NULL) {
    g_api->call_threadsafe_function(g_tsfn, NULL, 0);
  }
  return NULL;
}

KORVID_EXPORT int32_t node_api_module_get_api_version_v1(void) { return 10; }

static struct api g_api_storage;

KORVID_EXPORT napi_value napi_register_module_v1(napi_env env, napi_value exports) {
  g_api = &g_api_storage;
  g_finalized = 0;
  g_tsfn = NULL;
  if (load_api(g_api) != 0) return NULL;
  uint32_t version = 0;
  if (g_api->get_version(env, &version) != 0) return NULL;
  napi_value number = NULL;
  if (g_api->create_int32(env, (int32_t)version, &number) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "napiVersion", number) != 0) return NULL;

  const napi_node_version *node_version = NULL;
  if (g_api->get_node_version(env, &node_version) != 0 || node_version == NULL) return NULL;
  if (!set_int(g_api, env, exports, "nodeMajor", (int32_t)node_version->major)) return NULL;
  if (!set_int(g_api, env, exports, "nodeMinor", (int32_t)node_version->minor)) return NULL;
  if (!set_int(g_api, env, exports, "nodePatch", (int32_t)node_version->patch)) return NULL;

  napi_value key = NULL;
  napi_value value = NULL;
  static const uint16_t key16[] = {'k', 'e', 'y', 'U', 't', 'f', '1', '6'};
  if (g_api->create_property_key_utf8(env, "keyUtf8", (size_t)-1, &key) != 0) return NULL;
  if (g_api->create_int32(env, 11, &value) != 0) return NULL;
  if (g_api->set_property(env, exports, key, value) != 0) return NULL;
  if (g_api->create_property_key_latin1(env, "keyLatin1", (size_t)-1, &key) != 0) return NULL;
  if (g_api->create_int32(env, 12, &value) != 0) return NULL;
  if (g_api->set_property(env, exports, key, value) != 0) return NULL;
  if (g_api->create_property_key_utf16(env, key16, 8, &key) != 0) return NULL;
  if (g_api->create_int32(env, 13, &value) != 0) return NULL;
  if (g_api->set_property(env, exports, key, value) != 0) return NULL;

  char *latin1 = (char *)malloc(4);
  if (latin1 == NULL) return NULL;
  latin1[0] = 'c';
  latin1[1] = 'a';
  latin1[2] = 'f';
  latin1[3] = (char)0xE9;
  bool copied_latin1 = false;
  napi_value external_latin1 = NULL;
  if (g_api->create_external_string_latin1(env, latin1, 4, count_finalize, NULL, &external_latin1, &copied_latin1) != 0 || !copied_latin1) {
    free(latin1);
    return NULL;
  }
  if (g_api->set_named_property(env, exports, "externalLatin1", external_latin1) != 0) return NULL;

  uint16_t *wide = (uint16_t *)malloc(4 * sizeof(uint16_t));
  if (wide == NULL) return NULL;
  wide[0] = 'w';
  wide[1] = 'i';
  wide[2] = 'd';
  wide[3] = 'e';
  bool copied_wide = false;
  napi_value external_utf16 = NULL;
  if (g_api->create_external_string_utf16(env, wide, 4, count_finalize, NULL, &external_utf16, &copied_wide) != 0 || !copied_wide) {
    free(wide);
    return NULL;
  }
  if (g_api->set_named_property(env, exports, "externalUtf16", external_utf16) != 0) return NULL;
  if (!set_int(g_api, env, exports, "externalFinalizers", g_finalized)) return NULL;

  napi_value arraybuffer = NULL;
  void *bytes = NULL;
  if (g_api->create_arraybuffer(env, 4, &bytes, &arraybuffer) != 0 || bytes == NULL) return NULL;
  ((uint8_t *)bytes)[0] = 10;
  ((uint8_t *)bytes)[1] = 20;
  ((uint8_t *)bytes)[2] = 30;
  ((uint8_t *)bytes)[3] = 40;
  napi_value view = NULL;
  if (g_api->create_buffer_from_arraybuffer(env, arraybuffer, 1, 2, &view) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "bufferView", view) != 0) return NULL;

  napi_value oob = NULL;
  if (g_api->create_function(env, "outOfBoundsBuffer", 0, oob_buffer_callback, NULL, &oob) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "outOfBoundsBuffer", oob) != 0) return NULL;

  napi_value primitive = NULL;
  if (g_api->create_string_utf8(env, "primitive", (size_t)-1, &primitive) != 0) return NULL;
  void *primitive_ref = NULL;
  if (g_api->create_reference(env, primitive, 1, &primitive_ref) != 0) return NULL;
  uint32_t remaining = 99;
  int unref_status = g_api->reference_unref(env, primitive_ref, &remaining);
  napi_value reference_value = (napi_value)0x1;
  int get_status = g_api->get_reference_value(env, primitive_ref, &reference_value);
  int ref_status = g_api->reference_ref(env, primitive_ref, NULL);
  bool reference_released = unref_status == 0 && remaining == 0 && get_status == 0 && reference_value == NULL && ref_status != 0;
  if (!set_int(g_api, env, exports, "primitiveRefReleased", reference_released ? 1 : 0)) return NULL;

  if (g_api->create_threadsafe_function(env, NULL, NULL, NULL, 0, 1, NULL, NULL, NULL, tsfn_throw_js, &g_tsfn) != 0) return NULL;
  napi_value trigger = NULL;
  if (g_api->create_function(env, "triggerUncaught", 0, trigger_uncaught_callback, NULL, &trigger) != 0) return NULL;
  if (g_api->set_named_property(env, exports, "triggerUncaught", trigger) != 0) return NULL;
  return exports;
}
"##;

fn compile_fixture_addon(target: &Path) -> Result<bool, String> {
    compile_napi_fixture(ADDON_SOURCE, target)
}

fn compile_napi_fixture(source_text: &str, target: &Path) -> Result<bool, String> {
    let source = target.with_extension("c");
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    std::fs::write(&source, source_text).map_err(|error| format!("write addon source: {error}"))?;
    #[cfg(windows)]
    if compile_fixture_addon_msvc(&source, target)? {
        return Ok(true);
    }
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[("gcc", &["-shared", "-O2"]), ("clang", &["-shared", "-O2"])]
    } else if cfg!(target_os = "macos") {
        &[
            ("cc", &["-shared", "-fPIC", "-O2"]),
            ("clang", &["-shared", "-fPIC", "-O2"]),
        ]
    } else {
        &[
            ("cc", &["-shared", "-fPIC", "-O2", "-ldl"]),
            ("gcc", &["-shared", "-fPIC", "-O2", "-ldl"]),
        ]
    };
    for (compiler, flags) in candidates {
        let output = std::process::Command::new(compiler)
            .args(*flags)
            .arg("-o")
            .arg(target)
            .arg(&source)
            .output();
        match output {
            Ok(output) if output.status.success() => return Ok(true),
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    if std::env::var_os("KORVID_REQUIRE_C_COMPILER").is_some() {
        return Err(format!(
            "no C compiler available to build the native addon fixture at {}",
            source.display()
        ));
    }
    Ok(false)
}

#[cfg(windows)]
fn compile_fixture_addon_msvc(source: &Path, target: &Path) -> Result<bool, String> {
    let Some(parent) = target.parent() else {
        return Err(format!("addon target `{}` has no parent directory", target.display()));
    };
    let Some(name) = target.file_name().and_then(|name| name.to_str()) else {
        return Err(format!("addon target `{}` is not valid UTF-8", target.display()));
    };
    let output = std::process::Command::new("cl")
        .args(["/nologo", "/LD", "/O2"])
        .arg(format!("/Fe:{name}"))
        .arg(source)
        .current_dir(parent)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            if target.is_file() {
                return Ok(true);
            }
            let fallback = target.with_extension("dll");
            if fallback.is_file() {
                std::fs::rename(&fallback, target)
                    .map_err(|error| format!("rename {}: {error}", fallback.display()))?;
                return Ok(true);
            }
            Ok(false)
        }
        Ok(_) => Ok(false),
        Err(_) => Ok(false),
    }
}

#[test]
fn napi_addon_loads_in_disk_and_compiled_builds() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    let addon_path = cache.path().join("fixture-addon.node");
    if !compile_fixture_addon(&addon_path)? {
        eprintln!("skipping native addon load test: no C compiler available");
        return Ok(());
    }
    let addon_bytes = std::fs::read(&addon_path).map_err(|error| format!("read addon: {error}"))?;
    write(
        root,
        "korvid.toml",
        br#"[package]
name = "napi-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
addon-pkg = "1.0.0"

[native.packages.addon-pkg]
node_api = true
"#,
    );
    let hook_marker = root.join("hook-marker.txt");
    let final_marker = root.join("final-marker.txt");
    let hook_literal = serde_json::to_string(&hook_marker.to_string_lossy().into_owned())
        .map_err(|error| format!("encode hook path: {error}"))?;
    let final_literal = serde_json::to_string(&final_marker.to_string_lossy().into_owned())
        .map_err(|error| format!("encode finalizer path: {error}"))?;
    let app_source = format!(
        "import {{ div }} from \"korvid\";\nimport addon from \"addon-pkg\";\n\nexport default async function main(app) {{\n  let asyncResult = \"pending\";\n  let tsfnResult = \"pending\";\n  addon.teardownProbe({hook_literal}, {final_literal});\n  addon.asyncAdd(4, 5).then((value) => {{ asyncResult = \"a:\" + value; }});\n  addon.tsfnAdd(6, 7).then((value) => {{ tsfnResult = \"t:\" + value; }});\n  await app.openWindow({{}}, () => div().child(addon.greeting + \"|\" + addon.add(2, 3) + \"|napi:\" + process.versions.napi + \"|\" + addon.selftest + \"|\" + asyncResult + \"|\" + tsfnResult));\n}}\n"
    );
    write(root, "src/main.js", app_source.as_bytes());
    write_package(
        &store,
        "addon-pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js","dependencies":{"node-gyp-build":"^4.8.0"}}"#,
            ),
            (
                "index.js",
                b"const nodeGypBuild = require('node-gyp-build');\nmodule.exports = nodeGypBuild(__dirname);\n",
            ),
            ("build/Release/abi-only.node", &addon_bytes),
            ("prebuilds/host/node.napi.node", &addon_bytes),
        ],
    )?;
    write_lockfile(
        root,
        &[("addon-pkg", "1.0.0")],
        &[],
        vec![
            locked_package("addon-pkg", "1.0.0", &[("node-gyp-build", "4.8.0")], false),
            locked_package("node-gyp-build", "4.8.0", &[], false),
        ],
    )?;

    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(project.native_assets.len(), 2, "{:?}", project.native_assets);
    check::verify_project(&project).map_err(|error| error.to_string())?;

    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| format!("disk addon run failed: {error}"))?;
    let disk_window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the addon app must open a window".to_owned())?;
    let tree = wait_for_tree(&disk_app, disk_window, "hello from addon|5|napi:8|ok|a:9|t:13")?;
    assert!(
        tree.contains("hello from addon|5|napi:8|ok|a:9|t:13"),
        "unexpected disk tree: {tree}"
    );
    drop(disk_app);
    let hook_contents = std::fs::read_to_string(&hook_marker).map_err(|error| format!("read hook marker: {error}"))?;
    assert_eq!(hook_contents, "hook");
    let final_contents =
        std::fs::read_to_string(&final_marker).map_err(|error| format!("read finalizer marker: {error}"))?;
    assert_eq!(final_contents, "finalizer");
    std::fs::remove_file(&hook_marker).map_err(|error| format!("remove hook marker: {error}"))?;
    std::fs::remove_file(&final_marker).map_err(|error| format!("remove finalizer marker: {error}"))?;

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, cli::runners::host_target(), Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.native_assets.len(), 2);
    let compiled_bundle = parsed.into_bundle(root, Vec::new());
    let compiled_app =
        Headless::launch(&compiled_bundle).map_err(|error| format!("compiled addon run failed: {error}"))?;
    let compiled_window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled addon app must open a window".to_owned())?;
    let tree = wait_for_tree(&compiled_app, compiled_window, "hello from addon|5|napi:8|ok|a:9|t:13")?;
    assert!(
        tree.contains("hello from addon|5|napi:8|ok|a:9|t:13"),
        "unexpected compiled tree: {tree}"
    );
    drop(compiled_app);
    let hook_contents = std::fs::read_to_string(&hook_marker).map_err(|error| format!("read hook marker: {error}"))?;
    assert_eq!(hook_contents, "hook");
    let final_contents =
        std::fs::read_to_string(&final_marker).map_err(|error| format!("read finalizer marker: {error}"))?;
    assert_eq!(final_contents, "finalizer");
    Ok(())
}

#[cfg(not(feature = "napi10"))]
const NAPI9_APP: &str = "import { div } from \"korvid\";\nimport addon from \"addon-pkg\";\n\nexport default async function main(app) {\n  let thrown = \"none\";\n  try {\n    addon.throwSyntax();\n  } catch (error) {\n    thrown = (error instanceof SyntaxError ? \"syntax\" : \"other\") + \"|\" + error.code + \"|\" + error.message;\n  }\n  const key = Symbol.keyFor(addon.registrySymbol);\n  const syntaxOk = addon.syntaxError instanceof SyntaxError && addon.syntaxError.code === \"ERR_SYNTAX\" && addon.syntaxError.message === \"bad syntax\";\n  const fileOk = addon.moduleFileName.startsWith(\"file://\") && addon.moduleFileName.endsWith(\".node\");\n  const summary = addon.napiVersion + \"|\" + process.versions.napi + \"|\" + key + \"|\" + syntaxOk + \"|\" + thrown + \"|\" + fileOk + \"|\" + (addon.primitiveRefRejected === 1);\n  await app.openWindow({}, () => div().child(summary));\n}\n";

const NAPI10_APP: &str = "import { div } from \"korvid\";\nimport addon from \"addon-pkg\";\n\nexport default async function main(app) {\n  let oob = \"none\";\n  try {\n    addon.outOfBoundsBuffer();\n  } catch (error) {\n    oob = error instanceof RangeError ? \"range\" : \"other\";\n  }\n  const uncaught = await new Promise((resolve) => {\n    process.on(\"uncaughtException\", (error) => resolve(error.code + \"|\" + error.message));\n    addon.triggerUncaught();\n  });\n  const latin1Ok = addon.externalLatin1.length === 4 && addon.externalLatin1.charCodeAt(3) === 0xe9;\n  const bufferOk = addon.bufferView.length === 2 && addon.bufferView[0] === 20 && addon.bufferView[1] === 30;\n  const summary = [addon.napiVersion, process.versions.napi, addon.nodeMajor, addon.nodeMinor, addon.nodePatch, addon.keyUtf8 === 11, addon.keyLatin1 === 12, addon.keyUtf16 === 13, latin1Ok, addon.externalUtf16 === \"wide\", addon.externalFinalizers === 2, bufferOk, addon.primitiveRefReleased === 1, uncaught, oob].join(\"|\");\n  await app.openWindow({}, () => div().child(summary));\n}\n";

fn napi_fixture_project(
    root: &Path,
    store: &deps::Store,
    addon_bytes: &[u8],
    app_source: &str,
) -> Result<Project, String> {
    write(
        root,
        "korvid.toml",
        b"[package]\nname = \"napi-demo\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\n\n[dependencies]\naddon-pkg = \"1.0.0\"\n\n[native.packages.addon-pkg]\nnode_api = true\n",
    );
    write(root, "src/main.js", app_source.as_bytes());
    write_package(
        store,
        "addon-pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js","dependencies":{"node-gyp-build":"^4.8.0"}}"#,
            ),
            (
                "index.js",
                b"const nodeGypBuild = require('node-gyp-build');\nmodule.exports = nodeGypBuild(__dirname);\n",
            ),
            ("prebuilds/host/node.napi.node", addon_bytes),
        ],
    )?;
    write_lockfile(
        root,
        &[("addon-pkg", "1.0.0")],
        &[],
        vec![
            locked_package("addon-pkg", "1.0.0", &[("node-gyp-build", "4.8.0")], false),
            locked_package("node-gyp-build", "4.8.0", &[], false),
        ],
    )?;
    Project::load_with_store_env(root, store, cli::NodeEnv::Production).map_err(|error| error.to_string())
}

#[cfg(any(feature = "napi9", feature = "napi10"))]
fn run_napi_fixture(source: &str, app_source: &str, expected: &str) -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    let addon_path = cache.path().join("fixture.node");
    if !compile_napi_fixture(source, &addon_path)? {
        eprintln!("skipping native addon load test: no C compiler available");
        return Ok(());
    }
    let addon_bytes = std::fs::read(&addon_path).map_err(|error| format!("read addon: {error}"))?;
    let project = napi_fixture_project(root, &store, &addon_bytes, app_source)?;
    check::verify_project(&project).map_err(|error| error.to_string())?;

    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| format!("disk addon run failed: {error}"))?;
    let disk_window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the addon app must open a window".to_owned())?;
    let tree = wait_for_tree(&disk_app, disk_window, expected)?;
    assert!(tree.contains(expected), "unexpected disk tree: {tree}");
    drop(disk_app);

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, cli::runners::host_target(), Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let compiled_bundle = parsed.into_bundle(root, Vec::new());
    let compiled_app =
        Headless::launch(&compiled_bundle).map_err(|error| format!("compiled addon run failed: {error}"))?;
    let compiled_window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the addon app must open a window".to_owned())?;
    let tree = wait_for_tree(&compiled_app, compiled_window, expected)?;
    assert!(tree.contains(expected), "unexpected compiled tree: {tree}");
    Ok(())
}

#[cfg(all(feature = "napi9", not(feature = "napi10")))]
#[test]
fn napi9_addon_loads_in_disk_and_compiled_builds() -> Result<(), String> {
    run_napi_fixture(
        NAPI9_ADDON_SOURCE,
        NAPI9_APP,
        "9|9|korvid.registry|true|syntax|ERR_SYNTAX|bad syntax|true|true",
    )
}

#[cfg(feature = "napi10")]
#[test]
fn napi10_addon_loads_in_disk_and_compiled_builds() -> Result<(), String> {
    run_napi_fixture(
        NAPI10_ADDON_SOURCE,
        NAPI10_APP,
        "10|10|22|14|0|true|true|true|true|true|true|true|true|ERR_TSFN|uncaught from tsfn|range",
    )
}

#[cfg(not(feature = "napi9"))]
#[test]
fn napi9_addon_is_rejected_by_the_napi8_bridge() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    let addon_path = cache.path().join("napi9-rejected.node");
    if !compile_napi_fixture(NAPI9_ADDON_SOURCE, &addon_path)? {
        eprintln!("skipping Node-API 9 rejection test: no C compiler available");
        return Ok(());
    }
    let addon_bytes = std::fs::read(&addon_path).map_err(|error| format!("read addon: {error}"))?;
    let project = napi_fixture_project(root, &store, &addon_bytes, NAPI9_APP)?;
    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let error = match Headless::launch(&disk_bundle) {
        Ok(_) => return Err("a Node-API 9 addon must be rejected by a Node-API 8 bridge".to_owned()),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("requests Node-API 9"), "{error}");
    assert!(error.contains("supports Node-API 8"), "{error}");
    Ok(())
}

#[cfg(not(feature = "napi10"))]
#[test]
fn napi10_addon_is_rejected_by_the_lower_bridge() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    let addon_path = cache.path().join("napi10-rejected.node");
    if !compile_napi_fixture(NAPI10_ADDON_SOURCE, &addon_path)? {
        eprintln!("skipping Node-API 10 rejection test: no C compiler available");
        return Ok(());
    }
    let addon_bytes = std::fs::read(&addon_path).map_err(|error| format!("read addon: {error}"))?;
    let project = napi_fixture_project(root, &store, &addon_bytes, NAPI10_APP)?;
    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let error = match Headless::launch(&disk_bundle) {
        Ok(_) => return Err("a Node-API 10 addon must be rejected by a lower bridge".to_owned()),
        Err(error) => error.to_string(),
    };
    assert!(error.contains("requests Node-API 10"), "{error}");
    assert!(error.contains("supports Node-API "), "{error}");
    Ok(())
}

#[test]
fn bindings_shim_loads_admitted_addon_in_disk_and_compiled_builds() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    let addon_path = cache.path().join("bindings-fixture.node");
    if !compile_fixture_addon(&addon_path)? {
        eprintln!("skipping bindings shim test: no C compiler available");
        return Ok(());
    }
    let addon_bytes = std::fs::read(&addon_path).map_err(|error| format!("read addon: {error}"))?;
    write(
        root,
        "korvid.toml",
        br#"[package]
name = "bindings-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
addon-pkg = "1.0.0"

[native.packages.addon-pkg]
node_api = true
"#,
    );
    write(
        root,
        "src/main.js",
        br#"import { div } from "korvid";
import addon from "addon-pkg";

export default async function main(app) {
  await app.openWindow({}, () => div().child(addon.greeting + "|" + addon.add(2, 3) + "|" + addon.selftest));
}
"#,
    );
    write_package(
        &store,
        "addon-pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js","dependencies":{"bindings":"^1.5.0"}}"#,
            ),
            (
                "index.js",
                b"const bindings = require('bindings');\nmodule.exports = bindings('fixture.node');\n",
            ),
            ("build/Release/abi-only.node", &addon_bytes),
            ("prebuilds/host/node.napi.node", &addon_bytes),
        ],
    )?;
    write_lockfile(
        root,
        &[("addon-pkg", "1.0.0")],
        &[],
        vec![
            locked_package("addon-pkg", "1.0.0", &[("bindings", "1.5.0")], false),
            locked_package("bindings", "1.5.0", &[], false),
        ],
    )?;

    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    let shim = project
        .resolved_imports
        .packages
        .iter()
        .flat_map(|package| package.imports.values())
        .find(|target| korvid::adapters::bindings_shim_root(target).is_some())
        .ok_or_else(|| "the bindings import did not resolve to a per-package shim".to_owned())?;
    assert_eq!(
        korvid::adapters::bindings_shim_root(shim),
        Some("node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg")
    );
    check::verify_project(&project).map_err(|error| error.to_string())?;

    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| format!("disk bindings run failed: {error}"))?;
    let disk_window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the bindings app must open a window".to_owned())?;
    let tree = wait_for_tree(&disk_app, disk_window, "hello from addon|5|ok")?;
    assert!(tree.contains("hello from addon|5|ok"), "unexpected disk tree: {tree}");

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, cli::runners::host_target(), Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let compiled_bundle = parsed.into_bundle(root, Vec::new());
    let compiled_app =
        Headless::launch(&compiled_bundle).map_err(|error| format!("compiled bindings run failed: {error}"))?;
    let compiled_window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled bindings app must open a window".to_owned())?;
    let tree = wait_for_tree(&compiled_app, compiled_window, "hello from addon|5|ok")?;
    assert!(
        tree.contains("hello from addon|5|ok"),
        "unexpected compiled tree: {tree}"
    );
    Ok(())
}

#[derive(serde::Deserialize)]
struct NativeMatrixIndex {
    packages: Vec<NativeMatrixPackage>,
}

#[derive(serde::Deserialize)]
struct NativeMatrixPackage {
    name: String,
    version: String,
    tarball: String,
    integrity: String,
    #[serde(default)]
    os: Vec<String>,
    #[serde(default)]
    cpu: Vec<String>,
    #[serde(default)]
    libc: Vec<String>,
}

fn native_matrix_enabled() -> bool {
    std::env::var("KORVID_NATIVE_MATRIX").is_ok_and(|value| !value.is_empty() && value != "0")
}

fn native_matrix_fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("napi-npm")
}

fn native_matrix_package(name: &str) -> Result<NativeMatrixPackage, String> {
    let path = native_matrix_fixture_dir().join("packages.json");
    let text = std::fs::read_to_string(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let index: NativeMatrixIndex =
        serde_json::from_str(&text).map_err(|error| format!("parse {}: {error}", path.display()))?;
    index
        .packages
        .into_iter()
        .find(|package| package.name == name)
        .ok_or_else(|| format!("native matrix fixture `{name}` is missing from {}", path.display()))
}

fn native_matrix_tarball(package: &NativeMatrixPackage) -> Result<Vec<u8>, String> {
    let cache_dir = native_matrix_fixture_dir().join("cache");
    let file_name = format!("{}-{}.tgz", package.name.replace('/', "__"), package.version);
    let path = cache_dir.join(&file_name);
    let bytes = if path.is_file() {
        std::fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?
    } else {
        let response = ureq::get(&package.tarball)
            .call()
            .map_err(|error| format!("fetch {}: {error}", package.tarball))?;
        let mut body = response.into_body();
        let bytes = body
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_vec()
            .map_err(|error| format!("read {}: {error}", package.tarball))?;
        std::fs::create_dir_all(&cache_dir).map_err(|error| format!("create {}: {error}", cache_dir.display()))?;
        let temporary = cache_dir.join(format!(".{file_name}.{}.tmp", std::process::id()));
        std::fs::write(&temporary, &bytes).map_err(|error| format!("write {}: {error}", temporary.display()))?;
        std::fs::rename(&temporary, &path).map_err(|error| format!("rename {}: {error}", temporary.display()))?;
        bytes
    };
    deps::verify_bytes(&bytes, &package.integrity)
        .map_err(|error| format!("{}@{} integrity: {error}", package.name, package.version))?;
    Ok(bytes)
}

fn extract_native_matrix_package(store: &deps::Store, package: &NativeMatrixPackage) -> Result<(), String> {
    let bytes = native_matrix_tarball(package)?;
    let key = format!("{}@{}", package.name, package.version);
    store
        .extract_package(&key, &package.integrity, &bytes)
        .map_err(|error| format!("extract {key}: {error}"))?;
    Ok(())
}

fn native_matrix_locked(package: &NativeMatrixPackage, dependencies: &[(&str, &str)]) -> deps::LockedPackage {
    deps::LockedPackage {
        name: package.name.clone(),
        version: package.version.clone(),
        resolved: package.tarball.clone(),
        integrity: package.integrity.clone(),
        dependencies: string_map(dependencies),
        dev: false,
        optional: false,
        os: (!package.os.is_empty()).then(|| package.os.clone()),
        cpu: (!package.cpu.is_empty()).then(|| package.cpu.clone()),
        libc: (!package.libc.is_empty()).then(|| package.libc.clone()),
    }
}

fn native_cache_path(app_name: &str, asset: &korvid::NativeAsset) -> PathBuf {
    let file_name: String = asset
        .path
        .rsplit('/')
        .next()
        .unwrap_or("addon.node")
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    std::env::temp_dir()
        .join("korvid-napi")
        .join(app_name)
        .join(&asset.digest)
        .join(file_name)
}

fn reset_native_cache(app_name: &str, asset: &korvid::NativeAsset) {
    let path = native_cache_path(app_name, asset);
    if let Some(directory) = path.parent() {
        let _ = std::fs::remove_dir_all(directory);
    }
}

fn assert_native_loaded(app_name: &str, asset: &korvid::NativeAsset) -> Result<(), String> {
    let path = native_cache_path(app_name, asset);
    let bytes = std::fs::read(&path).map_err(|error| {
        format!(
            "the native addon `{}` was not materialized at {}: {error}",
            asset.path,
            path.display()
        )
    })?;
    let digest = korvid::sha256_hex(&bytes);
    if digest != asset.digest {
        return Err(format!(
            "materialized addon `{}` digest {digest} does not match {}",
            path.display(),
            asset.digest
        ));
    }
    Ok(())
}

fn run_native_matrix_disk_and_compiled(
    root: &Path,
    project: &Project,
    app_name: &str,
    needle: &str,
) -> Result<(), String> {
    let asset = &project
        .native_assets
        .iter()
        .find(|entry| entry.asset.kind == korvid::NativeAssetKind::NodeAddon)
        .ok_or_else(|| "the native matrix project selected no Node-API addon".to_owned())?
        .asset;
    let package_assets = project
        .native_assets
        .iter()
        .filter(|entry| entry.asset.package == asset.package)
        .count();
    let verify_cache = package_assets == 1;

    if verify_cache {
        reset_native_cache(app_name, asset);
    }
    let disk_bundle = disk_config(root, project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| format!("disk native matrix run failed: {error}"))?;
    let disk_window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the native matrix app must open a window".to_owned())?;
    let tree = wait_for_tree(&disk_app, disk_window, needle)?;
    assert!(tree.contains(needle), "unexpected disk tree: {tree}");
    drop(disk_app);
    if verify_cache {
        assert_native_loaded(app_name, asset)?;
    }

    if verify_cache {
        reset_native_cache(app_name, asset);
    }
    let program = compile::compile_project(project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(project, cli::runners::host_target(), Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.native_assets.len(), project.native_assets.len());
    let compiled_bundle = parsed.into_bundle(root, Vec::new());
    let compiled_app =
        Headless::launch(&compiled_bundle).map_err(|error| format!("compiled native matrix run failed: {error}"))?;
    let compiled_window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled native matrix app must open a window".to_owned())?;
    let tree = wait_for_tree(&compiled_app, compiled_window, needle)?;
    assert!(tree.contains(needle), "unexpected compiled tree: {tree}");
    drop(compiled_app);
    if verify_cache {
        assert_native_loaded(app_name, asset)?;
    }
    Ok(())
}

#[test]
fn native_matrix_node_gyp_build_package_runs() -> Result<(), String> {
    if !native_matrix_enabled() {
        eprintln!("skipping native matrix test: set KORVID_NATIVE_MATRIX=1 (just test-native-matrix)");
        return Ok(());
    }
    let package = native_matrix_package("bufferutil")?;
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    extract_native_matrix_package(&store, &package)?;
    let app_name = "napi-matrix-bufferutil";
    let manifest = format!(
        "[package]\nname = \"{app_name}\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\n\n[dependencies]\nbufferutil = \"{}\"\n\n[native.packages.bufferutil]\nnode_api = true\n",
        package.version
    );
    write(root, "korvid.toml", manifest.as_bytes());
    write(
        root,
        "src/main.js",
        br#"import { div } from "korvid";
import { Buffer } from "node:buffer";
import bufferUtil from "bufferutil";

export default async function main(app) {
  const source = Buffer.from("hello world");
  const mask = Buffer.from([1, 2, 3, 4]);
  const output = Buffer.alloc(source.length);
  bufferUtil.mask(source, mask, output, 0, source.length);
  bufferUtil.unmask(output, mask);
  await app.openWindow({}, () => div().child(output.toString()));
}
"#,
    );
    write_lockfile(
        root,
        &[("bufferutil", &package.version)],
        &[],
        vec![
            native_matrix_locked(&package, &[("node-gyp-build", "4.8.0")]),
            locked_package("node-gyp-build", "4.8.0", &[], false),
        ],
    )?;
    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(project.native_assets.len(), 1, "{:?}", project.native_assets);
    check::verify_project(&project).map_err(|error| error.to_string())?;
    run_native_matrix_disk_and_compiled(root, &project, app_name, "hello world")
}

fn literal_node_matrix_package() -> Option<&'static str> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some("@reckona/mreact-router-native-win32-x64-msvc")
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")) {
        Some("@reckona/mreact-router-native-linux-x64-gnu")
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some("@reckona/mreact-router-native-darwin-arm64")
    } else {
        None
    }
}

#[test]
fn native_matrix_literal_node_package_runs() -> Result<(), String> {
    if !native_matrix_enabled() {
        eprintln!("skipping native matrix test: set KORVID_NATIVE_MATRIX=1 (just test-native-matrix)");
        return Ok(());
    }
    let Some(package_name) = literal_node_matrix_package() else {
        eprintln!("skipping literal .node matrix test: no pinned package for this host target");
        return Ok(());
    };
    let package = native_matrix_package(package_name)?;
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    extract_native_matrix_package(&store, &package)?;
    let app_name = "napi-matrix-literal";
    let manifest = format!(
        "[package]\nname = \"{app_name}\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\n\n[dependencies]\n\"{package_name}\" = \"{}\"\n\n[native.packages.\"{package_name}\"]\nnode_api = true\n",
        package.version
    );
    write(root, "korvid.toml", manifest.as_bytes());
    let source = format!(
        "import {{ div }} from \"korvid\";\nimport mreact from \"{package_name}\";\n\nexport default async function main(app) {{\n  const html = mreact.escapeHtmlBatch([\"<a>\", \"b&c\"]).join(\",\");\n  const decoded = mreact.decodeFlightBase64(\"SGVsbG8=\").join(\",\");\n  await app.openWindow({{}}, () => div().child(html + \"|\" + decoded));\n}}\n"
    );
    write(root, "src/main.js", source.as_bytes());
    write_lockfile(
        root,
        &[(package_name, &package.version)],
        &[],
        vec![native_matrix_locked(&package, &[])],
    )?;
    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(project.native_assets.len(), 1, "{:?}", project.native_assets);
    check::verify_project(&project).map_err(|error| error.to_string())?;
    run_native_matrix_disk_and_compiled(root, &project, app_name, "&lt;a&gt;,b&amp;c|72,101,108,108,111")
}

fn shared_library_matrix_package() -> Option<(&'static str, &'static str)> {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(("piper-phonemize-win-x64", "piper_phonemize_core.dll"))
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")) {
        Some(("piper-phonemize-linux-x64", "libpiper_phonemize_core.so"))
    } else {
        None
    }
}

#[test]
fn native_matrix_shared_library_package_runs() -> Result<(), String> {
    if !native_matrix_enabled() {
        eprintln!("skipping native matrix test: set KORVID_NATIVE_MATRIX=1 (just test-native-matrix)");
        return Ok(());
    }
    let Some((package_name, library_glob)) = shared_library_matrix_package() else {
        eprintln!("skipping shared-library matrix test: no pinned package for this host target");
        return Ok(());
    };
    let package = native_matrix_package(package_name)?;
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    extract_native_matrix_package(&store, &package)?;
    let app_name = "napi-matrix-shared-library";
    let manifest = format!(
        "[package]\nname = \"{app_name}\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\n\n[dependencies]\n\"{package_name}\" = \"{}\"\n\n[native.packages.\"{package_name}\"]\nnode_api = true\ninclude = [\"{library_glob}\"]\n",
        package.version
    );
    write(root, "korvid.toml", manifest.as_bytes());
    let source = format!(
        "import {{ div }} from \"korvid\";\nimport piper from \"{package_name}\";\n\nexport default async function main(app) {{\n  await app.openWindow({{}}, () => div().child(\"piper-\" + piper.getVersionStr()));\n}}\n"
    );
    write(root, "src/main.js", source.as_bytes());
    write_lockfile(
        root,
        &[(package_name, &package.version)],
        &[],
        vec![native_matrix_locked(&package, &[])],
    )?;
    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(project.native_assets.len(), 2, "{:?}", project.native_assets);
    check::verify_project(&project).map_err(|error| error.to_string())?;
    run_native_matrix_disk_and_compiled(root, &project, app_name, "piper-1.6.1")
}

const SHARED_LIBRARY_SOURCE: &str = r##"
#ifdef _WIN32
#define KORVID_EXPORT __declspec(dllexport)
#else
#define KORVID_EXPORT __attribute__((visibility("default")))
#endif
KORVID_EXPORT const char *korvid_shared_probe(void) { return "shared-from-asset"; }
"##;

fn compile_fixture_shared_library(target: &Path) -> Result<bool, String> {
    let source = target.with_extension("c");
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    std::fs::write(&source, SHARED_LIBRARY_SOURCE).map_err(|error| format!("write shared library source: {error}"))?;
    #[cfg(windows)]
    if compile_fixture_addon_msvc(&source, target)? {
        return Ok(true);
    }
    let candidates: &[(&str, &[&str])] = if cfg!(windows) {
        &[("gcc", &["-shared", "-O2"]), ("clang", &["-shared", "-O2"])]
    } else if cfg!(target_os = "macos") {
        &[
            ("cc", &["-dynamiclib", "-fPIC", "-O2"]),
            ("clang", &["-dynamiclib", "-fPIC", "-O2"]),
        ]
    } else {
        &[
            ("cc", &["-shared", "-fPIC", "-O2"]),
            ("gcc", &["-shared", "-fPIC", "-O2"]),
        ]
    };
    for (compiler, flags) in candidates {
        let output = std::process::Command::new(compiler)
            .args(*flags)
            .arg("-o")
            .arg(target)
            .arg(&source)
            .output();
        match output {
            Ok(output) if output.status.success() => return Ok(true),
            Ok(_) => continue,
            Err(_) => continue,
        }
    }
    if std::env::var_os("KORVID_REQUIRE_C_COMPILER").is_some() {
        return Err(format!(
            "no C compiler available to build the shared library fixture at {}",
            source.display()
        ));
    }
    Ok(false)
}

struct AssetPlugin {
    materialized: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

impl korvid_plugin::Plugin for AssetPlugin {
    fn register(&self, host: &mut korvid_plugin::PluginHost) -> Result<(), String> {
        let slot = std::sync::Arc::clone(&self.materialized);
        host.on_native_assets(move |assets| {
            let entries = assets.list()?;
            let library = entries
                .iter()
                .find(|entry| entry.kind == korvid_plugin::PluginNativeAssetKind::DynamicLibrary)
                .ok_or_else(|| "no dynamic-library asset was exposed to the plugin".to_owned())?;
            let bytes = assets
                .read(&library.path)?
                .ok_or_else(|| "asset read returned no bytes".to_owned())?;
            if bytes.is_empty() {
                return Err("shared library asset is empty".to_owned());
            }
            let materialized = assets
                .materialize(&library.path)?
                .ok_or_else(|| "asset materialize returned no path".to_owned())?;
            *slot.lock().map_err(|_| "materialized path lock poisoned".to_owned())? = Some(materialized);
            Ok(())
        })?;
        let slot = std::sync::Arc::clone(&self.materialized);
        host.register_fn("shared_probe", 0, move |call| {
            let path = slot
                .lock()
                .map_err(|_| "materialized path lock poisoned".to_owned())?
                .clone()
                .ok_or_else(|| "the native assets hook did not run".to_owned())?;
            let library = NativeLibrary::load(Path::new(&path))?;
            let text = library.call_c_string(b"korvid_shared_probe\0")?;
            Ok(call.value_string(&text))
        })?;
        Ok(())
    }
}

fn launch_with_asset_plugin(bundle: &Bundle) -> Result<Headless, String> {
    let plugin = AssetPlugin {
        materialized: std::sync::Arc::new(std::sync::Mutex::new(None)),
    };
    let mut host = HostBuilder::new();
    <AssetPlugin as HostPlugin>::register(&plugin, &mut host)?;
    Headless::launch_with_host(bundle, host).map_err(|error| format!("asset plugin run failed: {error}"))
}

#[test]
fn native_asset_plugin_loads_shared_library_in_disk_and_compiled_builds() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    let extension = if cfg!(windows) {
        "dll"
    } else if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    let file_name = format!("korvid-probe.{extension}");
    let library_path = cache.path().join(&file_name);
    if !compile_fixture_shared_library(&library_path)? {
        eprintln!("skipping native asset adapter test: no C compiler available");
        return Ok(());
    }
    let library_bytes = std::fs::read(&library_path).map_err(|error| format!("read shared library: {error}"))?;
    write(
        root,
        "korvid.toml",
        br#"[package]
name = "native-asset-adapter"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
asset-pkg = "1.0.0"

[native.packages.asset-pkg]
include = ["lib/**"]
"#,
    );
    write(
        root,
        "src/main.js",
        br#"import { div } from "korvid";

export default async function main(app) {
  await app.openWindow({}, () => div().child(shared_probe()));
}
"#,
    );
    write_package(
        &store,
        "asset-pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{"name":"asset-pkg","version":"1.0.0","main":"index.js"}"#,
            ),
            ("index.js", b"module.exports = {};\n"),
            (&format!("lib/{file_name}"), &library_bytes),
        ],
    )?;
    write_lockfile(
        root,
        &[("asset-pkg", "1.0.0")],
        &[],
        vec![locked_package("asset-pkg", "1.0.0", &[], false)],
    )?;
    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(project.native_assets.len(), 1, "{:?}", project.native_assets);
    assert_eq!(project.native_assets[0].asset.kind, NativeAssetKind::DynamicLibrary);
    check::verify_project(&project).map_err(|error| error.to_string())?;

    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = launch_with_asset_plugin(&disk_bundle)?;
    let disk_window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the asset plugin app must open a window".to_owned())?;
    let tree = wait_for_tree(&disk_app, disk_window, "shared-from-asset")?;
    assert!(tree.contains("shared-from-asset"), "unexpected disk tree: {tree}");
    drop(disk_app);

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, cli::runners::host_target(), Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.native_assets.len(), 1);
    let compiled_bundle = parsed.into_bundle(root, Vec::new());
    let compiled_app = launch_with_asset_plugin(&compiled_bundle)?;
    let compiled_window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled asset plugin app must open a window".to_owned())?;
    let tree = wait_for_tree(&compiled_app, compiled_window, "shared-from-asset")?;
    assert!(tree.contains("shared-from-asset"), "unexpected compiled tree: {tree}");
    Ok(())
}

fn wait_for_tree(app: &Headless, window: u64, needle: &str) -> Result<String, String> {
    // A hang guard, not a performance assertion: loading a native plugin and
    // starting its real threads can be slow on a loaded debug-build runner.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let tree = app.render(window)?;
        if tree.contains(needle) {
            return Ok(tree);
        }
        if std::time::Instant::now() > deadline {
            return Err(format!("tree did not reach `{needle}`: {tree}"));
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn write_package(store: &deps::Store, name: &str, version: &str, files: &[(&str, &[u8])]) -> Result<(), String> {
    let key = format!("{name}@{version}");
    let integrity = package_integrity(name, version);
    let dir = store
        .package_dir(&key, &integrity)
        .map_err(|error| format!("package dir for {key}: {error}"))?;
    for (relative, bytes) in files {
        let target = dir.join(relative);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        std::fs::write(&target, bytes).map_err(|error| format!("write {}: {error}", target.display()))?;
    }
    Ok(())
}

fn write_lockfile(
    root: &Path,
    dependencies: &[(&str, &str)],
    dev_dependencies: &[(&str, &str)],
    packages: Vec<deps::LockedPackage>,
) -> Result<(), String> {
    let lockfile = deps::Lockfile {
        lockfile_version: deps::LOCKFILE_VERSION,
        root: deps::LockRoot {
            dependencies: string_map(dependencies),
            dev_dependencies: string_map(dev_dependencies),
        },
        packages: packages
            .into_iter()
            .map(|package| {
                let key = format!("{}@{}", package.name, package.version);
                (key, package)
            })
            .collect(),
    };
    std::fs::write(root.join("korvid.lock"), lockfile.to_json_pretty())
        .map_err(|error| format!("write korvid.lock: {error}"))
}

const PACKAGE_APP_MAIN: &str = r#"import { div } from "korvid";
import { value } from "pkg";
import { sub } from "pkg/sub";
import { feature } from "pkg/feature";

export default async function main(app) {
  await app.openWindow({}, () => div().child(value + "|" + sub + "|" + feature));
}
"#;

const PACKAGE_PROJECT_MANIFEST: &str = r#"[package]
name = "pkg-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
pkg = "^1.0.0"
"#;

const PACKAGE_RENDERED: &str = "dep|leaf|42|leaf-sub|dep-import";

fn write_main_package(store: &deps::Store) -> Result<(), String> {
    write_package(
        store,
        "pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{
                    "name": "pkg",
                    "version": "1.0.0",
                    "type": "module",
                    "exports": {
                        ".": { "import": "./esm/index.js", "default": "./esm/fallback.js" },
                        "./sub": "./esm/sub.js",
                        "./feature": { "import": "./esm/feature-import.js", "default": "./esm/feature-default.js" }
                    }
                }"#,
            ),
            (
                "esm/index.js",
                b"import { dep } from \"dep\";\nimport { leaf } from \"./leaf.js\";\nimport data from \"./data.json\";\nexport const value = dep + \"|\" + leaf + \"|\" + data.answer;\n",
            ),
            ("esm/leaf.js", b"export const leaf = \"leaf\";\n"),
            ("esm/data.json", b"{\"answer\":42}\n"),
            (
                "esm/sub.js",
                b"import { leaf } from \"./leaf.js\";\nexport const sub = leaf + \"-sub\";\n",
            ),
            (
                "esm/feature-import.js",
                b"import { dep } from \"dep\";\nexport const feature = dep + \"-import\";\n",
            ),
            ("esm/feature-default.js", b"export const feature = \"default\";\n"),
            ("esm/fallback.js", b"export const value = \"fallback\";\n"),
        ],
    )?;
    write_package(
        store,
        "dep",
        "2.0.0",
        &[
            (
                "package.json",
                br#"{ "name": "dep", "version": "2.0.0", "type": "module", "exports": { ".": "./index.js" } }"#,
            ),
            ("index.js", b"export const dep = \"dep\";\n"),
        ],
    )
}

const CJS_APP_MAIN: &str = r#"import { div } from "korvid";
import pkg from "pkg";

export default async function main(app) {
  await app.openWindow({}, () => div().child(pkg.add(2, 3) + "|" + pkg.version + "|" + pkg.depTag + "|" + pkg.fromPath()));
}
"#;

const CJS_PROJECT_MANIFEST: &str = r#"[package]
name = "cjs-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
pkg = "^1.0.0"
"#;

const CJS_RENDERED: &str = "5|1.0.0-dev|cjs-require|file.txt";
const CJS_PRODUCTION_RENDERED: &str = "5|1.0.0-prod|cjs-require|file.txt";

fn write_cjs_package(store: &deps::Store) -> Result<(), String> {
    write_package(
        store,
        "pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{
    "name": "pkg",
    "version": "1.0.0",
    "main": "index.js"
}"#,
            ),
            (
                "index.js",
                br#"'use strict';
if (process.env.NODE_ENV === 'production') {
  module.exports = require('./cjs/branch.production.js');
} else {
  module.exports = require('./cjs/branch.development.js');
}
"#,
            ),
            (
                "cjs/branch.development.js",
                br#"'use strict';
const path = require("path");
const dep = require("dep");
exports.version = "1.0.0-dev";
exports.depTag = dep.tag;
exports.fromPath = function fromPath() { return path.basename("dir/file.txt"); };
exports.add = function add(a, b) { return a + b; };
module.exports.default = module.exports;
"#,
            ),
            (
                "cjs/branch.production.js",
                br#"'use strict';
"production" === process.env.NODE_ENV && (function () {
  const path = require("path");
  const dep = require("dep");
  exports.version = "1.0.0-prod";
  exports.depTag = dep.tag;
  exports.fromPath = function fromPath() { return path.basename("dir/file.txt"); };
  exports.add = function add(a, b) { return a + b; };
})();
"#,
            ),
        ],
    )?;
    write_package(
        store,
        "dep",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{
    "name": "dep",
    "version": "1.0.0",
    "exports": { ".": { "import": "./esm.mjs", "require": "./cjs.cjs" } }
}"#,
            ),
            ("esm.mjs", b"export default { tag: \"esm-import\" };\n"),
            ("cjs.cjs", b"'use strict';\nexports.tag = \"cjs-require\";\n"),
        ],
    )
}

#[test]
fn package_dependencies_resolve_in_check_compile_and_disk_dev() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    write(dir.path(), "korvid.toml", PACKAGE_PROJECT_MANIFEST.as_bytes());
    write(dir.path(), "src/main.js", PACKAGE_APP_MAIN.as_bytes());
    write_main_package(&store)?;
    write_lockfile(
        dir.path(),
        &[("pkg", "^1.0.0")],
        &[],
        vec![
            locked_package("pkg", "1.0.0", &[("dep", "2.0.0")], false),
            locked_package("dep", "2.0.0", &[], false),
        ],
    )?;
    let project = Project::load_with_store(dir.path(), &store).map_err(|error| error.to_string())?;
    let virtual_paths: Vec<&str> = project
        .files
        .iter()
        .filter(|file| file.path.starts_with("node_modules/.korvid/"))
        .map(|file| file.path.as_str())
        .collect();
    let expected_files = [
        "node_modules/.korvid/dep@2.0.0/node_modules/dep/index.js",
        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/data.json",
        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/feature-import.js",
        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/index.js",
        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/leaf.js",
        "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/sub.js",
    ];
    for expected in expected_files {
        assert!(
            virtual_paths.contains(&expected),
            "missing {expected} in {virtual_paths:?}"
        );
    }
    assert_eq!(
        project.resolved_imports.root.get("pkg").map(String::as_str),
        Some("node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/index.js")
    );
    assert_eq!(
        project.resolved_imports.root.get("pkg/feature").map(String::as_str),
        Some("node_modules/.korvid/pkg@1.0.0/node_modules/pkg/esm/feature-import.js")
    );

    check::verify_project(&project).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let compiled_bundle = parsed.into_bundle(dir.path(), Vec::new());
    let compiled_app = Headless::launch(&compiled_bundle).map_err(|error| error.to_string())?;
    let window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled package app must open a window".to_owned())?;
    let compiled_tree = compiled_app.render(window).map_err(|error| error.to_string())?;
    assert!(
        compiled_tree.contains(PACKAGE_RENDERED),
        "unexpected compiled tree: {compiled_tree}"
    );

    let disk_bundle = disk_config(dir.path(), &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| error.to_string())?;
    let window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the disk package app must open a window".to_owned())?;
    let disk_tree = disk_app.render(window).map_err(|error| error.to_string())?;
    assert!(
        disk_tree.contains(PACKAGE_RENDERED),
        "unexpected disk tree: {disk_tree}"
    );
    assert_eq!(disk_tree, compiled_tree, "disk and compiled trees must match");
    Ok(())
}

#[test]
fn commonjs_packages_transform_in_check_compile_and_disk_dev() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    write(dir.path(), "korvid.toml", CJS_PROJECT_MANIFEST.as_bytes());
    write(dir.path(), "src/main.js", CJS_APP_MAIN.as_bytes());
    write_cjs_package(&store)?;
    write_lockfile(
        dir.path(),
        &[("pkg", "^1.0.0")],
        &[],
        vec![
            locked_package("pkg", "1.0.0", &[("dep", "1.0.0")], false),
            locked_package("dep", "1.0.0", &[], false),
        ],
    )?;
    let project = Project::load_with_store(dir.path(), &store).map_err(|error| error.to_string())?;
    let pkg_prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
    let dep_target = "node_modules/.korvid/dep@1.0.0/node_modules/dep/cjs.cjs";
    let pkg_imports = project
        .resolved_imports
        .packages
        .iter()
        .find(|package| package.prefix == pkg_prefix)
        .ok_or_else(|| format!("missing resolved imports for {pkg_prefix}"))?;
    assert_eq!(pkg_imports.imports.get("dep").map(String::as_str), Some(dep_target));
    assert_eq!(pkg_imports.imports.get("path").map(String::as_str), Some("node:path"));
    let paths: Vec<&str> = project.files.iter().map(|file| file.path.as_str()).collect();
    assert!(
        paths.contains(&"node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js"),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"node_modules/.korvid/pkg@1.0.0/node_modules/pkg/cjs/branch.development.js"),
        "{paths:?}"
    );
    assert!(
        !paths.contains(&"node_modules/.korvid/pkg@1.0.0/node_modules/pkg/cjs/branch.production.js"),
        "the statically dead production require branch must not be bundled: {paths:?}"
    );
    assert!(paths.contains(&dep_target), "{paths:?}");
    assert!(
        !paths.iter().any(|path| path.ends_with("dep/esm.mjs")),
        "the require condition must select the CJS target, not the import target: {paths:?}"
    );

    check::verify_project(&project).map_err(|error| error.to_string())?;
    let disk_bundle = disk_config(dir.path(), &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| error.to_string())?;
    let window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the development disk CJS app must open a window".to_owned())?;
    let disk_tree = disk_app.render(window).map_err(|error| error.to_string())?;
    assert!(disk_tree.contains(CJS_RENDERED), "unexpected disk tree: {disk_tree}");

    let production = Project::load_with_store_env(dir.path(), &store, cli::NodeEnv::Production)
        .map_err(|error| error.to_string())?;
    let production_paths: Vec<&str> = production.files.iter().map(|file| file.path.as_str()).collect();
    assert!(
        production_paths.contains(&"node_modules/.korvid/pkg@1.0.0/node_modules/pkg/cjs/branch.production.js"),
        "{production_paths:?}"
    );
    assert!(
        !production_paths.contains(&"node_modules/.korvid/pkg@1.0.0/node_modules/pkg/cjs/branch.development.js"),
        "the statically dead development require branch must not be bundled in production: {production_paths:?}"
    );
    check::verify_project(&production).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&production).map_err(|error| error.to_string())?;
    let snapshot_bytes =
        snapshot::encode_snapshot(&production, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let compiled_bundle = parsed.into_bundle(dir.path(), Vec::new());
    let compiled_app = Headless::launch(&compiled_bundle).map_err(|error| error.to_string())?;
    let window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled CJS app must open a window".to_owned())?;
    let compiled_tree = compiled_app.render(window).map_err(|error| error.to_string())?;
    assert!(
        compiled_tree.contains(CJS_PRODUCTION_RENDERED),
        "unexpected compiled tree: {compiled_tree}"
    );

    let production_disk_bundle = disk_config(dir.path(), &production)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let production_disk_app = Headless::launch(&production_disk_bundle).map_err(|error| error.to_string())?;
    let window = production_disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the production disk CJS app must open a window".to_owned())?;
    let production_disk_tree = production_disk_app.render(window).map_err(|error| error.to_string())?;
    assert!(
        production_disk_tree.contains(CJS_PRODUCTION_RENDERED),
        "unexpected production disk tree: {production_disk_tree}"
    );
    assert_eq!(
        production_disk_tree, compiled_tree,
        "production disk and compiled trees must match"
    );
    Ok(())
}

#[test]
fn unsupported_commonjs_require_patterns_fail_with_package_file_location() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    write(
        dir.path(),
        "korvid.toml",
        br#"[package]
name = "cjs-error-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
broken = "^1.0.0"
"#,
    );
    write(
        dir.path(),
        "src/main.js",
        b"import pkg from \"broken\";\nexport default function main() { return pkg; }\n",
    );
    write_lockfile(
        dir.path(),
        &[("broken", "^1.0.0")],
        &[],
        vec![locked_package("broken", "1.0.0", &[], false)],
    )?;
    let virtual_path = "node_modules/.korvid/broken@1.0.0/node_modules/broken/index.js";
    for (source, expected, line) in [
        ("const name = \"./x.js\";\nrequire(name);\n", "non-literal", 2u32),
        ("require.resolve(\"x\");\n", "require", 1u32),
    ] {
        write_package(
            &store,
            "broken",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{ "name": "broken", "version": "1.0.0", "main": "index.js" }"#,
                ),
                ("index.js", source.as_bytes()),
            ],
        )?;
        let error = match Project::load_with_store(dir.path(), &store) {
            Ok(_) => return Err(format!("unsupported require must fail: {source:?}")),
            Err(error) => error,
        };
        match &error {
            cli::project::ProjectError::Packages(cli::packages::PackageError::Scan {
                path,
                line: error_line,
                column,
                message,
            }) => {
                assert_eq!(path, virtual_path);
                assert_eq!(*error_line, line);
                assert!(*column > 0, "{source:?}");
                assert!(message.contains(expected), "{message}");
            }
            other => return Err(format!("unexpected error: {other}")),
        }
        let rendered = error.to_string();
        assert!(rendered.contains(virtual_path), "{rendered}");
        assert!(rendered.contains(&format!(":{line}:")), "{rendered}");
    }
    Ok(())
}

#[test]
fn commonjs_classification_follows_package_type_module_and_cjs_extension() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    write(
        dir.path(),
        "korvid.toml",
        br#"[package]
name = "mixed-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
mixed = "^1.0.0"
"#,
    );
    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nimport esm from \"mixed\";\nimport cjs from \"mixed/cjs\";\nexport default async function main(app) {\n  await app.openWindow({}, () => div().child(esm + \"|\" + cjs.value));\n}\n",
    );
    write_package(
        &store,
        "mixed",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{
    "name": "mixed",
    "version": "1.0.0",
    "type": "module",
    "exports": { ".": "./index.js", "./cjs": "./extra.cjs" }
}"#,
            ),
            ("index.js", b"export default \"esm-value\";\n"),
            (
                "extra.cjs",
                b"'use strict';\nmodule.exports = { value: \"cjs-value\" };\n",
            ),
        ],
    )?;
    write_lockfile(
        dir.path(),
        &[("mixed", "^1.0.0")],
        &[],
        vec![locked_package("mixed", "1.0.0", &[], false)],
    )?;
    let project = Project::load_with_store(dir.path(), &store).map_err(|error| error.to_string())?;
    let prefix = "node_modules/.korvid/mixed@1.0.0/node_modules/mixed/";
    let index = project
        .files
        .iter()
        .find(|file| file.path == format!("{prefix}index.js"))
        .ok_or_else(|| "mixed index.js missing".to_owned())?;
    assert_eq!(index.bytes, b"export default \"esm-value\";\n");

    check::verify_project(&project).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let compiled_bundle = parsed.into_bundle(dir.path(), Vec::new());
    let compiled_app = Headless::launch(&compiled_bundle).map_err(|error| error.to_string())?;
    let window = compiled_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the compiled mixed app must open a window".to_owned())?;
    let compiled_tree = compiled_app.render(window).map_err(|error| error.to_string())?;
    assert!(
        compiled_tree.contains("esm-value|cjs-value"),
        "unexpected compiled tree: {compiled_tree}"
    );

    let disk_bundle = disk_config(dir.path(), &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let disk_index = disk_bundle
        .files()
        .iter()
        .find(|file| file.path == format!("{prefix}index.js"))
        .ok_or_else(|| "disk mixed index.js missing".to_owned())?;
    assert_eq!(disk_index.bytes, b"export default \"esm-value\";\n");
    let disk_extra = disk_bundle
        .files()
        .iter()
        .find(|file| file.path == format!("{prefix}extra.cjs"))
        .ok_or_else(|| "disk mixed extra.cjs missing".to_owned())?;
    let disk_extra_source = std::str::from_utf8(&disk_extra.bytes).map_err(|error| error.to_string())?;
    assert!(disk_extra_source.contains("export default"), "{disk_extra_source}");
    assert!(disk_extra_source.contains("__korvid_cjs_"), "{disk_extra_source}");
    let disk_app = Headless::launch(&disk_bundle).map_err(|error| error.to_string())?;
    let window = disk_app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the disk mixed app must open a window".to_owned())?;
    let disk_tree = disk_app.render(window).map_err(|error| error.to_string())?;
    assert!(
        disk_tree.contains("esm-value|cjs-value"),
        "unexpected disk tree: {disk_tree}"
    );
    assert_eq!(disk_tree, compiled_tree, "disk and compiled trees must match");
    Ok(())
}

#[test]
fn dev_only_dependencies_are_rejected_from_app_code_and_allowed_in_tests() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    write(
        dir.path(),
        "korvid.toml",
        b"[package]\nname = \"dev-deps-demo\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[capabilities]\nfs = false\n\n[dependencies]\npkg = \"^1.0.0\"\n\n[dev.dependencies]\ndev-pkg = \"^1.0.0\"\n",
    );
    write_package(
        &store,
        "pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{ "name": "pkg", "version": "1.0.0", "type": "module", "exports": { ".": "./index.js" } }"#,
            ),
            ("index.js", b"export const value = \"pkg-value\";\n"),
        ],
    )?;
    write_package(
        &store,
        "dev-pkg",
        "1.0.0",
        &[
            (
                "package.json",
                br#"{ "name": "dev-pkg", "version": "1.0.0", "type": "module", "exports": { ".": "./index.js" } }"#,
            ),
            ("index.js", b"export const helper = \"dev-helper\";\n"),
        ],
    )?;
    write_lockfile(
        dir.path(),
        &[("pkg", "^1.0.0")],
        &[("dev-pkg", "^1.0.0")],
        vec![
            locked_package("pkg", "1.0.0", &[], false),
            locked_package("dev-pkg", "1.0.0", &[], true),
        ],
    )?;
    write(
        dir.path(),
        "src/main.js",
        b"import { helper } from \"dev-pkg\";\nexport default function main() { return helper; }\n",
    );
    let error = match Project::load_with_store(dir.path(), &store) {
        Ok(_) => return Err("app code importing a dev-only package must fail".to_owned()),
        Err(error) => error,
    };
    match &error {
        cli::project::ProjectError::Packages(cli::packages::PackageError::DevDependencyFromApp {
            importer,
            specifier,
            package,
        }) => {
            assert_eq!(importer, "src/main.js");
            assert_eq!(specifier, "dev-pkg");
            assert_eq!(package, "dev-pkg");
        }
        other => return Err(format!("unexpected error: {other}")),
    }
    let message = error.to_string();
    assert!(message.contains("dev-only"), "{message}");
    assert!(message.contains("src/main.js"), "{message}");

    write(
        dir.path(),
        "src/main.js",
        b"import { div } from \"korvid\";\nimport { value } from \"pkg\";\nexport default async function main(app) {\n  await app.openWindow({}, () => div().child(value));\n}\n",
    );
    write(
        dir.path(),
        "tests/dev-dependency.test.js",
        b"import { expect, test } from \"korvid/test\";\nimport { helper } from \"dev-pkg\";\n\ntest(\"dev dependency resolves in tests\", () => {\n  expect(helper).toBe(\"dev-helper\");\n});\n",
    );
    let project = Project::load_with_store(dir.path(), &store).map_err(|error| error.to_string())?;
    assert!(
        !project.files.iter().any(|file| file.path.contains("dev-pkg")),
        "the app graph must not include dev-only package files"
    );
    let tests = cli::project::discover_test_files(dir.path()).map_err(|error| error.to_string())?;
    check::verify_project(&project).map_err(|error| error.to_string())?;
    check::verify_test_files(&project, &tests).map_err(|error| error.to_string())?;
    let combined = project.with_test_files(&tests).map_err(|error| error.to_string())?;
    assert_eq!(
        combined.resolved_imports.root.get("dev-pkg").map(String::as_str),
        Some("node_modules/.korvid/dev-pkg@1.0.0/node_modules/dev-pkg/index.js")
    );
    assert!(
        combined
            .files
            .iter()
            .any(|file| file.path == "node_modules/.korvid/dev-pkg@1.0.0/node_modules/dev-pkg/index.js"),
        "the test graph must include the dev-only package files"
    );
    let bundle = disk_config(dir.path(), &combined)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let report = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 1);
    assert_eq!(report.failed(), 0, "{}", korvid::testing::format_report(&report));
    assert_eq!(report.passed(), 1, "{}", korvid::testing::format_report(&report));
    Ok(())
}

#[test]
fn missing_and_outdated_lockfiles_and_missing_packages_ask_for_install() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    write(
        dir.path(),
        "src/main.js",
        b"import { value } from \"pkg\";\nexport default function main() { return value; }\n",
    );
    let manifest_for = |range: &str| {
        format!(
            "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n[dependencies]\npkg = \"{range}\"\n"
        )
    };

    write(dir.path(), "korvid.toml", manifest_for("^1.0.0").as_bytes());
    let error = match Project::load_with_store(dir.path(), &store) {
        Ok(_) => return Err("a missing lockfile must fail".to_owned()),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("missing lockfile"), "{message}");
    assert!(message.contains("korvid install"), "{message}");

    write(dir.path(), "korvid.toml", manifest_for("^2.0.0").as_bytes());
    write_lockfile(
        dir.path(),
        &[("pkg", "^1.0.0")],
        &[],
        vec![locked_package("pkg", "1.0.0", &[], false)],
    )?;
    let error = match Project::load_with_store(dir.path(), &store) {
        Ok(_) => return Err("an outdated lockfile must fail".to_owned()),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("out of date"), "{message}");
    assert!(message.contains("korvid install"), "{message}");

    write(dir.path(), "korvid.toml", manifest_for("^1.0.0").as_bytes());
    let error = match Project::load_with_store(dir.path(), &store) {
        Ok(_) => return Err("a package missing from the store must fail".to_owned()),
        Err(error) => error,
    };
    let message = error.to_string();
    assert!(message.contains("pkg@1.0.0"), "{message}");
    assert!(message.contains("korvid install"), "{message}");
    Ok(())
}

const REACT_NPM_MANIFEST: &str = r#"[package]
name = "react-npm-fixture"
entry = "src/main.js"

[build]
include = ["src/**"]

[modules]
"korvid-refresh" = "src/refresh.prod.js"

[dev.modules]
"korvid-refresh" = "src/refresh.js"

[capabilities]
fs = false

[dependencies]
react = "19.3.1"
react-reconciler = "0.34.0"
react-refresh = "0.17.0"
scheduler = "0.28.0"
"#;

const REACT_RECONCILER_NAMED_IMPORT: &str = "import { Reconciler } from \"react-reconciler\";";
const REACT_RECONCILER_DEFAULT_IMPORT: &str = "import Reconciler from \"react-reconciler\";";

type ReactNpmPackageSpec<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

fn react_npm_fixture_store() -> Result<(tempfile::TempDir, deps::Store), String> {
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    extract_react_npm_fixture(&store)?;
    Ok((cache, store))
}

/// Platform packages `examples/wiki/korvid.toml` opts into via `node_api = true`.
const WIKI_NATIVE_PACKAGES: &[&str] = &[
    "@napi-rs/image-win32-x64-msvc",
    "@napi-rs/image-win32-arm64-msvc",
    "@napi-rs/image-win32-ia32-msvc",
    "@napi-rs/image-linux-x64-gnu",
    "@napi-rs/image-linux-x64-musl",
    "@napi-rs/image-linux-arm64-gnu",
    "@napi-rs/image-linux-arm64-musl",
    "@napi-rs/image-linux-arm-gnueabihf",
    "@napi-rs/image-darwin-x64",
    "@napi-rs/image-darwin-arm64",
];

/// A synthetic dependency store for `examples/wiki`: the adapted JS package
/// plus a header-only addon for every platform package the example opts into,
/// built from the example's own lockfile integrities so the check runs the
/// same on every host without network access or committed binaries.
fn wiki_npm_fixture_store() -> Result<(tempfile::TempDir, deps::Store), String> {
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());
    let lock_path = repository().join("examples").join("wiki").join("korvid.lock");
    let text = std::fs::read_to_string(&lock_path).map_err(|error| format!("read {}: {error}", lock_path.display()))?;
    let lockfile: deps::Lockfile =
        serde_json::from_str(&text).map_err(|error| format!("parse {}: {error}", lock_path.display()))?;
    let main_key = "@napi-rs/image@1.16.1";
    let main = lockfile
        .packages
        .get(main_key)
        .ok_or_else(|| format!("{} is missing `{main_key}`", lock_path.display()))?;
    let main_dir = store
        .import_extracted_package(main_key, &main.integrity, |dir| {
            write_store_package(dir, "@napi-rs/image", "1.16.1", &[])
        })
        .map_err(|error| format!("import {main_key}: {error}"))?;
    let _ = main_dir;
    for name in WIKI_NATIVE_PACKAGES {
        let key = format!("{name}@1.16.1");
        let locked = lockfile
            .packages
            .get(&key)
            .ok_or_else(|| format!("{} is missing `{key}`", lock_path.display()))?;
        let os = locked
            .os
            .as_deref()
            .and_then(|values| values.first())
            .map(String::as_str);
        let cpu = locked
            .cpu
            .as_deref()
            .and_then(|values| values.first())
            .map(String::as_str);
        let addon = fixture_addon(os, cpu)?;
        store
            .import_extracted_package(&key, &locked.integrity, |dir| {
                write_store_package(dir, name, "1.16.1", &[("addon.node", addon.as_slice())])
            })
            .map_err(|error| format!("import {key}: {error}"))?;
    }
    Ok((cache, store))
}

fn write_store_package(dir: &Path, name: &str, version: &str, files: &[(&str, &[u8])]) -> Result<(), deps::DepError> {
    let package_json = format!("{{\"name\":\"{name}\",\"version\":\"{version}\"}}");
    std::fs::write(dir.join("package.json"), package_json)
        .map_err(|error| deps::DepError::Store(format!("write package.json for `{name}`: {error}")))?;
    for (relative, bytes) in files {
        std::fs::write(dir.join(relative), bytes)
            .map_err(|error| deps::DepError::Store(format!("write `{relative}` for `{name}`: {error}")))?;
    }
    Ok(())
}

fn fixture_addon(os: Option<&str>, cpu: Option<&str>) -> Result<Vec<u8>, String> {
    match (os, cpu) {
        (Some("win32"), Some(cpu)) => {
            let machine = match cpu {
                "x64" => 0x8664u16,
                "arm64" => 0xaa64,
                "ia32" => 0x14c,
                other => return Err(format!("no PE machine for cpu `{other}`")),
            };
            let mut bytes = vec![0u8; 0x80];
            bytes[0..2].copy_from_slice(b"MZ");
            bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
            bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
            bytes[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
            bytes[0x40 + 22..0x40 + 24].copy_from_slice(&0x2000u16.to_le_bytes());
            Ok(bytes)
        }
        (Some("darwin"), Some(cpu)) => {
            let cputype = match cpu {
                "x64" => 0x0100_0007u32,
                "arm64" => 0x0100_000cu32,
                other => return Err(format!("no Mach-O cpu for `{other}`")),
            };
            let mut bytes = vec![0u8; 32];
            bytes[0..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
            bytes[4..8].copy_from_slice(&cputype.to_le_bytes());
            bytes[12..16].copy_from_slice(&6u32.to_le_bytes());
            Ok(bytes)
        }
        (Some("linux"), cpu) => {
            let machine = match cpu.unwrap_or("x64") {
                "x64" => 62u16,
                "arm64" => 183,
                "arm" => 3,
                "ia32" => 2,
                other => return Err(format!("no ELF machine for cpu `{other:?}`")),
            };
            let mut bytes = vec![0u8; 64];
            bytes[0..4].copy_from_slice(b"\x7fELF");
            bytes[4] = 2;
            bytes[5] = 1;
            bytes[16..18].copy_from_slice(&3u16.to_le_bytes());
            bytes[18..20].copy_from_slice(&machine.to_le_bytes());
            Ok(bytes)
        }
        other => Err(format!("no fixture addon for {other:?}")),
    }
}

fn extract_react_npm_fixture(store: &deps::Store) -> Result<std::collections::BTreeMap<String, String>, String> {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("react-npm");
    let mut integrities = std::collections::BTreeMap::new();
    for (name, version) in [
        ("react", "19.3.1"),
        ("react-reconciler", "0.34.0"),
        ("react-refresh", "0.17.0"),
        ("scheduler", "0.28.0"),
    ] {
        let tarball_path = fixture_dir.join(format!("{name}-{version}.tgz"));
        let bytes =
            std::fs::read(&tarball_path).map_err(|error| format!("read {}: {error}", tarball_path.display()))?;
        let integrity = deps::sri_sha512(&bytes);
        let key = format!("{name}@{version}");
        store
            .extract_package(&key, &integrity, &bytes)
            .map_err(|error| format!("extract {key}: {error}"))?;
        integrities.insert(key, integrity);
    }
    Ok(integrities)
}

fn copy_react_example_sources(root: &Path) -> Result<(), String> {
    let source_root = repository().join("examples").join("react").join("src");
    let mut pending = vec![source_root.clone()];
    let mut relative_paths = Vec::new();
    while let Some(dir) = pending.pop() {
        let entries = std::fs::read_dir(&dir).map_err(|error| format!("read {}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|error| format!("read {}: {error}", dir.display()))?;
            let path = entry.path();
            let file_type = entry
                .file_type()
                .map_err(|error| format!("file type {}: {error}", path.display()))?;
            if file_type.is_dir() {
                pending.push(path);
            } else if file_type.is_file() {
                let relative = path
                    .strip_prefix(&source_root)
                    .map_err(|error| format!("relative path {}: {error}", path.display()))?
                    .to_path_buf();
                relative_paths.push(relative);
            }
        }
    }
    relative_paths.sort();
    for required in ["refresh.js", "refresh.prod.js", "renderer.js"] {
        if !relative_paths.iter().any(|path| path == Path::new(required)) {
            return Err(format!(
                "examples/react/src/{required} is missing; update the React-from-npm conformance test"
            ));
        }
    }
    for relative in relative_paths {
        let source_path = source_root.join(&relative);
        let bytes = std::fs::read(&source_path).map_err(|error| format!("read {}: {error}", source_path.display()))?;
        if relative == Path::new("renderer.js") {
            let source = std::str::from_utf8(&bytes).map_err(|error| format!("{}: {error}", source_path.display()))?;
            for required in [
                "import RefreshRuntime from \"korvid-refresh\";",
                REACT_RECONCILER_DEFAULT_IMPORT,
            ] {
                if !source.contains(required) {
                    return Err(format!(
                        "{} no longer contains `{required}`; update the React-from-npm conformance test",
                        source_path.display()
                    ));
                }
            }
            if source.contains(REACT_RECONCILER_NAMED_IMPORT) {
                return Err(format!(
                    "{} uses the named reconciler import; update the React-from-npm conformance test",
                    source_path.display()
                ));
            }
        }
        let relative_text = relative
            .to_str()
            .ok_or_else(|| format!("non-UTF-8 path {}", relative.display()))?;
        let project_relative = format!("src/{}", relative_text.replace('\\', "/"));
        write(root, &project_relative, &bytes);
    }
    Ok(())
}

#[test]
fn react_packages_from_npm_compile_and_pass_the_example_suite() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let store = deps::Store::open(cache.path());

    write(dir.path(), "korvid.toml", REACT_NPM_MANIFEST.as_bytes());
    copy_react_example_sources(dir.path())?;
    let example_test = repository()
        .join("examples")
        .join("react")
        .join("tests")
        .join("react.test.js");
    let test_bytes =
        std::fs::read(&example_test).map_err(|error| format!("read {}: {error}", example_test.display()))?;
    write(dir.path(), "tests/react.test.js", &test_bytes);

    let packages: [ReactNpmPackageSpec<'_>; 4] = [
        ("react", "19.3.1", &[]),
        ("react-reconciler", "0.34.0", &[("scheduler", "0.28.0")]),
        ("react-refresh", "0.17.0", &[]),
        ("scheduler", "0.28.0", &[]),
    ];
    let integrities = extract_react_npm_fixture(&store)?;
    let mut locked = std::collections::BTreeMap::new();
    for (name, version, dependencies) in packages {
        let key = format!("{name}@{version}");
        let integrity = integrities
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("fixture integrity missing for {key}"))?;
        locked.insert(
            key,
            deps::LockedPackage {
                name: name.to_owned(),
                version: version.to_owned(),
                resolved: format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"),
                integrity,
                dependencies: string_map(dependencies),
                dev: false,
                optional: false,
                os: None,
                cpu: None,
                libc: None,
            },
        );
    }
    let lockfile = deps::Lockfile {
        lockfile_version: deps::LOCKFILE_VERSION,
        root: deps::LockRoot {
            dependencies: string_map(&[
                ("react", "19.3.1"),
                ("react-reconciler", "0.34.0"),
                ("react-refresh", "0.17.0"),
                ("scheduler", "0.28.0"),
            ]),
            dev_dependencies: Default::default(),
        },
        packages: locked,
    };
    std::fs::write(dir.path().join("korvid.lock"), lockfile.to_json_pretty())
        .map_err(|error| format!("write korvid.lock: {error}"))?;

    let project = Project::load_with_store(dir.path(), &store).map_err(|error| error.to_string())?;
    let virtual_paths: Vec<&str> = project
        .files
        .iter()
        .filter(|file| file.path.starts_with("node_modules/.korvid/"))
        .map(|file| file.path.as_str())
        .collect();
    for expected in [
        "node_modules/.korvid/react@19.3.1/node_modules/react/index.js",
        "node_modules/.korvid/react@19.3.1/node_modules/react/cjs/react.development.js",
        "node_modules/.korvid/react-reconciler@0.34.0/node_modules/react-reconciler/index.js",
        "node_modules/.korvid/react-reconciler@0.34.0/node_modules/react-reconciler/cjs/react-reconciler.development.js",
        "node_modules/.korvid/scheduler@0.28.0/node_modules/scheduler/index.js",
        "node_modules/.korvid/scheduler@0.28.0/node_modules/scheduler/cjs/scheduler.development.js",
        "node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/runtime.js",
        "node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/cjs/react-refresh-runtime.development.js",
    ] {
        assert!(
            virtual_paths.contains(&expected),
            "missing reachable package file {expected} in {virtual_paths:?}"
        );
    }
    for pruned in [
        "node_modules/.korvid/react@19.3.1/node_modules/react/cjs/react.production.js",
        "node_modules/.korvid/react-reconciler@0.34.0/node_modules/react-reconciler/cjs/react-reconciler.production.js",
        "node_modules/.korvid/scheduler@0.28.0/node_modules/scheduler/cjs/scheduler.production.js",
        "node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/cjs/react-refresh-runtime.production.js",
    ] {
        assert!(
            !virtual_paths.contains(&pruned),
            "statically dead production branch {pruned} must not be bundled: {virtual_paths:?}"
        );
    }

    check::verify_project(&project).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.entry, "src/main.js");

    let bundle = disk_config(dir.path(), &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let report = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 1, "{}", korvid::testing::format_report(&report));
    assert_eq!(
        report.failed(),
        0,
        "react npm fixture: {}",
        korvid::testing::format_report(&report)
    );
    assert!(
        report.passed() >= 19,
        "react npm fixture: {}",
        korvid::testing::format_report(&report)
    );
    Ok(())
}

#[test]
fn builtin_utf8_validate_adapter_runs_in_disk_and_compiled_builds() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    write(
        root,
        "korvid.toml",
        br#"[package]
name = "adapter-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
"utf-8-validate" = "^6.0.0"

[native.packages."utf-8-validate"]
adapter = "builtin:utf8-validate"
"#,
    );
    write(
        root,
        "src/main.js",
        br#"import isValidUTF8 from "utf-8-validate";

export default function main() {
  if (!isValidUTF8(new Uint8Array([0xce, 0xba]))) {
    throw new Error("valid UTF-8 was rejected");
  }
  if (isValidUTF8(new Uint8Array([0xff]))) {
    throw new Error("invalid UTF-8 was accepted");
  }
}
"#,
    );
    write_package(
        &store,
        "utf-8-validate",
        "6.0.3",
        &[
            (
                "package.json",
                br#"{"name":"utf-8-validate","version":"6.0.3","main":"index.js"}"#,
            ),
            (
                "index.js",
                b"throw new Error(\"the package's own entry must not run when an adapter is configured\");\n",
            ),
        ],
    )?;
    write_lockfile(
        root,
        &[("utf-8-validate", "^6.0.0")],
        &[],
        vec![locked_package("utf-8-validate", "6.0.3", &[], false)],
    )?;

    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert!(
        project
            .files
            .iter()
            .all(|file| !file.path.starts_with("node_modules/.korvid/")),
        "the adapter replaces the package entry, so no package files are bundled"
    );
    assert_eq!(
        project.resolved_imports.root.get("utf-8-validate").map(String::as_str),
        Some("korvid/adapter/utf-8-validate")
    );
    check::verify_project(&project).map_err(|error| error.to_string())?;

    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    Headless::launch(&disk_bundle).map_err(|error| format!("disk adapter run failed: {error}"))?;

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "x86_64-unknown-linux-gnu", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.entry, "src/main.js");
    assert!(parsed.native_assets.is_empty());
    let compiled_bundle = parsed.into_bundle(Path::new("."), Vec::new());
    Headless::launch(&compiled_bundle).map_err(|error| format!("compiled adapter run failed: {error}"))?;
    Ok(())
}

#[test]
fn native_assets_flow_from_manifest_to_disk_and_snapshot() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());
    write(
        root,
        "korvid.toml",
        br#"[package]
name = "native-demo"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false

[dependencies]
lib-pkg = "1.0.0"

[native.packages.lib-pkg]
include = ["data/**"]
"#,
    );
    write(root, "src/main.js", b"export default function main() {}\n");
    let data = b"native data payload".to_vec();
    let wasm = b"\0asm\x01\0\0\0".to_vec();
    write_package(
        &store,
        "lib-pkg",
        "1.0.0",
        &[
            ("package.json", br#"{"name":"lib-pkg","version":"1.0.0"}"#),
            ("data/table.bin", &data),
            ("data/module.wasm", &wasm),
        ],
    )?;
    write_lockfile(
        root,
        &[("lib-pkg", "1.0.0")],
        &[],
        vec![locked_package("lib-pkg", "1.0.0", &[], false)],
    )?;

    let project =
        Project::load_with_store_env(root, &store, cli::NodeEnv::Production).map_err(|error| error.to_string())?;
    assert_eq!(project.native_assets.len(), 2, "{:?}", project.native_assets);
    assert!(
        project.files.iter().all(|file| !file.path.starts_with("node_modules/")),
        "native assets are not file-table entries"
    );
    let data_asset = project
        .native_assets
        .iter()
        .find(|entry| entry.asset.path.ends_with("data/table.bin"))
        .ok_or_else(|| "data asset should be selected".to_owned())?;
    assert_eq!(data_asset.asset.package, "lib-pkg@1.0.0");
    assert_eq!(data_asset.asset.kind, korvid::NativeAssetKind::Data);
    assert_eq!(data_asset.asset.digest, korvid::sha256_hex(&data));
    assert_eq!(data_asset.bytes, data);
    assert!(data_asset.asset.source.as_ref().is_some_and(|path| path.is_file()));
    let wasm_asset = project
        .native_assets
        .iter()
        .find(|entry| entry.asset.path.ends_with("data/module.wasm"))
        .ok_or_else(|| "wasm asset should be selected".to_owned())?;
    assert_eq!(wasm_asset.asset.kind, korvid::NativeAssetKind::Wasm);

    check::verify_project(&project).map_err(|error| error.to_string())?;
    let disk_bundle = disk_config(root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    assert_eq!(disk_bundle.native_assets().len(), 2);
    Headless::launch(&disk_bundle).map_err(|error| format!("disk native run failed: {error}"))?;

    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "x86_64-unknown-linux-gnu", Some(&program))
        .map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.native_assets.len(), 2);
    let parsed_data = parsed
        .native_assets
        .iter()
        .find(|entry| entry.asset.path.ends_with("data/table.bin"))
        .ok_or_else(|| "data asset should roundtrip".to_owned())?;
    assert_eq!(parsed_data.asset.digest, korvid::sha256_hex(&data));
    assert_eq!(parsed_data.bytes, data);
    assert!(parsed_data.asset.source.is_none());
    let compiled_bundle = parsed.into_bundle(Path::new("."), Vec::new());
    Headless::launch(&compiled_bundle).map_err(|error| format!("compiled native run failed: {error}"))?;
    Ok(())
}

const PROXY_NPM_MANIFEST: &str = r#"[package]
name = "proxy-npm-fixture"
entry = "src/main.js"

[build]
include = ["src/**"]

[capabilities]
fs = false
net = true
net_listen = true

[dependencies]
http-proxy-agent = "7.0.2"
https-proxy-agent = "7.0.6"
tough-cookie = "6.1.1"
"#;

type ProxyNpmPackageSpec<'a> = (&'a str, &'a str, &'a [(&'a str, &'a str)]);

/// Package metadata for the checked-in proxy/cookie fixture tarballs.
const PROXY_NPM_PACKAGES: &[ProxyNpmPackageSpec<'_>] = &[
    (
        "http-proxy-agent",
        "7.0.2",
        &[("agent-base", "7.1.4"), ("debug", "4.4.3")],
    ),
    (
        "https-proxy-agent",
        "7.0.6",
        &[("agent-base", "7.1.4"), ("debug", "4.4.3")],
    ),
    ("tough-cookie", "6.1.1", &[("tldts", "7.6.10")]),
    ("agent-base", "7.1.4", &[]),
    ("debug", "4.4.3", &[("ms", "2.1.3")]),
    ("ms", "2.1.3", &[]),
    ("tldts", "7.6.10", &[("tldts-core", "7.6.10")]),
    ("tldts-core", "7.6.10", &[]),
];

const PROXY_HTTP_WRAPPER: &str = r#"import pkg from "http-proxy-agent";

export const HttpProxyAgent = pkg.HttpProxyAgent;
export default pkg;
"#;

const PROXY_HTTPS_WRAPPER: &str = r#"import pkg from "https-proxy-agent";

export const HttpsProxyAgent = pkg.HttpsProxyAgent;
export default pkg;
"#;

const PROXY_MAIN: &str = r#"import { div } from "korvid";
import { CookieJar } from "tough-cookie";
import { HttpProxyAgent } from "./adapters/http-proxy-agent.js";
import { HttpsProxyAgent } from "./adapters/https-proxy-agent.js";

export default async function main(app) {
  const agent = new HttpProxyAgent("http://127.0.0.1:8888");
  const secure = new HttpsProxyAgent("http://127.0.0.1:8888");
  const jar = new CookieJar();
  await app.openWindow({}, () => div().child(String(Boolean(agent) && Boolean(secure) && Boolean(jar))));
}
"#;

const PROXY_TEST_SOURCE: &str = r#"import { test } from "korvid/test";
import http from "node:http";
import https from "node:https";
import net from "node:net";
import { CookieJar } from "tough-cookie";
import { HttpProxyAgent } from "../src/adapters/http-proxy-agent.js";
import { HttpsProxyAgent } from "../src/adapters/https-proxy-agent.js";

const CA_PEM = __CA_PEM__;
const CERT_PEM = __CERT_PEM__;
const KEY_PEM = __KEY_PEM__;

function listen(server) {
  return new Promise((resolve, reject) => {
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => resolve(server.address().port));
  });
}

test("http-proxy-agent routes an HTTP request through a proxy and tough-cookie stores the cookie", async () => {
  const origin = http.createServer((req, res) => {
    res.writeHead(200, { "Content-Type": "text/plain", "Set-Cookie": "session=abc123; Path=/; HttpOnly" });
    res.end("origin:" + req.url);
  });
  const originPort = await listen(origin);
  const seen = [];
  const proxy = http.createServer((req, res) => {
    seen.push(req.url);
    const target = new URL(req.url);
    const upstream = http.request(
      {
        host: target.hostname,
        port: Number(target.port),
        path: target.pathname + target.search,
        method: req.method,
        headers: req.headers,
      },
      (upstreamRes) => {
        res.writeHead(upstreamRes.statusCode, upstreamRes.headers);
        upstreamRes.pipe(res);
      },
    );
    upstream.on("error", (error) => {
      res.writeHead(502, { "Content-Type": "text/plain" });
      res.end(String(error));
    });
    req.pipe(upstream);
  });
  const proxyPort = await listen(proxy);
  const agent = new HttpProxyAgent("http://127.0.0.1:" + proxyPort);
  const response = await new Promise((resolve, reject) => {
    const request = http.get("http://127.0.0.1:" + originPort + "/hello?x=1", { agent }, (res) => {
      let body = "";
      res.setEncoding("utf8");
      res.on("data", (chunk) => (body += chunk));
      res.on("end", () => resolve({ status: res.statusCode, headers: res.headers, body }));
    });
    request.on("error", reject);
  });
  const jar = new CookieJar();
  const setCookie = response.headers["set-cookie"];
  await jar.setCookie(Array.isArray(setCookie) ? setCookie[0] : setCookie, "http://127.0.0.1:" + originPort + "/");
  const stored = await jar.getCookieString("http://127.0.0.1:" + originPort + "/hello");
  origin.close();
  proxy.close();
  if (response.status !== 200 || response.body !== "origin:/hello?x=1") {
    throw new Error("unexpected response " + JSON.stringify(response));
  }
  if (seen[0] !== "http://127.0.0.1:" + originPort + "/hello?x=1") {
    throw new Error("proxy did not see absolute URI: " + JSON.stringify(seen));
  }
  if (stored !== "session=abc123") {
    throw new Error("tough-cookie stored " + JSON.stringify(stored));
  }
});

test("https-proxy-agent tunnels through CONNECT to an HTTPS origin", async () => {
  const origin = https.createServer({ cert: CERT_PEM, key: KEY_PEM, ca: CA_PEM }, (req, res) => {
    res.writeHead(200, { "Content-Type": "text/plain" });
    res.end("secure:" + req.url);
  });
  const originPort = await listen(origin);
  const connects = [];
  const proxy = http.createServer();
  proxy.on("connect", (req, socket, head) => {
    connects.push(req.url);
    const parts = req.url.split(":");
    const upstream = net.connect(Number(parts[1]), parts[0], () => {
      socket.write("HTTP/1.1 200 Connection Established\r\n\r\n");
      if (head.length > 0) {
        upstream.write(head);
      }
      upstream.pipe(socket);
      socket.pipe(upstream);
    });
    upstream.on("error", () => socket.destroy());
    socket.on("error", () => upstream.destroy());
  });
  const proxyPort = await listen(proxy);
  const agent = new HttpsProxyAgent("http://127.0.0.1:" + proxyPort);
  const response = await new Promise((resolve, reject) => {
    const request = https.get(
      "https://127.0.0.1:" + originPort + "/secret",
      { agent, ca: CA_PEM, servername: "localhost" },
      (res) => {
        let body = "";
        res.setEncoding("utf8");
        res.on("data", (chunk) => (body += chunk));
        res.on("end", () => resolve({ status: res.statusCode, body }));
      },
    );
    request.on("error", reject);
  });
  origin.close();
  proxy.close();
  if (response.status !== 200 || response.body !== "secure:/secret") {
    throw new Error("unexpected response " + JSON.stringify(response));
  }
  if (connects[0] !== "127.0.0.1:" + originPort) {
    throw new Error("proxy did not see CONNECT: " + JSON.stringify(connects));
  }
});
"#;

fn pem_block_from_der(label: &str, der: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut payload = String::new();
    for chunk in der.chunks(3) {
        let first = u32::from(chunk[0]);
        let second = u32::from(*chunk.get(1).unwrap_or(&0));
        let third = u32::from(*chunk.get(2).unwrap_or(&0));
        let packed = (first << 16) | (second << 8) | third;
        payload.push(char::from(ALPHABET[((packed >> 18) & 63) as usize]));
        payload.push(char::from(ALPHABET[((packed >> 12) & 63) as usize]));
        payload.push(if chunk.len() > 1 {
            char::from(ALPHABET[((packed >> 6) & 63) as usize])
        } else {
            '='
        });
        payload.push(if chunk.len() > 2 {
            char::from(ALPHABET[(packed & 63) as usize])
        } else {
            '='
        });
    }
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in payload.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn extract_proxy_npm_fixture(store: &deps::Store) -> Result<std::collections::BTreeMap<String, String>, String> {
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("proxy-npm");
    let mut integrities = std::collections::BTreeMap::new();
    for (name, version, _) in PROXY_NPM_PACKAGES {
        let tarball_path = fixture_dir.join(format!("{name}-{version}.tgz"));
        let bytes =
            std::fs::read(&tarball_path).map_err(|error| format!("read {}: {error}", tarball_path.display()))?;
        let integrity = deps::sri_sha512(&bytes);
        let key = format!("{name}@{version}");
        store
            .extract_package(&key, &integrity, &bytes)
            .map_err(|error| format!("extract {key}: {error}"))?;
        integrities.insert(key, integrity);
    }
    Ok(integrities)
}

#[test]
fn proxy_and_cookie_packages_from_npm_work_against_local_servers() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());

    write(root, "korvid.toml", PROXY_NPM_MANIFEST.as_bytes());
    write(root, "src/main.js", PROXY_MAIN.as_bytes());
    write(root, "src/adapters/http-proxy-agent.js", PROXY_HTTP_WRAPPER.as_bytes());
    write(
        root,
        "src/adapters/https-proxy-agent.js",
        PROXY_HTTPS_WRAPPER.as_bytes(),
    );
    let fixture_dir = repository()
        .join("crates")
        .join("korvid")
        .join("tests")
        .join("fixtures");
    let read_der = |file: &str| -> Result<Vec<u8>, String> {
        let path = fixture_dir.join(file);
        std::fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))
    };
    let ca_pem = pem_block_from_der("CERTIFICATE", &read_der("tls-ca.der")?);
    let cert_pem = pem_block_from_der("CERTIFICATE", &read_der("tls-leaf-cert.der")?);
    let key_pem = pem_block_from_der("PRIVATE KEY", &read_der("tls-leaf-key.der")?);
    let write_json = |value: &str| serde_json::to_string(value).map_err(|error| error.to_string());
    let test_source = PROXY_TEST_SOURCE
        .replace("__CA_PEM__", &write_json(&ca_pem)?)
        .replace("__CERT_PEM__", &write_json(&cert_pem)?)
        .replace("__KEY_PEM__", &write_json(&key_pem)?);
    write(root, "tests/proxy.test.js", test_source.as_bytes());

    let integrities = extract_proxy_npm_fixture(&store)?;
    let mut locked = std::collections::BTreeMap::new();
    for (name, version, dependencies) in PROXY_NPM_PACKAGES {
        let key = format!("{name}@{version}");
        let integrity = integrities
            .get(&key)
            .cloned()
            .ok_or_else(|| format!("fixture integrity missing for {key}"))?;
        locked.insert(
            key,
            deps::LockedPackage {
                name: (*name).to_owned(),
                version: (*version).to_owned(),
                resolved: format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"),
                integrity,
                dependencies: string_map(dependencies),
                dev: false,
                optional: false,
                os: None,
                cpu: None,
                libc: None,
            },
        );
    }
    let lockfile = deps::Lockfile {
        lockfile_version: deps::LOCKFILE_VERSION,
        root: deps::LockRoot {
            dependencies: string_map(&[
                ("http-proxy-agent", "7.0.2"),
                ("https-proxy-agent", "7.0.6"),
                ("tough-cookie", "6.1.1"),
            ]),
            dev_dependencies: Default::default(),
        },
        packages: locked,
    };
    std::fs::write(root.join("korvid.lock"), lockfile.to_json_pretty())
        .map_err(|error| format!("write korvid.lock: {error}"))?;

    let project = Project::load_with_store(root, &store).map_err(|error| error.to_string())?;

    // tldts has no `type: module` but exposes its ESM through `module`; that
    // whole relative subtree must compile as ESM, while agent-base stays CJS.
    assert!(
        !project.file_is_common_js("node_modules/.korvid/tldts@7.6.10/node_modules/tldts/dist/es6/index.js"),
        "tldts' `module` entry must compile as ESM"
    );
    assert!(
        !project.file_is_common_js("node_modules/.korvid/tldts@7.6.10/node_modules/tldts/dist/es6/src/suffix-trie.js"),
        "relative files imported by a `module` entry are ESM too"
    );
    assert!(
        project.file_is_common_js("node_modules/.korvid/agent-base@7.1.4/node_modules/agent-base/dist/index.js"),
        "a package without `type: module` stays CommonJS"
    );

    check::verify_project(&project).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    assert_eq!(parsed.entry, "src/main.js");

    let mut config = disk_config(root, &project);
    let net = match &project.manifest.capabilities.net {
        cli::manifest::NetSetting::Disabled => korvid::disk::DiskNet::Toggle(false),
        cli::manifest::NetSetting::Unrestricted => korvid::disk::DiskNet::Toggle(true),
        cli::manifest::NetSetting::AllowList(patterns) => korvid::disk::DiskNet::List(patterns.clone()),
    };
    config.net = Some(net);
    config.net_listen = project
        .manifest
        .capabilities
        .net_listen
        .as_ref()
        .map(|setting| match setting {
            cli::manifest::NetSetting::Disabled => korvid::disk::DiskNet::Toggle(false),
            cli::manifest::NetSetting::Unrestricted => korvid::disk::DiskNet::Toggle(true),
            cli::manifest::NetSetting::AllowList(patterns) => korvid::disk::DiskNet::List(patterns.clone()),
        });
    let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
    let report = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 1, "{}", korvid::testing::format_report(&report));
    assert_eq!(
        report.failed(),
        0,
        "proxy npm fixture: {}",
        korvid::testing::format_report(&report)
    );
    assert!(
        report.passed() >= 2,
        "proxy npm fixture: {}",
        korvid::testing::format_report(&report)
    );
    Ok(())
}

const WASM_NPM_MANIFEST: &str = r#"[package]
name = "wasm-npm-fixture"
entry = "src/main.js"

[build]
include = ["src/**", "tests/**"]

[capabilities]
fs = false

[dependencies]
vscode-oniguruma = "1.7.0"
vscode-textmate = "9.4.1"
"@vscode/tree-sitter-wasm" = "0.3.1"
"#;

/// Package metadata for the checked-in WASM language fixture tarballs.
const WASM_NPM_PACKAGES: &[(&str, &str)] = &[
    ("vscode-oniguruma", "1.7.0"),
    ("vscode-textmate", "9.4.1"),
    ("@vscode/tree-sitter-wasm", "0.3.1"),
];

const WASM_ONIGURUMA_WRAPPER: &str = r#"import pkg from "vscode-oniguruma";

export const loadWASM = pkg.loadWASM;
export const OnigScanner = pkg.OnigScanner;
export const OnigString = pkg.OnigString;
export const createOnigScanner = pkg.createOnigScanner;
export const createOnigString = pkg.createOnigString;
export default pkg;
"#;

const WASM_TEXTMATE_WRAPPER: &str = r#"import pkg from "vscode-textmate";

export const Registry = pkg.Registry;
export const INITIAL = pkg.INITIAL;
export const parseRawGrammar = pkg.parseRawGrammar;
export default pkg;
"#;

const WASM_TREE_SITTER_WRAPPER: &str = r#"import pkg from "@vscode/tree-sitter-wasm";

export const Parser = pkg.Parser;
export const Language = pkg.Language;
export const Query = pkg.Query;
export default pkg;
"#;

const WASM_MAIN: &str = r#"import { div } from "korvid";
import onigWasm from "vscode-oniguruma/release/onig.wasm";
import treeSitterWasm from "@vscode/tree-sitter-wasm/wasm/tree-sitter.wasm";

if (!WebAssembly.validate(onigWasm)) {
  throw new Error("onig.wasm bytes did not survive compilation");
}
if (!WebAssembly.validate(treeSitterWasm)) {
  throw new Error("tree-sitter.wasm bytes did not survive compilation");
}

export default function main(app) {
  return div();
}
"#;

fn wasm_package_tarball(name: &str, version: &str) -> String {
    let flattened = name.trim_start_matches('@').replace('/', "-");
    format!("{flattened}-{version}.tgz")
}

#[test]
fn wasm_language_packages_from_npm_load_and_run() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let cache = tempfile::tempdir().map_err(|error| format!("cache temp dir: {error}"))?;
    let root = dir.path();
    let store = deps::Store::open(cache.path());

    write(root, "korvid.toml", WASM_NPM_MANIFEST.as_bytes());
    write(root, "src/main.js", WASM_MAIN.as_bytes());
    write(
        root,
        "src/adapters/vscode-oniguruma.js",
        WASM_ONIGURUMA_WRAPPER.as_bytes(),
    );
    write(
        root,
        "src/adapters/vscode-textmate.js",
        WASM_TEXTMATE_WRAPPER.as_bytes(),
    );
    write(root, "src/adapters/tree-sitter.js", WASM_TREE_SITTER_WRAPPER.as_bytes());
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("wasm-npm");
    let test_source = std::fs::read_to_string(fixture_dir.join("wasm.test.js"))
        .map_err(|error| format!("read wasm.test.js: {error}"))?;
    write(root, "tests/wasm.test.js", test_source.as_bytes());

    let mut locked = std::collections::BTreeMap::new();
    for (name, version) in WASM_NPM_PACKAGES {
        let tarball = wasm_package_tarball(name, version);
        let tarball_path = fixture_dir.join(&tarball);
        let bytes =
            std::fs::read(&tarball_path).map_err(|error| format!("read {}: {error}", tarball_path.display()))?;
        let integrity = deps::sri_sha512(&bytes);
        let key = format!("{name}@{version}");
        let base = name.rsplit('/').next().unwrap_or(name);
        store
            .extract_package(&key, &integrity, &bytes)
            .map_err(|error| format!("extract {key}: {error}"))?;
        locked.insert(
            key,
            deps::LockedPackage {
                name: (*name).to_owned(),
                version: (*version).to_owned(),
                resolved: format!("https://registry.npmjs.org/{name}/-/{base}-{version}.tgz"),
                integrity,
                dependencies: Default::default(),
                dev: false,
                optional: false,
                os: None,
                cpu: None,
                libc: None,
            },
        );
    }
    let lockfile = deps::Lockfile {
        lockfile_version: deps::LOCKFILE_VERSION,
        root: deps::LockRoot {
            dependencies: string_map(WASM_NPM_PACKAGES),
            dev_dependencies: Default::default(),
        },
        packages: locked,
    };
    std::fs::write(root.join("korvid.lock"), lockfile.to_json_pretty())
        .map_err(|error| format!("write korvid.lock: {error}"))?;

    let project = Project::load_with_store(root, &store).map_err(|error| error.to_string())?;
    check::verify_project(&project).map_err(|error| error.to_string())?;
    let program = compile::compile_project(&project).map_err(|error| error.to_string())?;
    let snapshot_bytes = snapshot::encode_snapshot(&project, "t", Some(&program)).map_err(|error| error.to_string())?;
    let payload = &snapshot_bytes[..snapshot_bytes.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;

    // A package `.wasm` subpath import is a bytes module: the compiled snapshot
    // keeps the wasm files (JavaScript sources are compiled away) as `Bytes`.
    let mut wasm_files: Vec<(&str, korvid::FileKind)> = parsed
        .files
        .iter()
        .filter(|file| file.path.ends_with(".wasm"))
        .map(|file| (file.path.as_str(), file.kind))
        .collect();
    wasm_files.sort_by_key(|(path, _)| *path);
    let expected_wasm = [
        (
            "node_modules/.korvid/@vscode/tree-sitter-wasm@0.3.1/node_modules/@vscode/tree-sitter-wasm/wasm/tree-sitter-javascript.wasm",
            korvid::FileKind::Bytes,
        ),
        (
            "node_modules/.korvid/@vscode/tree-sitter-wasm@0.3.1/node_modules/@vscode/tree-sitter-wasm/wasm/tree-sitter-typescript.wasm",
            korvid::FileKind::Bytes,
        ),
        (
            "node_modules/.korvid/@vscode/tree-sitter-wasm@0.3.1/node_modules/@vscode/tree-sitter-wasm/wasm/tree-sitter.wasm",
            korvid::FileKind::Bytes,
        ),
        (
            "node_modules/.korvid/vscode-oniguruma@1.7.0/node_modules/vscode-oniguruma/release/onig.wasm",
            korvid::FileKind::Bytes,
        ),
    ];
    assert_eq!(wasm_files, expected_wasm.to_vec());

    let config = disk_config(root, &project);
    let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
    let report = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 1, "{}", korvid::testing::format_report(&report));
    assert_eq!(
        report.failed(),
        0,
        "wasm npm fixture: {}",
        korvid::testing::format_report(&report)
    );
    assert_eq!(
        report.passed(),
        3,
        "wasm npm fixture: {}",
        korvid::testing::format_report(&report)
    );

    // Launching the compiled snapshot runs the entry module, which validates
    // the wasm bytes that survived compilation.
    let compiled = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let compiled_bundle = compiled.into_bundle(root, Vec::new());
    Headless::launch(&compiled_bundle).map_err(|error| error.to_string())?;
    Ok(())
}
