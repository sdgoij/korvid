//! Launching a Korvid app: the source bundle, its validation and the GPUI
//! application entry point.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gpui::Platform;
use thiserror::Error;

use crate::disk::DiskConfig;
use crate::host::{PreparedEntry, Shared};
use crate::host_builder::{HostBuilder, HostFactory, HostPlugin};
use crate::native::NativeAssetFile;
use crate::paths;
use crate::resolved::ResolvedImports;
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

/// The capability policy for child-process spawning (ADR 032). Disabled by
/// default; `AllowList` matches the basename of the resolved executable.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProcessCapability {
    /// No child process may be spawned.
    #[default]
    Disabled,
    /// Any executable may be spawned.
    Unrestricted,
    /// Only executables whose basename matches one of these patterns.
    AllowList(Vec<String>),
}

/// The in-memory files an app is made of plus the capability policy and argv
/// the host installs. The snapshot loader and the tests both build one of
/// these and hand it to [`run`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    name: String,
    entry: String,
    files: Vec<SourceFile>,
    fs: FsCapability,
    storage: StorageCapability,
    net: NetCapability,
    /// Optional listen policy; when absent, listening follows `net`.
    net_listen: Option<NetCapability>,
    /// Child-process spawning policy (ADR 032).
    process: ProcessCapability,
    argv: Vec<String>,
    modules: BTreeMap<String, String>,
    program: Option<Vec<u8>>,
    /// TypeScript transpile maps for disk-loaded modules (ADR 025); never
    /// serialized into a snapshot.
    source_maps: BTreeMap<String, ts::SourceMap>,
    /// Precomputed bare-specifier targets (ADR 026).
    resolved_imports: ResolvedImports,
    /// Selected native assets with verified bytes (ADR 027).
    native_assets: Vec<NativeAssetFile>,
    /// The `process.env.NODE_ENV` mode installed in the JS realm.
    node_env: ts::NodeEnv,
    /// Serialized disk config forwarded to fork children in dev runs.
    disk_config: Option<String>,
}

impl Bundle {
    pub fn new(entry: impl Into<String>) -> Self {
        Self {
            name: "app".to_owned(),
            entry: entry.into(),
            files: Vec::new(),
            fs: FsCapability::Full,
            storage: StorageCapability::Disabled,
            net: NetCapability::Disabled,
            net_listen: None,
            process: ProcessCapability::Disabled,
            argv: Vec::new(),
            modules: BTreeMap::new(),
            program: None,
            source_maps: BTreeMap::new(),
            resolved_imports: ResolvedImports::default(),
            native_assets: Vec::new(),
            node_env: ts::NodeEnv::Development,
            disk_config: None,
        }
    }

