//! Loading a Korvid project: manifest, include globs, collected files and the
//! entry check.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::glob::Pattern;
use crate::manifest::{FsSetting, MANIFEST_FILE, Manifest, ManifestError, NativeAdapterRef};
use crate::packages::{self, PackageError, PackageRoot};
use crate::plugin::{self, PluginCrate};

/// The module kind recorded in the snapshot file table (ADR 007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Js,
    Json,
    Text,
    Bytes,
}

impl FileKind {
    /// Map a file extension to the default snapshot kind (docs/cli.md table).
    /// Declaration files stay assets; `.ts`/`.tsx`/`.mts` are modules.
    pub fn from_path(path: &str) -> Self {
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

    /// The file table's kind byte: 1=js, 2=json, 3=text, 4=bytes.
    pub fn code(self) -> u8 {
        match self {
            FileKind::Js => 1,
            FileKind::Json => 2,
            FileKind::Text => 3,
            FileKind::Bytes => 4,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            FileKind::Js => "js",
            FileKind::Json => "json",
            FileKind::Text => "text",
            FileKind::Bytes => "bytes",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub kind: FileKind,
    pub bytes: Vec<u8>,
}

/// Unsaved or in-memory file contents keyed by project-relative canonical path.
#[derive(Debug, Clone, Default)]
pub struct SourceOverlay {
    files: BTreeMap<String, Vec<u8>>,
}

impl SourceOverlay {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, path: impl Into<String>, bytes: impl Into<Vec<u8>>) {
        self.files.insert(path.into(), bytes.into());
    }

    pub fn get(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(Vec::as_slice)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Vec<u8>)> {
        self.files.iter()
    }
}

#[derive(Debug, Clone)]
pub struct Project {
    pub root: PathBuf,
    pub manifest: Manifest,
    /// Files matched by `build.include` plus reachable package files, sorted by path.
    pub files: Vec<FileEntry>,
    pub resolved_imports: korvid::ResolvedImports,
    pub package_roots: Vec<PackageRoot>,
    /// Dependency store used to compute package graphs when the manifest declares dependencies.
    pub store: Option<deps::Store>,
    /// Selected native assets for `[native.packages]` entries (ADR 027).
    pub native_assets: Vec<crate::native::ProjectNativeAsset>,
    /// The `process.env.NODE_ENV` mode this project is loaded for.
    pub node_env: ts::NodeEnv,
}

#[derive(Debug, Error)]
pub enum ProjectError {
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot walk `{path}`: {reason}")]
    Walk { path: PathBuf, reason: String },
    #[error("include glob `{pattern}` matched no files")]
    EmptyGlob { pattern: String },
    #[error("entry `{entry}` is not in the snapshot (include globs: {globs})")]
    MissingEntry { entry: String, globs: String },
    #[error("entry `{entry}` is not a JavaScript module (kind `{kind}`)")]
    EntryNotJs { entry: String, kind: &'static str },
    #[error("module alias `{specifier}` targets `{target}`, which is not in the snapshot")]
    MissingModuleTarget { specifier: String, target: String },
    #[error("module alias `{specifier}` targets `{target}`, which is not a JavaScript module")]
    ModuleTargetNotJs { specifier: String, target: String },
    #[error("host plugin: {0}")]
    Plugin(String),
    #[error(transparent)]
    Packages(#[from] PackageError),
    #[error("package file `{path}` collides with a project file")]
    PackagePathCollision { path: String },
    #[error(
        "native adapter `{adapter}` for `{package}` targets `{path}`, which is not a JavaScript module in the project"
    )]
    MissingNativeAdapter {
        package: String,
        adapter: String,
        path: String,
    },
    #[error(
        "package `{package}` requires the Node-API bridge (`napi8` runner feature), but the host plugin's `korvid` dependency does not enable any `napiN` feature; add `features = [\"napi8\"]` to it"
    )]
    MissingNapiFeature { package: String },
}

