# ADR 032 — Process and worker model with IPC

- Status: Accepted; all phases landed (worker threads, child processes, fork
  IPC, sync/kill/lifecycle, Windows job objects and named-pipe IPC,
  `SharedArrayBuffer` sharing across worker realms, explicit `sendHandle`
  rejection)
- Date: 2026-12-31
- Related: ADR 015 (host plugins), ADR 016 (disk execution and live reload),
  ADR 019 (state-preserving reload), ADR 021 (network capability), ADR 023
  (two runner roles), ADR 027 (native npm packages), ADR 030 (DOM/CSS layer),
  `docs/node-sockets.md`, `docs/vscode-probe.md`

## Summary

Korvid runs one Slag JavaScript realm on the GPUI UI thread. Calls that would
block (fetch, sockets, file reads) already move work to Rust worker threads and
settle results back through the host pump, but JavaScript itself has no way to
run off the UI thread, and there is no `child_process`, `worker_threads`,
`MessageChannel` or process IPC. Those are the largest remaining blockers in
the VS Code probe: an extension host needs a process boundary, language
services and tasks must not block the frame, and extensions import
`child_process`/`worker_threads` directly.

This ADR defines two execution mechanisms and one shared message transport:

1. **Child processes** — `node:child_process` (`spawn`, `execFile`, `fork`,
   sync variants later) backed by `std::process::Command`, with pipe-backed
   stdio streams and a dedicated framed IPC channel for `fork`.
2. **Worker threads** — `node:worker_threads` (`Worker`, `MessageChannel`,
   `MessagePort`) backed by an OS thread running a fresh Slag realm with its
   own `HostState` and the built-in Node bridge, but no GPUI windows.
3. **Messaging** — `MessageChannel`/`MessagePort`/`postMessage` and
   `process.send` use one courier over Rust channels or OS pipes. Messages are
   copied, length-prefixed frames; transferables and `SharedArrayBuffer` were
   out of the first iteration. `SharedArrayBuffer` now shares memory across
   worker realms in the same process (attachments ride with the message); fork
   IPC and `v8.serialize` still reject it, and `sendHandle` is an explicit
   `ERR_INVALID_HANDLE_TYPE` error.

