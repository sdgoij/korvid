//! `korvid.toml`: the project manifest (docs/cli.md).
//!
//! The schema is strict: unknown keys and capabilities are errors.

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

use crate::glob::Pattern;
use crate::paths::is_canonical_bundle_path;

pub const MANIFEST_FILE: &str = "korvid.toml";
pub const DEFAULT_VERSION: &str = "0.1.0";
pub const DEFAULT_ENTRY: &str = "src/main.js";
pub const DEFAULT_NPM_REGISTRY: &str = "https://registry.npmjs.org/";

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("cannot read manifest at `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid manifest `{path}`: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("invalid manifest: {0}")]
    Invalid(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub package: Package,
    #[serde(default)]
    pub build: BuildSection,
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
    #[serde(default)]
    pub dev: DevSection,
    #[serde(default)]
    pub capabilities: CapabilitiesSection,
    /// Runtime npm dependencies (ADR 026).
    #[serde(default)]
    pub dependencies: BTreeMap<String, deps::DependencySpec>,
    /// Optional `[npm]` resolution policy; absent means defaults.
    #[serde(default)]
    pub npm: Option<NpmSection>,
    /// Optional `[native.packages]` native handling opt-ins (ADR 027).
    #[serde(default)]
    pub native: NativeSection,
}

/// Development-only overrides and settings.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DevSection {
    #[serde(default)]
    pub modules: BTreeMap<String, String>,
    /// Test-only npm dependencies; range/tag strings only (ADR 026).
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
}

/// Optional `[npm]` resolution policy (docs/dependencies.md).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NpmSection {
    #[serde(default)]
    pub registry: Option<String>,
    #[serde(default)]
    pub conditions: Vec<String>,
    #[serde(default)]
    pub pnpm_store: PnpmStoreSetting,
    #[serde(default)]
    pub include_whole: Vec<String>,
}

impl NpmSection {
    /// The effective registry base URL, defaulting to the public npm registry.
    pub fn registry(&self) -> &str {
        self.registry.as_deref().unwrap_or(DEFAULT_NPM_REGISTRY)
    }
}

/// `[native.packages]`: per-package native handling opt-ins (ADR 027).
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeSection {
    #[serde(default)]
    pub packages: BTreeMap<String, NativePackageConfig>,
}

/// One `[native.packages."<package>"]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativePackageConfig {
    #[serde(default)]
    pub adapter: Option<String>,
    #[serde(default)]
    pub node_api: bool,
    #[serde(default)]
    pub addons: Vec<String>,
    #[serde(default)]
    pub include: Vec<String>,
}

/// A parsed `native.packages.*.adapter` value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAdapterRef {
    /// `adapter = "builtin:<id>"`: an adapter compiled into the runner.
    Builtin(String),
    /// `adapter = "module:<project-relative path>"`: a project JS adapter.
    Module(String),
}

impl NativePackageConfig {
    /// Parse the configured adapter string, if any.
    pub fn adapter_ref(&self) -> Result<Option<NativeAdapterRef>, String> {
        let Some(adapter) = &self.adapter else {
            return Ok(None);
        };
        if let Some(id) = adapter.strip_prefix("builtin:") {
            if id.is_empty() {
                return Err("native adapter `builtin:` must name an adapter ID".to_owned());
            }
            return Ok(Some(NativeAdapterRef::Builtin(id.to_owned())));
        }
        if let Some(path) = adapter.strip_prefix("module:") {
            if path.is_empty() {
                return Err("native adapter `module:` must name a project-relative path".to_owned());
            }
            return Ok(Some(NativeAdapterRef::Module(path.to_owned())));
        }
        Err(format!(
            "native adapter `{adapter}` must be `builtin:<id>` or `module:<project-relative path>`"
        ))
    }
}

/// `pnpm_store = "off"` (default), `"auto"`, or an explicit directory path.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PnpmStoreSetting {
    #[default]
    Off,
    Auto,
    Path(String),
}

impl<'de> Deserialize<'de> for PnpmStoreSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PnpmStoreVisitor;

        impl Visitor<'_> for PnpmStoreVisitor {
            type Value = PnpmStoreSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("`off`, `auto` or a directory path")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                match value {
                    "off" => Ok(PnpmStoreSetting::Off),
                    "auto" => Ok(PnpmStoreSetting::Auto),
                    "" => Err(E::invalid_value(de::Unexpected::Str(value), &self)),
                    path => Ok(PnpmStoreSetting::Path(path.to_owned())),
                }
            }
        }

        deserializer.deserialize_str(PnpmStoreVisitor)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    #[serde(default = "default_entry")]
    pub entry: String,
}

fn default_version() -> String {
    DEFAULT_VERSION.to_owned()
}

fn default_entry() -> String {
    DEFAULT_ENTRY.to_owned()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildSection {
    #[serde(default = "default_include")]
    pub include: Vec<String>,
}

impl Default for BuildSection {
    fn default() -> Self {
        Self {
            include: default_include(),
        }
    }
}

fn default_include() -> Vec<String> {
    vec!["src/**".to_owned(), "assets/**".to_owned()]
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilitiesSection {
    #[serde(default)]
    pub fs: FsSetting,
    #[serde(default)]
    pub storage: StorageSetting,
    #[serde(default)]
    pub net: NetSetting,
    /// Optional separate listener policy; absent inherits `net`.
    #[serde(default)]
    pub net_listen: Option<NetSetting>,
    /// Child-process spawning policy (ADR 032).
    #[serde(default)]
    pub process: ProcessSetting,
}

/// `fs = true`, `fs = false` or `fs = "dir"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FsSetting {
    /// Full filesystem access.
    #[default]
    Full,
    /// No `fs` global.
    Disabled,
    /// `fs` rooted at a directory relative to the executable (or the project
    /// root for disk-driven `run`/`dev`/`test`).
    Rooted(String),
}

impl<'de> Deserialize<'de> for FsSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FsVisitor;

        impl Visitor<'_> for FsVisitor {
            type Value = FsSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false or a directory string")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value { FsSetting::Full } else { FsSetting::Disabled })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(FsSetting::Rooted(value.to_owned()))
            }
        }

        deserializer.deserialize_any(FsVisitor)
    }
}

