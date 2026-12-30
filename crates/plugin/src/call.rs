//! The safe plugin-side views over the raw call and launch frames.
//!
//! Audited FFI boundary (ADR 024): raw-frame reads are confined here with
//! `SAFETY:` notes; public methods are safe.
#![allow(unsafe_code)]

use std::ffi::c_void;

use crate::ffi::{
    ABI_VERSION, AbiBytes, AbiString, HostOps, KIND_STRING, LaunchOps, NativeAssetOps, RawCall, RawLaunchContext,
};

/// An opaque JavaScript value owned by the host call scope. Only the host ops
/// that produced it can interpret it; it must be returned before the call
/// returns.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginValue(u64);

impl PluginValue {
    pub fn bits(self) -> u64 {
        self.0
    }

    pub fn from_bits(bits: u64) -> Self {
        Self(bits)
    }
}

fn value_string(ops: &HostOps, text: &str) -> PluginValue {
    PluginValue((ops.value_string)(text.as_ptr(), text.len()))
}

fn value_number(ops: &HostOps, value: f64) -> PluginValue {
    PluginValue((ops.value_number)(value))
}

fn value_boolean(ops: &HostOps, value: bool) -> PluginValue {
    PluginValue((ops.value_boolean)(value))
}

fn value_null(ops: &HostOps) -> PluginValue {
    PluginValue((ops.value_null)())
}

fn value_undefined(ops: &HostOps) -> PluginValue {
    PluginValue((ops.value_undefined)())
}

fn boolean_of(ops: &HostOps, value: PluginValue) -> Option<bool> {
    let mut out = false;
    if (ops.value_as_boolean)(value.0, &mut out) {
        Some(out)
    } else {
        None
    }
}

fn number_of(ops: &HostOps, value: PluginValue) -> Option<f64> {
    let mut out = 0.0;
    if (ops.value_as_number)(value.0, &mut out) {
        Some(out)
    } else {
        None
    }
}

fn string_of(ops: &HostOps, value: PluginValue) -> Option<String> {
    if (ops.value_kind)(value.0) == KIND_STRING {
        Some((ops.value_as_string)(value.0).into_string())
    } else {
        None
    }
}

fn type_name_of(ops: &HostOps, value: PluginValue) -> String {
    (ops.value_type_name)(value.0).into_string()
}

fn value_kind(ops: &HostOps, value: PluginValue) -> u32 {
    (ops.value_kind)(value.0)
}

/// One invocation of a native host function registered by a dynamic plugin.
pub struct PluginCall<'a> {
    ops: &'a HostOps,
    this: PluginValue,
    args: &'a [u64],
}

impl<'a> PluginCall<'a> {
    pub(crate) fn new(ops: &'a HostOps, this: u64, args: &'a [u64]) -> Self {
        Self {
            ops,
            this: PluginValue(this),
            args,
        }
    }

    /// The `this` value of the call.
    pub fn this(&self) -> PluginValue {
        self.this
    }

    /// The number of arguments.
    pub fn length(&self) -> usize {
        self.args.len()
    }

    /// The argument at `index`, if present.
    pub fn arg(&self, index: usize) -> Option<PluginValue> {
        self.args.get(index).copied().map(PluginValue)
    }

    /// All arguments as values.
    pub fn args(&self) -> Vec<PluginValue> {
        self.args.iter().copied().map(PluginValue).collect()
    }

    pub fn value_undefined(&self) -> PluginValue {
        value_undefined(self.ops)
    }

    pub fn value_null(&self) -> PluginValue {
        value_null(self.ops)
    }

    pub fn value_boolean(&self, value: bool) -> PluginValue {
        value_boolean(self.ops, value)
    }

    pub fn value_number(&self, value: f64) -> PluginValue {
        value_number(self.ops, value)
    }

    pub fn value_string(&self, text: &str) -> PluginValue {
        value_string(self.ops, text)
    }

    pub fn kind_of(&self, value: PluginValue) -> u32 {
        value_kind(self.ops, value)
    }

    pub fn boolean_of(&self, value: PluginValue) -> Option<bool> {
        boolean_of(self.ops, value)
    }

    pub fn number_of(&self, value: PluginValue) -> Option<f64> {
        number_of(self.ops, value)
    }

    pub fn string_of(&self, value: PluginValue) -> Option<String> {
        string_of(self.ops, value)
    }

    pub fn type_name_of(&self, value: PluginValue) -> String {
        type_name_of(self.ops, value)
    }
}

/// The kind of an admitted native asset (ADR 027).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginNativeAssetKind {
    NodeAddon,
    DynamicLibrary,
    Executable,
    Data,
    Wasm,
}

impl PluginNativeAssetKind {
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            1 => Some(Self::NodeAddon),
            2 => Some(Self::DynamicLibrary),
            3 => Some(Self::Executable),
            4 => Some(Self::Data),
            5 => Some(Self::Wasm),
            _ => None,
        }
    }

    pub fn code(self) -> u32 {
        match self {
            Self::NodeAddon => 1,
            Self::DynamicLibrary => 2,
            Self::Executable => 3,
            Self::Data => 4,
            Self::Wasm => 5,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::NodeAddon => "node-addon",
            Self::DynamicLibrary => "dynamic-library",
            Self::Executable => "executable",
            Self::Data => "data",
            Self::Wasm => "wasm",
        }
    }
}

/// One admitted native asset reported by [`PluginNativeAssets::list`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAssetInfo {
    pub kind: PluginNativeAssetKind,
    pub package: String,
    pub path: String,
}

