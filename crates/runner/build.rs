//! Export the Node-API 8 symbol surface from the runner executable on Unix
//! targets (ADR 027). On Windows the `korvid` crate emits `.drectve` export
//! directives; Linux and macOS need linker flags on the final executable.

use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let target = env::var("TARGET").unwrap_or_default();
    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(error) => panic!("CARGO_MANIFEST_DIR is not set: {error}"),
    };
    let exports_path = manifest_dir.join("..").join("korvid").join("napi_exports.txt");
    println!("cargo:rerun-if-changed={}", exports_path.display());
    println!("cargo:rerun-if-changed=build.rs");
    if target.contains("windows") {
        return;
    }
    let out_dir = match env::var_os("OUT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => panic!("OUT_DIR is not set"),
    };
    let text = match fs::read_to_string(&exports_path) {
        Ok(text) => text,
        Err(error) => panic!("cannot read {}: {error}", exports_path.display()),
    };
    let names: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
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
