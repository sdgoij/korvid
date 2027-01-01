//! Disk-backed app source (ADR 016): `run`, `dev` and `test` read the
//! project's modules and assets from its root instead of an embedded snapshot.
//! The CLI passes the project description in `KORVID_DISK_CONFIG` as JSON.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use glob::Pattern;
use notify::Watcher;
use serde::{Deserialize, Serialize};

use crate::native::NativeAssetFile;
use crate::net;
use crate::resolved::ResolvedImports;
use crate::runner::{Bundle, FileKind, FsCapability, NetCapability, ProcessCapability, RunnerError, StorageCapability};
use crate::storage::default_storage_dir;

pub const DISK_CONFIG_ENV: &str = "KORVID_DISK_CONFIG";

/// The `process.env.NODE_ENV` mode for a disk-loaded project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiskNodeEnv {
    #[default]
    Development,
    Production,
}

impl DiskNodeEnv {
    /// Whether this mode selects development branches and module aliases.
    pub fn is_development(self) -> bool {
        matches!(self, Self::Development)
    }
}

impl From<DiskNodeEnv> for ts::NodeEnv {
    fn from(value: DiskNodeEnv) -> Self {
        match value {
            DiskNodeEnv::Development => Self::Development,
            DiskNodeEnv::Production => Self::Production,
        }
    }
}

impl From<ts::NodeEnv> for DiskNodeEnv {
    fn from(value: ts::NodeEnv) -> Self {
        match value {
            ts::NodeEnv::Development => Self::Development,
            ts::NodeEnv::Production => Self::Production,
        }
    }
}

/// The manifest's `fs` capability in the disk config JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiskFs {
    Toggle(bool),
    Rooted(String),
}

/// The manifest's `storage` capability in the disk config JSON (ADR 020).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiskStorage {
    Toggle(bool),
    Rooted(String),
}

/// The manifest's `net` capability in the disk config JSON (ADR 021).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiskNet {
    Toggle(bool),
    Single(String),
    List(Vec<String>),
}

fn parse_disk_net(setting: &Option<DiskNet>, label: &str) -> Result<NetCapability, String> {
    let patterns = match setting {
        None | Some(DiskNet::Toggle(false)) => return Ok(NetCapability::Disabled),
        Some(DiskNet::Toggle(true)) => return Ok(NetCapability::Unrestricted),
        Some(DiskNet::Single(pattern)) => vec![pattern.clone()],
        Some(DiskNet::List(patterns)) => patterns.clone(),
    };
    if patterns.is_empty() {
        return Err(format!("{label} must allow at least one host"));
    }
    for pattern in &patterns {
        if !net::is_valid_pattern(pattern) {
            return Err(format!(
                "{label} pattern `{pattern}` must be a hostname or `*.hostname`"
            ));
        }
    }
    Ok(NetCapability::AllowList(patterns))
}

fn parse_disk_process(setting: &Option<DiskNet>, label: &str) -> Result<ProcessCapability, String> {
    let patterns = match setting {
        None | Some(DiskNet::Toggle(false)) => return Ok(ProcessCapability::Disabled),
        Some(DiskNet::Toggle(true)) => return Ok(ProcessCapability::Unrestricted),
        Some(DiskNet::Single(pattern)) => vec![pattern.clone()],
        Some(DiskNet::List(patterns)) => patterns.clone(),
    };
    if patterns.is_empty() {
        return Err(format!("{label} must allow at least one executable"));
    }
    for pattern in &patterns {
        if !net::is_valid_pattern(pattern) {
            return Err(format!(
                "{label} pattern `{pattern}` must be an executable name or `*.pattern`"
            ));
        }
    }
    Ok(ProcessCapability::AllowList(patterns))
}

/// One reached npm package instance and its selected files (ADR 026).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskPackageRoot {
    /// Virtual-store prefix ending in `/`, e.g. `node_modules/.korvid/zustand@5.0.0/node_modules/zustand/`
    pub prefix: String,
    /// Absolute extracted package directory in the global store.
    pub dir: PathBuf,
    /// Selected package-relative POSIX paths.
    #[serde(default)]
    pub files: Vec<String>,
    /// The package's `package.json` `type` field, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_type: Option<String>,
    /// Package-relative files resolved through the bundler-style `module`
    /// field; the `module` field always names an ES module, so these files
    /// compile as ESM even when `package_type` is not `"module"`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub esm_files: Vec<String>,
}

/// Where a development run reads the project from, supplied by the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskConfig {
    pub root: PathBuf,
    #[serde(default)]
    pub name: String,
    pub entry: String,
    pub includes: Vec<String>,
    #[serde(default)]
    pub fs: Option<DiskFs>,
    #[serde(default)]
    pub storage: Option<DiskStorage>,
    #[serde(default)]
    pub net: Option<DiskNet>,
    /// Optional separate listen policy; `None` inherits `net`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_listen: Option<DiskNet>,
    /// Child-process spawning policy (ADR 032).
    #[serde(default)]
    pub process: Option<DiskNet>,
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "ResolvedImports::is_empty")]
    pub resolved_imports: ResolvedImports,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub package_roots: Vec<DiskPackageRoot>,
    /// Selected native assets for `[native.packages]` entries (ADR 027).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub native_assets: Vec<crate::native::NativeAsset>,
    /// The selected `process.env.NODE_ENV` mode for loading and running.
    #[serde(default)]
    pub node_env: DiskNodeEnv,
    #[serde(default)]
    pub watch: bool,
}

