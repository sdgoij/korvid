//! Acceptance tests for the `korvid` binary: every command, flag and exit code
//! exercised through the real executable. The CLI build compiles and embeds the
//! host runner automatically (ADR 023).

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

fn korvid_with_home(cwd: &Path, home: &Path, args: &[&str]) -> Output {
    match Command::new(env!("CARGO_BIN_EXE_korvid"))
        .args(args)
        .current_dir(cwd)
        .env("KORVID_HOME", home)
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => output,
        Err(error) => panic!("cannot run korvid {args:?}: {error}"),
    }
}

fn korvid_with_env(cwd: &Path, envs: &[(&str, &Path)], args: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_korvid"));
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .env_remove("SHELL")
        .env_remove("ZDOTDIR")
        .env_remove("KORVID_POWERSHELL_PROFILE");
    for (name, value) in envs {
        command.env(name, value);
    }
    match command.output() {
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

fn write_file(path: &Path, text: &str) {
    if let Err(error) = std::fs::write(path, text) {
        panic!("cannot write {}: {error}", path.display());
    }
}

fn read_file(path: &Path) -> String {
    match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    }
}

fn init_project(dir: &Path, name: &str) -> std::path::PathBuf {
    let output = korvid(dir, &["init", name]);
    assert_eq!(code(&output), 0, "init failed: {}", stderr(&output));
    dir.join(name)
}

#[test]
fn init_react_template_scaffolds_a_checkable_project() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let output = korvid(dir.path(), &["init", "--template", "react", "react-app"]);
    assert_eq!(code(&output), 0, "init failed: {}", stderr(&output));
    let text = stdout(&output);
    for created in [
        "created korvid.toml",
        "created korvid.lock",
        "created src/main.js",
        "created src/app.jsx",
        "created src/renderer.js",
        "created src/refresh.js",
        "created src/refresh.prod.js",
        "created src/components.jsx",
        "created tests/app.test.js",
        "created tsconfig.json",
    ] {
        assert!(text.contains(created), "{text}");
    }
    assert!(text.contains("korvid install"), "{text}");
    assert!(text.contains("korvid dev"), "{text}");
    let project = dir.path().join("react-app");
    assert!(!project.join("src/vendor").exists());
    let cache = match tempfile::tempdir() {
        Ok(cache) => cache,
        Err(error) => panic!("cache temp dir: {error}"),
    };
    let store = deps::Store::open(cache.path());
    let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("react-npm");
    for (name, version) in [
        ("react", "19.3.1"),
        ("react-reconciler", "0.34.0"),
        ("react-refresh", "0.17.0"),
        ("scheduler", "0.28.0"),
    ] {
        let tarball = fixture_dir.join(format!("{name}-{version}.tgz"));
        let bytes = match std::fs::read(&tarball) {
            Ok(bytes) => bytes,
            Err(error) => panic!("read {}: {error}", tarball.display()),
        };
        if let Err(error) = store.extract_package(&format!("{name}@{version}"), &deps::sri_sha512(&bytes), &bytes) {
            panic!("extract {name}@{version}: {error}");
        }
    }
    let check = korvid_with_home(&project, cache.path(), &["check"]);
    assert_eq!(code(&check), 0, "check failed: {}", stderr(&check));
    let result = stdout(&check);
    assert!(result.contains("ok: react-app (15 files"), "{result}");
    assert!(result.contains("1 test file"), "{result}");
}

#[test]
fn init_typescript_template_scaffolds_and_runs_its_tests() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let output = korvid(dir.path(), &["init", "--template", "typescript", "ts-app"]);
    assert_eq!(code(&output), 0, "init failed: {}", stderr(&output));
    let text = stdout(&output);
    for created in [
        "created korvid.toml",
        "created src/main.ts",
        "created src/counter.ts",
        "created tests/counter.test.ts",
        "created .gitignore",
        "created tsconfig.json",
    ] {
        assert!(text.contains(created), "{text}");
    }
    assert!(text.contains("korvid dev"), "{text}");
    let project = dir.path().join("ts-app");
    let check = korvid(&project, &["check"]);
    assert_eq!(code(&check), 0, "check failed: {}", stderr(&check));
    let result = stdout(&check);
    assert!(result.contains("ok: ts-app (3 files"), "{result}");
    assert!(result.contains("1 test file"), "{result}");
    let tests = korvid(&project, &["test"]);
    assert_eq!(code(&tests), 0, "test failed: {}\n{}", stdout(&tests), stderr(&tests));
    let text = stdout(&tests);
    assert!(text.contains("PASS tests/counter.test.ts"), "{text}");
    assert!(text.contains("2 tests in 1 file: 2 passed, 0 failed"), "{text}");
}

