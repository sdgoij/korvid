//! The JSON-serializable resolved import table (ADR 026).
//!
//! `crates/deps` precomputes bare-specifier resolution during `korvid
//! install`/`check`. The runtime carries the table in `Bundle`/`DiskConfig`
//! and `ModuleResolver` consults it after built-ins and manifest aliases so
//! disk execution and compiled builds resolve package imports identically.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::paths;

/// Virtual-store root shared with the CLI package graph (ADR 026).
const VIRTUAL_STORE_ROOT: &str = "node_modules/.korvid/";

/// Bare import targets for the app root and each package instance.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedImports {
    #[serde(default)]
    pub root: BTreeMap<String, String>,
    #[serde(default)]
    pub packages: Vec<ResolvedPackageImports>,
}

/// Bare import targets for files under one package instance's virtual prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedPackageImports {
    pub prefix: String,
    #[serde(default)]
    pub imports: BTreeMap<String, String>,
}

impl ResolvedImports {
    /// Resolve a bare `specifier` written in `referrer`. A referrer inside a
    /// package instance uses only that instance's import map (never the root
    /// map); the longest matching prefix wins. A referrer under the virtual
    /// package store with no recorded package entry also never consults the
    /// root map.
    pub fn resolve(&self, referrer: Option<&str>, specifier: &str) -> Option<&str> {
        let Some(referrer) = referrer else {
            return self.root.get(specifier).map(String::as_str);
        };
        if let Some(package) = self
            .packages
            .iter()
            .filter(|package| referrer.starts_with(&package.prefix))
            .max_by_key(|package| package.prefix.len())
        {
            return package.imports.get(specifier).map(String::as_str);
        }
        if referrer.starts_with(VIRTUAL_STORE_ROOT) {
            return None;
        }
        self.root.get(specifier).map(String::as_str)
    }

    /// Whether the table carries no entries at all.
    pub fn is_empty(&self) -> bool {
        self.root.is_empty() && self.packages.is_empty()
    }

    /// Reject malformed entries before the table reaches module resolution.
    pub fn validate(&self) -> Result<(), String> {
        validate_import_map("resolved import table root", &self.root)?;
        let mut prefixes = BTreeSet::new();
        for package in &self.packages {
            validate_prefix(&package.prefix)?;
            if !prefixes.insert(package.prefix.as_str()) {
                return Err(format!(
                    "resolved import table has duplicate package prefix `{}`",
                    package.prefix
                ));
            }
            validate_import_map(
                &format!("resolved import table for package prefix `{}`", package.prefix),
                &package.imports,
            )?;
        }
        Ok(())
    }
}

fn validate_import_map(label: &str, imports: &BTreeMap<String, String>) -> Result<(), String> {
    for (specifier, target) in imports {
        if specifier.is_empty() {
            return Err(format!("{label} contains an empty specifier"));
        }
        if !paths::is_canonical_bundle_path(target) {
            return Err(format!(
                "{label} target `{target}` for `{specifier}` is not a project-relative canonical path"
            ));
        }
    }
    Ok(())
}

