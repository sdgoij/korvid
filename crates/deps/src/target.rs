//! Target descriptions and npm `os`/`cpu`/`libc` matching
//! (docs/native-packages.md).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::DepError;

/// The platform target used for optional-package selection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    pub triple: String,
    pub os: String,
    pub cpu: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libc: Option<String>,
}

impl Target {
    /// Parse a Rust-style target triple into the npm platform fields.
    pub fn parse(triple: &str) -> Result<Self, DepError> {
        let triple = triple.trim();
        if triple.is_empty() {
            return Err(DepError::InvalidTarget {
                target: triple.to_owned(),
                message: "target triple is empty".to_owned(),
            });
        }
        let parts: Vec<&str> = triple.split('-').collect();
        if parts.len() < 3 {
            return Err(DepError::InvalidTarget {
                target: triple.to_owned(),
                message: "expected an architecture-vendor-os[-env] triple".to_owned(),
            });
        }
        let cpu = npm_cpu(parts[0]).ok_or_else(|| DepError::InvalidTarget {
            target: triple.to_owned(),
            message: format!("unsupported architecture `{}`", parts[0]),
        })?;
        let os = npm_os(&parts).ok_or_else(|| DepError::InvalidTarget {
            target: triple.to_owned(),
            message: "unsupported operating system".to_owned(),
        })?;
        let libc = if os == "linux" {
            linux_libc(&parts).map(str::to_owned)
        } else {
            None
        };
        Ok(Self {
            triple: triple.to_owned(),
            os: os.to_owned(),
            cpu: cpu.to_owned(),
            libc,
        })
    }

    /// The target this binary was built for.
    pub fn current() -> Result<Self, DepError> {
        Self::parse(env!("KORVID_DEPS_TARGET"))
    }
}

impl fmt::Display for Target {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.triple)
    }
}

fn npm_cpu(arch: &str) -> Option<&'static str> {
    match arch {
        "x86_64" => Some("x64"),
        "aarch64" => Some("arm64"),
        "i386" | "i586" | "i686" | "x86" => Some("ia32"),
        "arm" => Some("arm"),
        value if value.starts_with("armv") => Some("arm"),
        "riscv64" => Some("riscv64"),
        _ => None,
    }
}

fn npm_os(parts: &[&str]) -> Option<&'static str> {
    for part in parts {
        let os = match *part {
            "windows" => Some("win32"),
            "darwin" => Some("darwin"),
            "linux" => Some("linux"),
            "android" => Some("android"),
            "freebsd" => Some("freebsd"),
            "openbsd" => Some("openbsd"),
            "netbsd" => Some("netbsd"),
            "dragonfly" => Some("dragonfly"),
            "sunos" => Some("sunos"),
            "aix" => Some("aix"),
            _ => None,
        };
        if os.is_some() {
            return os;
        }
    }
    None
}

fn linux_libc(parts: &[&str]) -> Option<&'static str> {
    for part in parts {
        if *part == "musl" {
            return Some("musl");
        }
        if *part == "gnu" || part.starts_with("gnu") {
            return Some("glibc");
        }
    }
    None
}

/// Why a package's platform lists reject `target`, or `None` when it matches.
pub fn platform_mismatch(
    os: Option<&[String]>,
    cpu: Option<&[String]>,
    libc: Option<&[String]>,
    target: &Target,
) -> Option<String> {
    let mut mismatches = Vec::new();
    if let Some(reason) = list_mismatch("os", os, &target.os) {
        mismatches.push(reason);
    }
    if let Some(reason) = list_mismatch("cpu", cpu, &target.cpu) {
        mismatches.push(reason);
    }
    if let Some(expected) = target.libc.as_deref()
        && let Some(reason) = list_mismatch("libc", libc, expected)
    {
        mismatches.push(reason);
    }
    if mismatches.is_empty() {
        None
    } else {
        Some(mismatches.join("; "))
    }
}

/// Whether a package's platform lists accept `target`.
pub fn platform_compatible(
    os: Option<&[String]>,
    cpu: Option<&[String]>,
    libc: Option<&[String]>,
    target: &Target,
) -> bool {
    platform_mismatch(os, cpu, libc, target).is_none()
}

/// The deterministic warning for an optional package not selected for `target`.
pub fn optional_skip_warning(key: &str, target: &Target, reason: &str) -> String {
    format!(
        "optional package `{key}` skipped for target `{}`: {reason}",
        target.triple
    )
}

