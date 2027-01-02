//! Worker threads for `node:worker_threads` (ADR 032).
//!
//! Each worker is an OS thread that creates its own Slag realm, Node/web bridge
//! and host state. Worker threads never call into the main realm; they push
//! events into shared queues that the owning realm's pump drains into JS.
//! Message ports are a process-wide registry of endpoint ids whose messages
//! are routed to the event queue of the realm that currently owns the port.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::host::Shared;
use crate::host_builder::HostBuilder;
use crate::runner::Bundle;

pub(crate) const WORKER_STACK_SIZE: usize = 8 * 1024 * 1024;
const WORKER_IO_POLL_INTERVAL: Duration = Duration::from_millis(10);
const WORKER_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
/// Worker ids name `RealmId::Worker(id)` in the shared port hub, so they must
/// be unique across nested realms, not per registry.
static NEXT_WORKER_ID: AtomicU64 = AtomicU64::new(1);

/// The realm that currently receives messages addressed to a port.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RealmId {
    Main,
    Worker(u64),
}

/// A `SharedArrayBuffer` attachment riding with a queued message or worker
/// data (ADR 032). A JS `SharedArrayBuffer` cannot be represented in the JSON
/// message, so the sender's block is carried out-of-band and rewrapped as a
/// new JS `SharedArrayBuffer` over the same storage in the receiving realm.
#[derive(Clone)]
pub(crate) struct SharedAttachment {
    pub block: slag::SharedBuffer,
    pub byte_length: usize,
}

/// One event in a realm's queue. Port messages are delivered to the JS global
/// event handler for that realm; worker error/exit events are delivered to the
/// parent realm that spawned the worker.
pub(crate) enum WorkerEvent {
    PortMessage {
        port_id: u64,
        data: String,
        ports: Vec<u64>,
        shared: Vec<SharedAttachment>,
    },
    WorkerError {
        worker_id: u64,
        message: String,
    },
    WorkerExit {
        worker_id: u64,
        code: i32,
    },
}

impl WorkerEvent {
    /// `shared_span` is `(offset, count)` into the batch's attachment array when
    /// this event carries shared buffers.
    fn to_json(&self, shared_span: Option<(usize, usize)>) -> String {
        match self {
            Self::PortMessage {
                port_id, data, ports, ..
            } => {
                let mut event = serde_json::json!({
                    "type": "portMessage",
                    "portId": port_id,
                    "data": data,
                    "ports": ports,
                });
                if let Some((offset, count)) = shared_span
                    && let Some(object) = event.as_object_mut()
                {
                    object.insert("shared".to_owned(), serde_json::json!([offset, count]));
                }
                event.to_string()
            }
            Self::WorkerError { worker_id, message } => serde_json::json!({
                "type": "workerError",
                "workerId": worker_id,
                "message": message,
            })
            .to_string(),
            Self::WorkerExit { worker_id, code } => serde_json::json!({
                "type": "workerExit",
                "workerId": worker_id,
                "code": code,
            })
            .to_string(),
        }
    }

    fn exited_worker(&self) -> Option<u64> {
        match self {
            Self::WorkerExit { worker_id, .. } => Some(*worker_id),
            _ => None,
        }
    }
}

/// A realm's event queue with a wake-up condition for worker loops.
struct EventQueue {
    events: Mutex<VecDeque<WorkerEvent>>,
    ready: Condvar,
}

impl EventQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            events: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
        })
    }

    fn push(&self, event: WorkerEvent) {
        if let Ok(mut queue) = self.events.lock() {
            queue.push_back(event);
        }
        self.ready.notify_all();
    }

    fn pop_all(&self) -> Vec<WorkerEvent> {
        match self.events.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.events.lock().is_ok_and(|queue| queue.is_empty())
    }

    fn notify_all(&self) {
        self.ready.notify_all();
    }

    fn wait_timeout(&self, timeout: Option<Duration>) {
        let Ok(queue) = self.events.lock() else {
            return;
        };
        if !queue.is_empty() {
            return;
        }
        match timeout {
            Some(duration) => if let Ok((_guard, _)) = self.ready.wait_timeout(queue, duration) {},
            None => if let Ok(_guard) = self.ready.wait(queue) {},
        }
    }
}

