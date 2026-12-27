//! Basic-mode builds: `[runner][payload][footer]` (ADR 007/008/005).

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::compile::{self, CompileError};
use crate::full::{self, Profile};
use crate::manifest::Mode;
use crate::project::{Project, ProjectError};
use crate::runners;
use crate::snapshot::{self, SnapshotError};

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    pub target: Option<String>,
    pub out: Option<PathBuf>,
    pub quiet: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltApp {
    pub path: PathBuf,
    pub mode: &'static str,
    pub target: String,
    pub files: usize,
    pub runner_len: usize,
    pub payload_len: usize,
    pub output_len: usize,
}

#[derive(Debug, Error)]
pub enum BuildError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    #[error(transparent)]
    Compile(#[from] CompileError),
    #[error("`--profile` only applies to full mode")]
    ProfileRequiresFull,
    #[error("invalid `[full] host` crate at `{path}`: {reason}")]
    HostCrate { path: PathBuf, reason: String },
    #[error("invalid `[full] korvid` path `{path}`: {reason}")]
    KorvidPath { path: PathBuf, reason: String },
    #[error("cannot start cargo: {source}")]
    CargoSpawn {
        #[source]
        source: std::io::Error,
    },
    #[error("{0}")]
    CargoFailed(String),
    #[error("cargo did not produce the host binary at `{path}`")]
    MissingHostBinary { path: PathBuf },
    #[error(
        "no embedded runner for target `{target}`; embedded runners: {embedded}; rebuild the CLI with KORVID_RUNNERS_DIR or use `--mode full`"
    )]
    MissingRunner { target: String, embedded: String },
    #[error("cannot create `{path}`: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot write `{path}`: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot read `{path}`: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot set the executable bit on `{path}`: {source}")]
    Permissions {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot run `{path}`: {source}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot wait for `{path}`: {source}")]
    Wait {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl BuildError {
    /// A missing-runner message shared by `build`, `run` and `dev`.
    pub fn missing_runner(target: &str) -> Self {
        let targets = runners::embedded_targets();
        let embedded = if targets.is_empty() {
            "none".to_owned()
        } else {
            targets.join(", ")
        };
        BuildError::MissingRunner {
            target: target.to_owned(),
            embedded,
        }
    }
}

/// Build the app in the mode its manifest resolves to (or `requested`), using
/// the embedded runner for basic mode and Cargo for full mode.
pub fn build_project(
    project: &Project,
    options: &BuildOptions,
    requested: Option<Mode>,
    profile: Option<Profile>,
) -> Result<BuiltApp, BuildError> {
    match project.manifest.resolved_mode(requested) {
        Mode::Full => full::build_full(project, options, profile.unwrap_or(Profile::Release)),
        Mode::Basic | Mode::Auto => {
            if profile.is_some() {
                return Err(BuildError::ProfileRequiresFull);
            }
            build_basic(project, options)
        }
    }
}

/// Build a basic-mode executable using the embedded runner for the target.
pub fn build_basic(project: &Project, options: &BuildOptions) -> Result<BuiltApp, BuildError> {
    let target = options
        .target
        .clone()
        .unwrap_or_else(|| runners::host_target().to_owned());
    let runner = runners::runner_for(&target).ok_or_else(|| BuildError::missing_runner(&target))?;
    build_with_runner(project, &target, options.out.as_deref(), runner)
}

/// Build a basic-mode executable with explicit runner bytes (tests and the
/// `dev` runner path share this core).
pub fn build_with_runner(
    project: &Project,
    target: &str,
    out: Option<&Path>,
    runner: &[u8],
) -> Result<BuiltApp, BuildError> {
    let program = compile::compile_project(project)?;
    let snapshot = snapshot::encode_snapshot(project, target, Some(&program))?;
    let payload_len = snapshot.len() - snapshot::FOOTER_LEN;
    let path = output_path(project, target, out);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| BuildError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut bytes = Vec::with_capacity(runner.len() + snapshot.len());
    bytes.extend_from_slice(runner);
    bytes.extend_from_slice(&snapshot);
    std::fs::write(&path, &bytes).map_err(|source| BuildError::Write {
        path: path.clone(),
        source,
    })?;
    set_executable(&path)?;
    Ok(BuiltApp {
        path,
        mode: "basic",
        target: target.to_owned(),
        files: project.files.len(),
        runner_len: runner.len(),
        payload_len,
        output_len: bytes.len(),
    })
}

/// The output path for a packaged app: `--out` (resolved against the project
/// root), or `dist/<name>[.exe]` for the target platform.
pub(crate) fn output_path(project: &Project, target: &str, out: Option<&Path>) -> PathBuf {
    match out {
        Some(out) if out.is_absolute() => out.to_path_buf(),
        Some(out) => project.root.join(out),
        None => project
            .root
            .join("dist")
            .join(runners::artifact_file_name(&project.manifest.package.name, target)),
    }
}

/// The human-readable build summary printed unless `--quiet`.
pub fn summary(built: &BuiltApp) -> String {
    format!(
        "built {} ({}, {})\n  {} files, runner {} bytes, payload {} bytes, output {} bytes",
        built.path.display(),
        built.mode,
        built.target,
        built.files,
        built.runner_len,
        built.payload_len,
        built.output_len
    )
}

/// Write `[payload][footer]` for `dev`.
pub fn write_snapshot(project: &Project, target: &str, path: &Path) -> Result<usize, BuildError> {
    let snapshot = snapshot::encode_snapshot(project, target, None)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| BuildError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(path, &snapshot).map_err(|source| BuildError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(snapshot.len())
}

/// The host runner binary for `dev` and `test`: an embedded runner extracted to
/// the cache in basic mode, or a Cargo dev build of the host crate in full
/// mode.
pub(crate) fn host_runner(project: &Project, resolved: Mode, cache: &Path, quiet: bool) -> Result<PathBuf, BuildError> {
    if resolved == Mode::Full {
        return full::build_host(project, Profile::Dev, quiet);
    }
    let target = runners::host_target();
    let runner = runners::runner_for(target).ok_or_else(|| BuildError::missing_runner(target))?;
    let runner_path = cache
        .join("runner")
        .join(snapshot::CLI_VERSION)
        .join(target)
        .join(runners::artifact_file_name("runner", target));
    ensure_runner(&runner_path, runner)?;
    Ok(runner_path)
}

/// Extract an embedded runner for `dev`, rewriting it only when the bytes
/// differ from the cached copy.
pub fn ensure_runner(path: &Path, runner: &[u8]) -> Result<(), BuildError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| BuildError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let current = std::fs::read(path).ok();
    if current.as_deref() != Some(runner) {
        std::fs::write(path, runner).map_err(|source| BuildError::Write {
            path: path.to_path_buf(),
            source,
        })?;
    }
    set_executable(path)
}

#[cfg(unix)]
pub(crate) fn set_executable(path: &Path) -> Result<(), BuildError> {
    use std::os::unix::fs::PermissionsExt;
    let mut permissions = std::fs::metadata(path)
        .map_err(|source| BuildError::Read {
            path: path.to_path_buf(),
            source,
        })?
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).map_err(|source| BuildError::Permissions {
        path: path.to_path_buf(),
        source,
    })
}

#[cfg(not(unix))]
pub(crate) fn set_executable(_path: &Path) -> Result<(), BuildError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::project::FileKind;
    use std::path::Path;

    fn project(root: &Path) -> Project {
        let manifest = match Manifest::parse("[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n") {
            Ok(manifest) => manifest,
            Err(error) => panic!("fixture manifest: {error}"),
        };
        Project {
            root: root.to_path_buf(),
            manifest,
            files: vec![crate::project::FileEntry {
                path: "src/main.js".to_owned(),
                kind: FileKind::Js,
                bytes: b"export default function main() {}".to_vec(),
            }],
        }
    }

    #[test]
    fn writes_runner_payload_and_footer_to_dist() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let built = build_with_runner(&project(dir.path()), "x86_64-unknown-linux-gnu", None, b"RUNNER")
            .map_err(|error| error.to_string())?;
        assert_eq!(built.path, dir.path().join("dist").join("demo"));
        assert_eq!(built.mode, "basic");
        assert_eq!(built.runner_len, 6);
        assert_eq!(built.files, 1);
        let bytes = std::fs::read(&built.path).map_err(|error| error.to_string())?;
        assert_eq!(bytes.len(), built.output_len);
        assert_eq!(&bytes[..6], b"RUNNER");
        assert_eq!(bytes.len(), 6 + built.payload_len + snapshot::FOOTER_LEN);
        let footer = &bytes[bytes.len() - snapshot::FOOTER_LEN..];
        assert_eq!(&footer[..16], snapshot::FOOTER_MAGIC);
        assert_eq!(
            u64::from_le_bytes([
                footer[28], footer[29], footer[30], footer[31], footer[32], footer[33], footer[34], footer[35]
            ]) as usize,
            built.payload_len
        );
        Ok(())
    }

    #[test]
    fn windows_targets_get_an_exe_suffix_and_out_overrides_the_path() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let windows = build_with_runner(&project(dir.path()), "x86_64-pc-windows-msvc", None, b"R")
            .map_err(|error| error.to_string())?;
        assert_eq!(windows.path, dir.path().join("dist").join("demo.exe"));
        let custom = build_with_runner(
            &project(dir.path()),
            "x86_64-pc-windows-msvc",
            Some(Path::new("custom/out.bin")),
            b"R",
        )
        .map_err(|error| error.to_string())?;
        assert_eq!(custom.path, dir.path().join("custom").join("out.bin"));
        assert!(custom.path.exists());
        Ok(())
    }

    #[test]
    fn missing_runner_and_profile_rules_follow_the_resolved_mode() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let project = project(dir.path());
        let options = BuildOptions {
            target: Some("riscv64-unknown-none".to_owned()),
            out: None,
            quiet: false,
        };
        let error = match build_basic(&project, &options) {
            Ok(_) => panic!("a missing embedded runner must fail"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("riscv64-unknown-none"), "{text}");
        assert!(text.contains("--mode full"), "{text}");

        let error = match build_project(&project, &BuildOptions::default(), None, Some(Profile::Release)) {
            Ok(_) => panic!("--profile on a basic build must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, BuildError::ProfileRequiresFull));

        let mut full = project;
        full.manifest.full = Some(crate::manifest::FullSection {
            host: Some("rust".to_owned()),
            ..Default::default()
        });
        let error = match build_project(&full, &BuildOptions::default(), None, None) {
            Ok(_) => panic!("a missing host crate must fail before cargo runs"),
            Err(error) => error,
        };
        assert!(matches!(error, BuildError::HostCrate { .. }), "{error}");
    }

    #[test]
    fn ensure_runner_writes_only_when_the_bytes_differ() -> Result<(), String> {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => return Err(format!("temp dir: {error}")),
        };
        let path = dir.path().join("runner").join("runner");
        ensure_runner(&path, b"one").map_err(|error| error.to_string())?;
        assert_eq!(std::fs::read(&path).map_err(|error| error.to_string())?, b"one");
        ensure_runner(&path, b"two").map_err(|error| error.to_string())?;
        assert_eq!(std::fs::read(&path).map_err(|error| error.to_string())?, b"two");
        Ok(())
    }
}
