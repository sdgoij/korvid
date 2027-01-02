//! npm package graph computation for a project (ADR 026, docs/dependencies.md).
//!
//! This module is layer 1 of the npm dependency support: given a validated
//! `korvid.lock` and a populated dependency store, it computes the reachable
//! package files, their deterministic virtual-store paths and the resolved
//! import table that `check`/`build` and the runtime disk source share. It
//! performs no network I/O and never reads a host `node_modules` tree.
//!
//! Package instances are keyed by their lockfile key (`name@version`) and live
//! under
//! `node_modules/.korvid/<package-key>/node_modules/<name>/<package-relative-path>`
//! (ADR 026). Relative imports inside a package resolve within that prefix and
//! cannot escape it. Bare imports are precomputed per package instance and for
//! the app/test root; unknown root bare specifiers stay unresolved so the
//! existing alias/host-module handling in `crates/cli` and `crates/korvid`
//! continues to apply.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use deps::{ExportKind, LockRoot, LockedPackage, Lockfile, Store};
use thiserror::Error;

use crate::install::LOCKFILE_FILE;
use crate::manifest::{Manifest, NativeAdapterRef};
use crate::project::{FileEntry, FileKind};

/// Virtual-store root for all package files (ADR 026).
pub const VIRTUAL_ROOT: &str = "node_modules/.korvid/";

/// One package file selected into the build under its virtual-store path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualFile {
    /// Full project-relative POSIX virtual path.
    pub path: String,
    pub kind: FileKind,
    pub bytes: Vec<u8>,
}

/// One reached package instance and the package-relative files selected from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRoot {
    /// Virtual-store prefix ending in `/`, e.g.
    /// `node_modules/.korvid/zustand@5.0.0/node_modules/zustand/`.
    pub prefix: String,
    /// Absolute extracted package directory in the global store.
    pub dir: PathBuf,
    /// Selected package-relative POSIX paths, sorted.
    pub files: Vec<String>,
    /// The package's `package.json` `type` field, when present.
    pub package_type: Option<String>,
    /// Selected package-relative files compiled as ESM even though
    /// `package_type` is not `"module"` (resolved through the bundler-style
    /// `module` field or an `exports` `import`/`module` condition, and their
    /// relative `.js`/`.jsx` imports), sorted.
    pub esm_files: Vec<String>,
}

impl PackageRoot {
    /// The locked package key (`name@version`) this virtual root belongs to.
    pub fn package_key(&self) -> Option<&str> {
        let rest = self.prefix.strip_prefix(VIRTUAL_ROOT)?;
        rest.split('/').next().filter(|key| !key.is_empty())
    }
}

/// The computed package graph for one project mode.
#[derive(Debug, Clone)]
pub struct PackageGraph {
    /// Root and per-package bare-specifier resolution table.
    pub resolved_imports: korvid::ResolvedImports,
    /// Selected package files, sorted by path.
    pub files: Vec<VirtualFile>,
    /// Reached package instances with at least one selected file, sorted by prefix.
    pub roots: Vec<PackageRoot>,
    /// Deterministic sorted diagnostics (whole-package inclusions).
    pub warnings: Vec<String>,
}

/// Errors from loading the lockfile and computing the package graph.
#[derive(Debug, Error)]
pub enum PackageError {
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("missing lockfile `{path}`: run `korvid install` to create it")]
    MissingLockfile { path: PathBuf },
    #[error("invalid lockfile `{path}`: {message}")]
    InvalidLockfile { path: PathBuf, message: String },
    #[error("lockfile `{path}` is out of date with `korvid.toml`: run `korvid install`")]
    OutdatedLockfile { path: PathBuf },
    #[error("package `{package}` is missing from `korvid.lock`: run `korvid install`")]
    MissingLockedPackage { package: String },
    #[error("package `{package}` is not in the dependency store: run `korvid install`")]
    MissingPackage { package: String },
    #[error(
        "package `{package}` for target `{target}` is not in the dependency store: run `korvid install --target {target}`"
    )]
    MissingPackageForTarget { package: String, target: String },
    #[error("cannot access package `{package}` in the dependency store: {message}")]
    Store { package: String, message: String },
    #[error("invalid package.json for package `{package}`: {message}")]
    InvalidPackageJson { package: String, message: String },
    #[error("package `{package}` has an unsupported path: {message}")]
    InvalidPackagePath { package: String, message: String },
    #[error("cannot resolve `{specifier}` for package `{package}`: {message}")]
    Resolution {
        package: String,
        specifier: String,
        message: String,
    },
    #[error("{path}:{line}:{column}: {message}")]
    Scan {
        path: String,
        line: u32,
        column: u32,
        message: String,
    },
    #[error(
        "`{specifier}` imported by `{importer}` uses dev-only package `{package}`; dev dependencies are only available to tests and test helpers"
    )]
    DevDependencyFromApp {
        importer: String,
        specifier: String,
        package: String,
    },
    #[error("package `{package}` imports unsupported Node builtin `{builtin}`")]
    UnsupportedNodeBuiltin { package: String, builtin: String },
    #[error("import `{specifier}` in package `{package}` escapes the package virtual root")]
    RelativeEscape { package: String, specifier: String },
    #[error("package `{package}` file `{path}` is not a canonical project path")]
    InvalidVirtualPath { package: String, path: String },
    #[error("invalid resolved import table: {message}")]
    InvalidResolvedImports { message: String },
    #[error("`[native.packages]` entry `{package}` is not in `korvid.lock`: run `korvid install` or remove the entry")]
    NativePackageNotLocked { package: String },
    #[error("`[native.packages]` entry `{package}` is invalid: {message}")]
    InvalidNativeConfig { package: String, message: String },
    #[error("built-in adapter `{adapter}` supports `{package}` `{range}`; `korvid.lock` pins `{version}`")]
    NativeAdapterVersion {
        adapter: String,
        package: String,
        range: String,
        version: String,
    },
    #[error("`{specifier}` is a subpath of adapted package `{package}`; adapters replace the package entry only")]
    NativeAdapterSubpath { package: String, specifier: String },
    #[error(
        "package `{package}` loads native addon `{path}`; add `node_api = true` or an adapter in `[native.packages]`"
    )]
    UnsupportedNativeAddon { package: String, path: String },
    #[error("native asset `{path}` named by `[native.packages]` is missing from package `{package}`")]
    NativeAssetMissing { package: String, path: String },
    #[error("native asset `{path}` in package `{package}` is invalid: {message}")]
    NativeAssetInvalid {
        package: String,
        path: String,
        message: String,
    },
    #[error("package `{package}` has no `.node` addon matching target `{target}`")]
    NativeAddonMissingForTarget { package: String, target: String },
    #[error(
        "package `{package}` declares lifecycle script(s) {scripts}; Korvid does not run package scripts; use a prebuilt package, WASM build, or adapter"
    )]
    LifecycleScriptRequired { package: String, scripts: String },
    #[error("{requirement} needs `{patterns}` for target `{target}`; run `korvid install --target {target}`")]
    NativeAssetsMissingForTarget {
        requirement: String,
        target: String,
        patterns: String,
    },
    #[error("package `{package}` does not support target `{target}`: {reason}")]
    UnsupportedPlatform {
        package: String,
        target: String,
        reason: String,
    },
    #[error(
        "package `{package}` uses the `{loader}` native loader; add `node_api = true` (or an adapter) in `[native.packages]`"
    )]
    NativeLoaderRequiresOptIn { package: String, loader: String },
}

/// Load and validate `korvid.lock` against the manifest dependency sections.
///
/// A manifest with no dependency entries needs no lockfile and returns
/// `Ok(None)` without reading anything. Otherwise the lockfile is required and
/// its root dependency maps must match `[dependencies]` (name to range) and
/// `[dev.dependencies]` exactly; a missing or out-of-date lockfile asks for
/// `korvid install`.
pub fn load_and_validate_lockfile(root: &Path, manifest: &Manifest) -> Result<Option<Lockfile>, PackageError> {
    if manifest.dependencies.is_empty() && manifest.dev.dependencies.is_empty() {
        return Ok(None);
    }
    let path = root.join(LOCKFILE_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(PackageError::MissingLockfile { path });
        }
        Err(source) => return Err(PackageError::Read { path, source }),
    };
    let lockfile = Lockfile::parse(&text).map_err(|error| PackageError::InvalidLockfile {
        path: path.clone(),
        message: lockfile_error_message(error),
    })?;
    let expected_dependencies: BTreeMap<String, String> = manifest
        .dependencies
        .iter()
        .map(|(name, spec)| (name.clone(), spec.version.clone()))
        .collect();
    if lockfile.root.dependencies != expected_dependencies
        || lockfile.root.dev_dependencies != manifest.dev.dependencies
    {
        return Err(PackageError::OutdatedLockfile { path });
    }
    Ok(Some(lockfile))
}

/// Compute the reachable npm package graph for a project.
///
/// `app_files` and `test_files` are scanned for root bare imports; when
/// `test_files` is empty the caller is computing an app-only mode, so dev-only
/// dependencies are rejected from every app file. Package files are read only
/// from the extracted package directories in the global `store`.
pub fn build_package_graph(
    root: &Path,
    manifest: &Manifest,
    app_files: &[FileEntry],
    test_files: &[FileEntry],
    store: &Store,
    env: ts::NodeEnv,
) -> Result<PackageGraph, PackageError> {
    let lockfile = match load_and_validate_lockfile(root, manifest)? {
        Some(lockfile) => lockfile,
        None => Lockfile {
            lockfile_version: deps::LOCKFILE_VERSION,
            root: LockRoot::default(),
            packages: BTreeMap::new(),
        },
    };
    let mut builder = GraphBuilder::new(manifest, store, &lockfile, env)?;
    let test_paths: BTreeSet<String> = test_files.iter().map(|file| file.path.clone()).collect();
    let mut root_files: BTreeMap<String, (&FileEntry, bool)> = BTreeMap::new();
    for entry in app_files {
        let allow_dev = test_paths.contains(&entry.path);
        root_files.insert(entry.path.clone(), (entry, allow_dev));
    }
    for entry in test_files {
        root_files.insert(entry.path.clone(), (entry, true));
    }
    for (_, (entry, allow_dev)) in root_files {
        builder.scan_root_file(entry, allow_dev)?;
    }
    builder.scan_package_queue()?;
    builder.finish()
}

fn lockfile_error_message(error: deps::DepError) -> String {
    match error {
        deps::DepError::Lockfile(message) => message,
        other => other.to_string(),
    }
}

const SUPPORTED_BARE_NODE_BUILTINS: &[&str] = &[
    "assert",
    "async_hooks",
    "buffer",
    "child_process",
    "crypto",
    "dgram",
    "diagnostics_channel",
    "dns",
    "events",
    "fs",
    "fs/promises",
    "http",
    "https",
    "module",
    "net",
    "os",
    "path",
    "perf_hooks",
    "process",
    "querystring",
    "readline",
    "readline/promises",
    "stream",
    "string_decoder",
    "timers",
    "tls",
    "tty",
    "url",
    "util",
    "v8",
    "vm",
    "worker_threads",
    "zlib",
];

// Unsupported Node builtins fail with a named diagnostic rather than falling
// through to package lookup. `node:*` specifiers are rejected separately.
const UNSUPPORTED_BARE_NODE_BUILTINS: &[&str] = &[
    "cluster",
    "constants",
    "domain",
    "inspector",
    "punycode",
    "repl",
    "sys",
    "test",
    "trace_events",
    "wasi",
];

fn bare_node_builtin_target(specifier: &str) -> Option<String> {
    if SUPPORTED_BARE_NODE_BUILTINS.contains(&specifier) {
        Some(format!("node:{specifier}"))
    } else {
        None
    }
}

fn is_unsupported_bare_node_builtin(specifier: &str) -> bool {
    UNSUPPORTED_BARE_NODE_BUILTINS.contains(&specifier)
}

fn is_relative_specifier(specifier: &str) -> bool {
    specifier == "." || specifier == ".." || specifier.starts_with("./") || specifier.starts_with("../")
}

fn package_file_exists(files: &BTreeSet<String>, path: &str) -> bool {
    !ts::is_dts_path(path)
        && !path.to_ascii_lowercase().ends_with(".node")
        && crate::paths::is_canonical_bundle_path(path)
        && files.contains(path)
}

fn package_file_kind(path: &str) -> FileKind {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    match name.rsplit_once('.').map(|(_, extension)| extension) {
        Some("js" | "mjs" | "cjs" | "jsx") => FileKind::Js,
        Some("json") => FileKind::Json,
        _ => FileKind::Bytes,
    }
}

fn is_common_js(relative_or_virtual: &str, package_type: Option<&str>) -> bool {
    ts::is_common_js_file(relative_or_virtual, package_type)
}

fn is_whole_package_file(path: &str) -> bool {
    if ts::is_dts_path(path) {
        return false;
    }
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    matches!(
        name.rsplit_once('.').map(|(_, extension)| extension),
        Some("js" | "mjs" | "cjs" | "jsx" | "json" | "wasm")
    )
}

