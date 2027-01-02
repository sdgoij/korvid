//! `korvid check`: validate the manifest, the collected files, module syntax,
//! static imports, JSON and WebAssembly, and report the snapshot size.

use std::collections::HashSet;
use std::path::Path;

use slag::Context;
use thiserror::Error;

use crate::compile::{self, CompileError};
use crate::module::{self, SourceError};
use crate::project::{FileEntry, FileKind, Project, ProjectError, discover_test_files, is_test_module};
use crate::runners;
use crate::snapshot::{self, SnapshotError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub name: String,
    pub files: usize,
    /// Test modules (`*.test.js`, `*.test.ts`, ...) found in the project.
    pub tests: usize,
    pub payload_len: usize,
    /// Selected native assets and their total byte size.
    pub native_assets: usize,
    pub native_bytes: usize,
    /// Active `[native.packages]` entries with their execution mode, for
    /// diagnostics.
    pub native_packages: Vec<String>,
}

#[derive(Debug, Error)]
pub enum CheckError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error("cannot create the Slag context for module checks: {0}")]
    Context(String),
    #[error("`{path}` is not valid UTF-8: {message}")]
    Utf8 { path: String, message: String },
    #[error("{path}: {message}")]
    JsSyntax { path: String, message: String },
    #[error("`{path}`: invalid JSON: {message}")]
    JsonSyntax { path: String, message: String },
    #[error("`{path}`: invalid WebAssembly module: {message}")]
    WasmInvalid { path: String, message: String },
    #[error("in `{importer}`: {message}")]
    Import { importer: String, message: String },
    #[error(
        "package `{package}` requires the `napi{required}` (or later) runner feature; the `{target}` runner was built without it"
    )]
    RunnerLacksNapi {
        package: String,
        target: String,
        required: u32,
    },
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    #[error(transparent)]
    Compile(#[from] CompileError),
}

/// Validate a project directory (including its test modules) and measure its
/// snapshot payload. `check` validates what `build` ships, so it uses the
/// production `NODE_ENV` mode and the host target.
pub fn check(root: &Path) -> Result<CheckReport, CheckError> {
    let project = Project::load_with_env(root, ts::NodeEnv::Production)?;
    check_project(&project, runners::host_target())
}

/// Validate a project directory for an explicit build target; used by
/// `korvid check --target`.
pub fn check_for_target(root: &Path, target: &deps::Target) -> Result<CheckReport, CheckError> {
    let project = Project::load_with_target(root, ts::NodeEnv::Production, target)?;
    check_project(&project, &target.triple)
}

/// Validate a project directory against an explicit dependency store instead of
/// the default global cache in the production `NODE_ENV` mode; used by tests and
/// tooling.
pub fn check_with_store(root: &Path, store: &deps::Store) -> Result<CheckReport, CheckError> {
    let project = Project::load_with_store_env(root, store, ts::NodeEnv::Production)?;
    check_project(&project, runners::host_target())
}

/// Validate a project against an explicit dependency store for a build target;
/// used by tests and tooling.
pub fn check_with_store_target(
    root: &Path,
    store: &deps::Store,
    target: &deps::Target,
) -> Result<CheckReport, CheckError> {
    let project = Project::load_with_store_target(root, store, ts::NodeEnv::Production, target)?;
    check_project(&project, &target.triple)
}

fn check_project(project: &Project, target: &str) -> Result<CheckReport, CheckError> {
    verify_project(project)?;
    let tests = discover_test_files(&project.root)?;
    verify_test_files(project, &tests)?;
    let test_count = tests.iter().filter(|file| is_test_module(&file.path)).count();
    if project.plugin()?.is_none()
        && let Some((package, required)) = crate::native::required_napi(&project.manifest)
        && let Some(capability) = runners::runner_napi_version(target)
        && capability < required
    {
        return Err(CheckError::RunnerLacksNapi {
            package: package.to_owned(),
            target: target.to_owned(),
            required,
        });
    }
    let program = compile::compile_project(project)?;
    let payload = snapshot::encode_payload(project, target, Some(&program))?;
    let native_bytes = project
        .native_assets
        .iter()
        .fold(0usize, |total, asset| total.saturating_add(asset.bytes.len()));
    Ok(CheckReport {
        name: project.manifest.package.name.clone(),
        files: project.files.len(),
        tests: test_count,
        payload_len: payload.len(),
        native_assets: project.native_assets.len(),
        native_bytes,
        native_packages: crate::native::active_native_packages(&project.manifest),
    })
}

