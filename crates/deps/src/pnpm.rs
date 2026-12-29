//! Read-only, version-gated importer for pnpm's global content-addressed store
//! (docs/dependencies.md, ADR 026).
//!
//! The importer understands one tested pnpm store layout (`v10`, verified with
//! pnpm 10.28.2). A version directory contains:
//!
//! ```text
//! v10/index/<2 hex>/<126 hex>-<package-filename>.json  # package index entries
//! v10/files/<2 hex>/<126 hex>[-exec]                   # content-addressed files
//! ```
//!
//! Index entries are discovered by walking `index/**/*.json` rather than by
//! recomputing pnpm's filename encoding. The pnpm store is only ever read: the
//! importer verifies each file against the index integrity and copies the bytes
//! into Korvid's own immutable package store through
//! [`Store::import_extracted_package`].

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

use crate::DepError;
use crate::integrity::{HashAlgorithm, Integrity, sha512_hex, verify_bytes};
use crate::store::{Platform, Store};

/// The only pnpm store layout version recognized by this importer.
pub const SUPPORTED_LAYOUT_VERSION: &str = "v10";

/// Errors from opening a pnpm store or importing a package from it.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum PnpmError {
    #[error("unsupported pnpm store layout at `{path}`: {detail}")]
    UnsupportedLayout { path: PathBuf, detail: String },
    #[error("package `{name}@{version}` was not found in the pnpm store index")]
    PackageNotFound { name: String, version: String },
    #[error("invalid pnpm index file `{path}`: {message}")]
    InvalidIndex { path: PathBuf, message: String },
    #[error("invalid package file path `{path}`: {message}")]
    InvalidPath { path: String, message: String },
    #[error("integrity mismatch for package file `{path}`: expected {expected}, got {actual}")]
    IntegrityMismatch {
        path: String,
        expected: String,
        actual: String,
    },
    #[error("size mismatch for package file `{path}`: expected {expected} bytes, got {actual} bytes")]
    SizeMismatch { path: String, expected: u64, actual: u64 },
    #[error("missing pnpm content file for `{relative}` at `{path}`")]
    MissingContent { path: PathBuf, relative: String },
    #[error("I/O error at `{path}`: {message}")]
    Io { path: PathBuf, message: String },
    #[error("Korvid store error: {0}")]
    Store(String),
}

/// Summary of a package copied from a pnpm store into Korvid's store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedPnpmPackage {
    /// Korvid package key the files were imported under.
    pub key: String,
    /// Number of files verified and copied.
    pub files: usize,
    /// Deterministic digest of the imported file manifest.
    pub tree_digest_hex: String,
    /// Resolved pnpm version directory (`.../v10`) used as the source.
    pub version_root: PathBuf,
}

/// A validated handle to a pnpm store version directory.
#[derive(Debug, Clone)]
pub struct PnpmStore {
    root: PathBuf,
    index_entries: Option<BTreeMap<(String, String), PathBuf>>,
}

