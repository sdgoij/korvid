//! The `"korvid"` prelude source with build-time constants injected.
//!
//! Module evaluation is host-free (ADR 017), so `navigator.userAgent` and
//! `navigator.platform` cannot call the bridge while a project is compiled.
//! The values are plain data injected into the prelude source once, by both
//! the runtime host and the CLI compile path ([`prelude_source`]), so a
//! module that reads `navigator` at top level sees the same values at build
//! time and at runtime.
//!
//! The platform constant comes from the target OS of the crate that compiles
//! it. A compiled snapshot is evaluated by the CLI at build time, so a
//! cross-target build (CLI on one OS, runner for another) carries the
//! build host's platform string; the payload itself stays target-independent.

use std::sync::OnceLock;

/// The Korvid version advertised by `navigator.userAgent`
/// (`"Korvid/<version>"`) and `process.versions.korvid` at runtime. It is the
/// workspace package version.
pub const HOST_VERSION: &str = env!("CARGO_PKG_VERSION");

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

/// The prelude source with [`HOST_VERSION`] and [`NAVIGATOR_PLATFORM`]
/// substituted into its string placeholders. The injected values are fixed
/// ASCII (a semver and a platform name), so plain substitution cannot break
/// the JavaScript string literals.
pub fn prelude_source() -> &'static str {
    static SOURCE: OnceLock<String> = OnceLock::new();
    SOURCE.get_or_init(|| {
        include_str!("prelude.js")
            .replace(VERSION_TOKEN, HOST_VERSION)
            .replace(PLATFORM_TOKEN, NAVIGATOR_PLATFORM)
    })
}