#[test]
fn test_command_filters_tests_by_name_or_file() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "filtered");
    let tests = project.join("tests");
    if let Err(error) = std::fs::create_dir_all(&tests) {
        panic!("create tests dir: {error}");
    }
    if let Err(error) = std::fs::write(
        tests.join("alpha.test.js"),
        "import { expect, test } from \"korvid/test\";\ntest(\"keeps the counter\", () => { expect(1).toBe(1); });\ntest(\"drops the other\", () => { expect(1).toBe(2); });\n",
    ) {
        panic!("write alpha.test.js: {error}");
    }
    if let Err(error) = std::fs::write(
        tests.join("beta.test.js"),
        "import { expect, test } from \"korvid/test\";\ntest(\"beta test\", () => { expect(2).toBe(2); });\n",
    ) {
        panic!("write beta.test.js: {error}");
    }

    let filtered = korvid(&project, &["test", "--filter", "counter"]);
    assert_eq!(
        code(&filtered),
        0,
        "filtered test failed: {}\n{}",
        stdout(&filtered),
        stderr(&filtered)
    );
    let text = stdout(&filtered);
    assert!(text.contains("PASS tests/alpha.test.js > keeps the counter"), "{text}");
    assert!(!text.contains("drops the other"), "{text}");
    assert!(!text.contains("beta test"), "{text}");
    assert!(text.contains("1 test in 1 file: 1 passed, 0 failed"), "{text}");

    let by_file = korvid(&project, &["test", "--filter", "beta.test"]);
    assert_eq!(code(&by_file), 0, "{}", stderr(&by_file));
    let text = stdout(&by_file);
    assert!(text.contains("PASS tests/beta.test.js > beta test"), "{text}");
    assert!(!text.contains("keeps the counter"), "{text}");

    let none = korvid(&project, &["test", "--filter", "missing"]);
    assert_eq!(code(&none), 0, "{}", stderr(&none));
    assert!(
        stdout(&none).contains("0 tests in 0 files: 0 passed, 0 failed"),
        "{}",
        stdout(&none)
    );
}

#[test]
fn init_check_doctor_and_stock_build() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "demo");
    let created = stdout(&korvid(dir.path(), &["init", "copy"]));
    assert!(created.contains("created korvid.toml"), "{created}");
    assert!(created.contains("created src/main.js"), "{created}");
    assert!(created.contains("created .gitignore"), "{created}");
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
    let help_text = stdout(&help);
    assert!(help_text.contains("Usage:"), "{help_text}");
    assert!(help_text.contains("install [--offline]"), "{help_text}");
    assert!(help_text.contains("--all-targets"), "{help_text}");
    assert!(help_text.contains("completions [bash|zsh|powershell]"), "{help_text}");
    assert!(help_text.contains("lsp [--stdio]"), "{help_text}");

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
    let embedded = text
        .lines()
        .find(|line| line.starts_with("embedded runners:"))
        .unwrap_or_default();
    assert!(
        embedded.contains(cli::runners::host_target()),
        "host runner is embedded: {text}"
    );
    assert!(text.contains("cargo:"), "{text}");
    assert!(!text.contains("modes:"), "{text}");

    // The CLI build compiles and embeds the host runner, so a stock build
    // succeeds without any runner staging.
    let build = korvid(&project, &["build"]);
    assert_eq!(code(&build), 0, "build failed: {}", stderr(&build));
    let text = stdout(&build);
    assert!(text.contains("built "), "{text}");
    assert!(text.contains("stock"), "{text}");
    let artifact = project
        .join("dist")
        .join(cli::runners::artifact_file_name("demo", cli::runners::host_target()));
    assert!(artifact.is_file(), "missing built app at {}", artifact.display());

    let profile = korvid(&project, &["build", "--profile", "release"]);
    assert_eq!(code(&profile), 1);
    assert!(
        stderr(&profile).contains("only applies to a host plugin project"),
        "{}",
        stderr(&profile)
    );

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

    // The removed `[full]` table is rejected with the plugin discovery rule.
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "retired-full");
    let manifest = std::fs::read_to_string(project.join("korvid.toml")).unwrap_or_default();
    if let Err(error) = std::fs::write(
        project.join("korvid.toml"),
        format!("{manifest}\n[full]\nhost = \"rust\"\n"),
    ) {
        panic!("write manifest: {error}");
    }
    let output = korvid(&project, &["check"]);
    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("`[full]` is no longer supported"), "{text}");
    assert!(text.contains("Cargo.toml"), "{text}");
    assert!(text.contains("korvid::plugin"), "{text}");
}

