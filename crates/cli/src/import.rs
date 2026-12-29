//! `korvid import package.json`: merge root npm dependency maps into
//! `korvid.toml` with `toml_edit`, preserving comments and formatting (ADR 026).
//!
//! The import is one-way and explicit: it reads only a root `package.json` and
//! `korvid.toml`, writes only `korvid.toml`, and never installs or touches
//! `korvid.lock`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use thiserror::Error;
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value, value};

use crate::manifest::{self, MANIFEST_FILE, Manifest};

/// The only root file the import reads, by literal name.
pub const PACKAGE_JSON_FILE: &str = "package.json";

/// Options for `korvid import package.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportOptions {
    /// Print the merged manifest without writing `korvid.toml`.
    pub dry_run: bool,
    /// Replace conflicting entries in `korvid.toml` instead of failing.
    pub overwrite: bool,
}

/// The result of a package.json import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportOutcome {
    /// The merged manifest text.
    pub merged: String,
    /// Whether dependency entries were added or updated.
    pub changed: bool,
    /// New entries inserted into `korvid.toml`.
    pub added: usize,
    /// Existing entries replaced because `overwrite` was set.
    pub updated: usize,
    /// Existing entries that already matched semantically.
    pub unchanged: usize,
}

#[derive(Debug, Error)]
pub enum ImportError {
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    PackageJson(#[from] deps::DepError),
    #[error("cannot parse korvid.toml: {0}")]
    ManifestParse(String),
    #[error("invalid korvid.toml: {0}")]
    ManifestInvalid(String),
    #[error("invalid package name in `{field}.{package}`: npm package names are `name` or `@scope/name`")]
    InvalidName { field: String, package: String },
    #[error(
        "unsupported dependency spec in `{field}.{package}`: `{value}`; only registry ranges/tags are supported (non-registry specifiers such as file:, link:, workspace:, git+, URL and npm: aliases are not imported)"
    )]
    UnsupportedSpec {
        field: String,
        package: String,
        value: String,
    },
    #[error(
        "invalid dependency range in `{field}.{package}`: `{value}`; only registry ranges/tags are supported ({reason})"
    )]
    InvalidRange {
        field: String,
        package: String,
        value: String,
        reason: String,
    },
    #[error(
        "dependency `{package}` in [{section}] conflicts with package.json: korvid.toml has {existing}, package.json has {incoming}; pass `--overwrite` to replace it"
    )]
    Conflict {
        section: String,
        package: String,
        existing: String,
        incoming: String,
    },
}

/// Range/tag declarations that are actually non-registry specifiers. npm's
/// `file:`, `link:`, `workspace:`, git and URL tarballs and `npm:` aliases are
/// out of scope for the manifest importer (ADR 026).
const NON_REGISTRY_PREFIXES: &[&str] = &[
    "file:",
    "link:",
    "workspace:",
    "git+",
    "git:",
    "github:",
    "http:",
    "https:",
    "npm:",
    "./",
    "../",
    "/",
    "\\",
];

#[derive(Debug, Clone, PartialEq, Eq)]
struct DesiredSpec {
    version: String,
    optional: bool,
}

impl DesiredSpec {
    fn runtime(version: &str, optional: bool) -> Self {
        Self {
            version: version.to_owned(),
            optional,
        }
    }

    fn dev(version: &str) -> Self {
        Self::runtime(version, false)
    }
}

#[derive(Debug, Default)]
struct Counts {
    added: usize,
    updated: usize,
    unchanged: usize,
}

/// Import `<root>/package.json` into `<root>/korvid.toml`.
///
/// Reads only those two files. Writes `korvid.toml` only when the merge changed
/// entries and `dry_run` is false; never creates or edits `korvid.lock`.
pub fn import_package_json(root: &Path, options: ImportOptions) -> Result<ImportOutcome, ImportError> {
    let package_path = root.join(PACKAGE_JSON_FILE);
    let manifest_path = root.join(MANIFEST_FILE);
    let package_text = std::fs::read_to_string(&package_path).map_err(|source| ImportError::Read {
        path: package_path,
        source,
    })?;
    let manifest_text = std::fs::read_to_string(&manifest_path).map_err(|source| ImportError::Read {
        path: manifest_path.clone(),
        source,
    })?;
    let outcome = merge_package_json(&manifest_text, &package_text, options.overwrite)?;
    if !options.dry_run && outcome.changed {
        std::fs::write(&manifest_path, &outcome.merged).map_err(|source| ImportError::Write {
            path: manifest_path,
            source,
        })?;
    }
    Ok(outcome)
}

