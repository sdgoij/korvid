//! The prebuilt stock runner binary. Production runs read the snapshot
//! appended to itself; `run`/`dev`/`test` pass `KORVID_DISK_CONFIG` and read
//! the project from disk instead (ADR 016). It starts the GPUI application on
//! the Korvid host with [`NullPlugin`], or runs test modules headlessly when
//! `KORVID_TEST` is set.

use std::process::ExitCode;

use korvid::NullPlugin;
use korvid::runner::run_with_plugin;

fn main() -> ExitCode {
    ExitCode::from(run_with_plugin(NullPlugin))
}
