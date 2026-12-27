//! Conformance across the two halves of snapshot format v1: the CLI encodes a
//! project and `korvid::snapshot` (the runner's decoder) reads it back.

use std::path::{Path, PathBuf};

use cli::build;
use cli::check;
use cli::project::{FileKind, Project};
use cli::snapshot;
use korvid::snapshot::{Snapshot, SnapshotFs};
use korvid::{Bundle, Headless, HostBuilder};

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
    let snapshot = snapshot::encode_snapshot(&project, target).map_err(|error| error.to_string())?;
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
    assert_eq!(loaded.files.len(), 6);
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
        let snapshot = snapshot::encode_snapshot(&project, "t").map_err(|error| error.to_string())?;
        let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
        let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
        assert_eq!(parsed.fs, expected);
    }
    Ok(())
}

#[test]
fn changing_a_file_changes_the_payload_but_identical_inputs_do_not() -> Result<(), String> {
    let dir = fixture_project()?;
    let project = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let first = snapshot::encode_snapshot(&project, "t").map_err(|error| error.to_string())?;
    let second = snapshot::encode_snapshot(&project, "t").map_err(|error| error.to_string())?;
    assert_eq!(first, second);

    write(dir.path(), "assets/note.txt", b"different length");
    let changed = Project::load(dir.path()).map_err(|error| error.to_string())?;
    let third = snapshot::encode_snapshot(&changed, "t").map_err(|error| error.to_string())?;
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

#[test]
fn example_tests_run_through_the_headless_test_runner() -> Result<(), String> {
    for (relative, expected_passed) in [("examples/counter", 3), ("examples/input", 2), ("examples/list", 2)] {
        let root = repository().join(relative);
        let project = Project::load(&root).map_err(|error| error.to_string())?;
        let tests = cli::project::discover_test_files(&root).map_err(|error| error.to_string())?;
        check::verify_project(&project, false).map_err(|error| error.to_string())?;
        check::verify_test_files(&project, &tests, false).map_err(|error| error.to_string())?;
        let test_module = tests
            .iter()
            .find(|file| file.path.ends_with(".test.js"))
            .ok_or_else(|| format!("{relative}: no test module discovered"))?;
        let test_path = test_module.path.clone();
        let test_snapshot = cli::test::test_project(&project, &tests);
        let snapshot =
            snapshot::encode_snapshot(&test_snapshot, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
        let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
        assert!(
            parsed.files.iter().any(|file| file.path == test_path),
            "{relative}: the test snapshot carries the test module"
        );
        let bundle = parsed.into_bundle(&root, Vec::new());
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
fn example_host_tests_use_the_host_crate_modules() -> Result<(), String> {
    let root = repository().join("examples").join("host");
    let project = Project::load(&root).map_err(|error| error.to_string())?;
    let tests = cli::project::discover_test_files(&root).map_err(|error| error.to_string())?;
    check::verify_project(&project, true).map_err(|error| error.to_string())?;
    check::verify_test_files(&project, &tests, true).map_err(|error| error.to_string())?;
    let test_snapshot = cli::test::test_project(&project, &tests);
    let snapshot =
        snapshot::encode_snapshot(&test_snapshot, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
    let payload = &snapshot[..snapshot.len() - snapshot::FOOTER_LEN];
    let parsed = Snapshot::parse(payload).map_err(|error| error.to_string())?;
    let bundle = parsed.into_bundle(&root, Vec::new());
    let mut host = HostBuilder::new();
    host_demo_host::register(&mut host).map_err(|error| format!("register failed: {error}"))?;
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
    host_demo_host::register(&mut host).map_err(|error| format!("register failed: {error}"))?;
    let app = Headless::launch_with_host(&bundle, host).map_err(|error| error.to_string())?;
    let tree = app.render(1)?;
    assert!(tree.contains(&format!("platform: {}", std::env::consts::OS)), "{tree}");
    assert!(tree.contains(&format!("arch: {}", std::env::consts::ARCH)), "{tree}");
    assert!(tree.contains(&format!("pid: {}", std::process::id())), "{tree}");
    assert!(tree.contains("hook: installed by the host launch hook"), "{tree}");
    assert!(tree.contains("Clicks: 0"), "{tree}");
    Ok(())
}