struct PortEntry {
    peer: u64,
    owner: RealmId,
    target: Arc<EventQueue>,
    refed: bool,
    closed: bool,
}

struct PortHub {
    next_id: u64,
    ports: HashMap<u64, PortEntry>,
}

impl PortHub {
    fn new() -> Self {
        Self {
            next_id: 1,
            ports: HashMap::new(),
        }
    }

    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn create_channel(&mut self, owner: RealmId, target: Arc<EventQueue>) -> (u64, u64) {
        let first = self.allocate_id();
        let second = self.allocate_id();
        self.ports.insert(
            first,
            PortEntry {
                peer: second,
                owner,
                target: target.clone(),
                refed: false,
                closed: false,
            },
        );
        self.ports.insert(
            second,
            PortEntry {
                peer: first,
                owner,
                target,
                refed: false,
                closed: false,
            },
        );
        (first, second)
    }

    fn create_pair(
        &mut self,
        owner_a: RealmId,
        target_a: Arc<EventQueue>,
        owner_b: RealmId,
        target_b: Arc<EventQueue>,
    ) -> (u64, u64) {
        let first = self.allocate_id();
        let second = self.allocate_id();
        self.ports.insert(
            first,
            PortEntry {
                peer: second,
                owner: owner_a,
                target: target_a,
                refed: false,
                closed: false,
            },
        );
        self.ports.insert(
            second,
            PortEntry {
                peer: first,
                owner: owner_b,
                target: target_b,
                refed: false,
                closed: false,
            },
        );
        (first, second)
    }

    fn post(
        &mut self,
        from: u64,
        data: String,
        transfers: &[u64],
        shared: Vec<SharedAttachment>,
    ) -> Result<(), String> {
        let Some(source) = self.ports.get(&from) else {
            return Err("MessagePort is closed".to_owned());
        };
        if source.closed {
            return Err("MessagePort is closed".to_owned());
        }
        let peer = source.peer;
        let Some(destination) = self.ports.get(&peer) else {
            return Err("MessagePort is closed".to_owned());
        };
        if destination.closed {
            return Err("MessagePort is closed".to_owned());
        }
        let target = destination.target.clone();
        let owner = destination.owner;
        for &id in transfers {
            if id == from {
                return Err("cannot transfer the MessagePort being posted to".to_owned());
            }
            if id == peer {
                return Err("cannot transfer the destination MessagePort".to_owned());
            }
            let Some(entry) = self.ports.get_mut(&id) else {
                return Err("transferred MessagePort is not available".to_owned());
            };
            if entry.closed {
                return Err("transferred MessagePort is closed".to_owned());
            }
            entry.owner = owner;
            entry.target = target.clone();
        }
        target.push(WorkerEvent::PortMessage {
            port_id: peer,
            data,
            ports: transfers.to_vec(),
            shared,
        });
        Ok(())
    }

    fn close(&mut self, id: u64) {
        if let Some(entry) = self.ports.get_mut(&id) {
            entry.closed = true;
        }
    }

    fn set_ref(&mut self, id: u64, refed: bool) -> bool {
        if let Some(entry) = self.ports.get_mut(&id) {
            entry.refed = refed;
            true
        } else {
            false
        }
    }

    fn has_refed_port(&self, owner: RealmId) -> bool {
        self.ports
            .values()
            .any(|entry| !entry.closed && entry.refed && entry.owner == owner)
    }

    fn close_owner(&mut self, owner: RealmId) {
        let peers: Vec<u64> = self
            .ports
            .values()
            .filter(|entry| entry.owner == owner)
            .map(|entry| entry.peer)
            .collect();
        for entry in self.ports.values_mut() {
            if entry.owner == owner {
                entry.closed = true;
                entry.refed = false;
            }
        }
        for peer in peers {
            if let Some(entry) = self.ports.get_mut(&peer) {
                entry.closed = true;
            }
        }
    }
}

struct WorkerHandle {
    terminated: Arc<AtomicBool>,
    queue: Arc<EventQueue>,
    join: Option<JoinHandle<()>>,
    refed: bool,
}

