//! Disk-backed app source (ADR 016): `run`, `dev` and `test` read the
//! project's modules and assets from its root instead of an embedded snapshot.
//! The CLI passes the project description in `KORVID_DISK_CONFIG` as JSON.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use glob::Pattern;
use serde::{Deserialize, Serialize};

use crate::runner::{Bundle, FileKind, FsCapability, RunnerError};

pub const DISK_CONFIG_ENV: &str = "KORVID_DISK_CONFIG";

/// The manifest's `fs` capability in the disk config JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DiskFs {
    Toggle(bool),
    Rooted(String),
}

/// Where a development run reads the project from, supplied by the CLI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiskConfig {
    pub root: PathBuf,
    pub entry: String,
    pub includes: Vec<String>,
    #[serde(default)]
    pub fs: Option<DiskFs>,
    #[serde(default)]
    pub watch: bool,
}

/// A snapshot of the included files used by the dev watcher: relative path,
/// byte length, modification time and content checksum. The checksum keeps
/// same-size edits visible even when the filesystem timestamp has coarse
/// granularity (for example two writes within one tick on Windows).
pub type Fingerprint = Vec<(String, u64, Option<SystemTime>, u64)>;

fn content_checksum(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

impl DiskConfig {
    /// Read `KORVID_DISK_CONFIG`, or `None` for an embedded (built) app.
    pub fn from_env() -> Result<Option<Self>, String> {
        let Some(raw) = std::env::var_os(DISK_CONFIG_ENV).filter(|value| !value.is_empty()) else {
            return Ok(None);
        };
        let raw = raw
            .into_string()
            .map_err(|_| format!("`{DISK_CONFIG_ENV}` is not valid UTF-8"))?;
        let config: Self =
            serde_json::from_str(&raw).map_err(|error| format!("`{DISK_CONFIG_ENV}` is not valid JSON: {error}"))?;
        if config.entry.is_empty() {
            return Err("`KORVID_DISK_CONFIG` has an empty entry".to_owned());
        }
        if config.includes.is_empty() {
            return Err("`KORVID_DISK_CONFIG` has no include globs".to_owned());
        }
        Ok(Some(config))
    }

    fn patterns(&self) -> Result<Vec<Pattern>, String> {
        self.includes
            .iter()
            .map(|source| Pattern::parse(source).map_err(|error| error.to_string()))
            .collect()
    }

    fn capability(&self) -> FsCapability {
        match &self.fs {
            None | Some(DiskFs::Toggle(true)) => FsCapability::Full,
            Some(DiskFs::Toggle(false)) => FsCapability::Disabled,
            Some(DiskFs::Rooted(root)) => FsCapability::Rooted(self.root.join(root)),
        }
    }

    /// Read the project's included files from disk into a source bundle.
    pub fn load_bundle(&self, argv: Vec<String>) -> Result<Bundle, RunnerError> {
        let paths = self
            .matching_paths()
            .map_err(|message| RunnerError::Startup(format!("cannot read project from disk: {message}")))?;
        let mut bundle = Bundle::new(self.entry.clone())
            .with_fs(self.capability())
            .with_argv(argv);
        for relative in paths {
            let full = self.root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            let bytes = std::fs::read(&full)
                .map_err(|error| RunnerError::Startup(format!("cannot read `{}`: {error}", full.display())))?;
            bundle = bundle.add_file(relative.clone(), file_kind(&relative), bytes);
        }
        Ok(bundle)
    }

    /// Metadata and content checksum for every included file, for change
    /// detection.
    pub fn fingerprint(&self) -> Result<Fingerprint, String> {
        let paths = self.matching_paths()?;
        let mut out = Vec::with_capacity(paths.len());
        for relative in paths {
            let full = self.root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            let metadata =
                std::fs::metadata(&full).map_err(|error| format!("cannot stat `{}`: {error}", full.display()))?;
            let bytes = std::fs::read(&full).map_err(|error| format!("cannot read `{}`: {error}", full.display()))?;
            out.push((
                relative,
                metadata.len(),
                metadata.modified().ok(),
                content_checksum(&bytes),
            ));
        }
        Ok(out)
    }

    fn matching_paths(&self) -> Result<Vec<String>, String> {
        let patterns = self.patterns()?;
        let mut matched = vec![false; patterns.len()];
        let mut files = BTreeMap::new();
        let mut prefix = Vec::new();
        walk(&self.root, &mut prefix, &patterns, &mut matched, &mut files)?;
        Ok(files.into_keys().collect())
    }
}

fn walk(
    directory: &Path,
    prefix: &mut Vec<String>,
    patterns: &[Pattern],
    matched: &mut [bool],
    files: &mut BTreeMap<String, ()>,
) -> Result<(), String> {
    let reader =
        std::fs::read_dir(directory).map_err(|error| format!("cannot walk `{}`: {error}", directory.display()))?;
    let mut entries = Vec::new();
    for entry in reader {
        let entry = entry.map_err(|error| format!("cannot walk `{}`: {error}", directory.display()))?;
        entries.push(entry);
    }
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry
            .file_type()
            .map_err(|error| format!("cannot inspect `{}`: {error}", path.display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("path `{}` is not valid UTF-8", path.display()))?;
        prefix.push(name);
        if file_type.is_dir() {
            let skip = matches!(prefix.last().map(String::as_str), Some(".git" | "target" | "dist"));
            let segments: Vec<&str> = prefix.iter().map(String::as_str).collect();
            if !skip && patterns.iter().any(|pattern| pattern.may_match_under(&segments)) {
                walk(&path, prefix, patterns, matched, files)?;
            }
            prefix.pop();
            continue;
        }
        if file_type.is_file() {
            let relative = prefix.join("/");
            let mut any_match = false;
            for (index, pattern) in patterns.iter().enumerate() {
                if pattern.matches(&relative) {
                    matched[index] = true;
                    any_match = true;
                }
            }
            if any_match {
                files.insert(relative, ());
            }
        }
        prefix.pop();
    }
    Ok(())
}

fn file_kind(path: &str) -> FileKind {
    let extension = Path::new(path)
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "js" | "mjs" => FileKind::Js,
        "json" => FileKind::Json,
        _ => FileKind::Bytes,
    }
}