fn validate_prefix(prefix: &str) -> Result<(), String> {
    if prefix.is_empty() {
        return Err("resolved import table has an empty package prefix".to_owned());
    }
    if prefix.contains('\\') {
        return Err(format!(
            "resolved import table package prefix `{prefix}` must use `/` separators"
        ));
    }
    if prefix.starts_with('/') {
        return Err(format!(
            "resolved import table package prefix `{prefix}` must be a project-relative path"
        ));
    }
    let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
    if trimmed.is_empty() || trimmed.split('/').any(|segment| matches!(segment, "" | "." | "..")) {
        return Err(format!(
            "resolved import table package prefix `{prefix}` must not contain empty, `.` or `..` segments"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ResolvedImports {
        ResolvedImports {
            root: BTreeMap::from([
                (
                    "zustand".to_owned(),
                    "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/esm/index.mjs".to_owned(),
                ),
                ("only-root".to_owned(), "src/root-only.js".to_owned()),
            ]),
            packages: vec![
                ResolvedPackageImports {
                    prefix: "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/".to_owned(),
                    imports: BTreeMap::from([
                        (
                            "use-sync-external-store/shim".to_owned(),
                            "node_modules/.korvid/use-sync-external-store@1.2.0/node_modules/use-sync-external-store/shim/index.js"
                                .to_owned(),
                        ),
                        ("nested".to_owned(), "node_modules/.korvid/nested@1.0.0/node_modules/nested/index.js".to_owned()),
                    ]),
                },
                ResolvedPackageImports {
                    prefix: "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/esm/".to_owned(),
                    imports: BTreeMap::from([(
                        "nested".to_owned(),
                        "node_modules/.korvid/deep-nested@1.0.0/node_modules/deep-nested/index.js".to_owned(),
                    )]),
                },
            ],
        }
    }

    #[test]
    fn round_trips_the_documented_json_shape() -> Result<(), String> {
        let table = sample();
        let json = serde_json::to_string(&table).map_err(|error| error.to_string())?;
        let value: serde_json::Value = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(
            value["root"]["zustand"],
            "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/esm/index.mjs"
        );
        assert_eq!(
            value["packages"][0]["prefix"],
            "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/"
        );
        assert_eq!(
            value["packages"][0]["imports"]["use-sync-external-store/shim"],
            "node_modules/.korvid/use-sync-external-store@1.2.0/node_modules/use-sync-external-store/shim/index.js"
        );
        let parsed: ResolvedImports = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, table);
        let defaulted: ResolvedImports =
            serde_json::from_str(r#"{"root":{},"packages":[{"prefix":"pkg/"}]}"#).map_err(|error| error.to_string())?;
        assert_eq!(
            defaulted,
            ResolvedImports {
                root: BTreeMap::new(),
                packages: vec![ResolvedPackageImports {
                    prefix: "pkg/".to_owned(),
                    imports: BTreeMap::new(),
                }],
            }
        );
        Ok(())
    }

    #[test]
    fn resolves_root_and_package_specifiers_with_longest_prefix() {
        let table = sample();
        assert_eq!(
            table.resolve(Some("src/main.js"), "zustand"),
            Some("node_modules/.korvid/zustand@5.0.0/node_modules/zustand/esm/index.mjs")
        );
        assert_eq!(
            table.resolve(None, "zustand"),
            table.root.get("zustand").map(String::as_str)
        );
        assert_eq!(
            table.resolve(
                Some("node_modules/.korvid/zustand@5.0.0/node_modules/zustand/index.js"),
                "use-sync-external-store/shim"
            ),
            Some(
                "node_modules/.korvid/use-sync-external-store@1.2.0/node_modules/use-sync-external-store/shim/index.js"
            )
        );
        assert_eq!(
            table.resolve(
                Some("node_modules/.korvid/zustand@5.0.0/node_modules/zustand/esm/hooks.js"),
                "nested"
            ),
            Some("node_modules/.korvid/deep-nested@1.0.0/node_modules/deep-nested/index.js")
        );
    }

    #[test]
    fn unlisted_virtual_package_referrers_never_fall_back_to_the_root_map() {
        let table = sample();
        let referrer = "node_modules/.korvid/unlisted@1.0.0/node_modules/unlisted/index.js";
        assert_eq!(table.resolve(Some(referrer), "only-root"), None);
        assert_eq!(table.resolve(Some(referrer), "zustand"), None);
        assert_eq!(
            table.resolve(Some("node_modules/.korvid-other/index.js"), "only-root"),
            Some("src/root-only.js")
        );
    }

    #[test]
    fn package_referrers_never_fall_back_to_the_root_map() {
        let table = sample();
        assert_eq!(
            table.resolve(
                Some("node_modules/.korvid/zustand@5.0.0/node_modules/zustand/index.js"),
                "only-root"
            ),
            None
        );
        assert_eq!(
            table.resolve(
                Some("node_modules/.korvid/zustand@5.0.0/node_modules/zustand/index.js"),
                "zustand"
            ),
            None
        );
        assert_eq!(
            table.resolve(Some("src/main.js"), "only-root"),
            Some("src/root-only.js")
        );
    }

    #[test]
    fn accepts_a_valid_table_and_empty_tables() {
        assert!(ResolvedImports::default().validate().is_ok());
        assert!(ResolvedImports::default().is_empty());
        assert!(!sample().is_empty());
        assert!(sample().validate().is_ok());
        let trailingless = ResolvedImports {
            root: BTreeMap::new(),
            packages: vec![ResolvedPackageImports {
                prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg".to_owned(),
                imports: BTreeMap::new(),
            }],
        };
        assert!(trailingless.validate().is_ok());
    }

    #[test]
    fn rejects_malformed_targets_prefixes_and_duplicates() {
        for target in [
            "",
            "/abs.js",
            "../escape.js",
            "src/../main.js",
            "src//main.js",
            "src\\main.js",
        ] {
            let table = ResolvedImports {
                root: BTreeMap::from([("pkg".to_owned(), target.to_owned())]),
                packages: Vec::new(),
            };
            let error = match table.validate() {
                Ok(()) => panic!("target `{target}` should be rejected"),
                Err(error) => error,
            };
            assert!(error.contains("canonical path"), "{error}");
        }
        for prefix in ["", "/abs/", "a//b/", "a/./b/", "a/../b/", "a\\b/"] {
            let table = ResolvedImports {
                root: BTreeMap::new(),
                packages: vec![ResolvedPackageImports {
                    prefix: prefix.to_owned(),
                    imports: BTreeMap::new(),
                }],
            };
            let error = match table.validate() {
                Ok(()) => panic!("prefix `{prefix}` should be rejected"),
                Err(error) => error,
            };
            assert!(error.contains("prefix"), "{error}");
        }
        let duplicate = ResolvedImports {
            root: BTreeMap::new(),
            packages: vec![
                ResolvedPackageImports {
                    prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
                    imports: BTreeMap::new(),
                },
                ResolvedPackageImports {
                    prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
                    imports: BTreeMap::new(),
                },
            ],
        };
        let error = match duplicate.validate() {
            Ok(()) => panic!("duplicate prefixes should be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("duplicate package prefix"), "{error}");

        let empty_root = ResolvedImports {
            root: BTreeMap::from([(String::new(), "src/a.js".to_owned())]),
            packages: Vec::new(),
        };
        assert!(empty_root.validate().is_err());
        let empty_package = ResolvedImports {
            root: BTreeMap::new(),
            packages: vec![ResolvedPackageImports {
                prefix: "node_modules/.korvid/pkg@1.0.0/node_modules/pkg/".to_owned(),
                imports: BTreeMap::from([(String::new(), "src/a.js".to_owned())]),
            }],
        };
        assert!(empty_package.validate().is_err());
    }
}