/// Resolve `[native.packages]` adapter targets and `node_api` packages against
/// the lockfile, enforcing package presence and built-in adapter version ranges
/// (ADR 027).
fn native_graph_config(
    manifest: &Manifest,
    lockfile: &Lockfile,
) -> Result<(BTreeMap<String, String>, BTreeSet<String>), PackageError> {
    let mut adapters = BTreeMap::new();
    let mut node_api_packages = BTreeSet::new();
    for (name, config) in &manifest.native.packages {
        let locked_versions: Vec<&str> = lockfile
            .packages
            .values()
            .filter(|package| package.name == *name)
            .map(|package| package.version.as_str())
            .collect();
        if locked_versions.is_empty() {
            return Err(PackageError::NativePackageNotLocked { package: name.clone() });
        }
        if config.node_api {
            node_api_packages.insert(name.clone());
        }
        let Some(adapter) = config
            .adapter_ref()
            .map_err(|message| PackageError::InvalidNativeConfig {
                package: name.clone(),
                message,
            })?
        else {
            continue;
        };
        let target = match adapter {
            NativeAdapterRef::Builtin(id) => {
                let Some(builtin) = korvid::adapters::builtin(&id) else {
                    return Err(PackageError::InvalidNativeConfig {
                        package: name.clone(),
                        message: format!("unknown built-in adapter `builtin:{id}`"),
                    });
                };
                for version in &locked_versions {
                    let satisfied = deps::max_satisfying(std::iter::once(*version), builtin.version_range)
                        .map_err(|error| PackageError::InvalidNativeConfig {
                            package: name.clone(),
                            message: format!(
                                "built-in adapter `builtin:{}` has an invalid version range: {error}",
                                builtin.id
                            ),
                        })?
                        .is_some();
                    if !satisfied {
                        return Err(PackageError::NativeAdapterVersion {
                            adapter: format!("builtin:{id}"),
                            package: name.clone(),
                            range: builtin.version_range.to_owned(),
                            version: (*version).to_owned(),
                        });
                    }
                }
                builtin.module_specifier.to_owned()
            }
            NativeAdapterRef::Module(path) => path,
        };
        adapters.insert(name.clone(), target);
    }
    Ok((adapters, node_api_packages))
}

fn locked_key_for(lockfile: &Lockfile, name: &str, version: &str) -> Option<String> {
    let exact = format!("{name}@{version}");
    if lockfile.packages.contains_key(&exact) {
        return Some(exact);
    }
    lockfile
        .packages
        .iter()
        .find(|(_, package)| package.name == name && package.version == version)
        .map(|(key, _)| key.clone())
}

struct PackageInstance {
    dir: PathBuf,
    prefix: String,
    package_json: deps::PackageJson,
    file_set: BTreeSet<String>,
    dependencies: BTreeMap<String, String>,
}

struct QueuedFile {
    key: String,
    virtual_path: String,
}

enum RelativeMatch {
    File(String),
    Missing,
}

struct GraphBuilder<'a> {
    manifest: &'a Manifest,
    store: &'a Store,
    lockfile: &'a Lockfile,
    env: ts::NodeEnv,
    conditions: Vec<String>,
    include_whole: BTreeSet<String>,
    native_adapters: BTreeMap<String, String>,
    node_api_packages: BTreeSet<String>,
    instances: BTreeMap<String, PackageInstance>,
    files: BTreeMap<String, VirtualFile>,
    selected_files: BTreeMap<String, BTreeSet<String>>,
    esm_files: BTreeMap<String, BTreeSet<String>>,
    queue: VecDeque<QueuedFile>,
    queued: BTreeSet<String>,
    root_imports: BTreeMap<String, String>,
    package_imports: BTreeMap<String, BTreeMap<String, String>>,
    warnings: BTreeSet<String>,
    dynamic_expanded: BTreeSet<String>,
    include_whole_expanded: BTreeSet<String>,
}

impl<'a> GraphBuilder<'a> {
    fn new(
        manifest: &'a Manifest,
        store: &'a Store,
        lockfile: &'a Lockfile,
        env: ts::NodeEnv,
    ) -> Result<Self, PackageError> {
        let conditions = manifest
            .npm
            .as_ref()
            .map(|npm| npm.conditions.clone())
            .unwrap_or_default();
        let include_whole = manifest
            .npm
            .as_ref()
            .map(|npm| npm.include_whole.iter().cloned().collect())
            .unwrap_or_default();
        let (native_adapters, node_api_packages) = native_graph_config(manifest, lockfile)?;
        Ok(Self {
            manifest,
            store,
            lockfile,
            env,
            conditions,
            include_whole,
            native_adapters,
            node_api_packages,
            instances: BTreeMap::new(),
            files: BTreeMap::new(),
            selected_files: BTreeMap::new(),
            esm_files: BTreeMap::new(),
            queue: VecDeque::new(),
            queued: BTreeSet::new(),
            root_imports: BTreeMap::new(),
            package_imports: BTreeMap::new(),
            warnings: BTreeSet::new(),
            dynamic_expanded: BTreeSet::new(),
            include_whole_expanded: BTreeSet::new(),
        })
    }

    fn scan_root_file(&mut self, entry: &FileEntry, allow_dev: bool) -> Result<(), PackageError> {
        if entry.kind != FileKind::Js {
            return Ok(());
        }
        let source = std::str::from_utf8(&entry.bytes).map_err(|_| PackageError::Scan {
            path: entry.path.clone(),
            line: 1,
            column: 1,
            message: "source file is not valid UTF-8".to_owned(),
        })?;
        let scan = ts::scan_imports(&entry.path, source).map_err(|error| PackageError::Scan {
            path: error.path,
            line: error.line,
            column: error.column,
            message: error.message,
        })?;
        for import in &scan.imports {
            if let Some(target) = self.resolve_root_import(&import.specifier, &entry.path, allow_dev)? {
                self.root_imports.insert(import.specifier.clone(), target);
            }
        }
        Ok(())
    }

    fn resolve_root_import(
        &mut self,
        specifier: &str,
        importer: &str,
        allow_dev: bool,
    ) -> Result<Option<String>, PackageError> {
        let Some((name, _)) = deps::split_package_specifier(specifier) else {
            return Ok(None);
        };
        let range = if let Some(dependency) = self.manifest.dependencies.get(&name) {
            dependency.version.clone()
        } else if let Some(dev_range) = self.manifest.dev.dependencies.get(&name) {
            if !allow_dev {
                return Err(PackageError::DevDependencyFromApp {
                    importer: importer.to_owned(),
                    specifier: specifier.to_owned(),
                    package: name,
                });
            }
            dev_range.clone()
        } else {
            return Ok(None);
        };
        let key = self.root_locked_key(&name, &range, specifier)?;
        if let Some(target) = self.native_adapters.get(&name).cloned() {
            let Some((_, subpath)) = deps::split_package_specifier(specifier) else {
                return Err(PackageError::Resolution {
                    package: name,
                    specifier: specifier.to_owned(),
                    message: "not a valid package specifier".to_owned(),
                });
            };
            if subpath != "." {
                return Err(PackageError::NativeAdapterSubpath {
                    package: name,
                    specifier: specifier.to_owned(),
                });
            }
            let _ = key;
            return Ok(Some(target));
        }
        self.ensure_instance(&key)?;
        let resolved = {
            let conditions = &self.conditions;
            let instance = match self.instances.get(&key) {
                Some(instance) => instance,
                None => return Err(PackageError::MissingLockedPackage { package: key.clone() }),
            };
            let exists = |path: &str| package_file_exists(&instance.file_set, path);
            deps::resolve_package_specifier_for(
                ExportKind::Import,
                &instance.package_json,
                &name,
                specifier,
                conditions,
                &exists,
            )
        };
        let relative = resolved.map_err(|error| PackageError::Resolution {
            package: key.clone(),
            specifier: specifier.to_owned(),
            message: error.to_string(),
        })?;
        self.mark_esm_override(&key, &relative, ExportKind::Import, specifier, &name);
        Ok(Some(self.include_entry_file(&key, &relative)?))
    }

    fn root_locked_key(&self, name: &str, range: &str, specifier: &str) -> Result<String, PackageError> {
        let versions: Vec<&str> = self
            .lockfile
            .packages
            .values()
            .filter(|package| package.name == name)
            .map(|package| package.version.as_str())
            .collect();
        if versions.is_empty() {
            return Err(PackageError::Resolution {
                package: name.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("package `{name}` is not in `korvid.lock`; run `korvid install`"),
            });
        }
        let version = deps::max_satisfying(versions, range)
            .map_err(|error| PackageError::Resolution {
                package: name.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("invalid version range `{range}`: {error}"),
            })?
            .ok_or_else(|| PackageError::Resolution {
                package: name.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("no locked version of `{name}` satisfies `{range}`; run `korvid install`"),
            })?;
        locked_key_for(self.lockfile, name, &version).ok_or_else(|| PackageError::Resolution {
            package: name.to_owned(),
            specifier: specifier.to_owned(),
            message: format!("locked package `{name}@{version}` is missing from `korvid.lock`; run `korvid install`"),
        })
    }

