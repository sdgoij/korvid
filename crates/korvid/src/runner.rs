//! Launching a Korvid app: the source bundle, its validation and the GPUI
//! application entry point.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;

use gpui::Platform;
use thiserror::Error;

use crate::disk::DiskConfig;
use crate::host::{PreparedEntry, Shared};
use crate::host_builder::{HostBuilder, HostFactory, HostPlugin};
use crate::paths;
use crate::snapshot::{Snapshot, SnapshotError};
use crate::testing::{self, TestReport};

/// How a file's bytes are read when imported as a module (ADR 007).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// JavaScript source, parsed as a module.
    Js,
    /// JSON, exposed as a default export.
    Json,
    /// UTF-8 text, exposed as a default export string.
    Text,
    /// Raw bytes, exposed as a default export `Uint8Array`.
    Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub path: String,
    pub kind: FileKind,
    pub bytes: Vec<u8>,
}

/// The capability policy for the Slag host globals (docs/cli.md).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FsCapability {
    /// Install Slag's `fs` global with full filesystem access (the default).
    #[default]
    Full,
    /// Do not install the `fs` global.
    Disabled,
    /// Install `fs` confined to this directory.
    Rooted(PathBuf),
}

/// The capability policy for Web Storage (`localStorage`/`sessionStorage`,
/// ADR 020). Disabled by default so a bundle never writes user data silently.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StorageCapability {
    /// Do not allow storage access; Web Storage methods throw.
    #[default]
    Disabled,
    /// Persist `localStorage` as `storage.json` under this directory.
    Persistent(PathBuf),
}

/// The capability policy for network access (`fetch`, ADR 021). Disabled by
/// default; `AllowList` patterns are hostnames or `*.` wildcard suffix matches.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NetCapability {
    /// No network access; `fetch()` rejects without opening a socket.
    #[default]
    Disabled,
    /// Any `http://` or `https://` destination.
    Unrestricted,
    /// Only destinations whose hostname matches one of these patterns.
    AllowList(Vec<String>),
}

/// The in-memory files an app is made of plus the capability policy and argv
/// the host installs. The snapshot loader and the tests both build one of
/// these and hand it to [`run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    entry: String,
    files: Vec<SourceFile>,
    fs: FsCapability,
    storage: StorageCapability,
    net: NetCapability,
    argv: Vec<String>,
    modules: BTreeMap<String, String>,
    program: Option<Vec<u8>>,
}

impl Bundle {
    pub fn new(entry: impl Into<String>) -> Self {
        Self {
            entry: entry.into(),
            files: Vec::new(),
            fs: FsCapability::Full,
            storage: StorageCapability::Disabled,
            net: NetCapability::Disabled,
            argv: Vec::new(),
            modules: BTreeMap::new(),
            program: None,
        }
    }

    /// Map bare module specifiers to project-relative module paths.
    pub fn with_modules(mut self, modules: BTreeMap<String, String>) -> Self {
        self.modules = modules;
        self
    }

    /// Attach the compiled Slag snapshot a build embeds (ADR 017): the runtime
    /// restores it instead of compiling the JavaScript sources, which a
    /// compiled bundle does not carry.
    pub fn with_program(mut self, program: Vec<u8>) -> Self {
        self.program = Some(program);
        self
    }

    /// The compiled Slag snapshot, when this bundle is a compiled build.
    pub fn program(&self) -> Option<&[u8]> {
        self.program.as_deref()
    }

    /// Set the `fs` capability policy.
    pub fn with_fs(mut self, fs: FsCapability) -> Self {
        self.fs = fs;
        self
    }

    /// Set the Web Storage capability policy.
    pub fn with_storage(mut self, storage: StorageCapability) -> Self {
        self.storage = storage;
        self
    }

    /// Set the network capability policy.
    pub fn with_net(mut self, net: NetCapability) -> Self {
        self.net = net;
        self
    }

    /// Set the `process.argv` array installed in the JS realm (empty omits the
    /// `process` global).
    pub fn with_argv(mut self, argv: Vec<String>) -> Self {
        self.argv = argv;
        self
    }

    /// Add an already-built source file (the snapshot loader's path).
    pub fn add_source_file(mut self, file: SourceFile) -> Self {
        self.files.push(file);
        self
    }

    pub(crate) fn fs(&self) -> &FsCapability {
        &self.fs
    }

    pub(crate) fn storage(&self) -> &StorageCapability {
        &self.storage
    }

    pub(crate) fn net(&self) -> &NetCapability {
        &self.net
    }

