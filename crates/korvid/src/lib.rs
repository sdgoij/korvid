//! Korvid: GPUI bindings for the Slag JavaScript engine.
//!
//! The crate owns the Slag host, the built-in `"korvid"` JS module (the
//! prelude), element conversion, event dispatch, the job pump and the runner
//! runtime. The JS API contract is `types/korvid.d.ts` at the repository root.

mod assets;
mod base64;
mod convert;
mod host;
mod options;
mod paths;
mod view;

pub mod headless;
pub mod runner;
pub mod snapshot;

pub use headless::Headless;
pub use runner::{Bundle, FileKind, FsCapability, RunnerError, SourceFile, run};
