//! The `"korvid"` prelude source with build-time constants injected.
//!
//! Module evaluation is host-free (ADR 017), so `navigator.userAgent`,
//! `navigator.platform`, `process.platform`, `process.arch`, `process.version`
//! and `process.versions.korvid` cannot call the bridge while a project is
//! compiled. The values are plain data injected into the prelude source once,
//! by both the runtime host and the CLI compile path ([`prelude_source`]), so a
//! module that reads them at top level sees the same values at build time and
//! at runtime.
//!
//! The platform and architecture constants come from the target of the crate
//! that compiles them. A compiled snapshot is evaluated by the CLI at build
//! time, so a cross-target build (CLI on one OS, runner for another) carries
//! the build host's platform and architecture strings; the payload itself
//! stays target-independent.

use std::sync::OnceLock;

/// The Korvid version advertised by `navigator.userAgent`
/// (`"Korvid/<version>"`), `process.version` (`"v<version>"`) and
/// `process.versions.korvid`. It is the workspace package version.
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The `process.platform` value for the target this crate is compiled for
/// (Node's names: `win32`/`darwin`/`linux`, matching the runtime
/// `processPlatform()` bridge, `""` on any other target).
pub const PROCESS_PLATFORM: &str = if cfg!(target_os = "windows") {
    "win32"
} else if cfg!(target_os = "macos") {
    "darwin"
} else if cfg!(target_os = "linux") {
    "linux"
} else {
    ""
};

/// The `process.arch` value for the target this crate is compiled for
/// (Node's names: `x64`/`arm64`/`ia32`, matching the runtime `processArch()`
/// bridge, `""` on any other target).
pub const PROCESS_ARCH: &str = if cfg!(target_arch = "x86_64") {
    "x64"
} else if cfg!(target_arch = "aarch64") {
    "arm64"
} else if cfg!(target_arch = "x86") {
    "ia32"
} else {
    ""
};

/// The `navigator.platform` string for the OS this crate is compiled for: the
/// same mapping the runtime `processPlatform()` helper feeds
/// (`win32`/`darwin`/`linux` → `Win32`/`MacIntel`/`Linux x86_64`), `""` on
/// any other target.
pub const NAVIGATOR_PLATFORM: &str = if cfg!(target_os = "windows") {
    "Win32"
} else if cfg!(target_os = "macos") {
    "MacIntel"
} else if cfg!(target_os = "linux") {
    "Linux x86_64"
} else {
    ""
};

const VERSION_TOKEN: &str = "__KORVID_PRELUDE_VERSION__";
const PLATFORM_TOKEN: &str = "__KORVID_PRELUDE_PLATFORM__";
const PROCESS_PLATFORM_TOKEN: &str = "__KORVID_PRELUDE_PROCESS_PLATFORM__";
const PROCESS_ARCH_TOKEN: &str = "__KORVID_PRELUDE_PROCESS_ARCH__";

/// The prelude source with [`HOST_VERSION`], [`NAVIGATOR_PLATFORM`],
/// [`PROCESS_PLATFORM`] and [`PROCESS_ARCH`] substituted into its string
/// placeholders. The injected values are fixed ASCII (a semver, a platform
/// name and an architecture name), so plain substitution cannot break the
/// JavaScript string literals. `PROCESS_PLATFORM_TOKEN` is not a substring of
/// `PLATFORM_TOKEN` (the prefix carries `PROCESS_`), so the order of the two
/// replacements does not matter.
pub fn prelude_source() -> &'static str {
    static SOURCE: OnceLock<String> = OnceLock::new();
    SOURCE.get_or_init(|| {
        include_str!("prelude.js")
            .replace(VERSION_TOKEN, HOST_VERSION)
            .replace(PLATFORM_TOKEN, NAVIGATOR_PLATFORM)
            .replace(PROCESS_PLATFORM_TOKEN, PROCESS_PLATFORM)
            .replace(PROCESS_ARCH_TOKEN, PROCESS_ARCH)
    })
}
