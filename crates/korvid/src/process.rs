//! Native child processes for `node:child_process` (ADR 032).
//!
//! `std::process::Command` spawns the child, and dedicated threads own its
//! pipes: stdin writes go through a channel with `written` acknowledgements so
//! JS `Writable` backpressure works, stdout/stderr readers push `data`/`end`
//! events, and a watcher polls the child for exit while accepting kill
//! commands. Events are drained by the owning realm's pump.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
#[cfg(not(any(unix, windows)))]
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::base64;
use crate::runner::ProcessCapability;

const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(5);
const PROCESS_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
const PROCESS_TERMINATE_GRACE: Duration = Duration::from_millis(100);
const READ_BUFFER_SIZE: usize = 16 * 1024;
const IPC_POLL_INTERVAL: Duration = Duration::from_millis(25);
const IPC_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const IPC_MAX_FRAME: usize = 64 * 1024 * 1024;

pub(crate) const FORK_ENTRY_ENV: &str = "KORVID_FORK_ENTRY";
pub(crate) const FORK_ARGS_ENV: &str = "KORVID_FORK_ARGS";
pub(crate) const FORK_IPC_CHANNEL_ENV: &str = "KORVID_IPC_CHANNEL";
pub(crate) const FORK_IPC_TOKEN_ENV: &str = "KORVID_IPC_TOKEN";

#[derive(Clone, Copy)]
enum StdioMode {
    Pipe,
    Inherit,
    Ignore,
}

fn stdio_for(mode: StdioMode) -> Stdio {
    match mode {
        StdioMode::Pipe => Stdio::piped(),
        StdioMode::Inherit => Stdio::inherit(),
        StdioMode::Ignore => Stdio::null(),
    }
}

/// A parsed `child_process` spawn request from the JS bridge.
pub(crate) struct SpawnRequest {
    pub(crate) program: String,
    args: Vec<String>,
    cwd: Option<String>,
    env: Option<BTreeMap<String, String>>,
    stdio: Option<Vec<String>>,
    detached: bool,
    extra_env: BTreeMap<String, String>,
    remove_env: Vec<String>,
    ipc: bool,
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpawnOptions {
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    env: Option<BTreeMap<String, String>>,
    #[serde(default)]
    stdio: Option<Vec<String>>,
    #[serde(default)]
    detached: bool,
}

impl SpawnRequest {
    pub(crate) fn parse(program: String, args_json: &str, options_json: &str) -> Result<Self, String> {
        if program.trim().is_empty() {
            return Err("child_process: command must be a non-empty string".to_owned());
        }
        let args: Vec<String> = if args_json.trim().is_empty() {
            Vec::new()
        } else {
            serde_json::from_str(args_json).map_err(|error| format!("child_process: invalid args: {error}"))?
        };
        let options: SpawnOptions = if options_json.trim().is_empty() {
            SpawnOptions::default()
        } else {
            serde_json::from_str(options_json).map_err(|error| format!("child_process: invalid options: {error}"))?
        };
        Ok(Self {
            program,
            args,
            cwd: options.cwd,
            env: options.env,
            stdio: options.stdio,
            detached: options.detached,
            extra_env: BTreeMap::new(),
            remove_env: Vec::new(),
            ipc: false,
        })
    }

    pub(crate) fn with_extra_env(mut self, key: &str, value: String) -> Self {
        self.extra_env.insert(key.to_owned(), value);
        self
    }

    pub(crate) fn remove_env(mut self, key: &str) -> Self {
        self.remove_env.push(key.to_owned());
        self
    }

    pub(crate) fn with_ipc(mut self) -> Self {
        self.ipc = true;
        self
    }

    fn stdio_modes(&self) -> Result<[StdioMode; 3], String> {
        let mut modes = [StdioMode::Pipe; 3];
        let Some(entries) = &self.stdio else {
            return Ok(modes);
        };
        if entries.len() > 3 {
            return Err("child_process: stdio supports at most 3 entries".to_owned());
        }
        for (index, entry) in entries.iter().enumerate() {
            modes[index] = match entry.as_str() {
                "pipe" => StdioMode::Pipe,
                "inherit" => StdioMode::Inherit,
                "ignore" => StdioMode::Ignore,
                other => {
                    return Err(format!(
                        "child_process: unsupported stdio mode `{other}` (expected pipe, inherit or ignore)"
                    ));
                }
            };
        }
        Ok(modes)
    }
}

pub(crate) struct Spawned {
    pub(crate) id: u64,
    pub(crate) pid: u32,
}

pub(crate) struct SyncSpawnResult {
    pub(crate) pid: u32,
    pub(crate) exit_code: Option<i32>,
    pub(crate) signal: Option<String>,
    pub(crate) stdout: Vec<u8>,
    pub(crate) stderr: Vec<u8>,
    pub(crate) error: Option<String>,
    pub(crate) timed_out: bool,
}

#[derive(Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SyncExtraOptions {
    #[serde(default)]
    input: Option<String>,
    #[serde(default)]
    timeout: Option<u64>,
}

pub(crate) enum ProcessEvent {
    Data {
        id: u64,
        stream: u8,
        bytes: Vec<u8>,
    },
    Written {
        id: u64,
        error: Option<String>,
    },
    End {
        id: u64,
        stream: u8,
    },
    Error {
        id: u64,
        message: String,
    },
    Exit {
        id: u64,
        code: Option<i32>,
        signal: Option<String>,
    },
    Close {
        id: u64,
        code: Option<i32>,
        signal: Option<String>,
    },
    IpcMessage {
        id: u64,
        data: String,
    },
    IpcDisconnect {
        id: u64,
    },
}

impl ProcessEvent {
    fn to_json(&self) -> String {
        match self {
            Self::Data { id, stream, bytes } => serde_json::json!({
                "type": "data",
                "id": id,
                "stream": stream,
                "data": base64::encode(bytes),
            })
            .to_string(),
            Self::Written { id, error } => serde_json::json!({
                "type": "written",
                "id": id,
                "error": error,
            })
            .to_string(),
            Self::End { id, stream } => serde_json::json!({
                "type": "end",
                "id": id,
                "stream": stream,
            })
            .to_string(),
            Self::Error { id, message } => serde_json::json!({
                "type": "error",
                "id": id,
                "message": message,
            })
            .to_string(),
            Self::Exit { id, code, signal } => serde_json::json!({
                "type": "exit",
                "id": id,
                "code": code,
                "signal": signal,
            })
            .to_string(),
            Self::Close { id, code, signal } => serde_json::json!({
                "type": "close",
                "id": id,
                "code": code,
                "signal": signal,
            })
            .to_string(),
            Self::IpcMessage { id, data } => serde_json::json!({
                "type": "message",
                "id": id,
                "data": data,
            })
            .to_string(),
            Self::IpcDisconnect { id } => serde_json::json!({
                "type": "disconnect",
                "id": id,
            })
            .to_string(),
        }
    }

    fn closed_id(&self) -> Option<u64> {
        match self {
            Self::Close { id, .. } => Some(*id),
            _ => None,
        }
    }

    fn process_id(&self) -> u64 {
        match self {
            Self::Data { id, .. }
            | Self::Written { id, .. }
            | Self::End { id, .. }
            | Self::Error { id, .. }
            | Self::Exit { id, .. }
            | Self::Close { id, .. }
            | Self::IpcMessage { id, .. }
            | Self::IpcDisconnect { id } => *id,
        }
    }
}