/// Poll the included files in a background thread and send one notification
/// per settled change (ADR 016). The thread exits when the receiver is gone or
/// `stop` is set.
pub(crate) fn watch(config: DiskConfig, baseline: Fingerprint, sender: std::sync::mpsc::Sender<()>, stop: &AtomicBool) {
    const POLL: Duration = Duration::from_millis(100);
    const DEBOUNCE: Duration = Duration::from_millis(200);
    let mut last = baseline;
    let mut pending: Option<(Fingerprint, Instant)> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        std::thread::sleep(POLL);
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let observed = match config.fingerprint() {
            Ok(observed) => observed,
            Err(_) => continue,
        };
        if observed == last {
            pending = None;
            continue;
        }
        match &pending {
            Some((previous, since)) if *previous == observed => {
                if since.elapsed() >= DEBOUNCE {
                    last = observed.clone();
                    pending = None;
                    if sender.send(()).is_err() {
                        return;
                    }
                }
            }
            _ => pending = Some((observed, Instant::now())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            panic!("create {}: {error}", parent.display());
        }
        if let Err(error) = std::fs::write(&path, bytes) {
            panic!("write {}: {error}", path.display());
        }
    }

    fn config(root: &Path) -> DiskConfig {
        DiskConfig {
            root: root.to_path_buf(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned(), "assets/**".to_owned()],
            fs: None,
            watch: false,
        }
    }

    #[test]
    fn loads_included_files_from_disk_and_honours_ignored_directories() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"export default function main() {}");
        write(root, "assets/logo.png", b"png");
        write(root, "target/korvid/cache.js", b"ignored");
        write(root, "dist/old.js", b"ignored");
        write(root, "notes.txt", b"ignored");
        let bundle = config(root)
            .load_bundle(vec!["demo".to_owned(), "--flag".to_owned()])
            .map_err(|error| error.to_string())?;
        let paths: Vec<&str> = bundle.files().iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["assets/logo.png", "src/main.js"]);
        assert_eq!(bundle.entry(), "src/main.js");
        assert_eq!(bundle.files()[1].kind, FileKind::Js);
        assert_eq!(bundle.files()[0].kind, FileKind::Bytes);
        assert_eq!(bundle.argv(), ["demo", "--flag"]);
        Ok(())
    }

    #[test]
    fn maps_fs_forms_and_parses_the_environment_config() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let mut rooted = config(dir.path());
        rooted.fs = Some(DiskFs::Rooted("data".to_owned()));
        assert_eq!(rooted.capability(), FsCapability::Rooted(dir.path().join("data")));
        let mut disabled = config(dir.path());
        disabled.fs = Some(DiskFs::Toggle(false));
        assert_eq!(disabled.capability(), FsCapability::Disabled);
        assert_eq!(config(dir.path()).capability(), FsCapability::Full);
        let json = serde_json::to_string(&rooted).map_err(|error| error.to_string())?;
        let parsed: DiskConfig = serde_json::from_str(&json).map_err(|error| error.to_string())?;
        assert_eq!(parsed, rooted);
        Ok(())
    }

    #[test]
    fn fingerprint_changes_when_an_included_file_changes() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"one");
        write(root, "assets/a.txt", b"a");
        let config = config(root);
        let before = config.fingerprint()?;
        write(root, "src/main.js", b"two!");
        let after = config.fingerprint()?;
        assert_ne!(before, after);
        write(root, "src/new.js", b"export {};");
        let added = config.fingerprint()?;
        assert_ne!(after, added);
        Ok(())
    }

    #[test]
    fn fingerprint_detects_same_size_same_mtime_content_changes() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"one");
        let path = root.join("src").join("main.js");
        let modified = std::fs::metadata(&path)
            .map_err(|error| error.to_string())?
            .modified()
            .map_err(|error| error.to_string())?;
        let config = config(root);
        let before = config.fingerprint()?;
        write(root, "src/main.js", b"two");
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .map_err(|error| error.to_string())?;
        file.set_modified(modified).map_err(|error| error.to_string())?;
        drop(file);
        let after = config.fingerprint()?;
        assert_eq!(before.len(), after.len());
        assert_eq!(before[0].0, after[0].0);
        assert_eq!(before[0].1, after[0].1, "the edits must have the same size");
        assert_eq!(before[0].2, after[0].2, "the edits must have the same mtime");
        assert_ne!(before[0].3, after[0].3, "checksums must differ");
        assert_ne!(before, after);
        Ok(())
    }

    #[test]
    fn watcher_debounces_and_reports_each_settled_change() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        write(root, "src/main.js", b"one");
        let config = DiskConfig {
            root: root.to_path_buf(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            watch: true,
        };
        let baseline = config.fingerprint()?;
        let (sender, receiver) = std::sync::mpsc::channel::<()>();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let watch_stop = stop.clone();
        std::thread::spawn(move || watch(config, baseline, sender, &watch_stop));
        write(root, "src/main.js", b"two");
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("no change notification: {error}"))?;
        match receiver.recv_timeout(Duration::from_millis(400)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err("watcher stopped".to_owned()),
            Ok(()) => return Err("a settled change must be reported once".to_owned()),
        }
        stop.store(true, Ordering::Relaxed);
        Ok(())
    }
}
