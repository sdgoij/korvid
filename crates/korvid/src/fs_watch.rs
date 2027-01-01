//! Filesystem watchers for `node:fs` `watch`. Each watcher runs a `notify`
//! `PollWatcher` on its own thread so behavior is consistent across platforms;
//! events are queued and delivered by the host pump.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use notify::event::ModifyKind;
use notify::{Config, EventKind, PollWatcher, RecursiveMode, Watcher};

const POLL_INTERVAL: Duration = Duration::from_millis(50);

struct WatchEvent {
    id: u64,
    event_type: &'static str,
    filename: Option<String>,
}

impl WatchEvent {
    fn to_json(&self) -> String {
        serde_json::json!({
            "id": self.id,
            "type": "event",
            "eventType": self.event_type,
            "filename": self.filename,
        })
        .to_string()
    }
}

#[derive(Default)]
struct WatchRegistry {
    next_id: u64,
    watches: HashMap<u64, Sender<()>>,
}

impl Drop for WatchRegistry {
    fn drop(&mut self) {
        for (_, stop) in self.watches.drain() {
            let _ = stop.send(());
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct WatchManager {
    inner: Arc<Mutex<WatchRegistry>>,
    events: Arc<Mutex<VecDeque<WatchEvent>>>,
}

impl WatchManager {
    pub(crate) fn has_active(&self) -> bool {
        let active = self.inner.lock().is_ok_and(|inner| !inner.watches.is_empty());
        active || self.pending_events()
    }

    fn pending_events(&self) -> bool {
        self.events.lock().is_ok_and(|events| !events.is_empty())
    }

    pub(crate) fn watch(&mut self, path: &Path, recursive: bool) -> Result<u64, String> {
        let mut registry = self
            .inner
            .lock()
            .map_err(|_| "watcher registry is unavailable".to_owned())?;
        let id = registry.next_id;
        registry.next_id += 1;
        let (ready_sender, ready_receiver) = mpsc::channel::<Result<(), String>>();
        let (stop_sender, stop_receiver) = mpsc::channel::<()>();
        let root = path.to_path_buf();
        let events = self.events.clone();
        let thread = thread::Builder::new()
            .name(format!("korvid-watch-{id}"))
            .spawn(move || {
                let watch_root = root.clone();
                let callback_root = root.clone();
                let is_file = std::fs::metadata(&watch_root).is_ok_and(|metadata| metadata.is_file());
                let handler_events = events.clone();
                let watcher = PollWatcher::new(
                    move |result: notify::Result<notify::Event>| {
                        let Ok(event) = result else {
                            return;
                        };
                        let event_type = match event.kind {
                            EventKind::Modify(ModifyKind::Name(_)) => "rename",
                            EventKind::Modify(_) => "change",
                            EventKind::Create(_) | EventKind::Remove(_) => "rename",
                            _ => return,
                        };
                        if event.paths.is_empty() {
                            push_event(
                                &handler_events,
                                WatchEvent {
                                    id,
                                    event_type,
                                    filename: None,
                                },
                            );
                            return;
                        }
                        for path in event.paths {
                            let filename = if is_file {
                                path.file_name().map(|name| name.to_string_lossy().into_owned())
                            } else {
                                path.strip_prefix(&callback_root)
                                    .ok()
                                    .map(|relative| relative.to_string_lossy().replace('\\', "/"))
                                    .filter(|relative| !relative.is_empty())
                                    .or_else(|| path.file_name().map(|name| name.to_string_lossy().into_owned()))
                            };
                            push_event(
                                &handler_events,
                                WatchEvent {
                                    id,
                                    event_type,
                                    filename,
                                },
                            );
                        }
                    },
                    Config::default().with_poll_interval(POLL_INTERVAL),
                );
                let mut watcher = match watcher {
                    Ok(watcher) => watcher,
                    Err(error) => {
                        let _ = ready_sender.send(Err(error.to_string()));
                        return;
                    }
                };
                let mode = if recursive {
                    RecursiveMode::Recursive
                } else {
                    RecursiveMode::NonRecursive
                };
                if let Err(error) = watcher.watch(&watch_root, mode) {
                    let _ = ready_sender.send(Err(error.to_string()));
                    return;
                }
                let _ = ready_sender.send(Ok(()));
                let _ = stop_receiver.recv();
                let _ = watcher.unwatch(&watch_root);
                drop(watcher);
            })
            .map_err(|error| error.to_string())?;
        match ready_receiver.recv() {
            Ok(Ok(())) => {}
            Ok(Err(message)) => {
                let _ = thread.join();
                return Err(message);
            }
            Err(_) => {
                let _ = thread.join();
                return Err("watcher thread stopped before it was ready".to_owned());
            }
        }
        registry.watches.insert(id, stop_sender);
        Ok(id)
    }

    pub(crate) fn close(&mut self, id: u64) {
        if let Ok(mut registry) = self.inner.lock()
            && let Some(stop) = registry.watches.remove(&id)
        {
            let _ = stop.send(());
        }
    }

    pub(crate) fn take_events_json(&mut self) -> String {
        let drained: Vec<WatchEvent> = match self.events.lock() {
            Ok(mut events) => events.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        if drained.is_empty() {
            return String::new();
        }
        let encoded = drained.iter().map(WatchEvent::to_json).collect::<Vec<_>>().join(",");
        format!("[{encoded}]")
    }
}

fn push_event(events: &Arc<Mutex<VecDeque<WatchEvent>>>, event: WatchEvent) {
    if let Ok(mut queue) = events.lock() {
        queue.push_back(event);
    }
}