impl PnpmStore {
    /// Open a pnpm store at either the base store directory (one containing a
    /// supported version subdirectory such as `v10/`) or the version directory
    /// itself (`.../v10`).
    pub fn open(path: &Path) -> Result<Self, PnpmError> {
        let metadata = match fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PnpmError::UnsupportedLayout {
                    path: path.to_path_buf(),
                    detail: format!(
                        "path does not exist; expected a pnpm store directory containing `{SUPPORTED_LAYOUT_VERSION}` (with `index/` and `files/`)"
                    ),
                });
            }
            Err(error) => {
                return Err(PnpmError::Io {
                    path: path.to_path_buf(),
                    message: format!("failed to inspect pnpm store path: {error}"),
                });
            }
        };
        if !metadata.is_dir() {
            return Err(PnpmError::UnsupportedLayout {
                path: path.to_path_buf(),
                detail: format!(
                    "path is not a directory; expected a pnpm store directory containing `{SUPPORTED_LAYOUT_VERSION}`"
                ),
            });
        }

        if let Some(name) = path.file_name().and_then(|name| name.to_str())
            && is_layout_version_name(name)
        {
            if name != SUPPORTED_LAYOUT_VERSION {
                return Err(unsupported_version(path, name));
            }
            validate_layout_dir(path)?;
            return Ok(Self {
                root: path.to_path_buf(),
                index_entries: None,
            });
        }

        let candidate = path.join(SUPPORTED_LAYOUT_VERSION);
        match fs::metadata(&candidate) {
            Ok(child) if child.is_dir() => {
                validate_layout_dir(&candidate)?;
                return Ok(Self {
                    root: candidate,
                    index_entries: None,
                });
            }
            Ok(_) => {
                return Err(PnpmError::UnsupportedLayout {
                    path: path.to_path_buf(),
                    detail: format!(
                        "`{SUPPORTED_LAYOUT_VERSION}` exists but is not a directory; expected `{SUPPORTED_LAYOUT_VERSION}/index/` and `{SUPPORTED_LAYOUT_VERSION}/files/`"
                    ),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(PnpmError::Io {
                    path: candidate,
                    message: format!("failed to inspect pnpm store layout directory: {error}"),
                });
            }
        }

        let mut found_versions = Vec::new();
        let entries = fs::read_dir(path).map_err(|error| PnpmError::Io {
            path: path.to_path_buf(),
            message: format!("failed to read pnpm store directory: {error}"),
        })?;
        for entry in entries {
            let entry = entry.map_err(|error| PnpmError::Io {
                path: path.to_path_buf(),
                message: format!("failed to read pnpm store directory entry: {error}"),
            })?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if !is_layout_version_name(name) {
                continue;
            }
            let file_type = entry.file_type().map_err(|error| PnpmError::Io {
                path: entry.path(),
                message: format!("failed to inspect pnpm store entry: {error}"),
            })?;
            if file_type.is_dir() {
                found_versions.push(name.to_owned());
            }
        }
        found_versions.sort();

        let detail = if found_versions.is_empty() {
            format!(
                "not a pnpm store directory: expected `{SUPPORTED_LAYOUT_VERSION}/` containing `index/` and `files/` (supported layouts: {SUPPORTED_LAYOUT_VERSION})"
            )
        } else {
            format!(
                "found unsupported pnpm store layout(s) {}; supported layouts: {SUPPORTED_LAYOUT_VERSION}",
                found_versions.join(", ")
            )
        };
        Err(PnpmError::UnsupportedLayout {
            path: path.to_path_buf(),
            detail,
        })
    }

    /// The resolved pnpm version directory (`.../v10`).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Verify a pnpm-indexed package and import its files into `store`.
    ///
    /// Every file is hashed against the index integrity (sha512 only) and its
    /// size is checked when the index records one before anything is written to
    /// the Korvid store. The source pnpm store is read-only; if the Korvid
    /// package directory already exists it is reused, but the pnpm files are
    /// still verified first. A deterministic provenance record is written under
    /// `store/v1/imports/`.
    pub fn import_package(
        &mut self,
        name: &str,
        version: &str,
        key: &str,
        registry_integrity: &str,
        store: &Store,
    ) -> Result<ImportedPnpmPackage, PnpmError> {
        if self.index_entries.is_none() {
            self.index_entries = Some(self.scan_index()?);
        }
        let index_path = match self.index_entries.as_ref() {
            Some(entries) => entries.get(&(name.to_owned(), version.to_owned())).cloned(),
            None => None,
        };
        let Some(index_path) = index_path else {
            return Err(PnpmError::PackageNotFound {
                name: name.to_owned(),
                version: version.to_owned(),
            });
        };

        let text = fs::read_to_string(&index_path).map_err(|error| PnpmError::Io {
            path: index_path.clone(),
            message: format!("failed to read pnpm index file: {error}"),
        })?;
        let index = parse_index(&index_path, &text)?;
        if index.name != name || index.version != version {
            return Err(invalid_index(
                &index_path,
                format!(
                    "index entry names `{}@{}` but `{name}@{version}` was requested",
                    index.name, index.version
                ),
            ));
        }

        let mut verified = Vec::with_capacity(index.files.len());
        let mut manifest = String::new();
        for (relative, file) in &index.files {
            let digest_hex = file.integrity.digest_hex();
            let (prefix, rest) = digest_hex.split_at(2);
            let mut second = rest.to_owned();
            if file.mode.is_some_and(|mode| mode & 0o111 != 0) {
                second.push_str("-exec");
            }
            let source = self.root.join("files").join(prefix).join(second);
            let metadata = match fs::symlink_metadata(&source) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err(PnpmError::MissingContent {
                        path: source,
                        relative: relative.clone(),
                    });
                }
                Err(error) => {
                    return Err(PnpmError::Io {
                        path: source,
                        message: format!("failed to inspect pnpm content file for `{relative}`: {error}"),
                    });
                }
            };
            if metadata.file_type().is_symlink() {
                return Err(PnpmError::Io {
                    path: source,
                    message: format!(
                        "pnpm content file for `{relative}` is a symlink; only regular files are imported"
                    ),
                });
            }
            if !metadata.is_file() {
                return Err(PnpmError::Io {
                    path: source,
                    message: format!("pnpm content path for `{relative}` is not a regular file"),
                });
            }
            let bytes = fs::read(&source).map_err(|error| PnpmError::Io {
                path: source.clone(),
                message: format!("failed to read pnpm content file for `{relative}`: {error}"),
            })?;
            let sri = file.integrity.to_sri();
            match verify_bytes(&bytes, &sri) {
                Ok(_) => {}
                Err(DepError::IntegrityMismatch { expected, actual, .. }) => {
                    return Err(PnpmError::IntegrityMismatch {
                        path: relative.clone(),
                        expected,
                        actual,
                    });
                }
                Err(error) => {
                    return Err(invalid_index(
                        &index_path,
                        format!("file `{relative}` integrity verification failed: {error}"),
                    ));
                }
            }
            let actual_size = bytes.len() as u64;
            if let Some(expected_size) = file.size
                && actual_size != expected_size
            {
                return Err(PnpmError::SizeMismatch {
                    path: relative.clone(),
                    expected: expected_size,
                    actual: actual_size,
                });
            }

            manifest.push_str(relative);
            manifest.push('\0');
            manifest.push_str(&sri);
            manifest.push('\n');
            verified.push(VerifiedFile {
                relative: relative.clone(),
                relative_path: relative_to_pathbuf(relative)?,
                bytes,
                mode: file.mode,
            });
        }
        let tree_digest_hex = sha512_hex(manifest.as_bytes());

        store
            .import_extracted_package(key, registry_integrity, |staging| {
                for file in &verified {
                    let destination = staging.join(&file.relative_path);
                    if !destination.starts_with(staging) {
                        return Err(DepError::Store(format!(
                            "import path `{}` escapes the Korvid staging directory",
                            file.relative
                        )));
                    }
                    if let Some(parent) = destination.parent() {
                        fs::create_dir_all(parent).map_err(|error| {
                            DepError::Store(format!(
                                "failed to create directory for imported file `{}`: {error}",
                                file.relative
                            ))
                        })?;
                    }
                    fs::write(&destination, &file.bytes).map_err(|error| {
                        DepError::Store(format!(
                            "failed to write imported package file `{}`: {error}",
                            file.relative
                        ))
                    })?;
                    if let Some(mode) = file.mode {
                        apply_file_mode(&destination, mode).map_err(|error| {
                            DepError::Store(format!(
                                "failed to set permissions on imported package file `{}`: {error}",
                                file.relative
                            ))
                        })?;
                    }
                }
                Ok(())
            })
            .map_err(|error| PnpmError::Store(error.to_string()))?;

        let record_path = store
            .pnpm_import_record_path(key, &tree_digest_hex)
            .map_err(|error| PnpmError::Store(error.to_string()))?;
        let file_count = verified.len();
        let record = PnpmImportRecord {
            key,
            name,
            version,
            tree_digest: &tree_digest_hex,
            file_count,
            store_root: self.root.display().to_string(),
        };
        write_import_record(&record_path, &record)?;

        Ok(ImportedPnpmPackage {
            key: key.to_owned(),
            files: file_count,
            tree_digest_hex,
            version_root: self.root.clone(),
        })
    }

    fn scan_index(&self) -> Result<BTreeMap<(String, String), PathBuf>, PnpmError> {
        let mut files = Vec::new();
        collect_index_files(&self.root.join("index"), &mut files)?;
        files.sort();

        let mut entries = BTreeMap::new();
        for path in files {
            let text = fs::read_to_string(&path).map_err(|error| PnpmError::Io {
                path: path.clone(),
                message: format!("failed to read pnpm index file: {error}"),
            })?;
            let value: Value = serde_json::from_str(&text).map_err(|error| PnpmError::InvalidIndex {
                path: path.clone(),
                message: format!("invalid JSON: {error}"),
            })?;
            let Some(object) = value.as_object() else {
                return Err(invalid_index(&path, "expected a JSON object"));
            };
            let Some(name) = object.get("name").and_then(Value::as_str) else {
                return Err(invalid_index(&path, "missing string field `name`"));
            };
            let Some(version) = object.get("version").and_then(Value::as_str) else {
                return Err(invalid_index(&path, "missing string field `version`"));
            };
            // First entry in sorted path order wins for duplicate
            // name@version pairs; the choice is deterministic and documented.
            entries.entry((name.to_owned(), version.to_owned())).or_insert(path);
        }
        Ok(entries)
    }
}

/// Find the pnpm `storeDir` recorded in `<project_root>/node_modules/.modules.yaml`.
///
/// Missing or unreadable files, an absent/empty `storeDir` line, and a
/// non-top-level key all return `None`. A relative value is resolved against
/// `project_root`.
pub fn store_dir_from_modules_yaml(project_root: &Path) -> Option<PathBuf> {
    let path = project_root.join("node_modules").join(".modules.yaml");
    let text = fs::read_to_string(path).ok()?;
    for line in text.lines() {
        let Some(rest) = line.strip_prefix("storeDir:") else {
            continue;
        };
        let value = strip_yaml_quotes(rest.trim()).trim();
        if value.is_empty() {
            return None;
        }
        let candidate = PathBuf::from(value);
        return Some(if candidate.is_absolute() {
            candidate
        } else {
            project_root.join(candidate)
        });
    }
    None
}

