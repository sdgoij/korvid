//! Snapshot format v1 (ADR 007): footer and payload validation and loading for
//! the runtime. Encoding lives in the CLI; the layout constants and checks here
//! are the contract both sides implement.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

use crate::native::{NativeAsset, NativeAssetFile, NativeAssetKind, NativeTarget};
use crate::net;
use crate::paths;
use crate::runner::{Bundle, FileKind, FsCapability, NetCapability, ProcessCapability, SourceFile, StorageCapability};

/// The snapshot footer is the last 64 bytes of the artifact.
pub const FOOTER_LEN: usize = 64;
/// The snapshot and footer layout version this runtime understands.
pub const FORMAT_VERSION: u32 = 1;
/// The current payload format version (v2 carries the native-asset table).
pub const PAYLOAD_FORMAT_VERSION: u32 = 2;
/// The original payload format version without native assets.
const LEGACY_PAYLOAD_FORMAT_VERSION: u32 = 1;
/// The payload magic: `KORVID-PAYLOAD` padded to 16 bytes with NULs.
pub const PAYLOAD_MAGIC: &[u8; 16] = b"KORVID-PAYLOAD\0\0";
/// The footer magic: `KORVID-SNAP` padded to 16 bytes with NULs.
pub const FOOTER_MAGIC: &[u8; 16] = b"KORVID-SNAP\0\0\0\0\0";
/// The JS bindings API version this prelude implements, carried in the footer
/// as `api_major`/`api_minor` and declared in `types/korvid.d.ts`.
pub const API_VERSION: (u16, u16) = (0, 1);

/// A diagnostic for a snapshot that cannot be loaded: a missing footer, a
/// version mismatch, a corrupt payload, an invalid manifest or a bad table.
#[derive(Debug, Error)]
pub enum SnapshotError {
    #[error("cannot read snapshot from `{path}`: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot locate the running executable: {0}")]
    CurrentExe(String),
    #[error("no Korvid snapshot footer: the file is {0} bytes, shorter than {FOOTER_LEN}")]
    TooShort(u64),
    #[error("bad snapshot footer magic (expected `KORVID-SNAP`); this executable has no attached Korvid snapshot")]
    BadFooterMagic,
    #[error("unsupported snapshot format version {found}; this runner understands version {FORMAT_VERSION}")]
    UnsupportedFormat { found: u32 },
    #[error("unsupported snapshot footer flags {flags:#x}")]
    FooterFlags { flags: u32 },
    #[error("snapshot footer reserved bytes are not zero")]
    FooterReserved,
    #[error(
        "snapshot API version {snapshot_major}.{snapshot_minor} is not compatible with runner API version {runner_major}.{runner_minor}; rebuild the app with the matching korvid CLI"
    )]
    ApiMismatch {
        snapshot_major: u16,
        snapshot_minor: u16,
        runner_major: u16,
        runner_minor: u16,
    },
    #[error("snapshot payload length {payload_len} overruns the {file_len}-byte file")]
    LengthOverrun { payload_len: u64, file_len: u64 },
    #[error("snapshot checksum mismatch: footer has {expected:#018x}, payload hashes to {actual:#018x}")]
    ChecksumMismatch { expected: u64, actual: u64 },
    #[error("bad snapshot payload magic (expected `KORVID-PAYLOAD`)")]
    BadPayloadMagic,
    #[error("unsupported snapshot payload format version {found}; this runner understands version {FORMAT_VERSION}")]
    UnsupportedPayloadFormat { found: u32 },
    #[error("snapshot payload is truncated in the {0}")]
    Truncated(&'static str),
    #[error("invalid snapshot manifest: {0}")]
    InvalidManifest(String),
    #[error("invalid snapshot file table: {0}")]
    InvalidTable(String),
    #[error("invalid compiled program section: {0}")]
    InvalidProgram(String),
    #[error("invalid native asset table: {0}")]
    InvalidNative(String),
}

