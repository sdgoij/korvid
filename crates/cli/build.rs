//! Compile the packaged runner at CLI build time and embed it (ADR 023).
//!
//! The stock runner is a Cargo binary (`crates/runner`), so unlike `pietrs` it
//! cannot be produced by a single `rustc` call. This script invokes Cargo for
//! the host target and any cross target whose Rust target/toolchain is
//! available, into a fixed build directory:
//!
//! `target/korvid/runner-build/<target>/<profile>/runner[.exe]`
//!
//! The generated `OUT_DIR/runners.rs` table points at those known paths with
//! `include_bytes!`; there is no runner-directory environment variable.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Desktop targets the CLI can embed runners for. The host target is always
/// compiled; other targets are compiled when their target std/linker is
/// available on this host.
const CROSS_TARGETS: &[&str] = &[
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=../runner/Cargo.toml");
    println!("cargo:rerun-if-changed=../runner/src");
    println!("cargo:rerun-if-changed=../korvid/Cargo.toml");
    println!("cargo:rerun-if-changed=../korvid/src");
    println!("cargo:rerun-if-changed=../macros/Cargo.toml");
    println!("cargo:rerun-if-changed=../macros/src");
    println!("cargo:rerun-if-changed=../glob/Cargo.toml");
    println!("cargo:rerun-if-changed=../glob/src");
    println!("cargo:rerun-if-changed=../../Cargo.toml");
    println!("cargo:rerun-if-changed=../../Cargo.lock");

    let host = env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-env=KORVID_HOST_TARGET={host}");
    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(error) => panic!("CARGO_MANIFEST_DIR is not set: {error}"),
    };
    emit_napi_exports(&manifest_dir, &host);
    let workspace = match manifest_dir.parent().and_then(Path::parent) {
        Some(root) => root.to_path_buf(),
        None => panic!("crates/cli must live under the workspace root"),
    };
    let runner_target_dir = workspace.join("target").join("korvid").join("runner-build");
    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".to_owned());
    let cargo_profile = if profile == "debug" {
        "dev".to_owned()
    } else {
        profile.clone()
    };
    let profile_dir = if profile == "debug" {
        "debug".to_owned()
    } else {
        profile.clone()
    };

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let rustc = env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());

    let mut targets = vec![host.clone()];
    for target in CROSS_TARGETS {
        if *target != host && target_available(&rustc, target) {
            targets.push((*target).to_owned());
        }
    }
    targets.sort();
    targets.dedup();

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    for target in &targets {
        let artifact = runner_artifact(&runner_target_dir, target, &profile_dir);
        let is_host = *target == host;
        if !is_host {
            let mut command = cargo_command(&cargo, &runner_target_dir, &cargo_profile, target);
            match command.status() {
                Ok(status) if status.success() => {}
                Ok(status) => {
                    println!("cargo:warning=skipping runner for target `{target}`: cargo build exited with {status}");
                    continue;
                }
                Err(error) => {
                    println!("cargo:warning=skipping runner for target `{target}`: cannot start cargo: {error}");
                    continue;
                }
            }
        } else {
            let mut command = cargo_command(&cargo, &runner_target_dir, &cargo_profile, target);
            let status = match command.status() {
                Ok(status) => status,
                Err(error) => panic!("cannot start cargo to build the `{target}` runner: {error}"),
            };
            assert!(
                status.success(),
                "the `{target}` runner failed to compile (cargo build exited with {status})"
            );
        }
        if !artifact.is_file() {
            let message = format!(
                "cargo did not produce the `{target}` runner at `{}`",
                artifact.display()
            );
            if is_host {
                panic!("{message}");
            }
            println!("cargo:warning={message}");
            continue;
        }
        entries.push((target.clone(), artifact.canonicalize().unwrap_or(artifact)));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    let napi_version = runner_napi_version(&manifest_dir);

    let mut table = String::from("pub(crate) static RUNNERS: &[(&str, u32, &[u8])] = &[\n");
    for (target, path) in &entries {
        table.push_str(&format!(
            "    ({target:?}, {napi_version}, include_bytes!({:?})),\n",
            path.display().to_string()
        ));
    }
    table.push_str("];\n");
    let out_dir = match env::var_os("OUT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => panic!("OUT_DIR is not set"),
    };
    if let Err(error) = std::fs::write(out_dir.join("runners.rs"), table) {
        panic!("cannot write the runner table: {error}");
    }
}

