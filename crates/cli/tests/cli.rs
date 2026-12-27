//! Acceptance tests for the `korvid` binary: every command, flag and exit code
//! exercised through the real executable with no embedded runners.

use std::path::Path;
use std::process::{Command, Output, Stdio};

fn korvid(cwd: &Path, args: &[&str]) -> Output {
    match Command::new(env!("CARGO_BIN_EXE_korvid"))
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) => panic!("cannot run korvid {args:?}: {error}"),
    }
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn code(output: &Output) -> i32 {
    match output.status.code() {
        Some(code) => code,
        None => panic!("process terminated without a code"),
    }
}

fn init_project(dir: &Path, name: &str) -> std::path::PathBuf {
    let output = korvid(dir, &["init", name]);
    assert_eq!(code(&output), 0, "init failed: {}", stderr(&output));
    dir.join(name)
}

#[test]
fn init_check_doctor_and_failed_basic_build() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "demo");
    let created = stdout(&korvid(dir.path(), &["init", "copy"]));
    assert!(created.contains("created korvid.toml"), "{created}");
    assert!(created.contains("created src/main.js"), "{created}");
    assert!(created.contains("created korvid.d.ts"), "{created}");
    assert!(created.contains("created tsconfig.json"), "{created}");

    let check = korvid(&project, &["check"]);
    assert_eq!(code(&check), 0, "check failed: {}", stderr(&check));
    let text = stdout(&check);
    assert!(text.contains("ok: demo ("), "{text}");
    assert!(text.contains("files, snapshot payload"), "{text}");

    let version = korvid(&project, &["--version"]);
    assert_eq!(code(&version), 0);
    assert_eq!(stdout(&version).trim(), format!("korvid {}", env!("CARGO_PKG_VERSION")));

    let help = korvid(&project, &["help"]);
    assert_eq!(code(&help), 0);
    assert!(stdout(&help).contains("Usage:"), "{}", stdout(&help));

    let doctor = korvid(&project, &["doctor"]);
    assert_eq!(code(&doctor), 0, "doctor failed: {}", stderr(&doctor));
    let text = stdout(&doctor);
    assert!(text.contains("korvid CLI"), "{text}");
    assert!(text.contains("JS API version 0.1"), "{text}");
    assert!(
        text.contains(&format!("host target {}", cli::runners::host_target())),
        "{text}"
    );
    assert!(text.contains("embedded runners:"), "{text}");

    // No runners are embedded in the test build: basic mode names the target
    // and suggests full mode.
    let build = korvid(&project, &["build", "--mode", "basic"]);
    assert_eq!(code(&build), 1, "unexpected build: {}", stdout(&build));
    let text = stderr(&build);
    assert!(
        text.contains(&format!(
            "no embedded runner for target `{}`",
            cli::runners::host_target()
        )),
        "{text}"
    );
    assert!(text.contains("--mode full"), "{text}");

    let profile = korvid(&project, &["build", "--profile", "release"]);
    assert_eq!(code(&profile), 1);
    assert!(
        stderr(&profile).contains("only applies to full mode"),
        "{}",
        stderr(&profile)
    );

    let dev = korvid(&project, &["dev", "--no-watch"]);
    assert_eq!(code(&dev), 1);
    assert!(stderr(&dev).contains("no embedded runner"), "{}", stderr(&dev));

    let run = korvid(&project, &["run"]);
    assert_eq!(code(&run), 1);
    assert!(stderr(&run).contains("no embedded runner"), "{}", stderr(&run));

    let unknown = korvid(&project, &["frobnicate"]);
    assert_eq!(code(&unknown), 2);
    assert!(
        stderr(&unknown).contains("unknown command `frobnicate`"),
        "{}",
        stderr(&unknown)
    );
}

#[test]
fn check_rejects_broken_projects_with_exit_one() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "broken");

    // A broken import is reported with the importer and the specifier.
    let source = project.join("src/main.js");
    if let Err(error) = std::fs::write(
        &source,
        "import x from \"./missing.js\";\nexport default function main() {}\n",
    ) {
        panic!("write main.js: {error}");
    }
    let output = korvid(&project, &["check"]);
    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("src/main.js"), "{text}");
    assert!(text.contains("./missing.js"), "{text}");

    // A manifest with an unknown key is rejected as an invalid manifest.
    if let Err(error) = std::fs::write(
        project.join("korvid.toml"),
        "[package]\nname = \"broken\"\nbogus = true\n",
    ) {
        panic!("write manifest: {error}");
    }
    let output = korvid(&project, &["check"]);
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).contains("invalid manifest"), "{}", stderr(&output));

    // A missing manifest names the file.
    let empty = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let output = korvid(empty.path(), &["check"]);
    assert_eq!(code(&output), 1);
    assert!(stderr(&output).contains("korvid.toml"), "{}", stderr(&output));
}

