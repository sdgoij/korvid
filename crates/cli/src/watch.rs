//! Filesystem notifications for the CLI restart inputs (ADR 016, ADR 026): the
//! manifest, the lockfile, the root `Cargo.toml` and the host plugin crate's
//! sources. JS, asset and test changes are handled by the in-runner reload, so
//! only these paths trigger a process restart.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use notify::Watcher;

/// A running restart watcher. Dropping it stops the watcher thread.
pub(crate) struct RestartWatcher {
    stop: Arc<AtomicBool>,
    receiver: Receiver<()>,
}

impl RestartWatcher {
    /// Wait for the next settled restart input change.
    pub(crate) fn recv_timeout(&self, timeout: Duration) -> Result<(), RecvTimeoutError> {
        self.receiver.recv_timeout(timeout)
    }
}

impl Drop for RestartWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Watch the manifest, root `Cargo.toml` and (when present) the host plugin
/// directory for settled changes. The watch is active before this returns, so
/// an edit immediately after the call cannot be missed.
pub(crate) fn restart_watcher(root: &Path, plugin_dir: Option<&Path>) -> Result<RestartWatcher, String> {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let plugin_dir = plugin_dir.map(|dir| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    let (sender, receiver) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_sender, ready_receiver) = mpsc::channel::<Result<(), String>>();
    let thread_root = root.clone();
    let thread_stop = stop.clone();
    std::thread::spawn(move || {
        let (event_sender, event_receiver) = mpsc::channel::<notify::Result<notify::Event>>();
        let mut watcher = match notify::recommended_watcher(move |event| {
            let _ = event_sender.send(event);
        }) {
            Ok(watcher) => watcher,
            Err(error) => {
                let _ = ready_sender.send(Err(format!("cannot create file watcher: {error}")));
                return;
            }
        };
        let mut paths: Vec<(PathBuf, notify::RecursiveMode)> = Vec::new();
        if plugin_dir.as_deref() == Some(root.as_path()) {
            paths.push((root.clone(), notify::RecursiveMode::Recursive));
        } else {
            paths.push((root.clone(), notify::RecursiveMode::NonRecursive));
            if let Some(dir) = &plugin_dir {
                paths.push((dir.clone(), notify::RecursiveMode::Recursive));
            }
        }
        for (path, mode) in &paths {
            if let Err(error) = watcher.watch(path, *mode) {
                let _ = ready_sender.send(Err(format!("cannot watch `{}`: {error}", path.display())));
                return;
            }
        }
        if ready_sender.send(Ok(())).is_err() {
            return;
        }
        debounce_restart_events(
            &thread_root,
            plugin_dir.as_deref(),
            &event_receiver,
            &sender,
            &thread_stop,
        );
        drop(watcher);
    });
    match ready_receiver.recv() {
        Ok(result) => result?,
        Err(_) => return Err("restart watcher thread ended before starting".to_owned()),
    }
    Ok(RestartWatcher { stop, receiver })
}

