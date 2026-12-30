//! Native asset descriptors shared by disk configs, compiled snapshots and the
//! runtime (ADR 027, docs/native-packages.md).

#![allow(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Lowercase SHA-256 hex digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a native asset is, for adapters and the N-API bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeAssetKind {
    /// A Node-API `.node` addon.
    NodeAddon,
    /// A shared library loaded by an adapter.
    DynamicLibrary,
    /// A packaged executable.
    Executable,
    /// Opaque data files.
    Data,
    /// A WebAssembly module.
    Wasm,
}

impl NativeAssetKind {
    /// The snapshot native table kind byte.
    pub fn code(self) -> u8 {
        match self {
            NativeAssetKind::NodeAddon => 1,
            NativeAssetKind::DynamicLibrary => 2,
            NativeAssetKind::Executable => 3,
            NativeAssetKind::Data => 4,
            NativeAssetKind::Wasm => 5,
        }
    }

    /// Decode a snapshot native table kind byte.
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(NativeAssetKind::NodeAddon),
            2 => Some(NativeAssetKind::DynamicLibrary),
            3 => Some(NativeAssetKind::Executable),
            4 => Some(NativeAssetKind::Data),
            5 => Some(NativeAssetKind::Wasm),
            _ => None,
        }
    }

    /// The human-readable kind name used in diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            NativeAssetKind::NodeAddon => "node-addon",
            NativeAssetKind::DynamicLibrary => "dynamic-library",
            NativeAssetKind::Executable => "executable",
            NativeAssetKind::Data => "data",
            NativeAssetKind::Wasm => "wasm",
        }
    }
}

/// The target a native asset was selected for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTarget {
    pub triple: String,
    pub os: String,
    pub cpu: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libc: Option<String>,
}

impl NativeTarget {
    /// The target this runner was built for.
    pub fn current() -> Self {
        let triple = env!("KORVID_HOST_TARGET").to_owned();
        let os = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            other => other,
        }
        .to_owned();
        let cpu = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "x86" => "ia32",
            "aarch64" => "arm64",
            other => other,
        }
        .to_owned();
        let libc = if os == "linux" {
            Some(if cfg!(target_env = "musl") { "musl" } else { "glibc" }.to_owned())
        } else {
            None
        };
        Self { triple, os, cpu, libc }
    }

    /// Whether this asset target is compatible with the running target.
    pub fn matches_current(&self) -> bool {
        let current = Self::current();
        self.os == current.os
            && self.cpu == current.cpu
            && match (&self.libc, &current.libc) {
                (Some(left), Some(right)) => left == right,
                _ => true,
            }
    }
}

/// One packaged native asset: a virtual-store path, metadata and its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAsset {
    /// Project-relative virtual-store path (canonical, `/` separators).
    pub path: String,
    /// Locked package key (`name@version`).
    pub package: String,
    pub kind: NativeAssetKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NativeTarget>,
    /// Lowercase SHA-256 hex digest of the asset bytes.
    pub digest: String,
    /// Absolute extracted store path for disk runs; absent in compiled snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
}

impl NativeAsset {
    /// Whether `digest` looks like a lowercase SHA-256 hex digest.
    pub fn digest_is_well_formed(&self) -> bool {
        self.digest.len() == 64
            && self
                .digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }

    /// The package's virtual-store root prefix (ending in `/`) derived from
    /// its lock key (`name@version`), e.g.
    /// `node_modules/.korvid/pkg@1.0.0/node_modules/pkg/`.
    pub fn package_root(&self) -> Option<String> {
        let (name, _version) = self.package.rsplit_once('@')?;
        if name.is_empty() {
            return None;
        }
        Some(format!("node_modules/.korvid/{}/node_modules/{}/", self.package, name))
    }
}

