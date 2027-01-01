//! `korvid lsp`: a read-only, offline Language Server Protocol server over
//! stdio (design: `docs/lsp.md`).
//!
//! Phase 1 covers the lifecycle, incremental document sync over an in-memory
//! source overlay, and structured diagnostics. Stdout carries protocol frames
//! only; tracing goes to stderr.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use lsp_types::{
    CompletionItem, CompletionOptions, CompletionParams, CompletionTextEdit, DiagnosticSeverity,
    DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    Documentation, GotoDefinitionParams, Hover, HoverContents, HoverParams, HoverProviderCapability, Location,
    LogMessageParams, MarkupContent, MarkupKind, MessageType, NumberOrString, OneOf, PositionEncodingKind,
    PublishDiagnosticsParams, ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextDocumentSyncSaveOptions, TextEdit,
};

use crate::Error;
use crate::analysis::{self, Diagnostic, Position, Range, Severity};
use crate::manifest::MANIFEST_FILE;
use crate::packages::VIRTUAL_ROOT;
use crate::project::{Project, SourceOverlay};
use crate::snapshot::CLI_VERSION;

mod api;
mod features;

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const SERVER_NOT_INITIALIZED: i32 = -32002;

const DEBOUNCE: Duration = Duration::from_millis(150);

/// Virtual declaration document served when the project has no `korvid.d.ts`.
const VIRTUAL_KORVID_DTS_URI: &str = "korvid://embedded/korvid.d.ts";
const EMBEDDED_KORVID_DTS: &str = include_str!("../../../types/korvid.d.ts");

/// Run the stdio JSON-RPC server. Returns the process exit code: `0` after a
/// clean `shutdown`/`exit` pair, `1` for `exit` before `shutdown`.
pub fn serve() -> Result<u8, Error> {
    let (events, receiver) = mpsc::channel::<Event>();
    let (jobs, job_receiver) = mpsc::channel::<AnalysisJob>();

    let reader_events = events.clone();
    thread::spawn(move || read_loop(reader_events));
    spawn_worker(job_receiver, events);

    let stdout = io::stdout();
    let mut writer = stdout.lock();
    let mut server = Server::new(jobs);
    loop {
        let event = match receiver.recv() {
            Ok(event) => event,
            Err(_) => return Ok(0),
        };
        match event {
            Event::Input(value) => match server.handle_message(&value, &mut writer) {
                Ok(Flow::Continue) => {}
                Ok(Flow::Exit(code)) => return Ok(code),
                Err(error) => return Err(Error::Failure(format!("cannot write to stdout: {error}"))),
            },
            Event::InputError(message) => {
                eprintln!("korvid lsp: {message}");
                if let Err(error) = send_error(&mut writer, &serde_json::Value::Null, PARSE_ERROR, &message) {
                    return Err(Error::Failure(format!("cannot write to stdout: {error}")));
                }
            }
            Event::EndOfInput => {
                return Ok(if server.shutdown_requested { 0 } else { 1 });
            }
            Event::Analysis(result) => {
                if let Err(error) = server.apply_analysis(*result, &mut writer) {
                    return Err(Error::Failure(format!("cannot write to stdout: {error}")));
                }
            }
        }
    }
}

enum Event {
    Input(serde_json::Value),
    InputError(String),
    EndOfInput,
    Analysis(Box<WorkerResult>),
}

fn read_loop(events: Sender<Event>) {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    loop {
        match read_frame(&mut reader) {
            Ok(Some(body)) => match serde_json::from_slice::<serde_json::Value>(&body) {
                Ok(value) => {
                    if events.send(Event::Input(value)).is_err() {
                        return;
                    }
                }
                Err(error) => {
                    if events
                        .send(Event::InputError(format!("invalid JSON-RPC message: {error}")))
                        .is_err()
                    {
                        return;
                    }
                }
            },
            Ok(None) => {
                let _ = events.send(Event::EndOfInput);
                return;
            }
            Err(error) => {
                if events.send(Event::InputError(error.to_string())).is_err() {
                    return;
                }
            }
        }
    }
}

struct AnalysisJob {
    generation: u64,
    root: PathBuf,
    env: ts::NodeEnv,
    target: Option<deps::Target>,
    overlay: SourceOverlay,
}

struct WorkerResult {
    generation: u64,
    diagnostics: Vec<Diagnostic>,
    project: Option<Project>,
}

fn spawn_worker(receiver: Receiver<AnalysisJob>, events: Sender<Event>) {
    thread::spawn(move || {
        while let Ok(mut job) = receiver.recv() {
            // Coalesce rapid edits: keep the newest job, then wait for quiet.
            loop {
                match receiver.recv_timeout(DEBOUNCE) {
                    Ok(next) => job = next,
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            let result = analysis::analyze_project_with_target(&job.root, job.env, &job.overlay, job.target.as_ref());
            if events
                .send(Event::Analysis(Box::new(WorkerResult {
                    generation: job.generation,
                    diagnostics: result.diagnostics,
                    project: result.project,
                })))
                .is_err()
            {
                return;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Framing

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct FrameError(String);

impl fmt::Display for FrameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for FrameError {}

/// Read one `Content-Length`-framed message. Returns `Ok(None)` at EOF before a
/// frame starts.
pub(crate) fn read_frame<R: BufRead>(reader: &mut R) -> Result<Option<Vec<u8>>, FrameError> {
    let mut content_length: Option<usize> = None;
    let mut saw_header = false;
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| FrameError(format!("cannot read frame header: {error}")))?;
        if read == 0 {
            if saw_header {
                return Err(FrameError("unexpected end of input in frame headers".to_owned()));
            }
            return Ok(None);
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if saw_header {
                break;
            }
            continue;
        }
        saw_header = true;
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(FrameError(format!("malformed header `{trimmed}`")));
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(FrameError("duplicate Content-Length header".to_owned()));
            }
            let length = value
                .trim()
                .parse::<usize>()
                .map_err(|_| FrameError(format!("invalid Content-Length `{}`", value.trim())))?;
            content_length = Some(length);
        }
        // Other headers (Content-Type) are accepted and ignored.
    }
    let Some(length) = content_length else {
        return Err(FrameError("missing Content-Length header".to_owned()));
    };
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|error| FrameError(format!("cannot read frame body: {error}")))?;
    Ok(Some(body))
}

pub(crate) fn write_frame<W: Write>(writer: &mut W, message: &serde_json::Value) -> io::Result<()> {
    let body = serde_json::to_vec(message).map_err(io::Error::other)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()
}

// ---------------------------------------------------------------------------
// URIs and paths

fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return Err("truncated percent escape in URI".to_owned());
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).map_err(|error| format!("URI path is not valid UTF-8: {error}"))
}

fn hex_value(byte: u8) -> Result<u8, String> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(format!("invalid percent escape `%{}` in URI", byte as char)),
    }
}

/// Convert a `file://` URI to a filesystem path, rejecting other schemes.
pub(crate) fn uri_to_path(uri: &str) -> Result<PathBuf, String> {
    let parsed = lsp_types::Uri::from_str(uri).map_err(|error| format!("invalid URI `{uri}`: {error}"))?;
    let scheme = parsed.scheme().map(|scheme| scheme.as_str().to_ascii_lowercase());
    if scheme.as_deref() != Some("file") {
        return Err(format!("only file:// URIs are supported, got `{uri}`"));
    }
    let decoded = percent_decode(parsed.path().as_str())?;
    let decoded = if cfg!(windows)
        && decoded.len() >= 3
        && decoded.starts_with('/')
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
    {
        decoded[1..].to_owned()
    } else {
        decoded
    };
    if cfg!(windows) {
        Ok(PathBuf::from(decoded.replace('/', "\\")))
    } else {
        Ok(PathBuf::from(decoded))
    }
}

