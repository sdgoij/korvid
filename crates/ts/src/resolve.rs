//! TypeScript-aware relative module specifier candidates (ADR 025).
//!
//! The module key stays the original source path, including `.ts`/`.tsx`/
//! `.mts`. Imports may use the emitted JavaScript spelling (`./x.js` for
//! `x.ts`), the TypeScript spelling (`./x.ts`), or be extensionless.

const EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];

/// Ordered module-key candidates for a relative specifier written in
/// `importer`. Bare and absolute specifiers, and specifiers that escape the
/// project root, return an empty list. The first candidate present in the
/// project's module set wins; `crates/cli` and `crates/korvid` both use this
/// table so build/check and disk/dev/test resolve identically.
pub fn resolution_candidates(specifier: &str, importer: &str) -> Vec<String> {
    if !(specifier.starts_with("./") || specifier.starts_with("../")) {
        return Vec::new();
    }
    let last = specifier.rsplit('/').next().unwrap_or("");
    if last.is_empty() || last == "." || last == ".." {
        return Vec::new();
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
                if parts.pop().is_none() {
                    return Vec::new();
                }
            }
            other => {
                if other.contains('\\') {
                    return Vec::new();
                }
                parts.push(other);
            }
        }
    }
    if parts.is_empty() {
        return Vec::new();
    }
    let base = parts.join("/");
    let mut candidates = Vec::new();
    push(&mut candidates, base.clone());

    let lower = base.to_ascii_lowercase();
    let swapped: &[&str] = if lower.ends_with(".js") {
        &["ts", "tsx"]
    } else if lower.ends_with(".jsx") {
        &["tsx"]
    } else if lower.ends_with(".mjs") {
        &["mts"]
    } else if lower.ends_with(".cjs") {
        &["cts"]
    } else {
        &[]
    };
    if !swapped.is_empty()
        && let Some((stem, _)) = base.rsplit_once('.')
    {
        for extension in swapped {
            push(&mut candidates, format!("{stem}.{extension}"));
        }
    }

    let last_segment = base.rsplit('/').next().unwrap_or("");
    if !last_segment.contains('.') {
        for extension in EXTENSIONS {
            push(&mut candidates, format!("{base}.{extension}"));
        }
        for extension in EXTENSIONS {
            push(&mut candidates, format!("{base}/index.{extension}"));
        }
    }
    candidates
}

fn push(candidates: &mut Vec<String>, candidate: String) {
    if !candidates.contains(&candidate) {
        candidates.push(candidate);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_and_emitted_extensions_map_to_typescript_keys() {
        assert_eq!(
            resolution_candidates("./util.js", "src/main.ts"),
            vec!["src/util.js", "src/util.ts", "src/util.tsx"]
        );
        assert_eq!(
            resolution_candidates("./App.jsx", "src/main.tsx"),
            vec!["src/App.jsx", "src/App.tsx"]
        );
        assert_eq!(
            resolution_candidates("./mod.mjs", "src/main.mts"),
            vec!["src/mod.mjs", "src/mod.mts"]
        );
        assert_eq!(
            resolution_candidates("./legacy.cjs", "src/main.ts"),
            vec!["src/legacy.cjs", "src/legacy.cts"]
        );
        assert_eq!(resolution_candidates("./util.ts", "src/main.ts"), vec!["src/util.ts"]);
    }

    #[test]
    fn extensionless_specifiers_try_files_then_indexes() {
        let candidates = resolution_candidates("./util", "src/main.ts");
        assert_eq!(candidates[0], "src/util");
        assert_eq!(candidates[1], "src/util.ts");
        assert_eq!(candidates[2], "src/util.tsx");
        assert!(candidates.contains(&"src/util/index.ts".to_owned()));
        assert!(candidates.contains(&"src/util/index.js".to_owned()));
    }

    #[test]
    fn normalises_dot_segments_and_rejects_escapes_and_bare_names() {
        assert_eq!(
            resolution_candidates("./lib/../util.js", "src/main.ts"),
            vec!["src/util.js", "src/util.ts", "src/util.tsx"]
        );
        assert!(resolution_candidates("../main.ts", "main.ts").is_empty());
        assert!(resolution_candidates("./../../secret.ts", "src/main.ts").is_empty());
        assert!(resolution_candidates("./lib/", "src/main.ts").is_empty());
        assert!(resolution_candidates("./..", "src/main.ts").is_empty());
        assert!(resolution_candidates("korvid", "src/main.ts").is_empty());
        assert!(resolution_candidates("/abs.ts", "src/main.ts").is_empty());
        assert!(resolution_candidates("lodash", "src/main.ts").is_empty());
    }
}