#[test]
fn completions_install_and_print_for_supported_shells() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    for shell in ["bash", "zsh", "powershell"] {
        let home_root = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let home = home_root.path().join("home");
        let data = home_root.path().join("data");
        let config = home_root.path().join("config");
        if let Err(error) = std::fs::create_dir_all(&home) {
            panic!("create home: {error}");
        }
        let envs = [
            ("HOME", home.as_path()),
            ("USERPROFILE", home.as_path()),
            ("XDG_DATA_HOME", data.as_path()),
            ("XDG_CONFIG_HOME", config.as_path()),
        ];

        let output = korvid_with_env(dir.path(), &envs, &["completions", shell]);
        assert_eq!(code(&output), 0, "{shell}: {}", stderr(&output));
        assert!(
            stdout(&output).contains(&format!("installed {shell} completions")),
            "{shell}: {}",
            stdout(&output)
        );
        let (file_name, marker) = match shell {
            "bash" => ("korvid.bash", "complete -F _korvid korvid"),
            "zsh" => ("korvid.zsh", "compdef _korvid korvid"),
            _ => ("korvid.ps1", "Register-ArgumentCompleter -Native -CommandName korvid"),
        };
        let script_path = data.join("korvid").join("completions").join(file_name);
        let script = read_file(&script_path);
        assert!(script.contains(marker), "{shell}: {script}");
        let profile_path = match shell {
            "bash" => home.join(".bashrc"),
            "zsh" => home.join(".zshrc"),
            _ if cfg!(windows) => home
                .join("Documents")
                .join("PowerShell")
                .join("Microsoft.PowerShell_profile.ps1"),
            _ => config.join("powershell").join("Microsoft.PowerShell_profile.ps1"),
        };
        let profile = read_file(&profile_path);
        assert!(profile.contains("# >>> korvid completions >>>"), "{shell}: {profile}");
        assert!(profile.contains(file_name), "{shell}: {profile}");

        let again = korvid_with_env(dir.path(), &envs, &["completions", shell]);
        assert_eq!(code(&again), 0, "{shell}: {}", stderr(&again));
        assert!(
            stdout(&again).contains("already includes the completions"),
            "{shell}: {}",
            stdout(&again)
        );
        assert_eq!(read_file(&profile_path), profile);

        let printed = korvid_with_env(dir.path(), &envs, &["completions", "--print", shell]);
        assert_eq!(code(&printed), 0, "{shell}: {}", stderr(&printed));
        assert_eq!(stdout(&printed), script);
        assert_eq!(read_file(&profile_path), profile);
    }
}

#[test]
fn completions_detect_the_shell_from_the_environment() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    for (shell, program) in [
        ("bash", "/bin/bash"),
        ("zsh", "/usr/bin/zsh"),
        ("powershell", "/opt/powershell/pwsh"),
    ] {
        let home_root = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let home = home_root.path().join("home");
        let data = home_root.path().join("data");
        let config = home_root.path().join("config");
        if let Err(error) = std::fs::create_dir_all(&home) {
            panic!("create home: {error}");
        }
        let envs = [
            ("HOME", home.as_path()),
            ("USERPROFILE", home.as_path()),
            ("XDG_DATA_HOME", data.as_path()),
            ("XDG_CONFIG_HOME", config.as_path()),
            ("SHELL", Path::new(program)),
        ];
        let output = korvid_with_env(dir.path(), &envs, &["completions"]);
        assert_eq!(code(&output), 0, "{program}: {}", stderr(&output));
        assert!(
            stdout(&output).contains(&format!("installed {shell} completions")),
            "{program}: {}",
            stdout(&output)
        );
    }

    let home_root = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let home = home_root.path().join("home");
    if let Err(error) = std::fs::create_dir_all(&home) {
        panic!("create home: {error}");
    }
    let envs = [
        ("HOME", home.as_path()),
        ("USERPROFILE", home.as_path()),
        ("SHELL", Path::new("/usr/bin/fish")),
    ];
    let unsupported = korvid_with_env(dir.path(), &envs, &["completions"]);
    assert_eq!(code(&unsupported), 1);
    assert!(
        stderr(&unsupported).contains("cannot detect the shell from SHELL=`/usr/bin/fish`"),
        "{}",
        stderr(&unsupported)
    );

    let without_shell = korvid_with_env(
        dir.path(),
        &[("HOME", home.as_path()), ("USERPROFILE", home.as_path())],
        &["completions"],
    );
    if cfg!(windows) {
        assert_eq!(code(&without_shell), 0, "{}", stderr(&without_shell));
        assert!(
            stdout(&without_shell).contains("installed powershell completions"),
            "{}",
            stdout(&without_shell)
        );
    } else {
        assert_eq!(code(&without_shell), 1);
        assert!(
            stderr(&without_shell).contains("SHELL is not set"),
            "{}",
            stderr(&without_shell)
        );
    }
}