fn read_footer(file: &mut File, end: u64, path: &Path) -> Result<Footer, SnapshotError> {
    if end < FOOTER_LEN as u64 {
        return Err(SnapshotError::TooShort(end));
    }
    file.seek(SeekFrom::Start(end - FOOTER_LEN as u64))
        .map_err(|source| SnapshotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    let mut footer_bytes = [0u8; FOOTER_LEN];
    file.read_exact(&mut footer_bytes).map_err(|source| SnapshotError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    Footer::parse(&footer_bytes)
}

/// Signed macOS executables carry `LC_CODE_SIGNATURE` data after the snapshot
/// footer. Return where that signature starts when it ends the file.
fn macho_code_signature_start(file: &mut File, file_len: u64) -> Option<u64> {
    if file_len < 32 {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut header = [0u8; 32];
    file.read_exact(&mut header).ok()?;
    let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let header_len = match magic {
        0xfeed_facf => 32u64,
        0xfeed_face => 28u64,
        _ => return None,
    };
    let ncmds = u32::from_le_bytes([header[16], header[17], header[18], header[19]]);
    let sizeofcmds = u32::from_le_bytes([header[20], header[21], header[22], header[23]]);
    let commands_len = usize::try_from(sizeofcmds).ok()?;
    let header_len_usize = usize::try_from(header_len).ok()?;
    if header_len_usize.checked_add(commands_len)? as u64 > file_len {
        return None;
    }
    file.seek(SeekFrom::Start(header_len)).ok()?;
    let mut commands = vec![0u8; commands_len];
    file.read_exact(&mut commands).ok()?;
    let mut offset = 0usize;
    for _ in 0..ncmds {
        if offset.checked_add(8).is_none_or(|end| end > commands.len()) {
            return None;
        }
        let cmd = u32::from_le_bytes([
            commands[offset],
            commands[offset + 1],
            commands[offset + 2],
            commands[offset + 3],
        ]);
        let cmdsize = u32::from_le_bytes([
            commands[offset + 4],
            commands[offset + 5],
            commands[offset + 6],
            commands[offset + 7],
        ]) as usize;
        if cmdsize < 8 || offset.checked_add(cmdsize).is_none_or(|end| end > commands.len()) {
            return None;
        }
        if cmd == 0x1d {
            if cmdsize < 16 {
                return None;
            }
            let dataoff = u64::from(u32::from_le_bytes([
                commands[offset + 8],
                commands[offset + 9],
                commands[offset + 10],
                commands[offset + 11],
            ]));
            let datasize = u64::from(u32::from_le_bytes([
                commands[offset + 12],
                commands[offset + 13],
                commands[offset + 14],
                commands[offset + 15],
            ]));
            if dataoff.checked_add(datasize) == Some(file_len) && dataoff >= FOOTER_LEN as u64 {
                return Some(dataoff);
            }
        }
        offset += cmdsize;
    }
    None
}

fn find_footer_before(
    file: &mut File,
    signature_start: u64,
    path: &Path,
) -> Result<Option<(u64, Footer)>, SnapshotError> {
    for padding in 0..=64u64 {
        let Some(end) = signature_start.checked_sub(padding) else {
            break;
        };
        if end < FOOTER_LEN as u64 {
            break;
        }
        file.seek(SeekFrom::Start(end - FOOTER_LEN as u64))
            .map_err(|source| SnapshotError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        let mut footer_bytes = [0u8; FOOTER_LEN];
        file.read_exact(&mut footer_bytes).map_err(|source| SnapshotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if &footer_bytes[0..16] != FOOTER_MAGIC {
            continue;
        }
        let footer = Footer::parse(&footer_bytes)?;
        return Ok(Some((end, footer)));
    }
    Ok(None)
}

/// The decoded 64-byte snapshot footer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footer {
    pub format_version: u32,
    pub flags: u32,
    pub api_major: u16,
    pub api_minor: u16,
    pub payload_len: u64,
    pub payload_checksum: u64,
}

impl Footer {
    /// Decode and validate a 64-byte footer against this runner's format and
    /// API version. Any mismatch names both versions.
    pub fn parse(bytes: &[u8]) -> Result<Self, SnapshotError> {
        if bytes.len() != FOOTER_LEN {
            return Err(SnapshotError::TooShort(bytes.len() as u64));
        }
        if &bytes[0..16] != FOOTER_MAGIC {
            return Err(SnapshotError::BadFooterMagic);
        }
        let format_version = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        if format_version != FORMAT_VERSION {
            return Err(SnapshotError::UnsupportedFormat { found: format_version });
        }
        let flags = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        if flags != 0 {
            return Err(SnapshotError::FooterFlags { flags });
        }
        let api_major = u16::from_le_bytes([bytes[24], bytes[25]]);
        let api_minor = u16::from_le_bytes([bytes[26], bytes[27]]);
        if (api_major, api_minor) != API_VERSION {
            return Err(SnapshotError::ApiMismatch {
                snapshot_major: api_major,
                snapshot_minor: api_minor,
                runner_major: API_VERSION.0,
                runner_minor: API_VERSION.1,
            });
        }
        if bytes[44..64].iter().any(|byte| *byte != 0) {
            return Err(SnapshotError::FooterReserved);
        }
        let payload_len = u64::from_le_bytes([
            bytes[28], bytes[29], bytes[30], bytes[31], bytes[32], bytes[33], bytes[34], bytes[35],
        ]);
        let payload_checksum = u64::from_le_bytes([
            bytes[36], bytes[37], bytes[38], bytes[39], bytes[40], bytes[41], bytes[42], bytes[43],
        ]);
        Ok(Self {
            format_version,
            flags,
            api_major,
            api_minor,
            payload_len,
            payload_checksum,
        })
    }
}

/// The manifest's `fs` capability, relative to the app's base directory when it
/// names a directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotFs {
    /// Install Slag's `fs` global with full filesystem access.
    Full,
    /// Do not install `fs`.
    Disabled,
    /// Confine `fs` to this directory (relative to the executable; disk dev
    /// runs resolve it against the project root instead).
    Rooted(String),
}

/// The manifest's `storage` capability (ADR 020).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotStorage {
    /// Web Storage methods throw; no user data is read or written.
    Disabled,
    /// Persist `localStorage` under the platform app-data directory.
    Default,
    /// Persist `localStorage` under this directory (relative to the executable;
    /// disk dev runs resolve it against the project root instead).
    Rooted(String),
}

/// The manifest's `net` capability (ADR 021).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotNet {
    /// `fetch()` rejects without opening a socket.
    Disabled,
    /// Any `http`/`https` destination.
    Unrestricted,
    /// Only hosts matching these patterns (`host` or `*.host`).
    AllowList(Vec<String>),
}

fn parse_snapshot_net(value: &Value, label: &str) -> Result<SnapshotNet, SnapshotError> {
    match value {
        Value::Bool(false) => Ok(SnapshotNet::Disabled),
        Value::Bool(true) => Ok(SnapshotNet::Unrestricted),
        Value::String(pattern) => {
            if !net::is_valid_pattern(pattern) {
                return Err(SnapshotError::InvalidManifest(format!(
                    "{label} pattern `{pattern}` must be a hostname or `*.hostname`"
                )));
            }
            Ok(SnapshotNet::AllowList(vec![pattern.clone()]))
        }
        Value::Array(items) => {
            if items.is_empty() {
                return Err(SnapshotError::InvalidManifest(format!(
                    "{label} must allow at least one host"
                )));
            }
            let mut patterns = Vec::with_capacity(items.len());
            for item in items {
                let Some(pattern) = item.as_str() else {
                    return Err(SnapshotError::InvalidManifest(format!(
                        "{label} patterns must be strings, got {item}"
                    )));
                };
                if !net::is_valid_pattern(pattern) {
                    return Err(SnapshotError::InvalidManifest(format!(
                        "{label} pattern `{pattern}` must be a hostname or `*.hostname`"
                    )));
                }
                patterns.push(pattern.to_owned());
            }
            Ok(SnapshotNet::AllowList(patterns))
        }
        other => Err(SnapshotError::InvalidManifest(format!(
            "{label} must be true, false, a host pattern or an array of patterns, got {other}"
        ))),
    }
}

fn snapshot_net_to_capability(net: SnapshotNet) -> NetCapability {
    match net {
        SnapshotNet::Disabled => NetCapability::Disabled,
        SnapshotNet::Unrestricted => NetCapability::Unrestricted,
        SnapshotNet::AllowList(patterns) => NetCapability::AllowList(patterns),
    }
}

/// The manifest's `process` capability (ADR 032); the serialized grammar is
/// the same as `net` (true/false/pattern/list).
pub type SnapshotProcess = SnapshotNet;

fn snapshot_process_to_capability(process: SnapshotProcess) -> ProcessCapability {
    match process {
        SnapshotNet::Disabled => ProcessCapability::Disabled,
        SnapshotNet::Unrestricted => ProcessCapability::Unrestricted,
        SnapshotNet::AllowList(patterns) => ProcessCapability::AllowList(patterns),
    }
}

/// A validated snapshot payload: the manifest fields the runtime needs, the
/// file table in sorted path order, and the compiled Slag program snapshot a
/// compiled build carries (ADR 017).
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub name: String,
    pub version: String,
    pub entry: String,
    pub fs: SnapshotFs,
    pub storage: SnapshotStorage,
    pub net: SnapshotNet,
    pub net_listen: Option<SnapshotNet>,
    pub process: SnapshotProcess,
    pub files: Vec<SourceFile>,
    pub program: Option<Vec<u8>>,
    pub native_assets: Vec<NativeAssetFile>,
}

