//! Command implementations behind the thin argument parser in `lib.rs`.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use thiserror::Error;

use crate::build::{self, BuildError};
use crate::check::{self, CheckError};

use crate::manifest::{self, FsSetting, ManifestError, NetSetting, ProcessSetting, StorageSetting};
use crate::project::{Project, ProjectError};
use crate::runners;
use crate::snapshot;

const DTS: &str = include_str!("../../../types/korvid.d.ts");
const COUNTER_TEMPLATE: &str = include_str!("../../../examples/counter/src/main.js");
const TYPESCRIPT_MAIN: &str = include_str!("../../../examples/typescript/src/main.ts");
const TYPESCRIPT_COUNTER: &str = include_str!("../../../examples/typescript/src/counter.ts");
const TYPESCRIPT_TESTS: &str = include_str!("../../../examples/typescript/tests/counter.test.ts");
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
  "include": ["src/**/*.js", "src/**/*.ts", "src/**/*.tsx", "korvid.d.ts"]
}
"#;
const TYPESCRIPT_TSCONFIG: &str = r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "lib": ["ES2022"],
    "allowJs": false,
    "noEmit": true,
    "strict": true
  },
  "include": ["src/**/*.ts", "src/**/*.tsx", "tests/**/*.ts", "tests/**/*.tsx", "korvid.d.ts"]
}
"#;
const REACT_MAIN: &str = include_str!("../templates/react/src/main.js");
const REACT_APP_JSX: &str = include_str!("../templates/react/src/app.jsx");
const REACT_RENDERER_JS: &str = include_str!("../templates/react/src/renderer.js");
const REACT_REFRESH_JS: &str = include_str!("../templates/react/src/refresh.js");
const REACT_REFRESH_PROD_JS: &str = include_str!("../templates/react/src/refresh.prod.js");
const REACT_COMPONENTS_JSX: &str = include_str!("../templates/react/src/components.jsx");
const REACT_LOCKFILE: &str = include_str!("../templates/react/korvid.lock");
const REACT_TESTS: &str = include_str!("../templates/react/tests/app.test.js");
const REACT_TSCONFIG: &str = include_str!("../templates/react/tsconfig.json");
const REACT_GITIGNORE: &str = include_str!("../templates/react/.gitignore");
const GITIGNORE: &str = "target/\ndist/\n";

/// The project templates `korvid init` can scaffold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InitTemplate {
    Counter,
    TypeScript,
    React,
}