Processes and workers are realm-scoped resources like sockets: dev reload and
app shutdown terminate them, `unref()` lets the app exit without them, and
`[capabilities] process` gates spawning (worker threads share the current
process's privileges and are not gated separately).

## Context

Relevant seams in the current tree:

- `crates/korvid/src/host.rs`: one `Shared` (engine `Rc<RefCell<JsContext>>` +
  `Rc<RefCell<HostState>>`) per realm. `HostState` owns windows, dirty marks,
  fetch jobs, sockets, storage, N-API env and capabilities. Everything is
  single-threaded and non-`Send`; JS is entered from the GPUI thread (or the
  headless driver).
- `crates/korvid/src/host.rs::schedule_pump_app` / `process_effects_app` /
  `process_effects_headless`: the pump that drains socket events, fetches,
  timers and JS jobs. `has_pending_effects()` and `next_pump_delay()` decide
  when the host is idle.
- `crates/korvid/src/node/*.js`: built-in Node modules (`stream`, `net`,
  `tls`, `http`, `https`, `fs`, `zlib`, `crypto`, `events`, ...), registered
  by `NODE_MODULE_SOURCES`; synchronous host calls go through
  `globalThis.__korvid` and asynchronous work reports back via
  `__korvid_socket_event`/`__korvid_fetch_settle`.
- `crates/korvid/src/headless.rs` / `testing.rs`: a complete host bridge
  without GPUI windows; useful as the model for a worker realm.
- `crates/korvid/src/sockets.rs`: worker threads own blocking I/O, push
  events into an `Arc<Mutex<VecDeque<SocketEvent>>>`, and the host pump drains
  them into JS. `SocketManager` is cloneable, cleanup runs when the last
  reference drops, and accepted sockets reuse ordinary workers.
- `crates/korvid/src/disk.rs`, `snapshot.rs`, `runner.rs`, `crates/cli/src/manifest.rs`:
  the capability policy (`net`, `net_listen`, `fs`, `storage`) is resolved
  from `korvid.toml` into snapshots and `Bundle`, then into `HostState`.
- `crates/korvid/src/runner.rs` / `crates/runner`: the packaged app runs a
  compiled Slag snapshot from its own executable; `crates/korvid/src/dev.rs`
  runs the same host in process from disk. `fork()` must work in both.

Current gaps:

- **No JS concurrency.** Long JS work runs on the UI thread and freezes
  frames; a language service or extension cannot run in the background.
- **No process boundary.** `child_process` does not exist; `process` exposes
  `argv`/`cwd`/`platform`/`env` but not `pid`/`ppid`/exit signals or
  `process.send`.
- **No IPC.** `MessageChannel`/`MessagePort` and nested structured messages
  are absent; `postMessage` has no receiver.
- **No lifecycle for side work.** Sockets and fetches have a registry and
  pump integration; processes and workers need the same treatment, including
  reload teardown and app-exit semantics.

## Decision

### 1. Two execution mechanisms, one message model

```mermaid
flowchart LR
    subgraph UI["Main process / GPUI UI thread"]
        JS["Slag realm<br/>HostState + pump"]
        CP["node:child_process"]
        WT["node:worker_threads"]
        BR["globalThis.__korvid bridge<br/>processSpawn/processWrite/...<br/>workerSpawn/message ports"]
        JS --> CP --> BR
        JS --> WT --> BR
    end

    subgraph Native["Rust host"]
        PM["ProcessManager<br/>pipes + IPC + lifecycle"]
        WM["WorkerManager<br/>threads + channels"]
        BR --> PM
        BR --> WM
    end

    subgraph Children["OS processes"]
        CH1["Korvid fork child<br/>(same executable, own realm, IPC pipe)"]
        CH2["External command<br/>(git, node, language server)"]
    end

    subgraph Workers["Worker threads"]
        WR["Slag realm on a worker thread<br/>Node bridge, no windows"]
    end

    PM --> CH1
    PM --> CH2
    WM --> WR
    CH1 -.->|"framed IPC / stdio"| PM
    CH2 -.->|"stdio pipes"| PM
    WR -.->|"Arc<Mutex<VecDeque>> events"| WM
```

**Processes** are real OS processes. `spawn`/`execFile` can run any command
allowed by the capability. `fork(modulePath, args, options)` launches the
current Korvid executable (or `options.execPath`) with an internal fork flag
and an IPC channel; the child boots the same bundle/snapshot, resolves
`modulePath` as a module and runs it with Node-shaped `process` globals. For
an external Node executable, a later adapter can set the `NODE_CHANNEL_FD`-like
contract; the first iteration targets Korvid children.

**Workers** are OS threads inside the current process. Each worker owns a
fresh Slag realm (its own `JsContext`, `HostState` subset, bridge and job
queue) created and consumed entirely on the worker thread. It has the
built-in Node/web bridge but no GPUI window APIs; `primaryPort` messages
arrive through the worker's own event queue. Workers get a fixed 8 MiB stack
(same guard style as the interpreter tests) and share no JS heap or module
cache with the main realm.

**Why two mechanisms:** `worker_threads` fits background services and
in-process language work with cheap startup and no OS IPC; child processes
give crash/blocking isolation and the `child_process.fork` contract VS Code
extensions expect. Both use the same message-port and pump plumbing, so the
JS surface stays close to Node.

### 2. Message transport and event pump

All cross-realm traffic is asynchronous and copy-based:

- Rust side holds queues (`Arc<Mutex<VecDeque<HostMessage>>>`) plus wake
  notifications, matching the socket worker pattern. Main-realm events are
  drained by `process_effects_app`/`process_effects_headless`; worker-realm
  events are drained by the worker's own loop (see below).
- Frames are length-prefixed (`u32` little-endian length + payload) so the
  same codec works for pipes, channels and tests. Payloads are the JSON
  structured-clone subset the prelude already uses for host values, extended
  with buffers as base64 in v1. `Map`/`Set`/typed arrays/`Error` serialization
  is added in phase 4; transferables and `SharedArrayBuffer` are rejected with
  `DataCloneError` until Slag exposes transfer-safe memory. (Implemented:
  transferables are supported; `SharedArrayBuffer` shares memory across worker
  realms of the same process and is still rejected for fork IPC and
  `v8.serialize`.)
- `MessagePort` is a pair of endpoints. `postMessage(value)` enqueues to the
  peer; `onmessage`/`on('message')`, `start()`, `close()`, `ref()`/`unref()`
  follow Node/WHATWG semantics. A port pair can be sent through another port
  (port transfer) by moving the endpoint id; values are copied.
- `process.send(message[, sendHandle][, options][, callback])` and
  `process.on('message')` in a fork child use the same courier over the IPC
  pipe. `child.send(message)` on the parent side is the peer endpoint.
- Each child/worker has a `ref` counter mirroring Node: an unreferenced child
  or worker does not keep the host alive. The host pump includes processes and
  workers in `has_pending_effects()` while any endpoint is referenced or has
  queued events.

`MessageChannel`/`Worker` are also usable from a worker (nested workers). The
worker's own `HostState` owns its children/workers/sub-ports; its pump is the
worker loop, so no JS ever runs on another thread.

### 3. Worker realm lifecycle

A worker thread runs the following loop:

```mermaid
stateDiagram-v2
    [*] --> Boot: workerSpawn(id, script, workerData)
    Boot --> Evaluate: create JsContext + prelude + bridge<br/>(no window APIs)
    Evaluate --> Running: evaluate entry module
    Running --> Running: drain incoming messages / run jobs + timers
    Running --> Running: execute host calls (fs/net/timers/...)
    Running --> Closing: worker.terminate() / process exit / reload
    Closing --> Exited: close ports, destroy N-API env, drop realm
    Running --> Exited: entry returns and no referenced ports remain
```

- The worker builds a stock host bridge (`HostBuilder::new()` defaults plus
  built-in `node:*`/web modules). Host-plugin `register_fn`/`register_module`
  callbacks are not `Send` in the current API, so worker realms in v1 get the
  stock bridge only; a `ThreadSafeHostBuilder` is a follow-up for plugins that
  want worker-visible modules. Main-thread-only APIs (`app`, windows, kit
  focus/input) are absent from worker globals.
- `workerData` and `parentPort` are injected before the worker module is
  evaluated. The entry can be an absolute module path in the bundle/disk
  graph or a data URL/`eval` string (evaluated in the worker realm, same
  privilege rules); unsupported forms throw clearly. `eval`/data-URL sources
  can import built-in and host modules; relative project imports resolve
  against the bundle in source builds.
- Errors thrown by the entry emit `error` on the parent `Worker` and cause
  `exit` with code 1; uncaught errors in worker timers/jobs follow the same
  path. `stdout`/`stderr` options either forward to the parent streams or are
  ignored; worker console goes through the host callbacks on the worker
  thread and is forwarded as log events.
- Worker realms get their own N-API env pointer (`HostState.napi_env`) so
  native addons load and are destroyed per worker; `worker.terminate()`
  stops the loop at the next safe point, destroys the env and joins with a
  bounded timeout.

### 4. Child process lifecycle and stdio

`std::process::Command` spawns with:

- `stdio`: `pipe` (default), `inherit` or `ignore` per stream, plus numeric
  fd handling later. Pipes are owned by worker threads:
  - stdout/stderr reader threads push `Data`/`End` events to the host queue
    (same shape as socket events), with bounded buffering and backpressure to
    JS `Readable`.
  - stdin writes go through a command channel to a writer thread; `net`-style
    `written` acknowledgements let `Writable` backpressure the child.
- `child.on('exit', (code, signal) => ...)` fires when the child terminates;
  `close` fires after all stdio streams have ended (Node semantics).
  On Windows there are no POSIX signals: `kill(signal)` terminates the
  process; the exit event reports `code`/`null` signal as the platform allows.
- `kill(signal)` sends the platform signal (SIGTERM/SIGKILL on Unix) or
  terminates on Windows. A child registry in `HostState` mirrors sockets:
  spawning reserves an id, a watcher thread waits for exit, events carry the
  id, and `take_events_json` removes finished entries. `detached: true`
  children are still tracked for stdio but are not terminated on app exit.
- `exec`/`execFile` are JS wrappers over `spawn` (`exec` adds the platform
  shell); `execFileSync`/`spawnSync` run the process on the calling thread in
  a worker or child realm, and on the main realm are documented as blocking
  (a guard can refuse them in the main realm unless an opt-in is added).
- `fork` creates a dedicated IPC pipe pair. On Unix the child gets an
  inherited pipe fd; on Windows the host creates a named pipe and passes its
  name/handle to the child through an internal environment variable. The
  internal bootstrap flag (`KORVID_FORK_ENTRY`, `KORVID_IPC_CHANNEL`) is
  consumed by the packaged runner and the dev host before normal entry
  selection, loads the same bundle/snapshot (disk config is forwarded in dev),
  resolves `modulePath` inside the project graph, and exposes `process.send`,
  `process.channel`, and `process.argv` like Node. Modules not present in the
  bundle fail with a clear `MODULE_NOT_FOUND` diagnostic before spawn.
- Mixed `stdio: 'inherit'` lets interactive tools (PTYs are out of scope here)
  use the app's console; inherited handles are not captured.

```mermaid
sequenceDiagram
    participant JS as child_process.fork (JS)
    participant BR as bridge
    participant PM as ProcessManager
    participant C as fork child executable
    participant P as host pump

    JS->>BR: processFork(module, args, optionsJson)
    BR->>PM: spawn executable + IPC pipe + env
    PM->>C: Command::spawn
    C->>C: boot realm, load modulePath, inject process.send
    C->>PM: ready(frame)
    P->>BR: poll process events
    BR-->>JS: child 'spawn'/'message' events
    JS->>BR: child.send(value)
    BR->>PM: write framed JSON to pipe
    PM->>C: IPC pipe read
    C-->>JS: process.on('message') via child events
```

### 5. `process` globals and environment

Additions to the prelude's `process` object:

- `process.pid`, `process.ppid`, `process.argv0`, `process.execPath`
  (current executable path), `process.execArgv`.
- `process.send`, `process.disconnect`, `process.connected`, `process.channel`
  inside fork children; `process.on('message')`/`'disconnect'`.
- `process.exit([code])`: closes child/worker registries owned by the realm;
  in the main realm it requests app quit after flushing the event queue.
  `process.exitCode` is honored when the realm finishes.
- `process.kill(pid, signal)` for own children (and the current process where
  supported), gated by the process capability.
- `process.stdout`/`process.stderr`: writable streams over the host console
  (already emulated for `console`); `process.stdin` remains a later stream
  binding. Existing `processEnv`/`cwd`/`platform`/`arch`/`version` shapes stay.
- `process.chdir(directory)`: gated by the fs capability (disabled fs throws
  `EPERM`, a rooted fs refuses directories outside its root with `EACCES`); the
  change is process-wide, matching Node.
- Signals/exit hooks (`process.on('exit')`, `SIGINT`/`SIGTERM`) are recorded
  and run by the realm teardown path; the exact Unix signal forwarding model
  is a follow-up.

### 6. Capability model

Add an optional `[capabilities] process` setting beside `net` and
`net_listen`:

- `process = false` (default): `child_process.spawn`/`exec`/`execFile`/`fork`
  and `process.kill` throw a capability error; no process is started. Existing
  apps keep their current behavior.
- `process = true`: any command may be spawned.
- `process = "git"` or `process = ["git", "node"]`: only matching executable
  names (the basename of the resolved command, with the same pattern grammar
  as `net` allowlists) may be spawned; `shell: true`/`exec` check the shell
  command and document that allowlists cannot constrain shell bodies.
- `worker_threads` is not gated by `process`: a worker runs in the same
  process with the same realm capabilities, so it grants no new privilege
  beyond CPU/time. If an embedder needs to forbid it, that is a separate
  future capability.
- Spawn defaults do not inherit capability checks: a spawned external process
  is outside Korvid's capability model (it is an OS process under the user's
  account). The docs state this plainly; allowlists are a guardrail, not a
  sandbox.

