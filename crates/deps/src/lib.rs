//! npm dependency primitives for the CLI (docs/dependencies.md).
//!
//! This crate owns the small, dependency-light core: dependency `package.json`
//! parsing, the root `package.json` import helper, the `korvid.lock` schema,
//! npm semver range helpers, SRI integrity verification, the Cargo-like
//! global dependency store, the read-only pnpm store importer and the registry
//! metadata client and cache. Install orchestration stays in later layers.

pub mod dependency_spec;
pub mod exports;
pub mod integrity;
pub mod lockfile;
pub mod package_json;
pub mod pnpm;
pub mod registry;
pub mod resolve;
pub mod semver;
pub mod store;
pub mod target;

use thiserror::Error;

pub use crate::dependency_spec::DependencySpec;
pub use crate::exports::{
    ExportKind, resolve_package_specifier, resolve_package_specifier_for, resolve_package_subpath,
    resolve_package_subpath_for, split_package_specifier, uses_esm_export, uses_module_field,
};
pub use crate::integrity::{
    HashAlgorithm, Integrity, VerifiedIntegrity, hash_hex, parse_integrity, sha1_hex, sha512_hex, sri_sha1, sri_sha512,
    verify_bytes,
};
pub use crate::lockfile::{LOCKFILE_VERSION, LockRoot, LockedPackage, Lockfile};
pub use crate::package_json::{PackageJson, RootPackageDependencies, parse_root_dependencies};
pub use crate::pnpm::{
    ImportedPnpmPackage, PnpmError, PnpmStore, SUPPORTED_LAYOUT_VERSION, default_pnpm_store_candidates,
    store_dir_from_modules_yaml,
};
pub use crate::registry::{
    DistMetadata, PackageVersion, Packument, Registry, RegistryRequest, RegistryResponse, RegistryTransport,
    UreqTransport,
};
pub use crate::resolve::{ResolutionOutcome, RootRequirements, resolve_dependencies, resolve_dependencies_for_target};
pub use crate::semver::{max_satisfying, validate_range};
pub use crate::store::{Platform, Store, StoredBlob, default_cache_root, escape_package_key, resolve_cache_root};
pub use crate::target::{Target, optional_skip_warning, platform_compatible, platform_mismatch};

/// Errors from parsing dependency metadata and npm semver ranges, and from
/// integrity verification and the dependency store.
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
    #[error("invalid integrity `{value}`: {message}")]
    Integrity { value: String, message: String },
    #[error("integrity mismatch for {algorithm}: expected {expected}, got {actual}")]
    IntegrityMismatch {
        algorithm: String,
        expected: String,
        actual: String,
    },
    #[error("invalid package key: {0}")]
    PackageKey(String),
    #[error("dependency store error: {0}")]
    Store(String),
    #[error("invalid package archive: {0}")]
    Archive(String),
    #[error("package `{0}` was not found in the registry")]
    PackageNotFound(String),
    #[error("registry error: {0}")]
    Registry(String),
    #[error("no version of package `{package}` satisfies `{range}`")]
    NoMatchingVersion { package: String, range: String },
    #[error("invalid target `{target}`: {message}")]
    InvalidTarget { target: String, message: String },
    #[error("package `{package}` does not support target `{target}`: {reason}")]
    UnsupportedPlatform {
        package: String,
        target: String,
        reason: String,
    },
    #[error("invalid registry metadata for `{package}`: {message}")]
    InvalidPackument { package: String, message: String },
    #[error("peer dependency `{peer}` ({range}) of package `{package}` is not satisfied: {reason}")]
    PeerUnsatisfied {
        package: String,
        peer: String,
        range: String,
        reason: String,
    },
    #[error("invalid package specifier `{specifier}`: {reason}")]
    InvalidPackageSpecifier { specifier: String, reason: String },
    #[error("invalid package subpath `{subpath}` for package `{package}`: {reason}")]
    InvalidPackageSubpath {
        package: String,
        subpath: String,
        reason: String,
    },
    #[error("invalid exports in package `{package}`: {reason}")]
    InvalidPackageExports { package: String, reason: String },
    #[error("invalid target `{target}` in package `{package}`: {reason}")]
    InvalidPackageTarget {
        package: String,
        target: String,
        reason: String,
    },
    #[error("package `{package}` does not export subpath `{subpath}`")]
    PackageNotExported { package: String, subpath: String },
    #[error("package `{package}` entry `{path}` was not found")]
    PackageEntryMissing { package: String, path: String },
}
