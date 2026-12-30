//! Building an app: `[runner][payload][footer]` for the stock runner
//! (ADR 005/007) or a Cargo-built host plugin binary (ADR 015/017).

use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::compile::{self, CompileError};
use crate::host::{self, Profile};
use crate::project::{Project, ProjectError};
use crate::runners;
use crate::signing::{self, SignError, SigningConfig};
use crate::snapshot::{self, SnapshotError};

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    pub target: Option<String>,
    pub out: Option<PathBuf>,
    pub quiet: bool,
    pub signing: SigningConfig,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltApp {
    pub path: PathBuf,
    /// `stock` (the embedded runner) or `plugin` (a generated host crate).
    pub host: &'static str,
    pub target: String,
    pub files: usize,
    pub native_assets: usize,
    pub native_bytes: usize,
    pub runner_len: usize,
    pub payload_len: usize,
    pub output_len: usize,
    /// Signing description when the output was signed (`ad-hoc (macOS)` or
    /// `macOS identity ...` / `Windows certificate ...`).
    pub signed: Option<String>,
}

#[derive(Debug, Error)]
pub enum BuildError {
    #[error(transparent)]
    Project(#[from] ProjectError),
    #[error(transparent)]
    Snapshot(#[from] SnapshotError),
    #[error(transparent)]
    Compile(#[from] CompileError),
    #[error(transparent)]
    Signing(#[from] SignError),
    #[error("`--profile` only applies to a host plugin project (one with a root Cargo.toml)")]
    ProfileRequiresPlugin,
    #[error(
        "project `{name}` has no host plugin: add a root Cargo.toml with a library crate annotated `#[korvid::plugin]`, or use the stock runner"
    )]
    MissingPlugin { name: String },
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
        "plugin `{package}` has no `korvid-plugin` dependency; add `korvid-plugin` and `korvid_plugin::export_plugin!` to use `--dynamic-plugin`"
    )]
    MissingDynamicAbi { package: String },
    #[error("cargo did not produce the dynamic plugin library at `{path}`")]
    MissingDynamicLibrary { path: PathBuf },
    #[error(
        "no embedded runner for target `{target}`; embedded runners: {embedded}; build the CLI with that target's cross toolchain or add a host plugin (root Cargo.toml)"
    )]
    MissingRunner { target: String, embedded: String },
    #[error(
        "package `{package}` requires the `napi{required}` (or later) runner feature; the `{target}` runner was built without it"
    )]
    RunnerLacksNapi {
        package: String,
        target: String,
        required: u32,
    },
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

/// Build the app: a project carrying a host plugin (root Cargo.toml) builds
/// its generated host crate with Cargo; anything else uses the stock runner
/// embedded in the CLI.
pub fn build_project(
    project: &Project,
    options: &BuildOptions,
    profile: Option<Profile>,
) -> Result<BuiltApp, BuildError> {
    if project.plugin()?.is_some() {
        return host::build_plugin(project, options, profile.unwrap_or(Profile::Release));
    }
    if profile.is_some() {
        return Err(BuildError::ProfileRequiresPlugin);
    }
    build_stock(project, options)
}

/// Build a stock-runner executable using the embedded runner for the target.
pub fn build_stock(project: &Project, options: &BuildOptions) -> Result<BuiltApp, BuildError> {
    let target = options
        .target
        .clone()
        .unwrap_or_else(|| runners::host_target().to_owned());
    let runner = runners::runner_for(&target).ok_or_else(|| BuildError::missing_runner(&target))?;
    check_runner_napi(project, &target, runners::runner_napi_version(&target).unwrap_or(0))?;
    let mut built = build_with_runner(project, &target, options.out.as_deref(), runner)?;
    apply_signing(&mut built, &options.signing)?;
    Ok(built)
}

/// Sign a written output after `[runner][payload][footer]` is complete (ADR
/// 028). Appending the payload invalidates any pre-existing macOS signature.
pub(crate) fn apply_signing(built: &mut BuiltApp, config: &SigningConfig) -> Result<(), BuildError> {
    if let Some(plan) = signing::plan_signing(&built.path, &built.target, config)? {
        if signing::Platform::of(&built.target) == signing::Platform::Macos {
            let appended_len = built.output_len.saturating_sub(built.runner_len);
            signing::prepare_macos_output(&built.path, appended_len)?;
        }
        signing::execute(&plan, &built.path)?;
        built.signed = Some(plan.description);
    }
    Ok(())
}