impl Snapshot {
    /// Validate and decode a payload (the `KORVID-PAYLOAD` block, without the
    /// footer).
    pub fn parse(payload: &[u8]) -> Result<Self, SnapshotError> {
        let mut cursor = Cursor::new(payload);
        let magic = cursor.take(16, "header")?;
        if magic != PAYLOAD_MAGIC {
            return Err(SnapshotError::BadPayloadMagic);
        }
        let format_version = cursor.u32("header")?;
        if format_version != LEGACY_PAYLOAD_FORMAT_VERSION && format_version != PAYLOAD_FORMAT_VERSION {
            return Err(SnapshotError::UnsupportedPayloadFormat { found: format_version });
        }
        let file_count = cursor.u32("header")?;
        let manifest_len = cursor.u32("header")?;
        let program_len = cursor.u32("header")? as usize;
        let native_count = if format_version >= PAYLOAD_FORMAT_VERSION {
            cursor.u32("header")?
        } else {
            0
        };
        let manifest_bytes = cursor.take(manifest_len as usize, "manifest")?;
        let manifest: ManifestJson = serde_json::from_slice(manifest_bytes)
            .map_err(|error| SnapshotError::InvalidManifest(error.to_string()))?;
        let fs = match manifest.capabilities.fs {
            Value::Bool(true) => SnapshotFs::Full,
            Value::Bool(false) => SnapshotFs::Disabled,
            Value::String(root) if !root.is_empty() => SnapshotFs::Rooted(root),
            other => {
                return Err(SnapshotError::InvalidManifest(format!(
                    "capabilities.fs must be true, false or a non-empty directory string, got {other}"
                )));
            }
        };
        let storage = match manifest.capabilities.storage {
            Value::Bool(false) => SnapshotStorage::Disabled,
            Value::Bool(true) => SnapshotStorage::Default,
            Value::String(root) if !root.is_empty() => SnapshotStorage::Rooted(root),
            other => {
                return Err(SnapshotError::InvalidManifest(format!(
                    "capabilities.storage must be true, false or a non-empty directory string, got {other}"
                )));
            }
        };
        let net = parse_snapshot_net(&manifest.capabilities.net, "capabilities.net")?;
        let net_listen = match manifest.capabilities.net_listen {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_snapshot_net(&value, "capabilities.net_listen")?),
        };
        let process = parse_snapshot_net(&manifest.capabilities.process, "capabilities.process")?;
        if !paths::is_canonical_bundle_path(&manifest.entry) {
            return Err(SnapshotError::InvalidManifest(format!(
                "entry `{}` is not a project-relative canonical path",
                manifest.entry
            )));
        }

        struct TableEntry {
            path: String,
            kind: FileKind,
            offset: usize,
            size: usize,
        }

        let mut entries: Vec<TableEntry> = Vec::new();
        for index in 0..file_count {
            let path_len = cursor.u32("file table")? as usize;
            let path_bytes = cursor.take(path_len, "file table")?;
            let path = std::str::from_utf8(path_bytes)
                .map_err(|_| SnapshotError::InvalidTable(format!("entry {index} path is not valid UTF-8")))?;
            if !paths::is_canonical_bundle_path(path) {
                return Err(SnapshotError::InvalidTable(format!(
                    "entry {index} path `{path}` is not a project-relative canonical path"
                )));
            }
            if let Some(previous) = entries.last()
                && previous.path.as_str() >= path
            {
                return Err(SnapshotError::InvalidTable(format!(
                    "entries are not sorted by path: `{path}` follows `{}`",
                    previous.path
                )));
            }
            let kind_byte = cursor.u8("file table")?;
            let kind = match kind_byte {
                1 => FileKind::Js,
                2 => FileKind::Json,
                3 => FileKind::Text,
                4 => FileKind::Bytes,
                other => {
                    return Err(SnapshotError::InvalidTable(format!(
                        "entry `{path}` has unknown kind {other}"
                    )));
                }
            };
            let flags = cursor.u8("file table")?;
            if flags != 0 {
                return Err(SnapshotError::InvalidTable(format!(
                    "entry `{path}` has unsupported flags {flags:#x}"
                )));
            }
            let reserved = cursor.take(2, "file table")?;
            if reserved.iter().any(|byte| *byte != 0) {
                return Err(SnapshotError::InvalidTable(format!(
                    "entry `{path}` has non-zero reserved bytes"
                )));
            }
            let offset = usize::try_from(cursor.u64("file table")?)
                .map_err(|_| SnapshotError::InvalidTable(format!("entry `{path}` offset is out of range")))?;
            let size = usize::try_from(cursor.u64("file table")?)
                .map_err(|_| SnapshotError::InvalidTable(format!("entry `{path}` size is out of range")))?;
            entries.push(TableEntry {
                path: path.to_owned(),
                kind,
                offset,
                size,
            });
        }

        struct NativeEntry {
            path: String,
            package: String,
            kind: NativeAssetKind,
            target: Option<NativeTarget>,
            digest: String,
            offset: usize,
            size: usize,
        }

        let mut native_entries: Vec<NativeEntry> = Vec::new();
        if format_version >= PAYLOAD_FORMAT_VERSION {
            for index in 0..native_count {
                let path_len = cursor.u32("native table")? as usize;
                let path_bytes = cursor.take(path_len, "native table")?;
                let path = std::str::from_utf8(path_bytes)
                    .map_err(|_| SnapshotError::InvalidNative(format!("entry {index} path is not valid UTF-8")))?;
                if !paths::is_canonical_bundle_path(path) {
                    return Err(SnapshotError::InvalidNative(format!(
                        "entry {index} path `{path}` is not a project-relative canonical path"
                    )));
                }
                if let Some(previous) = native_entries.last()
                    && previous.path.as_str() >= path
                {
                    return Err(SnapshotError::InvalidNative(format!(
                        "entries are not sorted by path: `{path}` follows `{}`",
                        previous.path
                    )));
                }
                let package_len = cursor.u32("native table")? as usize;
                let package_bytes = cursor.take(package_len, "native table")?;
                let package = std::str::from_utf8(package_bytes)
                    .map_err(|_| SnapshotError::InvalidNative(format!("asset `{path}` package is not valid UTF-8")))?;
                if package.is_empty() {
                    return Err(SnapshotError::InvalidNative(format!(
                        "asset `{path}` has an empty package key"
                    )));
                }
                let kind_byte = cursor.u8("native table")?;
                let kind = NativeAssetKind::from_code(kind_byte).ok_or_else(|| {
                    SnapshotError::InvalidNative(format!("asset `{path}` has unknown kind {kind_byte}"))
                })?;
                let flags = cursor.u8("native table")?;
                if flags != 0 {
                    return Err(SnapshotError::InvalidNative(format!(
                        "asset `{path}` has unsupported flags {flags:#x}"
                    )));
                }
                let reserved = cursor.take(2, "native table")?;
                if reserved.iter().any(|byte| *byte != 0) {
                    return Err(SnapshotError::InvalidNative(format!(
                        "asset `{path}` has non-zero reserved bytes"
                    )));
                }
                let target = parse_native_target(&mut cursor, path)?;
                let digest_bytes = cursor.take(32, "native table")?;
                let digest: String = digest_bytes.iter().map(|byte| format!("{byte:02x}")).collect();
                let offset = usize::try_from(cursor.u64("native table")?)
                    .map_err(|_| SnapshotError::InvalidNative(format!("asset `{path}` offset is out of range")))?;
                let size = usize::try_from(cursor.u64("native table")?)
                    .map_err(|_| SnapshotError::InvalidNative(format!("asset `{path}` size is out of range")))?;
                native_entries.push(NativeEntry {
                    path: path.to_owned(),
                    package: package.to_owned(),
                    kind,
                    target,
                    digest,
                    offset,
                    size,
                });
            }
        }