impl DiskConfig {
    /// Read `KORVID_DISK_CONFIG`, or `None` for an embedded (built) app.
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(raw) = std::env::var_os(DISK_CONFIG_ENV).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let raw = raw
            .into_string()
            .map_err(|_| format!("`{DISK_CONFIG_ENV}` is not valid UTF-8"))?;
        let config: Self =
            serde_json::from_str(&raw).map_err(|error| format!("`{DISK_CONFIG_ENV}` is not valid JSON: {error}"))?;
        if config.entry.is_empty() {
            return Err("`KORVID_DISK_CONFIG` has an empty entry".to_owned());
        }
        if config.includes.is_empty() {
            return Err("`KORVID_DISK_CONFIG` has no include globs".to_owned());
        }
        Ok(Some(config))
    }

    fn patterns(&self) -> Result<Vec<Pattern>, String> {
        self.includes
            .iter()
            .map(|source| Pattern::parse(source).map_err(|error| error.to_string()))
            .collect()
    }

    fn capability(&self) -> FsCapability {
        match &self.fs {
            None | Some(DiskFs::Toggle(true)) => FsCapability::Full,
            Some(DiskFs::Toggle(false)) => FsCapability::Disabled,
            Some(DiskFs::Rooted(root)) => FsCapability::Rooted(self.root.join(root)),
        }
    }

    fn storage_capability(&self) -> StorageCapability {
        match &self.storage {
            None | Some(DiskStorage::Toggle(false)) => StorageCapability::Disabled,
            Some(DiskStorage::Toggle(true)) => {
                StorageCapability::Persistent(default_storage_dir(&self.name, &self.root))
            }
            Some(DiskStorage::Rooted(root)) => StorageCapability::Persistent(self.root.join(root)),
        }
    }

    fn net_capability(&self) -> Result<NetCapability, String> {
        parse_disk_net(&self.net, "capabilities.net")
    }

    fn net_listen_capability(&self) -> Result<Option<NetCapability>, String> {
        match &self.net_listen {
            None => Ok(None),
            Some(setting) => Ok(Some(parse_disk_net(&Some(setting.clone()), "capabilities.net_listen")?)),
        }
    }

    fn process_capability(&self) -> Result<ProcessCapability, String> {
        parse_disk_process(&self.process, "capabilities.process")
    }

    /// Read the project's included files from disk into a source bundle.
    pub fn load_bundle(&self, argv: Vec<String>) -> Result<Bundle, RunnerError> {
        let paths = self
            .matching_paths()
            .map_err(|message| RunnerError::Startup(format!("cannot read project from disk: {message}")))?;
        let net = self.net_capability().map_err(RunnerError::Capability)?;
        let net_listen = self.net_listen_capability().map_err(RunnerError::Capability)?;
        let process = self.process_capability().map_err(RunnerError::Capability)?;
        let env: ts::NodeEnv = self.node_env.into();
        let disk_config = serde_json::to_string(self).map_err(|error| {
            RunnerError::Startup(format!("cannot encode the disk config for fork children: {error}"))
        })?;
        let mut bundle = Bundle::new(self.entry.clone())
            .with_name(self.name.clone())
            .with_fs(self.capability())
            .with_storage(self.storage_capability())
            .with_net(net)
            .with_process(process)
            .with_disk_config(disk_config)
            .with_modules(self.modules.clone())
            .with_resolved_imports(self.resolved_imports.clone())
            .with_argv(argv)
            .with_node_env(env);
        if let Some(net_listen) = net_listen {
            bundle = bundle.with_net_listen(net_listen);
        }
        let mut loaded = BTreeSet::new();
        for relative in paths {
            let full = self.root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            let bytes = std::fs::read(&full)
                .map_err(|error| RunnerError::Startup(format!("cannot read `{}`: {error}", full.display())))?;
            let kind = file_kind(&relative);
            let common_js = ts::is_cjs_path(&relative);
            loaded.insert(relative.clone());
            let resolved = &self.resolved_imports;
            let resolves = |specifier: &str| specifier_resolves(resolved, &relative, specifier);
            bundle = add_preprocessed_file(bundle, &relative, kind, bytes, common_js, env, &resolves)?;
        }
        for root in &self.package_roots {
            bundle = load_package_root(bundle, root, &mut loaded, env, &self.resolved_imports)?;
        }
        let mut native_assets = Vec::with_capacity(self.native_assets.len());
        for asset in &self.native_assets {
            let source = asset
                .source
                .as_ref()
                .ok_or_else(|| RunnerError::Startup(format!("native asset `{}` has no source path", asset.path)))?;
            let bytes = std::fs::read(source).map_err(|error| {
                RunnerError::Startup(format!(
                    "cannot read native asset `{}` from `{}`: {error}",
                    asset.path,
                    source.display()
                ))
            })?;
            native_assets.push(NativeAssetFile {
                asset: asset.clone(),
                bytes,
            });
        }
        if !native_assets.is_empty() {
            bundle = bundle.with_native_assets(native_assets);
        }
        Ok(bundle)
    }

    fn matching_paths(&self) -> Result<Vec<String>, String> {
        let patterns = self.patterns()?;
        let mut matched = vec![false; patterns.len()];
        let mut files = BTreeMap::new();
        let mut prefix = Vec::new();
        walk(&self.root, &mut prefix, &patterns, &mut matched, &mut files)?;
        Ok(files.into_keys().collect())
    }
}

fn walk(
    directory: &Path,
    prefix: &mut Vec<String>,
    patterns: &[Pattern],
    matched: &mut [bool],
    files: &mut BTreeMap<String, ()>,
) -> Result<(), String> {
    let reader =
        std::fs::read_dir(directory).map_err(|error| format!("cannot walk `{}`: {error}", directory.display()))?;
    let mut entries = Vec::new();
    for entry in reader {
        let entry = entry.map_err(|error| format!("cannot walk `{}`: {error}", directory.display()))?;
        entries.push(entry);
    }
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect `{}`: {error}", path.display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("path `{}` is not valid UTF-8", path.display()))?;
        prefix.push(name);
        if file_type.is_dir() {
            let skip = matches!(prefix.last().map(String::as_str), Some(".git" | "target" | "dist"));
            let segments: Vec<&str> = prefix.iter().map(String::as_str).collect();
            if !skip && patterns.iter().any(|pattern| pattern.may_match_under(&segments)) {
                walk(&path, prefix, patterns, matched, files)?;
            }
            prefix.pop();
            continue;
        }
        if file_type.is_file() {
            let relative = prefix.join("/");
            let mut any_match = false;
            for (index, pattern) in patterns.iter().enumerate() {
                if pattern.matches(&relative) {
                    matched[index] = true;
                    any_match = true;
                }
            }
            if any_match {
                files.insert(relative, ());
            }
        }
        prefix.pop();
    }
    Ok(())
}