#[test]
fn completions_without_a_home_directory_fail_with_a_named_error() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let output = match Command::new(env!("CARGO_BIN_EXE_korvid"))
        .args(["completions", "bash"])
        .current_dir(dir.path())
        .stdin(Stdio::null())
        .env_remove("HOME")
        .env_remove("USERPROFILE")
        .output()
    {
        Ok(output) => output,
        Err(error) => panic!("cannot run korvid: {error}"),
    };
    assert_eq!(code(&output), 1, "{}", stderr(&output));
    assert!(
        stderr(&output).contains("cannot determine the home directory"),
        "{}",
        stderr(&output)
    );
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
fn plugin_projects_accept_bare_imports_and_bad_plugins_error_before_cargo() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = init_project(dir.path(), "plugin-demo");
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

    // Without a root Cargo.toml the bare specifier is a relative-module error.
    let output = korvid(&project, &["check"]);
    assert_eq!(code(&output), 1);
    let text = stderr(&output);
    assert!(text.contains("bare import `host_info`"), "{text}");
    assert!(text.contains("host plugin"), "{text}");

    // A root Cargo.toml with a korvid dependency makes it a host plugin project.
    let korvid_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("korvid");
    let korvid_path = korvid_dir.to_string_lossy().replace('\\', "/");
    let cargo = format!(
        "[package]\nname = \"plugin-demo-host\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = {{ path = \"{korvid_path}\" }}\n"
    );
    if let Err(error) = std::fs::write(project.join("Cargo.toml"), &cargo) {
        panic!("write Cargo.toml: {error}");
    }
    let check = korvid(&project, &["check"]);
    assert_eq!(code(&check), 0, "check failed: {}", stderr(&check));

    // A plugin crate that does not declare korvid fails discovery before Cargo runs.
    if let Err(error) = std::fs::write(
        project.join("Cargo.toml"),
        "[package]\nname = \"plugin-demo-host\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    ) {
        panic!("write Cargo.toml: {error}");
    }
    for invocation in [
        vec!["check"],
        vec!["build"],
        vec!["run"],
        vec!["dev", "--no-watch"],
        vec!["test"],
    ] {
        let output = korvid(&project, &invocation);
        assert_eq!(code(&output), 1, "{invocation:?}: {}", stdout(&output));
        let text = stderr(&output);
        assert!(text.contains("must depend on `korvid`"), "{invocation:?}: {text}");
        assert!(text.contains("Cargo.toml"), "{invocation:?}: {text}");
    }
}

#[test]
fn test_command_finds_validates_and_runs_stock_tests() {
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

    // Stock tests run in process on the real host and prelude; no runner
    // binary is extracted or spawned.
    let run = korvid(&project, &["test"]);
    assert_eq!(code(&run), 0, "test failed: {}\n{}", stdout(&run), stderr(&run));
    let text = stdout(&run);
    assert!(text.contains("PASS tests/counter.test.js > ok"), "{text}");
    assert!(text.contains("1 test in 1 file: 1 passed, 0 failed"), "{text}");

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
        vec!["init", "--template"],
        vec!["init", "--template", "ember"],
        vec!["clean", "--nope"],
        vec!["dev", "--nope"],
        vec!["test", "--nope"],
        vec!["run", "stray"],
        vec!["import"],
        vec!["import", "other.json"],
        vec!["import", "package.json", "--nope"],
        vec!["import", "package.json", "extra"],
        vec!["install", "--bogus"],
        vec!["install", "extra"],
        vec!["install", "--target"],
        vec!["install", "--target", "not-a-target"],
        vec!["install", "--target", "x86_64-pc-windows-msvc", "--all-targets"],
        vec!["completions", "fish"],
        vec!["completions", "bash", "zsh"],
        vec!["completions", "--bogus"],
        vec!["completions", "--shell"],
        vec!["completions", "--shell", "fish"],
        vec!["completions", "--shell", "bash", "zsh"],
        vec!["lsp", "--bogus"],
        vec!["lsp", "extra"],
    ] {
        let output = korvid(dir.path(), &invocation);
        assert_eq!(code(&output), 2, "{invocation:?}: {}", stderr(&output));
        assert!(!stderr(&output).is_empty(), "{invocation:?} should print a diagnostic");
    }
    let no_command = korvid(dir.path(), &[]);
    assert_eq!(code(&no_command), 2);
}

