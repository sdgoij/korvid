//! Cargo-like global dependency store: content-addressed tarballs and immutable
//! extracted package trees (docs/dependencies.md).
//!
//! Layout under the cache root (`KORVID_HOME` or the platform cache directory):
//!
//! ```text
//! store/v1/blobs/<algorithm>/<hex>      # verified tarballs
//! store/v1/packages/<escaped-key>/<hash> # immutable extracted package tree
//! store/v1/imports/<key>-<tree-hash>.json # pnpm import provenance records
//! store/v1/tmp/                          # atomic staging
//! ```
//!
//! Extraction only accepts regular files and directories under the npm
//! `package/` root, rejects traversal and platform-specific path forms, and
//! stages into `tmp` before an atomic rename into the package directory.

use std::collections::HashSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use tar::Archive;

use crate::DepError;
use crate::integrity::{HashAlgorithm, Integrity, hash_hex, verify_bytes};

const STORE_VERSION: &str = "v1";

/// Host platform family used for the default cache directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    MacOs,
    Linux,
}

impl Platform {
    /// The platform this binary was compiled for.
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Linux
        }
    }
}

/// Resolve the cache root from an optional `KORVID_HOME` and platform inputs.
///
/// The inputs are explicit so tests do not mutate process environment
/// variables.
pub fn resolve_cache_root(
    korvid_home: Option<&Path>,
    platform: Platform,
    local_app_data: Option<&Path>,
    xdg_cache_home: Option<&Path>,
    home: Option<&Path>,
) -> Result<PathBuf, DepError> {
    if let Some(root) = korvid_home.filter(|path| !path.as_os_str().is_empty()) {
        return Ok(root.to_path_buf());
    }
    match platform {
        Platform::Windows => {
            let base = local_app_data
                .filter(|path| !path.as_os_str().is_empty())
                .ok_or_else(|| {
                    DepError::Store("LOCALAPPDATA is not set; set KORVID_HOME to choose a cache directory".to_owned())
                })?;
            Ok(base.join("korvid"))
        }
        Platform::MacOs => {
            let base = home.filter(|path| !path.as_os_str().is_empty()).ok_or_else(|| {
                DepError::Store("HOME is not set; set KORVID_HOME to choose a cache directory".to_owned())
            })?;
            Ok(base.join("Library").join("Caches").join("korvid"))
        }
        Platform::Linux => {
            if let Some(xdg) = xdg_cache_home.filter(|path| !path.as_os_str().is_empty()) {
                return Ok(xdg.join("korvid"));
            }
            let base = home.filter(|path| !path.as_os_str().is_empty()).ok_or_else(|| {
                DepError::Store(
                    "neither XDG_CACHE_HOME nor HOME is set; set KORVID_HOME to choose a cache directory".to_owned(),
                )
            })?;
            Ok(base.join(".cache").join("korvid"))
        }
    }
}

/// The default cache root from `KORVID_HOME` or the platform environment.
pub fn default_cache_root() -> Result<PathBuf, DepError> {
    let korvid_home = env::var_os("KORVID_HOME").map(PathBuf::from);
    let local_app_data = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let xdg_cache_home = env::var_os("XDG_CACHE_HOME").map(PathBuf::from);
    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("USERPROFILE").map(PathBuf::from));
    resolve_cache_root(
        korvid_home.as_deref(),
        Platform::current(),
        local_app_data.as_deref(),
        xdg_cache_home.as_deref(),
        home.as_deref(),
    )
}

/// A verified tarball stored in the content-addressed blob cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBlob {
    pub path: PathBuf,
    pub algorithm: HashAlgorithm,
    pub digest_hex: String,
    pub legacy_sha1: bool,
    pub reused: bool,
}

