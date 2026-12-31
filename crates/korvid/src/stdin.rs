//! Process stdin delivery for `process.stdin` (ADR 032).
//!
//! One process-wide reader thread reads the host's stdin and fans chunks out to
//! the queues of realms that started consuming stdin. Each realm's pump drains
//! its queue in the same turn it delivers process/worker events.

use std::collections::VecDeque;
use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

const STDIN_READ_BUFFER: usize = 8 * 1024;

#[derive(Clone)]
pub(crate) enum StdinEvent {
    Data(Vec<u8>),
    End,
}

impl StdinEvent {
    fn to_json(&self) -> String {
        match self {
            Self::Data(bytes) => serde_json::json!({
                "type": "data",
                "data": crate::base64::encode(bytes),
            })
            .to_string(),
            Self::End => serde_json::json!({ "type": "end" }).to_string(),
        }
    }
}

type StdinQueue = Arc<Mutex<VecDeque<StdinEvent>>>;

struct StdinHub {
    subscribers: Mutex<Vec<Weak<Mutex<VecDeque<StdinEvent>>>>>,
    started: AtomicBool,
    ended: AtomicBool,
}

fn hub() -> &'static Arc<StdinHub> {
    static HUB: OnceLock<Arc<StdinHub>> = OnceLock::new();
    HUB.get_or_init(|| {
        Arc::new(StdinHub {
            subscribers: Mutex::new(Vec::new()),
            started: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        })
    })
}

fn push_to_subscribers(hub: &StdinHub, event: StdinEvent) {
    let Ok(mut subscribers) = hub.subscribers.lock() else {
        return;
    };
    subscribers.retain(|weak| match weak.upgrade() {
        Some(queue) => {
            if let Ok(mut queue) = queue.lock() {
                queue.push_back(event.clone());
            }
            true
        }
        None => false,
    });
}

fn start_reader(hub: Arc<StdinHub>) {
    if hub.started.swap(true, Ordering::SeqCst) {
        return;
    }
    let thread_hub = hub.clone();
    let spawned = std::thread::Builder::new()
        .name("korvid-stdin".to_owned())
        .spawn(move || {
            let stdin = std::io::stdin();
            let mut reader = stdin.lock();
            let mut buffer = [0u8; STDIN_READ_BUFFER];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(count) => push_to_subscribers(&thread_hub, StdinEvent::Data(buffer[..count].to_vec())),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            thread_hub.ended.store(true, Ordering::SeqCst);
            push_to_subscribers(&thread_hub, StdinEvent::End);
        });
    if spawned.is_err() {
        hub.started.store(false, Ordering::SeqCst);
    }
}

/// One realm's view of process stdin.
pub(crate) struct StdinReader {
    queue: StdinQueue,
    started: bool,
    ended: bool,
}

impl Default for StdinReader {
    fn default() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            started: false,
            ended: false,
        }
    }
}

impl StdinReader {
    /// Subscribe this realm's queue to the shared reader, starting it on first
    /// use. Returns `false` only when the queue lock is unavailable.
    pub(crate) fn start(&mut self) -> bool {
        if self.started {
            return true;
        }
        let hub = hub();
        let Ok(mut subscribers) = hub.subscribers.lock() else {
            return false;
        };
        subscribers.retain(|weak| weak.strong_count() > 0);
        subscribers.push(Arc::downgrade(&self.queue));
        drop(subscribers);
        self.started = true;
        if hub.ended.load(Ordering::SeqCst) {
            if let Ok(mut queue) = self.queue.lock() {
                queue.push_back(StdinEvent::End);
            }
        } else {
            start_reader(hub.clone());
        }
        true
    }

    pub(crate) fn take_events_json(&mut self) -> String {
        let events = match self.queue.lock() {
            Ok(mut queue) => queue.drain(..).collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        if events.is_empty() {
            return String::new();
        }
        if events.iter().any(|event| matches!(event, StdinEvent::End)) {
            self.ended = true;
        }
        let encoded = events.iter().map(StdinEvent::to_json).collect::<Vec<_>>().join(",");
        format!("[{encoded}]")
    }

    /// Whether this realm started reading and has not delivered EOF yet.
    pub(crate) fn has_pending(&self) -> bool {
        self.started && (!self.ended || self.queue.lock().is_ok_and(|queue| !queue.is_empty()))
    }
}
