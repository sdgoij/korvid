//! The prebuilt stock runner binary. It reads the snapshot appended to itself
//! (or the snapshot file named by `KORVID_PAYLOAD_FILE` for dev runs) and
//! starts the GPUI application on the Korvid host with [`NullPlugin`]. When
//! `KORVID_TEST` is set by `korvid test` it runs the snapshot's test modules
//! headlessly instead.

use std::process::ExitCode;

use korvid::NullPlugin;
use korvid::runner::run_with_plugin;

fn main() -> ExitCode {
    ExitCode::from(run_with_plugin(NullPlugin))
}