#[test]
fn import_merges_package_json_and_never_touches_the_lockfile() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let root = dir.path();
    let manifest_path = root.join("korvid.toml");
    let package_path = root.join("package.json");
    let lock_path = root.join("korvid.lock");
    let manifest_text = "\
# top comment
[package]
name = \"demo\"
entry = \"src/main.js\"

[modules]
\"react\" = \"src/vendor/react.js\"

[dev.modules]
# keep dev modules
\"react\" = \"src/vendor/react.dev.js\"
";
    write_file(&manifest_path, manifest_text);
    write_file(
        &package_path,
        r#"{
            "name": "demo",
            "dependencies": { "zustand": "^5.0.0", "react": "^19.0.0" },
            "optionalDependencies": { "sharp": "^0.33" },
            "devDependencies": { "vitest": "^2.0.0", "react": "^18.0.0" }
        }"#,
    );
    write_file(&lock_path, "sentinel");

    let dry = korvid(root, &["import", "package.json", "--dry-run"]);
    assert_eq!(code(&dry), 0, "{}", stderr(&dry));
    let dry_stdout = stdout(&dry);
    assert!(dry_stdout.contains("zustand = \"^5.0.0\""), "{dry_stdout}");
    assert!(
        dry_stdout.contains("sharp = { version = \"^0.33\", optional = true }"),
        "{dry_stdout}"
    );
    assert!(dry_stdout.contains("vitest = \"^2.0.0\""), "{dry_stdout}");
    assert_eq!(
        read_file(&manifest_path),
        manifest_text,
        "--dry-run must not write korvid.toml"
    );
    assert_eq!(read_file(&lock_path), "sentinel");

    let imported = korvid(root, &["import", "package.json"]);
    assert_eq!(code(&imported), 0, "{}", stderr(&imported));
    let summary = stdout(&imported);
    assert!(summary.contains("imported"), "{summary}");
    assert!(summary.contains("run `korvid install`"), "{summary}");
    let merged = read_file(&manifest_path);
    assert!(merged.contains("# top comment"), "{merged}");
    assert!(merged.contains("# keep dev modules"), "{merged}");
    assert!(merged.contains("[modules]"), "{merged}");
    assert!(merged.contains("[dev.modules]"), "{merged}");
    assert!(merged.contains("zustand = \"^5.0.0\""), "{merged}");
    assert!(merged.contains("react = \"^19.0.0\""), "{merged}");
    assert!(
        merged.contains("sharp = { version = \"^0.33\", optional = true }"),
        "{merged}"
    );
    assert!(merged.contains("vitest = \"^2.0.0\""), "{merged}");
    assert_eq!(read_file(&lock_path), "sentinel");

    let again = korvid(root, &["import", "package.json"]);
    assert_eq!(code(&again), 0, "{}", stderr(&again));
    assert!(stdout(&again).contains("already up to date"), "{}", stdout(&again));
    assert_eq!(read_file(&manifest_path), merged);

    write_file(&package_path, r#"{"dependencies": {"zustand": "^4.0.0"}}"#);
    let conflict = korvid(root, &["import", "package.json"]);
    assert_eq!(code(&conflict), 1, "{}", stdout(&conflict));
    let conflict_stderr = stderr(&conflict);
    assert!(conflict_stderr.contains("zustand"), "{conflict_stderr}");
    assert!(conflict_stderr.contains("^5.0.0"), "{conflict_stderr}");
    assert!(conflict_stderr.contains("^4.0.0"), "{conflict_stderr}");
    assert!(conflict_stderr.contains("--overwrite"), "{conflict_stderr}");
    assert_eq!(read_file(&manifest_path), merged);

    let overwritten = korvid(root, &["import", "--overwrite", "package.json"]);
    assert_eq!(code(&overwritten), 0, "{}", stderr(&overwritten));
    assert!(stdout(&overwritten).contains("updated"), "{}", stdout(&overwritten));
    let updated = read_file(&manifest_path);
    assert!(updated.contains("zustand = \"^4.0.0\""), "{updated}");
    assert_eq!(read_file(&lock_path), "sentinel");
}