fn list_mismatch(field: &str, list: Option<&[String]>, host: &str) -> Option<String> {
    if matches_platform_list(list, host) {
        return None;
    }
    let values = list.map(|items| items.join(", ")).unwrap_or_default();
    Some(format!("{field} [{values}] does not include `{host}`"))
}

/// npm's conservative `os`/`cpu`/`libc` list rule: absent or empty allows every
/// host; an explicit `!value` excludes it; otherwise a matching positive (or
/// `any`) entry is required. A list of only negations allows any non-excluded
/// host.
pub(crate) fn matches_platform_list(list: Option<&[String]>, host: &str) -> bool {
    let Some(list) = list else {
        return true;
    };
    let mut has_positive = false;
    let mut positive_match = false;
    for entry in list {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        if let Some(excluded) = entry.strip_prefix('!') {
            if excluded.eq_ignore_ascii_case(host) {
                return false;
            }
        } else {
            has_positive = true;
            if entry.eq_ignore_ascii_case("any") || entry.eq_ignore_ascii_case(host) {
                positive_match = true;
            }
        }
    }
    if has_positive { positive_match } else { true }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_native_triples() {
        let windows = match Target::parse("x86_64-pc-windows-msvc") {
            Ok(target) => target,
            Err(error) => panic!("windows target should parse: {error}"),
        };
        assert_eq!(windows.os, "win32");
        assert_eq!(windows.cpu, "x64");
        assert_eq!(windows.libc, None);

        let linux = match Target::parse("aarch64-unknown-linux-gnu") {
            Ok(target) => target,
            Err(error) => panic!("linux target should parse: {error}"),
        };
        assert_eq!(linux.os, "linux");
        assert_eq!(linux.cpu, "arm64");
        assert_eq!(linux.libc.as_deref(), Some("glibc"));

        let musl = match Target::parse("x86_64-unknown-linux-musl") {
            Ok(target) => target,
            Err(error) => panic!("musl target should parse: {error}"),
        };
        assert_eq!(musl.libc.as_deref(), Some("musl"));

        let mac = match Target::parse("aarch64-apple-darwin") {
            Ok(target) => target,
            Err(error) => panic!("mac target should parse: {error}"),
        };
        assert_eq!(mac.os, "darwin");
        assert_eq!(mac.cpu, "arm64");
        assert_eq!(mac.libc, None);
    }

    #[test]
    fn rejects_unknown_or_malformed_targets() {
        for bad in ["", "x86_64", "mips64-unknown-linux-gnu", "x86_64-unknown-plan9"] {
            match Target::parse(bad) {
                Err(DepError::InvalidTarget { target, .. }) => assert_eq!(target, bad),
                Err(error) => panic!("unexpected error for `{bad}`: {error}"),
                Ok(_) => panic!("`{bad}` should be rejected"),
            }
        }
    }

    #[test]
    fn platform_lists_follow_npm_negation_and_any_rules() {
        let linux = ["linux".to_owned()];
        assert!(matches_platform_list(None, "linux"));
        assert!(matches_platform_list(Some(&[]), "linux"));
        assert!(matches_platform_list(Some(&linux), "linux"));
        assert!(!matches_platform_list(Some(&linux), "win32"));
        assert!(matches_platform_list(Some(&["any".to_owned()]), "win32"));
        assert!(!matches_platform_list(Some(&["!linux".to_owned()]), "linux"));
        assert!(matches_platform_list(Some(&["!win32".to_owned()]), "linux"));
        assert!(!matches_platform_list(
            Some(&["any".to_owned(), "!win32".to_owned()]),
            "win32"
        ));
        assert!(matches_platform_list(
            Some(&["any".to_owned(), "!win32".to_owned()]),
            "linux"
        ));
    }

    #[test]
    fn platform_matching_checks_os_cpu_and_libc() {
        let linux_x64 = match Target::parse("x86_64-unknown-linux-gnu") {
            Ok(target) => target,
            Err(error) => panic!("target should parse: {error}"),
        };
        assert!(platform_compatible(
            Some(&["linux".to_owned()]),
            Some(&["x64".to_owned()]),
            Some(&["glibc".to_owned()]),
            &linux_x64
        ));
        assert!(!platform_compatible(
            Some(&["linux".to_owned()]),
            Some(&["arm64".to_owned()]),
            None,
            &linux_x64
        ));
        assert!(!platform_compatible(
            Some(&["linux".to_owned()]),
            Some(&["x64".to_owned()]),
            Some(&["musl".to_owned()]),
            &linux_x64
        ));
    }
}
