//! `package.json` parsing for dependency packages and the root import helper.
//!
//! Dependency packages are described by their own `package.json`; unknown
//! fields are ignored because npm packages carry far more metadata than Korvid
//! consumes. The root `package.json` is only an explicit one-way import source
//! for the three dependency maps (docs/dependencies.md).

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use crate::DepError;

/// The subset of a dependency package's `package.json` Korvid needs.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PackageJson {
    pub name: Option<String>,
    pub version: Option<String>,
    #[serde(rename = "type")]
    pub package_type: Option<String>,
    pub main: Option<String>,
    pub module: Option<String>,
    pub exports: Option<Value>,
    pub dependencies: BTreeMap<String, String>,
    pub dev_dependencies: BTreeMap<String, String>,
    pub optional_dependencies: BTreeMap<String, String>,
    pub peer_dependencies: BTreeMap<String, String>,
    pub peer_dependencies_meta: Option<Value>,
    pub os: Option<Vec<String>>,
    pub cpu: Option<Vec<String>>,
    pub libc: Option<Vec<String>>,
    pub scripts: BTreeMap<String, String>,
}

impl PackageJson {
    /// Parse a dependency package's `package.json` text, ignoring unknown
    /// fields.
    pub fn parse(text: &str) -> Result<Self, DepError> {
        serde_json::from_str(text).map_err(|error| DepError::PackageJson(error.to_string()))
    }

    /// The install-time lifecycle script names this package declares, in npm's
    /// deterministic order (`preinstall`, `install`, `postinstall`). Empty
    /// script values are ignored.
    pub fn lifecycle_scripts(&self) -> Vec<&str> {
        ["preinstall", "install", "postinstall"]
            .into_iter()
            .filter(|name| self.scripts.get(*name).is_some_and(|script| !script.trim().is_empty()))
            .collect()
    }
}

/// The dependency maps imported from a root `package.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootPackageDependencies {
    pub dependencies: BTreeMap<String, String>,
    pub dev_dependencies: BTreeMap<String, String>,
    pub optional_dependencies: BTreeMap<String, String>,
}

/// Read only `dependencies`, `devDependencies` and `optionalDependencies` from
/// a root `package.json`, ignoring every other field.
///
/// Each present map must be a JSON object whose values are strings. Absent
/// maps become empty; a non-object map or a non-string value is an error naming
/// the field.
pub fn parse_root_dependencies(text: &str) -> Result<RootPackageDependencies, DepError> {
    let value: Value =
        serde_json::from_str(text).map_err(|error| DepError::RootPackageJson(format!("invalid JSON: {error}")))?;
    let Some(object) = value.as_object() else {
        return Err(DepError::RootPackageJson("expected a JSON object".to_owned()));
    };
    Ok(RootPackageDependencies {
        dependencies: dependency_map(object.get("dependencies"), "dependencies")?,
        dev_dependencies: dependency_map(object.get("devDependencies"), "devDependencies")?,
        optional_dependencies: dependency_map(object.get("optionalDependencies"), "optionalDependencies")?,
    })
}

