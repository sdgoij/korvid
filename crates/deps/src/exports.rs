//! Pure package entry and `exports` resolution (docs/dependencies.md).
//!
//! This module turns a package's `package.json` `exports`, `module` and `main`
//! fields into a normalized package-relative POSIX path (no leading `./`).
//! It performs no filesystem access: callers pass an `exists` predicate that
//! answers whether a normalized package-relative path is present in the
//! package. Every resolved path is normalized before it reaches `exists`.
//!
//! Conditions (ADR 026):
//! - [`ExportKind::Import`] (ESM `import` lookups) has the base conditions
//!   `korvid` and `import`; [`ExportKind::Require`] (CommonJS `require`
//!   lookups) has `korvid` and `require`. Caller-supplied extras such as
//!   `browser` are appended after the base conditions.
//! - `types` is never active. In `Import` mode an extra `require` is ignored,
//!   and in `Require` mode an extra `import` is ignored, so the opposite
//!   module kind cannot be selected through manifest configuration.
//! - `default` always matches as a fallback. Condition object keys are checked
//!   in JSON property order (`serde_json` uses `preserve_order`), so the first
//!   active key in the object wins, not the first active base condition.
//!
//! `exports` shapes and failures:
//! - A string or array is root sugar and only matches subpath `"."`.
//! - An object with subpath keys must not mix in condition keys. Exact keys win
//!   over `*` patterns; among patterns, the longest prefix before `*` wins,
//!   then the longest key. At most one `*` per key is supported and trailing
//!   slash folder mappings are rejected instead of silently approximating them.
//! - A `null` reached from a condition key blocks that subpath immediately and
//!   does not fall through to later condition keys. Within an array, `null`,
//!   invalid targets and missing files are skipped so later entries can
//!   resolve; if no entry resolves, the last non-`NoMatch` failure is reported.
//! - `"exports": null` is treated as absent, matching Node, so `module`/`main`
//!   fallback still applies.
//!
//! Without `exports`:
//! - Root `"."` in `Import` mode tries `module`, then `main` (the documented
//!   bundler convention before `main`), then `index.js`/`index.mjs`/
//!   `index.json`. In `Require` mode it follows Node's CommonJS entry rule:
//!   `main` first and never the non-standard `module` field, then the same
//!   index fallback.
//! - Each field candidate tries the exact path, `.js`, `.mjs`, `.json`, then
//!   `/index.js`, `/index.mjs`, `/index.json`.
//! - A non-root subpath resolves directly under the package root with the same
//!   candidate search.

use std::cell::Cell;

use serde_json::{Map, Value};

use crate::DepError;
use crate::package_json::PackageJson;

const IMPORT_BASE_CONDITIONS: [&str; 2] = ["korvid", "import"];
const REQUIRE_BASE_CONDITIONS: [&str; 2] = ["korvid", "require"];
const IMPORT_IGNORED_CONDITIONS: [&str; 2] = ["require", "types"];
const REQUIRE_IGNORED_CONDITIONS: [&str; 2] = ["import", "types"];
const FALLBACK_EXTENSIONS: [&str; 4] = ["", ".js", ".mjs", ".json"];
const INDEX_EXTENSIONS: [&str; 3] = [".js", ".mjs", ".json"];

/// Which Node package-resolution condition set applies to a lookup (ADR 026).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    /// ESM import: active base conditions `korvid`, `import`.
    Import,
    /// CommonJS require: active base conditions `korvid`, `require`.
    Require,
}

impl ExportKind {
    fn base_conditions(self) -> &'static [&'static str] {
        match self {
            Self::Import => &IMPORT_BASE_CONDITIONS,
            Self::Require => &REQUIRE_BASE_CONDITIONS,
        }
    }

    fn ignores_extra(self, condition: &str) -> bool {
        let ignored: &[&str] = match self {
            Self::Import => &IMPORT_IGNORED_CONDITIONS,
            Self::Require => &REQUIRE_IGNORED_CONDITIONS,
        };
        ignored.contains(&condition)
    }
}

/// Split a bare package specifier into `(package_name, subpath)`.
///
/// The subpath is `"."` for the package root or `"./..."` for a subpath, for
/// example `"zustand/esm"` becomes `("zustand", "./esm")` and
/// `"@scope/name/sub"` becomes `("@scope/name", "./sub")`.
///
/// Returns `None` for empty, relative or absolute specifiers, invalid package
/// names (names must be lowercase npm-style segments, scoped names have
/// exactly one `/`), backslashes, whitespace/control characters, trailing or
/// empty segments, and `.`/`..` subpath segments.
pub fn split_package_specifier(specifier: &str) -> Option<(String, String)> {
    split_package_specifier_detailed(specifier).ok()
}

fn split_package_specifier_detailed(specifier: &str) -> Result<(String, String), String> {
    if specifier.is_empty() {
        return Err("specifier is empty".to_owned());
    }
    if specifier.contains('\\') {
        return Err("specifier must not contain backslashes".to_owned());
    }
    if specifier
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err("specifier must not contain whitespace or control characters".to_owned());
    }
    if specifier.starts_with('.') || specifier.starts_with('/') {
        return Err("specifier must be a bare package specifier".to_owned());
    }

    let mut segments = specifier.split('/');
    let first = match segments.next() {
        Some(first) => first,
        None => return Err("specifier is missing a package name".to_owned()),
    };
    let package_name = if let Some(scope) = first.strip_prefix('@') {
        validate_name_segment(scope)?;
        let Some(name) = segments.next() else {
            return Err(format!("scoped package `{first}` is missing a name"));
        };
        validate_name_segment(name)?;
        format!("{first}/{name}")
    } else {
        validate_name_segment(first)?;
        first.to_owned()
    };

    let mut subpath_segments = Vec::new();
    for segment in segments {
        validate_subpath_segment(segment)?;
        subpath_segments.push(segment);
    }
    let subpath = if subpath_segments.is_empty() {
        ".".to_owned()
    } else {
        format!("./{}", subpath_segments.join("/"))
    };
    Ok((package_name, subpath))
}

