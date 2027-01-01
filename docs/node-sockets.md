# Node socket stack (`node:net`, `node:tls`, `node:http`, `node:https`): design proposal

## Summary

The `ws` probe now compiles through `node:stream`, `node:zlib`, `node:crypto`
and `node:querystring`, and stops at `https`. Everything left in that package is
the socket stack: raw TCP (`node:net`), TLS (`node:tls`) and HTTP/1.1
(`node:http`/`node:https`), including the `upgrade` event the WebSocket
handshake needs.

Korvid today has one network path: `fetch` built on a blocking `ureq`
`NetTransport`, executed on a background worker and settled back into JS through
the fetch job pump. That is enough for request/response HTTP, not for a
long-lived bidirectional socket or a server-side upgrade. This proposal adds a
native socket subsystem beside the transport, with JS `net`/`tls`/`http`/`https`
modules layered on it and the same `[capabilities] net` gate at connect time.

## Status

- `node:querystring` and outbound `node:net` sockets are implemented
  (`netConnect`/`netWrite`/`netEnd`/`netDestroy`/`pollSocketEvents`, worker
  threads in `crates/korvid/src/sockets.rs`, JS `Socket` over `Duplex`). The
  host pump currently polls every 16 ms while a socket is active; the
  event-driven wake-up described below can replace that without changing the
  bridge contract.
- `node:tls` is implemented on the same socket workers (rustls with the
  aws-lc provider, bundled webpki roots by default, a custom PEM `ca` chain or
  `ca: "system"` / `tls.getCACertificates("system")` from the platform store,
  PKCS#12 `pfx`/`passphrase` client identities via a pure-Rust decoder, SNI,
  `secureConnect`, and an explicit
  `rejectUnauthorized: false` verifier). Self-signed fixtures cover both the
  verified paths; CA-signed leaf fixtures cover custom-CA verification and mTLS;
  legacy 3DES PKCS#12 fixtures cover client and server `pfx`.
- The `node:http`/`node:https` client is implemented in JS over those sockets:
  request serialization, streaming request bodies (headers flush on the first
  write, `flushHeaders()` or `end()`, bodies without an explicit
  `Content-Length`/`Transfer-Encoding` use chunked framing, and write callbacks
  wait for the socket flush), response parsing (Content-Length/chunked/close,
  streaming `IncomingMessage`), `upgrade` with trailing head bytes, and basic
  timeout/abort handling. Headless tests cover a GET response, a 101 upgrade
  with a live socket round-trip, and streamed chunked request bodies over both
  a scripted socket and `http.createServer`.
- A global WHATWG `WebSocket` client (`MessageEvent`/`CloseEvent` included)
  now sits in the prelude on top of `http.request`/`https.request` upgrades:
  ws/wss URLs, subprotocol negotiation, masked frames, fragmentation,
  ping/pong and the close handshake. A global `EventSource` client streams
  `text/event-stream` responses over the same HTTP client. Headless tests run
  both against in-app `http.createServer` endpoints.
- Missing optional peers now resolve to matching built-in adapters (`utf-8-validate`,
  `bufferutil`) in the package graph, so `ws@8.23.1` passes `korvid check`.
- `[capabilities] net_listen` is an optional separate listen policy (inherits
  `net` when unset); `netListen` checks the bind host against it and reports a
  distinct error when listening is disabled or denied.
- The server/listen slice is implemented: `net.Server` (`listen`, `address`,
  `close`, `connection`, `listening`, `error`, `close`, accepted sockets over
  the same `Socket`), `http.createServer` (request parsing, `IncomingMessage`
  body streaming, `ServerResponse`, `request` and `upgrade` events) and
  `netListen`/`netServerClose` bridge calls. Headless tests cover a TCP echo
  server, an HTTP GET + WebSocket-style `upgrade`, and capability denial on
  listen. A scratch probe using npm `ws@8.23.1` completes a real server+client
  WebSocket message round-trip under `korvid run`.
