//! Module specifiers and snapshot paths (ADR 006, ADR 025).
//!
//! Snapshot paths are project-relative, `/`-separated and cannot escape the
//! snapshot root. Relative import specifiers normalise against the importing
//! module's path; `"korvid"`, `"korvid/react"`, `"korvid/kit"`,
//! `"korvid/dom"`, `"korvid/test"` and the supported `node:` built-ins are the
//! built-in specifiers.

/// Check a snapshot file path: relative, `/`-separated, no `.` or `..`
/// segments, no empty segments, no leading `/` and no backslashes.
pub(crate) fn is_canonical_bundle_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    path.split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// Whether `specifier` is a built-in specifier.
pub(crate) fn is_builtin_specifier(specifier: &str) -> bool {
    matches!(
        specifier,
        "korvid" | "korvid/react" | "korvid/kit" | "korvid/dom" | "korvid/test"
    ) || crate::adapters::is_adapter_module(specifier)
        || crate::adapters::is_loader_module(specifier)
        || crate::node_modules::is_node_module(specifier)
}

/// Resolve an import specifier written in `referrer` to the snapshot key the
/// module registry holds. Built-ins resolve first; relative specifiers use the
/// shared TypeScript-aware candidate table against `known` (the bundle's files
/// or host aliases). Returns `None` for bare specifiers other than the
/// built-ins, for paths that escape the root, and when no candidate exists.
pub(crate) fn resolve_specifier(
    specifier: &str,
    referrer: Option<&str>,
    known: impl Fn(&str) -> bool,
) -> Option<String> {
    if is_builtin_specifier(specifier) {
        return Some(specifier.to_owned());
    }
    let referrer = referrer?;
    ts::resolution_candidates(specifier, referrer)
        .into_iter()
        .find(|candidate| known(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolved(specifier: &str, referrer: Option<&str>) -> Option<String> {
        resolve_specifier(specifier, referrer, |_| true)
    }

    #[test]
    fn resolves_sibling_and_child_specifiers() {
        assert_eq!(
            resolved("./util.js", Some("src/main.js")).as_deref(),
            Some("src/util.js")
        );
        assert_eq!(
            resolved("./lib/a.js", Some("src/main.js")).as_deref(),
            Some("src/lib/a.js")
        );
        assert_eq!(
            resolved("../shared.js", Some("src/lib/a.js")).as_deref(),
            Some("src/shared.js")
        );
        assert_eq!(
            resolved("./main.js", Some("src/main.js")).as_deref(),
            Some("src/main.js")
        );
        assert_eq!(resolved("./a.js", Some("main.js")).as_deref(), Some("a.js"));
    }

    #[test]
    fn normalises_dot_segments_inside_a_specifier() {
        assert_eq!(
            resolved("./lib/../util.js", Some("src/main.js")).as_deref(),
            Some("src/util.js")
        );
        assert_eq!(
            resolved("././lib/./a.js", Some("src/main.js")).as_deref(),
            Some("src/lib/a.js")
        );
    }

    #[test]
    fn resolves_typescript_candidates_against_bundle_files() {
        let files = ["src/util.ts", "src/App.tsx", "src/lib/index.ts"];
        let known = |candidate: &str| files.contains(&candidate);
        assert_eq!(
            resolve_specifier("./util.js", Some("src/main.ts"), known).as_deref(),
            Some("src/util.ts")
        );
        assert_eq!(
            resolve_specifier("./App.jsx", Some("src/main.tsx"), known).as_deref(),
            Some("src/App.tsx")
        );
        assert_eq!(
            resolve_specifier("./lib", Some("src/main.ts"), known).as_deref(),
            Some("src/lib/index.ts")
        );
        assert_eq!(
            resolve_specifier("./util", Some("src/main.ts"), known).as_deref(),
            Some("src/util.ts")
        );
    }

    #[test]
    fn rejects_specifiers_that_escape_the_snapshot_root() {
        assert_eq!(resolved("../main.js", Some("main.js")), None);
        assert_eq!(resolved("../../secret.js", Some("src/main.js")), None);
        assert_eq!(resolved("./../../secret.js", Some("src/main.js")), None);
    }

    #[test]
    fn rejects_bare_and_absolute_specifiers_except_korvid() {
        assert_eq!(resolved("../x.js", None), None);
        assert_eq!(resolved("./x.js", None), None);
        assert_eq!(resolved("lodash", Some("src/main.js")), None);
        assert_eq!(resolved("/abs.js", Some("src/main.js")), None);
        assert_eq!(resolved("./", Some("src/main.js")), None);
        assert_eq!(resolved("./lib/", Some("src/main.js")), None);
        assert_eq!(resolved("./..", Some("src/main.js")), None);
        assert_eq!(resolved("korvid", Some("src/main.js")).as_deref(), Some("korvid"));
        assert_eq!(resolved("korvid", None).as_deref(), Some("korvid"));
        assert_eq!(
            resolved("korvid/test", Some("tests/a.test.js")).as_deref(),
            Some("korvid/test")
        );
        assert_eq!(
            resolved("korvid/react", Some("src/main.js")).as_deref(),
            Some("korvid/react")
        );
        assert_eq!(
            resolved("korvid/dom", Some("src/main.js")).as_deref(),
            Some("korvid/dom")
        );
        assert_eq!(resolved("node:path", Some("src/main.js")).as_deref(), Some("node:path"));
        assert_eq!(resolved("node:fs/promises", None).as_deref(), Some("node:fs/promises"));
        assert_eq!(resolved("node:unknown", Some("src/main.js")), None);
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