/// The build gate: validate every collected file's syntax, imports, JSON and
/// WebAssembly before a snapshot is written. A project that carries a host
/// plugin may import bare host-module specifiers; the plugin is the authority
/// for which ones exist (ADR 015).
pub fn verify_project(project: &Project) -> Result<(), CheckError> {
    let mut known: HashSet<&str> = project.files.iter().map(|file| file.path.as_str()).collect();
    known.extend(native_addon_paths(project));
    let allow_host_modules = project.plugin()?.is_some();
    verify_files(project, &project.files, &known, allow_host_modules)
}

fn native_addon_paths(project: &Project) -> impl Iterator<Item = &str> {
    project
        .native_assets
        .iter()
        .filter(|native| native.asset.kind == korvid::NativeAssetKind::NodeAddon)
        .map(|native| native.asset.path.as_str())
}

/// Validate the files that join the test snapshot (test modules and `tests/`
/// helpers). Relative imports may target project files or other test files;
/// the built-in `"korvid"`/`"korvid/react"`/`"korvid/kit"`/`"korvid/dom"`/
/// `"korvid/test"` modules are always allowed.
pub fn verify_test_files(project: &Project, tests: &[FileEntry]) -> Result<(), CheckError> {
    let combined = project.with_test_files(tests)?;
    let mut known: HashSet<&str> = combined.files.iter().map(|file| file.path.as_str()).collect();
    known.extend(native_addon_paths(&combined));
    for test in tests {
        known.insert(test.path.as_str());
    }
    let allow_host_modules = combined.plugin()?.is_some();
    verify_files(&combined, tests, &known, allow_host_modules)
}

fn verify_files(
    project: &Project,
    files: &[FileEntry],
    known: &HashSet<&str>,
    allow_host_modules: bool,
) -> Result<(), CheckError> {
    let aliases = project.manifest.module_aliases(false);
    let mut context = Context::new().map_err(|error| CheckError::Context(error.message.clone()))?;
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
            )?,
            FileKind::Json => {
                if let Err(error) = serde_json::from_slice::<serde_json::Value>(&file.bytes) {
                    return Err(CheckError::JsonSyntax {
                        path: file.path.clone(),
                        message: error.to_string(),
                    });
                }
            }
            FileKind::Bytes => {
                if file.path.to_ascii_lowercase().ends_with(".wasm") {
                    context
                        .compile_wasm_module(&file.bytes)
                        .map_err(|error| CheckError::WasmInvalid {
                            path: file.path.clone(),
                            message: error.message.clone(),
                        })?;
                }
            }
            FileKind::Text => {}
        }
    }
    Ok(())
}

