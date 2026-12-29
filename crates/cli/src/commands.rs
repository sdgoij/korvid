//! Command implementations behind the thin argument parser in `lib.rs`.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use thiserror::Error;

use crate::build::{self, BuildError};
use crate::check::{self, CheckError};

use crate::manifest::{self, FsSetting, ManifestError, NetSetting, StorageSetting};
use crate::project::{Project, ProjectError};
use crate::runners;
use crate::snapshot;

const DTS: &str = include_str!("../../../types/korvid.d.ts");
const COUNTER_TEMPLATE: &str = include_str!("../../../examples/counter/src/main.js");
const TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "lib": ["ES2022"],
    "allowJs": true,
    "noEmit": true,
    "strict": true
  },
  "include": ["src/**/*.js", "korvid.d.ts"]
}
"#;
const REACT_MAIN: &str = include_str!("../templates/react/src/main.js");
const REACT_APP_JSX: &str = include_str!("../templates/react/src/app.jsx");
const REACT_RENDERER_JS: &str = include_str!("../templates/react/src/renderer.js");
const REACT_COMPONENTS_JSX: &str = include_str!("../templates/react/src/components.jsx");
const REACT_VENDOR_REACT: &str = include_str!("../templates/react/src/vendor/react.js");
const REACT_VENDOR_REACT_DEV: &str = include_str!("../templates/react/src/vendor/react.dev.js");
const REACT_TESTS: &str = include_str!("../templates/react/tests/app.test.js");
const REACT_TSCONFIG: &str = include_str!("../templates/react/tsconfig.json");
const REACT_GITIGNORE: &str = include_str!("../templates/react/.gitignore");

/// The project templates `korvid init` can scaffold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitTemplate {
    Counter,
    React,
}

impl InitTemplate {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "counter" => Some(Self::Counter),
            "react" => Some(Self::React),
            _ => None,
        }
    }
}

#[derive(Debug, Error)]
pub enum CommandError {
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Check(#[from] CheckError),
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error(transparent)]
    Init(#[from] InitError),
    #[error("cannot determine the current directory: {0}")]
    CurrentDir(std::io::Error),
    #[error("cannot remove `{path}`: {source}")]
    Remove {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("refusing to remove `{path}` without `--yes` (stdin is not a terminal)")]
    NeedsYes { path: String },
    #[error("cannot run `{path}`: {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot wait for `{path}`: {source}")]
    Wait {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Error)]
pub enum InitError {
    #[error("cannot derive a package name from `{0}`; rename the directory to letters, digits, `-`, `_` or `.`")]
    BadName(String),
    #[error("refusing to overwrite `{path}`; remove it or choose another directory")]
    Exists { path: PathBuf },
    #[error("cannot create `{path}`: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Scaffold a project in `target` and return the created paths relative to it.
pub fn init(target: &Path) -> Result<Vec<PathBuf>, InitError> {
    init_with_template(target, InitTemplate::Counter)
}

/// Scaffold a project from the requested template in `target` and return the
/// created paths relative to it.
pub fn init_with_template(target: &Path, template: InitTemplate) -> Result<Vec<PathBuf>, InitError> {
    let name = derive_name(target)?;
    let manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"{}\"\nentry = \"{}\"\n\n[build]\ninclude = [\"src/**\", \"assets/**\"]\n\n[capabilities]\nfs = true\n",
        manifest::DEFAULT_VERSION,
        manifest::DEFAULT_ENTRY
    );
    let react_manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"{}\"\nentry = \"{}\"\n\n[build]\ninclude = [\"src/**\", \"assets/**\"]\n\n[modules]\n\"react\" = \"src/vendor/react.js\"\n\"react-reconciler\" = \"src/vendor/react.js\"\n\n[dev.modules]\n\"react\" = \"src/vendor/react.dev.js\"\n\"react-reconciler\" = \"src/vendor/react.dev.js\"\n\n[capabilities]\nfs = true\n",
        manifest::DEFAULT_VERSION,
        manifest::DEFAULT_ENTRY
    );
    let entries: Vec<(&str, &str)> = match template {
        InitTemplate::Counter => vec![
            ("korvid.toml", manifest.as_str()),
            ("src/main.js", COUNTER_TEMPLATE),
            ("assets/.gitkeep", ""),
            ("korvid.d.ts", DTS),
            ("tsconfig.json", TSCONFIG),
        ],
        InitTemplate::React => vec![
            ("korvid.toml", react_manifest.as_str()),
            ("src/main.js", REACT_MAIN),
            ("src/app.jsx", REACT_APP_JSX),
            ("src/renderer.js", REACT_RENDERER_JS),
            ("src/components.jsx", REACT_COMPONENTS_JSX),
            ("src/vendor/react.js", REACT_VENDOR_REACT),
            ("src/vendor/react.dev.js", REACT_VENDOR_REACT_DEV),
            ("tests/app.test.js", REACT_TESTS),
            ("assets/.gitkeep", ""),
            (".gitignore", REACT_GITIGNORE),
            ("korvid.d.ts", DTS),
            ("tsconfig.json", REACT_TSCONFIG),
        ],
    };
    for (relative, _) in &entries {
        let path = target.join(relative);
        if path.exists() {
            return Err(InitError::Exists { path });
        }
    }
    let mut created = Vec::new();
    for (relative, content) in entries {
        let path = target.join(relative);
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| InitError::CreateDir {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        std::fs::write(&path, content).map_err(|source| InitError::Write {
            path: path.clone(),
            source,
        })?;
        created.push(PathBuf::from(relative));
    }
    Ok(created)
}

fn derive_name(target: &Path) -> Result<String, InitError> {
    let from_target = target
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|_| target != Path::new(".") && target != Path::new(".."));
    let candidate = match from_target {
        Some(name) => Some(name.to_owned()),
        None => std::env::current_dir()
            .ok()
            .and_then(|dir| dir.file_name().and_then(|name| name.to_str()).map(str::to_owned)),
    };
    match candidate {
        Some(name) if manifest::is_valid_package_name(&name) => Ok(name),
        _ => Err(InitError::BadName(target.display().to_string())),
    }
}

