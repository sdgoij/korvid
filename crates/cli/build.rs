//! Embed the prebuilt runner binaries found in `KORVID_RUNNERS_DIR`.
//!
//! Release builds point `KORVID_RUNNERS_DIR` at the runner artifacts, one file
//! per target named `<triple>` or `<triple>.exe` (ADR 005). Without the variable
//! the table is empty: `check`, `init`, `doctor` and `clean` still work and
//! basic builds report the missing target runner.

use std::env;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-env-changed=KORVID_RUNNERS_DIR");
    println!("cargo:rerun-if-changed=build.rs");
    let host = env::var("TARGET").unwrap_or_default();
    println!("cargo:rustc-env=KORVID_HOST_TARGET={host}");

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    if let Some(dir) = env::var_os("KORVID_RUNNERS_DIR").filter(|dir| !dir.is_empty()) {
        let dir = PathBuf::from(dir);
        println!("cargo:rerun-if-changed={}", dir.display());
        let reader = match std::fs::read_dir(&dir) {
            Ok(reader) => reader,
            Err(error) => panic!("KORVID_RUNNERS_DIR `{}` cannot be read: {error}", dir.display()),
        };
        for entry in reader {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => panic!("cannot list KORVID_RUNNERS_DIR `{}`: {error}", dir.display()),
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let target = name.strip_suffix(".exe").unwrap_or(&name).to_owned();
            if target.is_empty() || target.starts_with('.') {
                continue;
            }
            println!("cargo:rerun-if-changed={}", path.display());
            if entries.iter().any(|(existing, _)| *existing == target) {
                panic!(
                    "KORVID_RUNNERS_DIR `{}` has more than one runner for target `{target}`",
                    dir.display()
                );
            }
            entries.push((target, path));
        }
        entries.sort_by(|left, right| left.0.cmp(&right.0));
    }

    let mut table = String::from("pub(crate) static RUNNERS: &[(&str, &[u8])] = &[\n");
    for (target, path) in &entries {
        let absolute = path.canonicalize().unwrap_or_else(|_| path.clone());
        table.push_str(&format!(
            "    ({target:?}, include_bytes!({:?})),\n",
            absolute.display().to_string()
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