/// Handle to a Korvid dependency store rooted at the cache directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Open a store at an explicit cache root.
    pub fn open(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Open the store at the default cache root.
    ///
    /// Resolution can fail when the platform cache variable is unset, so this
    /// cannot implement the infallible `Default` trait.
    #[allow(clippy::should_implement_trait)]
    pub fn default() -> Result<Self, DepError> {
        Ok(Self::open(default_cache_root()?))
    }

    /// The cache root (`KORVID_HOME` equivalent).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `store/v1/`.
    pub fn store_dir(&self) -> PathBuf {
        self.root.join("store").join(STORE_VERSION)
    }

    /// `store/v1/blobs/`.
    pub fn blobs_dir(&self) -> PathBuf {
        self.store_dir().join("blobs")
    }

    /// `store/v1/packages/`.
    pub fn packages_dir(&self) -> PathBuf {
        self.store_dir().join("packages")
    }

    /// `store/v1/tmp/`.
    pub fn tmp_dir(&self) -> PathBuf {
        self.store_dir().join("tmp")
    }

    /// Path of the verified tarball blob for a parsed integrity.
    pub fn blob_path(&self, integrity: &Integrity) -> PathBuf {
        self.blob_path_for(integrity.algorithm, integrity.digest_hex())
    }

    /// Path of a blob for an explicit algorithm and lowercase digest hex.
    pub fn blob_path_for(&self, algorithm: HashAlgorithm, digest_hex: &str) -> PathBuf {
        self.blobs_dir().join(algorithm.as_str()).join(digest_hex)
    }

    /// Path of the extracted package tree for a package key and integrity.
    pub fn package_dir(&self, key: &str, integrity_text: &str) -> Result<PathBuf, DepError> {
        let integrity = Integrity::parse(integrity_text)?;
        let escaped = escape_package_key(key)?;
        Ok(self.packages_dir().join(escaped).join(integrity.digest_hex()))
    }

    /// Whether the extracted package tree already exists.
    pub fn package_exists(&self, key: &str, integrity_text: &str) -> Result<bool, DepError> {
        Ok(self.package_dir(key, integrity_text)?.is_dir())
    }

    /// Verify `bytes` against `integrity_text` and store the tarball atomically.
    ///
    /// An existing blob is verified before reuse; a corrupt blob is reported
    /// and left untouched rather than overwritten.
    pub fn store_tarball(&self, integrity_text: &str, bytes: &[u8]) -> Result<StoredBlob, DepError> {
        let verified = verify_bytes(bytes, integrity_text)?;
        let blob_path = self.blob_path_for(verified.algorithm, &verified.digest_hex);
        match fs::symlink_metadata(&blob_path) {
            Ok(metadata) => {
                if !metadata.is_file() {
                    return Err(DepError::Store(format!(
                        "blob path `{}` exists but is not a regular file",
                        blob_path.display()
                    )));
                }
                let existing = fs::read(&blob_path).map_err(|error| {
                    DepError::Store(format!(
                        "failed to read existing blob `{}`: {error}",
                        blob_path.display()
                    ))
                })?;
                let actual_hex = hash_hex(verified.algorithm, &existing);
                if actual_hex != verified.digest_hex {
                    return Err(DepError::Store(format!(
                        "existing blob `{}` is corrupt: expected {} {}, found {}; remove it and reinstall",
                        blob_path.display(),
                        verified.algorithm.as_str(),
                        verified.digest_hex,
                        actual_hex
                    )));
                }
                Ok(StoredBlob {
                    path: blob_path,
                    algorithm: verified.algorithm,
                    digest_hex: verified.digest_hex,
                    legacy_sha1: verified.legacy_sha1,
                    reused: true,
                })
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                self.write_blob_atomic(&blob_path, bytes)?;
                Ok(StoredBlob {
                    path: blob_path,
                    algorithm: verified.algorithm,
                    digest_hex: verified.digest_hex,
                    legacy_sha1: verified.legacy_sha1,
                    reused: false,
                })
            }
            Err(error) => Err(DepError::Store(format!(
                "failed to inspect blob `{}`: {error}",
                blob_path.display()
            ))),
        }
    }

    /// Store and extract a package tarball into its immutable package directory.
    ///
    /// The archive is staged under `store/v1/tmp/` and atomically renamed into
    /// `store/v1/packages/<escaped-key>/<hash>`. If the package directory
    /// already exists it is treated as cached.
    pub fn extract_package(&self, key: &str, integrity_text: &str, tarball_bytes: &[u8]) -> Result<PathBuf, DepError> {
        let escaped_key = escape_package_key(key)?;
        let stored = self.store_tarball(integrity_text, tarball_bytes)?;
        let final_dir = self.packages_dir().join(escaped_key).join(&stored.digest_hex);
        if final_dir.is_dir() {
            return Ok(final_dir);
        }
        if final_dir.exists() {
            return Err(DepError::Store(format!(
                "package cache path `{}` exists but is not a directory",
                final_dir.display()
            )));
        }
        let parent = final_dir.parent().ok_or_else(|| {
            DepError::Store(format!(
                "package path `{}` has no parent directory",
                final_dir.display()
            ))
        })?;
        fs::create_dir_all(parent).map_err(|error| {
            DepError::Store(format!(
                "failed to create package directory `{}`: {error}",
                parent.display()
            ))
        })?;
        let staging = self.create_tmp_dir("extract")?;
        if let Err(error) = extract_archive(&staging, tarball_bytes, key) {
            remove_dir_best_effort(&staging);
            return Err(error);
        }
        match fs::rename(&staging, &final_dir) {
            Ok(()) => Ok(final_dir),
            Err(error) => {
                remove_dir_best_effort(&staging);
                if final_dir.is_dir() {
                    // Another install populated the same immutable package.
                    Ok(final_dir)
                } else {
                    Err(DepError::Store(format!(
                        "failed to move extracted package `{key}` into `{}`: {error}",
                        final_dir.display()
                    )))
                }
            }
        }
    }

    /// Install an already-extracted package tree into the immutable package
    /// directory for `key`/`integrity`.
    ///
    /// `populate` writes files into a fresh staging directory; on success the
    /// directory is renamed into place. If the package directory already exists
    /// it is reused without calling `populate`. Staging is cleaned up on error.
    pub fn import_extracted_package<F>(&self, key: &str, integrity_text: &str, populate: F) -> Result<PathBuf, DepError>
    where
        F: FnOnce(&Path) -> Result<(), DepError>,
    {
        let escaped_key = escape_package_key(key)?;
        let integrity = Integrity::parse(integrity_text)?;
        let final_dir = self.packages_dir().join(escaped_key).join(integrity.digest_hex());
        if final_dir.is_dir() {
            return Ok(final_dir);
        }
        if final_dir.exists() {
            return Err(DepError::Store(format!(
                "package cache path `{}` exists but is not a directory",
                final_dir.display()
            )));
        }
        let parent = final_dir.parent().ok_or_else(|| {
            DepError::Store(format!(
                "package path `{}` has no parent directory",
                final_dir.display()
            ))
        })?;
        fs::create_dir_all(parent).map_err(|error| {
            DepError::Store(format!(
                "failed to create package directory `{}`: {error}",
                parent.display()
            ))
        })?;
        let staging = self.create_tmp_dir("import")?;
        if let Err(error) = populate(&staging) {
            remove_dir_best_effort(&staging);
            return Err(error);
        }
        match fs::rename(&staging, &final_dir) {
            Ok(()) => Ok(final_dir),
            Err(error) => {
                remove_dir_best_effort(&staging);
                if final_dir.is_dir() {
                    // Another install populated the same immutable package.
                    Ok(final_dir)
                } else {
                    Err(DepError::Store(format!(
                        "failed to move imported package `{key}` into `{}`: {error}",
                        final_dir.display()
                    )))
                }
            }
        }
    }

    /// Path of the provenance record written for a package imported from a
    /// pnpm store.
    ///
    /// Records live under `store/v1/imports/` rather than `packages/` so
    /// package file walking never sees them.
    pub fn pnpm_import_record_path(&self, key: &str, tree_digest_hex: &str) -> Result<PathBuf, DepError> {
        if tree_digest_hex.is_empty() || !tree_digest_hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(DepError::Store(format!(
                "invalid tree digest `{tree_digest_hex}`: expected non-empty hexadecimal"
            )));
        }
        let escaped = escape_package_key(key)?;
        Ok(self
            .store_dir()
            .join("imports")
            .join(format!("{escaped}-{tree_digest_hex}.json")))
    }

    fn write_blob_atomic(&self, destination: &Path, bytes: &[u8]) -> Result<(), DepError> {
        let parent = destination
            .parent()
            .ok_or_else(|| DepError::Store(format!("blob path `{}` has no parent directory", destination.display())))?;
        fs::create_dir_all(parent).map_err(|error| {
            DepError::Store(format!(
                "failed to create blob directory `{}`: {error}",
                parent.display()
            ))
        })?;
        let tmp_dir = self.tmp_dir();
        fs::create_dir_all(&tmp_dir).map_err(|error| {
            DepError::Store(format!(
                "failed to create staging directory `{}`: {error}",
                tmp_dir.display()
            ))
        })?;
        for _ in 0..8 {
            let candidate = tmp_dir.join(unique_name("blob"));
            match OpenOptions::new().write(true).create_new(true).open(&candidate) {
                Ok(mut file) => {
                    let write_result = file.write_all(bytes).and_then(|()| file.flush());
                    drop(file);
                    if let Err(error) = write_result {
                        remove_file_best_effort(&candidate);
                        return Err(DepError::Store(format!(
                            "failed to write temporary blob `{}`: {error}",
                            candidate.display()
                        )));
                    }
                    match fs::rename(&candidate, destination) {
                        Ok(()) => return Ok(()),
                        Err(error) => {
                            remove_file_best_effort(&candidate);
                            if destination.is_file() {
                                // A concurrent install created the same
                                // content-addressed blob between our check and
                                // the rename.
                                return Ok(());
                            }
                            return Err(DepError::Store(format!(
                                "failed to move temporary blob `{}` into place at `{}`: {error}",
                                candidate.display(),
                                destination.display()
                            )));
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(DepError::Store(format!(
                        "failed to create temporary blob in `{}`: {error}",
                        tmp_dir.display()
                    )));
                }
            }
        }
        Err(DepError::Store(format!(
            "could not allocate a unique temporary blob in `{}`",
            tmp_dir.display()
        )))
    }

    fn create_tmp_dir(&self, label: &str) -> Result<PathBuf, DepError> {
        let tmp_dir = self.tmp_dir();
        fs::create_dir_all(&tmp_dir).map_err(|error| {
            DepError::Store(format!(
                "failed to create staging directory `{}`: {error}",
                tmp_dir.display()
            ))
        })?;
        for _ in 0..8 {
            let candidate = tmp_dir.join(unique_name(label));
            match fs::create_dir(&candidate) {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    return Err(DepError::Store(format!(
                        "failed to create staging directory in `{}`: {error}",
                        tmp_dir.display()
                    )));
                }
            }
        }
        Err(DepError::Store(format!(
            "could not allocate a unique staging directory in `{}`",
            tmp_dir.display()
        )))
    }
}