    fn ensure_instance(&mut self, key: &str) -> Result<(), PackageError> {
        if self.instances.contains_key(key) {
            return Ok(());
        }
        let (name, integrity, dependencies) = match self.lockfile.packages.get(key) {
            Some(locked) => (
                locked.name.clone(),
                locked.integrity.clone(),
                locked.dependencies.clone(),
            ),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        let dir = self
            .store
            .package_dir(key, &integrity)
            .map_err(|error| PackageError::Store {
                package: key.to_owned(),
                message: error.to_string(),
            })?;
        if !dir.is_dir() {
            return Err(PackageError::MissingPackage {
                package: key.to_owned(),
            });
        }
        let manifest_path = dir.join("package.json");
        let package_json = match fs::read_to_string(&manifest_path) {
            Ok(text) => deps::PackageJson::parse(&text).map_err(|error| PackageError::InvalidPackageJson {
                package: key.to_owned(),
                message: error.to_string(),
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(PackageError::InvalidPackageJson {
                    package: key.to_owned(),
                    message: "package.json is missing".to_owned(),
                });
            }
            Err(source) => {
                return Err(PackageError::Read {
                    path: manifest_path,
                    source,
                });
            }
        };
        let prefix = format!("{VIRTUAL_ROOT}{key}/node_modules/{name}/");
        let prefix_without_slash = prefix.trim_end_matches('/');
        if !crate::paths::is_canonical_bundle_path(prefix_without_slash) {
            return Err(PackageError::InvalidVirtualPath {
                package: key.to_owned(),
                path: prefix,
            });
        }
        let file_set = collect_package_files(&dir, key)?;
        let instance = PackageInstance {
            dir,
            prefix,
            package_json,
            file_set,
            dependencies,
        };
        self.instances.insert(key.to_owned(), instance);
        if self.include_whole.contains(&name) {
            self.expand_include_whole(key)?;
        }
        Ok(())
    }

    fn expand_include_whole(&mut self, key: &str) -> Result<(), PackageError> {
        let eligible = match self.instances.get(key) {
            Some(instance) => instance
                .file_set
                .iter()
                .filter(|path| is_whole_package_file(path))
                .cloned()
                .collect::<Vec<_>>(),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        if !self.include_whole_expanded.insert(key.to_owned()) {
            return Ok(());
        }
        let count = eligible.len();
        self.warnings.insert(format!(
            "package `{key}` is listed in `[npm].include_whole`; including {count} package files"
        ));
        for relative in eligible {
            self.include_package_file(key, &relative)?;
        }
        Ok(())
    }

    fn expand_dynamic_import(&mut self, key: &str) -> Result<(), PackageError> {
        let eligible = match self.instances.get(key) {
            Some(instance) => instance
                .file_set
                .iter()
                .filter(|path| is_whole_package_file(path))
                .cloned()
                .collect::<Vec<_>>(),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        if !self.dynamic_expanded.insert(key.to_owned()) {
            return Ok(());
        }
        self.warnings.insert(format!(
            "package `{key}` has a non-literal dynamic import; including all JS, JSON and WASM package files"
        ));
        for relative in eligible {
            self.include_package_file(key, &relative)?;
        }
        Ok(())
    }

    fn include_entry_file(&mut self, key: &str, relative: &str) -> Result<String, PackageError> {
        if !crate::paths::is_canonical_bundle_path(relative) {
            return Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: relative.to_owned(),
                message: "resolved package entry is not a package-relative path".to_owned(),
            });
        }
        let prefix = match self.instances.get(key) {
            Some(instance) => instance.prefix.clone(),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        let virtual_path = format!("{prefix}{relative}");
        if !crate::paths::is_canonical_bundle_path(&virtual_path) {
            return Err(PackageError::InvalidVirtualPath {
                package: key.to_owned(),
                path: virtual_path,
            });
        }
        self.include_package_file(key, relative)?;
        Ok(virtual_path)
    }

    fn include_package_file(&mut self, key: &str, relative: &str) -> Result<(), PackageError> {
        let (dir, prefix, known) = match self.instances.get(key) {
            Some(instance) => (
                instance.dir.clone(),
                instance.prefix.clone(),
                instance.file_set.contains(relative),
            ),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        if !crate::paths::is_canonical_bundle_path(relative) {
            return Err(PackageError::InvalidPackagePath {
                package: key.to_owned(),
                message: format!("`{relative}` is not a package-relative path"),
            });
        }
        if !known {
            return Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: relative.to_owned(),
                message: format!("package file `{relative}` does not exist"),
            });
        }
        let virtual_path = format!("{prefix}{relative}");
        if !crate::paths::is_canonical_bundle_path(&virtual_path) {
            return Err(PackageError::InvalidVirtualPath {
                package: key.to_owned(),
                path: virtual_path,
            });
        }
        if self.files.contains_key(&virtual_path) {
            return Ok(());
        }
        let mut fs_path = dir;
        for segment in relative.split('/') {
            fs_path.push(segment);
        }
        let bytes = fs::read(&fs_path).map_err(|source| PackageError::Read { path: fs_path, source })?;
        let kind = package_file_kind(relative);
        self.files.insert(
            virtual_path.clone(),
            VirtualFile {
                path: virtual_path.clone(),
                kind,
                bytes,
            },
        );
        self.selected_files
            .entry(key.to_owned())
            .or_default()
            .insert(relative.to_owned());
        if kind == FileKind::Js && self.queued.insert(virtual_path.clone()) {
            self.queue.push_back(QueuedFile {
                key: key.to_owned(),
                virtual_path,
            });
        }
        Ok(())
    }

    fn package_file_is_common_js(&self, key: &str, virtual_path: &str) -> bool {
        let Some(instance) = self.instances.get(key) else {
            return false;
        };
        let relative = virtual_path.strip_prefix(&instance.prefix).unwrap_or(virtual_path);
        if self.esm_files.get(key).is_some_and(|files| files.contains(relative)) {
            return false;
        }
        is_common_js(virtual_path, instance.package_json.package_type.as_deref())
    }

    /// Record `relative` as ESM-only when the resolution reaches it through a
    /// non-standard ESM branch: the bundler-style `module` field or an
    /// `exports` `import`/`module` condition target (or a `.mjs` target).
    fn mark_esm_override(&mut self, key: &str, relative: &str, kind: ExportKind, specifier: &str, name: &str) {
        let esm = {
            let Some(instance) = self.instances.get(key) else {
                return;
            };
            let exists = |path: &str| package_file_exists(&instance.file_set, path);
            let package = &instance.package_json;
            deps::uses_module_field(kind, package, name, specifier, &self.conditions, &exists)
                || deps::uses_esm_export(kind, package, name, specifier, &self.conditions, &exists)
        };
        if esm {
            self.esm_files
                .entry(key.to_owned())
                .or_default()
                .insert(relative.to_owned());
        }
    }

    fn scan_package_queue(&mut self) -> Result<(), PackageError> {
        while let Some(item) = self.queue.pop_front() {
            let bytes = match self.files.get(&item.virtual_path) {
                Some(file) => file.bytes.clone(),
                None => continue,
            };
            let source = std::str::from_utf8(&bytes).map_err(|_| PackageError::Scan {
                path: item.virtual_path.clone(),
                line: 1,
                column: 1,
                message: "package file is not valid UTF-8".to_owned(),
            })?;
            if self.package_file_is_common_js(&item.key, &item.virtual_path) {
                self.scan_common_js_package_file(&item.key, &item.virtual_path, source)?;
            } else {
                self.scan_esm_package_file(&item.key, &item.virtual_path, source)?;
            }
        }
        Ok(())
    }

    fn scan_esm_package_file(&mut self, key: &str, virtual_path: &str, source: &str) -> Result<(), PackageError> {
        let scan = ts::scan_imports(virtual_path, source).map_err(|error| PackageError::Scan {
            path: error.path,
            line: error.line,
            column: error.column,
            message: error.message,
        })?;
        for import in &scan.imports {
            if is_relative_specifier(&import.specifier) {
                let target = self.resolve_relative_import(key, virtual_path, &import.specifier)?;
                if self.package_file_is_esm_override(key, virtual_path) {
                    self.propagate_esm_to_relative(key, &target);
                }
            } else {
                self.resolve_package_import(key, &import.specifier, ExportKind::Import)?;
            }
        }
        if scan.has_non_literal_dynamic_import {
            self.expand_dynamic_import(key)?;
        }
        Ok(())
    }

    /// Whether `virtual_path` is ESM only because it was reached through an
    /// ESM override (`module` field or an `exports` `import`/`module`
    /// condition; the package itself is not `type: module`).
    fn package_file_is_esm_override(&self, key: &str, virtual_path: &str) -> bool {
        let Some(instance) = self.instances.get(key) else {
            return false;
        };
        let relative = virtual_path.strip_prefix(&instance.prefix).unwrap_or(virtual_path);
        self.esm_files.get(key).is_some_and(|files| files.contains(relative))
    }

    /// Files that an ESM-override entry imports are part of the same ESM tree:
    /// a `.js`/`.jsx` relative import of an ESM-override file is ESM too, even
    /// though the package has no `"type": "module"`.
    fn propagate_esm_to_relative(&mut self, key: &str, virtual_path: &str) {
        let Some(instance) = self.instances.get(key) else {
            return;
        };
        let relative = virtual_path
            .strip_prefix(&instance.prefix)
            .unwrap_or(virtual_path)
            .to_owned();
        let lower = relative.to_ascii_lowercase();
        if !(lower.ends_with(".js") || lower.ends_with(".jsx")) {
            return;
        }
        self.esm_files.entry(key.to_owned()).or_default().insert(relative);
    }

    fn scan_common_js_package_file(&mut self, key: &str, virtual_path: &str, source: &str) -> Result<(), PackageError> {
        let scan = ts::scan_common_js_with_env(virtual_path, source, self.env).map_err(|error| PackageError::Scan {
            path: error.path,
            line: error.line,
            column: error.column,
            message: error.message,
        })?;
        for specifier in &scan.requires {
            let guarded = scan.guarded_requires.iter().any(|candidate| candidate == specifier);
            if is_relative_specifier(specifier) {
                match self.resolve_relative_import(key, virtual_path, specifier) {
                    Ok(target) => self.record_package_import(key, specifier, &target)?,
                    Err(PackageError::Resolution { .. }) if guarded => continue,
                    Err(error) => return Err(error),
                }
            } else if let Err(error) = self.resolve_package_import(key, specifier, ExportKind::Require) {
                // `try { require("optional") } catch {}` is a Node idiom for an
                // optional feature probe: the module may be missing, and the
                // loader compiles the call to a catchable runtime throw.
                if !matches!(error, PackageError::Resolution { .. }) || !guarded {
                    return Err(error);
                }
            }
        }
        for specifier in &scan.dynamic_imports {
            if is_relative_specifier(specifier) {
                let target = self.resolve_relative_import(key, virtual_path, specifier)?;
                self.record_package_import(key, specifier, &target)?;
            } else {
                self.resolve_package_import(key, specifier, ExportKind::Import)?;
            }
        }
        if scan.has_non_literal_dynamic_import {
            self.expand_dynamic_import(key)?;
        }
        Ok(())
    }

    fn resolve_package_import(&mut self, key: &str, specifier: &str, kind: ExportKind) -> Result<(), PackageError> {
        if specifier.starts_with("node:") {
            if crate::paths::is_node_builtin(specifier) {
                return self.record_package_import(key, specifier, specifier);
            }
            return Err(PackageError::UnsupportedNodeBuiltin {
                package: key.to_owned(),
                builtin: specifier.to_owned(),
            });
        }
        if let Some(target) = bare_node_builtin_target(specifier) {
            return self.record_package_import(key, specifier, &target);
        }
        if is_unsupported_bare_node_builtin(specifier) {
            return Err(PackageError::UnsupportedNodeBuiltin {
                package: key.to_owned(),
                builtin: specifier.to_owned(),
            });
        }
        let target = self.resolve_package_bare_import(key, specifier, kind)?;
        self.record_package_import(key, specifier, &target)
    }

    fn record_package_import(&mut self, key: &str, specifier: &str, target: &str) -> Result<(), PackageError> {
        if !crate::paths::is_canonical_bundle_path(target) {
            return Err(PackageError::InvalidVirtualPath {
                package: key.to_owned(),
                path: target.to_owned(),
            });
        }
        let prefix = match self.instances.get(key) {
            Some(instance) => instance.prefix.clone(),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        self.package_imports
            .entry(prefix)
            .or_default()
            .insert(specifier.to_owned(), target.to_owned());
        Ok(())
    }

    fn resolve_package_bare_import(
        &mut self,
        key: &str,
        specifier: &str,
        kind: ExportKind,
    ) -> Result<String, PackageError> {
        let Some((name, loader_subpath)) = deps::split_package_specifier(specifier) else {
            return Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
                message: "not a valid package specifier".to_owned(),
            });
        };
        if name == "node-gyp-build" || name == "bindings" {
            let package_name = self
                .lockfile
                .packages
                .get(key)
                .map(|package| package.name.clone())
                .unwrap_or_else(|| {
                    key.rsplit_once('@')
                        .map(|(package, _)| package.to_owned())
                        .unwrap_or_else(|| key.to_owned())
                });
            if !self.node_api_packages.contains(&package_name) {
                return Err(PackageError::NativeLoaderRequiresOptIn {
                    package: key.to_owned(),
                    loader: name,
                });
            }
            if loader_subpath != "." {
                return Err(PackageError::Resolution {
                    package: key.to_owned(),
                    specifier: specifier.to_owned(),
                    message: format!("the built-in `{name}` shim supports only the package root"),
                });
            }
            if name == "bindings" {
                let prefix = match self.instances.get(key) {
                    Some(instance) => instance.prefix.clone(),
                    None => {
                        return Err(PackageError::MissingLockedPackage {
                            package: key.to_owned(),
                        });
                    }
                };
                return Ok(korvid::adapters::bindings_shim_specifier(prefix.trim_end_matches('/')));
            }
            return Ok("korvid/napi-loader".to_owned());
        }
        if let Some(target) = self.native_adapters.get(&name).cloned() {
            let Some((_, subpath)) = deps::split_package_specifier(specifier) else {
                return Err(PackageError::Resolution {
                    package: key.to_owned(),
                    specifier: specifier.to_owned(),
                    message: "not a valid package specifier".to_owned(),
                });
            };
            if subpath != "." {
                return Err(PackageError::NativeAdapterSubpath {
                    package: name,
                    specifier: specifier.to_owned(),
                });
            }
            if !self.lockfile.packages.values().any(|package| package.name == name) {
                return Err(PackageError::Resolution {
                    package: key.to_owned(),
                    specifier: specifier.to_owned(),
                    message: format!("adapted package `{name}` is not in `korvid.lock`; run `korvid install`"),
                });
            }
            return Ok(target);
        }
        let (dependency_version, peer_range, peer_optional) = match self.instances.get(key) {
            Some(instance) => {
                let optional = instance
                    .package_json
                    .peer_dependencies_meta
                    .as_ref()
                    .and_then(|meta| meta.get(&name))
                    .and_then(|entry| entry.get("optional"))
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false);
                (
                    instance.dependencies.get(&name).cloned(),
                    instance.package_json.peer_dependencies.get(&name).cloned(),
                    optional,
                )
            }
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        let target_key = if let Some(version) = dependency_version {
            match locked_key_for(self.lockfile, &name, &version) {
                Some(target) => target,
                None => {
                    return Err(PackageError::Resolution {
                        package: key.to_owned(),
                        specifier: specifier.to_owned(),
                        message: format!("locked dependency `{name}@{version}` is missing; run `korvid install`"),
                    });
                }
            }
        } else if let Some(range) = peer_range {
            match self.select_peer_key(&name, &range, key, specifier) {
                Ok(target) => target,
                Err(error) => {
                    if peer_optional && let Some(adapter) = korvid::adapters::builtin_for_package(&name) {
                        return Ok(adapter.module_specifier.to_owned());
                    }
                    return Err(error);
                }
            }
        } else {
            return Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("`{name}` is not declared in the package's dependencies or peerDependencies"),
            });
        };
        self.ensure_instance(&target_key)?;
        let resolved = {
            let conditions = &self.conditions;
            let target = match self.instances.get(&target_key) {
                Some(instance) => instance,
                None => {
                    return Err(PackageError::MissingLockedPackage {
                        package: target_key.clone(),
                    });
                }
            };
            let exists = |path: &str| package_file_exists(&target.file_set, path);
            deps::resolve_package_specifier_for(kind, &target.package_json, &name, specifier, conditions, &exists)
        };
        let relative = resolved.map_err(|error| PackageError::Resolution {
            package: key.to_owned(),
            specifier: specifier.to_owned(),
            message: error.to_string(),
        })?;
        self.mark_esm_override(&target_key, &relative, kind, specifier, &name);
        self.include_entry_file(&target_key, &relative)
    }

    fn select_peer_key(
        &self,
        name: &str,
        range: &str,
        parent_key: &str,
        specifier: &str,
    ) -> Result<String, PackageError> {
        let matching: Vec<&LockedPackage> = self
            .lockfile
            .packages
            .values()
            .filter(|package| package.name == name)
            .collect();
        if matching.is_empty() {
            return Err(PackageError::Resolution {
                package: parent_key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("peer dependency `{name}` is not in `korvid.lock`; run `korvid install`"),
            });
        }
        let versions: Vec<&str> = matching.iter().map(|package| package.version.as_str()).collect();
        let version = deps::max_satisfying(versions, range)
            .map_err(|error| PackageError::Resolution {
                package: parent_key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("invalid peer dependency range `{range}` for `{name}`: {error}"),
            })?
            .ok_or_else(|| PackageError::Resolution {
                package: parent_key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("no locked version of `{name}` satisfies peer range `{range}`; run `korvid install`"),
            })?;
        let keys: Vec<String> = self
            .lockfile
            .packages
            .iter()
            .filter(|(_, package)| package.name == name && package.version == version)
            .map(|(key, _)| key.clone())
            .collect();
        match keys.len() {
            0 => Err(PackageError::Resolution {
                package: parent_key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("locked peer `{name}@{version}` is missing; run `korvid install`"),
            }),
            1 => keys.into_iter().next().ok_or_else(|| PackageError::Resolution {
                package: parent_key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("locked peer `{name}@{version}` is missing; run `korvid install`"),
            }),
            _ => Err(PackageError::Resolution {
                package: parent_key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!(
                    "peer dependency `{name}` is ambiguous: multiple locked package instances satisfy `{range}`"
                ),
            }),
        }
    }

    fn resolve_relative_import(
        &mut self,
        key: &str,
        importer_virtual: &str,
        specifier: &str,
    ) -> Result<String, PackageError> {
        if specifier.contains('\\') || specifier.starts_with('/') {
            return Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
                message: "relative import must use `/` separators and stay inside the package".to_owned(),
            });
        }
        let prefix = match self.instances.get(key) {
            Some(instance) => instance.prefix.clone(),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        let mut segments: Vec<String> = importer_virtual
            .split('/')
            .filter(|segment| !segment.is_empty())
            .map(str::to_owned)
            .collect();
        if segments.pop().is_none() {
            return Err(PackageError::RelativeEscape {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
            });
        }
        for segment in specifier.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    if segments.pop().is_none() {
                        return Err(PackageError::RelativeEscape {
                            package: key.to_owned(),
                            specifier: specifier.to_owned(),
                        });
                    }
                }
                other => segments.push(other.to_owned()),
            }
        }
        let normalized = segments.join("/");
        let with_slash = format!("{normalized}/");
        if !with_slash.starts_with(&prefix) {
            return Err(PackageError::RelativeEscape {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
            });
        }
        let relative_base = with_slash[prefix.len()..].trim_end_matches('/').to_owned();
        if relative_base.is_empty() {
            return Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
                message: "relative import resolves to the package root directory".to_owned(),
            });
        }
        if relative_base.to_ascii_lowercase().ends_with(".node") {
            let name = self
                .lockfile
                .packages
                .get(key)
                .map(|package| package.name.clone())
                .unwrap_or_else(|| key.to_owned());
            if !self.node_api_packages.contains(&name) {
                return Err(PackageError::UnsupportedNativeAddon {
                    package: key.to_owned(),
                    path: relative_base,
                });
            }
            let Some(instance) = self.instances.get(key) else {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            };
            if !instance.file_set.contains(&relative_base) {
                let scripts = instance.package_json.lifecycle_scripts();
                if !scripts.is_empty() {
                    return Err(PackageError::LifecycleScriptRequired {
                        package: key.to_owned(),
                        scripts: scripts.join(", "),
                    });
                }
                return Err(PackageError::Resolution {
                    package: key.to_owned(),
                    specifier: specifier.to_owned(),
                    message: format!("package file `{relative_base}` was not found"),
                });
            }
            let virtual_path = format!("{}{relative_base}", instance.prefix);
            if !crate::paths::is_canonical_bundle_path(&virtual_path) {
                return Err(PackageError::InvalidVirtualPath {
                    package: key.to_owned(),
                    path: virtual_path,
                });
            }
            return Ok(virtual_path);
        }
        let found = match self.instances.get(key) {
            Some(instance) => find_relative_candidate(&instance.file_set, &relative_base),
            None => {
                return Err(PackageError::MissingLockedPackage {
                    package: key.to_owned(),
                });
            }
        };
        match found {
            RelativeMatch::File(relative) => self.include_entry_file(key, &relative),
            RelativeMatch::Missing => Err(PackageError::Resolution {
                package: key.to_owned(),
                specifier: specifier.to_owned(),
                message: format!("package file `{relative_base}` was not found"),
            }),
        }
    }

    fn finish(self) -> Result<PackageGraph, PackageError> {
        let mut roots = Vec::new();
        for (key, relative_files) in &self.selected_files {
            if relative_files.is_empty() {
                continue;
            }
            let Some(instance) = self.instances.get(key) else {
                continue;
            };
            roots.push(PackageRoot {
                prefix: instance.prefix.clone(),
                dir: instance.dir.clone(),
                files: relative_files.iter().cloned().collect(),
                package_type: instance.package_json.package_type.clone(),
                esm_files: self
                    .esm_files
                    .get(key)
                    .map(|files| files.iter().cloned().collect())
                    .unwrap_or_default(),
            });
        }
        roots.sort_by(|left, right| left.prefix.cmp(&right.prefix));
        let packages: Vec<korvid::ResolvedPackageImports> = self
            .package_imports
            .into_iter()
            .filter(|(_, imports)| !imports.is_empty())
            .map(|(prefix, imports)| korvid::ResolvedPackageImports { prefix, imports })
            .collect();
        let resolved_imports = korvid::ResolvedImports {
            root: self.root_imports,
            packages,
        };
        resolved_imports
            .validate()
            .map_err(|message| PackageError::InvalidResolvedImports { message })?;
        let files: Vec<VirtualFile> = self.files.into_values().collect();
        let warnings: Vec<String> = self.warnings.into_iter().collect();
        Ok(PackageGraph {
            resolved_imports,
            files,
            roots,
            warnings,
        })
    }
}

