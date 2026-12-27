//! Include glob patterns for `korvid.toml` (`build.include`).
//!
//! Patterns are project-relative and `/`-separated. `*` matches any run of
//! characters inside one segment, `?` one character, and `**` as a whole
//! segment matches zero or more segments.

use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum GlobError {
    #[error("invalid include glob `{pattern}`: {reason}")]
    Invalid { pattern: String, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    DoubleStar,
    Parts(Vec<Part>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Char(char),
    One,
    Star,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    source: String,
    segments: Vec<Segment>,
}

impl Pattern {
    pub fn parse(pattern: &str) -> Result<Self, GlobError> {
        let invalid = |reason: &str| GlobError::Invalid {
            pattern: pattern.to_owned(),
            reason: reason.to_owned(),
        };
        if pattern.is_empty() {
            return Err(invalid("the pattern is empty"));
        }
        if pattern.starts_with('/') {
            return Err(invalid("patterns are project-relative and cannot start with `/`"));
        }
        if pattern.contains('\\') {
            return Err(invalid("use `/` as the path separator"));
        }
        let mut segments = Vec::new();
        for segment in pattern.split('/') {
            if segment.is_empty() {
                return Err(invalid("the pattern has an empty path segment"));
            }
            if segment == "." || segment == ".." {
                return Err(invalid("`.` and `..` segments are not allowed"));
            }
            if segment == "**" {
                segments.push(Segment::DoubleStar);
                continue;
            }
            if segment.contains("**") {
                return Err(invalid("`**` must be a whole path segment"));
            }
            let mut parts = Vec::new();
            for character in segment.chars() {
                match character {
                    '*' => parts.push(Part::Star),
                    '?' => parts.push(Part::One),
                    other => parts.push(Part::Char(other)),
                }
            }
            segments.push(Segment::Parts(parts));
        }
        Ok(Self {
            source: pattern.to_owned(),
            segments,
        })
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    /// Whether the pattern matches a file path.
    pub fn matches(&self, path: &str) -> bool {
        let segments: Vec<&str> = path.split('/').collect();
        match_segments(&self.segments, &segments)
    }

    /// Whether a file below `directory` (given as path segments) could still
    /// match the pattern; lets the collector prune directories that cannot.
    pub fn may_match_under(&self, directory: &[&str]) -> bool {
        may_match_prefix(&self.segments, directory)
    }
}

fn match_segments(pattern: &[Segment], path: &[&str]) -> bool {
    match pattern.first() {
        None => path.is_empty(),
        Some(Segment::DoubleStar) => (0..=path.len()).any(|skip| match_segments(&pattern[1..], &path[skip..])),
        Some(Segment::Parts(parts)) => match path.first() {
            Some(segment) => match_parts(parts, segment) && match_segments(&pattern[1..], &path[1..]),
            None => false,
        },
    }
}

fn may_match_prefix(pattern: &[Segment], directory: &[&str]) -> bool {
    match (pattern.first(), directory.first()) {
        (None, _) => false,
        (Some(Segment::DoubleStar), _) => true,
        (Some(Segment::Parts(_)), None) => true,
        (Some(Segment::Parts(parts)), Some(segment)) => {
            match_parts(parts, segment) && may_match_prefix(&pattern[1..], &directory[1..])
        }
    }
}

fn match_parts(parts: &[Part], segment: &str) -> bool {
    let characters: Vec<char> = segment.chars().collect();
    match_parts_at(parts, &characters)
}

fn match_parts_at(parts: &[Part], characters: &[char]) -> bool {
    match parts.first() {
        None => characters.is_empty(),
        Some(Part::Star) => (0..=characters.len()).any(|skip| match_parts_at(&parts[1..], &characters[skip..])),
        Some(Part::One) => match characters.first() {
            Some(_) => match_parts_at(&parts[1..], &characters[1..]),
            None => false,
        },
        Some(Part::Char(expected)) => match characters.first() {
            Some(actual) if actual == expected => match_parts_at(&parts[1..], &characters[1..]),
            _ => false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(source: &str) -> Pattern {
        match Pattern::parse(source) {
            Ok(pattern) => pattern,
            Err(error) => panic!("`{source}` should parse: {error}"),
        }
    }

    #[test]
    fn default_patterns_match_their_trees() {
        let src = pattern("src/**");
        assert!(src.matches("src/main.js"));
        assert!(src.matches("src/lib/util.js"));
        assert!(!src.matches("assets/logo.png"));
        assert!(!src.matches("srcx/main.js"));
        let assets = pattern("assets/**");
        assert!(assets.matches("assets/logo.png"));
        assert!(!assets.matches("src/main.js"));
    }

    #[test]
    fn star_question_mark_and_double_star_match_as_documented() {
        assert!(pattern("src/*.js").matches("src/main.js"));
        assert!(!pattern("src/*.js").matches("src/lib/util.js"));
        assert!(pattern("src/**/*.js").matches("src/util.js"));
        assert!(pattern("src/**/*.js").matches("src/lib/util.js"));
        assert!(pattern("?.txt").matches("a.txt"));
        assert!(!pattern("?.txt").matches("ab.txt"));
        assert!(pattern("**/x.js").matches("x.js"));
        assert!(pattern("*").matches("file.txt"));
        assert!(!pattern("*").matches("dir/file.txt"));
    }

    #[test]
    fn rejects_absolute_backslash_dotdot_and_partial_double_stars() {
        for bad in [
            "",
            "/src/**",
            "src\\main.js",
            "src//main.js",
            "src/../main.js",
            "./src/**",
            "src/**/*.js/",
            "src/a**b.js",
            "src/",
        ] {
            assert!(Pattern::parse(bad).is_err(), "`{bad}` should be rejected");
        }
    }

    #[test]
    fn pruning_keeps_only_directories_that_can_match() {
        let src = pattern("src/**");
        assert!(src.may_match_under(&[]));
        assert!(src.may_match_under(&["src"]));
        assert!(src.may_match_under(&["src", "lib"]));
        assert!(!src.may_match_under(&["assets"]));
        assert!(!src.may_match_under(&["src2"]));
        let top = pattern("*.js");
        assert!(top.may_match_under(&[]));
        assert!(!top.may_match_under(&["src"]));
        let deep = pattern("src/**/*.js");
        assert!(deep.may_match_under(&["src"]));
        assert!(deep.may_match_under(&["src", "lib"]));
        assert!(!deep.may_match_under(&["assets"]));
    }
}
