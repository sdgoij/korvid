//! OS signal listeners for `process.on('SIGINT')` and friends (ADR 032).
//!
//! One process-wide listener thread fans delivered OS signals out to the
//! queues of realms that registered a JS listener for the signal name. Each
//! realm's pump drains its queue next to process/stdin events. A signal with
//! no JS listener keeps its default action: the listener thread emulates the
//! default handler (terminate, stop or ignore), matching Node's signal model.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// The OS signals `process.on(name, listener)` can subscribe to.
pub(crate) const SIGNAL_NAMES: &[&str] = &[
    "SIGHUP", "SIGINT", "SIGQUIT", "SIGTERM", "SIGUSR1", "SIGUSR2", "SIGWINCH", "SIGCONT", "SIGCHLD", "SIGALRM",
];

type SignalQueue = Arc<Mutex<VecDeque<String>>>;
type SignalSubscribers = Mutex<HashMap<String, Vec<Weak<Mutex<VecDeque<String>>>>>>;

struct SignalHub {
    subscribers: SignalSubscribers,
    started: Mutex<StartState>,
}

#[cfg_attr(not(unix), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum StartState {
    NotStarted,
    Started,
    Failed,
}

fn hub() -> &'static Arc<SignalHub> {
    static HUB: OnceLock<Arc<SignalHub>> = OnceLock::new();
    HUB.get_or_init(|| {
        Arc::new(SignalHub {
            subscribers: Mutex::new(HashMap::new()),
            started: Mutex::new(StartState::NotStarted),
        })
    })
}

fn is_supported(name: &str) -> bool {
    cfg!(unix) && SIGNAL_NAMES.contains(&name)
}

#[cfg(unix)]
fn signal_table() -> &'static [(&'static str, i32)] {
    use rustix::process::Signal;
    const TABLE: &[(&str, i32)] = &[
        ("SIGHUP", Signal::HUP.as_raw()),
        ("SIGINT", Signal::INT.as_raw()),
        ("SIGQUIT", Signal::QUIT.as_raw()),
        ("SIGTERM", Signal::TERM.as_raw()),
        ("SIGUSR1", Signal::USR1.as_raw()),
        ("SIGUSR2", Signal::USR2.as_raw()),
        ("SIGWINCH", Signal::WINCH.as_raw()),
        ("SIGCONT", Signal::CONT.as_raw()),
        ("SIGCHLD", Signal::CHILD.as_raw()),
        ("SIGALRM", Signal::ALARM.as_raw()),
    ];
    TABLE
}

#[cfg(unix)]
fn signal_name(raw: i32) -> Option<&'static str> {
    signal_table()
        .iter()
        .find(|(_, value)| *value == raw)
        .map(|(name, _)| *name)
}

#[cfg(unix)]
fn start_listener(hub: &Arc<SignalHub>) -> bool {
    let Ok(mut state) = hub.started.lock() else {
        return false;
    };
    match *state {
        StartState::Started => return true,
        StartState::Failed => return false,
        StartState::NotStarted => {}
    }
    let raw_signals: Vec<i32> = signal_table().iter().map(|(_, raw)| *raw).collect();
    let mut signals = match signal_hook::iterator::Signals::new(raw_signals) {
        Ok(signals) => signals,
        Err(_) => {
            *state = StartState::Failed;
            return false;
        }
    };
    let thread_hub = hub.clone();
    let spawned = std::thread::Builder::new()
        .name("korvid-signals".to_owned())
        .spawn(move || {
            for raw in signals.forever() {
                deliver_raw_signal(&thread_hub, raw);
            }
        });
    match spawned {
        Ok(_) => {
            *state = StartState::Started;
            true
        }
        Err(_) => {
            *state = StartState::Failed;
            false
        }
    }
}

#[cfg(not(unix))]
fn start_listener(hub: &Arc<SignalHub>) -> bool {
    if let Ok(mut state) = hub.started.lock() {
        *state = StartState::Failed;
    }
    false
}

/// Install the process-wide signal thread for a realm that spawned
/// non-detached children, so terminal termination signals are forwarded to
/// the children's process groups before the default action runs.
///
/// Unix only: other platforms terminate child processes directly.
#[cfg(unix)]
pub(crate) fn ensure_process_guard() {
    let _ = start_listener(hub());
}

/// Queue `name` for every realm subscribed to it; returns whether at least
/// one realm received it.
#[cfg(any(unix, test))]
fn dispatch_signal(hub: &SignalHub, name: &str) -> bool {
    let mut delivered = false;
    if let Ok(mut subscribers) = hub.subscribers.lock() {
        let mut empty = false;
        if let Some(queues) = subscribers.get_mut(name) {
            queues.retain(|weak| match weak.upgrade() {
                Some(queue) => {
                    if let Ok(mut queue) = queue.lock() {
                        queue.push_back(name.to_owned());
                        delivered = true;
                    }
                    true
                }
                None => false,
            });
            empty = queues.is_empty();
        }
        if empty {
            subscribers.remove(name);
        }
    }
    delivered
}

