//! Deterministic npm dependency graph resolution and lockfile generation
//! (docs/dependencies.md).
//!
//! Resolution is a deterministic breadth-first walk from the root dependency
//! maps, selecting the highest version satisfying each range from registry
//! packuments. Package instances are keyed `name@version`; peer variants are
//! not produced in this layer. The lockfile is reused unchanged when its root
//! dependency maps and optional flags still match the requirements.
//!
//! Peer dependencies are validated conservatively but never auto-installed:
//! a required peer must be provided by a resolved package version satisfying
//! the range, while `peerDependenciesMeta[peer].optional = true` may be absent
//! with a warning. `os`/`cpu`/`libc` selection is recorded in the lockfile for
//! every package and evaluated against the requested target: a required package
//! that rejects the target is a named error, while an optional package that
//! rejects it stays locked (the lockfile is platform-complete) and is reported
//! with a warning (docs/native-packages.md).

use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;

use crate::DepError;
use crate::dependency_spec::DependencySpec;
use crate::integrity::{HashAlgorithm, parse_integrity};
use crate::lockfile::{LOCKFILE_VERSION, LockRoot, LockedPackage, Lockfile};
use crate::registry::{PackageVersion, Packument, Registry};
use crate::semver::max_satisfying;
use crate::target::{Target, optional_skip_warning, platform_mismatch};

/// The root dependency requirements the resolver starts from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootRequirements {
    /// Runtime `[dependencies]` entries; `optional` is meaningful.
    pub dependencies: BTreeMap<String, DependencySpec>,
    /// Test-only `[dev.dependencies]` range strings.
    pub dev_dependencies: BTreeMap<String, String>,
}

/// The resolved lockfile and non-fatal warnings encountered on the way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolutionOutcome {
    pub lockfile: Lockfile,
    pub warnings: Vec<String>,
}

/// Resolve the root requirement graph into a lockfile for the host target.
pub fn resolve_dependencies(
    root: &RootRequirements,
    registry: &Registry,
    existing_lock: Option<&Lockfile>,
) -> Result<ResolutionOutcome, DepError> {
    let target = Target::current()?;
    resolve_dependencies_for_target(root, registry, existing_lock, &target)
}

/// Resolve the root requirement graph into a lockfile for `target`.
///
/// When `existing_lock` is present and its root dependency maps and package
/// flags still match `root`, it is returned unchanged without touching the
/// registry; target selection happens later in install/package lookup, so a
/// target change never rewrites a matching lock. Otherwise the graph is
/// resolved from packument metadata and every optional package is recorded with
/// its `os`/`cpu`/`libc` metadata.
pub fn resolve_dependencies_for_target(
    root: &RootRequirements,
    registry: &Registry,
    existing_lock: Option<&Lockfile>,
    target: &Target,
) -> Result<ResolutionOutcome, DepError> {
    if let Some(lock) = existing_lock {
        if lock.lockfile_version != LOCKFILE_VERSION {
            return Err(DepError::LockfileVersion {
                version: lock.lockfile_version,
                expected: LOCKFILE_VERSION,
            });
        }
        if lock_matches_requirements(lock, root) {
            return Ok(ResolutionOutcome {
                lockfile: lock.clone(),
                warnings: Vec::new(),
            });
        }
    }

    let mut resolver = Resolver::new(root, registry, target);
    resolver.run()?;
    resolver.finish()
}