#[test]
fn import_reports_a_missing_package_json_as_a_command_failure() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    write_file(&dir.path().join("korvid.toml"), "[package]\nname = \"demo\"\n");
    let output = korvid(dir.path(), &["import", "package.json"]);
    assert_eq!(code(&output), 1, "{}", stdout(&output));
    assert!(stderr(&output).contains("package.json"), "{}", stderr(&output));
    assert!(!dir.path().join("korvid.lock").exists());
}

#[test]
fn fork_runs_a_bundled_module_and_exchanges_ipc_messages() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = dir.path().join("forked");
    if let Err(error) = std::fs::create_dir_all(project.join("src")) {
        panic!("create src dir: {error}");
    }
    if let Err(error) = std::fs::create_dir_all(project.join("tests")) {
        panic!("create tests dir: {error}");
    }
    write_file(
        &project.join("korvid.toml"),
        "[package]\nname = \"forked\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\", \"tests/**\"]\n\n[capabilities]\nfs = true\nprocess = true\n",
    );
    write_file(&project.join("src/main.js"), "export default function main() {}\n");
    write_file(
        &project.join("tests/child.js"),
        r#"process.on("message", (message) => {
  if (message === "handle-check") {
    let code = "none";
    try {
      process.send("payload", {});
    } catch (error) {
      code = error.code;
    }
    process.send({ handleCode: code });
    return;
  }
  process.send({
    echo: message,
    args: process.argv.slice(2).join(","),
    connected: process.connected,
    hasChannel: process.channel !== null && typeof process.send === "function",
  });
});
process.exitCode = 3;
"#,
    );
    write_file(
        &project.join("tests/child-exit.js"),
        r#"process.on("message", (message) => {
  process.send("exiting:" + message);
  process.exit(7);
});
process.on("exit", (code) => {
  process.send("exit-hook:" + code);
});
"#,
    );
    write_file(
        &project.join("tests/child-stdio.js"),
        r#"process.stdout.write("out:" + process.argv.slice(2).join(",") + "\n");
process.stderr.write("err:bytes\n");
process.on("message", (message) => {
  process.send("execArgv=" + Array.isArray(process.execArgv) + "|" + message);
});
"#,
    );
    write_file(
        &project.join("tests/child-stdin.js"),
        r#"process.stdin.setEncoding("utf8");
let input = "";
process.stdin.on("data", (chunk) => {
  input += chunk;
});
process.stdin.on("end", () => {
  process.send("stdin:" + input.trim());
});
"#,
    );
    write_file(
        &project.join("tests/child-signal.js"),
        r#"process.on("SIGUSR1", (signal) => {
  process.send("signal:" + signal);
  process.exit(0);
});
process.on("message", (message) => {
  process.send("ready:" + message);
});
"#,
    );
    write_file(
        &project.join("tests/child-chdir.js"),
        r#"import path from "node:path";

process.chdir("src");
let missing = "none";
try {
  process.chdir("__missing__");
} catch (error) {
  missing = error.code;
}
process.send("cwd=" + path.basename(process.cwd()) + "|missing=" + missing);
"#,
    );
    write_file(
        &project.join("tests/fork.test.js"),
        r#"import { expect, test } from "korvid/test";
import { fork } from "node:child_process";

test("fork exchanges messages over IPC", async () => {
  const child = fork("tests/child.js", ["alpha", "beta"]);
  expect(child.connected).toBe(true);
  expect(child.pid > 0).toBe(true);
  const reply = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("message", resolve);
    child.once("spawn", () => {
      const shared = { n: 1 };
      const message = { hello: "parent", list: [1, 2], bytes: new Uint8Array([1, 2, 3]) };
      const viewBuffer = new ArrayBuffer(3);
      new Uint8Array(viewBuffer).set([4, 5, 6]);
      message.view = new DataView(viewBuffer);
      const error = new Error("boom");
      error.cause = { code: 7 };
      message.error = error;
      message.self = message;
      message.first = shared;
      message.second = shared;
      child.send(message);
    });
  });
  expect(reply.echo.hello).toBe("parent");
  expect(reply.echo.list).toEqual([1, 2]);
  expect(Array.from(reply.echo.bytes).join(",")).toBe("1,2,3");
  expect(reply.echo.self === reply.echo).toBe(true);
  expect(reply.echo.first === reply.echo.second).toBe(true);
  expect(reply.echo.view instanceof DataView).toBe(true);
  expect(
    Array.from(
      new Uint8Array(reply.echo.view.buffer, reply.echo.view.byteOffset, reply.echo.view.byteLength),
    ).join(","),
  ).toBe("4,5,6");
  expect(reply.echo.error.message).toBe("boom");
  expect(reply.echo.error.cause.code).toBe(7);
  expect(reply.args).toBe("alpha,beta");
  expect(reply.connected).toBe(true);
  expect(reply.hasChannel).toBe(true);
  let disconnected = false;
  child.on("disconnect", () => {
    disconnected = true;
  });
  const closeCode = await new Promise((resolve) => {
    child.once("close", (code) => resolve(code));
    child.disconnect();
  });
  expect(disconnected).toBe(true);
  expect(child.connected).toBe(false);
  expect(closeCode).toBe(3);
});

