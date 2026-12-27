//! Runs the assets fixture (`examples/assets`) in a real window.
//!
//! `cargo run -p korvid --example assets`

use korvid::runner::{Bundle, FileKind, RunnerError, run};

fn main() -> Result<(), RunnerError> {
    let bundle = Bundle::new("src/main.js")
        .add_source("src/main.js", include_str!("../../../examples/assets/src/main.js"))
        .add_file(
            "assets/logo.png",
            FileKind::Bytes,
            include_bytes!("../../../examples/assets/assets/logo.png").to_vec(),
        )
        .add_file(
            "assets/icon.svg",
            FileKind::Text,
            include_str!("../../../examples/assets/assets/icon.svg")
                .as_bytes()
                .to_vec(),
        )
        .add_file(
            "assets/message.txt",
            FileKind::Text,
            include_str!("../../../examples/assets/assets/message.txt")
                .as_bytes()
                .to_vec(),
        );
    run(bundle)
}