impl Drop for WorkerRegistry {
    fn drop(&mut self) {
        drop_workers(&mut self.handles);
    }
}

fn drop_workers(handles: &mut HashMap<u64, WorkerHandle>) {
    for handle in handles.values() {
        handle.terminated.store(true, Ordering::SeqCst);
        handle.queue.notify_all();
    }
    let deadline = Instant::now() + WORKER_JOIN_TIMEOUT;
    for (_, mut handle) in handles.drain() {
        let Some(join) = handle.join.take() else {
            continue;
        };
        while !join.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        if join.is_finished() {
            match join.join() {
                Ok(()) => {}
                Err(_) => eprintln!("korvid: worker thread panicked during teardown"),
            }
        }
    }
}

struct WorkerRegistry {
    handles: HashMap<u64, WorkerHandle>,
}

impl WorkerRegistry {
    fn new() -> Self {
        Self {
            handles: HashMap::new(),
        }
    }
}

struct WorkerShared {
    hub: Arc<Mutex<PortHub>>,
    events: Arc<EventQueue>,
    registry: Mutex<WorkerRegistry>,
}

#[derive(Clone)]
pub(crate) struct WorkerManager {
    shared: Arc<WorkerShared>,
    realm: RealmId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkerSpawned {
    pub worker_id: u64,
    pub port_id: u64,
}

impl Default for WorkerManager {
    fn default() -> Self {
        let events = EventQueue::new();
        Self {
            shared: Arc::new(WorkerShared {
                hub: Arc::new(Mutex::new(PortHub::new())),
                events,
                registry: Mutex::new(WorkerRegistry::new()),
            }),
            realm: RealmId::Main,
        }
    }
}

impl fmt::Debug for WorkerManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkerManager")
            .field("realm", &self.realm)
            .finish_non_exhaustive()
    }
}

impl WorkerManager {
    /// A manager for one worker realm, sharing the process-wide port registry
    /// with its parent but owning its own nested-worker registry and queue.
    fn in_realm(realm: RealmId, hub: Arc<Mutex<PortHub>>, events: Arc<EventQueue>) -> Self {
        Self {
            shared: Arc::new(WorkerShared {
                hub,
                events,
                registry: Mutex::new(WorkerRegistry::new()),
            }),
            realm,
        }
    }

    pub(crate) fn has_active(&self) -> bool {
        if !self.shared.events.is_empty() {
            return true;
        }
        if self.realm == RealmId::Main
            && self
                .shared
                .hub
                .lock()
                .is_ok_and(|hub| hub.has_refed_port(RealmId::Main))
        {
            return true;
        }
        self.shared
            .registry
            .lock()
            .is_ok_and(|registry| registry.handles.values().any(|handle| handle.refed))
    }

    /// Drain this realm's queued events: the JSON event batch plus the shared
    /// attachments the batch's `shared` spans index into.
    pub(crate) fn take_events(&self) -> (String, Vec<SharedAttachment>) {
        let events = self.shared.events.pop_all();
        if events.is_empty() {
            return (String::new(), Vec::new());
        }
        let mut exited = Vec::new();
        for event in &events {
            if let Some(worker_id) = event.exited_worker() {
                exited.push(worker_id);
            }
        }
        let mut joins = Vec::new();
        if !exited.is_empty()
            && let Ok(mut registry) = self.shared.registry.lock()
        {
            for worker_id in exited {
                if let Some(mut handle) = registry.handles.remove(&worker_id)
                    && let Some(join) = handle.join.take()
                {
                    joins.push(join);
                }
            }
        }
        for join in joins {
            match join.join() {
                Ok(()) => {}
                Err(_) => eprintln!("korvid: worker thread panicked"),
            }
        }
        let mut attachments = Vec::new();
        let encoded = events
            .iter()
            .map(|event| {
                let span = match event {
                    WorkerEvent::PortMessage { shared, .. } if !shared.is_empty() => {
                        let offset = attachments.len();
                        attachments.extend(shared.iter().cloned());
                        Some((offset, shared.len()))
                    }
                    _ => None,
                };
                event.to_json(span)
            })
            .collect::<Vec<_>>()
            .join(",");
        (format!("[{encoded}]"), attachments)
    }