/// Merge root `package.json` dependency maps into `korvid.toml` text.
///
/// Runtime maps (`dependencies`, `optionalDependencies`) map to
/// `[dependencies]`; `devDependencies` maps to `[dev.dependencies]`. Following
/// npm, `optionalDependencies` overrides `dependencies` for the same name, and
/// a package that appears in both a runtime map and `devDependencies` keeps the
/// runtime entry (the dev duplicate is skipped).
pub fn merge_package_json(
    manifest_text: &str,
    package_json_text: &str,
    overwrite: bool,
) -> Result<ImportOutcome, ImportError> {
    let package = deps::parse_root_dependencies(package_json_text)?;
    validate_map(&package.dependencies, "dependencies")?;
    validate_map(&package.optional_dependencies, "optionalDependencies")?;
    validate_map(&package.dev_dependencies, "devDependencies")?;

    let mut runtime = BTreeMap::new();
    for (name, range) in &package.dependencies {
        runtime.insert(name.clone(), DesiredSpec::runtime(range, false));
    }
    // npm's optionalDependencies overrides dependencies for the same name.
    for (name, range) in &package.optional_dependencies {
        runtime.insert(name.clone(), DesiredSpec::runtime(range, true));
    }
    let dev: BTreeMap<String, DesiredSpec> = package
        .dev_dependencies
        .iter()
        .filter(|(name, _)| !runtime.contains_key(*name))
        .map(|(name, range)| (name.clone(), DesiredSpec::dev(range)))
        .collect();

    let mut doc: DocumentMut = manifest_text
        .parse()
        .map_err(|error: toml_edit::TomlError| ImportError::ManifestParse(error.to_string()))?;
    let mut counts = Counts::default();
    apply_runtime(&mut doc, &runtime, overwrite, &mut counts)?;
    apply_dev(&mut doc, &dev, overwrite, &mut counts)?;

    let merged = doc.to_string();
    let manifest = Manifest::parse(&merged).map_err(ImportError::ManifestInvalid)?;
    manifest
        .validate()
        .map_err(|error| ImportError::ManifestInvalid(error.to_string()))?;

    Ok(ImportOutcome {
        merged,
        changed: counts.added > 0 || counts.updated > 0,
        added: counts.added,
        updated: counts.updated,
        unchanged: counts.unchanged,
    })
}

fn validate_map(map: &BTreeMap<String, String>, field: &str) -> Result<(), ImportError> {
    for (name, value) in map {
        if !manifest::is_valid_npm_package_name(name) {
            return Err(ImportError::InvalidName {
                field: field.to_owned(),
                package: name.clone(),
            });
        }
        if is_non_registry_spec(value) {
            return Err(ImportError::UnsupportedSpec {
                field: field.to_owned(),
                package: name.clone(),
                value: value.clone(),
            });
        }
        if let Err(error) = deps::validate_range(value) {
            let reason = match error {
                deps::DepError::SemverRange { message, .. } => message,
                other => other.to_string(),
            };
            return Err(ImportError::InvalidRange {
                field: field.to_owned(),
                package: name.clone(),
                value: value.clone(),
                reason,
            });
        }
    }
    Ok(())
}

fn is_non_registry_spec(value: &str) -> bool {
    let candidate = value.trim_start().to_ascii_lowercase();
    NON_REGISTRY_PREFIXES.iter().any(|prefix| candidate.starts_with(prefix))
}