fn dependency_map(value: Option<&Value>, field: &str) -> Result<BTreeMap<String, String>, DepError> {
    let Some(value) = value else {
        return Ok(BTreeMap::new());
    };
    let Some(object) = value.as_object() else {
        return Err(DepError::RootPackageJson(format!(
            "`{field}` must be an object mapping package names to version ranges"
        )));
    };
    let mut dependencies = BTreeMap::new();
    for (name, range) in object {
        let Some(range) = range.as_str() else {
            return Err(DepError::RootPackageJson(format!(
                "`{field}.{name}` must be a string version range"
            )));
        };
        dependencies.insert(name.clone(), range.to_owned());
    }
    Ok(dependencies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dependency_package_fields_and_ignores_unknown() {
        let text = r#"{
            "name": "zustand",
            "version": "5.0.0",
            "type": "module",
            "main": "./dist/index.cjs",
            "module": "./dist/index.mjs",
            "exports": { ".": { "import": "./esm/index.mjs" } },
            "dependencies": { "use-sync-external-store": "1.2.0" },
            "devDependencies": { "typescript": "^5.0.0" },
            "optionalDependencies": { "fsevents": "^2.3.0" },
            "peerDependencies": { "react": ">=18" },
            "peerDependenciesMeta": { "react": { "optional": true } },
            "os": ["win32", "linux"],
            "cpu": ["x64"],
            "libc": ["glibc"],
            "scripts": { "build": "true" },
            "workspaces": ["packages/*"]
        }"#;
        let parsed = match PackageJson::parse(text) {
            Ok(parsed) => parsed,
            Err(error) => panic!("package.json should parse: {error}"),
        };
        assert_eq!(parsed.name.as_deref(), Some("zustand"));
        assert_eq!(parsed.version.as_deref(), Some("5.0.0"));
        assert_eq!(parsed.package_type.as_deref(), Some("module"));
        assert_eq!(parsed.main.as_deref(), Some("./dist/index.cjs"));
        assert_eq!(parsed.module.as_deref(), Some("./dist/index.mjs"));
        assert!(parsed.exports.is_some());
        assert_eq!(
            parsed.dependencies.get("use-sync-external-store").map(String::as_str),
            Some("1.2.0")
        );
        assert_eq!(
            parsed.dev_dependencies.get("typescript").map(String::as_str),
            Some("^5.0.0")
        );
        assert_eq!(
            parsed.optional_dependencies.get("fsevents").map(String::as_str),
            Some("^2.3.0")
        );
        assert_eq!(parsed.peer_dependencies.get("react").map(String::as_str), Some(">=18"));
        assert!(parsed.peer_dependencies_meta.is_some());
        assert_eq!(
            parsed.os.as_deref(),
            Some(["win32".to_owned(), "linux".to_owned()].as_slice())
        );
        assert_eq!(parsed.cpu.as_deref(), Some(["x64".to_owned()].as_slice()));
        assert_eq!(parsed.libc.as_deref(), Some(["glibc".to_owned()].as_slice()));
    }

    #[test]
    fn lifecycle_scripts_are_reported_in_install_order() {
        let parsed = PackageJson::parse(
            r#"{"scripts":{"postinstall":"node-gyp rebuild","preinstall":"echo pre","install":"  ","build":"tsc"}}"#,
        )
        .unwrap_or_else(|error| panic!("package.json should parse: {error}"));
        assert_eq!(parsed.lifecycle_scripts(), ["preinstall", "postinstall"]);
        let none = PackageJson::parse(r#"{"scripts":{"test":"mocha"}}"#)
            .unwrap_or_else(|error| panic!("package.json should parse: {error}"));
        assert!(none.lifecycle_scripts().is_empty());
    }

    #[test]
    fn dependency_package_defaults_and_malformed_json() {
        let parsed = match PackageJson::parse("{}") {
            Ok(parsed) => parsed,
            Err(error) => panic!("empty object should parse: {error}"),
        };
        assert!(parsed.name.is_none());
        assert!(parsed.dependencies.is_empty());
        match PackageJson::parse("{") {
            Err(DepError::PackageJson(message)) => assert!(!message.is_empty()),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("malformed JSON should fail"),
        }
    }

    #[test]
    fn parses_root_dependency_maps_and_ignores_other_fields() {
        let text = r#"{
            "name": "my-app",
            "version": "1.0.0",
            "dependencies": { "zustand": "^5.0.0" },
            "devDependencies": { "vitest": "^2.0.0" },
            "optionalDependencies": { "sharp": "^0.33" },
            "peerDependencies": { "react": "^19.0.0" },
            "scripts": { "dev": "korvid dev" }
        }"#;
        let root = match parse_root_dependencies(text) {
            Ok(root) => root,
            Err(error) => panic!("root package.json should parse: {error}"),
        };
        assert_eq!(root.dependencies.get("zustand").map(String::as_str), Some("^5.0.0"));
        assert_eq!(root.dev_dependencies.get("vitest").map(String::as_str), Some("^2.0.0"));
        assert_eq!(
            root.optional_dependencies.get("sharp").map(String::as_str),
            Some("^0.33")
        );
        assert!(!root.dependencies.contains_key("react"));
    }

    #[test]
    fn root_dependency_maps_default_to_empty_when_absent() {
        let root = match parse_root_dependencies(r#"{"name": "app"}"#) {
            Ok(root) => root,
            Err(error) => panic!("root without dependency maps should parse: {error}"),
        };
        assert!(root.dependencies.is_empty());
        assert!(root.dev_dependencies.is_empty());
        assert!(root.optional_dependencies.is_empty());
    }

    #[test]
    fn rejects_non_object_dependency_maps_and_non_string_values() {
        let cases = [
            (r#"{"dependencies": []}"#, "`dependencies` must be an object"),
            (r#"{"dependencies": {"a": 1}}"#, "`dependencies.a` must be a string"),
            (
                r#"{"devDependencies": "vitest"}"#,
                "`devDependencies` must be an object",
            ),
            (
                r#"{"optionalDependencies": {"sharp": null}}"#,
                "`optionalDependencies.sharp` must be a string",
            ),
        ];
        for (text, expected) in cases {
            match parse_root_dependencies(text) {
                Err(DepError::RootPackageJson(message)) => {
                    assert!(message.contains(expected), "{message} should contain {expected}");
                }
                Err(error) => panic!("unexpected error variant: {error}"),
                Ok(_) => panic!("`{text}` should be rejected"),
            }
        }
    }

    #[test]
    fn rejects_non_object_and_malformed_root_package_json() {
        match parse_root_dependencies("[]") {
            Err(DepError::RootPackageJson(message)) => {
                assert!(message.contains("expected a JSON object"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("array root should be rejected"),
        }
        match parse_root_dependencies("{") {
            Err(DepError::RootPackageJson(message)) => {
                assert!(message.contains("invalid JSON"), "{message}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("malformed JSON should be rejected"),
        }
    }
}
