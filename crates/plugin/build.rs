//! Captures the toolchain identity used by the dynamic-plugin fingerprint
//! (ADR 024). The host and the plugin compile this crate with the same
//! toolchain and target, so equal metadata means the C-ABI boundary matches.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = std::env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned());
    println!("cargo:rustc-env=KORVID_PLUGIN_TARGET={target}");

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let version = match Command::new(rustc).arg("-V").output() {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout).trim().to_owned(),
        Ok(output) => {
            println!(
                "cargo:warning=cannot read the rustc version (rustc -V exited with {}); using `unknown`",
                output.status
            );
            "unknown".to_owned()
        }
        Err(error) => {
            println!("cargo:warning=cannot start rustc to read its version: {error}; using `unknown`");
            "unknown".to_owned()
        }
    };
    println!("cargo:rustc-env=KORVID_PLUGIN_RUSTC={version}");
}