/// `storage = false` (default), `storage = true` or `storage = "dir"`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum StorageSetting {
    /// No Web Storage access; `localStorage`/`sessionStorage` throw.
    #[default]
    Disabled,
    /// Persistent `localStorage` under the platform app-data directory and an
    /// in-memory `sessionStorage`.
    Enabled,
    /// Persistent `localStorage` under this directory (relative to the
    /// executable, or the project root for disk-driven `run`/`dev`/`test`).
    Rooted(String),
}

impl<'de> Deserialize<'de> for StorageSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct StorageVisitor;

        impl Visitor<'_> for StorageVisitor {
            type Value = StorageSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false or a directory string")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value {
                    StorageSetting::Enabled
                } else {
                    StorageSetting::Disabled
                })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(StorageSetting::Rooted(value.to_owned()))
            }
        }

        deserializer.deserialize_any(StorageVisitor)
    }
}

/// `net = false` (default), `net = true`, a host pattern, or a list of them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum NetSetting {
    /// No network access; `fetch()` rejects.
    #[default]
    Disabled,
    /// Any `http`/`https` destination.
    Unrestricted,
    /// Only hosts matching these patterns (`host` or `*.host`).
    AllowList(Vec<String>),
}

impl<'de> Deserialize<'de> for NetSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NetVisitor;

        impl<'de> Visitor<'de> for NetVisitor {
            type Value = NetSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false, a host pattern or an array of host patterns")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value {
                    NetSetting::Unrestricted
                } else {
                    NetSetting::Disabled
                })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(NetSetting::AllowList(vec![value.to_owned()]))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut patterns = Vec::new();
                while let Some(pattern) = seq.next_element::<String>()? {
                    patterns.push(pattern);
                }
                Ok(NetSetting::AllowList(patterns))
            }
        }

        deserializer.deserialize_any(NetVisitor)
    }
}

/// `process = false` (default), `process = true`, an executable name pattern,
/// or a list of them (the same grammar as `net`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ProcessSetting {
    /// No child process may be spawned.
    #[default]
    Disabled,
    /// Any executable may be spawned.
    Unrestricted,
    /// Only executables matching these patterns.
    AllowList(Vec<String>),
}

impl<'de> Deserialize<'de> for ProcessSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProcessVisitor;

        impl<'de> Visitor<'de> for ProcessVisitor {
            type Value = ProcessSetting;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("true, false, an executable name or an array of executable names")
            }

            fn visit_bool<E: de::Error>(self, value: bool) -> Result<Self::Value, E> {
                Ok(if value {
                    ProcessSetting::Unrestricted
                } else {
                    ProcessSetting::Disabled
                })
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
                Ok(ProcessSetting::AllowList(vec![value.to_owned()]))
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut patterns = Vec::new();
                while let Some(pattern) = seq.next_element::<String>()? {
                    patterns.push(pattern);
                }
                Ok(ProcessSetting::AllowList(patterns))
            }
        }

        deserializer.deserialize_any(ProcessVisitor)
    }
}

impl Manifest {
    /// The effective npm registry base URL for this manifest.
    pub fn npm_registry(&self) -> &str {
        self.npm.as_ref().map_or(DEFAULT_NPM_REGISTRY, NpmSection::registry)
    }

    /// Bare-specifier aliases for module imports. `dev` applies the
    /// `[dev.modules]` overrides on top of `[modules]`.
    pub fn module_aliases(&self, dev: bool) -> BTreeMap<String, String> {
        let mut aliases = self.modules.clone();
        if dev {
            aliases.extend(self.dev.modules.clone());
        }
        aliases
    }

    /// Parse manifest text. The removed `build.mode` and `[full]` keys are
    /// rejected with a diagnostic pointing at the host plugin discovery rule
    /// (ADR 015).
    pub fn parse(text: &str) -> Result<Self, String> {
        let value: toml::Value = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        if value.get("full").is_some() {
            return Err(
                "`[full]` is no longer supported: a project carries Rust through a root `Cargo.toml` with a `#[korvid::plugin]` library crate (ADR 015)"
                    .to_owned(),
            );
        }
        if value
            .get("build")
            .and_then(toml::Value::as_table)
            .is_some_and(|build| build.contains_key("mode"))
        {
            return Err(
                "`build.mode` is no longer supported: projects use the stock runner unless they carry a host plugin (a root `Cargo.toml` with a `#[korvid::plugin]` library crate, ADR 015)"
                    .to_owned(),
            );
        }
        value
            .try_into::<Manifest>()
            .map_err(|error: toml::de::Error| error.message().to_owned())
    }