fn add_preprocessed_file(
    mut bundle: Bundle,
    path: &str,
    kind: FileKind,
    bytes: Vec<u8>,
    common_js: bool,
    env: ts::NodeEnv,
    resolves: &dyn Fn(&str) -> bool,
) -> Result<Bundle, RunnerError> {
    let mut bytes = bytes;
    if kind == FileKind::Js {
        let source = std::str::from_utf8(&bytes)
            .map_err(|error| RunnerError::Startup(format!("`{path}` is not UTF-8: {error}")))?;
        if ts::is_ts_path(path) {
            let transpiled = ts::transpile(path, source).map_err(|error| RunnerError::Startup(error.to_string()))?;
            let code = if ts::is_tsx_path(path) {
                crate::refresh::instrument_source(path, &transpiled.code)
            } else {
                transpiled.code
            };
            if let Some(map) = transpiled.map {
                bundle = bundle.with_source_map(path.to_owned(), map);
            }
            bytes = code.into_bytes();
        } else if path.to_ascii_lowercase().ends_with(".jsx") {
            bytes = crate::refresh::instrument_source(path, source).into_bytes();
        } else if common_js {
            let transformed =
                ts::transform_common_js_with_options(path, source, env, &ts::CjsTransformOptions { resolves })
                    .map_err(|error| RunnerError::Startup(error.to_string()))?;
            bytes = transformed.code.into_bytes();
        }
    }
    Ok(bundle.add_file(path.to_owned(), kind, bytes))
}

fn load_package_root(
    mut bundle: Bundle,
    root: &DiskPackageRoot,
    loaded: &mut BTreeSet<String>,
    env: ts::NodeEnv,
    resolved_imports: &ResolvedImports,
) -> Result<Bundle, RunnerError> {
    let Some(prefix_dir) = root.prefix.strip_suffix('/') else {
        return Err(RunnerError::Startup(format!(
            "npm package root prefix `{}` must end with `/`",
            root.prefix
        )));
    };
    if !crate::paths::is_canonical_bundle_path(prefix_dir) {
        return Err(RunnerError::Startup(format!(
            "npm package root prefix `{}` is not a project-relative canonical path",
            root.prefix
        )));
    }
    for relative in &root.files {
        if !crate::paths::is_canonical_bundle_path(relative) {
            return Err(RunnerError::Startup(format!(
                "npm package root `{}` has a non-canonical file path `{relative}`",
                root.prefix
            )));
        }
        let virtual_path = format!("{}{relative}", root.prefix);
        if !loaded.insert(virtual_path.clone()) {
            return Err(RunnerError::Startup(format!(
                "npm package file `{virtual_path}` from package root `{}` collides with another bundle file",
                root.prefix
            )));
        }
        let mut file_path = root.dir.clone();
        for segment in relative.split('/') {
            file_path.push(segment);
        }
        let bytes = std::fs::read(&file_path).map_err(|error| {
            RunnerError::Startup(format!(
                "cannot read npm package file `{relative}` from package root `{}` at `{}`: {error}",
                root.prefix,
                file_path.display()
            ))
        })?;
        let kind = file_kind(&virtual_path);
        let esm_override = root.esm_files.iter().any(|file| file == relative);
        let common_js = !esm_override && ts::is_common_js_file(&virtual_path, root.package_type.as_deref());
        let resolves = |specifier: &str| specifier_resolves(resolved_imports, &virtual_path, specifier);
        bundle = add_preprocessed_file(bundle, &virtual_path, kind, bytes, common_js, env, &resolves)?;
    }
    Ok(bundle)
}

/// Whether `specifier` imported by `importer` links in this bundle: a relative
/// path, a built-in/host module, or an entry in the resolved import table.
fn specifier_resolves(resolved_imports: &ResolvedImports, importer: &str, specifier: &str) -> bool {
    if specifier.starts_with("./") || specifier.starts_with("../") {
        return true;
    }
    if specifier == "korvid"
        || specifier.starts_with("korvid/")
        || crate::adapters::is_adapter_module(specifier)
        || crate::adapters::is_loader_module(specifier)
    {
        return true;
    }
    let node_name = if specifier.starts_with("node:") {
        specifier.to_owned()
    } else {
        format!("node:{specifier}")
    };
    if crate::node_modules::is_node_module(&node_name) {
        return true;
    }
    resolved_imports.resolve(Some(importer), specifier).is_some()
}

fn file_kind(path: &str) -> FileKind {
    if ts::is_dts_path(path) {
        return FileKind::Bytes;
    }
    if ts::is_ts_path(path) {
        return FileKind::Js;
    }
    let extension = Path::new(path)
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "js" | "mjs" | "jsx" | "cjs" => FileKind::Js,
        "json" => FileKind::Json,
        _ => FileKind::Bytes,
    }
}

/// Start the filesystem watcher for a disk project (ADR 016). Events are
/// filtered to the include globs, debounced, and delivered as the set of
/// changed project-relative paths per settled change (an empty path means the
/// watcher asked for a rescan). The background thread exits when the receiver
/// is gone or `stop` is set.
pub(crate) fn spawn_watch(
    config: DiskConfig,
    sender: std::sync::mpsc::Sender<Vec<String>>,
    stop: std::sync::Arc<AtomicBool>,
) -> Result<(), String> {
    let patterns = config.patterns()?;
    let root = std::fs::canonicalize(&config.root).unwrap_or(config.root);
    let roots = watch_roots(&root, &patterns);
    let (ready_sender, ready_receiver) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let (event_sender, event_receiver) = std::sync::mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher = match notify::recommended_watcher(move |event| {
            let _ = event_sender.send(event);
        }) {
            Ok(watcher) => watcher,
            Err(error) => {
                let _ = ready_sender.send(Err(format!("cannot create file watcher: {error}")));
                return;
            }
        };
        for path in &roots {
            if let Err(error) = watcher.watch(path, notify::RecursiveMode::Recursive) {
                let _ = ready_sender.send(Err(format!("cannot watch `{}`: {error}", path.display())));
                return;
            }
        }
        if ready_sender.send(Ok(())).is_err() {
            return;
        }
        debounce_events(&root, &patterns, &event_receiver, &sender, &stop);
        drop(watcher);
    });
    match ready_receiver.recv() {
        Ok(result) => result,
        Err(_) => Err("file watcher thread ended before starting".to_owned()),
    }
}

