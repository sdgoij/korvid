//! Korvid: GPUI bindings for the Slag JavaScript engine.
//!
//! The crate owns the Slag host, the built-in `"korvid"` JS module (the
//! prelude), element conversion, event dispatch, the job pump and the runner
//! runtime. The JS API contract is `types/korvid.d.ts` at the repository root.

pub mod adapters;
mod assets;
mod base64;
mod convert;
pub mod dev;
mod dgram;
pub mod disk;
mod dom_editor;
mod dom_host;
mod dom_view;
#[cfg(feature = "dynamic-plugin")]
pub mod dynamic;
mod fs_watch;
mod host;
mod hot;
mod input;
#[cfg(feature = "kit")]
mod kit;
mod measure;
#[cfg(feature = "napi8")]
pub mod napi;
mod native;
mod net;
mod node_modules;
mod options;
mod paths;
mod plugin_bridge;
pub mod prelude_source;
mod process;
mod refresh;
pub mod resolved;
mod signals;
mod sockets;
mod stdin;
mod storage;
mod view;
#[cfg(windows)]
mod win32;
mod workers;

pub mod headless;
pub mod host_builder;
pub mod runner;
pub mod snapshot;
pub mod testing;

/// Re-exported so host crates can name `JsValue`/`FunctionCall`/`JsError`
/// without a second copy of the engine pin.
pub use slag;

pub use disk::DiskConfig;
pub use headless::Headless;
pub use host_builder::{HostBuilder, HostModule, HostPlugin, HostResult, NullPlugin};
/// Mark a host plugin type; see [`HostPlugin`] and `#[korvid::plugin]`.
pub use macros::plugin;
pub use native::{
    NativeAsset, NativeAssetFile, NativeAssetKind, NativeAssets, NativeLibrary, NativeTarget,
    select_addon_for_directory, select_addon_for_package, sha256_hex,
};

/// The highest Node-API version this runner's bridge implements, if enabled.
pub fn napi_version() -> Option<u32> {
    #[cfg(feature = "napi8")]
    {
        napi::supported_version()
    }
    #[cfg(not(feature = "napi8"))]
    {
        None
    }
}
pub use net::{NetError, NetRequest, NetResponse, NetTransport};
pub use prelude_source::prelude_source;
pub use resolved::{ResolvedImports, ResolvedPackageImports};
pub use runner::{
    Bundle, FileKind, FsCapability, Launch, NetCapability, ProcessCapability, RunnerError, SourceFile,
    StorageCapability, fork_child_requested, run, run_bundle, run_default, run_default_with, run_dev_with_plugin,
    run_fork_child_default, run_fork_child_with_plugin, run_host, run_packaged_with_plugin, run_tests_default,
    run_tests_default_with, test_mode_requested,
};
pub use testing::{TestReport, TestResult};