/// What `clean` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanOutcome {
    Removed(PathBuf),
    Nothing(PathBuf),
    Aborted(PathBuf),
}

/// Remove `target/korvid`, asking for confirmation unless `yes` is set.
pub fn clean(project_root: &Path, yes: bool) -> Result<CleanOutcome, CommandError> {
    let cache = project_root.join("target").join("korvid");
    if !cache.exists() {
        return Ok(CleanOutcome::Nothing(cache));
    }
    if !yes {
        if !std::io::stdin().is_terminal() {
            return Err(CommandError::NeedsYes {
                path: cache.display().to_string(),
            });
        }
        print!("Remove `{}`? [y/N] ", cache.display());
        if std::io::stdout().flush().is_err() {
            return Ok(CleanOutcome::Aborted(cache));
        }
        let mut answer = String::new();
        if std::io::stdin().read_line(&mut answer).is_err() {
            return Ok(CleanOutcome::Aborted(cache));
        }
        let confirmed = matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes");
        if !confirmed {
            return Ok(CleanOutcome::Aborted(cache));
        }
    }
    std::fs::remove_dir_all(&cache).map_err(|source| CommandError::Remove {
        path: cache.clone(),
        source,
    })?;
    Ok(CleanOutcome::Removed(cache))
}

/// The `doctor` report: versions, embedded runners and the toolchain.
pub fn doctor_report() -> String {
    let mut out = String::new();
    out.push_str(&format!("korvid CLI {}\n", snapshot::CLI_VERSION));
    out.push_str(&format!(
        "JS API version {}.{}\n",
        snapshot::API_VERSION.0,
        snapshot::API_VERSION.1
    ));
    out.push_str(&format!("Slag rev {}\n", snapshot::SLAG_REV));
    out.push_str(&format!("host target {}\n", runners::host_target()));
    let targets = runners::embedded_targets();
    if targets.is_empty() {
        out.push_str("embedded runners: none (build the CLI with KORVID_RUNNERS_DIR to embed runners)\n");
    } else {
        out.push_str(&format!("embedded runners: {}\n", targets.join(", ")));
    }
    match tool_version("cargo") {
        Some(version) => out.push_str(&format!("cargo: {version}\n")),
        None => out.push_str("cargo: not found (needed to build a host plugin project)\n"),
    }
    out
}

