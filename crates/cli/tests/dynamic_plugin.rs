//! End-to-end dynamic plugin loading (ADR 024) without a GPUI window: build a
//! tiny `cdylib` against `korvid-plugin`, load it through the host loader and
//! drive its registered globals, module exports and launch hook through the
//! real Slag prelude with `Headless`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use korvid::dynamic::{DynamicPlugin, verify_library};
use korvid::{Bundle, Headless};
use serde_json::Value;

const APP: &str = r#"
import { div } from "korvid";
import { answer } from "dyn_mod";

export default async function main(app) {
  await app.openWindow({}, () => div()
    .child("value=" + dyn_value())
    .child("double=" + dyn_double(21))
    .child("answer=" + answer())
    .child("note=" + dyn_note));
}
"#;

fn bundle() -> Bundle {
    Bundle::new("src/main.js")
        .add_source("src/main.js", APP)
        .with_fs(korvid::FsCapability::Disabled)
}

fn parse(json: &str) -> Result<Value, String> {
    serde_json::from_str(json).map_err(|error| format!("tree is not valid JSON: {error}: {json}"))
}

fn texts(tree: &Value) -> Vec<String> {
    match tree["children"].as_array() {
        Some(children) => children.iter().filter_map(Value::as_str).map(str::to_owned).collect(),
        None => Vec::new(),
    }
}

fn render_texts(app: &Headless) -> Result<Vec<String>, String> {
    let window = app
        .window_ids()
        .into_iter()
        .next()
        .ok_or_else(|| "the app opened no window".to_owned())?;
    let tree = parse(&app.render(window)?)?;
    Ok(texts(&tree))
}

fn library_name(crate_name: &str) -> String {
    if cfg!(windows) {
        format!("{crate_name}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{crate_name}.dylib")
    } else {
        format!("lib{crate_name}.so")
    }
}

fn plugin_library_name() -> String {
    library_name("test_dyn_plugin")
}

fn plugin_source(marker: &str) -> String {
    format!(
        r#"use std::ffi::c_void;

use korvid_plugin::{{Plugin, PluginHost}};

struct Demo;

impl Plugin for Demo {{
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {{
        host.register_fn("dyn_value", 0, |call| Ok(call.value_string("{marker}")))?;
        host.register_fn("dyn_double", 1, |call| {{
            let value = call.arg(0).and_then(|arg| call.number_of(arg)).unwrap_or(0.0);
            Ok(call.value_number(value * 2.0))
        }})?;
        host.register_module("dyn_mod", |module| {{
            module.export_fn("answer", 0, |call| Ok(call.value_number(42.0)))?;
            Ok(())
        }})?;
        host.on_launch(|context| {{
            let value = context.value_string("note-{marker}");
            context.set_global("dyn_note", value)
        }})?;
        Ok(())
    }}
}}

korvid_plugin::export_plugin!(Demo, Demo);

#[unsafe(no_mangle)]
pub extern "C" fn korvid_plugin_metadata() -> *const korvid_plugin::PluginMetadata {{
    korvid_plugin::metadata_pointer()
}}

#[unsafe(no_mangle)]
pub extern "C" fn korvid_plugin_register(
    table: *const korvid_plugin::RegisterTable,
    host: *mut c_void,
) -> korvid_plugin::AbiStatus {{
    __korvid_plugin_register(table, host)
}}
"#
    )
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    std::fs::write(path, content).map_err(|error| format!("write {}: {error}", path.display()))
}

fn cargo() -> OsString {
    std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"))
}

fn plugin_api_path() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("plugin")
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("plugin"));
    let text = path.to_string_lossy().replace('\\', "/");
    text.strip_prefix("//?/").unwrap_or(&text).to_owned()
}

