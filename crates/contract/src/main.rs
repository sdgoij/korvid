//! Generate or check `types/korvid.d.ts` from the Rust contract schema.

use std::path::PathBuf;
use std::process::ExitCode;

fn target_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("types")
        .join("korvid.d.ts")
}

fn main() -> ExitCode {
    let check = std::env::args().skip(1).any(|argument| argument == "--check");
    let generated = contract::generate(&contract::korvid::CONTRACT);
    let path = target_path();
    if check {
        let current = match std::fs::read_to_string(&path) {
            Ok(current) => current,
            Err(error) => {
                eprintln!("cannot read `{}`: {error}", path.display());
                return ExitCode::from(1);
            }
        };
        if current != generated {
            eprintln!(
                "`types/korvid.d.ts` is out of date; run `just types-fix` (from `crates/contract/src/korvid.rs`)"
            );
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    if let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        eprintln!("cannot create `{}`: {error}", parent.display());
        return ExitCode::from(1);
    }
    if let Err(error) = std::fs::write(&path, generated) {
        eprintln!("cannot write `{}`: {error}", path.display());
        return ExitCode::from(1);
    }
    println!("wrote {}", path.display());
    ExitCode::SUCCESS
}