#[test]
fn clean_requires_yes_and_removes_the_cache() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "demo");
    let cache = project.join("target").join("korvid");
    if let Err(error) = std::fs::create_dir_all(&cache) {
        panic!("create cache: {error}");
    }
    if let Err(error) = std::fs::write(cache.join("snapshot"), b"x") {
        panic!("write cache: {error}");
    }

    let refused = korvid(&project, &["clean"]);
    assert_eq!(code(&refused), 1);
    assert!(stderr(&refused).contains("without `--yes`"), "{}", stderr(&refused));
    assert!(cache.exists(), "a refused clean must not remove the cache");

    let removed = korvid(&project, &["clean", "--yes"]);
    assert_eq!(code(&removed), 0, "{}", stderr(&removed));
    assert!(stdout(&removed).contains("removed"), "{}", stdout(&removed));
    assert!(!cache.exists());

    let nothing = korvid(&project, &["clean", "--yes"]);
    assert_eq!(code(&nothing), 0);
    assert!(stdout(&nothing).contains("nothing to clean"), "{}", stdout(&nothing));
}

#[test]
fn full_mode_errors_before_cargo_for_bad_host_configuration() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "full-demo");
    let manifest = match std::fs::read_to_string(project.join("korvid.toml")) {
        Ok(text) => text,
        Err(error) => panic!("read manifest: {error}"),
    };
    let manifest = format!("{manifest}\n[full]\nhost = \"rust\"\nmodules = [\"host_info\"]\n");
    if let Err(error) = std::fs::write(project.join("korvid.toml"), manifest) {
        panic!("write manifest: {error}");
    }
    if let Err(error) = std::fs::write(
        project.join("src/main.js"),
        "import { pid } from \"host_info\";\nexport default function main() {}\n",
    ) {
        panic!("write main.js: {error}");
    }
    let tests = project.join("tests");
    if let Err(error) = std::fs::create_dir_all(&tests) {
        panic!("create tests dir: {error}");
    }
    if let Err(error) = std::fs::write(
        tests.join("host.test.js"),
        "import { test } from \"korvid/test\";\ntest(\"ok\", () => {});\n",
    ) {
        panic!("write host.test.js: {error}");
    }

    // The manifest's resolved mode is full, so `check` accepts the declared
    // host module.
    let check = korvid(&project, &["check"]);
    assert_eq!(code(&check), 0, "check failed: {}", stderr(&check));

    for invocation in [vec!["build"], vec!["run"], vec!["dev", "--no-watch"], vec!["test"]] {
        let output = korvid(&project, &invocation);
        assert_eq!(code(&output), 1, "{invocation:?}: {}", stdout(&output));
        let text = stderr(&output);
        assert!(text.contains("invalid `[full] host` crate"), "{invocation:?}: {text}");
        assert!(text.contains("Cargo.toml"), "{invocation:?}: {text}");
    }

    let basic = korvid(&project, &["build", "--mode", "basic"]);
    assert_eq!(code(&basic), 1);
    assert!(
        stderr(&basic).contains("only available in full mode"),
        "{}",
        stderr(&basic)
    );
}

#[test]
fn test_command_finds_validates_and_requires_a_runner() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "tested");

    let none = korvid(&project, &["test"]);
    assert_eq!(code(&none), 0, "{}", stderr(&none));
    assert!(stdout(&none).contains("no test files found"), "{}", stdout(&none));

    let tests = project.join("tests");
    if let Err(error) = std::fs::create_dir_all(&tests) {
        panic!("create tests dir: {error}");
    }
    if let Err(error) = std::fs::write(
        tests.join("counter.test.js"),
        "import { expect, test } from \"korvid/test\";\ntest(\"ok\", () => { expect(1).toBe(1); });\n",
    ) {
        panic!("write counter.test.js: {error}");
    }

    let check = korvid(&project, &["check"]);
    assert_eq!(code(&check), 0, "{}", stderr(&check));
    assert!(stdout(&check).contains("1 test file"), "{}", stdout(&check));

    // No runner is embedded in the acceptance-test build: basic mode names the
    // target and suggests full mode.
    let run = korvid(&project, &["test"]);
    assert_eq!(code(&run), 1, "{}", stdout(&run));
    let text = stderr(&run);
    assert!(text.contains("no embedded runner"), "{text}");
    assert!(text.contains("--mode full"), "{text}");

    if let Err(error) = std::fs::write(tests.join("broken.test.js"), "import x from \"./missing.js\";\n") {
        panic!("write broken.test.js: {error}");
    }
    let broken = korvid(&project, &["test"]);
    assert_eq!(code(&broken), 1);
    let text = stderr(&broken);
    assert!(text.contains("tests/broken.test.js"), "{text}");
    assert!(text.contains("./missing.js"), "{text}");

    let check = korvid(&project, &["check"]);
    assert_eq!(code(&check), 1);
    assert!(stderr(&check).contains("tests/broken.test.js"), "{}", stderr(&check));
}

#[test]
fn usage_errors_exit_two() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    for invocation in [
        vec!["build", "--nope"],
        vec!["build", "--mode", "sideways"],
        vec!["build", "--profile", "fast"],
        vec!["check", "extra"],
        vec!["init", "one", "two"],
        vec!["clean", "--nope"],
        vec!["dev", "--nope"],
        vec!["test", "--nope"],
        vec!["run", "stray"],
    ] {
        let output = korvid(dir.path(), &invocation);
        assert_eq!(code(&output), 2, "{invocation:?}: {}", stderr(&output));
        assert!(!stderr(&output).is_empty(), "{invocation:?} should print a diagnostic");
    }
    let no_command = korvid(dir.path(), &[]);
    assert_eq!(code(&no_command), 2);
}
