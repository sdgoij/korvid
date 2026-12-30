//! npm registry metadata client and cache (docs/dependencies.md).
//!
//! Packuments are fetched in npm's abbreviated metadata format with
//! `Accept: application/vnd.npm.install-v1+json` and cached as JSON envelopes
//! carrying the `ETag`/`Last-Modified` validators. Online fetches revalidate
//! with conditional requests; offline fetches only read the cache. Transport is
//! behind [`RegistryTransport`] so tests never perform network I/O.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::DepError;
use crate::integrity::parse_integrity;
use crate::store::escape_package_key;

const ABBREVIATED_ACCEPT: &str = "application/vnd.npm.install-v1+json";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_PACKUMENT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_REDIRECTS: u32 = 10;

/// Abbreviated packument metadata for one package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Packument {
    pub name: Option<String>,
    #[serde(rename = "dist-tags", alias = "dist_tags")]
    pub dist_tags: BTreeMap<String, String>,
    pub versions: BTreeMap<String, PackageVersion>,
}

impl Packument {
    /// Look up one exact version entry.
    pub fn version(&self, version: &str) -> Option<&PackageVersion> {
        self.versions.get(version)
    }

    /// The sorted list of published version strings.
    pub fn version_list(&self) -> Vec<&str> {
        self.versions.keys().map(String::as_str).collect()
    }

    /// Look up a dist-tag (for example `latest` or `next`).
    pub fn dist_tag(&self, tag: &str) -> Option<&str> {
        self.dist_tags.get(tag).map(String::as_str)
    }
}

/// One version entry in a packument, with the fields resolution and
/// installation need.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PackageVersion {
    pub name: Option<String>,
    pub version: Option<String>,
    pub dependencies: BTreeMap<String, String>,
    pub optional_dependencies: BTreeMap<String, String>,
    pub peer_dependencies: BTreeMap<String, String>,
    pub peer_dependencies_meta: Option<Value>,
    pub os: Option<Vec<String>>,
    pub cpu: Option<Vec<String>>,
    pub libc: Option<Vec<String>>,
    pub deprecated: Option<Value>,
    pub dist: DistMetadata,
}

impl PackageVersion {
    /// The preferred SRI integrity string for this version's tarball.
    ///
    /// `dist.integrity` wins when present; otherwise a legacy 40-character hex
    /// `dist.shasum` is converted to a `sha1-<base64>` SRI token. Missing or
    /// malformed values are integrity errors.
    pub fn integrity_string(&self) -> Result<String, DepError> {
        if let Some(integrity) = non_empty(self.dist.integrity.as_deref()) {
            parse_integrity(integrity)?;
            return Ok(integrity.to_owned());
        }
        if let Some(shasum) = non_empty(self.dist.shasum.as_deref()) {
            return sha1_hex_to_sri(shasum);
        }
        let value = self
            .dist
            .integrity
            .clone()
            .or_else(|| self.dist.shasum.clone())
            .unwrap_or_else(|| self.dist.tarball.clone());
        Err(DepError::Integrity {
            value,
            message: "package version has neither dist.integrity nor dist.shasum".to_owned(),
        })
    }
}

/// Tarball location and integrity metadata from a packument version entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DistMetadata {
    pub tarball: String,
    pub integrity: Option<String>,
    pub shasum: Option<String>,
}

/// One blocking registry exchange requested by [`Registry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryRequest {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// One blocking registry exchange response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Blocking single-exchange transport seam. Production uses [`UreqTransport`];
/// tests inject a fake and never touch the network.
pub trait RegistryTransport: Send + Sync {
    fn fetch(&self, request: RegistryRequest) -> Result<RegistryResponse, DepError>;
}

impl<T: RegistryTransport + ?Sized> RegistryTransport for Arc<T> {
    fn fetch(&self, request: RegistryRequest) -> Result<RegistryResponse, DepError> {
        (**self).fetch(request)
    }
}

/// Production transport using Korvid's blocking `ureq` client.
pub struct UreqTransport {
    agent: ureq::Agent,
}

