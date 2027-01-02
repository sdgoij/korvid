//! Structured, collect-all diagnostics shared by `korvid lsp`.
//!
//! The CLI commands stay fail-fast and print human messages; this module
//! re-runs the same checks and returns every failure with a file path and a
//! zero-based UTF-16 range that an LSP server can publish directly.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use slag::Context;

use crate::install::LOCKFILE_FILE;
use crate::manifest::{MANIFEST_FILE, ManifestError};
use crate::module::{self, SourceError};
use crate::packages::PackageError;
use crate::project::{FileEntry, FileKind, Project, ProjectError, SourceOverlay, discover_test_files};
use crate::runners;

/// Stable diagnostic codes grouped by producer (docs/lsp.md).
pub const CODE_SYNTAX: &str = "korvid.syntax";
pub const CODE_TYPESCRIPT: &str = "korvid.typescript";
pub const CODE_MODULE: &str = "korvid.module";
pub const CODE_MANIFEST: &str = "korvid.manifest";
pub const CODE_PACKAGE: &str = "korvid.package";
pub const CODE_NATIVE: &str = "korvid.native";
pub const CODE_JSON: &str = "korvid.json";
pub const CODE_WASM: &str = "korvid.wasm";

/// A zero-based line / UTF-16 column position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

impl Position {
    pub const START: Position = Position { line: 0, character: 0 };
}

/// A half-open range in a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

impl Range {
    pub const fn new(start: Position, end: Position) -> Self {
        Self { start, end }
    }

    pub fn at(position: Position) -> Self {
        Self {
            start: position,
            end: position,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// One structured diagnostic. `path` is project-relative for project
/// diagnostics and an absolute path for unsaved document diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub path: String,
    pub range: Range,
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
}

impl Diagnostic {
    fn error(path: impl Into<String>, range: Range, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            range,
            severity: Severity::Error,
            code,
            message: message.into(),
        }
    }
}

fn from_ts_position(position: ts::Position) -> Position {
    Position {
        line: position.line.saturating_sub(1),
        character: position.column.saturating_sub(1),
    }
}

fn range_from_ts(position: ts::Position, width: u32) -> Range {
    let start = from_ts_position(position);
    Range::new(
        start,
        Position {
            line: start.line,
            character: start.character.saturating_add(width.max(1)),
        },
    )
}

/// Document-local analysis: decode, erase TypeScript/transform CommonJS and
/// parse with Slag. It needs no project state, so it can run on every edit even
/// when the manifest is broken or missing.
pub fn diagnose_document(path: &str, bytes: &[u8], common_js: bool, env: ts::NodeEnv) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    let loaded = match module::load(path, bytes, common_js, env, &|specifier| {
        // Document-local analysis has no project import table: relative and
        // built-in specifiers link, other bare specifiers are treated as
        // possibly missing so guarded requires stay a runtime probe.
        specifier.starts_with("./")
            || specifier.starts_with("../")
            || crate::paths::is_node_builtin(specifier)
            || (!specifier.starts_with("node:") && crate::paths::is_node_builtin(&format!("node:{specifier}")))
    }) {
        Ok(loaded) => loaded,
        Err(SourceError::Utf8(message)) => {
            out.push(Diagnostic::error(
                path,
                Range::at(Position::START),
                CODE_SYNTAX,
                format!("file is not valid UTF-8: {message}"),
            ));
            return out;
        }
        Err(SourceError::Ts(error)) => {
            let code = if ts::is_ts_path(path) {
                CODE_TYPESCRIPT
            } else {
                CODE_SYNTAX
            };
            out.push(Diagnostic::error(
                path,
                range_from_ts(
                    ts::Position {
                        line: error.line,
                        column: error.column,
                    },
                    1,
                ),
                code,
                error.message,
            ));
            return out;
        }
    };
    let source = loaded.code.as_ref();
    let map = loaded.map.as_ref();
    let mut context = match Context::new() {
        Ok(context) => context,
        Err(error) => {
            out.push(Diagnostic::error(
                path,
                Range::at(Position::START),
                CODE_MODULE,
                format!("cannot create the Slag context for module checks: {}", error.message),
            ));
            return out;
        }
    };
    context.set_jsx_config(crate::project::jsx_config_for_path(path));
    let result = context.compile_module(path, Some(path), source);
    context.set_jsx_config(None);
    if let Err(error) = result {
        let range = match error.span {
            Some(span) => {
                let start = module::map_position(source, span.start, map);
                let end = module::map_position(source, span.end, map);
                let start = from_ts_position(start);
                let end = from_ts_position(end);
                if end > start {
                    Range::new(start, end)
                } else {
                    Range::new(
                        start,
                        Position {
                            line: start.line,
                            character: start.character.saturating_add(1),
                        },
                    )
                }
            }
            None => Range::at(Position::START),
        };
        out.push(Diagnostic::error(path, range, CODE_SYNTAX, error.message.clone()));
    }
    out
}