impl InitTemplate {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "counter" => Some(Self::Counter),
            "typescript" => Some(Self::TypeScript),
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
    Runner(#[from] korvid::RunnerError),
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
    let typescript_manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"{}\"\nentry = \"src/main.ts\"\n\n[build]\ninclude = [\"src/**\", \"assets/**\"]\n\n[capabilities]\nfs = true\n",
        manifest::DEFAULT_VERSION
    );
    let react_manifest = format!(
        "[package]\nname = \"{name}\"\nversion = \"{}\"\nentry = \"{}\"\n\n[build]\ninclude = [\"src/**\", \"assets/**\"]\n\n[modules]\n\"korvid-refresh\" = \"src/refresh.prod.js\"\n\n[dev.modules]\n\"korvid-refresh\" = \"src/refresh.js\"\n\n[capabilities]\nfs = true\n\n[dependencies]\nreact = \"19.3.1\"\nreact-reconciler = \"0.34.0\"\nreact-refresh = \"0.17.0\"\nscheduler = \"0.28.0\"\n",
        manifest::DEFAULT_VERSION,
        manifest::DEFAULT_ENTRY
    );
    let entries: Vec<(&str, &str)> = match template {
        InitTemplate::Counter => vec![
            ("korvid.toml", manifest.as_str()),
            ("src/main.js", COUNTER_TEMPLATE),
            ("assets/.gitkeep", ""),
            (".gitignore", GITIGNORE),
            ("korvid.d.ts", DTS),
            ("tsconfig.json", TSCONFIG),
        ],
        InitTemplate::TypeScript => vec![
            ("korvid.toml", typescript_manifest.as_str()),
            ("src/main.ts", TYPESCRIPT_MAIN),
            ("src/counter.ts", TYPESCRIPT_COUNTER),
            ("tests/counter.test.ts", TYPESCRIPT_TESTS),
            ("assets/.gitkeep", ""),
            (".gitignore", GITIGNORE),
            ("korvid.d.ts", DTS),
            ("tsconfig.json", TYPESCRIPT_TSCONFIG),
        ],
        InitTemplate::React => vec![
            ("korvid.toml", react_manifest.as_str()),
            ("korvid.lock", REACT_LOCKFILE),
            ("src/main.js", REACT_MAIN),
            ("src/app.jsx", REACT_APP_JSX),
            ("src/renderer.js", REACT_RENDERER_JS),
            ("src/refresh.js", REACT_REFRESH_JS),
            ("src/refresh.prod.js", REACT_REFRESH_PROD_JS),
            ("src/components.jsx", REACT_COMPONENTS_JSX),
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
        out.push_str("embedded runners: none (build the CLI for a supported target to embed a runner)\n");
    } else {
        let described: Vec<String> = targets
            .iter()
            .map(|target| match runners::runner_napi_version(target) {
                Some(version) if version > 0 => format!("{target} (napi{version})"),
                _ => (*target).to_owned(),
            })
            .collect();
        out.push_str(&format!("embedded runners: {}\n", described.join(", ")));
    }
    out.push_str(&format!(
        "N-API bridge: {}\n",
        korvid::napi_version()
            .map(|version| format!("napi{version}"))
            .unwrap_or_else(|| "disabled".to_owned())
    ));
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

/// The in-memory disk configuration for a project, used directly by the
/// in-process dev/run/test session (ADR 023). `extra_includes` adds the test
/// globs for `korvid test`.
pub(crate) fn disk_config_value(
    project: &Project,
    watch: bool,
    extra_includes: &[&str],
    dev: bool,
) -> korvid::DiskConfig {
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
        FsSetting::Full => korvid::disk::DiskFs::Toggle(true),
        FsSetting::Disabled => korvid::disk::DiskFs::Toggle(false),
        FsSetting::Rooted(path) => korvid::disk::DiskFs::Rooted(path.clone()),
    };
    let storage = match &project.manifest.capabilities.storage {
        StorageSetting::Disabled => korvid::disk::DiskStorage::Toggle(false),
        StorageSetting::Enabled => korvid::disk::DiskStorage::Toggle(true),
        StorageSetting::Rooted(path) => korvid::disk::DiskStorage::Rooted(path.clone()),
    };
    let net = match &project.manifest.capabilities.net {
        NetSetting::Disabled => korvid::disk::DiskNet::Toggle(false),
        NetSetting::Unrestricted => korvid::disk::DiskNet::Toggle(true),
        NetSetting::AllowList(patterns) => korvid::disk::DiskNet::List(patterns.clone()),
    };
    let net_listen = project
        .manifest
        .capabilities
        .net_listen
        .as_ref()
        .map(|setting| match setting {
            NetSetting::Disabled => korvid::disk::DiskNet::Toggle(false),
            NetSetting::Unrestricted => korvid::disk::DiskNet::Toggle(true),
            NetSetting::AllowList(patterns) => korvid::disk::DiskNet::List(patterns.clone()),
        });
    let process = match &project.manifest.capabilities.process {
        ProcessSetting::Disabled => korvid::disk::DiskNet::Toggle(false),
        ProcessSetting::Unrestricted => korvid::disk::DiskNet::Toggle(true),
        ProcessSetting::AllowList(patterns) => korvid::disk::DiskNet::List(patterns.clone()),
    };
    korvid::DiskConfig {
        root,
        name: project.manifest.package.name.clone(),
        entry: project.manifest.package.entry.clone(),
        includes,
        fs: Some(fs),
        storage: Some(storage),
        net: Some(net),
        net_listen,
        process: Some(process),
        modules: project.manifest.module_aliases(dev),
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
        native_assets: project.native_assets.iter().map(|entry| entry.asset.clone()).collect(),
        node_env: project.node_env.into(),
        watch,
    }
}

/// The JSON config a generated `host-dev` plugin host reads in
/// `KORVID_DISK_CONFIG` (ADR 016/023). Stock projects use
/// [`disk_config_value`] directly in process.
pub(crate) fn disk_config(project: &Project, watch: bool, extra_includes: &[&str], dev: bool) -> String {
    let config = disk_config_value(project, watch, extra_includes, dev);
    serde_json::to_string(&config).unwrap_or_default()
}

pub(crate) fn app_argv(app_args: &[String]) -> Vec<String> {
    let exe = std::env::current_exe()
        .map(|path| path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "korvid".to_owned());
    let mut argv = Vec::with_capacity(app_args.len() + 1);
    argv.push(exe);
    argv.extend(app_args.iter().cloned());
    argv
}

/// `dev` (and `run --no-watch`): for a stock project, run the disk-backed
/// dev/run session in this CLI process (ADR 023); for a host-plugin project,
/// build and spawn the generated `host-dev` binary with `KORVID_DISK_CONFIG`.
/// The runtime watches JS/assets and reloads its JS realm in process (ADR 016);
/// stock manifest changes reload the live session, while plugin manifest/Rust
/// changes restart the child process.
pub fn dev(
    root: &Path,
    no_watch: bool,
    quiet: bool,
    dynamic_plugin: bool,
    app_args: &[String],
) -> Result<u8, CommandError> {
    let project = Project::load(root)?;
    check::verify_project(&project)?;
    if project.plugin()?.is_some() {
        if dynamic_plugin {
            return dev_plugin_dynamic(project, no_watch, quiet, app_args);
        }
        return dev_plugin(project, no_watch, quiet, app_args);
    }
    dev_stock(project, no_watch, quiet, app_args)
}

fn dev_stock(project: Project, no_watch: bool, quiet: bool, app_args: &[String]) -> Result<u8, CommandError> {
    let watch = !no_watch;
    let config = disk_config_value(&project, watch, &[], true);
    let session = korvid::dev::DevSession {
        disk: config,
        watch,
        argv: app_argv(app_args),
    };
    if !watch {
        if !quiet {
            eprintln!("dev: in-process host");
        }
        korvid::dev::run_app(session, korvid::NullPlugin, None)?;
        return Ok(0);
    }
    if !quiet {
        eprintln!("dev: in-process host");
    }
    let (sender, receiver) = korvid::dev::control_channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let root = project.root.clone();
    let watcher_thread = std::thread::spawn(move || {
        watch_manifest_config(root, sender, thread_stop, quiet);
    });
    let outcome = korvid::dev::run_app(session, korvid::NullPlugin, Some(receiver));
    stop.store(true, Ordering::Relaxed);
    let _ = watcher_thread.join();
    outcome?;
    Ok(0)
}

fn watch_manifest_config(root: PathBuf, sender: korvid::dev::DevControlSender, stop: Arc<AtomicBool>, quiet: bool) {
    let watcher = match crate::watch::restart_watcher(&root, None) {
        Ok(watcher) => watcher,
        Err(message) => {
            eprintln!("korvid: cannot watch manifest changes: {message}");
            return;
        }
    };
    let mut last_failure: Option<String> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match watcher.recv_timeout(Duration::from_millis(250)) {
            Ok(()) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let next = match Project::load(&root) {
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
        let config = disk_config_value(&next, true, &[], true);
        if !sender.reload(config) {
            return;
        }
        last_failure = None;
        if !quiet {
            eprintln!("dev: manifest change detected, reloading");
        }
    }
}

fn dev_plugin_dynamic(project: Project, no_watch: bool, quiet: bool, app_args: &[String]) -> Result<u8, CommandError> {
    let plugin = match project.plugin()? {
        Some(plugin) => plugin,
        None => return dev_plugin(project, no_watch, quiet, app_args),
    };
    if plugin.dynamic_dependency.is_none() {
        if !quiet {
            eprintln!(
                "dev: plugin `{}` has no `korvid-plugin` dynamic ABI; falling back to host-dev",
                plugin.package_name
            );
        }
        return dev_plugin(project, no_watch, quiet, app_args);
    }
    let initial = match crate::build::plugin_dynamic_dylib(&project, quiet) {
        Ok(path) => path,
        Err(error) => {
            if !quiet {
                eprintln!("dev: dynamic plugin build failed: {error}; falling back to host-dev");
            }
            return dev_plugin(project, no_watch, quiet, app_args);
        }
    };
    // Verify the library and its fingerprint before starting a UI session; a
    // mismatched or unloadable library falls back to the static child
    // baseline (ADR 024).
    let dynamic = korvid::dynamic::DynamicPlugin::new(initial);
    let factory = dynamic.factory();
    match factory() {
        Ok(host) => drop(host),
        Err(message) => {
            if !quiet {
                eprintln!("dev: dynamic plugin load failed: {message}; falling back to host-dev");
            }
            return dev_plugin(project, no_watch, quiet, app_args);
        }
    }
    if !quiet {
        eprintln!("dev: in-process dynamic host");
    }
    let watch = !no_watch;
    let config = disk_config_value(&project, watch, &[], true);
    let session = korvid::dev::DevSession {
        disk: config,
        watch,
        argv: app_argv(app_args),
    };
    if !watch {
        korvid::dev::run_app_with_factory(session, factory, None)?;
        return Ok(0);
    }
    let (sender, receiver) = korvid::dev::control_channel();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let root = project.root.clone();
    let plugin_dir = plugin.dir.clone();
    let dynamic_for_thread = dynamic.clone();
    let watcher_thread = std::thread::spawn(move || {
        watch_dynamic_plugin(root, plugin_dir, dynamic_for_thread, sender, thread_stop, quiet);
    });
    let outcome = korvid::dev::run_app_with_factory(session, factory, Some(receiver));
    stop.store(true, Ordering::Relaxed);
    let _ = watcher_thread.join();
    outcome?;
    Ok(0)
}

fn watch_dynamic_plugin(
    root: PathBuf,
    plugin_dir: PathBuf,
    dynamic: korvid::dynamic::DynamicPlugin,
    sender: korvid::dev::DevControlSender,
    stop: Arc<AtomicBool>,
    quiet: bool,
) {
    let watcher = match crate::watch::restart_watcher(&root, Some(&plugin_dir)) {
        Ok(watcher) => watcher,
        Err(message) => {
            eprintln!("korvid: cannot watch plugin changes: {message}");
            return;
        }
    };
    let mut last_failure: Option<String> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match watcher.recv_timeout(Duration::from_millis(250)) {
            Ok(()) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let next = match Project::load(&root) {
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
        let library = match crate::build::plugin_dynamic_dylib(&next, quiet) {
            Ok(path) => path,
            Err(error) => {
                report_once(&mut last_failure, &error.to_string());
                continue;
            }
        };
        dynamic.set_path(library);
        let config = disk_config_value(&next, true, &[], true);
        if !sender.reload(config) {
            return;
        }
        last_failure = None;
        if !quiet {
            eprintln!("dev: plugin change detected, reloading");
        }
    }
}

fn dev_plugin(project: Project, no_watch: bool, quiet: bool, app_args: &[String]) -> Result<u8, CommandError> {
    let mut runner_path = build::plugin_dev_host(&project, quiet)?;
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
        match build::plugin_dev_host(&next, quiet) {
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
        .env_remove("KORVID_TEST_FILTER")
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
                PathBuf::from(".gitignore"),
                PathBuf::from("korvid.d.ts"),
                PathBuf::from("tsconfig.json")
            ]
        );
        let manifest = Manifest::load(&target).map_err(|error| error.to_string())?;
        assert_eq!(manifest.package.name, "my-app");
        assert_eq!(manifest.package.entry, "src/main.js");
        let dts = std::fs::read_to_string(target.join("korvid.d.ts")).map_err(|error| error.to_string())?;
        assert_eq!(dts, DTS);
        let ignore = std::fs::read_to_string(target.join(".gitignore")).map_err(|error| error.to_string())?;
        assert_eq!(ignore, GITIGNORE);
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
    fn init_with_typescript_template_scaffolds_a_checkable_project() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let target = dir.path().join("ts-app");
        assert_eq!(InitTemplate::parse("typescript"), Some(InitTemplate::TypeScript));
        let created = init_with_template(&target, InitTemplate::TypeScript).map_err(|error| error.to_string())?;
        assert_eq!(
            created,
            vec![
                PathBuf::from("korvid.toml"),
                PathBuf::from("src/main.ts"),
                PathBuf::from("src/counter.ts"),
                PathBuf::from("tests/counter.test.ts"),
                PathBuf::from("assets/.gitkeep"),
                PathBuf::from(".gitignore"),
                PathBuf::from("korvid.d.ts"),
                PathBuf::from("tsconfig.json")
            ]
        );
        let manifest = Manifest::load(&target).map_err(|error| error.to_string())?;
        assert_eq!(manifest.package.name, "ts-app");
        assert_eq!(manifest.package.entry, "src/main.ts");
        let ignore = std::fs::read_to_string(target.join(".gitignore")).map_err(|error| error.to_string())?;
        assert_eq!(ignore, GITIGNORE);
        let main = std::fs::read_to_string(target.join("src/main.ts")).map_err(|error| error.to_string())?;
        assert_eq!(main, TYPESCRIPT_MAIN);
        let counter = std::fs::read_to_string(target.join("src/counter.ts")).map_err(|error| error.to_string())?;
        assert_eq!(counter, TYPESCRIPT_COUNTER);
        let tests = std::fs::read_to_string(target.join("tests/counter.test.ts")).map_err(|error| error.to_string())?;
        assert_eq!(tests, TYPESCRIPT_TESTS);
        let tsconfig = std::fs::read_to_string(target.join("tsconfig.json")).map_err(|error| error.to_string())?;
        assert_eq!(tsconfig, TYPESCRIPT_TSCONFIG);
        let report = check::check(&target).map_err(|error| error.to_string())?;
        assert_eq!(report.files, 3);
        assert_eq!(report.tests, 1);
        Ok(())
    }

    fn extract_react_npm_fixture(store: &deps::Store) -> Result<(), String> {
        let fixture_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join("react-npm");
        for (name, version) in [
            ("react", "19.3.1"),
            ("react-reconciler", "0.34.0"),
            ("react-refresh", "0.17.0"),
            ("scheduler", "0.28.0"),
        ] {
            let tarball = fixture_dir.join(format!("{name}-{version}.tgz"));
            let bytes = std::fs::read(&tarball).map_err(|error| format!("read {}: {error}", tarball.display()))?;
            let integrity = deps::sri_sha512(&bytes);
            let key = format!("{name}@{version}");
            store
                .extract_package(&key, &integrity, &bytes)
                .map_err(|error| format!("extract {key}: {error}"))?;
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
                PathBuf::from("korvid.lock"),
                PathBuf::from("src/main.js"),
                PathBuf::from("src/app.jsx"),
                PathBuf::from("src/renderer.js"),
                PathBuf::from("src/refresh.js"),
                PathBuf::from("src/refresh.prod.js"),
                PathBuf::from("src/components.jsx"),
                PathBuf::from("tests/app.test.js"),
                PathBuf::from("assets/.gitkeep"),
                PathBuf::from(".gitignore"),
                PathBuf::from("korvid.d.ts"),
                PathBuf::from("tsconfig.json")
            ]
        );
        assert!(!target.join("src/vendor").exists());
        let manifest = Manifest::load(&target).map_err(|error| error.to_string())?;
        assert_eq!(manifest.package.name, "react-app");
        assert_eq!(manifest.package.entry, "src/main.js");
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
        let renderer = std::fs::read_to_string(target.join("src/renderer.js")).map_err(|error| error.to_string())?;
        assert_eq!(renderer, REACT_RENDERER_JS);
        assert!(renderer.contains("import RefreshRuntime from \"korvid-refresh\";"));
        assert!(renderer.contains("import Reconciler from \"react-reconciler\";"));
        assert!(!renderer.contains("import { Reconciler }"));
        assert!(!renderer.contains("react-refresh/runtime"));
        let refresh = std::fs::read_to_string(target.join("src/refresh.js")).map_err(|error| error.to_string())?;
        assert_eq!(refresh, REACT_REFRESH_JS);
        assert!(refresh.contains("react-refresh/runtime"));
        let refresh_prod =
            std::fs::read_to_string(target.join("src/refresh.prod.js")).map_err(|error| error.to_string())?;
        assert_eq!(refresh_prod, REACT_REFRESH_PROD_JS);
        assert!(refresh_prod.contains("export default null"));
        let lock = std::fs::read_to_string(target.join("korvid.lock")).map_err(|error| error.to_string())?;
        assert_eq!(lock, REACT_LOCKFILE);
        let parsed_lock = deps::Lockfile::parse(&lock).map_err(|error| error.to_string())?;
        assert_eq!(parsed_lock.to_json_pretty(), lock);
        let tsconfig = std::fs::read_to_string(target.join("tsconfig.json")).map_err(|error| error.to_string())?;
        assert_eq!(tsconfig, REACT_TSCONFIG);
        assert!(tsconfig.contains("\"jsx\": \"react-jsx\""));
        let source = std::fs::read_to_string(target.join("src/main.js")).map_err(|error| error.to_string())?;
        assert_eq!(source, REACT_MAIN);
        let app = std::fs::read_to_string(target.join("src/app.jsx")).map_err(|error| error.to_string())?;
        assert_eq!(app, REACT_APP_JSX);
        let dts = std::fs::read_to_string(target.join("korvid.d.ts")).map_err(|error| error.to_string())?;
        assert_eq!(dts, DTS);

        let empty_cache = tempfile::tempdir().map_err(|error| error.to_string())?;
        let empty_store = deps::Store::open(empty_cache.path());
        let error = match check::check_with_store(&target, &empty_store) {
            Ok(_) => return Err("check must require the React packages in the store".to_owned()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("korvid install"), "{message}");

        let cache = tempfile::tempdir().map_err(|error| error.to_string())?;
        let store = deps::Store::open(cache.path());
        extract_react_npm_fixture(&store)?;
        let report = check::check_with_store(&target, &store).map_err(|error| error.to_string())?;
        // Seven app/asset files plus eight reachable package files: each package's
        // entry plus its production CJS branch (the statically dead development
        // branches are pruned).
        assert_eq!(report.files, 15);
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
    fn clean_removes_the_cache_when_confirmed() -> Result<(), String> {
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
        // Non-terminal refusal is covered by the CLI acceptance test with
        // `Stdio::null()`; calling `clean(.., false)` here would inherit the
        // test runner's terminal stdin and block on the prompt.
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
        assert_eq!(value["node_env"], "development");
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
        assert!(report.contains("N-API bridge:"), "{report}");
        assert!(report.contains("cargo:"), "{report}");
        assert!(!report.contains("modes:"), "{report}");
    }
}