enum ChildCommand {
    Kill,
}

enum StdinCommand {
    Write(Vec<u8>),
    End,
    Close,
}

enum IpcCommand {
    Send(String),
    Disconnect,
}

struct IpcHandle {
    commands: Sender<IpcCommand>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

struct ProcessHandle {
    kill: Sender<ChildCommand>,
    stdin: Option<Sender<StdinCommand>>,
    ipc: Option<IpcHandle>,
    pid: u32,
    program: String,
    detached: bool,
    refed: bool,
    join: Option<JoinHandle<()>>,
    /// The job object owning the child's process tree (Windows; non-detached
    /// children only). Tree teardown and `process.kill(-pid)` terminate the
    /// whole job so descendants the shell forked die too.
    #[cfg(windows)]
    job: Option<crate::win32::Job>,
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        #[cfg(unix)]
        if !self.detached {
            unregister_child_group(self.pid);
        }
        #[cfg(windows)]
        if let Some(job) = &self.job {
            // A child that exited on its own leaves descendants it spawned
            // alive; teardown and tree kills already terminated the job.
            job.disarm();
        }
    }
}

impl Drop for ProcessRegistry {
    fn drop(&mut self) {
        drop_processes(&mut self.processes);
    }
}

fn terminate_child(handle: &ProcessHandle) {
    #[cfg(unix)]
    {
        signal_child_tree(handle.pid, "SIGTERM");
    }
    #[cfg(windows)]
    {
        if let Some(job) = &handle.job {
            job.terminate();
        } else {
            let _ = handle.kill.send(ChildCommand::Kill);
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = handle.kill.send(ChildCommand::Kill);
    }
}

fn force_kill_child(handle: &ProcessHandle) {
    #[cfg(unix)]
    {
        signal_child_tree(handle.pid, "SIGKILL");
    }
    #[cfg(windows)]
    if let Some(job) = &handle.job {
        job.terminate();
        return;
    }
    let _ = handle.kill.send(ChildCommand::Kill);
}

#[cfg(unix)]
fn signal_child_tree(pid: u32, signal: &str) {
    let _ = send_signal_tree(pid, signal);
}

/// Signal the child's process group, falling back to the child itself when
/// the group is already gone (the child changed its own process group). Every
/// child leads its own process group, so signalling the group reaches its
/// descendants too.
#[cfg(unix)]
fn send_signal_tree(pid: u32, signal: &str) -> Result<bool, String> {
    match send_unix_signal(pid, signal, true)? {
        true => Ok(true),
        false => send_unix_signal(pid, signal, false),
    }
}

#[cfg(unix)]
fn child_groups() -> &'static Mutex<std::collections::HashSet<u32>> {
    static GROUPS: std::sync::OnceLock<Mutex<std::collections::HashSet<u32>>> = std::sync::OnceLock::new();
    GROUPS.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

#[cfg(unix)]
fn register_child_group(pid: u32) {
    if let Ok(mut groups) = child_groups().lock() {
        groups.insert(pid);
    }
}

#[cfg(unix)]
fn unregister_child_group(pid: u32) {
    if let Ok(mut groups) = child_groups().lock() {
        groups.remove(&pid);
    }
}

/// Forward a termination signal received by the parent to every tracked
/// non-detached child process group (Unix). Children lead their own process
/// groups for tree teardown, so this keeps terminal `Ctrl-C`/`Ctrl-\` and
/// `SIGTERM` reaching them like children in the parent's own group.
#[cfg(unix)]
pub(crate) fn forward_signal_to_child_groups(raw: i32) {
    use rustix::process::{Pid, Signal, kill_process_group};
    let Some(signal) = Signal::from_named_raw(raw) else {
        return;
    };
    let Ok(groups) = child_groups().lock() else {
        return;
    };
    for pid in groups.iter() {
        let Some(target) = i32::try_from(*pid).ok().and_then(Pid::from_raw) else {
            continue;
        };
        let _ = kill_process_group(target, signal);
    }
}

fn drop_processes(handles: &mut HashMap<u64, ProcessHandle>) {
    for handle in handles.values() {
        if !handle.detached
            && let Some(stdin) = &handle.stdin
        {
            let _ = stdin.send(StdinCommand::Close);
        }
        if !handle.detached {
            terminate_child(handle);
        }
        if let Some(ipc) = &handle.ipc {
            ipc.stop.store(true, Ordering::SeqCst);
            let _ = ipc.commands.send(IpcCommand::Disconnect);
        }
    }
    let deadline = Instant::now() + PROCESS_JOIN_TIMEOUT;
    for (_, mut handle) in handles.drain() {
        if let Some(mut ipc) = handle.ipc.take()
            && let Some(join) = ipc.join.take()
        {
            while !join.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if join.is_finished() {
                match join.join() {
                    Ok(()) => {}
                    Err(_) => eprintln!("korvid: IPC thread panicked during teardown"),
                }
            }
        }
        if handle.detached {
            continue;
        }
        let Some(join) = handle.join.take() else {
            continue;
        };
        let grace = Instant::now() + PROCESS_TERMINATE_GRACE;
        while !join.is_finished() && Instant::now() < grace {
            thread::sleep(Duration::from_millis(1));
        }
        if !join.is_finished() {
            force_kill_child(&handle);
        }
        while !join.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        if join.is_finished() {
            match join.join() {
                Ok(()) => {}
                Err(_) => eprintln!("korvid: child process watcher panicked during teardown"),
            }
        }
    }
}

struct ProcessRegistry {
    next_id: u64,
    processes: HashMap<u64, ProcessHandle>,
}

impl ProcessRegistry {
    fn new() -> Self {
        Self {
            next_id: 1,
            processes: HashMap::new(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ProcessManager {
    inner: Arc<Mutex<ProcessRegistry>>,
    events: Arc<Mutex<VecDeque<ProcessEvent>>>,
}

impl Default for ProcessManager {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(ProcessRegistry::new())),
            events: Arc::new(Mutex::new(VecDeque::new())),
        }
    }
}

impl fmt::Debug for ProcessManager {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ProcessManager").finish_non_exhaustive()
    }
}

impl ProcessManager {
    pub(crate) fn has_active(&self) -> bool {
        if self.events.lock().is_ok_and(|events| !events.is_empty()) {
            return true;
        }
        self.inner
            .lock()
            .is_ok_and(|registry| registry.processes.values().any(|handle| handle.refed))
    }

    pub(crate) fn take_events_json(&self) -> String {
        let mut events = match self.events.lock() {
            Ok(mut queue) => queue.drain(..).collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        if events.is_empty() {
            return String::new();
        }
        let mut closed = Vec::new();
        for event in &events {
            if let Some(id) = event.closed_id() {
                closed.push(id);
            }
        }
        let mut joins = Vec::new();
        let mut ipc_joins = Vec::new();
        if !closed.is_empty()
            && let Ok(mut registry) = self.inner.lock()
        {
            for id in closed {
                if let Some(mut handle) = registry.processes.remove(&id) {
                    if let Some(mut ipc) = handle.ipc.take() {
                        ipc.stop.store(true, Ordering::SeqCst);
                        let _ = ipc.commands.send(IpcCommand::Disconnect);
                        if let Some(join) = ipc.join.take() {
                            ipc_joins.push(join);
                        }
                    }
                    if let Some(join) = handle.join.take() {
                        joins.push(join);
                    }
                }
            }
        }
        for join in ipc_joins {
            match join.join() {
                Ok(()) => {}
                Err(_) => eprintln!("korvid: IPC thread panicked"),
            }
        }
        for join in joins {
            match join.join() {
                Ok(()) => {}
                Err(_) => eprintln!("korvid: child process watcher panicked"),
            }
        }
        // A closed child's IPC thread may flush its last messages and the
        // disconnect while we were joining it; deliver those before `close`.
        let late = match self.events.lock() {
            Ok(mut queue) => queue.drain(..).collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        };
        if !late.is_empty() {
            let mut merged = Vec::with_capacity(events.len() + late.len());
            let mut late = late;
            for event in events {
                if let ProcessEvent::Close { id, .. } = &event {
                    let id = *id;
                    let mut index = 0;
                    while index < late.len() {
                        if late[index].process_id() == id {
                            merged.push(late.remove(index));
                        } else {
                            index += 1;
                        }
                    }
                }
                merged.push(event);
            }
            merged.extend(late);
            events = merged;
        }
        let encoded = events.iter().map(ProcessEvent::to_json).collect::<Vec<_>>().join(",");
        format!("[{encoded}]")
    }

    pub(crate) fn spawn(&self, mut request: SpawnRequest) -> Result<Spawned, String> {
        let modes = request.stdio_modes()?;
        let id = match self.inner.lock() {
            Ok(mut registry) => {
                let id = registry.next_id;
                registry.next_id += 1;
                id
            }
            Err(_) => return Err("child_process: process registry is unavailable".to_owned()),
        };
        let ipc_setup = if request.ipc {
            let setup = create_ipc_listener()?;
            request
                .extra_env
                .insert(FORK_IPC_CHANNEL_ENV.to_owned(), setup.address.clone());
            request
                .extra_env
                .insert(FORK_IPC_TOKEN_ENV.to_owned(), setup.token.clone());
            Some(setup)
        } else {
            None
        };
        let mut command = Command::new(&request.program);
        command.args(&request.args);
        if let Some(cwd) = &request.cwd {
            command.current_dir(cwd);
        }
        if let Some(env) = &request.env {
            command.env_clear();
            command.envs(env);
        }
        command.envs(&request.extra_env);
        for key in &request.remove_env {
            command.env_remove(key);
        }
        if !request.ipc {
            // Internal fork handoff variables never leak into ordinary
            // children; a fork child is configured explicitly below.
            for key in [FORK_ENTRY_ENV, FORK_ARGS_ENV, FORK_IPC_CHANNEL_ENV, FORK_IPC_TOKEN_ENV] {
                command.env_remove(key);
            }
        }
        command
            .stdin(stdio_for(modes[0]))
            .stdout(stdio_for(modes[1]))
            .stderr(stdio_for(modes[2]));
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Every child leads its own process group so realm teardown and
            // `process.kill(-pid)` can signal its whole tree; `detached` only
            // exempts the child from realm teardown.
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("child_process: cannot spawn `{}`: {error}", request.program))?;
        let pid = child.id();
        #[cfg(windows)]
        let job = if request.detached {
            None
        } else {
            use std::os::windows::io::AsRawHandle;
            crate::win32::Job::attach(child.as_raw_handle())
        };
        #[cfg(unix)]
        if !request.detached {
            crate::signals::ensure_process_guard();
        }
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        let ipc = match ipc_setup {
            Some(setup) => {
                let (commands, receiver) = mpsc::channel();
                let stop = Arc::new(AtomicBool::new(false));
                let thread_stop = stop.clone();
                let events = self.events.clone();
                match thread::Builder::new()
                    .name(format!("korvid-ipc-{id}"))
                    .spawn(move || run_ipc_parent(id, setup, events, thread_stop, receiver))
                {
                    Ok(join) => Some(IpcHandle {
                        commands,
                        stop,
                        join: Some(join),
                    }),
                    Err(error) => {
                        if let Ok(mut child) = child.lock() {
                            let _ = child.kill();
                        }
                        return Err(format!("child_process: cannot start IPC channel: {error}"));
                    }
                }
            }
            None => None,
        };

        let (stdin_sender, stdin_join) = match stdin_pipe {
            Some(stdin) => match spawn_stdin_writer(id, stdin, self.events.clone()) {
                Ok((sender, join)) => (Some(sender), Some(join)),
                Err(error) => {
                    if let Ok(mut child) = child.lock() {
                        let _ = child.kill();
                    }
                    return Err(error);
                }
            },
            None => (None, None),
        };
        let mut reader_joins = Vec::new();
        for (stream, pipe) in [
            (0u8, stdout_pipe.map(Pipe::Stdout)),
            (1u8, stderr_pipe.map(Pipe::Stderr)),
        ] {
            let Some(pipe) = pipe else {
                continue;
            };
            match spawn_pipe_reader(id, stream, pipe, self.events.clone()) {
                Ok(join) => reader_joins.push(join),
                Err(error) => {
                    if let Ok(mut child) = child.lock() {
                        let _ = child.kill();
                    }
                    if let Some(stdin) = &stdin_sender {
                        let _ = stdin.send(StdinCommand::Close);
                    }
                    return Err(error);
                }
            }
        }
        let (kill_sender, kill_receiver) = mpsc::channel();
        let watcher_child = child.clone();
        let watcher_stdin = stdin_sender.clone();
        let events = self.events.clone();
        let join = match thread::Builder::new()
            .name(format!("korvid-process-{id}"))
            .spawn(move || {
                watch_process(
                    id,
                    watcher_child,
                    kill_receiver,
                    watcher_stdin,
                    stdin_join,
                    reader_joins,
                    events,
                );
            }) {
            Ok(join) => join,
            Err(error) => {
                if let Ok(mut child) = child.lock() {
                    let _ = child.kill();
                }
                if let Some(stdin) = &stdin_sender {
                    let _ = stdin.send(StdinCommand::Close);
                }
                if let Some(ipc) = &ipc {
                    ipc.stop.store(true, Ordering::SeqCst);
                    let _ = ipc.commands.send(IpcCommand::Disconnect);
                }
                return Err(format!("child_process: cannot start process watcher: {error}"));
            }
        };
        let mut registry = match self.inner.lock() {
            Ok(registry) => registry,
            Err(_) => {
                let _ = kill_sender.send(ChildCommand::Kill);
                if let Some(ipc) = &ipc {
                    ipc.stop.store(true, Ordering::SeqCst);
                    let _ = ipc.commands.send(IpcCommand::Disconnect);
                }
                return Err("child_process: process registry is unavailable".to_owned());
            }
        };
        #[cfg(unix)]
        if !request.detached {
            register_child_group(pid);
        }
        registry.processes.insert(
            id,
            ProcessHandle {
                kill: kill_sender,
                stdin: stdin_sender,
                ipc,
                pid,
                program: request.program,
                detached: request.detached,
                refed: true,
                join: Some(join),
                #[cfg(windows)]
                job,
            },
        );
        Ok(Spawned { id, pid })
    }

    pub(crate) fn write(&self, id: u64, bytes: Vec<u8>) -> bool {
        let Ok(registry) = self.inner.lock() else {
            return false;
        };
        match registry.processes.get(&id).and_then(|handle| handle.stdin.as_ref()) {
            Some(stdin) => stdin.send(StdinCommand::Write(bytes)).is_ok(),
            None => false,
        }
    }

    pub(crate) fn end(&self, id: u64) -> bool {
        let Ok(registry) = self.inner.lock() else {
            return false;
        };
        match registry.processes.get(&id).and_then(|handle| handle.stdin.as_ref()) {
            Some(stdin) => stdin.send(StdinCommand::End).is_ok(),
            None => false,
        }
    }

    pub(crate) fn send(&self, id: u64, data: String) -> bool {
        let Ok(registry) = self.inner.lock() else {
            return false;
        };
        match registry.processes.get(&id).and_then(|handle| handle.ipc.as_ref()) {
            Some(ipc) => ipc.commands.send(IpcCommand::Send(data)).is_ok(),
            None => false,
        }
    }

    pub(crate) fn disconnect(&self, id: u64) -> bool {
        let Ok(registry) = self.inner.lock() else {
            return false;
        };
        match registry.processes.get(&id).and_then(|handle| handle.ipc.as_ref()) {
            Some(ipc) => ipc.commands.send(IpcCommand::Disconnect).is_ok(),
            None => false,
        }
    }

    /// Signal a tracked child. With `tree` the child's whole process group is
    /// signalled on Unix, so a command the shell forked instead of exec'ing
    /// (`sh -c` does not always exec) dies too and its stdio pipes close.
    pub(crate) fn kill(
        &self,
        id: u64,
        signal: &str,
        capability: &ProcessCapability,
        tree: bool,
    ) -> Result<bool, String> {
        let Ok(registry) = self.inner.lock() else {
            return Ok(false);
        };
        let Some(handle) = registry.processes.get(&id) else {
            return Ok(false);
        };
        authorize_spawn(capability, &handle.program)?;
        #[cfg(unix)]
        if tree {
            return send_signal_tree(handle.pid, signal);
        }
        kill_child_handle(handle, signal, tree)
    }

    /// `process.kill(pid, signal)` for a child tracked by this realm. `0`
    /// probes whether the child is still alive; on Unix a negative pid targets
    /// the child's process group (every child leads its own group).
    pub(crate) fn kill_pid(&self, pid: i32, signal: &str, capability: &ProcessCapability) -> Result<String, String> {
        if matches!(capability, ProcessCapability::Disabled) {
            return Err("korvid: process control is disabled: set `[capabilities] process` in korvid.toml".to_owned());
        }
        let registry = match self.inner.lock() {
            Ok(registry) => registry,
            Err(_) => return Ok(serde_json::json!({ "error": "ESRCH" }).to_string()),
        };
        let group = pid < 0;
        let target = pid.unsigned_abs();
        let found = registry.processes.values().find(|handle| handle.pid == target);
        let Some(handle) = found else {
            return Ok(serde_json::json!({ "error": "ESRCH" }).to_string());
        };
        match kill_child_handle(handle, signal, group)? {
            true => Ok(serde_json::json!({ "ok": true }).to_string()),
            false => Ok(serde_json::json!({ "error": "ESRCH" }).to_string()),
        }
    }

    pub(crate) fn set_ref(&self, id: u64, refed: bool) -> bool {
        let Ok(mut registry) = self.inner.lock() else {
            return false;
        };
        if let Some(handle) = registry.processes.get_mut(&id) {
            handle.refed = refed;
            true
        } else {
            false
        }
    }
}

enum Pipe {
    Stdout(std::process::ChildStdout),
    Stderr(std::process::ChildStderr),
}

impl Read for Pipe {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Stdout(pipe) => pipe.read(buffer),
            Self::Stderr(pipe) => pipe.read(buffer),
        }
    }
}