/// The structured diagnostics plus the loaded project snapshot when the
/// manifest and package graph were valid. Navigation features reuse the
/// snapshot without reading or analyzing again.
pub struct ProjectAnalysis {
    pub diagnostics: Vec<Diagnostic>,
    pub project: Option<Project>,
}

/// Run the full project check in collect-all mode against the current overlay
/// and keep the loaded project for completion/definition/hover queries.
/// Never runs `korvid install`, a build, or app code.
pub fn analyze_project(root: &Path, env: ts::NodeEnv, overlay: &SourceOverlay) -> ProjectAnalysis {
    analyze_project_with_target(root, env, overlay, None)
}

/// Run the full project check for an optional build target (the LSP
/// `korvid.target` setting).
pub fn analyze_project_with_target(
    root: &Path,
    env: ts::NodeEnv,
    overlay: &SourceOverlay,
    target: Option<&deps::Target>,
) -> ProjectAnalysis {
    let project = match Project::load_with_overlay_target(root, env, overlay, target) {
        Ok(project) => project,
        Err(error) => {
            return ProjectAnalysis {
                diagnostics: vec![diagnose_project_error(&error, root)],
                project: None,
            };
        }
    };
    // The snapshot must stay usable for navigation even when tests have
    // errors, so discovery failures only add diagnostics.
    let mut out = Vec::new();
    collect_project_diagnostics(&project, &mut out);
    dedupe(&mut out);
    ProjectAnalysis {
        diagnostics: out,
        project: Some(project),
    }
}

/// Run the full project check in collect-all mode against the current overlay.
/// Never runs `korvid install`, a build, or app code.
pub fn diagnose_project(root: &Path, env: ts::NodeEnv, overlay: &SourceOverlay) -> Vec<Diagnostic> {
    analyze_project(root, env, overlay).diagnostics
}

fn collect_project_diagnostics(project: &Project, out: &mut Vec<Diagnostic>) {
    let mut known: HashSet<&str> = project.files.iter().map(|file| file.path.as_str()).collect();
    known.extend(native_addon_paths(project));
    let allow_host_modules = match project.plugin() {
        Ok(plugin) => plugin.is_some(),
        Err(error) => {
            out.push(diagnose_project_error(&error, &project.root));
            false
        }
    };
    verify_files(project, &project.files, &known, allow_host_modules, out);

    let tests = match discover_test_files(&project.root) {
        Ok(tests) => tests,
        Err(error) => {
            out.push(diagnose_project_error(&error, &project.root));
            return;
        }
    };
    if tests.is_empty() {
        return;
    }
    let combined = match project.with_test_files(&tests) {
        Ok(combined) => combined,
        Err(error) => {
            out.push(diagnose_project_error(&error, &project.root));
            return;
        }
    };
    let mut known: HashSet<&str> = combined.files.iter().map(|file| file.path.as_str()).collect();
    known.extend(native_addon_paths(&combined));
    for test in &tests {
        known.insert(test.path.as_str());
    }
    let allow_host_modules = combined.plugin().map(|plugin| plugin.is_some()).unwrap_or(false);
    verify_files(&combined, &tests, &known, allow_host_modules, out);

    check_napi_capability(&combined, runners::host_target(), out);
}

