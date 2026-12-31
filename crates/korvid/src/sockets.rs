//! Native outbound TCP/TLS sockets for `node:net` and `node:tls` (see
//! `docs/node-sockets.md`). One worker thread owns a blocking `TcpStream` (and
//! a rustls client connection when TLS is requested), drains write/end/close
//! commands between short read timeouts, and pushes events into a shared queue
//! that the host pump drains into JS. Workers never call into Slag; all JS
//! execution stays on the host's thread.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{
    ClientConfig, ClientConnection, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme,
    StreamOwned,
};

use crate::base64;

const READ_POLL_INTERVAL: Duration = Duration::from_millis(10);
const READ_BUFFER_SIZE: usize = 16 * 1024;

#[derive(Default)]
pub(crate) struct SocketManager {
    next_id: u64,
    sockets: HashMap<u64, SocketHandle>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
}

pub(crate) struct TlsClientOptions {
    pub servername: String,
    pub reject_unauthorized: bool,
}

struct SocketHandle {
    commands: Sender<SocketCommand>,
}

enum SocketCommand {
    Write(Vec<u8>),
    End,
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
}

impl SocketEvent {
    fn id(&self) -> u64 {
        match self {
            Self::Connected { id }
            | Self::SecureConnected { id }
            | Self::Data { id, .. }
            | Self::End { id }
            | Self::Error { id, .. }
            | Self::Closed { id, .. } => *id,
        }
    }

    fn to_json(&self) -> String {
        match self {
            Self::Connected { id } => format!(r#"{{"id":{id},"type":"connect"}}"#),
            Self::SecureConnected { id } => format!(r#"{{"id":{id},"type":"secureConnect"}}"#),
            Self::Data { id, bytes } => format!(r#"{{"id":{id},"type":"data","data":"{}"}}"#, base64::encode(bytes)),
            Self::End { id } => format!(r#"{{"id":{id},"type":"end"}}"#),
            Self::Error { id, message, code } => {
                let value = serde_json::json!({
                    "id": id,
                    "type": "error",
                    "code": code,
                    "message": message,
                });
                value.to_string()
            }
            Self::Closed { id, had_error } => {
                format!(r#"{{"id":{id},"type":"close","hadError":{had_error}}}"#)
            }
        }
    }
}

impl SocketManager {
    pub(crate) fn has_active(&self) -> bool {
        !self.sockets.is_empty() || self.pending_events()
    }

    fn pending_events(&self) -> bool {
        self.events.lock().is_ok_and(|queue| !queue.is_empty())
    }

    pub(crate) fn connect(&mut self, host: &str, port: u16, tls: Option<TlsClientOptions>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let (commands, receiver) = mpsc::channel();
        let events = self.events.clone();
        let host = host.to_owned();
        let spawned = thread::Builder::new()
            .name(format!("korvid-socket-{id}"))
            .spawn(move || run_socket(id, &host, port, tls, receiver, events));
        if let Err(error) = spawned {
            push_event(
                &self.events,
                SocketEvent::Error {
                    id,
                    message: format!("net.connect: cannot start socket worker: {error}"),
                    code: "EIO",
                },
            );
            push_event(&self.events, SocketEvent::Closed { id, had_error: true });
        }
        self.sockets.insert(id, SocketHandle { commands });
        id
    }

    pub(crate) fn write(&mut self, id: u64, bytes: Vec<u8>) -> bool {
        match self.sockets.get(&id) {
            Some(handle) => handle.commands.send(SocketCommand::Write(bytes)).is_ok(),
            None => false,
        }
    }

    pub(crate) fn end(&mut self, id: u64) -> bool {
        match self.sockets.get(&id) {
            Some(handle) => handle.commands.send(SocketCommand::End).is_ok(),
            None => false,
        }
    }

    pub(crate) fn destroy(&mut self, id: u64) {
        if let Some(handle) = self.sockets.remove(&id) {
            let _ = handle.commands.send(SocketCommand::Close);
        }
    }

    /// Drain queued worker events as a JSON array ready for
    /// `__korvid_socket_event`; an empty queue yields an empty string.
    pub(crate) fn take_events_json(&mut self) -> String {
        let mut events = Vec::new();
        let mut closed = Vec::new();
        if let Ok(mut queue) = self.events.lock() {
            while let Some(event) = queue.pop_front() {
                if matches!(event, SocketEvent::Closed { .. }) {
                    closed.push(event.id());
                }
                events.push(event);
            }
        }
        for id in closed {
            self.sockets.remove(&id);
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

fn error_code(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::ConnectionRefused => "ECONNREFUSED",
        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted => "ECONNRESET",
        ErrorKind::TimedOut => "ETIMEDOUT",
        ErrorKind::BrokenPipe => "EPIPE",
        ErrorKind::NotFound => "ENOTFOUND",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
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

    match tls {
        None => run_io(id, stream, commands, events),
        Some(options) => {
            if let Some(stream) = establish_tls(id, stream, &options, &events) {
                push_event(&events, SocketEvent::SecureConnected { id });
                run_io(id, stream, commands, events);
            }
        }
    }
}

fn establish_tls(
    id: u64,
    stream: TcpStream,
    options: &TlsClientOptions,
    events: &Arc<Mutex<VecDeque<SocketEvent>>>,
) -> Option<StreamOwned<ClientConnection, TcpStream>> {
    let config = match client_config(options.reject_unauthorized) {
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
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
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

fn client_config(reject_unauthorized: bool) -> Result<Arc<ClientConfig>, String> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|error| format!("tls: cannot build client configuration: {error}"))?;
    let mut config = if reject_unauthorized {
        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        builder.with_root_certificates(roots).with_no_client_auth()
    } else {
        let verifier = Arc::new(NoCertificateVerification(provider));
        builder
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_no_client_auth()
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
        let _ = self.conn.complete_io(&mut self.sock);
        let _ = self.sock.shutdown(Shutdown::Write);
    }
}

fn run_io<S: SocketIo>(
    id: u64,
    mut stream: S,
    commands: Receiver<SocketCommand>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
) {
    let mut buffer = vec![0u8; READ_BUFFER_SIZE];
    let mut write_closed = false;
    loop {
        loop {
            match commands.try_recv() {
                Ok(SocketCommand::Write(bytes)) => {
                    if !bytes.is_empty()
                        && let Err(error) = stream.write_all(&bytes).and_then(|()| stream.flush())
                    {
                        push_error(&events, id, &error);
                        push_event(&events, SocketEvent::Closed { id, had_error: true });
                        return;
                    }
                }
                Ok(SocketCommand::End) => {
                    if !write_closed {
                        stream.shutdown_write();
                        write_closed = true;
                    }
                }
                Ok(SocketCommand::Close) => {
                    push_event(&events, SocketEvent::Closed { id, had_error: false });
                    return;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    push_event(&events, SocketEvent::Closed { id, had_error: false });
                    return;
                }
            }
        }
        match stream.read(&mut buffer) {
            Ok(0) => {
                push_event(&events, SocketEvent::End { id });
                push_event(&events, SocketEvent::Closed { id, had_error: false });
                return;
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
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(error) => {
                push_error(&events, id, &error);
                push_event(&events, SocketEvent::Closed { id, had_error: true });
                return;
            }
        }
    }
}
