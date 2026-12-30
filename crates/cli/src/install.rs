//! `korvid install`: resolve dependencies, populate the global store and write
//! `korvid.lock` (ADR 026, docs/dependencies.md).
//!
//! Install writes the lockfile and store only; resolving package imports into
//! builds and the runtime is a later layer.

use std::collections::BTreeMap;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use deps::{
    DepError, HashAlgorithm, LockedPackage, Lockfile, Platform, PnpmError, PnpmStore, Registry, RegistryRequest,
    RegistryTransport, RootRequirements, Store, Target, UreqTransport, default_pnpm_store_candidates,
    optional_skip_warning, parse_integrity, resolve_dependencies_for_target, store_dir_from_modules_yaml,
};
use thiserror::Error;

use crate::manifest::{Manifest, ManifestError, PnpmStoreSetting};

/// The lockfile name at the project root.
pub const LOCKFILE_FILE: &str = "korvid.lock";

static LOCK_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Options for `korvid install`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InstallOptions {
    /// Use only cached registry metadata and the local store; never fetch.
    pub offline: bool,
    /// Select packages for this target; defaults to the host target.
    pub target: Option<Target>,
    /// Select every platform branch in the lock instead of one target.
    pub all_targets: bool,
}

/// Summary of one install run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    /// The resolved lockfile; `None` when the manifest declares no dependencies.
    pub lockfile: Option<Lockfile>,
    /// Resolution and install warnings in deterministic order.
    pub warnings: Vec<String>,
    /// Locked packages downloaded, verified and extracted in this run.
    pub downloaded: usize,
    /// Locked packages already present in the store.
    pub cached: usize,
    /// Locked packages imported read-only from a pnpm store in this run.
    pub imported_from_pnpm: usize,
    /// Optional packages whose download or extraction failed and were skipped.
    pub optional_skipped: usize,
    /// Whether `korvid.lock` was created or replaced.
    pub lock_written: bool,
}

impl InstallOutcome {
    fn nothing_to_install() -> Self {
        Self {
            lockfile: None,
            warnings: Vec::new(),
            downloaded: 0,
            cached: 0,
            imported_from_pnpm: 0,
            optional_skipped: 0,
            lock_written: false,
        }
    }
}

/// Errors from resolving, downloading, extracting or writing the lockfile.
#[derive(Debug, Error)]
pub enum InstallError {
    #[error("invalid manifest: {message}")]
    Manifest { message: String },
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot parse `{path}`: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("invalid lockfile `{path}`: {message}")]
    Lockfile { path: PathBuf, message: String },
    #[error("dependency resolution failed: {0}")]
    Deps(#[from] DepError),
    #[error("registry setup failed: {message}")]
    Registry { message: String },
    #[error("dependency store error for `{package}`: {message}")]
    Store { package: String, message: String },
    #[error("failed to download `{package}` from `{url}`: {message}")]
    Downloading {
        package: String,
        url: String,
        message: String,
    },
    #[error("cannot write `{path}`: {source}")]
    Writing {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("offline: package `{package}` is not in the dependency store at `{path}`; run `korvid install` online")]
    OfflineMissing { package: String, path: PathBuf },
    #[error("pnpm store at `{path}`: {message}")]
    PnpmStore { path: PathBuf, message: String },
    #[error("cannot import package `{package}` from pnpm store `{path}`: {message}")]
    PnpmImport {
        package: String,
        path: PathBuf,
        message: String,
    },
}

/// Process-environment inputs for pnpm store discovery.
///
/// Production entry points read the environment once; tests and the transport
/// seam pass explicit paths so discovery never depends on ambient variables.
struct PnpmDiscovery {
    env_store: Option<PathBuf>,
    platform: Platform,
    local_app_data: Option<PathBuf>,
    home: Option<PathBuf>,
    xdg_data_home: Option<PathBuf>,
}

impl PnpmDiscovery {
    fn from_process() -> Self {
        Self {
            env_store: env_path("KORVID_PNPM_STORE"),
            platform: Platform::current(),
            local_app_data: env_path("LOCALAPPDATA"),
            home: env_path("HOME").or_else(|| env_path("USERPROFILE")),
            xdg_data_home: env_path("XDG_DATA_HOME"),
        }
    }