/// Directories to register with the OS watcher. Literal include prefixes are
/// watched recursively; exact file patterns watch their parent directory.
/// Missing directories fall back to the project root so later creation is
/// noticed, and ignored directories (`.git`, `target`, `dist`) are skipped.
fn watch_roots(root: &Path, patterns: &[Pattern]) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    for pattern in patterns {
        let mut literal = Vec::new();
        let mut wildcard = false;
        let mut ignored = false;
        for segment in pattern.source().split('/') {
            if segment == "**" || segment.contains('*') || segment.contains('?') {
                wildcard = true;
                break;
            }
            if matches!(segment, ".git" | "target" | "dist") {
                ignored = true;
                break;
            }
            literal.push(segment);
        }
        if ignored {
            continue;
        }
        if !wildcard && !literal.is_empty() {
            literal.pop();
        }
        let mut candidate = root.to_path_buf();
        for segment in &literal {
            candidate.push(segment);
        }
        if !candidate.exists() {
            candidate = root.to_path_buf();
        }
        candidates.push(candidate);
    }
    candidates.sort();
    candidates.dedup();
    let mut roots: Vec<PathBuf> = Vec::new();
    for candidate in candidates {
        if roots.iter().any(|parent| candidate.starts_with(parent)) {
            continue;
        }
        roots.retain(|existing| !existing.starts_with(&candidate));
        roots.push(candidate);
    }
    roots
}

fn debounce_events(
    root: &Path,
    patterns: &[Pattern],
    receiver: &std::sync::mpsc::Receiver<notify::Result<notify::Event>>,
    sender: &std::sync::mpsc::Sender<Vec<String>>,
    stop: &AtomicBool,
) {
    const DEBOUNCE: Duration = Duration::from_millis(200);
    const IDLE: Duration = Duration::from_millis(200);
    let mut changed_at: Option<Instant> = None;
    let mut changed: BTreeSet<String> = BTreeSet::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let wait = match changed_at {
            Some(at) => DEBOUNCE.saturating_sub(at.elapsed()).max(Duration::from_millis(1)),
            None => IDLE,
        };
        match receiver.recv_timeout(wait) {
            Ok(Ok(event)) => {
                let paths = event_paths(root, patterns, &event);
                if !paths.is_empty() {
                    changed.extend(paths);
                    changed_at = Some(Instant::now());
                }
            }
            Ok(Err(error)) => eprintln!("korvid: file watcher error: {error}"),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if let Some(at) = changed_at
            && at.elapsed() >= DEBOUNCE
        {
            changed_at = None;
            let paths: Vec<String> = std::mem::take(&mut changed).into_iter().collect();
            if sender.send(paths).is_err() {
                return;
            }
        }
    }
}

fn event_paths(root: &Path, patterns: &[Pattern], event: &notify::Event) -> Vec<String> {
    if event.kind.is_access() {
        return Vec::new();
    }
    if event.need_rescan() {
        return vec![String::new()];
    }
    let mut paths = Vec::new();
    for path in &event.paths {
        let Some(relative) = relative_event_path(root, path) else {
            continue;
        };
        if relative.is_empty() || path_relevant(&relative, patterns) {
            paths.push(relative);
        }
    }
    paths
}

fn relative_event_path(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let mut segments = Vec::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => segments.push(part.to_str()?),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if segments.is_empty() {
        return Some(String::new());
    }
    Some(segments.join("/"))
}