impl Project {
    /// Load `korvid.toml`, validate it and collect the included files using the
    /// development `NODE_ENV` mode.
    pub fn load(root: &Path) -> Result<Self, ProjectError> {
        Self::load_inner(root, None, ts::NodeEnv::Development, None, None)
    }

    /// Load `korvid.toml` for an explicit `NODE_ENV` mode.
    pub fn load_with_env(root: &Path, env: ts::NodeEnv) -> Result<Self, ProjectError> {
        Self::load_inner(root, None, env, None, None)
    }

    /// Load a project with unsaved source overrides, as used by editors.
    pub fn load_with_overlay(root: &Path, env: ts::NodeEnv, overlay: &SourceOverlay) -> Result<Self, ProjectError> {
        Self::load_inner(root, None, env, None, Some(overlay))
    }

    /// Load a project with unsaved source overrides for an explicit build
    /// target, as used by the LSP `korvid.target` setting.
    pub fn load_with_overlay_target(
        root: &Path,
        env: ts::NodeEnv,
        overlay: &SourceOverlay,
        target: Option<&deps::Target>,
    ) -> Result<Self, ProjectError> {
        Self::load_inner(root, None, env, target, Some(overlay))
    }

    /// Load `korvid.toml` against the default dependency store and select
    /// packages and native assets for an explicit build `target`.
    pub fn load_with_target(root: &Path, env: ts::NodeEnv, target: &deps::Target) -> Result<Self, ProjectError> {
        Self::load_inner(root, None, env, Some(target), None)
    }

    /// Load a project against an explicit dependency store instead of the
    /// default global cache using the development `NODE_ENV` mode; used by
    /// tests and tooling.
    pub fn load_with_store(root: &Path, store: &deps::Store) -> Result<Self, ProjectError> {
        Self::load_inner(root, Some(store), ts::NodeEnv::Development, None, None)
    }

    /// Load a project against an explicit dependency store and `NODE_ENV` mode;
    /// used by tests and tooling.
    pub fn load_with_store_env(root: &Path, store: &deps::Store, env: ts::NodeEnv) -> Result<Self, ProjectError> {
        Self::load_inner(root, Some(store), env, None, None)
    }

    /// Load a project against an explicit dependency store, `NODE_ENV` mode and
    /// build target; used by tests and tooling.
    pub fn load_with_store_target(
        root: &Path,
        store: &deps::Store,
        env: ts::NodeEnv,
        target: &deps::Target,
    ) -> Result<Self, ProjectError> {
        Self::load_inner(root, Some(store), env, Some(target), None)
    }