fn find_relative_candidate(file_set: &BTreeSet<String>, base: &str) -> RelativeMatch {
    let mut candidates = vec![base.to_owned()];
    let last = base.rsplit('/').next().unwrap_or(base);
    let extensionless = !last.contains('.');
    if extensionless {
        for extension in [".js", ".mjs", ".json"] {
            candidates.push(format!("{base}{extension}"));
        }
    }
    for index in ["index.js", "index.mjs", "index.json"] {
        candidates.push(format!("{base}/{index}"));
    }
    for candidate in candidates {
        if package_file_exists(file_set, &candidate) {
            return RelativeMatch::File(candidate);
        }
    }
    if extensionless {
        let common_js = format!("{base}.cjs");
        if package_file_exists(file_set, &common_js) {
            return RelativeMatch::File(common_js);
        }
    }
    let index_common_js = format!("{base}/index.cjs");
    if package_file_exists(file_set, &index_common_js) {
        return RelativeMatch::File(index_common_js);
    }
    RelativeMatch::Missing
}

pub(crate) fn collect_package_files(dir: &Path, package: &str) -> Result<BTreeSet<String>, PackageError> {
    let mut files = BTreeSet::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(dir.to_path_buf(), String::new())];
    while let Some((current, prefix)) = stack.pop() {
        let entries = fs::read_dir(&current).map_err(|source| PackageError::Read {
            path: current.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| PackageError::Read {
                path: current.clone(),
                source,
            })?;
            let file_type = entry.file_type().map_err(|source| PackageError::Read {
                path: entry.path(),
                source,
            })?;
            let name = match entry.file_name().into_string() {
                Ok(name) => name,
                Err(_) => {
                    return Err(PackageError::InvalidPackagePath {
                        package: package.to_owned(),
                        message: "path is not valid UTF-8".to_owned(),
                    });
                }
            };
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if file_type.is_dir() {
                stack.push((entry.path(), relative));
            } else if file_type.is_file() {
                files.insert(relative);
            }
        }
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deps::Lockfile;
    use std::fmt::Display;

    fn must<T, E: Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn temp_dir() -> tempfile::TempDir {
        must(tempfile::tempdir(), "create temp dir")
    }

    fn string_map(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
        entries
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn package_key(name: &str, version: &str) -> String {
        format!("{name}@{version}")
    }

    fn package_integrity(name: &str, version: &str) -> String {
        deps::sri_sha512(package_key(name, version).as_bytes())
    }

    fn locked_package(name: &str, version: &str, dependencies: &[(&str, &str)]) -> LockedPackage {
        LockedPackage {
            name: name.to_owned(),
            version: version.to_owned(),
            resolved: format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"),
            integrity: package_integrity(name, version),
            dependencies: string_map(dependencies),
            dev: false,
            optional: false,
            os: None,
            cpu: None,
            libc: None,
        }
    }

    fn write_package(store: &Store, name: &str, version: &str, files: &[(&str, &[u8])]) -> PathBuf {
        let key = package_key(name, version);
        let integrity = package_integrity(name, version);
        let dir = must(store.package_dir(&key, &integrity), "package dir");
        for (relative, bytes) in files {
            let target = dir.join(relative);
            if let Some(parent) = target.parent() {
                must(fs::create_dir_all(parent), "create package directory");
            }
            must(fs::write(&target, bytes), "write package file");
        }
        dir
    }

    fn write_lockfile(
        root: &Path,
        dependencies: &[(&str, &str)],
        dev_dependencies: &[(&str, &str)],
        packages: Vec<LockedPackage>,
    ) {
        let lockfile = Lockfile {
            lockfile_version: deps::LOCKFILE_VERSION,
            root: LockRoot {
                dependencies: string_map(dependencies),
                dev_dependencies: string_map(dev_dependencies),
            },
            packages: packages
                .into_iter()
                .map(|package| (package_key(&package.name, &package.version), package))
                .collect(),
        };
        must(
            fs::write(root.join(LOCKFILE_FILE), lockfile.to_json_pretty()),
            "write lockfile",
        );
    }

    fn manifest(text: &str) -> Manifest {
        must(Manifest::parse(text), "parse manifest")
    }

    fn file_entry(path: &str, source: &str) -> FileEntry {
        FileEntry {
            path: path.to_owned(),
            kind: FileKind::Js,
            bytes: source.as_bytes().to_vec(),
        }
    }

    fn root_with_manifest(text: &str) -> (tempfile::TempDir, PathBuf, Store, Manifest) {
        let dir = temp_dir();
        let cache = dir.path().join("cache");
        let store = Store::open(&cache);
        let manifest = manifest(text);
        let root = dir.path().to_path_buf();
        (dir, root, store, manifest)
    }

    fn virtual_path(key: &str, name: &str, relative: &str) -> String {
        format!("{VIRTUAL_ROOT}{key}/node_modules/{name}/{relative}")
    }

    fn package_prefix(key: &str, name: &str) -> String {
        format!("{VIRTUAL_ROOT}{key}/node_modules/{name}/")
    }

    #[test]
    fn resolves_root_and_transitive_packages_with_exports_conditions_subpaths_and_json() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
zustand = "^5.0.0"

[npm]
conditions = ["browser"]
"#,
        );
        write_lockfile(
            &root,
            &[("zustand", "^5.0.0")],
            &[],
            vec![
                locked_package("zustand", "5.0.0", &[("use-sync-external-store", "1.2.0")]),
                locked_package("use-sync-external-store", "1.2.0", &[]),
            ],
        );
        write_package(
            &store,
            "zustand",
            "5.0.0",
            &[
                (
                    "package.json",
                    br#"{
                        "name": "zustand",
                        "version": "5.0.0",
                        "type": "module",
                        "exports": {
                            ".": { "require": "./cjs/index.cjs", "import": "./esm/index.mjs" },
                            "./sub": "./esm/sub.js",
                            "./feature": { "browser": "./esm/feature-browser.js", "default": "./esm/feature-default.js" }
                        }
                    }"#,
                ),
                (
                    "esm/index.mjs",
                    b"import { dep } from 'use-sync-external-store/shim';\nimport { leaf } from './leaf.js';\nimport data from './data.json';\nexport const value = dep + leaf + data.answer;\n",
                ),
                ("esm/leaf.js", b"export const leaf = 'leaf';\n"),
                ("esm/sub.js", b"import { leaf } from './leaf.js';\nexport const sub = leaf;\n"),
                ("esm/feature-browser.js", b"export const feature = 'browser';\n"),
                ("esm/feature-default.js", b"export const feature = 'default';\n"),
                ("esm/data.json", b"{\"answer\":42}\n"),
                ("cjs/index.cjs", b"module.exports = {};\n"),
                ("types/index.d.ts", b"export declare const value: string;\n"),
                ("unused/extra.js", b"export const unused = true;\n"),
            ],
        );
        write_package(
            &store,
            "use-sync-external-store",
            "1.2.0",
            &[
                (
                    "package.json",
                    br#"{
                        "name": "use-sync-external-store",
                        "version": "1.2.0",
                        "type": "module",
                        "exports": { ".": "./index.js", "./shim": "./shim/index.js" }
                    }"#,
                ),
                ("shim/index.js", b"export const dep = 'dep';\n"),
                ("index.js", b"export const other = true;\n"),
            ],
        );
        let app_files = vec![file_entry(
            "src/main.js",
            "import { value } from 'zustand';\nimport { sub } from 'zustand/sub';\nimport { feature } from 'zustand/feature';\nimport 'host-only-module';\nconsole.log(value, sub, feature);\n",
        )];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let zustand_prefix = package_prefix("zustand@5.0.0", "zustand");
        let use_sync_prefix = package_prefix("use-sync-external-store@1.2.0", "use-sync-external-store");
        assert_eq!(
            graph.resolved_imports.root,
            BTreeMap::from([
                (
                    "zustand".to_owned(),
                    virtual_path("zustand@5.0.0", "zustand", "esm/index.mjs")
                ),
                (
                    "zustand/sub".to_owned(),
                    virtual_path("zustand@5.0.0", "zustand", "esm/sub.js")
                ),
                (
                    "zustand/feature".to_owned(),
                    virtual_path("zustand@5.0.0", "zustand", "esm/feature-browser.js"),
                ),
            ])
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: zustand_prefix.clone(),
                imports: BTreeMap::from([(
                    "use-sync-external-store/shim".to_owned(),
                    virtual_path(
                        "use-sync-external-store@1.2.0",
                        "use-sync-external-store",
                        "shim/index.js"
                    ),
                )]),
            }]
        );
        assert!(graph.resolved_imports.validate().is_ok());
        assert!(graph.warnings.is_empty());
        let file_paths: Vec<String> = graph.files.iter().map(|file| file.path.clone()).collect();
        assert_eq!(
            file_paths,
            vec![
                virtual_path(
                    "use-sync-external-store@1.2.0",
                    "use-sync-external-store",
                    "shim/index.js"
                ),
                virtual_path("zustand@5.0.0", "zustand", "esm/data.json"),
                virtual_path("zustand@5.0.0", "zustand", "esm/feature-browser.js"),
                virtual_path("zustand@5.0.0", "zustand", "esm/index.mjs"),
                virtual_path("zustand@5.0.0", "zustand", "esm/leaf.js"),
                virtual_path("zustand@5.0.0", "zustand", "esm/sub.js"),
            ]
        );
        let kinds: Vec<FileKind> = graph.files.iter().map(|file| file.kind).collect();
        assert_eq!(
            kinds,
            vec![
                FileKind::Js,
                FileKind::Json,
                FileKind::Js,
                FileKind::Js,
                FileKind::Js,
                FileKind::Js,
            ]
        );
        let json_file = match graph.files.iter().find(|file| file.path.ends_with("esm/data.json")) {
            Some(file) => file,
            None => panic!("data.json should be included"),
        };
        assert_eq!(json_file.bytes, b"{\"answer\":42}\n");
        assert_eq!(
            graph.roots,
            vec![
                PackageRoot {
                    prefix: use_sync_prefix,
                    dir: must(
                        store.package_dir(
                            "use-sync-external-store@1.2.0",
                            &package_integrity("use-sync-external-store", "1.2.0"),
                        ),
                        "use-sync package dir",
                    ),
                    files: vec!["shim/index.js".to_owned()],
                    package_type: Some("module".to_owned()),
                    esm_files: Vec::new(),
                },
                PackageRoot {
                    prefix: zustand_prefix,
                    dir: must(
                        store.package_dir("zustand@5.0.0", &package_integrity("zustand", "5.0.0")),
                        "zustand package dir",
                    ),
                    files: vec![
                        "esm/data.json".to_owned(),
                        "esm/feature-browser.js".to_owned(),
                        "esm/index.mjs".to_owned(),
                        "esm/leaf.js".to_owned(),
                        "esm/sub.js".to_owned(),
                    ],
                    package_type: Some("module".to_owned()),
                    esm_files: Vec::new(),
                },
            ]
        );
        assert!(
            !graph.resolved_imports.root.contains_key("host-only-module"),
            "unknown root specifiers stay unresolved"
        );
    }

    #[test]
    fn non_literal_dynamic_import_includes_remaining_supported_files_with_warning() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
