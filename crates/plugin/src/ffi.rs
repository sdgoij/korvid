//! The narrow `extern "C"` ABI shared by a dev plugin cdylib and the Korvid
//! host (ADR 024).
//!
//! Audited FFI boundary: `unsafe` is confined to this crate's pointer/string
//! marshalling with a `SAFETY:` note at each site.
#![allow(unsafe_code)]
//!
//! The plugin never links GPUI, Slag or the host `korvid` crate. Values cross
//! as opaque `u64` words (Slag's `JsValue::to_bits`/`from_bits`) and are
//! constructed or inspected through the host-owned [`HostOps`] table. Every
//! string that crosses the boundary carries its own free function so memory is
//! released by the side that allocated it.
//!
//! Ownership rule for registration: a [`Callback`] passed to a [`RegisterTable`]
//! operation is owned by the host from that call onward. If the operation
//! fails, the host invokes `drop_userdata`; the plugin must not free it again.

use std::ffi::c_void;

/// The plugin ABI version. Bump when any `#[repr(C)]` layout or operation
/// signature in this module changes incompatibly.
pub const ABI_VERSION: u32 = 2;

/// Value kind tags returned by [`HostOps::value_kind`].
pub const KIND_UNDEFINED: u32 = 0;
pub const KIND_NULL: u32 = 1;
pub const KIND_BOOLEAN: u32 = 2;
pub const KIND_NUMBER: u32 = 3;
pub const KIND_STRING: u32 = 4;
pub const KIND_OBJECT: u32 = 5;
pub const KIND_OTHER: u32 = 6;

/// A borrowed or owned UTF-8 byte slice crossing the ABI.
///
/// `ptr == null` means an empty/missing string. `free` is `Some` only for
/// allocations that the receiving side must release; static metadata strings
/// carry `None`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AbiString {
    pub ptr: *const u8,
    pub len: usize,
    pub free: Option<unsafe extern "C" fn(*const u8, usize)>,
}

impl AbiString {
    /// An empty string with no allocation.
    pub const EMPTY: Self = Self {
        ptr: std::ptr::null(),
        len: 0,
        free: None,
    };

    /// Copy `text` into a heap allocation the receiving side must free.
    pub fn from_text(text: &str) -> Self {
        if text.is_empty() {
            return Self::EMPTY;
        }
        let bytes: Box<[u8]> = text.as_bytes().to_vec().into_boxed_slice();
        let len = bytes.len();
        let ptr = Box::into_raw(bytes) as *const u8;
        Self {
            ptr,
            len,
            free: Some(free_bytes),
        }
    }

    /// A static string valid for the lifetime of the library (metadata).
    pub fn from_static(text: &'static str) -> Self {
        if text.is_empty() {
            return Self::EMPTY;
        }
        Self {
            ptr: text.as_ptr(),
            len: text.len(),
            free: None,
        }
    }

    /// Whether this is the empty/null representation.
    pub fn is_null(&self) -> bool {
        self.ptr.is_null()
    }

    /// Copy the bytes into an owned `String` without freeing the allocation.
    pub fn copy_string(&self) -> String {
        if self.ptr.is_null() || self.len == 0 {
            return String::new();
        }
        // SAFETY: the originating side guarantees `ptr`/`len` describe an
        // initialized byte slice that stays valid for this call.
        let bytes = unsafe { std::slice::from_raw_parts(self.ptr, self.len) };
        String::from_utf8_lossy(bytes).into_owned()
    }

    /// Copy into a `String` and release the allocation, if any.
    pub fn into_string(self) -> String {
        let text = self.copy_string();
        if let Some(free) = self.free
            && !self.ptr.is_null()
        {
            // SAFETY: `free` is the paired destructor for this allocation and
            // is called exactly once on this consuming path.
            unsafe { free(self.ptr, self.len) };
        }
        text
    }
}

unsafe extern "C" fn free_bytes(ptr: *const u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: `ptr`/`len` came from `Box::into_raw(Box<[u8]>)` in `from_str`.
    unsafe {
        let raw = std::ptr::slice_from_raw_parts_mut(ptr as *mut u8, len);
        drop(Box::from_raw(raw));
    }
}

