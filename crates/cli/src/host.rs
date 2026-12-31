//! Host plugin builds (ADR 015): generate a host crate under
//! `target/korvid/host/` that links the project's plugin crate, build it with
//! Cargo (caching under `target/korvid/plugin/`) and append the compiled
//! snapshot to a copy of the produced binary (ADR 017).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::build::{self, BuildError, BuildOptions, BuiltApp};
use crate::plugin::{normalize_path, path_string, toml_literal};
use crate::project::Project;
use crate::runners;
use crate::snapshot;

/// The Cargo profile used to build the generated host crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Profile {
    /// Debug build (`--profile dev`, used by `dev`).
    Dev,
    /// Optimised build (the default for `korvid build`).
    #[default]
    Release,
}

impl Profile {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "dev" => Some(Profile::Dev),
            "release" => Some(Profile::Release),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Profile::Dev => "dev",
            Profile::Release => "release",
        }
    }

    pub fn directory(self) -> &'static str {
        match self {
            Profile::Dev => "debug",
            Profile::Release => "release",
        }
    }
}

/// The generated host crate's Node-API export list (ADR 027): on Unix targets
/// the host executable must export the same symbols the `korvid` crate's
/// Windows `.drectve` directives export.
const NAPI_EXPORTS: &str = include_str!("../../korvid/napi_exports.txt");

/// The active export list for a plugin whose `korvid` dependency enables
/// Node-API up to `version`: one symbol per line, without the version
/// sections.
fn napi_exports(version: u32) -> String {
    let mut active = 0u32;
    let mut out = String::new();
    for line in NAPI_EXPORTS.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(section) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            active = section
                .strip_prefix("napi")
                .and_then(|value| value.parse::<u32>().ok())
                .unwrap_or_else(|| panic!("unknown Node-API export section `{line}`"));
            continue;
        }
        assert!(active != 0, "Node-API export `{line}` has no [napiN] section");
        if active <= version {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

const HOST_BUILD_SCRIPT: &str = r#"use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=napi_exports.txt");
    let target = env::var("TARGET").unwrap_or_default();
    if target.contains("windows") {
        return;
    }
    let manifest_dir = match env::var("CARGO_MANIFEST_DIR") {
        Ok(dir) => PathBuf::from(dir),
        Err(error) => panic!("CARGO_MANIFEST_DIR is not set: {error}"),
    };
    let exports_path = manifest_dir.join("napi_exports.txt");
    let out_dir = match env::var_os("OUT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => panic!("OUT_DIR is not set"),
    };
    let text = match fs::read_to_string(&exports_path) {
        Ok(text) => text,
        Err(error) => panic!("cannot read {}: {error}", exports_path.display()),
    };
    let names: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect();
    if names.is_empty() {
        return;
    }
    if target.contains("apple") {
        let list_path = out_dir.join("napi_exports_list");
        let mut list = String::new();
        for name in &names {
            list.push('_');
            list.push_str(name);
            list.push('\n');
        }
        if let Err(error) = fs::write(&list_path, list) {
            panic!("cannot write exported symbol list: {error}");
        }
        println!(
            "cargo:rustc-link-arg=-Wl,-exported_symbols_list,{}",
            list_path.display()
        );
    } else if target.contains("linux") || target.contains("freebsd") {
        println!("cargo:rustc-link-arg=-Wl,--export-dynamic");
    }
}
"#;

const HOST_MAIN_TEMPLATE: &str = "fn main() -> std::process::ExitCode {\n    std::process::ExitCode::from(korvid::runner::run_packaged_with_plugin({plugin}()))\n}\n";
const HOST_DEV_MAIN_TEMPLATE: &str = "fn main() -> std::process::ExitCode {\n    std::process::ExitCode::from(korvid::runner::run_dev_with_plugin({plugin}()))\n}\n";

/// The generated host crate and the Cargo invocation that builds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostCrate {
    pub dir: PathBuf,
    pub manifest_path: PathBuf,
    pub main_path: PathBuf,
    pub dev_main_path: PathBuf,
    pub target_dir: PathBuf,
    pub target: String,
    pub profile: Profile,
    pub changed: bool,
}

