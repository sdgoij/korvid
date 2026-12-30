//! Native asset selection, binary header validation and digests
//! (ADR 027, docs/native-packages.md).

use std::collections::BTreeMap;
use std::fs;

use deps::{Lockfile, Store, Target};
use korvid::{NativeAsset, NativeAssetKind, NativeTarget};

use crate::glob::Pattern;
use crate::manifest::{Manifest, NativeAdapterRef};
use crate::packages::{self, PackageError, VIRTUAL_ROOT};

/// A selected native asset together with the bytes that were digested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectNativeAsset {
    pub asset: NativeAsset,
    pub bytes: Vec<u8>,
}

/// Select and validate the native assets for every `[native.packages]` entry.
pub(crate) fn select_native_assets(
    manifest: &Manifest,
    lockfile: &Lockfile,
    store: &Store,
    target: &Target,
) -> Result<Vec<ProjectNativeAsset>, PackageError> {
    if manifest.native.packages.is_empty() {
        return Ok(Vec::new());
    }
    let native_target = native_target(target);
    let mut selected: BTreeMap<String, ProjectNativeAsset> = BTreeMap::new();
    for (name, config) in &manifest.native.packages {
        let adapter = config
            .adapter_ref()
            .map_err(|message| PackageError::InvalidNativeConfig {
                package: name.clone(),
                message,
            })?;
        let mut patterns: Vec<&str> = config.include.iter().map(String::as_str).collect();
        if let Some(NativeAdapterRef::Builtin(id)) = &adapter
            && let Some(builtin) = korvid::adapters::builtin(id)
        {
            patterns.extend(builtin.asset_patterns.iter().copied());
        }
        let compiled_patterns: Vec<Pattern> = patterns
            .iter()
            .map(|source| {
                Pattern::parse(source).map_err(|error| PackageError::InvalidNativeConfig {
                    package: name.clone(),
                    message: format!("invalid asset glob `{source}`: {error}"),
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        let locked_keys: Vec<String> = lockfile
            .packages
            .iter()
            .filter(|(_, package)| package.name == *name)
            .map(|(key, _)| key.clone())
            .collect();
        for key in locked_keys {
            let Some(locked) = lockfile.packages.get(&key) else {
                continue;
            };
            if locked.optional && !locked.supports_target(target) {
                continue;
            }
            let dir = store
                .package_dir(&key, &locked.integrity)
                .map_err(|error| PackageError::Store {
                    package: key.clone(),
                    message: error.to_string(),
                })?;
            if !dir.is_dir() {
                return Err(PackageError::MissingPackageForTarget {
                    package: key,
                    target: target.triple.clone(),
                });
            }
            let files = packages::collect_package_files(&dir, &key)?;
            let legacy_scripts = package_lifecycle_scripts(&dir);
            let prefix = format!("{VIRTUAL_ROOT}{key}/node_modules/{name}/");
            let mut package_selected: BTreeMap<String, ProjectNativeAsset> = BTreeMap::new();

            if config.node_api {
                if config.addons.is_empty() {
                    let mut matched = 0usize;
                    for relative in &files {
                        if !relative.to_ascii_lowercase().ends_with(".node") {
                            continue;
                        }
                        let bytes = read_package_file(&dir, relative)?;
                        match platform_check(&bytes, Some(NativeAssetKind::NodeAddon), target) {
                            Ok(_) => {
                                make_asset(
                                    &prefix,
                                    relative,
                                    &key,
                                    &bytes,
                                    &dir,
                                    NativeAssetKind::NodeAddon,
                                    Some(native_target.clone()),
                                    &mut package_selected,
                                )?;
                                matched += 1;
                            }
                            Err(AssetProblem::WrongTarget { .. }) => {}
                            Err(AssetProblem::Invalid(reason)) => {
                                return Err(PackageError::NativeAssetInvalid {
                                    package: key.clone(),
                                    path: format!("{prefix}{relative}"),
                                    message: reason,
                                });
                            }
                        }
                    }
                    if matched == 0 {
                        if let Some(scripts) = &legacy_scripts {
                            return Err(PackageError::LifecycleScriptRequired {
                                package: key,
                                scripts: scripts.clone(),
                            });
                        }
                        return Err(PackageError::NativeAddonMissingForTarget {
                            package: key,
                            target: target.triple.clone(),
                        });
                    }
                } else {
                    for addon in &config.addons {
                        if !files.contains(addon) {
                            return Err(PackageError::NativeAssetMissing {
                                package: key.clone(),
                                path: addon.clone(),
                            });
                        }
                        let bytes = read_package_file(&dir, addon)?;
                        match platform_check(&bytes, Some(NativeAssetKind::NodeAddon), target) {
                            Ok(_) => {
                                make_asset(
                                    &prefix,
                                    addon,
                                    &key,
                                    &bytes,
                                    &dir,
                                    NativeAssetKind::NodeAddon,
                                    Some(native_target.clone()),
                                    &mut package_selected,
                                )?;
                            }
                            Err(AssetProblem::WrongTarget { detected }) => {
                                return Err(PackageError::NativeAssetInvalid {
                                    package: key.clone(),
                                    path: format!("{prefix}{addon}"),
                                    message: format!("detected {detected}; expected target `{}`", target.triple),
                                });
                            }
                            Err(AssetProblem::Invalid(reason)) => {
                                return Err(PackageError::NativeAssetInvalid {
                                    package: key.clone(),
                                    path: format!("{prefix}{addon}"),
                                    message: reason,
                                });
                            }
                        }
                    }
                }
            }

            for pattern in &compiled_patterns {
                for relative in &files {
                    if !pattern.matches(relative) || package_selected.contains_key(relative) {
                        continue;
                    }
                    let bytes = read_package_file(&dir, relative)?;
                    let expected = if relative.to_ascii_lowercase().ends_with(".node") {
                        Some(NativeAssetKind::NodeAddon)
                    } else {
                        None
                    };
                    let kind = match platform_check(&bytes, expected, target) {
                        Ok(kind) => kind,
                        Err(AssetProblem::WrongTarget { detected }) => {
                            return Err(PackageError::NativeAssetInvalid {
                                package: key.clone(),
                                path: format!("{prefix}{relative}"),
                                message: format!("detected {detected}; expected target `{}`", target.triple),
                            });
                        }
                        Err(AssetProblem::Invalid(reason)) => {
                            return Err(PackageError::NativeAssetInvalid {
                                package: key.clone(),
                                path: format!("{prefix}{relative}"),
                                message: reason,
                            });
                        }
                    };
                    let asset_target = if kind == NativeAssetKind::Wasm || kind == NativeAssetKind::Data {
                        None
                    } else {
                        Some(native_target.clone())
                    };
                    make_asset(
                        &prefix,
                        relative,
                        &key,
                        &bytes,
                        &dir,
                        kind,
                        asset_target,
                        &mut package_selected,
                    )?;
                }
            }

            if package_selected.is_empty() && !compiled_patterns.is_empty() {
                if let Some(scripts) = &legacy_scripts {
                    return Err(PackageError::LifecycleScriptRequired {
                        package: key,
                        scripts: scripts.clone(),
                    });
                }
                let requirement = match &adapter {
                    Some(NativeAdapterRef::Builtin(id)) => format!("adapter `builtin:{id}` for `{key}`"),
                    Some(NativeAdapterRef::Module(path)) => format!("adapter `module:{path}` for `{key}`"),
                    None => format!("package `{key}`"),
                };
                return Err(PackageError::NativeAssetsMissingForTarget {
                    requirement,
                    target: target.triple.clone(),
                    patterns: patterns.join(", "),
                });
            }
            for (relative, asset) in package_selected {
                selected.insert(format!("{prefix}{relative}"), asset);
            }
        }
    }
    Ok(selected.into_values().collect())
}

fn package_lifecycle_scripts(dir: &std::path::Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("package.json")).ok()?;
    let package = deps::PackageJson::parse(&text).ok()?;
    let scripts = package.lifecycle_scripts();
    if scripts.is_empty() {
        None
    } else {
        Some(scripts.join(", "))
    }
}

#[allow(clippy::too_many_arguments)]
fn make_asset(
    prefix: &str,
    relative: &str,
    key: &str,
    bytes: &[u8],
    dir: &std::path::Path,
    kind: NativeAssetKind,
    target: Option<NativeTarget>,
    package_selected: &mut BTreeMap<String, ProjectNativeAsset>,
) -> Result<(), PackageError> {
    let virtual_path = format!("{prefix}{relative}");
    if !crate::paths::is_canonical_bundle_path(&virtual_path) {
        return Err(PackageError::InvalidVirtualPath {
            package: key.to_owned(),
            path: virtual_path,
        });
    }
    let mut fs_path = dir.to_path_buf();
    for segment in relative.split('/') {
        fs_path.push(segment);
    }
    let asset = NativeAsset {
        path: virtual_path,
        package: key.to_owned(),
        kind,
        target,
        digest: korvid::sha256_hex(bytes),
        source: Some(fs_path),
    };
    package_selected.insert(
        relative.to_owned(),
        ProjectNativeAsset {
            asset,
            bytes: bytes.to_vec(),
        },
    );
    Ok(())
}

/// Human-readable descriptions of the project's active `[native.packages]`
/// entries, for `check` diagnostics (docs/native-packages.md).
pub(crate) fn active_native_packages(manifest: &Manifest) -> Vec<String> {
    manifest
        .native
        .packages
        .iter()
        .map(|(name, config)| {
            let mode = match config.adapter_ref() {
                Ok(Some(NativeAdapterRef::Builtin(id))) => format!("adapter builtin:{id}"),
                Ok(Some(NativeAdapterRef::Module(path))) => format!("adapter module:{path}"),
                _ if config.node_api => "node_api".to_owned(),
                _ => "native".to_owned(),
            };
            format!("{name} ({mode})")
        })
        .collect()
}

/// The first `[native.packages]` entry that requires the Node-API bridge and
/// the baseline runner feature it needs (`napi8`).
pub(crate) fn required_napi(manifest: &Manifest) -> Option<(&str, u32)> {
    const BASELINE: u32 = 8;
    manifest
        .native
        .packages
        .iter()
        .find_map(|(name, config)| config.node_api.then_some((name.as_str(), BASELINE)))
}

fn read_package_file(dir: &std::path::Path, relative: &str) -> Result<Vec<u8>, PackageError> {
    let mut path = dir.to_path_buf();
    for segment in relative.split('/') {
        path.push(segment);
    }
    fs::read(&path).map_err(|source| PackageError::Read { path, source })
}

/// Convert the dependency target into the runtime descriptor target.
pub(crate) fn native_target(target: &Target) -> NativeTarget {
    NativeTarget {
        triple: target.triple.clone(),
        os: target.os.clone(),
        cpu: target.cpu.clone(),
        libc: target.libc.clone(),
    }
}

enum AssetProblem {
    WrongTarget { detected: String },
    Invalid(String),
}

/// Validate one candidate against `target` and return the asset kind.
///
/// `expected` is `Some(NodeAddon)` for explicit addon files and `.node` paths;
/// `None` infers the kind from the file contents (opaque data when the bytes
/// are not a recognized binary).
fn platform_check(
    bytes: &[u8],
    expected: Option<NativeAssetKind>,
    target: &Target,
) -> Result<NativeAssetKind, AssetProblem> {
    let info = inspect_binary(bytes);
    let expect_addon = expected == Some(NativeAssetKind::NodeAddon);
    let Some(info) = info else {
        if expect_addon {
            return Err(AssetProblem::Invalid(
                "not a recognized native binary (expected a PE DLL, ELF shared object or Mach-O binary)".to_owned(),
            ));
        }
        return Ok(NativeAssetKind::Data);
    };
    if expect_addon {
        if info.format == "WebAssembly" {
            return Err(AssetProblem::Invalid(
                "is a WebAssembly module, not a native addon".to_owned(),
            ));
        }
        if info.kind != Some(NativeAssetKind::DynamicLibrary) {
            return Err(AssetProblem::Invalid(format!(
                "detected {}; expected a loadable DLL or shared object addon",
                info.description
            )));
        }
    }
    if info.format == "WebAssembly" {
        return Ok(NativeAssetKind::Wasm);
    }
    if info.os != Some(target.os.as_str()) || !info.cpus.iter().any(|cpu| *cpu == target.cpu) {
        return Err(AssetProblem::WrongTarget {
            detected: info.description,
        });
    }
    Ok(info.kind.unwrap_or(NativeAssetKind::DynamicLibrary))
}

struct BinaryInfo {
    format: &'static str,
    os: Option<&'static str>,
    cpus: Vec<&'static str>,
    kind: Option<NativeAssetKind>,
    description: String,
}

fn inspect_binary(bytes: &[u8]) -> Option<BinaryInfo> {
    if bytes.len() >= 4 && bytes[0..4] == *b"\0asm" {
        return Some(BinaryInfo {
            format: "WebAssembly",
            os: None,
            cpus: Vec::new(),
            kind: Some(NativeAssetKind::Wasm),
            description: "WebAssembly module".to_owned(),
        });
    }
    if bytes.len() >= 2 && bytes[0..2] == *b"MZ" {
        return inspect_pe(bytes);
    }
    if bytes.len() >= 4 && bytes[0..4] == *b"\x7fELF" {
        return inspect_elf(bytes);
    }
    inspect_macho(bytes)
}

fn read_u16(bytes: &[u8], offset: usize, big_endian: bool) -> Option<u16> {
    let raw: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
    Some(if big_endian {
        u16::from_be_bytes(raw)
    } else {
        u16::from_le_bytes(raw)
    })
}

fn read_u32(bytes: &[u8], offset: usize, big_endian: bool) -> Option<u32> {
    let raw: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(if big_endian {
        u32::from_be_bytes(raw)
    } else {
        u32::from_le_bytes(raw)
    })
}

fn read_u64(bytes: &[u8], offset: usize, big_endian: bool) -> Option<u64> {
    let raw: [u8; 8] = bytes.get(offset..offset + 8)?.try_into().ok()?;
    Some(if big_endian {
        u64::from_be_bytes(raw)
    } else {
        u64::from_le_bytes(raw)
    })
}

fn pe_machine_cpu(machine: u16) -> Option<&'static str> {
    match machine {
        0x8664 => Some("x64"),
        0xaa64 => Some("arm64"),
        0x14c => Some("ia32"),
        0x1c0 | 0x1c4 => Some("arm"),
        _ => None,
    }
}

fn inspect_pe(bytes: &[u8]) -> Option<BinaryInfo> {
    let pe_offset = usize::try_from(read_u32(bytes, 0x3c, false)?).ok()?;
    if bytes.get(pe_offset..pe_offset + 4)? != b"PE\0\0" {
        return None;
    }
    let machine = read_u16(bytes, pe_offset + 4, false)?;
    let characteristics = read_u16(bytes, pe_offset + 22, false)?;
    let cpu = pe_machine_cpu(machine).unwrap_or("unknown");
    let is_dll = characteristics & 0x2000 != 0;
    let kind = if is_dll {
        NativeAssetKind::DynamicLibrary
    } else {
        NativeAssetKind::Executable
    };
    let flavour = if is_dll { "DLL" } else { "executable" };
    Some(BinaryInfo {
        format: "PE",
        os: Some("win32"),
        cpus: vec![cpu],
        kind: Some(kind),
        description: format!("PE {flavour} (machine 0x{machine:04x}, cpu {cpu})"),
    })
}

fn elf_machine_cpu(machine: u16) -> Option<&'static str> {
    match machine {
        62 => Some("x64"),
        183 => Some("arm64"),
        3 => Some("arm"),
        2 => Some("ia32"),
        243 => Some("riscv64"),
        _ => None,
    }
}

fn inspect_elf(bytes: &[u8]) -> Option<BinaryInfo> {
    if bytes.len() < 20 {
        return None;
    }
    let big_endian = match bytes[5] {
        1 => false,
        2 => true,
        _ => return None,
    };
    let class = match bytes[4] {
        1 => "ELF32",
        2 => "ELF64",
        _ => return None,
    };
    let e_type = read_u16(bytes, 16, big_endian)?;
    let e_machine = read_u16(bytes, 18, big_endian)?;
    let cpu = elf_machine_cpu(e_machine).unwrap_or("unknown");
    let (kind, flavour) = match e_type {
        3 => (Some(NativeAssetKind::DynamicLibrary), "shared object"),
        2 => (Some(NativeAssetKind::Executable), "executable"),
        _ => (None, "relocatable/other"),
    };
    Some(BinaryInfo {
        format: "ELF",
        os: Some("linux"),
        cpus: vec![cpu],
        kind,
        description: format!("{class} {flavour} (machine {e_machine}, cpu {cpu})"),
    })
}

fn macho_cpu(cputype: u32) -> Option<&'static str> {
    match cputype {
        0x0100_0007 => Some("x64"),
        0x0100_000c => Some("arm64"),
        7 => Some("ia32"),
        12 => Some("arm"),
        _ => None,
    }
}

