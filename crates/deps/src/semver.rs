//! npm semver range validation and version selection.
//!
//! `deno_semver` implements npm's range grammar (`^`, `~`, `||`, x-ranges,
//! hyphen ranges and prerelease rules) and ordering, so Korvid does not carry
//! its own parser. Dist-tags (for example `latest`) parse as valid requirement
//! strings but do not match versions; callers resolve tags through registry
//! metadata.

use deno_semver::{Version, VersionReq};

use crate::DepError;

/// Whether `range` is a valid npm semver range (or dist-tag string).
pub fn validate_range(range: &str) -> Result<(), DepError> {
    parse_range(range).map(|_| ())
}

/// Return the highest version string satisfying `range`, or `None` when no
/// supplied version matches (including an empty version list or a dist-tag
/// range).
pub fn max_satisfying<'a>(
    versions: impl IntoIterator<Item = &'a str>,
    range: &str,
) -> Result<Option<String>, DepError> {
    let requirement = parse_range(range)?;
    if requirement.tag().is_some() {
        return Ok(None);
    }
    let mut best: Option<(Version, &'a str)> = None;
    for raw in versions {
        let version = Version::parse_from_npm(raw).map_err(|error| DepError::SemverVersion {
            version: raw.to_owned(),
            message: error.message().to_owned(),
        })?;
        if requirement.matches(&version) && best.as_ref().is_none_or(|(current, _)| version > *current) {
            best = Some((version, raw));
        }
    }
    Ok(best.map(|(_, raw)| raw.to_owned()))
}

fn parse_range(range: &str) -> Result<VersionReq, DepError> {
    VersionReq::parse_from_npm(range).map_err(|error| DepError::SemverRange {
        range: range.to_owned(),
        message: error.source.message.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn max(versions: &[&str], range: &str) -> Option<String> {
        match max_satisfying(versions.iter().copied(), range) {
            Ok(result) => result,
            Err(error) => panic!("range `{range}` should parse: {error}"),
        }
    }

    #[test]
    fn accepts_valid_npm_ranges() {
        let ranges = [
            "^1.2.3",
            "~1.2.0",
            "~1.2",
            ">=1.0.0 <2.0.0",
            "1.x",
            "1.2.x",
            "*",
            "1.2.3",
            "=1.2.3",
            "1.2.3 - 2.0.0",
            "^1.0.0 || ^2.0.0",
            ">= 1.2 && <= 2.0.0",
            "^1.0.0-beta.1",
            "latest",
        ];
        for range in ranges {
            if let Err(error) = validate_range(range) {
                panic!("range `{range}` should be valid: {error}");
            }
        }
    }

    #[test]
    fn rejects_invalid_ranges() {
        let ranges = [">=", "^", "not a range!!", "^^1.0.0", ">>>1.0.0"];
        for range in ranges {
            match validate_range(range) {
                Err(DepError::SemverRange {
                    range: rejected,
                    message,
                }) => {
                    assert_eq!(rejected, range);
                    assert!(!message.is_empty());
                }
                Err(error) => panic!("unexpected error variant for `{range}`: {error}"),
                Ok(()) => panic!("range `{range}` should be rejected"),
            }
        }
    }

    #[test]
    fn caret_selects_highest_compatible_version() {
        assert_eq!(
            max(&["1.2.0", "1.3.0", "1.9.9", "2.0.0"], "^1.2.0"),
            Some("1.9.9".to_owned())
        );
        assert_eq!(max(&["0.2.0", "0.2.5", "0.3.0"], "^0.2.0"), Some("0.2.5".to_owned()));
        assert_eq!(max(&["0.0.1", "0.0.2"], "^0.0.1"), Some("0.0.1".to_owned()));
    }

    #[test]
    fn tilde_bounds_the_minor_version() {
        assert_eq!(max(&["1.2.0", "1.2.9", "1.3.0"], "~1.2.0"), Some("1.2.9".to_owned()));
        assert_eq!(max(&["1.2.0", "1.9.0", "2.0.0"], "~1.2"), Some("1.2.0".to_owned()));
        assert_eq!(max(&["1.2.0", "1.9.0", "2.0.0"], "~1"), Some("1.9.0".to_owned()));
    }

    #[test]
    fn logical_or_takes_the_highest_across_clauses() {
        assert_eq!(
            max(&["1.5.0", "2.1.0", "3.0.0"], "^1.0.0 || ^2.0.0"),
            Some("2.1.0".to_owned())
        );
    }

    #[test]
    fn supports_x_ranges_star_and_hyphen_ranges() {
        assert_eq!(max(&["1.0.0", "1.9.9", "2.0.0"], "1.x"), Some("1.9.9".to_owned()));
        assert_eq!(max(&["1.2.0", "1.2.9", "1.3.0"], "1.2.x"), Some("1.2.9".to_owned()));
        assert_eq!(max(&["0.1.0", "1.2.3", "2.5.0"], "*"), Some("2.5.0".to_owned()));
        assert_eq!(
            max(&["1.2.2", "1.2.3", "2.0.0", "2.0.1"], "1.2.3 - 2.0.0"),
            Some("2.0.0".to_owned())
        );
    }

    #[test]
    fn prereleases_follow_npm_matching_rules() {
        assert_eq!(max(&["1.3.0-beta.1"], "^1.2.3"), None);
        assert_eq!(
            max(&["1.2.3-beta.1", "1.2.3-beta.2", "1.2.4-beta.1"], "^1.2.3-beta.1"),
            Some("1.2.3-beta.2".to_owned())
        );
        assert_eq!(
            max(&["1.2.3-beta.1", "1.2.3"], "^1.2.3-beta.1"),
            Some("1.2.3".to_owned())
        );
        assert_eq!(
            max(&["1.0.0-alpha", "1.0.0-beta"], ">=1.0.0-alpha <1.0.0"),
            Some("1.0.0-beta".to_owned())
        );
    }

    #[test]
    fn returns_none_for_empty_or_unmatched_lists() {
        assert_eq!(max(&[], "^1.0.0"), None);
        assert_eq!(max(&["1.0.0", "2.0.0"], "^3.0.0"), None);
        assert_eq!(max(&["1.0.0"], "latest"), None);
    }

    #[test]
    fn propagates_invalid_range_and_version_errors() {
        match max_satisfying(["1.0.0"], ">=") {
            Err(DepError::SemverRange { range, .. }) => assert_eq!(range, ">="),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("invalid range should fail"),
        }
        match max_satisfying(["not-a-version"], "^1.0.0") {
            Err(DepError::SemverVersion { version, message }) => {
                assert_eq!(version, "not-a-version");
                assert!(!message.is_empty());
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("invalid version should fail"),
        }
    }
}
