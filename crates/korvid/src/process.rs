//! Native child processes for `node:child_process` (ADR 032).
//!
//! `std::process::Command` spawns the child, and dedicated threads own its
//! pipes: stdin writes go through a channel with `written` acknowledgements so
//! JS `Writable` backpressure works, stdout/stderr readers push `data`/`end`
//! events, and a watcher polls the child for exit while accepting kill
//! commands. Events are drained by the owning realm's pump.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::io::{Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::base64;
use crate::runner::ProcessCapability;

const WATCH_POLL_INTERVAL: Duration = Duration::from_millis(5);
const PROCESS_JOIN_TIMEOUT: Duration = Duration::from_secs(2);
const READ_BUFFER_SIZE: usize = 16 * 1024;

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
        })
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
        }
    }

    fn closed_id(&self) -> Option<u64> {
        match self {
            Self::Close { id, .. } => Some(*id),
            _ => None,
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

struct ProcessHandle {
    kill: Sender<ChildCommand>,
    stdin: Option<Sender<StdinCommand>>,
    program: String,
    detached: bool,
    refed: bool,
    join: Option<JoinHandle<()>>,
}

impl Drop for ProcessRegistry {
    fn drop(&mut self) {
        drop_processes(&mut self.processes);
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
            let _ = handle.kill.send(ChildCommand::Kill);
        }
    }
    let deadline = Instant::now() + PROCESS_JOIN_TIMEOUT;
    for (_, mut handle) in handles.drain() {
        if handle.detached {
            continue;
        }
        let Some(join) = handle.join.take() else {
            continue;
        };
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
        let events = match self.events.lock() {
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
        if !closed.is_empty()
            && let Ok(mut registry) = self.inner.lock()
        {
            for id in closed {
                if let Some(mut handle) = registry.processes.remove(&id)
                    && let Some(join) = handle.join.take()
                {
                    joins.push(join);
                }
            }
        }
        for join in joins {
            match join.join() {
                Ok(()) => {}
                Err(_) => eprintln!("korvid: child process watcher panicked"),
            }
        }
        let encoded = events.iter().map(ProcessEvent::to_json).collect::<Vec<_>>().join(",");
        format!("[{encoded}]")
    }

    pub(crate) fn spawn(&self, request: SpawnRequest) -> Result<Spawned, String> {
        let modes = request.stdio_modes()?;
        let id = match self.inner.lock() {
            Ok(mut registry) => {
                let id = registry.next_id;
                registry.next_id += 1;
                id
            }
            Err(_) => return Err("child_process: process registry is unavailable".to_owned()),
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
        command
            .stdin(stdio_for(modes[0]))
            .stdout(stdio_for(modes[1]))
            .stderr(stdio_for(modes[2]));
        #[cfg(unix)]
        if request.detached {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("child_process: cannot spawn `{}`: {error}", request.program))?;
        let pid = child.id();
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();
        let child = Arc::new(Mutex::new(child));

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
                return Err(format!("child_process: cannot start process watcher: {error}"));
            }
        };
        let mut registry = match self.inner.lock() {
            Ok(registry) => registry,
            Err(_) => {
                let _ = kill_sender.send(ChildCommand::Kill);
                return Err("child_process: process registry is unavailable".to_owned());
            }
        };
        registry.processes.insert(
            id,
            ProcessHandle {
                kill: kill_sender,
                stdin: stdin_sender,
                program: request.program,
                detached: request.detached,
                refed: true,
                join: Some(join),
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

    pub(crate) fn kill(&self, id: u64, capability: &ProcessCapability) -> Result<bool, String> {
        let Ok(registry) = self.inner.lock() else {
            return Ok(false);
        };
        let Some(handle) = registry.processes.get(&id) else {
            return Ok(false);
        };
        authorize_spawn(capability, &handle.program)?;
        Ok(handle.kill.send(ChildCommand::Kill).is_ok())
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
            candidates
                .iter()
                .any(|candidate| candidate == suffix || candidate.ends_with(&format!(".{suffix}")))
        } else {
            candidates.iter().any(|candidate| candidate == &pattern)
        }
    })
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
}
