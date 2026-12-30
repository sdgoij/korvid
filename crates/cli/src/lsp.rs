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
    DiagnosticSeverity, DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    DidSaveTextDocumentParams, LogMessageParams, MessageType, NumberOrString, PositionEncodingKind,
    PublishDiagnosticsParams, ServerCapabilities, TextDocumentSyncCapability, TextDocumentSyncKind,
    TextDocumentSyncOptions, TextDocumentSyncSaveOptions,
};

use crate::Error;
use crate::analysis::{self, Diagnostic, Position, Severity};
use crate::manifest::MANIFEST_FILE;
use crate::project::SourceOverlay;
use crate::snapshot::CLI_VERSION;

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const METHOD_NOT_FOUND: i32 = -32601;
const INVALID_PARAMS: i32 = -32602;
const SERVER_NOT_INITIALIZED: i32 = -32002;

const DEBOUNCE: Duration = Duration::from_millis(150);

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
                if let Err(error) = server.apply_analysis(result, &mut writer) {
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
    Analysis(WorkerResult),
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
    overlay: SourceOverlay,
}

struct WorkerResult {
    generation: u64,
    diagnostics: Vec<Diagnostic>,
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
            let diagnostics = analysis::diagnose_project(&job.root, job.env, &job.overlay);
            if events
                .send(Event::Analysis(WorkerResult {
                    generation: job.generation,
                    diagnostics,
                }))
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
    generation: u64,
    jobs: Sender<AnalysisJob>,
    manifest_warned: bool,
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
            generation: 0,
            jobs,
            manifest_warned: false,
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
            }
            "textDocument/didOpen" => {
                match serde_json::from_value::<DidOpenTextDocumentParams>(params) {
                    Ok(params) => {
                        match uri_to_path(params.text_document.uri.as_str()).map(|path| normalize_path(&path)) {
                            Ok(path) => {
                                self.store
                                    .open(path.clone(), params.text_document.version, params.text_document.text);
                                self.update_local(&path);
                                self.publish(writer)?;
                                self.schedule_workspace(writer)?;
                            }
                            Err(error) => eprintln!("korvid lsp: didOpen: {error}"),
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
                        if let Ok(path) = uri_to_path(params.text_document.uri.as_str()) {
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
                        if let Ok(path) = uri_to_path(params.text_document.uri.as_str()) {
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
                    let _ = uri_to_path(params.text_document.uri.as_str());
                    self.schedule_workspace(writer)?;
                }
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "workspace/didChangeWatchedFiles" | "workspace/didChangeConfiguration" => {
                self.schedule_workspace(writer)?;
                if let Some(id) = &id {
                    send_result(writer, id, serde_json::Value::Null)?;
                }
            }
            "$/cancelRequest" | "$/setTrace" | "window/workDoneProgress/cancel" => {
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
        if let Some(options) = params.get("initializationOptions") {
            let value = options
                .get("nodeEnv")
                .or_else(|| options.get("korvid.nodeEnv"))
                .and_then(serde_json::Value::as_str);
            if value == Some("production") {
                self.node_env = ts::NodeEnv::Production;
            }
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
        let mut workspace: BTreeMap<String, Vec<Diagnostic>> = BTreeMap::new();
        for diagnostic in result.diagnostics {
            workspace.entry(diagnostic.path.clone()).or_default().push(diagnostic);
        }
        self.workspace = workspace;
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
            self.publish(writer)?;
            return Ok(());
        }
        self.manifest_warned = false;
        self.generation += 1;
        let job = AnalysisJob {
            generation: self.generation,
            root,
            env: self.node_env,
            overlay,
        };
        let _ = self.jobs.send(job);
        Ok(())
    }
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
}