fn check_napi_capability(project: &Project, target: &str, out: &mut Vec<Diagnostic>) {
    if project.plugin().ok().flatten().is_some() {
        return;
    }
    let Some((package, required)) = crate::native::required_napi(&project.manifest) else {
        return;
    };
    let Some(capability) = runners::runner_napi_version(target) else {
        return;
    };
    if capability >= required {
        return;
    }
    out.push(Diagnostic::error(
        MANIFEST_FILE,
        Range::at(Position::START),
        CODE_NATIVE,
        format!(
            "package `{package}` requires the `napi{required}` (or later) runner feature; the `{target}` runner was built without it"
        ),
    ));
}

fn native_addon_paths(project: &Project) -> impl Iterator<Item = &str> {
    project
        .native_assets
        .iter()
        .filter(|native| native.asset.kind == korvid::NativeAssetKind::NodeAddon)
        .map(|native| native.asset.path.as_str())
}

fn verify_files(
    project: &Project,
    files: &[FileEntry],
    known: &HashSet<&str>,
    allow_host_modules: bool,
    out: &mut Vec<Diagnostic>,
) {
    let aliases = project
        .manifest
        .module_aliases(project.node_env == ts::NodeEnv::Development);
    let mut context = match Context::new() {
        Ok(context) => context,
        Err(error) => {
            out.push(Diagnostic::error(
                MANIFEST_FILE,
                Range::at(Position::START),
                CODE_MODULE,
                format!("cannot create the Slag context for module checks: {}", error.message),
            ));
            return;
        }
    };
    for file in files {
        match file.kind {
            FileKind::Js => verify_js(
                &mut context,
                project,
                &file.path,
                &file.bytes,
                known,
                allow_host_modules,
                &aliases,
                out,
            ),
            FileKind::Json => {
                if let Err(error) = serde_json::from_slice::<serde_json::Value>(&file.bytes) {
                    let line = error.line().saturating_sub(1) as u32;
                    let character = error.column().saturating_sub(1) as u32;
                    let position = Position { line, character };
                    out.push(Diagnostic::error(
                        &file.path,
                        Range::at(position),
                        CODE_JSON,
                        format!("invalid JSON: {error}"),
                    ));
                }
            }
            FileKind::Bytes => {
                if file.path.to_ascii_lowercase().ends_with(".wasm")
                    && let Err(error) = context.compile_wasm_module(&file.bytes)
                {
                    out.push(Diagnostic::error(
                        &file.path,
                        Range::at(Position::START),
                        CODE_WASM,
                        format!("invalid WebAssembly module: {}", error.message),
                    ));
                }
            }
            FileKind::Text => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_js(
    context: &mut Context,
    project: &Project,
    path: &str,
    bytes: &[u8],
    known: &HashSet<&str>,
    allow_host_modules: bool,
    aliases: &BTreeMap<String, String>,
    out: &mut Vec<Diagnostic>,
) {
    let loaded = match module::load(
        path,
        bytes,
        project.file_is_common_js(path),
        project.node_env,
        &|specifier| module::resolves(project, path, specifier),
    ) {
        Ok(loaded) => loaded,
        Err(SourceError::Utf8(message)) => {
            out.push(Diagnostic::error(
                path,
                Range::at(Position::START),
                CODE_SYNTAX,
                format!("file is not valid UTF-8: {message}"),
            ));
            return;
        }
        Err(SourceError::Ts(error)) => {
            let code = if ts::is_ts_path(path) {
                CODE_TYPESCRIPT
            } else {
                CODE_SYNTAX
            };
            out.push(Diagnostic::error(
                path,
                range_from_ts(
                    ts::Position {
                        line: error.line,
                        column: error.column,
                    },
                    1,
                ),
                code,
                error.message,
            ));
            return;
        }
    };
    let source = loaded.code.as_ref();
    let map = loaded.map.as_ref();
    context.set_jsx_config(crate::project::jsx_config_for_path(path));
    let module = context.compile_module(path, Some(path), source);
    context.set_jsx_config(None);
    let module = match module {
        Ok(module) => module,
        Err(error) => {
            let range = match error.span {
                Some(span) => {
                    let start = module::map_position(source, span.start, map);
                    let end = module::map_position(source, span.end, map);
                    let start = from_ts_position(start);
                    let end = from_ts_position(end);
                    if end > start {
                        Range::new(start, end)
                    } else {
                        Range::new(
                            start,
                            Position {
                                line: start.line,
                                character: start.character.saturating_add(1),
                            },
                        )
                    }
                }
                None => Range::at(Position::START),
            };
            out.push(Diagnostic::error(path, range, CODE_SYNTAX, error.message.clone()));
            return;
        }
    };
    for index in 0..module.request_count() {
        let Some(request) = module.request_specifier(index) else {
            continue;
        };
        let specifier = request.to_string_lossy();
        if specifier == "korvid"
            || specifier == "korvid/react"
            || specifier == "korvid/kit"
            || specifier == "korvid/dom"
            || specifier == "korvid/test"
            || korvid::adapters::is_adapter_module(&specifier)
            || korvid::adapters::is_loader_module(&specifier)
            || crate::paths::is_node_builtin(&specifier)
        {
            continue;
        }
        let position = module
            .request_offset(index)
            .map(|offset| module::map_position(source, offset, map));
        let range = |width: u32| match position {
            Some(position) => range_from_ts(position, width),
            None => Range::at(Position::START),
        };
        let width = specifier.encode_utf16().count() as u32;
        if let Some(target) = aliases.get(&specifier) {
            if !known.contains(target.as_str()) {
                out.push(Diagnostic::error(
                    path,
                    range(width),
                    CODE_MODULE,
                    format!("module alias `{specifier}` targets `{target}`, which is not in the snapshot"),
                ));
            }
            continue;
        }
        if !(specifier.starts_with("./") || specifier.starts_with("../")) {
            if let Some(target) = project.resolved_imports.resolve(Some(path), &specifier) {
                if !crate::paths::is_builtin_specifier(target) && !known.contains(target) {
                    out.push(Diagnostic::error(
                        path,
                        range(width),
                        CODE_MODULE,
                        format!("package import `{specifier}` resolves to `{target}`, which is not in the snapshot"),
                    ));
                }
                continue;
            }
            if allow_host_modules {
                continue;
            }
            out.push(Diagnostic::error(
                path,
                range(width),
                CODE_MODULE,
                format!(
                    "bare import `{specifier}` is not allowed; bundle it into src/ or import \"korvid\" (a host plugin project, with a root Cargo.toml, may import host modules)"
                ),
            ));
            continue;
        }
        let candidates = ts::resolution_candidates(&specifier, path);
        let Some(first) = candidates.first() else {
            out.push(Diagnostic::error(
                path,
                range(width),
                CODE_MODULE,
                format!("relative import `{specifier}` is invalid or escapes the snapshot root"),
            ));
            continue;
        };
        if !candidates.iter().any(|candidate| known.contains(candidate.as_str())) {
            out.push(Diagnostic::error(
                path,
                range(width),
                CODE_MODULE,
                format!("import `{specifier}` resolves to `{first}`, which is not in the snapshot"),
            ));
        }
    }
}

/// Convert a fail-fast project load error into one structured diagnostic.
pub fn diagnose_project_error(error: &ProjectError, root: &Path) -> Diagnostic {
    let manifest = MANIFEST_FILE.to_owned();
    match error {
        ProjectError::Manifest(inner) => match inner {
            ManifestError::Io { path, source } => Diagnostic::error(
                relative_path(root, path),
                Range::at(Position::START),
                CODE_MANIFEST,
                source.to_string(),
            ),
            ManifestError::Parse { message, .. } => {
                Diagnostic::error(manifest, Range::at(Position::START), CODE_MANIFEST, message.clone())
            }
            ManifestError::Invalid(message) => {
                Diagnostic::error(manifest, Range::at(Position::START), CODE_MANIFEST, message.clone())
            }
        },
        ProjectError::Read { path, source } => Diagnostic::error(
            relative_path(root, path),
            Range::at(Position::START),
            CODE_MODULE,
            format!("cannot read `{}`: {source}", relative_path(root, path)),
        ),
        ProjectError::Walk { path, reason } => Diagnostic::error(
            relative_path(root, path),
            Range::at(Position::START),
            CODE_MODULE,
            format!("cannot walk `{}`: {reason}", relative_path(root, path)),
        ),
        ProjectError::EmptyGlob { pattern } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_MANIFEST,
            format!("include glob `{pattern}` matched no files"),
        ),
        ProjectError::MissingEntry { entry, globs } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_MANIFEST,
            format!("entry `{entry}` is not in the snapshot (include globs: {globs})"),
        ),
        ProjectError::EntryNotJs { entry, kind } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_MANIFEST,
            format!("entry `{entry}` is not a JavaScript module (kind `{kind}`)"),
        ),
        ProjectError::MissingModuleTarget { specifier, target } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_MANIFEST,
            format!("module alias `{specifier}` targets `{target}`, which is not in the snapshot"),
        ),
        ProjectError::ModuleTargetNotJs { specifier, target } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_MANIFEST,
            format!("module alias `{specifier}` targets `{target}`, which is not a JavaScript module"),
        ),
        ProjectError::Plugin(_) => {
            Diagnostic::error(manifest, Range::at(Position::START), CODE_MANIFEST, error.to_string())
        }
        ProjectError::Packages(inner) => diagnose_package_error(inner, root),
        ProjectError::PackagePathCollision { path } => Diagnostic::error(
            relative_path(root, Path::new(path)),
            Range::at(Position::START),
            CODE_PACKAGE,
            format!("package file `{path}` collides with a project file"),
        ),
        ProjectError::MissingNativeAdapter { package, adapter, path } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_NATIVE,
            format!(
                "`[native.packages.\"{package}\"]` adapter `{adapter}` targets `{path}`, which is not a project module"
            ),
        ),
        ProjectError::MissingNapiFeature { package } => Diagnostic::error(
            manifest,
            Range::at(Position::START),
            CODE_NATIVE,
            format!(
                "package `{package}` needs `node_api = true`, but the host plugin was built without the napi feature"
            ),
        ),
    }
}

