//! `korvid.toml`: the project manifest (docs/cli.md).
//!
//! The schema is strict: unknown keys and capabilities are errors.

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
    pub full: Option<FullSection>,
    #[serde(default)]
    pub capabilities: CapabilitiesSection,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Auto,
    Basic,
    Full,
}

impl fmt::Display for Mode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Mode::Auto => "auto",
            Mode::Basic => "basic",
            Mode::Full => "full",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildSection {
    #[serde(default)]
    pub mode: Mode,
    #[serde(default = "default_include")]
    pub include: Vec<String>,
}

impl Default for BuildSection {
    fn default() -> Self {
        Self {
            mode: Mode::Auto,
            include: default_include(),
        }
    }
}

fn default_include() -> Vec<String> {
    vec!["src/**".to_owned(), "assets/**".to_owned()]
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FullSection {
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub korvid: Option<KorvidSource>,
}

/// Where the generated host crate gets `korvid` from (docs/cli.md).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KorvidSource {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub git: Option<String>,
    #[serde(default)]
    pub rev: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesSection {
    #[serde(default)]
    pub fs: FsSetting,
}

/// `fs = true`, `fs = false` or `fs = "dir"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FsSetting {
    /// Full filesystem access.
    #[default]
    Full,
    /// No `fs` global.
    Disabled,
    /// `fs` rooted at a directory relative to the executable (or current
    /// directory for a payload-file dev run).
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

impl Manifest {
    /// Parse manifest text.
    pub fn parse(text: &str) -> Result<Self, String> {
        toml::from_str::<Manifest>(text).map_err(|error| error.message().to_owned())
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
        if let FsSetting::Rooted(root) = &self.capabilities.fs
            && root.trim().is_empty()
        {
            return Err(ManifestError::Invalid(
                "capabilities.fs directory must not be empty".to_owned(),
            ));
        }
        if let Some(full) = &self.full {
            if let Some(host) = &full.host
                && host.trim().is_empty()
            {
                return Err(ManifestError::Invalid(
                    "full.host must name a crate directory".to_owned(),
                ));
            }
            let mut seen = std::collections::BTreeSet::new();
            for feature in &full.features {
                if feature.is_empty() || feature.chars().any(char::is_whitespace) {
                    return Err(ManifestError::Invalid(format!(
                        "full.features entry `{feature}` is not a valid Cargo feature name"
                    )));
                }
                if !seen.insert(feature.as_str()) {
                    return Err(ManifestError::Invalid(format!(
                        "full.features lists `{feature}` more than once"
                    )));
                }
            }
            let mut seen = std::collections::BTreeSet::new();
            for module in &full.modules {
                if !is_valid_host_module(module) {
                    return Err(ManifestError::Invalid(format!(
                        "full.modules entry `{module}` is not a valid host module specifier"
                    )));
                }
                if !seen.insert(module.as_str()) {
                    return Err(ManifestError::Invalid(format!(
                        "full.modules lists `{module}` more than once"
                    )));
                }
            }
            if let Some(source) = &full.korvid {
                let choices = [source.path.as_ref(), source.git.as_ref(), source.version.as_ref()]
                    .into_iter()
                    .flatten()
                    .count();
                if choices != 1 {
                    return Err(ManifestError::Invalid(
                        "full.korvid must set exactly one of path, git or version".to_owned(),
                    ));
                }
                if source.rev.is_some() && source.git.is_none() {
                    return Err(ManifestError::Invalid(
                        "full.korvid.rev only applies with full.korvid.git".to_owned(),
                    ));
                }
                for (name, value) in [
                    ("path", source.path.as_deref()),
                    ("git", source.git.as_deref()),
                    ("rev", source.rev.as_deref()),
                    ("version", source.version.as_deref()),
                ] {
                    if let Some(value) = value
                        && value.trim().is_empty()
                    {
                        return Err(ManifestError::Invalid(format!("full.korvid.{name} must not be empty")));
                    }
                }
            }
        }
        Ok(())
    }

    /// Resolve `mode = "auto"` and `--mode` into the mode a build will use:
    /// `auto` selects `full` when `[full] host` is configured, otherwise
    /// `basic`.
    pub fn resolved_mode(&self, requested: Option<Mode>) -> Mode {
        match requested.unwrap_or(self.build.mode) {
            Mode::Auto => {
                if self.full.as_ref().and_then(|full| full.host.as_ref()).is_some() {
                    Mode::Full
                } else {
                    Mode::Basic
                }
            }
            other => other,
        }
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

/// Bare module specifiers the full-mode host can register (ADR 006 built-in
/// modules): non-empty, outside the reserved `korvid` namespace, `/`-separated
/// safe segments.
pub fn is_valid_host_module(specifier: &str) -> bool {
    if specifier.is_empty() || specifier == "korvid" || specifier.starts_with("korvid/") {
        return false;
    }
    specifier.split('/').all(|segment| {
        !segment.is_empty()
            && segment != "."
            && segment != ".."
            && segment
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '$'))
    })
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
mode = "basic"
include = ["src/**", "assets/**", "extra/*.json"]

[capabilities]
fs = "data"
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
        assert_eq!(manifest.build.mode, Mode::Basic);
        assert_eq!(manifest.build.include, ["src/**", "assets/**", "extra/*.json"]);
        assert_eq!(manifest.capabilities.fs, FsSetting::Rooted("data".to_owned()));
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
        assert_eq!(manifest.build.mode, Mode::Auto);
        assert_eq!(manifest.build.include, ["src/**", "assets/**"]);
        assert_eq!(manifest.capabilities.fs, FsSetting::Full);
        assert!(manifest.full.is_none());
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
    fn rejects_unknown_keys_and_capabilities() {
        for text in [
            "[package]\nname = \"demo\"\nbogus = 1\n",
            "[package]\nname = \"demo\"\n[build]\nunknown = true\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnetwork = true\n",
            "[package]\nname = \"demo\"\n[full]\nmystery = 1\n",
        ] {
            assert!(Manifest::parse(text).is_err(), "{text} should be rejected");
        }
    }

    #[test]
    fn mode_auto_resolves_from_the_host_section() {
        let plain = match Manifest::parse("[package]\nname = \"demo\"\n") {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(plain.resolved_mode(None), Mode::Basic);
        assert_eq!(plain.resolved_mode(Some(Mode::Full)), Mode::Full);
        assert_eq!(plain.resolved_mode(Some(Mode::Basic)), Mode::Basic);

        let host = match Manifest::parse("[package]\nname = \"demo\"\n[full]\nhost = \"rust\"\n") {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(host.resolved_mode(None), Mode::Full);
        assert_eq!(host.resolved_mode(Some(Mode::Basic)), Mode::Basic);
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
            ("[package]\nname = \"demo\"\n[full]\nhost = \"\"\n", "full.host"),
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
    fn parses_full_host_modules_features_and_korvid_source() {
        let manifest = match Manifest::parse(
            "[package]\nname = \"demo\"\n[full]\nhost = \"rust\"\nfeatures = [\"wasm\", \"extra\"]\nmodules = [\"host_info\", \"vendor/native\"]\nkorvid = { git = \"https://github.com/sdgoij/korvid\", rev = \"abc123\" }\n",
        ) {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        let full = match &manifest.full {
            Some(full) => full,
            None => panic!("missing full section"),
        };
        assert_eq!(full.host.as_deref(), Some("rust"));
        assert_eq!(full.features, ["wasm", "extra"]);
        assert_eq!(full.modules, ["host_info", "vendor/native"]);
        let korvid = match &full.korvid {
            Some(korvid) => korvid,
            None => panic!("missing korvid source"),
        };
        assert_eq!(korvid.git.as_deref(), Some("https://github.com/sdgoij/korvid"));
        assert_eq!(korvid.rev.as_deref(), Some("abc123"));
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn rejects_invalid_full_sections() {
        let cases = [
            (
                "[package]\nname = \"demo\"\n[full]\nmodules = [\"korvid\"]\n",
                "full.modules",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nmodules = [\"korvid/test\"]\n",
                "full.modules",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nmodules = [\"bad name\"]\n",
                "full.modules",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nmodules = [\"a\", \"a\"]\n",
                "more than once",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nfeatures = [\"\"]\n",
                "full.features",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nfeatures = [\"a\", \"a\"]\n",
                "more than once",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nkorvid = { rev = \"abc\" }\n",
                "exactly one of path, git or version",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nkorvid = { path = \"a\", version = \"0.1.0\" }\n",
                "exactly one of path, git or version",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nkorvid = { path = \"a\", rev = \"abc\" }\n",
                "rev only applies with",
            ),
            (
                "[package]\nname = \"demo\"\n[full]\nkorvid = { version = \"\" }\n",
                "must not be empty",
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