fn debounce_restart_events(
    root: &Path,
    plugin_dir: Option<&Path>,
    receiver: &Receiver<notify::Result<notify::Event>>,
    sender: &mpsc::Sender<()>,
    stop: &AtomicBool,
) {
    const DEBOUNCE: Duration = Duration::from_millis(200);
    const IDLE: Duration = Duration::from_millis(200);
    let mut changed_at: Option<Instant> = None;
    loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let wait = match changed_at {
            Some(at) => DEBOUNCE.saturating_sub(at.elapsed()).max(Duration::from_millis(1)),
            None => IDLE,
        };
        match receiver.recv_timeout(wait) {
            Ok(Ok(event)) => {
                if event_relevant(root, plugin_dir, &event) {
                    changed_at = Some(Instant::now());
                }
            }
            Ok(Err(error)) => eprintln!("korvid: file watcher error: {error}"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if let Some(at) = changed_at
            && at.elapsed() >= DEBOUNCE
        {
            changed_at = None;
            if sender.send(()).is_err() {
                return;
            }
        }
    }
}

fn event_relevant(root: &Path, plugin_dir: Option<&Path>, event: &notify::Event) -> bool {
    if event.kind.is_access() {
        return false;
    }
    if event.need_rescan() {
        return true;
    }
    event.paths.iter().any(|path| path_relevant(root, plugin_dir, path))
}

fn path_relevant(root: &Path, plugin_dir: Option<&Path>, path: &Path) -> bool {
    if path == root.join("korvid.toml") || path == root.join("Cargo.toml") || path == root.join("korvid.lock") {
        return true;
    }
    let Some(dir) = plugin_dir else {
        return false;
    };
    let Ok(relative) = path.strip_prefix(dir) else {
        return false;
    };
    relative.components().all(|component| match component {
        Component::Normal(part) => part != "target" && part != ".git",
        _ => true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FSEvents can replay events from before the stream started. Wait for a
    /// restart notification and then a quiet period so later assertions see
    /// only the edits they make themselves.
    fn settle_restart_watcher(watcher: &RestartWatcher) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw = false;
        loop {
            if !saw && Instant::now() >= deadline {
                return Err("no startup restart notification".to_owned());
            }
            match watcher.recv_timeout(Duration::from_millis(400)) {
                Ok(()) => saw = true,
                Err(RecvTimeoutError::Timeout) if saw => return Ok(()),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("watcher stopped".to_owned()),
            }
        }
    }

    #[test]
    fn restart_watcher_reports_manifest_changes_and_ignores_js() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        std::fs::write(
            root.join("korvid.toml"),
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\"]\n",
        )
        .map_err(|error| error.to_string())?;
        std::fs::create_dir_all(root.join("src")).map_err(|error| error.to_string())?;
        std::fs::write(root.join("src").join("main.js"), "export default function main() {}")
            .map_err(|error| error.to_string())?;
        let watcher = restart_watcher(root, None)?;
        std::fs::write(
            root.join("korvid.toml"),
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\", \"src/setup.js\"]\n",
        )
        .map_err(|error| error.to_string())?;
        settle_restart_watcher(&watcher)?;
        std::fs::write(
            root.join("src").join("main.js"),
            "export default function main() { /* edited */ }",
        )
        .map_err(|error| error.to_string())?;
        match watcher.recv_timeout(Duration::from_millis(500)) {
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("watcher stopped".to_owned()),
            Ok(()) => return Err("JS edits are in-runner reloads, not restarts".to_owned()),
        }
        std::fs::write(
            root.join("korvid.toml"),
            "[package]\nname = \"demo\"\n[build]\ninclude = [\"src/**\", \"src/main.js\"]\n",
        )
        .map_err(|error| error.to_string())?;
        watcher
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("no manifest notification: {error}"))?;
        Ok(())
    }

    #[test]
    fn restart_watcher_reports_plugin_source_changes() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = dir.path();
        std::fs::create_dir_all(root.join("plugin").join("src")).map_err(|error| error.to_string())?;
        std::fs::write(
            root.join("plugin").join("src").join("lib.rs"),
            "pub fn korvid_plugin() {}",
        )
        .map_err(|error| error.to_string())?;
        let plugin_dir = root.join("plugin");
        let watcher = restart_watcher(root, Some(&plugin_dir))?;
        std::fs::write(
            plugin_dir.join("src").join("lib.rs"),
            "pub fn korvid_plugin() { /* setup */ }",
        )
        .map_err(|error| error.to_string())?;
        settle_restart_watcher(&watcher)?;
        std::fs::write(
            plugin_dir.join("src").join("lib.rs"),
            "pub fn korvid_plugin() { /* edited */ }",
        )
        .map_err(|error| error.to_string())?;
        watcher
            .recv_timeout(Duration::from_secs(5))
            .map_err(|error| format!("no plugin notification: {error}"))?;
        Ok(())
    }

    #[test]
    fn restart_paths_filter_to_manifest_and_plugin_sources() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        let root = std::fs::canonicalize(dir.path()).map_err(|error| error.to_string())?;
        let plugin = root.join("plugin");
        assert!(path_relevant(&root, None, &root.join("korvid.toml")));
        assert!(path_relevant(&root, None, &root.join("Cargo.toml")));
        assert!(path_relevant(&root, None, &root.join("korvid.lock")));
        assert!(!path_relevant(&root, None, &root.join("src").join("main.js")));
        assert!(!path_relevant(&root, Some(&plugin), &root.join("src").join("main.js")));
        assert!(path_relevant(&root, Some(&plugin), &plugin.join("src").join("lib.rs")));
        assert!(!path_relevant(
            &root,
            Some(&plugin),
            &plugin.join("target").join("debug").join("out.rs")
        ));
        Ok(())
    }
}