/// Select the admitted `.node` addon for a package name (e.g.
/// `@img/sharp-win32-x64`). Platform-specific packages may split their addon
/// across optional dependencies; the package name is resolved through the
/// bundle's admitted assets instead of a caller-computed virtual directory.
pub fn select_addon_for_package(assets: &[NativeAsset], package: &str) -> Result<NativeAsset, String> {
    if package.is_empty() {
        return Err("native addon package name is empty".to_owned());
    }
    let mut roots = std::collections::BTreeSet::new();
    for asset in assets {
        if asset.kind != NativeAssetKind::NodeAddon {
            continue;
        }
        let Some((name, _version)) = asset.package.rsplit_once('@') else {
            continue;
        };
        if name == package
            && let Some(root) = asset.package_root()
        {
            roots.insert(root);
        }
    }
    let roots: Vec<String> = roots.into_iter().collect();
    match roots.as_slice() {
        [] => Err(format!("no admitted .node addon exists for package `{package}`")),
        [root] => select_addon_for_directory(assets, root.trim_end_matches('/')),
        roots => Err(format!(
            "multiple admitted packages provide a .node addon for `{package}`: {}",
            roots.join(", ")
        )),
    }
}

/// Select the admitted `.node` addon for a package directory (the argument a
/// `node-gyp-build` wrapper passes). Candidates must belong to the package whose
/// virtual root matches `directory`; `.napi.` prebuilds win over ABI-specific
/// files, then `build/Release/`, and an ambiguous remainder is an error.
pub fn select_addon_for_directory(assets: &[NativeAsset], directory: &str) -> Result<NativeAsset, String> {
    let directory = directory.trim_end_matches('/');
    if directory.is_empty() {
        return Err("native addon directory is empty".to_owned());
    }
    let prefix = format!("{directory}/");
    let mut candidates: Vec<&NativeAsset> = assets
        .iter()
        .filter(|asset| {
            asset.kind == NativeAssetKind::NodeAddon
                && asset.path.starts_with(&prefix)
                && asset
                    .package_root()
                    .is_some_and(|root| root.trim_end_matches('/') == directory)
        })
        .collect();
    if candidates.is_empty() {
        return Err(format!(
            "no admitted .node addon exists for package directory `{directory}`"
        ));
    }
    let napi_candidates: Vec<&NativeAsset> = candidates
        .iter()
        .copied()
        .filter(|asset| {
            asset
                .path
                .rsplit('/')
                .next()
                .is_some_and(|name| name.to_ascii_lowercase().contains(".napi."))
        })
        .collect();
    if !napi_candidates.is_empty() {
        candidates = napi_candidates;
    } else {
        let release: Vec<&NativeAsset> = candidates
            .iter()
            .copied()
            .filter(|asset| asset.path.contains("/build/Release/"))
            .collect();
        if !release.is_empty() {
            candidates = release;
        }
    }
    candidates.sort_by(|left, right| left.path.cmp(&right.path));
    if candidates.len() > 1 {
        let names: Vec<&str> = candidates.iter().map(|asset| asset.path.as_str()).collect();
        return Err(format!(
            "multiple admitted .node addons exist for package directory `{directory}`: {}",
            names.join(", ")
        ));
    }
    Ok(candidates[0].clone())
}

/// A native asset together with its verified bytes, held by a [`Bundle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAssetFile {
    pub asset: NativeAsset,
    pub bytes: Vec<u8>,
}

/// A host-side view over a bundle's admitted native assets, handed to host
/// plugins and adapters (ADR 027). Every read and materialization verifies the
/// recorded digest and target checks happened at bundle validation.
#[derive(Clone)]
pub struct NativeAssets {
    inner: Arc<NativeAssetsInner>,
}

struct NativeAssetsInner {
    app_name: String,
    assets: Vec<NativeAssetFile>,
}

impl NativeAssets {
    pub(crate) fn new(app_name: impl Into<String>, assets: Vec<NativeAssetFile>) -> Self {
        Self {
            inner: Arc::new(NativeAssetsInner {
                app_name: app_name.into(),
                assets,
            }),
        }
    }

    /// The app identity used for the private native cache.
    pub fn app_name(&self) -> &str {
        &self.inner.app_name
    }

    /// Every admitted native asset descriptor, in bundle order.
    pub fn list(&self) -> Vec<NativeAsset> {
        self.inner.assets.iter().map(|file| file.asset.clone()).collect()
    }

    /// Whether `path` names an admitted native asset.
    pub fn has(&self, path: &str) -> bool {
        self.file(path).is_some()
    }