    fn without_environment() -> Self {
        Self {
            env_store: None,
            platform: Platform::current(),
            local_app_data: None,
            home: None,
            xdg_data_home: None,
        }
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .map(PathBuf::from)
        .filter(|path| !path.as_os_str().is_empty())
}

struct DiscoveredPnpmStore {
    store: PnpmStore,
    explicit: bool,
}

fn open_pnpm_store(
    project_root: &Path,
    setting: &PnpmStoreSetting,
    env_store: Option<&Path>,
    platform: Platform,
    local_app_data: Option<&Path>,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
) -> Result<Option<DiscoveredPnpmStore>, InstallError> {
    if let PnpmStoreSetting::Path(configured) = setting {
        let configured_path = PathBuf::from(configured);
        let path = if configured_path.is_absolute() {
            configured_path
        } else {
            project_root.join(configured_path)
        };
        let store = PnpmStore::open(&path).map_err(|error| InstallError::PnpmStore {
            path: path.clone(),
            message: error.to_string(),
        })?;
        return Ok(Some(DiscoveredPnpmStore { store, explicit: true }));
    }

    if let Some(env_store) = env_store.filter(|path| !path.as_os_str().is_empty()) {
        let store = PnpmStore::open(env_store).map_err(|error| InstallError::PnpmStore {
            path: env_store.to_path_buf(),
            message: error.to_string(),
        })?;
        return Ok(Some(DiscoveredPnpmStore { store, explicit: true }));
    }

    if !matches!(setting, PnpmStoreSetting::Auto) {
        return Ok(None);
    }

    let mut candidates = Vec::new();
    if let Some(path) = store_dir_from_modules_yaml(project_root) {
        candidates.push(path);
    }
    candidates.extend(default_pnpm_store_candidates(
        platform,
        local_app_data,
        home,
        xdg_data_home,
    ));
    for candidate in candidates {
        if let Ok(store) = PnpmStore::open(&candidate) {
            return Ok(Some(DiscoveredPnpmStore { store, explicit: false }));
        }
    }
    Ok(None)
}

/// Install the project's npm dependencies into the global store and write
/// `korvid.lock`.
pub fn install_project(root: &Path, options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    install_project_with(root, options, PnpmDiscovery::from_process(), || {
        let store = Store::default().map_err(|error| InstallError::Store {
            package: "global store".to_owned(),
            message: error.to_string(),
        })?;
        let transport: Arc<dyn RegistryTransport> = Arc::new(UreqTransport::new());
        Ok((store, transport))
    })
}

/// Test and embedding seam: install against an explicit cache root and
/// registry transport so no real network I/O is required. pnpm discovery uses
/// only the manifest and `node_modules/.modules.yaml`, not ambient environment
/// variables.
pub fn install_project_with_transport(
    root: &Path,
    options: InstallOptions,
    cache_root: &Path,
    transport: Arc<dyn RegistryTransport>,
) -> Result<InstallOutcome, InstallError> {
    install_project_with(root, options, PnpmDiscovery::without_environment(), || {
        Ok((Store::open(cache_root), transport))
    })
}

fn install_project_with<F>(
    root: &Path,
    options: InstallOptions,
    discovery: PnpmDiscovery,
    open_store: F,
) -> Result<InstallOutcome, InstallError>
where
    F: FnOnce() -> Result<(Store, Arc<dyn RegistryTransport>), InstallError>,
{
    let manifest = Manifest::load(root).map_err(map_manifest_error)?;
    let requirements = RootRequirements {
        dependencies: manifest.dependencies.clone(),
        dev_dependencies: manifest.dev.dependencies.clone(),
    };
    if requirements.dependencies.is_empty() && requirements.dev_dependencies.is_empty() {
        return Ok(InstallOutcome::nothing_to_install());
    }

    let pnpm_setting = manifest
        .npm
        .as_ref()
        .map(|npm| npm.pnpm_store.clone())
        .unwrap_or(PnpmStoreSetting::Off);
    let mut pnpm_store = open_pnpm_store(
        root,
        &pnpm_setting,
        discovery.env_store.as_deref(),
        discovery.platform,
        discovery.local_app_data.as_deref(),
        discovery.home.as_deref(),
        discovery.xdg_data_home.as_deref(),
    )?;

    let (lock_path, existing_text, existing_lock) = load_existing_lock(root)?;
    let (store, transport) = open_store()?;
    let registry = Registry::with_transport(
        store.root(),
        manifest.npm_registry(),
        options.offline,
        Arc::clone(&transport),
    )
    .map_err(|error| InstallError::Registry {
        message: error.to_string(),
    })?;
    let target = match &options.target {
        Some(target) => target.clone(),
        None => Target::current().map_err(InstallError::Deps)?,
    };
    let resolution = resolve_dependencies_for_target(&requirements, &registry, existing_lock.as_ref(), &target)
        .map_err(InstallError::Deps)?;

    let mut install_warnings: BTreeMap<String, String> = BTreeMap::new();
    let mut downloaded = 0usize;
    let mut cached = 0usize;
    let mut imported_from_pnpm = 0usize;
    let mut optional_skipped = 0usize;

    for (key, locked) in &resolution.lockfile.packages {
        if !options.all_targets
            && let Some(reason) = locked.platform_mismatch(&target)
        {
            if locked.optional {
                install_warnings.insert(format!("platform:{key}"), optional_skip_warning(key, &target, &reason));
                optional_skipped += 1;
                continue;
            }
            return Err(InstallError::Deps(DepError::UnsupportedPlatform {
                package: key.clone(),
                target: target.triple.clone(),
                reason,
            }));
        }
        if let Ok(integrity) = parse_integrity(&locked.integrity)
            && integrity.algorithm == HashAlgorithm::Sha1
        {
            install_warnings.insert(
                format!("legacy-sha1:{key}"),
                format!("package `{key}` uses a legacy sha1 integrity; prefer sha512"),
            );
        }

        match install_locked_package(key, locked, &store, &transport, options.offline, pnpm_store.as_mut()) {
            Ok(PackageAction::Cached) => cached += 1,
            Ok(PackageAction::Downloaded) => downloaded += 1,
            Ok(PackageAction::ImportedFromPnpm { store_root }) => {
                imported_from_pnpm += 1;
                install_warnings.insert(
                    format!("pnpm-import:{key}"),
                    format!(
                        "package `{key}` was imported from the pnpm store at `{}`: per-file pnpm hashes were verified, but the first import was not checked against the registry tarball",
                        store_root.display()
                    ),
                );
            }
            Err(error) if locked.optional => {
                install_warnings.insert(
                    format!("optional-install:{key}"),
                    format!("optional package `{key}` was skipped: {error}"),
                );
                optional_skipped += 1;
            }
            Err(error) => return Err(error),
        }
    }

    let serialized = resolution.lockfile.to_json_pretty();
    let lock_written = match existing_text.as_deref() {
        Some(existing) if existing == serialized.as_str() => false,
        _ => {
            write_lockfile_atomic(&lock_path, &serialized)?;
            true
        }
    };

    let mut warnings = resolution.warnings;
    if options.all_targets {
        // Every platform branch is selected, so per-target skip warnings from
        // resolution no longer describe what this install did.
        let skipped: Vec<String> = resolution
            .lockfile
            .packages
            .iter()
            .filter_map(|(key, locked)| {
                let reason = locked.platform_mismatch(&target)?;
                locked.optional.then(|| optional_skip_warning(key, &target, &reason))
            })
            .collect();
        warnings.retain(|warning| !skipped.contains(warning));
    }
    for warning in install_warnings.into_values() {
        if !warnings.iter().any(|existing| existing == &warning) {
            warnings.push(warning);
        }
    }

    Ok(InstallOutcome {
        lockfile: Some(resolution.lockfile),
        warnings,
        downloaded,
        cached,
        imported_from_pnpm,
        optional_skipped,
        lock_written,
    })
}

enum PackageAction {
    Cached,
    Downloaded,
    ImportedFromPnpm { store_root: PathBuf },
}

fn install_locked_package(
    key: &str,
    locked: &LockedPackage,
    store: &Store,
    transport: &Arc<dyn RegistryTransport>,
    offline: bool,
    pnpm: Option<&mut DiscoveredPnpmStore>,
) -> Result<PackageAction, InstallError> {
    let exists = store
        .package_exists(key, &locked.integrity)
        .map_err(|error| InstallError::Store {
            package: key.to_owned(),
            message: error.to_string(),
        })?;
    if exists {
        return Ok(PackageAction::Cached);
    }

    if let Some(discovered) = pnpm
        && (discovered.explicit || offline)
    {
        let pnpm_root = discovered.store.root().to_path_buf();
        match discovered
            .store
            .import_package(&locked.name, &locked.version, key, &locked.integrity, store)
        {
            Ok(imported) => {
                return Ok(PackageAction::ImportedFromPnpm {
                    store_root: imported.version_root,
                });
            }
            Err(PnpmError::PackageNotFound { .. }) => {}
            Err(error) => {
                return Err(InstallError::PnpmImport {
                    package: key.to_owned(),
                    path: pnpm_root,
                    message: error.to_string(),
                });
            }
        }
    }

    if offline {
        let path = store
            .package_dir(key, &locked.integrity)
            .map_err(|error| InstallError::Store {
                package: key.to_owned(),
                message: error.to_string(),
            })?;
        return Err(InstallError::OfflineMissing {
            package: key.to_owned(),
            path,
        });
    }

    let response = transport
        .fetch(RegistryRequest {
            url: locked.resolved.clone(),
            headers: Vec::new(),
        })
        .map_err(|error| InstallError::Downloading {
            package: key.to_owned(),
            url: locked.resolved.clone(),
            message: error.to_string(),
        })?;
    if response.status != 200 {
        return Err(InstallError::Downloading {
            package: key.to_owned(),
            url: locked.resolved.clone(),
            message: format!("registry returned HTTP {}", response.status),
        });
    }

    store
        .extract_package(key, &locked.integrity, &response.body)
        .map_err(|error| InstallError::Store {
            package: key.to_owned(),
            message: error.to_string(),
        })?;
    Ok(PackageAction::Downloaded)
}

fn map_manifest_error(error: ManifestError) -> InstallError {
    match error {
        ManifestError::Io { path, source } => InstallError::Read { path, source },
        ManifestError::Parse { path, message } => InstallError::Parse { path, message },
        ManifestError::Invalid(message) => InstallError::Manifest { message },
    }
}

fn load_existing_lock(root: &Path) -> Result<(PathBuf, Option<String>, Option<Lockfile>), InstallError> {
    let path = root.join(LOCKFILE_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((path, None, None)),
        Err(source) => return Err(InstallError::Read { path, source }),
    };
    let lockfile = Lockfile::parse(&text).map_err(|error| InstallError::Lockfile {
        path: path.clone(),
        message: lockfile_error_message(error),
    })?;
    Ok((path, Some(text), Some(lockfile)))
}

fn lockfile_error_message(error: DepError) -> String {
    match error {
        DepError::Lockfile(message) => message,
        other => other.to_string(),
    }
}

fn write_lockfile_atomic(path: &Path, text: &str) -> Result<(), InstallError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let mut attempt = 0u32;
    loop {
        let counter = LOCK_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let file_name = match path.file_name().and_then(|name| name.to_str()) {
            Some(name) => format!(".{name}.tmp-{}-{counter}", process::id()),
            None => format!(".korvid-lock.tmp-{}-{counter}", process::id()),
        };
        let temp_path = parent.join(file_name);
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&temp_path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && attempt < 15 => {
                attempt += 1;
                continue;
            }
            Err(source) => {
                return Err(InstallError::Writing {
                    path: path.to_path_buf(),
                    source,
                });
            }
        };
        let write_result = (|| -> io::Result<()> {
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        drop(file);
        let result = match write_result {
            Ok(()) => fs::rename(&temp_path, path),
            Err(error) => Err(error),
        };
        return match result {
            Ok(()) => Ok(()),
            Err(source) => {
                if fs::remove_file(&temp_path).is_err() {
                    // Best-effort cleanup; the write or rename error is reported.
                }
                Err(InstallError::Writing {
                    path: path.to_path_buf(),
                    source,
                })
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use crate::project::Project;
    use deps::{LockRoot, RegistryResponse, sri_sha1, sri_sha512};
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use serde_json::{Map, json};
    use tar::{Builder, EntryType, Header};

    const BASE_URL: &str = "https://registry.npmjs.org/";

    fn must<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn temp_dir() -> tempfile::TempDir {
        must(tempfile::tempdir(), "create temp dir")
    }

    fn write_manifest(root: &Path, body: &str) {
        must(fs::write(root.join("korvid.toml"), body), "write manifest");
    }

    fn simple_manifest(dependency: &str) -> String {
        format!("[package]\nname = \"demo\"\nentry = \"src/main.js\"\n\n[dependencies]\n{dependency}\n")
    }

    fn tgz(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = Builder::new(&mut encoder);
            for &(path, data) in entries {
                let mut header = Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_entry_type(EntryType::Regular);
                let path_bytes = path.as_bytes();
                if path_bytes.len() >= 100 {
                    panic!("test archive path is too long: {path}");
                }
                let raw = header.as_mut_bytes();
                raw[..path_bytes.len()].copy_from_slice(path_bytes);
                header.set_cksum();
                must(builder.append(&header, data), "append tar entry");
            }
            must(builder.finish(), "finish tar");
        }
        must(encoder.finish(), "finish gzip")
    }

    fn package_tgz(name: &str, version: &str) -> Vec<u8> {
        let package_json = format!("{{\"name\":\"{name}\",\"version\":\"{version}\",\"type\":\"module\"}}");
        let index_js = format!("export const version = \"{version}\";\n");
        tgz(&[
            ("package/package.json", package_json.as_bytes()),
            ("package/index.js", index_js.as_bytes()),
        ])
    }

    fn packument_url(name: &str) -> String {
        format!("{BASE_URL}{}", name.replace('/', "%2F"))
    }

    fn tarball_url(name: &str, version: &str) -> String {
        format!("{BASE_URL}{name}/-/{name}-{version}.tgz")
    }

    fn packument(name: &str, versions: &[(&str, &str, &str)]) -> String {
        let mut version_map = Map::new();
        let mut latest = String::new();
        for &(version, tarball, integrity) in versions {
            version_map.insert(
                version.to_owned(),
                json!({
                    "name": name,
                    "version": version,
                    "dist": {
                        "tarball": tarball,
                        "integrity": integrity,
                    }
                }),
            );
            latest = version.to_owned();
        }
        json!({
            "name": name,
            "dist-tags": { "latest": latest },
            "versions": version_map,
        })
        .to_string()
    }

    enum Reply {
        Response { status: u16, body: Vec<u8> },
        Error(String),
    }

    struct FakeTransport {
        replies: BTreeMap<String, Reply>,
        requests: Mutex<Vec<RegistryRequest>>,
    }

    impl FakeTransport {
        fn new() -> Self {
            Self {
                replies: BTreeMap::new(),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn serve_bytes(mut self, url: &str, body: Vec<u8>) -> Self {
            self.replies
                .insert(url.to_owned(), Reply::Response { status: 200, body });
            self
        }

        fn serve_text(self, url: &str, body: &str) -> Self {
            self.serve_bytes(url, body.as_bytes().to_vec())
        }

        fn serve_status(mut self, url: &str, status: u16) -> Self {
            self.replies.insert(
                url.to_owned(),
                Reply::Response {
                    status,
                    body: Vec::new(),
                },
            );
            self
        }

        fn serve_error(mut self, url: &str, message: &str) -> Self {
            self.replies.insert(url.to_owned(), Reply::Error(message.to_owned()));
            self
        }

        fn requests(&self) -> Vec<RegistryRequest> {
            match self.requests.lock() {
                Ok(requests) => requests.clone(),
                Err(_) => panic!("transport request lock poisoned"),
            }
        }

        fn request_count(&self) -> usize {
            self.requests().len()
        }
    }

    impl RegistryTransport for FakeTransport {
        fn fetch(&self, request: RegistryRequest) -> Result<RegistryResponse, DepError> {
            match self.requests.lock() {
                Ok(mut requests) => requests.push(request.clone()),
                Err(_) => panic!("transport request lock poisoned"),
            }
            match self.replies.get(&request.url) {
                Some(Reply::Response { status, body }) => Ok(RegistryResponse {
                    status: *status,
                    headers: Vec::new(),
                    body: body.clone(),
                }),
                Some(Reply::Error(message)) => Err(DepError::Registry(message.clone())),
                None => Ok(RegistryResponse {
                    status: 404,
                    headers: Vec::new(),
                    body: Vec::new(),
                }),
            }
        }
    }

    fn install(
        root: &Path,
        options: InstallOptions,
        cache: &Path,
        transport: &Arc<FakeTransport>,
    ) -> Result<InstallOutcome, InstallError> {
        install_project_with_transport(root, options, cache, transport.clone())
    }

    fn alpha_transport(tarball: &[u8], integrity: &str) -> (Arc<FakeTransport>, String) {
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, integrity)]),
                )
                .serve_bytes(&tarball_url, tarball.to_vec()),
        );
        (transport, tarball_url)
    }

