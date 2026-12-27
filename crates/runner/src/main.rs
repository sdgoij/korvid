//! The prebuilt runner binary. It reads the snapshot appended to itself (or
//! the snapshot file named by `KORVID_PAYLOAD_FILE` for dev runs) and starts
//! the GPUI application on the Korvid host. When `KORVID_TEST` is set by
//! `korvid test` it runs the snapshot's test modules headlessly instead.

use std::process::ExitCode;

use korvid::HostBuilder;
use korvid::runner::run_host;

fn main() -> ExitCode {
    ExitCode::from(run_host(HostBuilder::new()))
}