    /// The verified bytes of the asset at `path`, or `None` when it is not in
    /// the bundle.
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let Some(file) = self.file(path) else {
            return Ok(None);
        };
        validate_asset(file)?;
        Ok(Some(file.bytes.clone()))
    }

    /// Materialize the asset at `path` into the private app cache and return
    /// the absolute file path, or `None` when it is not in the bundle. Package
    /// siblings are staged together so shared libraries sit beside the asset.
    pub fn materialize(&self, path: &str) -> Result<Option<PathBuf>, String> {
        let Some(file) = self.file(path) else {
            return Ok(None);
        };
        file.materialize_with_package(&self.inner.app_name, &self.inner.assets)
            .map(Some)
    }

    fn file(&self, path: &str) -> Option<&NativeAssetFile> {
        self.inner.assets.iter().find(|file| file.asset.path == path)
    }
}

/// An audited loader for shared libraries materialized from native assets.
/// Like the Node-API loader boundary, the path must be absolute; Windows uses
/// the addon directory plus System32 and Unix opens the exact path.
pub struct NativeLibrary {
    library: libloading::Library,
    path: PathBuf,
}

impl NativeLibrary {
    /// Load the shared library at `path`.
    pub fn load(path: &Path) -> Result<Self, String> {
        if !path.is_absolute() {
            return Err(format!("native library `{}` must be an absolute path", path.display()));
        }
        #[cfg(target_os = "windows")]
        let library = {
            use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};
            // SAFETY: the path is absolute and came from a verified native
            // asset; the search flags restrict dependency resolution to the
            // library's directory and System32.
            let loaded = unsafe {
                libloading::os::windows::Library::load_with_flags(
                    path,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
            }
            .map_err(|error| format!("cannot load native library `{}`: {error}", path.display()))?;
            libloading::Library::from(loaded)
        };
        #[cfg(not(target_os = "windows"))]
        let library = {
            // SAFETY: the path is absolute and came from a verified native
            // asset.
            unsafe { libloading::Library::new(path) }
                .map_err(|error| format!("cannot load native library `{}`: {error}", path.display()))?
        };
        Ok(Self {
            library,
            path: path.to_path_buf(),
        })
    }

    /// The absolute path the library was loaded from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Resolve a symbol and copy it out. Typical use is a function pointer:
    /// `library.get::<unsafe extern "C" fn() -> i32>(b"probe\0")`.
    ///
    /// # Safety
    ///
    /// `symbol` must be NUL-terminated, and the caller must use the resolved
    /// value only with the ABI and signature the native library actually
    /// exports, while this library remains loaded.
    pub unsafe fn get<T: Copy>(&self, symbol: &[u8]) -> Result<T, String> {
        // SAFETY: the caller guarantees `T` matches the symbol's ABI; the
        // symbol stays valid while the library is loaded.
        let resolved: libloading::Symbol<'_, T> = unsafe { self.library.get(symbol) }.map_err(|error| {
            format!(
                "cannot resolve symbol `{}` in `{}`: {error}",
                String::from_utf8_lossy(symbol),
                self.path.display()
            )
        })?;
        Ok(*resolved)
    }

    /// Call a nullary C function that returns a NUL-terminated string and copy
    /// it into an owned `String` (for simple version/probe exports).
    pub fn call_c_string(&self, symbol: &[u8]) -> Result<String, String> {
        let function: unsafe extern "C" fn() -> *const std::ffi::c_char = unsafe { self.get(symbol) }?;
        // SAFETY: the caller asked for a nullary C string function by name,
        // matching the documented contract of this helper.
        let pointer = unsafe { function() };
        if pointer.is_null() {
            return Err(format!(
                "native library `{}` symbol `{}` returned a null string",
                self.path.display(),
                String::from_utf8_lossy(symbol)
            ));
        }
        // SAFETY: the symbol contract promises a NUL-terminated C string.
        unsafe { std::ffi::CStr::from_ptr(pointer) }
            .to_str()
            .map(str::to_owned)
            .map_err(|error| format!("native library symbol is not UTF-8: {error}"))
    }
}

fn cache_segment(text: &str) -> String {
    let mut segment: String = text
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if segment.is_empty() || segment == "." || segment == ".." {
        segment = "app".to_owned();
    }
    segment
}

impl NativeAssetFile {
    /// Materialize the verified bytes into a private, digest-keyed cache file
    /// and return its absolute path. The destination is written through a
    /// temporary file and atomically renamed; an existing file is reused only
    /// when its content matches the recorded digest.
    pub fn materialize(&self, app_name: &str) -> Result<PathBuf, String> {
        let digest = &self.asset.digest;
        validate_asset(self)?;
        let file_name = self
            .asset
            .path
            .rsplit('/')
            .next()
            .map(cache_segment)
            .unwrap_or_else(|| "addon.node".to_owned());
        let directory = std::env::temp_dir()
            .join("korvid-napi")
            .join(cache_segment(app_name))
            .join(digest);
        materialize_file(&directory, &file_name, &self.bytes, digest, &self.asset.path)
    }