fn apply_runtime(
    doc: &mut DocumentMut,
    desired: &BTreeMap<String, DesiredSpec>,
    overwrite: bool,
    counts: &mut Counts,
) -> Result<(), ImportError> {
    if desired.is_empty() {
        return Ok(());
    }
    let root = doc.as_table_mut();
    let item = root.entry("dependencies").or_insert_with(|| Item::Table(Table::new()));
    let table = match item {
        Item::Table(table) => table as &mut dyn TableLike,
        Item::Value(Value::InlineTable(table)) => table as &mut dyn TableLike,
        _ => {
            return Err(ImportError::ManifestInvalid(
                "`dependencies` must be a table".to_owned(),
            ));
        }
    };
    for (name, spec) in desired {
        apply_entry(table, name, spec, "dependencies", overwrite, counts)?;
    }
    Ok(())
}

fn apply_dev(
    doc: &mut DocumentMut,
    desired: &BTreeMap<String, DesiredSpec>,
    overwrite: bool,
    counts: &mut Counts,
) -> Result<(), ImportError> {
    if desired.is_empty() {
        return Ok(());
    }
    let root = doc.as_table_mut();
    let dev_item = root.entry("dev").or_insert_with(|| {
        let mut table = Table::new();
        // Keep only `[dev.dependencies]` visible when there was no `[dev]`
        // section before.
        table.set_implicit(true);
        Item::Table(table)
    });
    let Some(dev_table) = dev_item.as_table_mut() else {
        return Err(ImportError::ManifestInvalid("`dev` must be a table".to_owned()));
    };
    let dependencies_item = dev_table
        .entry("dependencies")
        .or_insert_with(|| Item::Table(Table::new()));
    let table = match dependencies_item {
        Item::Table(table) => table as &mut dyn TableLike,
        Item::Value(Value::InlineTable(table)) => table as &mut dyn TableLike,
        _ => {
            return Err(ImportError::ManifestInvalid(
                "`dev.dependencies` must be a table".to_owned(),
            ));
        }
    };
    for (name, spec) in desired {
        apply_entry(table, name, spec, "dev.dependencies", overwrite, counts)?;
    }
    Ok(())
}

fn apply_entry(
    table: &mut dyn TableLike,
    name: &str,
    desired: &DesiredSpec,
    section: &str,
    overwrite: bool,
    counts: &mut Counts,
) -> Result<(), ImportError> {
    let existing = table.get(name).map(interpret_existing);
    match existing {
        None => {
            table.insert(name, desired_item(desired));
            counts.added += 1;
            Ok(())
        }
        Some(Ok(spec)) if spec == *desired => {
            counts.unchanged += 1;
            Ok(())
        }
        Some(Ok(spec)) => {
            if !overwrite {
                return Err(ImportError::Conflict {
                    section: section.to_owned(),
                    package: name.to_owned(),
                    existing: format_spec(&spec),
                    incoming: format_spec(desired),
                });
            }
            table.insert(name, desired_item(desired));
            counts.updated += 1;
            Ok(())
        }
        Some(Err(raw)) => {
            if !overwrite {
                return Err(ImportError::Conflict {
                    section: section.to_owned(),
                    package: name.to_owned(),
                    existing: raw,
                    incoming: format_spec(desired),
                });
            }
            table.insert(name, desired_item(desired));
            counts.updated += 1;
            Ok(())
        }
    }
}

fn interpret_existing(item: &Item) -> Result<DesiredSpec, String> {
    if let Some(version) = item.as_str() {
        return Ok(DesiredSpec::runtime(version, false));
    }
    let Some(table) = item.as_table_like() else {
        return Err(item.to_string().trim().to_owned());
    };
    let mut version: Option<String> = None;
    let mut optional: Option<bool> = None;
    let mut unknown_key = false;
    for (key, value) in table.iter() {
        match key {
            "version" => match value.as_str() {
                Some(text) => version = Some(text.to_owned()),
                None => return Err(item.to_string().trim().to_owned()),
            },
            "optional" => match value.as_bool() {
                Some(flag) => optional = Some(flag),
                None => return Err(item.to_string().trim().to_owned()),
            },
            _ => unknown_key = true,
        }
    }
    match (unknown_key, version) {
        (false, Some(version)) => Ok(DesiredSpec {
            version,
            optional: optional.unwrap_or(false),
        }),
        _ => Err(item.to_string().trim().to_owned()),
    }
}