impl HostCrate {
    /// Cargo arguments for `cargo <args>` building the requested bin, with an
    /// explicit `--target` and a project-local `--target-dir` so dependencies
    /// are cached in the project.
    pub fn cargo_args(&self, bin: &str, quiet: bool) -> Vec<OsString> {
        let mut args: Vec<OsString> = vec![
            "build".into(),
            "--manifest-path".into(),
            self.manifest_path.clone().into_os_string(),
            "--bin".into(),
            bin.into(),
            "--target".into(),
            self.target.clone().into(),
            "--target-dir".into(),
            self.target_dir.clone().into_os_string(),
        ];
        if self.profile == Profile::Release {
            args.push("--release".into());
        }
        if quiet {
            args.push("--quiet".into());
        }
        args
    }

    /// Where Cargo writes the requested host binary for this crate.
    pub fn artifact_path(&self, bin: &str) -> PathBuf {
        self.target_dir
            .join(&self.target)
            .join(self.profile.directory())
            .join(runners::artifact_file_name(bin, &self.target))
    }
}

/// Write `target/korvid/host/Cargo.toml` and `src/main.rs` for a project's
/// host plugin. Existing files are rewritten only when their content changes
/// so Cargo's fingerprints stay valid between JS-only builds.
pub fn generate(project: &Project, profile: Profile, target: &str) -> Result<HostCrate, BuildError> {
    let plugin = project.plugin()?.ok_or_else(|| BuildError::MissingPlugin {
        name: project.manifest.package.name.clone(),
    })?;
    let dir = project.root.join("target").join("korvid").join("host");
    let manifest_path = dir.join("Cargo.toml");
    let main_path = dir.join("src").join("main.rs");
    let dev_main_path = dir.join("src").join("dev.rs");

    let plugin_dir = normalize_path(&plugin.dir);
    let plugin_dependency = format!(
        "{} = {{ package = {}, path = {} }}\n",
        plugin.extern_name,
        toml_literal(&plugin.package_name),
        toml_literal(&path_string(&plugin_dir))
    );
    let cargo_toml = format!(
        "# Generated by korvid for host plugin builds; regenerated by `korvid build`.\n[workspace]\n\n[package]\nname = \"korvid-host\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[[bin]]\nname = \"host\"\npath = \"src/main.rs\"\n\n[[bin]]\nname = \"host-dev\"\npath = \"src/dev.rs\"\n\n[dependencies]\n{}\n{plugin_dependency}",
        plugin.dependency_line()
    );
    let main = HOST_MAIN_TEMPLATE.replace("{plugin}", &plugin.plugin_path());
    let dev_main = HOST_DEV_MAIN_TEMPLATE.replace("{plugin}", &plugin.plugin_path());
    let changed_manifest = write_if_changed(&manifest_path, &cargo_toml)?;
    let changed_main = write_if_changed(&main_path, &main)?;
    let changed_dev_main = write_if_changed(&dev_main_path, &dev_main)?;
    let changed_build = write_if_changed(&dir.join("build.rs"), HOST_BUILD_SCRIPT)?;
    let exports = napi_exports(plugin.napi_version());
    let changed_exports = write_if_changed(&dir.join("napi_exports.txt"), &exports)?;
    Ok(HostCrate {
        dir,
        manifest_path,
        main_path,
        dev_main_path,
        target_dir: project.root.join("target").join("korvid").join("plugin"),
        target: target.to_owned(),
        profile,
        changed: changed_manifest || changed_main || changed_dev_main || changed_build || changed_exports,
    })
}

pub(crate) fn write_if_changed(path: &Path, content: &str) -> Result<bool, BuildError> {
    if let Ok(existing) = std::fs::read_to_string(path)
        && existing == content
    {
        return Ok(false);
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| BuildError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    std::fs::write(path, content).map_err(|source| BuildError::Write {
        path: path.to_path_buf(),
        source,
    })?;
    Ok(true)
}

fn run_cargo_build(host: &HostCrate, bin: &str, quiet: bool) -> Result<(), BuildError> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
    let status = Command::new(&cargo)
        .args(host.cargo_args(bin, quiet))
        .status()
        .map_err(|source| BuildError::CargoSpawn { source })?;
    if status.success() {
        Ok(())
    } else {
        let message = match status.code() {
            Some(code) => format!("cargo build failed with exit code {code}"),
            None => "cargo build was terminated by a signal".to_owned(),
        };
        Err(BuildError::CargoFailed(message))
    }
}

/// Generate and build the host crate for the host target, returning the path
/// of Cargo's host binary (which is never modified).
pub fn build_plugin_host(project: &Project, profile: Profile, quiet: bool) -> Result<PathBuf, BuildError> {
    let target = runners::host_target().to_owned();
    let host = generate(project, profile, &target)?;
    run_cargo_build(&host, "host-dev", quiet)?;
    let artifact = host.artifact_path("host-dev");
    if !artifact.exists() {
        return Err(BuildError::MissingHostBinary { path: artifact });
    }
    Ok(artifact)
}