    pub(crate) fn argv(&self) -> &[String] {
        &self.argv
    }

    pub(crate) fn modules(&self) -> &BTreeMap<String, String> {
        &self.modules
    }

    /// Add a JavaScript module.
    pub fn add_source(mut self, path: impl Into<String>, source: impl Into<String>) -> Self {
        self.files.push(SourceFile {
            path: path.into(),
            kind: FileKind::Js,
            bytes: source.into().into_bytes(),
        });
        self
    }

    /// Add a file with an explicit module kind.
    pub fn add_file(mut self, path: impl Into<String>, kind: FileKind, bytes: impl Into<Vec<u8>>) -> Self {
        self.files.push(SourceFile {
            path: path.into(),
            kind,
            bytes: bytes.into(),
        });
        self
    }

    pub fn entry(&self) -> &str {
        &self.entry
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// Reject a bundle the host cannot load: non-canonical paths, duplicates,
    /// or an entry that is missing or not JavaScript. A compiled bundle carries
    /// its program snapshot and assets instead of JavaScript sources.
    pub(crate) fn validate(&self) -> Result<(), RunnerError> {
        if !paths::is_canonical_bundle_path(&self.entry) {
            return Err(RunnerError::InvalidBundle(format!(
                "entry path `{}` is not a project-relative canonical path",
                self.entry
            )));
        }
        let compiled = self.program.is_some();
        let mut seen = HashSet::new();
        let mut entry_found = false;
        for file in &self.files {
            if !paths::is_canonical_bundle_path(&file.path) {
                return Err(RunnerError::InvalidBundle(format!(
                    "path `{}` is not a project-relative canonical path",
                    file.path
                )));
            }
            if !seen.insert(file.path.as_str()) {
                return Err(RunnerError::InvalidBundle(format!(
                    "path `{}` appears more than once",
                    file.path
                )));
            }
            if compiled {
                if file.kind == FileKind::Js {
                    return Err(RunnerError::InvalidBundle(format!(
                        "compiled bundle carries JavaScript source `{}`",
                        file.path
                    )));
                }
                if file.path == self.entry {
                    return Err(RunnerError::InvalidBundle(format!(
                        "compiled entry `{}` must not be a file entry",
                        self.entry
                    )));
                }
            } else if file.path == self.entry {
                if file.kind != FileKind::Js {
                    return Err(RunnerError::InvalidBundle(format!(
                        "entry `{}` must be a JavaScript module",
                        self.entry
                    )));
                }
                entry_found = true;
            }
        }
        if compiled {
            if self.program.as_ref().is_some_and(Vec::is_empty) {
                return Err(RunnerError::InvalidBundle("compiled program is empty".to_owned()));
            }
            return Ok(());
        }
        if !entry_found {
            return Err(RunnerError::InvalidBundle(format!(
                "entry `{}` is not in the bundle",
                self.entry
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum RunnerError {
    #[error("invalid bundle: {0}")]
    InvalidBundle(String),
    #[error("korvid runtime: {0}")]
    Engine(String),
    #[error("{0}")]
    Entry(String),
    #[error("{0}")]
    Startup(String),
    #[error("snapshot: {0}")]
    Snapshot(#[from] SnapshotError),
    #[error("capabilities: {0}")]
    Capability(String),
    #[error("host: {0}")]
    Host(String),
    #[error("test: {0}")]
    Test(String),
}

/// What `run` launches: an in-memory bundle, or a `HostBuilder` that loads the
/// snapshot from the running executable.
pub enum Launch {
    Bundle(Bundle),
    Host(HostBuilder),
}

impl From<Bundle> for Launch {
    fn from(bundle: Bundle) -> Self {
        Launch::Bundle(bundle)
    }
}

impl From<HostBuilder> for Launch {
    fn from(host: HostBuilder) -> Self {
        Launch::Host(host)
    }
}

/// The runtime entry point for a packaged app: load the snapshot appended to
/// the running executable and run it on a new GPUI application. Development
/// runs use [`DiskConfig`] instead (ADR 016).
pub fn run_default() -> Result<(), RunnerError> {
    run_default_with(HostBuilder::new())
}

/// Like [`run_default`], with a host crate's [`HostBuilder`] applied to the
/// app.
pub fn run_default_with(host: HostBuilder) -> Result<(), RunnerError> {
    let (snapshot, base_dir) = load_default_snapshot()?;
    let argv: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    run_bundle(snapshot.into_bundle(&base_dir, argv), host)
}

fn load_default_snapshot() -> Result<(Snapshot, PathBuf), RunnerError> {
    let exe = std::env::current_exe()
        .map_err(|error| RunnerError::Startup(format!("cannot locate the running executable: {error}")))?;
    let base_dir = exe.parent().map(PathBuf::from).unwrap_or_default();
    let snapshot = Snapshot::load_file(&exe)?;
    Ok((snapshot, base_dir))
}

/// Run a Korvid app in a new GPUI application. A `Bundle` is launched as-is;
/// a `HostBuilder` loads the snapshot from the running executable like
/// [`run_default`]. Blocks until the last window closes or the app quits;
/// startup failures are returned after the loop ends.
pub fn run(launch: impl Into<Launch>) -> Result<(), RunnerError> {
    match launch.into() {
        Launch::Bundle(bundle) => run_in_application(bundle, HostBuilder::new()),
        Launch::Host(host) => run_default_with(host),
    }
}

/// Run an in-memory bundle with a host crate's [`HostBuilder`] applied.
pub fn run_bundle(bundle: Bundle, host: HostBuilder) -> Result<(), RunnerError> {
    run_in_application(bundle, host)
}

fn run_in_application(bundle: Bundle, host: HostBuilder) -> Result<(), RunnerError> {
    run_with(gpui::Application::with_platform(platform(false)?), bundle, host)
}

/// True when the process was started by `korvid test` (the runner reads the
/// app's snapshot and runs its test modules headlessly). Internal marker kept
/// in the environment so it never collides with app arguments.
pub fn test_mode_requested() -> bool {
    std::env::var_os("KORVID_TEST").is_some_and(|value| !value.is_empty())
}

/// Load the snapshot appended to the running executable and run its
/// `*.test.js`/`*.test.mjs` modules with the default host.
pub fn run_tests_default() -> Result<TestReport, RunnerError> {
    run_tests_default_with(HostBuilder::new())
}

/// Like [`run_tests_default`], applying a host crate's [`HostBuilder`] to the
/// tests (globals, built-in modules and launch hooks).
pub fn run_tests_default_with(host: HostBuilder) -> Result<TestReport, RunnerError> {
    let (snapshot, base_dir) = load_default_snapshot()?;
    let argv: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    testing::run_tests(&snapshot.into_bundle(&base_dir, argv), host)
}

/// The entry point for a host binary with a project's [`HostPlugin`] applied
/// (ADR 015): the generated host calls this with `korvid_plugin()`, the stock
/// runner with [`NullPlugin`](crate::NullPlugin). A fresh host is registered
/// for every dev realm reload.
pub fn run_with_plugin<P: HostPlugin + 'static>(plugin: P) -> u8 {
    let factory: HostFactory = Rc::new(move || {
        let mut host = HostBuilder::new();
        plugin.register(&mut host).map(|()| host)
    });
    run_host_with_factory(factory)
}

/// The entry point for a host binary (the prebuilt stock runner and generated
/// plugin hosts): in test mode (see [`test_mode_requested`]) run the snapshot's
/// test modules and print the report; otherwise run the app. Prints failures to
/// stderr and returns the process exit code.
pub fn run_host(host: HostBuilder) -> u8 {
    let once = Rc::new(RefCell::new(Some(host)));
    let factory: HostFactory = Rc::new(move || match once.borrow_mut().take() {
        Some(host) => Ok(host),
        None => Err("this host cannot be recreated for a dev reload".to_owned()),
    });
    run_host_with_factory(factory)
}

fn run_host_with_factory(factory: HostFactory) -> u8 {
    if test_mode_requested() {
        return match run_tests_with_factory(&factory) {
            Ok(report) => {
                print!("{}", testing::format_report(&report));
                let _ = std::io::Write::flush(&mut std::io::stdout());
                u8::from(report.failed() > 0)
            }
            Err(error) => {
                eprintln!("korvid test runner: {error}");
                1
            }
        };
    }
    match run_with_factory(factory) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("korvid host: {error}");
            1
        }
    }
}

fn host_for_factory(factory: &HostFactory) -> Result<HostBuilder, RunnerError> {
    factory().map_err(|message| RunnerError::Startup(format!("plugin registration failed: {message}")))
}

fn run_tests_with_factory(factory: &HostFactory) -> Result<TestReport, RunnerError> {
    if let Some(config) = DiskConfig::from_env().map_err(RunnerError::Startup)? {
        let argv: Vec<String> = std::env::args_os()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        let bundle = config.load_bundle(argv)?;
        let host = host_for_factory(factory)?;
        return testing::run_tests(&bundle, host);
    }
    let host = host_for_factory(factory)?;
    run_tests_default_with(host)
}

fn run_with_factory(factory: HostFactory) -> Result<(), RunnerError> {
    if let Some(config) = DiskConfig::from_env().map_err(RunnerError::Startup)? {
        return run_disk_with_factory(config, factory);
    }
    let host = host_for_factory(&factory)?;
    run_default_with(host)
}

fn run_disk_with_factory(config: DiskConfig, factory: HostFactory) -> Result<(), RunnerError> {
    let argv: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let bundle = config.load_bundle(argv)?;
    bundle.validate()?;
    let host = host_for_factory(&factory)?;
    let (shared, entry_module): (Shared, PreparedEntry) = Shared::prepare(&bundle, host)?;
    let application = gpui::Application::with_platform(platform(false)?).with_assets(shared.assets());
    let shared_for_run = shared.clone();
    application.run(move |cx| {
        shared_for_run.launch(cx, entry_module);
        if config.watch {
            shared_for_run.spawn_watcher(cx, config, factory);
        }
    });
    match shared.take_fatal() {
        Some(message) => Err(RunnerError::Startup(message)),
        None => Ok(()),
    }
}

/// The GPUI backend for the host target (ADR 010).
fn platform(headless: bool) -> Result<Rc<dyn Platform>, RunnerError> {
    #[cfg(target_os = "windows")]
    {
        let platform = gpui_platform_windows::WindowsPlatform::new(headless)
            .map_err(|error| RunnerError::Engine(format!("Windows platform initialization failed: {error:#}")))?;
        Ok(Rc::new(platform))
    }
    #[cfg(target_os = "macos")]
    {
        Ok(Rc::new(gpui_platform_macos::MacPlatform::new(headless)))
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        Ok(gpui_platform_linux::current_platform(headless))
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux",
        target_os = "freebsd"
    )))]
    {
        let _ = headless;
        Err(RunnerError::Engine(
            "this target has no GPUI platform backend".to_owned(),
        ))
    }
}

pub(crate) fn run_with(application: gpui::Application, bundle: Bundle, host: HostBuilder) -> Result<(), RunnerError> {
    bundle.validate()?;
    let (shared, entry_module): (Shared, PreparedEntry) = Shared::prepare(&bundle, host)?;
    let application = application.with_assets(shared.assets().clone());
    let shared_for_run = shared.clone();
    application.run(move |cx| {
        shared_for_run.launch(cx, entry_module);
    });
    match shared.take_fatal() {
        Some(message) => Err(RunnerError::Startup(message)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid(result: Result<(), RunnerError>) -> RunnerError {
        match result {
            Ok(()) => panic!("expected the bundle to be rejected"),
            Err(error) => error,
        }
    }

    #[test]
    fn rejects_an_entry_that_is_not_in_the_bundle() {
        let error = invalid(
            Bundle::new("src/main.js")
                .add_source("src/other.js", "export default function main() {}")
                .validate(),
        );
        assert!(matches!(error, RunnerError::InvalidBundle(_)));
        assert!(error.to_string().contains("src/main.js"));
    }

    #[test]
    fn rejects_a_non_java_script_entry() {
        let error = invalid(
            Bundle::new("src/main.json")
                .add_file("src/main.json", FileKind::Json, b"{}".to_vec())
                .validate(),
        );
        assert!(error.to_string().contains("JavaScript module"));
    }

    #[test]
    fn rejects_duplicate_and_non_canonical_paths() {
        let error = invalid(
            Bundle::new("src/main.js")
                .add_source("src/main.js", "")
                .add_source("src/main.js", "")
                .validate(),
        );
        assert!(error.to_string().contains("appears more than once"));
        let error = invalid(Bundle::new("../main.js").add_source("../main.js", "").validate());
        assert!(error.to_string().contains("canonical path"));
        let error = invalid(
            Bundle::new("src/main.js")
                .add_source("src/main.js", "")
                .add_source("src/../other.js", "")
                .validate(),
        );
        assert!(error.to_string().contains("src/../other.js"));
    }

    #[test]
    fn accepts_a_well_formed_bundle() {
        let bundle = Bundle::new("src/main.js")
            .add_source("src/main.js", "export default function main() {}")
            .add_file("src/data.json", FileKind::Json, b"{}".to_vec());
        assert!(bundle.validate().is_ok());
    }
}
