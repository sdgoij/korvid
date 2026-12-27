//! `korvid test`: build a snapshot containing the project's test files and run
//! it through the host runner in headless test mode (`KORVID_TEST`).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use thiserror::Error;

use crate::build::{self, BuildError};
use crate::check::{self, CheckError};
use crate::commands::exit_status_code;
use crate::manifest::{ManifestError, Mode};
use crate::project::{self, FileEntry, FileKind, Project, ProjectError};
use crate::runners;

#[derive(Debug, Error)]
pub enum TestError {
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Check(#[from] CheckError),
    #[error(transparent)]
    Build(#[from] BuildError),
    #[error("cannot run `{path}`: {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot wait for `{path}`: {source}")]
    Wait {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestOutcome {
    /// The project has no `*.test.js` / `*.test.mjs` modules.
    NoTests,
    /// The runner ran the tests; its exit code is 0 when every test passed.
    Ran(u8),
}

/// The project snapshot used for tests: the app files plus the discovered test
/// files the include globs did not already collect.
pub fn test_project(project: &Project, tests: &[FileEntry]) -> Project {
    let mut files = project.files.clone();
    for test in tests {
        if !files.iter().any(|file| file.path == test.path) {
            files.push(test.clone());
        }
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Project {
        root: project.root.clone(),
        manifest: project.manifest.clone(),
        files,
    }
}

/// Validate the project and its tests, build the test snapshot and run it on
/// the host runner (an extracted embedded runner in basic mode, a Cargo dev
/// build of the host crate in full mode). Test output is streamed through from
/// the runner.
pub fn run_tests(root: &Path, requested: Option<Mode>, quiet: bool) -> Result<TestOutcome, TestError> {
    let project = Project::load(root)?;
    let resolved = project.manifest.resolved_mode(requested);
    check::verify_project(&project, resolved == Mode::Full)?;
    let tests = project::discover_test_files(&project.root)?;
    check::verify_test_files(&project, &tests, resolved == Mode::Full)?;
    let test_modules = tests
        .iter()
        .filter(|file| file.kind == FileKind::Js && project::is_test_module(&file.path))
        .count();
    if test_modules == 0 {
        return Ok(TestOutcome::NoTests);
    }
    let test_snapshot = test_project(&project, &tests);
    let target = runners::host_target();
    let cache = project.root.join("target").join("korvid");
    std::fs::create_dir_all(&cache).map_err(|source| BuildError::CreateDir {
        path: cache.clone(),
        source,
    })?;
    let cache = std::fs::canonicalize(&cache).unwrap_or(cache);
    let snapshot_path = cache.join(format!("{}.test.snapshot", project.manifest.package.name));
    let snapshot_len = build::write_snapshot(&test_snapshot, target, &snapshot_path)?;
    let runner_path = build::host_runner(&project, resolved, &cache, quiet)?;
    if !quiet {
        eprintln!(
            "test: {} test file(s), wrote {} ({} bytes), host {}",
            test_modules,
            snapshot_path.display(),
            snapshot_len,
            runner_path.display()
        );
    }
    let status = Command::new(&runner_path)
        .env("KORVID_PAYLOAD_FILE", &snapshot_path)
        .env("KORVID_TEST", "1")
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|source| TestError::Spawn {
            path: runner_path.clone(),
            source,
        })?;
    Ok(TestOutcome::Ran(exit_status_code(&status)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;

    fn project() -> Result<Project, String> {
        let manifest = Manifest::parse("[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n")
            .map_err(|error| error.to_string())?;
        Ok(Project {
            root: PathBuf::from("."),
            manifest,
            files: vec![FileEntry {
                path: "src/main.js".to_owned(),
                kind: FileKind::Js,
                bytes: b"export default function main() {}".to_vec(),
            }],
        })
    }

    #[test]
    fn test_project_adds_missing_files_once_and_sorts() -> Result<(), String> {
        let project = project()?;
        let tests = vec![
            FileEntry {
                path: "tests/counter.test.js".to_owned(),
                kind: FileKind::Js,
                bytes: b"export {};".to_vec(),
            },
            FileEntry {
                path: "src/main.js".to_owned(),
                kind: FileKind::Js,
                bytes: b"export default function main() {}".to_vec(),
            },
        ];
        let combined = test_project(&project, &tests);
        let paths: Vec<&str> = combined.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["src/main.js", "tests/counter.test.js"]);
        assert_eq!(project.files.len(), 1, "the original project is unchanged");
        Ok(())
    }
}