fn desired_item(spec: &DesiredSpec) -> Item {
    if spec.optional {
        let mut table = InlineTable::new();
        table.insert("version", Value::from(spec.version.clone()));
        table.insert("optional", Value::from(true));
        Item::Value(Value::InlineTable(table))
    } else {
        value(spec.version.clone())
    }
}

fn format_spec(spec: &DesiredSpec) -> String {
    if spec.optional {
        format!("{{ version = {:?}, optional = true }}", spec.version)
    } else {
        format!("{:?}", spec.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE_MANIFEST: &str = "\
# Project manifest comment.
[package]
name = \"demo\"
entry = \"src/main.js\"

[modules]
\"react\" = \"src/vendor/react.js\"

[dev.modules]
# keep this dev module comment
\"react\" = \"src/vendor/react.dev.js\"
";

    fn merge(manifest: &str, package_json: &str, overwrite: bool) -> Result<ImportOutcome, ImportError> {
        merge_package_json(manifest, package_json, overwrite)
    }

    #[test]
    fn maps_dependencies_dev_and_optional_with_optional_winning() -> Result<(), String> {
        let package_json = r#"{
            "name": "demo",
            "dependencies": {
                "zustand": "^5.0.0",
                "sharp": "^0.32",
                "react": "^19.0.0"
            },
            "optionalDependencies": {
                "sharp": "^0.33"
            },
            "devDependencies": {
                "vitest": "^2.0.0",
                "react": "^18.0.0"
            }
        }"#;
        let outcome = merge(BASE_MANIFEST, package_json, false).map_err(|error| error.to_string())?;
        assert_eq!(outcome.added, 4, "react, sharp, zustand and vitest");
        assert_eq!(outcome.updated, 0);
        assert_eq!(outcome.unchanged, 0);
        assert!(outcome.changed);
        assert!(outcome.merged.contains("# Project manifest comment."));
        assert!(outcome.merged.contains("# keep this dev module comment"));
        assert!(outcome.merged.contains("[modules]"));
        assert!(outcome.merged.contains("[dev.modules]"));
        assert!(outcome.merged.contains("zustand = \"^5.0.0\""));
        assert!(outcome.merged.contains("react = \"^19.0.0\""));
        assert!(
            outcome
                .merged
                .contains("sharp = { version = \"^0.33\", optional = true }"),
            "{}",
            outcome.merged
        );
        assert!(outcome.merged.contains("[dev.dependencies]"));
        assert!(outcome.merged.contains("vitest = \"^2.0.0\""));
        let manifest = Manifest::parse(&outcome.merged)?;
        manifest.validate().map_err(|error| error.to_string())?;
        assert!(
            !manifest.dev.dependencies.contains_key("react"),
            "runtime entry must win over devDependencies: {}",
            outcome.merged
        );
        assert_eq!(
            manifest
                .dependencies
                .get("sharp")
                .map(|spec| (spec.version.as_str(), spec.optional)),
            Some(("^0.33", true))
        );
        assert_eq!(
            manifest.dev.dependencies.get("vitest").map(String::as_str),
            Some("^2.0.0")
        );
        Ok(())
    }

    #[test]
    fn preserves_existing_minimal_manifest_and_does_not_create_empty_sections() -> Result<(), String> {
        let manifest_text = "[package]\nname = \"demo\"\n# trailing comment\n";
        let package_json = r#"{"name": "demo", "version": "1.0.0", "scripts": {"dev": "korvid dev"}}"#;
        let outcome = merge(manifest_text, package_json, false).map_err(|error| error.to_string())?;
        assert!(!outcome.changed);
        assert_eq!(outcome.added, 0);
        assert_eq!(outcome.updated, 0);
        assert_eq!(outcome.unchanged, 0);
        assert!(!outcome.merged.contains("[dependencies]"));
        assert!(!outcome.merged.contains("[dev.dependencies]"));
        assert!(outcome.merged.contains("# trailing comment"));
        Ok(())
    }

    #[test]
    fn creates_dev_dependencies_when_dev_table_has_only_modules() -> Result<(), String> {
        let manifest_text = "\
[package]
name = \"demo\"

[dev]
# no dependencies subtable yet
";
        let package_json = r#"{"devDependencies": {"vitest": "^2.0.0"}}"#;
        let outcome = merge(manifest_text, package_json, false).map_err(|error| error.to_string())?;
        assert_eq!(outcome.added, 1);
        assert!(outcome.merged.contains("[dev.dependencies]"), "{}", outcome.merged);
        assert!(outcome.merged.contains("vitest = \"^2.0.0\""), "{}", outcome.merged);
        let manifest = Manifest::parse(&outcome.merged)?;
        manifest.validate().map_err(|error| error.to_string())?;
        assert_eq!(
            manifest.dev.dependencies.get("vitest").map(String::as_str),
            Some("^2.0.0")
        );
        Ok(())
    }

    #[test]
    fn identical_entries_are_no_ops_including_representation_normalization() -> Result<(), String> {
        let manifest_text = "\
[package]
name = \"demo\"

[dependencies]
# existing comment
zustand = \"^5.0.0\"
sharp = { version = \"^0.33\" }
already_optional = { version = \"^1\", optional = false }

[dev.dependencies]
vitest = \"^2.0.0\"
";
        let package_json = r#"{
            "dependencies": {
                "zustand": "^5.0.0",
                "sharp": "^0.33",
                "already_optional": "^1"
            },
            "devDependencies": {
                "vitest": "^2.0.0"
            }
        }"#;
        let outcome = merge(manifest_text, package_json, false).map_err(|error| error.to_string())?;
        assert!(!outcome.changed);
        assert_eq!(outcome.added, 0);
        assert_eq!(outcome.updated, 0);
        assert_eq!(outcome.unchanged, 4);
        assert!(outcome.merged.contains("# existing comment"));
        assert!(outcome.merged.contains("sharp = { version = \"^0.33\" }"));
        assert!(
            outcome
                .merged
                .contains("already_optional = { version = \"^1\", optional = false }")
        );
        Ok(())
    }

    #[test]
    fn conflicts_without_overwrite_and_replaces_with_overwrite() -> Result<(), String> {
        let manifest_text = "\
[package]
name = \"demo\"

[dependencies]
zustand = \"^4.0.0\"
sharp = \"^0.32\"
";
        let package_json = r#"{
            "dependencies": {
                "zustand": "^5.0.0",
                "sharp": "^0.32"
            },
            "optionalDependencies": {
                "sharp": "^0.33"
            }
        }"#;
        let error = match merge(manifest_text, package_json, false) {
            Ok(_) => return Err("conflict should fail without overwrite".to_owned()),
            Err(error) => error,
        };
        assert!(matches!(error, ImportError::Conflict { .. }), "{error:?}");
        let message = error.to_string();
        assert!(message.contains("sharp"), "{message}");
        assert!(message.contains("^0.32"), "{message}");
        assert!(message.contains("^0.33"), "{message}");
        assert!(message.contains("--overwrite"), "{message}");
        let version_conflict = match merge(
            "[package]\nname = \"demo\"\n[dependencies]\nzustand = \"^4.0.0\"\n",
            r#"{"dependencies": {"zustand": "^5.0.0"}}"#,
            false,
        ) {
            Ok(_) => return Err("version conflict should fail without overwrite".to_owned()),
            Err(error) => error,
        };
        let version_message = version_conflict.to_string();
        assert!(version_message.contains("zustand"), "{version_message}");
        assert!(version_message.contains("^4.0.0"), "{version_message}");
        assert!(version_message.contains("^5.0.0"), "{version_message}");
        assert!(version_message.contains("--overwrite"), "{version_message}");

        let outcome = merge(manifest_text, package_json, true).map_err(|error| error.to_string())?;
        assert_eq!(outcome.added, 0);
        assert_eq!(outcome.updated, 2);
        assert_eq!(outcome.unchanged, 0);
        assert!(outcome.changed);
        assert!(outcome.merged.contains("zustand = \"^5.0.0\""));
        assert!(
            outcome
                .merged
                .contains("sharp = { version = \"^0.33\", optional = true }"),
            "{}",
            outcome.merged
        );
        assert!(!outcome.merged.contains("^4.0.0"));
        assert!(!outcome.merged.contains("^0.32"));
        let manifest = Manifest::parse(&outcome.merged)?;
        manifest.validate().map_err(|error| error.to_string())?;
        Ok(())
    }

    #[test]
    fn optional_flag_difference_is_a_conflict() -> Result<(), String> {
        let manifest_text = "[package]\nname = \"demo\"\n[dependencies]\nsharp = { version = \"^0.33\" }\n";
        let package_json = r#"{"optionalDependencies": {"sharp": "^0.33"}}"#;
        let error = match merge(manifest_text, package_json, false) {
            Ok(_) => return Err("optional difference should conflict".to_owned()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("sharp"), "{message}");
        assert!(message.contains("optional"), "{message}");
        Ok(())
    }

    #[test]
    fn unknown_inline_table_keys_conflict_unless_overwritten() -> Result<(), String> {
        let manifest_text = "[package]\nname = \"demo\"\n[dependencies]\nfoo = { version = \"^1\", extra = true }\n";
        let package_json = r#"{"dependencies": {"foo": "^1"}}"#;
        let error = match merge(manifest_text, package_json, false) {
            Ok(_) => return Err("unknown keys should conflict".to_owned()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("foo"), "{message}");
        assert!(message.contains("extra"), "{message}");
        let outcome = merge(manifest_text, package_json, true).map_err(|error| error.to_string())?;
        assert_eq!(outcome.updated, 1);
        assert!(outcome.merged.contains("foo = \"^1\""));
        Ok(())
    }

    #[test]
    fn rejects_non_registry_specs_with_named_errors() -> Result<(), String> {
        for spec in [
            "file:../local-pkg",
            "link:../local-pkg",
            "workspace:*",
            "git+https://github.com/a/b.git",
            "git://github.com/a/b.git",
            "github:a/b",
            "http://example.test/pkg.tgz",
            "https://example.test/pkg.tgz",
            "npm:aliased@^1.0.0",
            "./local",
            "../local",
            "/absolute/local",
            "\\absolute\\local",
            "FILE:../local-pkg",
        ] {
            let package_json = serde_json::json!({"dependencies": {"pkg": spec}}).to_string();
            let error = match merge("[package]\nname = \"demo\"\n", &package_json, false) {
                Ok(_) => return Err(format!("`{spec}` should be rejected")),
                Err(error) => error,
            };
            assert!(
                matches!(error, ImportError::UnsupportedSpec { .. }),
                "{spec}: {error:?}"
            );
            let message = error.to_string();
            assert!(message.contains("dependencies.pkg"), "{spec}: {message}");
            assert!(message.contains(spec), "{spec}: {message}");
            assert!(message.contains("registry ranges/tags"), "{spec}: {message}");
        }
        Ok(())
    }

    #[test]
    fn rejects_invalid_semver_ranges() -> Result<(), String> {
        for range in [">=", "^^1.0.0", "not a range!!"] {
            let package_json = serde_json::json!({"devDependencies": {"pkg": range}}).to_string();
            let error = match merge("[package]\nname = \"demo\"\n", &package_json, false) {
                Ok(_) => return Err(format!("`{range}` should be rejected")),
                Err(error) => error,
            };
            assert!(matches!(error, ImportError::InvalidRange { .. }), "{range}: {error:?}");
            let message = error.to_string();
            assert!(message.contains("devDependencies.pkg"), "{range}: {message}");
            assert!(message.contains("registry ranges/tags"), "{range}: {message}");
        }
        Ok(())
    }

    #[test]
    fn rejects_duplicate_names_across_sections_from_existing_manifest() -> Result<(), String> {
        let manifest_text = "[package]\nname = \"demo\"\n[dev.dependencies]\nreact = \"^18.0.0\"\n";
        let package_json = r#"{"dependencies": {"react": "^19.0.0"}}"#;
        let error = match merge(manifest_text, package_json, false) {
            Ok(_) => return Err("cross-section duplicate should fail validation".to_owned()),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("react"), "{message}");
        assert!(message.contains("both"), "{message}");
        Ok(())
    }

    #[test]
    fn dry_run_does_not_write_and_lockfile_is_untouched() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        let manifest_path = root.join(MANIFEST_FILE);
        let package_path = root.join(PACKAGE_JSON_FILE);
        let lock_path = root.join("korvid.lock");
        let manifest_text = "[package]\nname = \"demo\"\n";
        std::fs::write(&manifest_path, manifest_text).map_err(|error| error.to_string())?;
        std::fs::write(&package_path, r#"{"dependencies": {"zustand": "^5.0.0"}}"#)
            .map_err(|error| error.to_string())?;
        std::fs::write(&lock_path, "sentinel").map_err(|error| error.to_string())?;

        let dry = import_package_json(
            root,
            ImportOptions {
                dry_run: true,
                overwrite: false,
            },
        )
        .map_err(|error| error.to_string())?;
        assert!(dry.changed);
        assert!(dry.merged.contains("zustand = \"^5.0.0\""));
        assert_eq!(
            std::fs::read_to_string(&manifest_path).map_err(|error| error.to_string())?,
            manifest_text,
            "dry-run must not write korvid.toml"
        );
        assert_eq!(
            std::fs::read_to_string(&lock_path).map_err(|error| error.to_string())?,
            "sentinel",
            "import must not touch korvid.lock"
        );

        let written = import_package_json(root, ImportOptions::default()).map_err(|error| error.to_string())?;
        assert!(written.changed);
        assert_eq!(
            std::fs::read_to_string(&manifest_path).map_err(|error| error.to_string())?,
            written.merged
        );
        assert_eq!(
            std::fs::read_to_string(&lock_path).map_err(|error| error.to_string())?,
            "sentinel"
        );

        // Unchanged merge must not rewrite the file. The original text has no
        // trailing newline; toml_edit's serialization adds one, so a rewrite
        // would be observable.
        let unchanged_text = written.merged.trim_end_matches('\n');
        std::fs::write(&manifest_path, unchanged_text).map_err(|error| error.to_string())?;
        let again = import_package_json(root, ImportOptions::default()).map_err(|error| error.to_string())?;
        assert!(!again.changed);
        assert_eq!(
            std::fs::read_to_string(&manifest_path).map_err(|error| error.to_string())?,
            unchanged_text,
            "unchanged merge must not rewrite korvid.toml"
        );
        Ok(())
    }

    #[test]
    fn missing_files_report_read_errors_and_never_create_a_lockfile() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        let missing = match import_package_json(root, ImportOptions::default()) {
            Ok(_) => return Err("missing package.json should fail".to_owned()),
            Err(error) => error,
        };
        assert!(matches!(missing, ImportError::Read { .. }), "{missing:?}");
        assert!(missing.to_string().contains("package.json"), "{missing}");

        std::fs::write(
            root.join(PACKAGE_JSON_FILE),
            r#"{"dependencies": {"zustand": "^5.0.0"}}"#,
        )
        .map_err(|error| error.to_string())?;
        let missing_manifest = match import_package_json(root, ImportOptions::default()) {
            Ok(_) => return Err("missing korvid.toml should fail".to_owned()),
            Err(error) => error,
        };
        assert!(
            matches!(missing_manifest, ImportError::Read { .. }),
            "{missing_manifest:?}"
        );
        assert!(
            missing_manifest.to_string().contains("korvid.toml"),
            "{missing_manifest}"
        );

        std::fs::write(root.join(MANIFEST_FILE), "[package]\nname = \"demo\"\n").map_err(|error| error.to_string())?;
        import_package_json(root, ImportOptions::default()).map_err(|error| error.to_string())?;
        assert!(!root.join("korvid.lock").exists(), "import must not create korvid.lock");
        Ok(())
    }
}