/// Platform default pnpm store base directories, in preference order.
///
/// The inputs are explicit so tests do not mutate process environment
/// variables. The filesystem is not inspected; callers try [`PnpmStore::open`]
/// on each candidate and ignore unsupported layouts during auto-discovery.
pub fn default_pnpm_store_candidates(
    platform: Platform,
    local_app_data: Option<&Path>,
    home: Option<&Path>,
    xdg_data_home: Option<&Path>,
) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    match platform {
        Platform::Windows => {
            if let Some(base) = non_empty_path(local_app_data) {
                candidates.push(base.join("pnpm").join("store"));
            }
        }
        Platform::MacOs => {
            if let Some(base) = non_empty_path(home) {
                candidates.push(base.join("Library").join("pnpm").join("store"));
            }
        }
        Platform::Linux => {
            if let Some(base) = non_empty_path(xdg_data_home) {
                candidates.push(base.join("pnpm").join("store"));
            }
            if let Some(base) = non_empty_path(home) {
                candidates.push(base.join(".local").join("share").join("pnpm").join("store"));
            }
        }
    }

    let mut deduped = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        if !deduped.contains(&candidate) {
            deduped.push(candidate);
        }
    }
    deduped
}

#[derive(Debug)]
struct VerifiedFile {
    relative: String,
    relative_path: PathBuf,
    bytes: Vec<u8>,
    mode: Option<u32>,
}

#[derive(Debug)]
struct ParsedIndex {
    name: String,
    version: String,
    files: BTreeMap<String, IndexFile>,
}

#[derive(Debug)]
struct IndexFile {
    integrity: Integrity,
    size: Option<u64>,
    mode: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PnpmImportRecord<'a> {
    key: &'a str,
    name: &'a str,
    version: &'a str,
    tree_digest: &'a str,
    file_count: usize,
    store_root: String,
}

fn parse_index(path: &Path, text: &str) -> Result<ParsedIndex, PnpmError> {
    let value: Value = serde_json::from_str(text).map_err(|error| PnpmError::InvalidIndex {
        path: path.to_path_buf(),
        message: format!("invalid JSON: {error}"),
    })?;
    let Some(object) = value.as_object() else {
        return Err(invalid_index(path, "expected a JSON object"));
    };
    let Some(name) = object.get("name").and_then(Value::as_str) else {
        return Err(invalid_index(path, "missing string field `name`"));
    };
    let Some(version) = object.get("version").and_then(Value::as_str) else {
        return Err(invalid_index(path, "missing string field `version`"));
    };
    let Some(files_value) = object.get("files") else {
        return Err(invalid_index(path, "missing `files` object"));
    };
    let Some(files_object) = files_value.as_object() else {
        return Err(invalid_index(
            path,
            "`files` must be an object mapping package-relative paths to file entries",
        ));
    };
    if files_object.is_empty() {
        return Err(invalid_index(
            path,
            format!("`files` must not be empty for `{name}@{version}`"),
        ));
    }

    let mut files = BTreeMap::new();
    for (relative, entry_value) in files_object {
        validate_relative_path(relative)?;
        let Some(entry) = entry_value.as_object() else {
            return Err(invalid_index(
                path,
                format!("file `{relative}` entry must be an object"),
            ));
        };
        let Some(integrity_text) = entry.get("integrity").and_then(Value::as_str) else {
            return Err(invalid_index(
                path,
                format!("file `{relative}` is missing string field `integrity`"),
            ));
        };
        let integrity = Integrity::parse(integrity_text).map_err(|error| {
            invalid_index(
                path,
                format!("file `{relative}` has invalid integrity `{integrity_text}`: {error}"),
            )
        })?;
        if integrity.algorithm != HashAlgorithm::Sha512 {
            return Err(invalid_index(
                path,
                format!(
                    "file `{relative}` uses {} integrity; pnpm v10 store indexes require sha512 (only sha512-... is accepted)",
                    integrity.algorithm.as_str()
                ),
            ));
        }
        let size = match entry.get("size") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| {
                invalid_index(
                    path,
                    format!("file `{relative}` field `size` must be a non-negative integer"),
                )
            })?),
        };
        let mode = match entry.get("mode") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let raw = value.as_u64().ok_or_else(|| {
                    invalid_index(
                        path,
                        format!("file `{relative}` field `mode` must be a non-negative integer"),
                    )
                })?;
                let mode = u32::try_from(raw).map_err(|_| {
                    invalid_index(path, format!("file `{relative}` field `mode` is out of range: {raw}"))
                })?;
                Some(mode)
            }
        };
        files.insert(relative.clone(), IndexFile { integrity, size, mode });
    }
    Ok(ParsedIndex {
        name: name.to_owned(),
        version: version.to_owned(),
        files,
    })
}

fn collect_index_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), PnpmError> {
    let mut paths = Vec::new();
    let entries = fs::read_dir(dir).map_err(|error| PnpmError::Io {
        path: dir.to_path_buf(),
        message: format!("failed to read pnpm index directory: {error}"),
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| PnpmError::Io {
            path: dir.to_path_buf(),
            message: format!("failed to read pnpm index directory entry: {error}"),
        })?;
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        let metadata = fs::symlink_metadata(&path).map_err(|error| PnpmError::Io {
            path: path.clone(),
            message: format!("failed to inspect pnpm index entry: {error}"),
        })?;
        if metadata.file_type().is_symlink() {
            // Never follow links inside the read-only pnpm store tree.
            continue;
        }
        if metadata.is_dir() {
            collect_index_files(&path, out)?;
        } else if metadata.is_file() && path.extension().and_then(|ext| ext.to_str()) == Some("json") {
            out.push(path);
        }
    }
    Ok(())
}

fn validate_relative_path(relative: &str) -> Result<(), PnpmError> {
    if relative.is_empty() {
        return Err(PnpmError::InvalidPath {
            path: relative.to_owned(),
            message: "path must not be empty".to_owned(),
        });
    }
    if relative.contains('\0') {
        return Err(PnpmError::InvalidPath {
            path: relative.to_owned(),
            message: "path contains a NUL byte".to_owned(),
        });
    }
    if relative.chars().any(char::is_control) {
        return Err(PnpmError::InvalidPath {
            path: relative.to_owned(),
            message: "path contains a control character".to_owned(),
        });
    }
    if relative.contains('\\') {
        return Err(PnpmError::InvalidPath {
            path: relative.to_owned(),
            message: "path contains a backslash; use POSIX `/` separators".to_owned(),
        });
    }
    if relative.contains(':') {
        return Err(PnpmError::InvalidPath {
            path: relative.to_owned(),
            message: "path contains a colon (drive prefix or scheme); expected a package-relative POSIX path"
                .to_owned(),
        });
    }
    if relative.starts_with('/') {
        return Err(PnpmError::InvalidPath {
            path: relative.to_owned(),
            message: "path must be relative, not absolute".to_owned(),
        });
    }
    for segment in relative.split('/') {
        if segment.is_empty() {
            return Err(PnpmError::InvalidPath {
                path: relative.to_owned(),
                message: "path contains an empty component".to_owned(),
            });
        }
        if segment == "." || segment == ".." {
            return Err(PnpmError::InvalidPath {
                path: relative.to_owned(),
                message: format!("path contains a `{segment}` component"),
            });
        }
    }
    Ok(())
}