- `https.createServer({ cert, key })` now works: PEM certificate/key options
  are parsed in the host, accepted sockets perform the rustls server handshake
  in the worker, and the decrypted stream feeds the `node:http` server parser.
  A headless test covers HTTPS GET plus a TLS `upgrade` round-trip, and socket
  workers send a `close_notify` on peer EOF so TLS peers close cleanly.
- `node:http`/`node:https` `Agent` pools keep-alive connections when
  `keepAlive: true` is set (off by default; `agent: false` opens a fresh socket
  per request). Reusable HTTP/1.1 responses return the socket to the agent's
  free pool, `maxSockets` queues waiting requests per host, `maxFreeSockets`
  caps idle sockets, and `agent.destroy()` closes them. A headless test drives
  five requests over one connection with `maxSockets: 1`.
- Next: TLS session resumption and post-quantum/pinned-key options.
- Socket writes now wait for a worker acknowledgement, so
  `Socket.write()` returns `false` above the writable high-water mark and emits
  `drain` when the worker flushes; `http.Server` enforces `headersTimeout`,
  `requestTimeout`, `keepAliveTimeout` and `setTimeout` socket timeouts.
- Socket and server event dispatch (`Socket._onEvent`,
  `Server._onServerEvent`, accepted sockets) runs each event in the owning
  object's async context (`node:async_hooks`), so `AsyncLocalStorage` stores
  set by the creating code are visible in data/connection/request handlers.
  Headless tests cover a store surviving across socket events.

## Goals

- `node:net` outbound `Socket` (Duplex) with `connect`/`createConnection`,
  `write`/`end`, `data`/`end`/`error`/`close`/`timeout` events and
  backpressure, plus `isIP`/`isIPv4`/`isIPv6`.
- `node:tls` `connect`/`TLSSocket` over rustls, with HTTPS root verification by
  default, SNI and an explicit `rejectUnauthorized: false` escape hatch.
- `node:http`/`node:https` `request`/`get`, `ClientRequest` (`response`,
  `upgrade`, `error`, `timeout`, `end`, `abort`), `IncomingMessage` and an
  `Agent` with opt-in keep-alive pooling, per-host `maxSockets` queueing and
  `agent: false`.
- `http.createServer`/`https.createServer` plus `net.Server` for the WebSocket
  server path, behind an explicit listen capability.
- The same socket stack works in the GPUI app and in headless tests, and is
  torn down cleanly on dev reload.

## Non-goals (first iteration)

- HTTP/2, HTTP/3, QUIC, WebFetch.
- Unix domain sockets and IPC; IPv6 happy-eyeballs.
- Keep-alive pooling by default; proxies; client certificates; OCSP/CRL.
- Full Node `tls` options (`secureContext`, PSK, ALPN beyond `http/1.1`).
- WebCrypto or other `node:crypto` gaps.

## Current seams

- `crates/korvid/src/net.rs`: blocking `NetTransport` boundary (`send`),
  capability checks (`authorize_url`, `host_allowed`), redirect handling, and
  `execute_fetch`.
- `crates/korvid/src/host.rs`: `HostState` holds `fetch_jobs`,
  `active_fetches`, `net` and `net_transport`; the effect pump drains jobs,
  spawns background work with `cx.background_executor().spawn`, and settles JS
  via `__korvid_fetch_settle` (or synchronously in headless runs).
- `crates/korvid/src/node/*.js`: pure JS built-in modules registered by
  `NODE_MODULE_SOURCES`; synchronous host calls go through `globalThis.__korvid`.
- `crates/korvid/src/prelude.js`: owns web/Node globals; global entry points
  such as `__korvid_fetch_settle` are installed at the bottom.
- `[capabilities] net`: disabled / allow-list of hosts / unrestricted, already
  enforced per request and per redirect hop (ADR 021).

## Proposed architecture

