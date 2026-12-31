//! Native UDP sockets for `node:dgram`. Each socket owns a worker thread that
//! binds, connects, sends and polls for datagrams; workers never call into
//! Slag and push events into a shared queue the host pump delivers into JS.

use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::base64;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_DATAGRAM: usize = 65_535;

enum DgramCommand {
    Bind {
        host: String,
        port: u16,
    },
    Connect {
        host: String,
        port: u16,
    },
    Send {
        data: Vec<u8>,
        target: Option<(String, u16)>,
    },
    Close,
}

enum DgramEvent {
    Bound {
        id: u64,
        address: String,
        family: &'static str,
        port: u16,
    },
    Connect {
        id: u64,
        address: String,
        family: &'static str,
        port: u16,
    },
    Message {
        id: u64,
        data: Vec<u8>,
        address: String,
        family: &'static str,
        port: u16,
    },
    Sent {
        id: u64,
        bytes: usize,
    },
    SendError {
        id: u64,
        message: String,
        code: &'static str,
    },
    Error {
        id: u64,
        message: String,
        code: &'static str,
    },
    Closed {
        id: u64,
    },
}

impl DgramEvent {
    fn to_json(&self) -> String {
        match self {
            Self::Bound {
                id,
                address,
                family,
                port,
            } => serde_json::json!({
                "id": id,
                "type": "bound",
                "address": address,
                "family": family,
                "port": port,
            })
            .to_string(),
            Self::Connect {
                id,
                address,
                family,
                port,
            } => serde_json::json!({
                "id": id,
                "type": "connect",
                "address": address,
                "family": family,
                "port": port,
            })
            .to_string(),
            Self::Message {
                id,
                data,
                address,
                family,
                port,
            } => serde_json::json!({
                "id": id,
                "type": "message",
                "data": base64::encode(data),
                "address": address,
                "family": family,
                "port": port,
            })
            .to_string(),
            Self::Sent { id, bytes } => serde_json::json!({ "id": id, "type": "sent", "bytes": bytes }).to_string(),
            Self::SendError { id, message, code } => serde_json::json!({
                "id": id,
                "type": "sendError",
                "code": code,
                "message": message,
            })
            .to_string(),
            Self::Error { id, message, code } => serde_json::json!({
                "id": id,
                "type": "error",
                "code": code,
                "message": message,
            })
            .to_string(),
            Self::Closed { id } => serde_json::json!({ "id": id, "type": "close" }).to_string(),
        }
    }
}

#[derive(Default)]
struct DgramRegistry {
    next_id: u64,
    sockets: HashMap<u64, DgramHandle>,
}

struct DgramHandle {
    commands: Sender<DgramCommand>,
}