Plumbing follows the existing capability pattern: `manifest.rs` →
`disk.rs` and `cli/snapshot.rs` → `runner.rs`/`korvid/snapshot.rs` →
`HostState`, with `process` serialized in snapshot manifests (default
`false`, skipped when omitted for backwards compatibility with existing
payloads).

### 7. Packaging, dev reload and teardown

- No second runtime is required. `fork` reuses the current executable:
  packaged builds append the snapshot to the runner, and the fork bootstrap
  selects the module from that snapshot; dev runs use the CLI/host process
  with `KORVID_DISK_CONFIG` forwarded so the child reads the project from
  disk. A fork child's own `KORVID_FORK_ENTRY` overrides the normal entry.
- `HostState` owns `ProcessManager` and `WorkerManager` alongside sockets.
  Dev reload/destroy (ADR 019) tears them down with the old realm: workers are
  terminated and joined, non-detached children receive terminate (SIGTERM then
  kill after a short grace period), IPC ports close, and late events are
  dropped by id just like late socket events.
- App quit waits for referenced children/workers to exit only while the event
  queue still has events; `unref()`ed handles never block exit. Windows child
  trees use job objects: a `tree` kill and realm teardown terminate the job, so
  descendants die with the child.

### 8. JS module and host surface

| Surface | First slice | Later |
|---|---|---|
| `node:worker_threads` | `Worker`, `parentPort`, `workerData`, `postMessage`/`on('message')`, `terminate`, `ref`/`unref`, `exit`/`error`/`message` events, `MessageChannel`, `MessagePort`, `isMainThread` | nested workers, `receiveMessageOnPort`, `eval`/`data:` entries, worker `resourceLimits`, `SharedArrayBuffer` sharing |
| `node:child_process` | `spawn`, `execFile`, `fork`, `exec`, `ChildProcess` streams/events, `kill` | `spawnSync`/`execFileSync`/`execSync`, `send` handles (`ERR_INVALID_HANDLE_TYPE`), shell quoting helpers, detached/process groups |
| `process` | `pid`/`ppid`/`argv0`/`execPath`, `send`/`disconnect`/`connected`, `exit`/`exitCode`, `kill`, `stdin` stream | `process.env` inheritance policy |
| bridge | `processSpawn`/`processWrite`/`processEnd`/`processKill`/`processSend`/`pollProcessEvents`, `workerSpawn`/`workerSend`/`workerTerminate`/`pollWorkerEvents`, `portCreate`/`portPost`/`portClose`, `sharedBufferRewrap` | handle passing, transferables |
| capabilities | `[capabilities] process` | worker limits, shell allowlist semantics refinement |

