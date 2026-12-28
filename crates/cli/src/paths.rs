//! Snapshot paths and relative import specifiers (ADR 006).

/// Whether `specifier` is one of Korvid's built-in `node:` modules.
pub(crate) fn is_node_builtin(specifier: &str) -> bool {
    matches!(
        specifier,
        "node:assert"
            | "node:buffer"
            | "node:events"
            | "node:fs"
            | "node:fs/promises"
            | "node:path"
            | "node:process"
            | "node:url"
            | "node:util"
    )
}

/// Check a snapshot file path: relative, `/`-separated, no `.` or `..`
/// segments, no empty segments, no leading `/` and no backslashes.
pub fn is_canonical_bundle_path(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') {
        return false;
    }
    path.split('/')
        .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

/// Resolve a relative import specifier written in `importer` to a snapshot
/// path. Returns `None` for bare or absolute specifiers and for paths that
/// escape the snapshot root, or name a directory.
pub fn resolve_relative(specifier: &str, importer: &str) -> Option<String> {
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return None;
    }
    let last = specifier.rsplit('/').next().unwrap_or("");
    if last.is_empty() || last == "." || last == ".." {
        return None;
    }
    let directory = match importer.rsplit_once('/') {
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
    fn resolves_relative_specifiers_like_the_runner() {
        assert_eq!(
            resolve_relative("./util.js", "src/main.js").as_deref(),
            Some("src/util.js")
        );
        assert_eq!(
            resolve_relative("../shared.js", "src/lib/a.js").as_deref(),
            Some("src/shared.js")
        );
        assert_eq!(
            resolve_relative("./lib/../util.js", "src/main.js").as_deref(),
            Some("src/util.js")
        );
        assert_eq!(resolve_relative("./a.js", "main.js").as_deref(), Some("a.js"));
        assert!(is_node_builtin("node:path"));
        assert!(is_node_builtin("node:fs/promises"));
        assert!(!is_node_builtin("node:unknown"));
    }

    #[test]
    fn rejects_bare_absolute_escaping_and_directory_specifiers() {
        assert_eq!(resolve_relative("lodash", "src/main.js"), None);
        assert_eq!(resolve_relative("/abs.js", "src/main.js"), None);
        assert_eq!(resolve_relative("../main.js", "main.js"), None);
        assert_eq!(resolve_relative("./../../secret.js", "src/main.js"), None);
        assert_eq!(resolve_relative("./", "src/main.js"), None);
        assert_eq!(resolve_relative("./lib/", "src/main.js"), None);
        assert_eq!(resolve_relative("./..", "src/main.js"), None);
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
