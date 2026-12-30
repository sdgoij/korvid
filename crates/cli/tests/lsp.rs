//! Acceptance tests for `korvid lsp`: spawn the real binary, frame JSON-RPC on
//! stdin/stdout and assert lifecycle, document sync and published diagnostics.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(30);

struct Client {
    child: Child,
    stdin: ChildStdin,
    receiver: Receiver<Value>,
    pending: Vec<Value>,
}

fn must<T, E: std::fmt::Display>(result: Result<T, E>, context: &str) -> T {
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

fn write_frame(writer: &mut impl Write, message: &Value) {
    let body = must(serde_json::to_vec(message), "serialize message");
    must(write!(writer, "Content-Length: {}\r\n\r\n", body.len()), "write header");
    must(writer.write_all(&body), "write body");
    must(writer.flush(), "flush");
}

fn read_frame(reader: &mut impl BufRead) -> Option<Value> {
    let mut length: Option<usize> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).ok()?;
        if read == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length?;
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

impl Client {
    fn spawn(cwd: &Path, home: &Path) -> Self {
        let mut child = must(
            Command::new(env!("CARGO_BIN_EXE_korvid"))
                .args(["lsp", "--stdio"])
                .current_dir(cwd)
                .env("KORVID_HOME", home)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn(),
            "spawn korvid lsp",
        );
        let stdin = must_some(child.stdin.take(), "stdin");
        let stdout = must_some(child.stdout.take(), "stdout");
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(message) = read_frame(&mut reader) {
                if sender.send(message).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin,
            receiver,
            pending: Vec::new(),
        }
    }

    fn send(&mut self, message: Value) {
        write_frame(&mut self.stdin, &message);
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        self.wait_for(|message| message.get("id").and_then(Value::as_i64) == Some(id), TIMEOUT)
            .unwrap_or_else(|| panic!("no response for request {method}"))
    }

    fn wait_for(&mut self, predicate: impl Fn(&Value) -> bool, timeout: Duration) -> Option<Value> {
        if let Some(index) = self.pending.iter().position(&predicate) {
            return Some(self.pending.remove(index));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            match self.receiver.recv_timeout(remaining) {
                Ok(message) => {
                    if predicate(&message) {
                        return Some(message);
                    }
                    self.pending.push(message);
                }
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return None,
            }
        }
    }

    fn wait_diagnostics(&mut self, uri: &str, timeout: Duration, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
        let message = self
            .wait_for(
                |message| {
                    message.get("method").and_then(Value::as_str) == Some("textDocument/publishDiagnostics")
                        && message.pointer("/params/uri").and_then(Value::as_str) == Some(uri)
                        && message
                            .pointer("/params/diagnostics")
                            .and_then(Value::as_array)
                            .is_some_and(|diagnostics| predicate(diagnostics))
                },
                timeout,
            )
            .unwrap_or_else(|| panic!("no matching diagnostics published for {uri}"));
        message
            .pointer("/params/diagnostics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    }

    fn initialize(&mut self, root: &Path) -> Value {
        let response = self.request(
            1,
            "initialize",
            json!({
                "processId": null,
                "rootUri": path_to_uri(root),
                "capabilities": {},
            }),
        );
        self.notify("initialized", json!({}));
        response
    }

    fn shutdown_and_exit(mut self) -> i32 {
        let response = self.request(999, "shutdown", json!(null));
        assert!(response.get("error").is_none(), "{response}");
        assert_eq!(response.get("result"), Some(&Value::Null), "{response}");
        self.notify("exit", json!(null));
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match must(self.child.try_wait(), "try_wait") {
                Some(status) => return status.code().unwrap_or(-1),
                None if Instant::now() >= deadline => {
                    let _ = self.child.kill();
                    panic!("korvid lsp did not exit after the exit notification");
                }
                None => thread::sleep(Duration::from_millis(10)),
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn path_to_uri(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let mut encoded = String::new();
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

fn write_file(root: &Path, relative: &str, text: &str) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        must(std::fs::create_dir_all(parent), "create parent");
    }
    must(std::fs::write(path, text), "write file");
}

fn minimal_project(root: &Path) {
    write_file(
        root,
        "korvid.toml",
        "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n",
    );
    write_file(root, "src/main.js", "export const main = 1;\n");
}

fn tempdir() -> (tempfile::TempDir, tempfile::TempDir) {
    let project = must(tempfile::tempdir(), "project temp dir");
    let home = must(tempfile::tempdir(), "home temp dir");
    (project, home)
}

#[test]
fn lifecycle_initializes_shuts_down_and_exits_cleanly() {
    let (project, home) = tempdir();
    minimal_project(project.path());
    let mut client = Client::spawn(project.path(), home.path());
    let initialize = client.initialize(project.path());
    let result = must_some(initialize.get("result"), "initialize result");
    assert_eq!(result.pointer("/serverInfo/name"), Some(&json!("korvid")));
    assert_eq!(
        result.pointer("/serverInfo/version"),
        Some(&json!(cli::snapshot::CLI_VERSION))
    );
    assert_eq!(
        result.pointer("/capabilities/textDocumentSync/change"),
        Some(&json!(2)),
        "{initialize}"
    );
    assert_eq!(
        result.pointer("/capabilities/textDocumentSync/openClose"),
        Some(&json!(true))
    );
    assert_eq!(result.pointer("/capabilities/positionEncoding"), Some(&json!("utf-16")));
    assert_eq!(client.shutdown_and_exit(), 0);
}

#[test]
fn exit_before_shutdown_returns_one_and_unknown_methods_are_errors() {
    let (project, home) = tempdir();
    minimal_project(project.path());
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());
    let unknown = client.request(2, "textDocument/hover", json!({}));
    assert_eq!(unknown.pointer("/error/code"), Some(&json!(-32601)), "{unknown}");
    client.notify("exit", json!(null));
    let deadline = Instant::now() + TIMEOUT;
    let code = loop {
        match must(client.child.try_wait(), "try_wait") {
            Some(status) => break status.code().unwrap_or(-1),
            None if Instant::now() >= deadline => panic!("server did not exit"),
            None => thread::sleep(Duration::from_millis(10)),
        }
    };
    assert_eq!(code, 1);
}

#[test]
fn open_document_reports_syntax_errors_with_utf16_columns_and_type_errors() {
    let (project, home) = tempdir();
    minimal_project(project.path());
    let root = canonical(project.path());
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());

    let js_uri = path_to_uri(&root.join("src/broken.js"));
    let js_source = "const face = \"😀\"; const broken = ;\n";
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": js_uri,
                "languageId": "javascript",
                "version": 1,
                "text": js_source,
            }
        }),
    );
    let diagnostics = client.wait_diagnostics(&js_uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    let diagnostic = &diagnostics[0];
    assert_eq!(diagnostic.get("source"), Some(&json!("korvid")));
    assert_eq!(diagnostic.get("code"), Some(&json!("korvid.syntax")));
    assert_eq!(diagnostic.get("severity"), Some(&json!(1)));
    let semicolon = must_some(js_source.rfind(';'), "semicolon");
    let utf16_column = js_source[..semicolon].encode_utf16().count() as u64;
    assert_ne!(utf16_column as usize, semicolon, "emoji makes UTF-16 differ from bytes");
    assert_eq!(diagnostic.pointer("/range/start/line"), Some(&json!(0)), "{diagnostic}");
    assert_eq!(
        diagnostic.pointer("/range/start/character"),
        Some(&json!(utf16_column)),
        "{diagnostic}"
    );

    let ts_uri = path_to_uri(&root.join("src/broken.ts"));
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": ts_uri,
                "languageId": "typescript",
                "version": 1,
                "text": "const broken: = 1;\n",
            }
        }),
    );
    let diagnostics = client.wait_diagnostics(&ts_uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    assert_eq!(diagnostics[0].get("code"), Some(&json!("korvid.typescript")));
    assert_eq!(diagnostics[0].pointer("/range/start/line"), Some(&json!(0)));

    // A broken JSON-RPC frame or invalid params must not take the server down.
    let response = client.request(3, "textDocument/hover", json!({}));
    assert!(response.get("error").is_some(), "{response}");
    assert_eq!(client.shutdown_and_exit(), 0);
}