/// `korvid build` for a host plugin project: generate, build, copy the host
/// binary to the output path and append the compiled snapshot.
pub fn build_plugin(project: &Project, options: &BuildOptions, profile: Profile) -> Result<BuiltApp, BuildError> {
    let target = options
        .target
        .clone()
        .unwrap_or_else(|| runners::host_target().to_owned());
    let host = generate(project, profile, &target)?;
    run_cargo_build(&host, "host", options.quiet)?;
    let artifact = host.artifact_path("host");
    if !artifact.exists() {
        return Err(BuildError::MissingHostBinary { path: artifact });
    }
    let mut built = package(project, &target, &artifact, options.out.as_deref())?;
    build::apply_signing(&mut built, &options.signing)?;
    Ok(built)
}

/// Copy a built host binary to the output path and append `[payload][footer]`.
pub fn package(
    project: &Project,
    target: &str,
    host_binary: &Path,
    out: Option<&Path>,
) -> Result<BuiltApp, BuildError> {
    let binary = std::fs::read(host_binary).map_err(|source| BuildError::Read {
        path: host_binary.to_path_buf(),
        source,
    })?;
    let program = crate::compile::compile_project(project)?;
    let snapshot = snapshot::encode_snapshot(project, target, Some(&program))?;
    let payload_len = snapshot.len() - snapshot::FOOTER_LEN;
    let path = build::output_path(project, target, out);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|source| BuildError::CreateDir {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let mut bytes = Vec::with_capacity(binary.len() + snapshot.len());
    bytes.extend_from_slice(&binary);
    bytes.extend_from_slice(&snapshot);
    std::fs::write(&path, &bytes).map_err(|source| BuildError::Write {
        path: path.clone(),
        source,
    })?;
    build::set_executable(&path)?;
    let native_assets = project.native_assets.len();
    let native_bytes = project
        .native_assets
        .iter()
        .fold(0usize, |total, asset| total.saturating_add(asset.bytes.len()));
    Ok(BuiltApp {
        path,
        host: "plugin",
        target: target.to_owned(),
        files: project.files.len(),
        native_assets,
        native_bytes,
        runner_len: binary.len(),
        payload_len,
        output_len: bytes.len(),
        signed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::Manifest;
    use crate::project::FileKind;

    fn write(path: &Path, content: &str) {
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            panic!("create {}: {error}", parent.display());
        }
        if let Err(error) = std::fs::write(path, content) {
            panic!("write {}: {error}", path.display());
        }
    }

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

    fn seed_plugin(root: &Path) {
        write(
            &root.join("korvid").join("Cargo.toml"),
            "[package]\nname = \"korvid\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\" }\n",
        );
    }

    #[test]
    fn generates_a_host_crate_that_links_the_plugin_and_mirrors_korvid() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_plugin(root);
        let project = project(root);
        let host = generate(&project, Profile::Release, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        assert_eq!(host.dir, root.join("target").join("korvid").join("host"));
        assert_eq!(host.target_dir, root.join("target").join("korvid").join("plugin"));
        assert_eq!(host.profile, Profile::Release);
        assert!(host.changed, "the first generation writes both files");
        let manifest = std::fs::read_to_string(&host.manifest_path).map_err(|error| error.to_string())?;
        assert!(manifest.contains("[workspace]"), "{manifest}");
        assert!(manifest.contains("name = \"korvid-host\""), "{manifest}");
        assert!(manifest.contains("name = \"host\""), "{manifest}");
        assert!(manifest.contains("korvid = { path = "), "{manifest}");
        assert!(
            manifest.contains("demo_plugin = { package = \"demo-plugin\", path = "),
            "{manifest}"
        );
        let main = std::fs::read_to_string(&host.main_path).map_err(|error| error.to_string())?;
        assert!(
            main.contains("korvid::runner::run_packaged_with_plugin(demo_plugin::korvid_plugin())"),
            "{main}"
        );
        let dev_main = std::fs::read_to_string(&host.dev_main_path).map_err(|error| error.to_string())?;
        assert!(
            dev_main.contains("korvid::runner::run_dev_with_plugin(demo_plugin::korvid_plugin())"),
            "{dev_main}"
        );
        assert!(manifest.contains("name = \"host-dev\""), "{manifest}");
        let again = generate(&project, Profile::Dev, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        assert!(!again.changed, "unchanged sources must not rewrite the crate");
        Ok(())
    }

    #[test]
    fn generated_host_strips_the_optional_korvid_flag_for_its_own_dependency() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(
            &root.join("korvid").join("Cargo.toml"),
            "[package]\nname = \"korvid\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[features]\ndefault = [\"static-host\"]\nstatic-host = [\"dep:korvid\"]\n\n[dependencies]\nkorvid = { path = \"korvid\", optional = true }\n",
        );
        let project = project(root);
        let host = generate(&project, Profile::Dev, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        let manifest = std::fs::read_to_string(&host.manifest_path).map_err(|error| error.to_string())?;
        assert!(manifest.contains("korvid = { path = "), "{manifest}");
        assert!(!manifest.contains("optional = true"), "{manifest}");
        assert!(
            manifest.contains("demo_plugin = { package = \"demo-plugin\", path = "),
            "{manifest}"
        );
        Ok(())
    }

    #[test]
    fn napi_exports_select_symbols_by_version() {
        assert!(
            napi_exports(0).is_empty(),
            "a plugin without a napiN feature exports nothing"
        );
        let v8 = napi_exports(8);
        assert_eq!(v8.lines().count(), 145, "the Node-API 8 surface is 145 functions");
        assert!(v8.contains("napi_get_version"), "{v8}");
        assert!(!v8.contains("node_api_symbol_for"), "{v8}");
        assert_eq!(napi_exports(9).lines().count(), 149, "Node-API 9 adds four functions");
        assert_eq!(napi_exports(10).lines().count(), 155, "Node-API 10 adds six functions");
        assert!(napi_exports(10).contains("node_api_create_buffer_from_arraybuffer"));
    }

    #[test]
    fn generated_host_exports_follow_the_plugin_napi_feature() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(
            &root.join("korvid").join("Cargo.toml"),
            "[package]\nname = \"korvid\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write(
            &root.join("Cargo.toml"),
            "[package]\nname = \"demo-plugin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[dependencies]\nkorvid = { path = \"korvid\", features = [\"napi10\"] }\n",
        );
        let project = project(root);
        let host = generate(&project, Profile::Dev, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        let exports = std::fs::read_to_string(host.dir.join("napi_exports.txt")).map_err(|error| error.to_string())?;
        let names: Vec<&str> = exports.lines().collect();
        assert_eq!(names.len(), 155, "node_api10 exports the full Node-API 10 surface");
        assert!(names.contains(&"napi_get_version"), "baseline symbols are exported");
        assert!(
            names.contains(&"node_api_symbol_for"),
            "Node-API 9 symbols are exported"
        );
        assert!(
            names.contains(&"node_api_create_buffer_from_arraybuffer"),
            "Node-API 10 symbols are exported"
        );
        assert!(!exports.contains("[napi"), "the generated list is flat");
        Ok(())
    }

    #[test]
    fn requires_a_plugin_for_host_generation() {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let project = project(dir.path());
        let error = match generate(&project, Profile::Release, "x86_64-pc-windows-msvc") {
            Ok(_) => panic!("a project without Cargo.toml must fail"),
            Err(error) => error,
        };
        assert!(matches!(error, BuildError::MissingPlugin { .. }), "{error}");
    }

    #[test]
    fn cargo_args_use_the_project_target_dir_and_requested_profile() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        seed_plugin(root);
        let project = project(root);
        let release =
            generate(&project, Profile::Release, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        let args: Vec<String> = release
            .cargo_args("host", true)
            .into_iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--release".to_owned()), "{args:?}");
        assert!(args.contains(&"--quiet".to_owned()), "{args:?}");
        assert!(args.contains(&"host".to_owned()), "{args:?}");
        assert_eq!(
            release.artifact_path("host"),
            release
                .target_dir
                .join("x86_64-pc-windows-msvc")
                .join("release")
                .join("host.exe")
        );
        assert_eq!(
            release.artifact_path("host-dev"),
            release
                .target_dir
                .join("x86_64-pc-windows-msvc")
                .join("release")
                .join("host-dev.exe")
        );
        let dev = generate(&project, Profile::Dev, "x86_64-pc-windows-msvc").map_err(|error| error.to_string())?;
        let args: Vec<String> = dev
            .cargo_args("host-dev", false)
            .into_iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect();
        assert!(!args.contains(&"--release".to_owned()), "{args:?}");
        assert!(!args.contains(&"--quiet".to_owned()), "{args:?}");
        assert!(args.contains(&"host-dev".to_owned()), "{args:?}");
        Ok(())
    }
}