fn spawn_stdin_writer(
    id: u64,
    stdin: ChildStdin,
    events: Arc<Mutex<VecDeque<ProcessEvent>>>,
) -> Result<(Sender<StdinCommand>, JoinHandle<()>), String> {
    let (sender, receiver) = mpsc::channel();
    let join = thread::Builder::new()
        .name(format!("korvid-stdin-{id}"))
        .spawn(move || run_stdin_writer(id, stdin, receiver, events))
        .map_err(|error| format!("child_process: cannot start stdin writer: {error}"))?;
    Ok((sender, join))
}

fn run_stdin_writer(
    id: u64,
    mut stdin: ChildStdin,
    receiver: Receiver<StdinCommand>,
    events: Arc<Mutex<VecDeque<ProcessEvent>>>,
) {
    while let Ok(command) = receiver.recv() {
        match command {
            StdinCommand::Write(bytes) => match stdin.write_all(&bytes).and_then(|_| stdin.flush()) {
                Ok(()) => push_event(&events, ProcessEvent::Written { id, error: None }),
                Err(error) => {
                    push_event(
                        &events,
                        ProcessEvent::Written {
                            id,
                            error: Some(error.to_string()),
                        },
                    );
                    break;
                }
            },
            StdinCommand::End => {
                if let Err(error) = stdin.flush() {
                    push_event(
                        &events,
                        ProcessEvent::Written {
                            id,
                            error: Some(error.to_string()),
                        },
                    );
                }
                break;
            }
            StdinCommand::Close => break,
        }
    }
    drop(stdin);
}