/// Convert a filesystem path to a percent-encoded `file://` URI.
pub(crate) fn path_to_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(text.len() + 8);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                encoded.push(byte as char)
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

/// Make `path` absolute and resolve symlinks where the filesystem allows,
/// including for files that do not exist yet (their nearest existing ancestor
/// is canonicalized).
fn normalize_path(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    if let Ok(canonical) = std::fs::canonicalize(&absolute) {
        return canonical;
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut current = absolute.as_path();
    while let Some(name) = current.file_name() {
        suffix.push(name.to_os_string());
        let Some(parent) = current.parent() else {
            break;
        };
        if let Ok(canonical) = std::fs::canonicalize(parent) {
            let mut result = canonical;
            for part in suffix.iter().rev() {
                result.push(part);
            }
            return result;
        }
        current = parent;
    }
    absolute
}

// ---------------------------------------------------------------------------
// Documents and incremental edits

fn offset_at(text: &str, position: Position) -> usize {
    let mut line = 0u32;
    let mut offset = 0usize;
    while line < position.line {
        let Some(relative) = text[offset..].find('\n') else {
            return text.len();
        };
        offset += relative + 1;
        line += 1;
    }
    let line_end = text[offset..]
        .find('\n')
        .map(|index| offset + index)
        .unwrap_or(text.len());
    let mut units = 0u32;
    for (byte_index, character) in text[offset..line_end].char_indices() {
        if units >= position.character {
            return offset + byte_index;
        }
        let width = character.len_utf16() as u32;
        if units + width > position.character {
            return offset + byte_index;
        }
        units += width;
    }
    line_end
}

fn apply_change(text: &mut String, range: Option<lsp_types::Range>, new_text: &str) {
    match range {
        None => {
            text.clear();
            text.push_str(new_text);
        }
        Some(range) => {
            let start = offset_at(
                text,
                Position {
                    line: range.start.line,
                    character: range.start.character,
                },
            );
            let end = offset_at(
                text,
                Position {
                    line: range.end.line,
                    character: range.end.character,
                },
            );
            let start = start.min(text.len());
            let end = end.max(start).min(text.len());
            let start = floor_char_boundary(text, start);
            let end = floor_char_boundary(text, end).max(start);
            text.replace_range(start..end, new_text);
        }
    }
}

fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

struct Document {
    path: PathBuf,
    text: String,
    version: i32,
}

#[derive(Default)]
struct DocumentStore {
    docs: BTreeMap<PathBuf, Document>,
}

impl DocumentStore {
    fn open(&mut self, path: PathBuf, version: i32, text: String) {
        self.docs.insert(path.clone(), Document { path, text, version });
    }

    fn change(&mut self, path: &Path, version: i32, changes: &[lsp_types::TextDocumentContentChangeEvent]) -> bool {
        let Some(document) = self.docs.get_mut(path) else {
            return false;
        };
        for change in changes {
            apply_change(&mut document.text, change.range, &change.text);
        }
        document.version = version;
        true
    }

    fn close(&mut self, path: &Path) -> bool {
        self.docs.remove(path).is_some()
    }

    fn overlay(&self, root: &Path) -> SourceOverlay {
        let mut overlay = SourceOverlay::new();
        for document in self.docs.values() {
            let Ok(relative) = document.path.strip_prefix(root) else {
                continue;
            };
            let relative: Vec<String> = relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect();
            overlay.insert(relative.join("/"), document.text.as_bytes().to_vec());
        }
        overlay
    }
}

fn is_script_document(path: &Path) -> bool {
    let text = path.to_string_lossy().to_ascii_lowercase();
    ts::is_ts_path(&text)
        || text.ends_with(".js")
        || text.ends_with(".mjs")
        || text.ends_with(".jsx")
        || text.ends_with(".cjs")
}

// ---------------------------------------------------------------------------
// Server state and dispatch

enum Flow {
    Continue,
    Exit(u8),
}

struct Server {
    root: Option<PathBuf>,
    initialized: bool,
    shutdown_requested: bool,
    node_env: ts::NodeEnv,
    store: DocumentStore,
    local: BTreeMap<PathBuf, Vec<Diagnostic>>,
    workspace: BTreeMap<String, Vec<Diagnostic>>,
    published: BTreeMap<String, Vec<Diagnostic>>,
    snapshot: Option<Project>,
    generation: u64,
    jobs: Sender<AnalysisJob>,
    manifest_warned: bool,
    target: Option<deps::Target>,
    workspace_diagnostics: bool,
    trace: bool,
    supports_watched_files: bool,
    watch_registered: bool,
}

impl Server {
    fn new(jobs: Sender<AnalysisJob>) -> Self {
        Self {
            root: None,
            initialized: false,
            shutdown_requested: false,
            node_env: ts::NodeEnv::Development,
            store: DocumentStore::default(),
            local: BTreeMap::new(),
            workspace: BTreeMap::new(),
            published: BTreeMap::new(),
            snapshot: None,
            generation: 0,
            jobs,
            manifest_warned: false,
            target: None,
            workspace_diagnostics: false,
            trace: false,
            supports_watched_files: false,
            watch_registered: false,
        }
    }

    fn handle_message<W: Write>(&mut self, message: &serde_json::Value, writer: &mut W) -> io::Result<Flow> {
        let Some(object) = message.as_object() else {
            return Ok(Flow::Continue);
        };
        let id = object.get("id").cloned();
        let Some(method) = object.get("method").and_then(serde_json::Value::as_str) else {
            // A response from the client (we send no client requests in phase 1).
            return Ok(Flow::Continue);
        };
        let params = object.get("params").cloned().unwrap_or(serde_json::Value::Null);
        if self.trace {
            eprintln!("korvid lsp: received {method}");
        }

        if method == "exit" {
            let code = if self.shutdown_requested { 0 } else { 1 };
            return Ok(Flow::Exit(code));
        }
        if method == "initialize" {
            if self.initialized {
                if let Some(id) = &id {
                    send_error(writer, id, INVALID_REQUEST, "server is already initialized")?;
                }
                return Ok(Flow::Continue);
            }
            return self.handle_initialize(id.as_ref(), &params, writer);
        }
        if !self.initialized {
            if let Some(id) = &id {
                send_error(writer, id, SERVER_NOT_INITIALIZED, "server is not initialized")?;
            }
            return Ok(Flow::Continue);
        }
        if self.shutdown_requested {
            if let Some(id) = &id {
                send_error(writer, id, INVALID_REQUEST, "server is shutting down")?;
            }
            return Ok(Flow::Continue);
        }

        match method {
            "shutdown" => {
                self.shutdown_requested = true;
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "initialized" => {
                self.schedule_workspace(writer)?;
                self.register_watchers(writer)?;
            }
            "textDocument/didOpen" => {
                match serde_json::from_value::<DidOpenTextDocumentParams>(params) {
                    Ok(params) => {
                        let uri = params.text_document.uri.as_str().to_owned();
                        if is_virtual_korvid_dts(&uri) {
                            // The embedded declaration is served through
                            // `workspace/textDocumentContent`.
                        } else {
                            match uri_to_path(&uri).map(|path| normalize_path(&path)) {
                                Ok(path) => {
                                    self.store.open(
                                        path.clone(),
                                        params.text_document.version,
                                        params.text_document.text,
                                    );
                                    self.update_local(&path);
                                    self.publish(writer)?;
                                    self.schedule_workspace(writer)?;
                                }
                                Err(error) => eprintln!("korvid lsp: didOpen: {error}"),
                            }
                        }
                    }
                    Err(error) => eprintln!("korvid lsp: invalid didOpen params: {error}"),
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "textDocument/didChange" => {
                match serde_json::from_value::<DidChangeTextDocumentParams>(params) {
                    Ok(params) => {
                        let uri = params.text_document.uri.as_str().to_owned();
                        if is_virtual_korvid_dts(&uri) {
                        } else if let Ok(path) = uri_to_path(&uri) {
                            let path = normalize_path(&path);
                            if self
                                .store
                                .change(&path, params.text_document.version, &params.content_changes)
                            {
                                self.update_local(&path);
                                self.publish(writer)?;
                                self.schedule_workspace(writer)?;
                            } else {
                                eprintln!("korvid lsp: didChange for unopened document `{}`", path.display());
                            }
                        }
                    }
                    Err(error) => eprintln!("korvid lsp: invalid didChange params: {error}"),
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "textDocument/didClose" => {
                match serde_json::from_value::<DidCloseTextDocumentParams>(params) {
                    Ok(params) => {
                        let uri = params.text_document.uri.as_str().to_owned();
                        if is_virtual_korvid_dts(&uri) {
                        } else if let Ok(path) = uri_to_path(&uri) {
                            let path = normalize_path(&path);
                            self.store.close(&path);
                            self.local.remove(&path);
                            // Drop the overlay's workspace diagnostics for this
                            // path so stale unsaved errors clear immediately.
                            let relative =
                                self.root
                                    .as_deref()
                                    .and_then(|root| path.strip_prefix(root).ok())
                                    .map(|relative| {
                                        relative
                                            .components()
                                            .map(|component| component.as_os_str().to_string_lossy().into_owned())
                                            .collect::<Vec<_>>()
                                            .join("/")
                                    });
                            if let Some(relative) = relative {
                                self.workspace.remove(&relative);
                            }
                            self.publish(writer)?;
                            self.schedule_workspace(writer)?;
                        }
                    }
                    Err(error) => eprintln!("korvid lsp: invalid didClose params: {error}"),
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "textDocument/didSave" => {
                if let Ok(params) = serde_json::from_value::<DidSaveTextDocumentParams>(params) {
                    let uri = params.text_document.uri.as_str().to_owned();
                    if !is_virtual_korvid_dts(&uri) {
                        let _ = uri_to_path(&uri);
                        self.schedule_workspace(writer)?;
                    }
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "workspace/didChangeWatchedFiles" => {
                self.schedule_workspace(writer)?;
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "workspace/didChangeConfiguration" => {
                let settings = params.get("settings").cloned().unwrap_or(serde_json::Value::Null);
                if self.apply_settings(&settings) {
                    self.snapshot = None;
                    self.workspace.clear();
                    self.publish(writer)?;
                    self.schedule_workspace(writer)?;
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "workspace/textDocumentContent" => match self.handle_document_content(&params) {
                Ok(result) => {
                    if let Some(id) = &id {
                        send_result(writer, id, result)?;
                    }
                }
                Err(message) => {
                    if let Some(id) = &id {
                        send_error(writer, id, INVALID_PARAMS, &message)?;
                    }
                }
            },
            "textDocument/completion" => match self.handle_completion(&params) {
                Ok(result) => {
                    if let Some(id) = &id {
                        send_result(writer, id, result)?;
                    }
                }
                Err(message) => {
                    if let Some(id) = &id {
                        send_error(writer, id, INVALID_PARAMS, &message)?;
                    }
                }
            },
            "textDocument/hover" => match self.handle_hover(&params) {
                Ok(result) => {
                    if let Some(id) = &id {
                        send_result(writer, id, result)?;
                    }
                }
                Err(message) => {
                    if let Some(id) = &id {
                        send_error(writer, id, INVALID_PARAMS, &message)?;
                    }
                }
            },
            "textDocument/definition" => match self.handle_definition(&params) {
                Ok(result) => {
                    if let Some(id) = &id {
                        send_result(writer, id, result)?;
                    }
                }
                Err(message) => {
                    if let Some(id) = &id {
                        send_error(writer, id, INVALID_PARAMS, &message)?;
                    }
                }
            },
            "$/setTrace" => {
                if let Some(value) = params.get("value").and_then(serde_json::Value::as_str) {
                    self.trace = !matches!(value, "off" | "none" | "false");
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "$/cancelRequest" | "window/workDoneProgress/cancel" => {
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            _ => {
                if let Some(id) = &id {
                    send_error(writer, id, METHOD_NOT_FOUND, &format!("method not found: {method}"))?;
                }
            }
        }
        Ok(Flow::Continue)
    }

    fn handle_initialize<W: Write>(
        &mut self,
        id: Option<&serde_json::Value>,
        params: &serde_json::Value,
        writer: &mut W,
    ) -> io::Result<Flow> {
        self.supports_watched_files = params
            .pointer("/capabilities/workspace/didChangeWatchedFiles/dynamicRegistration")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if let Some(options) = params.get("initializationOptions") {
            self.apply_settings(options);
        }
        let root = match resolve_root(params) {
            Ok(root) => normalize_path(&root),
            Err(message) => {
                if let Some(id) = id {
                    send_error(writer, id, INVALID_PARAMS, &message)?;
                }
                return Ok(Flow::Continue);
            }
        };
        self.root = Some(root);
        self.initialized = true;
        let capabilities = ServerCapabilities {
            position_encoding: Some(PositionEncodingKind::UTF16),
            text_document_sync: Some(TextDocumentSyncCapability::Options(TextDocumentSyncOptions {
                open_close: Some(true),
                change: Some(TextDocumentSyncKind::INCREMENTAL),
                will_save: None,
                will_save_wait_until: None,
                save: Some(TextDocumentSyncSaveOptions::Supported(true)),
            })),
            completion_provider: Some(CompletionOptions {
                trigger_characters: Some(vec![".".to_owned(), "/".to_owned(), "\"".to_owned(), "'".to_owned()]),
                ..Default::default()
            }),
            hover_provider: Some(HoverProviderCapability::Simple(true)),
            definition_provider: Some(OneOf::Left(true)),
            ..Default::default()
        };
        let result = serde_json::json!({
            "capabilities": serde_json::to_value(capabilities).map_err(io::Error::other)?,
            "serverInfo": { "name": "korvid", "version": CLI_VERSION },
        });
        if let Some(id) = id {
            send_result(writer, id, result)?;
        }
        Ok(Flow::Continue)
    }

    /// Apply `initializationOptions` or `workspace/didChangeConfiguration`
    /// settings. Returns whether analysis-affecting settings changed.
    fn apply_settings(&mut self, settings: &serde_json::Value) -> bool {
        let Some(object) = settings.as_object() else {
            return false;
        };
        let korvid = object.get("korvid").and_then(serde_json::Value::as_object);
        let diagnostics = object
            .get("diagnostics")
            .or_else(|| korvid.and_then(|korvid| korvid.get("diagnostics")));
        let mut changed = false;

        let node_env = object
            .get("nodeEnv")
            .or_else(|| object.get("korvid.nodeEnv"))
            .or_else(|| korvid.and_then(|korvid| korvid.get("nodeEnv")))
            .and_then(serde_json::Value::as_str);
        if let Some(value) = node_env {
            let env = match value {
                "development" => Some(ts::NodeEnv::Development),
                "production" => Some(ts::NodeEnv::Production),
                other => {
                    eprintln!("korvid lsp: unknown korvid.nodeEnv `{other}`; expected development or production");
                    None
                }
            };
            if let Some(env) = env
                && env != self.node_env
            {
                self.node_env = env;
                changed = true;
            }
        }

        let target = object
            .get("target")
            .or_else(|| object.get("korvid.target"))
            .or_else(|| korvid.and_then(|korvid| korvid.get("target")))
            .and_then(serde_json::Value::as_str);
        if let Some(value) = target {
            match deps::Target::parse(value) {
                Ok(target) => {
                    if self.target.as_ref() != Some(&target) {
                        self.target = Some(target);
                        changed = true;
                    }
                }
                Err(error) => eprintln!("korvid lsp: invalid korvid.target `{value}`: {error}"),
            }
        }

        let workspace = object
            .get("diagnostics.workspace")
            .or_else(|| diagnostics.and_then(|diagnostics| diagnostics.get("workspace")))
            .or_else(|| object.get("korvid.diagnostics.workspace"))
            .and_then(serde_json::Value::as_bool);
        if let Some(workspace) = workspace
            && workspace != self.workspace_diagnostics
        {
            self.workspace_diagnostics = workspace;
            changed = true;
        }

        let trace = object
            .get("trace")
            .or_else(|| object.get("korvid.trace"))
            .or_else(|| korvid.and_then(|korvid| korvid.get("trace")));
        match trace {
            Some(serde_json::Value::Bool(value)) => self.trace = *value,
            Some(serde_json::Value::String(value)) => {
                self.trace = !matches!(value.as_str(), "off" | "none" | "false");
            }
            _ => {}
        }
        changed
    }

    fn publishable_path(&self, path: &str) -> bool {
        let resolved = self.resolve_diagnostic_path(path);
        if self.store.docs.contains_key(&resolved) {
            return true;
        }
        matches!(
            resolved.file_name().and_then(std::ffi::OsStr::to_str),
            Some("korvid.toml" | "korvid.lock")
        )
    }

    fn register_watchers<W: Write>(&mut self, writer: &mut W) -> io::Result<()> {
        if !self.supports_watched_files || self.watch_registered || self.root.is_none() {
            return Ok(());
        }
        self.watch_registered = true;
        let params = serde_json::json!({
            "registrations": [{
                "id": "korvid-watched-files",
                "method": "workspace/didChangeWatchedFiles",
                "registerOptions": {
                    "watchers": [
                        { "globPattern": "**/korvid.toml" },
                        { "globPattern": "**/korvid.lock" },
                        { "globPattern": "**/Cargo.toml" },
                    ]
                }
            }]
        });
        write_frame(
            writer,
            &serde_json::json!({
                "jsonrpc": "2.0",
                "id": "korvid-watch",
                "method": "client/registerCapability",
                "params": params,
            }),
        )
    }

    fn document_source(&self, path: &Path) -> Option<String> {
        if let Some(document) = self.store.docs.get(path) {
            return Some(document.text.clone());
        }
        std::fs::read_to_string(path).ok()
    }

    fn relative_path(&self, path: &Path) -> Option<String> {
        let root = self.root.as_deref()?;
        let relative = path.strip_prefix(root).ok()?;
        Some(
            relative
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/"),
        )
    }

    fn project_for_queries(&self) -> Option<Project> {
        let root = self.root.as_deref()?;
        let overlay = self.store.overlay(root);
        if !root.join(MANIFEST_FILE).is_file() && overlay.get(MANIFEST_FILE).is_none() {
            return None;
        }
        Project::load_with_overlay_target(root, self.node_env, &overlay, self.target.as_ref()).ok()
    }

    fn known_file(&self, root: &Path, project: Option<&Project>, relative: &str) -> bool {
        if project.is_some_and(|project| project.files.iter().any(|file| file.path == relative)) {
            return true;
        }
        let absolute = root.join(relative);
        self.store.docs.contains_key(&absolute) || absolute.is_file()
    }

    fn korvid_types_path(&self) -> Option<PathBuf> {
        let root = self.root.as_deref()?;
        let path = root.join("korvid.d.ts");
        if path.is_file() || self.store.docs.contains_key(&normalize_path(&path)) {
            Some(path)
        } else {
            None
        }
    }

    fn korvid_definition_location(&self) -> serde_json::Value {
        match self.korvid_types_path() {
            Some(path) => location_json(&path),
            None => location_json_uri(VIRTUAL_KORVID_DTS_URI),
        }
    }

    fn handle_document_content(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let uri = params
            .get("uri")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "missing `uri`".to_owned())?;
        if is_virtual_korvid_dts(uri) {
            return Ok(serde_json::json!({ "text": EMBEDDED_KORVID_DTS }));
        }
        Err(format!("`{uri}` is not a virtual korvid document"))
    }

    fn resolve_project_file(&self, root: &Path, project: Option<&Project>, target: &str) -> Option<PathBuf> {
        if target.starts_with(VIRTUAL_ROOT) {
            let project = project?;
            for package_root in &project.package_roots {
                if let Some(rest) = target.strip_prefix(&package_root.prefix) {
                    let path = package_root.dir.join(rest);
                    if path.is_file() || self.store.docs.contains_key(&normalize_path(&path)) {
                        return Some(path);
                    }
                }
            }
            return None;
        }
        if self.known_file(root, project, target) {
            Some(root.join(target))
        } else {
            None
        }
    }

    fn resolve_specifier(
        &self,
        specifier: &str,
        importer_relative: Option<&str>,
        project: Option<&Project>,
    ) -> Option<PathBuf> {
        let root = self.root.as_deref()?;
        let specifier = specifier.trim();
        if specifier.is_empty() {
            return None;
        }
        if specifier == "korvid" || specifier.starts_with("korvid/") {
            return self.korvid_types_path();
        }
        if let Some(project) = project {
            let aliases = project
                .manifest
                .module_aliases(project.node_env == ts::NodeEnv::Development);
            if let Some(target) = aliases.get(specifier) {
                return self.resolve_project_file(root, Some(project), target);
            }
        }
        if specifier.starts_with("./") || specifier.starts_with("../") {
            let importer_relative = importer_relative?;
            for candidate in ts::resolution_candidates(specifier, importer_relative) {
                if self.known_file(root, project, &candidate) {
                    return Some(root.join(candidate));
                }
            }
            return None;
        }
        if crate::paths::is_node_builtin(specifier) {
            return None;
        }
        let project = project?;
        let target = project.resolved_imports.resolve(importer_relative, specifier)?;
        if crate::paths::is_builtin_specifier(target) {
            return self.resolve_specifier(target, importer_relative, Some(project));
        }
        self.resolve_project_file(root, Some(project), target)
    }

    fn specifier_completions(
        &self,
        context: &features::SpecifierContext,
        importer_relative: Option<&str>,
        project: Option<&Project>,
    ) -> Vec<CompletionItem> {
        const NODE_BUILTINS: &[&str] = &[
            "node:assert",
            "node:async_hooks",
            "node:buffer",
            "node:child_process",
            "node:crypto",
            "node:dgram",
            "node:diagnostics_channel",
            "node:dns",
            "node:events",
            "node:fs",
            "node:fs/promises",
            "node:http",
            "node:https",
            "node:module",
            "node:net",
            "node:os",
            "node:path",
            "node:perf_hooks",
            "node:process",
            "node:querystring",
            "node:readline",
            "node:readline/promises",
            "node:stream",
            "node:string_decoder",
            "node:timers",
            "node:tls",
            "node:tty",
            "node:url",
            "node:util",
            "node:v8",
            "node:vm",
            "node:worker_threads",
            "node:zlib",
        ];
        let mut candidates: BTreeMap<String, (lsp_types::CompletionItemKind, String)> = BTreeMap::new();
        let mut add = |label: String, kind: lsp_types::CompletionItemKind, detail: String| {
            if context.content.is_empty() || label.starts_with(&context.content) {
                candidates.entry(label).or_insert((kind, detail));
            }
        };
        for module in api::modules() {
            add(
                module.to_owned(),
                lsp_types::CompletionItemKind::MODULE,
                "Korvid built-in module".to_owned(),
            );
        }
        for builtin in NODE_BUILTINS {
            add(
                (*builtin).to_owned(),
                lsp_types::CompletionItemKind::MODULE,
                "Node built-in".to_owned(),
            );
        }
        if let Some(project) = project {
            let aliases = project
                .manifest
                .module_aliases(project.node_env == ts::NodeEnv::Development);
            for (specifier, target) in aliases {
                add(
                    specifier,
                    lsp_types::CompletionItemKind::MODULE,
                    format!("alias for {target}"),
                );
            }
            for name in project.resolved_imports.root.keys() {
                add(
                    name.clone(),
                    lsp_types::CompletionItemKind::MODULE,
                    "package".to_owned(),
                );
            }
            for name in project.manifest.dependencies.keys() {
                add(
                    name.clone(),
                    lsp_types::CompletionItemKind::MODULE,
                    "package".to_owned(),
                );
            }
            if project.node_env == ts::NodeEnv::Development {
                for name in project.manifest.dev.dependencies.keys() {
                    add(
                        name.clone(),
                        lsp_types::CompletionItemKind::MODULE,
                        "dev package".to_owned(),
                    );
                }
            }
        }
        let root = self.root.as_deref();
        let mut targets: Vec<String> = Vec::new();
        if let Some(project) = project {
            targets.extend(
                project
                    .files
                    .iter()
                    .filter(|file| !file.path.starts_with(VIRTUAL_ROOT))
                    .map(|file| file.path.clone()),
            );
        }
        for path in self.store.docs.keys() {
            if let Some(relative) = self.relative_path(path) {
                targets.push(relative);
            }
        }
        if let (Some(importer), Some(_)) = (importer_relative, root) {
            for target in targets {
                if target == importer {
                    continue;
                }
                for specifier in relative_specifiers(importer, &target) {
                    add(
                        specifier,
                        lsp_types::CompletionItemKind::FILE,
                        format!("project file {target}"),
                    );
                }
            }
        }
        let range = to_lsp_range(context.range);
        candidates
            .into_iter()
            .map(|(label, (kind, detail))| CompletionItem {
                label: label.clone(),
                kind: Some(kind),
                detail: Some(detail),
                text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text: label })),
                ..Default::default()
            })
            .collect()
    }

    fn handle_completion(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let params: CompletionParams = parse_params(params)?;
        let uri = params.text_document_position.text_document.uri.as_str();
        if is_virtual_korvid_dts(uri) {
            return Ok(serde_json::json!([]));
        }
        let path = normalize_path(&uri_to_path(uri)?);
        let source = self
            .document_source(&path)
            .ok_or_else(|| format!("cannot read `{}`", path.display()))?;
        let offset = offset_at(&source, analysis_position(params.text_document_position.position));
        let scope = features::ImportScope::from_source(&source);
        let fallback = if self.snapshot.is_none() {
            self.project_for_queries()
        } else {
            None
        };
        let project = self.snapshot.as_ref().or(fallback.as_ref());
        let importer_relative = self.relative_path(&path);

        if let Some(context) = features::specifier_context(&source, offset) {
            let items = self.specifier_completions(&context, importer_relative.as_deref(), project);
            return serde_json::to_value(items).map_err(|error| error.to_string());
        }
        if let Some(module) = features::import_braces_module(&source, offset) {
            let items: Vec<CompletionItem> = if api::modules().contains(&module.as_str()) {
                api::symbols(&module).iter().map(symbol_completion).collect()
            } else {
                Vec::new()
            };
            return serde_json::to_value(items).map_err(|error| error.to_string());
        }
        let before = &source[..offset];
        let trimmed = before.trim_end();
        if trimmed.ends_with('.') {
            let dot = trimmed.len() - 1;
            if let Some(receiver) = features::resolve_receiver(&source, dot, &scope) {
                let items: Vec<CompletionItem> = match receiver {
                    features::Receiver::Namespace(module) => {
                        api::symbols(&module).iter().map(symbol_completion).collect()
                    }
                    features::Receiver::Type { module, type_name } => api::members(&module, &type_name)
                        .iter()
                        .map(member_completion)
                        .collect(),
                };
                return serde_json::to_value(items).map_err(|error| error.to_string());
            }
        }
        let mut items = Vec::new();
        for module in scope.modules() {
            for symbol in api::symbols(module) {
                items.push(symbol_completion(&symbol));
            }
        }
        serde_json::to_value(items).map_err(|error| error.to_string())
    }

    fn handle_hover(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let params: HoverParams = parse_params(params)?;
        let uri = params.text_document_position_params.text_document.uri.as_str();
        if is_virtual_korvid_dts(uri) {
            return Ok(serde_json::Value::Null);
        }
        let path = normalize_path(&uri_to_path(uri)?);
        let source = self
            .document_source(&path)
            .ok_or_else(|| format!("cannot read `{}`", path.display()))?;
        let offset = offset_at(
            &source,
            analysis_position(params.text_document_position_params.position),
        );
        let Some((word, range)) = features::word_at(&source, offset) else {
            return Ok(serde_json::Value::Null);
        };
        let word_start = offset_at(&source, range.start);
        let before = source[..word_start.min(source.len())].trim_end();
        let scope = features::ImportScope::from_source(&source);
        let info = if before.ends_with('.') {
            let dot = before.len() - 1;
            match features::resolve_receiver(&source, dot, &scope) {
                Some(features::Receiver::Namespace(module)) => {
                    api::lookup_symbol(&module, &word).map(|symbol| (symbol.detail, symbol.docs.to_owned()))
                }
                Some(features::Receiver::Type { module, type_name }) => {
                    api::lookup_member(&module, &type_name, &word).map(|member| (member.detail, member.docs.to_owned()))
                }
                None => None,
            }
        } else if let Some(binding) = scope.binding(&word) {
            match binding {
                features::Binding::Named { module, name } => {
                    api::lookup_symbol(module, name).map(|symbol| (symbol.detail, symbol.docs.to_owned()))
                }
                features::Binding::Namespace { module } => Some((format!("module \"{module}\""), String::new())),
            }
        } else {
            None
        };
        let Some((detail, docs)) = info else {
            return Ok(serde_json::Value::Null);
        };
        let hover = Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: api::markdown(&detail, &docs),
            }),
            range: Some(to_lsp_range(range)),
        };
        serde_json::to_value(hover).map_err(|error| error.to_string())
    }

    fn handle_definition(&self, params: &serde_json::Value) -> Result<serde_json::Value, String> {
        let params: GotoDefinitionParams = parse_params(params)?;
        let position = params.text_document_position_params.position;
        let uri = params.text_document_position_params.text_document.uri.as_str();
        if is_virtual_korvid_dts(uri) {
            return Ok(serde_json::Value::Null);
        }
        let path = normalize_path(&uri_to_path(uri)?);
        let source = self
            .document_source(&path)
            .ok_or_else(|| format!("cannot read `{}`", path.display()))?;
        let offset = offset_at(&source, analysis_position(position));
        let importer_relative = self.relative_path(&path);
        let fallback = if self.snapshot.is_none() {
            self.project_for_queries()
        } else {
            None
        };
        let project = self.snapshot.as_ref().or(fallback.as_ref());

        let specifier = features::specifier_context(&source, offset)
            .map(|context| context.content)
            .or_else(|| {
                let relative = importer_relative
                    .as_deref()
                    .unwrap_or_else(|| path.to_str().unwrap_or(""));
                specifier_from_scan(&source, relative, offset)
            });
        if let Some(specifier) = specifier {
            if specifier == "korvid" || specifier.starts_with("korvid/") {
                return Ok(self.korvid_definition_location());
            }
            return match self.resolve_specifier(&specifier, importer_relative.as_deref(), project) {
                Some(target) => Ok(location_json(&target)),
                None => Ok(serde_json::Value::Null),
            };
        }
        if let Some((word, _)) = features::word_at(&source, offset) {
            let scope = features::ImportScope::from_source(&source);
            if let Some(binding) = scope.binding(&word) {
                let module = match binding {
                    features::Binding::Named { module, .. } | features::Binding::Namespace { module } => module,
                };
                if module.starts_with("korvid") {
                    return Ok(self.korvid_definition_location());
                }
            }
        }
        Ok(serde_json::Value::Null)
    }

    fn update_local(&mut self, path: &Path) {
        let diagnostics = if is_script_document(path) {
            let text = path.to_string_lossy();
            let Some(document) = self.store.docs.get(path) else {
                return;
            };
            let common_js = ts::is_cjs_path(&text);
            analysis::diagnose_document(&text, document.text.as_bytes(), common_js, self.node_env)
        } else {
            Vec::new()
        };
        if diagnostics.is_empty() {
            self.local.remove(path);
        } else {
            self.local.insert(path.to_path_buf(), diagnostics);
        }
    }

    fn apply_analysis<W: Write>(&mut self, result: WorkerResult, writer: &mut W) -> io::Result<()> {
        if self.shutdown_requested || result.generation != self.generation {
            return Ok(());
        }
        if self.trace {
            eprintln!(
                "korvid lsp: analysis generation {} produced {} diagnostics",
                result.generation,
                result.diagnostics.len()
            );
        }
        let mut workspace: BTreeMap<String, Vec<Diagnostic>> = BTreeMap::new();
        for diagnostic in result.diagnostics {
            if self.workspace_diagnostics || self.publishable_path(&diagnostic.path) {
                workspace.entry(diagnostic.path.clone()).or_default().push(diagnostic);
            }
        }
        self.workspace = workspace;
        self.snapshot = result.project;
        self.publish(writer)
    }

    fn resolve_diagnostic_path(&self, path: &str) -> PathBuf {
        let candidate = PathBuf::from(path);
        if candidate.is_absolute() {
            candidate
        } else if let Some(root) = &self.root {
            root.join(candidate)
        } else {
            candidate
        }
    }

    fn publish<W: Write>(&mut self, writer: &mut W) -> io::Result<()> {
        let mut merged: BTreeMap<PathBuf, Vec<Diagnostic>> = BTreeMap::new();
        for (path, diagnostics) in &self.local {
            merged
                .entry(path.clone())
                .or_default()
                .extend(diagnostics.iter().cloned());
        }
        for (path, diagnostics) in &self.workspace {
            let resolved = self.resolve_diagnostic_path(path);
            merged.entry(resolved).or_default().extend(diagnostics.iter().cloned());
        }
        for diagnostics in merged.values_mut() {
            let mut seen = HashSet::new();
            diagnostics.retain(|diagnostic| {
                seen.insert((
                    diagnostic.range.start,
                    diagnostic.range.end,
                    diagnostic.code,
                    diagnostic.message.clone(),
                ))
            });
        }

        let mut current: BTreeMap<String, Vec<Diagnostic>> = BTreeMap::new();
        for (path, diagnostics) in merged {
            let uri = path_to_uri(&path);
            current.insert(uri, diagnostics);
        }

        let stale: Vec<String> = self
            .published
            .keys()
            .filter(|uri| !current.contains_key(*uri))
            .cloned()
            .collect();
        for uri in stale {
            publish_diagnostics(writer, &uri, &[], None)?;
        }
        for (uri, diagnostics) in &current {
            if self.published.get(uri) == Some(diagnostics) {
                continue;
            }
            let version = self.open_version_for_uri(uri);
            publish_diagnostics(writer, uri, diagnostics, version)?;
        }
        self.published = current;
        Ok(())
    }

    fn open_version_for_uri(&self, uri: &str) -> Option<i32> {
        let path = uri_to_path(uri).ok()?;
        let path = normalize_path(&path);
        self.store.docs.get(&path).map(|document| document.version)
    }

    fn schedule_workspace<W: Write>(&mut self, writer: &mut W) -> io::Result<()> {
        if self.shutdown_requested {
            return Ok(());
        }
        let Some(root) = self.root.clone() else {
            return Ok(());
        };
        let overlay = self.store.overlay(&root);
        if !root.join(MANIFEST_FILE).is_file() && overlay.get(MANIFEST_FILE).is_none() {
            if !self.manifest_warned {
                self.manifest_warned = true;
                send_log(
                    writer,
                    MessageType::INFO,
                    &format!(
                        "no `{MANIFEST_FILE}` found in `{}`; waiting for the manifest",
                        root.display()
                    ),
                )?;
            }
            self.workspace.clear();
            self.snapshot = None;
            self.publish(writer)?;
            return Ok(());
        }
        self.manifest_warned = false;
        self.generation += 1;
        let job = AnalysisJob {
            generation: self.generation,
            root,
            env: self.node_env,
            target: self.target.clone(),
            overlay,
        };
        let _ = self.jobs.send(job);
        Ok(())
    }
}

fn parse_params<T: serde::de::DeserializeOwned>(params: &serde_json::Value) -> Result<T, String> {
    serde_json::from_value(params.clone()).map_err(|error| error.to_string())
}

fn analysis_position(position: lsp_types::Position) -> Position {
    Position {
        line: position.line,
        character: position.character,
    }
}

fn to_lsp_range(range: Range) -> lsp_types::Range {
    lsp_types::Range::new(
        lsp_types::Position {
            line: range.start.line,
            character: range.start.character,
        },
        lsp_types::Position {
            line: range.end.line,
            character: range.end.character,
        },
    )
}

fn documentation(docs: &str) -> Option<Documentation> {
    let docs = docs.trim();
    if docs.is_empty() {
        None
    } else {
        Some(Documentation::String(docs.to_owned()))
    }
}

fn symbol_completion(symbol: &api::SymbolInfo) -> CompletionItem {
    CompletionItem {
        label: symbol.name.to_owned(),
        kind: Some(symbol.kind.completion_kind()),
        detail: Some(symbol.detail.clone()),
        documentation: documentation(symbol.docs),
        ..Default::default()
    }
}

fn member_completion(member: &api::MemberInfo) -> CompletionItem {
    CompletionItem {
        label: member.name.to_owned(),
        kind: Some(member.kind.completion_kind()),
        detail: Some(member.detail.clone()),
        documentation: documentation(member.docs),
        ..Default::default()
    }
}

fn is_virtual_korvid_dts(uri: &str) -> bool {
    match lsp_types::Uri::from_str(uri) {
        Ok(parsed) => {
            parsed.scheme().map(|scheme| scheme.as_str()) == Some("korvid") && parsed.path().as_str() == "/korvid.d.ts"
        }
        Err(_) => false,
    }
}

fn location_json(path: &Path) -> serde_json::Value {
    location_json_uri(&path_to_uri(path))
}

fn location_json_uri(uri: &str) -> serde_json::Value {
    let Ok(uri) = lsp_types::Uri::from_str(uri) else {
        return serde_json::Value::Null;
    };
    let range = lsp_types::Range::new(
        lsp_types::Position { line: 0, character: 0 },
        lsp_types::Position { line: 0, character: 0 },
    );
    serde_json::to_value(Location::new(uri, range)).unwrap_or(serde_json::Value::Null)
}

fn specifier_from_scan(source: &str, path: &str, offset: usize) -> Option<String> {
    let scan = ts::scan_imports(path, source).ok()?;
    let cursor = features::position_at_offset(source, offset);
    let cursor = (cursor.line + 1, cursor.character + 1);
    for import in scan.imports {
        let start = (import.start.line, import.start.column);
        let end = (import.end.line, import.end.column);
        if cursor >= start && cursor <= end {
            return Some(import.specifier);
        }
    }
    None
}

fn relative_specifiers(importer: &str, target: &str) -> Vec<String> {
    let importer_dir: Vec<&str> = importer
        .rsplit_once('/')
        .map(|(directory, _)| directory.split('/').filter(|segment| !segment.is_empty()).collect())
        .unwrap_or_default();
    let target_parts: Vec<&str> = target.split('/').filter(|segment| !segment.is_empty()).collect();
    let mut common = 0usize;
    while common < importer_dir.len() && common < target_parts.len() && importer_dir[common] == target_parts[common] {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for _ in common..importer_dir.len() {
        parts.push("..".to_owned());
    }
    for part in &target_parts[common..] {
        parts.push((*part).to_owned());
    }
    if parts.is_empty() {
        return Vec::new();
    }
    let mut relative = parts.join("/");
    if !relative.starts_with("./") && !relative.starts_with("../") {
        relative = format!("./{relative}");
    }
    let mut out = vec![relative.clone()];
    let lower = relative.to_ascii_lowercase();
    let script = [".js", ".jsx", ".ts", ".tsx", ".mjs", ".mts"]
        .iter()
        .any(|extension| lower.ends_with(extension));
    if script
        && let Some((stem, _)) = relative.rsplit_once('.')
        && !stem.ends_with('/')
    {
        out.push(stem.to_owned());
    }
    if let Some((directory, file)) = relative.rsplit_once('/')
        && file.to_ascii_lowercase().starts_with("index.")
    {
        out.push(directory.to_owned());
    }
    out.sort();
    out.dedup();
    out
}

fn resolve_root(params: &serde_json::Value) -> Result<PathBuf, String> {
    if let Some(uri) = params.get("rootUri").and_then(serde_json::Value::as_str) {
        return uri_to_path(uri);
    }
    if let Some(folders) = params.get("workspaceFolders").and_then(serde_json::Value::as_array)
        && let Some(uri) = folders
            .first()
            .and_then(|folder| folder.get("uri"))
            .and_then(serde_json::Value::as_str)
    {
        return uri_to_path(uri);
    }
    if let Some(path) = params.get("rootPath").and_then(serde_json::Value::as_str) {
        return Ok(PathBuf::from(path));
    }
    std::env::current_dir().map_err(|error| format!("cannot determine the workspace root: {error}"))
}

// ---------------------------------------------------------------------------
// Protocol writes and conversions

fn send_result<W: Write>(writer: &mut W, id: &serde_json::Value, result: serde_json::Value) -> io::Result<()> {
    write_frame(
        writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }),
    )
}

fn send_error<W: Write>(writer: &mut W, id: &serde_json::Value, code: i32, message: &str) -> io::Result<()> {
    write_frame(
        writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    )
}

fn send_log<W: Write>(writer: &mut W, typ: MessageType, message: &str) -> io::Result<()> {
    let params = LogMessageParams {
        typ,
        message: message.to_owned(),
    };
    write_frame(
        writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": "window/logMessage",
            "params": serde_json::to_value(params).map_err(io::Error::other)?,
        }),
    )
}

fn to_lsp_diagnostic(diagnostic: &Diagnostic) -> lsp_types::Diagnostic {
    let range = lsp_types::Range::new(
        lsp_types::Position {
            line: diagnostic.range.start.line,
            character: diagnostic.range.start.character,
        },
        lsp_types::Position {
            line: diagnostic.range.end.line,
            character: diagnostic.range.end.character,
        },
    );
    lsp_types::Diagnostic {
        range,
        severity: Some(match diagnostic.severity {
            Severity::Error => DiagnosticSeverity::ERROR,
            Severity::Warning => DiagnosticSeverity::WARNING,
        }),
        code: Some(NumberOrString::String(diagnostic.code.to_owned())),
        code_description: None,
        source: Some("korvid".to_owned()),
        message: diagnostic.message.clone(),
        related_information: None,
        tags: None,
        data: None,
    }
}

fn publish_diagnostics<W: Write>(
    writer: &mut W,
    uri: &str,
    diagnostics: &[Diagnostic],
    version: Option<i32>,
) -> io::Result<()> {
    let Ok(uri) = lsp_types::Uri::from_str(uri) else {
        return Ok(());
    };
    let params = PublishDiagnosticsParams::new(uri, diagnostics.iter().map(to_lsp_diagnostic).collect(), version);
    write_frame(
        writer,
        &serde_json::json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": serde_json::to_value(params).map_err(io::Error::other)?,
        }),
    )
}

// Keep the unused-import-free surface explicit for tests.
#[cfg(test)]
mod tests {
    use super::*;

    fn must<T, E: fmt::Display>(result: Result<T, E>, context: &str) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("{context}: {error}"),
        }
    }

    fn must_some<T>(option: Option<T>, context: &str) -> T {
        match option {
            Some(value) => value,
            None => panic!("{context}"),
        }
    }

    #[test]
    fn frames_round_trip_with_extra_headers_and_split_reads() {
        let first = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize"});
        let second = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "shutdown"});
        let mut bytes = Vec::new();
        must(write_frame(&mut bytes, &first), "write first");
        must(write_frame(&mut bytes, &second), "write second");

        // Insert an extra header before the first frame's Content-Length.
        let mut noisy = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n".to_vec();
        noisy.extend_from_slice(&bytes);
        let mut reader = BufReader::with_capacity(7, io::Cursor::new(noisy));
        let read_first = must_some(must(read_frame(&mut reader), "read first"), "frame");
        assert_eq!(
            must(serde_json::from_slice::<serde_json::Value>(&read_first), "json"),
            first
        );
        let read_second = must_some(must(read_frame(&mut reader), "read second"), "frame");
        assert_eq!(
            must(serde_json::from_slice::<serde_json::Value>(&read_second), "json"),
            second
        );
        assert!(must(read_frame(&mut reader), "eof").is_none());
    }

    #[test]
    fn frames_reject_malformed_headers_and_lengths() {
        let cases: [&[u8]; 3] = [
            b"Content-Length: nope\r\n\r\n",
            b"X-Header: yes\r\n\r\n{}",
            b"Content-Length: 10\r\n\r\nshort",
        ];
        for case in cases {
            let mut reader = BufReader::new(io::Cursor::new(case));
            assert!(read_frame(&mut reader).is_err(), "{case:?}");
        }
    }

    #[test]
    fn incremental_edits_use_utf16_columns() {
        let mut text = "const face = \"😀\"; const value = 1;\n".to_owned();
        // The emoji is two UTF-16 units; replace just `1` after it.
        let start_character = "const face = \"😀\"; const value = ".encode_utf16().count() as u32;
        apply_change(
            &mut text,
            Some(lsp_types::Range::new(
                lsp_types::Position {
                    line: 0,
                    character: start_character,
                },
                lsp_types::Position {
                    line: 0,
                    character: start_character + 1,
                },
            )),
            "42",
        );
        assert_eq!(text, "const face = \"😀\"; const value = 42;\n");
    }

    #[test]
    fn incremental_edits_insert_delete_and_replace_whole_document() {
        let mut text = "one\ntwo\nthree\n".to_owned();
        apply_change(
            &mut text,
            Some(lsp_types::Range::new(
                lsp_types::Position { line: 1, character: 0 },
                lsp_types::Position { line: 2, character: 0 },
            )),
            "TWO\n",
        );
        assert_eq!(text, "one\nTWO\nthree\n");
        apply_change(
            &mut text,
            Some(lsp_types::Range::new(
                lsp_types::Position { line: 0, character: 0 },
                lsp_types::Position { line: 0, character: 0 },
            )),
            "zero ",
        );
        assert_eq!(text, "zero one\nTWO\nthree\n");
        apply_change(&mut text, None, "fresh\n");
        assert_eq!(text, "fresh\n");
    }

    #[test]
    fn document_overlay_uses_project_relative_paths() {
        let root = Path::new("/tmp/korvid-lsp-root");
        let mut store = DocumentStore::default();
        store.open(root.join("src/main.js"), 1, "export const main = 1;\n".to_owned());
        store.open(Path::new("/elsewhere/other.js").to_path_buf(), 1, "x".to_owned());
        let overlay = store.overlay(root);
        assert_eq!(overlay.get("src/main.js"), Some(b"export const main = 1;\n".as_slice()));
        assert!(overlay.get("other.js").is_none());
    }

    #[test]
    fn file_uris_round_trip_and_reject_other_schemes() {
        let path = Path::new("/tmp/korvid lsp/100%/src/Main.js");
        let uri = path_to_uri(path);
        assert_eq!(uri, "file:///tmp/korvid%20lsp/100%25/src/Main.js");
        assert_eq!(must(uri_to_path(&uri), "path"), path);

        let error = match uri_to_path("untitled:Untitled-1") {
            Ok(_) => panic!("non-file URI must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("only file://"), "{error}");
        assert!(uri_to_path("file:///tmp/%zz").is_err());
        assert!(uri_to_path("not a uri").is_err());
    }

    #[test]
    fn relative_specifiers_offer_runtime_and_extensionless_spellings() {
        assert_eq!(
            relative_specifiers("src/main.js", "src/helper.ts"),
            vec!["./helper".to_owned(), "./helper.ts".to_owned()]
        );
        assert_eq!(
            relative_specifiers("tests/app.test.js", "src/lib.js"),
            vec!["../src/lib".to_owned(), "../src/lib.js".to_owned()]
        );
        let index = relative_specifiers("src/main.js", "src/ui/index.tsx");
        assert!(index.contains(&"./ui".to_owned()), "{index:?}");
        assert!(index.contains(&"./ui/index.tsx".to_owned()), "{index:?}");
    }

    #[test]
    fn package_virtual_paths_resolve_into_the_store() {
        use crate::packages::PackageRoot;

        let dir = must(tempfile::tempdir(), "temp dir");
        let package_dir = dir.path().join("store/demo");
        must(std::fs::create_dir_all(&package_dir), "create package dir");
        must(
            std::fs::write(package_dir.join("index.js"), "export const demo = 1;\n"),
            "write package file",
        );
        let root = normalize_path(dir.path());
        let manifest = must(
            crate::manifest::Manifest::parse("[package]\nname = \"demo\"\nentry = \"src/main.js\"\n"),
            "parse manifest",
        );
        let prefix = "node_modules/.korvid/demo@1.0.0/node_modules/demo/";
        let mut resolved_imports = korvid::ResolvedImports::default();
        resolved_imports
            .root
            .insert("demo".to_owned(), format!("{prefix}index.js"));
        let project = Project {
            root: root.clone(),
            manifest,
            files: Vec::new(),
            resolved_imports,
            package_roots: vec![PackageRoot {
                prefix: prefix.to_owned(),
                dir: package_dir.clone(),
                files: vec!["index.js".to_owned()],
                package_type: None,
                esm_files: Vec::new(),
            }],
            store: None,
            native_assets: Vec::new(),
            node_env: ts::NodeEnv::Development,
        };
        let (jobs, _receiver) = mpsc::channel();
        let mut server = Server::new(jobs);
        server.root = Some(root);
        let target = server.resolve_specifier("demo", Some("src/main.js"), Some(&project));
        assert_eq!(target, Some(package_dir.join("index.js")));
    }

    #[test]
    fn virtual_korvid_dts_uri_identifies_the_embedded_declaration() {
        assert!(is_virtual_korvid_dts("korvid://embedded/korvid.d.ts"));
        assert!(!is_virtual_korvid_dts("korvid://embedded/other.d.ts"));
        assert!(!is_virtual_korvid_dts("file:///tmp/korvid.d.ts"));
        assert!(EMBEDDED_KORVID_DTS.contains("declare module \"korvid\""));
        assert!(EMBEDDED_KORVID_DTS.contains("function div"));
    }

    #[test]
    fn settings_accept_flat_and_nested_keys() {
        let (jobs, _receiver) = mpsc::channel();
        let mut server = Server::new(jobs);
        let changed = server.apply_settings(&serde_json::json!({
            "korvid.nodeEnv": "production",
            "korvid.target": "x86_64-unknown-linux-gnu",
            "korvid.diagnostics.workspace": true,
            "korvid.trace": true,
        }));
        assert!(changed);
        assert_eq!(server.node_env, ts::NodeEnv::Production);
        assert_eq!(
            server.target.as_ref().map(|target| target.triple.as_str()),
            Some("x86_64-unknown-linux-gnu")
        );
        assert!(server.workspace_diagnostics);
        assert!(server.trace);

        let changed = server.apply_settings(&serde_json::json!({
            "korvid": {
                "nodeEnv": "development",
                "diagnostics": { "workspace": false },
                "trace": "off",
            }
        }));
        assert!(changed);
        assert_eq!(server.node_env, ts::NodeEnv::Development);
        assert!(!server.workspace_diagnostics);
        assert!(!server.trace);

        // Unknown values keep the previous setting.
        let changed = server.apply_settings(&serde_json::json!({
            "nodeEnv": "staging",
            "target": "not-a-target",
        }));
        assert!(!changed);
        assert_eq!(server.node_env, ts::NodeEnv::Development);
        assert!(server.target.is_some());
    }

    #[test]
    fn workspace_diagnostics_filter_to_open_and_config_files() {
        let (jobs, _receiver) = mpsc::channel();
        let mut server = Server::new(jobs);
        server.root = Some(PathBuf::from("/tmp/korvid-root"));
        assert!(server.publishable_path("korvid.toml"));
        assert!(server.publishable_path("korvid.lock"));
        assert!(!server.publishable_path("src/closed.js"));
        let open = server
            .root
            .as_ref()
            .map(|root| root.join("src/open.js"))
            .unwrap_or_default();
        server.store.open(open, 1, "export const open = 1;\n".to_owned());
        assert!(server.publishable_path("src/open.js"));
    }
}
