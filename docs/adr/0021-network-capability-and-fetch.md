# ADR 021 — Network capability and `fetch`

- Status: Accepted
- Date: 2026-12-28
- Related: [ADR 003](0003-async-open-window.md),
  [ADR 017](0017-compiled-slag-snapshots.md),
  [ADR 020](0020-capability-backed-storage.md);
  `docs/cli.md`, `docs/bindings.md`, `docs/react.md`

## Context

React-era app code expects `fetch` with `Headers`, `Request` and `Response`,
and uses `AbortSignal` for cancellation. The browser and Node API plan
deferred network access because it is the capability with the largest privacy
and security surface: a request can leak local data or contact any host. The
manifest already carries `fs` and `storage` capabilities in the snapshot, and
network access should follow the same pattern rather than silently enabling a
global.

Korvid has no browser origin model, no cookie jar and no web cache. Its apps
are trusted desktop applications, not a sandbox for untrusted code. Fetch is
inherently asynchronous: the HTTP exchange must run off the UI thread, while
Slag values, promises, jobs and re-renders remain on GPUI's UI thread (the
project invariant that there are no JS worker threads). The runtime also needs
a deterministic test seam: tests must not reach the real network.

GPUI 0.3 exposes an asynchronous `gpui_http_client::HttpClient` trait and an
`Application::with_http_client` hook, but its default is `NullHttpClient` and
it ships no production backend. Pulling a tokio-based client would add a
second runtime and the workspace avoids tokio for the web polyfills.

## Decision

- **The manifest carries a `net` capability.** `[capabilities] net` accepts
  `false`, `true`, a single host pattern, or an array of host patterns, with
  `false` as the default:

  ```toml
  [capabilities]
  net = false                              # default: fetch() rejects, no sockets
  net = true                               # any http:// or https:// destination
  net = "api.example.com"                  # one allowed host
  net = ["api.example.com", "*.example.com"]  # host allowlist
  ```

  Patterns match URL hostnames case-insensitively and ports are ignored. An
  exact pattern matches that host; a `*.example.com` pattern matches
  `example.com` and any subdomain of it. Patterns are validated at manifest
  load: entries must be non-empty, contain no scheme, path, query, fragment or
  whitespace, and `*` is allowed only as the leading `*.` label. An empty
  allowlist is rejected. IP literals match their exact textual form.

- **Disabled network is visible and rejects.** The prelude always defines
  `fetch`, `Headers`, `Request` and `Response` so `typeof fetch` feature
  detection behaves like a browser. When `net = false`, `fetch()` returns a
  rejected promise with a `TypeError` naming `[capabilities] net`; no transport
  is constructed and no socket is opened. A host outside the allowlist rejects
  the same way with the denied host and the capability setting in the message.

- **Only `http` and `https` are fetchable.** Other schemes (`file:`, `data:`,
  `blob:`, `javascript:`, ...) reject with a `TypeError`; `net` never becomes
  an alternate path to the filesystem (`fs` remains the only file capability).
  TLS certificate verification is always on and cannot be disabled from JS.

- **The capability is checked at request start and on every redirect hop.**
  Redirects are handled by Korvid, not by the transport: the transport
  performs one exchange with redirect following disabled, and the network
  layer inspects 3xx responses. The default `redirect: "follow"` follows at
  most 10 hops and re-checks the allowlist for each target, so an allowed host
  cannot redirect to a disallowed one. `redirect: "error"` rejects on a
  redirect; `redirect: "manual"` returns the raw 3xx response without following
  it. Method rewrites follow Fetch (`301`/`302` turn `POST` into `GET`; `303`
  turns any non-`HEAD` method into `GET`; `307`/`308` preserve method and
  body).