#[test]
fn incremental_change_fixes_and_reintroduces_an_error() {
    let (project, home) = tempdir();
    minimal_project(project.path());
    let root = canonical(project.path());
    let uri = path_to_uri(&root.join("src/broken.js"));
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());

    let source = "const ok = 1;\nconst broken = ;\n";
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "javascript",
                "version": 1,
                "text": source,
            }
        }),
    );
    let diagnostics = client.wait_diagnostics(&uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    assert_eq!(diagnostics[0].get("code"), Some(&json!("korvid.syntax")));
    assert_eq!(diagnostics[0].pointer("/range/start/line"), Some(&json!(1)));

    // Replace `const broken = ;` with a valid statement using an incremental edit.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": uri, "version": 2 },
            "contentChanges": [{
                "range": {
                    "start": { "line": 1, "character": 0 },
                    "end": { "line": 1, "character": 16 },
                },
                "text": "const fixed = 2;",
            }],
        }),
    );
    let cleared = client.wait_diagnostics(&uri, TIMEOUT, |diagnostics| diagnostics.is_empty());
    assert!(cleared.is_empty());
    let publish = client
        .pending
        .iter()
        .find(|message| message.pointer("/params/uri").and_then(Value::as_str) == Some(uri.as_str()))
        .cloned();
    if let Some(publish) = publish {
        assert_eq!(publish.pointer("/params/version"), Some(&json!(2)), "{publish}");
    }

    // Reintroduce an error through an incremental insertion.
    client.notify(
        "textDocument/didChange",
        json!({
            "textDocument": { "uri": uri, "version": 3 },
            "contentChanges": [{
                "range": {
                    "start": { "line": 1, "character": 17 },
                    "end": { "line": 1, "character": 17 },
                },
                "text": " const broken = ;",
            }],
        }),
    );
    let diagnostics = client.wait_diagnostics(&uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    assert_eq!(diagnostics[0].get("code"), Some(&json!("korvid.syntax")));
    assert_eq!(client.shutdown_and_exit(), 0);
}

