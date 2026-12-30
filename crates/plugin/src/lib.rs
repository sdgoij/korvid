//! The dynamic-plugin ABI for Korvid dev sessions (ADR 024).
//!
//! A plugin crate compiled as a `cdylib` for `korvid dev --dynamic-plugin`
//! depends on this crate instead of the host `korvid` crate. The crate is tiny
//! (std only): it defines the `#[repr(C)]` tables and trampolines the host and
//! plugin share, while values stay opaque guest words built and inspected
//! through host-owned operations. No GPUI, Slag or `korvid` runtime is linked
//! into the plugin dylib.

mod builder;
mod call;
mod ffi;
mod metadata;

pub use builder::{Plugin, PluginHost, PluginModule, register_plugin, register_plugin_ref};
pub use call::{NativeAssetInfo, PluginCall, PluginContext, PluginNativeAssetKind, PluginNativeAssets, PluginValue};
pub use ffi::{
    ABI_VERSION, AbiBytes, AbiStatus, AbiString, Callback, CallbackFn, HostOps, KIND_BOOLEAN, KIND_NULL, KIND_NUMBER,
    KIND_OBJECT, KIND_OTHER, KIND_STRING, KIND_UNDEFINED, LaunchCallback, LaunchCallbackFn, LaunchOps,
    ModuleBeginResult, NativeAssetOps, NativeAssetsCallback, NativeAssetsCallbackFn, PluginMetadata, RawCall,
    RawLaunchContext, RawResult, RegisterTable, UserdataDropFn,
};
pub use metadata::{Fingerprint, PLUGIN_API_VERSION, RUSTC_VERSION, TARGET_TRIPLE, host_fingerprint, metadata_pointer};