    fn load_inner(
        root: &Path,
        store: Option<&deps::Store>,
        env: ts::NodeEnv,
        target: Option<&deps::Target>,
        overlay: Option<&SourceOverlay>,
    ) -> Result<Self, ProjectError> {
        let manifest = match overlay.and_then(|overlay| overlay.get(MANIFEST_FILE)) {
            Some(bytes) => {
                let path = root.join(MANIFEST_FILE);
                let text = std::str::from_utf8(bytes).map_err(|error| ManifestError::Parse {
                    path: path.clone(),
                    message: format!("manifest is not valid UTF-8: {error}"),
                })?;
                let manifest = Manifest::parse(text).map_err(|message| ManifestError::Parse {
                    path: path.clone(),
                    message,
                })?;
                manifest.validate()?;
                manifest
            }
            None => Manifest::load(root)?,
        };
        if let Some(package) = manifest
            .native
            .packages
            .iter()
            .find_map(|(name, config)| config.node_api.then_some(name.clone()))
            && let Some(plugin) = plugin::discover(root).map_err(ProjectError::Plugin)?
            && !plugin.napi_enabled()
        {
            return Err(ProjectError::MissingNapiFeature { package });
        }
        let app_files = collect_files(root, &manifest, overlay)?;
        match app_files.iter().find(|file| file.path == manifest.package.entry) {
            None => {
                return Err(ProjectError::MissingEntry {
                    entry: manifest.package.entry.clone(),
                    globs: manifest.build.include.join(", "),
                });
            }
            Some(file) if file.kind != FileKind::Js => {
                return Err(ProjectError::EntryNotJs {
                    entry: manifest.package.entry.clone(),
                    kind: file.kind.name(),
                });
            }
            Some(_) => {}
        }
        for (specifier, target) in manifest.module_aliases(true) {
            match app_files.iter().find(|file| file.path == target) {
                None => return Err(ProjectError::MissingModuleTarget { specifier, target }),
                Some(file) if file.kind != FileKind::Js => {
                    return Err(ProjectError::ModuleTargetNotJs { specifier, target });
                }
                Some(_) => {}
            }
        }
        for (package, config) in &manifest.native.packages {
            let adapter = config.adapter_ref().map_err(ManifestError::Invalid)?;
            if let Some(NativeAdapterRef::Module(path)) = adapter
                && !matches!(
                    app_files.iter().find(|file| file.path == path),
                    Some(file) if file.kind == FileKind::Js
                )
            {
                return Err(ProjectError::MissingNativeAdapter {
                    package: package.clone(),
                    adapter: format!("module:{path}"),
                    path,
                });
            }
        }
        if manifest.dependencies.is_empty() && manifest.dev.dependencies.is_empty() {
            return Ok(Self {
                root: root.to_path_buf(),
                manifest,
                files: app_files,
                resolved_imports: Default::default(),
                package_roots: Vec::new(),
                store: store.cloned(),
                native_assets: Vec::new(),
                node_env: env,
            });
        }
        let store = match store {
            Some(store) => store.clone(),
            None => deps::Store::default().map_err(|error| {
                ProjectError::Packages(PackageError::Store {
                    package: "global store".into(),
                    message: error.to_string(),
                })
            })?,
        };
        let lockfile = packages::load_and_validate_lockfile(root, &manifest)?;
        let resolved_target;
        let build_target = match (&lockfile, target) {
            (None, _) => None,
            (Some(_), Some(target)) => Some(target),
            (Some(_), None) => {
                resolved_target = deps::Target::current().map_err(|error| PackageError::InvalidNativeConfig {
                    package: "host target".to_owned(),
                    message: error.to_string(),
                })?;
                Some(&resolved_target)
            }
        };
        let graph = match packages::build_package_graph(root, &manifest, &app_files, &[], &store, env) {
            Ok(graph) => graph,
            Err(PackageError::MissingPackage { package }) => {
                if let (Some(lockfile), Some(build_target)) = (&lockfile, build_target)
                    && let Some(locked) = lockfile.packages.get(&package)
                    && let Some(reason) = locked.platform_mismatch(build_target)
                {
                    return Err(ProjectError::Packages(PackageError::UnsupportedPlatform {
                        package,
                        target: build_target.triple.clone(),
                        reason,
                    }));
                }
                return Err(ProjectError::Packages(match build_target {
                    Some(build_target) => PackageError::MissingPackageForTarget {
                        package,
                        target: build_target.triple.clone(),
                    },
                    None => PackageError::MissingPackage { package },
                }));
            }
            Err(error) => return Err(ProjectError::Packages(error)),
        };
        let files = merge_package_files(app_files, graph.files)?;
        let mut native_assets = Vec::new();
        if let (Some(lockfile), Some(build_target)) = (&lockfile, build_target) {
            for package_root in &graph.roots {
                let Some(key) = package_root.package_key() else {
                    continue;
                };
                let Some(locked) = lockfile.packages.get(key) else {
                    continue;
                };
                if let Some(reason) = locked.platform_mismatch(build_target) {
                    return Err(ProjectError::Packages(PackageError::UnsupportedPlatform {
                        package: key.to_owned(),
                        target: build_target.triple.clone(),
                        reason,
                    }));
                }
            }
            native_assets = crate::native::select_native_assets(&manifest, lockfile, &store, build_target)?;
        }
        Ok(Self {
            root: root.to_path_buf(),
            manifest,
            files,
            resolved_imports: graph.resolved_imports,
            package_roots: graph.roots,
            store: Some(store),
            native_assets,
            node_env: env,
        })
    }

