//! Export the enabled Node-API symbol surface from the runner executable on
//! Unix targets (ADR 027). On Windows the `korvid` crate emits `.drectve`
//! export directives; Linux and macOS need linker flags on the final
//! executable.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let target = env::var("TARGET").unwrap_or_default();
    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(error) => panic!("CARGO_MANIFEST_DIR is not set: {error}"),
    };
    let exports_path = manifest_dir.join("..").join("korvid").join("napi_exports.txt");
    println!("cargo:rerun-if-changed={}", exports_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    if target.contains("windows") {
        return;
    }
    let active = env_napi_version().max(manifest_napi_version(&manifest_dir.join("Cargo.toml")));
    let names = read_exports(&exports_path, active);
    if names.is_empty() {
        return;
    }
    let out_dir = match env::var_os("OUT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => panic!("OUT_DIR is not set"),
    };
    if target.contains("apple") {
        let list_path = out_dir.join("napi_exports_list");
        let mut list = String::new();
        for name in &names {
            list.push('_');
            list.push_str(name);
            list.push('\n');
        }
        if let Err(error) = fs::write(&list_path, list) {
            panic!("cannot write exported symbol list: {error}");
        }
        println!(
            "cargo:rustc-link-arg=-Wl,-exported_symbols_list,{}",
            list_path.display()
        );
    } else if target.contains("linux") || target.contains("freebsd") {
        println!("cargo:rustc-link-arg=-Wl,--export-dynamic");
    }
}

/// The highest `napiN` feature enabled on the runner crate itself (`0` when
/// none); a runner feature such as `napi9` enables the matching `korvid`
/// feature.
fn env_napi_version() -> u32 {
    if env::var_os("CARGO_FEATURE_NAPI10").is_some() {
        10
    } else if env::var_os("CARGO_FEATURE_NAPI9").is_some() {
        9
    } else {
        0
    }
}

/// The highest `napiN` feature on the runner's `korvid` dependency (`0` when
/// the bridge is not enabled).
fn manifest_napi_version(path: &Path) -> u32 {
    let text = match fs::read_to_string(path) {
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
    let text = match fs::read_to_string(path) {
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