    /// Set the app name (used for the private native-addon cache directory).
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        let name = name.into();
        if !name.is_empty() {
            self.name = name;
        }
        self
    }

    /// The app name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Map bare module specifiers to project-relative module paths.
    pub fn with_modules(mut self, modules: BTreeMap<String, String>) -> Self {
        self.modules = modules;
        self
    }

    /// Attach the precomputed npm import table (ADR 026).
    pub fn with_resolved_imports(mut self, resolved_imports: ResolvedImports) -> Self {
        self.resolved_imports = resolved_imports;
        self
    }

    /// Attach selected native assets with their bytes (ADR 027).
    pub fn with_native_assets(mut self, native_assets: Vec<NativeAssetFile>) -> Self {
        self.native_assets = native_assets;
        self
    }

    /// The bundle's native assets (ADR 027).
    pub fn native_assets(&self) -> &[NativeAssetFile] {
        &self.native_assets
    }

    /// The precomputed npm import table (ADR 026).
    pub fn resolved_imports(&self) -> &ResolvedImports {
        &self.resolved_imports
    }

    /// Set the `process.env.NODE_ENV` mode installed in the JS realm.
    pub fn with_node_env(mut self, node_env: ts::NodeEnv) -> Self {
        self.node_env = node_env;
        self
    }

    /// The `process.env.NODE_ENV` mode installed in the JS realm.
    pub fn node_env(&self) -> ts::NodeEnv {
        self.node_env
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

    pub(crate) fn with_disk_config(mut self, disk_config: String) -> Self {
        self.disk_config = Some(disk_config);
        self
    }

    pub(crate) fn disk_config(&self) -> Option<&str> {
        self.disk_config.as_deref()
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

    /// Set a separate network-listen policy (defaults to following `net`).
    pub fn with_net_listen(mut self, net_listen: NetCapability) -> Self {
        self.net_listen = Some(net_listen);
        self
    }

    /// Set the child-process capability policy.
    pub fn with_process(mut self, process: ProcessCapability) -> Self {
        self.process = process;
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

    pub(crate) fn net_listen(&self) -> Option<&NetCapability> {
        self.net_listen.as_ref()
    }

    pub(crate) fn process(&self) -> &ProcessCapability {
        &self.process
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

    /// Attach the TypeScript source map for a disk-loaded module (ADR 025).
    pub fn with_source_map(mut self, path: impl Into<String>, map: ts::SourceMap) -> Self {
        self.source_maps.insert(path.into(), map);
        self
    }

    pub(crate) fn source_map(&self, path: &str) -> Option<&ts::SourceMap> {
        self.source_maps.get(path)
    }

    pub(crate) fn source_maps(&self) -> &BTreeMap<String, ts::SourceMap> {
        &self.source_maps
    }

    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// Use another bundled file as the entry point (worker realms evaluate a
    /// worker script instead of the app entry).
    pub(crate) fn with_entry(mut self, entry: impl Into<String>) -> Self {
        self.entry = entry.into();
        self
    }

    pub fn files(&self) -> &[SourceFile] {
        &self.files
    }

    /// Reject a bundle the host cannot load: non-canonical paths, duplicates,
    /// or an entry that is missing or not JavaScript. A compiled bundle carries
    /// its program snapshot and assets instead of JavaScript sources.
    pub(crate) fn validate(&self) -> Result<(), RunnerError> {
        self.resolved_imports
            .validate()
            .map_err(|message| RunnerError::InvalidBundle(format!("resolved imports: {message}")))?;
        let current_target = crate::native::NativeTarget::current();
        let mut native_paths = HashSet::new();
        for native in &self.native_assets {
            let asset = &native.asset;
            if !paths::is_canonical_bundle_path(&asset.path) {
                return Err(RunnerError::InvalidBundle(format!(
                    "native asset path `{}` is not a project-relative canonical path",
                    asset.path
                )));
            }
            if !native_paths.insert(asset.path.as_str()) {
                return Err(RunnerError::InvalidBundle(format!(
                    "native asset path `{}` appears more than once",
                    asset.path
                )));
            }
            if !asset.digest_is_well_formed() {
                return Err(RunnerError::InvalidBundle(format!(
                    "native asset `{}` has a malformed SHA-256 digest",
                    asset.path
                )));
            }
            let actual = crate::native::sha256_hex(&native.bytes);
            if actual != asset.digest {
                return Err(RunnerError::InvalidBundle(format!(
                    "native asset `{}` failed SHA-256 verification",
                    asset.path
                )));
            }
            if let Some(target) = &asset.target
                && !target.matches_current()
            {
                return Err(RunnerError::InvalidBundle(format!(
                    "asset `{}` targets `{}` but this runner is `{}`",
                    asset.path, target.triple, current_target.triple
                )));
            }
        }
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
            if native_paths.contains(file.path.as_str()) {
                return Err(RunnerError::InvalidBundle(format!(
                    "path `{}` is both a file entry and a native asset",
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
    Bundle(Box<Bundle>),
    Host(HostBuilder),
}

impl From<Bundle> for Launch {
    fn from(bundle: Bundle) -> Self {
        Launch::Bundle(Box::new(bundle))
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
    if fork_child_requested() {
        let code = run_fork_child_with_host(host)?;
        return if code == 0 {
            Ok(())
        } else {
            Err(RunnerError::Startup(format!("fork child exited with code {code}")))
        };
    }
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
        Launch::Bundle(bundle) => run_in_application(*bundle, HostBuilder::new()),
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

/// True when a generated `host-dev` process was started by `korvid test`: it
/// reads `KORVID_DISK_CONFIG` and runs the project's test modules headlessly.
/// Internal marker kept in the environment so it never collides with app
/// arguments; stock and packaged runners do not read it (ADR 023).
pub fn test_mode_requested() -> bool {
    std::env::var_os("KORVID_TEST").is_some_and(|value| !value.is_empty())
}

/// The optional `korvid test --filter` handoff for generated `host-dev`
/// processes; an empty value means no filter.
fn test_filter_from_env() -> Option<String> {
    std::env::var("KORVID_TEST_FILTER")
        .ok()
        .filter(|value| !value.is_empty())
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
    let filter = test_filter_from_env();
    testing::run_tests_with_filter(&snapshot.into_bundle(&base_dir, argv), host, filter.as_deref())
}

/// The packaged entry point for a host binary with a project's [`HostPlugin`]
/// applied (ADR 015/023): `crates/runner` calls this with [`NullPlugin`] and a
/// generated packaged plugin host calls it with `korvid_plugin()`. It only
/// runs the snapshot appended to the running executable; dev and test modes
/// are never reachable from a packaged app.
pub fn run_packaged_with_plugin<P: HostPlugin + 'static>(plugin: P) -> u8 {
    let factory = crate::dev::plugin_factory(plugin);
    match run_packaged_with_factory(&factory) {
        Ok(code) => exit_status(code),
        Err(error) => {
            eprintln!("korvid host: {error}");
            1
        }
    }
}

/// The dev/test entry point for a generated `host-dev` plugin host (ADR 023).
/// It reads the internal `KORVID_DISK_CONFIG` (and `KORVID_TEST`) handoff and
/// runs the disk-backed dev session or headless tests with the plugin linked in.
pub fn run_dev_with_plugin<P: HostPlugin + 'static>(plugin: P) -> u8 {
    if fork_child_requested() {
        return run_fork_child_with_plugin(plugin);
    }
    if test_mode_requested() {
        return match run_disk_tests_with_plugin(plugin) {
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
    match run_disk_app_with_plugin(plugin) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("korvid host: {error}");
            1
        }
    }
}

/// The packaged entry point for a host binary with a single [`HostBuilder`]
/// (the prebuilt stock runner and generated plugin hosts before ADR 023). It
/// only runs the snapshot appended to the running executable.
pub fn run_host(host: HostBuilder) -> u8 {
    let once = Rc::new(RefCell::new(Some(host)));
    let factory: HostFactory = Rc::new(move || match once.borrow_mut().take() {
        Some(host) => Ok(host),
        None => Err("this host cannot be recreated for a dev reload".to_owned()),
    });
    match run_packaged_with_factory(&factory) {
        Ok(code) => exit_status(code),
        Err(error) => {
            eprintln!("korvid host: {error}");
            1
        }
    }
}

fn run_packaged_with_factory(factory: &HostFactory) -> Result<i32, RunnerError> {
    if fork_child_requested() {
        return run_fork_child_with_factory(factory);
    }
    let host = host_for_factory(factory)?;
    run_default_with(host)?;
    Ok(0)
}

fn exit_status(code: i32) -> u8 {
    u8::try_from(code.rem_euclid(256)).unwrap_or(1)
}

/// How often a fork child wakes up to check timers, sockets and child
/// processes while the IPC channel is quiet (ADR 032).
const FORK_POLL_INTERVAL: Duration = Duration::from_millis(25);

/// True when this process was started as a `child_process.fork` child: the
/// parent passed the internal entry handoff (`KORVID_FORK_ENTRY`).
pub fn fork_child_requested() -> bool {
    std::env::var_os(crate::process::FORK_ENTRY_ENV).is_some_and(|value| !value.is_empty())
}

/// Run the `fork` child bootstrap for a host plugin (ADR 032): evaluate the
/// requested module against the parent's bundle and pump its IPC channel until
/// it closes. Returns the process exit code.
pub fn run_fork_child_with_plugin<P: HostPlugin + 'static>(plugin: P) -> u8 {
    let factory = crate::dev::plugin_factory(plugin);
    match run_fork_child_with_factory(&factory) {
        Ok(code) => exit_status(code),
        Err(error) => {
            eprintln!("korvid fork child: {error}");
            1
        }
    }
}

/// Like [`run_fork_child_with_plugin`], with the stock (plugin-less) host.
pub fn run_fork_child_default() -> u8 {
    let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
    match run_fork_child_with_factory(&factory) {
        Ok(code) => exit_status(code),
        Err(error) => {
            eprintln!("korvid fork child: {error}");
            1
        }
    }
}

fn run_fork_child_with_factory(factory: &HostFactory) -> Result<i32, RunnerError> {
    let host = host_for_factory(factory)?;
    run_fork_child_with_host(host)
}

fn run_fork_child_with_host(host: HostBuilder) -> Result<i32, RunnerError> {
    let entry_path = std::env::var(crate::process::FORK_ENTRY_ENV)
        .map_err(|_| RunnerError::Startup("fork: KORVID_FORK_ENTRY is not set".to_owned()))?;
    if entry_path.trim().is_empty() {
        return Err(RunnerError::Startup("fork: the entry module path is empty".to_owned()));
    }
    let fork_args: Vec<String> = match std::env::var(crate::process::FORK_ARGS_ENV) {
        Ok(raw) if !raw.trim().is_empty() => serde_json::from_str(&raw)
            .map_err(|error| RunnerError::Startup(format!("fork: invalid KORVID_FORK_ARGS: {error}")))?,
        _ => Vec::new(),
    };
    let exe = std::env::current_exe()
        .map_err(|error| RunnerError::Startup(format!("fork: cannot locate the running executable: {error}")))?;
    let mut argv = vec![exe.to_string_lossy().into_owned(), entry_path.clone()];
    argv.extend(fork_args);
    let mut bundle = match DiskConfig::from_env().map_err(RunnerError::Startup)? {
        Some(config) => config.load_bundle(argv)?,
        None => {
            let (snapshot, base_dir) = load_default_snapshot()?;
            snapshot.into_bundle(&base_dir, argv)
        }
    };
    if bundle.program().is_some() {
        return Err(RunnerError::Startup(
            "fork: compiled snapshots cannot run fork children yet; run the app in dev or fork an external script"
                .to_owned(),
        ));
    }
    bundle = bundle.with_entry(entry_path);
    bundle.validate()?;
    let (shared, entry) = Shared::prepare(&bundle, host)?;
    let address = std::env::var(crate::process::FORK_IPC_CHANNEL_ENV)
        .map_err(|_| RunnerError::Startup("fork: KORVID_IPC_CHANNEL is not set".to_owned()))?;
    let token = std::env::var(crate::process::FORK_IPC_TOKEN_ENV)
        .map_err(|_| RunnerError::Startup("fork: KORVID_IPC_TOKEN is not set".to_owned()))?;
    let ipc = crate::process::ForkIpc::connect(&address, &token).map_err(RunnerError::Startup)?;
    shared.set_fork_ipc(ipc);
    if let Err(message) = shared.install_fork_globals() {
        shared.teardown_native();
        return Err(RunnerError::Startup(message));
    }
    if let Err(message) = shared.evaluate_prepared(entry) {
        shared.teardown_native();
        return Err(RunnerError::Startup(message));
    }
    let outcome = run_fork_loop(&shared);
    if let Ok(code) = outcome {
        shared.run_exit_hooks(code);
    }
    shared.teardown_native();
    outcome
}

fn run_fork_loop(shared: &Shared) -> Result<i32, RunnerError> {
    loop {
        shared.pump_fork_realm().map_err(RunnerError::Startup)?;
        if let Some(code) = shared.requested_exit() {
            return Ok(code);
        }
        let (active, delay) = shared.fork_realm_status();
        if !active {
            return Ok(shared.exit_code().unwrap_or(0));
        }
        shared.wait_fork_inbound(delay.unwrap_or(FORK_POLL_INTERVAL));
    }
}

fn run_disk_app_with_plugin<P: HostPlugin + 'static>(plugin: P) -> Result<(), RunnerError> {
    let config = DiskConfig::from_env().map_err(RunnerError::Startup)?.ok_or_else(|| {
        RunnerError::Startup("a dev host requires `KORVID_DISK_CONFIG` (set by the korvid CLI)".to_owned())
    })?;
    let watch = config.watch;
    let argv: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    crate::dev::run_app(
        crate::dev::DevSession {
            disk: config,
            watch,
            argv,
        },
        plugin,
        None,
    )
}

fn run_disk_tests_with_plugin<P: HostPlugin + 'static>(plugin: P) -> Result<TestReport, RunnerError> {
    let config = DiskConfig::from_env().map_err(RunnerError::Startup)?.ok_or_else(|| {
        RunnerError::Startup("a dev test host requires `KORVID_DISK_CONFIG` (set by the korvid CLI)".to_owned())
    })?;
    let argv: Vec<String> = std::env::args_os()
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let filter = test_filter_from_env();
    crate::dev::run_tests_with_filter(config, argv, plugin, filter.as_deref())
}

fn host_for_factory(factory: &HostFactory) -> Result<HostBuilder, RunnerError> {
    factory().map_err(|message| RunnerError::Startup(format!("plugin registration failed: {message}")))
}

/// The GPUI backend for the host target (ADR 010).
pub(crate) fn platform(headless: bool) -> Result<Rc<dyn Platform>, RunnerError> {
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
    let code = shared.exit_code().unwrap_or(0);
    shared.run_exit_hooks(code);
    shared.teardown_native();
    match shared.take_fatal() {
        Some(message) => Err(RunnerError::Startup(message)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resolved::ResolvedPackageImports;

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

    #[test]
    fn validates_native_asset_digests_and_targets() {
        use crate::native::{NativeAsset, NativeAssetFile, NativeAssetKind, NativeTarget};

        let bytes = b"native asset bytes".to_vec();
        let digest = crate::native::sha256_hex(&bytes);
        let asset = NativeAsset {
            path: "assets/addon.node".to_owned(),
            package: "pkg@1.0.0".to_owned(),
            kind: NativeAssetKind::NodeAddon,
            target: Some(NativeTarget::current()),
            digest,
            source: None,
        };
        let bundle = |asset: NativeAsset, bytes: Vec<u8>| {
            Bundle::new("src/main.js")
                .add_source("src/main.js", "export default function main() {}")
                .with_native_assets(vec![NativeAssetFile { asset, bytes }])
        };
        assert!(bundle(asset.clone(), bytes.clone()).validate().is_ok());

        let mut bad_digest = asset.clone();
        bad_digest.digest = "0".repeat(64);
        let error = invalid(bundle(bad_digest, bytes.clone()).validate());
        assert!(error.to_string().contains("failed SHA-256 verification"), "{error}");
        assert!(error.to_string().contains("assets/addon.node"), "{error}");

        let mut other_target = NativeTarget::current();
        if other_target.os == "darwin" {
            other_target.triple = "x86_64-unknown-linux-gnu".to_owned();
            other_target.os = "linux".to_owned();
            other_target.cpu = "x64".to_owned();
            other_target.libc = Some("glibc".to_owned());
        } else {
            other_target.triple = "aarch64-apple-darwin".to_owned();
            other_target.os = "darwin".to_owned();
            other_target.cpu = "arm64".to_owned();
            other_target.libc = None;
        }
        assert!(
            !other_target.matches_current(),
            "the wrong-target case must differ from the host target"
        );
        let other_triple = other_target.triple.clone();
        let current_triple = NativeTarget::current().triple;
        let mut wrong_target = asset.clone();
        wrong_target.target = Some(other_target);
        let error = invalid(bundle(wrong_target, bytes.clone()).validate());
        let message = error.to_string();
        assert!(message.contains("assets/addon.node"), "{message}");
        assert!(message.contains(&other_triple), "{message}");
        assert!(message.contains(&current_triple), "{message}");

        let mut malformed_digest = asset.clone();
        malformed_digest.digest = "xyz".to_owned();
        let error = invalid(bundle(malformed_digest, bytes.clone()).validate());
        assert!(error.to_string().contains("malformed SHA-256 digest"), "{error}");

        let mut collision = asset;
        collision.path = "src/main.js".to_owned();
        let error = invalid(bundle(collision, bytes).validate());
        assert!(
            error.to_string().contains("both a file entry and a native asset"),
            "{error}"
        );
    }

    #[test]
    fn rejects_malformed_resolved_imports() {
        let error = invalid(
            Bundle::new("src/main.js")
                .add_source("src/main.js", "export default function main() {}")
                .with_resolved_imports(ResolvedImports {
                    root: BTreeMap::from([("pkg".to_owned(), "../escape.js".to_owned())]),
                    packages: Vec::new(),
                })
                .validate(),
        );
        assert!(matches!(error, RunnerError::InvalidBundle(_)));
        assert!(error.to_string().contains("resolved imports"), "{error}");
        assert!(error.to_string().contains("canonical path"), "{error}");

        let error = invalid(
            Bundle::new("src/main.js")
                .add_source("src/main.js", "export default function main() {}")
                .with_resolved_imports(ResolvedImports {
                    root: BTreeMap::new(),
                    packages: vec![ResolvedPackageImports {
                        prefix: "a/../b/".to_owned(),
                        imports: BTreeMap::new(),
                    }],
                })
                .validate(),
        );
        assert!(matches!(error, RunnerError::InvalidBundle(_)));
        assert!(error.to_string().contains("package prefix"), "{error}");
    }
}