## Alternatives considered

1. **One cooperative Slag realm with a JS scheduler.** No isolation, a CPU
   loop still blocks GPUI, and an extension crash takes down the UI. Rejected.
2. **Embed Node/Bun/Deno as the worker runtime.** Gives full Node semantics
   immediately but ships and maintains a second JS engine, duplicates native
   addon packaging and abandons Slag's snapshot/bridge model. Rejected for
   the same reasons the browser path rejects WebView-first (ADR 030).
3. **Web Workers only inside the DOM layer.** Does not cover Node extension
   hosts, `child_process.fork`, or language services outside a window.
   Rejected as insufficient.
4. **IPC only over stdin/stdout framing.** Simple and cross-platform, but
   collides with inherited or pipe-captured stdout/stderr and cannot support
   Node's channel semantics. Rejected; use a dedicated IPC pipe, with stdio
   kept as ordinary streams.
5. **Loopback TCP as the IPC transport.** Works everywhere without OS pipe
   primitives, but opens a local port, needs authentication, and leaks
   endpoints to the network stack. Kept only as a fallback if Windows named
   pipes prove too costly (Unix builds use a Unix domain socket); the design
   assumes a small OS-pipe abstraction.
6. **A single shared worker realm pool rather than isolated workers.** Saves
   memory but aliases globals and module state between extensions. Rejected:
   Node workers are isolated realms by contract.