fn verify_js(
    context: &mut Context,
    project: &Project,
    path: &str,
    bytes: &[u8],
    known: &HashSet<&str>,
    allow_host_modules: bool,
    aliases: &std::collections::BTreeMap<String, String>,
) -> Result<(), CheckError> {
    let loaded = match module::load(
        path,
        bytes,
        project.file_is_common_js(path),
        project.node_env,
        &|specifier| module::resolves(project, path, specifier),
    ) {
        Ok(loaded) => loaded,
        Err(SourceError::Utf8(message)) => {
            return Err(CheckError::Utf8 {
                path: path.to_owned(),
                message,
            });
        }
        Err(SourceError::Ts(error)) => {
            return Err(CheckError::JsSyntax {
                path: path.to_owned(),
                message: format!("{}:{}: {}", error.line, error.column, error.message),
            });
        }
    };
    let source = loaded.code.as_ref();
    let map = loaded.map.as_ref();
    context.set_jsx_config(crate::project::jsx_config_for_path(path));
    let module = context.compile_module(path, Some(path), source);
    context.set_jsx_config(None);
    let module = module.map_err(|error| CheckError::JsSyntax {
        path: path.to_owned(),
        message: describe_syntax_error(source, &error, map),
    })?;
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
        let position = match module.request_offset(index) {
            Some(offset) => {
                let position = module::map_position(source, offset, map);
                format!("{}:{}: ", position.line, position.column)
            }
            None => String::new(),
        };
        if let Some(target) = aliases.get(&specifier) {
            if !known.contains(target.as_str()) {
                return Err(CheckError::Import {
                    importer: path.to_owned(),
                    message: format!(
                        "{position}module alias `{specifier}` targets `{target}`, which is not in the snapshot"
                    ),
                });
            }
            continue;
        }
        if !(specifier.starts_with("./") || specifier.starts_with("../")) {
            if let Some(target) = project.resolved_imports.resolve(Some(path), &specifier) {
                if !crate::paths::is_builtin_specifier(target) && !known.contains(target) {
                    return Err(CheckError::Import {
                        importer: path.to_owned(),
                        message: format!(
                            "{position}package import `{specifier}` resolves to `{target}`, which is not in the snapshot"
                        ),
                    });
                }
                continue;
            }
            if allow_host_modules {
                continue;
            }
            return Err(CheckError::Import {
                importer: path.to_owned(),
                message: format!(
                    "{position}bare import `{specifier}` is not allowed; bundle it into src/ or import \"korvid\" (a host plugin project, with a root Cargo.toml, may import host modules)"
                ),
            });
        }
        let candidates = ts::resolution_candidates(&specifier, path);
        let Some(first) = candidates.first() else {
            return Err(CheckError::Import {
                importer: path.to_owned(),
                message: format!("{position}relative import `{specifier}` is invalid or escapes the snapshot root"),
            });
        };
        if !candidates.iter().any(|candidate| known.contains(candidate.as_str())) {
            return Err(CheckError::Import {
                importer: path.to_owned(),
                message: format!("{position}import `{specifier}` resolves to `{first}`, which is not in the snapshot"),
            });
        }
    }
    Ok(())
}