/// Escape a package-instance key into one safe directory component.
///
/// ASCII alphanumerics and `-`, `_`, `@`, `+` are kept; every other byte
/// (including `/`, `.`, `\`, `:`, `%` and non-ASCII bytes) is percent-encoded
/// with uppercase hex. The result has no separators, dots or `..` segments and
/// is deterministic and reversible.
pub fn escape_package_key(key: &str) -> Result<String, DepError> {
    if key.is_empty() {
        return Err(DepError::PackageKey("package key must not be empty".to_owned()));
    }
    let mut escaped = String::with_capacity(key.len() + 8);
    for byte in key.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'@' | b'+') {
            escaped.push(char::from(byte));
        } else {
            escaped.push('%');
            escaped.push(hex_digit(byte >> 4));
            escaped.push(hex_digit(byte & 0x0f));
        }
    }
    Ok(escaped)
}

fn hex_digit(nibble: u8) -> char {
    match nibble {
        0..=9 => char::from(b'0' + nibble),
        _ => char::from(b'A' + (nibble - 10)),
    }
}

fn unique_name(label: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    format!("{label}-{}-{count}-{nanos}", process::id())
}

fn remove_file_best_effort(path: &Path) {
    // Cleanup is best-effort: surface the original error rather than masking it.
    let _ = fs::remove_file(path);
}

fn remove_dir_best_effort(path: &Path) {
    // Cleanup is best-effort: surface the original error rather than masking it.
    let _ = fs::remove_dir_all(path);
}