fn diagnose_package_error(error: &PackageError, root: &Path) -> Diagnostic {
    let (code, path) = match error {
        PackageError::Read { path, .. } => (CODE_PACKAGE, relative_path(root, path)),
        PackageError::MissingLockfile { .. } => (CODE_PACKAGE, LOCKFILE_FILE.to_owned()),
        PackageError::InvalidLockfile { .. } | PackageError::OutdatedLockfile { .. } => {
            (CODE_PACKAGE, LOCKFILE_FILE.to_owned())
        }
        PackageError::NativePackageNotLocked { .. }
        | PackageError::InvalidNativeConfig { .. }
        | PackageError::NativeAdapterVersion { .. }
        | PackageError::NativeAdapterSubpath { .. }
        | PackageError::UnsupportedNativeAddon { .. }
        | PackageError::NativeAssetMissing { .. }
        | PackageError::NativeAssetInvalid { .. } => (CODE_NATIVE, MANIFEST_FILE.to_owned()),
        PackageError::Scan { path, .. } => (CODE_MODULE, path.clone()),
        PackageError::DevDependencyFromApp { importer, .. } => (CODE_PACKAGE, importer.clone()),
        _ => (CODE_PACKAGE, MANIFEST_FILE.to_owned()),
    };
    Diagnostic::error(path, Range::at(Position::START), code, error.to_string())
}

