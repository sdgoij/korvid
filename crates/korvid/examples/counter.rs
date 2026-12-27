//! Runs the counter fixture (`examples/counter/src/main.js`) in a real window.
//!
//! `cargo run -p korvid --example counter`

use korvid::runner::{Bundle, RunnerError, run};

fn main() -> Result<(), RunnerError> {
    let bundle =
        Bundle::new("src/main.js").add_source("src/main.js", include_str!("../../../examples/counter/src/main.js"));
    run(bundle)
}
