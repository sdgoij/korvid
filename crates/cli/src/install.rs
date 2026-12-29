//! `korvid install`: resolve dependencies, populate the global store and write
//! `korvid.lock` (ADR 026, docs/dependencies.md).
//!
//! Install writes the lockfile and store only; resolving package imports into
//! builds and the runtime is a later layer.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use deps::{
    DepError, HashAlgorithm, LockedPackage, Lockfile, Registry, RegistryRequest, RegistryTransport, RootRequirements,
    Store, UreqTransport, parse_integrity, resolve_dependencies,
};
use thiserror::Error;

use crate::manifest::{Manifest, ManifestError};

/// The lockfile name at the project root.
pub const LOCKFILE_FILE: &str = "korvid.lock";

static LOCK_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Options for `korvid install`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InstallOptions {
    /// Use only cached registry metadata and the local store; never fetch.
    pub offline: bool,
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
}

/// Install the project's npm dependencies into the global store and write
/// `korvid.lock`.
pub fn install_project(root: &Path, options: InstallOptions) -> Result<InstallOutcome, InstallError> {
    install_project_with(root, options, || {
        let store = Store::default().map_err(|error| InstallError::Store {
            package: "global store".to_owned(),
            message: error.to_string(),
        })?;
        let transport: Arc<dyn RegistryTransport> = Arc::new(UreqTransport::new());
        Ok((store, transport))
    })
}

/// Test and embedding seam: install against an explicit cache root and
/// registry transport so no real network I/O is required.
pub fn install_project_with_transport(
    root: &Path,
    options: InstallOptions,
    cache_root: &Path,
    transport: Arc<dyn RegistryTransport>,
) -> Result<InstallOutcome, InstallError> {
    install_project_with(root, options, || Ok((Store::open(cache_root), transport)))
}

fn install_project_with<F>(root: &Path, options: InstallOptions, open_store: F) -> Result<InstallOutcome, InstallError>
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
    let resolution =
        resolve_dependencies(&requirements, &registry, existing_lock.as_ref()).map_err(InstallError::Deps)?;

    let mut install_warnings: BTreeMap<String, String> = BTreeMap::new();
    let mut downloaded = 0usize;
    let mut cached = 0usize;
    let mut optional_skipped = 0usize;

    for (key, locked) in &resolution.lockfile.packages {
        if let Ok(integrity) = parse_integrity(&locked.integrity)
            && integrity.algorithm == HashAlgorithm::Sha1
        {
            install_warnings.insert(
                format!("legacy-sha1:{key}"),
                format!("package `{key}` uses a legacy sha1 integrity; prefer sha512"),
            );
        }

        match install_locked_package(key, locked, &store, &transport, options.offline) {
            Ok(PackageAction::Cached) => cached += 1,
            Ok(PackageAction::Downloaded) => downloaded += 1,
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
        optional_skipped,
        lock_written,
    })
}

enum PackageAction {
    Cached,
    Downloaded,
}

fn install_locked_package(
    key: &str,
    locked: &LockedPackage,
    store: &Store,
    transport: &Arc<dyn RegistryTransport>,
    offline: bool,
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

    use deps::{RegistryResponse, sri_sha1, sri_sha512};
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
            install(&root, InstallOptions { offline: true }, &cache, &offline),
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
        let error = match install(&root, InstallOptions { offline: true }, &cache, &offline) {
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
        let error = match install(&root, InstallOptions { offline: true }, &cache, &offline) {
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
            install(&root, InstallOptions { offline: true }, &cache, &offline),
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
        assert_eq!(outcome.optional_skipped, 0);
        assert!(!outcome.lock_written);
        assert_eq!(transport.request_count(), 0);
        assert!(!root.join(LOCKFILE_FILE).exists());

        let lock_path = root.join(LOCKFILE_FILE);
        must(fs::write(&lock_path, "sentinel"), "write stale lock");
        let again = must(
            install(&root, InstallOptions { offline: true }, &cache, &transport),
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
}