        // ADR 007: file bytes follow the table, concatenated in table order,
        // and each file starts 8-byte aligned. The layout is deterministic, so
        // anything else is rejected as a malformed table.
        let mut expected_offset = align8(cursor.position)
            .ok_or_else(|| SnapshotError::InvalidTable("file table offset overflows".to_owned()))?;
        for entry in &entries {
            if entry.offset != expected_offset {
                return Err(SnapshotError::InvalidTable(format!(
                    "entry `{}` starts at offset {} instead of the expected aligned offset {expected_offset}",
                    entry.path, entry.offset
                )));
            }
            let end = entry
                .offset
                .checked_add(entry.size)
                .ok_or_else(|| SnapshotError::InvalidTable(format!("entry `{}` overflows the payload", entry.path)))?;
            if end > payload.len() {
                return Err(SnapshotError::InvalidTable(format!(
                    "entry `{}` extends past the payload end ({end} > {})",
                    entry.path,
                    payload.len()
                )));
            }
            expected_offset = align8(end)
                .ok_or_else(|| SnapshotError::InvalidTable(format!("entry `{}` overflows the payload", entry.path)))?;
        }

        let files: Vec<SourceFile> = entries
            .into_iter()
            .map(|entry| SourceFile {
                bytes: payload[entry.offset..entry.offset + entry.size].to_vec(),
                path: entry.path,
                kind: entry.kind,
            })
            .collect();
        let mut native_expected = expected_offset;
        for entry in &native_entries {
            if entry.offset != native_expected {
                return Err(SnapshotError::InvalidNative(format!(
                    "asset `{}` starts at offset {} instead of the expected aligned offset {native_expected}",
                    entry.path, entry.offset
                )));
            }
            let end = entry
                .offset
                .checked_add(entry.size)
                .ok_or_else(|| SnapshotError::InvalidNative(format!("asset `{}` overflows the payload", entry.path)))?;
            if end > payload.len() {
                return Err(SnapshotError::InvalidNative(format!(
                    "asset `{}` extends past the payload end ({end} > {})",
                    entry.path,
                    payload.len()
                )));
            }
            native_expected = align8(end)
                .ok_or_else(|| SnapshotError::InvalidNative(format!("asset `{}` overflows the payload", entry.path)))?;
        }
        let native_assets: Vec<NativeAssetFile> = native_entries
            .into_iter()
            .map(|entry| NativeAssetFile {
                bytes: payload[entry.offset..entry.offset + entry.size].to_vec(),
                asset: NativeAsset {
                    path: entry.path,
                    package: entry.package,
                    kind: entry.kind,
                    target: entry.target,
                    digest: entry.digest,
                    source: None,
                },
            })
            .collect();
        let program = if program_len > 0 {
            if files.iter().any(|file| file.kind == FileKind::Js) {
                return Err(SnapshotError::InvalidProgram(
                    "a compiled payload must not carry JavaScript source files".to_owned(),
                ));
            }
            if files.iter().any(|file| file.path == manifest.entry) {
                return Err(SnapshotError::InvalidProgram(format!(
                    "entry `{}` is compiled into the program and must not be a file entry",
                    manifest.entry
                )));
            }
            let end = native_expected
                .checked_add(program_len)
                .ok_or_else(|| SnapshotError::InvalidProgram("compiled program offset overflows".to_owned()))?;
            if end != payload.len() {
                return Err(SnapshotError::InvalidProgram(format!(
                    "compiled program ends at offset {end} instead of the payload end {}",
                    payload.len()
                )));
            }
            Some(payload[native_expected..end].to_vec())
        } else {
            match files.iter().find(|file| file.path == manifest.entry) {
                Some(file) if file.kind == FileKind::Js => {}
                Some(_) => {
                    return Err(SnapshotError::InvalidManifest(format!(
                        "entry `{}` is not a JavaScript module",
                        manifest.entry
                    )));
                }
                None => {
                    return Err(SnapshotError::InvalidManifest(format!(
                        "entry `{}` is not in the file table",
                        manifest.entry
                    )));
                }
            }
            None
        };