test("fork IPC rejects sendHandle and SharedArrayBuffer", async () => {
  const child = fork("tests/child.js", ["alpha", "beta"]);
  await new Promise((resolve) => child.once("spawn", resolve));
  let accepted = null;
  const handleError = await new Promise((resolve) => {
    accepted = child.send({ nope: 1 }, {}, (error) => resolve(error));
  });
  expect(accepted).toBe(false);
  expect(handleError.code).toBe("ERR_INVALID_HANDLE_TYPE");
  expect(handleError.message).toBe(
    "Sending handles (net.Socket/net.Server) over fork IPC is not supported",
  );
  let cloneError = "none";
  try {
    child.send({ sab: new SharedArrayBuffer(4) });
  } catch (error) {
    cloneError = error.name;
  }
  expect(cloneError).toBe("DataCloneError");
  const childHandle = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.on("message", (message) => {
      if (message !== null && typeof message === "object" && message.handleCode !== undefined) {
        resolve(message.handleCode);
      }
    });
    child.send("handle-check");
  });
  expect(childHandle).toBe("ERR_INVALID_HANDLE_TYPE");
  const reply = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.on("message", (message) => {
      if (message !== null && typeof message === "object" && message.echo !== undefined) {
        resolve(message);
      }
    });
    child.send("still-alive");
  });
  expect(reply.echo).toBe("still-alive");
  const code = await new Promise((resolve) => {
    child.once("close", (exitCode) => resolve(exitCode));
    child.disconnect();
  });
  expect(code).toBe(3);
});

test("fork child can exit with a code", async () => {
  const child = fork("tests/child-exit.js");
  const messages = [];
  child.on("message", (message) => messages.push(String(message)));
  const closed = new Promise((resolve) => child.once("close", (exitCode) => resolve(exitCode)));
  const first = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("message", resolve);
    child.once("spawn", () => child.send("now"));
  });
  expect(first).toBe("exiting:now");
  expect(await closed).toBe(7);
  expect(messages.join("|")).toBe("exiting:now|exit-hook:7");
});

test("fork child stdio pipes and process streams", async () => {
  const child = fork("tests/child-stdio.js", ["x"], { silent: true });
  let out = "";
  let err = "";
  child.stdout.on("data", (chunk) => {
    out += chunk.toString();
  });
  child.stderr.on("data", (chunk) => {
    err += chunk.toString();
  });
  const reply = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("message", resolve);
    child.once("spawn", () => child.send("ping"));
  });
  expect(reply).toBe("execArgv=true|ping");
  const code = await new Promise((resolve) => {
    child.once("close", (exitCode) => resolve(exitCode));
    child.disconnect();
  });
  expect(code).toBe(0);
  expect(out.trim()).toBe("out:x");
  expect(err.trim()).toBe("err:bytes");
});

test("fork child reads process.stdin", async () => {
  const child = fork("tests/child-stdin.js", [], { silent: true });
  const reply = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("message", resolve);
    child.once("spawn", () => {
      child.stdin.write("from parent\n");
      child.stdin.end();
    });
  });
  expect(reply).toBe("stdin:from parent");
  const code = await new Promise((resolve) => {
    child.once("close", (exitCode) => resolve(exitCode));
    child.disconnect();
  });
  expect(code).toBe(0);
});

test("fork child receives OS signals", async () => {
  if (process.platform === "win32") {
    return;
  }
  const child = fork("tests/child-signal.js");
  const messages = [];
  const closed = new Promise((resolve) => child.once("close", (exitCode) => resolve(exitCode)));
  const signal = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.on("message", (message) => {
      const text = String(message);
      messages.push(text);
      if (text === "ready:arm") {
        child.kill("SIGUSR1");
      }
      if (text.startsWith("signal:")) {
        resolve(text);
      }
    });
    child.once("spawn", () => child.send("arm"));
  });
  expect(signal).toBe("signal:SIGUSR1");
  expect(await closed).toBe(0);
  expect(messages.join("|")).toBe("ready:arm|signal:SIGUSR1");
});

