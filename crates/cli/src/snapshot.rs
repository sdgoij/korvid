//! Snapshot format v1 encoding (ADR 007): the payload, the 64-byte footer and
//! the `[runner][payload][footer]` artifact.
//!
//! The runtime decoder lives in `korvid::snapshot`; both sides implement the
//! layout from the ADR independently and the conformance tests round-trip the
//! CLI's bytes through the runner's decoder.

use serde::Serialize;
use thiserror::Error;

use crate::manifest::{FsSetting, NetSetting, StorageSetting};
use crate::project::{FileEntry, FileKind, Project};

pub const FOOTER_LEN: usize = 64;
pub const FORMAT_VERSION: u32 = 1;
pub const PAYLOAD_MAGIC: &[u8; 16] = b"KORVID-PAYLOAD\0\0";
pub const FOOTER_MAGIC: &[u8; 16] = b"KORVID-SNAP\0\0\0\0\0";
/// The JS bindings API version declared in `types/korvid.d.ts`.
pub const API_VERSION: (u16, u16) = (0, 1);
/// The CLI and `korvid` crate version recorded in the manifest.
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");
/// The pinned Slag revision recorded in the manifest for diagnostics (ADR 009).
pub const SLAG_REV: &str = "5e4949a6a8fcb9b79230551087b298494ee44584";

const HEADER_LEN: usize = 16 + 4 + 4 + 4 + 4;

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
            let loaded = crate::module::load(&file.path, &file.bytes, false, node_env).map_err(|error| {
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

    let program_offset = match program {
        Some(_) => Some(align8(cursor).ok_or(SnapshotError::TooLarge)?),
        None => None,
    };
    let total_len = match (program, program_offset) {
        (Some(bytes), Some(offset)) => offset.checked_add(bytes.len()).ok_or(SnapshotError::TooLarge)?,
        _ => cursor,
    };

    let mut payload = Vec::with_capacity(total_len.min(usize::MAX - 1));
    payload.extend_from_slice(PAYLOAD_MAGIC);
    payload.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    payload.extend_from_slice(&file_count.to_le_bytes());
    payload.extend_from_slice(&manifest_len.to_le_bytes());
    payload.extend_from_slice(&program_len.to_le_bytes());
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
    while payload.len() < first_offset {
        payload.push(0);
    }
    for (index, file) in files.iter().enumerate() {
        if payload.len() as u64 != offsets[index].0 {
            return Err(SnapshotError::TooLarge);
        }
        payload.extend_from_slice(&file.bytes);
        if index + 1 < files.len() {
            let next = align8(payload.len()).ok_or(SnapshotError::TooLarge)?;
            while payload.len() < next {
                payload.push(0);
            }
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
    Ok(payload)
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
        assert_eq!(u32_at(&payload, 16), FORMAT_VERSION);
        assert_eq!(u32_at(&payload, 20), 3, "file count");
        let manifest_len = u32_at(&payload, 24) as usize;
        assert_eq!(u32_at(&payload, 28), 0, "source payload carries no program");
        let manifest: serde_json::Value = match serde_json::from_slice(&payload[32..32 + manifest_len]) {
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
        let table_start = 32 + manifest_len;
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
    fn compiled_payloads_drop_javascript_and_append_the_program() {
        let program = b"SLAG-PROGRAM-BYTES";
        let payload = match encode_payload(&project(), "t", Some(program)) {
            Ok(payload) => payload,
            Err(error) => panic!("encode failed: {error}"),
        };
        assert_eq!(u32_at(&payload, 20), 2, "JavaScript is compiled away; two files remain");
        assert_eq!(u32_at(&payload, 28) as usize, program.len(), "program length");
        let manifest_len = u32_at(&payload, 24) as usize;
        let mut cursor = 32 + manifest_len;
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