#[cfg(unix)]
fn deliver_raw_signal(hub: &SignalHub, raw: i32) {
    let Some(name) = signal_name(raw) else {
        return;
    };
    if matches!(name, "SIGHUP" | "SIGINT" | "SIGQUIT" | "SIGTERM") {
        crate::process::forward_signal_to_child_groups(raw);
    }
    if !dispatch_signal(hub, name) {
        let _ = signal_hook::low_level::emulate_default_handler(raw);
    }
}

fn detach_from_hub<I: IntoIterator<Item = String>>(hub: &SignalHub, queue: &SignalQueue, names: I) {
    let Ok(mut subscribers) = hub.subscribers.lock() else {
        return;
    };
    for name in names {
        let mut empty = false;
        if let Some(queues) = subscribers.get_mut(&name) {
            queues.retain(|weak| match weak.upgrade() {
                Some(candidate) => !Arc::ptr_eq(&candidate, queue),
                None => false,
            });
            empty = queues.is_empty();
        }
        if empty {
            subscribers.remove(&name);
        }
    }
}

/// One realm's view of OS signal events (realm-scoped, dropped on teardown).
pub(crate) struct SignalSubscription {
    queue: SignalQueue,
    subscribed: HashSet<String>,
}

impl Default for SignalSubscription {
    fn default() -> Self {
        Self {
            queue: Arc::new(Mutex::new(VecDeque::new())),
            subscribed: HashSet::new(),
        }
    }
}

impl SignalSubscription {
    /// Start listening for `name` in this realm. Returns `false` for unknown
    /// names (the caller keeps the listener as an ordinary process event) and
    /// when the platform listener thread cannot be started.
    pub(crate) fn subscribe(&mut self, name: &str) -> bool {
        let name = name.trim();
        if !is_supported(name) {
            return false;
        }
        if self.subscribed.contains(name) {
            return true;
        }
        let hub = hub();
        if !start_listener(hub) {
            return false;
        }
        let Ok(mut subscribers) = hub.subscribers.lock() else {
            return false;
        };
        let queues = subscribers.entry(name.to_owned()).or_default();
        queues.retain(|weak| weak.strong_count() > 0);
        queues.push(Arc::downgrade(&self.queue));
        drop(subscribers);
        self.subscribed.insert(name.to_owned());
        true
    }

    /// Stop listening for `name` in this realm; queued events for it are
    /// dropped. A signal with no remaining listeners keeps its default action.
    pub(crate) fn unsubscribe(&mut self, name: &str) -> bool {
        let name = name.trim();
        if !self.subscribed.remove(name) {
            return false;
        }
        detach_from_hub(hub(), &self.queue, [name.to_owned()]);
        if let Ok(mut queue) = self.queue.lock() {
            queue.retain(|event| event != name);
        }
        true
    }

    /// Whether this realm has a JS listener for at least one OS signal.
    pub(crate) fn has_listeners(&self) -> bool {
        !self.subscribed.is_empty()
    }

    /// Whether a delivered signal event is waiting for the realm pump.
    pub(crate) fn has_pending(&self) -> bool {
        self.queue.lock().is_ok_and(|queue| !queue.is_empty())
    }

    pub(crate) fn take_events_json(&self) -> String {
        let events: Vec<String> = match self.queue.lock() {
            Ok(mut queue) => queue.drain(..).filter(|name| self.subscribed.contains(name)).collect(),
            Err(_) => Vec::new(),
        };
        if events.is_empty() {
            return String::new();
        }
        serde_json::to_string(&events).unwrap_or_default()
    }
}

impl Drop for SignalSubscription {
    fn drop(&mut self) {
        if self.subscribed.is_empty() {
            return;
        }
        detach_from_hub(hub(), &self.queue, self.subscribed.drain());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscribe_rejects_unknown_signal_names() {
        let mut subscription = SignalSubscription::default();
        assert!(!subscription.subscribe("SIGFOO"));
        assert!(!subscription.has_listeners());
        assert!(!subscription.unsubscribe("SIGFOO"));
        assert!(!dispatch_signal(hub(), "SIGFOO"));
    }

    #[cfg(unix)]
    #[test]
    fn subscribed_realms_receive_only_their_signals() {
        let mut first = SignalSubscription::default();
        let mut second = SignalSubscription::default();
        assert!(first.subscribe("SIGUSR1"));
        assert!(second.subscribe("SIGTERM"));
        assert!(dispatch_signal(hub(), "SIGUSR1"));
        assert!(first.has_pending());
        assert_eq!(first.take_events_json(), "[\"SIGUSR1\"]");
        assert_eq!(first.take_events_json(), "");
        assert!(!second.has_pending());
        assert!(first.unsubscribe("SIGUSR1"));
        assert!(!first.has_listeners());
        assert!(!dispatch_signal(hub(), "SIGUSR1"));
        assert!(dispatch_signal(hub(), "SIGTERM"));
        assert_eq!(second.take_events_json(), "[\"SIGTERM\"]");
    }

    #[cfg(unix)]
    #[test]
    fn unsubscribing_drops_queued_signal_events() {
        let mut subscription = SignalSubscription::default();
        assert!(subscription.subscribe("SIGUSR2"));
        assert!(dispatch_signal(hub(), "SIGUSR2"));
        assert!(subscription.has_pending());
        assert!(subscription.unsubscribe("SIGUSR2"));
        assert!(!subscription.has_pending());
        assert_eq!(subscription.take_events_json(), "");
    }
}
