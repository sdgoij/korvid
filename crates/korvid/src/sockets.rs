//! Native TCP/TLS sockets for `node:net`, `node:tls` and `node:http` (see
//! `docs/node-sockets.md`). Outbound sockets and listening servers each get a
//! worker thread; accepted connections become ordinary socket workers. Workers
//! never call into Slag — they push events into a shared queue that the host
//! pump drains into JS on the host's thread.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::ops::{Deref, DerefMut};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer, ServerName, UnixTime,
};
use rustls::server::WebPkiClientVerifier;
use rustls::{
    ClientConfig, ClientConnection, ConnectionCommon, DigitallySignedStruct, Error as TlsError, RootCertStore,
    ServerConfig, ServerConnection, SideData, SignatureScheme, StreamOwned,
};

use crate::base64;

const READ_POLL_INTERVAL: Duration = Duration::from_millis(10);
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(10);
const READ_BUFFER_SIZE: usize = 16 * 1024;

#[derive(Clone, Default)]
pub(crate) struct SocketManager {
    inner: Arc<Mutex<SocketRegistry>>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
}

pub(crate) struct TlsClientOptions {
    pub servername: String,
    pub reject_unauthorized: bool,
    pub ca_pem: Option<String>,
    pub cert_pem: Option<String>,
    pub key_pem: Option<String>,
}

/// How a socket worker's I/O loop ended: the socket closed, or the worker was
/// asked to hand its TCP stream over for a TLS handshake (the CONNECT-tunnel
/// `tls.connect({ socket })` upgrade).
enum IoOutcome<S> {
    Closed,
    StartTls(S, TlsClientOptions),
}

/// Build a rustls server configuration from PEM-encoded certificate chain and
/// private key text (the `cert`/`key` options of `https.createServer`).
/// `request_cert` enables mTLS client verification against `ca_pem`.
pub(crate) fn server_tls_config(
    cert_pem: &str,
    key_pem: &str,
    ca_pem: Option<&str>,
    request_cert: bool,
) -> Result<Arc<ServerConfig>, String> {
    let certs = parse_pem_blocks(cert_pem, "CERTIFICATE")?
        .into_iter()
        .map(CertificateDer::from)
        .collect::<Vec<_>>();
    if certs.is_empty() {
        return Err("tls: no CERTIFICATE block found in server `cert`".to_owned());
    }
    let key = parse_private_key(key_pem)?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("tls: cannot build server configuration: {error}"))?;
    let config = if request_cert {
        let Some(ca_pem) = ca_pem else {
            return Err("tls: requestCert requires a `ca` certificate for client verification".to_owned());
        };
        let mut roots = RootCertStore::empty();
        let ca_certs = parse_pem_blocks(ca_pem, "CERTIFICATE")?;
        if ca_certs.is_empty() {
            return Err("tls: no CERTIFICATE block found in server `ca`".to_owned());
        }
        for der in ca_certs {
            roots
                .add(CertificateDer::from(der))
                .map_err(|error| format!("tls: invalid client CA certificate: {error}"))?;
        }
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|error| format!("tls: cannot build client verifier: {error}"))?;
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|error| format!("tls: invalid server certificate or key: {error}"))?
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|error| format!("tls: invalid server certificate or key: {error}"))?
    };
    Ok(Arc::new(config))
}

fn parse_pem_blocks(text: &str, label: &str) -> Result<Vec<Vec<u8>>, String> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let mut blocks = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(&begin) {
        let after = &rest[start + begin.len()..];
        let Some(stop) = after.find(&end) else {
            return Err(format!("tls: incomplete PEM block for {label}"));
        };
        let body = after[..stop]
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>();
        let bytes = base64::decode(&body).map_err(|error| format!("tls: invalid PEM base64: {error}"))?;
        blocks.push(bytes);
        rest = &after[stop + end.len()..];
    }
    Ok(blocks)
}

fn parse_private_key(text: &str) -> Result<PrivateKeyDer<'static>, String> {
    if let Some(bytes) = parse_pem_blocks(text, "PRIVATE KEY")?.into_iter().next() {
        return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(bytes)));
    }
    if let Some(bytes) = parse_pem_blocks(text, "RSA PRIVATE KEY")?.into_iter().next() {
        return Ok(PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(bytes)));
    }
    if let Some(bytes) = parse_pem_blocks(text, "EC PRIVATE KEY")?.into_iter().next() {
        return Ok(PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(bytes)));
    }
    Err("tls: no private key block found in server `key`".to_owned())
}

