//! `korvid test`: run headless tests from disk (ADR 023). Stock projects run
//! in process via `korvid::dev::run_tests`; host-plugin projects spawn the
//! generated `host-dev` binary with `KORVID_TEST` and `KORVID_DISK_CONFIG`.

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
    #[error(transparent)]
    Runner(#[from] korvid::RunnerError),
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
    /// The project has no JavaScript or TypeScript test modules.
    NoTests,
    /// The runner ran the tests; its exit code is 0 when every test passed.
    Ran(u8),
}

/// The extra include globs the runner scans for `korvid test`: discovered test
/// modules and the `tests/` helper tree (ADR 016, ADR 025).
const TEST_INCLUDES: &[&str] = project::TEST_INCLUDES;

/// Validate the project and its tests, then run them headlessly. Stock
/// projects run in process on the real host and prelude; host-plugin projects
/// run in the generated `host-dev` binary so the plugin's globals, modules and
/// launch hooks are visible. Test output is printed to stdout.
pub fn run_tests(root: &Path, quiet: bool, filter: Option<&str>) -> Result<TestOutcome, TestError> {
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
    let project = project.with_test_files(&tests)?;
    if project.plugin()?.is_some() {
        return run_plugin_tests(&project, test_modules, quiet, filter);
    }
    if !quiet {
        eprintln!("test: {test_modules} test file(s), in-process host");
    }
    let config = commands::disk_config_value(&project, false, TEST_INCLUDES, true);
    let report = korvid::dev::run_tests_with_filter(config, commands::app_argv(&[]), korvid::NullPlugin, filter)?;
    print!("{}", korvid::testing::format_report(&report));
    let _ = std::io::Write::flush(&mut std::io::stdout());
    Ok(TestOutcome::Ran(u8::from(report.failed() > 0)))
}

fn run_plugin_tests(
    project: &Project,
    test_modules: usize,
    quiet: bool,
    filter: Option<&str>,
) -> Result<TestOutcome, TestError> {
    let runner_path = build::plugin_dev_host(project, quiet)?;
    if !quiet {
        eprintln!("test: {test_modules} test file(s), host {}", runner_path.display());
    }
    let config = commands::disk_config(project, false, TEST_INCLUDES, true);
    let mut command = Command::new(&runner_path);
    command
        .env("KORVID_DISK_CONFIG", &config)
        .env("KORVID_TEST", "1")
        .env_remove("KORVID_TEST_FILTER")
        .env_remove("KORVID_PAYLOAD_FILE");
    if let Some(filter) = filter {
        command.env("KORVID_TEST_FILTER", filter);
    }
    let status = command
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
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            store: None,
            native_assets: Vec::new(),
            node_env: ts::NodeEnv::Development,
        };
        let config = commands::disk_config(&project, false, TEST_INCLUDES, true);
        let value: serde_json::Value = serde_json::from_str(&config).map_err(|error| error.to_string())?;
        let includes: Vec<&str> = value["includes"]
            .as_array()
            .ok_or_else(|| "includes must be an array".to_owned())?
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect();
        assert_eq!(
            includes,
            [
                "src/**",
                "**/*.test.js",
                "**/*.test.mjs",
                "**/*.test.ts",
                "**/*.test.tsx",
                "**/*.test.mts",
                "tests/**"
            ]
        );
        assert_eq!(value["entry"], "src/main.js");
        assert_eq!(value["watch"], false);
        Ok(())
    }
}