impl UreqTransport {
    /// Build the HTTP agent without performing any I/O.
    pub fn new() -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .max_redirects(MAX_REDIRECTS)
            .timeout_connect(Some(CONNECT_TIMEOUT))
            .timeout_per_read(Some(READ_TIMEOUT))
            .build();
        Self {
            agent: config.new_agent(),
        }
    }
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl RegistryTransport for UreqTransport {
    fn fetch(&self, request: RegistryRequest) -> Result<RegistryResponse, DepError> {
        let mut builder = ureq::http::Request::builder().method("GET").uri(request.url.as_str());
        for (name, value) in &request.headers {
            let header_name = ureq::http::header::HeaderName::from_bytes(name.as_bytes())
                .map_err(|error| DepError::Registry(format!("invalid registry header name `{name}`: {error}")))?;
            let header_value = ureq::http::header::HeaderValue::from_str(value)
                .map_err(|error| DepError::Registry(format!("invalid value for registry header `{name}`: {error}")))?;
            builder = builder.header(header_name, header_value);
        }
        let http_request = builder.body(()).map_err(|error| {
            DepError::Registry(format!(
                "failed to build registry request for `{}`: {error}",
                request.url
            ))
        })?;
        let response = self
            .agent
            .run(http_request)
            .map_err(|error| DepError::Registry(format!("registry request to `{}` failed: {error}", request.url)))?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        let mut body = response.into_body();
        let bytes = body
            .with_config()
            .limit(MAX_PACKUMENT_BYTES)
            .read_to_vec()
            .map_err(|error| {
                DepError::Registry(format!(
                    "failed to read registry response from `{}`: {error}",
                    request.url
                ))
            })?;
        Ok(RegistryResponse {
            status,
            headers,
            body: bytes,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Validators {
    etag: Option<String>,
    last_modified: Option<String>,
}

impl Validators {
    fn from_envelope(envelope: &CacheEnvelope) -> Self {
        Self {
            etag: envelope.etag.clone(),
            last_modified: envelope.last_modified.clone(),
        }
    }

    fn apply_response(&mut self, response: &RegistryResponse) {
        if let Some(etag) = response_header(response, "etag") {
            self.etag = Some(etag);
        }
        if let Some(last_modified) = response_header(response, "last-modified") {
            self.last_modified = Some(last_modified);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CacheEnvelope {
    #[serde(default)]
    etag: Option<String>,
    #[serde(default)]
    last_modified: Option<String>,
    body: Value,
}

/// Registry metadata client over a cache root and base URL.
pub struct Registry {
    cache_root: PathBuf,
    base_url: Url,
    offline: bool,
    transport: Arc<dyn RegistryTransport>,
    // Validators refreshed by a 304 live in memory only: 304 responses never
    // rewrite the cache file.
    validators: Mutex<HashMap<String, Validators>>,
}

impl Registry {
    /// Create a registry client with the production `ureq` transport.
    pub fn new(cache_root: impl Into<PathBuf>, base_url: &str, offline: bool) -> Result<Self, DepError> {
        Self::with_transport(cache_root, base_url, offline, UreqTransport::new())
    }

    /// Create a registry client with an injected transport (tests, or callers
    /// supplying their own transport).
    pub fn with_transport<T: RegistryTransport + 'static>(
        cache_root: impl Into<PathBuf>,
        base_url: &str,
        offline: bool,
        transport: T,
    ) -> Result<Self, DepError> {
        let base_url = normalize_base_url(base_url)?;
        Ok(Self {
            cache_root: cache_root.into(),
            base_url,
            offline,
            transport: Arc::new(transport),
            validators: Mutex::new(HashMap::new()),
        })
    }

    /// The normalized registry base URL, always ending with `/`.
    pub fn base_url(&self) -> &str {
        self.base_url.as_str()
    }

    /// The cache directory (`<cache_root>/registry`).
    pub fn cache_dir(&self) -> PathBuf {
        self.cache_root.join("registry")
    }

    /// The cache file path for a package:
    /// `<cache_root>/registry/<host>/<escaped-package-name>.json`.
    pub fn cache_path(&self, name: &str) -> Result<PathBuf, DepError> {
        validate_package_name(name)?;
        let host = host_directory(&self.base_url)?;
        let escaped = escape_package_key(name)?;
        Ok(self.cache_dir().join(host).join(format!("{escaped}.json")))
    }

    /// The packument URL for a package name, encoding scoped names as
    /// `@scope%2Fname`.
    pub fn package_url(&self, name: &str) -> Result<String, DepError> {
        validate_package_name(name)?;
        let encoded = encode_package_name_for_url(name);
        let url = self
            .base_url
            .join(&encoded)
            .map_err(|error| DepError::Registry(format!("failed to build registry URL for `{name}`: {error}")))?;
        Ok(url.into())
    }

    /// Fetch or read the abbreviated packument for `name`.
    ///
    /// Online requests send conditional headers when a cached envelope exists;
    /// a 200 response is validated and written atomically, a 304 reuses the
    /// cached body without rewriting the cache, and a 404 is
    /// [`DepError::PackageNotFound`]. Offline mode only reads the cache.
    pub fn packument(&self, name: &str) -> Result<Packument, DepError> {
        let cache_path = self.cache_path(name)?;
        if self.offline {
            let envelope = match load_cache_envelope(&cache_path, name)? {
                Some(envelope) => envelope,
                None => {
                    return Err(DepError::Registry(format!(
                        "offline: no cached registry metadata for `{name}` at `{}`",
                        cache_path.display()
                    )));
                }
            };
            return parse_cached_body(&envelope, name, &cache_path);
        }

        // A corrupt or unreadable metadata cache is not authoritative online;
        // refetch and replace it after a successful parse.
        let cached = load_cache_envelope(&cache_path, name).ok().flatten();
        let validators = match cached.as_ref() {
            Some(envelope) => self.validators_for(name, Some(envelope))?,
            None => Validators::default(),
        };

        let url = self.package_url(name)?;
        let mut headers = vec![("Accept".to_owned(), ABBREVIATED_ACCEPT.to_owned())];
        if let Some(etag) = validators.etag.as_deref() {
            headers.push(("If-None-Match".to_owned(), etag.to_owned()));
        }
        if let Some(last_modified) = validators.last_modified.as_deref() {
            headers.push(("If-Modified-Since".to_owned(), last_modified.to_owned()));
        }
        let response = self.transport.fetch(RegistryRequest {
            url: url.clone(),
            headers,
        })?;

        match response.status {
            200 => {
                let value: Value = serde_json::from_slice(&response.body).map_err(|error| {
                    DepError::Registry(format!(
                        "failed to parse registry metadata for `{name}` from {url}: {error}"
                    ))
                })?;
                let packument: Packument = serde_json::from_value(value.clone()).map_err(|error| {
                    DepError::Registry(format!(
                        "failed to parse registry metadata for `{name}` from {url}: {error}"
                    ))
                })?;
                let envelope = CacheEnvelope {
                    etag: response_header(&response, "etag"),
                    last_modified: response_header(&response, "last-modified"),
                    body: value,
                };
                write_cache_envelope(&cache_path, &envelope, name)?;
                self.set_validators(
                    name,
                    Validators {
                        etag: envelope.etag,
                        last_modified: envelope.last_modified,
                    },
                )?;
                Ok(packument)
            }
            304 => {
                let Some(envelope) = cached else {
                    return Err(DepError::Registry(format!(
                        "registry returned HTTP 304 for `{name}` from {url} but no cached metadata exists at `{}`",
                        cache_path.display()
                    )));
                };
                let packument = parse_cached_body(&envelope, name, &cache_path)?;
                let mut updated = validators;
                updated.apply_response(&response);
                self.set_validators(name, updated)?;
                Ok(packument)
            }
            404 => Err(DepError::PackageNotFound(name.to_owned())),
            status => Err(DepError::Registry(format!(
                "registry request for `{name}` failed with HTTP {status} from {url}"
            ))),
        }
    }

    fn validators_for(&self, name: &str, cached: Option<&CacheEnvelope>) -> Result<Validators, DepError> {
        let guard = self
            .validators
            .lock()
            .map_err(|_| DepError::Registry("registry validator cache lock poisoned".to_owned()))?;
        if let Some(validators) = guard.get(name) {
            return Ok(validators.clone());
        }
        Ok(cached.map(Validators::from_envelope).unwrap_or_default())
    }

    fn set_validators(&self, name: &str, validators: Validators) -> Result<(), DepError> {
        let mut guard = self
            .validators
            .lock()
            .map_err(|_| DepError::Registry("registry validator cache lock poisoned".to_owned()))?;
        guard.insert(name.to_owned(), validators);
        Ok(())
    }
}

fn normalize_base_url(base_url: &str) -> Result<Url, DepError> {
    let raw = base_url.trim();
    if raw.is_empty() {
        return Err(DepError::Registry("registry URL must not be empty".to_owned()));
    }
    let without_trailing = raw.trim_end_matches('/');
    let candidate = if without_trailing.is_empty() {
        raw
    } else {
        without_trailing
    };
    let mut url = Url::parse(candidate)
        .map_err(|error| DepError::Registry(format!("invalid registry URL `{base_url}`: {error}")))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(DepError::Registry(format!(
            "registry URL `{base_url}` must use http or https (got `{}`)",
            url.scheme()
        )));
    }
    if url.host_str().is_none() {
        return Err(DepError::Registry(format!("registry URL `{base_url}` has no host")));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(DepError::Registry(format!(
            "registry URL `{base_url}` must not contain a query or fragment"
        )));
    }
    {
        let mut segments = url
            .path_segments_mut()
            .map_err(|()| DepError::Registry(format!("invalid registry URL `{base_url}`: cannot be a base")))?;
        segments.pop_if_empty();
        segments.push("");
    }
    Ok(url)
}

fn validate_package_name(name: &str) -> Result<(), DepError> {
    if name.is_empty()
        || name.trim() != name
        || name
            .chars()
            .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err(DepError::Registry(format!("invalid package name `{name}`")));
    }
    if name.contains('\\') {
        return Err(DepError::Registry(format!("invalid package name `{name}`")));
    }
    if name.starts_with('@') {
        let Some((scope, rest)) = name.split_once('/') else {
            return Err(DepError::Registry(format!("invalid scoped package name `{name}`")));
        };
        if scope.len() <= 1 || rest.is_empty() || rest.contains('/') {
            return Err(DepError::Registry(format!("invalid scoped package name `{name}`")));
        }
    } else if name.contains('/') {
        return Err(DepError::Registry(format!("invalid package name `{name}`")));
    }
    Ok(())
}

fn encode_package_name_for_url(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len() + 8);
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'@') {
            encoded.push(char::from(byte));
        } else {
            percent_encode_byte(&mut encoded, byte);
        }
    }
    encoded
}

fn percent_encode_byte(output: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    output.push('%');
    output.push(char::from(HEX[usize::from(byte >> 4)]));
    output.push(char::from(HEX[usize::from(byte & 0x0f)]));
}

fn host_directory(url: &Url) -> Result<String, DepError> {
    let Some(host) = url.host_str() else {
        return Err(DepError::Registry(format!("registry URL `{url}` has no host")));
    };
    let mut directory = String::with_capacity(host.len() + 8);
    for byte in host.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_') {
            directory.push(char::from(byte));
        } else {
            percent_encode_byte(&mut directory, byte);
        }
    }
    if let Some(port) = url.port() {
        directory.push('-');
        directory.push_str(&port.to_string());
    }
    Ok(directory)
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