/// Whether an existing lockfile still pins the same root inputs.
///
/// `LockRoot` records only the range maps, so optional flags are checked
/// against the locked runtime entries: a required root entry needs a
/// non-optional locked package, while an optional root entry needs either an
/// optional locked package or no entry at all (an optional package that was
/// skipped). A change that the lockfile cannot disambiguate re-resolves rather
/// than silently accepting stale flags.
fn lock_matches_requirements(lock: &Lockfile, root: &RootRequirements) -> bool {
    if lock.root.dependencies.len() != root.dependencies.len() {
        return false;
    }
    for (name, spec) in &root.dependencies {
        if lock.root.dependencies.get(name).map(String::as_str) != Some(spec.version.as_str()) {
            return false;
        }
    }
    if lock.root.dev_dependencies != root.dev_dependencies {
        return false;
    }

    for (name, spec) in &root.dependencies {
        let entries: Vec<&LockedPackage> = lock
            .packages
            .values()
            .filter(|package| package.name == *name && !package.dev)
            .collect();
        if spec.optional {
            if entries.is_empty() {
                // A skipped optional root dependency leaves no package entry.
                continue;
            }
            if !entries.iter().any(|package| package.optional) {
                return false;
            }
        } else if !entries.iter().any(|package| !package.optional) {
            return false;
        }
    }

    for name in root.dev_dependencies.keys() {
        // A dev root package also reached from runtime has `dev == false`, so
        // accept any non-optional resolved entry for the name (not only
        // dev-only paths).
        let found = lock
            .packages
            .values()
            .any(|package| package.name == *name && !package.optional);
        if !found {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone)]
struct Edge {
    range: String,
    optional: bool,
}

#[derive(Debug, Clone)]
struct Node {
    name: String,
    version: String,
    resolved: String,
    integrity: String,
    dev: bool,
    optional: bool,
    peer_dependencies: BTreeMap<String, String>,
    peer_dependencies_meta: Option<Value>,
    edges: BTreeMap<String, Edge>,
    os: Option<Vec<String>>,
    cpu: Option<Vec<String>>,
    libc: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
struct ChosenVersion {
    key: String,
    name: String,
    version: String,
    resolved: String,
    integrity: String,
    legacy_sha1: bool,
    meta: PackageVersion,
}

#[derive(Debug, Clone)]
struct Request {
    /// `None` for a root requirement, otherwise the parent package key.
    parent: Option<String>,
    name: String,
    range: String,
    dev: bool,
    optional: bool,
}

struct Resolver<'a> {
    root: &'a RootRequirements,
    registry: &'a Registry,
    target: &'a Target,
    packuments: BTreeMap<String, Result<Packument, DepError>>,
    choices: BTreeMap<(String, String), Result<ChosenVersion, DepError>>,
    nodes: BTreeMap<String, Node>,
    warnings: BTreeMap<String, String>,
}

impl<'a> Resolver<'a> {
    fn new(root: &'a RootRequirements, registry: &'a Registry, target: &'a Target) -> Self {
        Self {
            root,
            registry,
            target,
            packuments: BTreeMap::new(),
            choices: BTreeMap::new(),
            nodes: BTreeMap::new(),
            warnings: BTreeMap::new(),
        }
    }

    fn run(&mut self) -> Result<(), DepError> {
        let mut queue = VecDeque::new();
        for (name, spec) in &self.root.dependencies {
            queue.push_back(Request {
                parent: None,
                name: name.clone(),
                range: spec.version.clone(),
                dev: false,
                optional: spec.optional,
            });
        }
        for (name, range) in &self.root.dev_dependencies {
            queue.push_back(Request {
                parent: None,
                name: name.clone(),
                range: range.clone(),
                dev: true,
                optional: false,
            });
        }
        while let Some(request) = queue.pop_front() {
            self.process(request, &mut queue)?;
        }
        Ok(())
    }

    fn process(&mut self, request: Request, queue: &mut VecDeque<Request>) -> Result<(), DepError> {
        let choice = match self.resolve_choice(&request.name, &request.range) {
            Ok(choice) => choice,
            Err(error) => {
                if request.optional {
                    let (key, message) = match &request.parent {
                        Some(parent) => (
                            format!("optional-failure:{parent}:{}:{}", request.name, request.range),
                            format!(
                                "optional dependency `{}` of package `{parent}` was skipped: {error}",
                                request.name
                            ),
                        ),
                        None => (
                            format!("optional-failure:<root>:{}:{}", request.name, request.range),
                            format!(
                                "optional dependency `{}` of the root project was skipped: {error}",
                                request.name
                            ),
                        ),
                    };
                    self.warnings.insert(key, message);
                    return Ok(());
                }
                return Err(error);
            }
        };

        let key = choice.key.clone();
        if let Some(existing) = self.nodes.get(&key) {
            // Flags merge over all paths: dev/optional stay true only when
            // every path agrees. Weakening a flag re-propagates the subtree.
            let new_dev = existing.dev && request.dev;
            let new_optional = existing.optional && request.optional;
            if new_dev == existing.dev && new_optional == existing.optional {
                return Ok(());
            }
            let edges = existing.edges.clone();
            // A later required path to a package previously reached only
            // optionally makes it required, so its platform constraints must
            // now accept the target.
            let required_mismatch = if existing.optional && !new_optional {
                platform_mismatch(
                    existing.os.as_deref(),
                    existing.cpu.as_deref(),
                    existing.libc.as_deref(),
                    self.target,
                )
            } else {
                None
            };
            if let Some(reason) = required_mismatch {
                return Err(DepError::UnsupportedPlatform {
                    package: key,
                    target: self.target.triple.clone(),
                    reason,
                });
            }
            if let Some(node) = self.nodes.get_mut(&key) {
                node.dev = new_dev;
                node.optional = new_optional;
            }
            if !new_optional {
                self.warnings.remove(&format!("platform:{key}"));
            }
            for (name, edge) in edges {
                queue.push_back(Request {
                    parent: Some(key.clone()),
                    name,
                    range: edge.range,
                    dev: new_dev,
                    optional: new_optional || edge.optional,
                });
            }
            return Ok(());
        }

        let mismatch = platform_mismatch(
            choice.meta.os.as_deref(),
            choice.meta.cpu.as_deref(),
            choice.meta.libc.as_deref(),
            self.target,
        );
        if let Some(reason) = mismatch {
            if request.optional {
                // The lockfile is platform-complete: the package stays locked
                // with its platform fields so another target can select it.
                self.warnings.insert(
                    format!("platform:{key}"),
                    optional_skip_warning(&key, self.target, &reason),
                );
            } else {
                return Err(DepError::UnsupportedPlatform {
                    package: key,
                    target: self.target.triple.clone(),
                    reason,
                });
            }
        }

        if choice.legacy_sha1 {
            self.warnings.insert(
                format!("legacy-sha1:{key}"),
                format!("package `{key}` uses a legacy sha1 integrity; prefer sha512"),
            );
        }

        let edges = package_edges(&choice.meta);
        let os = choice.meta.os.clone();
        let cpu = choice.meta.cpu.clone();
        let libc = choice.meta.libc.clone();
        self.nodes.insert(
            key.clone(),
            Node {
                name: choice.name,
                version: choice.version,
                resolved: choice.resolved,
                integrity: choice.integrity,
                dev: request.dev,
                optional: request.optional,
                peer_dependencies: choice.meta.peer_dependencies,
                peer_dependencies_meta: choice.meta.peer_dependencies_meta,
                edges: edges.clone(),
                os,
                cpu,
                libc,
            },
        );
        for (name, edge) in edges {
            queue.push_back(Request {
                parent: Some(key.clone()),
                name,
                range: edge.range,
                dev: request.dev,
                optional: request.optional || edge.optional,
            });
        }
        Ok(())
    }

    fn resolve_choice(&mut self, name: &str, range: &str) -> Result<ChosenVersion, DepError> {
        let cache_key = (name.to_owned(), range.to_owned());
        if let Some(result) = self.choices.get(&cache_key) {
            return result.clone();
        }
        let result = self.resolve_choice_uncached(name, range);
        self.choices.insert(cache_key, result.clone());
        result
    }

    fn resolve_choice_uncached(&mut self, name: &str, range: &str) -> Result<ChosenVersion, DepError> {
        let packument = self.packument(name)?;
        choose_version(&packument, name, range)
    }

    fn packument(&mut self, name: &str) -> Result<Packument, DepError> {
        if let Some(result) = self.packuments.get(name) {
            return result.clone();
        }
        let result = self.registry.packument(name);
        self.packuments.insert(name.to_owned(), result.clone());
        result
    }

    fn finish(mut self) -> Result<ResolutionOutcome, DepError> {
        let mut versions_by_name: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for node in self.nodes.values() {
            versions_by_name
                .entry(node.name.clone())
                .or_default()
                .push(node.version.clone());
        }
        for versions in versions_by_name.values_mut() {
            versions.sort();
        }

        for (key, node) in &self.nodes {
            for (peer, range) in &node.peer_dependencies {
                let optional = optional_peer(node.peer_dependencies_meta.as_ref(), peer);
                match versions_by_name.get(peer) {
                    None => {
                        if optional {
                            self.warnings.insert(
                                format!("optional-peer:{key}:{peer}"),
                                format!("optional peer dependency `{peer}` of package `{key}` is not installed"),
                            );
                        } else {
                            return Err(DepError::PeerUnsatisfied {
                                package: key.clone(),
                                peer: peer.clone(),
                                range: range.clone(),
                                reason: "no package providing this peer was resolved".to_owned(),
                            });
                        }
                    }
                    Some(versions) => {
                        let mut satisfied = false;
                        for version in versions {
                            let matches =
                                max_satisfying(std::iter::once(version.as_str()), range).map_err(|error| {
                                    DepError::PeerUnsatisfied {
                                        package: key.clone(),
                                        peer: peer.clone(),
                                        range: range.clone(),
                                        reason: format!("invalid peer range: {error}"),
                                    }
                                })?;
                            if matches.is_some() {
                                satisfied = true;
                                break;
                            }
                        }
                        if !satisfied {
                            return Err(DepError::PeerUnsatisfied {
                                package: key.clone(),
                                peer: peer.clone(),
                                range: range.clone(),
                                reason: format!("resolved versions [{}] do not satisfy `{range}`", versions.join(", ")),
                            });
                        }
                    }
                }
            }
        }

        let mut packages = BTreeMap::new();
        for (key, node) in &self.nodes {
            let mut dependencies = BTreeMap::new();
            for (dep_name, edge) in &node.edges {
                let cache_key = (dep_name.clone(), edge.range.clone());
                if let Some(Ok(choice)) = self.choices.get(&cache_key)
                    && self.nodes.contains_key(&choice.key)
                {
                    dependencies.insert(dep_name.clone(), choice.version.clone());
                }
            }
            packages.insert(
                key.clone(),
                LockedPackage {
                    name: node.name.clone(),
                    version: node.version.clone(),
                    resolved: node.resolved.clone(),
                    integrity: node.integrity.clone(),
                    dependencies,
                    dev: node.dev,
                    optional: node.optional,
                    os: node.os.clone(),
                    cpu: node.cpu.clone(),
                    libc: node.libc.clone(),
                },
            );
        }

        let lockfile = Lockfile {
            lockfile_version: LOCKFILE_VERSION,
            root: LockRoot {
                dependencies: self
                    .root
                    .dependencies
                    .iter()
                    .map(|(name, spec)| (name.clone(), spec.version.clone()))
                    .collect(),
                dev_dependencies: self.root.dev_dependencies.clone(),
            },
            packages,
        };
        Ok(ResolutionOutcome {
            lockfile,
            warnings: self.warnings.into_values().collect(),
        })
    }
}

/// Resolve one dependency range to a package version and its validated metadata.
fn choose_version(packument: &Packument, package: &str, range: &str) -> Result<ChosenVersion, DepError> {
    let version = match max_satisfying(packument.version_list(), range)? {
        Some(version) => version,
        None => {
            let Some(tag_version) = packument.dist_tag(range) else {
                return Err(DepError::NoMatchingVersion {
                    package: package.to_owned(),
                    range: range.to_owned(),
                });
            };
            if packument.version(tag_version).is_none() {
                return Err(DepError::InvalidPackument {
                    package: package.to_owned(),
                    message: format!("dist-tag `{range}` points to missing version `{tag_version}`"),
                });
            }
            tag_version.to_owned()
        }
    };
    let entry = packument.version(&version).ok_or_else(|| DepError::InvalidPackument {
        package: package.to_owned(),
        message: format!("selected version `{version}` is not present in the packument"),
    })?;

    let meta_name = non_empty(entry.name.as_deref()).ok_or_else(|| DepError::InvalidPackument {
        package: package.to_owned(),
        message: format!("version `{version}` is missing `name`"),
    })?;
    if meta_name != package {
        return Err(DepError::InvalidPackument {
            package: package.to_owned(),
            message: format!("version `{version}` declares name `{meta_name}`"),
        });
    }
    let meta_version = non_empty(entry.version.as_deref()).ok_or_else(|| DepError::InvalidPackument {
        package: package.to_owned(),
        message: format!("version `{version}` is missing `version`"),
    })?;
    if meta_version != version {
        return Err(DepError::InvalidPackument {
            package: package.to_owned(),
            message: format!("version entry `{version}` declares version `{meta_version}`"),
        });
    }
    let tarball = entry.dist.tarball.trim();
    if tarball.is_empty() {
        return Err(DepError::InvalidPackument {
            package: package.to_owned(),
            message: format!("version `{version}` is missing `dist.tarball`"),
        });
    }
    let integrity = entry.integrity_string().map_err(|error| match error {
        DepError::Integrity { value, message } => DepError::Integrity {
            value,
            message: format!("package `{package}@{version}`: {message}"),
        },
        other => other,
    })?;
    let parsed = parse_integrity(&integrity)?;
    let legacy_sha1 = parsed.algorithm == HashAlgorithm::Sha1;

    Ok(ChosenVersion {
        key: format!("{package}@{version}"),
        name: package.to_owned(),
        version,
        resolved: tarball.to_owned(),
        integrity,
        legacy_sha1,
        meta: entry.clone(),
    })
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// Dependency edges of a package version, excluding `devDependencies` (which
/// the abbreviated packument does not carry anyway). Following npm, an entry in
/// `optionalDependencies` overrides a same-named entry in `dependencies`.
fn package_edges(meta: &PackageVersion) -> BTreeMap<String, Edge> {
    let mut edges = BTreeMap::new();
    for (name, range) in &meta.dependencies {
        if meta.optional_dependencies.contains_key(name) {
            continue;
        }
        edges.insert(
            name.clone(),
            Edge {
                range: range.clone(),
                optional: false,
            },
        );
    }
    for (name, range) in &meta.optional_dependencies {
        edges.insert(
            name.clone(),
            Edge {
                range: range.clone(),
                optional: true,
            },
        );
    }
    edges
}

fn optional_peer(meta: Option<&Value>, peer: &str) -> bool {
    meta.and_then(|value| value.get(peer))
        .and_then(|entry| entry.get("optional"))
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    use crate::registry::{RegistryRequest, RegistryResponse, RegistryTransport};
    use serde_json::{Map, Value, json};

    const SHA512: &str =
        "sha512-z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXcg/SpIdNs6c5H0NE8XYXysP+DGNKHfuwvY7kxvUdBeoGlODJ6+SfaPg==";
    const SHASUM: &str = "a9993e364706816aba3e25717850c26c9cd0d89d";
    const BASE_URL: &str = "https://registry.npmjs.org/";

    fn registry_url(name: &str) -> String {
        format!("{BASE_URL}{}", name.replace('/', "%2F"))
    }

    fn tarball(name: &str, version: &str) -> String {
        format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz")
    }

    fn version(name: &str, version: &str) -> Value {
        json!({
            "name": name,
            "version": version,
            "dist": {
                "tarball": tarball(name, version),
                "integrity": SHA512,
            }
        })
    }

    fn with_fields(mut base: Value, fields: Value) -> Value {
        if let (Some(object), Some(extra)) = (base.as_object_mut(), fields.as_object()) {
            for (key, value) in extra {
                object.insert(key.clone(), value.clone());
            }
        }
        base
    }

    fn version_with(name: &str, version_value: &str, fields: Value) -> Value {
        with_fields(version(name, version_value), fields)
    }

    fn legacy_version(name: &str, version: &str) -> Value {
        json!({
            "name": name,
            "version": version,
            "dist": {
                "tarball": tarball(name, version),
                "shasum": SHASUM,
            }
        })
    }

    fn packument(name: &str, versions: Vec<Value>, tags: &[(&str, &str)]) -> String {
        let mut dist_tags = Map::new();
        for (tag, version) in tags {
            dist_tags.insert((*tag).to_owned(), json!(version));
        }
        let mut version_map = Map::new();
        for entry in versions {
            let version_key = match entry.get("version").and_then(Value::as_str) {
                Some(version) => version.to_owned(),
                None => panic!("test version entry needs a version key"),
            };
            version_map.insert(version_key, entry);
        }
        json!({
            "name": name,
            "dist-tags": dist_tags,
            "versions": version_map,
        })
        .to_string()
    }

    struct FakeTransport {
        responses: BTreeMap<String, Result<String, DepError>>,
        requests: Mutex<Vec<RegistryRequest>>,
    }

    impl FakeTransport {
        fn new(packuments: Vec<(&str, String)>) -> Self {
            let responses = packuments
                .into_iter()
                .map(|(name, body)| (registry_url(name), Ok(body)))
                .collect();
            Self {
                responses,
                requests: Mutex::new(Vec::new()),
            }
        }

        fn request_count(&self) -> usize {
            match self.requests.lock() {
                Ok(requests) => requests.len(),
                Err(_) => panic!("mutex poisoned"),
            }
        }
    }

    impl RegistryTransport for FakeTransport {
        fn fetch(&self, request: RegistryRequest) -> Result<RegistryResponse, DepError> {
            match self.requests.lock() {
                Ok(mut requests) => requests.push(request.clone()),
                Err(_) => panic!("mutex poisoned"),
            }
            match self.responses.get(&request.url) {
                Some(Ok(body)) => Ok(RegistryResponse {
                    status: 200,
                    headers: Vec::new(),
                    body: body.as_bytes().to_vec(),
                }),
                Some(Err(error)) => Err(error.clone()),
                None => Ok(RegistryResponse {
                    status: 404,
                    headers: Vec::new(),
                    body: Vec::new(),
                }),
            }
        }
    }

    fn fake_transport(packuments: Vec<(&str, String)>) -> Arc<FakeTransport> {
        Arc::new(FakeTransport::new(packuments))
    }

    fn temp_dir() -> TempDir {
        match tempfile::tempdir() {
            Ok(directory) => directory,
            Err(error) => panic!("failed to create temp dir: {error}"),
        }
    }

    fn registry(dir: &TempDir, transport: &Arc<FakeTransport>) -> Registry {
        match Registry::with_transport(dir.path(), BASE_URL, false, Arc::clone(transport)) {
            Ok(registry) => registry,
            Err(error) => panic!("registry should construct: {error}"),
        }
    }

    fn must<T>(result: Result<T, DepError>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn root_with(runtime: &[(&str, &str)], dev: &[(&str, &str)]) -> RootRequirements {
        let specs: Vec<(&str, &str, bool)> = runtime.iter().map(|(name, range)| (*name, *range, false)).collect();
        root_specs(&specs, dev)
    }

    fn root_specs(runtime: &[(&str, &str, bool)], dev: &[(&str, &str)]) -> RootRequirements {
        RootRequirements {
            dependencies: runtime
                .iter()
                .map(|(name, range, optional)| {
                    (
                        (*name).to_owned(),
                        DependencySpec {
                            version: (*range).to_owned(),
                            optional: *optional,
                        },
                    )
                })
                .collect(),
            dev_dependencies: dev
                .iter()
                .map(|(name, range)| ((*name).to_owned(), (*range).to_owned()))
                .collect(),
        }
    }

    fn resolve(
        dir: &TempDir,
        transport: &Arc<FakeTransport>,
        root: &RootRequirements,
        existing: Option<&Lockfile>,
    ) -> Result<ResolutionOutcome, DepError> {
        let registry = registry(dir, transport);
        resolve_dependencies(root, &registry, existing)
    }

    fn target(triple: &str) -> Target {
        match Target::parse(triple) {
            Ok(target) => target,
            Err(error) => panic!("target `{triple}` should parse: {error}"),
        }
    }

    fn resolve_for_target(
        dir: &TempDir,
        transport: &Arc<FakeTransport>,
        root: &RootRequirements,
        existing: Option<&Lockfile>,
        target: &Target,
    ) -> Result<ResolutionOutcome, DepError> {
        let registry = registry(dir, transport);
        resolve_dependencies_for_target(root, &registry, existing, target)
    }

    #[test]
    fn resolves_runtime_and_transitive_dependencies() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "a",
                packument(
                    "a",
                    vec![
                        version_with("a", "1.0.0", json!({"dependencies": {"b": "^2.0.0"}})),
                        version_with("a", "1.2.0", json!({"dependencies": {"b": "^2.0.0"}})),
                    ],
                    &[],
                ),
            ),
            (
                "b",
                packument("b", vec![version("b", "2.0.0"), version("b", "2.1.0")], &[]),
            ),
        ]);
        let root = root_with(&[("a", "^1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let lockfile = outcome.lockfile;
        assert_eq!(lockfile.lockfile_version, LOCKFILE_VERSION);
        assert_eq!(lockfile.root.dependencies.get("a").map(String::as_str), Some("^1.0.0"));
        assert_eq!(lockfile.packages.len(), 2);
        let a = match lockfile.packages.get("a@1.2.0") {
            Some(package) => package,
            None => panic!("a@1.2.0 should be locked"),
        };
        assert_eq!(a.name, "a");
        assert_eq!(a.version, "1.2.0");
        assert_eq!(a.resolved, tarball("a", "1.2.0"));
        assert_eq!(a.integrity, SHA512);
        assert_eq!(a.dependencies.get("b").map(String::as_str), Some("2.1.0"));
        assert!(!a.dev);
        assert!(!a.optional);
        let b = match lockfile.packages.get("b@2.1.0") {
            Some(package) => package,
            None => panic!("b@2.1.0 should be locked"),
        };
        assert_eq!(b.resolved, tarball("b", "2.1.0"));
        assert_eq!(b.integrity, SHA512);
        assert!(b.dependencies.is_empty());
        assert_eq!(transport.request_count(), 2);
    }

    #[test]
    fn dev_flags_combine_with_runtime_paths() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "tool",
                packument(
                    "tool",
                    vec![version_with(
                        "tool",
                        "1.0.0",
                        json!({"dependencies": {"shared": "^1.0.0"}}),
                    )],
                    &[],
                ),
            ),
            ("shared", packument("shared", vec![version("shared", "1.0.0")], &[])),
        ]);
        let root = root_with(&[("shared", "1.0.0")], &[("tool", "^1.0.0")]);
        let outcome = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let lockfile = outcome.lockfile;
        assert_eq!(
            lockfile.root.dev_dependencies.get("tool").map(String::as_str),
            Some("^1.0.0")
        );
        let tool = match lockfile.packages.get("tool@1.0.0") {
            Some(package) => package,
            None => panic!("tool@1.0.0 should be locked"),
        };
        assert!(tool.dev);
        assert!(!tool.optional);
        let shared = match lockfile.packages.get("shared@1.0.0") {
            Some(package) => package,
            None => panic!("shared@1.0.0 should be locked"),
        };
        assert!(!shared.dev, "runtime path should win over dev path");
        assert!(!shared.optional);
    }

    #[test]
    fn optional_root_failure_is_skipped_with_warning() {
        let dir = temp_dir();
        let transport = fake_transport(vec![]);
        let root = root_specs(&[("optional-missing", "^1.0.0", true)], &[]);
        let outcome = must(
            resolve(&dir, &transport, &root, None),
            "optional failure should not error",
        );
        assert!(outcome.lockfile.packages.is_empty());
        assert_eq!(
            outcome
                .lockfile
                .root
                .dependencies
                .get("optional-missing")
                .map(String::as_str),
            Some("^1.0.0")
        );
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        let warning = &outcome.warnings[0];
        assert!(warning.contains("optional-missing"), "{warning}");
        assert!(warning.contains("skipped"), "{warning}");
    }

    #[test]
    fn optional_package_dependency_failure_warns_with_parent() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "app",
                packument(
                    "app",
                    vec![version_with(
                        "app",
                        "1.0.0",
                        json!({
                            "optionalDependencies": {
                                "native-missing": "^1.0.0",
                                "opt": "^1.0.0"
                            }
                        }),
                    )],
                    &[],
                ),
            ),
            ("opt", packument("opt", vec![version("opt", "1.0.0")], &[])),
        ]);
        let root = root_with(&[("app", "1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        let app = match outcome.lockfile.packages.get("app@1.0.0") {
            Some(package) => package,
            None => panic!("app@1.0.0 should be locked"),
        };
        assert_eq!(app.dependencies.get("opt").map(String::as_str), Some("1.0.0"));
        assert!(!app.dependencies.contains_key("native-missing"));
        let opt = match outcome.lockfile.packages.get("opt@1.0.0") {
            Some(package) => package,
            None => panic!("opt@1.0.0 should be locked"),
        };
        assert!(opt.optional);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        let warning = &outcome.warnings[0];
        assert!(warning.contains("native-missing"), "{warning}");
        assert!(warning.contains("app@1.0.0"), "{warning}");
    }

    #[test]
    fn optional_also_required_is_required() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "app",
                packument(
                    "app",
                    vec![version_with(
                        "app",
                        "1.0.0",
                        json!({"dependencies": {"shared": "^1.0.0"}}),
                    )],
                    &[],
                ),
            ),
            ("shared", packument("shared", vec![version("shared", "1.0.0")], &[])),
        ]);
        let root = root_specs(&[("app", "1.0.0", false), ("shared", "^1.0.0", true)], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let shared = match outcome.lockfile.packages.get("shared@1.0.0") {
            Some(package) => package,
            None => panic!("shared@1.0.0 should be locked"),
        };
        assert!(!shared.optional, "required path should win over optional path");
    }

    #[test]
    fn two_ranges_resolve_two_versions_of_the_same_package() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "a",
                packument(
                    "a",
                    vec![version_with(
                        "a",
                        "1.0.0",
                        json!({"dependencies": {"shared": "^1.0.0"}}),
                    )],
                    &[],
                ),
            ),
            (
                "b",
                packument(
                    "b",
                    vec![version_with(
                        "b",
                        "1.0.0",
                        json!({"dependencies": {"shared": "^2.0.0"}}),
                    )],
                    &[],
                ),
            ),
            (
                "shared",
                packument(
                    "shared",
                    vec![version("shared", "1.1.0"), version("shared", "2.0.0")],
                    &[],
                ),
            ),
        ]);
        let root = root_with(&[("a", "1.0.0"), ("b", "1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        let packages = outcome.lockfile.packages;
        assert_eq!(packages.len(), 4);
        let a = match packages.get("a@1.0.0") {
            Some(package) => package,
            None => panic!("a should be locked"),
        };
        assert_eq!(a.dependencies.get("shared").map(String::as_str), Some("1.1.0"));
        let b = match packages.get("b@1.0.0") {
            Some(package) => package,
            None => panic!("b should be locked"),
        };
        assert_eq!(b.dependencies.get("shared").map(String::as_str), Some("2.0.0"));
        assert!(packages.contains_key("shared@1.1.0"));
        assert!(packages.contains_key("shared@2.0.0"));
    }

    #[test]
    fn cyclical_dependencies_terminate() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "a",
                packument(
                    "a",
                    vec![version_with("a", "1.0.0", json!({"dependencies": {"b": "1.0.0"}}))],
                    &[],
                ),
            ),
            (
                "b",
                packument(
                    "b",
                    vec![version_with("b", "1.0.0", json!({"dependencies": {"a": "1.0.0"}}))],
                    &[],
                ),
            ),
        ]);
        let root = root_with(&[("a", "1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "cycle should terminate");
        assert_eq!(outcome.lockfile.packages.len(), 2);
        let a = match outcome.lockfile.packages.get("a@1.0.0") {
            Some(package) => package,
            None => panic!("a should be locked"),
        };
        assert_eq!(a.dependencies.get("b").map(String::as_str), Some("1.0.0"));
        let b = match outcome.lockfile.packages.get("b@1.0.0") {
            Some(package) => package,
            None => panic!("b should be locked"),
        };
        assert_eq!(b.dependencies.get("a").map(String::as_str), Some("1.0.0"));
        assert_eq!(transport.request_count(), 2);
    }

    #[test]
    fn resolves_dist_tags() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "a",
            packument(
                "a",
                vec![version("a", "1.0.0"), version("a", "1.5.0")],
                &[("latest", "1.5.0")],
            ),
        )]);
        let root = root_with(&[("a", "latest")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "dist-tag should resolve");
        assert!(outcome.lockfile.packages.contains_key("a@1.5.0"));
        assert!(!outcome.lockfile.packages.contains_key("a@1.0.0"));
    }

    #[test]
    fn missing_package_and_no_matching_version_are_named_errors() {
        let dir = temp_dir();
        let transport = fake_transport(vec![("a", packument("a", vec![version("a", "1.0.0")], &[]))]);

        let missing_root = root_with(&[("missing", "^1.0.0")], &[]);
        match resolve(&dir, &transport, &missing_root, None) {
            Err(DepError::PackageNotFound(name)) => assert_eq!(name, "missing"),
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("missing required package should error"),
        }

        let unmatched_root = root_with(&[("a", "^2.0.0")], &[]);
        match resolve(&dir, &transport, &unmatched_root, None) {
            Err(DepError::NoMatchingVersion { package, range }) => {
                assert_eq!(package, "a");
                assert_eq!(range, "^2.0.0");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("unsatisfied required range should error"),
        }
    }

    #[test]
    fn invalid_integrity_and_shasum_are_errors() {
        let cases = [
            version_with(
                "bad",
                "1.0.0",
                json!({"dist": {"tarball": tarball("bad", "1.0.0"), "integrity": "not-valid"}}),
            ),
            version_with(
                "bad",
                "1.0.0",
                json!({"dist": {"tarball": tarball("bad", "1.0.0"), "shasum": "not-a-sha"}}),
            ),
        ];
        for entry in cases {
            let dir = temp_dir();
            let transport = fake_transport(vec![("bad", packument("bad", vec![entry], &[]))]);
            let root = root_with(&[("bad", "^1.0.0")], &[]);
            match resolve(&dir, &transport, &root, None) {
                Err(DepError::Integrity { message, .. }) => {
                    assert!(message.contains("bad@1.0.0"), "{message}");
                }
                Err(error) => panic!("unexpected error variant: {error}"),
                Ok(_) => panic!("invalid integrity should error"),
            }
        }
    }

    #[test]
    fn invalid_packument_metadata_is_an_error() {
        let cases = [
            (
                "noname",
                json!({"version": "1.0.0", "dist": {"tarball": tarball("noname", "1.0.0"), "integrity": SHA512}}),
                "name",
            ),
            (
                "nottarball",
                json!({"name": "nottarball", "version": "1.0.0", "dist": {"integrity": SHA512}}),
                "tarball",
            ),
        ];
        for (name, entry, expected) in cases {
            let dir = temp_dir();
            let transport = fake_transport(vec![(name, packument(name, vec![entry], &[]))]);
            let root = root_with(&[(name, "^1.0.0")], &[]);
            match resolve(&dir, &transport, &root, None) {
                Err(DepError::InvalidPackument { package, message }) => {
                    assert_eq!(package, name);
                    assert!(message.contains(expected), "{message}");
                }
                Err(error) => panic!("unexpected error variant: {error}"),
                Ok(_) => panic!("invalid metadata should error"),
            }
        }
    }

    #[test]
    fn legacy_sha1_integrity_warns() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "legacy",
            packument("legacy", vec![legacy_version("legacy", "1.0.0")], &[]),
        )]);
        let root = root_with(&[("legacy", "^1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        let legacy = match outcome.lockfile.packages.get("legacy@1.0.0") {
            Some(package) => package,
            None => panic!("legacy should be locked"),
        };
        assert!(legacy.integrity.starts_with("sha1-"), "{}", legacy.integrity);
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("legacy"), "{}", outcome.warnings[0]);
        assert!(outcome.warnings[0].contains("sha1"), "{}", outcome.warnings[0]);
    }

    #[test]
    fn peer_satisfied_by_root_passes() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "plugin",
                packument(
                    "plugin",
                    vec![version_with(
                        "plugin",
                        "1.0.0",
                        json!({"peerDependencies": {"host": "^1.0.0"}}),
                    )],
                    &[],
                ),
            ),
            ("host", packument("host", vec![version("host", "1.5.0")], &[])),
        ]);
        let root = root_with(&[("plugin", "1.0.0"), ("host", "^1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "satisfied peer should pass");
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        assert!(outcome.lockfile.packages.contains_key("plugin@1.0.0"));
        assert!(outcome.lockfile.packages.contains_key("host@1.5.0"));
    }

    #[test]
    fn missing_required_peer_is_an_error() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "plugin",
            packument(
                "plugin",
                vec![version_with(
                    "plugin",
                    "1.0.0",
                    json!({"peerDependencies": {"missing-peer": "^1.0.0"}}),
                )],
                &[],
            ),
        )]);
        let root = root_with(&[("plugin", "1.0.0")], &[]);
        match resolve(&dir, &transport, &root, None) {
            Err(DepError::PeerUnsatisfied {
                package,
                peer,
                range,
                reason,
            }) => {
                assert_eq!(package, "plugin@1.0.0");
                assert_eq!(peer, "missing-peer");
                assert_eq!(range, "^1.0.0");
                assert!(!reason.is_empty());
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("missing required peer should error"),
        }
    }

    #[test]
    fn unsatisfied_peer_is_an_error() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "plugin",
                packument(
                    "plugin",
                    vec![version_with(
                        "plugin",
                        "1.0.0",
                        json!({"peerDependencies": {"host": "^1.0.0"}}),
                    )],
                    &[],
                ),
            ),
            ("host", packument("host", vec![version("host", "2.0.0")], &[])),
        ]);
        let root = root_with(&[("plugin", "1.0.0"), ("host", "^2.0.0")], &[]);
        match resolve(&dir, &transport, &root, None) {
            Err(DepError::PeerUnsatisfied {
                package, peer, reason, ..
            }) => {
                assert_eq!(package, "plugin@1.0.0");
                assert_eq!(peer, "host");
                assert!(reason.contains("2.0.0"), "{reason}");
            }
            Err(error) => panic!("unexpected error variant: {error}"),
            Ok(_) => panic!("unsatisfied peer should error"),
        }
    }

    #[test]
    fn optional_missing_peer_is_allowed_with_warning() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "plugin",
            packument(
                "plugin",
                vec![version_with(
                    "plugin",
                    "1.0.0",
                    json!({
                        "peerDependencies": {"opt-peer": "^1.0.0"},
                        "peerDependenciesMeta": {"opt-peer": {"optional": true}}
                    }),
                )],
                &[],
            ),
        )]);
        let root = root_with(&[("plugin", "1.0.0")], &[]);
        let outcome = must(resolve(&dir, &transport, &root, None), "optional peer may be absent");
        assert!(outcome.lockfile.packages.contains_key("plugin@1.0.0"));
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("opt-peer"), "{}", outcome.warnings[0]);
    }

    #[test]
    fn matching_lockfile_is_reused_without_registry_calls() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "a",
            packument("a", vec![version("a", "1.0.0"), version("a", "2.0.0")], &[]),
        )]);
        let root = root_with(&[("a", "^1.0.0")], &[]);
        let first = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        let calls_after_first = transport.request_count();
        assert_eq!(calls_after_first, 1);

        let reused = must(
            resolve(&dir, &transport, &root, Some(&first.lockfile)),
            "lock reuse should succeed",
        );
        assert_eq!(reused.lockfile, first.lockfile);
        assert!(reused.warnings.is_empty(), "{:?}", reused.warnings);
        assert_eq!(
            transport.request_count(),
            calls_after_first,
            "reusing a matching lock must not call the registry"
        );
    }

    #[test]
    fn lock_reuse_accepts_dev_root_also_reached_from_runtime() {
        let dir = temp_dir();
        let transport = fake_transport(vec![
            (
                "appdep",
                packument(
                    "appdep",
                    vec![version_with(
                        "appdep",
                        "1.0.0",
                        json!({"dependencies": {"shared": "^1.0.0"}}),
                    )],
                    &[],
                ),
            ),
            ("shared", packument("shared", vec![version("shared", "1.0.0")], &[])),
        ]);
        let root = root_with(&[("appdep", "1.0.0")], &[("shared", "^1.0.0")]);
        let first = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        let shared = match first.lockfile.packages.get("shared@1.0.0") {
            Some(package) => package,
            None => panic!("shared@1.0.0 should be locked"),
        };
        assert!(!shared.dev, "runtime path should win over dev path");
        let calls_after_first = transport.request_count();
        assert_eq!(calls_after_first, 2);

        let reused = must(
            resolve(&dir, &transport, &root, Some(&first.lockfile)),
            "lock reuse should succeed",
        );
        assert_eq!(reused.lockfile, first.lockfile);
        assert!(reused.warnings.is_empty(), "{:?}", reused.warnings);
        assert_eq!(
            transport.request_count(),
            calls_after_first,
            "reusing a matching lock must not call the registry"
        );
    }

    #[test]
    fn changed_range_re_resolves_and_optional_flag_change_re_resolves() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "a",
            packument("a", vec![version("a", "1.0.0"), version("a", "2.0.0")], &[]),
        )]);
        let root = root_with(&[("a", "^1.0.0")], &[]);
        let first = must(resolve(&dir, &transport, &root, None), "resolution should succeed");
        assert!(first.lockfile.packages.contains_key("a@1.0.0"));

        let changed = root_with(&[("a", "^2.0.0")], &[]);
        let second = must(
            resolve(&dir, &transport, &changed, Some(&first.lockfile)),
            "changed range should re-resolve",
        );
        assert!(second.lockfile.packages.contains_key("a@2.0.0"));
        assert_eq!(
            second.lockfile.root.dependencies.get("a").map(String::as_str),
            Some("^2.0.0")
        );
        assert!(transport.request_count() > 1);

        // Same range map, but the root optional flag changed: the lockfile root
        // only stores ranges, so the locked package flag must reveal the drift.
        let required = root_with(&[("a", "^2.0.0")], &[]);
        let required_lock = must(
            resolve(&dir, &transport, &required, None),
            "required resolution should succeed",
        );
        let optional = root_specs(&[("a", "^2.0.0", true)], &[]);
        let calls_before = transport.request_count();
        let outcome = must(
            resolve(&dir, &transport, &optional, Some(&required_lock.lockfile)),
            "optional change should re-resolve",
        );
        assert!(transport.request_count() > calls_before);
        let lock = match outcome.lockfile.packages.get("a@2.0.0") {
            Some(package) => package,
            None => panic!("a@2.0.0 should be locked"),
        };
        assert!(lock.optional);
    }

    #[test]
    fn optional_platform_mismatch_is_locked_with_warning() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "native",
            packument(
                "native",
                vec![version_with("native", "1.0.0", json!({"os": ["linux"]}))],
                &[],
            ),
        )]);
        let root = root_specs(&[("native", "1.0.0", true)], &[]);
        let windows = target("x86_64-pc-windows-msvc");
        let outcome = must(
            resolve_for_target(&dir, &transport, &root, None, &windows),
            "optional platform mismatch should still resolve",
        );
        let locked = match outcome.lockfile.packages.get("native@1.0.0") {
            Some(package) => package,
            None => panic!("optional platform package should stay locked for other targets"),
        };
        assert!(locked.optional);
        assert_eq!(locked.os.as_deref(), Some(&["linux".to_owned()][..]));
        assert!(!locked.supports_target(&windows));
        assert!(locked.supports_target(&target("x86_64-unknown-linux-gnu")));
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("native"), "{}", outcome.warnings[0]);
        assert!(
            outcome.warnings[0].contains("x86_64-pc-windows-msvc"),
            "{}",
            outcome.warnings[0]
        );
        assert!(outcome.warnings[0].contains("skipped"), "{}", outcome.warnings[0]);
    }

    #[test]
    fn required_platform_mismatch_is_an_error() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "native",
            packument(
                "native",
                vec![version_with("native", "1.0.0", json!({"os": ["linux"]}))],
                &[],
            ),
        )]);
        let root = root_with(&[("native", "1.0.0")], &[]);
        let windows = target("x86_64-pc-windows-msvc");
        let error = match resolve_for_target(&dir, &transport, &root, None, &windows) {
            Err(error) => error,
            Ok(_) => panic!("required platform mismatch should fail"),
        };
        match error {
            DepError::UnsupportedPlatform {
                package,
                target: failed_target,
                reason,
            } => {
                assert_eq!(package, "native@1.0.0");
                assert_eq!(failed_target, "x86_64-pc-windows-msvc");
                assert!(reason.contains("linux"), "{reason}");
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn platform_selection_uses_libc_on_linux() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "native",
            packument(
                "native",
                vec![version_with(
                    "native",
                    "1.0.0",
                    json!({"os": ["linux"], "cpu": ["x64"], "libc": ["musl"]}),
                )],
                &[],
            ),
        )]);
        let root = root_specs(&[("native", "1.0.0", true)], &[]);
        let glibc = target("x86_64-unknown-linux-gnu");
        let outcome = must(
            resolve_for_target(&dir, &transport, &root, None, &glibc),
            "optional libc mismatch should still resolve",
        );
        let locked = match outcome.lockfile.packages.get("native@1.0.0") {
            Some(package) => package,
            None => panic!("optional libc package should stay locked"),
        };
        assert_eq!(locked.libc.as_deref(), Some(&["musl".to_owned()][..]));
        assert!(!locked.supports_target(&glibc));
        assert!(locked.supports_target(&target("x86_64-unknown-linux-musl")));
        assert_eq!(outcome.warnings.len(), 1, "{:?}", outcome.warnings);
        assert!(outcome.warnings[0].contains("libc"), "{}", outcome.warnings[0]);

        let required = root_with(&[("native", "1.0.0")], &[]);
        let error = match resolve_for_target(&dir, &transport, &required, None, &glibc) {
            Err(error) => error,
            Ok(_) => panic!("required libc mismatch should fail"),
        };
        assert!(matches!(error, DepError::UnsupportedPlatform { .. }), "{error}");
    }

    #[test]
    fn target_change_reuses_a_matching_lock_without_registry_calls() {
        let dir = temp_dir();
        let transport = fake_transport(vec![(
            "native",
            packument(
                "native",
                vec![version_with("native", "1.0.0", json!({"os": ["linux"]}))],
                &[],
            ),
        )]);
        let root = root_specs(&[("native", "1.0.0", true)], &[]);
        let windows = target("x86_64-pc-windows-msvc");
        let first = must(
            resolve_for_target(&dir, &transport, &root, None, &windows),
            "first resolution should succeed",
        );
        let calls = transport.request_count();
        let linux = target("x86_64-unknown-linux-gnu");
        let second = must(
            resolve_for_target(&dir, &transport, &root, Some(&first.lockfile), &linux),
            "lock reuse should succeed for another target",
        );
        assert_eq!(transport.request_count(), calls, "lock reuse must not hit the registry");
        assert_eq!(second.lockfile, first.lockfile);
        assert!(second.warnings.is_empty(), "{:?}", second.warnings);
        let locked = match second.lockfile.packages.get("native@1.0.0") {
            Some(package) => package,
            None => panic!("native should stay locked"),
        };
        assert!(locked.supports_target(&linux));
    }

    #[test]
    fn resolution_is_deterministic_across_runs() {
        let build_transport = || {
            fake_transport(vec![
                (
                    "a",
                    packument(
                        "a",
                        vec![version_with(
                            "a",
                            "1.0.0",
                            json!({
                                "dependencies": {"shared": "^1.0.0"},
                                "optionalDependencies": {"missing-opt": "^1.0.0"}
                            }),
                        )],
                        &[],
                    ),
                ),
                (
                    "b",
                    packument(
                        "b",
                        vec![version_with(
                            "b",
                            "1.0.0",
                            json!({"dependencies": {"shared": "^2.0.0"}}),
                        )],
                        &[],
                    ),
                ),
                (
                    "shared",
                    packument(
                        "shared",
                        vec![version("shared", "1.1.0"), version("shared", "2.0.0")],
                        &[],
                    ),
                ),
                (
                    "tool",
                    packument(
                        "tool",
                        vec![version_with(
                            "tool",
                            "1.0.0",
                            json!({"dependencies": {"shared": "^1.0.0"}}),
                        )],
                        &[("latest", "1.0.0")],
                    ),
                ),
            ])
        };
        let root = root_with(&[("a", "1.0.0"), ("b", "1.0.0")], &[("tool", "latest")]);
        let dir_one = temp_dir();
        let transport_one = build_transport();
        let first = must(
            resolve(&dir_one, &transport_one, &root, None),
            "first resolution should succeed",
        );
        let dir_two = temp_dir();
        let transport_two = build_transport();
        let second = must(
            resolve(&dir_two, &transport_two, &root, None),
            "second resolution should succeed",
        );
        assert_eq!(first, second);
        assert_eq!(first.lockfile.to_json_pretty(), second.lockfile.to_json_pretty());
        assert!(!first.warnings.is_empty());
    }
}