#[derive(Default)]
struct SocketRegistry {
    next_id: u64,
    sockets: HashMap<u64, SocketHandle>,
    servers: HashMap<u64, ServerHandle>,
}

impl SocketRegistry {
    fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
}

struct SocketHandle {
    commands: Sender<SocketCommand>,
}

struct ServerHandle {
    commands: Sender<ServerCommand>,
}

enum SocketCommand {
    Write(Vec<u8>),
    End,
    StartTls(Box<TlsClientOptions>),
    Close,
}

enum ServerCommand {
    Close,
}

pub(crate) enum SocketEvent {
    Connected {
        id: u64,
    },
    SecureConnected {
        id: u64,
    },
    Data {
        id: u64,
        bytes: Vec<u8>,
    },
    Writable {
        id: u64,
    },
    End {
        id: u64,
    },
    Error {
        id: u64,
        message: String,
        code: &'static str,
    },
    Closed {
        id: u64,
        had_error: bool,
    },
    Secure {
        id: u64,
        authorized: bool,
    },
    Listening {
        id: u64,
        address: String,
        port: u16,
    },
    Accepted {
        id: u64,
        socket_id: u64,
        remote_address: String,
        remote_port: u16,
    },
    ServerError {
        id: u64,
        message: String,
        code: &'static str,
    },
    ServerClosed {
        id: u64,
    },
}

impl SocketEvent {
    fn socket_id(&self) -> Option<u64> {
        match self {
            Self::Closed { id, .. } => Some(*id),
            _ => None,
        }
    }

    fn server_id(&self) -> Option<u64> {
        match self {
            Self::ServerClosed { id } => Some(*id),
            _ => None,
        }
    }