fn extract_archive(staging: &Path, tarball: &[u8], key: &str) -> Result<(), DepError> {
    let decoder = GzDecoder::new(tarball);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|error| archive_error(key, format!("failed to read tar entries: {error}")))?;
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut count = 0usize;
    for entry in entries {
        let mut entry = entry.map_err(|error| archive_error(key, format!("failed to read tar entry: {error}")))?;
        count += 1;
        let entry_type = entry.header().entry_type();
        if !entry_type.is_file() && !entry_type.is_dir() {
            return Err(archive_error(
                key,
                format!(
                    "unsupported entry type {:?} at `{}`",
                    entry_type,
                    String::from_utf8_lossy(&entry.path_bytes())
                ),
            ));
        }
        let is_dir = entry_type.is_dir();
        let relative = {
            let raw_path = entry.path_bytes();
            package_relative_path(&raw_path, is_dir, key)?
        };
        let Some(relative) = relative else {
            if !seen.insert(PathBuf::new()) {
                return Err(archive_error(key, "duplicate tar entry `package/`".to_owned()));
            }
            continue;
        };
        if seen.contains(&relative) {
            // Published tarballs can repeat an entry (for example
            // `agent-base@7.1.4` carries both `package/dist/index.js` and
            // `package/./dist/index.js`). A repeated directory is harmless; a
            // repeated file is accepted only when it repeats the same bytes as
            // the entry already extracted.
            if is_dir {
                continue;
            }
            let destination = staging.join(&relative);
            let mut repeated = Vec::new();
            entry.read_to_end(&mut repeated).map_err(|error| {
                archive_error(
                    key,
                    format!(
                        "failed to read repeated entry `package/{}`: {error}",
                        relative.display()
                    ),
                )
            })?;
            let existing = fs::read(&destination).ok();
            if existing.as_deref() == Some(repeated.as_slice()) {
                continue;
            }
            return Err(archive_error(
                key,
                format!("duplicate tar entry `package/{}`", relative.display()),
            ));
        }
        seen.insert(relative.clone());
        let destination = staging.join(&relative);
        if is_dir {
            fs::create_dir_all(&destination).map_err(|error| {
                archive_error(
                    key,
                    format!("failed to create directory `package/{}`: {error}", relative.display()),
                )
            })?;
            continue;
        }
        let mode = entry.header().mode().map_err(|error| {
            archive_error(
                key,
                format!("invalid mode for `package/{}`: {error}", relative.display()),
            )
        })?;
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                archive_error(
                    key,
                    format!(
                        "failed to create directory for `package/{}`: {error}",
                        relative.display()
                    ),
                )
            })?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&destination)
            .map_err(|error| {
                archive_error(
                    key,
                    format!("failed to create `package/{}`: {error}", relative.display()),
                )
            })?;
        io::copy(&mut entry, &mut file).map_err(|error| {
            archive_error(
                key,
                format!("failed to extract `package/{}`: {error}", relative.display()),
            )
        })?;
        file.flush().map_err(|error| {
            archive_error(
                key,
                format!("failed to flush `package/{}`: {error}", relative.display()),
            )
        })?;
        apply_file_mode(&destination, mode).map_err(|error| {
            archive_error(
                key,
                format!("failed to set permissions on `package/{}`: {error}", relative.display()),
            )
        })?;
    }
    if count == 0 {
        return Err(archive_error(key, "tarball contains no entries".to_owned()));
    }
    Ok(())
}

/// Validate an archive path and strip the npm `package/` top-level component.
///
/// `Ok(None)` means the entry is the top-level `package/` directory itself.
fn package_relative_path(raw: &[u8], is_dir: bool, key: &str) -> Result<Option<PathBuf>, DepError> {
    if raw.is_empty() {
        return Err(archive_error(key, "archive entry has an empty path".to_owned()));
    }
    if raw.contains(&0) {
        return Err(archive_error(
            key,
            format!("entry path contains a NUL byte: `{}`", path_for_message(raw)),
        ));
    }
    if raw.contains(&b'\\') {
        return Err(archive_error(
            key,
            format!("entry path contains a backslash: `{}`", path_for_message(raw)),
        ));
    }
    if raw.contains(&b':') {
        return Err(archive_error(
            key,
            format!(
                "entry path contains a drive or scheme separator: `{}`",
                path_for_message(raw)
            ),
        ));
    }
    if raw[0] == b'/' {
        return Err(archive_error(
            key,
            format!("entry path is absolute: `{}`", path_for_message(raw)),
        ));
    }
    let mut trimmed = raw;
    if is_dir {
        while trimmed.last() == Some(&b'/') {
            trimmed = &trimmed[..trimmed.len() - 1];
        }
    }
    if trimmed.is_empty() {
        return Err(archive_error(key, "archive entry has an empty path".to_owned()));
    }
    let mut parts: Vec<&str> = Vec::new();
    for segment in trimmed.split(|&byte| byte == b'/') {
        if segment.is_empty() {
            return Err(archive_error(
                key,
                format!("entry path contains an empty component: `{}`", path_for_message(raw)),
            ));
        }
        if segment == b".." {
            return Err(archive_error(
                key,
                format!(
                    "entry path contains a `{}` component: `{}`",
                    String::from_utf8_lossy(segment),
                    path_for_message(raw)
                ),
            ));
        }
        if segment == b"." {
            // `package/./dist/index.js` is equivalent to `package/dist/index.js`.
            continue;
        }
        let text = std::str::from_utf8(segment).map_err(|_| {
            archive_error(
                key,
                format!("entry path is not valid UTF-8: `{}`", path_for_message(raw)),
            )
        })?;
        parts.push(text);
    }
    let Some((first, rest)) = parts.split_first() else {
        return Err(archive_error(key, "archive entry has an empty path".to_owned()));
    };
    if *first != "package" {
        return Err(archive_error(
            key,
            format!("entry `{}` is not under the npm `package/` root", path_for_message(raw)),
        ));
    }
    if rest.is_empty() {
        if is_dir {
            return Ok(None);
        }
        return Err(archive_error(
            key,
            format!("entry `{}` has no path under `package/`", path_for_message(raw)),
        ));
    }
    let mut relative = PathBuf::new();
    for part in rest {
        relative.push(part);
    }
    Ok(Some(relative))
}

