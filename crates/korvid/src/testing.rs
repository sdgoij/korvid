//! Headless JS tests (`korvid test`): evaluate a bundle's `*.test.js` /
//! `*.test.mjs` modules on the real host and prelude and run the tests they
//! register through the `"korvid/test"` module.
//!
//! Every test file gets a fresh test registry (not a fresh Slag context); the
//! tests inside a file share the realm, like an app's modules do. `render` and
//! `dispatch` create isolated test windows in the prelude without GPUI, and
//! the Rust side pumps jobs so `async` tests can await promises.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde::Deserialize;
use slag::JsValue;

use crate::host::Shared;
use crate::host_builder::HostBuilder;
use crate::runner::{Bundle, FileKind, RunnerError, SourceFile};

/// How long a pending `async` test may wait for timers, sockets, workers or
/// child processes before it fails as unsettled.
const TEST_JOB_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the test harness sleeps between empty pump turns while an `async`
/// test waits on external I/O.
const TEST_JOB_POLL_INTERVAL: Duration = Duration::from_millis(2);

/// Whether a bundle path is a test module (`*.test.js`, `*.test.mjs`,
/// `*.test.ts`, `*.test.tsx` or `*.test.mts`).
pub fn is_test_module_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".test.js")
        || lower.ends_with(".test.mjs")
        || lower.ends_with(".test.ts")
        || lower.ends_with(".test.tsx")
        || lower.ends_with(".test.mts")
}

/// One executed test: `file > name` plus its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestResult {
    pub file: String,
    pub name: String,
    pub passed: bool,
    pub message: String,
}

/// The outcome of running a test bundle.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TestReport {
    /// Test files found in the bundle; with a filter, the files that
    /// contributed a result (or failed to load).
    pub files: usize,
    pub results: Vec<TestResult>,
}

impl TestReport {
    pub fn total(&self) -> usize {
        self.results.len()
    }

    pub fn passed(&self) -> usize {
        self.results.iter().filter(|result| result.passed).count()
    }

    pub fn failed(&self) -> usize {
        self.total() - self.passed()
    }
}

#[derive(Debug, Deserialize)]
struct RawOutcome {
    name: String,
    passed: bool,
    message: String,
    #[serde(default)]
    pending: bool,
}

/// Run every test module in `bundle` on a fresh host with `host` applied.
pub fn run_tests(bundle: &Bundle, host: HostBuilder) -> Result<TestReport, RunnerError> {
    run_tests_with_filter(bundle, host, None)
}

/// Run every test module, optionally selecting tests whose name or module path
/// contains `filter` (case-insensitive substring).
pub fn run_tests_with_filter(
    bundle: &Bundle,
    host: HostBuilder,
    filter: Option<&str>,
) -> Result<TestReport, RunnerError> {
    bundle.validate()?;
    let test_files: Vec<&SourceFile> = bundle
        .files()
        .iter()
        .filter(|file| file.kind == FileKind::Js && is_test_module_path(&file.path))
        .collect();
    if test_files.is_empty() {
        return Ok(TestReport::default());
    }
    let (shared, _entry) = Shared::prepare(bundle, host)?;
    let needle = filter.map(str::to_ascii_lowercase);
    let mut report = TestReport {
        files: if needle.is_none() { test_files.len() } else { 0 },
        results: Vec::new(),
    };
    let mut matching_files: HashSet<String> = HashSet::new();
    for file in test_files {
        shared
            .call_global("__korvid_test_reset", &[])
            .map_err(RunnerError::Test)?;
        let source = match std::str::from_utf8(&file.bytes) {
            Ok(source) => source,
            Err(error) => {
                report.results.push(TestResult {
                    file: file.path.clone(),
                    name: "(load)".to_owned(),
                    passed: false,
                    message: format!("test module is not UTF-8: {error}"),
                });
                matching_files.insert(file.path.clone());
                continue;
            }
        };
        if let Err(message) = shared.evaluate_module_source(&file.path, source) {
            report.results.push(TestResult {
                file: file.path.clone(),
                name: "(load)".to_owned(),
                passed: false,
                message,
            });
            matching_files.insert(file.path.clone());
            continue;
        }
        let names = test_names(&shared)?;
        for (index, name) in names.iter().enumerate() {
            if let Some(needle) = &needle
                && !test_matches(needle, &file.path, name)
            {
                continue;
            }
            matching_files.insert(file.path.clone());
            report.results.push(run_test_case(&shared, &file.path, index as u64)?);
        }
    }
    if needle.is_some() {
        report.files = matching_files.len();
    }
    shared
        .call_global("__korvid_test_reset", &[])
        .map_err(RunnerError::Test)?;
    Ok(report)
}