    fn to_json(&self) -> String {
        match self {
            Self::Connected { id } => format!(r#"{{"id":{id},"type":"connect"}}"#),
            Self::SecureConnected { id } => format!(r#"{{"id":{id},"type":"secureConnect"}}"#),
            Self::Data { id, bytes } => format!(r#"{{"id":{id},"type":"data","data":"{}"}}"#, base64::encode(bytes)),
            Self::Writable { id } => format!(r#"{{"id":{id},"type":"written"}}"#),
            Self::End { id } => format!(r#"{{"id":{id},"type":"end"}}"#),
            Self::Error { id, message, code } => serde_json::json!({
                "id": id,
                "type": "error",
                "code": code,
                "message": message,
            })
            .to_string(),
            Self::Closed { id, had_error } => {
                format!(r#"{{"id":{id},"type":"close","hadError":{had_error}}}"#)
            }
            Self::Secure { id, authorized } => {
                format!(r#"{{"id":{id},"type":"secure","authorized":{authorized}}}"#)
            }
            Self::Listening { id, address, port } => serde_json::json!({
                "id": id,
                "type": "listening",
                "address": address,
                "port": port,
            })
            .to_string(),
            Self::Accepted {
                id,
                socket_id,
                remote_address,
                remote_port,
            } => serde_json::json!({
                "id": id,
                "type": "accepted",
                "socketId": socket_id,
                "remoteAddress": remote_address,
                "remotePort": remote_port,
            })
            .to_string(),
            Self::ServerError { id, message, code } => serde_json::json!({
                "id": id,
                "type": "serverError",
                "code": code,
                "message": message,
            })
            .to_string(),
            Self::ServerClosed { id } => format!(r#"{{"id":{id},"type":"serverClose"}}"#),
        }
    }
}

impl Drop for SocketRegistry {
    fn drop(&mut self) {
        for (_, handle) in self.servers.drain() {
            let _ = handle.commands.send(ServerCommand::Close);
        }
        for (_, handle) in self.sockets.drain() {
            let _ = handle.commands.send(SocketCommand::Close);
        }
    }
}

impl SocketManager {
    pub(crate) fn has_active(&self) -> bool {
        let active = self
            .inner
            .lock()
            .is_ok_and(|inner| !inner.sockets.is_empty() || !inner.servers.is_empty());
        active || self.pending_events()
    }

    fn pending_events(&self) -> bool {
        self.events.lock().is_ok_and(|queue| !queue.is_empty())
    }

    pub(crate) fn connect(&mut self, host: &str, port: u16, tls: Option<TlsClientOptions>) -> u64 {
        let (id, receiver) = {
            let mut inner = match self.inner.lock() {
                Ok(inner) => inner,
                Err(_) => return 0,
            };
            let id = inner.allocate_id();
            let (commands, receiver) = mpsc::channel();
            inner.sockets.insert(id, SocketHandle { commands });
            (id, receiver)
        };
        let events = self.events.clone();
        let host = host.to_owned();
        let spawned = thread::Builder::new()
            .name(format!("korvid-socket-{id}"))
            .spawn(move || run_socket(id, &host, port, tls, receiver, events));
        if let Err(error) = spawned {
            push_error_message(
                &self.events,
                id,
                format!("net.connect: cannot start socket worker: {error}"),
                "EIO",
            );
            push_event(&self.events, SocketEvent::Closed { id, had_error: true });
        }
        id
    }

    pub(crate) fn listen(&mut self, host: &str, port: u16, tls: Option<Arc<ServerConfig>>) -> u64 {
        let (id, receiver) = {
            let mut inner = match self.inner.lock() {
                Ok(inner) => inner,
                Err(_) => return 0,
            };
            let id = inner.allocate_id();
            let (commands, receiver) = mpsc::channel();
            inner.servers.insert(id, ServerHandle { commands });
            (id, receiver)
        };
        let events = self.events.clone();
        // A weak handle keeps the server worker from keeping the registry (and
        // its own command sender) alive, so dropping the last manager can stop it.
        let registry = Arc::downgrade(&self.inner);
        let host = host.to_owned();
        let spawned = thread::Builder::new()
            .name(format!("korvid-server-{id}"))
            .spawn(move || run_server(id, &host, port, receiver, registry, events, tls));
        if let Err(error) = spawned {
            push_error_message(
                &self.events,
                id,
                format!("net.Server.listen: cannot start listener: {error}"),
                "EIO",
            );
            push_event(&self.events, SocketEvent::ServerClosed { id });
        }
        id
    }

    /// Upgrade an existing plain socket to TLS in place (the CONNECT-tunnel
    /// `tls.connect({ socket })` path). The worker completes the handshake and
    /// emits `secureConnect`; on failure it reports the TLS error and closes.
    pub(crate) fn start_tls(&mut self, id: u64, options: TlsClientOptions) -> bool {
        let Ok(inner) = self.inner.lock() else {
            return false;
        };
        match inner.sockets.get(&id) {
            Some(handle) => handle.commands.send(SocketCommand::StartTls(Box::new(options))).is_ok(),
            None => false,
        }
    }

    pub(crate) fn write(&mut self, id: u64, bytes: Vec<u8>) -> bool {
        let Ok(inner) = self.inner.lock() else {
            return false;
        };
        match inner.sockets.get(&id) {
            Some(handle) => handle.commands.send(SocketCommand::Write(bytes)).is_ok(),
            None => false,
        }
    }

    pub(crate) fn end(&mut self, id: u64) -> bool {
        let Ok(inner) = self.inner.lock() else {
            return false;
        };
        match inner.sockets.get(&id) {
            Some(handle) => handle.commands.send(SocketCommand::End).is_ok(),
            None => false,
        }
    }

    pub(crate) fn destroy(&mut self, id: u64) {
        if let Ok(mut inner) = self.inner.lock()
            && let Some(handle) = inner.sockets.remove(&id)
        {
            let _ = handle.commands.send(SocketCommand::Close);
        }
    }

    pub(crate) fn close_server(&mut self, id: u64) {
        if let Ok(mut inner) = self.inner.lock()
            && let Some(handle) = inner.servers.remove(&id)
        {
            let _ = handle.commands.send(ServerCommand::Close);
        }
    }

    /// Drain queued worker events as a JSON array ready for
    /// `__korvid_socket_event`; an empty queue yields an empty string.
    pub(crate) fn take_events_json(&mut self) -> String {
        let mut events = Vec::new();
        let mut closed_sockets = Vec::new();
        let mut closed_servers = Vec::new();
        if let Ok(mut queue) = self.events.lock() {
            while let Some(event) = queue.pop_front() {
                if let Some(id) = event.socket_id() {
                    closed_sockets.push(id);
                }
                if let Some(id) = event.server_id() {
                    closed_servers.push(id);
                }
                events.push(event);
            }
        }
        if (!closed_sockets.is_empty() || !closed_servers.is_empty())
            && let Ok(mut inner) = self.inner.lock()
        {
            for id in closed_sockets {
                inner.sockets.remove(&id);
            }
            for id in closed_servers {
                inner.servers.remove(&id);
            }
        }
        if events.is_empty() {
            return String::new();
        }
        let encoded = events.iter().map(SocketEvent::to_json).collect::<Vec<_>>().join(",");
        format!("[{encoded}]")
    }
}

fn push_event(events: &Arc<Mutex<VecDeque<SocketEvent>>>, event: SocketEvent) {
    if let Ok(mut queue) = events.lock() {
        queue.push_back(event);
    }
}

fn push_error(events: &Arc<Mutex<VecDeque<SocketEvent>>>, id: u64, error: &std::io::Error) {
    push_event(
        events,
        SocketEvent::Error {
            id,
            message: error.to_string(),
            code: error_code(error.kind()),
        },
    );
}

fn push_error_message(events: &Arc<Mutex<VecDeque<SocketEvent>>>, id: u64, message: String, code: &'static str) {
    push_event(events, SocketEvent::Error { id, message, code });
}

fn push_server_error(events: &Arc<Mutex<VecDeque<SocketEvent>>>, id: u64, error: &std::io::Error) {
    push_event(
        events,
        SocketEvent::ServerError {
            id,
            message: error.to_string(),
            code: error_code(error.kind()),
        },
    );
}

/// Whether `error` is a poll outcome the socket worker retries rather than a
/// connection failure: the read/write timeouts of the 10 ms polling loop, an
/// interruption, or the Windows `ERROR_IO_PENDING` (997) a blocking socket
/// with `SO_RCVTIMEO` can report while an operation is still in flight.
/// Treating those as fatal closed healthy connections mid-transfer.
fn is_retryable_io(error: &std::io::Error) -> bool {
    if matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    ) {
        return true;
    }
    // `ERROR_IO_PENDING`: a blocking Windows socket with `SO_RCVTIMEO` can
    // report it while a timed-out operation is still in flight; nothing
    // completed, so retrying is the correct response.
    #[cfg(windows)]
    {
        error.raw_os_error() == Some(997)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn error_code(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::ConnectionRefused => "ECONNREFUSED",
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => "ECONNRESET",
        ErrorKind::TimedOut => "ETIMEDOUT",
        ErrorKind::BrokenPipe => "EPIPE",
        ErrorKind::NotFound => "ENOTFOUND",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        ErrorKind::AddrInUse => "EADDRINUSE",
        _ => "ECONNREFUSED",
    }
}

fn run_socket(
    id: u64,
    host: &str,
    port: u16,
    tls: Option<TlsClientOptions>,
    commands: Receiver<SocketCommand>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
) {
    let stream = match TcpStream::connect((host, port)) {
        Ok(stream) => stream,
        Err(error) => {
            push_error(&events, id, &error);
            push_event(&events, SocketEvent::Closed { id, had_error: true });
            return;
        }
    };
    let _ = stream.set_read_timeout(Some(READ_POLL_INTERVAL));
    let _ = stream.set_nodelay(true);
    push_event(&events, SocketEvent::Connected { id });

    let mut options = tls;
    let mut stream = stream;
    loop {
        match options.take() {
            None => match run_io(id, stream, &commands, events.clone()) {
                IoOutcome::Closed => return,
                IoOutcome::StartTls(plain, requested) => {
                    stream = plain;
                    options = Some(requested);
                }
            },
            Some(tls_options) => {
                let Some(tls_stream) = establish_tls(id, stream, &tls_options, &events) else {
                    return;
                };
                push_event(&events, SocketEvent::SecureConnected { id });
                match run_io(id, tls_stream, &commands, events.clone()) {
                    IoOutcome::Closed => return,
                    IoOutcome::StartTls(_, _) => {
                        push_error_message(
                            &events,
                            id,
                            "tls: cannot start TLS on an already encrypted socket".to_owned(),
                            "ERR_TLS",
                        );
                        push_event(&events, SocketEvent::Closed { id, had_error: true });
                        return;
                    }
                }
            }
        }
    }
}

fn run_server(
    server_id: u64,
    host: &str,
    port: u16,
    commands: Receiver<ServerCommand>,
    registry: Weak<Mutex<SocketRegistry>>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
    tls: Option<Arc<ServerConfig>>,
) {
    let listener = match TcpListener::bind((host, port)) {
        Ok(listener) => listener,
        Err(error) => {
            push_server_error(&events, server_id, &error);
            push_event(&events, SocketEvent::ServerClosed { id: server_id });
            return;
        }
    };
    let _ = listener.set_nonblocking(true);
    let (address, bound_port) = match listener.local_addr() {
        Ok(addr) => (addr.ip().to_string(), addr.port()),
        Err(_) => (host.to_owned(), port),
    };
    push_event(
        &events,
        SocketEvent::Listening {
            id: server_id,
            address,
            port: bound_port,
        },
    );
    loop {
        match commands.try_recv() {
            Ok(ServerCommand::Close) | Err(TryRecvError::Disconnected) => {
                push_event(&events, SocketEvent::ServerClosed { id: server_id });
                return;
            }
            Err(TryRecvError::Empty) => {}
        }
        match listener.accept() {
            Ok((stream, _peer)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(READ_POLL_INTERVAL));
                let _ = stream.set_nodelay(true);
                let accepted = {
                    let Some(registry) = registry.upgrade() else {
                        push_event(&events, SocketEvent::ServerClosed { id: server_id });
                        return;
                    };
                    let Ok(mut inner) = registry.lock() else {
                        continue;
                    };
                    let socket_id = inner.allocate_id();
                    let (commands, receiver) = mpsc::channel();
                    inner.sockets.insert(socket_id, SocketHandle { commands });
                    (socket_id, receiver)
                };
                let (socket_id, receiver) = accepted;
                let (remote_address, remote_port) = stream
                    .peer_addr()
                    .map(|addr| (addr.ip().to_string(), addr.port()))
                    .unwrap_or_default();
                push_event(
                    &events,
                    SocketEvent::Accepted {
                        id: server_id,
                        socket_id,
                        remote_address,
                        remote_port,
                    },
                );
                let events_clone = events.clone();
                let tls_config = tls.clone();
                let spawned = thread::Builder::new()
                    .name(format!("korvid-socket-{socket_id}"))
                    .spawn(move || match tls_config {
                        None => {
                            if let IoOutcome::StartTls(_, _) =
                                run_io(socket_id, stream, &receiver, events_clone.clone())
                            {
                                push_error_message(
                                    &events_clone,
                                    socket_id,
                                    "tls: TLS upgrades of accepted sockets are not supported".to_owned(),
                                    "ERR_TLS",
                                );
                                push_event(
                                    &events_clone,
                                    SocketEvent::Closed {
                                        id: socket_id,
                                        had_error: true,
                                    },
                                );
                            }
                        }
                        Some(config) => run_server_tls_io(socket_id, stream, config, receiver, events_clone),
                    });
                if let Err(error) = spawned {
                    push_error_message(
                        &events,
                        socket_id,
                        format!("net.Server: cannot start socket worker: {error}"),
                        "EIO",
                    );
                    push_event(
                        &events,
                        SocketEvent::Closed {
                            id: socket_id,
                            had_error: true,
                        },
                    );
                }
            }
            Err(error) if is_retryable_io(&error) => {
                thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(error) => {
                push_server_error(&events, server_id, &error);
                push_event(&events, SocketEvent::ServerClosed { id: server_id });
                return;
            }
        }
    }
}

fn run_server_tls_io(
    id: u64,
    stream: TcpStream,
    config: Arc<ServerConfig>,
    commands: Receiver<SocketCommand>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
) {
    let connection = match ServerConnection::new(config) {
        Ok(connection) => connection,
        Err(error) => {
            push_error_message(&events, id, format!("tls: {error}"), "ERR_TLS");
            push_event(&events, SocketEvent::Closed { id, had_error: true });
            return;
        }
    };
    let mut stream = StreamOwned::new(connection, stream);
    while stream.conn.is_handshaking() {
        match stream.conn.complete_io(&mut stream.sock) {
            Ok((read, written)) => {
                if read == 0 && written == 0 {
                    push_error_message(
                        &events,
                        id,
                        "tls: connection closed during handshake".to_owned(),
                        "ECONNRESET",
                    );
                    push_event(&events, SocketEvent::Closed { id, had_error: true });
                    return;
                }
            }
            Err(error) if is_retryable_io(&error) => {
                thread::sleep(READ_POLL_INTERVAL);
            }
            Err(error) => {
                let message = format!("tls: {error}");
                let code = if error.kind() == ErrorKind::InvalidData {
                    "ERR_SSL_WRONG_VERSION_NUMBER"
                } else {
                    error_code(error.kind())
                };
                push_error_message(&events, id, message, code);
                push_event(&events, SocketEvent::Closed { id, had_error: true });
                return;
            }
        }
    }
    push_event(
        &events,
        SocketEvent::Secure {
            id,
            authorized: stream.conn.peer_certificates().is_some_and(|certs| !certs.is_empty()),
        },
    );
    if let IoOutcome::StartTls(_, _) = run_io(id, stream, &commands, events.clone()) {
        push_error_message(
            &events,
            id,
            "tls: TLS upgrades of accepted sockets are not supported".to_owned(),
            "ERR_TLS",
        );
        push_event(&events, SocketEvent::Closed { id, had_error: true });
    }
}

fn establish_tls(
    id: u64,
    stream: TcpStream,
    options: &TlsClientOptions,
    events: &Arc<Mutex<VecDeque<SocketEvent>>>,
) -> Option<StreamOwned<ClientConnection, TcpStream>> {
    let config = match client_config(
        options.reject_unauthorized,
        options.ca_pem.as_deref(),
        options.cert_pem.as_deref(),
        options.key_pem.as_deref(),
    ) {
        Ok(config) => config,
        Err(message) => {
            push_error_message(events, id, message, "ERR_TLS_CONFIG");
            push_event(events, SocketEvent::Closed { id, had_error: true });
            return None;
        }
    };
    let server_name = match ServerName::try_from(options.servername.clone()) {
        Ok(name) => name,
        Err(error) => {
            push_error_message(
                events,
                id,
                format!("tls: invalid server name `{}`: {error}", options.servername),
                "ERR_TLS_INVALID_SERVERNAME",
            );
            push_event(events, SocketEvent::Closed { id, had_error: true });
            return None;
        }
    };
    let connection = match ClientConnection::new(config, server_name) {
        Ok(connection) => connection,
        Err(error) => {
            push_error_message(events, id, format!("tls: {error}"), tls_error_code(&error));
            push_event(events, SocketEvent::Closed { id, had_error: true });
            return None;
        }
    };
    let mut stream = StreamOwned::new(connection, stream);
    while stream.conn.is_handshaking() {
        match stream.conn.complete_io(&mut stream.sock) {
            Ok((read, written)) => {
                if read == 0 && written == 0 {
                    push_error_message(
                        events,
                        id,
                        "tls: connection closed during handshake".to_owned(),
                        "ECONNRESET",
                    );
                    push_event(events, SocketEvent::Closed { id, had_error: true });
                    return None;
                }
            }
            Err(error) if is_retryable_io(&error) => {}
            Err(error) => {
                let message = format!("tls: {error}");
                let code = if error.kind() == ErrorKind::InvalidData {
                    "ERR_TLS_CERT_ALTNAME_INVALID"
                } else {
                    error_code(error.kind())
                };
                push_error_message(events, id, message, code);
                push_event(events, SocketEvent::Closed { id, had_error: true });
                return None;
            }
        }
    }
    Some(stream)
}

fn tls_error_code(error: &TlsError) -> &'static str {
    match error {
        TlsError::InvalidCertificate(_) => "ERR_TLS_CERT_ALTNAME_INVALID",
        TlsError::NoCertificatesPresented => "ERR_TLS_CERT_ALTNAME_INVALID",
        _ => "ERR_TLS",
    }
}

fn root_store_from_pem(ca_pem: &str) -> Result<RootCertStore, String> {
    let blocks = parse_pem_blocks(ca_pem, "CERTIFICATE")?;
    if blocks.is_empty() {
        return Err("tls: no CERTIFICATE block found in `ca`".to_owned());
    }
    let mut roots = RootCertStore::empty();
    for der in blocks {
        roots
            .add(CertificateDer::from(der))
            .map_err(|error| format!("tls: invalid CA certificate: {error}"))?;
    }
    Ok(roots)
}

/// PEM-encode every certificate in the platform trust store for
/// `tls.getCACertificates("system")` (an empty list when the store has none).
pub(crate) fn system_root_pem_blocks() -> Vec<String> {
    let loaded = rustls_native_certs::load_native_certs();
    loaded
        .certs
        .iter()
        .map(|cert| pem_block("CERTIFICATE", cert.as_ref()))
        .collect()
}

fn pem_block(label: &str, der: &[u8]) -> String {
    let encoded = base64::encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// Decode a password-protected PKCS#12 bundle into a PEM certificate chain and
/// PKCS#8 private key (the `pfx`/`passphrase` options of node:tls clients and
/// HTTPS servers). The certificate bags keep their bundle order (leaf first)
/// and the first private key is used.
pub(crate) fn pkcs12_to_pem(data: &[u8], passphrase: &str) -> Result<(String, String), String> {
    let pfx = p12::PFX::parse(data).map_err(|error| format!("tls: invalid PKCS#12 data: {error}"))?;
    if !pfx.verify_mac(passphrase) {
        return Err("tls: PKCS#12 integrity check failed (wrong passphrase?)".to_owned());
    }
    let certs = pfx
        .cert_bags(passphrase)
        .map_err(|error| format!("tls: cannot read PKCS#12 certificates: {error}"))?;
    if certs.is_empty() {
        return Err("tls: PKCS#12 contains no certificate".to_owned());
    }
    let keys = pfx
        .key_bags(passphrase)
        .map_err(|error| format!("tls: cannot read PKCS#12 private key: {error}"))?;
    let Some(key) = keys.into_iter().next() else {
        return Err("tls: PKCS#12 contains no private key".to_owned());
    };
    let cert_pem: String = certs.iter().map(|der| pem_block("CERTIFICATE", der)).collect();
    Ok((cert_pem, pem_block("PRIVATE KEY", &key)))
}

fn client_config(
    reject_unauthorized: bool,
    ca_pem: Option<&str>,
    cert_pem: Option<&str>,
    key_pem: Option<&str>,
) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("tls: cannot build client configuration: {error}"))?;
    let builder = if reject_unauthorized {
        let roots = match ca_pem {
            Some(ca_pem) => root_store_from_pem(ca_pem)?,
            None => {
                let mut roots = RootCertStore::empty();
                roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                roots
            }
        };
        builder.with_root_certificates(roots)
    } else {
        let verifier = Arc::new(NoCertificateVerification(provider));
        builder.dangerous().with_custom_certificate_verifier(verifier)
    };
    let mut config = match (cert_pem, key_pem) {
        (None, None) => builder.with_no_client_auth(),
        (Some(cert_pem), Some(key_pem)) => {
            let certs = parse_pem_blocks(cert_pem, "CERTIFICATE")?
                .into_iter()
                .map(CertificateDer::from)
                .collect::<Vec<_>>();
            if certs.is_empty() {
                return Err("tls: no CERTIFICATE block found in client `cert`".to_owned());
            }
            let key = parse_private_key(key_pem)?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|error| format!("tls: invalid client certificate or key: {error}"))?
        }
        _ => return Err("tls: client `cert` and `key` must be provided together".to_owned()),
    };
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}

struct NoCertificateVerification(Arc<rustls::crypto::CryptoProvider>);

impl fmt::Debug for NoCertificateVerification {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("NoCertificateVerification")
    }
}

impl ServerCertVerifier for NoCertificateVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

trait SocketIo: Read + Write {
    fn shutdown_write(&mut self);
}

impl SocketIo for TcpStream {
    fn shutdown_write(&mut self) {
        let _ = self.shutdown(Shutdown::Write);
    }
}

impl SocketIo for StreamOwned<ClientConnection, TcpStream> {
    fn shutdown_write(&mut self) {
        self.conn.send_close_notify();
        flush_tls_before_shutdown(&mut self.conn, &mut self.sock);
    }
}

impl SocketIo for StreamOwned<ServerConnection, TcpStream> {
    fn shutdown_write(&mut self) {
        self.conn.send_close_notify();
        flush_tls_before_shutdown(&mut self.conn, &mut self.sock);
    }
}

/// Flush queued TLS records (including a close_notify) to the socket before the
/// TCP write side is shut down. A rustls peer reports a FIN that arrives
/// without a close_notify as an unexpected EOF, so the record must reach the
/// wire first. The 10 ms socket timeouts make a write come back `WouldBlock` /
/// `TimedOut` (or Windows `ERROR_IO_PENDING`) while the send buffer is full,
/// so retry briefly instead of dropping the close notice.
fn flush_tls_before_shutdown<C, S>(conn: &mut C, sock: &mut TcpStream)
where
    C: DerefMut + Deref<Target = ConnectionCommon<S>>,
    S: SideData,
{
    for _ in 0..100 {
        if !conn.wants_write() {
            break;
        }
        match conn.write_tls(sock) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if is_retryable_io(&error) => thread::sleep(Duration::from_millis(1)),
            Err(_) => break,
        }
    }
    let _ = sock.flush();
    let _ = sock.shutdown(Shutdown::Write);
}

/// Write queued application bytes to the socket until the queue is empty or a
/// retryable poll outcome is reported (send buffer full under the 10 ms socket
/// timeouts, or Windows `ERROR_IO_PENDING`). The caller decides whether the
/// returned error is fatal; on success the pending buffer has been fully
/// written and cleared.
fn drain_pending<S: Write>(stream: &mut S, pending: &mut [u8], offset: &mut usize) -> std::io::Result<()> {
    while *offset < pending.len() {
        match stream.write(&pending[*offset..]) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(written) => *offset += written,
            Err(error) => return Err(error),
        }
    }
    stream.flush()
}

fn run_io<S: SocketIo>(
    id: u64,
    stream: S,
    commands: &Receiver<SocketCommand>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
) -> IoOutcome<S> {
    let mut stream = stream;
    let mut buffer = vec![0u8; READ_BUFFER_SIZE];
    let mut pending: Vec<u8> = Vec::new();
    let mut pending_offset = 0usize;
    let mut end_requested = false;
    let mut write_closed = false;
    loop {
        loop {
            match commands.try_recv() {
                Ok(SocketCommand::Write(bytes)) => {
                    if !bytes.is_empty() {
                        pending.extend_from_slice(&bytes);
                    }
                    // A write is accepted into the worker's queue and pushed to
                    // the socket below, between reads, so a full send buffer
                    // cannot stop the worker from reading in the other
                    // direction.
                    push_event(&events, SocketEvent::Writable { id });
                }
                Ok(SocketCommand::End) => end_requested = true,
                Ok(SocketCommand::StartTls(options)) => {
                    // The CONNECT request that preceded the upgrade must reach
                    // the socket before the TLS handshake takes over.
                    let mut spins = 0usize;
                    loop {
                        match drain_pending(&mut stream, &mut pending, &mut pending_offset) {
                            Ok(()) => break,
                            Err(error) if is_retryable_io(&error) && spins < 100 => {
                                spins += 1;
                                thread::sleep(Duration::from_millis(1));
                            }
                            Err(error) => {
                                push_error(&events, id, &error);
                                push_event(&events, SocketEvent::Closed { id, had_error: true });
                                return IoOutcome::Closed;
                            }
                        }
                    }
                    return IoOutcome::StartTls(stream, *options);
                }
                Ok(SocketCommand::Close) => {
                    push_event(&events, SocketEvent::Closed { id, had_error: false });
                    return IoOutcome::Closed;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    push_event(&events, SocketEvent::Closed { id, had_error: false });
                    return IoOutcome::Closed;
                }
            }
        }
        match drain_pending(&mut stream, &mut pending, &mut pending_offset) {
            Ok(()) => {
                pending.clear();
                pending_offset = 0;
            }
            Err(error) if is_retryable_io(&error) => {}
            Err(error) => {
                push_error(&events, id, &error);
                push_event(&events, SocketEvent::Closed { id, had_error: true });
                return IoOutcome::Closed;
            }
        }
        if end_requested && pending.is_empty() && !write_closed {
            stream.shutdown_write();
            write_closed = true;
        }
        match stream.read(&mut buffer) {
            Ok(0) => {
                // Echo a clean close back so a TLS peer sees a close_notify
                // rather than an unexpected EOF when the worker drops.
                if !pending.is_empty() {
                    let _ = drain_pending(&mut stream, &mut pending, &mut pending_offset);
                }
                stream.shutdown_write();
                push_event(&events, SocketEvent::End { id });
                push_event(&events, SocketEvent::Closed { id, had_error: false });
                return IoOutcome::Closed;
            }
            Ok(length) => {
                push_event(
                    &events,
                    SocketEvent::Data {
                        id,
                        bytes: buffer[..length].to_vec(),
                    },
                );
            }
            Err(error) if is_retryable_io(&error) => {}
            Err(error) => {
                push_error(&events, id, &error);
                push_event(&events, SocketEvent::Closed { id, had_error: true });
                return IoOutcome::Closed;
            }
        }
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn retryable_poll_outcomes_are_not_socket_failures() {
        for error in [
            std::io::Error::from(ErrorKind::WouldBlock),
            std::io::Error::from(ErrorKind::TimedOut),
            std::io::Error::from(ErrorKind::Interrupted),
        ] {
            assert!(is_retryable_io(&error), "{error:?} should be retryable");
        }
        for error in [
            std::io::Error::from(ErrorKind::ConnectionReset),
            std::io::Error::from(ErrorKind::BrokenPipe),
        ] {
            assert!(!is_retryable_io(&error), "{error:?} is a real failure");
        }
        #[cfg(windows)]
        assert!(
            is_retryable_io(&std::io::Error::from_raw_os_error(997)),
            "ERROR_IO_PENDING is a pending operation, not a failure"
        );
    }
}

#[cfg(test)]
mod pfx_tests {
    use super::*;

    #[test]
    fn pkcs12_fixture_decodes_and_rejects_a_wrong_passphrase() {
        let data = include_bytes!("../tests/fixtures/tls-client.p12");
        let (cert_pem, key_pem) = match pkcs12_to_pem(data, "korvid-pass") {
            Ok(material) => material,
            Err(error) => panic!("fixture failed to decode: {error}"),
        };
        assert!(cert_pem.contains("BEGIN CERTIFICATE"));
        assert!(key_pem.contains("BEGIN PRIVATE KEY"));
        match pkcs12_to_pem(data, "wrong-pass") {
            Ok(_) => panic!("wrong passphrase should fail the integrity check"),
            Err(error) => assert!(error.contains("PKCS#12"), "unexpected error: {error}"),
        }
    }
}
