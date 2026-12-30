//! `korvid.lock` schema and deterministic serialization (docs/dependencies.md).
//!
//! The lockfile is versioned JSON. Unknown fields are errors so a lockfile
//! written by a newer Korvid is rejected instead of silently dropped, and a
//! `lockfileVersion` other than the supported one is a named error.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::DepError;
use crate::target::{Target, platform_mismatch};

pub const LOCKFILE_VERSION: u64 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Lockfile {
    pub lockfile_version: u64,
    pub root: LockRoot,
    #[serde(default)]
    pub packages: BTreeMap<String, LockedPackage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockRoot {
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub dev_dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LockedPackage {
    pub name: String,
    pub version: String,
    pub resolved: String,
    pub integrity: String,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
    #[serde(default)]
    pub dev: bool,
    #[serde(default)]
    pub optional: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libc: Option<Vec<String>>,
}

impl LockedPackage {
    /// Whether this package's recorded platform constraints accept `target`.
    pub fn supports_target(&self, target: &Target) -> bool {
        self.platform_mismatch(target).is_none()
    }

    /// Why the recorded platform constraints reject `target`.
    pub fn platform_mismatch(&self, target: &Target) -> Option<String> {
        platform_mismatch(self.os.as_deref(), self.cpu.as_deref(), self.libc.as_deref(), target)
    }
}

impl Lockfile {
    /// Parse lockfile text, rejecting unknown fields and unsupported versions.
    ///
    /// The version is checked before the schema so a newer lockfile reports
    /// `unsupported lockfileVersion` even when its fields changed in ways this
    /// schema does not know.
    pub fn parse(text: &str) -> Result<Self, DepError> {
        let value: Value = serde_json::from_str(text).map_err(|error| DepError::Lockfile(error.to_string()))?;
        if let Some(version) = value.get("lockfileVersion").and_then(Value::as_u64)
            && version != LOCKFILE_VERSION
        {
            return Err(DepError::LockfileVersion {
                version,
                expected: LOCKFILE_VERSION,
            });
        }
        serde_json::from_value(value).map_err(|error| DepError::Lockfile(error.to_string()))
    }

    /// Serialize deterministically with a trailing newline.
    ///
    /// Maps are `BTreeMap`s and the struct field order is fixed, so the output
    /// depends only on the lockfile value.
    pub fn to_json_pretty(&self) -> String {
        match serde_json::to_string_pretty(self) {
            Ok(mut json) => {
                json.push('\n');
                json
            }
            // Every field is a string, bool, integer or string-keyed map, so
            // serialization cannot fail for this schema.
            Err(_) => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
  "lockfileVersion": 1,
  "root": {
    "dependencies": { "zustand": "^5.0.0" },
    "devDependencies": {}
  },
  "packages": {
    "zustand@5.0.0": {
      "name": "zustand",
      "version": "5.0.0",
      "resolved": "https://registry.npmjs.org/zustand/-/zustand-5.0.0.tgz",
      "integrity": "sha512-abc",
      "dependencies": { "use-sync-external-store": "1.2.0" },
      "dev": false,
      "optional": false
    },
    "use-sync-external-store@1.2.0": {
      "name": "use-sync-external-store",
      "version": "1.2.0",
      "resolved": "https://registry.npmjs.org/use-sync-external-store/-/use-sync-external-store-1.2.0.tgz",
      "integrity": "sha512-def",
      "dependencies": {},
      "dev": false,
      "optional": false
    }
  }
}"#;

    #[test]
    fn parses_the_documented_sample() {
        let lockfile = match Lockfile::parse(SAMPLE) {
            Ok(lockfile) => lockfile,
            Err(error) => panic!("sample lockfile should parse: {error}"),
        };
        assert_eq!(lockfile.lockfile_version, LOCKFILE_VERSION);
        assert_eq!(
            lockfile.root.dependencies.get("zustand").map(String::as_str),
            Some("^5.0.0")
        );
        assert!(lockfile.root.dev_dependencies.is_empty());
        assert_eq!(lockfile.packages.len(), 2);
        let zustand = match lockfile.packages.get("zustand@5.0.0") {
            Some(package) => package,
            None => panic!("zustand package should be present"),
        };
        assert_eq!(zustand.name, "zustand");
        assert_eq!(zustand.version, "5.0.0");
        assert_eq!(
            zustand.dependencies.get("use-sync-external-store").map(String::as_str),
            Some("1.2.0")
        );
        assert!(!zustand.dev);
        assert!(!zustand.optional);
    }

    #[test]
    fn pretty_output_roundtrips_and_is_deterministic() {
        let lockfile = match Lockfile::parse(SAMPLE) {
            Ok(lockfile) => lockfile,
            Err(error) => panic!("sample lockfile should parse: {error}"),
        };
        let first = lockfile.to_json_pretty();
        let second = lockfile.to_json_pretty();
        assert_eq!(first, second);
        assert!(first.ends_with('\n'), "output should end with a newline");
        assert!(first.contains("\"lockfileVersion\": 1"), "{first}");
        assert!(first.contains("\"devDependencies\": {}"), "{first}");
        let reparsed = match Lockfile::parse(&first) {
            Ok(lockfile) => lockfile,
            Err(error) => panic!("pretty output should roundtrip: {error}"),
        };
        assert_eq!(reparsed, lockfile);
        let zustand = first.find("\"zustand@5.0.0\"").unwrap_or(usize::MAX);
        let use_sync = first.find("\"use-sync-external-store@1.2.0\"").unwrap_or(usize::MAX);
        assert!(use_sync < zustand, "packages should be sorted by key");
    }

    #[test]
    fn platform_fields_roundtrip_and_legacy_locks_stay_universal() {
        let legacy = match Lockfile::parse(SAMPLE) {
            Ok(lockfile) => lockfile,
            Err(error) => panic!("legacy lockfile should parse: {error}"),
        };
        let zustand = match legacy.packages.get("zustand@5.0.0") {
            Some(package) => package,
            None => panic!("zustand should be present"),
        };
        assert!(zustand.os.is_none() && zustand.cpu.is_none() && zustand.libc.is_none());
        let target = |triple: &str| match Target::parse(triple) {
            Ok(target) => target,
            Err(error) => panic!("target should parse: {error}"),
        };
        assert!(zustand.supports_target(&target("x86_64-pc-windows-msvc")));
        assert!(
            zustand
                .platform_mismatch(&target("aarch64-unknown-linux-gnu"))
                .is_none()
        );

        let mut lockfile = legacy.clone();
        if let Some(native) = lockfile.packages.get_mut("zustand@5.0.0") {
            native.os = Some(vec!["win32".to_owned()]);
            native.cpu = Some(vec!["x64".to_owned()]);
            native.libc = Some(vec!["glibc".to_owned()]);
        }
        let json = lockfile.to_json_pretty();
        assert!(json.contains("\"os\": [\n        \"win32\"\n      ]"), "{json}");
        let reparsed = match Lockfile::parse(&json) {
            Ok(lockfile) => lockfile,
            Err(error) => panic!("platform lockfile should parse: {error}"),
        };
        assert_eq!(reparsed, lockfile);
        let native = match reparsed.packages.get("zustand@5.0.0") {
            Some(package) => package,
            None => panic!("zustand should be present"),
        };
        assert!(native.supports_target(&target("x86_64-pc-windows-msvc")));
        assert!(!native.supports_target(&target("aarch64-apple-darwin")));
        // A universal package serializes without platform fields.
        let use_sync = match reparsed.packages.get("use-sync-external-store@1.2.0") {
            Some(package) => package,
            None => panic!("use-sync-external-store should be present"),
        };
        assert!(use_sync.os.is_none());
        let plain = match Lockfile::parse(SAMPLE) {
            Ok(lockfile) => lockfile.to_json_pretty(),
            Err(error) => panic!("sample lockfile should parse: {error}"),
        };
        assert!(!plain.contains("\"os\""), "{plain}");
    }

    #[test]
    fn rejects_unknown_fields() {
        let unknown_root = r#"{
            "lockfileVersion": 1,
            "root": { "dependencies": {}, "devDependencies": {} },
            "packages": {},
            "extra": true
        }"#;
        match Lockfile::parse(unknown_root) {
            Err(DepError::Lockfile(message)) => assert!(message.contains("extra"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("unknown root field should be rejected"),
        }
        let unknown_package = r#"{
            "lockfileVersion": 1,
            "root": { "dependencies": {}, "devDependencies": {} },
            "packages": {
                "a@1.0.0": {
                    "name": "a",
                    "version": "1.0.0",
                    "resolved": "https://example.test/a.tgz",
                    "integrity": "sha512-abc",
                    "peer": true
                }
            }
        }"#;
        match Lockfile::parse(unknown_package) {
            Err(DepError::Lockfile(message)) => assert!(message.contains("peer"), "{message}"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("unknown package field should be rejected"),
        }
    }

    #[test]
    fn rejects_unsupported_lockfile_version() {
        let future = r#"{
            "lockfileVersion": 2,
            "root": { "dependencies": {}, "devDependencies": {} },
            "packages": {}
        }"#;
        match Lockfile::parse(future) {
            Err(DepError::LockfileVersion { version, expected }) => {
                assert_eq!(version, 2);
                assert_eq!(expected, 1);
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("version 2 should be rejected"),
        }
        let future_with_new_fields = r#"{
            "lockfileVersion": 2,
            "somethingElse": {}
        }"#;
        match Lockfile::parse(future_with_new_fields) {
            Err(DepError::LockfileVersion { version, expected }) => {
                assert_eq!(version, 2);
                assert_eq!(expected, 1);
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("version 2 should be rejected before schema checks"),
        }
    }

    #[test]
    fn rejects_malformed_json() {
        match Lockfile::parse("{") {
            Err(DepError::Lockfile(message)) => assert!(!message.is_empty()),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("malformed JSON should be rejected"),
        }
    }
}