    /// Materialize this asset together with the other admitted assets of its
    /// package, preserving package-relative paths so sibling shared libraries
    /// sit beside the addon for `$ORIGIN`/load-directory lookup. A package with
    /// a single asset uses the plain per-asset cache path.
    pub fn materialize_with_package(&self, app_name: &str, assets: &[NativeAssetFile]) -> Result<PathBuf, String> {
        let package_assets: Vec<&NativeAssetFile> = assets
            .iter()
            .filter(|file| file.asset.package == self.asset.package)
            .collect();
        if package_assets.len() <= 1 {
            return self.materialize(app_name);
        }
        let mut entries: Vec<(String, &NativeAssetFile)> = Vec::with_capacity(package_assets.len());
        for file in package_assets {
            entries.push((package_relative_path(&file.asset)?, file));
        }
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        let mut manifest = String::new();
        for (relative, file) in &entries {
            manifest.push_str(relative);
            manifest.push('\0');
            manifest.push_str(&file.asset.digest);
            manifest.push('\n');
        }
        let group_digest = sha256_hex(manifest.as_bytes());
        let directory = std::env::temp_dir()
            .join("korvid-napi")
            .join(cache_segment(app_name))
            .join(&group_digest);
        for (relative, file) in &entries {
            validate_asset(file)?;
            materialize_file(&directory, relative, &file.bytes, &file.asset.digest, &file.asset.path)?;
        }
        let requested = package_relative_path(&self.asset)?;
        Ok(directory.join(requested))
    }
}

fn validate_asset(file: &NativeAssetFile) -> Result<(), String> {
    if !file.asset.digest_is_well_formed() {
        return Err(format!("native asset `{}` has a malformed digest", file.asset.path));
    }
    if sha256_hex(&file.bytes) != file.asset.digest {
        return Err(format!(
            "native asset `{}` failed SHA-256 verification",
            file.asset.path
        ));
    }
    Ok(())
}

fn package_relative_path(asset: &NativeAsset) -> Result<String, String> {
    let root = asset.package_root().ok_or_else(|| {
        format!(
            "native asset `{}` has an invalid package key `{}`",
            asset.path, asset.package
        )
    })?;
    asset
        .path
        .strip_prefix(&root)
        .filter(|relative| !relative.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| format!("native asset `{}` is not inside package root `{root}`", asset.path))
}

fn materialize_file(
    directory: &Path,
    relative: &str,
    bytes: &[u8],
    digest: &str,
    label: &str,
) -> Result<PathBuf, String> {
    let target = directory.join(relative);
    if cached_matches(&target, bytes, digest) {
        return Ok(target);
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create native cache `{}`: {error}", parent.display()))?;
    }
    let file_name = target
        .file_name()
        .and_then(|name| name.to_str())
        .map(cache_segment)
        .unwrap_or_else(|| "addon.node".to_owned());
    let directory = target.parent().unwrap_or(directory);
    let temporary = directory.join(format!(".{file_name}.{}.tmp", std::process::id()));
    std::fs::write(&temporary, bytes)
        .map_err(|error| format!("cannot write native cache `{}`: {error}", temporary.display()))?;
    match std::fs::rename(&temporary, &target) {
        Ok(()) => Ok(target),
        Err(error) => {
            let _ = std::fs::remove_file(&temporary);
            if cached_matches(&target, bytes, digest) {
                Ok(target)
            } else {
                Err(format!(
                    "cannot move native asset `{label}` into cache `{}`: {error}",
                    target.display()
                ))
            }
        }
    }
}

