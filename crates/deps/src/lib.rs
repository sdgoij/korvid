//! npm dependency primitives for the CLI (docs/dependencies.md).
//!
//! This crate owns the small, dependency-light core: dependency `package.json`
//! parsing, the root `package.json` import helper, the `korvid.lock` schema and
//! npm semver range helpers. Registry, store and install logic stay in later
//! layers.

pub mod dependency_spec;
pub mod lockfile;
pub mod package_json;
pub mod semver;

use thiserror::Error;

pub use crate::dependency_spec::DependencySpec;
pub use crate::lockfile::{LOCKFILE_VERSION, LockRoot, LockedPackage, Lockfile};
pub use crate::package_json::{PackageJson, RootPackageDependencies, parse_root_dependencies};
pub use crate::semver::{max_satisfying, validate_range};

/// Errors from parsing dependency metadata and npm semver ranges.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DepError {
    #[error("invalid package.json: {0}")]
    PackageJson(String),
    #[error("invalid root package.json: {0}")]
    RootPackageJson(String),
    #[error("invalid lockfile: {0}")]
    Lockfile(String),
    #[error("unsupported lockfileVersion {version}: expected {expected}")]
    LockfileVersion { version: u64, expected: u64 },
    #[error("invalid npm semver range `{range}`: {message}")]
    SemverRange { range: String, message: String },
    #[error("invalid npm version `{version}`: {message}")]
    SemverVersion { version: String, message: String },
}