```mermaid
flowchart TD
    HTTP["node:http / node:https (JS)<br/>ClientRequest, IncomingMessage, Server"]
    TLS["node:tls (JS)<br/>TLSSocket, connect"]
    NET["node:net (JS)<br/>Socket, Server"]
    PANIC["prelude Socket state machine<br/>events -> EventEmitter"]
    BRIDGE["host bridge<br/>netConnect/netWrite/netListen/..."]
    STATE["korvid HostState<br/>socket ids, capability, event queue"]
    WORKERS["native socket workers<br/>TcpStream + rustls"]
    OS["OS TCP / TLS"]

    HTTP --> TLS --> NET --> PANIC --> BRIDGE --> STATE --> WORKERS --> OS
```

### 1. Native socket workers

A `SocketManager` in `crates/korvid/src/sockets.rs` owns one worker thread per
open socket (the same model as `ureq` on a background worker, extended to a
lifetime):

```rust
struct SocketManager {
    next_id: u64,
    sockets: HashMap<u64, SocketWorker>,
    events: Arc<Mutex<VecDeque<SocketEvent>>>,
    capability: NetCapability,
}
```

Each worker owns a blocking `std::net::TcpStream`; after a TLS upgrade, a
`rustls::StreamOwned<ClientConnection, TcpStream>`. Commands arrive on a
channel:

- `Write(Vec<u8>)` / `ShutdownWrite`
- `UpgradeTls(TlsOptions)`
- `SetTimeout(Duration)` / `Close`

The worker loop does one blocking read (with a short timeout so commands and
shutdown are observable) and drains queued writes, pushing events:

- `Connected`
- `Data(Vec<u8>)` (base64 on the bridge)
- `End`
- `Error { code, message }`
- `Closed`
- `Timeout`

Writes are bounded per socket; once the queue exceeds a high-water mark the JS
`Socket` reports `false` from `write()` and waits for the worker to drain, or
the worker applies shorter timeouts so one producer cannot grow memory without
bound.

### 2. Host bridge and pump

New bridge methods on `globalThis.__korvid`:

| Bridge call | Purpose |
|---|---|
| `netConnect(host, port, optionsJson) -> id` | authorize against `[capabilities] net`, start a TCP worker (or TLS worker when `tls: true`) |
| `netListen(host, port, backlog) -> id` | authorize against `[capabilities] net`, start a listening worker; emits `listening { address, port }` with the bound address |
| `netServerClose(id)` | stop accepting and close a listening worker |
| `netWrite(id, base64) -> accepted` | enqueue bytes; `false` signals backpressure |
| `netEnd(id)` | half-close write side |
| `netDestroy(id, errorJson)` | cancel worker and release handles |
| `netSetTimeout(id, ms)` / `netRef` / `netUnref` | Node-shaped timeout/ref bookkeeping |
| `pollSocketEvents() -> JSON` | drain queued events for the current tick |

Events are delivered exactly like fetch settlements: a global
`__korvid_socket_event(id, eventJson)` installed by the prelude is called from
the pump. Workers that have events post them and wake the pump; the pump drains
`pollSocketEvents()` before render/effects and reschedules while any socket is
open. Headless runs drain the queue synchronously between renders, keeping
tests deterministic.

`HostState` keeps socket ids monotonic across realm reloads so a late event
from an old realm cannot be mistaken for a new socket; realm replacement
destroys every socket from the previous realm (same pattern as
`active_fetches` and `napi_env` cleanup).

### 3. Capability and TLS

- `netConnect` and `netListen` call the existing `host_allowed` check and
  refuse disabled capabilities, reusing the fetch error shape. Outbound uses
  `[capabilities] net`; listening uses `[capabilities] net_listen` when set,
  otherwise it inherits `net` (so existing configs keep working). This lets an
  app run a local server without outbound access (`net = false`,
  `net_listen = "127.0.0.1"`) or allow outbound while blocking binds
  (`net = true`, `net_listen = false`). The listen allowlist checks the bind
  host the same way it checks a connect host.