/// Write (or rewrite) a tiny plugin crate in `root`, build it as a cdylib and
/// copy the artifact to `root/loaded/<label>/<library>`.
fn build_plugin(root: &Path, label: &str, marker: &str) -> Result<PathBuf, String> {
    let manifest = format!(
        "[workspace]\n\n[package]\nname = \"test-dyn-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nkorvid-plugin = {{ path = {:?} }}\n",
        plugin_api_path()
    );
    write(&root.join("Cargo.toml"), &manifest)?;
    write(&root.join("src").join("lib.rs"), &plugin_source(marker))?;
    let target_dir = root.join("target");
    let output = Command::new(cargo())
        .args(["build", "--offline", "--quiet", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .arg("--lib")
        .arg("--target-dir")
        .arg(&target_dir)
        .output()
        .map_err(|error| format!("cannot run cargo: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo build failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let artifact = target_dir.join("debug").join(plugin_library_name());
    if !artifact.is_file() {
        return Err(format!("cargo did not produce `{}`", artifact.display()));
    }
    let loaded_dir = root.join("loaded").join(label);
    std::fs::create_dir_all(&loaded_dir).map_err(|error| format!("create {}: {error}", loaded_dir.display()))?;
    let destination = loaded_dir.join(plugin_library_name());
    std::fs::copy(&artifact, &destination).map_err(|error| format!("copy plugin library: {error}"))?;
    Ok(destination)
}

#[test]
fn a_dynamic_plugin_registers_and_reloads_without_linking_the_host() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path();
    let first = build_plugin(root, "one", "one")?;
    let dynamic = DynamicPlugin::new(&first);
    let factory = dynamic.factory();
    let host = factory().map_err(|error| format!("first factory: {error}"))?;
    let app_one = Headless::launch_with_host(&bundle(), host).map_err(|error| error.to_string())?;
    assert_eq!(
        render_texts(&app_one)?,
        vec!["value=one", "double=42", "answer=42", "note=note-one"]
    );

    let second = build_plugin(root, "two", "two")?;
    dynamic.set_path(&second);
    let host = factory().map_err(|error| format!("reloaded factory: {error}"))?;
    let app_two = Headless::launch_with_host(&bundle(), host).map_err(|error| error.to_string())?;
    assert_eq!(
        render_texts(&app_two)?,
        vec!["value=two", "double=42", "answer=42", "note=note-two"]
    );

    // The old realm's callbacks still point into the first library; it must
    // stay mapped while that realm exists (ADR 024).
    assert_eq!(
        render_texts(&app_one)?,
        vec!["value=one", "double=42", "answer=42", "note=note-one"]
    );
    Ok(())
}

#[test]
fn generated_wrapper_builds_and_loads_the_plugin_symbols() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path();
    write(
        &root.join("korvid.toml"),
        "[package]\nname = \"wrapper-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    )?;
    write(&root.join("src").join("main.js"), "export default function main() {}\n")?;
    write(
        &root.join("stub-korvid").join("Cargo.toml"),
        "[package]\nname = \"korvid\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )?;
    write(&root.join("stub-korvid").join("src").join("lib.rs"), "")?;
    let manifest = format!(
        "[package]\nname = \"wrapper-demo-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[dependencies]\nkorvid = {{ path = \"stub-korvid\" }}\nkorvid-plugin = {{ path = {:?} }}\n",
        plugin_api_path()
    );
    write(&root.join("Cargo.toml"), &manifest)?;
    write(
        &root.join("src").join("lib.rs"),
        r#"use korvid_plugin::{Plugin, PluginHost};

struct WrapperDemo;

impl Plugin for WrapperDemo {
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {
        host.register_fn("dyn_value", 0, |call| Ok(call.value_string("wrapped")))?;
        host.register_fn("dyn_double", 1, |call| {
            let value = call.arg(0).and_then(|arg| call.number_of(arg)).unwrap_or(0.0);
            Ok(call.value_number(value * 2.0))
        })?;
        host.register_module("dyn_mod", |module| {
            module.export_fn("answer", 0, |call| Ok(call.value_number(42.0)))?;
            Ok(())
        })?;
        host.on_launch(|context| {
            let value = context.value_string("note-wrapped");
            context.set_global("dyn_note", value)
        })?;
        Ok(())
    }
}

korvid_plugin::export_plugin!(WrapperDemo, WrapperDemo);
"#,
    )?;
    let project = cli::project::Project::load(root).map_err(|error| error.to_string())?;
    let library = cli::dynamic::build_dynamic_plugin(&project, true).map_err(|error| error.to_string())?;
    let dynamic = DynamicPlugin::new(library);
    let host = dynamic.factory()().map_err(|error| format!("factory: {error}"))?;
    let app = Headless::launch_with_host(&bundle(), host).map_err(|error| error.to_string())?;
    assert_eq!(
        render_texts(&app)?,
        vec!["value=wrapped", "double=42", "answer=42", "note=note-wrapped"]
    );
    Ok(())
}

#[test]
fn optional_static_korvid_is_not_compiled_by_the_dynamic_wrapper() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path();
    write(
        &root.join("korvid.toml"),
        "[package]\nname = \"optional-demo\"\nversion = \"0.1.0\"\nentry = \"src/main.js\"\n\n[build]\ninclude = [\"src/**\"]\n",
    )?;
    write(&root.join("src").join("main.js"), "export default function main() {}\n")?;
    // This stub would fail the build if the dynamic wrapper compiled `korvid`.
    write(
        &root.join("static-korvid").join("Cargo.toml"),
        "[package]\nname = \"korvid\"\nversion = \"0.0.0\"\nedition = \"2024\"\n",
    )?;
    write(
        &root.join("static-korvid").join("src").join("lib.rs"),
        "compile_error!(\"static korvid must not be compiled in the dynamic wrapper\");\n",
    )?;
    let manifest = format!(
        "[package]\nname = \"optional-demo-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[features]\ndefault = [\"static-host\"]\nstatic-host = [\"dep:korvid\"]\n\n[dependencies]\nkorvid = {{ path = \"static-korvid\", optional = true }}\nkorvid-plugin = {{ path = {:?} }}\n",
        plugin_api_path()
    );
    write(&root.join("Cargo.toml"), &manifest)?;
    write(
        &root.join("src").join("lib.rs"),
        r#"use korvid_plugin::{Plugin, PluginHost};

struct OptionalDemo;

impl Plugin for OptionalDemo {
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {
        host.register_fn("dyn_value", 0, |call| Ok(call.value_string("optional")))?;
        Ok(())
    }
}

korvid_plugin::export_plugin!(OptionalDemo, OptionalDemo);
"#,
    )?;
    let project = cli::project::Project::load(root).map_err(|error| error.to_string())?;
    let library = cli::dynamic::build_dynamic_plugin(&project, true).map_err(|error| error.to_string())?;
    let wrapper_manifest = root.join("target").join("korvid").join("host-dylib").join("Cargo.toml");
    let text = std::fs::read_to_string(wrapper_manifest).map_err(|error| error.to_string())?;
    assert!(
        text.contains("optional_demo_plugin = { default-features = false, package = \"optional-demo-plugin\", path = "),
        "{text}"
    );
    verify_library(&library).map_err(|error| format!("verify optional plugin: {error}"))?;
    Ok(())
}

#[test]
fn a_fingerprint_mismatch_is_rejected_before_registration() -> Result<(), String> {
    let dir = tempfile::tempdir().map_err(|error| format!("temp dir: {error}"))?;
    let root = dir.path();
    let source = root.join("src").join("lib.rs");
    write(
        &source,
        r#"use std::ffi::c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct AbiString {
    ptr: *const u8,
    len: usize,
    free: Option<unsafe extern "C" fn(*const u8, usize)>,
}

impl AbiString {
    fn new(text: &'static str) -> Self {
        Self { ptr: text.as_ptr(), len: text.len(), free: None }
    }
}

#[repr(C)]
struct Metadata {
    abi_version: u32,
    target: AbiString,
    rustc: AbiString,
    plugin_api_version: AbiString,
}

#[unsafe(no_mangle)]
pub extern "C" fn korvid_plugin_metadata() -> *const Metadata {
    Box::into_raw(Box::new(Metadata {
        abi_version: 1,
        target: AbiString::new("wrong-target"),
        rustc: AbiString::new("wrong-rustc"),
        plugin_api_version: AbiString::new("0.1.0"),
    }))
}

#[unsafe(no_mangle)]
pub extern "C" fn korvid_plugin_register(_table: *const c_void, _host: *mut c_void) -> *mut c_void {
    std::ptr::null_mut()
}
"#,
    )?;
    // Build through cargo rather than rustc directly: cargo carries the
    // configured target linker (for example CARGO_TARGET_*_LINKER on MSVC,
    // where a Git `link.exe` earlier on PATH would otherwise win).
    write(
        &root.join("Cargo.toml"),
        "[workspace]\n\n[package]\nname = \"fake-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[lib]\ncrate-type = [\"cdylib\"]\n",
    )?;
    let target_dir = root.join("target");
    let output = Command::new(cargo())
        .args(["build", "--offline", "--quiet", "--manifest-path"])
        .arg(root.join("Cargo.toml"))
        .arg("--lib")
        .arg("--target-dir")
        .arg(&target_dir)
        .output()
        .map_err(|error| format!("cannot run cargo: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo build failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let library = target_dir.join("debug").join(library_name("fake_plugin"));
    if !library.is_file() {
        return Err(format!("cargo did not produce `{}`", library.display()));
    }
    let error = match verify_library(&library) {
        Ok(()) => return Err("a mismatched plugin fingerprint must be rejected".to_owned()),
        Err(error) => error,
    };
    assert!(error.contains("fingerprint mismatch"), "{error}");
    assert!(error.contains("wrong-target"), "{error}");
    assert!(error.contains("expected"), "{error}");
    Ok(())
}