#[test]
fn workspace_reports_manifest_alias_and_unresolved_import_diagnostics() {
    let (project, home) = tempdir();
    let root = canonical(project.path());
    write_file(
        project.path(),
        "korvid.toml",
        "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n[modules]\n\"alias\" = \"src/missing.js\"\n",
    );
    write_file(project.path(), "src/main.js", "export const main = 1;\n");
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());
    let manifest_uri = path_to_uri(&root.join("korvid.toml"));
    let diagnostics = client.wait_diagnostics(&manifest_uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    assert_eq!(diagnostics[0].get("code"), Some(&json!("korvid.manifest")));
    assert!(
        diagnostics[0]
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|message| message.contains("alias") && message.contains("src/missing.js")),
        "{diagnostics:?}"
    );
    assert_eq!(client.shutdown_and_exit(), 0);

    // Unresolved relative import in an unsaved buffer points at the importer.
    let (project, home) = tempdir();
    minimal_project(project.path());
    let root = canonical(project.path());
    let main_uri = path_to_uri(&root.join("src/main.js"));
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "javascript",
                "version": 1,
                "text": "import \"./missing.js\";\nexport const main = 1;\n",
            }
        }),
    );
    let diagnostics = client.wait_diagnostics(&main_uri, TIMEOUT, |diagnostics| {
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.get("code") == Some(&json!("korvid.module")))
    });
    let module_diagnostic = diagnostics
        .iter()
        .find(|diagnostic| diagnostic.get("code") == Some(&json!("korvid.module")));
    let module_diagnostic = must_some(module_diagnostic, "module diagnostic");
    assert!(
        module_diagnostic
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|message| message.contains("./missing.js")),
        "{module_diagnostic}"
    );
    assert_eq!(module_diagnostic.pointer("/range/start/line"), Some(&json!(0)));
    assert!(
        module_diagnostic
            .pointer("/range/start/character")
            .and_then(Value::as_u64)
            .is_some_and(|column| column > 0),
        "{module_diagnostic}"
    );
    assert_eq!(client.shutdown_and_exit(), 0);
}

#[test]
fn missing_lockfile_reports_install_guidance() {
    let (project, home) = tempdir();
    let root = canonical(project.path());
    write_file(
        project.path(),
        "korvid.toml",
        "[package]\nname = \"demo\"\nentry = \"src/main.js\"\n[build]\ninclude = [\"src/**\"]\n[dependencies]\nleft-pad = \"^1.3.0\"\n",
    );
    write_file(project.path(), "src/main.js", "export const main = 1;\n");
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());
    let lock_uri = path_to_uri(&root.join("korvid.lock"));
    let diagnostics = client.wait_diagnostics(&lock_uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    assert_eq!(diagnostics[0].get("code"), Some(&json!("korvid.package")));
    assert!(
        diagnostics[0]
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|message| message.contains("korvid install")),
        "{diagnostics:?}"
    );
    assert_eq!(client.shutdown_and_exit(), 0);
}

#[test]
fn closing_a_document_clears_its_unsaved_diagnostics() {
    let (project, home) = tempdir();
    minimal_project(project.path());
    let root = canonical(project.path());
    let uri = path_to_uri(&root.join("src/unsaved.js"));
    let mut client = Client::spawn(project.path(), home.path());
    client.initialize(project.path());
    client.notify(
        "textDocument/didOpen",
        json!({
            "textDocument": {
                "uri": uri,
                "languageId": "javascript",
                "version": 1,
                "text": "const broken = ;\n",
            }
        }),
    );
    let diagnostics = client.wait_diagnostics(&uri, TIMEOUT, |diagnostics| !diagnostics.is_empty());
    assert_eq!(diagnostics[0].get("code"), Some(&json!("korvid.syntax")));
    client.notify("textDocument/didClose", json!({ "textDocument": { "uri": uri } }));
    let cleared = client.wait_diagnostics(&uri, TIMEOUT, |diagnostics| diagnostics.is_empty());
    assert!(cleared.is_empty());
    assert_eq!(client.shutdown_and_exit(), 0);
}
