//! `korvid check`: validate the manifest, the collected files, module syntax,
//! static imports, JSON and WebAssembly, and report the snapshot size.

use std::collections::HashSet;
use std::path::Path;

use slag::Context;
use thiserror::Error;

use crate::compile::{self, CompileError};
use crate::manifest::Mode;
use crate::paths::resolve_relative;
use crate::project::{FileEntry, FileKind, Project, ProjectError, discover_test_files, is_test_module};
use crate::runners;
use crate::snapshot::{self, SnapshotError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub name: String,
    pub files: usize,
    /// Test modules (`*.test.js` / `*.test.mjs`) found in the project.
    pub tests: usize,
    pub payload_len: usize,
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
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    #[error(transparent)]
    Compile(#[from] CompileError),
}

/// Validate a project directory (including its test modules) and measure its
/// snapshot payload.
pub fn check(root: &Path) -> Result<CheckReport, CheckError> {
    let project = Project::load(root)?;
    let allow_host_modules = project.manifest.resolved_mode(None) == Mode::Full;
    verify_project(&project, allow_host_modules)?;
    let tests = discover_test_files(&project.root)?;
    verify_test_files(&project, &tests, allow_host_modules)?;
    let test_count = tests.iter().filter(|file| is_test_module(&file.path)).count();
    let program = compile::compile_project(&project)?;
    let payload = snapshot::encode_payload(&project, runners::host_target(), Some(&program))?;
    Ok(CheckReport {
        name: project.manifest.package.name.clone(),
        files: project.files.len(),
        tests: test_count,
        payload_len: payload.len(),
    })
}

/// The build gate: validate every collected file's syntax, imports, JSON and
/// WebAssembly before a snapshot is written. `allow_host_modules` accepts bare
/// import specifiers declared in `[full] modules` (only a full-mode host
/// provides them).
pub fn verify_project(project: &Project, allow_host_modules: bool) -> Result<(), CheckError> {
    let known: HashSet<&str> = project.files.iter().map(|file| file.path.as_str()).collect();
    verify_files(project, &project.files, &known, allow_host_modules)
}

/// Validate the files that join the test snapshot (test modules and `tests/`
/// helpers). Relative imports may target project files or other test files;
/// the built-in `"korvid/test"` module is always allowed.
pub fn verify_test_files(project: &Project, tests: &[FileEntry], allow_host_modules: bool) -> Result<(), CheckError> {
    let mut known: HashSet<&str> = project.files.iter().map(|file| file.path.as_str()).collect();
    for test in tests {
        known.insert(test.path.as_str());
    }
    verify_files(project, tests, &known, allow_host_modules)
}

fn verify_files(
    project: &Project,
    files: &[FileEntry],
    known: &HashSet<&str>,
    allow_host_modules: bool,
) -> Result<(), CheckError> {
    let declared: HashSet<&str> = project
        .manifest
        .full
        .as_ref()
        .map(|full| full.modules.iter().map(String::as_str).collect())
        .unwrap_or_default();
    let mut context = Context::new().map_err(|error| CheckError::Context(error.message.clone()))?;
    for file in files {
        match file.kind {
            FileKind::Js => verify_js(
                &mut context,
                &file.path,
                &file.bytes,
                known,
                &declared,
                allow_host_modules,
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
    path: &str,
    bytes: &[u8],
    known: &HashSet<&str>,
    declared_host_modules: &HashSet<&str>,
    allow_host_modules: bool,
) -> Result<(), CheckError> {
    let source = std::str::from_utf8(bytes).map_err(|error| CheckError::Utf8 {
        path: path.to_owned(),
        message: error.to_string(),
    })?;
    let module = context
        .compile_module(path, Some(path), source)
        .map_err(|error| CheckError::JsSyntax {
            path: path.to_owned(),
            message: describe_syntax_error(source, &error),
        })?;
    for index in 0..module.request_count() {
        let Some(request) = module.request_specifier(index) else {
            continue;
        };
        let specifier = request.to_string_lossy();
        if specifier == "korvid" || specifier == "korvid/test" {
            continue;
        }
        let position = match module.request_offset(index) {
            Some(offset) => {
                let (line, column) = line_column(source, offset);
                format!("{line}:{column}: ")
            }
            None => String::new(),
        };
        if !(specifier.starts_with("./") || specifier.starts_with("../")) {
            if allow_host_modules && declared_host_modules.contains(specifier.as_str()) {
                continue;
            }
            if declared_host_modules.contains(specifier.as_str()) {
                return Err(CheckError::Import {
                    importer: path.to_owned(),
                    message: format!(
                        "{position}host module `{specifier}` is only available in full mode; build with `--mode full`"
                    ),
                });
            }
            return Err(CheckError::Import {
                importer: path.to_owned(),
                message: format!(
                    "{position}bare import `{specifier}` is not allowed; bundle it into src/ or import \"korvid\""
                ),
            });
        }
        let Some(resolved) = resolve_relative(&specifier, path) else {
            return Err(CheckError::Import {
                importer: path.to_owned(),
                message: format!("{position}relative import `{specifier}` is invalid or escapes the snapshot root"),
            });
        };
        if !known.contains(resolved.as_str()) {
            return Err(CheckError::Import {
                importer: path.to_owned(),
                message: format!(
                    "{position}import `{specifier}` resolves to `{resolved}`, which is not in the snapshot"
                ),
            });
        }
    }
    Ok(())
}

fn describe_syntax_error(source: &str, error: &slag::JsError) -> String {
    match error.span {
        Some(span) => {
            let (line, column) = line_column(source, span.start);
            format!("{line}:{column}: {}", error.message)
        }
        None => error.message.clone(),
    }
}

/// Slag reports source offsets in UTF-16 code units; lines and columns are
/// 1-based.
fn line_column(source: &str, offset: u32) -> (u32, u32) {
    let mut line = 1u32;
    let mut column = 1u32;
    let limit = usize::try_from(offset).unwrap_or(usize::MAX);
    for (seen, unit) in source.encode_utf16().enumerate() {
        if seen >= limit {
            break;
        }
        if unit == u16::from(b'\n') {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    (line, column)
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
        assert_eq!(line_column("abc", 0), (1, 1));
        assert_eq!(line_column("abc", 2), (1, 3));
        assert_eq!(line_column("a\nb", 2), (2, 1));
        assert_eq!(line_column("a\nbc", 3), (2, 2));
        // A non-BMP character is two UTF-16 code units.
        assert_eq!(line_column("\u{1F600}x", 2), (1, 3));
        assert_eq!(line_column("abc", 99), (1, 4));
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

    #[test]
    fn host_modules_are_allowed_only_in_full_mode() {
        let manifest = "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[full]\nhost = \"rust\"\nmodules = [\"my_native\"]\n";
        let dir = match project(
            &[(
                "src/main.js",
                b"import { pid } from \"my_native\";\nexport default function main() {}\n",
            )],
            manifest,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let report = match check(dir.path()) {
            Ok(report) => report,
            Err(error) => panic!("a declared host module should be accepted in full mode: {error}"),
        };
        assert_eq!(report.files, 1);
        let loaded = match Project::load(dir.path()) {
            Ok(project) => project,
            Err(error) => panic!("load failed: {error}"),
        };
        assert!(verify_project(&loaded, true).is_ok());
        let error = match verify_project(&loaded, false) {
            Ok(()) => panic!("basic mode must reject a host module import"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("only available in full mode"), "{error}");

        let dir = match project(
            &[(
                "src/main.js",
                b"import x from \"undeclared\";\nexport default function main() {}\n",
            )],
            manifest,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let loaded = match Project::load(dir.path()) {
            Ok(project) => project,
            Err(error) => panic!("load failed: {error}"),
        };
        let error = match verify_project(&loaded, true) {
            Ok(()) => panic!("an undeclared bare import must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("bare import `undeclared`"), "{error}");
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

        let manifest = "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n[full]\nhost = \"rust\"\nmodules = [\"my_native\"]\n";
        let dir = match project(
            &[(
                "src/main.js",
                b"import * as ns from \"my_native\";\nexport default function main() { return ns; }\n",
            )],
            manifest,
        ) {
            Ok(dir) => dir,
            Err(error) => panic!("{error}"),
        };
        let error = match check(dir.path()) {
            Ok(_) => panic!("a host module namespace import must fail check"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("namespace or star form"), "{text}");
        assert!(text.contains("my_native"), "{text}");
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
}
