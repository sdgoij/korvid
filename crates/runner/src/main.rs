//! The packaged stock runner binary: the base executable of `korvid build`
//! output (ADR 005/023). It only runs the snapshot appended to itself; dev and
//! test modes live in the CLI process (`korvid::dev`) and in the generated
//! `host-dev` plugin host.

use std::process::ExitCode;

use korvid::NullPlugin;
use korvid::runner::run_packaged_with_plugin;

fn main() -> ExitCode {
    ExitCode::from(run_packaged_with_plugin(NullPlugin))
}