    /// Read and parse `korvid.toml` from a project directory.
    pub fn load(project_dir: &Path) -> Result<Self, ManifestError> {
        let path = project_dir.join(MANIFEST_FILE);
        let text = std::fs::read_to_string(&path).map_err(|source| ManifestError::Io {
            path: path.clone(),
            source,
        })?;
        let manifest = Self::parse(&text).map_err(|message| ManifestError::Parse {
            path: path.clone(),
            message,
        })?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// Check the schema rules that serde cannot express.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if !is_valid_package_name(&self.package.name) {
            return Err(ManifestError::Invalid(format!(
                "package.name `{}` must be a base filename of letters, digits, `-`, `_` or `.` with no path separators",
                self.package.name
            )));
        }
        if !is_valid_version(&self.package.version) {
            return Err(ManifestError::Invalid(format!(
                "package.version `{}` must be a non-empty version string of letters, digits, `.`, `-`, `+` or `_`",
                self.package.version
            )));
        }
        if !is_canonical_bundle_path(&self.package.entry) {
            return Err(ManifestError::Invalid(format!(
                "package.entry `{}` is not a project-relative canonical path",
                self.package.entry
            )));
        }
        if self.build.include.is_empty() {
            return Err(ManifestError::Invalid(
                "build.include must name at least one glob".to_owned(),
            ));
        }
        for source in &self.build.include {
            Pattern::parse(source).map_err(|error| ManifestError::Invalid(error.to_string()))?;
        }
        for (specifier, target) in self.modules.iter().chain(self.dev.modules.iter()) {
            if specifier.is_empty()
                || specifier.starts_with('.')
                || specifier.starts_with('/')
                || specifier.contains('\\')
            {
                return Err(ManifestError::Invalid(format!(
                    "module alias `{specifier}` must be a bare specifier"
                )));
            }
            if !is_canonical_bundle_path(target) {
                return Err(ManifestError::Invalid(format!(
                    "module alias `{specifier}` target `{target}` is not a project-relative canonical path"
                )));
            }
        }
        for (name, spec) in &self.dependencies {
            if !is_valid_npm_package_name(name) {
                return Err(ManifestError::Invalid(format!(
                    "dependencies `{name}` is not a valid npm package name"
                )));
            }
            deps::validate_range(&spec.version).map_err(|error| {
                ManifestError::Invalid(format!("dependencies `{name}` has an invalid range: {error}"))
            })?;
        }
        for (name, range) in &self.dev.dependencies {
            if !is_valid_npm_package_name(name) {
                return Err(ManifestError::Invalid(format!(
                    "dev.dependencies `{name}` is not a valid npm package name"
                )));
            }
            if self.dependencies.contains_key(name) {
                return Err(ManifestError::Invalid(format!(
                    "dependency `{name}` is declared in both `[dependencies]` and `[dev.dependencies]`"
                )));
            }
            deps::validate_range(range).map_err(|error| {
                ManifestError::Invalid(format!("dev.dependencies `{name}` has an invalid range: {error}"))
            })?;
        }
        if let Some(npm) = &self.npm {
            if self.dependencies.is_empty() && self.dev.dependencies.is_empty() {
                return Err(ManifestError::Invalid(
                    "`[npm]` requires at least one entry in `[dependencies]` or `[dev.dependencies]` to resolve"
                        .to_owned(),
                ));
            }
            if let Some(registry) = &npm.registry
                && !is_valid_registry_url(registry)
            {
                return Err(ManifestError::Invalid(format!(
                    "npm.registry `{registry}` must be a non-empty http:// or https:// URL"
                )));
            }
            for condition in &npm.conditions {
                if condition.trim().is_empty() {
                    return Err(ManifestError::Invalid(
                        "npm.conditions entries must not be empty".to_owned(),
                    ));
                }
                if condition == "default" {
                    return Err(ManifestError::Invalid(
                        "npm.conditions must not list `default`: it is always tried last".to_owned(),
                    ));
                }
                if condition == "types" {
                    return Err(ManifestError::Invalid(
                        "npm.conditions must not list `types`: it is not a runtime condition".to_owned(),
                    ));
                }
            }
            if let PnpmStoreSetting::Path(path) = &npm.pnpm_store
                && path.trim().is_empty()
            {
                return Err(ManifestError::Invalid(
                    "npm.pnpm_store path must not be empty; use \"off\" to disable or \"auto\" to discover a pnpm store"
                        .to_owned(),
                ));
            }
            for package in &npm.include_whole {
                if !is_valid_npm_package_name(package) {
                    return Err(ManifestError::Invalid(format!(
                        "npm.include_whole `{package}` is not a valid npm package name"
                    )));
                }
            }
        }
        self.validate_native()?;
        if let FsSetting::Rooted(root) = &self.capabilities.fs
            && root.trim().is_empty()
        {
            return Err(ManifestError::Invalid(
                "capabilities.fs directory must not be empty".to_owned(),
            ));
        }
        if let StorageSetting::Rooted(root) = &self.capabilities.storage
            && root.trim().is_empty()
        {
            return Err(ManifestError::Invalid(
                "capabilities.storage directory must not be empty".to_owned(),
            ));
        }
        if let NetSetting::AllowList(patterns) = &self.capabilities.net {
            if patterns.is_empty() {
                return Err(ManifestError::Invalid(
                    "capabilities.net must allow at least one host".to_owned(),
                ));
            }
            for pattern in patterns {
                if !is_valid_net_pattern(pattern) {
                    return Err(ManifestError::Invalid(format!(
                        "capabilities.net pattern `{pattern}` must be a hostname or `*.hostname`"
                    )));
                }
            }
        }
        if let Some(NetSetting::AllowList(patterns)) = &self.capabilities.net_listen {
            if patterns.is_empty() {
                return Err(ManifestError::Invalid(
                    "capabilities.net_listen must allow at least one host".to_owned(),
                ));
            }
            for pattern in patterns {
                if !is_valid_net_pattern(pattern) {
                    return Err(ManifestError::Invalid(format!(
                        "capabilities.net_listen pattern `{pattern}` must be a hostname or `*.hostname`"
                    )));
                }
            }
        }
        if let ProcessSetting::AllowList(patterns) = &self.capabilities.process {
            if patterns.is_empty() {
                return Err(ManifestError::Invalid(
                    "capabilities.process must allow at least one executable".to_owned(),
                ));
            }
            for pattern in patterns {
                if !is_valid_net_pattern(pattern) {
                    return Err(ManifestError::Invalid(format!(
                        "capabilities.process pattern `{pattern}` must be an executable name or `*.pattern`"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Validate `[native.packages]` (ADR 027, docs/native-packages.md).
    fn validate_native(&self) -> Result<(), ManifestError> {
        if self.native.packages.is_empty() {
            return Ok(());
        }
        if self.dependencies.is_empty() && self.dev.dependencies.is_empty() {
            return Err(ManifestError::Invalid(
                "`[native.packages]` requires at least one entry in `[dependencies]` or `[dev.dependencies]`"
                    .to_owned(),
            ));
        }
        let mut alias_specifiers: Vec<&str> = self.modules.keys().map(String::as_str).collect();
        alias_specifiers.extend(self.dev.modules.keys().map(String::as_str));
        for (name, config) in &self.native.packages {
            if !is_valid_npm_package_name(name) {
                return Err(ManifestError::Invalid(format!(
                    "native.packages `{name}` is not a valid npm package name"
                )));
            }
            let adapter = config.adapter_ref().map_err(ManifestError::Invalid)?;
            match &adapter {
                Some(NativeAdapterRef::Builtin(id)) => {
                    let Some(builtin) = korvid::adapters::builtin(id) else {
                        let available: Vec<String> = korvid::adapters::BUILTIN_ADAPTERS
                            .iter()
                            .map(|adapter| format!("builtin:{}", adapter.id))
                            .collect();
                        return Err(ManifestError::Invalid(format!(
                            "native.packages `{name}` uses unknown built-in adapter `builtin:{id}`; available: {}",
                            available.join(", ")
                        )));
                    };
                    if builtin.package != name {
                        return Err(ManifestError::Invalid(format!(
                            "native.packages `{name}` cannot use `builtin:{id}`: that adapter implements `{}`",
                            builtin.package
                        )));
                    }
                }
                Some(NativeAdapterRef::Module(path)) if !is_canonical_bundle_path(path) => {
                    return Err(ManifestError::Invalid(format!(
                        "native.packages `{name}` adapter path `{path}` is not a project-relative canonical path"
                    )));
                }
                Some(NativeAdapterRef::Module(_)) => {}
                None => {}
            }
            if adapter.is_some() && config.node_api {
                return Err(ManifestError::Invalid(format!(
                    "native.packages `{name}` cannot combine `adapter` with `node_api = true`"
                )));
            }
            if adapter.is_some() && alias_specifiers.contains(&name.as_str()) {
                return Err(ManifestError::Invalid(format!(
                    "native.packages `{name}` adapter conflicts with the `[modules]` alias for `{name}`"
                )));
            }
            if !config.addons.is_empty() && !config.node_api {
                return Err(ManifestError::Invalid(format!(
                    "native.packages `{name}` declares `addons` without `node_api = true`"
                )));
            }
            for addon in &config.addons {
                if !is_canonical_bundle_path(addon) || !addon.ends_with(".node") {
                    return Err(ManifestError::Invalid(format!(
                        "native.packages `{name}` addon `{addon}` must be a package-relative `.node` path"
                    )));
                }
            }
            for pattern in &config.include {
                if pattern.is_empty()
                    || pattern.starts_with('/')
                    || pattern.contains('\\')
                    || pattern.split('/').any(|segment| matches!(segment, "." | ".."))
                {
                    return Err(ManifestError::Invalid(format!(
                        "native.packages `{name}` include glob `{pattern}` must be a package-relative pattern"
                    )));
                }
                Pattern::parse(pattern).map_err(|error| {
                    ManifestError::Invalid(format!(
                        "native.packages `{name}` include glob `{pattern}` is invalid: {error}"
                    ))
                })?;
            }
        }
        Ok(())
    }
}

/// Whether `name` follows npm package naming (`name` or `@scope/name`; ADR 026).
pub fn is_valid_npm_package_name(name: &str) -> bool {
    if name.is_empty()
        || name.chars().count() > 214
        || name.starts_with('.')
        || name.starts_with('_')
        || name
            .chars()
            .any(|character| character.is_whitespace() || character.is_control() || character == '\\')
    {
        return false;
    }
    if let Some(rest) = name.strip_prefix('@') {
        let mut parts = rest.split('/');
        let Some(scope) = parts.next() else {
            return false;
        };
        let Some(package) = parts.next() else {
            return false;
        };
        if parts.next().is_some() {
            return false;
        }
        is_valid_npm_name_segment(scope) && is_valid_npm_name_segment(package)
    } else {
        !name.contains('/') && is_valid_npm_name_segment(name)
    }
}

fn is_valid_npm_name_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !segment.starts_with('.')
        && !segment.starts_with('_')
        && segment.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '-' | '.' | '_' | '~')
        })
}

fn is_valid_registry_url(registry: &str) -> bool {
    if registry.is_empty() || registry.trim() != registry {
        return false;
    }
    let Some(rest) = registry
        .strip_prefix("https://")
        .or_else(|| registry.strip_prefix("http://"))
    else {
        return false;
    };
    if rest.is_empty() || rest.starts_with(['/', '?', '#']) {
        return false;
    }
    !rest
        .chars()
        .any(|character| character.is_whitespace() || character.is_control() || character == '\\')
}

pub fn is_valid_package_name(name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    if !first.is_ascii_alphanumeric() {
        return false;
    }
    let mut last = first;
    for character in characters {
        if !(character.is_ascii_alphanumeric() || character == '-' || character == '_' || character == '.') {
            return false;
        }
        last = character;
    }
    last.is_ascii_alphanumeric()
}

fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '+' | '_'))
}