fn relative_path(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    relative
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn dedupe(diagnostics: &mut Vec<Diagnostic>) {
    let mut seen: HashSet<(String, Position, Position, &'static str, String)> = HashSet::new();
    diagnostics.retain(|diagnostic| {
        seen.insert((
            diagnostic.path.clone(),
            diagnostic.range.start,
            diagnostic.range.end,
            diagnostic.code,
            diagnostic.message.clone(),
        ))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn must<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn must_some<T>(option: Option<T>, context: &str) -> T {
        match option {
            Some(value) => value,
            None => panic!("{context}"),
        }
    }

    fn new_overlay(entries: &[(&str, &str)]) -> SourceOverlay {
        let mut overlay = SourceOverlay::new();
        for (path, text) in entries {
            overlay.insert((*path).to_owned(), text.as_bytes().to_vec());
        }
        overlay
    }

    #[test]
    fn document_diagnostics_report_typescript_and_syntax_errors_in_utf16() {
        let source = "const broken: = 1;\n";
        let diagnostics = diagnose_document(
            "/tmp/project/src/broken.ts",
            source.as_bytes(),
            false,
            ts::NodeEnv::Development,
        );
        let diagnostic = must_some(diagnostics.first(), "expected a TypeScript diagnostic");
        assert_eq!(diagnostic.code, CODE_TYPESCRIPT);
        assert_eq!(diagnostic.range.start.line, 0);
        assert_eq!(diagnostic.path, "/tmp/project/src/broken.ts");

        // An emoji is two UTF-16 units; the error after it must use the UTF-16 column.
        let source = "const face = \"😀\"; const broken = ;\n";
        let diagnostics = diagnose_document(
            "/tmp/project/src/broken.js",
            source.as_bytes(),
            false,
            ts::NodeEnv::Development,
        );
        let diagnostic = must_some(diagnostics.first(), "expected a syntax diagnostic");
        assert_eq!(diagnostic.code, CODE_SYNTAX);
        assert_eq!(diagnostic.range.start.line, 0);
        let semicolon = must_some(source.rfind(';'), "semicolon");
        assert_eq!(
            diagnostic.range.start.character as usize,
            source[..semicolon].encode_utf16().count()
        );
        assert_ne!(diagnostic.range.start.character as usize, semicolon);
    }

    #[test]
    fn project_diagnostics_collect_every_file_error() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        must(
            std::fs::write(
                dir.path().join(MANIFEST_FILE),
                "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n",
            ),
            "write manifest",
        );
        must(std::fs::create_dir_all(dir.path().join("src")), "create src");
        must(
            std::fs::write(
                dir.path().join("src/main.js"),
                "import \"./missing.js\";\nexport const main = 1;\n",
            ),
            "write main",
        );
        must(
            std::fs::write(dir.path().join("src/broken.js"), "const ok = 1;\nconst broken = ;\n"),
            "write broken",
        );

        let diagnostics = diagnose_project(dir.path(), ts::NodeEnv::Development, &SourceOverlay::new());
        assert!(diagnostics.len() >= 2, "{diagnostics:?}");
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.path == "src/main.js"
                && diagnostic.code == CODE_MODULE
                && diagnostic.message.contains("./missing.js")
        }));
        assert!(diagnostics.iter().any(|diagnostic| {
            diagnostic.path == "src/broken.js" && diagnostic.code == CODE_SYNTAX && diagnostic.range.start.line == 1
        }));
    }

    #[test]
    fn project_diagnostics_read_unsaved_overlay_sources() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        must(
            std::fs::write(
                dir.path().join(MANIFEST_FILE),
                "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n",
            ),
            "write manifest",
        );
        must(std::fs::create_dir_all(dir.path().join("src")), "create src");
        must(
            std::fs::write(dir.path().join("src/helper.js"), "export const helper = 1;\n"),
            "write helper",
        );
        let overlay = new_overlay(&[(
            "src/main.js",
            "import { helper } from \"./helper.js\";\nconst broken = ;\nexport const main = helper;\n",
        )]);

        let diagnostics = diagnose_project(dir.path(), ts::NodeEnv::Development, &overlay);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].path, "src/main.js");
        assert_eq!(diagnostics[0].code, CODE_SYNTAX);
        assert_eq!(diagnostics[0].range.start.line, 1);
    }

    #[test]
    fn project_diagnostics_anchor_manifest_and_package_errors() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        must(
            std::fs::write(
                dir.path().join(MANIFEST_FILE),
                "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n[dependencies]\nleft-pad = \"^1.3.0\"\n",
            ),
            "write manifest",
        );
        must(std::fs::create_dir_all(dir.path().join("src")), "create src");
        must(
            std::fs::write(dir.path().join("src/main.js"), "export const main = 1;\n"),
            "write main",
        );

        let diagnostics = diagnose_project(dir.path(), ts::NodeEnv::Development, &SourceOverlay::new());
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].code, CODE_PACKAGE);
        assert!(
            diagnostics[0].message.contains("korvid install"),
            "{:?}",
            diagnostics[0]
        );

        must(
            std::fs::write(dir.path().join(MANIFEST_FILE), "[package\nname = \"demo\"\n"),
            "write manifest",
        );
        let diagnostics = diagnose_project(dir.path(), ts::NodeEnv::Development, &SourceOverlay::new());
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0].code, CODE_MANIFEST);
        assert_eq!(diagnostics[0].path, MANIFEST_FILE);
    }
}
