//! The prebuilt runner binary. It reads the snapshot appended to itself (or
//! the snapshot file named by `KORVID_PAYLOAD_FILE` for dev runs) and starts
//! the GPUI application on the Korvid host.

use std::process::ExitCode;

use korvid::runner::run_default;

fn main() -> ExitCode {
    match run_default() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("korvid runner: {error}");
            ExitCode::FAILURE
        }
    }
}