## Risks and open questions

- **Slag per-thread realms.** The worker design requires creating and running
  a `JsContext` on a non-main OS thread with an 8 MiB guard. This must be
  verified against the pinned Slag engine (allocator/GC and panic behavior
  on worker threads) before phase 1 lands; Slag's existing thread tests and
  the stack guard are the starting point.
- **Snapshot sharing.** A compiled build's `program` snapshot is restored per
  realm; whether Slag can share the compiled program/bytecode across worker
  realms to reduce memory is unknown and should be measured. If not, each
  worker pays its own restore cost; dev/disk realms share source bytes.
- **Host plugins in workers.** `HostBuilder` closures are not `Send`; worker
  realms initially expose only the stock bridge. A `ThreadSafeHostBuilder`
  (registered functions/modules callable from workers) is needed for a plugin
  that wants worker extensions, and is a follow-up decision.
- **Structured clone coverage.** The first version copies JSON-compatible
  values plus buffers as base64. `Map`/`Set`/typed arrays/`DataView`/`Error`
  (with `cause`) and transferable `ArrayBuffer`s are covered; `ArrayBuffer`
  transfer detaches the sender through `ArrayBuffer.prototype.transfer` while
  the bytes cross as base64, and `structuredClone` supports the same transfer
  list. Cycles and shared references are preserved. `SharedArrayBuffer` shares
  memory across worker realms of the same process (the message carries the
  sender's block out-of-band and the receiver gets a new JS SAB over the same
  storage; `structuredClone` shares memory too). Fork IPC (`child.send` /
  `process.send`) and `v8.serialize` still reject `SharedArrayBuffer` with
  `DataCloneError`, because those frames are JSON over an OS pipe and
  cross-process shared memory is out of scope. `sendHandle` (passing
  `net.Socket`/`net.Server` handles) is an explicit error:
  `ERR_INVALID_HANDLE_TYPE`.