- **The JS surface is the fetch/app subset, implemented in the prelude.**
  - `Headers`: case-insensitive, multi-valued, constructable from an object,
    header pairs, or another `Headers`; `append`, `delete`, `get`, `has`,
    `set`, `forEach`, `entries`/`keys`/`values`, iteration and `getSetCookie()`.
  - `Request`: `url`, `method`, `headers`, `body`, `redirect`, `signal`,
    `bodyUsed`, `clone()`. The supported `RequestInit` members are `method`,
    `headers`, `body`, `signal` and `redirect`; other standard members
    (`mode`, `credentials`, `cache`, `integrity`, `keepalive`, `referrer`,
    `referrerPolicy`, `window`) are accepted as no-ops because there is no
    origin, cookie jar, HTTP cache or referrer model. `GET`/`HEAD` reject a
    body.
  - `Request` bodies: string (UTF-8), `URLSearchParams`,
    `ArrayBuffer`/`ArrayBufferView`; `Blob`, `FormData` and
    `ReadableStream` are deferred and rejected with a named error. Default
    `Content-Type` is `text/plain;charset=UTF-8` for strings and
    `application/x-www-form-urlencoded;charset=UTF-8` for `URLSearchParams`
    unless a header was supplied.
  - `Response`: `status`, `statusText`, `ok`, `url`, `redirected`, `type`
    (`"basic"`), `headers`, `bodyUsed`, `text()`, `json()`, `arrayBuffer()`,
    `bytes()`, `clone()`. Bodies are buffered; `body` is `null` and streaming
    (`ReadableStream`, `resp.body`) is deferred. Reading consumes the body;
    `clone()` is allowed only before consumption. `json()` decodes UTF-8 and
    parses with `JSON.parse`.
  - **`fetch(input, init?)`** accepts an absolute URL string, `URL` or
    `Request` (there is no document base URL). HTTP error statuses resolve
    normally with `ok = false`; transport, TLS, scheme and capability failures
    reject with a `TypeError`; abort rejects with an `Error` named
    `"AbortError"` (the existing prelude abort helper).
  - **Abort works through the existing `AbortSignal`.** An already-aborted
    signal rejects without starting a request; aborting in flight rejects the
    promise promptly (`AbortSignal.timeout` works) and asks the host to cancel
    the request. The host may finish an in-flight blocking exchange in the
    background and discard its result.

- **One pure-JS module implements the web types; the bridge carries requests
  and completions.** The prelude encodes a normalized request as JSON
  (`method`, `url`, `headers` as `[name, value]` pairs, `body` base64,
  `redirect`) through `fetchStart(requestJson)`, which validates arguments and
  capability synchronously and returns a numeric request id. `fetchAbort(id)`
  marks a request abandoned. The host settles a request on the UI thread
  through `__korvid_fetch_settle(id, resultJson)` with status, status text,
  final URL, redirect flag, response headers and base64 body; failures carry a
  kind and message. The prelude resolves or rejects the promise and builds the
  `Response`. Header names/values and URL shape are validated natively and
  rejected with a `TypeError` before any transport work.
- **Transport runs off the UI thread; JS never does.** `fetchStart` queues the
  request in host state; `process_effects_app`/`process_effects_headless`
  dispatches it to a transport on a background worker, and the completion is
  delivered back on the UI thread where Slag jobs and window notifications are
  pumped. Only Rust transport work and body base64/JSON preparation happen off
  the UI thread; the Slag context is never touched from a worker.
- **The default transport is `ureq` behind a small blocking trait.** Korvid
  defines an internal single-exchange transport boundary (request method, URL,
  headers and body bytes in; status, status text, headers, body bytes and
  final URL out). The production implementation uses `ureq` 3 with rustls
  (gzip decoding enabled), runs on a background worker, and is constructed
  lazily only when the capability is enabled. Redirects are disabled in the
  transport so the network layer owns hop and capability checks. Request and
  response bodies are capped at 64 MiB in memory; larger bodies reject with a
  clear error (streaming is deferred). The transport uses a 30 s connect
  timeout and a 60 s read-idle timeout, with no total deadline; cancellation is
  by `AbortSignal` as described above. No proxy configuration is applied in
  v1; direct connections are the predictable default.

- **`HostBuilder` provides the transport seam.** `HostBuilder` gains a method
  to supply a transport (used by headless tests with canned responses and by
  host plugins that need a custom client). Tests never use the real network:
  the fake transport records requests and returns scripted responses,
  redirects, failures and bodies. `Headless` pumps pending fetch completions in
  its settle loop so a fake transport can complete deterministically.

