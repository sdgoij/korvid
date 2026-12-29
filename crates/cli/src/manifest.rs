//! `korvid.toml`: the project manifest (docs/cli.md).
//!
//! The schema is strict: unknown keys and capabilities are errors.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

use crate::glob::Pattern;
use crate::paths::is_canonical_bundle_path;

pub const MANIFEST_FILE: &str = "korvid.toml";
pub const DEFAULT_VERSION: &str = "0.1.0";
pub const DEFAULT_ENTRY: &str = "src/main.js";

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("cannot read manifest at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid manifest `{path}`: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("invalid manifest: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub build: BuildSection,
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
    #[serde(default)]
    pub dev: DevSection,
    #[serde(default)]
    pub capabilities: CapabilitiesSection,
}

/// Development-only overrides and settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevSection {
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default = "default_entry")]
    pub entry: String,
}

fn default_version() -> String {
    DEFAULT_VERSION.to_owned()
}

fn default_entry() -> String {
    DEFAULT_ENTRY.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildSection {
    #[serde(default = "default_include")]
    pub include: Vec<String>,
}

impl Default for BuildSection {
    fn default() -> Self {
        Self {
            include: default_include(),
        }
    }
}

fn default_include() -> Vec<String> {
    vec!["src/**".to_owned(), "assets/**".to_owned()]
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesSection {
    #[serde(default)]
    pub fs: FsSetting,
    #[serde(default)]
    pub storage: StorageSetting,
    #[serde(default)]
    pub net: NetSetting,
}

/// `fs = true`, `fs = false` or `fs = "dir"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FsSetting {
    /// Full filesystem access.
    #[default]
    Full,
    /// No `fs` global.
    Disabled,
    /// `fs` rooted at a directory relative to the executable (or the project
    /// root for disk-driven `run`/`dev`/`test`).
    Rooted(String),
}

impl<'de> Deserialize<'de> for FsSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FsVisitor;

        impl Visitor<'_> for FsVisitor {
            type Value = FsSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false or a directory string")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value { FsSetting::Full } else { FsSetting::Disabled })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(FsSetting::Rooted(value.to_owned()))
            }
        }

        deserializer.deserialize_any(FsVisitor)
    }
}

/// `storage = false` (default), `storage = true` or `storage = "dir"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StorageSetting {
    /// No Web Storage access; `localStorage`/`sessionStorage` throw.
    #[default]
    Disabled,
    /// Persistent `localStorage` under the platform app-data directory and an
    /// in-memory `sessionStorage`.
    Enabled,
    /// Persistent `localStorage` under this directory (relative to the
    /// executable, or the project root for disk-driven `run`/`dev`/`test`).
    Rooted(String),
}

impl<'de> Deserialize<'de> for StorageSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StorageVisitor;

        impl Visitor<'_> for StorageVisitor {
            type Value = StorageSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false or a directory string")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value {
                    StorageSetting::Enabled
                } else {
                    StorageSetting::Disabled
                })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(StorageSetting::Rooted(value.to_owned()))
            }
        }

        deserializer.deserialize_any(StorageVisitor)
    }
}

/// `net = false` (default), `net = true`, a host pattern, or a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NetSetting {
    /// No network access; `fetch()` rejects.
    #[default]
    Disabled,
    /// Any `http`/`https` destination.
    Unrestricted,
    /// Only hosts matching these patterns (`host` or `*.host`).
    AllowList(Vec<String>),
}

impl<'de> Deserialize<'de> for NetSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NetVisitor;

        impl<'de> Visitor<'de> for NetVisitor {
            type Value = NetSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false, a host pattern or an array of host patterns")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value {
                    NetSetting::Unrestricted
                } else {
                    NetSetting::Disabled
                })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(NetSetting::AllowList(vec![value.to_owned()]))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut patterns = Vec::new();
                while let Some(pattern) = seq.next_element::<String>()? {
                    patterns.push(pattern);
                }
                Ok(NetSetting::AllowList(patterns))
            }
        }

        deserializer.deserialize_any(NetVisitor)
    }
}

impl Manifest {
    /// Bare-specifier aliases for module imports. `dev` applies the
    /// `[dev.modules]` overrides on top of `[modules]`.
    pub fn module_aliases(&self, dev: bool) -> BTreeMap<String, String> {
        let mut aliases = self.modules.clone();
        if dev {
            aliases.extend(self.dev.modules.clone());
        }
        aliases
    }