dynamic-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("dynamic-pkg", "^1.0.0")],
            &[],
            vec![locked_package("dynamic-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "dynamic-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"dynamic-pkg","version":"1.0.0","type":"module"}"#,
                ),
                (
                    "index.js",
                    b"const target = './extra.js';\nexport const load = () => import(target);\n",
                ),
                (
                    "extra.js",
                    b"import { dep } from './dep.js';\nexport const extra = dep;\n",
                ),
                ("dep.js", b"export const dep = 1;\n"),
                ("data.json", b"{\"kind\":\"json\"}\n"),
                ("image.wasm", b"\0asm\x01\0\0\0"),
                ("style.css", b"body {}\n"),
                ("types.d.ts", b"export declare const x: number;\n"),
                ("legacy.cjs", b"module.exports = 1;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'dynamic-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let key = "dynamic-pkg@1.0.0";
        let file_paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            file_paths,
            vec![
                virtual_path(key, "dynamic-pkg", "data.json"),
                virtual_path(key, "dynamic-pkg", "dep.js"),
                virtual_path(key, "dynamic-pkg", "extra.js"),
                virtual_path(key, "dynamic-pkg", "image.wasm"),
                virtual_path(key, "dynamic-pkg", "index.js"),
                virtual_path(key, "dynamic-pkg", "legacy.cjs"),
                virtual_path(key, "dynamic-pkg", "package.json"),
            ]
        );
        let kinds: Vec<FileKind> = graph.files.iter().map(|file| file.kind).collect();
        assert_eq!(
            kinds,
            vec![
                FileKind::Json,
                FileKind::Js,
                FileKind::Js,
                FileKind::Bytes,
                FileKind::Js,
                FileKind::Js,
                FileKind::Json,
            ]
        );
        assert_eq!(graph.warnings.len(), 1);
        let warning = &graph.warnings[0];
        assert!(warning.contains("dynamic-pkg@1.0.0"), "{warning}");
        assert!(warning.contains("non-literal dynamic import"), "{warning}");
    }

    #[test]
    fn include_whole_includes_all_supported_files_and_skips_declarations() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
whole-pkg = "^1.0.0"

[npm]
include_whole = ["whole-pkg"]
"#,
        );
        write_lockfile(
            &root,
            &[("whole-pkg", "^1.0.0")],
            &[],
            vec![locked_package("whole-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "whole-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"whole-pkg","version":"1.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const main = 1;\n"),
                ("src/extra.mjs", b"export const extra = 2;\n"),
                (
                    "ui/Component.jsx",
                    b"export function Component() {\n    return <div />;\n}\n",
                ),
                ("data.json", b"{\"ok\":true}\n"),
                ("image.wasm", b"\0asm\x01\0\0\0"),
                ("types/index.d.ts", b"export declare const main: number;\n"),
                ("legacy.cjs", b"module.exports = 1;\n"),
                ("readme.txt", b"readme\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'whole-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let key = "whole-pkg@1.0.0";
        let file_paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            file_paths,
            vec![
                virtual_path(key, "whole-pkg", "data.json"),
                virtual_path(key, "whole-pkg", "image.wasm"),
                virtual_path(key, "whole-pkg", "index.js"),
                virtual_path(key, "whole-pkg", "legacy.cjs"),
                virtual_path(key, "whole-pkg", "package.json"),
                virtual_path(key, "whole-pkg", "src/extra.mjs"),
                virtual_path(key, "whole-pkg", "ui/Component.jsx"),
            ]
        );
        let component = match graph.files.iter().find(|file| file.path.ends_with("Component.jsx")) {
            Some(file) => file,
            None => panic!("Component.jsx should be included"),
        };
        assert_eq!(component.kind, FileKind::Js);
        assert!(
            !file_paths
                .iter()
                .any(|path| path.ends_with(".d.ts") || path.ends_with(".txt")),
            "{file_paths:?}"
        );
        assert!(
            file_paths.iter().any(|path| path.ends_with("legacy.cjs")),
            "{file_paths:?}"
        );
        let legacy = match graph.files.iter().find(|file| file.path.ends_with("legacy.cjs")) {
            Some(file) => file,
            None => panic!("legacy.cjs should be included"),
        };
        assert_eq!(legacy.kind, FileKind::Js);
        assert_eq!(graph.warnings.len(), 1);
        let warning = &graph.warnings[0];
        assert!(warning.contains("[npm].include_whole"), "{warning}");
        assert!(warning.contains("whole-pkg@1.0.0"), "{warning}");
        assert!(warning.contains('7'), "{warning}");
    }

    #[test]
    fn maps_supported_bare_node_builtins_to_node_specifiers() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
builtin-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("builtin-pkg", "^1.0.0")],
            &[],
            vec![locked_package("builtin-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "builtin-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"builtin-pkg","version":"1.0.0","type":"module"}"#,
                ),
                (
                    "index.js",
                    b"import path from 'path';\nimport { promises } from 'fs/promises';\nimport url from 'node:url';\nexport const value = path + promises + url;\n",
                ),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'builtin-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: package_prefix("builtin-pkg@1.0.0", "builtin-pkg"),
                imports: BTreeMap::from([
                    ("path".to_owned(), "node:path".to_owned()),
                    ("fs/promises".to_owned(), "node:fs/promises".to_owned()),
                    ("node:url".to_owned(), "node:url".to_owned()),
                ]),
            }]
        );
        assert!(graph.resolved_imports.validate().is_ok());
    }

    #[test]
    fn rejects_unsupported_node_builtins_naming_package_and_builtin() {
        for (specifier, expected_builtin) in [("punycode", "punycode"), ("node:unknown", "node:unknown")] {
            let (_dir, root, store, manifest) = root_with_manifest(
                r#"[package]
name = "demo"

[dependencies]
bad-builtin-pkg = "^1.0.0"
"#,
            );
            write_lockfile(
                &root,
                &[("bad-builtin-pkg", "^1.0.0")],
                &[],
                vec![locked_package("bad-builtin-pkg", "1.0.0", &[])],
            );
            write_package(
                &store,
                "bad-builtin-pkg",
                "1.0.0",
                &[
                    (
                        "package.json",
                        br#"{"name":"bad-builtin-pkg","version":"1.0.0","type":"module"}"#,
                    ),
                    (
                        "index.js",
                        format!("import value from '{specifier}';\nexport default value;\n").as_bytes(),
                    ),
                ],
            );
            let app_files = vec![file_entry("src/main.js", "import 'bad-builtin-pkg';\n")];
            let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
                Ok(_) => panic!("unsupported builtin `{specifier}` should fail"),
                Err(error) => error,
            };
            match error {
                PackageError::UnsupportedNodeBuiltin { package, builtin } => {
                    assert_eq!(package, "bad-builtin-pkg@1.0.0");
                    assert_eq!(builtin, expected_builtin);
                }
                other => panic!("unexpected error variant: {other}"),
            }
            let message = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development)
            {
                Ok(_) => panic!("unsupported builtin `{specifier}` should fail"),
                Err(error) => error.to_string(),
            };
            assert!(message.contains("bad-builtin-pkg"), "{message}");
            assert!(message.contains(expected_builtin), "{message}");
        }
    }

    #[test]
    fn allows_dev_dependencies_from_test_files_and_rejects_them_from_app_files() {
        let manifest_text = r#"[package]
name = "demo"

[dev.dependencies]
test-pkg = "^1.0.0"
"#;
        let (_dir, root, store, manifest) = root_with_manifest(manifest_text);
        write_lockfile(
            &root,
            &[],
            &[("test-pkg", "^1.0.0")],
            vec![locked_package("test-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "test-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"test-pkg","version":"1.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const helper = 1;\n"),
            ],
        );
        let test_files = vec![file_entry("tests/app.test.js", "import 'test-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &[], &test_files, &store, ts::NodeEnv::Development),
            "test graph",
        );
        assert_eq!(
            graph.resolved_imports.root.get("test-pkg").map(String::as_str),
            Some(virtual_path("test-pkg@1.0.0", "test-pkg", "index.js").as_str())
        );

        let app_files = vec![file_entry("src/main.js", "import 'test-pkg';\n")];
        let error = match build_package_graph(
            &root,
            &manifest,
            &app_files,
            &test_files,
            &store,
            ts::NodeEnv::Development,
        ) {
            Ok(_) => panic!("dev dependency imported from app code should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::DevDependencyFromApp {
                importer,
                specifier,
                package,
            } => {
                assert_eq!(importer, "src/main.js");
                assert_eq!(specifier, "test-pkg");
                assert_eq!(package, "test-pkg");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("src/main.js"), "{message}");
        assert!(message.contains("test-pkg"), "{message}");
    }

    #[test]
    fn runtime_dependency_wins_over_dev_entry_with_the_same_name() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
shared = "^1.0.0"

[dev.dependencies]
shared = "^2.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("shared", "^1.0.0")],
            &[("shared", "^2.0.0")],
            vec![
                locked_package("shared", "1.0.0", &[]),
                locked_package("shared", "2.0.0", &[]),
            ],
        );
        write_package(
            &store,
            "shared",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"shared","version":"1.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const value = 1;\n"),
            ],
        );
        write_package(
            &store,
            "shared",
            "2.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"shared","version":"2.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const value = 2;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'shared';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.root.get("shared").map(String::as_str),
            Some(virtual_path("shared@1.0.0", "shared", "index.js").as_str())
        );
    }

    #[test]
    fn missing_outdated_and_invalid_lockfiles_error_with_install_hint() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
