//! Capability-backed Web Storage (ADR 020). `localStorage` is an in-memory map
//! written to a small JSON file under the manifest's `storage` directory;
//! `sessionStorage` lives only in memory for the lifetime of the run (and
//! across development reloads).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::runner::StorageCapability;

const STORAGE_FILE: &str = "storage.json";
const STORAGE_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StorageArea {
    Local,
    Session,
}

impl StorageArea {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "local" => Some(Self::Local),
            "session" => Some(Self::Session),
            _ => None,
        }
    }

    pub(crate) fn display_name(self) -> &'static str {
        match self {
            Self::Local => "localStorage",
            Self::Session => "sessionStorage",
        }
    }
}

/// The platform app-data directory used when `storage = true` (ADR 020).
/// `base_dir` is the executable's directory for a built app and the project
/// root for disk-driven runs; it is only used when the platform directory is
/// unavailable.
pub(crate) fn default_storage_dir(app_name: &str, base_dir: &Path) -> PathBuf {
    let name = if app_name.is_empty() || app_name.chars().any(|character| matches!(character, '/' | '\\' | ':')) {
        "app"
    } else {
        app_name
    };
    match platform_data_dir(name) {
        Some(dir) => dir,
        None => base_dir.join(".korvid").join("storage").join(name),
    }
}

fn platform_data_dir(name: &str) -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|value| !value.is_empty())
            .map(|root| PathBuf::from(root).join(name).join("korvid"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").filter(|value| !value.is_empty()).map(|home| {
            PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(name)
                .join("korvid")
        })
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(root) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
            return Some(PathBuf::from(root).join(name).join("korvid"));
        }
        std::env::var_os("HOME").filter(|value| !value.is_empty()).map(|home| {
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join(name)
                .join("korvid")
        })
    }
}

#[derive(Serialize)]
struct StorageFileWrite<'a> {
    version: u32,
    values: &'a BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct StorageFileRead {
    version: u32,
    #[serde(default)]
    values: BTreeMap<String, String>,
}

#[derive(Debug, Default)]
pub(crate) struct StorageState {
    capability: StorageCapability,
    local: BTreeMap<String, String>,
    session: BTreeMap<String, String>,
}

impl StorageState {
    pub(crate) fn load(capability: StorageCapability) -> Self {
        let local = match &capability {
            StorageCapability::Disabled => BTreeMap::new(),
            StorageCapability::Persistent(dir) => read_local(dir),
        };
        Self {
            capability,
            local,
            session: BTreeMap::new(),
        }
    }

    fn map(&self, area: StorageArea) -> &BTreeMap<String, String> {
        match area {
            StorageArea::Local => &self.local,
            StorageArea::Session => &self.session,
        }
    }

    fn require_enabled(&self, area: StorageArea) -> Result<(), String> {
        match self.capability {
            StorageCapability::Disabled => Err(format!(
                "{} is disabled: set `[capabilities] storage` in korvid.toml (ADR 020)",
                area.display_name()
            )),
            StorageCapability::Persistent(_) => Ok(()),
        }
    }

    pub(crate) fn get(&self, area: StorageArea, key: &str) -> Result<Option<String>, String> {
        self.require_enabled(area)?;
        Ok(self.map(area).get(key).cloned())
    }

    pub(crate) fn keys(&self, area: StorageArea) -> Result<Vec<String>, String> {
        self.require_enabled(area)?;
        Ok(self.map(area).keys().cloned().collect())
    }

    pub(crate) fn set(&mut self, area: StorageArea, key: String, value: String) -> Result<(), String> {
        self.require_enabled(area)?;
        match area {
            StorageArea::Local => {
                let mut next = self.local.clone();
                next.insert(key, value);
                self.commit_local(next)
            }
            StorageArea::Session => {
                self.session.insert(key, value);
                Ok(())
            }
        }
    }

    pub(crate) fn remove(&mut self, area: StorageArea, key: &str) -> Result<(), String> {
        self.require_enabled(area)?;
        match area {
            StorageArea::Local => {
                if !self.local.contains_key(key) {
                    return Ok(());
                }
                let mut next = self.local.clone();
                next.remove(key);
                self.commit_local(next)
            }
            StorageArea::Session => {
                self.session.remove(key);
                Ok(())
            }
        }
    }

    pub(crate) fn clear(&mut self, area: StorageArea) -> Result<(), String> {
        self.require_enabled(area)?;
        match area {
            StorageArea::Local => {
                if self.local.is_empty() {
                    return Ok(());
                }
                self.commit_local(BTreeMap::new())
            }
            StorageArea::Session => {
                self.session.clear();
                Ok(())
            }
        }
    }

