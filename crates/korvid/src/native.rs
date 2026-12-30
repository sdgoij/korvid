//! Native asset descriptors shared by disk configs, compiled snapshots and the
//! runtime (ADR 027, docs/native-packages.md).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Lowercase SHA-256 hex digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a native asset is, for adapters and the N-API bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NativeAssetKind {
    /// A Node-API `.node` addon.
    NodeAddon,
    /// A shared library loaded by an adapter.
    DynamicLibrary,
    /// A packaged executable.
    Executable,
    /// Opaque data files.
    Data,
    /// A WebAssembly module.
    Wasm,
}

impl NativeAssetKind {
    /// The snapshot native table kind byte.
    pub fn code(self) -> u8 {
        match self {
            NativeAssetKind::NodeAddon => 1,
            NativeAssetKind::DynamicLibrary => 2,
            NativeAssetKind::Executable => 3,
            NativeAssetKind::Data => 4,
            NativeAssetKind::Wasm => 5,
        }
    }

    /// Decode a snapshot native table kind byte.
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(NativeAssetKind::NodeAddon),
            2 => Some(NativeAssetKind::DynamicLibrary),
            3 => Some(NativeAssetKind::Executable),
            4 => Some(NativeAssetKind::Data),
            5 => Some(NativeAssetKind::Wasm),
            _ => None,
        }
    }

    /// The human-readable kind name used in diagnostics.
    pub fn name(self) -> &'static str {
        match self {
            NativeAssetKind::NodeAddon => "node-addon",
            NativeAssetKind::DynamicLibrary => "dynamic-library",
            NativeAssetKind::Executable => "executable",
            NativeAssetKind::Data => "data",
            NativeAssetKind::Wasm => "wasm",
        }
    }
}

/// The target a native asset was selected for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeTarget {
    pub triple: String,
    pub os: String,
    pub cpu: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub libc: Option<String>,
}

impl NativeTarget {
    /// The target this runner was built for.
    pub fn current() -> Self {
        let triple = env!("KORVID_HOST_TARGET").to_owned();
        let os = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            other => other,
        }
        .to_owned();
        let cpu = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "x86" => "ia32",
            "aarch64" => "arm64",
            other => other,
        }
        .to_owned();
        let libc = if os == "linux" {
            Some(if cfg!(target_env = "musl") { "musl" } else { "glibc" }.to_owned())
        } else {
            None
        };
        Self { triple, os, cpu, libc }
    }

    /// Whether this asset target is compatible with the running target.
    pub fn matches_current(&self) -> bool {
        let current = Self::current();
        self.os == current.os
            && self.cpu == current.cpu
            && match (&self.libc, &current.libc) {
                (Some(left), Some(right)) => left == right,
                _ => true,
            }
    }
}

/// One packaged native asset: a virtual-store path, metadata and its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeAsset {
    /// Project-relative virtual-store path (canonical, `/` separators).
    pub path: String,
    /// Locked package key (`name@version`).
    pub package: String,
    pub kind: NativeAssetKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<NativeTarget>,
    /// Lowercase SHA-256 hex digest of the asset bytes.
    pub digest: String,
    /// Absolute extracted store path for disk runs; absent in compiled snapshots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<PathBuf>,
}

impl NativeAsset {
    /// Whether `digest` looks like a lowercase SHA-256 hex digest.
    pub fn digest_is_well_formed(&self) -> bool {
        self.digest.len() == 64
            && self
                .digest
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }
}

/// A native asset together with its verified bytes, held by a [`Bundle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAssetFile {
    pub asset: NativeAsset,
    pub bytes: Vec<u8>,
}