        Ok(Self {
            name: manifest.name,
            version: manifest.version,
            entry: manifest.entry,
            fs,
            storage,
            net,
            net_listen,
            process,
            files,
            program,
            native_assets,
        })
    }

    /// Load `[payload][footer]` from a file. The file may have a prefix before
    /// the payload (a runner executable); only the footer and the payload it
    /// describes are read. A signed macOS executable has a code signature
    /// appended after the footer, which is skipped.
    pub fn load_file(path: &Path) -> Result<Self, SnapshotError> {
        let mut file = File::open(path).map_err(|source| SnapshotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let file_len = file.seek(SeekFrom::End(0)).map_err(|source| SnapshotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        if file_len < FOOTER_LEN as u64 {
            return Err(SnapshotError::TooShort(file_len));
        }
        let (footer_end, footer) = match read_footer(&mut file, file_len, path) {
            Ok(footer) => (file_len, footer),
            Err(SnapshotError::BadFooterMagic) => {
                let Some(signature_start) = macho_code_signature_start(&mut file, file_len) else {
                    return Err(SnapshotError::BadFooterMagic);
                };
                match find_footer_before(&mut file, signature_start, path)? {
                    Some(found) => found,
                    None => return Err(SnapshotError::BadFooterMagic),
                }
            }
            Err(error) => return Err(error),
        };
        if footer.payload_len > footer_end - FOOTER_LEN as u64 {
            return Err(SnapshotError::LengthOverrun {
                payload_len: footer.payload_len,
                file_len: footer_end,
            });
        }
        let payload_len = usize::try_from(footer.payload_len).map_err(|_| SnapshotError::LengthOverrun {
            payload_len: footer.payload_len,
            file_len: footer_end,
        })?;
        let payload_start = footer_end - FOOTER_LEN as u64 - footer.payload_len;
        file.seek(SeekFrom::Start(payload_start))
            .map_err(|source| SnapshotError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        let mut payload = vec![0u8; payload_len];
        file.read_exact(&mut payload).map_err(|source| SnapshotError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let checksum = fnv1a64(&payload);
        if checksum != footer.payload_checksum {
            return Err(SnapshotError::ChecksumMismatch {
                expected: footer.payload_checksum,
                actual: checksum,
            });
        }
        Self::parse(&payload)
    }

    /// Turn the snapshot into a `Bundle` for the runner. `base_dir` resolves a
    /// relative `fs` root (the executable's directory for an embedded build).
    pub fn into_bundle(self, base_dir: &Path, argv: Vec<String>) -> Bundle {
        let fs = match self.fs {
            SnapshotFs::Full => FsCapability::Full,
            SnapshotFs::Disabled => FsCapability::Disabled,
            SnapshotFs::Rooted(root) => FsCapability::Rooted(base_dir.join(root)),
        };
        let storage = match self.storage {
            SnapshotStorage::Disabled => StorageCapability::Disabled,
            SnapshotStorage::Default => {
                StorageCapability::Persistent(crate::storage::default_storage_dir(&self.name, base_dir))
            }
            SnapshotStorage::Rooted(root) => StorageCapability::Persistent(base_dir.join(root)),
        };
        let net = snapshot_net_to_capability(self.net);
        let net_listen = self.net_listen.map(snapshot_net_to_capability);
        let process = snapshot_process_to_capability(self.process);
        let mut bundle = Bundle::new(self.entry)
            .with_name(self.name)
            .with_fs(fs)
            .with_storage(storage)
            .with_net(net)
            .with_process(process)
            .with_argv(argv)
            .with_node_env(ts::NodeEnv::Production);
        if let Some(net_listen) = net_listen {
            bundle = bundle.with_net_listen(net_listen);
        }
        for file in self.files {
            bundle = bundle.add_source_file(file);
        }
        if !self.native_assets.is_empty() {
            bundle = bundle.with_native_assets(self.native_assets);
        }
        if let Some(program) = self.program {
            bundle = bundle.with_program(program);
        }
        bundle
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestJson {
    name: String,
    version: String,
    entry: String,
    capabilities: CapabilitiesJson,
    #[allow(dead_code)]
    build: BuildJson,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CapabilitiesJson {
    fs: Value,
    #[serde(default = "default_capability")]
    storage: Value,
    #[serde(default = "default_capability")]
    net: Value,
    #[serde(default)]
    net_listen: Option<Value>,
    #[serde(default = "default_capability")]
    process: Value,
}

fn default_capability() -> Value {
    Value::Bool(false)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildJson {
    #[allow(dead_code)]
    cli: String,
    #[allow(dead_code)]
    slag_rev: String,
    #[allow(dead_code)]
    target: String,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, len: usize, what: &'static str) -> Result<&'a [u8], SnapshotError> {
        let end = self.position.checked_add(len).ok_or(SnapshotError::Truncated(what))?;
        let slice = self
            .bytes
            .get(self.position..end)
            .ok_or(SnapshotError::Truncated(what))?;
        self.position = end;
        Ok(slice)
    }

    fn u8(&mut self, what: &'static str) -> Result<u8, SnapshotError> {
        Ok(self.take(1, what)?[0])
    }

    fn u32(&mut self, what: &'static str) -> Result<u32, SnapshotError> {
        let bytes: [u8; 4] = self
            .take(4, what)?
            .try_into()
            .map_err(|_| SnapshotError::Truncated(what))?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn u64(&mut self, what: &'static str) -> Result<u64, SnapshotError> {
        let bytes: [u8; 8] = self
            .take(8, what)?
            .try_into()
            .map_err(|_| SnapshotError::Truncated(what))?;
        Ok(u64::from_le_bytes(bytes))
    }
}

fn align8(value: usize) -> Option<usize> {
    value.checked_add(7).map(|rounded| rounded & !7)
}

fn parse_native_target(cursor: &mut Cursor<'_>, path: &str) -> Result<Option<NativeTarget>, SnapshotError> {
    let triple_len = cursor.u32("native table")? as usize;
    if triple_len == 0 {
        return Ok(None);
    }
    let triple_bytes = cursor.take(triple_len, "native table")?;
    let triple = std::str::from_utf8(triple_bytes)
        .map_err(|_| SnapshotError::InvalidNative(format!("asset `{path}` target triple is not valid UTF-8")))?
        .to_owned();
    let os = read_native_string(cursor, path, "os")?;
    let cpu = read_native_string(cursor, path, "cpu")?;
    let libc = read_native_string(cursor, path, "libc")?;
    if triple.is_empty() || os.is_empty() || cpu.is_empty() {
        return Err(SnapshotError::InvalidNative(format!(
            "asset `{path}` has an incomplete target"
        )));
    }
    Ok(Some(NativeTarget {
        triple,
        os,
        cpu,
        libc: if libc.is_empty() { None } else { Some(libc) },
    }))
}

fn read_native_string(cursor: &mut Cursor<'_>, path: &str, field: &str) -> Result<String, SnapshotError> {
    let len = cursor.u32("native table")? as usize;
    let bytes = cursor.take(len, "native table")?;
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| SnapshotError::InvalidNative(format!("asset `{path}` target {field} is not valid UTF-8")))
}

/// FNV-1a 64-bit, as named by ADR 007 (corruption detection, not
/// authentication).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{"name":"demo","version":"0.1.0","entry":"src/main.js","capabilities":{"fs":true},"build":{"cli":"0.1.0","slag_rev":"baa9810b9b38506038986a0ee5d946dfeb8ad0df","target":"x86_64-unknown-linux-gnu"}}"#;

    fn manifest_with(fs: &str) -> String {
        manifest_with_storage(fs, "false")
    }

    fn manifest_with_storage(fs: &str, storage: &str) -> String {
        format!(
            r#"{{"name":"demo","version":"0.1.0","entry":"src/main.js","capabilities":{{"fs":{fs},"storage":{storage}}},"build":{{"cli":"0.1.0","slag_rev":"rev","target":"triple"}}}}"#
        )
    }

    /// An independent encoder for tests: writes the ADR 007 layout from the
    /// spec's offsets rather than reusing the decoder.
    fn payload(manifest: &str, files: &[(&str, u8, &[u8])]) -> Vec<u8> {
        payload_with_program(manifest, files, None)
    }

    fn payload_with_program(manifest: &str, files: &[(&str, u8, &[u8])], program: Option<&[u8]>) -> Vec<u8> {
        let header_len = 16 + 4 + 4 + 4 + 4;
        let table_len: usize = files.iter().map(|(path, _, _)| 4 + path.len() + 20).sum();
        let first_offset = align8(header_len + manifest.len() + table_len).unwrap_or(0);
        let mut offsets = Vec::with_capacity(files.len());
        let mut cursor = first_offset;
        for (_, _, data) in files {
            offsets.push((cursor, data.len()));
            cursor = align8(cursor + data.len()).unwrap_or(cursor);
        }
        let program_offset = program.map(|_| align8(cursor).unwrap_or(cursor));
        let mut bytes = Vec::with_capacity(cursor);
        bytes.extend_from_slice(PAYLOAD_MAGIC);
        bytes.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        bytes.extend_from_slice(&(files.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(manifest.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&(program.map_or(0, |bytes| bytes.len()) as u32).to_le_bytes());
        bytes.extend_from_slice(manifest.as_bytes());
        for (index, (path, kind, _)) in files.iter().enumerate() {
            bytes.extend_from_slice(&(path.len() as u32).to_le_bytes());
            bytes.extend_from_slice(path.as_bytes());
            bytes.push(*kind);
            bytes.push(0);
            bytes.extend_from_slice(&[0, 0]);
            bytes.extend_from_slice(&(offsets[index].0 as u64).to_le_bytes());
            bytes.extend_from_slice(&(offsets[index].1 as u64).to_le_bytes());
        }
        while bytes.len() < first_offset {
            bytes.push(0);
        }
        for (index, (_, _, data)) in files.iter().enumerate() {
            assert_eq!(bytes.len(), offsets[index].0);
            bytes.extend_from_slice(data);
            let next = align8(bytes.len()).unwrap_or(bytes.len());
            if index + 1 < files.len() {
                while bytes.len() < next {
                    bytes.push(0);
                }
            }
        }
        if let (Some(program), Some(offset)) = (program, program_offset) {
            while bytes.len() < offset {
                bytes.push(0);
            }
            bytes.extend_from_slice(program);
        }
        bytes
    }

    fn footer(payload: &[u8], api: (u16, u16)) -> [u8; FOOTER_LEN] {
        let mut bytes = [0u8; FOOTER_LEN];
        bytes[0..16].copy_from_slice(FOOTER_MAGIC);
        bytes[16..20].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        bytes[24..26].copy_from_slice(&api.0.to_le_bytes());
        bytes[26..28].copy_from_slice(&api.1.to_le_bytes());
        bytes[28..36].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        bytes[36..44].copy_from_slice(&fnv1a64(payload).to_le_bytes());
        bytes
    }

    fn artifact(payload: &[u8]) -> Vec<u8> {
        let mut bytes = payload.to_vec();
        bytes.extend_from_slice(&footer(payload, API_VERSION));
        bytes
    }

    fn temp_dir() -> tempfile::TempDir {
        match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        }
    }

    fn write_file(path: &Path, bytes: &[u8]) {
        if let Err(error) = std::fs::write(path, bytes) {
            panic!("write {}: {error}", path.display());
        }
    }

    #[test]
    fn api_version_matches_the_contract_marker() {
        let dts = include_str!("../../../types/korvid.d.ts");
        let marker = format!("API version: {}.{}", API_VERSION.0, API_VERSION.1);
        assert!(dts.contains(&marker), "types/korvid.d.ts is missing `{marker}`");
    }

    #[test]
    fn decodes_a_valid_payload_and_preserves_the_table() {
        let payload = payload(
            MANIFEST,
            &[
                ("assets/note.txt", 4, b"hello"),
                ("src/main.js", 1, b"export default function main() {}"),
            ],
        );
        let snapshot = match Snapshot::parse(&payload) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("parse failed: {error}"),
        };
        assert_eq!(snapshot.name, "demo");
        assert_eq!(snapshot.version, "0.1.0");
        assert_eq!(snapshot.entry, "src/main.js");
        assert_eq!(snapshot.fs, SnapshotFs::Full);
        assert_eq!(snapshot.storage, SnapshotStorage::Disabled);
        assert_eq!(snapshot.net, SnapshotNet::Disabled);
        assert_eq!(snapshot.files.len(), 2);
        assert!(
            snapshot.program.is_none(),
            "a source payload carries no compiled program"
        );
        assert_eq!(snapshot.files[0].path, "assets/note.txt");
        assert_eq!(snapshot.files[0].kind, FileKind::Bytes);
        assert_eq!(snapshot.files[0].bytes, b"hello");
        assert_eq!(snapshot.files[1].path, "src/main.js");
        assert_eq!(snapshot.files[1].kind, FileKind::Js);
    }

    #[test]
    fn decodes_the_fs_capability_forms() {
        let disabled = payload(&manifest_with("false"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&disabled) {
                Ok(snapshot) => snapshot.fs,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotFs::Disabled
        );
        let rooted = payload(&manifest_with(r#""data""#), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&rooted) {
                Ok(snapshot) => snapshot.fs,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotFs::Rooted("data".to_owned())
        );
        let bad = payload(&manifest_with("3"), &[("src/main.js", 1, b"x")]);
        let error = match Snapshot::parse(&bad) {
            Ok(_) => panic!("a numeric fs capability must be rejected"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("capabilities.fs"), "{error}");
        let empty = payload(&manifest_with(r#""""#), &[("src/main.js", 1, b"x")]);
        assert!(matches!(
            Snapshot::parse(&empty),
            Err(SnapshotError::InvalidManifest(_))
        ));
    }

    #[test]
    fn decodes_the_storage_capability_forms() {
        let disabled = payload(&manifest_with_storage("true", "false"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&disabled) {
                Ok(snapshot) => snapshot.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotStorage::Disabled
        );
        let default = payload(&manifest_with_storage("true", "true"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&default) {
                Ok(snapshot) => snapshot.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotStorage::Default
        );
        let rooted = payload(&manifest_with_storage("true", r#""data""#), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&rooted) {
                Ok(snapshot) => snapshot.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotStorage::Rooted("data".to_owned())
        );
        let missing = payload(MANIFEST, &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&missing) {
                Ok(snapshot) => snapshot.storage,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotStorage::Disabled
        );
        let bad = payload(&manifest_with_storage("true", "3"), &[("src/main.js", 1, b"x")]);
        let error = match Snapshot::parse(&bad) {
            Ok(_) => panic!("a numeric storage capability must be rejected"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("capabilities.storage"), "{error}");
        let empty = payload(&manifest_with_storage("true", r#""""#), &[("src/main.js", 1, b"x")]);
        assert!(matches!(
            Snapshot::parse(&empty),
            Err(SnapshotError::InvalidManifest(_))
        ));
    }

    #[test]
    fn decodes_the_net_capability_forms() {
        let with_net = |net: &str| {
            format!(
                r#"{{"name":"demo","version":"0.1.0","entry":"src/main.js","capabilities":{{"fs":true,"storage":false,"net":{net}}},"build":{{"cli":"0.1.0","slag_rev":"rev","target":"triple"}}}}"#
            )
        };
        let disabled = payload(&with_net("false"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&disabled) {
                Ok(snapshot) => snapshot.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotNet::Disabled
        );
        let enabled = payload(&with_net("true"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&enabled) {
                Ok(snapshot) => snapshot.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotNet::Unrestricted
        );
        let single = payload(&with_net(r#""api.example.com""#), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&single) {
                Ok(snapshot) => snapshot.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotNet::AllowList(vec!["api.example.com".to_owned()])
        );
        let list = payload(
            &with_net(r#"["api.example.com","*.cdn.example.com"]"#),
            &[("src/main.js", 1, b"x")],
        );
        assert_eq!(
            match Snapshot::parse(&list) {
                Ok(snapshot) => snapshot.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotNet::AllowList(vec!["api.example.com".to_owned(), "*.cdn.example.com".to_owned()])
        );
        let missing = payload(MANIFEST, &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&missing) {
                Ok(snapshot) => snapshot.net,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotNet::Disabled
        );
        for bad in ["3", "[]", r#"[""]"#, r#"["https://api.example.com"]"#] {
            let data = payload(&with_net(bad), &[("src/main.js", 1, b"x")]);
            let error = match Snapshot::parse(&data) {
                Ok(_) => panic!("{bad} must be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("capabilities.net"), "{error}");
        }
    }

    #[test]
    fn decodes_the_process_capability_forms() {
        let with_process = |process: &str| {
            format!(
                r#"{{"name":"demo","version":"0.1.0","entry":"src/main.js","capabilities":{{"fs":true,"storage":false,"net":false,"process":{process}}},"build":{{"cli":"0.1.0","slag_rev":"rev","target":"triple"}}}}"#
            )
        };
        let missing = payload(MANIFEST, &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&missing) {
                Ok(snapshot) => snapshot.process,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotProcess::Disabled
        );
        let enabled = payload(&with_process("true"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&enabled) {
                Ok(snapshot) => snapshot.process,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotProcess::Unrestricted
        );
        let list = payload(&with_process(r#"["git","node"]"#), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&list) {
                Ok(snapshot) => snapshot.process,
                Err(error) => panic!("parse failed: {error}"),
            },
            SnapshotProcess::AllowList(vec!["git".to_owned(), "node".to_owned()])
        );
        for bad in ["3", "[]", r#"["bad/command"]"#] {
            let data = payload(&with_process(bad), &[("src/main.js", 1, b"x")]);
            let error = match Snapshot::parse(&data) {
                Ok(_) => panic!("{bad} must be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("capabilities.process"), "{error}");
        }
    }

    #[test]
    fn decodes_the_net_listen_capability_forms() {
        let with_listen = |listen: &str| {
            format!(
                r#"{{"name":"demo","version":"0.1.0","entry":"src/main.js","capabilities":{{"fs":true,"storage":false,"net":true,"net_listen":{listen}}},"build":{{"cli":"0.1.0","slag_rev":"rev","target":"triple"}}}}"#
            )
        };
        let missing = payload(MANIFEST, &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&missing) {
                Ok(snapshot) => snapshot.net_listen,
                Err(error) => panic!("parse failed: {error}"),
            },
            None
        );
        let disabled = payload(&with_listen("false"), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&disabled) {
                Ok(snapshot) => snapshot.net_listen,
                Err(error) => panic!("parse failed: {error}"),
            },
            Some(SnapshotNet::Disabled)
        );
        let allowed = payload(&with_listen(r#""127.0.0.1""#), &[("src/main.js", 1, b"x")]);
        assert_eq!(
            match Snapshot::parse(&allowed) {
                Ok(snapshot) => snapshot.net_listen,
                Err(error) => panic!("parse failed: {error}"),
            },
            Some(SnapshotNet::AllowList(vec!["127.0.0.1".to_owned()]))
        );
        for bad in ["3", r#""https://bad.example""#] {
            let data = payload(&with_listen(bad), &[("src/main.js", 1, b"x")]);
            let error = match Snapshot::parse(&data) {
                Ok(_) => panic!("{bad} must be rejected"),
                Err(error) => error,
            };
            assert!(error.to_string().contains("capabilities.net_listen"), "{error}");
        }
    }

    #[test]
    fn loads_an_appended_snapshot_from_a_file_with_a_runner_prefix() {
        let payload = payload(MANIFEST, &[("src/main.js", 1, b"export default function main() {}")]);
        let mut artifact = b"RUNNER-BYTES-PREFIX".to_vec();
        artifact.extend_from_slice(&payload);
        artifact.extend_from_slice(&footer(&payload, API_VERSION));
        let dir = temp_dir();
        let path = dir.path().join("app.exe");
        write_file(&path, &artifact);
        let snapshot = match Snapshot::load_file(&path) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("load failed: {error}"),
        };
        assert_eq!(snapshot.entry, "src/main.js");
        assert_eq!(snapshot.files.len(), 1);
    }

    #[test]
    fn loads_an_appended_snapshot_before_a_macos_code_signature() {
        let payload = payload(MANIFEST, &[("src/main.js", 1, b"export default function main() {}")]);
        let signature = vec![0xAAu8; 32];
        let mut artifact = Vec::new();
        artifact.extend_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
        artifact.resize(16, 0);
        artifact.extend_from_slice(&1u32.to_le_bytes());
        artifact.extend_from_slice(&16u32.to_le_bytes());
        artifact.resize(32, 0);
        let command = artifact.len();
        artifact.extend_from_slice(&0x1du32.to_le_bytes());
        artifact.extend_from_slice(&16u32.to_le_bytes());
        artifact.extend_from_slice(&0u32.to_le_bytes());
        artifact.extend_from_slice(&0u32.to_le_bytes());
        artifact.extend_from_slice(&payload);
        artifact.extend_from_slice(&footer(&payload, API_VERSION));
        artifact.extend_from_slice(&[0u8; 6]);
        let dataoff = u32::try_from(artifact.len()).unwrap_or(0);
        let datasize = u32::try_from(signature.len()).unwrap_or(0);
        artifact.extend_from_slice(&signature);
        artifact[command + 8..command + 12].copy_from_slice(&dataoff.to_le_bytes());
        artifact[command + 12..command + 16].copy_from_slice(&datasize.to_le_bytes());
        let dir = temp_dir();
        let path = dir.path().join("signed-app");
        write_file(&path, &artifact);
        let snapshot = match Snapshot::load_file(&path) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("load failed: {error}"),
        };
        assert_eq!(snapshot.entry, "src/main.js");
        assert_eq!(snapshot.files.len(), 1);
    }

    #[test]
    fn decodes_a_compiled_payload_and_refuses_javascript_sources() {
        let program = b"SLAG-PROGRAM";
        let compiled = payload_with_program(
            MANIFEST,
            &[("assets/note.txt", 4, b"hello"), ("src/data.json", 2, b"{}")],
            Some(program),
        );
        let snapshot = match Snapshot::parse(&compiled) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("compiled parse failed: {error}"),
        };
        assert_eq!(snapshot.entry, "src/main.js");
        assert_eq!(snapshot.files.len(), 2);
        assert_eq!(snapshot.program.as_deref(), Some(&program[..]));

        let with_js = payload_with_program(
            MANIFEST,
            &[("src/main.js", 1, b"export default function main() {}")],
            Some(program),
        );
        let error = match Snapshot::parse(&with_js) {
            Ok(_) => panic!("a compiled payload carrying JavaScript must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("must not carry JavaScript"), "{error}");

        let entry_as_file = payload_with_program(MANIFEST, &[("src/main.js", 4, b"x")], Some(program));
        let error = match Snapshot::parse(&entry_as_file) {
            Ok(_) => panic!("a compiled entry in the file table must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("must not be a file entry"), "{error}");

        let mut truncated_program = compiled.clone();
        let program_len = u32::from_le_bytes([
            truncated_program[28],
            truncated_program[29],
            truncated_program[30],
            truncated_program[31],
        ]);
        truncated_program[28..32].copy_from_slice(&(program_len + 1).to_le_bytes());
        let error = match Snapshot::parse(&truncated_program) {
            Ok(_) => panic!("a truncated compiled program must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("compiled program ends"), "{error}");
    }

    #[test]
    fn reports_each_footer_and_payload_failure_by_name() {
        let good = payload(MANIFEST, &[("src/main.js", 1, b"x")]);

        let mut short = artifact(&good);
        short.truncate(FOOTER_LEN - 1);
        let dir = temp_dir();
        let path = dir.path().join("short");
        write_file(&path, &short);
        let error = match Snapshot::load_file(&path) {
            Ok(_) => panic!("a short file must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("shorter than 64"), "{error}");

        let mut bad_magic = footer(&good, API_VERSION);
        bad_magic[0] = b'X';
        let error = match Footer::parse(&bad_magic) {
            Ok(_) => panic!("bad magic must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("footer magic"), "{error}");

        let mut bad_format = footer(&good, API_VERSION);
        bad_format[16..20].copy_from_slice(&2u32.to_le_bytes());
        let error = match Footer::parse(&bad_format) {
            Ok(_) => panic!("format 2 must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("format version 2"), "{error}");

        let mut bad_flags = footer(&good, API_VERSION);
        bad_flags[20] = 1;
        assert!(matches!(
            Footer::parse(&bad_flags),
            Err(SnapshotError::FooterFlags { flags: 1 })
        ));

        let mut bad_reserved = footer(&good, API_VERSION);
        bad_reserved[63] = 1;
        assert!(matches!(
            Footer::parse(&bad_reserved),
            Err(SnapshotError::FooterReserved)
        ));

        let error = match Footer::parse(&footer(&good, (0, 2))) {
            Ok(_) => panic!("API 0.2 must be refused"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("snapshot API version 0.2"), "{text}");
        assert!(text.contains("runner API version 0.1"), "{text}");

        let mut overrun = good.clone();
        let mut overrun_footer = footer(&good, API_VERSION);
        overrun_footer[28..36].copy_from_slice(&(good.len() as u64 + 1).to_le_bytes());
        overrun.extend_from_slice(&overrun_footer);
        let path = dir.path().join("overrun");
        write_file(&path, &overrun);
        let error = match Snapshot::load_file(&path) {
            Ok(_) => panic!("an overrunning payload must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("overruns"), "{error}");

        let mut corrupt = artifact(&good);
        let last = corrupt.len() - FOOTER_LEN - 1;
        corrupt[last] ^= 0xff;
        let path = dir.path().join("corrupt");
        write_file(&path, &corrupt);
        let error = match Snapshot::load_file(&path) {
            Ok(_) => panic!("a corrupt payload must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("checksum mismatch"), "{error}");

        let mut bad_payload_magic = good.clone();
        bad_payload_magic[0] = b'X';
        assert!(matches!(
            Snapshot::parse(&bad_payload_magic),
            Err(SnapshotError::BadPayloadMagic)
        ));

        let mut bad_payload_format = good.clone();
        bad_payload_format[16..20].copy_from_slice(&3u32.to_le_bytes());
        assert!(matches!(
            Snapshot::parse(&bad_payload_format),
            Err(SnapshotError::UnsupportedPayloadFormat { found: 3 })
        ));

        assert!(matches!(
            Snapshot::parse(&good[..20]),
            Err(SnapshotError::Truncated("header"))
        ));
        let mut truncated_manifest = good.clone();
        let manifest_len = 16 + 4 + 4 + 4 + 4;
        truncated_manifest.truncate(manifest_len + 5);
        assert!(matches!(
            Snapshot::parse(&truncated_manifest),
            Err(SnapshotError::Truncated("manifest"))
        ));

        let mut invalid_manifest = payload(r#"{"name":"demo"}"#, &[("src/main.js", 1, b"x")]);
        let error = match Snapshot::parse(&invalid_manifest) {
            Ok(_) => panic!("a partial manifest must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("invalid snapshot manifest"), "{error}");
        invalid_manifest = payload(&manifest_with("true"), &[("src/main.js", 1, b"x")]);
        assert!(Snapshot::parse(&invalid_manifest).is_ok());
    }

    #[test]
    fn rejects_malformed_file_tables() {
        let error = match Snapshot::parse(&payload(MANIFEST, &[("b/two.js", 1, b"y"), ("a/one.js", 1, b"x")])) {
            Ok(_) => panic!("an unsorted table must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("sorted"), "{error}");

        let error = match Snapshot::parse(&payload(MANIFEST, &[("../evil.js", 1, b"x")])) {
            Ok(_) => panic!("an escaping path must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("canonical path"), "{error}");

        let good = payload(MANIFEST, &[("src/main.js", 1, b"x")]);
        let table_start = 16 + 4 + 4 + 4 + 4 + MANIFEST.len();
        let kind_at = table_start + 4 + "src/main.js".len();

        let mut bad_kind = good.clone();
        bad_kind[kind_at] = 9;
        let error = match Snapshot::parse(&bad_kind) {
            Ok(_) => panic!("an unknown kind must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("unknown kind 9"), "{error}");

        let mut bad_flags = good.clone();
        bad_flags[kind_at + 1] = 1;
        let error = match Snapshot::parse(&bad_flags) {
            Ok(_) => panic!("non-zero entry flags must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("unsupported flags"), "{error}");

        let mut bad_reserved = good.clone();
        bad_reserved[kind_at + 2] = 1;
        let error = match Snapshot::parse(&bad_reserved) {
            Ok(_) => panic!("non-zero entry reserved bytes must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("reserved"), "{error}");

        let offset_at = kind_at + 4;
        let mut misaligned = good.clone();
        let offset = u64::from_le_bytes([
            misaligned[offset_at],
            misaligned[offset_at + 1],
            misaligned[offset_at + 2],
            misaligned[offset_at + 3],
            misaligned[offset_at + 4],
            misaligned[offset_at + 5],
            misaligned[offset_at + 6],
            misaligned[offset_at + 7],
        ]);
        misaligned[offset_at..offset_at + 8].copy_from_slice(&(offset + 1).to_le_bytes());
        let error = match Snapshot::parse(&misaligned) {
            Ok(_) => panic!("a misaligned offset must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("aligned offset"), "{error}");

        let mut extends = good.clone();
        let size_at = offset_at + 8;
        extends[size_at..size_at + 8].copy_from_slice(&(good.len() as u64).to_le_bytes());
        let error = match Snapshot::parse(&extends) {
            Ok(_) => panic!("an entry past the payload end must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("past the payload end"), "{error}");

        let error = match Snapshot::parse(&payload(
            &manifest_with("true").replace("src/main.js", "src/missing.js"),
            &[("src/main.js", 1, b"x")],
        )) {
            Ok(_) => panic!("a missing entry must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("not in the file table"), "{error}");
        let error = match Snapshot::parse(&payload(MANIFEST, &[("src/main.js", 4, b"x")])) {
            Ok(_) => panic!("a non-JS entry must fail"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("not a JavaScript module"), "{error}");
    }

    #[test]
    fn into_bundle_resolves_the_fs_root_and_keeps_argv() {
        let fs_payload = payload(&manifest_with(r#""data""#), &[("src/main.js", 1, b"x")]);
        let snapshot = match Snapshot::parse(&fs_payload) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("parse failed: {error}"),
        };
        let bundle = snapshot.into_bundle(Path::new("/apps/demo"), vec!["demo".to_owned(), "--flag".to_owned()]);
        assert_eq!(
            bundle.fs(),
            &FsCapability::Rooted(PathBuf::from("/apps/demo").join("data"))
        );
        assert_eq!(bundle.argv(), ["demo", "--flag"]);
        assert_eq!(bundle.entry(), "src/main.js");
        assert_eq!(bundle.files().len(), 1);

        let storage_payload = payload(
            &manifest_with_storage("false", r#""cache""#),
            &[("src/main.js", 1, b"x")],
        );
        let snapshot = match Snapshot::parse(&storage_payload) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("parse failed: {error}"),
        };
        let bundle = snapshot.into_bundle(Path::new("/apps/demo"), Vec::new());
        assert_eq!(
            bundle.storage(),
            &StorageCapability::Persistent(PathBuf::from("/apps/demo").join("cache"))
        );

        let net_payload = payload(
            r#"{"name":"demo","version":"0.1.0","entry":"src/main.js","capabilities":{"fs":false,"storage":false,"net":["api.example.com"]},"build":{"cli":"0.1.0","slag_rev":"rev","target":"triple"}}"#,
            &[("src/main.js", 1, b"x")],
        );
        let snapshot = match Snapshot::parse(&net_payload) {
            Ok(snapshot) => snapshot,
            Err(error) => panic!("parse failed: {error}"),
        };
        let bundle = snapshot.into_bundle(Path::new("/apps/demo"), Vec::new());
        assert_eq!(
            bundle.net(),
            &NetCapability::AllowList(vec!["api.example.com".to_owned()])
        );
    }
}