    /// The app's own files, excluding virtual package files.
    pub fn app_files(&self) -> Vec<FileEntry> {
        self.files
            .iter()
            .filter(|file| !file.path.starts_with(packages::VIRTUAL_ROOT))
            .cloned()
            .collect()
    }

    /// Recompute the package graph with discovered test files so test-only
    /// `[dev.dependencies]` imports resolve while app code still rejects them.
    pub fn with_test_files(&self, tests: &[FileEntry]) -> Result<Project, ProjectError> {
        let app_files = self.app_files();
        if self.manifest.dependencies.is_empty() && self.manifest.dev.dependencies.is_empty() {
            return Ok(Project {
                root: self.root.clone(),
                manifest: self.manifest.clone(),
                files: app_files,
                resolved_imports: Default::default(),
                package_roots: Vec::new(),
                store: self.store.clone(),
                native_assets: self.native_assets.clone(),
                node_env: self.node_env,
            });
        }
        let Some(store) = &self.store else {
            return Err(ProjectError::Packages(PackageError::Store {
                package: "global store".into(),
                message: "the dependency store is not available".to_owned(),
            }));
        };
        let graph = packages::build_package_graph(&self.root, &self.manifest, &app_files, tests, store, self.node_env)?;
        let files = merge_package_files(app_files, graph.files)?;
        Ok(Project {
            root: self.root.clone(),
            manifest: self.manifest.clone(),
            files,
            resolved_imports: graph.resolved_imports,
            package_roots: graph.roots,
            store: self.store.clone(),
            native_assets: self.native_assets.clone(),
            node_env: self.node_env,
        })
    }

    pub fn entry(&self) -> &str {
        &self.manifest.package.entry
    }

    /// The manifest's `fs` capability setting.
    pub fn fs(&self) -> &FsSetting {
        &self.manifest.capabilities.fs
    }

    /// Whether `path` is a CommonJS module in this project.
    ///
    /// Package files follow Node rules from the owning package's `package.json`
    /// `type` (`ts::is_common_js_file`), except that a file resolved through a
    /// package's `module` field or an `exports` `import`/`module` condition (and
    /// the relative `.js`/`.jsx` imports of such a file) is always ESM; app
    /// files are ESM unless they use the explicit `.cjs` extension.
    pub fn file_is_common_js(&self, path: &str) -> bool {
        if path.starts_with(packages::VIRTUAL_ROOT) {
            let root = self
                .package_roots
                .iter()
                .filter(|root| path.starts_with(&root.prefix))
                .max_by_key(|root| root.prefix.len());
            return match root {
                Some(root) => {
                    let relative = path.strip_prefix(&root.prefix).unwrap_or(path);
                    !root.esm_files.iter().any(|file| file == relative)
                        && ts::is_common_js_file(path, root.package_type.as_deref())
                }
                None => false,
            };
        }
        ts::is_cjs_path(path)
    }

    /// The host plugin crate the project carries (a root `Cargo.toml`; ADR 015),
    /// or `None` for a stock-runner project.
    pub fn plugin(&self) -> Result<Option<PluginCrate>, ProjectError> {
        plugin::discover(&self.root).map_err(ProjectError::Plugin)
    }
}

/// `.jsx` and `.tsx` modules are compiled with Slag's classic React JSX factory.
fn merge_package_files(
    app_files: Vec<FileEntry>,
    package_files: Vec<packages::VirtualFile>,
) -> Result<Vec<FileEntry>, ProjectError> {
    let mut files: BTreeMap<String, FileEntry> = app_files.into_iter().map(|file| (file.path.clone(), file)).collect();
    for file in package_files {
        if files.contains_key(&file.path) {
            return Err(ProjectError::PackagePathCollision { path: file.path });
        }
        let entry = FileEntry {
            path: file.path,
            kind: file.kind,
            bytes: file.bytes,
        };
        files.insert(entry.path.clone(), entry);
    }
    Ok(files.into_values().collect())
}