test("fork child can change its working directory", async () => {
  const child = fork("tests/child-chdir.js");
  const reply = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("message", resolve);
  });
  expect(reply).toBe("cwd=src|missing=ENOENT");
  const code = await new Promise((resolve) => {
    child.once("close", (exitCode) => resolve(exitCode));
    child.disconnect();
  });
  expect(code).toBe(0);
});
"#,
    );
    let run = korvid(&project, &["test"]);
    assert_eq!(code(&run), 0, "{}\n{}", stdout(&run), stderr(&run));
    let text = stdout(&run);
    assert!(
        text.contains("PASS tests/fork.test.js > fork exchanges messages over IPC"),
        "{text}"
    );
    assert!(
        text.contains("PASS tests/fork.test.js > fork IPC rejects sendHandle and SharedArrayBuffer"),
        "{text}"
    );
    assert!(
        text.contains("PASS tests/fork.test.js > fork child can exit with a code"),
        "{text}"
    );
    assert!(
        text.contains("PASS tests/fork.test.js > fork child stdio pipes and process streams"),
        "{text}"
    );
    assert!(
        text.contains("PASS tests/fork.test.js > fork child reads process.stdin"),
        "{text}"
    );
    assert!(
        text.contains("PASS tests/fork.test.js > fork child receives OS signals"),
        "{text}"
    );
    assert!(
        text.contains("PASS tests/fork.test.js > fork child can change its working directory"),
        "{text}"
    );
}

#[test]
fn process_stdin_delivers_data_and_end_to_tests() {
    use std::io::Write;
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let project = dir.path().join("stdin-app");
    if let Err(error) = std::fs::create_dir_all(project.join("src")) {
        panic!("create src dir: {error}");
    }
    if let Err(error) = std::fs::create_dir_all(project.join("tests")) {
        panic!("create tests dir: {error}");
    }
    write_file(
        &project.join("korvid.toml"),
        "[package]\nname = \"stdin-app\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\", \"tests/**\"]\n\n[capabilities]\nfs = true\n",
    );
    write_file(&project.join("src/main.js"), "export default function main() {}\n");
    write_file(
        &project.join("tests/stdin.test.js"),
        r#"import { expect, test } from "korvid/test";

test("reads process.stdin", async () => {
  process.stdin.setEncoding("utf8");
  let input = "";
  await new Promise((resolve) => {
    process.stdin.on("data", (chunk) => {
      input += chunk;
    });
    process.stdin.on("end", resolve);
  });
  expect(input).toBe("hello stdin\n");
});
"#,
    );
    let mut child = match Command::new(env!("CARGO_BIN_EXE_korvid"))
        .args(["test", "--quiet"])
        .current_dir(&project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => panic!("cannot run korvid test: {error}"),
    };
    match child.stdin.take() {
        Some(mut stdin) => {
            if let Err(error) = stdin.write_all(b"hello stdin\n") {
                panic!("write stdin: {error}");
            }
        }
        None => panic!("korvid test stdin was not piped"),
    }
    let output = match child.wait_with_output() {
        Ok(output) => output,
        Err(error) => panic!("wait for korvid test: {error}"),
    };
    assert_eq!(code(&output), 0, "{}\n{}", stdout(&output), stderr(&output));
    let text = stdout(&output);
    assert!(
        text.contains("PASS tests/stdin.test.js > reads process.stdin"),
        "{text}"
    );
}

#[test]
fn install_without_dependencies_succeeds_and_creates_no_lockfile() {
    let dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("temp dir: {error}"),
    };
    let root = dir.path();
    write_file(
        &root.join("korvid.toml"),
        "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n",
    );
    let output = korvid(root, &["install"]);
    assert_eq!(code(&output), 0, "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("no dependencies declared; nothing to install"), "{text}");
    assert!(stderr(&output).is_empty(), "{}", stderr(&output));
    assert!(
        !root.join("korvid.lock").exists(),
        "no-deps install must not create korvid.lock"
    );

    let offline = korvid(root, &["install", "--offline"]);
    assert_eq!(code(&offline), 0, "{}", stderr(&offline));
    assert!(
        stdout(&offline).contains("no dependencies declared; nothing to install"),
        "{}",
        stdout(&offline)
    );
    assert!(!root.join("korvid.lock").exists());

    let targeted = korvid(root, &["install", "--target", "x86_64-unknown-linux-gnu"]);
    assert_eq!(code(&targeted), 0, "{}", stderr(&targeted));
    let all_targets = korvid(root, &["install", "--all-targets"]);
    assert_eq!(code(&all_targets), 0, "{}", stderr(&all_targets));
    assert!(!root.join("korvid.lock").exists());
}