impl Drop for DgramRegistry {
    fn drop(&mut self) {
        for (_, handle) in self.sockets.drain() {
            let _ = handle.commands.send(DgramCommand::Close);
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct DgramManager {
    inner: Arc<Mutex<DgramRegistry>>,
    events: Arc<Mutex<VecDeque<DgramEvent>>>,
}

impl DgramManager {
    pub(crate) fn has_active(&self) -> bool {
        let active = self.inner.lock().is_ok_and(|inner| !inner.sockets.is_empty());
        active || self.pending_events()
    }

    fn pending_events(&self) -> bool {
        self.events.lock().is_ok_and(|events| !events.is_empty())
    }

    pub(crate) fn create(&mut self) -> u64 {
        let Ok(mut registry) = self.inner.lock() else {
            return 0;
        };
        let id = registry.next_id;
        registry.next_id += 1;
        let (sender, receiver) = mpsc::channel();
        let events = self.events.clone();
        let handle = thread::Builder::new()
            .name(format!("korvid-udp-{id}"))
            .spawn(move || run_dgram(id, receiver, events));
        if handle.is_ok() {
            registry.sockets.insert(id, DgramHandle { commands: sender });
        }
        id
    }

    pub(crate) fn bind(&mut self, id: u64, host: &str, port: u16) {
        if let Ok(registry) = self.inner.lock()
            && let Some(handle) = registry.sockets.get(&id)
        {
            let _ = handle.commands.send(DgramCommand::Bind {
                host: host.to_owned(),
                port,
            });
        }
    }

    pub(crate) fn connect(&mut self, id: u64, host: &str, port: u16) {
        if let Ok(registry) = self.inner.lock()
            && let Some(handle) = registry.sockets.get(&id)
        {
            let _ = handle.commands.send(DgramCommand::Connect {
                host: host.to_owned(),
                port,
            });
        }
    }

    pub(crate) fn send(&mut self, id: u64, data: Vec<u8>, target: Option<(String, u16)>) -> bool {
        let Ok(registry) = self.inner.lock() else {
            return false;
        };
        let Some(handle) = registry.sockets.get(&id) else {
            return false;
        };
        handle.commands.send(DgramCommand::Send { data, target }).is_ok()
    }

    pub(crate) fn close(&mut self, id: u64) {
        if let Ok(mut registry) = self.inner.lock()
            && let Some(handle) = registry.sockets.remove(&id)
        {
            let _ = handle.commands.send(DgramCommand::Close);
        }
    }

    pub(crate) fn take_events_json(&mut self) -> String {
        let drained: Vec<DgramEvent> = match self.events.lock() {
            Ok(mut events) => events.drain(..).collect(),
            Err(_) => Vec::new(),
        };
        if drained.is_empty() {
            return String::new();
        }
        let encoded = drained.iter().map(DgramEvent::to_json).collect::<Vec<_>>().join(",");
        format!("[{encoded}]")
    }
}

fn family_name(address: &SocketAddr) -> &'static str {
    match address.ip() {
        IpAddr::V4(_) => "IPv4",
        IpAddr::V6(_) => "IPv6",
    }
}

fn error_code(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::AddrInUse => "EADDRINUSE",
        ErrorKind::AddrNotAvailable => "EADDRNOTAVAIL",
        ErrorKind::PermissionDenied => "EACCES",
        ErrorKind::NotFound => "ENOTFOUND",
        ErrorKind::WouldBlock => "EAGAIN",
        ErrorKind::ConnectionRefused => "ECONNREFUSED",
        ErrorKind::InvalidInput => "EINVAL",
        _ => "EIO",
    }
}

fn push_event(events: &Arc<Mutex<VecDeque<DgramEvent>>>, event: DgramEvent) {
    if let Ok(mut queue) = events.lock() {
        queue.push_back(event);
    }
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, std::io::Error> {
    let mut addresses = (host, port).to_socket_addrs()?;
    addresses
        .next()
        .ok_or_else(|| std::io::Error::new(ErrorKind::AddrNotAvailable, format!("{host}: no addresses resolved")))
}

fn bind_socket(host: &str, port: u16) -> Result<UdpSocket, std::io::Error> {
    let address = resolve(host, port)?;
    let socket = UdpSocket::bind(address)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

fn auto_bind(target: Option<&SocketAddr>) -> Result<UdpSocket, std::io::Error> {
    let host = match target {
        Some(address) if address.is_ipv6() => "[::]:0",
        _ => "0.0.0.0:0",
    };
    let socket = UdpSocket::bind(host)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

fn run_dgram(id: u64, receiver: Receiver<DgramCommand>, events: Arc<Mutex<VecDeque<DgramEvent>>>) {
    let mut socket: Option<UdpSocket> = None;
    let mut buffer = vec![0u8; MAX_DATAGRAM];
    loop {
        let mut closed = false;
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(DgramCommand::Bind { host, port }) => match bind_socket(&host, port) {
                Ok(bound) => match bound.local_addr() {
                    Ok(local) => {
                        push_event(
                            &events,
                            DgramEvent::Bound {
                                id,
                                address: local.ip().to_string(),
                                family: family_name(&local),
                                port: local.port(),
                            },
                        );
                        socket = Some(bound);
                    }
                    Err(error) => push_event(
                        &events,
                        DgramEvent::Error {
                            id,
                            message: error.to_string(),
                            code: error_code(error.kind()),
                        },
                    ),
                },
                Err(error) => push_event(
                    &events,
                    DgramEvent::Error {
                        id,
                        message: error.to_string(),
                        code: error_code(error.kind()),
                    },
                ),
            },
            Ok(DgramCommand::Connect { host, port }) => match resolve(&host, port) {
                Ok(address) => {
                    let prepared = match socket.take() {
                        Some(existing) => Ok(existing),
                        None => auto_bind(Some(&address)),
                    };
                    match prepared.and_then(|candidate| {
                        candidate.connect(address)?;
                        Ok(candidate)
                    }) {
                        Ok(connected) => {
                            push_event(
                                &events,
                                DgramEvent::Connect {
                                    id,
                                    address: address.ip().to_string(),
                                    family: family_name(&address),
                                    port: address.port(),
                                },
                            );
                            socket = Some(connected);
                        }
                        Err(error) => {
                            push_event(
                                &events,
                                DgramEvent::Error {
                                    id,
                                    message: error.to_string(),
                                    code: error_code(error.kind()),
                                },
                            );
                        }
                    }
                }
                Err(error) => push_event(
                    &events,
                    DgramEvent::Error {
                        id,
                        message: error.to_string(),
                        code: error_code(error.kind()),
                    },
                ),
            },
            Ok(DgramCommand::Send { data, target }) => {
                let prepared = match target.as_ref() {
                    Some((host, port)) => resolve(host, *port).map(Some),
                    None => Ok(None),
                };
                let result = match prepared {
                    Ok(Some(destination)) => match socket.take() {
                        Some(existing) => existing.send_to(&data, destination).map(|sent| (existing, sent, false)),
                        None => auto_bind(Some(&destination)).and_then(|fresh| {
                            let sent = fresh.send_to(&data, destination)?;
                            Ok((fresh, sent, true))
                        }),
                    },
                    Ok(None) => match socket.take() {
                        Some(existing) => existing.send(&data).map(|sent| (existing, sent, false)),
                        None => Err(std::io::Error::new(
                            ErrorKind::NotConnected,
                            "dgram socket is not connected",
                        )),
                    },
                    Err(error) => Err(error),
                };
                if let Ok((active, _, true)) = &result
                    && let Ok(local) = active.local_addr()
                {
                    push_event(
                        &events,
                        DgramEvent::Bound {
                            id,
                            address: local.ip().to_string(),
                            family: family_name(&local),
                            port: local.port(),
                        },
                    );
                }
                match result {
                    Ok((active, sent, _)) => {
                        socket = Some(active);
                        push_event(&events, DgramEvent::Sent { id, bytes: sent });
                    }
                    Err(error) => push_event(
                        &events,
                        DgramEvent::SendError {
                            id,
                            message: error.to_string(),
                            code: error_code(error.kind()),
                        },
                    ),
                }
            }
            Ok(DgramCommand::Close) | Err(RecvTimeoutError::Disconnected) => closed = true,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if let Some(active) = socket.as_ref() {
            loop {
                match active.recv_from(&mut buffer) {
                    Ok((length, from)) => push_event(
                        &events,
                        DgramEvent::Message {
                            id,
                            data: buffer[..length].to_vec(),
                            address: from.ip().to_string(),
                            family: family_name(&from),
                            port: from.port(),
                        },
                    ),
                    Err(error) if error.kind() == ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                    Err(error) => {
                        push_event(
                            &events,
                            DgramEvent::Error {
                                id,
                                message: error.to_string(),
                                code: error_code(error.kind()),
                            },
                        );
                        break;
                    }
                }
            }
        }
        if closed {
            socket.take();
            push_event(&events, DgramEvent::Closed { id });
            break;
        }
    }
}