    /// Parse manifest text. The removed `build.mode` and `[full]` keys are
    /// rejected with a diagnostic pointing at the host plugin discovery rule
    /// (ADR 015).
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: toml::Value = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if value.get("full").is_some() {
            return Err(
                "`[full]` is no longer supported: a project carries Rust through a root `Cargo.toml` with a `#[korvid::plugin]` library crate (ADR 015)"
                    .to_owned(),
            );
        }
        if value
            .get("build")
            .and_then(toml::Value::as_table)
            .is_some_and(|build| build.contains_key("mode"))
        {
            return Err(
                "`build.mode` is no longer supported: projects use the stock runner unless they carry a host plugin (a root `Cargo.toml` with a `#[korvid::plugin]` library crate, ADR 015)"
                    .to_owned(),
            );
        }
        value
            .try_into::<Manifest>()
            .map_err(|error: toml::de::Error| error.message().to_owned())
    }

    /// Read and parse `korvid.toml` from a project directory.
    pub fn load(project_dir: &Path) -> Result<Self, ManifestError> {
        let path = project_dir.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path).map_err(|source| ManifestError::Io {
            path: path.clone(),
            source,
        })?;
        let manifest = Self::parse(&text).map_err(|message| ManifestError::Parse {
            path: path.clone(),
            message,
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Check the schema rules that serde cannot express.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if !is_valid_package_name(&self.package.name) {
            return Err(ManifestError::Invalid(format!(
                "package.name `{}` must be a base filename of letters, digits, `-`, `_` or `.` with no path separators",
                self.package.name
            )));
        }
        if !is_valid_version(&self.package.version) {
            return Err(ManifestError::Invalid(format!(
                "package.version `{}` must be a non-empty version string of letters, digits, `.`, `-`, `+` or `_`",
                self.package.version
            )));
        }
        if !is_canonical_bundle_path(&self.package.entry) {
            return Err(ManifestError::Invalid(format!(
                "package.entry `{}` is not a project-relative canonical path",
                self.package.entry
            )));
        }
        if self.build.include.is_empty() {
            return Err(ManifestError::Invalid(
                "build.include must name at least one glob".to_owned(),
            ));
        }
        for source in &self.build.include {
            Pattern::parse(source).map_err(|error| ManifestError::Invalid(error.to_string()))?;
        }
        for (specifier, target) in self.modules.iter().chain(self.dev.modules.iter()) {
            if specifier.is_empty()
                || specifier.starts_with('.')
                || specifier.starts_with('/')
                || specifier.contains('\\')
            {
                return Err(ManifestError::Invalid(format!(
                    "module alias `{specifier}` must be a bare specifier"
                )));
            }
            if !is_canonical_bundle_path(target) {
                return Err(ManifestError::Invalid(format!(
                    "module alias `{specifier}` target `{target}` is not a project-relative canonical path"
                )));
            }
        }
        if let FsSetting::Rooted(root) = &self.capabilities.fs
            && root.trim().is_empty()
        {
            return Err(ManifestError::Invalid(
                "capabilities.fs directory must not be empty".to_owned(),
            ));
        }
        if let StorageSetting::Rooted(root) = &self.capabilities.storage
            && root.trim().is_empty()
        {
            return Err(ManifestError::Invalid(
                "capabilities.storage directory must not be empty".to_owned(),
            ));
        }
        if let NetSetting::AllowList(patterns) = &self.capabilities.net {
            if patterns.is_empty() {
                return Err(ManifestError::Invalid(
                    "capabilities.net must allow at least one host".to_owned(),
                ));
            }
            for pattern in patterns {
                if !is_valid_net_pattern(pattern) {
                    return Err(ManifestError::Invalid(format!(
                        "capabilities.net pattern `{pattern}` must be a hostname or `*.hostname`"
                    )));
                }
            }
        }
        Ok(())
    }
}

pub fn is_valid_package_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    let mut last = first;
    for character in characters {
        if !(character.is_ascii_alphanumeric() || character == '-' || character == '_' || character == '.') {
            return false;
        }
        last = character;
    }
    last.is_ascii_alphanumeric()
}

fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_'))
}

/// A host pattern is an exact hostname/IP or a leading `*.` wildcard; ports,
/// schemes, paths and whitespace are rejected.
fn is_valid_net_pattern(pattern: &str) -> bool {
    if pattern.is_empty() || pattern.trim() != pattern {
        return false;
    }
    let host = pattern.strip_prefix("*.").unwrap_or(pattern);
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.contains('*')
        || host
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, '/' | '\\' | '?' | '#' | '@'))
    {
        return false;
    }
    if host.starts_with('[') {
        return host.ends_with(']')
            && host[1..host.len() - 1]
                .chars()
                .all(|character| character.is_ascii_hexdigit() || matches!(character, ':' | '.'));
    }
    !host.contains(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[package]
name = "counter"
version = "0.2.0"
entry = "src/app.js"

[build]
include = ["src/**", "assets/**", "extra/*.json"]

[capabilities]
fs = "data"
storage = "cache"
net = ["api.example.com", "*.cdn.example.com"]
"#;

    #[test]
    fn parses_every_documented_field() {
        let manifest = match Manifest::parse(FULL) {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(manifest.package.name, "counter");
        assert_eq!(manifest.package.version, "0.2.0");
        assert_eq!(manifest.package.entry, "src/app.js");
        assert_eq!(manifest.build.include, ["src/**", "assets/**", "extra/*.json"]);
        assert_eq!(manifest.capabilities.fs, FsSetting::Rooted("data".to_owned()));
        assert_eq!(
            manifest.capabilities.storage,
            StorageSetting::Rooted("cache".to_owned())
        );
        assert_eq!(
            manifest.capabilities.net,
            NetSetting::AllowList(vec!["api.example.com".to_owned(), "*.cdn.example.com".to_owned()])
        );
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn defaults_apply_when_sections_are_omitted() {
        let manifest = match Manifest::parse("[package]\nname = \"demo\"\n") {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(manifest.package.version, DEFAULT_VERSION);
        assert_eq!(manifest.package.entry, DEFAULT_ENTRY);
        assert_eq!(manifest.build.include, ["src/**", "assets/**"]);
        assert_eq!(manifest.capabilities.fs, FsSetting::Full);
        assert_eq!(manifest.capabilities.storage, StorageSetting::Disabled);
        assert_eq!(manifest.capabilities.net, NetSetting::Disabled);
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn fs_capability_accepts_booleans_and_rejects_other_types() {
        let disabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nfs = false\n");
        assert_eq!(
            match disabled {
                Ok(manifest) => manifest.capabilities.fs,
                Err(error) => panic!("parse failed: {error}"),
            },
            FsSetting::Disabled
        );
        let error = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nfs = 3\n") {
            Ok(_) => panic!("a numeric fs capability must fail"),
            Err(error) => error,
        };
        assert!(error.contains("true, false or a directory string"), "{error}");
        let empty = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nfs = \"\"\n");
        let invalid = match empty {
            Ok(manifest) => manifest.validate(),
            Err(error) => panic!("parse failed: {error}"),
        };
        assert!(invalid.is_err());
    }

    #[test]
    fn storage_capability_accepts_booleans_and_paths_and_rejects_other_types() {
        let disabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = false\n");
        assert_eq!(
            match disabled {
                Ok(manifest) => manifest.capabilities.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            StorageSetting::Disabled
        );
        let enabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = true\n");
        assert_eq!(
            match enabled {
                Ok(manifest) => manifest.capabilities.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            StorageSetting::Enabled
        );
        let rooted = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = \"data\"\n");
        assert_eq!(
            match rooted {
                Ok(manifest) => manifest.capabilities.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            StorageSetting::Rooted("data".to_owned())
        );
        let error = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = 3\n") {
            Ok(_) => panic!("a numeric storage capability must fail"),
            Err(error) => error,
        };
        assert!(error.contains("true, false or a directory string"), "{error}");
        let empty = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = \"\"\n");
        let invalid = match empty {
            Ok(manifest) => manifest.validate(),
            Err(error) => panic!("parse failed: {error}"),
        };
        assert!(invalid.is_err());
    }

    #[test]
    fn net_capability_accepts_booleans_hosts_and_lists_and_validates_patterns() {
        let disabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = false\n");
        assert_eq!(
            match disabled {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::Disabled
        );
        let enabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = true\n");
        assert_eq!(
            match enabled {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::Unrestricted
        );
        let single = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = \"api.example.com\"\n");
        assert_eq!(
            match single {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::AllowList(vec!["api.example.com".to_owned()])
        );
        let list =
            Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = [\"a.example\", \"*.b.example\"]\n");
        assert_eq!(
            match list {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::AllowList(vec!["a.example".to_owned(), "*.b.example".to_owned()])
        );
        let error = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = 3\n") {
            Ok(_) => panic!("a numeric net capability must fail"),
            Err(error) => error,
        };
        assert!(error.contains("host pattern"), "{error}");
        for invalid in [
            "[package]\nname = \"demo\"\n[capabilities]\nnet = []\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"https://a.example\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"a.example:443\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"*.\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"a*b.example\"]\n",
        ] {
            let manifest = match Manifest::parse(invalid) {
                Ok(manifest) => manifest,
                Err(error) => panic!("`{invalid}` did not parse: {error}"),
            };
            assert!(manifest.validate().is_err(), "`{invalid}` should be rejected");
        }
    }

    #[test]
    fn rejects_unknown_keys_and_capabilities() {
        for text in [
            "[package]\nname = \"demo\"\nbogus = 1\n",
            "[package]\nname = \"demo\"\n[build]\nunknown = true\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnetwork = true\n",
        ] {
            assert!(Manifest::parse(text).is_err(), "{text} should be rejected");
        }
    }

    #[test]
    fn rejects_the_removed_mode_and_full_sections_with_plugin_guidance() {
        let mode = match Manifest::parse("[package]\nname = \"demo\"\n[build]\nmode = \"basic\"\n") {
            Ok(_) => panic!("build.mode must be rejected"),
            Err(error) => error,
        };
        assert!(mode.contains("build.mode"), "{mode}");
        assert!(mode.contains("host plugin"), "{mode}");
        assert!(mode.contains("korvid::plugin"), "{mode}");

        let full = match Manifest::parse("[package]\nname = \"demo\"\n[full]\nhost = \"rust\"\n") {
            Ok(_) => panic!("[full] must be rejected"),
            Err(error) => error,
        };
        assert!(full.contains("[full]"), "{full}");
        assert!(full.contains("Cargo.toml"), "{full}");
        assert!(full.contains("korvid::plugin"), "{full}");
    }

    #[test]
    fn validates_names_versions_entries_and_globs() {
        let cases = [
            ("[package]\nname = \"\"\n", "package.name"),
            ("[package]\nname = \"a/b\"\n", "package.name"),
            ("[package]\nname = \"-demo\"\n", "package.name"),
            ("[package]\nname = \"demo-\"\n", "package.name"),
            ("[package]\nname = \"demo\"\nversion = \"\"\n", "package.version"),
            ("[package]\nname = \"demo\"\nversion = \"a b\"\n", "package.version"),
            ("[package]\nname = \"demo\"\nentry = \"../main.js\"\n", "package.entry"),
            ("[package]\nname = \"demo\"\n[build]\ninclude = []\n", "build.include"),
            (
                "[package]\nname = \"demo\"\n[build]\ninclude = [\"/abs/**\"]\n",
                "invalid include glob",
            ),
        ];
        for (text, expected) in cases {
            let error = match Manifest::parse(text) {
                Ok(manifest) => match manifest.validate() {
                    Ok(()) => panic!("`{text}` should be rejected"),
                    Err(error) => error.to_string(),
                },
                Err(error) => panic!("`{text}` did not parse: {error}"),
            };
            assert!(error.contains(expected), "`{text}`: {error}");
        }
    }

    #[test]
    fn loads_from_a_project_directory() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        if let Err(error) = std::fs::write(dir.path().join(MANIFEST_FILE), "[package]\nname = \"demo\"\n") {
            panic!("write: {error}");
        }
        let manifest = match Manifest::load(dir.path()) {
            Ok(manifest) => manifest,
            Err(error) => panic!("load failed: {error}"),
        };
        assert_eq!(manifest.package.name, "demo");
        let missing = Manifest::load(&dir.path().join("missing"));
        assert!(missing.is_err());
    }
}