    pub(crate) fn create_channel(&self) -> (u64, u64) {
        match self.shared.hub.lock() {
            Ok(mut hub) => hub.create_channel(self.realm, self.shared.events.clone()),
            Err(_) => (0, 0),
        }
    }

    pub(crate) fn post(
        &self,
        from: u64,
        data: String,
        transfers: &[u64],
        shared: Vec<SharedAttachment>,
    ) -> Result<(), String> {
        let mut hub = match self.shared.hub.lock() {
            Ok(hub) => hub,
            Err(_) => return Err("message port registry is unavailable".to_owned()),
        };
        hub.post(from, data, transfers, shared)
    }

    pub(crate) fn close_port(&self, id: u64) {
        if let Ok(mut hub) = self.shared.hub.lock() {
            hub.close(id);
        }
    }

    pub(crate) fn set_port_ref(&self, id: u64, refed: bool) -> bool {
        match self.shared.hub.lock() {
            Ok(mut hub) => hub.set_ref(id, refed),
            Err(_) => false,
        }
    }

    pub(crate) fn spawn(
        &self,
        bundle: Bundle,
        worker_data_json: String,
        shared_attachments: Vec<SharedAttachment>,
        stack_size: usize,
        max_old_generation_bytes: Option<usize>,
        max_young_generation_bytes: Option<usize>,
    ) -> Result<WorkerSpawned, String> {
        let worker_queue = EventQueue::new();
        let terminated = Arc::new(AtomicBool::new(false));
        let worker_id = NEXT_WORKER_ID.fetch_add(1, Ordering::Relaxed);
        let (main_port, worker_port) = match self.shared.hub.lock() {
            Ok(mut hub) => hub.create_pair(
                self.realm,
                self.shared.events.clone(),
                RealmId::Worker(worker_id),
                worker_queue.clone(),
            ),
            Err(_) => return Err("message port registry is unavailable".to_owned()),
        };
        let parent_events = self.shared.events.clone();
        let hub = self.shared.hub.clone();
        let events = worker_queue.clone();
        let thread_terminated = terminated.clone();
        let spawned = thread::Builder::new()
            .name(format!("korvid-worker-{worker_id}"))
            .stack_size(stack_size)
            .spawn(move || {
                run_worker_thread(WorkerThread {
                    id: worker_id,
                    bundle,
                    worker_port_id: worker_port,
                    worker_data_json,
                    shared_attachments,
                    hub,
                    events,
                    parent_events,
                    terminated: thread_terminated,
                    max_old_generation_bytes,
                    max_young_generation_bytes,
                });
            })
            .map_err(|error| format!("cannot start worker thread: {error}"));
        let join = match spawned {
            Ok(join) => join,
            Err(message) => {
                if let Ok(mut hub) = self.shared.hub.lock() {
                    hub.close(main_port);
                    hub.close(worker_port);
                }
                return Err(message);
            }
        };
        let mut registry = match self.shared.registry.lock() {
            Ok(registry) => registry,
            Err(_) => {
                terminated.store(true, Ordering::SeqCst);
                worker_queue.notify_all();
                return Err("worker registry is unavailable".to_owned());
            }
        };
        registry.handles.insert(
            worker_id,
            WorkerHandle {
                terminated,
                queue: worker_queue,
                join: Some(join),
                refed: true,
            },
        );
        Ok(WorkerSpawned {
            worker_id,
            port_id: main_port,
        })
    }

    pub(crate) fn terminate(&self, id: u64) -> bool {
        let Ok(registry) = self.shared.registry.lock() else {
            return false;
        };
        let Some(handle) = registry.handles.get(&id) else {
            return false;
        };
        handle.terminated.store(true, Ordering::SeqCst);
        handle.queue.notify_all();
        true
    }

    pub(crate) fn set_ref(&self, id: u64, refed: bool) -> bool {
        match self.shared.registry.lock() {
            Ok(mut registry) => {
                if let Some(handle) = registry.handles.get_mut(&id) {
                    handle.refed = refed;
                    true
                } else {
                    false
                }
            }
            Err(_) => false,
        }
    }
}