fn spawn_pipe_reader(
    id: u64,
    stream: u8,
    pipe: Pipe,
    events: Arc<Mutex<VecDeque<ProcessEvent>>>,
) -> Result<JoinHandle<()>, String> {
    let name = match pipe {
        Pipe::Stdout(_) => format!("korvid-stdout-{id}"),
        Pipe::Stderr(_) => format!("korvid-stderr-{id}"),
    };
    thread::Builder::new()
        .name(name)
        .spawn(move || run_pipe_reader(id, stream, pipe, events))
        .map_err(|error| format!("child_process: cannot start stdio reader: {error}"))
}

fn run_pipe_reader(id: u64, stream: u8, mut pipe: Pipe, events: Arc<Mutex<VecDeque<ProcessEvent>>>) {
    let mut buffer = [0u8; READ_BUFFER_SIZE];
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => push_event(
                &events,
                ProcessEvent::Data {
                    id,
                    stream,
                    bytes: buffer[..count].to_vec(),
                },
            ),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                push_event(
                    &events,
                    ProcessEvent::Error {
                        id,
                        message: error.to_string(),
                    },
                );
                break;
            }
        }
    }
    push_event(&events, ProcessEvent::End { id, stream });
}

fn watch_process(
    id: u64,
    child: Arc<Mutex<Child>>,
    kill_receiver: Receiver<ChildCommand>,
    stdin: Option<Sender<StdinCommand>>,
    stdin_join: Option<JoinHandle<()>>,
    reader_joins: Vec<JoinHandle<()>>,
    events: Arc<Mutex<VecDeque<ProcessEvent>>>,
) {
    let status = loop {
        let waited = match child.lock() {
            Ok(mut child) => child.try_wait(),
            Err(_) => break None,
        };
        match waited {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(error) => {
                push_event(
                    &events,
                    ProcessEvent::Error {
                        id,
                        message: error.to_string(),
                    },
                );
                break None;
            }
        }
        match kill_receiver.try_recv() {
            Ok(ChildCommand::Kill) => {
                if let Ok(mut child) = child.lock()
                    && let Err(error) = child.kill()
                {
                    push_event(
                        &events,
                        ProcessEvent::Error {
                            id,
                            message: error.to_string(),
                        },
                    );
                }
            }
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => {}
        }
        thread::sleep(WATCH_POLL_INTERVAL);
    };
    let (code, signal) = match status {
        Some(status) => exit_parts(status),
        None => (None, None),
    };
    push_event(
        &events,
        ProcessEvent::Exit {
            id,
            code,
            signal: signal.clone(),
        },
    );
    if let Some(stdin) = stdin {
        let _ = stdin.send(StdinCommand::Close);
    }
    if let Some(join) = stdin_join {
        match join.join() {
            Ok(()) => {}
            Err(_) => eprintln!("korvid: stdin writer panicked"),
        }
    }
    for join in reader_joins {
        match join.join() {
            Ok(()) => {}
            Err(_) => eprintln!("korvid: stdio reader panicked"),
        }
    }
    push_event(&events, ProcessEvent::Close { id, code, signal });
}