zustand = "^5.0.0"
"#,
        );
        match load_and_validate_lockfile(&root, &manifest) {
            Err(PackageError::MissingLockfile { .. }) => {}
            Err(other) => panic!("unexpected error variant: {other}"),
            Ok(_) => panic!("missing lockfile should fail"),
        }
        let missing = match build_package_graph(&root, &manifest, &[], &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("missing lockfile should fail"),
            Err(error) => error.to_string(),
        };
        assert!(missing.contains("korvid install"), "{missing}");

        write_lockfile(
            &root,
            &[("zustand", "^4.0.0")],
            &[],
            vec![locked_package("zustand", "4.0.0", &[])],
        );
        match load_and_validate_lockfile(&root, &manifest) {
            Err(PackageError::OutdatedLockfile { .. }) => {}
            Err(other) => panic!("unexpected error variant: {other}"),
            Ok(_) => panic!("outdated lockfile should fail"),
        }
        let outdated = match build_package_graph(&root, &manifest, &[], &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("outdated lockfile should fail"),
            Err(error) => error.to_string(),
        };
        assert!(outdated.contains("korvid install"), "{outdated}");
        assert!(outdated.contains("out of date"), "{outdated}");

        must(fs::write(root.join(LOCKFILE_FILE), "{"), "write invalid lockfile");
        match load_and_validate_lockfile(&root, &manifest) {
            Err(PackageError::InvalidLockfile { .. }) => {}
            Err(other) => panic!("unexpected error variant: {other}"),
            Ok(_) => panic!("malformed lockfile should fail"),
        }
    }

    #[test]
    fn missing_package_in_store_errors_naming_package_and_install_hint() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
zustand = "^5.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("zustand", "^5.0.0")],
            &[],
            vec![locked_package("zustand", "5.0.0", &[])],
        );
        let app_files = vec![file_entry("src/main.js", "import 'zustand';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("missing store package should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::MissingPackage { package } => assert_eq!(package, "zustand@5.0.0"),
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("zustand@5.0.0"), "{message}");
        assert!(message.contains("korvid install"), "{message}");
    }

    #[test]
    fn root_missing_locked_version_and_invalid_package_json_are_named_errors() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
zustand = "^5.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("zustand", "^5.0.0")],
            &[],
            vec![locked_package("zustand", "4.0.0", &[])],
        );
        let app_files = vec![file_entry("src/main.js", "import 'zustand';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("unsatisfied locked version should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::Resolution { package, specifier, .. } => {
                assert_eq!(package, "zustand");
                assert_eq!(specifier, "zustand");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        assert!(error.to_string().contains("korvid install"), "{error}");

        write_lockfile(
            &root,
            &[("zustand", "^5.0.0")],
            &[],
            vec![locked_package("zustand", "5.0.0", &[])],
        );
        write_package(&store, "zustand", "5.0.0", &[("package.json", b"{ not json")]);
        let invalid = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("invalid package.json should fail"),
            Err(error) => error,
        };
        match &invalid {
            PackageError::InvalidPackageJson { package, .. } => assert_eq!(package, "zustand@5.0.0"),
            other => panic!("unexpected error variant: {other}"),
        }
        assert!(invalid.to_string().contains("zustand@5.0.0"), "{invalid}");

        write_package(
            &store,
            "zustand",
            "5.0.0",
            &[("package.json", br#"{"name":"zustand","version":"5.0.0"}"#)],
        );
        let missing_json =
            match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
                Ok(_) => panic!("entry resolution should fail without an entry"),
                Err(error) => error,
            };
        assert!(missing_json.to_string().contains("zustand@5.0.0"), "{missing_json}");
    }

    #[test]
    fn relative_import_escaping_package_root_is_an_error() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
escape-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("escape-pkg", "^1.0.0")],
            &[],
            vec![locked_package("escape-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "escape-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"escape-pkg","version":"1.0.0","type":"module"}"#,
                ),
                ("index.js", b"import '../outside.js';\nexport default 1;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'escape-pkg';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("escaping relative import should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::RelativeEscape { package, specifier } => {
                assert_eq!(package, "escape-pkg@1.0.0");
                assert_eq!(specifier, "../outside.js");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("escape-pkg"), "{message}");
        assert!(message.contains("../outside.js"), "{message}");
    }

    #[test]
    fn commonjs_package_entry_scans_requires_and_records_mappings() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
cjs-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("cjs-pkg", "^1.0.0")],
            &[],
            vec![locked_package("cjs-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "cjs-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"cjs-pkg","version":"1.0.0","main":"index.cjs"}"#,
                ),
                ("index.cjs", b"module.exports = require(\"./impl.js\");\n"),
                (
                    "impl.js",
                    b"const leaf = require(\"./leaf.cjs\");\nmodule.exports = leaf;\n",
                ),
                ("leaf.cjs", b"module.exports = 42;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'cjs-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let key = "cjs-pkg@1.0.0";
        let prefix = package_prefix(key, "cjs-pkg");
        assert_eq!(
            graph.resolved_imports.root.get("cjs-pkg").map(String::as_str),
            Some(virtual_path(key, "cjs-pkg", "index.cjs").as_str())
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: prefix.clone(),
                imports: BTreeMap::from([
                    ("./impl.js".to_owned(), virtual_path(key, "cjs-pkg", "impl.js"),),
                    ("./leaf.cjs".to_owned(), virtual_path(key, "cjs-pkg", "leaf.cjs"),),
                ]),
            }]
        );
        assert!(graph.resolved_imports.validate().is_ok());
        let file_paths: Vec<String> = graph.files.iter().map(|file| file.path.clone()).collect();
        assert_eq!(
            file_paths,
            vec![
                virtual_path(key, "cjs-pkg", "impl.js"),
                virtual_path(key, "cjs-pkg", "index.cjs"),
                virtual_path(key, "cjs-pkg", "leaf.cjs"),
            ]
        );
        assert!(graph.files.iter().all(|file| file.kind == FileKind::Js));
        assert_eq!(
            graph.roots,
            vec![PackageRoot {
                prefix,
                dir: must(
                    store.package_dir(key, &package_integrity("cjs-pkg", "1.0.0")),
                    "cjs package dir",
                ),
                files: vec!["impl.js".to_owned(), "index.cjs".to_owned(), "leaf.cjs".to_owned(),],
                package_type: None,
                esm_files: Vec::new(),
            }]
        );
    }

    #[test]
    fn commonjs_node_env_selects_development_or_production_requires() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
cjs-env = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("cjs-env", "^1.0.0")],
            &[],
            vec![locked_package("cjs-env", "1.0.0", &[])],
        );
        write_package(
            &store,
            "cjs-env",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"cjs-env","version":"1.0.0","main":"index.js"}"#,
                ),
                (
                    "index.js",
                    br#"if (process.env.NODE_ENV === "production") {
  module.exports = require("./cjs/x.production.js");
} else {
  module.exports = require("./cjs/x.development.js");
}
"#,
                ),
                ("cjs/x.development.js", b"module.exports = \"development\";\n"),
                ("cjs/x.production.js", b"module.exports = \"production\";\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'cjs-env';\n")];
        let key = "cjs-env@1.0.0";
        let prefix = package_prefix(key, "cjs-env");
        let selected = |env| {
            let graph = must(
                build_package_graph(&root, &manifest, &app_files, &[], &store, env),
                "build graph",
            );
            let paths: Vec<String> = graph.files.iter().map(|file| file.path.clone()).collect();
            let imports = graph
                .resolved_imports
                .packages
                .iter()
                .find(|package| package.prefix == prefix)
                .map(|package| package.imports.clone())
                .unwrap_or_default();
            (paths, imports)
        };

        let (dev_paths, dev_imports) = selected(ts::NodeEnv::Development);
        let dev_file = virtual_path(key, "cjs-env", "cjs/x.development.js");
        let prod_file = virtual_path(key, "cjs-env", "cjs/x.production.js");
        assert!(dev_paths.contains(&dev_file), "{dev_paths:?}");
        assert!(!dev_paths.contains(&prod_file), "{dev_paths:?}");
        assert_eq!(dev_imports.get("./cjs/x.development.js"), Some(&dev_file));
        assert_eq!(dev_imports.get("./cjs/x.production.js"), None);

        let (prod_paths, prod_imports) = selected(ts::NodeEnv::Production);
        assert!(prod_paths.contains(&prod_file), "{prod_paths:?}");
        assert!(!prod_paths.contains(&dev_file), "{prod_paths:?}");
        assert_eq!(prod_imports.get("./cjs/x.production.js"), Some(&prod_file));
        assert_eq!(prod_imports.get("./cjs/x.development.js"), None);
    }

    #[test]
    fn esm_and_mjs_package_files_stay_esm() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
esm-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("esm-pkg", "^1.0.0")],
            &[],
            vec![locked_package("esm-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "esm-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"esm-pkg","version":"1.0.0","type":"module","main":"index.js"}"#,
                ),
                (
                    "index.js",
                    b"import { a } from \"./dep.js\";\nimport { b } from \"./other.mjs\";\nexport const value = a + b;\n",
                ),
                ("dep.js", b"export const a = 1;\n"),
                ("other.mjs", b"export const b = 2;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'esm-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let key = "esm-pkg@1.0.0";
        let paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        for expected in [
            virtual_path(key, "esm-pkg", "dep.js"),
            virtual_path(key, "esm-pkg", "index.js"),
            virtual_path(key, "esm-pkg", "other.mjs"),
        ] {
            assert!(paths.contains(&expected.as_str()), "{paths:?}");
        }
        assert!(graph.resolved_imports.packages.is_empty());
        assert_eq!(
            graph.roots,
            vec![PackageRoot {
                prefix: package_prefix(key, "esm-pkg"),
                dir: must(
                    store.package_dir(key, &package_integrity("esm-pkg", "1.0.0")),
                    "esm package dir",
                ),
                files: vec!["dep.js".to_owned(), "index.js".to_owned(), "other.mjs".to_owned(),],
                package_type: Some("module".to_owned()),
                esm_files: Vec::new(),
            }]
        );
    }

    #[test]
    fn cjs_extension_in_esm_typed_package_is_still_commonjs() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
esm-cjs-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("esm-cjs-pkg", "^1.0.0")],
            &[],
            vec![locked_package("esm-cjs-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "esm-cjs-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"esm-cjs-pkg","version":"1.0.0","type":"module","main":"index.cjs"}"#,
                ),
                ("index.cjs", b"export const value = 1;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'esm-cjs-pkg';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("ESM syntax in a .cjs file should be a scan error"),
            Err(error) => error,
        };
        let expected_path = virtual_path("esm-cjs-pkg@1.0.0", "esm-cjs-pkg", "index.cjs");
        match &error {
            PackageError::Scan { path, line, .. } => {
                assert_eq!(path, &expected_path);
                assert_eq!(*line, 1);
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn require_resolves_require_condition_while_root_import_resolves_import_condition() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
target-pkg = "^1.0.0"
wrapper-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("target-pkg", "^1.0.0"), ("wrapper-pkg", "^1.0.0")],
            &[],
            vec![
                locked_package("target-pkg", "1.0.0", &[]),
                locked_package("wrapper-pkg", "1.0.0", &[("target-pkg", "1.0.0")]),
            ],
        );
        write_package(
            &store,
            "target-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"target-pkg","version":"1.0.0","exports":{".":{"import":"./esm.mjs","require":"./cjs.cjs"}}}"#,
                ),
                ("esm.mjs", b"export const kind = 'esm';\n"),
                ("cjs.cjs", b"module.exports = 'cjs';\n"),
            ],
        );
        write_package(
            &store,
            "wrapper-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"wrapper-pkg","version":"1.0.0","main":"index.cjs","dependencies":{"target-pkg":"1.0.0"}}"#,
                ),
                ("index.cjs", b"module.exports = require(\"target-pkg\");\n"),
            ],
        );
        let app_files = vec![file_entry(
            "src/main.js",
            "import 'target-pkg';\nimport 'wrapper-pkg';\n",
        )];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.root.get("target-pkg").map(String::as_str),
            Some(virtual_path("target-pkg@1.0.0", "target-pkg", "esm.mjs").as_str())
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: package_prefix("wrapper-pkg@1.0.0", "wrapper-pkg"),
                imports: BTreeMap::from([(
                    "target-pkg".to_owned(),
                    virtual_path("target-pkg@1.0.0", "target-pkg", "cjs.cjs"),
                )]),
            }]
        );
        let paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        assert!(
            paths.contains(&virtual_path("target-pkg@1.0.0", "target-pkg", "cjs.cjs").as_str()),
            "{paths:?}"
        );
        assert!(
            paths.contains(&virtual_path("target-pkg@1.0.0", "target-pkg", "esm.mjs").as_str()),
            "{paths:?}"
        );
        assert!(
            paths.contains(&virtual_path("wrapper-pkg@1.0.0", "wrapper-pkg", "index.cjs").as_str()),
            "{paths:?}"
        );
    }

    #[test]
    fn commonjs_require_maps_supported_node_builtins() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