/// Resolve a package subpath through `exports`, or the `module`/`main`/`index`
/// fallback when `exports` is absent (or `null`).
///
/// `subpath` must be `"."` or a normalized `"./..."` path. `exists` receives
/// normalized package-relative paths with no leading `./` and returns whether
/// that file exists in the package.
pub fn resolve_package_subpath(
    package: &PackageJson,
    package_name: &str,
    subpath: &str,
    conditions: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Result<String, DepError> {
    resolve_package_subpath_for(ExportKind::Import, package, package_name, subpath, conditions, exists)
}

/// Resolve a package subpath through `exports`, or the `main`/`module`/`index`
/// fallback when `exports` is absent (or `null`), using the condition set for
/// `kind`.
pub fn resolve_package_subpath_for(
    kind: ExportKind,
    package: &PackageJson,
    package_name: &str,
    subpath: &str,
    conditions: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Result<String, DepError> {
    validate_subpath(subpath).map_err(|reason| DepError::InvalidPackageSubpath {
        package: package_name.to_owned(),
        subpath: subpath.to_owned(),
        reason,
    })?;
    let resolver = Resolver::new(kind, package, package_name, conditions, exists);
    match package.exports.as_ref() {
        None | Some(Value::Null) => resolver.resolve_without_exports(subpath),
        Some(exports) => resolver.resolve_exports(exports, subpath),
    }
}

/// Resolve a bare package specifier (for example `"zustand/esm"`) against a
/// parsed package, verifying that the specifier's package part matches
/// `package_name`.
pub fn resolve_package_specifier(
    package: &PackageJson,
    package_name: &str,
    specifier: &str,
    conditions: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Result<String, DepError> {
    resolve_package_specifier_for(ExportKind::Import, package, package_name, specifier, conditions, exists)
}

/// Resolve a bare package specifier against a parsed package using the
/// condition set for `kind`, verifying that the specifier's package part
/// matches `package_name`.
pub fn resolve_package_specifier_for(
    kind: ExportKind,
    package: &PackageJson,
    package_name: &str,
    specifier: &str,
    conditions: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> Result<String, DepError> {
    let (name, subpath) =
        split_package_specifier_detailed(specifier).map_err(|reason| DepError::InvalidPackageSpecifier {
            specifier: specifier.to_owned(),
            reason,
        })?;
    if name != package_name {
        return Err(DepError::InvalidPackageSpecifier {
            specifier: specifier.to_owned(),
            reason: format!("specifier targets package `{name}`, expected `{package_name}`"),
        });
    }
    resolve_package_subpath_for(kind, package, package_name, &subpath, conditions, exists)
}

/// Whether an `Import`-mode resolution of `specifier` against `package` picked
/// the non-standard `module` field instead of `main`.
///
/// The `module` field is a bundler convention and always names an ES module,
/// even when the package declares no `"type": "module"`. Callers use this to
/// compile the resolved file as ESM.
pub fn uses_module_field(
    kind: ExportKind,
    package: &PackageJson,
    package_name: &str,
    specifier: &str,
    conditions: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> bool {
    if !matches!(kind, ExportKind::Import) {
        return false;
    }
    if package.exports.as_ref().is_some_and(|exports| !exports.is_null()) {
        return false;
    }
    let Ok((name, subpath)) = split_package_specifier_detailed(specifier) else {
        return false;
    };
    if name != package_name || subpath != "." {
        return false;
    }
    let Some(module) = package.module.as_deref() else {
        return false;
    };
    let trimmed = module.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(candidate) = normalize_relative_path(trimmed, true) else {
        return false;
    };
    let resolver = Resolver::new(kind, package, package_name, conditions, exists);
    let Some(module_path) = resolver.find_entry_candidate(&candidate) else {
        return false;
    };
    matches!(
        resolver.resolve_without_exports("."),
        Ok(resolved) if resolved == module_path
    )
}

/// Whether an `Import`-mode resolution of `specifier` against `package` goes
/// through a non-null `exports` map to an ES module target.
///
/// The `import` condition (and an explicit `module` condition) names an ES
/// module branch even when the package declares no `"type": "module"`, so a
/// target selected under one is marked ESM. A `.mjs` target is ESM by
/// extension whichever branch selected it; a `.cjs` target always stays
/// CommonJS. A plain string target (including `"./*": "./esm/vs/*.js"`
/// subpath patterns) is selected by `require` as well, so it is only marked
/// ESM when it resolves to `.mjs`; `.js` files in that tree are covered by
/// relative-import propagation from an ESM override entry instead. `Require`
/// lookups, `"type": "module"` packages (already classified by `type`),
/// packages without `exports`, unknown packages and failed resolutions report
/// `false`.
pub fn uses_esm_export(
    kind: ExportKind,
    package: &PackageJson,
    package_name: &str,
    specifier: &str,
    conditions: &[String],
    exists: &dyn Fn(&str) -> bool,
) -> bool {
    if !matches!(kind, ExportKind::Import) {
        return false;
    }
    if package.package_type.as_deref() == Some("module") {
        return false;
    }
    let Some(exports) = package.exports.as_ref().filter(|exports| !exports.is_null()) else {
        return false;
    };
    let Ok((name, subpath)) = split_package_specifier_detailed(specifier) else {
        return false;
    };
    if name != package_name {
        return false;
    }
    let resolver = Resolver::new(kind, package, package_name, conditions, exists);
    let Ok(resolved) = resolver.resolve_exports(exports, &subpath) else {
        return false;
    };
    let lower = resolved.to_ascii_lowercase();
    if lower.ends_with(".cjs") {
        return false;
    }
    lower.ends_with(".mjs") || resolver.used_esm_condition()
}

fn validate_name_segment(segment: &str) -> Result<(), String> {
    if segment.is_empty() {
        return Err("package name segment is empty".to_owned());
    }
    if segment.starts_with('.') {
        return Err(format!("package name segment `{segment}` must not start with `.`"));
    }
    if let Some(invalid) = segment.chars().find(|character| {
        !(character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '-' | '_' | '.' | '~'))
    }) {
        return Err(format!(
            "package name segment `{segment}` contains invalid character `{invalid}`"
        ));
    }
    Ok(())
}

fn validate_subpath_segment(segment: &str) -> Result<(), String> {
    if segment.is_empty() {
        return Err("subpath contains an empty segment".to_owned());
    }
    if segment == "." || segment == ".." {
        return Err(format!("subpath contains a `{segment}` segment"));
    }
    if segment
        .chars()
        .any(|character| character.is_whitespace() || character.is_control() || character == '\\')
    {
        return Err(format!("subpath segment `{segment}` contains an invalid character"));
    }
    Ok(())
}

fn validate_subpath(subpath: &str) -> Result<(), String> {
    if subpath == "." {
        return Ok(());
    }
    let Some(rest) = subpath.strip_prefix("./") else {
        return Err("subpath must be `.` or start with `./`".to_owned());
    };
    if rest.is_empty() {
        return Err("subpath must not be empty after `./`".to_owned());
    }
    for segment in rest.split('/') {
        validate_subpath_segment(segment)?;
    }
    Ok(())
}

fn validate_exports_key(key: &str) -> Result<(), String> {
    if key == "." {
        return Ok(());
    }
    let Some(rest) = key.strip_prefix("./") else {
        return Err("subpath keys must be `.` or start with `./`".to_owned());
    };
    if rest.is_empty() {
        return Err("subpath key must not be empty after `./`".to_owned());
    }
    if rest.ends_with('/') {
        return Err("trailing-slash folder mappings are not supported".to_owned());
    }
    if rest.matches('*').count() > 1 {
        return Err("patterns with more than one `*` are not supported".to_owned());
    }
    for segment in rest.split('/') {
        validate_subpath_segment(segment)?;
    }
    Ok(())
}

fn active_conditions(kind: ExportKind, conditions: &[String]) -> Vec<String> {
    let mut active: Vec<String> = kind.base_conditions().iter().map(|name| (*name).to_owned()).collect();
    for condition in conditions {
        let condition = condition.trim();
        if condition.is_empty() || kind.ignores_extra(condition) {
            continue;
        }
        if !active.iter().any(|existing| existing == condition) {
            active.push(condition.to_owned());
        }
    }
    active
}

fn split_pattern_key(key: &str) -> Option<(&str, &str)> {
    let index = key.find('*')?;
    Some((&key[..index], &key[index + 1..]))
}

fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

enum Outcome {
    Found(String),
    /// A nested condition object had no active key; outer condition objects may
    /// try their next key.
    NoMatch,
    /// A matched `null` target; a condition object must not fall through.
    Blocked,
    Invalid {
        target: String,
        reason: String,
    },
    Missing {
        path: String,
    },
}

struct Resolver<'a> {
    kind: ExportKind,
    package: &'a PackageJson,
    package_name: &'a str,
    conditions: Vec<String>,
    exists: &'a dyn Fn(&str) -> bool,
    /// Set when the successful resolution passed through an `import` or
    /// `module` condition key.
    esm_condition: Cell<bool>,
}

impl<'a> Resolver<'a> {
    fn new(
        kind: ExportKind,
        package: &'a PackageJson,
        package_name: &'a str,
        conditions: &[String],
        exists: &'a dyn Fn(&str) -> bool,
    ) -> Self {
        Self {
            kind,
            package,
            package_name,
            conditions: active_conditions(kind, conditions),
            exists,
            esm_condition: Cell::new(false),
        }
    }

    fn used_esm_condition(&self) -> bool {
        self.esm_condition.get()
    }

    fn not_exported(&self, subpath: &str) -> DepError {
        DepError::PackageNotExported {
            package: self.package_name.to_owned(),
            subpath: subpath.to_owned(),
        }
    }

    fn invalid_target(&self, target: impl Into<String>, reason: impl Into<String>) -> DepError {
        DepError::InvalidPackageTarget {
            package: self.package_name.to_owned(),
            target: target.into(),
            reason: reason.into(),
        }
    }

    fn missing_entry(&self, path: impl Into<String>) -> DepError {
        DepError::PackageEntryMissing {
            package: self.package_name.to_owned(),
            path: path.into(),
        }
    }

    fn invalid_exports(&self, reason: impl Into<String>) -> DepError {
        DepError::InvalidPackageExports {
            package: self.package_name.to_owned(),
            reason: reason.into(),
        }
    }

    fn resolve_exports(&self, exports: &Value, subpath: &str) -> Result<String, DepError> {
        match exports {
            Value::String(_) | Value::Array(_) => {
                if subpath != "." {
                    return Err(self.not_exported(subpath));
                }
                let outcome = self.evaluate_target(exports, None);
                self.finish_outcome(outcome, subpath)
            }
            Value::Object(map) => {
                if map.is_empty() {
                    return Err(self.not_exported(subpath));
                }
                let has_subpath_key = map.keys().any(|key| key.starts_with('.'));
                let has_condition_key = map.keys().any(|key| !key.starts_with('.'));
                if has_subpath_key && has_condition_key {
                    return Err(self.invalid_exports("exports cannot mix subpath keys and condition keys"));
                }
                if has_subpath_key {
                    self.resolve_subpath_map(map, subpath)
                } else if subpath != "." {
                    Err(self.not_exported(subpath))
                } else {
                    let outcome = self.evaluate_conditions(map, None);
                    self.finish_outcome(outcome, subpath)
                }
            }
            other => Err(self.invalid_exports(format!(
                "exports must be a string, array, object, or null, found {}",
                json_kind(other)
            ))),
        }
    }

    fn resolve_subpath_map(&self, map: &Map<String, Value>, subpath: &str) -> Result<String, DepError> {
        for key in map.keys() {
            validate_exports_key(key)
                .map_err(|reason| self.invalid_exports(format!("invalid exports key `{key}`: {reason}")))?;
        }
        if let Some(target) = map.get(subpath) {
            let outcome = self.evaluate_target(target, None);
            return self.finish_outcome(outcome, subpath);
        }

        let mut best: Option<(&str, &str)> = None;
        let mut best_score = (0usize, 0usize);
        for key in map.keys() {
            let Some((prefix, suffix)) = split_pattern_key(key) else {
                continue;
            };
            if subpath.len() < prefix.len() + suffix.len() {
                continue;
            }
            if !subpath.starts_with(prefix) || !subpath.ends_with(suffix) {
                continue;
            }
            let score = (prefix.len(), key.len());
            if best.is_none() || score > best_score {
                let capture = &subpath[prefix.len()..subpath.len() - suffix.len()];
                best = Some((key.as_str(), capture));
                best_score = score;
            }
        }
        let Some((key, capture)) = best else {
            return Err(self.not_exported(subpath));
        };
        let Some(target) = map.get(key) else {
            return Err(self.not_exported(subpath));
        };
        let outcome = self.evaluate_target(target, Some(capture));
        self.finish_outcome(outcome, subpath)
    }

    fn evaluate_target(&self, value: &Value, wildcard: Option<&str>) -> Outcome {
        match value {
            Value::Null => Outcome::Blocked,
            Value::String(target) => {
                let expanded = match wildcard {
                    Some(capture) if target.contains('*') => target.replace('*', capture),
                    _ => target.clone(),
                };
                self.resolve_target_string(&expanded)
            }
            Value::Array(items) => {
                let mut last_failure: Option<Outcome> = None;
                for item in items {
                    match self.evaluate_target(item, wildcard) {
                        Outcome::Found(path) => return Outcome::Found(path),
                        Outcome::NoMatch => {}
                        failure => last_failure = Some(failure),
                    }
                }
                match last_failure {
                    Some(failure) => failure,
                    None => Outcome::NoMatch,
                }
            }
            Value::Object(map) => self.evaluate_conditions(map, wildcard),
            other => Outcome::Invalid {
                target: other.to_string(),
                reason: "target must be a string, array, object, or null".to_owned(),
            },
        }
    }

    fn evaluate_conditions(&self, map: &Map<String, Value>, wildcard: Option<&str>) -> Outcome {
        for (key, value) in map {
            let active = key == "default" || self.conditions.iter().any(|condition| condition == key);
            if !active {
                continue;
            }
            match self.evaluate_target(value, wildcard) {
                Outcome::NoMatch => continue,
                outcome => {
                    if matches!(&outcome, Outcome::Found(_)) && matches!(key.as_str(), "import" | "module") {
                        self.esm_condition.set(true);
                    }
                    return outcome;
                }
            }
        }
        Outcome::NoMatch
    }

    fn resolve_target_string(&self, target: &str) -> Outcome {
        match normalize_relative_path(target, false) {
            Ok(path) => {
                if (self.exists)(&path) {
                    Outcome::Found(path)
                } else {
                    Outcome::Missing { path }
                }
            }
            Err(reason) => Outcome::Invalid {
                target: target.to_owned(),
                reason,
            },
        }
    }

    fn finish_outcome(&self, outcome: Outcome, subpath: &str) -> Result<String, DepError> {
        match outcome {
            Outcome::Found(path) => Ok(path),
            Outcome::NoMatch | Outcome::Blocked => Err(self.not_exported(subpath)),
            Outcome::Invalid { target, reason } => Err(self.invalid_target(target, reason)),
            Outcome::Missing { path } => Err(self.missing_entry(path)),
        }
    }

    fn resolve_without_exports(&self, subpath: &str) -> Result<String, DepError> {
        if subpath == "." {
            let fields = match self.kind {
                ExportKind::Import => [self.package.module.as_deref(), self.package.main.as_deref()],
                ExportKind::Require => [self.package.main.as_deref(), None],
            };
            for raw in fields {
                let Some(raw) = raw else {
                    continue;
                };
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let candidate =
                    normalize_relative_path(trimmed, true).map_err(|reason| self.invalid_target(trimmed, reason))?;
                if let Some(found) = self.find_entry_candidate(&candidate) {
                    return Ok(found);
                }
            }
            for extension in INDEX_EXTENSIONS {
                let path = format!("index{extension}");
                if (self.exists)(&path) {
                    return Ok(path);
                }
            }
            return Err(self.missing_entry("."));
        }

        let candidate = normalize_relative_path(subpath, true).map_err(|reason| DepError::InvalidPackageSubpath {
            package: self.package_name.to_owned(),
            subpath: subpath.to_owned(),
            reason,
        })?;
        if let Some(found) = self.find_entry_candidate(&candidate) {
            return Ok(found);
        }
        Err(self.missing_entry(subpath))
    }

    fn find_entry_candidate(&self, candidate: &str) -> Option<String> {
        for extension in FALLBACK_EXTENSIONS {
            let path = format!("{candidate}{extension}");
            if (self.exists)(&path) {
                return Some(path);
            }
        }
        for extension in INDEX_EXTENSIONS {
            let path = format!("{candidate}/index{extension}");
            if (self.exists)(&path) {
                return Some(path);
            }
        }
        None
    }
}

fn normalize_relative_path(raw: &str, allow_bare: bool) -> Result<String, String> {
    if raw.is_empty() {
        return Err("path must not be empty".to_owned());
    }
    if raw.contains('\\') {
        return Err("path must not contain backslashes".to_owned());
    }
    if raw
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
    {
        return Err("path must not contain whitespace or control characters".to_owned());
    }
    let rest = if let Some(rest) = raw.strip_prefix("./") {
        rest
    } else if allow_bare {
        if raw.starts_with('/') || raw.starts_with('.') || has_windows_drive_prefix(raw) {
            return Err("path must be relative to the package root".to_owned());
        }
        raw
    } else {
        return Err("target must start with `./`".to_owned());
    };
    if rest.is_empty() {
        return Err("path must not be empty after `./`".to_owned());
    }

    let segments: Vec<&str> = rest.split('/').collect();
    let mut parts: Vec<&str> = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        match *segment {
            "" => {
                // Package fields may use directory syntax (`"dist/"`); targets
                // and subpaths reject empty segments.
                if allow_bare && index + 1 == segments.len() {
                    continue;
                }
                return Err("path must not contain empty segments".to_owned());
            }
            "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return Err("path escapes the package root".to_owned());
                }
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err("path must not resolve to the package root".to_owned());
    }
    Ok(parts.join("/"))
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Table-driven tests use an in-memory file set as the `exists` predicate.
#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn package_from(json: &str) -> PackageJson {
        match PackageJson::parse(json) {
            Ok(package) => package,
            Err(error) => panic!("package.json should parse: {error}"),
        }
    }

    fn file_set(files: &[&str]) -> BTreeSet<String> {
        files.iter().map(|path| (*path).to_owned()).collect()
    }

    fn condition_list(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_owned()).collect()
    }

    fn resolve(
        json: &str,
        package_name: &str,
        subpath: &str,
        extra_conditions: &[&str],
        files: &[&str],
    ) -> Result<String, DepError> {
        let package = package_from(json);
        let conditions = condition_list(extra_conditions);
        let files = file_set(files);
        let exists = |path: &str| files.contains(path);
        resolve_package_subpath(&package, package_name, subpath, &conditions, &exists)
    }

    fn resolve_for(
        kind: ExportKind,
        json: &str,
        package_name: &str,
        subpath: &str,
        extra_conditions: &[&str],
        files: &[&str],
    ) -> Result<String, DepError> {
        let package = package_from(json);
        let conditions = condition_list(extra_conditions);
        let files = file_set(files);
        let exists = |path: &str| files.contains(path);
        resolve_package_subpath_for(kind, &package, package_name, subpath, &conditions, &exists)
    }

    fn resolve_for_ok(
        kind: ExportKind,
        json: &str,
        subpath: &str,
        extra_conditions: &[&str],
        files: &[&str],
    ) -> String {
        match resolve_for(kind, json, "pkg", subpath, extra_conditions, files) {
            Ok(path) => path,
            Err(error) => panic!("resolution should succeed for `{subpath}`: {error}"),
        }
    }

    fn resolve_ok(json: &str, subpath: &str, extra_conditions: &[&str], files: &[&str]) -> String {
        match resolve(json, "pkg", subpath, extra_conditions, files) {
            Ok(path) => path,
            Err(error) => panic!("resolution should succeed for `{subpath}`: {error}"),
        }
    }

    #[test]
    fn splits_valid_package_specifiers() {
        let cases = [
            ("zustand", ("zustand", ".")),
            ("zustand/esm", ("zustand", "./esm")),
            ("zustand/esm/index.mjs", ("zustand", "./esm/index.mjs")),
            ("react-dom/client", ("react-dom", "./client")),
            ("@scope/name", ("@scope/name", ".")),
            ("@scope/name/sub", ("@scope/name", "./sub")),
            ("@scope/name/a/b", ("@scope/name", "./a/b")),
            ("a-b_c.d~e", ("a-b_c.d~e", ".")),
            ("@my-scope/pkg-1.0", ("@my-scope/pkg-1.0", ".")),
        ];
        for (specifier, (name, subpath)) in cases {
            let expected = (name.to_owned(), subpath.to_owned());
            assert_eq!(
                split_package_specifier(specifier),
                Some(expected),
                "specifier `{specifier}`"
            );
        }
    }

    #[test]
    fn rejects_invalid_package_specifiers() {
        let cases = [
            "",
            ".",
            "..",
            "./pkg",
            "../pkg",
            "/pkg",
            "C:/pkg",
            "zustand/",
            "zustand//esm",
            "zustand/.",
            "zustand/..",
            "zustand/esm/../x",
            "zustand/esm/./x",
            "zustand/esm/",
            "Zustand",
            "@Scope/name",
            "@scope/Name",
            "@scope",
            "@scope/",
            "@scope//name",
            "@scope/name/",
            "@scope/name/..",
            "a\\b",
            "zustand/esm\\x",
            "zustand /x",
        ];
        for specifier in cases {
            assert_eq!(
                split_package_specifier(specifier),
                None,
                "specifier `{specifier}` should be rejected"
            );
        }
    }

    #[test]
    fn resolves_string_exports_for_the_root_only() {
        let json = r#"{"exports": "./dist/index.js"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.js"]), "dist/index.js");

        match resolve(json, "pkg", "./dist/index.js", &[], &["dist/index.js"]) {
            Err(DepError::PackageNotExported { package, subpath }) => {
                assert_eq!(package, "pkg");
                assert_eq!(subpath, "./dist/index.js");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("subpath should not be exported, resolved `{path}`"),
        }
    }

    #[test]
    fn missing_export_target_reports_the_normalized_path() {
        let json = r#"{"exports": "./dist/missing.js"}"#;
        match resolve(json, "pkg", ".", &[], &[]) {
            Err(DepError::PackageEntryMissing { package, path }) => {
                assert_eq!(package, "pkg");
                assert_eq!(path, "dist/missing.js");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing target should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn rejects_invalid_export_targets() {
        let cases = [
            ("../outside.js", "start with `./`"),
            ("/absolute.js", "start with `./`"),
            ("bare.js", "start with `./`"),
            ("./a\\b.js", "backslashes"),
            ("./a//b.js", "empty segments"),
            ("./a/../../b.js", "escapes"),
            ("./.", "package root"),
            ("", "empty"),
        ];
        for (target, expected_reason) in cases {
            let escaped = target.replace('\\', "\\\\");
            let json = format!(r#"{{"exports": "{escaped}"}}"#);
            match resolve(&json, "pkg", ".", &[], &[]) {
                Err(DepError::InvalidPackageTarget { package, reason, .. }) => {
                    assert_eq!(package, "pkg");
                    assert!(
                        reason.contains(expected_reason),
                        "reason `{reason}` should contain `{expected_reason}` for target `{target}`"
                    );
                }
                Err(error) => panic!("unexpected error variant for `{target}`: {error}"),
                Ok(path) => panic!("target `{target}` should be rejected, resolved `{path}`"),
            }
        }
    }

    #[test]
    fn resolves_array_exports_with_fallback() {
        let files = ["dist/index.js"];
        let json = r#"{"exports": ["./missing.js", "./dist/index.js"]}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &files),
            "dist/index.js",
            "missing first entry should fall back"
        );

        let json = r#"{"exports": ["../escape.js", "./dist/index.js"]}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &files),
            "dist/index.js",
            "invalid first entry should fall back"
        );

        let json = r#"{"exports": [null, "./dist/index.js"]}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &files),
            "dist/index.js",
            "null array entry should be skipped"
        );

        let json = r#"{"exports": ["./missing.js"]}"#;
        match resolve(json, "pkg", ".", &[], &[]) {
            Err(DepError::PackageEntryMissing { path, .. }) => assert_eq!(path, "missing.js"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("array with only a missing target should fail, resolved `{path}`"),
        }

        let json = r#"{"exports": [null]}"#;
        assert!(matches!(
            resolve(json, "pkg", ".", &[], &[]),
            Err(DepError::PackageNotExported { .. })
        ));

        let json = r#"{"exports": []}"#;
        assert!(matches!(
            resolve(json, "pkg", ".", &[], &[]),
            Err(DepError::PackageNotExported { .. })
        ));

        let json = r#"{"exports": ["../escape.js"]}"#;
        match resolve(json, "pkg", ".", &[], &[]) {
            Err(DepError::InvalidPackageTarget { target, .. }) => assert_eq!(target, "../escape.js"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("array with only an invalid target should fail, resolved `{path}`"),
        }

        let json = r#"{"exports": {".": ["./missing.js", "./dist/index.js"]}}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &files),
            "dist/index.js",
            "array under a subpath key should fall back"
        );
    }

    #[test]
    fn condition_objects_follow_json_key_order() {
        let json = r#"{"exports": {".": {"browser": "./browser.js", "import": "./import.mjs", "korvid": "./korvid.js", "default": "./default.js"}}}"#;
        let files = ["browser.js", "import.mjs", "korvid.js", "default.js"];
        assert_eq!(
            resolve_ok(json, ".", &[], &files),
            "import.mjs",
            "first active key in JSON order wins, even before a later `korvid` key"
        );
        assert_eq!(
            resolve_ok(json, ".", &["browser"], &files),
            "browser.js",
            "custom condition listed first wins when supplied"
        );

        let json =
            r#"{"exports": {".": {"korvid": "./korvid.js", "import": "./import.mjs", "default": "./default.js"}}}"#;
        let files = ["korvid.js", "import.mjs", "default.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "korvid.js");

        let json = r#"{"exports": {".": {"default": "./default.js"}}}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["default.js"]), "default.js");
    }

    #[test]
    fn custom_condition_matches_only_when_passed() {
        let json = r#"{"exports": {"browser": "./browser.js", "default": "./default.js"}}"#;
        let files = ["browser.js", "default.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "default.js");
        assert_eq!(resolve_ok(json, ".", &["browser"], &files), "browser.js");
    }

    #[test]
    fn ignores_require_and_types_conditions() {
        let json = r#"{"exports": {".": {"require": "./cjs.cjs", "types": "./types.d.ts", "default": "./esm.js"}}}"#;
        let files = ["cjs.cjs", "types.d.ts", "esm.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "esm.js");
        assert_eq!(
            resolve_ok(json, ".", &["require", "types"], &files),
            "esm.js",
            "require and types stay ignored even when explicitly passed"
        );
    }

    #[test]
    fn nested_conditions_fall_through_when_inner_conditions_do_not_match() {
        let json = r#"{"exports": {".": {"browser": {"import": "./browser.mjs", "default": "./browser.js"}, "default": "./node.js"}}}"#;
        let files = ["browser.mjs", "browser.js", "node.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "node.js");
        assert_eq!(resolve_ok(json, ".", &["browser"], &files), "browser.mjs");

        let json = r#"{"exports": {".": {"browser": {"require": "./browser.cjs"}, "default": "./node.js"}}}"#;
        assert_eq!(
            resolve_ok(json, ".", &["browser"], &["browser.cjs", "node.js"]),
            "node.js",
            "inner require is ignored, so the outer object tries its next key"
        );
    }

    #[test]
    fn null_condition_blocks_without_falling_through() {
        let json = r#"{"exports": {".": {"import": null, "default": "./esm.js"}}}"#;
        match resolve(json, "pkg", ".", &[], &["esm.js"]) {
            Err(DepError::PackageNotExported { package, subpath }) => {
                assert_eq!(package, "pkg");
                assert_eq!(subpath, ".");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("matched null should block, resolved `{path}`"),
        }

        let json = r#"{"exports": {".": null}}"#;
        assert!(matches!(
            resolve(json, "pkg", ".", &[], &["index.js"]),
            Err(DepError::PackageNotExported { .. })
        ));
    }

    #[test]
    fn missing_or_invalid_condition_target_does_not_fall_through() {
        let json = r#"{"exports": {".": {"import": "./missing.js", "default": "./esm.js"}}}"#;
        match resolve(json, "pkg", ".", &[], &["esm.js"]) {
            Err(DepError::PackageEntryMissing { package, path }) => {
                assert_eq!(package, "pkg");
                assert_eq!(path, "missing.js");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing matched target should fail, resolved `{path}`"),
        }

        let json = r#"{"exports": {".": {"import": "../escape.js", "default": "./esm.js"}}}"#;
        match resolve(json, "pkg", ".", &[], &["esm.js"]) {
            Err(DepError::InvalidPackageTarget { target, .. }) => assert_eq!(target, "../escape.js"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("invalid matched target should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn rejects_malformed_exports_shapes() {
        let json = r#"{"exports": {".": "./index.js", "import": "./import.mjs"}}"#;
        match resolve(json, "pkg", ".", &[], &["index.js", "import.mjs"]) {
            Err(DepError::InvalidPackageExports { package, reason }) => {
                assert_eq!(package, "pkg");
                assert!(reason.contains("mix"), "{reason}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("mixed keys should fail, resolved `{path}`"),
        }

        let json = r#"{"exports": 42}"#;
        match resolve(json, "pkg", ".", &[], &[]) {
            Err(DepError::InvalidPackageExports { reason, .. }) => {
                assert!(reason.contains("number"), "{reason}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("numeric exports should fail, resolved `{path}`"),
        }

        let json = r#"{"exports": true}"#;
        assert!(matches!(
            resolve(json, "pkg", ".", &[], &[]),
            Err(DepError::InvalidPackageExports { .. })
        ));

        let json = r#"{"exports": {}}"#;
        assert!(matches!(
            resolve(json, "pkg", ".", &[], &["index.js"]),
            Err(DepError::PackageNotExported { .. })
        ));
    }

    #[test]
    fn null_exports_falls_back_to_main() {
        let json = r#"{"exports": null, "main": "./main.js"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["main.js"]), "main.js");
    }

    #[test]
    fn resolves_subpath_keys_and_exact_beats_patterns() {
        let json = r#"{
            "exports": {
                ".": "./index.js",
                "./esm": "./esm/index.mjs",
                "./features/*.js": "./wild/*.mjs",
                "./features/a.js": "./exact.js",
                "./package.json": "./package.json"
            }
        }"#;
        let files = [
            "index.js",
            "esm/index.mjs",
            "wild/a.mjs",
            "wild/b.mjs",
            "exact.js",
            "package.json",
        ];
        assert_eq!(resolve_ok(json, ".", &[], &files), "index.js");
        assert_eq!(resolve_ok(json, "./esm", &[], &files), "esm/index.mjs");
        assert_eq!(
            resolve_ok(json, "./features/a.js", &[], &files),
            "exact.js",
            "exact key beats a matching pattern"
        );
        assert_eq!(resolve_ok(json, "./features/b.js", &[], &files), "wild/b.mjs");
        assert_eq!(resolve_ok(json, "./package.json", &[], &files), "package.json");

        match resolve(json, "pkg", "./missing", &[], &files) {
            Err(DepError::PackageNotExported { package, subpath }) => {
                assert_eq!(package, "pkg");
                assert_eq!(subpath, "./missing");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing subpath should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn wildcard_patterns_pick_the_most_specific_match() {
        let json = r#"{
            "exports": {
                "./*": "./root/*",
                "./features/*": "./features/*",
                "./features/a/*": "./deep/*"
            }
        }"#;
        let files = ["root/other", "features/b", "deep/x"];
        assert_eq!(resolve_ok(json, "./other", &[], &files), "root/other");
        assert_eq!(resolve_ok(json, "./features/b", &[], &files), "features/b");
        assert_eq!(resolve_ok(json, "./features/a/x", &[], &files), "deep/x");

        let json = r#"{"exports": {"./*": "./root/*", "./features/*.js": "./js/*.js"}}"#;
        assert_eq!(
            resolve_ok(json, "./features/a.mjs", &[], &["root/features/a.mjs"]),
            "root/features/a.mjs",
            "suffix mismatch skips the more specific pattern"
        );
    }

    #[test]
    fn wildcard_substitution_replaces_every_star_in_the_target() {
        let json = r#"{"exports": {"./lib/*": "./dist/*/*.js"}}"#;
        assert_eq!(
            resolve_ok(json, "./lib/widget", &[], &["dist/widget/widget.js"]),
            "dist/widget/widget.js"
        );

        let json = r#"{"exports": {"./features/*.js": "./dist/*.mjs"}}"#;
        assert_eq!(
            resolve_ok(json, "./features/button.js", &[], &["dist/button.mjs"]),
            "dist/button.mjs"
        );
    }

    #[test]
    fn wildcard_null_blocks_only_matching_subpaths() {
        let json = r#"{"exports": {".": "./index.js", "./internal/*": null}}"#;
        let files = ["index.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "index.js");
        match resolve(json, "pkg", "./internal/secret", &[], &files) {
            Err(DepError::PackageNotExported { subpath, .. }) => assert_eq!(subpath, "./internal/secret"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("blocked subpath should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn rejects_unsupported_pattern_and_folder_keys() {
        let json = r#"{"exports": {"./a/*/*": "./lib/*"}}"#;
        match resolve(json, "pkg", "./a/x/y", &[], &["lib/x"]) {
            Err(DepError::InvalidPackageExports { reason, .. }) => {
                assert!(reason.contains("more than one `*`"), "{reason}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("multiple wildcards should fail, resolved `{path}`"),
        }

        let json = r#"{"exports": {"./dir/": "./lib/"}}"#;
        match resolve(json, "pkg", "./dir/file.js", &[], &["lib/file.js"]) {
            Err(DepError::InvalidPackageExports { reason, .. }) => {
                assert!(reason.contains("folder mapping"), "{reason}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("folder mapping should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn array_can_fall_back_past_a_matched_condition_object_that_fails() {
        let json = r#"{"exports": {".": [{"browser": "./browser.js"}, "./fallback.js"]}}"#;
        let files = ["fallback.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "fallback.js");
        assert_eq!(
            resolve_ok(
                r#"{"exports": {".": [{"import": "./missing.js"}, "./fallback.js"]}}"#,
                ".",
                &[],
                &files
            ),
            "fallback.js",
            "a matched condition whose file is missing falls back within an array"
        );
        assert_eq!(
            resolve_ok(
                r#"{"exports": {".": [{"import": null}, "./fallback.js"]}}"#,
                ".",
                &[],
                &files
            ),
            "fallback.js",
            "a null reached inside an array entry falls back to the next array entry"
        );
    }

    #[test]
    fn without_exports_prefers_module_then_main_then_index() {
        let json = r#"{"module": "./dist/index.mjs", "main": "./dist/index.cjs"}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &["dist/index.mjs", "dist/index.cjs"]),
            "dist/index.mjs"
        );

        let json = r#"{"module": "./dist/missing.mjs", "main": "./dist/index.cjs"}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &["dist/index.cjs"]),
            "dist/index.cjs",
            "a missing module target falls through to main"
        );

        let json = r#"{"main": "./dist/index.cjs"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.cjs"]), "dist/index.cjs");

        let json = r#"{"module": "", "main": "   "}"#;
        assert_eq!(
            resolve_ok(json, ".", &[], &["index.js"]),
            "index.js",
            "empty module/main fields skip to the index fallback"
        );

        let json = r#"{}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["index.js"]), "index.js");
        assert_eq!(resolve_ok(json, ".", &[], &["index.mjs"]), "index.mjs");
        assert_eq!(resolve_ok(json, ".", &[], &["index.json"]), "index.json");
    }

    #[test]
    fn without_exports_searches_extensions_and_directory_indexes() {
        let json = r#"{"main": "./dist/index"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.js"]), "dist/index.js");
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.mjs"]), "dist/index.mjs");
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.json"]), "dist/index.json");
        assert_eq!(
            resolve_ok(json, ".", &[], &["dist/index", "dist/index.js"]),
            "dist/index",
            "exact target wins over extension candidates"
        );

        let json = r#"{"main": "./dist"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.js"]), "dist/index.js");
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.mjs"]), "dist/index.mjs");
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.json"]), "dist/index.json");

        let json = r#"{"main": "dist/"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.js"]), "dist/index.js");

        let json = r#"{"main": "dist/index"}"#;
        assert_eq!(resolve_ok(json, ".", &[], &["dist/index.js"]), "dist/index.js");
    }

    #[test]
    fn without_exports_reports_missing_root_and_invalid_fields() {
        match resolve(r#"{}"#, "pkg", ".", &[], &[]) {
            Err(DepError::PackageEntryMissing { package, path }) => {
                assert_eq!(package, "pkg");
                assert_eq!(path, ".");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing root entry should fail, resolved `{path}`"),
        }

        let json = r#"{"main": "../outside.js"}"#;
        match resolve(json, "pkg", ".", &[], &["outside.js"]) {
            Err(DepError::InvalidPackageTarget { target, .. }) => assert_eq!(target, "../outside.js"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("escaping main should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn without_exports_resolves_subpaths_directly() {
        let json = r#"{}"#;
        let files = ["esm/index.js", "esm/foo.js", "esm/bar.mjs", "esm/data.json"];
        assert_eq!(resolve_ok(json, "./esm", &[], &files), "esm/index.js");
        assert_eq!(resolve_ok(json, "./esm/foo", &[], &files), "esm/foo.js");
        assert_eq!(resolve_ok(json, "./esm/foo.js", &[], &files), "esm/foo.js");
        assert_eq!(resolve_ok(json, "./esm/bar", &[], &files), "esm/bar.mjs");
        assert_eq!(resolve_ok(json, "./esm/data", &[], &files), "esm/data.json");

        match resolve(json, "pkg", "./missing", &[], &files) {
            Err(DepError::PackageEntryMissing { package, path }) => {
                assert_eq!(package, "pkg");
                assert_eq!(path, "./missing");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("missing subpath should fail, resolved `{path}`"),
        }

        match resolve(json, "pkg", "./../escape", &[], &files) {
            Err(DepError::InvalidPackageSubpath { package, subpath, .. }) => {
                assert_eq!(package, "pkg");
                assert_eq!(subpath, "./../escape");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("escaping subpath should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn exports_present_does_not_fall_back_to_main_or_direct_files() {
        let json = r#"{"exports": {".": "./index.js"}, "main": "./main.js"}"#;
        let files = ["index.js", "main.js", "extra.js"];
        assert_eq!(resolve_ok(json, ".", &[], &files), "index.js");
        for subpath in ["./main.js", "./extra.js"] {
            assert!(
                matches!(
                    resolve(json, "pkg", subpath, &[], &files),
                    Err(DepError::PackageNotExported { .. })
                ),
                "subpath `{subpath}` must not bypass exports"
            );
        }
    }

    #[test]
    fn resolves_specifiers_against_the_named_package() {
        let json = r#"{"exports": {".": "./index.js", "./esm": "./esm/index.mjs"}}"#;
        let package = package_from(json);
        let files = file_set(&["index.js", "esm/index.mjs"]);
        let exists = |path: &str| files.contains(path);
        let conditions = Vec::new();

        assert_eq!(
            resolve_package_specifier(&package, "pkg", "pkg", &conditions, &exists),
            Ok("index.js".to_owned())
        );
        assert_eq!(
            resolve_package_specifier(&package, "pkg", "pkg/esm", &conditions, &exists),
            Ok("esm/index.mjs".to_owned())
        );

        match resolve_package_specifier(&package, "pkg", "other/esm", &conditions, &exists) {
            Err(DepError::InvalidPackageSpecifier { specifier, reason }) => {
                assert_eq!(specifier, "other/esm");
                assert!(reason.contains("other"), "{reason}");
                assert!(reason.contains("pkg"), "{reason}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("mismatched package should fail, resolved `{path}`"),
        }

        for specifier in ["./relative", "../parent", "/absolute", "", "Pkg", "pkg/"] {
            match resolve_package_specifier(&package, "pkg", specifier, &conditions, &exists) {
                Err(DepError::InvalidPackageSpecifier {
                    specifier: rejected, ..
                }) => assert_eq!(rejected, specifier),
                Err(error) => panic!("unexpected error variant for `{specifier}`: {error}"),
                Ok(path) => panic!("specifier `{specifier}` should fail, resolved `{path}`"),
            }
        }
    }

    #[test]
    fn require_kind_selects_the_require_condition_target() {
        let files = ["esm.mjs", "cjs.cjs", "default.js"];
        let json = r#"{"exports": {"import": "./esm.mjs", "require": "./cjs.cjs", "default": "./default.js"}}"#;
        assert_eq!(resolve_for_ok(ExportKind::Import, json, ".", &[], &files), "esm.mjs");
        assert_eq!(resolve_for_ok(ExportKind::Require, json, ".", &[], &files), "cjs.cjs");

        let json = r#"{"exports": {"require": "./cjs.cjs", "import": "./esm.mjs", "default": "./default.js"}}"#;
        assert_eq!(resolve_for_ok(ExportKind::Import, json, ".", &[], &files), "esm.mjs");
        assert_eq!(resolve_for_ok(ExportKind::Require, json, ".", &[], &files), "cjs.cjs");

        let json = r#"{"exports": {"require": "./cjs.cjs"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &["cjs.cjs"]),
            "cjs.cjs"
        );
        match resolve_for(ExportKind::Import, json, "pkg", ".", &[], &["cjs.cjs"]) {
            Err(DepError::PackageNotExported { package, subpath }) => {
                assert_eq!(package, "pkg");
                assert_eq!(subpath, ".");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("require-only exports should not match import, resolved `{path}`"),
        }

        let json = r#"{"exports": {"import": "./esm.mjs"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Import, json, ".", &[], &["esm.mjs"]),
            "esm.mjs"
        );
        match resolve_for(ExportKind::Require, json, "pkg", ".", &[], &["esm.mjs"]) {
            Err(DepError::PackageNotExported { .. }) => {}
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("import-only exports should not match require, resolved `{path}`"),
        }
    }

    #[test]
    fn require_kind_follows_json_key_order_for_first_active_condition() {
        let files = ["d.js", "r.js", "i.mjs"];
        let json = r#"{"exports": {"default": "./d.js", "require": "./r.js"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &files),
            "d.js",
            "an earlier default key wins in Require mode"
        );

        let json = r#"{"exports": {"require": "./r.js", "default": "./d.js"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &files),
            "r.js",
            "a require key before default wins in Require mode"
        );

        let json = r#"{"exports": {"default": "./d.js", "import": "./i.mjs"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Import, json, ".", &[], &files),
            "d.js",
            "an earlier default key wins in Import mode"
        );
    }

    #[test]
    fn extra_conditions_cannot_activate_the_opposite_module_condition() {
        let json = r#"{"exports": {"require": "./r.js", "default": "./d.js"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Import, json, ".", &["require"], &["r.js", "d.js"]),
            "d.js",
            "an extra require stays ignored in Import mode"
        );

        let json = r#"{"exports": {"import": "./i.mjs", "default": "./d.js"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &["import"], &["i.mjs", "d.js"]),
            "d.js",
            "an extra import stays ignored in Require mode"
        );

        let json = r#"{"exports": {"types": "./t.d.ts", "require": "./r.js", "default": "./d.js"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &["types"], &["t.d.ts", "r.js", "d.js"]),
            "r.js",
            "types stays ignored in Require mode"
        );

        let json = r#"{"exports": {"types": "./t.d.ts", "import": "./i.mjs", "default": "./d.js"}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Import, json, ".", &["types"], &["t.d.ts", "i.mjs", "d.js"]),
            "i.mjs",
            "types stays ignored in Import mode"
        );

        let json =
            r#"{"exports": {"browser": "./b.js", "require": "./r.js", "import": "./i.mjs", "default": "./d.js"}}"#;
        let files = ["b.js", "r.js", "i.mjs", "d.js"];
        assert_eq!(
            resolve_for_ok(ExportKind::Import, json, ".", &["browser"], &files),
            "b.js",
            "custom extras still activate in Import mode"
        );
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &["browser"], &files),
            "b.js",
            "custom extras still activate in Require mode"
        );
    }

    #[test]
    fn without_exports_kind_selects_main_or_module() {
        let json = r#"{"main": "./main.js", "module": "./module.mjs"}"#;
        let files = ["main.js", "module.mjs", "index.js"];
        assert_eq!(resolve_for_ok(ExportKind::Import, json, ".", &[], &files), "module.mjs");
        assert_eq!(resolve_for_ok(ExportKind::Require, json, ".", &[], &files), "main.js");

        let json = r#"{"module": "./module.mjs"}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &["module.mjs", "index.js"]),
            "index.js",
            "Require mode ignores the module field and falls back to index"
        );

        let json = r#"{"main": "./missing.js"}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &["index.js"]),
            "index.js",
            "a missing main target falls back to index in Require mode"
        );

        let json = r#"{"exports": null, "main": "./main.js"}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &["main.js"]),
            "main.js",
            "null exports still falls back to main in Require mode"
        );

        let json = r#"{"main": "./main.js"}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, "./lib", &[], &["lib/index.js"]),
            "lib/index.js",
            "non-root subpaths keep the direct candidate search in Require mode"
        );
    }

    #[test]
    fn resolves_specifiers_for_both_kinds() {
        let json = r#"{
            "exports": {
                ".": {"import": "./esm/index.mjs", "require": "./cjs/index.cjs"},
                "./esm": {"import": "./esm/sub.mjs", "require": "./cjs/sub.cjs"}
            }
        }"#;
        let package = package_from(json);
        let files = file_set(&["esm/index.mjs", "cjs/index.cjs", "esm/sub.mjs", "cjs/sub.cjs"]);
        let exists = |path: &str| files.contains(path);
        let conditions = Vec::new();

        let cases = [
            (ExportKind::Import, "pkg", "esm/index.mjs"),
            (ExportKind::Import, "pkg/esm", "esm/sub.mjs"),
            (ExportKind::Require, "pkg", "cjs/index.cjs"),
            (ExportKind::Require, "pkg/esm", "cjs/sub.cjs"),
        ];
        for (kind, specifier, expected) in cases {
            assert_eq!(
                resolve_package_specifier_for(kind, &package, "pkg", specifier, &conditions, &exists),
                Ok(expected.to_owned()),
                "{kind:?} specifier `{specifier}`"
            );
        }

        for kind in [ExportKind::Import, ExportKind::Require] {
            match resolve_package_specifier_for(kind, &package, "pkg", "other/esm", &conditions, &exists) {
                Err(DepError::InvalidPackageSpecifier { specifier, reason }) => {
                    assert_eq!(specifier, "other/esm");
                    assert!(reason.contains("other"), "{reason}");
                    assert!(reason.contains("pkg"), "{reason}");
                }
                Err(error) => panic!("unexpected error variant for {kind:?}: {error}"),
                Ok(path) => panic!("mismatched package should fail for {kind:?}, resolved `{path}`"),
            }
        }
    }

    #[test]
    fn require_kind_supports_patterns_arrays_and_null() {
        let json = r#"{"exports": {"./*": {"import": "./esm/*.mjs", "require": "./cjs/*.cjs"}}}"#;
        let files = ["cjs/feature.cjs", "esm/feature.mjs"];
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, "./feature", &[], &files),
            "cjs/feature.cjs"
        );
        assert_eq!(
            resolve_for_ok(ExportKind::Import, json, "./feature", &[], &files),
            "esm/feature.mjs"
        );

        let json = r#"{"exports": {".": [{"require": "./missing.cjs"}, "./fallback.js"]}}"#;
        assert_eq!(
            resolve_for_ok(ExportKind::Require, json, ".", &[], &["fallback.js"]),
            "fallback.js"
        );

        let json = r#"{"exports": {".": {"require": null, "default": "./default.js"}}}"#;
        match resolve_for(ExportKind::Require, json, "pkg", ".", &[], &["default.js"]) {
            Err(DepError::PackageNotExported { package, subpath }) => {
                assert_eq!(package, "pkg");
                assert_eq!(subpath, ".");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("null require target should block, resolved `{path}`"),
        }

        let json = r#"{"exports": {".": "./index.js", "./internal/*": null}}"#;
        match resolve_for(
            ExportKind::Require,
            json,
            "pkg",
            "./internal/secret",
            &[],
            &["index.js"],
        ) {
            Err(DepError::PackageNotExported { subpath, .. }) => assert_eq!(subpath, "./internal/secret"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(path) => panic!("blocked wildcard subpath should fail, resolved `{path}`"),
        }
    }

    #[test]
    fn uses_module_field_reports_import_only_module_resolution() {
        let exists = |path: &str| ["dist/es6/index.js", "dist/cjs/index.js", "dist/index.js"].contains(&path);
        let conditions: Vec<String> = Vec::new();

        // Bundler-style package: no `type`, no `exports`, `module` names ESM.
        let package = package_from(r#"{"main":"dist/cjs/index.js","module":"dist/es6/index.js"}"#);
        assert!(uses_module_field(
            ExportKind::Import,
            &package,
            "pkg",
            "pkg",
            &conditions,
            &exists
        ));
        assert!(!uses_module_field(
            ExportKind::Require,
            &package,
            "pkg",
            "pkg",
            &conditions,
            &exists
        ));

        // With `exports` the condition set decides; `module` is ignored.
        let exported = package_from(r#"{"exports":{".":"./dist/index.js"},"module":"dist/es6/index.js"}"#);
        assert!(!uses_module_field(
            ExportKind::Import,
            &exported,
            "pkg",
            "pkg",
            &conditions,
            &exists
        ));

        // A missing module target falls through to main and is not marked.
        let missing = package_from(r#"{"main":"dist/cjs/index.js","module":"dist/esm/index.js"}"#);
        assert!(!uses_module_field(
            ExportKind::Import,
            &missing,
            "pkg",
            "pkg",
            &conditions,
            &exists
        ));

        // A subpath specifier resolves through the direct candidate search.
        assert!(!uses_module_field(
            ExportKind::Import,
            &package,
            "pkg",
            "pkg/sub",
            &conditions,
            &exists
        ));
    }

    #[test]
    fn uses_esm_export_reports_import_condition_and_mjs_targets() {
        let esm_for = |kind: ExportKind, json: &str, specifier: &str, extra: &[&str], files: &[&str]| {
            let package = package_from(json);
            let conditions = condition_list(extra);
            let available = file_set(files);
            let exists = |path: &str| available.contains(path);
            uses_esm_export(kind, &package, "pkg", specifier, &conditions, &exists)
        };

        // Conditional root: `import` selects ESM, `require` stays CommonJS.
        let json = r#"{"exports": {".": {"import": "./esm/index.js", "require": "./min/index.js"}}}"#;
        let files = ["esm/index.js", "min/index.js"];
        assert!(esm_for(ExportKind::Import, json, "pkg", &[], &files));
        assert!(!esm_for(ExportKind::Require, json, "pkg", &[], &files));

        // JSON key order puts `require` first but Import mode still picks `import`.
        let json = r#"{"exports": {".": {"require": "./min/index.js", "import": "./esm/index.js"}}}"#;
        assert!(esm_for(ExportKind::Import, json, "pkg", &[], &files));
        assert!(!esm_for(ExportKind::Require, json, "pkg", &[], &files));

        // A plain string target is also resolvable through `require`, so it is
        // not marked ESM even for an Import lookup.
        let json = r#"{"exports": {".": "./esm/index.js"}}"#;
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &files));

        // Exact subpath and wildcard pattern condition objects.
        let json = r#"{"exports": {"./sub": {"import": "./esm/sub.js", "require": "./min/sub.js"}}}"#;
        let files = ["esm/sub.js", "min/sub.js"];
        assert!(esm_for(ExportKind::Import, json, "pkg/sub", &[], &files));
        assert!(!esm_for(ExportKind::Require, json, "pkg/sub", &[], &files));

        let json = r#"{"exports": {"./*": {"import": "./esm/*.js", "require": "./min/*.js"}}}"#;
        let files = ["esm/feature.js", "min/feature.js"];
        assert!(esm_for(ExportKind::Import, json, "pkg/feature", &[], &files));
        assert!(!esm_for(ExportKind::Require, json, "pkg/feature", &[], &files));

        // Monaco-shaped string-target patterns stay CommonJS unless the target
        // is `.mjs`; `.js` files are covered by relative-import propagation.
        let json = r#"{"exports": {"./*.js": "./esm/vs/*.js", "./*": "./esm/vs/*.js"}}"#;
        let files = ["esm/vs/editor/editor.main.js"];
        assert!(!esm_for(
            ExportKind::Import,
            json,
            "pkg/editor/editor.main.js",
            &[],
            &files
        ));

        let json = r#"{"exports": {"./*": "./esm/*.mjs"}}"#;
        let files = ["esm/feature.mjs"];
        assert!(esm_for(ExportKind::Import, json, "pkg/feature", &[], &files));
        assert!(!esm_for(ExportKind::Require, json, "pkg/feature", &[], &files));

        // Nested conditions: the outer `import` key still selects ESM.
        let json = r#"{"exports": {".": {"import": {"browser": "./esm/browser.js", "default": "./esm/default.js"}}}}"#;
        let files = ["esm/browser.js", "esm/default.js"];
        assert!(esm_for(ExportKind::Import, json, "pkg", &["browser"], &files));

        // A `.mjs` target is ESM whichever condition or string selected it.
        let json = r#"{"exports": {".": {"default": "./dist/index.mjs"}}}"#;
        assert!(esm_for(ExportKind::Import, json, "pkg", &[], &["dist/index.mjs"]));
        assert!(!esm_for(ExportKind::Require, json, "pkg", &[], &["dist/index.mjs"]));

        // A `.cjs` target stays CommonJS even under the `import` condition.
        let json = r#"{"exports": {".": {"import": "./index.cjs"}}}"#;
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &["index.cjs"]));

        // `type: "module"` packages already classify by `type`, so no
        // override is reported for them.
        let json = r#"{"type": "module", "exports": {".": {"import": "./esm/index.js", "require": "./min/index.js"}}}"#;
        let files = ["esm/index.js", "min/index.js"];
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &files));
        assert!(!esm_for(ExportKind::Require, json, "pkg", &[], &files));

        let json = r#"{"type": "module", "exports": "./index.js"}"#;
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &["index.js"]));

        // Packages without a usable `exports` field report false.
        let json = r#"{"main": "./index.js", "module": "./esm/index.js"}"#;
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &["esm/index.js"]));
        let json = r#"{"exports": null, "main": "./index.js"}"#;
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &["index.js"]));

        // Mismatched package name and failed resolutions report false.
        let json = r#"{"exports": {".": {"import": "./esm/index.js"}}}"#;
        assert!(!esm_for(ExportKind::Import, json, "other", &[], &["esm/index.js"]));
        assert!(!esm_for(ExportKind::Import, json, "pkg", &[], &["missing.js"]));
        assert!(!esm_for(
            ExportKind::Import,
            json,
            "not a specifier",
            &[],
            &["esm/index.js"]
        ));
    }
}