fn macho_file_kind(filetype: u32) -> NativeAssetKind {
    match filetype {
        2 => NativeAssetKind::Executable,
        _ => NativeAssetKind::DynamicLibrary,
    }
}

fn inspect_macho(bytes: &[u8]) -> Option<BinaryInfo> {
    if bytes.len() < 16 {
        return None;
    }
    let magic_be = read_u32(bytes, 0, true)?;
    if magic_be == 0xcafe_babe || magic_be == 0xcafe_babf {
        let fat64 = magic_be == 0xcafe_babf;
        let count = read_u32(bytes, 4, true)? as usize;
        let entry_size = if fat64 { 32 } else { 20 };
        let mut cpus = Vec::new();
        let mut kind = None;
        for index in 0..count {
            let Some(base) = index.checked_mul(entry_size).and_then(|offset| offset.checked_add(8)) else {
                break;
            };
            if base.checked_add(entry_size)? > bytes.len() {
                break;
            }
            let cputype = read_u32(bytes, base, true)?;
            let (offset, size) = if fat64 {
                (
                    usize::try_from(read_u64(bytes, base + 8, true)?).ok()?,
                    usize::try_from(read_u64(bytes, base + 16, true)?).ok()?,
                )
            } else {
                (
                    usize::try_from(read_u32(bytes, base + 8, true)?).ok()?,
                    usize::try_from(read_u32(bytes, base + 12, true)?).ok()?,
                )
            };
            let Some(end) = offset.checked_add(size) else {
                continue;
            };
            let Some(slice) = bytes.get(offset..end) else {
                continue;
            };
            let Some((slice_cpu, filetype)) = macho_thin_header(slice) else {
                continue;
            };
            if slice_cpu != cputype {
                continue;
            }
            cpus.push(macho_cpu(cputype).unwrap_or("unknown"));
            if kind.is_none() {
                kind = Some(macho_file_kind(filetype));
            }
        }
        if cpus.is_empty() {
            return None;
        }
        return Some(BinaryInfo {
            format: "Mach-O",
            os: Some("darwin"),
            description: format!("Mach-O fat [{}]", cpus.join(", ")),
            cpus,
            kind: Some(kind.unwrap_or(NativeAssetKind::DynamicLibrary)),
        });
    }
    let (cputype, filetype) = macho_thin_header(bytes)?;
    let cpu = macho_cpu(cputype).unwrap_or("unknown");
    let kind = macho_file_kind(filetype);
    Some(BinaryInfo {
        format: "Mach-O",
        os: Some("darwin"),
        cpus: vec![cpu],
        kind: Some(kind),
        description: format!("Mach-O (cpu {cpu})"),
    })
}

