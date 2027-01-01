//! Snapshot format v1 encoding (ADR 007): the payload, the 64-byte footer and
//! the `[runner][payload][footer]` artifact.
//!
//! The runtime decoder lives in `korvid::snapshot`; both sides implement the
//! layout from the ADR independently and the conformance tests round-trip the
//! CLI's bytes through the runner's decoder.

use serde::Serialize;
use thiserror::Error;

use crate::manifest::{FsSetting, NetSetting, ProcessSetting, StorageSetting};
use crate::project::{FileEntry, FileKind, Project};

pub const FOOTER_LEN: usize = 64;
pub const FORMAT_VERSION: u32 = 1;
/// The current payload format version; v2 adds the native-asset table.
pub const PAYLOAD_FORMAT_VERSION: u32 = 2;
pub const PAYLOAD_MAGIC: &[u8; 16] = b"KORVID-PAYLOAD\0\0";
pub const FOOTER_MAGIC: &[u8; 16] = b"KORVID-SNAP\0\0\0\0\0";
/// The JS bindings API version declared in `types/korvid.d.ts`.
pub const API_VERSION: (u16, u16) = (0, 1);
/// The CLI and `korvid` crate version recorded in the manifest.
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The pinned Slag revision recorded in the manifest for diagnostics (ADR 009).
pub const SLAG_REV: &str = "e416d9cbed5cf121ff35a879d7c4ef6480d0a6d8";

const HEADER_LEN: usize = 16 + 4 + 4 + 4 + 4 + 4;

#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("too many files for a snapshot: {0} (the table stores a u32)")]
    TooManyFiles(usize),
    #[error("snapshot path `{path}` is too long ({len} bytes; the table stores a u32)")]
    PathTooLong { path: String, len: usize },
    #[error("snapshot path `{path}` is not a canonical project-relative path")]
    InvalidPath { path: String },
    #[error("the snapshot payload is too large")]
    TooLarge,
    #[error("the compiled program snapshot is empty")]
    EmptyProgram,
    #[error("cannot serialize the snapshot manifest: {0}")]
    Manifest(String),
    #[error("cannot transpile `{path}` for the snapshot: {message}")]
    Transpile { path: String, message: String },
    #[error("invalid native asset `{path}`: {message}")]
    InvalidNativeAsset { path: String, message: String },
}

#[derive(Serialize)]
struct ManifestJson<'a> {
    name: &'a str,
    version: &'a str,
    entry: &'a str,
    capabilities: CapabilitiesJson<'a>,
    build: BuildJson<'a>,
}

#[derive(Serialize)]
struct CapabilitiesJson<'a> {
    fs: FsJson<'a>,
    storage: FsJson<'a>,
    net: NetJson<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    net_listen: Option<NetJson<'a>>,
    process: NetJson<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum FsJson<'a> {
    Bool(bool),
    Root(&'a str),
}

#[derive(Serialize)]
#[serde(untagged)]
enum NetJson<'a> {
    Bool(bool),
    Patterns(&'a [String]),
}

#[derive(Serialize)]
struct BuildJson<'a> {
    cli: &'a str,
    slag_rev: &'a str,
    target: &'a str,
}

fn align8(value: usize) -> Option<usize> {
    value.checked_add(7).map(|rounded| rounded & !7)
}