- **Windows process and IPC primitives.** Named pipes, handle inheritance and
  process-tree termination live in `crates/korvid/src/win32.rs` (an audited
  FFI module). Job objects terminate a child's whole tree (realm teardown,
  `kill` with `tree`, `spawnSync` timeout), and `spawnSync`/`execFileSync`
  job-object tests assert that a shell-forked descendant dies too. Console
  signal behavior (Ctrl-C) still needs explicit tests. POSIX `signals` map to
  `TerminateProcess` on Windows with documented differences.
- **Fork compatibility with external Node.** `fork(..., { execPath: node })`
  or spawning an external Node script that expects `NODE_CHANNEL_FD` is not
  covered by the first iteration. VS Code extensions that fork Korvid modules
  are; evaluating whether an external Node adapter is worth it is open.
- **Sync APIs and the UI thread.** `spawnSync`/`execFileSync` block the
  calling realm; on the main realm this freezes GPUI. The guard/opt-in policy
  needs a decision after seeing real package usage.
- **Memory and message backpressure.** Copying large messages between realms
  can pressure memory; queues need high-water marks and `postMessage` should
  eventually return/log backpressure or reject oversized payloads.
- **Capability limits.** `process` allowlists cannot constrain a shell body
  or a binary that spawns children; the model is a guardrail, not a sandbox.
  Environment inheritance, `cwd`, and N-API addons in forked children need
  the same documentation as the existing `fs`/`net` capabilities.

## Suggested implementation order

1. **Worker threads core (phase 1):** Slag worker-thread verification,
   `WorkerManager`/`WorkerRuntime` with a stock bridge, `MessageChannel`,
   `parentPort`, `workerData`, `terminate`, `ref`/`unref`; headless tests
   (echo message, error/exit, terminate, reload teardown).
2. **Process spawn and stdio (phase 2):** `ProcessManager`, `node:child_process`
   `spawn`/`execFile`/`exec`, pipe stdio with backpressure, `exit`/`close`,
   `kill`; `[capabilities] process` from manifest through snapshots and
   headless tests with a small cross-platform helper command.
3. **Fork and IPC (phase 3):** OS IPC pipe abstraction (Unix fd + Windows
   named pipe), fork bootstrap in packaged and dev hosts, `process.send`/
   `child.send`/`channel`/`disconnect`, `process.pid`/`execPath` additions;
   fork a worker module in a test bundle.
4. **Sync APIs and lifecycle hardening (phase 4):** `spawnSync`/`execFileSync`
   policy, process-tree termination, signal/exit hooks, reload and quit
   teardown stress tests, Windows job objects.
5. **Structured clone and nested workers (phase 5):** richer clone values,
   nested workers, port transfers, bounded queues; build a minimal
   extension-host-style worker/service proof against a real VS Code package
   import set.

## Implementation status

Phase 1 (worker threads core) has landed: `crates/korvid/src/workers.rs` owns a
process-wide port hub and per-realm worker registries, each worker thread
builds a fresh Slag realm with the stock bridge and an 8 MiB stack, and
`node:worker_threads` provides `Worker`, `MessageChannel`/`MessagePort`,
`parentPort`, `workerData`, `isMainThread`, `terminate`, `ref`/`unref`,
`receiveMessageOnPort` and the `message`/`error`/`exit`/`online` events.
Worker entries may be bundle modules, `data:` URLs or `eval: true` inline
sources (compiled builds compile the inline source into the restored realm),
and `resourceLimits.stackSizeMb` sizes the worker thread stack while
`resourceLimits.maxOldGenerationSizeMb` sets Slag's max-old-space heap ceiling
and `resourceLimits.maxYoungGenerationSizeMb` the young-generation byte ceiling
(`codeRangeSizeMb` is accepted but not enforced). Messages use a JSON clone subset
(primitives, arrays, plain objects, Date/RegExp/Error with `cause`, Map/Set,
`DataView` and binary views as base64, with shared references and cycles
preserved through reference tags; `SharedArrayBuffer` shares memory across
worker realms: the encoder tags a SAB as `["S", i]` and passes the attachment
objects to the bridge as extra positional arguments, the host reads them with
`slag::buffer_info` (requiring `is_shared`) and the receiving realm rewraps the
`SharedBuffer` block as a new JS `SharedArrayBuffer` through
`Context::shared_array_buffer_from_shared`; typed-array/`DataView` views over
a SAB cross by constructor, offset and length so `view.buffer === sab` within a
message; fork IPC and `v8.serialize` still reject SAB with `DataCloneError`);
ports and `ArrayBuffer`s can be transferred (ports move
their endpoint id; transferring a buffer copies its bytes into the frame and
detaches the sender's buffer through `ArrayBuffer.prototype.transfer`, and
detached buffers are rejected with `DataCloneError`). Dev reload drops the old
realm's workers and closes their ports. Worker ids are process-global so nested
workers relay messages through their parent, and workers also run from compiled
snapshots (the restored `node:worker_threads` live bindings refresh for the
worker realm).