fn macho_thin_header(slice: &[u8]) -> Option<(u32, u32)> {
    let magic_be = read_u32(slice, 0, true)?;
    let (big_endian, filetype_offset) = match magic_be {
        0xfeed_face | 0xfeed_facf => (true, 12usize),
        0xcefa_edfe | 0xcffa_edfe => (false, 12usize),
        _ => return None,
    };
    let cputype = read_u32(slice, 4, big_endian)?;
    let filetype = read_u32(slice, filetype_offset, big_endian)?;
    Some((cputype, filetype))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use deps::{LockRoot, LockedPackage, Lockfile, Store};
    use std::collections::BTreeMap;

    fn manifest(text: &str) -> Manifest {
        let manifest = match Manifest::parse(text) {
            Ok(manifest) => manifest,
            Err(error) => panic!("parse manifest: {error}"),
        };
        if let Err(error) = manifest.validate() {
            panic!("validate manifest: {error}");
        }
        manifest
    }

    fn lockfile(name: &str, version: &str) -> Lockfile {
        let key = format!("{name}@{version}");
        let package = LockedPackage {
            name: name.to_owned(),
            version: version.to_owned(),
            resolved: format!("https://registry.npmjs.org/{name}/-/{name}-{version}.tgz"),
            integrity: deps::sri_sha512(key.as_bytes()),
            dependencies: BTreeMap::new(),
            dev: false,
            optional: false,
            os: None,
            cpu: None,
            libc: None,
        };
        Lockfile {
            lockfile_version: deps::LOCKFILE_VERSION,
            root: LockRoot {
                dependencies: BTreeMap::from([(name.to_owned(), format!("^{version}"))]),
                dev_dependencies: BTreeMap::new(),
            },
            packages: BTreeMap::from([(key, package)]),
        }
    }

    fn write_package(store: &Store, name: &str, version: &str, files: &[(&str, &[u8])]) {
        let key = format!("{name}@{version}");
        let integrity = deps::sri_sha512(key.as_bytes());
        let dir = match store.package_dir(&key, &integrity) {
            Ok(dir) => dir,
            Err(error) => panic!("package dir: {error}"),
        };
        for (relative, bytes) in files {
            let target = dir.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).unwrap_or_else(|error| panic!("create dir: {error}"));
            }
            fs::write(&target, bytes).unwrap_or_else(|error| panic!("write {relative}: {error}"));
        }
    }

    fn temp_store() -> (tempfile::TempDir, Store) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let store = Store::open(dir.path().join("cache"));
        (dir, store)
    }

    fn write_root(root: &std::path::Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| panic!("create {}: {error}", parent.display()));
        }
        fs::write(&path, bytes).unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    }

    fn target(triple: &str) -> Target {
        match Target::parse(triple) {
            Ok(target) => target,
            Err(error) => panic!("target `{triple}`: {error}"),
        }
    }

    fn pe(machine: u16, dll: bool) -> Vec<u8> {
        let mut bytes = vec![0u8; 0x80];
        bytes[0..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        bytes[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
        let characteristics: u16 = if dll { 0x2000 } else { 0x0002 };
        bytes[0x40 + 22..0x40 + 24].copy_from_slice(&characteristics.to_le_bytes());
        bytes
    }

    fn write_u16(bytes: &mut [u8], offset: usize, value: u16, big_endian: bool) {
        let raw = if big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        };
        bytes[offset..offset + 2].copy_from_slice(&raw);
    }

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32, big_endian: bool) {
        let raw = if big_endian {
            value.to_be_bytes()
        } else {
            value.to_le_bytes()
        };
        bytes[offset..offset + 4].copy_from_slice(&raw);
    }

    fn elf(class: u8, big_endian: bool, e_type: u16, machine: u16) -> Vec<u8> {
        let mut bytes = vec![0u8; 64];
        bytes[0..4].copy_from_slice(b"\x7fELF");
        bytes[4] = class;
        bytes[5] = if big_endian { 2 } else { 1 };
        write_u16(&mut bytes, 16, e_type, big_endian);
        write_u16(&mut bytes, 18, machine, big_endian);
        bytes
    }

    fn macho_thin(cputype: u32, filetype: u32) -> Vec<u8> {
        let mut bytes = vec![0u8; 32];
        bytes[0..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        write_u32(&mut bytes, 4, cputype, false);
        write_u32(&mut bytes, 12, filetype, false);
        bytes
    }

    fn macho_fat(slices: &[(u32, u32)]) -> Vec<u8> {
        let mut bytes = vec![0u8; 0xc0];
        write_u32(&mut bytes, 0, 0xcafe_babe, true);
        write_u32(&mut bytes, 4, slices.len() as u32, true);
        for (index, (cputype, filetype)) in slices.iter().enumerate() {
            let entry = 8 + index * 20;
            let offset = 0x40 + index * 0x40;
            write_u32(&mut bytes, entry, *cputype, true);
            write_u32(&mut bytes, entry + 8, offset as u32, true);
            write_u32(&mut bytes, entry + 12, 32, true);
            let slice = macho_thin(*cputype, *filetype);
            bytes[offset..offset + slice.len()].copy_from_slice(&slice);
        }
        bytes
    }

    #[test]
    fn project_loading_and_check_follow_the_requested_target() -> Result<(), String> {
        use crate::check;
        use crate::project::Project;

        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        let (_cache, store) = temp_store();
        let windows_addon = pe(0x8664, true);
        let linux_addon = elf(2, false, 3, 62);
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                ("index.js", b"module.exports = {};\n"),
                ("build/Release/win.node", &windows_addon),
                ("build/Release/linux.node", &linux_addon),
            ],
        );
        write_root(
            root,
            "korvid.toml",
            b"[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n[dependencies]\naddon-pkg = \"^1.0.0\"\n[native.packages.addon-pkg]\nnode_api = true\n",
        );
        write_root(
            root,
            "src/main.js",
            b"import addon from \"addon-pkg\";\nexport default function main() { return addon; }\n",
        );
        write_root(
            root,
            "korvid.lock",
            lockfile("addon-pkg", "1.0.0").to_json_pretty().as_bytes(),
        );

        let linux = target("x86_64-unknown-linux-gnu");
        let windows = target("x86_64-pc-windows-msvc");
        for (build_target, expected_suffix) in [(&linux, "linux.node"), (&windows, "win.node")] {
            let project = Project::load_with_store_target(root, &store, ts::NodeEnv::Production, build_target)
                .map_err(|error| format!("load for {}: {error}", build_target.triple))?;
            assert_eq!(project.native_assets.len(), 1, "{:?}", project.native_assets);
            assert!(project.native_assets[0].asset.path.ends_with(expected_suffix));
            assert_eq!(
                project.native_assets[0]
                    .asset
                    .target
                    .as_ref()
                    .map(|target| target.triple.as_str()),
                Some(build_target.triple.as_str())
            );
            let report = check::check_with_store_target(root, &store, build_target)
                .map_err(|error| format!("check for {}: {error}", build_target.triple))?;
            assert!(report.payload_len > 0);
            assert_eq!(report.native_assets, 1);
            assert_eq!(report.native_bytes, project.native_assets[0].bytes.len());
            assert_eq!(report.native_packages, vec!["addon-pkg (node_api)".to_owned()]);
        }

        let missing = target("aarch64-apple-darwin");
        let error = match Project::load_with_store_target(root, &store, ts::NodeEnv::Production, &missing) {
            Ok(_) => panic!("a macOS target has no matching addon"),
            Err(error) => error,
        };
        assert!(
            matches!(
                error,
                crate::project::ProjectError::Packages(PackageError::NativeAddonMissingForTarget { .. })
            ),
            "unexpected error: {error}"
        );
        Ok(())
    }

    #[test]
    fn project_loading_rejects_reached_packages_that_exclude_the_target() -> Result<(), String> {
        use crate::project::Project;

        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        let (_cache, store) = temp_store();
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"addon-pkg","version":"1.0.0","main":"index.js"}"#,
                ),
                ("index.js", b"module.exports = 1;\n"),
            ],
        );
        write_root(
            root,
            "korvid.toml",
            b"[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n[dependencies]\naddon-pkg = \"^1.0.0\"\n",
        );
        write_root(
            root,
            "src/main.js",
            b"import addon from \"addon-pkg\";\nexport default function main() { return addon; }\n",
        );
        let mut lock = lockfile("addon-pkg", "1.0.0");
        if let Some(package) = lock.packages.get_mut("addon-pkg@1.0.0") {
            package.os = Some(vec!["win32".to_owned()]);
        }
        write_root(root, "korvid.lock", lock.to_json_pretty().as_bytes());

        let linux = target("x86_64-unknown-linux-gnu");
        let error = match Project::load_with_store_target(root, &store, ts::NodeEnv::Production, &linux) {
            Ok(_) => panic!("a Windows-only package must not be selected for Linux"),
            Err(error) => error,
        };
        match &error {
            crate::project::ProjectError::Packages(PackageError::UnsupportedPlatform { package, target, .. }) => {
                assert_eq!(package, "addon-pkg@1.0.0");
                assert_eq!(target, "x86_64-unknown-linux-gnu");
            }
            other => panic!("unexpected error: {other}"),
        }
        Ok(())
    }

    #[test]
    fn lifecycle_scripts_are_named_when_a_missing_addon_was_never_built() -> Result<(), String> {
        let (_dir, store) = temp_store();
        let lockfile = lockfile("script-pkg", "1.0.0");
        write_package(
            &store,
            "script-pkg",
            "1.0.0",
            &[(
                "package.json",
                br#"{"name":"script-pkg","version":"1.0.0","scripts":{"install":"node-gyp rebuild","postinstall":"echo done"}}"#,
            )],
        );
        let manifest = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\nscript-pkg = \"1.0.0\"\n[native.packages.script-pkg]\nnode_api = true\n",
        );
        let windows = target("x86_64-pc-windows-msvc");
        let error = match select_native_assets(&manifest, &lockfile, &store, &windows) {
            Ok(_) => panic!("a script-built package with no prebuilt addon must fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::LifecycleScriptRequired { package, scripts } => {
                assert_eq!(package, "script-pkg@1.0.0");
                assert_eq!(scripts, "install, postinstall");
            }
            other => panic!("unexpected error variant: {other}"),
        }
        let message = error.to_string();
        assert!(message.contains("install, postinstall"), "{message}");
        assert!(message.contains("does not run package scripts"), "{message}");

        let addon = pe(0x8664, true);
        write_package(
            &store,
            "script-pkg",
            "1.0.0",
            &[
                (
                    "package.json",
                    br#"{"name":"script-pkg","version":"1.0.0","scripts":{"install":"node-gyp-build"}}"#,
                ),
                ("prebuilds/win32-x64/addon.node", &addon),
            ],
        );
        let assets = select_native_assets(&manifest, &lockfile, &store, &windows)
            .map_err(|error| format!("a package with a prebuilt addon must still load: {error}"))?;
        assert_eq!(assets.len(), 1);
        assert!(assets[0].asset.path.ends_with("addon.node"));
        Ok(())
    }

    #[test]
    fn selects_a_matching_addon_with_digest_and_target() {
        let (_dir, store) = temp_store();
        let manifest = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\naddon-pkg = \"1.0.0\"\n[native.packages.addon-pkg]\nnode_api = true\n",
        );
        let lockfile = lockfile("addon-pkg", "1.0.0");
        let addon = pe(0x8664, true);
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                ("package.json", br#"{"name":"addon-pkg","version":"1.0.0"}"#),
                ("build/Release/addon.node", &addon),
            ],
        );
        let windows = target("x86_64-pc-windows-msvc");
        let assets = match select_native_assets(&manifest, &lockfile, &store, &windows) {
            Ok(assets) => assets,
            Err(error) => panic!("select assets: {error}"),
        };
        assert_eq!(assets.len(), 1);
        let selected = &assets[0];
        assert_eq!(
            selected.asset.path,
            "node_modules/.korvid/addon-pkg@1.0.0/node_modules/addon-pkg/build/Release/addon.node"
        );
        assert_eq!(selected.asset.package, "addon-pkg@1.0.0");
        assert_eq!(selected.asset.kind, NativeAssetKind::NodeAddon);
        assert_eq!(
            selected.asset.target.as_ref().map(|target| target.triple.as_str()),
            Some("x86_64-pc-windows-msvc")
        );
        assert_eq!(selected.asset.digest, korvid::sha256_hex(&addon));
        assert_eq!(selected.bytes, addon);
        assert!(
            selected.asset.source.as_ref().is_some_and(|path| path.is_file()),
            "source path should point at the extracted file"
        );
    }

    #[test]
    fn wrong_architecture_addons_are_skipped_or_rejected_depending_on_mode() {
        let (_dir, store) = temp_store();
        let lockfile = lockfile("addon-pkg", "1.0.0");
        let arm = pe(0xaa64, true);
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                ("package.json", br#"{"name":"addon-pkg","version":"1.0.0"}"#),
                ("build/addon.node", &arm),
            ],
        );
        let windows = target("x86_64-pc-windows-msvc");

        let auto = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\naddon-pkg = \"1.0.0\"\n[native.packages.addon-pkg]\nnode_api = true\n",
        );
        let error = match select_native_assets(&auto, &lockfile, &store, &windows) {
            Ok(_) => panic!("auto scan with no matching addon should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativeAddonMissingForTarget { package, target } => {
                assert_eq!(package, "addon-pkg@1.0.0");
                assert_eq!(target, "x86_64-pc-windows-msvc");
            }
            other => panic!("unexpected error variant: {other}"),
        }

        let explicit = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\naddon-pkg = \"1.0.0\"\n[native.packages.addon-pkg]\nnode_api = true\naddons = [\"build/addon.node\"]\n",
        );
        let error = match select_native_assets(&explicit, &lockfile, &store, &windows) {
            Ok(_) => panic!("mismatched explicit addon should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativeAssetInvalid { package, path, message } => {
                assert_eq!(package, "addon-pkg@1.0.0");
                assert!(path.ends_with("build/addon.node"), "{path}");
                assert!(message.contains("PE"), "{message}");
                assert!(message.contains("x86_64-pc-windows-msvc"), "{message}");
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn pe_executable_listed_as_an_addon_is_rejected() {
        let (_dir, store) = temp_store();
        let manifest = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\naddon-pkg = \"1.0.0\"\n[native.packages.addon-pkg]\nnode_api = true\naddons = [\"addon.node\"]\n",
        );
        let lockfile = lockfile("addon-pkg", "1.0.0");
        let executable = pe(0x8664, false);
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[
                ("package.json", br#"{"name":"addon-pkg","version":"1.0.0"}"#),
                ("addon.node", &executable),
            ],
        );
        let windows = target("x86_64-pc-windows-msvc");
        let error = match select_native_assets(&manifest, &lockfile, &store, &windows) {
            Ok(_) => panic!("an executable is not a loadable addon"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativeAssetInvalid { message, .. } => {
                assert!(
                    message.contains("expected a loadable DLL or shared object addon"),
                    "{message}"
                );
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn include_globs_select_data_wasm_and_validated_libraries() {
        let (_dir, store) = temp_store();
        let manifest = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\nlib-pkg = \"1.0.0\"\n[native.packages.lib-pkg]\ninclude = [\"data/**\", \"lib/**\"]\n",
        );
        let lockfile = lockfile("lib-pkg", "1.0.0");
        let wasm = b"\0asm\x01\0\0\0".to_vec();
        let shared = elf(2, false, 3, 62);
        write_package(
            &store,
            "lib-pkg",
            "1.0.0",
            &[
                ("package.json", br#"{"name":"lib-pkg","version":"1.0.0"}"#),
                ("data/readme.txt", b"hello"),
                ("data/mod.wasm", &wasm),
                ("lib/native.so", &shared),
            ],
        );
        let linux = target("x86_64-unknown-linux-gnu");
        let assets = match select_native_assets(&manifest, &lockfile, &store, &linux) {
            Ok(assets) => assets,
            Err(error) => panic!("select assets: {error}"),
        };
        assert_eq!(assets.len(), 3, "{assets:?}");
        let by_suffix = |suffix: &str| {
            assets
                .iter()
                .find(|entry| entry.asset.path.ends_with(suffix))
                .unwrap_or_else(|| panic!("missing asset ending in {suffix}"))
        };
        let data = by_suffix("data/readme.txt");
        assert_eq!(data.asset.kind, NativeAssetKind::Data);
        assert!(data.asset.target.is_none());
        let wasm_asset = by_suffix("data/mod.wasm");
        assert_eq!(wasm_asset.asset.kind, NativeAssetKind::Wasm);
        assert!(wasm_asset.asset.target.is_none());
        let library = by_suffix("lib/native.so");
        assert_eq!(library.asset.kind, NativeAssetKind::DynamicLibrary);
        assert_eq!(
            library.asset.target.as_ref().map(|target| target.triple.as_str()),
            Some("x86_64-unknown-linux-gnu")
        );

        let windows = target("x86_64-pc-windows-msvc");
        let error = match select_native_assets(&manifest, &lockfile, &store, &windows) {
            Ok(_) => panic!("a Linux shared library must not enter a Windows bundle"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativeAssetInvalid { message, .. } => {
                assert!(message.contains("ELF"), "{message}");
                assert!(message.contains("x86_64-pc-windows-msvc"), "{message}");
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn missing_declared_adapter_assets_are_reported_for_the_target() {
        let (_dir, store) = temp_store();
        let manifest = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\naddon-pkg = \"1.0.0\"\n[native.packages.addon-pkg]\nadapter = \"module:src/adapter.js\"\ninclude = [\"native/**\"]\n",
        );
        let lockfile = lockfile("addon-pkg", "1.0.0");
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[("package.json", br#"{"name":"addon-pkg","version":"1.0.0"}"#)],
        );
        let linux = target("x86_64-unknown-linux-gnu");
        let error = match select_native_assets(&manifest, &lockfile, &store, &linux) {
            Ok(_) => panic!("an adapter with no matching assets should fail for the target"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("adapter `module:src/adapter.js`"), "{text}");
        assert!(text.contains("addon-pkg@1.0.0"), "{text}");
        assert!(text.contains("native/**"), "{text}");
        assert!(text.contains("x86_64-unknown-linux-gnu"), "{text}");
        assert!(
            text.contains("korvid install --target x86_64-unknown-linux-gnu"),
            "{text}"
        );
    }

    #[test]
    fn missing_explicit_addon_is_named() {
        let (_dir, store) = temp_store();
        let manifest = manifest(
            "[package]\nname = \"demo\"\n[dependencies]\naddon-pkg = \"1.0.0\"\n[native.packages.addon-pkg]\nnode_api = true\naddons = [\"missing.node\"]\n",
        );
        let lockfile = lockfile("addon-pkg", "1.0.0");
        write_package(
            &store,
            "addon-pkg",
            "1.0.0",
            &[("package.json", br#"{"name":"addon-pkg","version":"1.0.0"}"#)],
        );
        let windows = target("x86_64-pc-windows-msvc");
        let error = match select_native_assets(&manifest, &lockfile, &store, &windows) {
            Ok(_) => panic!("missing addon should fail"),
            Err(error) => error,
        };
        match &error {
            PackageError::NativeAssetMissing { package, path } => {
                assert_eq!(package, "addon-pkg@1.0.0");
                assert_eq!(path, "missing.node");
            }
            other => panic!("unexpected error variant: {other}"),
        }
    }

    #[test]
    fn binary_inspection_recognizes_formats_and_architectures() {
        let windows_dll = inspect_binary(&pe(0x8664, true)).unwrap_or_else(|| panic!("PE should be detected"));
        assert_eq!(windows_dll.format, "PE");
        assert_eq!(windows_dll.os, Some("win32"));
        assert_eq!(windows_dll.cpus, ["x64"]);
        assert_eq!(windows_dll.kind, Some(NativeAssetKind::DynamicLibrary));
        assert!(windows_dll.description.contains("DLL"), "{}", windows_dll.description);

        let windows_exe = inspect_binary(&pe(0xaa64, false)).unwrap_or_else(|| panic!("PE should be detected"));
        assert_eq!(windows_exe.cpus, ["arm64"]);
        assert_eq!(windows_exe.kind, Some(NativeAssetKind::Executable));
        assert!(
            windows_exe.description.contains("executable"),
            "{}",
            windows_exe.description
        );

        let elf_arm = inspect_binary(&elf(2, false, 3, 183)).unwrap_or_else(|| panic!("ELF should be detected"));
        assert_eq!(elf_arm.format, "ELF");
        assert_eq!(elf_arm.os, Some("linux"));
        assert_eq!(elf_arm.cpus, ["arm64"]);
        assert_eq!(elf_arm.kind, Some(NativeAssetKind::DynamicLibrary));
        assert!(elf_arm.description.contains("ELF64"), "{}", elf_arm.description);

        let macho = inspect_binary(&macho_thin(0x0100_000c, 6)).unwrap_or_else(|| panic!("Mach-O should be detected"));
        assert_eq!(macho.format, "Mach-O");
        assert_eq!(macho.os, Some("darwin"));
        assert_eq!(macho.cpus, ["arm64"]);
        assert_eq!(macho.kind, Some(NativeAssetKind::DynamicLibrary));

        let fat = inspect_binary(&macho_fat(&[(0x0100_0007, 2), (0x0100_000c, 2)]))
            .unwrap_or_else(|| panic!("fat Mach-O should be detected"));
        assert_eq!(fat.cpus, ["x64", "arm64"]);
        assert_eq!(fat.kind, Some(NativeAssetKind::Executable));
        assert!(fat.description.contains("fat"), "{}", fat.description);

        let mut truncated = macho_fat(&[(0x0100_0007, 2), (0x0100_000c, 2)]);
        truncated.truncate(0x90);
        let fat = inspect_binary(&truncated).unwrap_or_else(|| panic!("one intact slice is enough"));
        assert_eq!(fat.cpus, ["x64"], "a missing slice must not be accepted");
        assert!(inspect_binary(&macho_fat(&[(0x0100_000c, 2)])[..0x40]).is_none());

        let wasm = inspect_binary(b"\0asm\x01\0\0\0").unwrap_or_else(|| panic!("wasm should be detected"));
        assert_eq!(wasm.format, "WebAssembly");
        assert_eq!(wasm.kind, Some(NativeAssetKind::Wasm));
        assert!(inspect_binary(b"not a binary").is_none());
    }
}
