//! Module specifiers and snapshot paths (ADR 006).
//!
//! Snapshot paths are project-relative, `/`-separated and cannot escape the
//! snapshot root. Relative import specifiers normalise against the importing
//! module's path; `"korvid"`, `"korvid/react"`, `"korvid/test"` and the
//! supported `node:` built-ins are the built-in specifiers.

/// Check a snapshot file path: relative, `/`-separated, no `.` or `..`
/// segments, no empty segments, no leading `/` and no backslashes.
pub(crate) fn is_canonical_bundle_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    path.split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// Resolve an import specifier written in `referrer` to the snapshot key the
/// module registry holds. Returns `None` for bare specifiers other than the
/// built-ins, for paths that escape the root, and for anything that is not a
/// relative specifier.
pub(crate) fn is_builtin_specifier(specifier: &str) -> bool {
    matches!(specifier, "korvid" | "korvid/react" | "korvid/test") || crate::node_modules::is_node_module(specifier)
}

pub(crate) fn resolve_specifier(specifier: &str, referrer: Option<&str>) -> Option<String> {
    if is_builtin_specifier(specifier) {
        return Some(specifier.to_owned());
    }
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return None;
    }
    // A specifier naming a directory (or ending in a dot segment) has no
    // module file to resolve to.
    let last = specifier.rsplit('/').next().unwrap_or("");
    if last.is_empty() || last == "." || last == ".." {
        return None;
    }
    let referrer = referrer?;
    let directory = match referrer.rsplit_once('/') {
        Some((directory, _)) => directory,
        None => "",
    };
    let mut parts: Vec<&str> = directory.split('/').filter(|segment| !segment.is_empty()).collect();
    for segment in specifier.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => {
                if other.contains('\\') {
                    return None;
                }
                parts.push(other);
            }
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_sibling_and_child_specifiers() {
        assert_eq!(
            resolve_specifier("./util.js", Some("src/main.js")).as_deref(),
            Some("src/util.js")
        );
        assert_eq!(
            resolve_specifier("./lib/a.js", Some("src/main.js")).as_deref(),
            Some("src/lib/a.js")
        );
        assert_eq!(
            resolve_specifier("../shared.js", Some("src/lib/a.js")).as_deref(),
            Some("src/shared.js")
        );
        assert_eq!(
            resolve_specifier("./main.js", Some("src/main.js")).as_deref(),
            Some("src/main.js")
        );
        assert_eq!(resolve_specifier("./a.js", Some("main.js")).as_deref(), Some("a.js"));
    }

    #[test]
    fn normalises_dot_segments_inside_a_specifier() {
        assert_eq!(
            resolve_specifier("./lib/../util.js", Some("src/main.js")).as_deref(),
            Some("src/util.js")
        );
        assert_eq!(
            resolve_specifier("././lib/./a.js", Some("src/main.js")).as_deref(),
            Some("src/lib/a.js")
        );
    }

    #[test]
    fn rejects_specifiers_that_escape_the_snapshot_root() {
        assert_eq!(resolve_specifier("../main.js", Some("main.js")), None);
        assert_eq!(resolve_specifier("../../secret.js", Some("src/main.js")), None);
        assert_eq!(resolve_specifier("./../../secret.js", Some("src/main.js")), None);
    }

    #[test]
    fn rejects_bare_and_absolute_specifiers_except_korvid() {
        assert_eq!(resolve_specifier("../x.js", None), None);
        assert_eq!(resolve_specifier("./x.js", None), None);
        assert_eq!(resolve_specifier("lodash", Some("src/main.js")), None);
        assert_eq!(resolve_specifier("/abs.js", Some("src/main.js")), None);
        assert_eq!(resolve_specifier("./", Some("src/main.js")), None);
        assert_eq!(resolve_specifier("./lib/", Some("src/main.js")), None);
        assert_eq!(resolve_specifier("./..", Some("src/main.js")), None);
        assert_eq!(
            resolve_specifier("korvid", Some("src/main.js")).as_deref(),
            Some("korvid")
        );
        assert_eq!(resolve_specifier("korvid", None).as_deref(), Some("korvid"));
        assert_eq!(
            resolve_specifier("korvid/test", Some("tests/a.test.js")).as_deref(),
            Some("korvid/test")
        );
        assert_eq!(
            resolve_specifier("korvid/react", Some("src/main.js")).as_deref(),
            Some("korvid/react")
        );
        assert_eq!(
            resolve_specifier("node:path", Some("src/main.js")).as_deref(),
            Some("node:path")
        );
        assert_eq!(
            resolve_specifier("node:fs/promises", None).as_deref(),
            Some("node:fs/promises")
        );
        assert_eq!(resolve_specifier("node:unknown", Some("src/main.js")), None);
    }

    #[test]
    fn canonical_bundle_paths_are_relative_and_normalised() {
        assert!(is_canonical_bundle_path("src/main.js"));
        assert!(is_canonical_bundle_path("assets/logo.png"));
        assert!(!is_canonical_bundle_path(""));
        assert!(!is_canonical_bundle_path("/src/main.js"));
        assert!(!is_canonical_bundle_path("../main.js"));
        assert!(!is_canonical_bundle_path("src/../main.js"));
        assert!(!is_canonical_bundle_path("src//main.js"));
        assert!(!is_canonical_bundle_path("src\\main.js"));
        assert!(!is_canonical_bundle_path("./main.js"));
    }
}