/// FNV-1a 64-bit, as named by ADR 007.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Encode the payload: header, manifest JSON, sorted file table, 8-byte aligned
/// file bytes and, for a compiled build, the Slag program snapshot (ADR 017).
/// A compiled payload omits the project's JavaScript source files from the
/// table; a source payload (dev/test) carries all files and no program.
pub fn encode_payload(project: &Project, target: &str, program: Option<&[u8]>) -> Result<Vec<u8>, SnapshotError> {
    let program = match program {
        Some([]) => return Err(SnapshotError::EmptyProgram),
        Some(bytes) => Some(bytes),
        None => None,
    };
    // A source payload carries module bytes; TypeScript is stored as its
    // transpiled JavaScript under the original key (ADR 025). Compiled builds
    // drop JS modules and carry only the program snapshot.
    let node_env = project.node_env;
    let transpiled_project;
    let project = if program.is_none()
        && project
            .files
            .iter()
            .any(|file| file.kind == FileKind::Js && ts::is_ts_path(&file.path))
    {
        let mut clone = project.clone();
        for file in &mut clone.files {
            if file.kind != FileKind::Js || !ts::is_ts_path(&file.path) {
                continue;
            }
            let loaded = crate::module::load(&file.path, &file.bytes, false, node_env, &|_| true).map_err(|error| {
                let message = match error {
                    crate::module::SourceError::Utf8(message) => message,
                    crate::module::SourceError::Ts(error) => {
                        format!("{}:{}: {}", error.line, error.column, error.message)
                    }
                };
                SnapshotError::Transpile {
                    path: file.path.clone(),
                    message,
                }
            })?;
            file.bytes = loaded.code.into_owned().into_bytes();
        }
        transpiled_project = clone;
        &transpiled_project
    } else {
        project
    };
    let program_len = program.map_or(Ok(0u32), |bytes| {
        u32::try_from(bytes.len()).map_err(|_| SnapshotError::TooLarge)
    })?;
    let manifest = ManifestJson {
        name: &project.manifest.package.name,
        version: &project.manifest.package.version,
        entry: &project.manifest.package.entry,
        capabilities: CapabilitiesJson {
            fs: match &project.manifest.capabilities.fs {
                FsSetting::Full => FsJson::Bool(true),
                FsSetting::Disabled => FsJson::Bool(false),
                FsSetting::Rooted(root) => FsJson::Root(root),
            },
            storage: match &project.manifest.capabilities.storage {
                StorageSetting::Disabled => FsJson::Bool(false),
                StorageSetting::Enabled => FsJson::Bool(true),
                StorageSetting::Rooted(root) => FsJson::Root(root),
            },
            net: match &project.manifest.capabilities.net {
                NetSetting::Disabled => NetJson::Bool(false),
                NetSetting::Unrestricted => NetJson::Bool(true),
                NetSetting::AllowList(patterns) => NetJson::Patterns(patterns),
            },
            net_listen: project
                .manifest
                .capabilities
                .net_listen
                .as_ref()
                .map(|setting| match setting {
                    NetSetting::Disabled => NetJson::Bool(false),
                    NetSetting::Unrestricted => NetJson::Bool(true),
                    NetSetting::AllowList(patterns) => NetJson::Patterns(patterns),
                }),
            process: match &project.manifest.capabilities.process {
                ProcessSetting::Disabled => NetJson::Bool(false),
                ProcessSetting::Unrestricted => NetJson::Bool(true),
                ProcessSetting::AllowList(patterns) => NetJson::Patterns(patterns),
            },
        },
        build: BuildJson {
            cli: CLI_VERSION,
            slag_rev: SLAG_REV,
            target,
        },
    };
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|error| SnapshotError::Manifest(error.to_string()))?;

    let compiled = program.is_some();
    let mut files: Vec<&FileEntry> = project
        .files
        .iter()
        .filter(|file| !(compiled && file.kind == FileKind::Js))
        .collect();
    files.sort_by(|left, right| left.path.as_bytes().cmp(right.path.as_bytes()));
    let file_count = u32::try_from(files.len()).map_err(|_| SnapshotError::TooManyFiles(files.len()))?;
    let manifest_len = u32::try_from(manifest_bytes.len()).map_err(|_| SnapshotError::TooLarge)?;

    let mut native_assets: Vec<&crate::native::ProjectNativeAsset> = project.native_assets.iter().collect();
    native_assets.sort_by(|left, right| left.asset.path.as_bytes().cmp(right.asset.path.as_bytes()));
    for (index, native) in native_assets.iter().enumerate() {
        if index > 0
            && let Some(previous) = native_assets.get(index - 1)
            && previous.asset.path.as_str() >= native.asset.path.as_str()
        {
            return Err(SnapshotError::InvalidNativeAsset {
                path: native.asset.path.clone(),
                message: "native asset paths must be unique and sorted".to_owned(),
            });
        }
        if !native.asset.digest_is_well_formed() {
            return Err(SnapshotError::InvalidNativeAsset {
                path: native.asset.path.clone(),
                message: "digest is not a lowercase SHA-256 hex string".to_owned(),
            });
        }
        if let Some(asset_target) = &native.asset.target
            && asset_target.triple != target
        {
            return Err(SnapshotError::InvalidNativeAsset {
                path: native.asset.path.clone(),
                message: format!(
                    "asset targets `{}` but the snapshot is for `{target}`",
                    asset_target.triple
                ),
            });
        }
    }
    let native_count = u32::try_from(native_assets.len()).map_err(|_| SnapshotError::TooLarge)?;

    let mut table_len = 0usize;
    for file in &files {
        if file.bytes.len() > usize::MAX / 2 {
            return Err(SnapshotError::TooLarge);
        }
        let path_len = u32::try_from(file.path.len()).map_err(|_| SnapshotError::PathTooLong {
            path: file.path.clone(),
            len: file.path.len(),
        })?;
        table_len = table_len
            .checked_add(4 + path_len as usize + 20)
            .ok_or(SnapshotError::TooLarge)?;
    }
    for native in &native_assets {
        let asset = &native.asset;
        if native.bytes.len() > usize::MAX / 2 {
            return Err(SnapshotError::TooLarge);
        }
        let path_len = u32::try_from(asset.path.len()).map_err(|_| SnapshotError::PathTooLong {
            path: asset.path.clone(),
            len: asset.path.len(),
        })?;
        let package_len = u32::try_from(asset.package.len()).map_err(|_| SnapshotError::InvalidNativeAsset {
            path: asset.path.clone(),
            message: "package key is too long".to_owned(),
        })?;
        let target_len = match &asset.target {
            None => 4usize,
            Some(target) => {
                let libc_len = target.libc.as_deref().map_or(0, str::len);
                4 + target.triple.len() + 4 + target.os.len() + 4 + target.cpu.len() + 4 + libc_len
            }
        };
        table_len = table_len
            .checked_add(4 + path_len as usize + 4 + package_len as usize + 4 + target_len + 32 + 16)
            .ok_or(SnapshotError::TooLarge)?;
    }
    let first_offset = HEADER_LEN
        .checked_add(manifest_bytes.len())
        .and_then(|len| len.checked_add(table_len))
        .and_then(align8)
        .ok_or(SnapshotError::TooLarge)?;

    let mut offsets: Vec<(u64, u64)> = Vec::with_capacity(files.len());
    let mut cursor = first_offset;
    for file in &files {
        let offset = u64::try_from(cursor).map_err(|_| SnapshotError::TooLarge)?;
        let size = u64::try_from(file.bytes.len()).map_err(|_| SnapshotError::TooLarge)?;
        offsets.push((offset, size));
        cursor = cursor
            .checked_add(file.bytes.len())
            .and_then(align8)
            .ok_or(SnapshotError::TooLarge)?;
    }
    let mut native_offsets: Vec<(u64, u64)> = Vec::with_capacity(native_assets.len());
    for native in &native_assets {
        let offset = u64::try_from(cursor).map_err(|_| SnapshotError::TooLarge)?;
        let size = u64::try_from(native.bytes.len()).map_err(|_| SnapshotError::TooLarge)?;
        native_offsets.push((offset, size));
        cursor = cursor
            .checked_add(native.bytes.len())
            .and_then(align8)
            .ok_or(SnapshotError::TooLarge)?;
    }

    let program_offset = program.map(|_| cursor);
    let total_len = match (program, program_offset) {
        (Some(bytes), Some(offset)) => offset.checked_add(bytes.len()).ok_or(SnapshotError::TooLarge)?,
        _ => cursor,
    };

    let mut payload = Vec::with_capacity(total_len.min(usize::MAX - 1));
    payload.extend_from_slice(PAYLOAD_MAGIC);
    payload.extend_from_slice(&PAYLOAD_FORMAT_VERSION.to_le_bytes());
    payload.extend_from_slice(&file_count.to_le_bytes());
    payload.extend_from_slice(&manifest_len.to_le_bytes());
    payload.extend_from_slice(&program_len.to_le_bytes());
    payload.extend_from_slice(&native_count.to_le_bytes());
    payload.extend_from_slice(&manifest_bytes);
    for (file, (offset, size)) in files.iter().zip(&offsets) {
        let path_len = u32::try_from(file.path.len()).map_err(|_| SnapshotError::PathTooLong {
            path: file.path.clone(),
            len: file.path.len(),
        })?;
        payload.extend_from_slice(&path_len.to_le_bytes());
        payload.extend_from_slice(file.path.as_bytes());
        payload.push(file.kind.code());
        payload.push(0);
        payload.extend_from_slice(&[0, 0]);
        payload.extend_from_slice(&offset.to_le_bytes());
        payload.extend_from_slice(&size.to_le_bytes());
    }
    for (native, (offset, size)) in native_assets.iter().zip(&native_offsets) {
        let asset = &native.asset;
        let path_len = u32::try_from(asset.path.len()).map_err(|_| SnapshotError::PathTooLong {
            path: asset.path.clone(),
            len: asset.path.len(),
        })?;
        let package_len = u32::try_from(asset.package.len()).map_err(|_| SnapshotError::InvalidNativeAsset {
            path: asset.path.clone(),
            message: "package key is too long".to_owned(),
        })?;
        payload.extend_from_slice(&path_len.to_le_bytes());
        payload.extend_from_slice(asset.path.as_bytes());
        payload.extend_from_slice(&package_len.to_le_bytes());
        payload.extend_from_slice(asset.package.as_bytes());
        payload.push(asset.kind.code());
        payload.push(0);
        payload.extend_from_slice(&[0, 0]);
        match &asset.target {
            None => payload.extend_from_slice(&0u32.to_le_bytes()),
            Some(native_target) => {
                payload.extend_from_slice(&(native_target.triple.len() as u32).to_le_bytes());
                payload.extend_from_slice(native_target.triple.as_bytes());
                for value in [&native_target.os, &native_target.cpu] {
                    payload.extend_from_slice(&(value.len() as u32).to_le_bytes());
                    payload.extend_from_slice(value.as_bytes());
                }
                let libc = native_target.libc.as_deref().unwrap_or("");
                payload.extend_from_slice(&(libc.len() as u32).to_le_bytes());
                payload.extend_from_slice(libc.as_bytes());
            }
        }
        payload.extend_from_slice(&decode_digest(&asset.digest, &asset.path)?);
        payload.extend_from_slice(&offset.to_le_bytes());
        payload.extend_from_slice(&size.to_le_bytes());
    }
    while payload.len() < first_offset {
        payload.push(0);
    }
    for (index, file) in files.iter().enumerate() {
        if payload.len() as u64 != offsets[index].0 {
            return Err(SnapshotError::TooLarge);
        }
        payload.extend_from_slice(&file.bytes);
        let next = align8(payload.len()).ok_or(SnapshotError::TooLarge)?;
        while payload.len() < next {
            payload.push(0);
        }
    }
    for (index, native) in native_assets.iter().enumerate() {
        if payload.len() as u64 != native_offsets[index].0 {
            return Err(SnapshotError::TooLarge);
        }
        payload.extend_from_slice(&native.bytes);
        let next = align8(payload.len()).ok_or(SnapshotError::TooLarge)?;
        while payload.len() < next {
            payload.push(0);
        }
    }
    if let (Some(bytes), Some(offset)) = (program, program_offset) {
        if payload.len() > offset {
            return Err(SnapshotError::TooLarge);
        }
        while payload.len() < offset {
            payload.push(0);
        }
        payload.extend_from_slice(bytes);
    }
    if payload.len() != total_len {
        return Err(SnapshotError::TooLarge);
    }
    Ok(payload)
}