cjs-builtin = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("cjs-builtin", "^1.0.0")],
            &[],
            vec![locked_package("cjs-builtin", "1.0.0", &[])],
        );
        write_package(
            &store,
            "cjs-builtin",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"cjs-builtin","version":"1.0.0","main":"index.cjs"}"#,
                ),
                (
                    "index.cjs",
                    b"const path = require(\"path\");\nconst fs = require(\"fs/promises\");\nconst url = require(\"node:url\");\nmodule.exports = { path, fs, url };\n",
                ),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'cjs-builtin';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: package_prefix("cjs-builtin@1.0.0", "cjs-builtin"),
                imports: BTreeMap::from([
                    ("path".to_owned(), "node:path".to_owned()),
                    ("fs/promises".to_owned(), "node:fs/promises".to_owned()),
                    ("node:url".to_owned(), "node:url".to_owned()),
                ]),
            }]
        );
        assert!(graph.resolved_imports.validate().is_ok());
    }

    #[test]
    fn commonjs_require_rejects_unsupported_node_builtins() {
        for (specifier, expected_builtin) in [("punycode", "punycode"), ("node:unknown", "node:unknown")] {
            let (_dir, root, store, manifest) = root_with_manifest(
                r#"[package]
name = "demo"

[dependencies]
bad-cjs-builtin = "^1.0.0"
"#,
            );
            write_lockfile(
                &root,
                &[("bad-cjs-builtin", "^1.0.0")],
                &[],
                vec![locked_package("bad-cjs-builtin", "1.0.0", &[])],
            );
            write_package(
                &store,
                "bad-cjs-builtin",
                "1.0.0",
                &[
                    (
                        "package.json",
                        br#"{"name":"bad-cjs-builtin","version":"1.0.0","main":"index.cjs"}"#,
                    ),
                    (
                        "index.cjs",
                        format!("module.exports = require(\"{specifier}\");\n").as_bytes(),
                    ),
                ],
            );
            let app_files = vec![file_entry("src/main.js", "import 'bad-cjs-builtin';\n")];
            let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
                Ok(_) => panic!("unsupported builtin `{specifier}` should fail"),
                Err(error) => error,
            };
            match &error {
                PackageError::UnsupportedNodeBuiltin { package, builtin } => {
                    assert_eq!(package, "bad-cjs-builtin@1.0.0");
                    assert_eq!(builtin, expected_builtin);
                }
                other => panic!("unexpected error variant: {other}"),
            }
            let message = error.to_string();
            assert!(message.contains("bad-cjs-builtin@1.0.0"), "{message}");
            assert!(message.contains(expected_builtin), "{message}");
        }
    }

    #[test]
    fn commonjs_unsupported_require_patterns_report_virtual_file_location() {
        for (source, expected_line, expected_message) in [
            (
                "const name = \"./impl.js\";\nmodule.exports = require(name);\n",
                2,
                "non-literal `require(...)`",
            ),
            (
                "const path = require.resolve(\"x\");\n",
                1,
                "unsupported use of `require`",
            ),
        ] {
            let (_dir, root, store, manifest) = root_with_manifest(
                r#"[package]
name = "demo"

[dependencies]
bad-require = "^1.0.0"
"#,
            );
            write_lockfile(
                &root,
                &[("bad-require", "^1.0.0")],
                &[],
                vec![locked_package("bad-require", "1.0.0", &[])],
            );
            write_package(
                &store,
                "bad-require",
                "1.0.0",
                &[
                    (
                        "package.json",
                        br#"{"name":"bad-require","version":"1.0.0","main":"index.cjs"}"#,
                    ),
                    ("index.cjs", source.as_bytes()),
                ],
            );
            let app_files = vec![file_entry("src/main.js", "import 'bad-require';\n")];
            let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
                Ok(_) => panic!("unsupported require pattern should fail"),
                Err(error) => error,
            };
            let expected_path = virtual_path("bad-require@1.0.0", "bad-require", "index.cjs");
            match &error {
                PackageError::Scan {
                    path,
                    line,
                    column,
                    message,
                } => {
                    assert_eq!(path, &expected_path);
                    assert_eq!(*line, expected_line);
                    assert!(*column > 1);
                    assert!(message.contains(expected_message), "{message}");
                }
                other => panic!("unexpected error variant: {other}"),
            }
            let display = error.to_string();
            assert!(display.contains(&expected_path), "{display}");
            assert!(display.contains(expected_message), "{display}");
        }
    }

    #[test]
    fn commonjs_literal_dynamic_import_is_followed_with_import_condition() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
dynamic-cjs = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("dynamic-cjs", "^1.0.0")],
            &[],
            vec![
                locked_package("dynamic-cjs", "1.0.0", &[("dual-pkg", "1.0.0")]),
                locked_package("dual-pkg", "1.0.0", &[]),
            ],
        );
        write_package(
            &store,
            "dual-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"dual-pkg","version":"1.0.0","exports":{".":{"import":"./esm.mjs","require":"./cjs.cjs"}}}"#,
                ),
                ("esm.mjs", b"export const kind = 'esm';\n"),
                ("cjs.cjs", b"module.exports = 'cjs';\n"),
            ],
        );
        write_package(
            &store,
            "dynamic-cjs",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"dynamic-cjs","version":"1.0.0","main":"index.cjs","dependencies":{"dual-pkg":"1.0.0"}}"#,
                ),
                (
                    "index.cjs",
                    b"module.exports = () => Promise.all([import(\"./lazy.cjs\"), import(\"dual-pkg\")]);\n",
                ),
                ("lazy.cjs", b"module.exports = 1;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'dynamic-cjs';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: package_prefix("dynamic-cjs@1.0.0", "dynamic-cjs"),
                imports: BTreeMap::from([
                    (
                        "./lazy.cjs".to_owned(),
                        virtual_path("dynamic-cjs@1.0.0", "dynamic-cjs", "lazy.cjs"),
                    ),
                    (
                        "dual-pkg".to_owned(),
                        virtual_path("dual-pkg@1.0.0", "dual-pkg", "esm.mjs"),
                    ),
                ]),
            }]
        );
        let paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        assert!(
            paths.contains(&virtual_path("dynamic-cjs@1.0.0", "dynamic-cjs", "lazy.cjs").as_str()),
            "{paths:?}"
        );
        assert!(
            paths.contains(&virtual_path("dual-pkg@1.0.0", "dual-pkg", "esm.mjs").as_str()),
            "{paths:?}"
        );
        assert!(
            !paths.contains(&virtual_path("dual-pkg@1.0.0", "dual-pkg", "cjs.cjs").as_str()),
            "{paths:?}"
        );
    }

    #[test]
    fn commonjs_non_literal_dynamic_import_expands_package_files_with_warning() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
dynamic-cjs = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("dynamic-cjs", "^1.0.0")],
            &[],
            vec![locked_package("dynamic-cjs", "1.0.0", &[])],
        );
        write_package(
            &store,
            "dynamic-cjs",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"dynamic-cjs","version":"1.0.0","main":"index.cjs"}"#,
                ),
                (
                    "index.cjs",
                    b"const target = './extra.js';\nmodule.exports = () => import(target);\n",
                ),
                ("extra.js", b"module.exports = 1;\n"),
                ("legacy.cjs", b"module.exports = 2;\n"),
                ("data.json", b"{\"ok\":true}\n"),
                ("style.css", b"body {}\n"),
                ("types.d.ts", b"export declare const x: number;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'dynamic-cjs';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let key = "dynamic-cjs@1.0.0";
        let paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                virtual_path(key, "dynamic-cjs", "data.json").as_str(),
                virtual_path(key, "dynamic-cjs", "extra.js").as_str(),
                virtual_path(key, "dynamic-cjs", "index.cjs").as_str(),
                virtual_path(key, "dynamic-cjs", "legacy.cjs").as_str(),
                virtual_path(key, "dynamic-cjs", "package.json").as_str(),
            ]
        );
        assert_eq!(graph.warnings.len(), 1);
        let warning = &graph.warnings[0];
        assert!(warning.contains("dynamic-cjs@1.0.0"), "{warning}");
        assert!(warning.contains("non-literal dynamic import"), "{warning}");
    }

    #[test]
    fn resolves_peer_dependencies_from_locked_packages() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
parent-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("parent-pkg", "^1.0.0")],
            &[],
            vec![
                locked_package("parent-pkg", "1.0.0", &[]),
                locked_package("peer-pkg", "1.0.0", &[]),
                locked_package("peer-pkg", "2.0.0", &[]),
            ],
        );
        write_package(
            &store,
            "parent-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"parent-pkg","version":"1.0.0","type":"module","peerDependencies":{"peer-pkg":"^2.0.0"}}"#,
                ),
                (
                    "index.js",
                    b"import { peer } from 'peer-pkg';\nexport const value = peer;\n",
                ),
            ],
        );
        write_package(
            &store,
            "peer-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"peer-pkg","version":"1.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const peer = 1;\n"),
            ],
        );
        write_package(
            &store,
            "peer-pkg",
            "2.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"peer-pkg","version":"2.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const peer = 2;\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'parent-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: package_prefix("parent-pkg@1.0.0", "parent-pkg"),
                imports: BTreeMap::from([(
                    "peer-pkg".to_owned(),
                    virtual_path("peer-pkg@2.0.0", "peer-pkg", "index.js"),
                )]),
            }]
        );
        let paths: Vec<&str> = graph.files.iter().map(|file| file.path.as_str()).collect();
        assert!(paths.contains(&virtual_path("peer-pkg@2.0.0", "peer-pkg", "index.js").as_str()));
        assert!(!paths.iter().any(|path| path.contains("peer-pkg@1.0.0")), "{paths:?}");
    }

    #[test]
    fn missing_optional_peer_resolves_to_a_builtin_adapter() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
optional-peer-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("optional-peer-pkg", "^1.0.0")],
            &[],
            vec![locked_package("optional-peer-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "optional-peer-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{
                        "name":"optional-peer-pkg",
                        "version":"1.0.0",
                        "peerDependencies":{"utf-8-validate":">=5.0.2","bufferutil":"^4.0.1"},
                        "peerDependenciesMeta":{
                            "utf-8-validate":{"optional":true},
                            "bufferutil":{"optional":true}
                        }
                    }"#,
                ),
                (
                    "index.js",
                    b"const validate = require('utf-8-validate');\nconst bufferutil = require('bufferutil');\nmodule.exports = { validate, bufferutil };\n",
                ),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'optional-peer-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.packages,
            vec![korvid::ResolvedPackageImports {
                prefix: package_prefix("optional-peer-pkg@1.0.0", "optional-peer-pkg"),
                imports: BTreeMap::from([
                    ("bufferutil".to_owned(), "korvid/adapter/bufferutil".to_owned(),),
                    ("utf-8-validate".to_owned(), "korvid/adapter/utf-8-validate".to_owned(),),
                ]),
            }]
        );
    }

    #[test]
    fn unresolved_bare_import_inside_package_names_package_and_specifier() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
lonely-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("lonely-pkg", "^1.0.0")],
            &[],
            vec![locked_package("lonely-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "lonely-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"lonely-pkg","version":"1.0.0","type":"module"}"#,
                ),
                (
                    "index.js",
                    b"import { missing } from 'not-declared';\nexport default missing;\n",
                ),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import 'lonely-pkg';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("unresolved package import should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::Resolution { package, specifier, .. } => {
                assert_eq!(package, "lonely-pkg@1.0.0");
                assert_eq!(specifier, "not-declared");
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn manifest_without_dependencies_returns_an_empty_graph_without_a_lockfile() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"
"#,
        );
        assert!(manifest.dependencies.is_empty());
        assert!(manifest.dev.dependencies.is_empty());
        let loaded = match load_and_validate_lockfile(&root, &manifest) {
            Ok(loaded) => loaded,
            Err(error) => panic!("lockfile validation should skip an empty manifest: {error}"),
        };
        assert!(loaded.is_none());
        let app_files = vec![file_entry(
            "src/main.js",
            "import 'lodash';\nimport path from 'node:path';\nconsole.log(path);\n",
        )];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert!(graph.resolved_imports.is_empty());
        assert!(graph.resolved_imports.validate().is_ok());
        assert!(graph.files.is_empty());
        assert!(graph.roots.is_empty());
        assert!(graph.warnings.is_empty());
    }

    #[test]
    fn app_and_package_scan_errors_report_path_line_and_column() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
