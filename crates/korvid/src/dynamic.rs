//! Dev-only dynamic plugin loading (ADR 024).
//!
//! This module is the audited `unsafe` boundary for loading a plugin `cdylib`
//! into the running host. It is compiled only with the `dynamic-plugin`
//! feature (enabled by the CLI, never by packaged hosts or the stock runner).
//! The plugin is a separate, minimal C-ABI crate (`korvid-plugin`) that does
//! not link GPUI, Slag or this crate; `plugin_bridge` holds the shared
//! host-side registration/value tables used for both static and dynamic
//! plugins.

#![allow(unsafe_code)]

use std::any::Any;
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use korvid_plugin::{AbiStatus, PluginMetadata, host_fingerprint};
use libloading::{Library, Symbol};

use crate::host_builder::{HostBuilder, HostFactory};
use crate::plugin_bridge::{REGISTER_TABLE, RegistrationState};

type RegisterFn = unsafe extern "C" fn(*const korvid_plugin::RegisterTable, *mut c_void) -> AbiStatus;
type MetadataFn = unsafe extern "C" fn() -> *const PluginMetadata;

/// A loaded plugin library and its verified registration entry point. The
/// library stays loaded for as long as any callback or launch hook references
/// it; old libraries are kept for the dev session (ADR 024).
struct LoadedPlugin {
    _library: Library,
    register: RegisterFn,
}

impl LoadedPlugin {
    fn load(path: &Path) -> Result<Rc<Self>, String> {
        // SAFETY: this is the audited dynamic-loading boundary of ADR 024.
        // The CLI builds the library from the project's own plugin crate with
        // the host toolchain and the loader verifies its fingerprint before
        // calling in; loading runs the library's initializers.
        let library = unsafe { Library::new(path) }
            .map_err(|error| format!("cannot load plugin library `{}`: {error}", path.display()))?;

        let metadata = {
            let symbol: Symbol<'_, MetadataFn> =
                unsafe { library.get(b"korvid_plugin_metadata\0") }.map_err(|error| {
                    format!(
                        "plugin library `{}` has no `korvid_plugin_metadata` export: {error}",
                        path.display()
                    )
                })?;
            // SAFETY: the exported function returns a pointer to static
            // metadata owned by the loaded library.
            let pointer = unsafe { symbol() };
            if pointer.is_null() {
                return Err(format!("plugin library `{}` returned null metadata", path.display()));
            }
            // SAFETY: non-null metadata pointer belongs to the loaded library.
            unsafe { &*pointer }
        };
        let actual = metadata.fingerprint();
        let expected = host_fingerprint();
        if let Some(message) = expected.mismatch(&actual) {
            return Err(format!("{message} (plugin `{}`)", path.display()));
        }

        let register = {
            let symbol: Symbol<'_, RegisterFn> =
                unsafe { library.get(b"korvid_plugin_register\0") }.map_err(|error| {
                    format!(
                        "plugin library `{}` has no `korvid_plugin_register` export: {error}",
                        path.display()
                    )
                })?;
            *symbol
        };
        Ok(Rc::new(Self {
            _library: library,
            register,
        }))
    }

    fn register(self: &Rc<Self>) -> Result<HostBuilder, String> {
        let owner: Rc<dyn Any> = Rc::clone(self) as Rc<dyn Any>;
        let mut state = RegistrationState::new(HostBuilder::new(), Some(owner));
        let host: *mut RegistrationState = &mut state;
        // SAFETY: the fingerprint matched, the registration table is
        // host-owned and static, and `host` points to live stack state for
        // the synchronous registration call.
        let status = unsafe { (self.register)(&REGISTER_TABLE, host.cast::<c_void>()) };
        state.finish(status)
    }
}

#[derive(Default)]
struct LoadedState {
    current_path: Option<PathBuf>,
    current: Option<Rc<LoadedPlugin>>,
    /// Keep old libraries mapped for the session so callbacks from an older
    /// realm never have their code unmapped (ADR 024).
    _all: Vec<Rc<LoadedPlugin>>,
}

impl LoadedState {
    fn plugin_for(&mut self, path: &Path) -> Result<Rc<LoadedPlugin>, String> {
        if self.current_path.as_deref() == Some(path)
            && let Some(current) = &self.current
        {
            return Ok(Rc::clone(current));
        }
        let plugin = LoadedPlugin::load(path)?;
        self.current_path = Some(path.to_path_buf());
        self.current = Some(Rc::clone(&plugin));
        self._all.push(Rc::clone(&plugin));
        Ok(plugin)
    }
}

/// The dev session's dynamic plugin source: a path the CLI's watcher updates
/// after each rebuild, plus the factory that loads the current library when
/// the realm is prepared or reloaded.
#[derive(Clone)]
pub struct DynamicPlugin {
    path: Arc<Mutex<PathBuf>>,
}