- TLS is rustls with a platform-independent root store (the same crate family
  as `fetch`) by default. The client accepts `ca` (PEM string, Buffer, array of
  PEM blocks, or `"system"` for the OS trust store loaded through
  `rustls-native-certs`); `tls.getCACertificates("system")` returns those
  certificates as PEM strings while the other store names report a clear
  error because the bundled roots are compiled-in trust anchors.
  SNI is the requested hostname unless
  `servername` is provided; `rejectUnauthorized: false` is per-connection and
  surfaces a warning path. Verification failures are `Error` events with a
  `code` (`DEPTH_ZERO_SELF_SIGNED_CERT`, `ERR_TLS_CERT_ALTNAME_INVALID`,
  `CERT_HAS_EXPIRED`, ...) so packages can branch.
- TLS servers (`https.createServer`) parse PEM `cert` and `key` options
  (PKCS#8, PKCS#1 or SEC1 private keys) and run the rustls server handshake on
  each accepted worker thread; the decrypted stream reuses the ordinary socket
  I/O loop. `ca` + `requestCert: true` enables mTLS client-certificate
  verification against the given CA, and accepted sockets report `authorized`
  after verification. `pfx` + `passphrase` (PKCS#12, legacy PBE-SHA1-3DES and
  RC2 bundles) supplies the server certificate chain and key instead of PEM
  `cert`/`key`; the p12 decoder runs in the host. TLS session resumption stays
  out of scope for now.

### 4. JS modules

#### `node:net`

`Socket extends Duplex` (reusing `node:stream`), with the subset `ws` needs and
idiomatic Node shapes:

- `net.connect(options[, callback])`, `net.createConnection`, `net.isIP`,
  `net.isIPv4`, `net.isIPv6`.
- `net.createServer([options][, connectionListener])` / `net.Server`:
  `listen(port[, host][, backlog][, callback])` (and options-object form),
  `address()`, `close([callback])` (emits `close` after the listener stops and
  active connections have closed), `listening`, `connection` with an accepted
  `Socket` (echo/read/write/destroy work through the same bridge), and
  `error`/`close` events. Unix domain socket paths are refused clearly.
- Socket events: `connect`, `data`, `end`, `close`, `error`, `timeout`,
  `drain`, `lookup` (synthetic), plus the worker `written` acknowledgement used
  internally for backpressure. `pfx` + `passphrase` (PKCS#12, Buffer or binary
  string) supplies the client identity and chain, replacing PEM `cert`/`key`;
  a wrong passphrase fails the integrity check before any socket opens.
- `setNoDelay`, `setKeepAlive`, `setTimeout`, `ref`/`unref`, `destroy`,
  `pause`/`resume`, `remoteAddress`/`remotePort`/`localPort`.
- `encoding` handling: `setEncoding`, string writes with utf8/base64/hex, and
  `Buffer` chunks by default.

#### `node:tls`

- `TLSSocket extends net.Socket`; `tls.connect(options[, callback])` requests a
TLS worker (or upgrades through the `UpgradeTls` command) and maps certificate
options (`servername`, `rejectUnauthorized`, and PEM `cert`/`key` client
identities are parsed and forwarded; unsupported options fail
with a clear error). Default port is 443.

#### `node:http` / `node:https`

HTTP/1.1 stays in JS because the module owns Node-compatible event shapes and
header parsing:

- `http.request(options[, callback])` / `http.get`: builds the request line and
  headers, calls `options.createConnection` (or `net.connect`/`tls.connect`),
  streams body chunks (`write()` sends the head on the first call and frames
  later chunks as HTTP/1.1 chunked unless `Content-Length` or
  `Transfer-Encoding` is supplied; `end()` writes the terminating chunk; write
  callbacks fire when the socket flushes), and emits
  `response`/`upgrade`/`error`/`timeout`. `flushHeaders()` sends the head before
  any body chunk and assumes a chunked body.
- `IncomingMessage extends Readable`: status code, status message, raw headers,
  lower-cased `headers`, `rawHeaders`, and body chunks; `socket` attached.
- `upgrade`: once a `101 Switching Protocols` response with no body is parsed,
  the remaining bytes (`head`) and the live `TLSSocket`/`Socket` are handed to
  the listener, and the request stops managing the socket — this is the exact
  path `ws` uses for the WebSocket handshake.
- `http.websocketMask` / `websocketUnmask`: optional pure-JS exports if the
  installed `ws` version destructures them; `ws` already falls back to its JS
  masker when they are absent.
- `https.request` is `http.request` with `https.Agent` defaults (port 443, TLS
  connect). Agents pool idle sockets when `keepAlive: true`; the default agent
  sends `Connection: close`, `agent: false` opens a fresh socket per request and
  a keep-alive request without `Connection` sends `Connection: keep-alive`.
- `http.createServer([options][, requestListener])` returns an `http.Server`
  wrapping `net.Server`: it parses request heads, lower-cases headers, streams
  `Content-Length`/chunked bodies into an `IncomingMessage`, emits `request`
  with a `ServerResponse` (`writeHead`, `setHeader`/`getHeader`/`hasHeader`/
  `removeHeader`, `write`, `end`, `headersSent`), and emits `upgrade(req,
  socket, head)` when an `Upgrade` header is present, leaving the socket live
  for `ws` handshakes. Responses use explicit `Content-Length` or HTTP/1.1 chunked
  encoding, and keep-alive connections are reused when the client allows it.
  The server enforces `headersTimeout` (60s default), `requestTimeout` (300s),
  `keepAliveTimeout` (5s) and `setTimeout` idle socket timeouts.
  `https.createServer({ cert, key, ca?, requestCert? }, ...)` returns an
  `https.Server` whose accepted sockets are TLS (`socket.encrypted === true`,
  `socket.authorized` after client-certificate verification); the rest of the
  HTTP server path is shared.

### 5. Event-loop integration

```mermaid
sequenceDiagram
    participant JS as ws (JS)
    participant HTTP as node:http (JS)
    participant NET as node:net (JS)
    participant BR as host bridge
    participant W as socket worker
    participant P as host pump

    JS->>HTTP: request(opts)
    HTTP->>NET: createConnection(opts)
    NET->>BR: netConnect(host, port, opts)
    BR->>W: spawn TcpStream worker
    P->>BR: pollSocketEvents()
    BR-->>P: Connected + Data(...)
    P->>JS: __korvid_socket_event(id, ...)
    JS->>NET: socket write(headers/body)
    NET->>BR: netWrite(id, base64)
    BR->>W: Write command
    P->>BR: pollSocketEvents()
    BR-->>P: Data(101 response + head)
    P->>JS: event
    JS->>HTTP: parse 101 -> upgrade(res, socket, head)
    HTTP->>JS: emit upgrade
```

- In GPUI, socket activity posts a wake-up to the existing pump; the pump
  drains events once per effect pass (and reschedules itself while sockets are
  active). If background wake-up needs a task, use the same
  `cx.background_executor().spawn(...)` + `cx.update(...)` pattern as fetch
  delivery, not JS-side polling.
- Headless tests drain events between `render()` calls; tests can use a small
  helper that loops until a condition or timeout.
- Workers never call into Slag directly; all JS execution happens on the UI
  thread when the pump calls `__korvid_socket_event`.

### 6. Reload, teardown and errors

- Dev reload/destroy closes every socket worker; closing a socket removes it
  from `HostState`, drops the worker handle and joins with a bounded timeout.
- Late events carry the socket id; after a socket is destroyed the prelude
  ignores them (same guard as pending fetches).
- Errors map to Node-like `Error` objects with `code` and `errno` fields for
  common cases (`ECONNREFUSED`, `ECONNRESET`, `ENOTFOUND`, `ETIMEDOUT`,
  `EPIPE`, TLS codes) plus the human-readable message.

## Files

| File | Role |
|---|---|
| `crates/korvid/src/sockets.rs` | worker manager, TCP/TLS workers, event queue |
| `crates/korvid/src/host.rs` | `net*` bridge functions, pump drain, reload teardown |
| `crates/korvid/src/node/net.js` | `Socket`, `Server`, `createConnection`, IP helpers |
| `crates/korvid/src/node/tls.js` | `TLSSocket`, `connect` |
| `crates/korvid/src/node/http.js` / `https.js` | request/response/upgrade client and http/https `createServer` |
| `crates/korvid/src/node/querystring.js` | done (pure JS; used by `ws` for auth URL decoding) |
| `crates/cli/src/{compile,lsp,packages,paths}.rs` | module registration and allow-lists |
| `docs/vscode-probe.md`, `docs/react.md`, `docs/cli.md`, `docs/bindings.md` | status and inventory updates |

## Testing

1. **Unit:** socket worker event ordering, write queue bounds, timeout,
   capability denial, cleanup on drop.
2. **Headless JS/Rust:** localhost echo server written in Rust test code;
   `node:net` connects, writes, receives `data`/`end`/`close`; TLS test with a
   fixture self-signed cert and `rejectUnauthorized: false`, plus one negative
   test that default verification refuses it.
3. **HTTP client:** local HTTP/1.1 server in Rust test code; `http.request`
   `response`, `get`, chunked/`Content-Length` bodies, streamed request bodies
   (chunked framing before `end()`, explicit `Content-Length` passthrough),
   `upgrade` returning 101 with trailing bytes; `https.request` over the TLS
   fixture.
4. **WS acceptance:** run `ws` client against a local Node or Rust echo server
   (optional dev tool), then add the in-repo acceptance once the package is
   installed in a fixture.
5. **Server phase:** `http.createServer` + `upgrade` echo test, capability
   gating for listen (done in headless tests; real `ws` server+client round-trip
   verified in the scratch probe; TLS `https.createServer` covered by an HTTPS
   GET + upgrade test).

## Suggested implementation order

1. `node:querystring` (done) — pure JS, no host surface.
2. `node:net` outbound socket: bridge/worker/pump + JS `Socket`, echo test.
3. `node:tls` over rustls, fixture certificate tests and default verification.
4. `node:http`/`node:https` client with `upgrade`; verify `ws` client compiles
   and completes a handshake against a local echo server.
5. `net.Server` + `http.createServer` with listen capability; verify `ws`
   server upgrade (done, sharing `[capabilities] net` until `net_listen` exists).
   `https.createServer` with PEM cert/key and TLS accept workers (done).
6. Hardening: timeouts/backpressure/cancellation, error codes, IPv6, reload
   stress, optional shared TLS config with `fetch`.

## Open questions

- **Listen capability name and grammar.** Implemented as `[capabilities]
  net_listen`, optional, accepting the same `true`/`false`/host-pattern forms
  as `net` and inheriting `net` when absent. A loopback-only default for
  unrestricted `net` could still be considered later; current tests use
  explicit `net_listen` values.
- **Worker model.** One thread per socket is simple and matches blocking TLS
  streams; if app workloads open hundreds of sockets, move to a single poller
  thread (mio/async) without changing the bridge contract.
- **TLS root store.** `webpki-roots` is deterministic across platforms; platform
  roots match Node/browser behaviour on corporate networks. Pick one for phase
  3 and revisit if proxy/corporate CA support is needed.
- **Shared transport.** Should `fetch` eventually move onto the same socket
  worker/TLS config, or stay on `ureq` (its redirect/capability handling is
  already tested)? Keep them separate until the socket stack is stable.
- **Timeout semantics.** Node zlib/socket timeouts are event-driven and do not
  cancel in-flight writes; define the exact mapping to worker read timeouts and
  JS timers.