/// Run a child to completion on the calling thread (`spawnSync` and friends).
/// The caller's thread blocks until the child exits or `timeout` elapses.
pub(crate) fn spawn_sync(
    program: String,
    args_json: &str,
    options_json: &str,
    capability: &ProcessCapability,
) -> Result<SyncSpawnResult, String> {
    let request = SpawnRequest::parse(program, args_json, options_json)?;
    authorize_spawn(capability, &request.program)?;
    let modes = request.stdio_modes()?;
    let extra: SyncExtraOptions = if options_json.trim().is_empty() {
        SyncExtraOptions::default()
    } else {
        serde_json::from_str(options_json).map_err(|error| format!("child_process: invalid options: {error}"))?
    };
    let input = match &extra.input {
        Some(text) if !text.is_empty() => {
            Some(crate::base64::decode(text).map_err(|error| format!("child_process: invalid input: {error}"))?)
        }
        _ => None,
    };
    let mut command = Command::new(&request.program);
    command.args(&request.args);
    if let Some(cwd) = &request.cwd {
        command.current_dir(cwd);
    }
    if let Some(env) = &request.env {
        command.env_clear();
        command.envs(env);
    }
    command.envs(&request.extra_env);
    for key in &request.remove_env {
        command.env_remove(key);
    }
    for key in [FORK_ENTRY_ENV, FORK_ARGS_ENV, FORK_IPC_CHANNEL_ENV, FORK_IPC_TOKEN_ENV] {
        command.env_remove(key);
    }
    command
        .stdin(stdio_for(modes[0]))
        .stdout(stdio_for(modes[1]))
        .stderr(stdio_for(modes[2]));
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            return Ok(SyncSpawnResult {
                pid: 0,
                exit_code: None,
                signal: None,
                stdout: Vec::new(),
                stderr: Vec::new(),
                error: Some(format!("child_process: cannot spawn `{}`: {error}", request.program)),
                timed_out: false,
            });
        }
    };
    let pid = child.id();
    // A synchronous command is never detached: attach its tree to a job on
    // Windows so a timeout kills the command the shell forked too.
    #[cfg(windows)]
    let job = {
        use std::os::windows::io::AsRawHandle;
        crate::win32::Job::attach(child.as_raw_handle())
    };
    let stdin = child.stdin.take();
    let stdout_reader = child
        .stdout
        .take()
        .map(|pipe| thread::spawn(move || read_all_bytes(pipe)));
    let stderr_reader = child
        .stderr
        .take()
        .map(|pipe| thread::spawn(move || read_all_bytes(pipe)));
    let input_writer = match (stdin, input) {
        (Some(mut pipe), Some(bytes)) => Some(thread::spawn(move || {
            let _ = pipe.write_all(&bytes);
            let _ = pipe.flush();
        })),
        (Some(pipe), None) => {
            drop(pipe);
            None
        }
        (None, _) => None,
    };
    let started = Instant::now();
    let timeout = extra.timeout.filter(|millis| *millis > 0).map(Duration::from_millis);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if let Some(limit) = timeout
                    && started.elapsed() >= limit
                {
                    timed_out = true;
                    #[cfg(windows)]
                    {
                        if let Some(job) = &job {
                            job.terminate();
                        } else {
                            let _ = child.kill();
                        }
                    }
                    #[cfg(not(windows))]
                    {
                        let _ = child.kill();
                    }
                    break child.wait().ok();
                }
                thread::sleep(WATCH_POLL_INTERVAL);
            }
            Err(_) => break None,
        }
    };
    if let Some(join) = input_writer {
        let _ = join.join();
    }
    #[cfg(windows)]
    if let Some(job) = &job
        && !timed_out
    {
        // The command exited on its own: leave its descendants alive.
        job.disarm();
    }
    let stdout = stdout_reader.and_then(|join| join.join().ok()).unwrap_or_default();
    let stderr = stderr_reader.and_then(|join| join.join().ok()).unwrap_or_default();
    let (exit_code, signal) = match status {
        Some(status) => exit_parts(status),
        None => (None, None),
    };
    Ok(SyncSpawnResult {
        pid,
        exit_code,
        signal,
        stdout,
        stderr,
        error: None,
        timed_out,
    })
}

fn read_all_bytes<R: Read>(mut reader: R) -> Vec<u8> {
    let mut out = Vec::new();
    let mut buffer = [0u8; READ_BUFFER_SIZE];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => out.extend_from_slice(&buffer[..count]),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    out
}

fn push_event(events: &Arc<Mutex<VecDeque<ProcessEvent>>>, event: ProcessEvent) {
    if let Ok(mut queue) = events.lock() {
        queue.push_back(event);
    }
}

fn exit_parts(status: ExitStatus) -> (Option<i32>, Option<String>) {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return (None, Some(signal_name(signal)));
        }
    }
    (status.code(), None)
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP",
        2 => "SIGINT",
        3 => "SIGQUIT",
        6 => "SIGABRT",
        9 => "SIGKILL",
        13 => "SIGPIPE",
        14 => "SIGALRM",
        15 => "SIGTERM",
        other => return format!("SIG{other}"),
    }
    .to_owned()
}

fn kill_child_handle(handle: &ProcessHandle, signal: &str, group: bool) -> Result<bool, String> {
    #[cfg(unix)]
    {
        send_unix_signal(handle.pid, signal, group)
    }
    #[cfg(windows)]
    {
        if signal == "0" {
            return Ok(true);
        }
        // A process-group kill (`process.kill(-pid)`) terminates the child's
        // whole job on Windows; `child.kill()` still targets the direct child.
        if group && let Some(job) = &handle.job {
            job.terminate();
            return Ok(true);
        }
        Ok(handle.kill.send(ChildCommand::Kill).is_ok())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = group;
        if signal == "0" {
            return Ok(true);
        }
        Ok(handle.kill.send(ChildCommand::Kill).is_ok())
    }
}

#[cfg(unix)]
fn send_unix_signal(pid: u32, signal: &str, group: bool) -> Result<bool, String> {
    use rustix::process::{Pid, kill_process, kill_process_group, test_kill_process, test_kill_process_group};
    let raw = i32::try_from(pid).map_err(|_| "child_process: pid is out of range".to_owned())?;
    let target = Pid::from_raw(raw).ok_or_else(|| "child_process: invalid pid".to_owned())?;
    if signal == "0" {
        let result = if group {
            test_kill_process_group(target)
        } else {
            test_kill_process(target)
        };
        return match result {
            Ok(()) => Ok(true),
            Err(rustix::io::Errno::SRCH) => Ok(false),
            Err(error) => Err(format!("child_process: kill: {error}")),
        };
    }
    let parsed = parse_unix_signal(signal)?;
    let result = if group {
        kill_process_group(target, parsed)
    } else {
        kill_process(target, parsed)
    };
    match result {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::SRCH) => Ok(false),
        Err(error) => Err(format!("child_process: kill: {error}")),
    }
}