fn decode_digest(hex: &str, path: &str) -> Result<[u8; 32], SnapshotError> {
    if hex.len() != 64 {
        return Err(SnapshotError::InvalidNativeAsset {
            path: path.to_owned(),
            message: "digest must be 64 hex characters".to_owned(),
        });
    }
    let mut digest = [0u8; 32];
    for (index, slot) in digest.iter_mut().enumerate() {
        let pair = hex.get(index * 2..index * 2 + 2).unwrap_or("");
        *slot = u8::from_str_radix(pair, 16).map_err(|_| SnapshotError::InvalidNativeAsset {
            path: path.to_owned(),
            message: "digest is not hexadecimal".to_owned(),
        })?;
    }
    Ok(digest)
}

/// Encode the 64-byte footer around a payload: magic, format, API version,
/// payload length and checksum, with the reserved tail zeroed.
pub fn encode_footer(payload: &[u8]) -> Result<[u8; FOOTER_LEN], SnapshotError> {
    let payload_len = u64::try_from(payload.len()).map_err(|_| SnapshotError::TooLarge)?;
    let mut footer = [0u8; FOOTER_LEN];
    footer[0..16].copy_from_slice(FOOTER_MAGIC);
    footer[16..20].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    // bytes 20..24: flags = 0
    footer[24..26].copy_from_slice(&API_VERSION.0.to_le_bytes());
    footer[26..28].copy_from_slice(&API_VERSION.1.to_le_bytes());
    footer[28..36].copy_from_slice(&payload_len.to_le_bytes());
    footer[36..44].copy_from_slice(&fnv1a64(payload).to_le_bytes());
    Ok(footer)
}

