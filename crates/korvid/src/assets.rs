//! The snapshot's files indexed by their logical project-relative path. The
//! same store answers the JS `assets` API and GPUI's `AssetSource` (for
//! `img()` and `svg().path(...)`).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use gpui::{AssetSource, Result as GpuiResult, SharedString};

use crate::base64;
use crate::runner::Bundle;

/// The shared asset store. One handle is installed as GPUI's asset source and
/// lives across dev realm reloads; [`Assets::replace_from`] swaps its contents
/// in place so `img`/`svg` reads see the new disk files (ADR 016).
#[derive(Clone, Default)]
pub(crate) struct Assets {
    files: Arc<RwLock<BTreeMap<String, Arc<[u8]>>>>,
}

impl Assets {
    pub(crate) fn from_bundle(bundle: &Bundle) -> Self {
        let mut files = BTreeMap::new();
        for file in bundle.files() {
            files.insert(file.path.clone(), Arc::from(file.bytes.as_slice()));
        }
        Self {
            files: Arc::new(RwLock::new(files)),
        }
    }

    fn read(&self) -> RwLockReadGuard<'_, BTreeMap<String, Arc<[u8]>>> {
        match self.files.read() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    fn write(&self) -> RwLockWriteGuard<'_, BTreeMap<String, Arc<[u8]>>> {
        match self.files.write() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// Replace the file contents in place, keeping this handle (and GPUI's
    /// registered asset source) valid across a dev reload.
    pub(crate) fn replace_from(&self, other: &Assets) {
        let files = other.read().clone();
        *self.write() = files;
    }

    pub(crate) fn has(&self, path: &str) -> bool {
        self.read().contains_key(path)
    }

    pub(crate) fn list(&self) -> Vec<String> {
        self.read().keys().cloned().collect()
    }

    pub(crate) fn base64(&self, path: &str) -> Option<String> {
        self.read().get(path).map(|bytes| base64::encode(bytes))
    }

    pub(crate) fn read_text(&self, path: &str) -> Result<Option<String>, String> {
        match self.read().get(path) {
            None => Ok(None),
            Some(bytes) => std::str::from_utf8(bytes)
                .map(|text| Some(text.to_owned()))
                .map_err(|_| format!("asset `{path}` is not valid UTF-8")),
        }
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
        Ok(self.read().get(path).map(|bytes| Cow::Owned(bytes.to_vec())))
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<SharedString>> {
        Ok(self
            .read()
            .keys()
            .filter(|candidate| path.is_empty() || candidate.starts_with(path))
            .map(|candidate| SharedString::from(candidate.clone()))
            .collect())
    }
}

// The fields are private, but keep a way for tests and the host to inspect the
// snapshot listing in a stable order.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::FileKind;

    fn bundle() -> Bundle {
        Bundle::new("src/main.js")
            .add_source("src/main.js", "export default function main() {}")
            .add_file("assets/note.txt", FileKind::Text, b"hello".to_vec())
            .add_file("assets/icon.svg", FileKind::Bytes, b"<svg/>".to_vec())
    }

    #[test]
    fn exposes_bundle_files_by_logical_path() {
        let assets = Assets::from_bundle(&bundle());
        assert!(assets.has("assets/note.txt"));
        assert!(!assets.has("assets/missing.txt"));
        assert_eq!(
            assets.list(),
            vec![
                "assets/icon.svg".to_owned(),
                "assets/note.txt".to_owned(),
                "src/main.js".to_owned()
            ]
        );
        assert_eq!(assets.read_text("assets/note.txt"), Ok(Some("hello".to_owned())));
        assert_eq!(assets.read_text("assets/missing.txt"), Ok(None));
        assert_eq!(assets.base64("assets/note.txt").as_deref(), Some("aGVsbG8="));
        assert_eq!(assets.base64("assets/missing.txt"), None);
    }

    #[test]
    fn reports_non_utf8_text() {
        let assets = Assets::from_bundle(&Bundle::new("src/main.js").add_source("src/main.js", "").add_file(
            "assets/raw.bin",
            FileKind::Bytes,
            vec![0xff, 0xfe],
        ));
        let error = match assets.read_text("assets/raw.bin") {
            Ok(_) => panic!("expected invalid UTF-8 to be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("not valid UTF-8"), "{error}");
    }

    #[test]
    fn serves_gpui_asset_source_requests() {
        let assets = Assets::from_bundle(&bundle());
        let loaded = match assets.load("assets/icon.svg") {
            Ok(Some(bytes)) => bytes,
            other => panic!("expected icon bytes, got {other:?}"),
        };
        assert_eq!(&*loaded, b"<svg/>");
        assert!(matches!(assets.load("missing"), Ok(None)));
        let listed = match AssetSource::list(&assets, "assets/") {
            Ok(paths) => paths,
            Err(error) => panic!("list failed: {error}"),
        };
        let names: Vec<&str> = listed.iter().map(|name| name.as_ref()).collect();
        assert_eq!(names, vec!["assets/icon.svg", "assets/note.txt"]);
    }
}