fn tool_version(tool: &str) -> Option<String> {
    let output = Command::new(tool).arg("--version").output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// The JSON config the runtime reads in `KORVID_DISK_CONFIG` (ADR 016).
/// `extra_includes` adds the test globs for `korvid test`.
pub(crate) fn disk_config(project: &Project, watch: bool, extra_includes: &[&str], dev: bool) -> String {
    let root = match std::fs::canonicalize(&project.root) {
        Ok(root) => root,
        Err(_) => project.root.clone(),
    };
    let mut includes = project.manifest.build.include.clone();
    for extra in extra_includes {
        if !includes.iter().any(|include| include == extra) {
            includes.push((*extra).to_owned());
        }
    }
    let fs = match &project.manifest.capabilities.fs {
        FsSetting::Full => serde_json::Value::Bool(true),
        FsSetting::Disabled => serde_json::Value::Bool(false),
        FsSetting::Rooted(path) => serde_json::Value::String(path.clone()),
    };
    let storage = match &project.manifest.capabilities.storage {
        StorageSetting::Disabled => serde_json::Value::Bool(false),
        StorageSetting::Enabled => serde_json::Value::Bool(true),
        StorageSetting::Rooted(path) => serde_json::Value::String(path.clone()),
    };
    let net = match &project.manifest.capabilities.net {
        NetSetting::Disabled => serde_json::Value::Bool(false),
        NetSetting::Unrestricted => serde_json::Value::Bool(true),
        NetSetting::AllowList(patterns) => serde_json::Value::Array(
            patterns
                .iter()
                .map(|pattern| serde_json::Value::String(pattern.clone()))
                .collect(),
        ),
    };
    serde_json::json!({
        "root": root.to_string_lossy(),
        "name": project.manifest.package.name,
        "entry": project.manifest.package.entry,
        "includes": includes,
        "fs": fs,
        "storage": storage,
        "net": net,
        "modules": project.manifest.module_aliases(dev),
        "watch": watch,
    })
    .to_string()
}

/// `dev` (and `run --no-watch`): obtain the host runner (the embedded stock
/// runner or a Cargo dev build of the generated host crate) and launch it with
/// the project root in `KORVID_DISK_CONFIG`. The runner watches JS/assets and
/// reloads its JS realm in process (ADR 016); the CLI watches the manifest and
/// host-plugin inputs and restarts the process only when those change.
pub fn dev(root: &Path, no_watch: bool, quiet: bool, app_args: &[String]) -> Result<u8, CommandError> {
    let project = Project::load(root)?;
    check::verify_project(&project)?;
    let cache = project.root.join("target").join("korvid");
    std::fs::create_dir_all(&cache).map_err(|source| BuildError::CreateDir {
        path: cache.clone(),
        source,
    })?;
    let cache = std::fs::canonicalize(&cache).unwrap_or(cache);
    let mut runner_path = build::host_runner(&project, &cache, quiet)?;
    if !quiet {
        eprintln!("dev: host {}", runner_path.display());
    }
    let mut config = disk_config(&project, !no_watch, &[], true);
    let mut project = project;
    let mut watcher = start_restart_watcher(&project);
    let mut child = spawn_runner(&runner_path, &config, app_args)?;
    if no_watch {
        return wait_child(&runner_path, &mut child);
    }

    let mut last_failure: Option<String> = None;
    loop {
        if let Some(code) = try_wait_child(&runner_path, &mut child)? {
            return Ok(code);
        }
        let mut disconnected = false;
        let changed = match &watcher {
            Some(watcher) => match watcher.recv_timeout(Duration::from_millis(250)) {
                Ok(()) => true,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => false,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    disconnected = true;
                    false
                }
            },
            None => {
                std::thread::sleep(Duration::from_millis(250));
                false
            }
        };
        if disconnected {
            watcher = None;
        }
        if let Some(code) = try_wait_child(&runner_path, &mut child)? {
            return Ok(code);
        }
        if !changed {
            continue;
        }
        let next = match Project::load(&project.root) {
            Ok(next) => next,
            Err(error) => {
                report_once(&mut last_failure, &error.to_string());
                continue;
            }
        };
        if let Err(error) = check::verify_project(&next) {
            report_once(&mut last_failure, &error.to_string());
            continue;
        }
        match build::host_runner(&next, &cache, quiet) {
            Ok(path) => runner_path = path,
            Err(error) => {
                report_once(&mut last_failure, &error.to_string());
                continue;
            }
        }
        config = disk_config(&next, true, &[], true);
        project = next;
        watcher = start_restart_watcher(&project);
        last_failure = None;
        if !quiet {
            eprintln!("dev: manifest or plugin change detected, restarting");
        }
        if let Err(error) = child.kill() {
            report_once(&mut last_failure, &format!("cannot stop the running app: {error}"));
        }
        if let Err(error) = child.wait() {
            report_once(&mut last_failure, &format!("cannot wait for the running app: {error}"));
        }
        child = spawn_runner(&runner_path, &config, app_args)?;
    }
}

