//! `korvid test`: run the host runner in headless test mode (`KORVID_TEST`)
//! with the project read from disk (ADR 016).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use thiserror::Error;

use crate::build::{self, BuildError};
use crate::check::{self, CheckError};
use crate::commands::{self, exit_status_code};
use crate::manifest::ManifestError;
use crate::project::{self, FileKind, Project, ProjectError};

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

/// The extra include globs the runner scans for `korvid test`: discovered test
/// modules and the `tests/` helper tree (ADR 016).
const TEST_INCLUDES: &[&str] = &["**/*.test.js", "**/*.test.mjs", "tests/**"];

/// Validate the project and its tests, then run them on the host runner (the
/// extracted stock runner or a Cargo dev build of the generated plugin host)
/// with the project read from disk. Test output is streamed through from the
/// runner.
pub fn run_tests(root: &Path, quiet: bool) -> Result<TestOutcome, TestError> {
    let project = Project::load(root)?;
    check::verify_project(&project)?;
    let tests = project::discover_test_files(&project.root)?;
    check::verify_test_files(&project, &tests)?;
    let test_modules = tests
        .iter()
        .filter(|file| file.kind == FileKind::Js && project::is_test_module(&file.path))
        .count();
    if test_modules == 0 {
        return Ok(TestOutcome::NoTests);
    }
    let cache = project.root.join("target").join("korvid");
    std::fs::create_dir_all(&cache).map_err(|source| BuildError::CreateDir {
        path: cache.clone(),
        source,
    })?;
    let cache = std::fs::canonicalize(&cache).unwrap_or(cache);
    let runner_path = build::host_runner(&project, &cache, quiet)?;
    if !quiet {
        eprintln!("test: {} test file(s), host {}", test_modules, runner_path.display());
    }
    let config = commands::disk_config(&project, false, TEST_INCLUDES, false);
    let status = Command::new(&runner_path)
        .env("KORVID_DISK_CONFIG", &config)
        .env("KORVID_TEST", "1")
        .env_remove("KORVID_PAYLOAD_FILE")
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

    #[test]
    fn test_disk_config_adds_test_globs_to_the_project_includes() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let manifest = Manifest::parse("[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n")
            .map_err(|error| error.to_string())?;
        let project = Project {
            root: dir.path().to_path_buf(),
            manifest,
            files: Vec::new(),
        };
        let config = commands::disk_config(&project, false, TEST_INCLUDES, false);
        let value: serde_json::Value = serde_json::from_str(&config).map_err(|error| error.to_string())?;
        let includes: Vec<&str> = value["includes"]
            .as_array()
            .ok_or_else(|| "includes must be an array".to_owned())?
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        assert_eq!(includes, ["src/**", "**/*.test.js", "**/*.test.mjs", "tests/**"]);
        assert_eq!(value["entry"], "src/main.js");
        assert_eq!(value["watch"], false);
        Ok(())
    }
}