/// A borrowed or owned byte buffer crossing the ABI. Ownership rules match
/// [`AbiString`]: `free` is `Some` for allocations the receiving side must
/// release.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AbiBytes {
    pub ptr: *const u8,
    pub len: usize,
    pub free: Option<unsafe extern "C" fn(*const u8, usize)>,
}

impl AbiBytes {
    /// An empty buffer with no allocation.
    pub const EMPTY: Self = Self {
        ptr: std::ptr::null(),
        len: 0,
        free: None,
    };

    /// Copy `bytes` into a heap allocation the receiving side must free.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return Self::EMPTY;
        }
        let boxed: Box<[u8]> = bytes.to_vec().into_boxed_slice();
        let len = boxed.len();
        let ptr = Box::into_raw(boxed) as *const u8;
        Self {
            ptr,
            len,
            free: Some(free_bytes),
        }
    }

    /// Whether this is the empty representation.
    pub fn is_null(&self) -> bool {
        self.ptr.is_null() || self.len == 0
    }

    /// Copy into an owned `Vec` and release the allocation, if any.
    pub fn into_vec(self) -> Vec<u8> {
        if self.is_null() {
            return Vec::new();
        }
        // SAFETY: the originating side guarantees `ptr`/`len` describe an
        // initialized byte slice that stays valid for this call.
        let bytes = unsafe { std::slice::from_raw_parts(self.ptr, self.len) }.to_vec();
        if let Some(free) = self.free {
            // SAFETY: `free` is the paired destructor for this allocation and
            // is called exactly once on this consuming path.
            unsafe { free(self.ptr, self.len) };
        }
        bytes
    }
}

/// The result of a registration/launch operation: `error.ptr == null` means
/// success; otherwise the error message is owned by the caller.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct AbiStatus {
    pub error: AbiString,
}

impl AbiStatus {
    pub const OK: Self = Self {
        error: AbiString::EMPTY,
    };

    pub fn from_result(result: Result<(), String>) -> Self {
        match result {
            Ok(()) => Self::OK,
            Err(message) => {
                let message = if message.is_empty() {
                    "plugin error".to_owned()
                } else {
                    message
                };
                Self {
                    error: AbiString::from_text(&message),
                }
            }
        }
    }

    pub fn is_ok(&self) -> bool {
        self.error.ptr.is_null()
    }

    pub fn into_result(self) -> Result<(), String> {
        if self.is_ok() {
            Ok(())
        } else {
            Err(self.error.into_string())
        }
    }
}

/// Host-owned operations for value construction and inspection. The host
/// compiles the same layout into the process and exposes one static instance.
#[repr(C)]
pub struct HostOps {
    pub version: u32,
    pub value_undefined: extern "C" fn() -> u64,
    pub value_null: extern "C" fn() -> u64,
    pub value_boolean: extern "C" fn(bool) -> u64,
    pub value_number: extern "C" fn(f64) -> u64,
    pub value_string: extern "C" fn(*const u8, usize) -> u64,
    pub value_kind: extern "C" fn(u64) -> u32,
    pub value_as_boolean: extern "C" fn(u64, *mut bool) -> bool,
    pub value_as_number: extern "C" fn(u64, *mut f64) -> bool,
    pub value_as_string: extern "C" fn(u64) -> AbiString,
    pub value_type_name: extern "C" fn(u64) -> AbiString,
}

/// The call frame a host function callback receives.
#[repr(C)]
pub struct RawCall {
    pub ops: *const HostOps,
    pub this: u64,
    pub args: *const u64,
    pub argc: usize,
}

/// What a host function callback returns: a value or an error message.
#[repr(C)]
pub struct RawResult {
    pub value: u64,
    pub error: AbiString,
}

pub type CallbackFn = unsafe extern "C" fn(*mut c_void, *const RawCall) -> RawResult;
pub type UserdataDropFn = unsafe extern "C" fn(*mut c_void);

/// A registered host function: C-ABI trampoline plus plugin-owned state.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Callback {
    pub function: CallbackFn,
    pub userdata: *mut c_void,
    pub drop_userdata: Option<UserdataDropFn>,
}

/// Host-owned operations available to a launch hook.
#[repr(C)]
pub struct LaunchOps {
    pub version: u32,
    pub set_global: extern "C" fn(*mut c_void, *const u8, usize, u64) -> AbiStatus,
}