/// A host pattern is an exact hostname/IP or a leading `*.` wildcard; ports,
/// schemes, paths and whitespace are rejected.
fn is_valid_net_pattern(pattern: &str) -> bool {
    if pattern.is_empty() || pattern.trim() != pattern {
        return false;
    }
    let host = pattern.strip_prefix("*.").unwrap_or(pattern);
    if host.is_empty()
        || host.starts_with('.')
        || host.ends_with('.')
        || host.contains("..")
        || host.contains('*')
        || host
            .chars()
            .any(|character| character.is_whitespace() || matches!(character, '/' | '\\' | '?' | '#' | '@'))
    {
        return false;
    }
    if host.starts_with('[') {
        return host.ends_with(']')
            && host[1..host.len() - 1]
                .chars()
                .all(|character| character.is_ascii_hexdigit() || matches!(character, ':' | '.'));
    }
    !host.contains(':')
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
[package]
name = "counter"
version = "0.2.0"
entry = "src/app.js"

[build]
include = ["src/**", "assets/**", "extra/*.json"]

[capabilities]
fs = "data"
storage = "cache"
net = ["api.example.com", "*.cdn.example.com"]
"#;

    #[test]
    fn parses_every_documented_field() {
        let manifest = match Manifest::parse(FULL) {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(manifest.package.name, "counter");
        assert_eq!(manifest.package.version, "0.2.0");
        assert_eq!(manifest.package.entry, "src/app.js");
        assert_eq!(manifest.build.include, ["src/**", "assets/**", "extra/*.json"]);
        assert_eq!(manifest.capabilities.fs, FsSetting::Rooted("data".to_owned()));
        assert_eq!(
            manifest.capabilities.storage,
            StorageSetting::Rooted("cache".to_owned())
        );
        assert_eq!(
            manifest.capabilities.net,
            NetSetting::AllowList(vec!["api.example.com".to_owned(), "*.cdn.example.com".to_owned()])
        );
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn defaults_apply_when_sections_are_omitted() {
        let manifest = match Manifest::parse("[package]\nname = \"demo\"\n") {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(manifest.package.version, DEFAULT_VERSION);
        assert_eq!(manifest.package.entry, DEFAULT_ENTRY);
        assert_eq!(manifest.build.include, ["src/**", "assets/**"]);
        assert_eq!(manifest.capabilities.fs, FsSetting::Full);
        assert_eq!(manifest.capabilities.storage, StorageSetting::Disabled);
        assert_eq!(manifest.capabilities.net, NetSetting::Disabled);
        assert_eq!(manifest.capabilities.process, ProcessSetting::Disabled);
        assert!(manifest.validate().is_ok());
    }

    #[test]
    fn process_capability_accepts_the_net_forms_and_validates_patterns() {
        for (source, expected) in [
            ("process = true", ProcessSetting::Unrestricted),
            ("process = false", ProcessSetting::Disabled),
            ("process = \"git\"", ProcessSetting::AllowList(vec!["git".to_owned()])),
            (
                "process = [\"git\", \"node\"]",
                ProcessSetting::AllowList(vec!["git".to_owned(), "node".to_owned()]),
            ),
        ] {
            let manifest = match Manifest::parse(&format!("[package]\nname = \"demo\"\n[capabilities]\n{source}\n")) {
                Ok(manifest) => manifest,
                Err(error) => panic!("parse {source}: {error}"),
            };
            assert_eq!(manifest.capabilities.process, expected);
            assert!(manifest.validate().is_ok(), "{source}");
        }
        for bad in ["process = []", "process = [\"bad/command\"]"] {
            let manifest = match Manifest::parse(&format!("[package]\nname = \"demo\"\n[capabilities]\n{bad}\n")) {
                Ok(manifest) => manifest,
                Err(error) => panic!("parse {bad}: {error}"),
            };
            let error = match manifest.validate() {
                Ok(()) => panic!("{bad} must fail validation"),
                Err(error) => error.to_string(),
            };
            assert!(error.contains("capabilities.process"), "{error}");
        }
    }

    #[test]
    fn net_listen_is_optional_and_accepts_the_net_forms() {
        let with_listen = match Manifest::parse(
            "[package]\nname = \"demo\"\n[capabilities]\nnet = true\nnet_listen = \"127.0.0.1\"\n",
        ) {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(
            with_listen.capabilities.net_listen,
            Some(NetSetting::AllowList(vec!["127.0.0.1".to_owned()]))
        );
        assert!(with_listen.validate().is_ok());

        let without_listen = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = true\n") {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(without_listen.capabilities.net_listen, None);

        let bad = match Manifest::parse(
            "[package]\nname = \"demo\"\n[capabilities]\nnet_listen = [\"https://bad.example\"]\n",
        ) {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse failed: {error}"),
        };
        let error = match bad.validate() {
            Ok(()) => panic!("invalid net_listen pattern must be rejected"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("capabilities.net_listen"), "{error}");
    }

    #[test]
    fn fs_capability_accepts_booleans_and_rejects_other_types() {
        let disabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nfs = false\n");
        assert_eq!(
            match disabled {
                Ok(manifest) => manifest.capabilities.fs,
                Err(error) => panic!("parse failed: {error}"),
            },
            FsSetting::Disabled
        );
        let error = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nfs = 3\n") {
            Ok(_) => panic!("a numeric fs capability must fail"),
            Err(error) => error,
        };
        assert!(error.contains("true, false or a directory string"), "{error}");
        let empty = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nfs = \"\"\n");
        let invalid = match empty {
            Ok(manifest) => manifest.validate(),
            Err(error) => panic!("parse failed: {error}"),
        };
        assert!(invalid.is_err());
    }

    #[test]
    fn storage_capability_accepts_booleans_and_paths_and_rejects_other_types() {
        let disabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = false\n");
        assert_eq!(
            match disabled {
                Ok(manifest) => manifest.capabilities.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            StorageSetting::Disabled
        );
        let enabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = true\n");
        assert_eq!(
            match enabled {
                Ok(manifest) => manifest.capabilities.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            StorageSetting::Enabled
        );
        let rooted = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = \"data\"\n");
        assert_eq!(
            match rooted {
                Ok(manifest) => manifest.capabilities.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            StorageSetting::Rooted("data".to_owned())
        );
        let error = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = 3\n") {
            Ok(_) => panic!("a numeric storage capability must fail"),
            Err(error) => error,
        };
        assert!(error.contains("true, false or a directory string"), "{error}");
        let empty = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nstorage = \"\"\n");
        let invalid = match empty {
            Ok(manifest) => manifest.validate(),
            Err(error) => panic!("parse failed: {error}"),
        };
        assert!(invalid.is_err());
    }

    #[test]
    fn net_capability_accepts_booleans_hosts_and_lists_and_validates_patterns() {
        let disabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = false\n");
        assert_eq!(
            match disabled {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::Disabled
        );
        let enabled = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = true\n");
        assert_eq!(
            match enabled {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::Unrestricted
        );
        let single = Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = \"api.example.com\"\n");
        assert_eq!(
            match single {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::AllowList(vec!["api.example.com".to_owned()])
        );
        let list =
            Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = [\"a.example\", \"*.b.example\"]\n");
        assert_eq!(
            match list {
                Ok(manifest) => manifest.capabilities.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            NetSetting::AllowList(vec!["a.example".to_owned(), "*.b.example".to_owned()])
        );
        let error = match Manifest::parse("[package]\nname = \"demo\"\n[capabilities]\nnet = 3\n") {
            Ok(_) => panic!("a numeric net capability must fail"),
            Err(error) => error,
        };
        assert!(error.contains("host pattern"), "{error}");
        for invalid in [
            "[package]\nname = \"demo\"\n[capabilities]\nnet = []\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"https://a.example\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"a.example:443\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"*.\"]\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnet = [\"a*b.example\"]\n",
        ] {
            let manifest = match Manifest::parse(invalid) {
                Ok(manifest) => manifest,
                Err(error) => panic!("`{invalid}` did not parse: {error}"),
            };
            assert!(manifest.validate().is_err(), "`{invalid}` should be rejected");
        }
    }

    #[test]
    fn rejects_unknown_keys_and_capabilities() {
        for text in [
            "[package]\nname = \"demo\"\nbogus = 1\n",
            "[package]\nname = \"demo\"\n[build]\nunknown = true\n",
            "[package]\nname = \"demo\"\n[capabilities]\nnetwork = true\n",
        ] {
            assert!(Manifest::parse(text).is_err(), "{text} should be rejected");
        }
    }

    #[test]
    fn rejects_the_removed_mode_and_full_sections_with_plugin_guidance() {
        let mode = match Manifest::parse("[package]\nname = \"demo\"\n[build]\nmode = \"basic\"\n") {
            Ok(_) => panic!("build.mode must be rejected"),
            Err(error) => error,
        };
        assert!(mode.contains("build.mode"), "{mode}");
        assert!(mode.contains("host plugin"), "{mode}");
        assert!(mode.contains("korvid::plugin"), "{mode}");

        let full = match Manifest::parse("[package]\nname = \"demo\"\n[full]\nhost = \"rust\"\n") {
            Ok(_) => panic!("[full] must be rejected"),
            Err(error) => error,
        };
        assert!(full.contains("[full]"), "{full}");
        assert!(full.contains("Cargo.toml"), "{full}");
        assert!(full.contains("korvid::plugin"), "{full}");
    }

    #[test]
    fn validates_names_versions_entries_and_globs() {
        let cases = [
            ("[package]\nname = \"\"\n", "package.name"),
            ("[package]\nname = \"a/b\"\n", "package.name"),
            ("[package]\nname = \"-demo\"\n", "package.name"),
            ("[package]\nname = \"demo-\"\n", "package.name"),
            ("[package]\nname = \"demo\"\nversion = \"\"\n", "package.version"),
            ("[package]\nname = \"demo\"\nversion = \"a b\"\n", "package.version"),
            ("[package]\nname = \"demo\"\nentry = \"../main.js\"\n", "package.entry"),
            ("[package]\nname = \"demo\"\n[build]\ninclude = []\n", "build.include"),
            (
                "[package]\nname = \"demo\"\n[build]\ninclude = [\"/abs/**\"]\n",
                "invalid include glob",
            ),
        ];
        for (text, expected) in cases {
            let error = match Manifest::parse(text) {
                Ok(manifest) => match manifest.validate() {
                    Ok(()) => panic!("`{text}` should be rejected"),
                    Err(error) => error.to_string(),
                },
                Err(error) => panic!("`{text}` did not parse: {error}"),
            };
            assert!(error.contains(expected), "`{text}`: {error}");
        }
    }

    #[test]
    fn loads_from_a_project_directory() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        if let Err(error) = std::fs::write(dir.path().join(MANIFEST_FILE), "[package]\nname = \"demo\"\n") {
            panic!("write: {error}");
        }
        let manifest = match Manifest::load(dir.path()) {
            Ok(manifest) => manifest,
            Err(error) => panic!("load failed: {error}"),
        };
        assert_eq!(manifest.package.name, "demo");
        let missing = Manifest::load(&dir.path().join("missing"));
        assert!(missing.is_err());
    }

    fn valid(text: &str) -> Manifest {
        let manifest = match Manifest::parse(text) {
            Ok(manifest) => manifest,
            Err(error) => panic!("`{text}` should parse: {error}"),
        };
        if let Err(error) = manifest.validate() {
            panic!("`{text}` should validate: {error}");
        }
        manifest
    }

    fn invalid(text: &str) -> String {
        let manifest = match Manifest::parse(text) {
            Ok(manifest) => manifest,
            Err(error) => panic!("`{text}` should parse so validation can run: {error}"),
        };
        match manifest.validate() {
            Ok(()) => panic!("`{text}` should be rejected"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn parses_dependency_sections_and_npm_policy() {
        let manifest = valid(
            r#"
[package]
name = "demo"

[dependencies]
zustand = "^5.0.0"
sharp = { version = "^0.33", optional = true }
"@scope/lib" = "~1.2.0"

[dev.dependencies]
vitest = "^2.0.0"

[npm]
registry = "https://registry.example.test/"
conditions = ["browser", "worker"]
pnpm_store = "auto"
include_whole = ["some-package", "@scope/other"]
"#,
        );
        assert_eq!(manifest.dependencies.len(), 3);
        let zustand = match manifest.dependencies.get("zustand") {
            Some(spec) => spec,
            None => panic!("zustand should be present"),
        };
        assert_eq!(zustand.version, "^5.0.0");
        assert!(!zustand.optional);
        let sharp = match manifest.dependencies.get("sharp") {
            Some(spec) => spec,
            None => panic!("sharp should be present"),
        };
        assert_eq!(sharp.version, "^0.33");
        assert!(sharp.optional);
        assert_eq!(
            manifest
                .dependencies
                .get("@scope/lib")
                .map(|spec| spec.version.as_str()),
            Some("~1.2.0")
        );
        assert_eq!(
            manifest.dev.dependencies.get("vitest").map(String::as_str),
            Some("^2.0.0")
        );
        let npm = match &manifest.npm {
            Some(npm) => npm,
            None => panic!("[npm] should be present"),
        };
        assert_eq!(npm.registry(), "https://registry.example.test/");
        assert_eq!(manifest.npm_registry(), "https://registry.example.test/");
        assert_eq!(npm.conditions, ["browser", "worker"]);
        assert_eq!(npm.pnpm_store, PnpmStoreSetting::Auto);
        assert_eq!(npm.include_whole, ["some-package", "@scope/other"]);
    }

    #[test]
    fn parses_and_validates_native_packages() {
        let manifest = valid(
            r#"
[package]
name = "demo"

[dependencies]
"utf-8-validate" = "^6.0.0"
"better-sqlite3" = "^11.0.0"
"some-adapter-package" = "^1.0.0"

[native.packages."utf-8-validate"]
adapter = "builtin:utf8-validate"

[native.packages."better-sqlite3"]
node_api = true
addons = ["build/Release/better_sqlite3.node"]
include = ["data/**", "*.wasm"]

[native.packages."some-adapter-package"]
adapter = "module:src/adapters/some.js"
"#,
        );
        let builtin = &manifest.native.packages["utf-8-validate"];
        assert_eq!(
            builtin.adapter_ref(),
            Ok(Some(NativeAdapterRef::Builtin("utf8-validate".to_owned())))
        );
        let node_api = &manifest.native.packages["better-sqlite3"];
        assert!(node_api.node_api);
        assert!(node_api.adapter.is_none());
        assert_eq!(node_api.addons, ["build/Release/better_sqlite3.node"]);
        assert_eq!(node_api.include, ["data/**", "*.wasm"]);
        let module = &manifest.native.packages["some-adapter-package"];
        assert_eq!(
            module.adapter_ref(),
            Ok(Some(NativeAdapterRef::Module("src/adapters/some.js".to_owned())))
        );
        let empty = valid("[package]\nname = \"demo\"\n");
        assert!(empty.native.packages.is_empty());
    }

    #[test]
    fn rejects_invalid_native_package_config() {
        let base = "[package]\nname = \"demo\"\n[dependencies]\n\"utf-8-validate\" = \"^6.0.0\"\n";
        let cases = [
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\nbanana = true\n"),
                vec!["banana"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\nadapter = \"builtin:nope\"\n"),
                vec!["unknown built-in adapter", "builtin:nope"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\nadapter = \"git:smth\"\n"),
                vec!["must be `builtin:<id>` or `module:"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\nadapter = \"module:../escape.js\"\n"),
                vec!["project-relative canonical path"],
            ),
            (
                format!(
                    "{base}[native.packages.\"utf-8-validate\"]\nadapter = \"builtin:utf8-validate\"\nnode_api = true\n"
                ),
                vec!["cannot combine `adapter` with `node_api"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\naddons = [\"a.node\"]\n"),
                vec!["without `node_api = true`"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\nnode_api = true\naddons = [\"../a.node\"]\n"),
                vec!["package-relative `.node` path"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\ninclude = [\"/abs/**\"]\n"),
                vec!["package-relative pattern"],
            ),
            (
                format!("{base}[native.packages.\"utf-8-validate\"]\ninclude = [\"../escape/**\"]\n"),
                vec!["package-relative pattern"],
            ),
            (
                "[package]\nname = \"demo\"\n[native.packages.\"utf-8-validate\"]\nadapter = \"builtin:utf8-validate\"\n"
                    .to_owned(),
                vec!["requires at least one entry in `[dependencies]`"],
            ),
            (
                format!("{base}[modules]\n\"utf-8-validate\" = \"src/alt.js\"\n[native.packages.\"utf-8-validate\"]\nadapter = \"builtin:utf8-validate\"\n"),
                vec!["conflicts with the `[modules]` alias"],
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nother = \"1.0.0\"\n[native.packages.other]\nadapter = \"builtin:utf8-validate\"\n"
                    .to_owned(),
                vec!["implements `utf-8-validate`"],
            ),
        ];
        for (text, expected) in cases {
            let error = match Manifest::parse(&text) {
                Err(error) => error,
                Ok(manifest) => match manifest.validate() {
                    Err(ManifestError::Invalid(message)) => message,
                    Err(other) => other.to_string(),
                    Ok(()) => panic!("`{text}` should be rejected"),
                },
            };
            for needle in expected {
                assert!(error.contains(needle), "`{text}`: expected `{needle}` in `{error}`");
            }
        }
    }

    #[test]
    fn dependency_sections_default_when_omitted() {
        let manifest = valid("[package]\nname = \"demo\"\n");
        assert!(manifest.dependencies.is_empty());
        assert!(manifest.dev.dependencies.is_empty());
        assert!(manifest.npm.is_none());
        assert_eq!(manifest.npm_registry(), DEFAULT_NPM_REGISTRY);
    }

    #[test]
    fn npm_policy_defaults_and_pnpm_store_variants() {
        let manifest = valid("[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1.0.0\"\n[npm]\n");
        let npm = match &manifest.npm {
            Some(npm) => npm,
            None => panic!("[npm] should be present"),
        };
        assert_eq!(npm.registry(), DEFAULT_NPM_REGISTRY);
        assert!(npm.conditions.is_empty());
        assert_eq!(npm.pnpm_store, PnpmStoreSetting::Off);
        assert!(npm.include_whole.is_empty());
        for (value, expected) in [
            ("\"off\"", PnpmStoreSetting::Off),
            ("\"auto\"", PnpmStoreSetting::Auto),
            ("\"store/pnpm\"", PnpmStoreSetting::Path("store/pnpm".to_owned())),
        ] {
            let text =
                format!("[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1.0.0\"\n[npm]\npnpm_store = {value}\n");
            let parsed = valid(&text);
            assert_eq!(parsed.npm.map(|npm| npm.pnpm_store), Some(expected));
        }
        let empty =
            Manifest::parse("[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1.0.0\"\n[npm]\npnpm_store = \"\"\n");
        assert!(empty.is_err(), "an empty pnpm_store path must be rejected");
    }

    #[test]
    fn rejects_bad_dependency_entries_and_npm_policy() {
        let cases = [
            (
                "[package]\nname = \"demo\"\n[dependencies]\n\".hidden\" = \"^1.0.0\"\n",
                "dependencies",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\n'bad\\name' = \"^1.0.0\"\n",
                "dependencies",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\n\"@scope\" = \"^1.0.0\"\n",
                "dependencies",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \">=\"\n",
                "invalid range",
            ),
            (
                "[package]\nname = \"demo\"\n[dev.dependencies]\n\"_private\" = \"^1.0.0\"\n",
                "dev.dependencies",
            ),
            (
                "[package]\nname = \"demo\"\n[dev.dependencies]\nfoo = \"^^1.0.0\"\n",
                "invalid range",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1.0.0\"\n[dev.dependencies]\nfoo = \"^1.0.0\"\n",
                "both",
            ),
            (
                "[package]\nname = \"demo\"\n[npm]\nregistry = \"https://r.test/\"\n",
                "[npm]",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nregistry = \"\"\n",
                "npm.registry",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nregistry = \"ftp://r.test/\"\n",
                "npm.registry",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nregistry = \"registry.test\"\n",
                "npm.registry",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nconditions = [\"\"]\n",
                "npm.conditions",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nconditions = [\"default\"]\n",
                "npm.conditions",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nconditions = [\"types\"]\n",
                "npm.conditions",
            ),
            (
                "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\ninclude_whole = [\".bad\"]\n",
                "npm.include_whole",
            ),
        ];
        for (text, expected) in cases {
            let error = invalid(text);
            assert!(error.contains(expected), "`{text}`: {error}");
        }
    }

    #[test]
    fn rejects_unknown_dependency_and_npm_keys() {
        for text in [
            "[package]\nname = \"demo\"\n[dependencies]\nfoo = { version = \"^1\", extra = true }\n",
            "[package]\nname = \"demo\"\n[dependencies]\nfoo = { optional = true }\n",
            "[package]\nname = \"demo\"\n[dev.dependencies]\nfoo = { version = \"^1\", optional = true }\n",
            "[package]\nname = \"demo\"\n[dev]\ndependencies = 3\n",
            "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\nextra = true\n",
            "[package]\nname = \"demo\"\n[dependencies]\nfoo = \"^1\"\n[npm]\npnpm_store = 3\n",
        ] {
            assert!(Manifest::parse(text).is_err(), "`{text}` should be rejected");
        }
    }

    #[test]
    fn npm_package_name_rules() {
        for valid_name in [
            "zustand",
            "use-sync-external-store",
            "some_pkg.v2",
            "pkg~name-1.2_3",
            "@scope/name",
            "@scope.name/name-two",
            &"a".repeat(214),
        ] {
            assert!(is_valid_npm_package_name(valid_name), "`{valid_name}` should be valid");
        }
        for invalid_name in [
            "",
            ".hidden",
            "_private",
            "bad name",
            "bad\\name",
            "bad/name",
            "@scope",
            "@scope/",
            "@/name",
            "@scope/a/b",
            "a@b",
            "@scope/a b",
            "UPPER",
            "@Scope/name",
            "bad#name",
            "foo%2fbar",
            "bad!name",
            &"a".repeat(215),
        ] {
            assert!(
                !is_valid_npm_package_name(invalid_name),
                "`{invalid_name}` should be invalid"
            );
        }
    }
}