fn start_restart_watcher(project: &Project) -> Option<crate::watch::RestartWatcher> {
    let plugin_dir = match crate::plugin::discover(&project.root) {
        Ok(plugin) => plugin.map(|plugin| plugin.dir),
        Err(_) => None,
    };
    match crate::watch::restart_watcher(&project.root, plugin_dir.as_deref()) {
        Ok(watcher) => Some(watcher),
        Err(message) => {
            eprintln!("korvid: cannot watch manifest/plugin changes: {message}");
            None
        }
    }
}

fn report_once(last: &mut Option<String>, message: &str) {
    if last.as_deref() != Some(message) {
        eprintln!("error: {message}");
        *last = Some(message.to_owned());
    }
}

fn spawn_runner(runner: &Path, config: &str, app_args: &[String]) -> Result<Child, CommandError> {
    Command::new(runner)
        .env("KORVID_DISK_CONFIG", config)
        .env_remove("KORVID_TEST")
        .env_remove("KORVID_PAYLOAD_FILE")
        .args(app_args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|source| CommandError::Spawn {
            path: runner.to_path_buf(),
            source,
        })
}

fn wait_child(path: &Path, child: &mut Child) -> Result<u8, CommandError> {
    let status = child.wait().map_err(|source| CommandError::Wait {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(exit_status_code(&status))
}

fn try_wait_child(path: &Path, child: &mut Child) -> Result<Option<u8>, CommandError> {
    match child.try_wait().map_err(|source| CommandError::Wait {
        path: path.to_path_buf(),
        source,
    })? {
        Some(status) => Ok(Some(exit_status_code(&status))),
        None => Ok(None),
    }
}

pub(crate) fn exit_status_code(status: &std::process::ExitStatus) -> u8 {
    status.code().and_then(|code| u8::try_from(code).ok()).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;

    #[test]
    fn init_scaffolds_a_complete_project() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let target = dir.path().join("my-app");
        let created = init(&target).map_err(|error| error.to_string())?;
        assert_eq!(
            created,
            vec![
                PathBuf::from("korvid.toml"),
                PathBuf::from("src/main.js"),
                PathBuf::from("assets/.gitkeep"),
                PathBuf::from("korvid.d.ts"),
                PathBuf::from("tsconfig.json")
            ]
        );
        let manifest = Manifest::load(&target).map_err(|error| error.to_string())?;
        assert_eq!(manifest.package.name, "my-app");
        assert_eq!(manifest.package.entry, "src/main.js");
        let dts = std::fs::read_to_string(target.join("korvid.d.ts")).map_err(|error| error.to_string())?;
        assert_eq!(dts, DTS);
        let source = std::fs::read_to_string(target.join("src/main.js")).map_err(|error| error.to_string())?;
        assert_eq!(source, COUNTER_TEMPLATE);

        let again = init(&target);
        match again {
            Ok(_) => return Err("a second init must refuse to overwrite".to_owned()),
            Err(InitError::Exists { .. }) => {}
            Err(error) => return Err(format!("unexpected error: {error}")),
        }
        Ok(())
    }

    #[test]
    fn init_with_react_template_scaffolds_a_compiling_project() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let target = dir.path().join("react-app");
        let created = init_with_template(&target, InitTemplate::React).map_err(|error| error.to_string())?;
        assert_eq!(
            created,
            vec![
                PathBuf::from("korvid.toml"),
                PathBuf::from("src/main.js"),
                PathBuf::from("src/app.jsx"),
                PathBuf::from("src/renderer.js"),
                PathBuf::from("src/components.jsx"),
                PathBuf::from("src/vendor/react.js"),
                PathBuf::from("src/vendor/react.dev.js"),
                PathBuf::from("tests/app.test.js"),
                PathBuf::from("assets/.gitkeep"),
                PathBuf::from(".gitignore"),
                PathBuf::from("korvid.d.ts"),
                PathBuf::from("tsconfig.json")
            ]
        );
        let manifest = Manifest::load(&target).map_err(|error| error.to_string())?;
        assert_eq!(manifest.package.name, "react-app");
        assert_eq!(manifest.package.entry, "src/main.js");
        assert_eq!(
            manifest.modules.get("react").map(String::as_str),
            Some("src/vendor/react.js")
        );
        assert_eq!(
            manifest.dev.modules.get("react").map(String::as_str),
            Some("src/vendor/react.dev.js")
        );
        let tsconfig = std::fs::read_to_string(target.join("tsconfig.json")).map_err(|error| error.to_string())?;
        assert_eq!(tsconfig, REACT_TSCONFIG);
        assert!(tsconfig.contains("\"jsx\": \"react-jsx\""));
        let source = std::fs::read_to_string(target.join("src/main.js")).map_err(|error| error.to_string())?;
        assert_eq!(source, REACT_MAIN);
        let app = std::fs::read_to_string(target.join("src/app.jsx")).map_err(|error| error.to_string())?;
        assert_eq!(app, REACT_APP_JSX);
        let dts = std::fs::read_to_string(target.join("korvid.d.ts")).map_err(|error| error.to_string())?;
        assert_eq!(dts, DTS);
        let report = check::check(&target).map_err(|error| error.to_string())?;
        assert_eq!(report.files, 7);
        assert_eq!(report.tests, 1);
        Ok(())
    }

    #[test]
    fn init_refuses_a_directory_name_that_is_not_a_package_name() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let target = dir.path().join("bad name");
        match init(&target) {
            Ok(_) => Err("an invalid package name must fail".to_owned()),
            Err(InitError::BadName(_)) => Ok(()),
            Err(error) => Err(format!("unexpected error: {error}")),
        }
    }

    #[test]
    fn clean_requires_yes_when_not_confirmed() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let cache = dir.path().join("target").join("korvid");
        if let Err(error) = std::fs::create_dir_all(&cache) {
            return Err(format!("create cache: {error}"));
        }
        if let Err(error) = std::fs::write(cache.join("file"), b"x") {
            return Err(format!("write cache file: {error}"));
        }
        // In tests stdin is not a terminal, so clean without --yes is refused.
        match clean(dir.path(), false) {
            Ok(_) => return Err("clean without --yes must be refused on a non-terminal".to_owned()),
            Err(CommandError::NeedsYes { path }) => {
                assert!(path.contains("target"), "{path}");
            }
            Err(error) => return Err(format!("unexpected error: {error}")),
        }
        assert!(cache.exists());
        assert_eq!(
            clean(dir.path(), true).map_err(|error| error.to_string())?,
            CleanOutcome::Removed(cache.clone())
        );
        assert!(!cache.exists());
        assert_eq!(
            clean(dir.path(), true).map_err(|error| error.to_string())?,
            CleanOutcome::Nothing(cache)
        );
        Ok(())
    }

    #[test]
    fn disk_config_describes_the_project_and_includes_test_globs() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        std::fs::write(
            root.join("korvid.toml"),
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[capabilities]\nstorage = true\nnet = [\"api.example.com\", \"*.cdn.example.com\"]\n",
        )
        .map_err(|error| error.to_string())?;
        std::fs::create_dir_all(root.join("src")).map_err(|error| error.to_string())?;
        std::fs::write(root.join("src").join("main.js"), "export default function main() {}")
            .map_err(|error| error.to_string())?;
        let project = Project::load(root).map_err(|error| error.to_string())?;
        let config = disk_config(&project, true, &["tests/**"], false);
        let value: serde_json::Value = serde_json::from_str(&config).map_err(|error| error.to_string())?;
        assert_eq!(value["entry"], "src/main.js");
        assert_eq!(value["watch"], true);
        assert_eq!(value["fs"], true);
        assert_eq!(value["name"], "demo");
        assert_eq!(value["storage"], true);
        assert_eq!(
            value["net"],
            serde_json::json!(["api.example.com", "*.cdn.example.com"])
        );
        let includes: Vec<&str> = value["includes"]
            .as_array()
            .ok_or_else(|| "includes must be an array".to_owned())?
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        assert_eq!(includes, ["src/**", "tests/**"]);
        Ok(())
    }

    #[test]
    fn doctor_reports_versions_targets_and_runners() {
        let report = doctor_report();
        assert!(
            report.contains(&format!("korvid CLI {}", snapshot::CLI_VERSION)),
            "{report}"
        );
        assert!(
            report.contains(&format!(
                "JS API version {}.{}",
                snapshot::API_VERSION.0,
                snapshot::API_VERSION.1
            )),
            "{report}"
        );
        assert!(report.contains(runners::host_target()), "{report}");
        assert!(report.contains("embedded runners:"), "{report}");
        assert!(report.contains("cargo:"), "{report}");
        assert!(!report.contains("modes:"), "{report}");
    }
}