fn relative_to_pathbuf(relative: &str) -> Result<PathBuf, PnpmError> {
    validate_relative_path(relative)?;
    let mut path = PathBuf::new();
    for segment in relative.split('/') {
        path.push(segment);
    }
    Ok(path)
}

fn is_layout_version_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('v') else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|byte| byte.is_ascii_digit())
}

fn unsupported_version(path: &Path, found: &str) -> PnpmError {
    PnpmError::UnsupportedLayout {
        path: path.to_path_buf(),
        detail: format!("pnpm store layout `{found}` is not supported; supported layouts: {SUPPORTED_LAYOUT_VERSION}"),
    }
}

fn validate_layout_dir(version_dir: &Path) -> Result<(), PnpmError> {
    for subdirectory in ["index", "files"] {
        let candidate = version_dir.join(subdirectory);
        match fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Err(PnpmError::UnsupportedLayout {
                    path: version_dir.to_path_buf(),
                    detail: format!(
                        "`{subdirectory}` exists but is not a directory; expected `{SUPPORTED_LAYOUT_VERSION}/index/` and `{SUPPORTED_LAYOUT_VERSION}/files/`"
                    ),
                });
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PnpmError::UnsupportedLayout {
                    path: version_dir.to_path_buf(),
                    detail: format!(
                        "missing `{subdirectory}/` directory; expected `{SUPPORTED_LAYOUT_VERSION}/index/` and `{SUPPORTED_LAYOUT_VERSION}/files/`"
                    ),
                });
            }
            Err(error) => {
                return Err(PnpmError::Io {
                    path: candidate,
                    message: format!("failed to inspect pnpm store subdirectory: {error}"),
                });
            }
        }
    }
    Ok(())
}

fn invalid_index(path: &Path, message: impl Into<String>) -> PnpmError {
    PnpmError::InvalidIndex {
        path: path.to_path_buf(),
        message: message.into(),
    }
}

fn strip_yaml_quotes(value: &str) -> &str {
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        let first = bytes[0];
        let last = bytes[value.len() - 1];
        if first == last && (first == b'"' || first == b'\'') {
            return &value[1..value.len() - 1];
        }
    }
    value
}

fn non_empty_path(path: Option<&Path>) -> Option<&Path> {
    path.filter(|path| !path.as_os_str().is_empty())
}