#[cfg(unix)]
fn parse_unix_signal(signal: &str) -> Result<rustix::process::Signal, String> {
    use rustix::process::Signal;
    let trimmed = signal.trim();
    if let Ok(raw) = trimmed.parse::<i32>() {
        return Signal::from_named_raw(raw).ok_or_else(|| format!("child_process: unknown signal `{signal}`"));
    }
    let upper = trimmed.to_ascii_uppercase();
    let name = upper.strip_prefix("SIG").unwrap_or(&upper);
    let parsed = match name {
        "HUP" => Signal::HUP,
        "INT" => Signal::INT,
        "QUIT" => Signal::QUIT,
        "ILL" => Signal::ILL,
        "TRAP" => Signal::TRAP,
        "ABRT" | "IOT" => Signal::ABORT,
        "BUS" => Signal::BUS,
        "FPE" => Signal::FPE,
        "KILL" => Signal::KILL,
        "USR1" => Signal::USR1,
        "SEGV" => Signal::SEGV,
        "USR2" => Signal::USR2,
        "PIPE" => Signal::PIPE,
        "ALRM" => Signal::ALARM,
        "TERM" => Signal::TERM,
        "CHLD" | "CLD" => Signal::CHILD,
        "CONT" => Signal::CONT,
        "STOP" => Signal::STOP,
        "TSTP" => Signal::TSTP,
        "URG" => Signal::URG,
        "WINCH" => Signal::WINCH,
        _ => return Err(format!("child_process: unknown signal `{signal}`")),
    };
    Ok(parsed)
}

/// The current process's parent process id (`process.ppid`).
pub(crate) fn current_ppid() -> u32 {
    #[cfg(unix)]
    {
        rustix::process::getppid().map_or(0, |pid| u32::try_from(pid.as_raw_pid()).unwrap_or(0))
    }
    #[cfg(windows)]
    {
        static PPID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        *PPID.get_or_init(|| {
            let Ok(pid) = sysinfo::get_current_pid() else {
                return 0;
            };
            let mut system = sysinfo::System::new();
            system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]));
            system
                .process(pid)
                .and_then(|process| process.parent())
                .map_or(0, |parent| parent.as_u32())
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}

/// Check whether the process capability allows spawning `program`.
pub(crate) fn authorize_spawn(capability: &ProcessCapability, program: &str) -> Result<(), String> {
    match capability {
        ProcessCapability::Disabled => {
            Err("korvid: process spawning is disabled: set `[capabilities] process` in korvid.toml".to_owned())
        }
        ProcessCapability::Unrestricted => Ok(()),
        ProcessCapability::AllowList(patterns) => {
            let name = executable_name(program);
            if pattern_matches(patterns, &name) {
                Ok(())
            } else {
                Err(format!(
                    "korvid: spawning `{name}` is not allowed by [capabilities] process"
                ))
            }
        }
    }
}

fn executable_name(program: &str) -> String {
    let name = std::path::Path::new(program)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(program);
    name.to_ascii_lowercase()
}

fn pattern_matches(patterns: &[String], name: &str) -> bool {
    let mut candidates = vec![name.to_owned()];
    for suffix in [".exe", ".cmd", ".bat"] {
        if let Some(stem) = name.strip_suffix(suffix) {
            candidates.push(stem.to_owned());
        }
        #[cfg(windows)]
        if !name.ends_with(suffix) {
            candidates.push(format!("{name}{suffix}"));
        }
    }
    patterns.iter().any(|pattern| {
        let pattern = pattern.to_ascii_lowercase();
        if let Some(suffix) = pattern.strip_prefix("*.") {
            name == suffix || name.ends_with(&format!(".{suffix}"))
        } else {
            candidates.iter().any(|candidate| candidate == &pattern)
        }
    })
}

struct IpcSetup {
    listener: IpcListener,
    token: String,
    address: String,
}

#[cfg(unix)]
type IpcListener = UnixListener;
#[cfg(unix)]
type IpcStream = UnixStream;
#[cfg(windows)]
type IpcListener = crate::win32::PipeListener;
#[cfg(windows)]
type IpcStream = crate::win32::PipeStream;
#[cfg(not(any(unix, windows)))]
type IpcListener = TcpListener;
#[cfg(not(any(unix, windows)))]
type IpcStream = TcpStream;

impl Drop for IpcSetup {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&self.address);
        }
    }
}

fn random_ipc_token() -> Result<String, String> {
    let mut random = [0u8; 16];
    getrandom::getrandom(&mut random).map_err(|error| format!("cannot generate an IPC token: {error}"))?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(unix)]
fn bind_ipc_listener(token: String) -> Result<IpcSetup, String> {
    use std::os::unix::fs::PermissionsExt;
    let mut random = [0u8; 8];
    getrandom::getrandom(&mut random).map_err(|error| format!("cannot generate an IPC socket name: {error}"))?;
    let name = random.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    // Socket paths are limited to sizeof(sun_path) (104 bytes on macOS); fall
    // back to /tmp when the platform temp directory is too deep.
    let file_name = format!("kv-{name}.sock");
    let mut candidates = vec![std::env::temp_dir()];
    let fallback = std::path::PathBuf::from("/tmp");
    if candidates[0] != fallback {
        candidates.push(fallback);
    }
    let path = candidates
        .into_iter()
        .map(|dir| dir.join(&file_name))
        .find(|candidate| candidate.to_string_lossy().len() < 100)
        .ok_or_else(|| "cannot find a short temporary directory for the IPC socket".to_owned())?;
    let address = path.to_string_lossy().into_owned();
    let listener =
        UnixListener::bind(&path).map_err(|error| format!("cannot bind the IPC socket `{address}`: {error}"))?;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    if let Err(error) = listener.set_nonblocking(true) {
        let _ = std::fs::remove_file(&path);
        return Err(format!("cannot configure the IPC socket: {error}"));
    }
    Ok(IpcSetup {
        listener,
        token,
        address,
    })
}

#[cfg(windows)]
fn bind_ipc_listener(token: String) -> Result<IpcSetup, String> {
    let listener = crate::win32::PipeListener::bind()?;
    let address = listener.name().to_owned();
    Ok(IpcSetup {
        listener,
        token,
        address,
    })
}

#[cfg(not(any(unix, windows)))]
fn bind_ipc_listener(token: String) -> Result<IpcSetup, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|error| format!("cannot bind the IPC channel: {error}"))?;
    let address = listener
        .local_addr()
        .map_err(|error| format!("cannot read the IPC channel address: {error}"))?
        .to_string();
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("cannot configure the IPC channel: {error}"))?;
    Ok(IpcSetup {
        listener,
        token,
        address,
    })
}

fn create_ipc_listener() -> Result<IpcSetup, String> {
    let token = random_ipc_token()?;
    bind_ipc_listener(token)
}

#[cfg(unix)]
fn connect_ipc_stream(address: &str) -> std::io::Result<IpcStream> {
    UnixStream::connect(address)
}