impl DynamicPlugin {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: Arc::new(Mutex::new(path.into())),
        }
    }

    /// Point the factory at a newly built library. The next factory call (on
    /// the UI thread during a reload) verifies and loads it.
    pub fn set_path(&self, path: impl Into<PathBuf>) {
        if let Ok(mut guard) = self.path.lock() {
            *guard = path.into();
        }
    }

    /// Build the [`HostFactory`] the dev session calls for each realm. The
    /// returned closure is UI-thread confined; the `DynamicPlugin` itself can
    /// be shared with the CLI's watcher thread via `set_path`.
    pub fn factory(&self) -> HostFactory {
        let path = Arc::clone(&self.path);
        let state = Rc::new(RefCell::new(LoadedState::default()));
        Rc::new(move || {
            let next_path = {
                let guard = path
                    .lock()
                    .map_err(|_| "dynamic plugin path lock is poisoned".to_owned())?;
                guard.clone()
            };
            let plugin = {
                let mut loaded = state.borrow_mut();
                loaded.plugin_for(&next_path)?
            };
            plugin.register()
        })
    }
}

/// Validate a plugin library without keeping the returned [`HostBuilder`]
/// (used by the CLI to decide whether to fall back to the static baseline).
pub fn verify_library(path: &Path) -> Result<(), String> {
    let plugin = LoadedPlugin::load(path)?;
    drop(plugin.register()?);
    Ok(())
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn library_name() -> &'static str {
        if cfg!(windows) {
            "mtest_dyn_plugin.dll"
        } else if cfg!(target_os = "macos") {
            "libmtest_dyn_plugin.dylib"
        } else {
            "libmtest_dyn_plugin.so"
        }
    }

    fn plugin_api_path() -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..").join("plugin");
        let path = path.canonicalize().unwrap_or(path);
        let text = path.to_string_lossy().replace('\\', "/");
        text.strip_prefix("//?/").unwrap_or(&text).to_owned()
    }

    fn write(path: &Path, content: &str) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("create {}: {error}", parent.display()))?;
        }
        std::fs::write(path, content).map_err(|error| format!("write {}: {error}", path.display()))
    }

    fn source(marker: &str) -> String {
        format!(
            r#"use std::ffi::c_void;

use korvid_plugin::{{Plugin, PluginHost}};

struct Demo;

impl Plugin for Demo {{
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {{
        host.register_fn("dyn_value", 0, |call| Ok(call.value_string("{marker}")))?;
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

    /// Build a tiny cdylib plugin crate under `root` and copy the artifact to
    /// `root/loaded/<label>/`. Shared by dynamic-plugin unit/GPUI tests.
    pub(crate) fn build_test_plugin(root: &Path, label: &str, marker: &str) -> Result<PathBuf, String> {
        let manifest = format!(
            "[workspace]\n\n[package]\nname = \"mtest-dyn-plugin\"\nversion = \"0.0.0\"\nedition = \"2024\"\npublish = false\n\n[lib]\nname = \"mtest_dyn_plugin\"\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nkorvid-plugin = {{ path = {:?} }}\n",
            plugin_api_path()
        );
        write(&root.join("Cargo.toml"), &manifest)?;
        write(&root.join("src").join("lib.rs"), &source(marker))?;
        let target_dir = root.join("target");
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"));
        let output = Command::new(cargo)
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
        let artifact = target_dir.join("debug").join(library_name());
        if !artifact.is_file() {
            return Err(format!("cargo did not produce `{}`", artifact.display()));
        }
        let loaded_dir = root.join("loaded").join(label);
        std::fs::create_dir_all(&loaded_dir).map_err(|error| format!("create {}: {error}", loaded_dir.display()))?;
        let destination = loaded_dir.join(library_name());
        std::fs::copy(&artifact, &destination).map_err(|error| format!("copy plugin library: {error}"))?;
        Ok(destination)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use korvid_plugin::Fingerprint;

    #[test]
    fn mismatched_metadata_is_reported_before_registration() {
        let expected = Fingerprint::host();
        let mut actual = expected.clone();
        actual.plugin_api_version = "9.9.9".to_owned();
        let message = expected.mismatch(&actual).unwrap_or_default();
        assert!(message.contains("plugin API version"), "{message}");
        assert!(message.contains("expected"), "{message}");
    }

    #[test]
    fn missing_library_path_is_a_clean_error() {
        let error = match LoadedPlugin::load(Path::new("does-not-exist-korvid-plugin.dll")) {
            Ok(_) => panic!("a missing library must fail"),
            Err(error) => error,
        };
        assert!(error.contains("cannot load plugin library"), "{error}");
    }
}