fn sha1_hex_to_sri(shasum: &str) -> Result<String, DepError> {
    let trimmed = shasum.trim();
    if trimmed.len() != 40 || !trimmed.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(DepError::Integrity {
            value: shasum.to_owned(),
            message: "shasum must be 40 hexadecimal characters".to_owned(),
        });
    }
    let mut digest = Vec::with_capacity(20);
    for pair in trimmed.as_bytes().as_chunks::<2>().0 {
        let Some(high) = hex_nibble(pair[0]) else {
            return Err(DepError::Integrity {
                value: shasum.to_owned(),
                message: "shasum must be 40 hexadecimal characters".to_owned(),
            });
        };
        let Some(low) = hex_nibble(pair[1]) else {
            return Err(DepError::Integrity {
                value: shasum.to_owned(),
                message: "shasum must be 40 hexadecimal characters".to_owned(),
            });
        };
        digest.push((high << 4) | low);
    }
    let sri = format!("sha1-{}", STANDARD.encode(&digest));
    parse_integrity(&sri)?;
    Ok(sri)
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn response_header(response: &RegistryResponse, name: &str) -> Option<String> {
    response
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn load_cache_envelope(path: &Path, package: &str) -> Result<Option<CacheEnvelope>, DepError> {
    match fs::read(path) {
        Ok(bytes) => {
            let envelope: CacheEnvelope = serde_json::from_slice(&bytes).map_err(|error| {
                DepError::Registry(format!(
                    "cached registry metadata for `{package}` at `{}` is corrupt: {error}",
                    path.display()
                ))
            })?;
            Ok(Some(envelope))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DepError::Registry(format!(
            "failed to read cached registry metadata for `{package}` at `{}`: {error}",
            path.display()
        ))),
    }
}

fn parse_cached_body(envelope: &CacheEnvelope, package: &str, path: &Path) -> Result<Packument, DepError> {
    serde_json::from_value::<Packument>(envelope.body.clone()).map_err(|error| {
        DepError::Registry(format!(
            "cached registry metadata for `{package}` at `{}` is corrupt: {error}",
            path.display()
        ))
    })
}

fn write_cache_envelope(path: &Path, envelope: &CacheEnvelope, package: &str) -> Result<(), DepError> {
    let parent = path.parent().ok_or_else(|| {
        DepError::Registry(format!(
            "registry cache path `{}` has no parent directory",
            path.display()
        ))
    })?;
    fs::create_dir_all(parent).map_err(|error| {
        DepError::Registry(format!(
            "failed to create registry cache directory `{}` for `{package}`: {error}",
            parent.display()
        ))
    })?;
    let mut bytes = serde_json::to_vec_pretty(envelope).map_err(|error| {
        DepError::Registry(format!(
            "failed to serialize cached registry metadata for `{package}`: {error}"
        ))
    })?;
    bytes.push(b'\n');
    for _ in 0..8 {
        let candidate = parent.join(unique_temp_name());
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(mut file) => {
                let write_result = file.write_all(&bytes).and_then(|()| file.flush());
                drop(file);
                if let Err(error) = write_result {
                    remove_file_best_effort(&candidate);
                    return Err(DepError::Registry(format!(
                        "failed to write temporary registry cache `{}` for `{package}`: {error}",
                        candidate.display()
                    )));
                }
                match fs::rename(&candidate, path) {
                    Ok(()) => return Ok(()),
                    Err(error) => {
                        remove_file_best_effort(&candidate);
                        return Err(DepError::Registry(format!(
                            "failed to move temporary registry cache `{}` into place at `{}` for `{package}`: {error}",
                            candidate.display(),
                            path.display()
                        )));
                    }
                }
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => {
                return Err(DepError::Registry(format!(
                    "failed to create temporary registry cache in `{}` for `{package}`: {error}",
                    parent.display()
                )));
            }
        }
    }
    Err(DepError::Registry(format!(
        "could not allocate a unique temporary registry cache file in `{}` for `{package}`",
        parent.display()
    )))
}

fn unique_temp_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos());
    format!(".registry-{}-{count}-{nanos}.tmp", process::id())
}

