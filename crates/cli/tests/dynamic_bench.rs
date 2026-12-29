//! Measurement for ADR 024: cold and warm rebuild time of the generated
//! `host-dev` binary versus the dynamic plugin cdylib, plus cdylib
//! load/register time. The plugin gates its static `korvid` dependency behind
//! a default feature so the dynamic wrapper skips GPUI/Slag entirely.
//!
//! Ignored by default; run with `just test-long` or:
//! `cargo test -p cli --release --test dynamic_bench -- --ignored --nocapture`

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use cli::host::Profile;
use cli::project::Project;

fn path_string(path: &Path) -> String {
    let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().replace('\\', "/");
    text.strip_prefix("//?/").unwrap_or(&text).to_owned()
}

fn repo_path(relative: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join(relative)
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    std::fs::write(path, content).map_err(|error| format!("write {}: {error}", path.display()))
}

fn plugin_source(marker: &str) -> String {
    format!(
        r#"#[cfg_attr(feature = "static-host", korvid::plugin)]
pub struct BenchPlugin;

#[cfg(feature = "static-host")]
mod static_host {{
    use super::{{BenchPlugin, MARKER}};
    use korvid::slag::JsValue;
    use korvid::{{HostBuilder, HostPlugin, HostResult}};

    impl HostPlugin for BenchPlugin {{
        fn register(&self, host: &mut HostBuilder) -> HostResult {{
            host.register_fn("bench_marker", 0, |_call| Ok(JsValue::string(MARKER)))?;
            Ok(())
        }}
    }}
}}

impl korvid_plugin::Plugin for BenchPlugin {{
    fn register(&self, host: &mut korvid_plugin::PluginHost) -> Result<(), String> {{
        host.register_fn("bench_marker", 0, |call| Ok(call.value_string(MARKER)))?;
        Ok(())
    }}
}}

korvid_plugin::export_plugin!(BenchPlugin, BenchPlugin);

const MARKER: &str = "{marker}";
"#
    )
}

fn shared_plugin_source(root: &Path, marker: &str) -> Result<(), String> {
    write(&root.join("src").join("lib.rs"), &plugin_source(marker))
}

fn median(mut samples: Vec<Duration>) -> Duration {
    samples.sort();
    let middle = samples.len() / 2;
    if samples.len().is_multiple_of(2) && middle > 0 {
        (samples[middle - 1] + samples[middle]) / 2
    } else {
        samples[middle]
    }
}

fn millis(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1000.0)
}

#[test]
#[ignore = "measurement; builds a real plugin host and cdylib with Cargo"]
fn dynamic_rebuild_and_load_are_measured_against_host_dev() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path();
    write(
        &root.join("korvid.toml"),
        "[package]\nname = \"bench-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    )?;
    write(&root.join("src").join("main.js"), "export default function main() {}\n")?;
    let manifest = format!(
        "[package]\nname = \"bench-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[features]\ndefault = [\"static-host\"]\nstatic-host = [\"dep:korvid\"]\n\n[dependencies]\nkorvid = {{ path = {:?}, optional = true }}\nkorvid-plugin = {{ path = {:?} }}\n",
        path_string(&repo_path("crates/korvid")),
        path_string(&repo_path("crates/plugin"))
    );
    write(&root.join("Cargo.toml"), &manifest)?;
    shared_plugin_source(root, "warm")?;

    let project = Project::load(root).map_err(|error| error.to_string())?;

    // Warm both Cargo graphs once so measured iterations only rebuild the
    // changed plugin crate and relink their target artifact. Build dynamic
    // first in the cold target: with optional static korvid disabled by
    // `default-features = false` it must not compile GPUI/Slag.
    let started = Instant::now();
    if let Err(error) = cli::dynamic::build_dynamic_plugin(&project, true) {
        return Err(format!("dynamic cold build failed: {error}"));
    }
    let dynamic_cold = started.elapsed();
    let started = Instant::now();
    if let Err(error) = cli::host::build_plugin_host(&project, Profile::Dev, true) {
        return Err(format!("host-dev cold build failed: {error}"));
    }
    let host_cold = started.elapsed();
    eprintln!(
        "cold build: dynamic cdylib {} ms, host-dev {} ms",
        millis(dynamic_cold),
        millis(host_cold)
    );

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| std::ffi::OsString::from("cargo"));
    let iterations = 3;
    let mut host_times = Vec::with_capacity(iterations);
    let mut dynamic_times = Vec::with_capacity(iterations);
    let mut load_times = Vec::with_capacity(iterations);
    let mut latest_library = None;

    for iteration in 0..iterations {
        shared_plugin_source(root, &format!("host-{iteration}"))?;
        std::thread::sleep(Duration::from_millis(20));
        let started = Instant::now();
        let host = cli::host::generate(&project, Profile::Dev, cli::runners::host_target())
            .map_err(|error| format!("generate host: {error}"))?;
        let status = Command::new(&cargo)
            .args(host.cargo_args("host-dev", true))
            .status()
            .map_err(|error| format!("cannot run cargo: {error}"))?;
        if !status.success() {
            return Err(format!("host-dev rebuild failed with {status}"));
        }
        host_times.push(started.elapsed());

        shared_plugin_source(root, &format!("dynamic-{iteration}"))?;
        std::thread::sleep(Duration::from_millis(20));
        let started = Instant::now();
        let library = cli::dynamic::build_dynamic_plugin(&project, true)
            .map_err(|error| format!("dynamic build failed: {error}"))?;
        dynamic_times.push(started.elapsed());

        let started = Instant::now();
        korvid::dynamic::verify_library(&library).map_err(|error| format!("verify library: {error}"))?;
        load_times.push(started.elapsed());
        latest_library = Some(library);
    }

    // Repeat the load measurement on the last library so a one-off cold mmap
    // does not dominate the number.
    let library = latest_library.ok_or("no library was built")?;
    for _ in 0..4 {
        let started = Instant::now();
        korvid::dynamic::verify_library(&library).map_err(|error| format!("verify library: {error}"))?;
        load_times.push(started.elapsed());
    }

    eprintln!(
        "host-dev rebuild samples (ms): {:?}",
        host_times.iter().map(|time| millis(*time)).collect::<Vec<_>>()
    );
    eprintln!(
        "dynamic rebuild samples (ms): {:?}",
        dynamic_times.iter().map(|time| millis(*time)).collect::<Vec<_>>()
    );
    eprintln!(
        "dynamic load+register samples (ms): {:?}",
        load_times.iter().map(|time| millis(*time)).collect::<Vec<_>>()
    );
    eprintln!("host-dev rebuild median: {} ms", millis(median(host_times)));
    eprintln!("dynamic rebuild median: {} ms", millis(median(dynamic_times)));
    eprintln!("dynamic load+register median: {} ms", millis(median(load_times)));
    Ok(())
}