/// Reject a `node_api` project when the selected runner lacks the required
/// Node-API runner feature (ADR 027).
pub(crate) fn check_runner_napi(project: &Project, target: &str, capability: u32) -> Result<(), BuildError> {
    let Some((package, required)) = crate::native::required_napi(&project.manifest) else {
        return Ok(());
    };
    if capability < required {
        return Err(BuildError::RunnerLacksNapi {
            package: package.to_owned(),
            target: target.to_owned(),
            required,
        });
    }
    Ok(())
}

/// Build a stock-runner executable with explicit runner bytes (tests and the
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
    let native_assets = project.native_assets.len();
    let native_bytes = project
        .native_assets
        .iter()
        .fold(0usize, |total, asset| total.saturating_add(asset.bytes.len()));
    Ok(BuiltApp {
        path,
        host: "stock",
        target: target.to_owned(),
        files: project.files.len(),
        native_assets,
        native_bytes,
        runner_len: runner.len(),
        payload_len,
        output_len: bytes.len(),
        signed: None,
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
    let native = if built.native_assets == 0 {
        String::new()
    } else {
        format!(", {} native assets ({} bytes)", built.native_assets, built.native_bytes)
    };
    let signed = match &built.signed {
        Some(description) => format!(", signed: {description}"),
        None => String::new(),
    };
    format!(
        "built {} ({}, {})\n  {} files{native}{signed}, runner {} bytes, payload {} bytes, output {} bytes",
        built.path.display(),
        built.host,
        built.target,
        built.files,
        built.runner_len,
        built.payload_len,
        built.output_len
    )
}

/// The host runner for `dev`/`test` on a host plugin project: a Cargo dev
/// build of the generated `host-dev` binary (ADR 023). Stock dev/test run in
/// process in the CLI and never touch a runner binary.
pub(crate) fn plugin_dev_host(project: &Project, quiet: bool) -> Result<PathBuf, BuildError> {
    host::build_plugin_host(project, Profile::Dev, quiet)
}

/// The dev-only dynamic plugin cdylib (ADR 024), copied to a fresh loaded
/// path before it is handed to the in-process host.
pub(crate) fn plugin_dynamic_dylib(project: &Project, quiet: bool) -> Result<PathBuf, BuildError> {
    crate::dynamic::build_dynamic_plugin(project, quiet)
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
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            store: None,
            native_assets: Vec::new(),
            node_env: ts::NodeEnv::Development,
        }
    }

    #[test]
    fn runner_napi_capability_is_checked_for_node_api_projects() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let mut project = project(dir.path());
        let manifest =
            match Manifest::parse("[package]\nname = \"demo\"\n[native.packages.addon-pkg]\nnode_api = true\n") {
                Ok(manifest) => manifest,
                Err(error) => panic!("fixture manifest: {error}"),
            };
        project.manifest = manifest;
        let error = match check_runner_napi(&project, "x86_64-pc-windows-msvc", 0) {
            Ok(()) => panic!("a runner without the bridge must reject a node_api project"),
            Err(error) => error,
        };
        match &error {
            BuildError::RunnerLacksNapi {
                package,
                target,
                required,
            } => {
                assert_eq!(package, "addon-pkg");
                assert_eq!(target, "x86_64-pc-windows-msvc");
                assert_eq!(*required, 8);
            }
            other => panic!("unexpected error: {other}"),
        }
        assert!(error.to_string().contains("napi8"), "{error}");
        assert!(check_runner_napi(&project, "x86_64-pc-windows-msvc", 8).is_ok());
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
        assert_eq!(built.host, "stock");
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
    fn stock_missing_runner_profile_and_plugin_rules() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let project = project(dir.path());
        let options = BuildOptions {
            target: Some("riscv64-unknown-none".to_owned()),
            out: None,
            quiet: false,
            signing: SigningConfig::default(),
        };
        let error = match build_stock(&project, &options) {
            Ok(_) => panic!("a missing embedded runner must fail"),
            Err(error) => error,
        };
        let text = error.to_string();
        assert!(text.contains("riscv64-unknown-none"), "{text}");
        assert!(text.contains("no embedded runner"), "{text}");
        assert!(text.contains("host plugin"), "{text}");

        let error = match build_project(&project, &BuildOptions::default(), Some(Profile::Release)) {
            Ok(_) => panic!("--profile on a stock build must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, BuildError::ProfileRequiresPlugin));

        if let Err(error) = std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"demo-host\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"missing-korvid\" }\n",
        ) {
            panic!("write Cargo.toml: {error}");
        }
        let error = match build_project(&project, &BuildOptions::default(), None) {
            Ok(_) => panic!("an invalid plugin crate must fail before cargo runs"),
            Err(error) => error,
        };
        assert!(
            matches!(error, BuildError::Project(crate::project::ProjectError::Plugin(_))),
            "{error}"
        );
        assert!(error.to_string().contains("Cargo.toml"), "{error}");
    }
}
