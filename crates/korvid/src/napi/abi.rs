//! Node-API C ABI types and constants (Node 20 / Node-API 8).

#![allow(dead_code)]
#![allow(unsafe_code)]

use std::ffi::{c_char, c_void};

pub(crate) type NapiEnvPtr = *mut c_void;
pub(crate) type NapiValue = *mut c_void;
pub(crate) type NapiRef = *mut c_void;
pub(crate) type NapiHandleScope = *mut c_void;
pub(crate) type NapiEscapableHandleScope = *mut c_void;
pub(crate) type NapiCallbackInfo = *mut c_void;
pub(crate) type NapiDeferred = *mut c_void;

pub(crate) type NapiStatus = i32;

pub(crate) const NAPI_OK: NapiStatus = 0;
pub(crate) const NAPI_INVALID_ARG: NapiStatus = 1;
pub(crate) const NAPI_OBJECT_EXPECTED: NapiStatus = 2;
pub(crate) const NAPI_STRING_EXPECTED: NapiStatus = 3;
pub(crate) const NAPI_NAME_EXPECTED: NapiStatus = 4;
pub(crate) const NAPI_FUNCTION_EXPECTED: NapiStatus = 5;
pub(crate) const NAPI_NUMBER_EXPECTED: NapiStatus = 6;
pub(crate) const NAPI_BOOLEAN_EXPECTED: NapiStatus = 7;
pub(crate) const NAPI_ARRAY_EXPECTED: NapiStatus = 8;
pub(crate) const NAPI_GENERIC_FAILURE: NapiStatus = 9;
pub(crate) const NAPI_PENDING_EXCEPTION: NapiStatus = 10;
pub(crate) const NAPI_CANCELLED: NapiStatus = 11;
pub(crate) const NAPI_ESCAPE_CALLED_TWICE: NapiStatus = 12;
pub(crate) const NAPI_HANDLE_SCOPE_MISMATCH: NapiStatus = 13;
pub(crate) const NAPI_CALLBACK_SCOPE_MISMATCH: NapiStatus = 14;
pub(crate) const NAPI_QUEUE_FULL: NapiStatus = 15;
pub(crate) const NAPI_CLOSING: NapiStatus = 16;
pub(crate) const NAPI_BIGINT_EXPECTED: NapiStatus = 17;
pub(crate) const NAPI_DATE_EXPECTED: NapiStatus = 18;
pub(crate) const NAPI_ARRAYBUFFER_EXPECTED: NapiStatus = 19;
pub(crate) const NAPI_DETACHABLE_ARRAYBUFFER_EXPECTED: NapiStatus = 20;
pub(crate) const NAPI_NO_EXTERNAL_BUFFERS_ALLOWED: NapiStatus = 22;

pub(crate) const NAPI_UNDEFINED: i32 = 0;
pub(crate) const NAPI_NULL: i32 = 1;
pub(crate) const NAPI_BOOLEAN: i32 = 2;
pub(crate) const NAPI_NUMBER: i32 = 3;
pub(crate) const NAPI_STRING: i32 = 4;
pub(crate) const NAPI_SYMBOL: i32 = 5;
pub(crate) const NAPI_OBJECT: i32 = 6;
pub(crate) const NAPI_FUNCTION: i32 = 7;
pub(crate) const NAPI_EXTERNAL: i32 = 8;
pub(crate) const NAPI_BIGINT: i32 = 9;

pub(crate) const NAPI_INT8_ARRAY: i32 = 0;
pub(crate) const NAPI_UINT8_ARRAY: i32 = 1;
pub(crate) const NAPI_UINT8_CLAMPED_ARRAY: i32 = 2;
pub(crate) const NAPI_INT16_ARRAY: i32 = 3;
pub(crate) const NAPI_UINT16_ARRAY: i32 = 4;
pub(crate) const NAPI_INT32_ARRAY: i32 = 5;
pub(crate) const NAPI_UINT32_ARRAY: i32 = 6;
pub(crate) const NAPI_FLOAT32_ARRAY: i32 = 7;
pub(crate) const NAPI_FLOAT64_ARRAY: i32 = 8;
pub(crate) const NAPI_BIGINT64_ARRAY: i32 = 9;
pub(crate) const NAPI_BIGUINT64_ARRAY: i32 = 10;

pub(crate) const NAPI_WRITABLE: u32 = 1 << 0;
pub(crate) const NAPI_ENUMERABLE: u32 = 1 << 1;
pub(crate) const NAPI_CONFIGURABLE: u32 = 1 << 2;
pub(crate) const NAPI_STATIC: u32 = 1 << 10;

pub(crate) const NAPI_AUTO_LENGTH: usize = usize::MAX;

pub(crate) type NapiCallback = Option<unsafe extern "C" fn(NapiEnvPtr, NapiCallbackInfo) -> NapiValue>;
pub(crate) type NapiFinalize = Option<unsafe extern "C" fn(NapiEnvPtr, *mut c_void, *mut c_void)>;
pub(crate) type NapiCleanupHook = Option<unsafe extern "C" fn(*mut c_void)>;

#[repr(C)]
pub(crate) struct NapiExtendedErrorInfo {
    pub error_message: *const c_char,
    pub engine_reserved: *mut c_void,
    pub engine_error_code: u32,
    pub error_code: NapiStatus,
}

#[repr(C)]
pub(crate) struct NapiPropertyDescriptor {
    pub utf8name: *const c_char,
    pub name: NapiValue,
    pub method: NapiCallback,
    pub getter: NapiCallback,
    pub setter: NapiCallback,
    pub value: NapiValue,
    pub attributes: u32,
    pub data: *mut c_void,
}

#[repr(C)]
pub(crate) struct NapiNodeVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub release: *const c_char,
}

// SAFETY: the `release` pointer is a pointer to a process-lifetime static C
// string; the struct is only ever read.
unsafe impl Sync for NapiNodeVersion {}

#[repr(C)]
pub(crate) struct NapiModule {
    pub nm_version: i32,
    pub nm_flags: u32,
    pub nm_filename: *const c_char,
    pub nm_register_func: Option<unsafe extern "C" fn(NapiEnvPtr, NapiValue) -> NapiValue>,
    pub nm_modname: *const c_char,
    pub nm_priv: *mut c_void,
    pub reserved: [*mut c_void; 4],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NapiTypeTag {
    pub lower: u64,
    pub upper: u64,
}