fn test_names(shared: &Shared) -> Result<Vec<String>, RunnerError> {
    let value = shared
        .call_global("__korvid_test_names", &[])
        .map_err(RunnerError::Test)?;
    let text = value
        .as_string()
        .ok_or_else(|| RunnerError::Test("the test registry returned non-text names".to_owned()))?;
    serde_json::from_str(&text)
        .map_err(|error| RunnerError::Test(format!("the test registry returned invalid names: {error}")))
}

fn test_matches(needle: &str, file: &str, name: &str) -> bool {
    name.to_ascii_lowercase().contains(needle) || file.to_ascii_lowercase().contains(needle)
}

fn run_test_case(shared: &Shared, file: &str, index: u64) -> Result<TestResult, RunnerError> {
    let mut outcome = call_outcome(shared, "__korvid_test_run", &[JsValue::number(index as f64)])?;
    if outcome.pending {
        let deadline = Instant::now() + TEST_JOB_TIMEOUT;
        while outcome.pending {
            if let Err(message) = shared.pump_test_events() {
                outcome.pending = false;
                outcome.passed = false;
                outcome.message = message;
                break;
            }
            outcome = call_outcome(shared, "__korvid_test_poll", &[])?;
            if !outcome.pending {
                break;
            }
            if Instant::now() >= deadline {
                outcome.pending = false;
                outcome.passed = false;
                outcome.message = format!("test did not settle within {} seconds", TEST_JOB_TIMEOUT.as_secs());
                break;
            }
            std::thread::sleep(TEST_JOB_POLL_INTERVAL);
        }
    }
    Ok(TestResult {
        file: file.to_owned(),
        name: outcome.name,
        passed: outcome.passed,
        message: outcome.message,
    })
}

fn call_outcome(shared: &Shared, global: &str, args: &[JsValue]) -> Result<RawOutcome, RunnerError> {
    let value = shared.call_global(global, args).map_err(RunnerError::Test)?;
    let text = value
        .as_string()
        .ok_or_else(|| RunnerError::Test(format!("{global} returned a non-string")))?;
    serde_json::from_str(&text)
        .map_err(|error| RunnerError::Test(format!("{global} returned invalid JSON: {error}: {text}")))
}

/// Format a report as plain text for the runner's stdout.
pub fn format_report(report: &TestReport) -> String {
    let mut out = String::new();
    for result in &report.results {
        if result.passed {
            out.push_str(&format!("PASS {} > {}\n", result.file, result.name));
        } else {
            out.push_str(&format!("FAIL {} > {}\n", result.file, result.name));
            for line in result.message.lines() {
                out.push_str(&format!("  {line}\n"));
            }
        }
    }
    let tests = if report.total() == 1 { "test" } else { "tests" };
    let files = if report.files == 1 { "file" } else { "files" };
    out.push_str(&format!(
        "{} {tests} in {} {files}: {} passed, {} failed\n",
        report.total(),
        report.files,
        report.passed(),
        report.failed()
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_passes_failures_and_the_summary() {
        let report = TestReport {
            files: 1,
            results: vec![
                TestResult {
                    file: "tests/a.test.js".to_owned(),
                    name: "passes".to_owned(),
                    passed: true,
                    message: String::new(),
                },
                TestResult {
                    file: "tests/a.test.js".to_owned(),
                    name: "fails".to_owned(),
                    passed: false,
                    message: "expected 1 to be 2\ndetail".to_owned(),
                },
            ],
        };
        assert_eq!(report.total(), 2);
        assert_eq!(report.passed(), 1);
        assert_eq!(report.failed(), 1);
        let text = format_report(&report);
        assert_eq!(
            text,
            "PASS tests/a.test.js > passes\nFAIL tests/a.test.js > fails\n  expected 1 to be 2\n  detail\n2 tests in 1 file: 1 passed, 1 failed\n"
        );
    }

    #[test]
    fn recognises_test_module_paths() {
        assert!(is_test_module_path("tests/counter.test.js"));
        assert!(is_test_module_path("src/ui/panel.test.mjs"));
        assert!(is_test_module_path("tests/math.test.ts"));
        assert!(is_test_module_path("tests/ui.test.tsx"));
        assert!(is_test_module_path("tests/mod.test.mts"));
        assert!(!is_test_module_path("tests/helpers.js"));
        assert!(!is_test_module_path("src/test.js"));
        assert!(!is_test_module_path("src/main.js"));
        assert!(!is_test_module_path("src/main.ts"));
    }
}