    #[test]
    fn fresh_install_resolves_downloads_extracts_and_writes_lockfile() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));

        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let (transport, tarball_url) = alpha_transport(&tarball, &integrity);

        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "install should succeed",
        );
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert_eq!(outcome.downloaded, 1);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.imported_from_pnpm, 0);
        assert_eq!(outcome.optional_skipped, 0);
        assert!(outcome.lock_written);
        let lockfile = match &outcome.lockfile {
            Some(lockfile) => lockfile,
            None => panic!("expected a resolved lockfile"),
        };
        let alpha = match lockfile.packages.get("alpha@1.0.0") {
            Some(package) => package,
            None => panic!("alpha@1.0.0 should be locked"),
        };
        assert_eq!(alpha.resolved, tarball_url);
        assert_eq!(alpha.integrity, integrity);
        assert_eq!(
            lockfile.root.dependencies.get("alpha").map(String::as_str),
            Some("^1.0.0")
        );
        let lock_text = must(fs::read_to_string(root.join(LOCKFILE_FILE)), "read lockfile");
        assert_eq!(lock_text, lockfile.to_json_pretty());
        let store = Store::open(&cache);
        assert!(
            must(store.package_exists("alpha@1.0.0", &integrity), "check package"),
            "package should be extracted"
        );
        let package_dir = must(store.package_dir("alpha@1.0.0", &integrity), "package dir");
        assert!(package_dir.join("index.js").is_file());
        let requests = transport.requests();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert_eq!(requests[0].url, packument_url("alpha"));
        assert_eq!(requests[1].url, tarball_url);
        assert!(requests[1].headers.is_empty());
    }

    #[test]
    fn second_install_reuses_lock_and_cached_package_without_requests_or_rewrite() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let (transport, _) = alpha_transport(&tarball, &integrity);
        let first = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "first install",
        );
        assert!(first.lock_written);
        let lock_path = root.join(LOCKFILE_FILE);
        let lock_before = must(fs::read_to_string(&lock_path), "read lock");
        let requests_before = transport.request_count();

        let second = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "second install",
        );
        assert_eq!(second.downloaded, 0);
        assert_eq!(second.cached, 1);
        assert_eq!(second.imported_from_pnpm, 0);
        assert_eq!(second.optional_skipped, 0);
        assert!(!second.lock_written);
        assert!(second.warnings.is_empty(), "{:?}", second.warnings);
        assert_eq!(must(fs::read_to_string(&lock_path), "read lock"), lock_before);
        assert_eq!(
            transport.request_count(),
            requests_before,
            "warm install must not touch the registry"
        );
    }

    #[test]
    fn changed_manifest_re_resolves_and_downloads_the_new_version() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));

        let tarball_v1 = package_tgz("alpha", "1.0.0");
        let integrity_v1 = sri_sha512(&tarball_v1);
        let url_v1 = tarball_url("alpha", "1.0.0");
        let tarball_v2 = package_tgz("alpha", "2.0.0");
        let integrity_v2 = sri_sha512(&tarball_v2);
        let url_v2 = tarball_url("alpha", "2.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument(
                        "alpha",
                        &[("1.0.0", &url_v1, &integrity_v1), ("2.0.0", &url_v2, &integrity_v2)],
                    ),
                )
                .serve_bytes(&url_v1, tarball_v1)
                .serve_bytes(&url_v2, tarball_v2),
        );

        let first = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "first install",
        );
        assert!(first.lock_written);
        assert!(
            first
                .lockfile
                .as_ref()
                .is_some_and(|lock| lock.packages.contains_key("alpha@1.0.0"))
        );

        write_manifest(&root, &simple_manifest("alpha = \"^2.0.0\""));
        let second = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "second install",
        );
        assert_eq!(second.downloaded, 1);
        assert_eq!(second.cached, 0);
        assert!(second.lock_written);
        let lockfile = match &second.lockfile {
            Some(lockfile) => lockfile,
            None => panic!("expected lockfile"),
        };
        assert!(
            lockfile.packages.contains_key("alpha@2.0.0"),
            "{:?}",
            lockfile.packages.keys()
        );
        assert!(!lockfile.packages.contains_key("alpha@1.0.0"));
        let store = Store::open(&cache);
        assert!(must(store.package_exists("alpha@1.0.0", &integrity_v1), "v1 package"));
        assert!(must(store.package_exists("alpha@2.0.0", &integrity_v2), "v2 package"));
    }

    #[test]
    fn offline_warm_cache_succeeds_without_requests() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let (online, _) = alpha_transport(&tarball, &integrity);
        must(
            install(&root, InstallOptions::default(), &cache, &online),
            "online install",
        );

        let offline = Arc::new(FakeTransport::new());
        let outcome = must(
            install(
                &root,
                InstallOptions {
                    offline: true,
                    ..Default::default()
                },
                &cache,
                &offline,
            ),
            "offline install with warm cache",
        );
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 1);
        assert!(!outcome.lock_written);
        assert_eq!(offline.request_count(), 0);
    }

    #[test]
    fn offline_cold_store_errors_naming_package() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let (online, _) = alpha_transport(&tarball, &integrity);
        must(
            install(&root, InstallOptions::default(), &cache, &online),
            "online install",
        );
        let store = Store::open(&cache);
        let package_dir = must(store.package_dir("alpha@1.0.0", &integrity), "package dir");
        must(fs::remove_dir_all(&package_dir), "remove package dir");

        let offline = Arc::new(FakeTransport::new());
        let error = match install(
            &root,
            InstallOptions {
                offline: true,
                ..Default::default()
            },
            &cache,
            &offline,
        ) {
            Ok(_) => panic!("offline install should fail when the package is missing"),
            Err(error) => error,
        };
        match &error {
            InstallError::OfflineMissing { package, path } => {
                assert_eq!(package, "alpha@1.0.0");
                assert!(path.to_string_lossy().contains("alpha"), "{}", path.display());
            }
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("alpha@1.0.0"), "{message}");
        assert!(message.contains("run `korvid install` online"), "{message}");
        assert_eq!(offline.request_count(), 0);
    }

    #[test]
    fn offline_without_metadata_cache_errors_naming_package() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let offline = Arc::new(FakeTransport::new());
        let error = match install(
            &root,
            InstallOptions {
                offline: true,
                ..Default::default()
            },
            &cache,
            &offline,
        ) {
            Ok(_) => panic!("offline install without metadata should fail"),
            Err(error) => error,
        };
        assert!(matches!(&error, InstallError::Deps(_)), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("offline"), "{message}");
        assert!(message.contains("alpha"), "{message}");
        assert_eq!(offline.request_count(), 0);
    }

    #[test]
    fn tarball_integrity_mismatch_fails_without_package_or_lockfile() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let good = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&good);
        let bad = package_tgz("alpha", "1.0.0-bad");
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, &integrity)]),
                )
                .serve_bytes(&tarball_url, bad),
        );

        let error = match install(&root, InstallOptions::default(), &cache, &transport) {
            Ok(outcome) => panic!("install should fail on integrity mismatch: {outcome:?}"),
            Err(error) => error,
        };
        match &error {
            InstallError::Store { package, message } => {
                assert_eq!(package, "alpha@1.0.0");
                assert!(message.contains("integrity mismatch"), "{message}");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        assert!(
            !root.join(LOCKFILE_FILE).exists(),
            "failed install must not write korvid.lock"
        );
        let store = Store::open(&cache);
        assert!(
            !must(store.package_exists("alpha@1.0.0", &integrity), "check package"),
            "failed install must not extract the package"
        );
    }

    #[test]
    fn optional_tarball_failure_warns_and_succeeds() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &simple_manifest("alpha = { version = \"^1.0.0\", optional = true }"),
        );
        let good = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&good);
        let bad = package_tgz("alpha", "1.0.0-bad");
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, &integrity)]),
                )
                .serve_bytes(&tarball_url, bad),
        );

        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "optional failure should not fail install",
        );
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.optional_skipped, 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("alpha@1.0.0"), "{:?}", outcome.warnings);
        assert!(
            outcome.warnings[0].contains("integrity mismatch"),
            "{:?}",
            outcome.warnings
        );
        let lockfile = match &outcome.lockfile {
            Some(lockfile) => lockfile,
            None => panic!("expected lockfile"),
        };
        assert!(
            lockfile
                .packages
                .get("alpha@1.0.0")
                .is_some_and(|package| package.optional)
        );
        assert!(outcome.lock_written);
        assert!(root.join(LOCKFILE_FILE).is_file());
        let store = Store::open(&cache);
        assert!(
            !must(store.package_exists("alpha@1.0.0", &integrity), "check package"),
            "failed optional package must not be extracted"
        );
    }

    #[test]
    fn optional_tarball_http_error_warns_and_succeeds() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &simple_manifest("alpha = { version = \"^1.0.0\", optional = true }"),
        );
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, &integrity)]),
                )
                .serve_status(&tarball_url, 500),
        );

        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "optional HTTP failure should not fail install",
        );
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.optional_skipped, 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("alpha@1.0.0"), "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("HTTP 500"), "{:?}", outcome.warnings);
        let lockfile = match &outcome.lockfile {
            Some(lockfile) => lockfile,
            None => panic!("expected lockfile"),
        };
        assert!(
            lockfile
                .packages
                .get("alpha@1.0.0")
                .is_some_and(|package| package.optional)
        );
        assert!(outcome.lock_written);
        assert!(root.join(LOCKFILE_FILE).is_file());
    }

    #[test]
    fn optional_tarball_transport_error_warns_and_succeeds() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &simple_manifest("alpha = { version = \"^1.0.0\", optional = true }"),
        );
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, &integrity)]),
                )
                .serve_error(&tarball_url, "connection refused"),
        );

        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "optional transport failure should not fail install",
        );
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.optional_skipped, 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("alpha@1.0.0"), "{:?}", outcome.warnings);
        assert!(
            outcome.warnings[0].contains("connection refused"),
            "{:?}",
            outcome.warnings
        );
        assert!(outcome.lockfile.is_some());
    }

    #[test]
    fn optional_missing_in_offline_mode_warns_and_succeeds() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &simple_manifest("alpha = { version = \"^1.0.0\", optional = true }"),
        );
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let (online, _) = alpha_transport(&tarball, &integrity);
        let first = must(
            install(&root, InstallOptions::default(), &cache, &online),
            "online install",
        );
        assert_eq!(first.downloaded, 1);
        assert_eq!(first.optional_skipped, 0);
        let store = Store::open(&cache);
        let package_dir = must(store.package_dir("alpha@1.0.0", &integrity), "package dir");
        must(fs::remove_dir_all(&package_dir), "remove package dir");

        let offline = Arc::new(FakeTransport::new());
        let outcome = must(
            install(
                &root,
                InstallOptions {
                    offline: true,
                    ..Default::default()
                },
                &cache,
                &offline,
            ),
            "optional offline missing package should not fail install",
        );
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.optional_skipped, 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("alpha@1.0.0"), "{:?}", outcome.warnings);
        assert!(
            outcome.warnings[0].contains("run `korvid install` online"),
            "{:?}",
            outcome.warnings
        );
        assert!(!outcome.lock_written);
        assert_eq!(offline.request_count(), 0);
    }

    fn platform_packument(
        name: &str,
        version: &str,
        tarball: &str,
        integrity: &str,
        fields: serde_json::Value,
    ) -> String {
        let mut entry = json!({
            "name": name,
            "version": version,
            "dist": { "tarball": tarball, "integrity": integrity },
        });
        if let (Some(entry), Some(extra)) = (entry.as_object_mut(), fields.as_object()) {
            for (key, value) in extra {
                entry.insert(key.clone(), value.clone());
            }
        }
        json!({
            "name": name,
            "dist-tags": { "latest": version },
            "versions": { version: entry },
        })
        .to_string()
    }

    fn target(triple: &str) -> Target {
        match Target::parse(triple) {
            Ok(target) => target,
            Err(error) => panic!("target `{triple}` should parse: {error}"),
        }
    }

    #[test]
    fn install_target_skips_incompatible_optional_package_and_locks_it() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &simple_manifest("native = { version = \"1.0.0\", optional = true }"),
        );
        let tarball = package_tgz("native", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let tarball_url = tarball_url("native", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("native"),
                    &platform_packument(
                        "native",
                        "1.0.0",
                        &tarball_url,
                        &integrity,
                        json!({"os": ["linux"], "cpu": ["x64"]}),
                    ),
                )
                .serve_bytes(&tarball_url, tarball.clone()),
        );

        let windows = InstallOptions {
            target: Some(target("x86_64-pc-windows-msvc")),
            ..Default::default()
        };
        let outcome = must(
            install(&root, windows, &cache, &transport),
            "windows install should skip the linux optional package",
        );
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.optional_skipped, 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        let warning = &outcome.warnings[0];
        assert!(warning.contains("native@1.0.0"), "{warning}");
        assert!(warning.contains("x86_64-pc-windows-msvc"), "{warning}");
        assert!(warning.contains("skipped"), "{warning}");
        let lockfile = match &outcome.lockfile {
            Some(lockfile) => lockfile,
            None => panic!("expected lockfile"),
        };
        let locked = match lockfile.packages.get("native@1.0.0") {
            Some(package) => package,
            None => panic!("optional platform package should stay locked"),
        };
        assert!(locked.optional);
        assert_eq!(locked.os.as_deref(), Some(&["linux".to_owned()][..]));
        assert_eq!(locked.cpu.as_deref(), Some(&["x64".to_owned()][..]));
        let store = Store::open(&cache);
        assert!(
            !must(store.package_exists("native@1.0.0", &integrity), "check package"),
            "skipped optional package must not be installed"
        );
        assert!(
            transport.requests().iter().all(|request| request.url != tarball_url),
            "skipped optional package must not be downloaded"
        );

        // The same lock selects the package for a compatible target without
        // re-resolving or rewriting the lockfile.
        let requests_before = transport.request_count();
        let lock_text = must(fs::read_to_string(root.join(LOCKFILE_FILE)), "read lockfile");
        let linux = InstallOptions {
            target: Some(target("x86_64-unknown-linux-gnu")),
            ..Default::default()
        };
        let outcome = must(
            install(&root, linux, &cache, &transport),
            "linux install should select the linux package from the existing lock",
        );
        assert_eq!(outcome.downloaded, 1);
        assert_eq!(outcome.optional_skipped, 0);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert!(!outcome.lock_written, "target change must not rewrite the lock");
        assert_eq!(
            transport.request_count(),
            requests_before + 1,
            "only the tarball should be requested"
        );
        assert_eq!(
            must(fs::read_to_string(root.join(LOCKFILE_FILE)), "read lockfile"),
            lock_text
        );
        assert!(must(store.package_exists("native@1.0.0", &integrity), "check package"));
    }

    #[test]
    fn install_required_package_platform_mismatch_errors_naming_target() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("native = \"1.0.0\""));
        let tarball = package_tgz("native", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let tarball_url = tarball_url("native", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("native"),
                    &platform_packument("native", "1.0.0", &tarball_url, &integrity, json!({"os": ["linux"]})),
                )
                .serve_bytes(&tarball_url, tarball.clone()),
        );

        let windows = InstallOptions {
            target: Some(target("x86_64-pc-windows-msvc")),
            ..Default::default()
        };
        let error = match install(&root, windows.clone(), &cache, &transport) {
            Ok(outcome) => panic!("required platform mismatch should fail: {outcome:?}"),
            Err(error) => error,
        };
        match &error {
            InstallError::Deps(DepError::UnsupportedPlatform {
                package,
                target: failed_target,
                reason,
            }) => {
                assert_eq!(package, "native@1.0.0");
                assert_eq!(failed_target, "x86_64-pc-windows-msvc");
                assert!(reason.contains("linux"), "{reason}");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        assert!(
            !root.join(LOCKFILE_FILE).exists(),
            "failed install must not write korvid.lock"
        );

        // The same error applies when a lock resolved for another target is
        // reused without re-resolving.
        let linux = InstallOptions {
            target: Some(target("x86_64-unknown-linux-gnu")),
            ..Default::default()
        };
        let outcome = must(
            install(&root, linux, &cache, &transport),
            "linux install should succeed",
        );
        assert_eq!(outcome.downloaded, 1);
        let requests_before = transport.request_count();
        let error = match install(&root, windows.clone(), &cache, &transport) {
            Ok(outcome) => panic!("required platform mismatch in a reused lock should fail: {outcome:?}"),
            Err(error) => error,
        };
        assert_eq!(transport.request_count(), requests_before);
        match &error {
            InstallError::Deps(DepError::UnsupportedPlatform { package, target, .. }) => {
                assert_eq!(package, "native@1.0.0");
                assert_eq!(target, "x86_64-pc-windows-msvc");
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn install_all_targets_downloads_every_platform_package() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &simple_manifest(
                "native-linux = { version = \"1.0.0\", optional = true }\nnative-win = { version = \"1.0.0\", optional = true }",
            ),
        );
        let linux_tgz = package_tgz("native-linux", "1.0.0");
        let linux_integrity = sri_sha512(&linux_tgz);
        let linux_url = tarball_url("native-linux", "1.0.0");
        let win_tgz = package_tgz("native-win", "1.0.0");
        let win_integrity = sri_sha512(&win_tgz);
        let win_url = tarball_url("native-win", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("native-linux"),
                    &platform_packument(
                        "native-linux",
                        "1.0.0",
                        &linux_url,
                        &linux_integrity,
                        json!({"os": ["linux"]}),
                    ),
                )
                .serve_bytes(&linux_url, linux_tgz)
                .serve_text(
                    &packument_url("native-win"),
                    &platform_packument(
                        "native-win",
                        "1.0.0",
                        &win_url,
                        &win_integrity,
                        json!({"os": ["win32"]}),
                    ),
                )
                .serve_bytes(&win_url, win_tgz),
        );
        let options = InstallOptions {
            target: Some(target("x86_64-pc-windows-msvc")),
            all_targets: true,
            ..Default::default()
        };
        let outcome = must(
            install(&root, options, &cache, &transport),
            "all-targets install should succeed",
        );
        assert_eq!(outcome.downloaded, 2);
        assert_eq!(outcome.optional_skipped, 0);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let store = Store::open(&cache);
        assert!(must(
            store.package_exists("native-linux@1.0.0", &linux_integrity),
            "check linux package"
        ));
        assert!(must(
            store.package_exists("native-win@1.0.0", &win_integrity),
            "check win package"
        ));
    }

    #[test]
    fn no_dependency_manifest_is_a_no_op_and_creates_no_lockfile() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n");
        let transport = Arc::new(FakeTransport::new());
        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "no-deps install",
        );
        assert!(outcome.lockfile.is_none());
        assert!(outcome.warnings.is_empty());
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.imported_from_pnpm, 0);
        assert_eq!(outcome.optional_skipped, 0);
        assert!(!outcome.lock_written);
        assert_eq!(transport.request_count(), 0);
        assert!(!root.join(LOCKFILE_FILE).exists());

        let lock_path = root.join(LOCKFILE_FILE);
        must(fs::write(&lock_path, "sentinel"), "write stale lock");
        let again = must(
            install(
                &root,
                InstallOptions {
                    offline: true,
                    ..Default::default()
                },
                &cache,
                &transport,
            ),
            "no-deps offline install",
        );
        assert!(again.lockfile.is_none());
        assert!(!again.lock_written);
        assert_eq!(transport.request_count(), 0);
        assert_eq!(must(fs::read_to_string(&lock_path), "read stale lock"), "sentinel");
    }

    #[test]
    fn malformed_or_future_lockfile_errors_name_the_path() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let transport = Arc::new(FakeTransport::new());
        let lock_path = root.join(LOCKFILE_FILE);
        must(fs::write(&lock_path, "{"), "write malformed lock");
        let error = match install(&root, InstallOptions::default(), &cache, &transport) {
            Ok(_) => panic!("malformed lock should fail"),
            Err(error) => error,
        };
        assert!(matches!(&error, InstallError::Lockfile { .. }), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("korvid.lock"), "{message}");
        assert_eq!(transport.request_count(), 0);

        let future = "{\n  \"lockfileVersion\": 2,\n  \"root\": {\"dependencies\": {}, \"devDependencies\": {}},\n  \"packages\": {}\n}";
        must(fs::write(&lock_path, future), "write future lock");
        let error = match install(&root, InstallOptions::default(), &cache, &transport) {
            Ok(_) => panic!("future lock should fail"),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("korvid.lock"), "{message}");
        assert!(message.contains("unsupported lockfileVersion 2"), "{message}");
        assert_eq!(transport.request_count(), 0);
    }

    #[test]
    fn tarball_http_error_names_package_and_url() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, &integrity)]),
                )
                .serve_status(&tarball_url, 500),
        );

        let error = match install(&root, InstallOptions::default(), &cache, &transport) {
            Ok(_) => panic!("HTTP 500 tarball should fail"),
            Err(error) => error,
        };
        match &error {
            InstallError::Downloading { package, url, message } => {
                assert_eq!(package, "alpha@1.0.0");
                assert_eq!(url, &tarball_url);
                assert!(message.contains("HTTP 500"), "{message}");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("alpha@1.0.0"), "{message}");
        assert!(message.contains(&tarball_url), "{message}");
        assert!(!root.join(LOCKFILE_FILE).exists());
    }

    #[test]
    fn tarball_transport_error_names_package_and_url() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha512(&tarball);
        let tarball_url = tarball_url("alpha", "1.0.0");
        let transport = Arc::new(
            FakeTransport::new()
                .serve_text(
                    &packument_url("alpha"),
                    &packument("alpha", &[("1.0.0", &tarball_url, &integrity)]),
                )
                .serve_error(&tarball_url, "connection refused"),
        );

        let error = match install(&root, InstallOptions::default(), &cache, &transport) {
            Ok(_) => panic!("transport error should fail"),
            Err(error) => error,
        };
        match &error {
            InstallError::Downloading { package, url, message } => {
                assert_eq!(package, "alpha@1.0.0");
                assert_eq!(url, &tarball_url);
                assert!(message.contains("connection refused"), "{message}");
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn legacy_sha1_integrity_warns_once() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        write_manifest(&root, &simple_manifest("alpha = \"^1.0.0\""));
        let tarball = package_tgz("alpha", "1.0.0");
        let integrity = sri_sha1(&tarball);
        let (transport, _) = alpha_transport(&tarball, &integrity);

        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "legacy sha1 install",
        );
        assert_eq!(outcome.downloaded, 1);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("legacy sha1"), "{:?}", outcome.warnings);
    }

    const DEMO_PACKAGE_JSON: &[u8] =
        b"{\"name\":\"demo\",\"version\":\"1.0.0\",\"type\":\"module\",\"main\":\"index.js\"}\n";
    const DEMO_INDEX_JS: &[u8] = b"export { helper } from \"./lib/helper.js\";\nexport const answer = 42;\n";
    const DEMO_HELPER_JS: &[u8] = b"export const helper = () => \"ok\";\n";
    const DEMO_TOOL_JS: &[u8] = b"#!/usr/bin/env node\nconsole.log(\"tool\");\n";

    fn snapshot_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        snapshot_tree_inner(root, Path::new(""), &mut files);
        files
    }

    fn snapshot_tree_inner(root: &Path, relative: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        let directory = root.join(relative);
        let entries = must(fs::read_dir(&directory), "read tree directory");
        for entry in entries {
            let entry = must(entry, "read tree entry");
            let file_type = must(entry.file_type(), "inspect tree entry");
            let child = relative.join(entry.file_name());
            if file_type.is_dir() {
                snapshot_tree_inner(root, &child, files);
            } else {
                let bytes = must(fs::read(entry.path()), "read tree file");
                let key = child
                    .components()
                    .map(|component| match component {
                        std::path::Component::Normal(part) => part.to_string_lossy().into_owned(),
                        other => panic!("unexpected path component: {other:?}"),
                    })
                    .collect::<Vec<_>>()
                    .join("/");
                files.insert(key, bytes);
            }
        }
    }

    fn write_pnpm_package(store_base: &Path, name: &str, version: &str, files: &[(&str, &[u8], u32)]) {
        let version_root = store_base.join(deps::SUPPORTED_LAYOUT_VERSION);
        must(fs::create_dir_all(version_root.join("index")), "create pnpm index dir");
        must(fs::create_dir_all(version_root.join("files")), "create pnpm files dir");
        let mut entries = Map::new();
        for &(relative, bytes, mode) in files {
            let digest = deps::sha512_hex(bytes);
            let (prefix, rest) = digest.split_at(2);
            let second = if mode & 0o111 != 0 {
                format!("{rest}-exec")
            } else {
                rest.to_owned()
            };
            let content_dir = version_root.join("files").join(prefix);
            must(fs::create_dir_all(&content_dir), "create pnpm content dir");
            must(fs::write(content_dir.join(second), bytes), "write pnpm content file");
            entries.insert(
                relative.to_owned(),
                json!({
                    "integrity": sri_sha512(bytes),
                    "mode": mode,
                    "size": bytes.len(),
                }),
            );
        }
        let identity = deps::sha512_hex(format!("{name}@{version}").as_bytes());
        let (prefix, rest) = identity.split_at(2);
        let index_dir = version_root.join("index").join(prefix);
        must(fs::create_dir_all(&index_dir), "create pnpm index prefix dir");
        let index = json!({
            "name": name,
            "version": version,
            "files": entries,
        });
        let text = must(serde_json::to_string_pretty(&index), "serialize pnpm index");
        must(
            fs::write(index_dir.join(format!("{rest}-fixture.json")), text),
            "write pnpm index",
        );
    }

    fn create_valid_pnpm_store(base: &Path) {
        let version_root = base.join(deps::SUPPORTED_LAYOUT_VERSION);
        must(fs::create_dir_all(version_root.join("index")), "create pnpm index dir");
        must(fs::create_dir_all(version_root.join("files")), "create pnpm files dir");
    }

    fn create_unsupported_pnpm_store(base: &Path) {
        must(fs::create_dir_all(base.join("v9").join("index")), "create v9 index dir");
        must(fs::create_dir_all(base.join("v9").join("files")), "create v9 files dir");
    }

    fn toml_string(value: &str) -> String {
        let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
        format!("\"{escaped}\"")
    }

    fn pnpm_manifest(dependency: &str, setting: &str) -> String {
        format!(
            "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n\n[dependencies]\n{dependency}\n\n[npm]\npnpm_store = {}\n",
            toml_string(setting)
        )
    }

    fn write_matching_lock(root: &Path, name: &str, range: &str, version: &str, integrity: &str) {
        let key = format!("{name}@{version}");
        let lock = Lockfile {
            lockfile_version: deps::LOCKFILE_VERSION,
            root: LockRoot {
                dependencies: BTreeMap::from([(name.to_owned(), range.to_owned())]),
                dev_dependencies: BTreeMap::new(),
            },
            packages: BTreeMap::from([(
                key,
                LockedPackage {
                    name: name.to_owned(),
                    version: version.to_owned(),
                    resolved: tarball_url(name, version),
                    integrity: integrity.to_owned(),
                    dependencies: BTreeMap::new(),
                    dev: false,
                    optional: false,
                    os: None,
                    cpu: None,
                    libc: None,
                },
            )]),
        };
        must(
            fs::write(root.join(LOCKFILE_FILE), lock.to_json_pretty()),
            "write matching lockfile",
        );
    }

    fn assert_pnpm_provenance(cache: &Path, key: &str) {
        let imports_dir = Store::open(cache).store_dir().join("imports");
        let entries = must(fs::read_dir(&imports_dir), "read pnpm import records directory");
        let mut records = Vec::new();
        for entry in entries {
            let entry = must(entry, "read pnpm import record entry");
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
                continue;
            }
            records.push(must(fs::read_to_string(&path), "read pnpm import record"));
        }
        assert!(
            !records.is_empty(),
            "expected a pnpm import provenance record in {}",
            imports_dir.display()
        );
        assert!(
            records
                .iter()
                .any(|text| text.contains(key) && text.contains("storeRoot")),
            "provenance record should name `{key}` and storeRoot: {records:?}"
        );
    }

    #[test]
    fn explicit_pnpm_store_imports_missing_package_without_tarball_download() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        let pnpm_base = dir.path().join("pnpm-store");
        must(fs::create_dir_all(root.join("src")), "create project src");
        must(
            fs::write(
                root.join("src").join("main.js"),
                b"import { answer } from \"demo\";\nconsole.log(answer);\n",
            ),
            "write app entry",
        );
        let files: [(&str, &[u8], u32); 4] = [
            ("package.json", DEMO_PACKAGE_JSON, 420),
            ("index.js", DEMO_INDEX_JS, 420),
            ("lib/helper.js", DEMO_HELPER_JS, 420),
            ("bin/tool.js", DEMO_TOOL_JS, 493),
        ];
        write_pnpm_package(&pnpm_base, "demo", "1.0.0", &files);
        let pnpm_before = snapshot_tree(&pnpm_base);

        let setting_text = pnpm_base.display().to_string();
        write_manifest(&root, &pnpm_manifest("demo = \"^1.0.0\"", &setting_text));
        let integrity = sri_sha512(b"registry tarball for demo@1.0.0");
        write_matching_lock(&root, "demo", "^1.0.0", "1.0.0", &integrity);

        let transport = Arc::new(FakeTransport::new());
        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "explicit pnpm store import",
        );
        assert_eq!(outcome.imported_from_pnpm, 1);
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.optional_skipped, 0);
        assert_eq!(transport.request_count(), 0, "import must not touch the registry");
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        let warning = &outcome.warnings[0];
        assert!(warning.contains("pnpm store"), "{warning}");
        assert!(warning.contains("per-file pnpm hashes"), "{warning}");
        assert!(warning.contains("registry tarball"), "{warning}");

        let store = Store::open(&cache);
        let package_dir = must(
            store.package_dir("demo@1.0.0", &integrity),
            "imported package directory",
        );
        let expected_files = BTreeMap::from([
            ("bin/tool.js".to_owned(), DEMO_TOOL_JS.to_vec()),
            ("index.js".to_owned(), DEMO_INDEX_JS.to_vec()),
            ("lib/helper.js".to_owned(), DEMO_HELPER_JS.to_vec()),
            ("package.json".to_owned(), DEMO_PACKAGE_JSON.to_vec()),
        ]);
        assert_eq!(snapshot_tree(&package_dir), expected_files);
        assert_pnpm_provenance(&cache, "demo@1.0.0");
        assert_eq!(
            snapshot_tree(&pnpm_base),
            pnpm_before,
            "the pnpm store must only ever be read"
        );

        let project = must(
            Project::load_with_store(&root, &store),
            "load project with imported package",
        );
        assert_eq!(
            project.resolved_imports.root.get("demo").map(String::as_str),
            Some("node_modules/.korvid/demo@1.0.0/node_modules/demo/index.js")
        );

        let second = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "second install after pnpm import",
        );
        assert_eq!(second.imported_from_pnpm, 0);
        assert_eq!(second.downloaded, 0);
        assert_eq!(second.cached, 1);
        assert!(!second.lock_written);
        assert!(second.warnings.is_empty(), "{:?}", second.warnings);
        assert_eq!(transport.request_count(), 0);
        assert_eq!(
            snapshot_tree(&pnpm_base),
            pnpm_before,
            "the pnpm store must only ever be read"
        );
    }

    #[test]
    fn auto_pnpm_store_uses_modules_yaml_when_offline() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        let pnpm_base = dir.path().join("pnpm-store");
        write_pnpm_package(
            &pnpm_base,
            "demo",
            "1.0.0",
            &[
                ("package.json", DEMO_PACKAGE_JSON, 420),
                ("index.js", DEMO_INDEX_JS, 420),
                ("lib/helper.js", DEMO_HELPER_JS, 420),
            ],
        );
        must(fs::create_dir_all(root.join("node_modules")), "create node_modules");
        must(
            fs::write(
                root.join("node_modules").join(".modules.yaml"),
                format!("storeDir: {}\n", pnpm_base.display()),
            ),
            "write .modules.yaml",
        );
        write_manifest(&root, &pnpm_manifest("demo = \"^1.0.0\"", "auto"));
        let integrity = sri_sha512(b"registry tarball for demo@1.0.0");
        write_matching_lock(&root, "demo", "^1.0.0", "1.0.0", &integrity);

        let transport = Arc::new(FakeTransport::new());
        let outcome = must(
            install(
                &root,
                InstallOptions {
                    offline: true,
                    ..Default::default()
                },
                &cache,
                &transport,
            ),
            "auto pnpm store offline install",
        );
        assert_eq!(outcome.imported_from_pnpm, 1);
        assert_eq!(outcome.downloaded, 0);
        assert_eq!(outcome.cached, 0);
        assert_eq!(transport.request_count(), 0);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("pnpm store"), "{:?}", outcome.warnings);
        assert_pnpm_provenance(&cache, "demo@1.0.0");

        let bad_dir = temp_dir();
        let bad_root = bad_dir.path().join("project");
        let bad_cache = bad_dir.path().join("home");
        let bad_store = bad_dir.path().join("pnpm-v9");
        create_unsupported_pnpm_store(&bad_store);
        must(
            fs::create_dir_all(bad_root.join("node_modules")),
            "create bad node_modules",
        );
        must(
            fs::write(
                bad_root.join("node_modules").join(".modules.yaml"),
                format!("storeDir: {}\n", bad_store.display()),
            ),
            "write unsupported .modules.yaml",
        );
        write_manifest(&bad_root, &pnpm_manifest("demo = \"^1.0.0\"", "auto"));
        let bad_integrity = sri_sha512(b"registry tarball for demo@1.0.0");
        write_matching_lock(&bad_root, "demo", "^1.0.0", "1.0.0", &bad_integrity);
        let bad_transport = Arc::new(FakeTransport::new());
        let error = match install(
            &bad_root,
            InstallOptions {
                offline: true,
                ..Default::default()
            },
            &bad_cache,
            &bad_transport,
        ) {
            Ok(outcome) => panic!("offline install without a valid pnpm store should fail: {outcome:?}"),
            Err(error) => error,
        };
        assert!(matches!(&error, InstallError::OfflineMissing { .. }), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("korvid install"), "{message}");
        assert_eq!(bad_transport.request_count(), 0);
    }

    #[test]
    fn explicit_invalid_pnpm_store_path_is_an_error() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        must(fs::create_dir_all(&root), "create project");
        let invalid_store = dir.path().join("pnpm-v9");
        create_unsupported_pnpm_store(&invalid_store);
        write_manifest(
            &root,
            &pnpm_manifest("demo = \"^1.0.0\"", &invalid_store.display().to_string()),
        );
        let integrity = sri_sha512(b"registry tarball for demo@1.0.0");
        write_matching_lock(&root, "demo", "^1.0.0", "1.0.0", &integrity);
        let transport = Arc::new(FakeTransport::new());
        let error = match install(
            &root,
            InstallOptions {
                offline: true,
                ..Default::default()
            },
            &cache,
            &transport,
        ) {
            Ok(outcome) => panic!("invalid explicit pnpm store should fail: {outcome:?}"),
            Err(error) => error,
        };
        assert!(matches!(&error, InstallError::PnpmStore { .. }), "{error:?}");
        let message = error.to_string();
        assert!(message.contains(&invalid_store.display().to_string()), "{message}");
        assert!(message.contains("unsupported"), "{message}");
        assert!(message.contains("v9"), "{message}");
        assert_eq!(transport.request_count(), 0);

        let missing_store = dir.path().join("missing-store");
        write_manifest(
            &root,
            &pnpm_manifest("demo = \"^1.0.0\"", &missing_store.display().to_string()),
        );
        let error = match install(
            &root,
            InstallOptions {
                offline: true,
                ..Default::default()
            },
            &cache,
            &transport,
        ) {
            Ok(outcome) => panic!("missing explicit pnpm store should fail: {outcome:?}"),
            Err(error) => error,
        };
        assert!(matches!(&error, InstallError::PnpmStore { .. }), "{error:?}");
        let message = error.to_string();
        assert!(message.contains(&missing_store.display().to_string()), "{message}");
        assert!(message.contains("does not exist"), "{message}");
        assert_eq!(transport.request_count(), 0);
    }

    #[test]
    fn explicit_pnpm_store_online_falls_back_to_download_when_package_absent() {
        let dir = temp_dir();
        let root = dir.path().join("project");
        let cache = dir.path().join("home");
        let pnpm_base = dir.path().join("pnpm-store");
        write_pnpm_package(
            &pnpm_base,
            "other",
            "1.0.0",
            &[
                ("package.json", b"{\"name\":\"other\",\"version\":\"1.0.0\"}\n", 420),
                ("index.js", b"export const other = true;\n", 420),
            ],
        );
        must(fs::create_dir_all(&root), "create project");
        write_manifest(
            &root,
            &pnpm_manifest("demo = \"^1.0.0\"", &pnpm_base.display().to_string()),
        );
        let tarball = package_tgz("demo", "1.0.0");
        let integrity = sri_sha512(&tarball);
        write_matching_lock(&root, "demo", "^1.0.0", "1.0.0", &integrity);
        let tarball_url = tarball_url("demo", "1.0.0");
        let transport = Arc::new(FakeTransport::new().serve_bytes(&tarball_url, tarball));

        let outcome = must(
            install(&root, InstallOptions::default(), &cache, &transport),
            "online fallback to tarball download",
        );
        assert_eq!(outcome.imported_from_pnpm, 0);
        assert_eq!(outcome.downloaded, 1);
        assert_eq!(outcome.cached, 0);
        assert_eq!(outcome.optional_skipped, 0);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let requests = transport.requests();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert_eq!(requests[0].url, tarball_url);
        let store = Store::open(&cache);
        assert!(
            must(store.package_exists("demo@1.0.0", &integrity), "downloaded package"),
            "registry fallback should extract the tarball"
        );
    }

    #[test]
    fn open_pnpm_store_discovers_in_order_and_errors_for_explicit_paths() {
        let dir = temp_dir();
        let project = dir.path().join("project");
        must(fs::create_dir_all(&project), "create project root");
        let manifest_store = dir.path().join("manifest-store");
        let env_store = dir.path().join("env-store");
        let yaml_store = dir.path().join("yaml-store");
        let local_app_data = dir.path().join("local-app-data");
        let default_store = local_app_data.join("pnpm").join("store");
        create_valid_pnpm_store(&manifest_store);
        create_valid_pnpm_store(&env_store);
        create_valid_pnpm_store(&yaml_store);
        create_valid_pnpm_store(&default_store);
        let unsupported_store = dir.path().join("v9-store");
        create_unsupported_pnpm_store(&unsupported_store);
        let version_dir = deps::SUPPORTED_LAYOUT_VERSION;

        let setting_path = PnpmStoreSetting::Path(manifest_store.display().to_string());
        let found = match must(
            open_pnpm_store(
                &project,
                &setting_path,
                Some(&env_store),
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "manifest explicit store",
        ) {
            Some(found) => found,
            None => panic!("manifest explicit pnpm store should be discovered"),
        };
        assert!(found.explicit);
        assert_eq!(found.store.root(), manifest_store.join(version_dir).as_path());

        must(fs::create_dir_all(project.join("node_modules")), "create node_modules");
        let modules_yaml = project.join("node_modules").join(".modules.yaml");
        must(
            fs::write(&modules_yaml, format!("storeDir: {}\n", yaml_store.display())),
            "write .modules.yaml",
        );

        let found = match must(
            open_pnpm_store(
                &project,
                &PnpmStoreSetting::Off,
                Some(&env_store),
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "env store with Off",
        ) {
            Some(found) => found,
            None => panic!("env pnpm store should override Off"),
        };
        assert!(found.explicit);
        assert_eq!(found.store.root(), env_store.join(version_dir).as_path());

        match must(
            open_pnpm_store(
                &project,
                &PnpmStoreSetting::Auto,
                Some(&env_store),
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "env store with Auto",
        ) {
            Some(found) => {
                assert!(found.explicit);
                assert_eq!(found.store.root(), env_store.join(version_dir).as_path());
            }
            None => panic!("env pnpm store should override Auto discovery"),
        }

        match must(
            open_pnpm_store(
                &project,
                &PnpmStoreSetting::Off,
                None,
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "Off discovery",
        ) {
            None => {}
            Some(found) => panic!(
                "Off should not discover a pnpm store at {}",
                found.store.root().display()
            ),
        }

        let found = match must(
            open_pnpm_store(
                &project,
                &PnpmStoreSetting::Auto,
                None,
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "Auto yaml discovery",
        ) {
            Some(found) => found,
            None => panic!("Auto should discover the .modules.yaml store"),
        };
        assert!(!found.explicit);
        assert_eq!(found.store.root(), yaml_store.join(version_dir).as_path());

        must(
            fs::write(&modules_yaml, format!("storeDir: {}\n", unsupported_store.display())),
            "write unsupported .modules.yaml",
        );
        let found = match must(
            open_pnpm_store(
                &project,
                &PnpmStoreSetting::Auto,
                None,
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "Auto fallback to platform default",
        ) {
            Some(found) => found,
            None => panic!("Auto should fall back to the platform default store"),
        };
        assert!(!found.explicit);
        assert_eq!(found.store.root(), default_store.join(version_dir).as_path());

        must(fs::remove_file(&modules_yaml), "remove .modules.yaml");
        let found = match must(
            open_pnpm_store(
                &project,
                &PnpmStoreSetting::Auto,
                None,
                Platform::Windows,
                Some(&local_app_data),
                None,
                None,
            ),
            "Auto platform default discovery",
        ) {
            Some(found) => found,
            None => panic!("Auto should discover the platform default store"),
        };
        assert!(!found.explicit);
        assert_eq!(found.store.root(), default_store.join(version_dir).as_path());

        let project_invalid = dir.path().join("project-invalid");
        must(
            fs::create_dir_all(project_invalid.join("node_modules")),
            "create invalid project node_modules",
        );
        must(
            fs::write(
                project_invalid.join("node_modules").join(".modules.yaml"),
                format!("storeDir: {}\n", unsupported_store.display()),
            ),
            "write invalid .modules.yaml",
        );
        let invalid_local = dir.path().join("invalid-local");
        create_unsupported_pnpm_store(&invalid_local.join("pnpm").join("store"));
        match must(
            open_pnpm_store(
                &project_invalid,
                &PnpmStoreSetting::Auto,
                None,
                Platform::Windows,
                Some(&invalid_local),
                None,
                None,
            ),
            "Auto ignores unknown layouts",
        ) {
            None => {}
            Some(found) => panic!(
                "unknown pnpm layouts should be ignored, got {}",
                found.store.root().display()
            ),
        }

        let invalid = match open_pnpm_store(
            &project,
            &PnpmStoreSetting::Path(unsupported_store.display().to_string()),
            None,
            Platform::Windows,
            None,
            None,
            None,
        ) {
            Ok(_) => panic!("explicit unsupported pnpm store should fail"),
            Err(error) => error,
        };
        assert!(matches!(&invalid, InstallError::PnpmStore { .. }), "{invalid:?}");
        let invalid_message = invalid.to_string();
        assert!(
            invalid_message.contains(&unsupported_store.display().to_string()),
            "{invalid_message}"
        );
        assert!(invalid_message.contains("v9"), "{invalid_message}");

        let missing_store = dir.path().join("missing-store");
        let missing = match open_pnpm_store(
            &project,
            &PnpmStoreSetting::Path(missing_store.display().to_string()),
            Some(&env_store),
            Platform::Windows,
            None,
            None,
            None,
        ) {
            Ok(_) => panic!("explicit missing pnpm store should fail without env fallback"),
            Err(error) => error,
        };
        assert!(matches!(&missing, InstallError::PnpmStore { .. }), "{missing:?}");
        let missing_message = missing.to_string();
        assert!(
            missing_message.contains(&missing_store.display().to_string()),
            "{missing_message}"
        );
        assert!(missing_message.contains("does not exist"), "{missing_message}");

        let invalid_env = match open_pnpm_store(
            &project,
            &PnpmStoreSetting::Off,
            Some(&unsupported_store),
            Platform::Windows,
            None,
            None,
            None,
        ) {
            Ok(_) => panic!("invalid KORVID_PNPM_STORE should fail"),
            Err(error) => error,
        };
        assert!(
            matches!(&invalid_env, InstallError::PnpmStore { .. }),
            "{invalid_env:?}"
        );
        assert!(invalid_env.to_string().contains("v9"), "{invalid_env}");
    }
}