fn path_for_message(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn archive_error(key: &str, message: impl Into<String>) -> DepError {
    DepError::Archive(format!("package `{key}`: {}", message.into()))
}

#[cfg(unix)]
fn apply_file_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let bits = mode & 0o777;
    let permissions = if bits == 0 { 0o644 } else { bits };
    fs::set_permissions(path, fs::Permissions::from_mode(permissions))
}

#[cfg(not(unix))]
fn apply_file_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrity::{sha1_hex, sha512_hex, sri_sha1, sri_sha512};
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tar::{Builder, EntryType, Header};

    type ArchiveEntry<'a> = (&'a str, &'a [u8], EntryType, Option<&'a str>);

    fn must<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn temp_store() -> (tempfile::TempDir, Store) {
        let directory = must(tempfile::tempdir(), "create temp directory");
        let store = Store::open(directory.path().join("korvid-home"));
        (directory, store)
    }

    fn file_entry<'a>(path: &'a str, data: &'a [u8]) -> ArchiveEntry<'a> {
        (path, data, EntryType::Regular, None)
    }

    fn dir_entry<'a>(path: &'a str) -> ArchiveEntry<'a> {
        (path, &[], EntryType::Directory, None)
    }

    fn link_entry<'a>(path: &'a str, entry_type: EntryType, target: &'a str) -> ArchiveEntry<'a> {
        (path, &[], entry_type, Some(target))
    }

    /// Build a gzip-compressed tar archive from raw paths, bypassing `tar`'s
    /// own path validation so tests can construct hostile headers.
    fn tgz(entries: &[ArchiveEntry<'_>]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        {
            let mut builder = Builder::new(&mut encoder);
            for &(path, data, entry_type, link) in entries {
                let mut header = Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(if entry_type == EntryType::Directory {
                    0o755
                } else {
                    0o644
                });
                header.set_entry_type(entry_type);
                if let Some(target) = link {
                    must(header.set_link_name(target), "set link target");
                }
                let path_bytes = path.as_bytes();
                if path_bytes.len() >= 100 {
                    panic!("test archive path is too long: {path}");
                }
                let raw = header.as_mut_bytes();
                raw[..path_bytes.len()].copy_from_slice(path_bytes);
                header.set_cksum();
                must(builder.append(&header, data), "append tar entry");
            }
            must(builder.finish(), "finish tar archive");
        }
        must(encoder.finish(), "finish gzip encoder")
    }

    fn tmp_entries(store: &Store) -> usize {
        match fs::read_dir(store.tmp_dir()) {
            Ok(entries) => match entries.collect::<Result<Vec<_>, _>>() {
                Ok(items) => items.len(),
                Err(error) => panic!("read temp directory entries: {error}"),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => panic!("read temp directory: {error}"),
        }
    }

    fn assert_rejects_archive(store: &Store, key: &str, archive: &[u8], expected: &str) {
        let integrity = sri_sha512(archive);
        let error = match store.extract_package(key, &integrity, archive) {
            Ok(path) => panic!("archive should be rejected, extracted to {}", path.display()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains(expected), "`{message}` should contain `{expected}`");
        assert_eq!(tmp_entries(store), 0, "staging temp directory should be cleaned");
        assert!(
            !must(store.package_exists(key, &integrity), "check package existence"),
            "failed extraction must not create the package directory"
        );
        assert!(!store.root().join("evil").exists(), "nothing may escape the store root");
        assert!(
            !store.packages_dir().join("evil").exists(),
            "nothing may escape the package dir"
        );
    }

    #[test]
    fn resolves_cache_root_for_each_platform() {
        let explicit = Path::new("/custom/korvid-home");
        let resolved = must(
            resolve_cache_root(Some(explicit), Platform::Linux, None, None, None),
            "explicit KORVID_HOME",
        );
        assert_eq!(resolved, explicit);

        let local_app_data = Path::new("/local/appdata");
        let resolved = must(
            resolve_cache_root(None, Platform::Windows, Some(local_app_data), None, None),
            "windows default",
        );
        assert_eq!(resolved, local_app_data.join("korvid"));

        let home = Path::new("/users/demo");
        let resolved = must(
            resolve_cache_root(None, Platform::MacOs, None, None, Some(home)),
            "macOS default",
        );
        assert_eq!(resolved, home.join("Library").join("Caches").join("korvid"));

        let xdg = Path::new("/xdg/cache");
        let resolved = must(
            resolve_cache_root(None, Platform::Linux, None, Some(xdg), Some(home)),
            "linux xdg default",
        );
        assert_eq!(resolved, xdg.join("korvid"));

        let resolved = must(
            resolve_cache_root(None, Platform::Linux, None, None, Some(home)),
            "linux home fallback",
        );
        assert_eq!(resolved, home.join(".cache").join("korvid"));
    }

    #[test]
    fn reports_missing_platform_environment_for_default_root() {
        match resolve_cache_root(None, Platform::Windows, None, None, None) {
            Err(DepError::Store(message)) => {
                assert!(message.contains("LOCALAPPDATA"), "{message}");
                assert!(message.contains("KORVID_HOME"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing LOCALAPPDATA should fail, got {}", path.display()),
        }
        match resolve_cache_root(None, Platform::Linux, None, None, None) {
            Err(DepError::Store(message)) => {
                assert!(message.contains("XDG_CACHE_HOME"), "{message}");
                assert!(message.contains("HOME"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing HOME should fail, got {}", path.display()),
        }
    }

    #[test]
    fn exposes_the_documented_store_layout() {
        let (_directory, store) = temp_store();
        let root = store.root().to_path_buf();
        assert_eq!(store.store_dir(), root.join("store").join("v1"));
        assert_eq!(store.blobs_dir(), root.join("store").join("v1").join("blobs"));
        assert_eq!(store.packages_dir(), root.join("store").join("v1").join("packages"));
        assert_eq!(store.tmp_dir(), root.join("store").join("v1").join("tmp"));

        let data = b"layout";
        let integrity_text = sri_sha512(data);
        let integrity = must(Integrity::parse(&integrity_text), "parse integrity");
        let expected_blob = root
            .join("store")
            .join("v1")
            .join("blobs")
            .join("sha512")
            .join(sha512_hex(data));
        assert_eq!(store.blob_path(&integrity), expected_blob);

        let expected_package = root
            .join("store")
            .join("v1")
            .join("packages")
            .join("zustand@5%2E0%2E0")
            .join(sha512_hex(data));
        assert_eq!(
            must(store.package_dir("zustand@5.0.0", &integrity_text), "package dir"),
            expected_package
        );
    }

    #[test]
    fn escapes_scoped_and_unscoped_package_keys() {
        let unscoped = must(escape_package_key("zustand@5.0.0"), "escape unscoped key");
        assert_eq!(unscoped, "zustand@5%2E0%2E0");
        assert!(!unscoped.contains('/'));
        assert!(!unscoped.contains('\\'));
        assert!(!unscoped.contains(".."));
        assert_eq!(Path::new(&unscoped).components().count(), 1);

        let scoped = must(escape_package_key("@scope/name@1.2.3"), "escape scoped key");
        assert_eq!(scoped, "@scope%2Fname@1%2E2%2E3");
        assert!(!scoped.contains('/'));
        assert!(!scoped.contains('\\'));
        assert!(!scoped.contains(".."));
        assert_eq!(Path::new(&scoped).components().count(), 1);

        let peer = must(
            escape_package_key("react@19.3.1(peer@1.0.0)"),
            "escape peer-suffixed key",
        );
        assert_eq!(peer, "react@19%2E3%2E1%28peer@1%2E0%2E0%29");
        assert_eq!(Path::new(&peer).components().count(), 1);

        match escape_package_key("") {
            Err(DepError::PackageKey(message)) => assert!(message.contains("empty"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(escaped) => panic!("empty key should fail, got `{escaped}`"),
        }
    }

    #[test]
    fn stores_tarball_and_reuses_existing_blob() {
        let (_directory, store) = temp_store();
        let bytes = b"tarball bytes";
        let integrity_text = sri_sha512(bytes);
        let first = must(store.store_tarball(&integrity_text, bytes), "store tarball");
        assert_eq!(first.algorithm, HashAlgorithm::Sha512);
        assert_eq!(first.digest_hex, sha512_hex(bytes));
        assert!(!first.legacy_sha1);
        assert!(!first.reused);
        assert_eq!(first.path, store.blobs_dir().join("sha512").join(sha512_hex(bytes)));
        assert_eq!(must(fs::read(&first.path), "read stored blob"), bytes);
        assert_eq!(tmp_entries(&store), 0);

        let second = must(store.store_tarball(&integrity_text, bytes), "reuse tarball");
        assert!(second.reused);
        assert_eq!(second.path, first.path);
        assert_eq!(second.digest_hex, first.digest_hex);
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn stores_legacy_sha1_blobs_under_sha1_directory() {
        let (_directory, store) = temp_store();
        let bytes = b"legacy package";
        let integrity_text = sri_sha1(bytes);
        let stored = must(store.store_tarball(&integrity_text, bytes), "store legacy tarball");
        assert_eq!(stored.algorithm, HashAlgorithm::Sha1);
        assert_eq!(stored.digest_hex, sha1_hex(bytes));
        assert!(stored.legacy_sha1);
        assert_eq!(stored.path, store.blobs_dir().join("sha1").join(sha1_hex(bytes)));
    }

    #[test]
    fn rejects_integrity_mismatch_without_writing() {
        let (_directory, store) = temp_store();
        let bytes = b"actual tarball";
        let integrity_text = sri_sha512(b"expected tarball");
        match store.store_tarball(&integrity_text, bytes) {
            Err(DepError::IntegrityMismatch { algorithm, .. }) => assert_eq!(algorithm, "sha512"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("mismatched bytes should not be stored"),
        }
        assert_eq!(tmp_entries(&store), 0);
        assert!(!store.blobs_dir().exists());
    }

    #[test]
    fn rejects_corrupt_existing_blob_without_overwriting() {
        let (_directory, store) = temp_store();
        let bytes = b"good tarball";
        let integrity_text = sri_sha512(bytes);
        let integrity = must(Integrity::parse(&integrity_text), "parse integrity");
        let blob_path = store.blob_path(&integrity);
        let parent = match blob_path.parent() {
            Some(parent) => parent,
            None => panic!("blob path should have a parent"),
        };
        must(fs::create_dir_all(parent), "create blob directory");
        must(fs::write(&blob_path, b"corrupt bytes"), "write corrupt blob");

        match store.store_tarball(&integrity_text, bytes) {
            Err(DepError::Store(message)) => assert!(message.contains("corrupt"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("corrupt existing blob should be rejected"),
        }
        assert_eq!(must(fs::read(&blob_path), "read corrupt blob"), b"corrupt bytes");
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn extracts_package_files_and_nested_directories() {
        let (_directory, store) = temp_store();
        let package_json = b"{\"name\":\"demo\",\"version\":\"1.0.0\"}";
        let index = b"export const answer = 42;\n";
        let nested = b"export const util = true;\n";
        let archive = tgz(&[
            dir_entry("package/"),
            file_entry("package/package.json", package_json),
            file_entry("package/index.js", index),
            dir_entry("package/lib/"),
            file_entry("package/lib/util.js", nested),
        ]);
        let integrity_text = sri_sha512(&archive);
        let path = must(
            store.extract_package("demo@1.0.0", &integrity_text, &archive),
            "extract package",
        );
        assert_eq!(
            path,
            must(store.package_dir("demo@1.0.0", &integrity_text), "package dir")
        );
        assert!(path.ends_with(Path::new("demo@1%2E0%2E0").join(sha512_hex(&archive))));
        assert!(must(
            store.package_exists("demo@1.0.0", &integrity_text),
            "package exists"
        ));
        assert_eq!(
            must(fs::read(path.join("package.json")), "read package.json"),
            package_json
        );
        assert_eq!(must(fs::read(path.join("index.js")), "read index.js"), index);
        assert_eq!(
            must(fs::read(path.join("lib").join("util.js")), "read nested file"),
            nested
        );
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn extracts_scoped_package_into_escaped_key_directory() {
        let (_directory, store) = temp_store();
        let archive = tgz(&[file_entry("package/index.js", b"export default 1;\n")]);
        let integrity_text = sri_sha512(&archive);
        let key = "@scope/name@1.2.3";
        let path = must(store.extract_package(key, &integrity_text, &archive), "extract scoped");
        assert!(path.ends_with(Path::new("@scope%2Fname@1%2E2%2E3").join(sha512_hex(&archive))));
        assert_eq!(
            must(store.package_dir(key, &integrity_text), "scoped package dir"),
            path
        );
        assert!(must(store.package_exists(key, &integrity_text), "scoped exists"));
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn extraction_is_idempotent_and_keeps_existing_tree() {
        let (_directory, store) = temp_store();
        let archive = tgz(&[file_entry("package/index.js", b"first")]);
        let integrity_text = sri_sha512(&archive);
        let first = must(
            store.extract_package("demo@1.0.0", &integrity_text, &archive),
            "first extraction",
        );
        must(fs::write(first.join("marker.txt"), b"kept"), "write marker");
        let second = must(
            store.extract_package("demo@1.0.0", &integrity_text, &archive),
            "second extraction",
        );
        assert_eq!(first, second);
        assert_eq!(must(fs::read(first.join("marker.txt")), "read marker"), b"kept");
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn extraction_rejects_integrity_mismatch() {
        let (_directory, store) = temp_store();
        let archive = tgz(&[file_entry("package/index.js", b"ok")]);
        let wrong_integrity = sri_sha512(b"different");
        match store.extract_package("demo@1.0.0", &wrong_integrity, &archive) {
            Err(DepError::IntegrityMismatch { algorithm, .. }) => assert_eq!(algorithm, "sha512"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("mismatched tarball should fail, extracted to {}", path.display()),
        }
        assert!(!must(
            store.package_exists("demo@1.0.0", &wrong_integrity),
            "package should not exist"
        ));
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn rejects_path_traversal_absolute_and_windows_paths() {
        let (_directory, store) = temp_store();
        let cases: [(&str, Vec<u8>, &str); 5] = [
            (
                "package/../evil",
                tgz(&[file_entry("package/../evil", b"evil")]),
                "`..`",
            ),
            (
                "/package/index.js",
                tgz(&[file_entry("/package/index.js", b"evil")]),
                "absolute",
            ),
            (
                "package\\evil",
                tgz(&[file_entry("package\\evil", b"evil")]),
                "backslash",
            ),
            (
                "C:/package/index.js",
                tgz(&[file_entry("C:/package/index.js", b"evil")]),
                "drive",
            ),
            (
                "package//evil",
                tgz(&[file_entry("package//evil", b"evil")]),
                "empty component",
            ),
        ];
        for (index, (_, archive, expected)) in cases.iter().enumerate() {
            let key = format!("evil-{index}@1.0.0");
            assert_rejects_archive(&store, &key, archive, expected);
        }
    }

    #[test]
    fn normalizes_dot_components_and_repeated_identical_entries() {
        let (directory, store) = temp_store();
        let archive = tgz(&[
            file_entry("package/./index.js", b"export default 1;\n"),
            file_entry("package/index.js", b"export default 1;\n"),
        ]);
        let integrity_text = sri_sha512(&archive);
        let path = must(
            store.extract_package("normalized@1.0.0", &integrity_text, &archive),
            "dot components and identical repeats are accepted",
        );
        assert_eq!(
            must(fs::read(path.join("index.js")), "read index.js"),
            b"export default 1;\n"
        );
        drop(directory);
    }

    #[test]
    fn rejects_missing_top_level_empty_archive_and_duplicates() {
        let (_directory, store) = temp_store();
        let missing_root = tgz(&[file_entry("index.js", b"x")]);
        assert_rejects_archive(&store, "missing@1.0.0", &missing_root, "package/");

        let empty = tgz(&[]);
        assert_rejects_archive(&store, "empty@1.0.0", &empty, "no entries");

        let duplicate = tgz(&[
            file_entry("package/index.js", b"a"),
            file_entry("package/index.js", b"b"),
        ]);
        assert_rejects_archive(&store, "duplicate@1.0.0", &duplicate, "duplicate");
    }

    #[test]
    fn rejects_symlinks_hardlinks_and_special_entries() {
        let (_directory, store) = temp_store();
        let entry_types = [
            EntryType::Symlink,
            EntryType::Link,
            EntryType::Char,
            EntryType::Block,
            EntryType::Fifo,
        ];
        for (index, entry_type) in entry_types.into_iter().enumerate() {
            let archive = tgz(&[link_entry("package/link", entry_type, "target")]);
            let key = format!("special-{index}@1.0.0");
            assert_rejects_archive(&store, &key, &archive, "unsupported entry type");
        }
    }

    #[test]
    fn imports_an_extracted_tree_through_staging() {
        let (_directory, store) = temp_store();
        let integrity_text = sri_sha512(b"pnpm package");
        let mut saw_staging_name = false;
        let path = must(
            store.import_extracted_package("demo@1.0.0", &integrity_text, |staging| {
                saw_staging_name = staging.starts_with(store.tmp_dir());
                fs::create_dir_all(staging.join("lib"))
                    .map_err(|error| DepError::Store(format!("create lib dir: {error}")))?;
                fs::write(staging.join("index.js"), b"export default 1;\n")
                    .map_err(|error| DepError::Store(format!("write index.js: {error}")))?;
                fs::write(staging.join("lib").join("util.js"), b"export const u = 2;\n")
                    .map_err(|error| DepError::Store(format!("write util.js: {error}")))?;
                Ok(())
            }),
            "import extracted package",
        );
        assert!(
            saw_staging_name,
            "populate should receive a staging directory under tmp/"
        );
        assert_eq!(
            path,
            must(store.package_dir("demo@1.0.0", &integrity_text), "package dir")
        );
        assert!(must(
            store.package_exists("demo@1.0.0", &integrity_text),
            "package exists"
        ));
        assert_eq!(
            must(fs::read(path.join("index.js")), "read index.js"),
            b"export default 1;\n"
        );
        assert_eq!(
            must(fs::read(path.join("lib").join("util.js")), "read util.js"),
            b"export const u = 2;\n"
        );
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn import_reuses_existing_package_without_calling_populate() {
        let (_directory, store) = temp_store();
        let integrity_text = sri_sha512(b"reused package");
        let first = must(
            store.import_extracted_package("demo@1.0.0", &integrity_text, |staging| {
                fs::write(staging.join("index.js"), b"first")
                    .map_err(|error| DepError::Store(format!("write index.js: {error}")))
            }),
            "first import",
        );
        must(fs::write(first.join("marker.txt"), b"kept"), "write marker");
        let mut called = false;
        let second = must(
            store.import_extracted_package("demo@1.0.0", &integrity_text, |_staging| {
                called = true;
                Err(DepError::Store("populate must not be called".to_owned()))
            }),
            "second import",
        );
        assert!(!called, "existing package should be reused without populate");
        assert_eq!(first, second);
        assert_eq!(must(fs::read(first.join("marker.txt")), "read marker"), b"kept");
        assert_eq!(tmp_entries(&store), 0);
    }

    #[test]
    fn import_cleans_up_staging_when_populate_fails() {
        let (_directory, store) = temp_store();
        let integrity_text = sri_sha512(b"failing package");
        match store.import_extracted_package("demo@1.0.0", &integrity_text, |staging| {
            fs::write(staging.join("partial.txt"), b"partial")
                .map_err(|error| DepError::Store(format!("write partial file: {error}")))?;
            Err(DepError::Store("populate failed on purpose".to_owned()))
        }) {
            Err(DepError::Store(message)) => assert!(message.contains("populate failed on purpose"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("failing populate should not install to {}", path.display()),
        }
        assert_eq!(tmp_entries(&store), 0, "staging must be cleaned up");
        assert!(
            !must(store.package_exists("demo@1.0.0", &integrity_text), "package existence"),
            "failed import must not create the package directory"
        );
    }

    #[test]
    fn import_rejects_invalid_key_and_integrity() {
        let (_directory, store) = temp_store();
        let mut called = false;
        let result = store.import_extracted_package("", &sri_sha512(b"x"), |_staging| {
            called = true;
            Ok(())
        });
        match result {
            Err(DepError::PackageKey(message)) => assert!(message.contains("empty"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("empty key should fail, got {}", path.display()),
        }
        assert!(!called, "populate must not run for an invalid key");

        let result = store.import_extracted_package("demo@1.0.0", "notanintegrity", |_staging| {
            called = true;
            Ok(())
        });
        match result {
            Err(DepError::Integrity { message, .. }) => assert!(message.contains("malformed"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("invalid integrity should fail, got {}", path.display()),
        }
        assert!(!called, "populate must not run for an invalid integrity");
    }

    #[test]
    fn pnpm_import_record_path_is_deterministic_and_outside_packages() {
        let (_directory, store) = temp_store();
        let digest = sha512_hex(b"tree");
        let path = must(
            store.pnpm_import_record_path("@scope/name@1.2.3", &digest),
            "pnpm import record path",
        );
        assert_eq!(
            path,
            store
                .store_dir()
                .join("imports")
                .join(format!("@scope%2Fname@1%2E2%2E3-{digest}.json"))
        );
        assert!(
            !path.starts_with(store.packages_dir()),
            "import records must live outside packages/"
        );
        match store.pnpm_import_record_path("demo@1.0.0", "../escape") {
            Err(DepError::Store(message)) => assert!(message.contains("tree digest"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("invalid digest should fail, got {}", path.display()),
        }
    }
}