struct WorkerThread {
    id: u64,
    bundle: Bundle,
    worker_port_id: u64,
    worker_data_json: String,
    shared_attachments: Vec<SharedAttachment>,
    hub: Arc<Mutex<PortHub>>,
    events: Arc<EventQueue>,
    parent_events: Arc<EventQueue>,
    terminated: Arc<AtomicBool>,
    max_old_generation_bytes: Option<usize>,
    max_young_generation_bytes: Option<usize>,
}

enum WorkerOutcome {
    Exited(i32),
    Terminated,
    Error(String),
}

fn run_worker_thread(thread: WorkerThread) {
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_worker_realm(&thread)));
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(_) => WorkerOutcome::Error("worker thread panicked".to_owned()),
    };
    if let WorkerOutcome::Error(message) = &outcome {
        thread.parent_events.push(WorkerEvent::WorkerError {
            worker_id: thread.id,
            message: message.clone(),
        });
    }
    if let Ok(mut hub) = thread.hub.lock() {
        hub.close_owner(RealmId::Worker(thread.id));
    }
    let code = match outcome {
        WorkerOutcome::Exited(code) => code,
        WorkerOutcome::Terminated | WorkerOutcome::Error(_) => 1,
    };
    thread.parent_events.push(WorkerEvent::WorkerExit {
        worker_id: thread.id,
        code,
    });
}

fn run_worker_realm(thread: &WorkerThread) -> WorkerOutcome {
    let (shared, entry) = match Shared::prepare_entry(&thread.bundle, HostBuilder::new()) {
        Ok(prepared) => prepared,
        Err(error) => return WorkerOutcome::Error(error.to_string()),
    };
    // A worker realm runs on its own OS thread, so it may suspend in
    // `Atomics.wait` (the main realm keeps the default: it may not block).
    shared.set_can_block(true);
    if let Some(bytes) = thread.max_old_generation_bytes {
        shared.set_heap_limit(bytes);
    }
    if let Some(bytes) = thread.max_young_generation_bytes {
        shared.set_young_generation_limit(bytes);
    }
    shared.set_worker_manager(WorkerManager::in_realm(
        RealmId::Worker(thread.id),
        thread.hub.clone(),
        thread.events.clone(),
    ));
    if let Err(message) = shared.install_worker_globals(
        thread.id,
        thread.worker_port_id,
        &thread.worker_data_json,
        &thread.shared_attachments,
    ) {
        shared.teardown_native();
        return WorkerOutcome::Error(message);
    }
    if let Err(message) = shared.evaluate_prepared(entry) {
        shared.teardown_native();
        return WorkerOutcome::Error(message);
    }
    let outcome = run_worker_loop(&shared, thread);
    if let WorkerOutcome::Exited(code) = outcome {
        shared.run_exit_hooks(code);
    }
    shared.teardown_native();
    outcome
}

fn run_worker_loop(shared: &Shared, thread: &WorkerThread) -> WorkerOutcome {
    loop {
        if thread.terminated.load(Ordering::SeqCst) {
            return WorkerOutcome::Terminated;
        }
        if let Err(message) = shared.pump_worker_realm() {
            return WorkerOutcome::Error(message);
        }
        if thread.terminated.load(Ordering::SeqCst) {
            return WorkerOutcome::Terminated;
        }
        if let Some(code) = shared.requested_exit() {
            return WorkerOutcome::Exited(code);
        }
        let (local_work, delay) = shared.worker_realm_status();
        let refed_ports = match thread.hub.lock() {
            Ok(hub) => hub.has_refed_port(RealmId::Worker(thread.id)),
            Err(_) => false,
        };
        let queued = !thread.events.is_empty();
        if !local_work && !refed_ports && !queued {
            return WorkerOutcome::Exited(shared.exit_code().unwrap_or(0));
        }
        let wait = if queued {
            Some(Duration::ZERO)
        } else if local_work {
            Some(delay.unwrap_or(WORKER_IO_POLL_INTERVAL))
        } else {
            delay
        };
        thread.events.wait_timeout(wait);
    }
}