Phase 2 (child processes and stdio) has landed: `crates/korvid/src/process.rs`
owns the `ProcessManager`, per-child stdin writer/stdout/stderr reader/watcher
threads and a realm-scoped registry torn down with the realm (non-detached
children receive `Kill`). `node:child_process` provides `spawn`, `execFile`,
`exec`, `ChildProcess` stdio streams with `written` acknowledgements,
`exit`/`close`/`error` events, `kill`, `ref`/`unref`, and `[capabilities]
process` (default `false`, true/false/executable-basename patterns) flows from
manifest to disk config, snapshot manifest and `Bundle`/`HostState`. Async
`exec`/`execFile` honor `maxBuffer`, `timeout`, `killSignal`, `encoding` and an
`AbortSignal` (a timeout, `maxBuffer` overflow or abort signals the child's
process group on Unix, so a command the shell forked instead of exec'ing dies
too, and reports `AbortError`/`ABORT_ERR`).

Phase 3 (`fork` and IPC) has landed: `node:child_process.fork` re-resolves the
module inside the current bundle, spawns the current Korvid executable (or
`options.execPath`) with `KORVID_FORK_ENTRY`/`KORVID_FORK_ARGS` and an IPC
channel, and the child bootstrap loads the same bundle from
`KORVID_DISK_CONFIG` (dev/stock/test) or the appended snapshot before evaluating
the fork module instead of the app entry. Compiled snapshots also carry every
registered project module, so a packaged fork resolves the module from the
restored module set and instantiates/evaluates it in the child; `options.execPath`
can point at another packaged Korvid executable, which loads its own snapshot
instead of inheriting the parent's disk config. `process.send`/`process.connected`/
`process.channel`/`process.disconnect`, `child.send`/`child.disconnect`, the
`message`/`disconnect` events, `process.execPath`/`argv0`, and the structured
clone subset (buffers/typed arrays as base64, shared references and cycles
preserved) are available. On Unix the IPC transport is a mode-0600 Unix
domain socket in the temp directory (falling back to `/tmp` when the temp path
is too long), authenticated with the same random token handshake; Windows uses
a named pipe (`\\.\pipe\korvid-ipc-<random>`, overlapped I/O, the same token
handshake) and other platforms a loopback TCP listener. Fork IPC has no
transfer lists (the sender's buffers are copied as base64 and `ArrayBuffer`
transfer entries are rejected), `SharedArrayBuffer` is rejected with
`DataCloneError`, and `sendHandle` throws `ERR_INVALID_HANDLE_TYPE` on both
`child.send` and `process.send`.