- **No browser security model is emulated.** There is no origin, CORS or
  preflight, no `Origin`/`Referer` policy, no cookie jar, no automatic
  credentials, no HTTP cache and no `storage`/window event. Requests are
  explicit headers and bodies; `Set-Cookie` is only visible as a response
  header (and via `getSetCookie()`) and is not persisted. The capability is a
  destination policy for a trusted desktop app, not a sandbox against native
  code or the host.

- **The policy travels with snapshots and disk runs.** The CLI writes
  `capabilities.net` in the snapshot manifest (`false`, `true`, or a JSON array
  of patterns); the runtime decoder accepts boolean, string and array forms
  and treats a missing field in older payloads as disabled. `DiskConfig`
  carries `net`; `Bundle` carries a resolved `NetCapability` (`Disabled`,
  `Unrestricted` or `AllowList`) defaulting to disabled for hand-built
  bundles. Build-time module evaluation stays host-free (ADR 017): installing
  `fetch` performs no host calls, and calling it at module top level hits the
  compile stub's "not available while modules evaluate at build time" error;
  apps move fetch into `main`, components, effects or event handlers.

- **Development reload abandons outstanding requests.** A realm swap clears
  the pending request table on the JS side and marks in-flight native requests
  abandoned; late completions for old ids are dropped. The new realm starts
  with no pending fetches, and no worker thread touches the new Slag context.

## Consequences

- Apps and libraries that only read from a known API host work with
  `net = "api.example.com"`; broad apps opt into `net = true`. Existing
  projects default to no network and no sockets.
- Requests are buffered in memory (both directions, 64 MiB cap) and cross the
  bridge as base64 JSON, so this is appropriate for JSON and modest binary
  payloads, not large downloads or uploads. Streaming, progress events and
  multipart uploads are future work.
- There are no cookies, CORS, cache or proxy behavior to rely on; apps that
  need authentication add headers explicitly. Platform certificate stores are
  the transport's concern; the initial rustls configuration uses its bundled
  roots, and OS trust-store/proxy support can be a later transport change.
- Each in-flight request occupies a background worker; abort rejects the JS
  promise immediately but cannot interrupt a blocking exchange already in
  progress in v1. The result is discarded when it arrives.
- The prelude grows the fetch types and bridge plumbing, increasing every
  compiled snapshot slightly; snapshot purity, the contract/API version and the
  manifest schema stay compatible through additive fields.
- Tests cover manifest parsing/validation, CLI snapshot encode/decode and
  round-trip, disk-config mapping, prelude `Headers`/`Request`/`Response`/abort
  semantics, fake-transport headless fetch for capability denial, allowlist
  matching, redirects re-checked, headers/body round-trips and failure paths,
  and reload abandonment. No test performs real network I/O.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Enable network by default | Requests leak data and contact hosts without consent; the capability must be explicit like storage |
| Use GPUI's `HttpClient` trait with a tokio/reqwest backend | GPUI ships no production backend, and reqwest/tokio adds a second runtime and binary weight; a small blocking transport on a worker is enough for buffered fetch |
| Follow redirects inside the transport | The transport would need the capability and allowlist; keeping one-exchange transport and doing redirects in Korvid makes every hop checkable and the transport easy to fake |
| Support all URL schemes via `net` | `file:` would duplicate `fs` and bypass its capability; `data:`/`blob:` can be pure-JS features later, not network access |
| Model origins, CORS and cookies | There is no web origin or document; emulating CORS/cookies would add complexity and false expectations. Explicit headers and bodies fit desktop apps |
| Streaming `ReadableStream` response bodies in v1 | The prelude has no streams runtime yet, and buffered bodies cover the JSON/app use cases; a size cap protects memory until streaming is designed |
| Expose a synchronous native HTTP call | Blocks the UI thread and cannot support abort or progress; fetch is promise-based and transport belongs off-thread |
| Put fetch calls in a separate `korvid/net` module | App code and libraries expect the browser global `fetch`, `Headers`, `Request` and `Response`; feature-detection mirrors storage |