fn cached_matches(path: &Path, expected: &[u8], digest: &str) -> bool {
    match std::fs::read(path) {
        Ok(bytes) => bytes.len() == expected.len() && sha256_hex(&bytes) == digest,
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addon(package: &str, path: &str) -> NativeAsset {
        NativeAsset {
            path: path.to_owned(),
            package: package.to_owned(),
            kind: NativeAssetKind::NodeAddon,
            target: None,
            digest: String::new(),
            source: None,
        }
    }

    #[test]
    fn package_root_keeps_scoped_names() {
        let asset = addon(
            "@scope/pkg@1.2.3",
            "node_modules/.korvid/@scope/pkg@1.2.3/node_modules/@scope/pkg/addon.node",
        );
        assert_eq!(
            asset.package_root().as_deref(),
            Some("node_modules/.korvid/@scope/pkg@1.2.3/node_modules/@scope/pkg/")
        );
    }

    #[test]
    fn addon_selection_prefers_napi_prebuilds_then_release() {
        let dir = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg";
        let abi = addon("pkg@1.0.0", &format!("{dir}/build/Release/abi.node"));
        let napi = addon("pkg@1.0.0", &format!("{dir}/prebuilds/linux-x64/node.napi.node"));
        let selected = select_addon_for_directory(&[abi.clone(), napi.clone()], dir)
            .unwrap_or_else(|error| panic!("selection failed: {error}"));
        assert_eq!(selected.path, napi.path);
        let nested = addon("pkg@1.0.0", &format!("{dir}/build/Debug/other.node"));
        let selected = select_addon_for_directory(&[nested, abi.clone()], dir)
            .unwrap_or_else(|error| panic!("selection failed: {error}"));
        assert_eq!(selected.path, abi.path);
    }

    #[test]
    fn package_selection_finds_platform_package_addons() {
        let root = "node_modules/.korvid/@scope/img-win32-x64@1.2.3/node_modules/@scope/img-win32-x64";
        let asset = addon("@scope/img-win32-x64@1.2.3", &format!("{root}/img.node"));
        let selected = select_addon_for_package(std::slice::from_ref(&asset), "@scope/img-win32-x64")
            .unwrap_or_else(|error| panic!("selection failed: {error}"));
        assert_eq!(selected.path, asset.path);
        let error = match select_addon_for_package(&[asset], "@scope/other") {
            Ok(selected) => panic!("expected a missing package error, got `{}`", selected.path),
            Err(error) => error,
        };
        assert!(error.contains("no admitted .node addon"), "{error}");
    }

    #[test]
    fn multiple_remaining_addons_are_ambiguous() {
        let dir = "node_modules/.korvid/pkg@1.0.0/node_modules/pkg";
        let left = addon("pkg@1.0.0", &format!("{dir}/build/Release/a.node"));
        let right = addon("pkg@1.0.0", &format!("{dir}/build/Release/b.node"));
        let error = match select_addon_for_directory(&[left, right], dir) {
            Ok(selected) => panic!("expected ambiguity, got `{}`", selected.path),
            Err(error) => error,
        };
        assert!(error.contains("multiple admitted"), "{error}");
    }

    #[test]
    fn materialize_with_package_stages_sibling_shared_libraries() -> Result<(), String> {
        let app = format!("native-stage-test-{}", std::process::id());
        let cache_root = std::env::temp_dir().join("korvid-napi").join(cache_segment(&app));
        let root = "node_modules/.korvid/piper@1.0.0/node_modules/piper";
        let addon_file = NativeAssetFile {
            asset: NativeAsset {
                path: format!("{root}/piper.node"),
                package: "piper@1.0.0".to_owned(),
                kind: NativeAssetKind::NodeAddon,
                target: None,
                digest: sha256_hex(b"addon"),
                source: None,
            },
            bytes: b"addon".to_vec(),
        };
        let library_file = NativeAssetFile {
            asset: NativeAsset {
                path: format!("{root}/libpiper.so"),
                package: "piper@1.0.0".to_owned(),
                kind: NativeAssetKind::DynamicLibrary,
                target: None,
                digest: sha256_hex(b"library"),
                source: None,
            },
            bytes: b"library".to_vec(),
        };
        let single = addon_file.materialize(&app)?;
        let staged = addon_file.materialize_with_package(&app, &[addon_file.clone(), library_file])?;
        assert_ne!(single, staged);
        assert!(staged.ends_with("piper.node"));
        let sibling = staged
            .parent()
            .ok_or_else(|| "staged addon has no parent directory".to_owned())?
            .join("libpiper.so");
        assert_eq!(std::fs::read(&sibling).map_err(|error| error.to_string())?, b"library");
        let _ = std::fs::remove_dir_all(&cache_root);
        Ok(())
    }
}