fn path_relevant(relative: &str, patterns: &[Pattern]) -> bool {
    if relative.is_empty() {
        return true;
    }
    let segments: Vec<&str> = relative.split('/').collect();
    if segments
        .iter()
        .any(|segment| matches!(*segment, ".git" | "target" | "dist"))
    {
        return false;
    }
    patterns
        .iter()
        .any(|pattern| pattern.matches(relative) || pattern.may_match_under(&segments))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            panic!("create {}: {error}", parent.display());
        }
        if let Err(error) = std::fs::write(&path, bytes) {
            panic!("write {}: {error}", path.display());
        }
    }

    fn config(root: &Path) -> DiskConfig {
        DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned(), "assets/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        }
    }

    #[test]
    fn loads_included_files_from_disk_and_honours_ignored_directories() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        write(root, "assets/logo.png", b"png");
        write(root, "target/korvid/cache.js", b"ignored");
        write(root, "dist/old.js", b"ignored");
        write(root, "notes.txt", b"ignored");
        let bundle = config(root)
            .load_bundle(vec!["demo".to_owned(), "--flag".to_owned()])
            .map_err(|error| error.to_string())?;
        let paths: Vec<&str> = bundle.files().iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["assets/logo.png", "src/main.js"]);
        assert_eq!(bundle.entry(), "src/main.js");
        assert_eq!(bundle.files()[1].kind, FileKind::Js);
        assert_eq!(bundle.files()[0].kind, FileKind::Bytes);
        assert_eq!(bundle.argv(), ["demo", "--flag"]);
        Ok(())
    }

    #[test]
    fn transpiles_typescript_sources_and_keeps_maps() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(
            root,
            "src/main.ts",
            b"export default function main(_app: unknown): void {}\n",
        );
        write(
            root,
            "src/App.tsx",
            b"export function App({ name }: { name: string }) {\n    return <div>{name}</div>;\n}\n",
        );
        write(root, "src/types.d.ts", b"export type Name = string;\n");
        let mut config = config(root);
        config.entry = "src/main.ts".to_owned();
        let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
        let main = bundle
            .files()
            .iter()
            .find(|file| file.path == "src/main.ts")
            .ok_or_else(|| "main.ts missing from bundle".to_owned())?;
        assert_eq!(main.kind, FileKind::Js);
        let main_source = std::str::from_utf8(&main.bytes).map_err(|error| error.to_string())?;
        assert!(!main_source.contains(": unknown"), "{main_source}");
        assert!(main_source.contains("export default function main"), "{main_source}");
        assert!(bundle.source_map("src/main.ts").is_some());

        let app = bundle
            .files()
            .iter()
            .find(|file| file.path == "src/App.tsx")
            .ok_or_else(|| "App.tsx missing from bundle".to_owned())?;
        assert_eq!(app.kind, FileKind::Js);
        let app_source = std::str::from_utf8(&app.bytes).map_err(|error| error.to_string())?;
        assert!(app_source.contains("<div>"), "{app_source}");
        assert!(app_source.contains("__korvid_fast_refresh"), "{app_source}");
        assert!(bundle.source_map("src/App.tsx").is_some());

        let declaration = bundle
            .files()
            .iter()
            .find(|file| file.path == "src/types.d.ts")
            .ok_or_else(|| "types.d.ts missing from bundle".to_owned())?;
        assert_eq!(declaration.kind, FileKind::Bytes);
        Ok(())
    }

    #[test]
    fn resolved_imports_round_trip_and_load_into_the_bundle() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let mut config = config(root);
        let empty_json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(!empty_json.contains("resolved_imports"), "{empty_json}");
        let parsed: DiskConfig = serde_json::from_str(&empty_json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, config);

        config.resolved_imports = ResolvedImports {
            root: BTreeMap::from([(
                "pkg".to_owned(),
                "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js".to_owned(),
            )]),
            packages: vec![crate::resolved::ResolvedPackageImports {
                prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
                imports: BTreeMap::from([(
                    "dep".to_owned(),
                    "node_modules/.korvid/dep@1.0.0/node_modules/dep/index.js".to_owned(),
                )]),
            }],
        };
        let json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(json.contains("resolved_imports"), "{json}");
        let parsed: DiskConfig = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, config);

        let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
        assert_eq!(bundle.resolved_imports(), &config.resolved_imports);
        Ok(())
    }

    #[test]
    fn maps_fs_forms_and_parses_the_environment_config() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let mut rooted = config(dir.path());
        rooted.fs = Some(DiskFs::Rooted("data".to_owned()));
        assert_eq!(rooted.capability(), FsCapability::Rooted(dir.path().join("data")));
        let mut disabled = config(dir.path());
        disabled.fs = Some(DiskFs::Toggle(false));
        assert_eq!(disabled.capability(), FsCapability::Disabled);
        assert_eq!(config(dir.path()).capability(), FsCapability::Full);

        let mut storage = config(dir.path());
        assert_eq!(storage.storage_capability(), StorageCapability::Disabled);
        storage.storage = Some(DiskStorage::Toggle(false));
        assert_eq!(storage.storage_capability(), StorageCapability::Disabled);
        storage.storage = Some(DiskStorage::Rooted("cache".to_owned()));
        assert_eq!(
            storage.storage_capability(),
            StorageCapability::Persistent(dir.path().join("cache"))
        );
        storage.storage = Some(DiskStorage::Toggle(true));
        assert!(matches!(storage.storage_capability(), StorageCapability::Persistent(_)));

        let mut net = config(dir.path());
        assert_eq!(net.net_capability(), Ok(NetCapability::Disabled));
        net.net = Some(DiskNet::Toggle(true));
        assert_eq!(net.net_capability(), Ok(NetCapability::Unrestricted));
        net.net = Some(DiskNet::Single("api.example.com".to_owned()));
        assert_eq!(
            net.net_capability(),
            Ok(NetCapability::AllowList(vec!["api.example.com".to_owned()]))
        );
        net.net = Some(DiskNet::List(vec!["a.example".to_owned(), "*.b.example".to_owned()]));
        assert_eq!(
            net.net_capability(),
            Ok(NetCapability::AllowList(vec![
                "a.example".to_owned(),
                "*.b.example".to_owned()
            ]))
        );
        net.net = Some(DiskNet::List(vec!["https://bad.example".to_owned()]));
        assert!(net.net_capability().is_err());

        let mut listen = config(dir.path());
        assert_eq!(listen.net_listen_capability(), Ok(None));
        listen.net_listen = Some(DiskNet::Toggle(true));
        assert_eq!(listen.net_listen_capability(), Ok(Some(NetCapability::Unrestricted)));
        listen.net_listen = Some(DiskNet::Single("127.0.0.1".to_owned()));
        assert_eq!(
            listen.net_listen_capability(),
            Ok(Some(NetCapability::AllowList(vec!["127.0.0.1".to_owned()])))
        );
        listen.net_listen = Some(DiskNet::List(vec!["https://bad.example".to_owned()]));
        assert!(listen.net_listen_capability().is_err());

        let mut process = config(dir.path());
        assert_eq!(process.process_capability(), Ok(ProcessCapability::Disabled));
        process.process = Some(DiskNet::Toggle(true));
        assert_eq!(process.process_capability(), Ok(ProcessCapability::Unrestricted));
        process.process = Some(DiskNet::Single("git".to_owned()));
        assert_eq!(
            process.process_capability(),
            Ok(ProcessCapability::AllowList(vec!["git".to_owned()]))
        );
        process.process = Some(DiskNet::List(vec![String::new()]));
        assert!(process.process_capability().is_err());

        let json = serde_json::to_string(&rooted).map_err(|error| error.to_string())?;
        let parsed: DiskConfig = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, rooted);
        Ok(())
    }

    fn parse_patterns(sources: &[&str]) -> Result<Vec<Pattern>, String> {
        sources
            .iter()
            .map(|source| Pattern::parse(source).map_err(|error| error.to_string()))
            .collect()
    }

    #[test]
    fn watch_roots_follow_include_prefixes() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = std::fs::canonicalize(dir.path()).map_err(|error| error.to_string())?;
        write(&root, "src/main.js", b"export {};");
        write(&root, "assets/a.txt", b"a");
        write(&root, "extra/data.json", b"{}");
        let patterns = parse_patterns(&["src/**", "assets/**", "extra/*.json"])?;
        assert_eq!(
            watch_roots(&root, &patterns),
            vec![root.join("assets"), root.join("extra"), root.join("src")]
        );
        let exact = parse_patterns(&["src/main.js"])?;
        assert_eq!(watch_roots(&root, &exact), vec![root.join("src")]);
        let missing = parse_patterns(&["assets/**", "missing/**"])?;
        assert_eq!(watch_roots(&root, &missing), vec![root.clone()]);
        let ignored = parse_patterns(&["target/**", "src/**"])?;
        assert_eq!(watch_roots(&root, &ignored), vec![root.join("src")]);
        Ok(())
    }

    #[test]
    fn watcher_filters_events_to_included_paths() -> Result<(), String> {
        let patterns = parse_patterns(&["src/**", "assets/**", "extra/*.json"])?;
        assert!(path_relevant("src/main.js", &patterns));
        assert!(path_relevant("src/lib/util.js", &patterns));
        assert!(path_relevant("assets/logo.png", &patterns));
        assert!(path_relevant("extra/data.json", &patterns));
        assert!(!path_relevant("extra/data.js", &patterns));
        assert!(!path_relevant("notes.txt", &patterns));
        assert!(!path_relevant("src/target/cache.js", &patterns));
        assert!(!path_relevant("target/korvid/cache.js", &patterns));
        assert!(path_relevant("", &patterns));
        Ok(())
    }

    #[test]
    fn watcher_debounces_and_reports_each_settled_change() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"one");
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: true,
            native_assets: Vec::new(),
        };
        let (sender, receiver) = std::sync::mpsc::channel::<Vec<String>>();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        spawn_watch(config, sender, stop.clone())?;
        write(root, "src/main.js", b"two");
        let changed = receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("no change notification: {error}"))?;
        assert!(changed.contains(&"src/main.js".to_owned()), "{changed:?}");
        match receiver.recv_timeout(Duration::from_millis(400)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("watcher stopped".to_owned()),
            Ok(paths) => return Err(format!("a settled change must be reported once: {paths:?}")),
        }
        write(root, "src/new.js", b"export {};");
        let created = receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("no create notification: {error}"))?;
        assert!(created.contains(&"src/new.js".to_owned()), "{created:?}");
        stop.store(true, Ordering::Relaxed);
        Ok(())
    }

    #[test]
    fn watcher_ignores_unlisted_and_ignored_paths() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"one");
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: true,
            native_assets: Vec::new(),
        };
        let (sender, receiver) = std::sync::mpsc::channel::<Vec<String>>();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        spawn_watch(config, sender, stop.clone())?;
        // FSEvents can replay events for the setup write from before the stream
        // started. Make one included change and wait for it to settle so the
        // ignored writes below cannot be confused with that startup replay.
        write(root, "src/main.js", b"two");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_setup = false;
        loop {
            if !saw_setup && Instant::now() >= deadline {
                return Err("no settled notification for the setup write".to_owned());
            }
            match receiver.recv_timeout(Duration::from_millis(400)) {
                Ok(paths) => {
                    if paths.iter().any(|path| path == "src/main.js") {
                        saw_setup = true;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if saw_setup => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("watcher stopped".to_owned()),
            }
        }
        write(root, "notes.txt", b"ignored");
        write(root, "src/target/cache.js", b"ignored");
        write(root, "target/korvid/cache.js", b"ignored");
        match receiver.recv_timeout(Duration::from_millis(600)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("watcher stopped".to_owned()),
            Ok(paths) => return Err(format!("an ignored change must not be reported: {paths:?}")),
        }
        write(root, "src/main.js", b"three");
        let changed = receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("no change notification: {error}"))?;
        assert!(changed.contains(&"src/main.js".to_owned()), "{changed:?}");
        stop.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn startup_error(result: Result<Bundle, RunnerError>) -> String {
        match result {
            Ok(_) => panic!("expected a startup error"),
            Err(RunnerError::Startup(message)) => message,
            Err(other) => panic!("expected a startup error, got {other}"),
        }
    }

    #[test]
    fn loads_package_files_under_virtual_store_paths() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let package_dir = root.join("store").join("zustand");
        write(&package_dir, "index.js", b"export const create = () => {};");
        write(&package_dir, "package.json", b"{\"name\":\"zustand\"}");
        let prefix = "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/";
        let mut config = config(root);
        config.package_roots = vec![DiskPackageRoot {
            prefix: prefix.to_owned(),
            dir: package_dir,
            files: vec!["index.js".to_owned(), "package.json".to_owned()],
            package_type: Some("module".to_owned()),
            esm_files: Vec::new(),
        }];
        let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
        let paths: Vec<&str> = bundle.files().iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "src/main.js",
                "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/index.js",
                "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/package.json",
            ]
        );
        let index_path = format!("{prefix}index.js");
        let index = bundle
            .files()
            .iter()
            .find(|file| file.path == index_path)
            .ok_or_else(|| "package index.js missing from bundle".to_owned())?;
        assert_eq!(index.kind, FileKind::Js);
        assert_eq!(index.bytes, b"export const create = () => {};");
        let manifest_path = format!("{prefix}package.json");
        let manifest = bundle
            .files()
            .iter()
            .find(|file| file.path == manifest_path)
            .ok_or_else(|| "package package.json missing from bundle".to_owned())?;
        assert_eq!(manifest.kind, FileKind::Json);
        assert_eq!(manifest.bytes, b"{\"name\":\"zustand\"}");
        Ok(())
    }

    #[test]
    fn preprocesses_package_typescript_and_jsx_files() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let package_dir = root.join("store").join("pkg");
        write(
            &package_dir,
            "index.ts",
            b"export function typed(value: string): string { return value; }\n",
        );
        write(
            &package_dir,
            "App.jsx",
            b"export function App() { return <div>hi</div>; }\n",
        );
        let prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
        let mut config = config(root);
        config.package_roots = vec![DiskPackageRoot {
            prefix: prefix.to_owned(),
            dir: package_dir,
            files: vec!["App.jsx".to_owned(), "index.ts".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
        let index_path = format!("{prefix}index.ts");
        let index = bundle
            .files()
            .iter()
            .find(|file| file.path == index_path)
            .ok_or_else(|| "package index.ts missing from bundle".to_owned())?;
        assert_eq!(index.kind, FileKind::Js);
        let index_source = std::str::from_utf8(&index.bytes).map_err(|error| error.to_string())?;
        assert!(!index_source.contains(": string"), "{index_source}");
        assert!(bundle.source_map(&index_path).is_some());
        let app_path = format!("{prefix}App.jsx");
        let app = bundle
            .files()
            .iter()
            .find(|file| file.path == app_path)
            .ok_or_else(|| "package App.jsx missing from bundle".to_owned())?;
        let app_source = std::str::from_utf8(&app.bytes).map_err(|error| error.to_string())?;
        assert!(app_source.contains("__korvid_fast_refresh"), "{app_source}");
        Ok(())
    }

    #[test]
    fn transforms_commonjs_package_files_and_project_cjs() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        write(root, "src/legacy.cjs", b"exports.value = 1;\n");

        let package_dir = root.join("store").join("pkg");
        write(
            &package_dir,
            "index.js",
            b"'use strict';\nmodule.exports = require(\"./cjs/branch.cjs\");\n",
        );
        write(
            &package_dir,
            "cjs/branch.cjs",
            b"exports.add = function (a, b) { return a + b; };\n",
        );
        let typed_dir = root.join("store").join("typed");
        write(&typed_dir, "index.js", b"export default \"typed\";\n");
        write(&typed_dir, "extra.cjs", b"module.exports = { value: 2 };\n");

        let prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
        let typed_prefix = "node_modules/.korvid/typed@1.0.0/node_modules/typed/";
        let mut config = config(root);
        config.package_roots = vec![
            DiskPackageRoot {
                prefix: prefix.to_owned(),
                dir: package_dir,
                files: vec!["index.js".to_owned(), "cjs/branch.cjs".to_owned()],
                package_type: None,
                esm_files: Vec::new(),
            },
            DiskPackageRoot {
                prefix: typed_prefix.to_owned(),
                dir: typed_dir,
                files: vec!["index.js".to_owned(), "extra.cjs".to_owned()],
                package_type: Some("module".to_owned()),
                esm_files: Vec::new(),
            },
        ];
        let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;

        let legacy = bundle
            .files()
            .iter()
            .find(|file| file.path == "src/legacy.cjs")
            .ok_or_else(|| "src/legacy.cjs missing from bundle".to_owned())?;
        assert_eq!(legacy.kind, FileKind::Js);
        let legacy_source = std::str::from_utf8(&legacy.bytes).map_err(|error| error.to_string())?;
        assert!(legacy_source.contains("export default"), "{legacy_source}");
        assert!(legacy_source.contains("__korvid_cjs_"), "{legacy_source}");

        let index_path = format!("{prefix}index.js");
        let index = bundle
            .files()
            .iter()
            .find(|file| file.path == index_path)
            .ok_or_else(|| "package index.js missing from bundle".to_owned())?;
        assert_eq!(index.kind, FileKind::Js);
        let index_source = std::str::from_utf8(&index.bytes).map_err(|error| error.to_string())?;
        assert!(index_source.contains("import "), "{index_source}");
        assert!(index_source.contains("export default"), "{index_source}");
        assert!(index_source.contains("from \"./cjs/branch.cjs\""), "{index_source}");

        let branch_path = format!("{prefix}cjs/branch.cjs");
        let branch = bundle
            .files()
            .iter()
            .find(|file| file.path == branch_path)
            .ok_or_else(|| "package branch.cjs missing from bundle".to_owned())?;
        assert_eq!(branch.kind, FileKind::Js);
        let branch_source = std::str::from_utf8(&branch.bytes).map_err(|error| error.to_string())?;
        assert!(branch_source.contains("export default"), "{branch_source}");

        let typed_index_path = format!("{typed_prefix}index.js");
        let typed_index = bundle
            .files()
            .iter()
            .find(|file| file.path == typed_index_path)
            .ok_or_else(|| "typed package index.js missing from bundle".to_owned())?;
        assert_eq!(typed_index.bytes, b"export default \"typed\";\n");

        let extra_path = format!("{typed_prefix}extra.cjs");
        let extra = bundle
            .files()
            .iter()
            .find(|file| file.path == extra_path)
            .ok_or_else(|| "typed package extra.cjs missing from bundle".to_owned())?;
        let extra_source = std::str::from_utf8(&extra.bytes).map_err(|error| error.to_string())?;
        assert!(extra_source.contains("export default"), "{extra_source}");
        Ok(())
    }

    #[test]
    fn node_env_defaults_to_development_and_round_trips() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let mut config = config(dir.path());
        let defaulted: DiskConfig = serde_json::from_str(r#"{"root":".","entry":"src/main.js","includes":["src/**"]}"#)
            .map_err(|error| error.to_string())?;
        assert_eq!(defaulted.node_env, DiskNodeEnv::Development);
        assert!(defaulted.node_env.is_development());
        let json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(json.contains("\"node_env\":\"development\""), "{json}");
        let parsed: DiskConfig = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, config);

        config.node_env = DiskNodeEnv::Production;
        assert!(!config.node_env.is_development());
        let json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(json.contains("\"node_env\":\"production\""), "{json}");
        let parsed: DiskConfig = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed.node_env, DiskNodeEnv::Production);
        assert_eq!(ts::NodeEnv::from(parsed.node_env), ts::NodeEnv::Production);
        assert_eq!(DiskNodeEnv::from(ts::NodeEnv::Development), DiskNodeEnv::Development);
        Ok(())
    }

    #[test]
    fn transforms_commonjs_branches_for_the_selected_node_env() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let package_dir = root.join("store").join("pkg");
        let source = br#"if (process.env.NODE_ENV === "production") {
  module.exports = require("./cjs/x.production.js");
} else {
  module.exports = require("./cjs/x.development.js");
}
"#;
        write(&package_dir, "index.js", source);
        write(
            &package_dir,
            "cjs/x.development.js",
            b"module.exports = \"development\";\n",
        );
        write(
            &package_dir,
            "cjs/x.production.js",
            b"module.exports = \"production\";\n",
        );
        let prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
        let mut config = config(root);
        config.package_roots = vec![DiskPackageRoot {
            prefix: prefix.to_owned(),
            dir: package_dir,
            files: vec![
                "index.js".to_owned(),
                "cjs/x.development.js".to_owned(),
                "cjs/x.production.js".to_owned(),
            ],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let index_path = format!("{prefix}index.js");
        let index_source = |node_env: DiskNodeEnv| -> Result<String, String> {
            let mut config = config.clone();
            config.node_env = node_env;
            let bundle = config.load_bundle(Vec::new()).map_err(|error| error.to_string())?;
            assert_eq!(bundle.node_env(), ts::NodeEnv::from(node_env));
            let index = bundle
                .files()
                .iter()
                .find(|file| file.path == index_path)
                .ok_or_else(|| "package index.js missing from bundle".to_owned())?;
            std::str::from_utf8(&index.bytes)
                .map(str::to_owned)
                .map_err(|error| error.to_string())
        };
        let development = index_source(DiskNodeEnv::Development)?;
        assert!(development.contains("from \"./cjs/x.development.js\""), "{development}");
        assert!(!development.contains("from \"./cjs/x.production.js\""), "{development}");
        let production = index_source(DiskNodeEnv::Production)?;
        assert!(production.contains("from \"./cjs/x.production.js\""), "{production}");
        assert!(!production.contains("from \"./cjs/x.development.js\""), "{production}");
        Ok(())
    }

    #[test]
    fn package_type_round_trips_and_is_omitted_when_none() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let mut config = config(dir.path());
        config.package_roots = vec![DiskPackageRoot {
            prefix: "node_modules/.korvid/plain@1.0.0/node_modules/plain/".to_owned(),
            dir: dir.path().join("plain"),
            files: vec!["index.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let plain_json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(!plain_json.contains("package_type"), "{plain_json}");
        let parsed: DiskConfig = serde_json::from_str(&plain_json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, config);

        config.package_roots = vec![DiskPackageRoot {
            prefix: "node_modules/.korvid/typed@1.0.0/node_modules/typed/".to_owned(),
            dir: dir.path().join("typed"),
            files: vec!["index.js".to_owned()],
            package_type: Some("module".to_owned()),
            esm_files: Vec::new(),
        }];
        let typed_json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(typed_json.contains("\"package_type\":\"module\""), "{typed_json}");
        let parsed: DiskConfig = serde_json::from_str(&typed_json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, config);
        Ok(())
    }

    #[test]
    fn rejects_invalid_package_prefixes_and_relative_files() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let package_dir = root.join("store").join("pkg");
        write(&package_dir, "index.js", b"export {};");
        let mut config = config(root);

        config.package_roots = vec![DiskPackageRoot {
            prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg".to_owned(),
            dir: package_dir.clone(),
            files: vec!["index.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains("must end with `/`"), "{error}");
        assert!(
            error.contains("node_modules/.korvid/pkg@1.0.0/node_modules/pkg"),
            "{error}"
        );

        config.package_roots = vec![DiskPackageRoot {
            prefix: "node_modules/.korvid/../pkg/".to_owned(),
            dir: package_dir.clone(),
            files: vec!["index.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains("canonical path"), "{error}");

        let prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
        config.package_roots = vec![DiskPackageRoot {
            prefix: prefix.to_owned(),
            dir: package_dir,
            files: vec!["../escape.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains("non-canonical"), "{error}");
        assert!(error.contains("../escape.js"), "{error}");
        assert!(error.contains(prefix), "{error}");
        Ok(())
    }

    #[test]
    fn rejects_duplicate_package_virtual_paths() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let package_dir = root.join("store").join("pkg");
        write(&package_dir, "index.js", b"export {};");
        let prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
        let mut config = config(root);
        config.package_roots = vec![
            DiskPackageRoot {
                prefix: prefix.to_owned(),
                dir: package_dir.clone(),
                files: vec!["index.js".to_owned()],
                package_type: Some("module".to_owned()),
                esm_files: Vec::new(),
            },
            DiskPackageRoot {
                prefix: prefix.to_owned(),
                dir: package_dir,
                files: vec!["index.js".to_owned()],
                package_type: Some("module".to_owned()),
                esm_files: Vec::new(),
            },
        ];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains("collides"), "{error}");
        assert!(
            error.contains("node_modules/.korvid/pkg@1.0.0/node_modules/pkg/index.js"),
            "{error}"
        );
        Ok(())
    }

    #[test]
    fn rejects_package_files_colliding_with_project_files() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let package_dir = root.join("store").join("pkg");
        write(&package_dir, "main.js", b"export {};");
        let mut config = config(root);
        config.package_roots = vec![DiskPackageRoot {
            prefix: "src/".to_owned(),
            dir: package_dir,
            files: vec!["main.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains("collides"), "{error}");
        assert!(error.contains("src/main.js"), "{error}");
        Ok(())
    }

    #[test]
    fn reports_missing_package_files_and_directories() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        let prefix = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/";
        let package_dir = root.join("store").join("pkg");
        let mut config = config(root);
        config.package_roots = vec![DiskPackageRoot {
            prefix: prefix.to_owned(),
            dir: package_dir.clone(),
            files: vec!["missing.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains(prefix), "{error}");
        assert!(error.contains("missing.js"), "{error}");

        write(&package_dir, "index.js", b"export {};");
        config.package_roots = vec![DiskPackageRoot {
            prefix: prefix.to_owned(),
            dir: root.join("store").join("absent"),
            files: vec!["index.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let error = startup_error(config.load_bundle(Vec::new()));
        assert!(error.contains(prefix), "{error}");
        assert!(error.contains("index.js"), "{error}");
        Ok(())
    }

    #[test]
    fn package_roots_round_trip_and_omit_when_empty() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        let empty = config(root);
        let empty_json = serde_json::to_string(&empty).map_err(|error| error.to_string())?;
        assert!(!empty_json.contains("package_roots"), "{empty_json}");
        let parsed: DiskConfig = serde_json::from_str(&empty_json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, empty);

        let mut config = empty;
        config.package_roots = vec![DiskPackageRoot {
            prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
            dir: dir.path().join("store").join("pkg"),
            files: vec!["index.js".to_owned()],
            package_type: None,
            esm_files: Vec::new(),
        }];
        let json = serde_json::to_string(&config).map_err(|error| error.to_string())?;
        assert!(json.contains("package_roots"), "{json}");
        let parsed: DiskConfig = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, config);

        let defaulted: DiskPackageRoot =
            serde_json::from_str(r#"{"prefix":"pkg/","dir":"store"}"#).map_err(|error| error.to_string())?;
        assert!(defaulted.files.is_empty());
        Ok(())
    }
}