    fn commit_local(&mut self, next: BTreeMap<String, String>) -> Result<(), String> {
        if let StorageCapability::Persistent(dir) = &self.capability {
            write_local(dir, &next)?;
        }
        self.local = next;
        Ok(())
    }
}

fn storage_file(dir: &Path) -> PathBuf {
    dir.join(STORAGE_FILE)
}

fn read_local(dir: &Path) -> BTreeMap<String, String> {
    let path = storage_file(dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return BTreeMap::new(),
        Err(error) => {
            eprintln!("korvid: cannot read localStorage at `{}`: {error}", path.display());
            return BTreeMap::new();
        }
    };
    match serde_json::from_slice::<StorageFileRead>(&bytes) {
        Ok(file) if file.version == STORAGE_VERSION => file.values,
        Ok(file) => {
            eprintln!(
                "korvid: ignoring localStorage at `{}` with unsupported version {}",
                path.display(),
                file.version
            );
            BTreeMap::new()
        }
        Err(error) => {
            eprintln!("korvid: ignoring corrupt localStorage at `{}`: {error}", path.display());
            BTreeMap::new()
        }
    }
}

fn write_local(dir: &Path, values: &BTreeMap<String, String>) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("localStorage: cannot create `{}`: {error}", dir.display()))?;
    let path = storage_file(dir);
    let bytes = serde_json::to_vec(&StorageFileWrite {
        version: STORAGE_VERSION,
        values,
    })
    .map_err(|error| format!("localStorage: cannot encode values: {error}"))?;
    std::fs::write(&path, bytes).map_err(|error| format!("localStorage: cannot write `{}`: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        }
    }

    #[test]
    fn disabled_storage_rejects_every_operation() -> Result<(), String> {
        let mut state = StorageState::load(StorageCapability::Disabled);
        assert!(state.get(StorageArea::Local, "key").is_err());
        assert!(state.keys(StorageArea::Session).is_err());
        assert!(
            state
                .set(StorageArea::Local, "key".to_owned(), "value".to_owned())
                .is_err()
        );
        assert!(state.remove(StorageArea::Session, "key").is_err());
        assert!(state.clear(StorageArea::Local).is_err());
        Ok(())
    }

    #[test]
    fn persistent_local_storage_round_trips_through_the_file() -> Result<(), String> {
        let dir = dir();
        let capability = StorageCapability::Persistent(dir.path().to_path_buf());
        let mut state = StorageState::load(capability.clone());
        state.set(StorageArea::Local, "a".to_owned(), "1".to_owned())?;
        state.set(StorageArea::Local, "b".to_owned(), "2".to_owned())?;
        state.set(StorageArea::Session, "tab".to_owned(), "x".to_owned())?;
        let file = dir.path().join(STORAGE_FILE);
        assert!(file.is_file(), "storage file was not written");
        assert_eq!(state.keys(StorageArea::Local)?, ["a", "b"]);

        let mut reloaded = StorageState::load(capability.clone());
        assert_eq!(reloaded.get(StorageArea::Local, "a")?, Some("1".to_owned()));
        assert_eq!(reloaded.get(StorageArea::Session, "tab")?, None);
        reloaded.remove(StorageArea::Local, "a")?;
        assert_eq!(reloaded.keys(StorageArea::Local)?, ["b"]);
        reloaded.clear(StorageArea::Local)?;
        assert!(reloaded.keys(StorageArea::Local)?.is_empty());

        let reloaded_again = StorageState::load(capability);
        assert!(reloaded_again.keys(StorageArea::Local)?.is_empty());
        Ok(())
    }

    #[test]
    fn corrupt_storage_files_start_empty() -> Result<(), String> {
        let dir = dir();
        std::fs::write(dir.path().join(STORAGE_FILE), b"not json").map_err(|error| error.to_string())?;
        let state = StorageState::load(StorageCapability::Persistent(dir.path().to_path_buf()));
        assert!(state.keys(StorageArea::Local)?.is_empty());
        Ok(())
    }

    #[test]
    fn default_storage_dir_uses_the_app_name() {
        let base = Path::new("/base/root");
        let path = default_storage_dir("", base);
        assert!(
            path.components().any(|component| component.as_os_str() == "app"),
            "{path:?}"
        );
        let named = default_storage_dir("counter", Path::new("/base/root"));
        assert!(
            named.components().any(|component| component.as_os_str() == "counter"),
            "{named:?}"
        );
    }
}