#[cfg(windows)]
fn connect_ipc_stream(address: &str) -> std::io::Result<IpcStream> {
    crate::win32::PipeStream::connect(address)
}

#[cfg(not(any(unix, windows)))]
fn connect_ipc_stream(address: &str) -> std::io::Result<IpcStream> {
    TcpStream::connect(address)
}

fn write_ipc_frame(stream: &mut IpcStream, payload: &str) -> std::io::Result<()> {
    let bytes = payload.as_bytes();
    let length = u32::try_from(bytes.len())
        .map_err(|_| std::io::Error::new(ErrorKind::InvalidInput, "IPC frame is too large"))?;
    stream.write_all(&length.to_le_bytes())?;
    stream.write_all(bytes)?;
    stream.flush()
}

fn read_exact_or_eof(stream: &mut IpcStream, mut buffer: &mut [u8]) -> std::io::Result<bool> {
    while !buffer.is_empty() {
        match stream.read(buffer) {
            Ok(0) => return Ok(false),
            Ok(count) => {
                let (_, rest) = buffer.split_at_mut(count);
                buffer = rest;
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

fn read_ipc_frame_blocking(stream: &mut IpcStream) -> std::io::Result<Option<String>> {
    let mut header = [0u8; 4];
    if !read_exact_or_eof(stream, &mut header)? {
        return Ok(None);
    }
    let length = u32::from_le_bytes(header) as usize;
    if length > IPC_MAX_FRAME {
        return Err(std::io::Error::new(ErrorKind::InvalidData, "IPC frame is too large"));
    }
    let mut payload = vec![0u8; length];
    if !read_exact_or_eof(stream, &mut payload)? {
        return Ok(None);
    }
    String::from_utf8(payload)
        .map(Some)
        .map_err(|error| std::io::Error::new(ErrorKind::InvalidData, error))
}

fn take_ipc_frame(buffer: &mut Vec<u8>) -> Option<Result<String, String>> {
    if buffer.len() < 4 {
        return None;
    }
    let length = u32::from_le_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]) as usize;
    if length > IPC_MAX_FRAME {
        buffer.clear();
        return Some(Err("IPC frame is too large".to_owned()));
    }
    if buffer.len() < 4 + length {
        return None;
    }
    let payload = buffer[4..4 + length].to_vec();
    buffer.drain(..4 + length);
    Some(String::from_utf8(payload).map_err(|_| "IPC message is not UTF-8".to_owned()))
}

fn accept_ipc_connection(setup: &IpcSetup, stop: &AtomicBool) -> Result<IpcStream, String> {
    #[cfg(windows)]
    {
        setup.listener.accept(stop)
    }
    #[cfg(not(windows))]
    {
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err("IPC channel closed".to_owned());
            }
            match setup.listener.accept() {
                Ok((stream, _)) => {
                    stream
                        .set_nonblocking(false)
                        .map_err(|error| format!("cannot configure the IPC stream: {error}"))?;
                    return Ok(stream);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(format!("IPC accept failed: {error}")),
            }
        }
    }
}

fn verify_ipc_token(stream: &mut IpcStream, token: &str, stop: &AtomicBool) -> Result<Vec<u8>, String> {
    stream
        .set_read_timeout(Some(Duration::from_millis(100)))
        .map_err(|error| format!("cannot configure the IPC handshake: {error}"))?;
    let deadline = Instant::now() + IPC_HANDSHAKE_TIMEOUT;
    let mut buffer = Vec::new();
    while !buffer.contains(&b'\n') {
        if stop.load(Ordering::SeqCst) {
            return Err("IPC handshake cancelled".to_owned());
        }
        if Instant::now() > deadline {
            return Err("IPC handshake timed out".to_owned());
        }
        let mut chunk = [0u8; 256];
        match stream.read(&mut chunk) {
            Ok(0) => return Err("IPC channel closed during handshake".to_owned()),
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(error) => return Err(format!("IPC handshake failed: {error}")),
        }
    }
    let position = buffer.iter().position(|byte| *byte == b'\n').unwrap_or(buffer.len());
    let line = String::from_utf8_lossy(&buffer[..position]);
    if line.trim_end() != token {
        return Err("IPC handshake rejected".to_owned());
    }
    Ok(buffer[position + 1..].to_vec())
}

fn run_ipc_parent(
    id: u64,
    setup: IpcSetup,
    events: Arc<Mutex<VecDeque<ProcessEvent>>>,
    stop: Arc<AtomicBool>,
    commands: Receiver<IpcCommand>,
) {
    let connected = accept_ipc_connection(&setup, &stop).and_then(|mut stream| {
        let remainder = verify_ipc_token(&mut stream, &setup.token, &stop)?;
        Ok((stream, remainder))
    });
    let (mut stream, mut buffer) = match connected {
        Ok(connected) => connected,
        Err(_) => {
            if !stop.load(Ordering::SeqCst) {
                push_event(&events, ProcessEvent::IpcDisconnect { id });
            }
            return;
        }
    };
    if let Err(error) = stream.set_read_timeout(Some(IPC_POLL_INTERVAL)) {
        push_event(
            &events,
            ProcessEvent::Error {
                id,
                message: format!("IPC channel: {error}"),
            },
        );
        push_event(&events, ProcessEvent::IpcDisconnect { id });
        return;
    }
    loop {
        if stop.load(Ordering::SeqCst) {
            drain_ipc_frames(&mut stream, &mut buffer, &events, id);
            break;
        }
        let mut close = false;
        loop {
            match commands.try_recv() {
                Ok(IpcCommand::Send(data)) => {
                    if write_ipc_frame(&mut stream, &data).is_err() {
                        close = true;
                        break;
                    }
                }
                Ok(IpcCommand::Disconnect) | Err(TryRecvError::Disconnected) => {
                    close = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        if close {
            drain_ipc_frames(&mut stream, &mut buffer, &events, id);
            break;
        }
        let mut failed = false;
        loop {
            match take_ipc_frame(&mut buffer) {
                Some(Ok(data)) => push_event(&events, ProcessEvent::IpcMessage { id, data }),
                Some(Err(message)) => {
                    push_event(&events, ProcessEvent::Error { id, message });
                    failed = true;
                    break;
                }
                None => break,
            }
        }
        if failed {
            break;
        }
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    let _ = stream.shutdown(Shutdown::Both);
    push_event(&events, ProcessEvent::IpcDisconnect { id });
}

/// Read whatever the child already wrote before the channel closes, so its
/// last messages still reach the parent.
fn drain_ipc_frames(
    stream: &mut IpcStream,
    buffer: &mut Vec<u8>,
    events: &Arc<Mutex<VecDeque<ProcessEvent>>>,
    id: u64,
) {
    if stream.set_nonblocking(true).is_err() {
        return;
    }
    loop {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => break,
            Err(_) => break,
        }
    }
    while let Some(frame) = take_ipc_frame(buffer) {
        match frame {
            Ok(data) => push_event(events, ProcessEvent::IpcMessage { id, data }),
            Err(message) => {
                push_event(events, ProcessEvent::Error { id, message });
                break;
            }
        }
    }
}

pub(crate) enum ForkInbound {
    Message(String),
    Disconnect,
}

struct ForkQueue {
    items: Mutex<VecDeque<ForkInbound>>,
    ready: Condvar,
}

impl ForkQueue {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
        })
    }

    fn push(&self, item: ForkInbound) {
        if let Ok(mut items) = self.items.lock() {
            items.push_back(item);
        }
        self.ready.notify_all();
    }

    fn take_all(&self) -> Vec<ForkInbound> {
        match self.items.lock() {
            Ok(mut items) => items.drain(..).collect(),
            Err(_) => Vec::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.items.lock().is_ok_and(|items| items.is_empty())
    }

    fn wait_timeout(&self, timeout: Duration) {
        let Ok(items) = self.items.lock() else {
            return;
        };
        if !items.is_empty() {
            return;
        }
        if let Ok((_guard, _)) = self.ready.wait_timeout(items, timeout) {}
    }
}

fn mark_fork_disconnected(queue: &Arc<ForkQueue>, connected: &Arc<AtomicBool>, sent: &Arc<AtomicBool>) {
    connected.store(false, Ordering::SeqCst);
    if !sent.swap(true, Ordering::SeqCst) {
        queue.push(ForkInbound::Disconnect);
    }
}

/// The child side of a `fork` IPC channel.
pub(crate) struct ForkIpc {
    writer: Mutex<IpcStream>,
    queue: Arc<ForkQueue>,
    connected: Arc<AtomicBool>,
    refed: Arc<AtomicBool>,
    disconnect_sent: Arc<AtomicBool>,
}

impl ForkIpc {
    pub(crate) fn connect(address: &str, token: &str) -> Result<Self, String> {
        let mut stream = connect_ipc_stream(address)
            .map_err(|error| format!("cannot connect to the parent IPC channel `{address}`: {error}"))?;
        stream
            .write_all(token.as_bytes())
            .and_then(|()| stream.write_all(b"\n"))
            .and_then(|()| stream.flush())
            .map_err(|error| format!("cannot authenticate the parent IPC channel: {error}"))?;
        let mut reader = stream
            .try_clone()
            .map_err(|error| format!("cannot split the parent IPC channel: {error}"))?;
        let queue = ForkQueue::new();
        let connected = Arc::new(AtomicBool::new(true));
        let refed = Arc::new(AtomicBool::new(true));
        let disconnect_sent = Arc::new(AtomicBool::new(false));
        let thread_queue = queue.clone();
        let thread_connected = connected.clone();
        let thread_sent = disconnect_sent.clone();
        thread::Builder::new()
            .name("korvid-ipc-reader".to_owned())
            .spawn(move || {
                while let Ok(Some(data)) = read_ipc_frame_blocking(&mut reader) {
                    thread_queue.push(ForkInbound::Message(data));
                }
                mark_fork_disconnected(&thread_queue, &thread_connected, &thread_sent);
            })
            .map_err(|error| format!("cannot start the parent IPC reader: {error}"))?;
        Ok(Self {
            writer: Mutex::new(stream),
            queue,
            connected,
            refed,
            disconnect_sent,
        })
    }

    pub(crate) fn send(&self, data: String) -> bool {
        if !self.connected.load(Ordering::SeqCst) {
            return false;
        }
        let Ok(mut stream) = self.writer.lock() else {
            return false;
        };
        if write_ipc_frame(&mut stream, &data).is_ok() {
            true
        } else {
            drop(stream);
            self.mark_disconnected();
            false
        }
    }

    pub(crate) fn disconnect(&self) {
        if self.connected.swap(false, Ordering::SeqCst)
            && let Ok(stream) = self.writer.lock()
        {
            let _ = stream.shutdown(Shutdown::Both);
        }
        mark_fork_disconnected(&self.queue, &self.connected, &self.disconnect_sent);
    }

    pub(crate) fn connected(&self) -> bool {
        self.connected.load(Ordering::SeqCst)
    }

    pub(crate) fn set_ref(&self, refed: bool) {
        self.refed.store(refed, Ordering::SeqCst);
    }

    pub(crate) fn is_refed(&self) -> bool {
        self.refed.load(Ordering::SeqCst)
    }

    pub(crate) fn take_inbound(&self) -> Vec<ForkInbound> {
        self.queue.take_all()
    }

    pub(crate) fn has_inbound(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(crate) fn wait_timeout(&self, timeout: Duration) {
        self.queue.wait_timeout(timeout);
    }

    fn mark_disconnected(&self) {
        mark_fork_disconnected(&self.queue, &self.connected, &self.disconnect_sent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_allowlist_matches_basenames_and_suffixes() {
        let capability = ProcessCapability::AllowList(vec!["sh".to_owned(), "*.exe".to_owned()]);
        assert!(authorize_spawn(&capability, "/bin/sh").is_ok());
        assert!(authorize_spawn(&capability, "cmd.exe").is_ok());
        assert!(authorize_spawn(&capability, "git").is_err());
        assert!(authorize_spawn(&ProcessCapability::Disabled, "sh").is_err());
        assert!(authorize_spawn(&ProcessCapability::Unrestricted, "git").is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn windows_ipc_named_pipe_round_trips_and_disconnects() {
        let listener = match crate::win32::PipeListener::bind() {
            Ok(listener) => listener,
            Err(error) => panic!("PipeListener::bind failed: {error}"),
        };
        let name = listener.name().to_owned();
        assert!(
            name.starts_with("\\\\.\\pipe\\korvid-ipc-"),
            "unexpected pipe name `{name}`"
        );
        let client_thread = thread::spawn(move || -> Vec<String> {
            let mut client = match crate::win32::PipeStream::connect(&name) {
                Ok(client) => client,
                Err(error) => panic!("connect failed: {error}"),
            };
            if let Err(error) = write_ipc_frame(&mut client, "ping") {
                panic!("client write failed: {error}");
            }
            let mut got = Vec::new();
            while let Ok(Some(frame)) = read_ipc_frame_blocking(&mut client) {
                got.push(frame);
            }
            got
        });
        let stop = AtomicBool::new(false);
        let mut server = match listener.accept(&stop) {
            Ok(server) => server,
            Err(error) => panic!("accept failed: {error}"),
        };
        match read_ipc_frame_blocking(&mut server) {
            Ok(Some(frame)) => assert_eq!(frame, "ping"),
            other => panic!("server read failed: {other:?}"),
        }
        if let Err(error) = write_ipc_frame(&mut server, "pong") {
            panic!("server write failed: {error}");
        }
        if let Err(error) = write_ipc_frame(&mut server, "bye") {
            panic!("server write failed: {error}");
        }
        let _ = server.shutdown(Shutdown::Both);
        let got = match client_thread.join() {
            Ok(got) => got,
            Err(_) => panic!("client thread panicked"),
        };
        assert_eq!(got, vec!["pong".to_owned(), "bye".to_owned()]);
    }

    #[cfg(unix)]
    #[test]
    fn unix_ipc_listener_creates_a_private_socket_and_removes_it() {
        use std::os::unix::fs::PermissionsExt;
        let setup = match create_ipc_listener() {
            Ok(setup) => setup,
            Err(error) => panic!("create_ipc_listener failed: {error}"),
        };
        let path = std::path::PathBuf::from(&setup.address);
        assert!(path.exists(), "socket path `{}` does not exist", setup.address);
        let mode = match std::fs::metadata(&path) {
            Ok(metadata) => metadata.permissions().mode() & 0o777,
            Err(error) => panic!("socket metadata: {error}"),
        };
        assert_eq!(mode, 0o600);
        drop(setup);
        assert!(
            !path.exists(),
            "socket path `{}` was not removed on drop",
            path.display()
        );
    }
}