pub(crate) fn jsx_config_for_path(path: &str) -> Option<slag::JsxConfig> {
    if path.to_ascii_lowercase().ends_with(".jsx") || ts::is_tsx_path(path) {
        slag::JsxConfig::classic("React.createElement", "React.Fragment").ok()
    } else {
        None
    }
}

/// The test files that join a test snapshot besides the app's include globs
/// (ADR 016, ADR 025): test modules plus the `tests/` helper tree.
pub const TEST_INCLUDES: &[&str] = &[
    "**/*.test.js",
    "**/*.test.mjs",
    "**/*.test.ts",
    "**/*.test.tsx",
    "**/*.test.mts",
    "tests/**",
];

/// Whether a snapshot path is a test module.
pub fn is_test_module(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".test.js")
        || lower.ends_with(".test.mjs")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".test.mts")
}

/// Collect the files that join a test snapshot besides the app's own include
/// globs. Skips `.git`, `target` and `dist`; a project without tests returns
/// an empty list.
pub fn discover_test_files(root: &Path) -> Result<Vec<FileEntry>, ProjectError> {
    let patterns = TEST_INCLUDES
        .iter()
        .map(|source| Pattern::parse(source))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ProjectError::Manifest(ManifestError::Invalid(error.to_string())))?;
    let mut matched = vec![false; patterns.len()];
    let mut files = BTreeMap::new();
    walk(root, &mut Vec::new(), &patterns, &mut matched, &mut files, None)?;
    Ok(files.into_values().collect())
}

fn collect_files(
    root: &Path,
    manifest: &Manifest,
    overlay: Option<&SourceOverlay>,
) -> Result<Vec<FileEntry>, ProjectError> {
    let patterns: Vec<Pattern> = manifest
        .build
        .include
        .iter()
        .map(|source| Pattern::parse(source))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ProjectError::Manifest(ManifestError::Invalid(error.to_string())))?;
    let mut matched = vec![false; patterns.len()];
    let mut files: BTreeMap<String, FileEntry> = BTreeMap::new();
    let mut prefix: Vec<String> = Vec::new();
    walk(root, &mut prefix, &patterns, &mut matched, &mut files, overlay)?;
    if let Some(overlay) = overlay {
        for (relative, bytes) in overlay.iter() {
            if files.contains_key(relative) {
                continue;
            }
            let mut any_match = false;
            for (index, pattern) in patterns.iter().enumerate() {
                if pattern.matches(relative) {
                    matched[index] = true;
                    any_match = true;
                }
            }
            if any_match {
                files.insert(
                    relative.clone(),
                    FileEntry {
                        path: relative.clone(),
                        kind: FileKind::from_path(relative),
                        bytes: bytes.clone(),
                    },
                );
            }
        }
    }
    for (index, pattern) in patterns.iter().enumerate() {
        if !matched[index] {
            return Err(ProjectError::EmptyGlob {
                pattern: pattern.source().to_owned(),
            });
        }
    }
    Ok(files.into_values().collect())
}