fn write_import_record(path: &Path, record: &PnpmImportRecord<'_>) -> Result<(), PnpmError> {
    let mut text = serde_json::to_string_pretty(record).map_err(|error| {
        PnpmError::Store(format!(
            "failed to serialize pnpm import record `{}`: {error}",
            path.display()
        ))
    })?;
    text.push('\n');
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|error| PnpmError::Io {
            path: parent.to_path_buf(),
            message: format!("failed to create pnpm import record directory: {error}"),
        })?;
    }
    fs::write(path, text).map_err(|error| PnpmError::Io {
        path: path.to_path_buf(),
        message: format!("failed to write pnpm import record: {error}"),
    })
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
    use crate::integrity::{sri_sha1, sri_sha512};
    use crate::store::Store;
    use serde_json::json;

    const PACKAGE_JSON: &[u8] =
        b"{\"name\":\"demo\",\"version\":\"1.0.0\",\"type\":\"module\",\"main\":\"index.js\"}\n";
    const INDEX_JS: &[u8] = b"export { helper } from \"./lib/helper.js\";\nexport const answer = 42;\n";
    const HELPER_JS: &[u8] = b"export const helper = () => \"ok\";\n";
    const DATA_JSON: &[u8] = b"{\n  \"value\": 7\n}\n";
    const TOOL_JS: &[u8] = b"#!/usr/bin/env node\nconsole.log(\"tool\");\n";

    fn must<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    struct PnpmFixture {
        directory: tempfile::TempDir,
        store_base: PathBuf,
        version_root: PathBuf,
    }

    impl PnpmFixture {
        fn new() -> Self {
            let directory = must(tempfile::tempdir(), "create temp directory");
            let store_base = directory.path().join("pnpm").join("store");
            let version_root = store_base.join(SUPPORTED_LAYOUT_VERSION);
            must(
                fs::create_dir_all(version_root.join("index")),
                "create pnpm index directory",
            );
            must(
                fs::create_dir_all(version_root.join("files")),
                "create pnpm files directory",
            );
            Self {
                directory,
                store_base,
                version_root,
            }
        }

        fn korvid_store(&self) -> Store {
            Store::open(self.directory.path().join("korvid-home"))
        }

        fn write_index(&self, identity: &str, suffix: &str, value: &Value) -> PathBuf {
            let digest = sha512_hex(identity.as_bytes());
            let (prefix, rest) = digest.split_at(2);
            self.write_index_at(prefix, rest, suffix, value)
        }

        fn write_index_at(&self, prefix: &str, rest: &str, suffix: &str, value: &Value) -> PathBuf {
            let directory = self.version_root.join("index").join(prefix);
            must(fs::create_dir_all(&directory), "create pnpm index prefix directory");
            let path = directory.join(format!("{rest}-{suffix}.json"));
            write_json(&path, value);
            path
        }

        fn store_content(&self, bytes: &[u8], mode: Option<u32>) -> String {
            let path = pnpm_content_path(&self.version_root, bytes, mode);
            write_content_at(&path, bytes);
            sri_sha512(bytes)
        }

        fn file_entry(&self, bytes: &[u8], mode: u32) -> Value {
            let integrity = self.store_content(bytes, Some(mode));
            file_entry(&integrity, bytes.len(), mode)
        }

        fn assert_pnpm_store_unchanged(&self, before: &BTreeMap<String, Vec<u8>>) {
            assert_eq!(
                &walk_tree(&self.store_base),
                before,
                "the pnpm store must only ever be read"
            );
        }
    }

    fn write_json(path: &Path, value: &Value) {
        let text = must(serde_json::to_string_pretty(value), "serialize JSON");
        must(fs::write(path, text), "write JSON file");
    }

    fn write_content_at(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            must(fs::create_dir_all(parent), "create pnpm content directory");
        }
        must(fs::write(path, bytes), "write pnpm content file");
    }

    fn pnpm_content_path(version_root: &Path, bytes: &[u8], mode: Option<u32>) -> PathBuf {
        let digest = sha512_hex(bytes);
        let (prefix, rest) = digest.split_at(2);
        let second = if mode.is_some_and(|mode| mode & 0o111 != 0) {
            format!("{rest}-exec")
        } else {
            rest.to_owned()
        };
        version_root.join("files").join(prefix).join(second)
    }

    fn file_entry(integrity: &str, size: usize, mode: u32) -> Value {
        json!({
            "integrity": integrity,
            "size": size,
            "mode": mode,
            "checkedAt": 1_735_000_000_000u64,
        })
    }

    fn index_json(name: &str, version: &str, files: &[(&str, Value)]) -> Value {
        let mut map = serde_json::Map::new();
        for (relative, entry) in files {
            map.insert((*relative).to_owned(), entry.clone());
        }
        json!({
            "name": name,
            "version": version,
            "files": Value::Object(map),
            "requiresBuild": false,
        })
    }

    fn walk_tree(root: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut files = BTreeMap::new();
        walk_tree_inner(root, Path::new(""), &mut files);
        files
    }

    fn walk_tree_inner(root: &Path, relative: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        let directory = root.join(relative);
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(error) => panic!("read directory `{}`: {error}", directory.display()),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => panic!("read directory entry in `{}`: {error}", directory.display()),
            };
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(error) => panic!("inspect `{}`: {error}", entry.path().display()),
            };
            let child_relative = relative.join(entry.file_name());
            if file_type.is_dir() {
                walk_tree_inner(root, &child_relative, files);
            } else {
                let bytes = must(fs::read(entry.path()), "read tree file");
                let key = child_relative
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

    fn expected_tree_digest(files: &[(&str, &[u8])]) -> String {
        let mut sorted: BTreeMap<&str, &[u8]> = BTreeMap::new();
        for (relative, bytes) in files {
            sorted.insert(relative, bytes);
        }
        let mut manifest = String::new();
        for (relative, bytes) in sorted {
            manifest.push_str(relative);
            manifest.push('\0');
            manifest.push_str(&sri_sha512(bytes));
            manifest.push('\n');
        }
        sha512_hex(manifest.as_bytes())
    }

    fn korvid_tmp_entries(store: &Store) -> usize {
        match fs::read_dir(store.tmp_dir()) {
            Ok(entries) => match entries.collect::<Result<Vec<_>, _>>() {
                Ok(items) => items.len(),
                Err(error) => panic!("read Korvid temp directory entries: {error}"),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => panic!("read Korvid temp directory: {error}"),
        }
    }

    fn assert_nothing_installed(store: &Store, key: &str, integrity: &str) {
        assert!(
            !must(store.package_exists(key, integrity), "check package existence"),
            "failed import must not create the Korvid package directory"
        );
        assert_eq!(korvid_tmp_entries(store), 0, "Korvid staging must be cleaned");
    }

    #[test]
    fn imports_a_v10_package_and_records_provenance() {
        let fixture = PnpmFixture::new();
        let files = [
            ("assets/data.json", DATA_JSON, 420u32),
            ("bin/tool.js", TOOL_JS, 493u32),
            ("index.js", INDEX_JS, 420u32),
            ("lib/helper.js", HELPER_JS, 420u32),
            ("package.json", PACKAGE_JSON, 420u32),
        ];
        let mut entries = Vec::new();
        let mut expected_files = BTreeMap::new();
        for (relative, bytes, mode) in files {
            entries.push((relative, fixture.file_entry(bytes, mode)));
            expected_files.insert(relative.to_owned(), bytes.to_vec());
        }
        let index_path = fixture.write_index("demo@1.0.0", "demo-1.0.0", &index_json("demo", "1.0.0", &entries));
        assert!(index_path.is_file());
        assert!(
            pnpm_content_path(&fixture.version_root, TOOL_JS, Some(493))
                .to_string_lossy()
                .ends_with("-exec")
        );

        let before = walk_tree(&fixture.store_base);
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"registry tarball for demo@1.0.0");
        let mut pnpm = must(PnpmStore::open(&fixture.store_base), "open pnpm store");
        assert_eq!(pnpm.root(), fixture.version_root.as_path());

        let imported = must(
            pnpm.import_package("demo", "1.0.0", "demo@1.0.0", &registry_integrity, &store),
            "import package",
        );
        assert_eq!(imported.key, "demo@1.0.0");
        assert_eq!(imported.files, 5);
        assert_eq!(imported.version_root, fixture.version_root);
        let expected_digest = expected_tree_digest(&[
            ("assets/data.json", DATA_JSON),
            ("bin/tool.js", TOOL_JS),
            ("index.js", INDEX_JS),
            ("lib/helper.js", HELPER_JS),
            ("package.json", PACKAGE_JSON),
        ]);
        assert_eq!(imported.tree_digest_hex, expected_digest);
        assert_eq!(imported.tree_digest_hex.len(), 128);

        let package_dir = must(
            store.package_dir("demo@1.0.0", &registry_integrity),
            "Korvid package directory",
        );
        assert_eq!(walk_tree(&package_dir), expected_files);
        assert_eq!(korvid_tmp_entries(&store), 0);

        let record_path = must(
            store.pnpm_import_record_path("demo@1.0.0", &imported.tree_digest_hex),
            "record path",
        );
        assert!(record_path.starts_with(store.store_dir().join("imports")));
        assert!(!record_path.starts_with(store.packages_dir()));
        let record_text = must(fs::read_to_string(&record_path), "read record");
        assert!(record_text.ends_with('\n'), "record must end with a newline");
        assert!(record_text.contains('\n'), "record must be pretty-printed");
        let record: Value = must(serde_json::from_str(&record_text), "parse record");
        assert_eq!(record["key"].as_str(), Some("demo@1.0.0"));
        assert_eq!(record["name"].as_str(), Some("demo"));
        assert_eq!(record["version"].as_str(), Some("1.0.0"));
        assert_eq!(record["treeDigest"].as_str(), Some(imported.tree_digest_hex.as_str()));
        assert_eq!(record["fileCount"], json!(5));
        assert_eq!(
            record["storeRoot"].as_str(),
            Some(fixture.version_root.display().to_string().as_str())
        );

        must(fs::write(package_dir.join("sentinel.txt"), b"kept"), "write sentinel");
        let second = must(
            pnpm.import_package("demo", "1.0.0", "demo@1.0.0", &registry_integrity, &store),
            "import package again",
        );
        assert_eq!(second, imported);
        assert_eq!(
            must(fs::read(package_dir.join("sentinel.txt")), "read sentinel"),
            b"kept",
            "an existing Korvid package directory must be reused"
        );
        fixture.assert_pnpm_store_unchanged(&before);
    }

    #[test]
    fn open_accepts_base_and_version_directories() {
        let fixture = PnpmFixture::new();
        let from_base = must(PnpmStore::open(&fixture.store_base), "open base store");
        assert_eq!(from_base.root(), fixture.version_root.as_path());
        let from_version = must(PnpmStore::open(&fixture.version_root), "open version dir");
        assert_eq!(from_version.root(), fixture.version_root.as_path());
    }

    #[test]
    fn open_rejects_unknown_layouts_and_missing_subdirectories() {
        let fixture = PnpmFixture::new();

        let v9 = fixture.directory.path().join("old-store").join("v9");
        must(fs::create_dir_all(v9.join("index")), "create v9 index");
        must(fs::create_dir_all(v9.join("files")), "create v9 files");
        let base = match v9.parent() {
            Some(parent) => parent,
            None => panic!("v9 path should have a parent"),
        };
        match PnpmStore::open(base) {
            Err(PnpmError::UnsupportedLayout { path, detail }) => {
                assert_eq!(path, base);
                assert!(detail.contains("v9"), "{detail}");
                assert!(detail.contains("v10"), "{detail}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("unsupported v9 layout should fail"),
        }
        match PnpmStore::open(&v9) {
            Err(PnpmError::UnsupportedLayout { detail, .. }) => {
                assert!(detail.contains("v9"), "{detail}");
                assert!(detail.contains("v10"), "{detail}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("unsupported v9 layout should fail"),
        }

        let non_store = fixture.directory.path().join("not-a-store");
        must(fs::create_dir_all(&non_store), "create non-store directory");
        match PnpmStore::open(&non_store) {
            Err(PnpmError::UnsupportedLayout { path, detail }) => {
                assert_eq!(path, non_store);
                assert!(detail.contains("v10"), "{detail}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("non-store directory should fail"),
        }

        let missing_index = fixture.directory.path().join("missing-index").join("v10");
        must(fs::create_dir_all(missing_index.join("files")), "create files only");
        match PnpmStore::open(&missing_index) {
            Err(PnpmError::UnsupportedLayout { detail, .. }) => {
                assert!(detail.contains("index"), "{detail}");
                assert!(detail.contains("v10"), "{detail}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("missing index directory should fail"),
        }

        let missing_files = fixture.directory.path().join("missing-files").join("v10");
        must(fs::create_dir_all(missing_files.join("index")), "create index only");
        match PnpmStore::open(&missing_files) {
            Err(PnpmError::UnsupportedLayout { detail, .. }) => {
                assert!(detail.contains("files"), "{detail}");
                assert!(detail.contains("v10"), "{detail}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("missing files directory should fail"),
        }

        let missing = fixture.directory.path().join("does-not-exist");
        match PnpmStore::open(&missing) {
            Err(PnpmError::UnsupportedLayout { path, detail }) => {
                assert_eq!(path, missing);
                assert!(detail.contains("does not exist"), "{detail}");
                assert!(detail.contains("v10"), "{detail}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("nonexistent store path should fail"),
        }
    }

    #[test]
    fn reports_missing_package_and_malformed_index() {
        let fixture = PnpmFixture::new();
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store");
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"registry");
        match pnpm.import_package("missing", "1.0.0", "missing@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::PackageNotFound { name, version }) => {
                assert_eq!(name, "missing");
                assert_eq!(version, "1.0.0");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("missing package should fail, imported {imported:?}"),
        }

        let bad_path = fixture.write_index_at("aa", &"a".repeat(126), "broken", &json!({ "not": "json" }));
        let before_store = walk_tree(&fixture.store_base);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store again");
        match pnpm.import_package("anything", "1.0.0", "anything@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::InvalidIndex { path, message }) => {
                assert_eq!(path, bad_path);
                assert!(message.contains("name"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("malformed index should fail, imported {imported:?}"),
        }
        fixture.assert_pnpm_store_unchanged(&before_store);
        must(fs::remove_file(&bad_path), "remove malformed index");

        let malformed_path = fixture.write_index_at("bb", &"b".repeat(126), "broken", &json!([]));
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store third time");
        match pnpm.import_package("anything", "1.0.0", "anything@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::InvalidIndex { path, .. }) => assert_eq!(path, malformed_path),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("non-object index should fail, imported {imported:?}"),
        }
        must(fs::remove_file(&malformed_path), "remove non-object index");

        let text_path = fixture.version_root.join("index").join("zz").join("garbage.json");
        if let Some(parent) = text_path.parent() {
            must(fs::create_dir_all(parent), "create malformed index directory");
        }
        must(fs::write(&text_path, b"{ this is not json"), "write malformed index");
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store fourth time");
        match pnpm.import_package("anything", "1.0.0", "anything@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::InvalidIndex { path, message }) => {
                assert_eq!(path, text_path);
                assert!(message.contains("JSON"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("malformed JSON index should fail, imported {imported:?}"),
        }
    }

    #[test]
    fn duplicate_index_entries_resolve_to_first_in_sorted_order() {
        let fixture = PnpmFixture::new();
        let first_bytes = b"export const which = \"first\";\n";
        let second_bytes = b"export const which = \"second\";\n";
        let first_sri = fixture.store_content(first_bytes, Some(420));
        let second_sri = fixture.store_content(second_bytes, Some(420));
        let first = index_json(
            "dup",
            "1.0.0",
            &[("index.js", file_entry(&first_sri, first_bytes.len(), 420))],
        );
        let second = index_json(
            "dup",
            "1.0.0",
            &[("index.js", file_entry(&second_sri, second_bytes.len(), 420))],
        );
        fixture.write_index_at("00", &"0".repeat(126), "first-in-name", &first);
        fixture.write_index_at("ff", &"f".repeat(126), "second-in-name", &second);

        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"duplicate registry");
        let mut pnpm = must(PnpmStore::open(&fixture.store_base), "open pnpm store");
        let imported = must(
            pnpm.import_package("dup", "1.0.0", "dup@1.0.0", &registry_integrity, &store),
            "import duplicate entry",
        );
        assert_eq!(imported.files, 1);
        let package_dir = must(
            store.package_dir("dup@1.0.0", &registry_integrity),
            "Korvid package directory",
        );
        assert_eq!(
            must(fs::read(package_dir.join("index.js")), "read imported index.js"),
            first_bytes,
            "the lexicographically first index path must win"
        );
    }

    #[test]
    fn rejects_non_sha512_integrity_and_invalid_index_shapes() {
        let fixture = PnpmFixture::new();
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"bad index registry");
        let bytes = b"export default 1;\n";
        let good_sri = sri_sha512(bytes);
        let bad_algorithm = sri_sha1(bytes);

        let cases: Vec<(Value, &str)> = vec![
            (
                index_json(
                    "badindex",
                    "1.0.0",
                    &[("index.js", file_entry(&bad_algorithm, bytes.len(), 420))],
                ),
                "sha512",
            ),
            (json!({"name": "badindex", "version": "1.0.0"}), "`files`"),
            (json!({"name": "badindex", "version": "1.0.0", "files": []}), "`files`"),
            (
                json!({"name": "badindex", "version": "1.0.0", "files": {}}),
                "must not be empty",
            ),
            (
                index_json("badindex", "1.0.0", &[("index.js", json!({"size": 3}))]),
                "integrity",
            ),
            (
                index_json(
                    "badindex",
                    "1.0.0",
                    &[("index.js", json!({"integrity": good_sri, "size": -1}))],
                ),
                "`size`",
            ),
            (
                index_json(
                    "badindex",
                    "1.0.0",
                    &[("index.js", json!({"integrity": good_sri, "mode": -4}))],
                ),
                "`mode`",
            ),
            (
                index_json("badindex", "1.0.0", &[("index.js", json!("not an object"))]),
                "must be an object",
            ),
            (
                index_json(
                    "badindex",
                    "1.0.0",
                    &[("index.js", file_entry("not-an-integrity", bytes.len(), 420))],
                ),
                "invalid integrity",
            ),
        ];

        for (value, expected) in cases {
            let index_path = fixture.write_index("badindex@1.0.0", "badindex-1.0.0", &value);
            let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store");
            match pnpm.import_package("badindex", "1.0.0", "badindex@1.0.0", &registry_integrity, &store) {
                Err(PnpmError::InvalidIndex { path, message }) => {
                    assert_eq!(path, index_path);
                    assert!(message.contains(expected), "`{message}` should contain `{expected}`");
                }
                Err(error) => panic!("unexpected error variant for `{expected}`: {error}"),
                Ok(imported) => panic!("invalid index should fail, imported {imported:?}"),
            }
            assert_nothing_installed(&store, "badindex@1.0.0", &registry_integrity);
        }
    }

    #[test]
    fn rejects_non_canonical_package_paths() {
        let fixture = PnpmFixture::new();
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"path registry");
        let good_sri = sri_sha512(b"x");
        let cases = [
            ("", "empty"),
            ("../evil.js", "`..`"),
            ("/absolute.js", "absolute"),
            ("lib\\evil.js", "backslash"),
            ("C:/evil.js", "colon"),
            ("./index.js", "`.` component"),
            ("lib/../evil.js", "`..`"),
            ("lib//evil.js", "empty component"),
            ("lib/", "empty component"),
            ("bad\nname.js", "control"),
            ("bad\u{0}name.js", "NUL"),
        ];
        for (relative, expected) in cases {
            let value = index_json("badpath", "1.0.0", &[(relative, file_entry(&good_sri, 1, 420))]);
            fixture.write_index("badpath@1.0.0", "badpath-1.0.0", &value);
            let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store");
            match pnpm.import_package("badpath", "1.0.0", "badpath@1.0.0", &registry_integrity, &store) {
                Err(PnpmError::InvalidPath { path, message }) => {
                    assert_eq!(path, relative);
                    assert!(
                        message.contains(expected),
                        "`{message}` should contain `{expected}` for `{relative:?}`"
                    );
                }
                Err(error) => panic!("unexpected error variant for `{relative:?}`: {error}"),
                Ok(imported) => panic!("invalid path `{relative:?}` should fail, imported {imported:?}"),
            }
            assert_nothing_installed(&store, "badpath@1.0.0", &registry_integrity);
        }
    }

    #[test]
    fn rejects_size_and_hash_mismatches_before_installing() {
        let fixture = PnpmFixture::new();
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"integrity registry");

        let bytes = b"export const size = 1;\n";
        let sri = fixture.store_content(bytes, Some(420));
        let size_value = index_json(
            "badsize",
            "1.0.0",
            &[("index.js", file_entry(&sri, bytes.len() + 10, 420))],
        );
        fixture.write_index("badsize@1.0.0", "badsize-1.0.0", &size_value);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store");
        match pnpm.import_package("badsize", "1.0.0", "badsize@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::SizeMismatch { path, expected, actual }) => {
                assert_eq!(path, "index.js");
                assert_eq!(expected, bytes.len() as u64 + 10);
                assert_eq!(actual, bytes.len() as u64);
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("size mismatch should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "badsize@1.0.0", &registry_integrity);

        let original = b"export const tampered = false;\n";
        let tampered = b"export const tampered = true!;\n";
        assert_eq!(original.len(), tampered.len());
        let original_sri = sri_sha512(original);
        let content_path = pnpm_content_path(&fixture.version_root, original, Some(420));
        write_content_at(&content_path, tampered);
        let hash_value = index_json(
            "badhash",
            "1.0.0",
            &[("index.js", file_entry(&original_sri, original.len(), 420))],
        );
        fixture.write_index("badhash@1.0.0", "badhash-1.0.0", &hash_value);
        let before = walk_tree(&fixture.store_base);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store again");
        match pnpm.import_package("badhash", "1.0.0", "badhash@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::IntegrityMismatch { path, expected, actual }) => {
                assert_eq!(path, "index.js");
                assert_eq!(expected, sha512_hex(original));
                assert_eq!(actual, sha512_hex(tampered));
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("hash mismatch should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "badhash@1.0.0", &registry_integrity);
        fixture.assert_pnpm_store_unchanged(&before);
    }

    #[test]
    fn resolves_executable_content_paths_and_reports_missing_content() {
        let fixture = PnpmFixture::new();
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"exec registry");
        let bytes = b"#!/usr/bin/env node\n";

        // Index says executable (mode 493), but only the non-exec variant exists.
        let non_exec_sri = fixture.store_content(bytes, Some(420));
        let expected_exec_path = pnpm_content_path(&fixture.version_root, bytes, Some(493));
        assert!(expected_exec_path.to_string_lossy().ends_with("-exec"));
        let missing_exec = index_json(
            "missingexec",
            "1.0.0",
            &[("bin/tool.js", file_entry(&non_exec_sri, bytes.len(), 493))],
        );
        fixture.write_index("missingexec@1.0.0", "missingexec-1.0.0", &missing_exec);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store");
        match pnpm.import_package("missingexec", "1.0.0", "missingexec@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::MissingContent { path, relative }) => {
                assert_eq!(path, expected_exec_path);
                assert_eq!(relative, "bin/tool.js");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("missing -exec content should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "missingexec@1.0.0", &registry_integrity);

        // Index says non-executable (mode 420), but only the -exec variant exists.
        let second_bytes = b"#!/usr/bin/env node\nconsole.log(\"second\");\n";
        let exec_sri = fixture.store_content(second_bytes, Some(493));
        let expected_plain_path = pnpm_content_path(&fixture.version_root, second_bytes, Some(420));
        let missing_plain = index_json(
            "missingplain",
            "1.0.0",
            &[("bin/tool.js", file_entry(&exec_sri, second_bytes.len(), 420))],
        );
        fixture.write_index("missingplain@1.0.0", "missingplain-1.0.0", &missing_plain);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store again");
        match pnpm.import_package(
            "missingplain",
            "1.0.0",
            "missingplain@1.0.0",
            &registry_integrity,
            &store,
        ) {
            Err(PnpmError::MissingContent { path, relative }) => {
                assert_eq!(path, expected_plain_path);
                assert_eq!(relative, "bin/tool.js");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("missing non-exec content should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "missingplain@1.0.0", &registry_integrity);

        // A completely absent content file and a directory at the content path
        // are also reported clearly.
        let absent_bytes = b"export const absent = true;\n";
        let absent_sri = sri_sha512(absent_bytes);
        let absent_value = index_json(
            "absent",
            "1.0.0",
            &[("index.js", file_entry(&absent_sri, absent_bytes.len(), 420))],
        );
        fixture.write_index("absent@1.0.0", "absent-1.0.0", &absent_value);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store third time");
        match pnpm.import_package("absent", "1.0.0", "absent@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::MissingContent { path, relative }) => {
                assert_eq!(relative, "index.js");
                assert!(path.starts_with(fixture.version_root.join("files")));
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("absent content should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "absent@1.0.0", &registry_integrity);

        let dir_bytes = b"export const directory = false;\n";
        let dir_sri = sri_sha512(dir_bytes);
        let dir_content_path = pnpm_content_path(&fixture.version_root, dir_bytes, Some(420));
        must(
            fs::create_dir_all(&dir_content_path),
            "create directory at content path",
        );
        let dir_value = index_json(
            "directory",
            "1.0.0",
            &[("index.js", file_entry(&dir_sri, dir_bytes.len(), 420))],
        );
        fixture.write_index("directory@1.0.0", "directory-1.0.0", &dir_value);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store fourth time");
        match pnpm.import_package("directory", "1.0.0", "directory@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::Io { path, message }) => {
                assert_eq!(path, dir_content_path);
                assert!(message.contains("not a regular file"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("directory content should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "directory@1.0.0", &registry_integrity);
    }

    #[test]
    fn reads_store_dir_from_modules_yaml() {
        let directory = must(tempfile::tempdir(), "create temp directory");
        let project = directory.path();
        let node_modules = project.join("node_modules");
        must(fs::create_dir_all(&node_modules), "create node_modules");
        let modules_yaml = node_modules.join(".modules.yaml");

        assert_eq!(store_dir_from_modules_yaml(project), None);

        let absolute = project.join("elsewhere").join("pnpm-store");
        let text = format!(
            "hoistPattern:\n  - '*'\npackageManager: pnpm@10.28.2\nstoreDir: {}\nvirtualStoreDir: node_modules/.pnpm\n",
            absolute.display()
        );
        must(fs::write(&modules_yaml, text), "write modules yaml unquoted");
        assert_eq!(store_dir_from_modules_yaml(project), Some(absolute.clone()));

        must(
            fs::write(&modules_yaml, format!("storeDir: '{}'\n", absolute.display())),
            "write modules yaml single quoted",
        );
        assert_eq!(store_dir_from_modules_yaml(project), Some(absolute.clone()));

        must(
            fs::write(&modules_yaml, format!("storeDir: \"{}\"\n", absolute.display())),
            "write modules yaml double quoted",
        );
        assert_eq!(store_dir_from_modules_yaml(project), Some(absolute));

        must(
            fs::write(
                &modules_yaml,
                "packageManager: pnpm@10.28.2\nstoreDir: relative/pnpm-store\n",
            ),
            "write modules yaml relative",
        );
        assert_eq!(
            store_dir_from_modules_yaml(project),
            Some(project.join("relative").join("pnpm-store"))
        );

        must(fs::write(&modules_yaml, "storeDir:\n"), "write empty storeDir");
        assert_eq!(store_dir_from_modules_yaml(project), None);

        must(fs::write(&modules_yaml, "storeDir: \"   \"\n"), "write blank storeDir");
        assert_eq!(store_dir_from_modules_yaml(project), None);

        must(
            fs::write(&modules_yaml, "nested:\n  storeDir: /not/top-level\n"),
            "write nested storeDir",
        );
        assert_eq!(store_dir_from_modules_yaml(project), None);
    }

    #[test]
    fn builds_default_pnpm_store_candidates_per_platform() {
        let local = Path::new("/local/appdata");
        assert_eq!(
            default_pnpm_store_candidates(Platform::Windows, Some(local), None, None),
            vec![local.join("pnpm").join("store")]
        );
        assert!(default_pnpm_store_candidates(Platform::Windows, None, Some(Path::new("/home/u")), None).is_empty());

        let home = Path::new("/Users/demo");
        assert_eq!(
            default_pnpm_store_candidates(Platform::MacOs, None, Some(home), None),
            vec![home.join("Library").join("pnpm").join("store")]
        );
        assert!(default_pnpm_store_candidates(Platform::MacOs, None, None, None).is_empty());

        let xdg = Path::new("/xdg/data");
        let home = Path::new("/home/demo");
        assert_eq!(
            default_pnpm_store_candidates(Platform::Linux, None, Some(home), Some(xdg)),
            vec![
                xdg.join("pnpm").join("store"),
                home.join(".local").join("share").join("pnpm").join("store"),
            ]
        );
        assert_eq!(
            default_pnpm_store_candidates(Platform::Linux, None, Some(home), None),
            vec![home.join(".local").join("share").join("pnpm").join("store")]
        );
        assert_eq!(
            default_pnpm_store_candidates(Platform::Linux, None, None, Some(xdg)),
            vec![xdg.join("pnpm").join("store")]
        );
        let shared = home.join(".local").join("share");
        assert_eq!(
            default_pnpm_store_candidates(Platform::Linux, None, Some(home), Some(&shared)),
            vec![shared.join("pnpm").join("store")],
            "duplicate candidates must be removed deterministically"
        );
        assert!(
            default_pnpm_store_candidates(Platform::Linux, None, Some(Path::new("")), Some(Path::new(""))).is_empty()
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinked_pnpm_content_files() {
        use std::os::unix::fs::symlink;

        let fixture = PnpmFixture::new();
        let store = fixture.korvid_store();
        let registry_integrity = sri_sha512(b"symlink registry");
        let bytes = b"export const linked = true;\n";
        let sri = sri_sha512(bytes);
        let content_path = pnpm_content_path(&fixture.version_root, bytes, Some(420));
        if let Some(parent) = content_path.parent() {
            must(fs::create_dir_all(parent), "create content dir");
        }
        let target = fixture.directory.path().join("real-content.js");
        must(fs::write(&target, bytes), "write symlink target");
        must(symlink(&target, &content_path), "create content symlink");
        let value = index_json(
            "symlinked",
            "1.0.0",
            &[("index.js", file_entry(&sri, bytes.len(), 420))],
        );
        fixture.write_index("symlinked@1.0.0", "symlinked-1.0.0", &value);
        let mut pnpm = must(PnpmStore::open(&fixture.version_root), "open pnpm store");
        match pnpm.import_package("symlinked", "1.0.0", "symlinked@1.0.0", &registry_integrity, &store) {
            Err(PnpmError::Io { path, message }) => {
                assert_eq!(path, content_path);
                assert!(message.contains("symlink"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(imported) => panic!("symlinked content should fail, imported {imported:?}"),
        }
        assert_nothing_installed(&store, "symlinked@1.0.0", &registry_integrity);
    }
}