/// The context a launch hook receives after the prelude runs.
#[repr(C)]
pub struct RawLaunchContext {
    pub ops: *const HostOps,
    pub launch_ops: *const LaunchOps,
    pub host: *mut c_void,
}

pub type LaunchCallbackFn = unsafe extern "C" fn(*mut c_void, *const RawLaunchContext) -> AbiStatus;

/// A registered launch hook; same ownership rule as [`Callback`].
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LaunchCallback {
    pub function: LaunchCallbackFn,
    pub userdata: *mut c_void,
    pub drop_userdata: Option<UserdataDropFn>,
}

/// The result of opening a module registration.
#[repr(C)]
pub struct ModuleBeginResult {
    pub module_id: u64,
    pub status: AbiStatus,
}

/// Host-owned operations for the bundle's admitted native assets (ADR 027).
/// The handle is valid only for the duration of the `on_native_assets` hook.
#[repr(C)]
pub struct NativeAssetOps {
    pub version: u32,
    /// Returns newline-delimited `kind<TAB>package<TAB>path` entries; kind is
    /// the numeric `NativeAssetKind` code (1 node-addon, 2 dynamic-library,
    /// 3 executable, 4 data, 5 wasm). The returned string is caller-freed.
    pub list: extern "C" fn(*mut c_void) -> AbiString,
    /// Reads an admitted asset's bytes; `out` is set to EMPTY when `path` is
    /// not in the bundle or the non-empty buffer on success.
    pub read: extern "C" fn(*mut c_void, *const u8, usize, *mut AbiBytes) -> AbiStatus,
    /// Materializes an admitted asset into the private cache and returns its
    /// absolute path, or EMPTY when `path` is not in the bundle.
    pub materialize: extern "C" fn(*mut c_void, *const u8, usize, *mut AbiString) -> AbiStatus,
}

pub type NativeAssetsCallbackFn = unsafe extern "C" fn(*mut c_void, *mut c_void, *const NativeAssetOps) -> AbiStatus;

/// A registered native-assets hook; same ownership rule as [`Callback`].
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeAssetsCallback {
    pub function: NativeAssetsCallbackFn,
    pub userdata: *mut c_void,
    pub drop_userdata: Option<UserdataDropFn>,
}

/// Host-owned operations the plugin calls to install its surface.
#[repr(C)]
pub struct RegisterTable {
    pub version: u32,
    pub register_fn: extern "C" fn(*mut c_void, *const u8, usize, u32, Callback) -> AbiStatus,
    pub module_begin: extern "C" fn(*mut c_void, *const u8, usize) -> ModuleBeginResult,
    pub module_export_fn: extern "C" fn(*mut c_void, u64, *const u8, usize, u32, Callback) -> AbiStatus,
    pub module_commit: extern "C" fn(*mut c_void, u64) -> AbiStatus,
    pub module_abort: extern "C" fn(*mut c_void, u64),
    pub on_launch: extern "C" fn(*mut c_void, LaunchCallback) -> AbiStatus,
    pub on_native_assets: extern "C" fn(*mut c_void, NativeAssetsCallback) -> AbiStatus,
}

/// The metadata a plugin dylib exports for the host fingerprint check.
#[repr(C)]
pub struct PluginMetadata {
    pub abi_version: u32,
    pub target: AbiString,
    pub rustc: AbiString,
    pub plugin_api_version: AbiString,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_string_round_trips_and_frees_its_allocation() {
        let text = AbiString::from_text("hello \u{00e9}");
        assert!(!text.is_null());
        let copied = text.copy_string();
        assert_eq!(copied, "hello \u{00e9}");
        assert_eq!(text.into_string(), "hello \u{00e9}");
    }

    #[test]
    fn empty_abi_strings_are_null_and_safe_to_consume() {
        assert!(AbiString::EMPTY.is_null());
        assert_eq!(AbiString::EMPTY.into_string(), "");
        assert!(AbiString::from_text("").is_null());
        assert_eq!(AbiString::from_text("static").copy_string(), "static");
    }

    #[test]
    fn statuses_convert_to_and_from_results() {
        assert!(AbiStatus::OK.is_ok());
        assert_eq!(AbiStatus::OK.into_result(), Ok(()));
        let failed = AbiStatus::from_result(Err("broken".to_owned()));
        assert!(!failed.is_ok());
        assert_eq!(failed.into_result(), Err("broken".to_owned()));
    }
}