/// Export the enabled Node-API symbol surface from the CLI binary and its tests
/// on Unix targets (ADR 027). The in-process dev/run host and the conformance
/// fixtures embed `korvid`; `dlopen` resolves addon imports from those final
/// executables. On Windows the `korvid` crate's `.drectve` export directives
/// apply to every linking binary, so only Unix needs per-binary flags.
fn emit_napi_exports(manifest_dir: &Path, target: &str) {
    if target.contains("windows") {
        return;
    }
    let exports_path = manifest_dir.join("..").join("korvid").join("napi_exports.txt");
    println!("cargo:rerun-if-changed={}", exports_path.display());
    let active = env_napi_version().max(manifest_napi_version(&manifest_dir.join("Cargo.toml")));
    let names = read_exports(&exports_path, active);
    if names.is_empty() {
        return;
    }
    let flag = if target.contains("apple") {
        let out_dir = match env::var_os("OUT_DIR") {
            Some(dir) => PathBuf::from(dir),
            None => panic!("OUT_DIR is not set"),
        };
        let mut list = String::new();
        for name in &names {
            list.push('_');
            list.push_str(name);
            list.push('\n');
        }
        let list_path = out_dir.join("napi_exports_list");
        if let Err(error) = std::fs::write(&list_path, list) {
            panic!("cannot write exported symbol list: {error}");
        }
        format!("-Wl,-exported_symbols_list,{}", list_path.display())
    } else if target.contains("linux") || target.contains("freebsd") {
        "-Wl,--export-dynamic".to_owned()
    } else {
        return;
    };
    println!("cargo:rustc-link-arg-bins={flag}");
    println!("cargo:rustc-link-arg-tests={flag}");
}

fn cargo_command(cargo: &std::ffi::OsStr, runner_target_dir: &Path, cargo_profile: &str, target: &str) -> Command {
    let mut command = Command::new(cargo);
    command
        .arg("build")
        .arg("--package")
        .arg("runner")
        .arg("--bin")
        .arg("runner")
        .arg("--target")
        .arg(target)
        .arg("--profile")
        .arg(cargo_profile)
        .arg("--target-dir")
        .arg(runner_target_dir);
    command
}

fn target_available(rustc: &std::ffi::OsStr, target: &str) -> bool {
    let output = match Command::new(rustc)
        .arg("--print")
        .arg("target-libdir")
        .arg("--target")
        .arg(target)
        .output()
    {
        Ok(output) => output,
        Err(_) => return false,
    };
    if !output.status.success() {
        return false;
    }
    let libdir = String::from_utf8_lossy(&output.stdout);
    let libdir = libdir.trim();
    !libdir.is_empty() && Path::new(libdir).is_dir()
}

fn runner_artifact(runner_target_dir: &Path, target: &str, profile_dir: &str) -> PathBuf {
    let file = if target.contains("windows") {
        "runner.exe"
    } else {
        "runner"
    };
    runner_target_dir.join(target).join(profile_dir).join(file)
}

/// The highest `napiN` feature enabled on this crate itself (`0` when none);
/// a CLI feature such as `napi9` enables the matching `korvid` feature.
fn env_napi_version() -> u32 {
    if env::var_os("CARGO_FEATURE_NAPI10").is_some() {
        10
    } else if env::var_os("CARGO_FEATURE_NAPI9").is_some() {
        9
    } else {
        0
    }
}

/// The highest `napiN` feature on a crate's `korvid` dependency (`0` when the
/// bridge is not enabled).
fn manifest_napi_version(path: &Path) -> u32 {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    };
    for version in [10u32, 9, 8] {
        let needle = format!("\"napi{version}\"");
        if text.lines().any(|line| {
            let code = line.split('#').next().unwrap_or("").trim_start();
            code.starts_with("korvid") && code.contains(&needle)
        }) {
            return version;
        }
    }
    0
}

/// Symbols in the `[napiN]` sections up to and including `active`.
fn read_exports(path: &Path, active: u32) -> Vec<String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => panic!("cannot read {}: {error}", path.display()),
    };
    let mut version = None;
    let mut names = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            let parsed = section
                .strip_prefix("napi")
                .and_then(|version| version.parse::<u32>().ok())
                .unwrap_or_else(|| panic!("unknown Node-API export section `{line}`"));
            version = Some(parsed);
            continue;
        }
        let section = version.unwrap_or_else(|| panic!("Node-API export `{line}` has no [napiN] section"));
        if section <= active {
            names.push(line.to_owned());
        }
    }
    names
}

/// The Node-API version the embedded runners export, read from the runner
/// crate's `korvid` dependency features (`0` when the bridge is not enabled).
fn runner_napi_version(manifest_dir: &Path) -> u32 {
    manifest_napi_version(&manifest_dir.join("..").join("runner").join("Cargo.toml"))
}
