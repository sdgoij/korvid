//! Compile-time identity and the fingerprint check run before the host calls
//! into a plugin dylib (ADR 024).

use crate::ffi::{ABI_VERSION, AbiString, PluginMetadata};

/// The version of this ABI crate both sides were compiled against.
pub const PLUGIN_API_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The target triple this copy of the crate was compiled for.
pub const TARGET_TRIPLE: &str = env!("KORVID_PLUGIN_TARGET");
/// The `rustc -V` string used to build this copy of the crate.
pub const RUSTC_VERSION: &str = env!("KORVID_PLUGIN_RUSTC");

/// An owned copy of the identity a plugin must match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub abi_version: u32,
    pub target: String,
    pub rustc: String,
    pub plugin_api_version: String,
}

impl Fingerprint {
    /// The identity of this host process (or of this plugin's copy of the ABI
    /// crate; both sides run the same check).
    pub fn host() -> Self {
        Self {
            abi_version: ABI_VERSION,
            target: TARGET_TRIPLE.to_owned(),
            rustc: RUSTC_VERSION.to_owned(),
            plugin_api_version: PLUGIN_API_VERSION.to_owned(),
        }
    }

    /// A human description of the identity.
    pub fn describe(&self) -> String {
        format!(
            "abi {}, target `{}`, rustc `{}`, plugin API {}",
            self.abi_version, self.target, self.rustc, self.plugin_api_version
        )
    }

    /// Return a diagnostic when `actual` differs from `self` (the host), or
    /// `None` when every field matches.
    pub fn mismatch(&self, actual: &Self) -> Option<String> {
        let mut differences = Vec::new();
        if self.abi_version != actual.abi_version {
            differences.push(format!(
                "abi version (expected {}, got {})",
                self.abi_version, actual.abi_version
            ));
        }
        if self.target != actual.target {
            differences.push(format!("target (expected `{}`, got `{}`)", self.target, actual.target));
        }
        if self.rustc != actual.rustc {
            differences.push(format!("rustc (expected `{}`, got `{}`)", self.rustc, actual.rustc));
        }
        if self.plugin_api_version != actual.plugin_api_version {
            differences.push(format!(
                "plugin API version (expected {}, got {})",
                self.plugin_api_version, actual.plugin_api_version
            ));
        }
        if differences.is_empty() {
            None
        } else {
            Some(format!(
                "dynamic plugin fingerprint mismatch: {}; expected {}; got {}",
                differences.join(", "),
                self.describe(),
                actual.describe()
            ))
        }
    }
}

impl PluginMetadata {
    /// Copy the metadata strings into an owned [`Fingerprint`].
    pub fn fingerprint(&self) -> Fingerprint {
        Fingerprint {
            abi_version: self.abi_version,
            target: self.target.copy_string(),
            rustc: self.rustc.copy_string(),
            plugin_api_version: self.plugin_api_version.copy_string(),
        }
    }
}

/// The metadata the host's fingerprint check compares against.
pub fn host_fingerprint() -> Fingerprint {
    Fingerprint::host()
}

/// A leaked pointer to this crate's static metadata. Called by generated
/// dynamic-entry wrappers; the allocation lives for the process because the
/// host may keep an older library loaded for the rest of the dev session.
pub fn metadata_pointer() -> *const PluginMetadata {
    let metadata = PluginMetadata {
        abi_version: ABI_VERSION,
        target: AbiString::from_static(TARGET_TRIPLE),
        rustc: AbiString::from_static(RUSTC_VERSION),
        plugin_api_version: AbiString::from_static(PLUGIN_API_VERSION),
    };
    Box::into_raw(Box::new(metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_fingerprints_have_no_mismatch() {
        let fingerprint = Fingerprint::host();
        assert_eq!(fingerprint.mismatch(&fingerprint), None);
    }

    #[test]
    fn mismatched_fingerprints_name_expected_and_actual() {
        let expected = Fingerprint::host();
        let mut actual = expected.clone();
        actual.target = "aarch64-apple-darwin".to_owned();
        actual.rustc = "rustc 9.9.9".to_owned();
        let message = expected.mismatch(&actual).unwrap_or_default();
        assert!(message.contains("fingerprint mismatch"), "{message}");
        assert!(message.contains("expected `"), "{message}");
        assert!(message.contains("got `aarch64-apple-darwin`"), "{message}");
        assert!(message.contains("rustc 9.9.9"), "{message}");
    }

    #[test]
    fn metadata_round_trips_its_fingerprint() {
        let metadata = PluginMetadata {
            abi_version: ABI_VERSION,
            target: AbiString::from_text("x86_64-unknown-linux-gnu"),
            rustc: AbiString::from_text("rustc 1.0.0"),
            plugin_api_version: AbiString::from_text("0.1.0"),
        };
        let fingerprint = metadata.fingerprint();
        assert_eq!(fingerprint.target, "x86_64-unknown-linux-gnu");
        assert_eq!(fingerprint.rustc, "rustc 1.0.0");
        assert_eq!(fingerprint.plugin_api_version, "0.1.0");
        // Test-owned metadata strings are not freed by `fingerprint`; release
        // them explicitly so the test does not leak.
        metadata.target.into_string();
        metadata.rustc.into_string();
        metadata.plugin_api_version.into_string();
    }
}