/// The host's admitted native assets during an `on_native_assets` hook. The
/// handle is only valid for the hook call; materialize or read what the plugin
/// needs before returning.
pub struct PluginNativeAssets<'a> {
    handle: *mut c_void,
    ops: &'a NativeAssetOps,
}

impl<'a> PluginNativeAssets<'a> {
    pub(crate) fn new(handle: *mut c_void, ops: &'a NativeAssetOps) -> Result<Self, String> {
        if handle.is_null() || ops.version != ABI_VERSION {
            return Err("native assets hook received an invalid handle or ops version".to_owned());
        }
        Ok(Self { handle, ops })
    }

    /// Every admitted asset (kind, package key and virtual path).
    pub fn list(&self) -> Result<Vec<NativeAssetInfo>, String> {
        let text = (self.ops.list)(self.handle).into_string();
        let mut entries = Vec::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let mut parts = line.splitn(3, '\t');
            let kind = parts
                .next()
                .and_then(|code| code.parse::<u32>().ok())
                .and_then(PluginNativeAssetKind::from_code)
                .ok_or_else(|| format!("native assets list entry has an invalid kind: `{line}`"))?;
            let package = parts
                .next()
                .ok_or_else(|| format!("native assets list entry has no package: `{line}`"))?
                .to_owned();
            let path = parts
                .next()
                .ok_or_else(|| format!("native assets list entry has no path: `{line}`"))?
                .to_owned();
            entries.push(NativeAssetInfo { kind, package, path });
        }
        Ok(entries)
    }

    /// Read the verified bytes of an admitted asset, or `None` when missing.
    pub fn read(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let mut out = AbiBytes::EMPTY;
        let status = (self.ops.read)(self.handle, path.as_ptr(), path.len(), &mut out);
        status.into_result()?;
        Ok(if out.is_null() { None } else { Some(out.into_vec()) })
    }

    /// Materialize an admitted asset into the private cache, preserving sibling
    /// package assets, and return its absolute path.
    pub fn materialize(&self, path: &str) -> Result<Option<String>, String> {
        let mut out = AbiString::EMPTY;
        let status = (self.ops.materialize)(self.handle, path.as_ptr(), path.len(), &mut out);
        status.into_result()?;
        let empty = out.is_null();
        let text = out.into_string();
        Ok(if empty { None } else { Some(text) })
    }
}

/// The context a launch hook receives: value construction plus the ability to
/// set globals on the Slag context after the prelude loads.
pub struct PluginContext<'a> {
    ops: &'a HostOps,
    launch_ops: &'a LaunchOps,
    host: *mut c_void,
}

impl<'a> PluginContext<'a> {
    pub(crate) fn new(ops: &'a HostOps, launch_ops: &'a LaunchOps, host: *mut c_void) -> Self {
        Self { ops, launch_ops, host }
    }

    pub fn value_undefined(&self) -> PluginValue {
        value_undefined(self.ops)
    }

    pub fn value_null(&self) -> PluginValue {
        value_null(self.ops)
    }

    pub fn value_boolean(&self, value: bool) -> PluginValue {
        value_boolean(self.ops, value)
    }

    pub fn value_number(&self, value: f64) -> PluginValue {
        value_number(self.ops, value)
    }

    pub fn value_string(&self, text: &str) -> PluginValue {
        value_string(self.ops, text)
    }

    pub fn boolean_of(&self, value: PluginValue) -> Option<bool> {
        boolean_of(self.ops, value)
    }

    pub fn number_of(&self, value: PluginValue) -> Option<f64> {
        number_of(self.ops, value)
    }

    pub fn string_of(&self, value: PluginValue) -> Option<String> {
        string_of(self.ops, value)
    }

    /// Set a global on the Slag context. The value must have been constructed
    /// through this context.
    pub fn set_global(&mut self, name: &str, value: PluginValue) -> Result<(), String> {
        (self.launch_ops.set_global)(self.host, name.as_ptr(), name.len(), value.bits()).into_result()
    }
}

/// Read a raw call frame in the plugin-side trampoline.
pub(crate) fn raw_call_parts<'a>(call: *const RawCall) -> Option<(&'a HostOps, u64, &'a [u64])> {
    if call.is_null() {
        return None;
    }
    // SAFETY: the host promises a valid call frame for the duration of the
    // callback; the caller checked non-null.
    let call = unsafe { &*call };
    if call.ops.is_null() {
        return None;
    }
    // SAFETY: the host promises a valid static ops table for the callback.
    let ops = unsafe { &*call.ops };
    let args = if call.argc == 0 || call.args.is_null() {
        &[][..]
    } else {
        // SAFETY: the host promises `argc` values behind `args` for the
        // duration of the callback.
        unsafe { std::slice::from_raw_parts(call.args, call.argc) }
    };
    Some((ops, call.this, args))
}

/// Read a raw launch frame in the plugin-side trampoline.
pub(crate) fn launch_parts<'a>(raw: *const RawLaunchContext) -> Option<(&'a HostOps, &'a LaunchOps, *mut c_void)> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: the host promises a valid frame for the duration of the launch
    // callback; the caller checked non-null.
    let raw = unsafe { &*raw };
    if raw.ops.is_null() || raw.launch_ops.is_null() {
        return None;
    }
    // SAFETY: non-null tables are valid static host tables for the callback.
    unsafe { Some((&*raw.ops, &*raw.launch_ops, raw.host)) }
}