fn remove_file_best_effort(path: &Path) {
    // Cleanup is best-effort: surface the original error rather than masking it.
    let _ = fs::remove_file(path);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::integrity::sri_sha1;
    use std::collections::VecDeque;
    use std::sync::MutexGuard;
    use tempfile::TempDir;

    const PACKUMENT_V1: &str = r#"{
        "name": "zustand",
        "_id": "zustand",
        "dist-tags": { "latest": "5.0.0", "next": "6.0.0-beta.1" },
        "versions": {
            "5.0.0": {
                "name": "zustand",
                "version": "5.0.0",
                "dependencies": { "use-sync-external-store": "^1.2.0" },
                "optionalDependencies": { "fsevents": "^2.3.2" },
                "peerDependencies": { "react": ">=18" },
                "peerDependenciesMeta": { "react": { "optional": true } },
                "os": ["win32", "linux"],
                "cpu": ["x64"],
                "deprecated": false,
                "dist": {
                    "tarball": "https://registry.npmjs.org/zustand/-/zustand-5.0.0.tgz",
                    "integrity": "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==",
                    "shasum": "a9993e364706816aba3e25717850c26c9cd0d89d",
                    "fileCount": 42
                },
                "engines": { "node": ">=18" }
            },
            "4.0.0": {
                "version": "4.0.0",
                "dist": {
                    "tarball": "https://registry.npmjs.org/zustand/-/zustand-4.0.0.tgz",
                    "shasum": "a9993e364706816aba3e25717850c26c9cd0d89d"
                }
            }
        },
        "time": { "created": "2020-01-01T00:00:00.000Z" },
        "readme": "ignored"
    }"#;

    const PACKUMENT_V2: &str = r#"{
        "name": "zustand",
        "dist-tags": { "latest": "6.0.0" },
        "versions": {
            "6.0.0": {
                "version": "6.0.0",
                "dist": {
                    "tarball": "https://registry.npmjs.org/zustand/-/zustand-6.0.0.tgz",
                    "integrity": "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg=="
                }
            }
        }
    }"#;

    const SCOPED_PACKUMENT: &str = r#"{
        "name": "@scope/name",
        "dist-tags": { "latest": "1.0.0" },
        "versions": {
            "1.0.0": {
                "version": "1.0.0",
                "dist": {
                    "tarball": "https://registry.npmjs.org/@scope/name/-/name-1.0.0.tgz",
                    "shasum": "a9993e364706816aba3e25717850c26c9cd0d89d"
                }
            }
        }
    }"#;

    type FakeResponses = Arc<Mutex<VecDeque<Result<RegistryResponse, DepError>>>>;

    #[derive(Clone)]
    struct FakeTransport {
        requests: Arc<Mutex<Vec<RegistryRequest>>>,
        responses: FakeResponses,
    }

    impl FakeTransport {
        fn new(responses: Vec<Result<RegistryResponse, DepError>>) -> Self {
            Self {
                requests: Arc::new(Mutex::new(Vec::new())),
                responses: Arc::new(Mutex::new(VecDeque::from(responses))),
            }
        }

        fn requests(&self) -> Vec<RegistryRequest> {
            lock(&self.requests).clone()
        }
    }

    impl RegistryTransport for FakeTransport {
        fn fetch(&self, request: RegistryRequest) -> Result<RegistryResponse, DepError> {
            lock(&self.requests).push(request);
            let response = lock(&self.responses).pop_front();
            match response {
                Some(response) => response,
                None => Err(DepError::Registry("unexpected transport call".to_owned())),
            }
        }
    }

    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        match mutex.lock() {
            Ok(guard) => guard,
            Err(_) => panic!("mutex poisoned"),
        }
    }

    fn temp_dir() -> TempDir {
        match tempfile::tempdir() {
            Ok(directory) => directory,
            Err(error) => panic!("failed to create temp dir: {error}"),
        }
    }

    fn must<T>(result: Result<T, DepError>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn read_bytes(path: &Path) -> Vec<u8> {
        match fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) => panic!("failed to read `{}`: {error}", path.display()),
        }
    }

    fn response(status: u16, body: &str, headers: &[(&str, &str)]) -> RegistryResponse {
        RegistryResponse {
            status,
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            body: body.as_bytes().to_vec(),
        }
    }

    fn ok_response(body: &str, etag: Option<&str>, last_modified: Option<&str>) -> RegistryResponse {
        let mut headers: Vec<(&str, &str)> = vec![("Content-Type", ABBREVIATED_ACCEPT)];
        if let Some(etag) = etag {
            headers.push(("ETag", etag));
        }
        if let Some(last_modified) = last_modified {
            headers.push(("Last-Modified", last_modified));
        }
        response(200, body, &headers)
    }

    fn registry_with(root: &Path, offline: bool, fake: &FakeTransport) -> Registry {
        must(
            Registry::with_transport(root, "https://registry.npmjs.org/", offline, fake.clone()),
            "registry should construct",
        )
    }

    fn request_header<'a>(request: &'a RegistryRequest, name: &str) -> Option<&'a str> {
        request
            .headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn parses_abbreviated_packument_fixture() {
        let packument: Packument = match serde_json::from_str(PACKUMENT_V1) {
            Ok(packument) => packument,
            Err(error) => panic!("abbreviated packument should parse: {error}"),
        };
        assert_eq!(packument.name.as_deref(), Some("zustand"));
        assert_eq!(packument.dist_tag("latest"), Some("5.0.0"));
        assert_eq!(packument.dist_tag("next"), Some("6.0.0-beta.1"));
        assert_eq!(packument.version_list(), vec!["4.0.0", "5.0.0"]);

        let latest = match packument.version("5.0.0") {
            Some(version) => version,
            None => panic!("5.0.0 should be present"),
        };
        assert_eq!(latest.name.as_deref(), Some("zustand"));
        assert_eq!(latest.version.as_deref(), Some("5.0.0"));
        assert_eq!(
            latest.dependencies.get("use-sync-external-store").map(String::as_str),
            Some("^1.2.0")
        );
        assert_eq!(
            latest.optional_dependencies.get("fsevents").map(String::as_str),
            Some("^2.3.2")
        );
        assert_eq!(latest.peer_dependencies.get("react").map(String::as_str), Some(">=18"));
        assert!(latest.peer_dependencies_meta.is_some());
        assert_eq!(
            latest.os.as_deref(),
            Some(["win32".to_owned(), "linux".to_owned()].as_slice())
        );
        assert_eq!(latest.cpu.as_deref(), Some(["x64".to_owned()].as_slice()));
        assert_eq!(latest.deprecated, Some(Value::Bool(false)));
        assert_eq!(
            latest.dist.tarball,
            "https://registry.npmjs.org/zustand/-/zustand-5.0.0.tgz"
        );
        assert!(latest.dist.integrity.is_some());
        assert!(latest.dist.shasum.is_some());

        let legacy = match packument.version("4.0.0") {
            Some(version) => version,
            None => panic!("4.0.0 should be present"),
        };
        assert!(legacy.dependencies.is_empty());
        assert!(legacy.name.is_none());
        assert!(legacy.dist.integrity.is_none());
        assert_eq!(
            legacy.dist.shasum.as_deref(),
            Some("a9993e364706816aba3e25717850c26c9cd0d89d")
        );
        assert!(packument.version("9.9.9").is_none());
    }

    #[test]
    fn integrity_string_prefers_integrity_and_falls_back_to_shasum() {
        let packument: Packument = match serde_json::from_str(PACKUMENT_V1) {
            Ok(packument) => packument,
            Err(error) => panic!("fixture should parse: {error}"),
        };
        let latest = match packument.version("5.0.0") {
            Some(version) => version,
            None => panic!("5.0.0 should be present"),
        };
        assert_eq!(
            must(latest.integrity_string(), "integrity preferred"),
            "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg=="
        );
        let legacy = match packument.version("4.0.0") {
            Some(version) => version,
            None => panic!("4.0.0 should be present"),
        };
        assert_eq!(must(legacy.integrity_string(), "shasum fallback"), sri_sha1(b"abc"));

        let missing: PackageVersion =
            match serde_json::from_str(r#"{"version":"1.0.0","dist":{"tarball":"https://example.test/a.tgz"}}"#) {
                Ok(version) => version,
                Err(error) => panic!("version should parse: {error}"),
            };
        match missing.integrity_string() {
            Err(DepError::Integrity { message, .. }) => {
                assert!(message.contains("neither dist.integrity nor dist.shasum"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(value) => panic!("missing integrity should fail, got `{value}`"),
        }

        let bad_integrity: PackageVersion = match serde_json::from_str(
            r#"{"dist":{"tarball":"https://example.test/a.tgz","integrity":"not-valid"}}"#,
        ) {
            Ok(version) => version,
            Err(error) => panic!("version should parse: {error}"),
        };
        match bad_integrity.integrity_string() {
            Err(DepError::Integrity { .. }) => {}
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(value) => panic!("malformed integrity should fail, got `{value}`"),
        }

        for shasum in [
            "xyz",
            "a9993e364706816aba3e25717850c26c9cd0d89",
            "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        ] {
            let bad_shasum = format!(r#"{{"dist":{{"tarball":"https://example.test/a.tgz","shasum":"{shasum}"}}}}"#);
            let version: PackageVersion = match serde_json::from_str(&bad_shasum) {
                Ok(version) => version,
                Err(error) => panic!("version should parse: {error}"),
            };
            match version.integrity_string() {
                Err(DepError::Integrity { message, .. }) => {
                    assert!(message.contains("shasum"), "{message}");
                }
                Err(error) => panic!("unexpected error variant: {error}"),
                Ok(value) => panic!("malformed shasum `{shasum}` should fail, got `{value}`"),
            }
        }
    }

    #[test]
    fn normalizes_base_urls_and_builds_package_urls() {
        let dir = temp_dir();
        let no_slash = must(
            Registry::new(dir.path(), "https://registry.npmjs.org", true),
            "base without trailing slash",
        );
        let with_slash = must(
            Registry::new(dir.path(), "https://registry.npmjs.org/", true),
            "base with trailing slash",
        );
        assert_eq!(no_slash.base_url(), "https://registry.npmjs.org/");
        assert_eq!(with_slash.base_url(), "https://registry.npmjs.org/");
        assert_eq!(
            must(no_slash.package_url("zustand"), "unscoped url"),
            "https://registry.npmjs.org/zustand"
        );
        assert_eq!(
            must(no_slash.package_url("@scope/name"), "scoped url"),
            "https://registry.npmjs.org/@scope%2Fname"
        );
        assert_eq!(
            must(no_slash.package_url("lodash.merge"), "dotted url"),
            "https://registry.npmjs.org/lodash.merge"
        );

        let with_path = must(
            Registry::new(dir.path(), "https://example.test/npm/", true),
            "base with path",
        );
        assert_eq!(with_path.base_url(), "https://example.test/npm/");
        assert_eq!(
            must(with_path.package_url("@scope/name"), "scoped url under path"),
            "https://example.test/npm/@scope%2Fname"
        );
        let with_path_no_slash = must(
            Registry::new(dir.path(), "https://example.test/npm", true),
            "base with path without slash",
        );
        assert_eq!(with_path_no_slash.base_url(), "https://example.test/npm/");

        for bad in [
            "",
            "   ",
            "ftp://registry.npmjs.org/",
            "registry.npmjs.org",
            "https://registry.npmjs.org/?x=1",
            "https://registry.npmjs.org/#fragment",
        ] {
            match Registry::new(dir.path(), bad, true) {
                Err(DepError::Registry(message)) => assert!(!message.is_empty(), "empty message for `{bad}`"),
                Err(error) => panic!("unexpected error variant for `{bad}`: {error}"),
                Ok(_) => panic!("base URL `{bad}` should be rejected"),
            }
        }
    }

    #[test]
    fn cache_paths_are_safe_for_scoped_and_unscoped_packages() {
        let dir = temp_dir();
        let registry = must(
            Registry::new(dir.path(), "https://registry.npmjs.org/", true),
            "registry",
        );
        let unscoped = must(registry.cache_path("zustand"), "unscoped cache path");
        assert_eq!(
            unscoped,
            dir.path()
                .join("registry")
                .join("registry.npmjs.org")
                .join("zustand.json")
        );
        let scoped = must(registry.cache_path("@scope/name"), "scoped cache path");
        assert_eq!(
            scoped,
            dir.path()
                .join("registry")
                .join("registry.npmjs.org")
                .join("@scope%2Fname.json")
        );
        assert_eq!(scoped.components().count(), unscoped.components().count());
        assert!(
            !scoped
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default()
                .contains('/')
        );

        for bad in [
            "",
            "   ",
            "zustand ",
            "zust and",
            "../evil",
            "a/b",
            "@scope",
            "@/name",
            "@scope/",
            "@scope/a/b",
        ] {
            match registry.cache_path(bad) {
                Err(DepError::Registry(message)) => assert!(!message.is_empty(), "empty message for `{bad}`"),
                Err(error) => panic!("unexpected error variant for `{bad}`: {error}"),
                Ok(path) => panic!("package name `{bad}` should be rejected, got {}", path.display()),
            }
        }
    }

    #[test]
    fn cold_fetch_200_caches_and_second_fetch_revalidates_with_304() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![
            Ok(ok_response(
                PACKUMENT_V1,
                Some("\"v1\""),
                Some("Wed, 01 Jan 2025 00:00:00 GMT"),
            )),
            Ok(response(304, "", &[])),
        ]);
        let registry = registry_with(dir.path(), false, &fake);
        let cache_path = must(registry.cache_path("zustand"), "cache path");

        let first = must(registry.packument("zustand"), "first fetch");
        assert_eq!(first.dist_tag("latest"), Some("5.0.0"));
        assert!(cache_path.is_file(), "200 should populate the cache");
        let cached_bytes = read_bytes(&cache_path);
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://registry.npmjs.org/zustand");
        assert_eq!(request_header(&requests[0], "accept"), Some(ABBREVIATED_ACCEPT));
        assert!(request_header(&requests[0], "if-none-match").is_none());
        assert!(request_header(&requests[0], "if-modified-since").is_none());

        let second = must(registry.packument("zustand"), "second fetch");
        assert_eq!(second, first);
        let requests = fake.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(request_header(&requests[1], "accept"), Some(ABBREVIATED_ACCEPT));
        assert_eq!(request_header(&requests[1], "if-none-match"), Some("\"v1\""));
        assert_eq!(
            request_header(&requests[1], "if-modified-since"),
            Some("Wed, 01 Jan 2025 00:00:00 GMT")
        );
        assert_eq!(
            read_bytes(&cache_path),
            cached_bytes,
            "304 must not rewrite the cache file"
        );
    }

    #[test]
    fn status_304_updates_validators_in_memory_without_rewriting_cache() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![
            Ok(ok_response(
                PACKUMENT_V1,
                Some("\"v1\""),
                Some("Wed, 01 Jan 2025 00:00:00 GMT"),
            )),
            Ok(response(
                304,
                "",
                &[("ETag", "\"v2\""), ("Last-Modified", "Thu, 02 Jan 2025 00:00:00 GMT")],
            )),
            Ok(response(304, "", &[])),
        ]);
        let registry = registry_with(dir.path(), false, &fake);
        let cache_path = must(registry.cache_path("zustand"), "cache path");
        must(registry.packument("zustand"), "first fetch");
        let cached_bytes = read_bytes(&cache_path);

        must(registry.packument("zustand"), "second fetch");
        let requests = fake.requests();
        assert_eq!(request_header(&requests[1], "if-none-match"), Some("\"v1\""));

        must(registry.packument("zustand"), "third fetch");
        let requests = fake.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(request_header(&requests[2], "if-none-match"), Some("\"v2\""));
        assert_eq!(
            request_header(&requests[2], "if-modified-since"),
            Some("Thu, 02 Jan 2025 00:00:00 GMT")
        );
        assert_eq!(
            read_bytes(&cache_path),
            cached_bytes,
            "304 responses must not rewrite the cache file"
        );
    }

    #[test]
    fn status_200_update_replaces_cache_and_validators() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![
            Ok(ok_response(
                PACKUMENT_V1,
                Some("\"v1\""),
                Some("Wed, 01 Jan 2025 00:00:00 GMT"),
            )),
            Ok(ok_response(
                PACKUMENT_V2,
                Some("\"v2\""),
                Some("Thu, 02 Jan 2025 00:00:00 GMT"),
            )),
            Ok(response(304, "", &[])),
        ]);
        let registry = registry_with(dir.path(), false, &fake);
        let cache_path = must(registry.cache_path("zustand"), "cache path");

        let first = must(registry.packument("zustand"), "first fetch");
        assert_eq!(first.dist_tag("latest"), Some("5.0.0"));
        let second = must(registry.packument("zustand"), "second fetch");
        assert_eq!(second.dist_tag("latest"), Some("6.0.0"));
        assert_eq!(second.version_list(), vec!["6.0.0"]);

        let text = match String::from_utf8(read_bytes(&cache_path)) {
            Ok(text) => text,
            Err(error) => panic!("cache should be UTF-8: {error}"),
        };
        let envelope: CacheEnvelope = match serde_json::from_str(&text) {
            Ok(envelope) => envelope,
            Err(error) => panic!("cache envelope should parse: {error}"),
        };
        assert_eq!(envelope.etag.as_deref(), Some("\"v2\""));
        assert_eq!(envelope.last_modified.as_deref(), Some("Thu, 02 Jan 2025 00:00:00 GMT"));

        let third = must(registry.packument("zustand"), "third fetch");
        assert_eq!(third.dist_tag("latest"), Some("6.0.0"));
        let requests = fake.requests();
        assert_eq!(request_header(&requests[2], "if-none-match"), Some("\"v2\""));
        assert_eq!(
            request_header(&requests[2], "if-modified-since"),
            Some("Thu, 02 Jan 2025 00:00:00 GMT")
        );
    }

    #[test]
    fn offline_reads_cached_packument_without_network() {
        let dir = temp_dir();
        let online_fake = FakeTransport::new(vec![Ok(ok_response(
            PACKUMENT_V1,
            Some("\"v1\""),
            Some("Wed, 01 Jan 2025 00:00:00 GMT"),
        ))]);
        let online = registry_with(dir.path(), false, &online_fake);
        let fetched = must(online.packument("zustand"), "online fetch");

        let offline_fake = FakeTransport::new(Vec::new());
        let offline = registry_with(dir.path(), true, &offline_fake);
        let cached = must(offline.packument("zustand"), "offline read");
        assert_eq!(cached, fetched);
        assert!(
            offline_fake.requests().is_empty(),
            "offline mode must never call the transport"
        );
    }

    #[test]
    fn offline_missing_and_corrupt_cache_errors_name_the_package() {
        let dir = temp_dir();
        let fake = FakeTransport::new(Vec::new());
        let registry = registry_with(dir.path(), true, &fake);
        match registry.packument("zustand") {
            Err(DepError::Registry(message)) => {
                assert!(message.contains("offline"), "{message}");
                assert!(message.contains("zustand"), "{message}");
                assert!(message.contains("no cached registry metadata"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("missing offline cache should fail"),
        }
        assert!(fake.requests().is_empty());

        let cache_path = must(registry.cache_path("zustand"), "cache path");
        let parent = match cache_path.parent() {
            Some(parent) => parent,
            None => panic!("cache path should have a parent"),
        };
        if let Err(error) = fs::create_dir_all(parent) {
            panic!("failed to create cache dir: {error}");
        }
        if let Err(error) = fs::write(&cache_path, b"{not json") {
            panic!("failed to write corrupt cache: {error}");
        }
        match registry.packument("zustand") {
            Err(DepError::Registry(message)) => {
                assert!(message.contains("corrupt"), "{message}");
                assert!(message.contains("zustand"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("corrupt offline cache should fail"),
        }

        if let Err(error) = fs::write(
            &cache_path,
            br#"{"etag":null,"last_modified":null,"body":{"versions":[]}}"#,
        ) {
            panic!("failed to write schema-corrupt cache: {error}");
        }
        match registry.packument("zustand") {
            Err(DepError::Registry(message)) => {
                assert!(message.contains("corrupt"), "{message}");
                assert!(message.contains("zustand"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("schema-corrupt offline cache should fail"),
        }
        assert!(fake.requests().is_empty());
    }

    #[test]
    fn status_404_maps_to_named_package_not_found() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![Ok(response(404, "", &[]))]);
        let registry = registry_with(dir.path(), false, &fake);
        match registry.packument("missing-pkg") {
            Err(DepError::PackageNotFound(package)) => assert_eq!(package, "missing-pkg"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("404 should be PackageNotFound"),
        }
        assert!(!must(registry.cache_path("missing-pkg"), "cache path").exists());
    }

    #[test]
    fn malformed_packument_errors_without_corrupting_cache() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![
            Ok(ok_response(
                PACKUMENT_V1,
                Some("\"v1\""),
                Some("Wed, 01 Jan 2025 00:00:00 GMT"),
            )),
            Ok(ok_response("{not valid json", Some("\"broken\""), None)),
        ]);
        let registry = registry_with(dir.path(), false, &fake);
        let cache_path = must(registry.cache_path("zustand"), "cache path");
        let first = must(registry.packument("zustand"), "first fetch");
        let cached_bytes = read_bytes(&cache_path);

        match registry.packument("zustand") {
            Err(DepError::Registry(message)) => {
                assert!(message.contains("parse"), "{message}");
                assert!(message.contains("zustand"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("malformed JSON should fail"),
        }
        assert_eq!(
            read_bytes(&cache_path),
            cached_bytes,
            "a malformed 200 must not corrupt the existing cache"
        );
        let offline = registry_with(dir.path(), true, &FakeTransport::new(Vec::new()));
        assert_eq!(must(offline.packument("zustand"), "offline read"), first);

        let empty_dir = temp_dir();
        let bad_fake = FakeTransport::new(vec![Ok(ok_response("{", None, None))]);
        let bad_registry = registry_with(empty_dir.path(), false, &bad_fake);
        match bad_registry.packument("zustand") {
            Err(DepError::Registry(message)) => assert!(message.contains("parse"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("malformed JSON should fail"),
        }
        assert!(
            !must(bad_registry.cache_path("zustand"), "cache path").exists(),
            "a malformed 200 must not create a cache entry"
        );
    }

    #[test]
    fn non_2xx_and_transport_errors_are_registry_errors_with_context() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![Ok(response(500, "boom", &[]))]);
        let registry = registry_with(dir.path(), false, &fake);
        match registry.packument("broken") {
            Err(DepError::Registry(message)) => {
                assert!(message.contains("500"), "{message}");
                assert!(message.contains("https://registry.npmjs.org/broken"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("500 should be a Registry error"),
        }
        assert!(!must(registry.cache_path("broken"), "cache path").exists());

        let transport_fake = FakeTransport::new(vec![Err(DepError::Registry("connection refused".to_owned()))]);
        let transport_registry = registry_with(dir.path(), false, &transport_fake);
        match transport_registry.packument("broken") {
            Err(DepError::Registry(message)) => assert_eq!(message, "connection refused"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("transport error should propagate"),
        }
    }

    #[test]
    fn scoped_fetch_writes_safe_atomic_cache_path() {
        let dir = temp_dir();
        let fake = FakeTransport::new(vec![Ok(response(
            200,
            SCOPED_PACKUMENT,
            &[
                ("ETag", "\"scoped-v1\""),
                ("Last-Modified", "Wed, 01 Jan 2025 00:00:00 GMT"),
            ],
        ))]);
        let registry = registry_with(dir.path(), false, &fake);
        let packument = must(registry.packument("@scope/name"), "scoped fetch");
        assert_eq!(packument.dist_tag("latest"), Some("1.0.0"));
        let requests = fake.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].url, "https://registry.npmjs.org/@scope%2Fname");

        let cache_path = must(registry.cache_path("@scope/name"), "scoped cache path");
        assert!(cache_path.is_file());
        let host_dir = match cache_path.parent() {
            Some(host_dir) => host_dir,
            None => panic!("cache path should have a host dir"),
        };
        let entries: Vec<String> = match fs::read_dir(host_dir) {
            Ok(entries) => entries
                .filter_map(|entry| entry.ok())
                .filter_map(|entry| entry.file_name().into_string().ok())
                .collect(),
            Err(error) => panic!("failed to read host cache dir: {error}"),
        };
        assert_eq!(entries, vec!["@scope%2Fname.json".to_owned()]);
        let envelope: CacheEnvelope = match serde_json::from_slice(&read_bytes(&cache_path)) {
            Ok(envelope) => envelope,
            Err(error) => panic!("cache envelope should parse: {error}"),
        };
        assert_eq!(envelope.etag.as_deref(), Some("\"scoped-v1\""));
        assert!(!host_dir.join("../evil").exists());
    }
}
