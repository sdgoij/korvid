//! Snapshot paths and relative import specifiers (ADR 006, ADR 025).

/// Whether `specifier` is a built-in module supplied by the runner.
pub(crate) fn is_builtin_specifier(specifier: &str) -> bool {
    matches!(
        specifier,
        "korvid" | "korvid/react" | "korvid/kit" | "korvid/dom" | "korvid/test"
    ) || korvid::adapters::is_adapter_module(specifier)
        || korvid::adapters::is_loader_module(specifier)
        || is_node_builtin(specifier)
}

/// Whether `specifier` is one of Korvid's built-in `node:` modules.
pub(crate) fn is_node_builtin(specifier: &str) -> bool {
    matches!(
        specifier,
        "node:assert"
            | "node:async_hooks"
            | "node:buffer"
            | "node:child_process"
            | "node:crypto"
            | "node:dgram"
            | "node:diagnostics_channel"
            | "node:dns"
            | "node:events"
            | "node:fs"
            | "node:fs/promises"
            | "node:http"
            | "node:https"
            | "node:module"
            | "node:net"
            | "node:os"
            | "node:path"
            | "node:perf_hooks"
            | "node:process"
            | "node:querystring"
            | "node:readline"
            | "node:readline/promises"
            | "node:stream"
            | "node:string_decoder"
            | "node:timers"
            | "node:tls"
            | "node:tty"
            | "node:url"
            | "node:util"
            | "node:v8"
            | "node:vm"
            | "node:worker_threads"
            | "node:zlib"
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

/// Resolve a relative import specifier written in `importer` to the exact
/// normalized snapshot path. Kept for diagnostics/tests; resolution against
/// the project's module set uses [`resolve_existing`] (ADR 025).
pub fn resolve_relative(specifier: &str, importer: &str) -> Option<String> {
    ts::resolution_candidates(specifier, importer).into_iter().next()
}

/// Resolve a relative specifier to the first TypeScript-aware candidate that
/// exists in the project's module set.
pub fn resolve_existing(specifier: &str, importer: &str, known: impl Fn(&str) -> bool) -> Option<String> {
    ts::resolution_candidates(specifier, importer)
        .into_iter()
        .find(|candidate| known(candidate))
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
        assert!(is_node_builtin("node:stream"));
        assert!(is_node_builtin("node:zlib"));
        assert!(is_node_builtin("node:crypto"));
        assert!(is_node_builtin("node:child_process"));
        assert!(is_node_builtin("node:querystring"));
        assert!(is_node_builtin("node:net"));
        assert!(is_node_builtin("node:tls"));
        assert!(is_node_builtin("node:http"));
        assert!(is_node_builtin("node:https"));
        assert!(is_node_builtin("node:worker_threads"));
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