broken-pkg = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("broken-pkg", "^1.0.0")],
            &[],
            vec![locked_package("broken-pkg", "1.0.0", &[])],
        );
        let app_files = vec![file_entry("src/main.js", "const ok = 1;\nconst broken = ;\n")];
        let app_error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("broken app module should fail"),
            Err(error) => error,
        };
        match &app_error {
            PackageError::Scan { path, line, column, .. } => {
                assert_eq!(path, "src/main.js");
                assert_eq!(*line, 2);
                assert!(*column > 1);
            }
            other => panic!("unexpected error variant: {other}"),
        }

        write_package(
            &store,
            "broken-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"broken-pkg","version":"1.0.0","type":"module"}"#,
                ),
                ("index.js", b"export const ok = 1;\nexport const broken = ;\n"),
            ],
        );
        let valid_app = vec![file_entry("src/main.js", "import 'broken-pkg';\n")];
        let package_error =
            match build_package_graph(&root, &manifest, &valid_app, &[], &store, ts::NodeEnv::Development) {
                Ok(_) => panic!("broken package module should fail"),
                Err(error) => error,
            };
        match &package_error {
            PackageError::Scan { path, line, column, .. } => {
                assert_eq!(path, &virtual_path("broken-pkg@1.0.0", "broken-pkg", "index.js"));
                assert_eq!(*line, 2);
                assert!(*column > 1);
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn builtin_adapter_replaces_the_package_entry() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
"utf-8-validate" = "^6.0.0"

[native.packages."utf-8-validate"]
adapter = "builtin:utf8-validate"
"#,
        );
        write_lockfile(
            &root,
            &[("utf-8-validate", "^6.0.0")],
            &[],
            vec![locked_package("utf-8-validate", "6.0.3", &[])],
        );
        write_package(
            &store,
            "utf-8-validate",
            "6.0.3",
            &[
                (
                    "package.json",
                    br#"{"name":"utf-8-validate","version":"6.0.3","main":"index.js"}"#,
                ),
                (
                    "index.js",
                    b"module.exports = require('./build/Release/validation.node');\n",
                ),
                ("build/Release/validation.node", b"fake"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import isValidUTF8 from 'utf-8-validate';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.root.get("utf-8-validate").map(String::as_str),
            Some("korvid/adapter/utf-8-validate")
        );
        assert!(graph.files.is_empty(), "adapter package files must not be included");
        assert!(graph.roots.is_empty());
    }

    #[test]
    fn module_adapter_maps_package_import_to_a_project_module() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
"adapter-pkg" = "1.0.0"

[native.packages."adapter-pkg"]
adapter = "module:src/adapters/pkg.js"
"#,
        );
        write_lockfile(
            &root,
            &[("adapter-pkg", "1.0.0")],
            &[],
            vec![locked_package("adapter-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "adapter-pkg",
            "1.0.0",
            &[("package.json", br#"{"name":"adapter-pkg","version":"1.0.0"}"#)],
        );
        let app_files = vec![file_entry("src/main.js", "import value from 'adapter-pkg';\n")];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        assert_eq!(
            graph.resolved_imports.root.get("adapter-pkg").map(String::as_str),
            Some("src/adapters/pkg.js")
        );
        assert!(graph.files.is_empty());
    }

    #[test]
    fn builtin_adapter_rejects_a_locked_version_outside_its_range() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
"utf-8-validate" = "*"

[native.packages."utf-8-validate"]
adapter = "builtin:utf8-validate"
"#,
        );
        write_lockfile(
            &root,
            &[("utf-8-validate", "*")],
            &[],
            vec![locked_package("utf-8-validate", "5.0.4", &[])],
        );
        let app_files = vec![file_entry("src/main.js", "import isValidUTF8 from 'utf-8-validate';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("out-of-range adapter version should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativeAdapterVersion {
                adapter,
                package,
                range,
                version,
            } => {
                assert_eq!(adapter, "builtin:utf8-validate");
                assert_eq!(package, "utf-8-validate");
                assert_eq!(range, "^6.0.0");
                assert_eq!(version, "5.0.4");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        assert!(error.to_string().contains("^6.0.0"), "{error}");
        assert!(error.to_string().contains("5.0.4"), "{error}");
    }

    #[test]
    fn native_package_not_in_the_lockfile_is_an_error() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
"adapter-pkg" = "1.0.0"

[native.packages."missing-pkg"]
node_api = true
"#,
        );
        write_lockfile(
            &root,
            &[("adapter-pkg", "1.0.0")],
            &[],
            vec![locked_package("adapter-pkg", "1.0.0", &[])],
        );
        let app_files = vec![file_entry("src/main.js", "export default function main() {}\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("unlocked native package should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativePackageNotLocked { package } => assert_eq!(package, "missing-pkg"),
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn node_api_addon_requires_resolve_to_the_asset_path() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
addon-pkg = "1.0.0"

[native.packages.addon-pkg]
node_api = true
"#,
        );
        write_lockfile(
            &root,
            &[("addon-pkg", "1.0.0")],
            &[],
            vec![locked_package("addon-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                ("index.js", b"module.exports = require('./build/addon.node');\n"),
                ("build/addon.node", b"fake"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import value from 'addon-pkg';\n")];
        let graph = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(graph) => graph,
            Err(error) => panic!("node_api addon require should resolve: {error}"),
        };
        let virtual_path = "node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg/build/addon.node";
        assert!(
            !graph.files.iter().any(|file| file.path == virtual_path),
            "the .node asset is not a bundle file"
        );
        let prefix = "node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg/";
        let Some(package) = graph
            .resolved_imports
            .packages
            .iter()
            .find(|package| package.prefix == prefix)
        else {
            panic!("package import table is missing");
        };
        assert_eq!(
            package.imports.get("./build/addon.node").map(String::as_str),
            Some(virtual_path)
        );
    }

    #[test]
    fn node_gyp_build_maps_to_the_builtin_shim_for_node_api_packages() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
addon-pkg = "1.0.0"

[native.packages.addon-pkg]
node_api = true
"#,
        );
        write_lockfile(
            &root,
            &[("addon-pkg", "1.0.0")],
            &[],
            vec![locked_package("addon-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                (
                    "index.js",
                    b"const load = require('node-gyp-build');\nmodule.exports = load(__dirname);\n",
                ),
                ("prebuilds/host/node.napi.node", b"fake"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import value from 'addon-pkg';\n")];
        let graph = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(graph) => graph,
            Err(error) => panic!("node-gyp-build package should resolve: {error}"),
        };
        let prefix = "node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg/";
        let Some(package) = graph
            .resolved_imports
            .packages
            .iter()
            .find(|package| package.prefix == prefix)
        else {
            panic!("package import table is missing");
        };
        assert_eq!(
            package.imports.get("node-gyp-build").map(String::as_str),
            Some("korvid/napi-loader")
        );
    }

    #[test]
    fn native_loaders_require_opt_in_and_bindings_maps_to_a_per_package_shim() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
addon-pkg = "1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("addon-pkg", "1.0.0")],
            &[],
            vec![locked_package("addon-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                ("index.js", b"module.exports = require('node-gyp-build')(__dirname);\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import value from 'addon-pkg';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("node-gyp-build without opt-in should fail"),
            Err(error) => error,
        };
        assert!(
            matches!(error, PackageError::NativeLoaderRequiresOptIn { .. }),
            "unexpected error: {error}"
        );

        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
addon-pkg = "1.0.0"

[native.packages.addon-pkg]
node_api = true
"#,
        );
        write_lockfile(
            &root,
            &[("addon-pkg", "1.0.0")],
            &[],
            vec![locked_package("addon-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                ("index.js", b"module.exports = require('bindings')('fixture.node');\n"),
            ],
        );
        let graph = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(graph) => graph,
            Err(error) => panic!("bindings package should resolve to its per-package shim: {error}"),
        };
        let prefix = "node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg/";
        let expected =
            korvid::adapters::bindings_shim_specifier("node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg");
        let Some(package) = graph
            .resolved_imports
            .packages
            .iter()
            .find(|package| package.prefix == prefix)
        else {
            panic!("bindings package import table is missing");
        };
        assert_eq!(
            package.imports.get("bindings").map(String::as_str),
            Some(expected.as_str())
        );
        assert!(korvid::adapters::is_loader_module(&expected));
        assert!(graph.resolved_imports.validate().is_ok());
    }

    #[test]
    fn package_without_native_opt_in_rejects_addon_requires_with_guidance() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
addon-pkg = "1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("addon-pkg", "1.0.0")],
            &[],
            vec![locked_package("addon-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                ("index.js", b"module.exports = require('./build/addon.node');\n"),
                ("build/addon.node", b"fake"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import value from 'addon-pkg';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("native addon require should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::UnsupportedNativeAddon { package, path } => {
                assert_eq!(package, "addon-pkg@1.0.0");
                assert_eq!(path, "build/addon.node");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        assert!(error.to_string().contains("[native.packages]"), "{error}");
    }

    #[test]
    fn missing_script_generated_addon_names_lifecycle_scripts() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
addon-pkg = "1.0.0"

[native.packages.addon-pkg]
node_api = true
"#,
        );
        write_lockfile(
            &root,
            &[("addon-pkg", "1.0.0")],
            &[],
            vec![locked_package("addon-pkg", "1.0.0", &[])],
        );
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js","scripts":{"install":"node-gyp rebuild","postinstall":"node install.js"}}"#,
                ),
                ("index.js", b"module.exports = require('./build/addon.node');\n"),
            ],
        );
        let app_files = vec![file_entry("src/main.js", "import value from 'addon-pkg';\n")];
        let error = match build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development) {
            Ok(_) => panic!("a missing script-built addon should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::LifecycleScriptRequired { package, scripts } => {
                assert_eq!(package, "addon-pkg@1.0.0");
                assert_eq!(scripts, "install, postinstall");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("install, postinstall"), "{message}");
        assert!(message.contains("does not run package scripts"), "{message}");
    }

    #[test]
    fn exports_import_condition_marks_esm_files_and_require_targets_stay_commonjs() {
        let (_dir, root, store, manifest) = root_with_manifest(
            r#"[package]
name = "demo"

[dependencies]
monaco-editor = "0.58.0"
cjs-wrapper = "^1.0.0"
"#,
        );
        write_lockfile(
            &root,
            &[("monaco-editor", "0.58.0"), ("cjs-wrapper", "^1.0.0")],
            &[],
            vec![
                locked_package("monaco-editor", "0.58.0", &[]),
                locked_package("cjs-wrapper", "1.0.0", &[("monaco-editor", "0.58.0")]),
            ],
        );
        write_package(
            &store,
            "monaco-editor",
            "0.58.0",
            &[
                (
                    "package.json",
                    br#"{
                        "name": "monaco-editor",
                        "version": "0.58.0",
                        "main": "./min/vs/editor/editor.main.js",
                        "module": "./esm/vs/editor/editor.main.js",
                        "exports": {
                            ".": { "types": "./esm/vs/index.d.ts", "import": "./esm/vs/index.js", "require": "./min/vs/index.js" },
                            "./*.js": "./esm/vs/*.js",
                            "./*": "./esm/vs/*.js"
                        }
                    }"#,
                ),
                (
                    "esm/vs/index.js",
                    b"import { editor } from './editor/editor.main.js';\nexport { editor };\n",
                ),
                (
                    "esm/vs/editor/editor.main.js",
                    b"import { api } from './editor.api.js';\nexport const editor = api;\n",
                ),
                ("esm/vs/editor/editor.api.js", b"export const api = {};\n"),
                (
                    "min/vs/index.js",
                    b"module.exports = require('./editor/editor.main.js');\n",
                ),
                ("min/vs/editor/editor.main.js", b"module.exports = {};\n"),
            ],
        );
        write_package(
            &store,
            "cjs-wrapper",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"cjs-wrapper","version":"1.0.0","main":"index.cjs","dependencies":{"monaco-editor":"0.58.0"}}"#,
                ),
                ("index.cjs", b"module.exports = require(\"monaco-editor\");\n"),
            ],
        );
        let app_files = vec![file_entry(
            "src/main.js",
            "import * as monaco from 'monaco-editor';\nimport 'monaco-editor/editor/editor.main.js';\nimport 'cjs-wrapper';\nconsole.log(monaco);\n",
        )];
        let graph = must(
            build_package_graph(&root, &manifest, &app_files, &[], &store, ts::NodeEnv::Development),
            "build graph",
        );
        let key = "monaco-editor@0.58.0";
        let prefix = package_prefix(key, "monaco-editor");
        assert_eq!(
            graph.resolved_imports.root.get("monaco-editor").map(String::as_str),
            Some(virtual_path(key, "monaco-editor", "esm/vs/index.js").as_str())
        );
        assert_eq!(
            graph
                .resolved_imports
                .root
                .get("monaco-editor/editor/editor.main.js")
                .map(String::as_str),
            Some(virtual_path(key, "monaco-editor", "esm/vs/editor/editor.main.js").as_str())
        );
        let monaco_root = match graph.roots.iter().find(|root| root.prefix == prefix) {
            Some(root) => root,
            None => panic!("monaco-editor package root should be selected"),
        };
        assert_eq!(
            monaco_root.files,
            vec![
                "esm/vs/editor/editor.api.js".to_owned(),
                "esm/vs/editor/editor.main.js".to_owned(),
                "esm/vs/index.js".to_owned(),
                "min/vs/editor/editor.main.js".to_owned(),
                "min/vs/index.js".to_owned(),
            ]
        );
        assert_eq!(monaco_root.package_type, None);
        assert_eq!(
            monaco_root.esm_files,
            vec![
                "esm/vs/editor/editor.api.js".to_owned(),
                "esm/vs/editor/editor.main.js".to_owned(),
                "esm/vs/index.js".to_owned(),
            ]
        );
        let project = crate::project::Project {
            root: root.clone(),
            manifest: manifest.clone(),
            files: Vec::new(),
            resolved_imports: graph.resolved_imports.clone(),
            package_roots: graph.roots.clone(),
            store: Some(store.clone()),
            native_assets: Vec::new(),
            node_env: ts::NodeEnv::Development,
        };
        for esm_file in [
            "esm/vs/index.js",
            "esm/vs/editor/editor.main.js",
            "esm/vs/editor/editor.api.js",
        ] {
            assert!(
                !project.file_is_common_js(&virtual_path(key, "monaco-editor", esm_file)),
                "{esm_file} should compile as ESM"
            );
        }
        for cjs_file in ["min/vs/index.js", "min/vs/editor/editor.main.js"] {
            assert!(
                project.file_is_common_js(&virtual_path(key, "monaco-editor", cjs_file)),
                "{cjs_file} should stay CommonJS"
            );
        }
        assert_eq!(
            graph.resolved_imports.packages,
            vec![
                korvid::ResolvedPackageImports {
                    prefix: package_prefix("cjs-wrapper@1.0.0", "cjs-wrapper"),
                    imports: BTreeMap::from([(
                        "monaco-editor".to_owned(),
                        virtual_path(key, "monaco-editor", "min/vs/index.js"),
                    )]),
                },
                korvid::ResolvedPackageImports {
                    prefix: package_prefix(key, "monaco-editor"),
                    imports: BTreeMap::from([(
                        "./editor/editor.main.js".to_owned(),
                        virtual_path(key, "monaco-editor", "min/vs/editor/editor.main.js"),
                    )]),
                },
            ]
        );
    }
}
