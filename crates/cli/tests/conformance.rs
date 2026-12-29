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
use korvid::{Bundle, Headless, HostBuilder};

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
        b"import { div } from \"korvid\";\nimport path from \"node:path\";\nimport { Buffer } from \"node:buffer\";\nimport process from \"node:process\";\nexport default async function main(app) {\n  await app.openWindow({}, () => div().child(path.posix.join(\"a\", \"b\") + \"|\" + Buffer.from(\"ok\").toString(\"hex\") + \"|\" + process.argv.join(\",\")));\n}\n",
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
    assert!(tree.contains("a/b|6f6b|compiled,--flag"), "unexpected tree: {tree}");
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
    let expected = [
        ("examples/counter", "counter", 1, FileKind::Js),
        ("examples/assets", "assets", 4, FileKind::Js),
        ("examples/host", "host-demo", 1, FileKind::Js),
        ("examples/input", "input-demo", 1, FileKind::Js),
        ("examples/list", "list-demo", 1, FileKind::Js),
        ("examples/typescript", "typescript-demo", 2, FileKind::Js),
        ("examples/react", "react-demo", 8, FileKind::Js),
    ];
    for (relative, name, file_count, entry_kind) in expected {
        let root = repository.join(relative);
        let report = check::check(&root).map_err(|error| format!("{relative}: {error}"))?;
        assert_eq!(report.name, name, "{relative}");
        assert_eq!(report.files, file_count, "{relative}");
        assert!(report.payload_len > 0, "{relative}");
        let project = Project::load(&root).map_err(|error| format!("{relative}: {error}"))?;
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
    let root = repository().join("examples").join("react");
    let project = Project::load(&root).map_err(|error| error.to_string())?;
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
        modules: project.manifest.module_aliases(false),
        resolved_imports: Default::default(),
        package_roots: Vec::new(),
        watch: false,
    }
}

#[test]
fn example_tests_run_through_the_headless_test_runner() -> Result<(), String> {
    for (relative, expected_passed) in [
        ("examples/counter", 3),
        ("examples/input", 2),
        ("examples/list", 3),
        ("examples/typescript", 2),
        ("examples/react", 18),
    ] {
        let root = repository().join(relative);
        let project = Project::load(&root).map_err(|error| error.to_string())?;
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
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let report = check::check(&root).map_err(|error| error.to_string())?;
    assert_eq!(report.files, 7);
    assert_eq!(report.tests, 1);
    let bundle = disk_config(&root, &project)
        .load_bundle(Vec::new())
        .map_err(|error| error.to_string())?;
    let ran = korvid::testing::run_tests(&bundle, HostBuilder::new()).map_err(|error| error.to_string())?;
    assert_eq!(
        ran.failed(),
        0,
        "react template: {}",
        korvid::testing::format_report(&ran)
    );
    assert_eq!(
        ran.passed(),
        1,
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