Phase 4 (sync APIs) has started: `spawnSync`, `execFileSync` and `execSync` run
a child to completion on the calling realm's thread with the same capability
gate, `cwd`/`env`/`stdio`/`input`/`timeout`/`maxBuffer` handling, and Node-shaped
result/error objects. In the main GPUI realm these calls block the UI until the
child exits (documented; an opt-in/worker-only policy is a follow-up).
`process.kill(pid, signal)` terminates tracked children (gated by the process
capability; `0` probes existence) and `process.exit`/`process.exitCode` record
an exit status: fork children and worker realms honor it when their loop ends,
and the main realm requests a quit (JS continues the current turn before the
loop stops). `process.on('exit')` listeners run once with the exit code when a
realm finishes (main app quit, fork child exit or normal worker exit),
`process.stdout`/`stderr` are minimal writable streams over the host's
stdout/stderr (pipe/inherit/ignore follow the child's stdio), `process.execArgv`
is an empty array, `process.ppid` reports the OS parent (rustix on Unix,
sysinfo on Windows), `process.chdir(directory)` changes the host working
directory process-wide behind the fs capability (disabled fs throws `EPERM`,
rooted fs keeps the target inside its root), `process.stdin` is a minimal readable EventEmitter stream
fed by one shared stdin reader thread (data/end events, `setEncoding` utf8/hex/
base64, `resume`/`pause`, `pipe`), and worker ids are process-global so nested
workers relay messages through their parent without colliding in the port hub. `child.kill`
and `process.kill` forward named/numeric signals on Unix (`SIGTERM`, `SIGKILL`,
`SIGINT`, ...), every child leads its own process group so `process.kill(-pid, ...)`
signals the child's group, while Windows terminates directly and unknown signals
error. Realm teardown (`teardown_native`) explicitly releases the process, worker
and socket registries: non-detached children receive `SIGTERM` for their whole
process group first and `SIGKILL` after a short grace period on Unix (Windows
terminates directly), and workers are terminated and joined. Termination signals
received by the parent (`SIGHUP`/`SIGINT`/`SIGQUIT`/`SIGTERM`) are forwarded to
the tracked non-detached child groups, so descendants are torn down too. On Unix `process.on('SIGINT')`/`SIGTERM`/`SIGHUP`/
`SIGQUIT`/`SIGUSR1`/`SIGUSR2`/`SIGWINCH`/`SIGCONT`/`SIGCHLD`/`SIGALRM`
listeners subscribe through one process-wide signal thread (`signals.rs`) that
queues events per realm and emulates the default action when no realm listens;
unknown names (and all names on Windows) stay ordinary process events, and a
realm with a signal listener counts as active work. Windows job objects kill
the child's tree on `kill` with `tree` and on realm teardown, and
`worker_threads` `resourceLimits.maxYoungGenerationSizeMb` sets the realm's
young-generation byte ceiling through Slag's `set_max_young_space`
(`young_generation_limit`).

Phase 5's remaining items have landed: `SharedArrayBuffer` is shared across
worker realms in the same process. The JS encoder assigns each distinct SAB in
a message a local index into an attachments array (tagged `["S", i]`) and the
JS passes the attachment objects to the bridge as extra positional arguments
(`portPost(portId, data, transfersJson, ...attachments)` and
`workerSpawn(source, payload, ...attachments)`); the host reads them via
`slag::buffer_info`, requires `is_shared`, and carries `(SharedBuffer,
byte_length)` attachments out-of-band with the queued message or worker data.
The receiving realm rewraps the block as a new JS `SharedArrayBuffer` via
`Context::shared_array_buffer_from_shared`: for port events the batch encodes
per-event `shared: [offset, count]` spans, and `install_worker_globals` installs
`__korvid_worker_data_shared` before the refresh decodes `workerData`. Views
over a SAB cross by constructor, offset and length, so `view.buffer === sab`
holds within a message; `structuredClone` shares SAB memory through the
`sharedBufferRewrap` bridge function. Root `Cargo.toml` enables Slag's `workers`
feature, which makes `SharedBuffer` `Arc`-based (`Send + Sync`, real atomics, a
stable `block_id()`), so the process-wide Atomics wait/notify registry works
across realms on different threads. Worker realms set `[[CanBlock]]`
(`Context::set_can_block(true)`) so `Atomics.wait` works there, while the main
realm keeps the default (`false`) and `Atomics.notify` from it wakes a worker.
Fork IPC and `v8.serialize` still reject `SharedArrayBuffer` with
`DataCloneError` (cross-process shared memory is out of scope). `sendHandle`
now throws an error with `code = "ERR_INVALID_HANDLE_TYPE"` and message
`Sending handles (net.Socket/net.Server) over fork IPC is not supported`
(callback-deferred when a callback is given, otherwise thrown) on `child.send`
and `process.send`.

## Files likely touched

| File | Role |
|---|---|
| `crates/korvid/src/process.rs` | `ProcessManager`, spawn, stdio worker threads, IPC pipe, lifecycle |
| `crates/korvid/src/workers.rs` | `WorkerManager`, worker-thread realm loop, message ports |
| `crates/korvid/src/host.rs` | bridge functions, pump integration, capability checks, teardown |
| `crates/korvid/src/node/child_process.js` | `spawn`/`execFile`/`exec`/`fork`, `ChildProcess` streams/events |
| `crates/korvid/src/node/worker_threads.js` | `Worker`, `MessageChannel`, `MessagePort`, `parentPort`, `workerData` |
| `crates/korvid/src/prelude.js` | `process.pid`/`ppid`/`execPath`/`send`/`exit`/`kill`, message events |
| `crates/korvid/src/runner.rs`, `disk.rs`, `snapshot.rs` | `process` capability plumbing |
| `crates/cli/src/manifest.rs`, `snapshot.rs`, `commands.rs` | manifest parsing/validation and snapshot serialization |
| `crates/korvid/src/disk.rs`, `headless.rs`, `view.rs` | fork bootstrap, headless tests, reload teardown |
| `docs/node-sockets.md`, `docs/vscode-probe.md`, `docs/cli.md` | capability and probe status updates |