fn describe_syntax_error(source: &str, error: &slag::JsError, map: Option<&ts::SourceMap>) -> String {
    match error.span {
        Some(span) => {
            let position = module::map_position(source, span.start, map);
            format!("{}:{}: {}", position.line, position.column, error.message)
        }
        None => error.message.clone(),
    }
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

    const MANIFEST: &str = "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n";

    #[test]
    fn accepts_relative_imports_korvid_json_and_assets() {
        let dir = match project(
            &[
                (
                    "src/main.js",
                    b"import { div } from \"korvid\";\nimport \"./lib/helper.js\";\nimport data from \"./data.json\";\nexport default function main(app) { return div(); }\n",
                ),
                ("src/lib/helper.js", b"export const helper = 1;\n"),
                ("src/data.json", b"{\"ok\": true}"),
                ("src/main.d.ts", b"declare const x: number;\n"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("check failed: {error}"),
        };
        assert_eq!(report.name, "demo");
        assert_eq!(report.files, 4);
        assert!(report.payload_len > 0);
    }

    #[test]
    fn accepts_builtin_node_modules() {
        let dir = match project(
            &[(
                "src/main.js",
                b"import path from \"node:path\";\nimport { Buffer } from \"node:buffer\";\nimport { Worker } from \"node:worker_threads\";\nimport { spawn } from \"node:child_process\";\nexport default function main() {}\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("check failed: {error}"),
        };
        assert_eq!(report.files, 1);

        let dir = match project(
            &[(
                "src/main.js",
                b"import x from \"node:bogus\";\nexport default function main() {}\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("an unknown node: specifier must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("bare import `node:bogus`"), "{error}");
    }

    #[test]
    fn rejects_bare_missing_escaping_and_directory_imports() {
        for (source, expected) in [
            (
                "import lodash from \"lodash\";\nexport default function main() {}\n",
                "bare import `lodash` is not allowed",
            ),
            (
                "import x from \"./missing.js\";\nexport default function main() {}\n",
                "not in the snapshot",
            ),
            (
                "import x from \"../../outside.js\";\nexport default function main() {}\n",
                "escapes the snapshot root",
            ),
            (
                "import \"./lib/\";\nexport default function main() {}\n",
                "invalid or escapes",
            ),
        ] {
            let dir = match project(&[("src/main.js", source.as_bytes())], MANIFEST) {
                Ok(dir) => dir,
                Err(error) => panic!("{error}"),
            };
            let error = match check(dir.path()) {
                Ok(_) => panic!("`{source}` should be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn reports_syntax_json_and_wasm_failures_by_path() {
        let dir = match project(&[("src/main.js", b"export default function ( {\n")], MANIFEST) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("bad syntax must fail"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("src/main.js: 2:1:"), "{text}");
        assert!(text.contains("Unexpected end of input"), "{text}");

        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}\n"),
                ("src/data.json", b"{bad"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("bad JSON must fail"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(
            text.contains("src/data.json") && text.contains("invalid JSON"),
            "{text}"
        );

        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}\n"),
                ("src/bad.wasm", b"\0asm\x01\x00\x00\x00nonsense"),
                ("src/main.png", b"asset"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("bad wasm must fail"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(
            text.contains("src/bad.wasm") && text.contains("invalid WebAssembly module"),
            "{text}"
        );
    }

    #[test]
    fn line_and_column_are_one_based_utf16_positions() {
        let position = |source: &str, offset: u32| {
            let position = ts::position_at_utf16(source, offset);
            (position.line, position.column)
        };
        assert_eq!(position("abc", 0), (1, 1));
        assert_eq!(position("abc", 2), (1, 3));
        assert_eq!(position("a\nb", 2), (2, 1));
        assert_eq!(position("a\nbc", 3), (2, 2));
        // A non-BMP character is two UTF-16 code units.
        assert_eq!(position("\u{1F600}x", 2), (1, 3));
        assert_eq!(position("abc", 99), (1, 4));
    }

    #[test]
    fn import_errors_carry_the_specifier_position() {
        let dir = match project(
            &[(
                "src/main.js",
                b"export default function main() {}\nimport x from \"./missing.js\";\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a missing import must fail"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("in `src/main.js`: 2:"), "{text}");
        assert!(text.contains("./missing.js"), "{text}");
    }

    fn add_plugin(dir: &Path) -> Result<(), String> {
        let korvid = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("korvid");
        let path = korvid.to_string_lossy().replace('\\', "/");
        let cargo = format!(
            "[package]\nname = \"demo-host\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = {{ path = \"{path}\" }}\n"
        );
        std::fs::write(dir.join("Cargo.toml"), cargo).map_err(|error| error.to_string())?;
        Ok(())
    }

    #[test]
    fn host_modules_are_allowed_when_the_project_carries_a_plugin() {
        let dir = match project(
            &[(
                "src/main.js",
                b"import { pid } from \"my_native\";\nexport default function main() {}\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("without a plugin, a bare import must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("bare import `my_native`"), "{error}");

        if let Err(error) = add_plugin(dir.path()) {
            panic!("{error}");
        }
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("a plugin project may import host modules: {error}"),
        };
        assert_eq!(report.files, 1);
        let loaded = match Project::load(dir.path()) {
            Ok(project) => project,
            Err(error) => panic!("load failed: {error}"),
        };
        assert!(verify_project(&loaded).is_ok());
    }

    #[test]
    fn accepts_builtin_korvid_modules() {
        let dir = match project(
            &[
                (
                    "src/main.js",
                    b"import { createReactRenderer } from \"korvid/react\";\nimport { setTheme } from \"korvid/kit\";\nimport { document } from \"korvid/dom\";\nexport default function main() { void createReactRenderer; void setTheme; void document; }\n",
                ),
                (
                    "tests/react.test.js",
                    b"import { test } from \"korvid/test\";\nimport { createHostConfig } from \"korvid/react\";\ntest(\"x\", () => { void createHostConfig; });\n",
                ),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("korvid/react and korvid/kit should be built-in specifiers: {error}"),
        };
        assert_eq!(report.tests, 1);
    }

    #[test]
    fn validates_test_modules_and_allows_korvid_test() {
        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}\n"),
                (
                    "tests/counter.test.js",
                    b"import { test } from \"korvid/test\";\ntest(\"x\", () => {});\n",
                ),
                ("tests/helper.js", b"export const x = 1;\n"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("check failed: {error}"),
        };
        assert_eq!(report.files, 1);
        assert_eq!(report.tests, 1);

        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}\n"),
                ("tests/broken.test.js", b"import { x } from \"./missing.js\";\n"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a broken test import must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("tests/broken.test.js"), "{text}");
        assert!(text.contains("not in the snapshot"), "{text}");

        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}\n"),
                ("tests/syntax.test.js", b"export default ;\n"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a syntax error in a test must fail check"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("tests/syntax.test.js"), "{error}");
    }

    #[test]
    fn compilation_refuses_top_level_host_calls_and_unsupported_host_forms() {
        let dir = match project(
            &[
                (
                    "src/main.js",
                    b"import { assets } from \"korvid\";\nconst value = assets.read(\"assets/a.txt\");\nexport default function main() {}\n",
                ),
                ("assets/a.txt", b"hello"),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a top-level host call must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("assets.read"), "{text}");
        assert!(text.contains("build time"), "{text}");

        let dir = match project(
            &[(
                "src/main.js",
                b"const pending = fetch(\"https://api.example.com/data\");\nexport default function main() {}\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a top-level fetch call must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("fetch"), "{text}");
        assert!(text.contains("build time"), "{text}");

        let dir = match project(
            &[(
                "src/main.js",
                b"import * as ns from \"my_native\";\nexport default function main() { return ns; }\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        if let Err(error) = add_plugin(dir.path()) {
            panic!("{error}");
        }
        let error = match check(dir.path()) {
            Ok(_) => panic!("a host module namespace import must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("namespace or star form"), "{text}");
        assert!(text.contains("my_native"), "{text}");
    }

    #[test]
    fn compilation_allows_console_probes_but_refuses_top_level_logging() {
        let dir = match project(
            &[(
                "src/main.js",
                b"const createTask = console.createTask;\nexport default function main() { return createTask; }\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        if let Err(error) = check(dir.path()) {
            panic!("probing console must be allowed during module evaluation: {error}");
        }
        let dir = match project(
            &[(
                "src/main.js",
                b"console.warn(\"top-level\");\nexport default function main() {}\n",
            )],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("top-level console output must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("console.warn"), "{text}");
        assert!(text.contains("build time"), "{text}");
    }

    #[test]
    fn validates_a_wasm_module_and_ignores_binary_assets() {
        let wasm = b"\x00asm\x01\x00\x00\x00";
        let dir = match project(
            &[
                ("src/main.js", b"export default function main() {}\n"),
                ("src/empty.wasm", wasm),
            ],
            MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        assert!(check(dir.path()).is_ok());
    }

    const TS_MANIFEST: &str = "[package]\nname = \"demo\"\nentry = \"src/main.ts\"\n[build]\ninclude = [\"src/**\"]\n";

    #[test]
    fn accepts_typescript_entry_tsx_imports_and_declaration_assets() {
        let dir = match project(
            &[
                (
                    "src/main.ts",
                    b"import { App } from \"./App.jsx\";\nimport { answer } from \"./util\";\nimport type { Answer } from \"./types\";\nexport default function main(_app: unknown): void {\n  const value: Answer = answer();\n  void App;\n  void value;\n}\n",
                ),
                (
                    "src/App.tsx",
                    b"export function App({ name }: { name: string }) {\n  return <div>Hello {name}</div>;\n}\n",
                ),
                ("src/util.ts", b"export function answer(): number { return 42; }\n"),
                ("src/types.d.ts", b"export type Answer = number;\n"),
            ],
            TS_MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("check failed: {error}"),
        };
        assert_eq!(report.name, "demo");
        assert_eq!(report.files, 4);
        assert_eq!(report.tests, 0);
    }

    #[test]
    fn typescript_syntax_and_import_errors_keep_original_positions() {
        let dir = match project(
            &[("src/main.ts", b"const ok: number = 1;\nconst broken: = 2;\n")],
            TS_MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a TypeScript syntax error must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("src/main.ts: 2:"), "{text}");

        let dir = match project(
            &[(
                "src/main.ts",
                b"\nimport x from \"./missing.js\";\nexport default function main(): void { void x; }\n",
            )],
            TS_MANIFEST,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a missing TypeScript import must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("in `src/main.ts`: 2:"), "{text}");
        assert!(text.contains("./missing.js"), "{text}");
    }
}