/// Encode `[payload][footer]` (no runner prefix).
pub fn encode_snapshot(project: &Project, target: &str, program: Option<&[u8]>) -> Result<Vec<u8>, SnapshotError> {
    let payload = encode_payload(project, target, program)?;
    let footer = encode_footer(&payload)?;
    let mut bytes = payload;
    bytes.extend_from_slice(&footer);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::project::FileKind;
    use std::path::PathBuf;

    fn project() -> Project {
        let manifest = match Manifest::parse(
            "[package]\nname = \"demo\"\nversion = \"0.2.0\"\nentry = \"src/main.js\"\n[capabilities]\nfs = \"data\"\nstorage = \"cache\"\nnet = [\"api.example.com\", \"*.cdn.example.com\"]\n",
        ) {
            Ok(manifest) => manifest,
            Err(error) => panic!("fixture manifest: {error}"),
        };
        Project {
            root: PathBuf::from("."),
            manifest,
            files: vec![
                FileEntry {
                    path: "src/main.js".to_owned(),
                    kind: FileKind::Js,
                    bytes: b"export default function main() {}".to_vec(),
                },
                FileEntry {
                    path: "assets/note.txt".to_owned(),
                    kind: FileKind::Bytes,
                    bytes: b"hello".to_vec(),
                },
                FileEntry {
                    path: "src/data.json".to_owned(),
                    kind: FileKind::Json,
                    bytes: b"{\"a\":1}".to_vec(),
                },
            ],
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            store: None,
            native_assets: Vec::new(),
            node_env: ts::NodeEnv::Development,
        }
    }

    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
    }

    fn u64_at(bytes: &[u8], offset: usize) -> u64 {
        u64::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ])
    }

    #[test]
    fn api_version_and_slag_rev_match_their_sources() {
        let dts = include_str!("../../../types/korvid.d.ts");
        let marker = format!("API version: {}.{}", API_VERSION.0, API_VERSION.1);
        assert!(dts.contains(&marker), "types/korvid.d.ts is missing `{marker}`");
        let cargo = include_str!("../../../Cargo.toml");
        let pinned = format!("rev = \"{SLAG_REV}\"");
        assert!(cargo.contains(&pinned), "workspace Cargo.toml is missing `{pinned}`");
    }

    #[test]
    fn writes_the_adr_007_header_table_offsets_and_footer() {
        let payload = match encode_payload(&project(), "x86_64-unknown-linux-gnu", None) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        assert_eq!(&payload[0..16], PAYLOAD_MAGIC);
        assert_eq!(u32_at(&payload, 16), PAYLOAD_FORMAT_VERSION);
        assert_eq!(u32_at(&payload, 20), 3, "file count");
        let manifest_len = u32_at(&payload, 24) as usize;
        assert_eq!(u32_at(&payload, 28), 0, "source payload carries no program");
        assert_eq!(u32_at(&payload, 32), 0, "no native assets");
        let manifest: serde_json::Value = match serde_json::from_slice(&payload[36..36 + manifest_len]) {
            Ok(manifest) => manifest,
            Err(error) => panic!("manifest is not JSON: {error}"),
        };
        assert_eq!(manifest["name"], "demo");
        assert_eq!(manifest["version"], "0.2.0");
        assert_eq!(manifest["entry"], "src/main.js");
        assert_eq!(manifest["capabilities"]["fs"], "data");
        assert_eq!(manifest["capabilities"]["storage"], "cache");
        assert_eq!(
            manifest["capabilities"]["net"],
            serde_json::json!(["api.example.com", "*.cdn.example.com"])
        );
        assert_eq!(manifest["build"]["cli"], CLI_VERSION);
        assert_eq!(manifest["build"]["slag_rev"], SLAG_REV);
        assert_eq!(manifest["build"]["target"], "x86_64-unknown-linux-gnu");
        assert_eq!(
            manifest
                .as_object()
                .map(|object| object.keys().cloned().collect::<Vec<_>>()),
            Some(vec![
                "name".to_owned(),
                "version".to_owned(),
                "entry".to_owned(),
                "capabilities".to_owned(),
                "build".to_owned()
            ]),
            "manifest key order is deterministic"
        );

        // Table entries are sorted by path: assets/note.txt, src/data.json, src/main.js.
        let table_start = 36 + manifest_len;
        let mut cursor = table_start;
        let mut paths = Vec::new();
        let mut entries = Vec::new();
        for _ in 0..3 {
            let path_len = u32_at(&payload, cursor) as usize;
            cursor += 4;
            let path = String::from_utf8_lossy(&payload[cursor..cursor + path_len]).into_owned();
            cursor += path_len;
            let kind = payload[cursor];
            assert_eq!(payload[cursor + 1], 0, "flags");
            assert_eq!(&payload[cursor + 2..cursor + 4], &[0, 0], "reserved");
            let offset = u64_at(&payload, cursor + 4);
            let size = u64_at(&payload, cursor + 12);
            cursor += 20;
            paths.push(path);
            entries.push((kind, offset, size));
        }
        assert_eq!(paths, vec!["assets/note.txt", "src/data.json", "src/main.js"]);
        assert_eq!(entries[0].0, 4, "txt is bytes");
        assert_eq!(entries[1].0, 2, "json");
        assert_eq!(entries[2].0, 1, "js");
        let first_offset = align8(cursor).unwrap_or(0);
        assert_eq!(entries[0].1 as usize, first_offset);
        assert_eq!(entries[0].2, 5);
        assert_eq!(
            entries[1].1 as usize,
            align8(first_offset + 5).unwrap_or(0),
            "each file starts 8-byte aligned"
        );
        assert_eq!(
            &payload[entries[0].1 as usize..(entries[0].1 + entries[0].2) as usize],
            b"hello"
        );
        assert_eq!(
            &payload[entries[2].1 as usize..(entries[2].1 + entries[2].2) as usize],
            b"export default function main() {}"
        );

        let footer = match encode_footer(&payload) {
            Ok(footer) => footer,
            Err(error) => panic!("footer failed: {error}"),
        };
        assert_eq!(&footer[0..16], FOOTER_MAGIC);
        assert_eq!(u32_at(&footer, 16), FORMAT_VERSION);
        assert_eq!(u32_at(&footer, 20), 0, "flags");
        assert_eq!(u16::from_le_bytes([footer[24], footer[25]]), API_VERSION.0);
        assert_eq!(u16::from_le_bytes([footer[26], footer[27]]), API_VERSION.1);
        assert_eq!(u64_at(&footer, 28) as usize, payload.len());
        assert_eq!(u64_at(&footer, 36), fnv1a64(&payload));
        assert_eq!(&footer[44..64], &[0u8; 20]);

        let again = match encode_payload(&project(), "x86_64-unknown-linux-gnu", None) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        assert_eq!(payload, again, "identical inputs give identical payloads");
    }

    #[test]
    fn native_assets_roundtrip_through_the_runtime_decoder() {
        let mut project = project();
        let bytes = b"native-bytes".to_vec();
        let asset = korvid::NativeAsset {
            path: "node_modules/.korvid/foo@1.0.0/node_modules/foo/addon.node".to_owned(),
            package: "foo@1.0.0".to_owned(),
            kind: korvid::NativeAssetKind::NodeAddon,
            target: Some(korvid::NativeTarget {
                triple: "x86_64-unknown-linux-gnu".to_owned(),
                os: "linux".to_owned(),
                cpu: "x64".to_owned(),
                libc: Some("glibc".to_owned()),
            }),
            digest: korvid::sha256_hex(&bytes),
            source: Some(PathBuf::from("/store/foo")),
        };
        project.native_assets.push(crate::native::ProjectNativeAsset {
            asset: asset.clone(),
            bytes: bytes.clone(),
        });
        let payload = match encode_payload(&project, "x86_64-unknown-linux-gnu", None) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        assert_eq!(u32_at(&payload, 32), 1, "native count");
        let parsed = match korvid::snapshot::Snapshot::parse(&payload) {
            Ok(parsed) => parsed,
            Err(error) => panic!("decode failed: {error}"),
        };
        assert_eq!(parsed.native_assets.len(), 1);
        let parsed_asset = &parsed.native_assets[0];
        assert_eq!(parsed_asset.asset.path, asset.path);
        assert_eq!(parsed_asset.asset.package, "foo@1.0.0");
        assert_eq!(parsed_asset.asset.kind, korvid::NativeAssetKind::NodeAddon);
        let parsed_target = match &parsed_asset.asset.target {
            Some(target) => target,
            None => panic!("target should roundtrip"),
        };
        assert_eq!(parsed_target.triple, "x86_64-unknown-linux-gnu");
        assert_eq!(parsed_target.libc.as_deref(), Some("glibc"));
        assert_eq!(parsed_asset.asset.digest, asset.digest);
        assert!(
            parsed_asset.asset.source.is_none(),
            "snapshots do not carry store paths"
        );
        assert_eq!(parsed_asset.bytes, bytes);

        let program = b"SLAG-PROGRAM";
        let payload = match encode_payload(&project, "x86_64-unknown-linux-gnu", Some(program)) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        let parsed = match korvid::snapshot::Snapshot::parse(&payload) {
            Ok(parsed) => parsed,
            Err(error) => panic!("decode failed: {error}"),
        };
        assert_eq!(parsed.native_assets.len(), 1);
        assert_eq!(parsed.program.as_deref(), Some(&program[..]));

        let error = match encode_payload(&project, "x86_64-pc-windows-msvc", None) {
            Ok(_) => panic!("a Linux asset must not enter a Windows snapshot"),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(message.contains("x86_64-unknown-linux-gnu"), "{message}");
        assert!(message.contains("x86_64-pc-windows-msvc"), "{message}");
    }

    #[test]
    fn compiled_payloads_drop_javascript_and_append_the_program() {
        let program = b"SLAG-PROGRAM-BYTES";
        let payload = match encode_payload(&project(), "t", Some(program)) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        assert_eq!(u32_at(&payload, 20), 2, "JavaScript is compiled away; two files remain");
        assert_eq!(u32_at(&payload, 28) as usize, program.len(), "program length");
        let manifest_len = u32_at(&payload, 24) as usize;
        let mut cursor = 36 + manifest_len;
        let mut paths = Vec::new();
        for _ in 0..2 {
            let path_len = u32_at(&payload, cursor) as usize;
            cursor += 4;
            paths.push(String::from_utf8_lossy(&payload[cursor..cursor + path_len]).into_owned());
            cursor += path_len;
            let offset = u64_at(&payload, cursor + 4) as usize;
            let size = u64_at(&payload, cursor + 12) as usize;
            cursor += 20;
            assert!(offset + size <= payload.len());
        }
        assert_eq!(paths, vec!["assets/note.txt", "src/data.json"]);
        assert_eq!(&payload[payload.len() - program.len()..], program);
    }

    #[test]
    fn an_empty_program_is_refused() {
        let error = match encode_payload(&project(), "t", Some(b"")) {
            Ok(_) => panic!("an empty program must be refused"),
            Err(error) => error,
        };
        assert!(matches!(error, SnapshotError::EmptyProgram), "{error}");
    }

    #[test]
    fn fnv1a64_matches_known_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn encodes_disabled_and_full_fs_capabilities() {
        let mut with_disabled = project();
        with_disabled.manifest.capabilities.fs = FsSetting::Disabled;
        let payload = match encode_payload(&with_disabled, "t", None) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        let manifest_len = u32_at(&payload, 24) as usize;
        assert!(
            String::from_utf8_lossy(&payload[32..32 + manifest_len]).contains("\"fs\":false"),
            "disabled fs capability is serialized as false"
        );
        let mut with_full = project();
        with_full.manifest.capabilities.fs = FsSetting::Full;
        let payload = match encode_payload(&with_full, "t", None) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        let manifest_len = u32_at(&payload, 24) as usize;
        assert!(String::from_utf8_lossy(&payload[32..32 + manifest_len]).contains("\"fs\":true"));
    }

    #[test]
    fn encodes_net_capabilities() {
        for (setting, expected) in [
            (NetSetting::Disabled, "\"net\":false"),
            (NetSetting::Unrestricted, "\"net\":true"),
            (
                NetSetting::AllowList(vec!["api.example.com".to_owned()]),
                "\"net\":[\"api.example.com\"]",
            ),
        ] {
            let mut project = project();
            project.manifest.capabilities.net = setting;
            let payload = match encode_payload(&project, "t", None) {
                Ok(payload) => payload,
                Err(error) => panic!("encode failed: {error}"),
            };
            let manifest_len = u32_at(&payload, 24) as usize;
            assert!(
                String::from_utf8_lossy(&payload[32..32 + manifest_len]).contains(expected),
                "net capability is serialized as {expected}"
            );
        }
    }

    #[test]
    fn encodes_process_capabilities() {
        for (setting, expected) in [
            (ProcessSetting::Disabled, "\"process\":false"),
            (ProcessSetting::Unrestricted, "\"process\":true"),
            (
                ProcessSetting::AllowList(vec!["git".to_owned(), "node".to_owned()]),
                "\"process\":[\"git\",\"node\"]",
            ),
        ] {
            let mut project = project();
            project.manifest.capabilities.process = setting;
            let payload = match encode_payload(&project, "t", None) {
                Ok(payload) => payload,
                Err(error) => panic!("encode failed: {error}"),
            };
            let manifest_len = u32_at(&payload, 24) as usize;
            assert!(
                String::from_utf8_lossy(&payload[32..32 + manifest_len]).contains(expected),
                "process capability is serialized as {expected}"
            );
        }
    }

    #[test]
    fn encodes_storage_capabilities() {
        for (setting, expected) in [
            (StorageSetting::Disabled, "\"storage\":false"),
            (StorageSetting::Enabled, "\"storage\":true"),
            (StorageSetting::Rooted("cache".to_owned()), "\"storage\":\"cache\""),
        ] {
            let mut project = project();
            project.manifest.capabilities.storage = setting;
            let payload = match encode_payload(&project, "t", None) {
                Ok(payload) => payload,
                Err(error) => panic!("encode failed: {error}"),
            };
            let manifest_len = u32_at(&payload, 24) as usize;
            assert!(
                String::from_utf8_lossy(&payload[32..32 + manifest_len]).contains(expected),
                "storage capability is serialized as {expected}"
            );
        }
    }
}