fn walk(
    directory: &Path,
    prefix: &mut Vec<String>,
    patterns: &[Pattern],
    matched: &mut [bool],
    files: &mut BTreeMap<String, FileEntry>,
    overlay: Option<&SourceOverlay>,
) -> Result<(), ProjectError> {
    let reader = std::fs::read_dir(directory).map_err(|source| ProjectError::Read {
        path: directory.to_path_buf(),
        source,
    })?;
    let mut entries: Vec<std::fs::DirEntry> = Vec::new();
    for entry in reader {
        let entry = entry.map_err(|source| ProjectError::Read {
            path: directory.to_path_buf(),
            source,
        })?;
        entries.push(entry);
    }
    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type().map_err(|source| ProjectError::Read {
            path: path.clone(),
            source,
        })?;
        if file_type.is_symlink() {
            continue;
        }
        let name = match entry.file_name().to_str() {
            Some(name) => name.to_owned(),
            None => {
                return Err(ProjectError::Walk {
                    path,
                    reason: "path is not valid UTF-8".to_owned(),
                });
            }
        };
        prefix.push(name);
        if file_type.is_dir() {
            let skip = matches!(prefix.last().map(String::as_str), Some(".git" | "target" | "dist"));
            let segments: Vec<&str> = prefix.iter().map(String::as_str).collect();
            if !skip && patterns.iter().any(|pattern| pattern.may_match_under(&segments)) {
                walk(&path, prefix, patterns, matched, files, overlay)?;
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
                let bytes = match overlay.and_then(|overlay| overlay.get(&relative)) {
                    Some(bytes) => bytes.to_vec(),
                    None => std::fs::read(&path).map_err(|source| ProjectError::Read {
                        path: path.clone(),
                        source,
                    })?,
                };
                let kind = FileKind::from_path(&relative);
                files.insert(
                    relative.clone(),
                    FileEntry {
                        path: relative,
                        kind,
                        bytes,
                    },
                );
            }
        }
        prefix.pop();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::MANIFEST_FILE;

    fn project(files: &[(&str, &[u8])], manifest: &str) -> Result<tempfile::TempDir, String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        if let Err(error) = std::fs::write(dir.path().join(MANIFEST_FILE), manifest) {
            return Err(format!("write manifest: {error}"));
        }
        for (path, bytes) in files {
            let target = dir.path().join(path);
            if let Some(parent) = target.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                return Err(format!("create dir: {error}"));
            }
            if let Err(error) = std::fs::write(&target, bytes) {
                return Err(format!("write {path}: {error}"));
            }
        }
        Ok(dir)
    }

    const MANIFEST: &str = "[package]\nname = \"demo\"\n";

    #[test]
    fn collects_default_includes_in_sorted_order_and_maps_kinds() {
        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}"),
                ("src/lib/util.mjs", b"export const x = 1;"),
                ("src/data.json", b"{}"),
                ("assets/logo.png", b"png"),
                ("assets/icon.svg", b"<svg/>"),
                ("README.md", b"readme"),
                ("target/korvid/cache", b"ignored"),
                ("dist/old.js", b"ignored"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let loaded = match Project::load(dir.path()) {
            Ok(project) => project,
            Err(error) => panic!("load failed: {error}"),
        };
        let paths: Vec<&str> = loaded.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "assets/icon.svg",
                "assets/logo.png",
                "src/data.json",
                "src/lib/util.mjs",
                "src/main.js"
            ]
        );
        assert_eq!(loaded.entry(), "src/main.js");
        assert_eq!(loaded.files[2].kind, FileKind::Json);
        assert_eq!(loaded.files[3].kind, FileKind::Js);
        assert_eq!(loaded.files[4].kind, FileKind::Js);
        assert_eq!(loaded.files[0].kind, FileKind::Bytes);
        assert_eq!(loaded.files[0].kind.code(), 4);
    }

    #[test]
    fn overlay_overrides_disk_files_adds_unsaved_files_and_loads_the_manifest() {
        let dir = match project(
            &[("src/main.js", b"export const main = 1;\n"), ("assets/.gitkeep", b"")],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let mut overlay = SourceOverlay::new();
        overlay.insert("src/main.js", b"export const main = 2;\n".to_vec());
        overlay.insert("src/unsaved.js", b"export const unsaved = 1;\n".to_vec());
        overlay.insert(
            "korvid.toml",
            b"[package]\nname = \"overlay\"\nentry = \"src/unsaved.js\"\n".to_vec(),
        );
        let loaded = match Project::load_with_overlay(dir.path(), ts::NodeEnv::Development, &overlay) {
            Ok(project) => project,
            Err(error) => panic!("load failed: {error}"),
        };
        assert_eq!(loaded.manifest.package.name, "overlay");
        assert_eq!(loaded.entry(), "src/unsaved.js");
        let main = match loaded.files.iter().find(|file| file.path == "src/main.js") {
            Some(main) => main,
            None => panic!("main.js is missing from the snapshot"),
        };
        assert_eq!(main.bytes, b"export const main = 2;\n");
        assert!(loaded.files.iter().any(|file| file.path == "src/unsaved.js"));
    }

    #[test]
    fn custom_includes_can_exclude_assets_but_must_match_entry() {
        let dir = match project(
            &[
                ("src/main.js", b""),
                ("assets/logo.png", b"png"),
                ("extra/data.json", b"{}"),
            ],
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\", \"extra/*.json\"]\n",
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let loaded = match Project::load(dir.path()) {
            Ok(project) => project,
            Err(error) => panic!("load failed: {error}"),
        };
        let paths: Vec<&str> = loaded.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, vec!["extra/data.json", "src/main.js"]);

        let dir = match project(
            &[("src/main.js", b""), ("assets/logo.png", b"png")],
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"assets/**\"]\n",
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match Project::load(dir.path()) {
            Ok(_) => panic!("an entry outside the include globs must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("is not in the snapshot"), "{error}");
    }

    #[test]
    fn reports_empty_globs_missing_and_non_js_entries() {
        let dir = match project(&[("src/main.js", b"")], "[package]\nname = \"demo\"\n") {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match Project::load(dir.path()) {
            Ok(_) => panic!("the default assets glob must match nothing here"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("include glob `assets/**` matched no files"),
            "{error}"
        );

        let src_only = "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n";
        let dir = match project(&[("src/main.txt", b"")], src_only) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match Project::load(dir.path()) {
            Ok(_) => panic!("a missing entry must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("src/main.js"), "{error}");

        let dir = match project(
            &[("src/main.json", b"{}")],
            "[package]\nname = \"demo\"\nentry = \"src/main.json\"\n[build]\ninclude = [\"src/**\"]\n",
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match Project::load(dir.path()) {
            Ok(_) => panic!("a non-JS entry must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("not a JavaScript module"), "{error}");
    }

    #[test]
    fn discovers_test_modules_and_the_tests_tree() {
        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}"),
                ("tests/counter.test.js", b"export {};"),
                ("tests/helpers/dom.js", b"export const x = 1;"),
                ("src/unit.test.mjs", b"export {};"),
                ("src/unit.test.ts", b"export {};"),
                ("target/ignored.test.js", b"export {};"),
                ("dist/ignored.test.js", b"export {};"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let tests = match discover_test_files(dir.path()) {
            Ok(tests) => tests,
            Err(error) => panic!("discover failed: {error}"),
        };
        let paths: Vec<&str> = tests.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(
            paths,
            vec![
                "src/unit.test.mjs",
                "src/unit.test.ts",
                "tests/counter.test.js",
                "tests/helpers/dom.js"
            ]
        );
        assert!(tests.iter().all(|file| file.kind == FileKind::Js));
        assert!(is_test_module("tests/counter.test.js"));
        assert!(is_test_module("src/unit.test.mjs"));
        assert!(is_test_module("src/unit.test.ts"));
        assert!(is_test_module("src/ui.test.tsx"));
        assert!(!is_test_module("tests/helpers/dom.js"));
    }

    #[test]
    fn kind_mapping_follows_the_extension_table() {
        assert_eq!(FileKind::from_path("src/a.js"), FileKind::Js);
        assert_eq!(FileKind::from_path("src/a.mjs"), FileKind::Js);
        assert_eq!(FileKind::from_path("src/a.ts"), FileKind::Js);
        assert_eq!(FileKind::from_path("src/a.tsx"), FileKind::Js);
        assert_eq!(FileKind::from_path("src/a.mts"), FileKind::Js);
        assert_eq!(FileKind::from_path("src/a.cjs"), FileKind::Js);
        assert_eq!(FileKind::from_path("src/a.d.ts"), FileKind::Bytes);
        assert_eq!(FileKind::from_path("src/a.d.mts"), FileKind::Bytes);
        assert_eq!(FileKind::from_path("src/a.cts"), FileKind::Bytes);
        assert_eq!(FileKind::from_path("src/a.JSON"), FileKind::Json);
        assert_eq!(FileKind::from_path("src/a.wasm"), FileKind::Bytes);
        assert_eq!(FileKind::from_path("src/a.txt"), FileKind::Bytes);
        assert_eq!(FileKind::from_path("src/LICENSE"), FileKind::Bytes);
    }
}
