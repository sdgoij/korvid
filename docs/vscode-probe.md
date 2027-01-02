# Running VS Code on Korvid: feature probe

**Status:** research / feature probe. No implementation is proposed here.

**Baseline:** Korvid at `54cedd1`; VS Code `microsoft/vscode` `main`
(`1.152.0` at probe time, Electron `45.8.2`); Korvid capability descriptions
from [`bindings.md`](bindings.md), [`react.md`](react.md),
[`dependencies.md`](dependencies.md) and
[`native-packages.md`](native-packages.md).

## Summary

**Unmodified desktop VS Code cannot run as a Korvid project today, and it is
not a short path away.** VS Code is not one application runtime that Korvid can
absorb by adding a few Node modules. It is three large runtimes cooperating:

1. **Electron main process** — native windows, menus, dialogs, updates,
   single-instance IPC, policies, file associations and privileged services.
2. **Browser renderer** — the workbench, Monaco editor and xterm terminal are
   DOM/CSS/Canvas applications that assume a browser layout and event model.
3. **Node extension host** — a separate Node process that loads arbitrary
   extension packages, talks to the renderer over an IPC protocol and spawns
   language servers, debug adapters, terminals and tasks.

Korvid currently has a single-threaded Slag realm, a **declarative GPUI host
tree** rather than a DOM, a React custom renderer, a narrow Node standard
library subset, and a prebuilt-addon N-API bridge. Those are good foundations
for a native application platform, but they deliberately do not implement the
browser or Electron compatibility layers that VS Code relies on.

The practical conclusions from this probe are:

- **Running unmodified VS Code** requires a browser-compatible renderer *and* a
  much larger Node/Electron service runtime. Embedding a web engine is the
  cheap compatibility route, but it turns Korvid into a browser embedder and
  misses the point of the declarative renderer. The architecturally aligned
  route is a **DOM/CSS translation layer over GPUI**: an ambitious, scoped
  browser compatibility surface rather than a small shim. It is viable only
  with a narrow target and measurable milestones.
- **Porting VS Code's UI to Korvid's native renderer** is a multi-year
  reimplementation of the workbench, editor and terminal, and it would still
  not run most VS Code extensions or webviews unchanged. It can produce a
  VS Code-like IDE, not VS Code.
- **The pragmatic near-term path** is a Korvid-native shell plus a
  Node-compatible worker/extension-host process. That service/process work is
  also required by the translation-layer route, so it is not wasted whichever
  renderer track wins. Start with the runtime and process model, then the
  compatibility surface and IDE pieces.
- **Useful parts of VS Code can be reused much sooner**: TextMate
  tokenization/oniguruma WASM, pure language-service libraries, LSP/DAP
  clients, and plain ESM/CommonJS packages that do not assume a DOM.

## What "run VS Code" can mean

The answer changes completely depending on which of these is meant:

| Target | Description | Current verdict |
|---|---|---|
| **1. Unmodified desktop VS Code** | Start the VS Code Electron app (main process + Chromium renderer + Node extension host) as a Korvid-managed app | **Blocked at multiple layers.** Needs Electron, a browser DOM/CSS renderer, Node extension host, native addons and OS shell APIs. |
| **2. VS Code Web in a Korvid window** | Embed the existing browser workbench in a web engine and provide file/system services through Korvid | **Not possible today.** Korvid has no webview/web-engine primitive, DOM, IndexedDB or Web Worker runtime (only `WebSocket`/`EventSource` client globals). |
| **3. Korvid-native VS Code port** | Rewrite the workbench, Monaco/editor and terminal against Korvid's React/GPUI host tree and kit components | **Long-term possibility for a subset.** Core shell is plausible with current primitives; full extension/API compatibility is not. |
| **4. Korvid-native IDE with VS Code-compatible pieces** | Build a Korvid IDE using Korvid UI, reuse pure JS language/WASM libraries, and add a Node-compatible extension host process | **Pragmatic delivery path.** Depends on the P0 runtime investments below; option C is the ambitious browser-compatibility track. |

This probe treats **target 4** as the practical path and uses targets 1–3 to
identify the platform features Korvid would need.

## VS Code architecture (verified in `main`)

VS Code's build is a pnpm/Node/gulp/TypeScript pipeline. The root
`package.json` has `"type": "module"` and `"main": "./out/main.js"`;
`src/tsconfig.base.json` sets `"module": "nodenext"` and targets ES2024.
Current source therefore emits ESM, while some bundled dependencies (for
example xterm) are loaded through the custom `AMDModuleImporter` in
`src/vs/amdX.ts`. The loader uses `document.createElement("script")` in the
renderer, `import()` for workers, and a Node `vm` wrapper in Node. This matters
to Korvid because module loading is not just static ESM: VS Code carries its
own dynamic/AMD loader for older dependencies.

```mermaid
flowchart TB
  Main["Electron main process: windows, menus, dialogs, updates, policies, IPC"]
  Renderer["Renderer: workbench DOM and CSS, Monaco, xterm"]
  ExtHost["Extension host (Node): vscode API, extensions, language and debug clients"]
  Utility["Utility, shared, PTY and GPU processes"]
  Main <--> Renderer
  Renderer <--> ExtHost
  Renderer <--> Utility
  Main <--> Utility
```

### Verified entry points and UI assumptions

- **Electron main:** `src/vs/code/electron-main/main.ts` imports `electron`
  `app`/`dialog`, claims a single-instance IPC server, manages state, policy,
  updates, logging and native protocol handling, and starts `CodeApplication`.
- **Desktop workbench:** `src/vs/workbench/workbench.desktop.main.ts` imports
  the common workbench plus Electron-specific services. The workbench is
  constructed with an `HTMLElement`.
- **Workbench rendering:** `src/vs/workbench/browser/workbench.ts` calls
  `document.createElement(...)`, manipulates `classList`, uses
  `mainWindow.addEventListener("unhandledrejection", ...)`, restores font
  metrics, and appends the workbench container to a parent DOM element. The
  workbench parts are title bar, banner, activity bar, sidebar, editor, panel,
  auxiliary bar, status bar and notifications.
- **Web workbench:** `src/vs/workbench/browser/web.main.ts` takes an
  `HTMLElement`, creates the workbench, registers IndexedDB-backed file system
  providers and uses `document.location`, cookies and browser socket factories.
  "VS Code Web" is still a browser application, not a DOM-free JavaScript
  bundle.
- **Extension host:** `src/vs/workbench/api/node/extensionHostProcess.ts`
  imports Node `net`, uses `process`, `createRequire(import.meta.url)`, IPC
  sockets/MessagePorts and `@vscode/native-watchdog`. It loads extensions in a
  separate Node process and communicates with the renderer through a
  persistent message protocol.
- **Terminal:** `src/vs/workbench/contrib/terminal/browser/terminalInstance.ts`
  imports `@xterm/xterm` through the AMD loader and attaches xterm to an
  `HTMLElement`; the terminal package includes WebGL and canvas addons.
- **Webviews:** VS Code's webview contributions use browser iframes, scripts
  and a message-passing boundary. Korvid has no iframe or webview equivalent.

### Dependency inventory

The root dependency list shows the breadth of the compatibility surface. The
categories below are the ones that matter for Korvid, not an exhaustive list.

| Category | Examples from `package.json` | Why VS Code needs it | Korvid fit today |
|---|---|---|---|
| **Native addons** | `node-pty`, `@vscode/sqlite3`, `@vscode/spdlog`, `@parcel/watcher`, `native-keymap`, `native-is-elevated`, `@vscode/windows-mutex`, `@vscode/windows-process-tree`, `@vscode/windows-registry`, `@vscode/native-watchdog`, `@vscode/policy-watcher`, `@vscode/deviceid`, `@vscode/sudo-prompt`, `@vscode/os-proxy-resolver`, `kerberos`, `@vscode/sandbox-runtime` | PTYs, SQLite storage, logging, file watching, keyboard layouts, Windows integration, policy and OS services | **Partial.** The N-API 8 bridge exists, but there is no libuv event loop, no install scripts, and only prebuilt target-matching assets or package-specific adapters are supported. |
| **WASM/language** | `vscode-oniguruma`, `@vscode/tree-sitter-wasm`, `@vscode/vscode-languagedetection` | Syntax highlighting, Tree-sitter parsing, language detection | **Working core (spiked).** `vscode-oniguruma@1.7.0` + `vscode-textmate@9.4.1` tokenize and `@vscode/tree-sitter-wasm@0.3.1` parses/queries under Korvid, with an ADR 031 default-import wrapper as the only shim; package `.wasm` subpath imports deliver the bytes. Native wasm performance (call-heavy modules) and legacy-EH wasm (`vscode-textmate/wasm`) remain gaps; `@vscode/vscode-languagedetection` (webpack UMD + TensorFlow.js) does not load yet. |
| **Browser UI/terminal** | `@xterm/xterm` and addons, `@xterm/headless`, `vscode-textmate`, `vscode-regexpp` | Terminal rendering, tokenization, regex handling | **Mostly blocked for UI packages.** xterm expects DOM/Canvas/WebGL; TextMate/oniguruma may be reusable separately. |
| **Network/remote** | `ws`, `undici`, `ssh2`, `tar`, `yauzl`, `yazl`, `http-proxy-agent`, `https-proxy-agent`, Microsoft dev-tunnel packages, `libsodium-wrappers`, `@hpke/core` | Extension marketplace, remote SSH/tunnels, authentication, downloads, sync | **Partial.** `fetch` is buffered HTTP, the `ws` package compiles and runs over the socket stack, and the global `WebSocket` client covers handshakes; there are no SSH, proxy/cookie or streaming-`fetch` APIs. |
| **Build/dev/test** | `typescript`, `playwright`, `playwright-core`, `chrome-remote-interface`, gulp/pnpm scripts | Building, testing and smoke-testing VS Code | Not a runtime requirement for a port, but shows the existing pipeline is not a Korvid project. |
| **Pure JS libraries** | `zod`, `minimist`, `katex`, `vscode-regexpp`, much of the VS Code workbench code itself | Schema validation, CLI parsing, math rendering, utilities | **Often portable** if they avoid DOM and unsupported Node modules; package graph and CJS breadth still matter. |

## What Korvid provides today

The relevant current capabilities, from the Korvid design documents:

- **UI:** declarative element descriptors converted to GPUI; `div`, `text`,
  `img`, `svg`, `canvas`, `input`, `uniformList`; flex styling, spacing,
  borders, text, overflow and scroll; `hover`/`active`/`focus` states;
  accessibility, focus, text input, clipboard and window actions. `canvas` is
  a GPUI paint callback (`paintRect`/`paintPath`), not `HTMLCanvasElement`.
- **Components:** `react` custom renderer over the host tree; `gpui-kit`
  components including `Dock`, `Table`, `Tree`, `Chart`, `CodeEditor`,
  `Markdown`, `Resizable`, `Grid`, overlays and form controls; React fast
  refresh and in-process state-preserving dev reload.
- **JavaScript:** Slag engine, ESM modules, TypeScript erasure via OXC,
  built-in `korvid`/`korvid/test` modules, npm dependencies with
  `korvid.lock`, a global store and an explicit one-way `package.json` import.
- **CommonJS:** static literal `require` analysis and an OXC transform to ESM;
  no general runtime `require`, no dynamic `require(expr)`, no `require.resolve`.
- **Node modules:** `node:assert`, `buffer`, `child_process` (spawn,
  fork with IPC, execFile, exec, sync spawn/execFile/exec variants, pipe stdio
  streams, exit/close/error events, kill), `crypto`, `dgram` (UDP sockets with
  bind/connect/send/message/close, capability gated; no multicast or socket
  options), `diagnostics_channel` (named channels and a basic tracing channel
  without async context stores), `events`, `fs`, `fs/promises`, `http`,
  `https` (HTTP/1.1 client and server with streaming request/response bodies
  and `upgrade`), `module` (builtin list, `isBuiltin`, and a
  JSON-only `createRequire`; JS/builtin `require` throws), `dns` (host-resolver
  `lookup`, `resolve4`/`resolve6` filtered from the same lookup, net-capability
  gated; other record types report a named error), `net` (outbound),
  `os` (host facts via `sysinfo`; `networkInterfaces()` empty), `path`,
  `perf_hooks` (`performance` marks/measures), `process`,
  `querystring`, `readline`/`readline/promises` (stream line events, question
  callbacks/promises, async line iterator and cursor helpers; no raw-mode
  terminal editing or completion), `stream`, `string_decoder` (incremental
  UTF-8/UTF-16LE/base64 decoding), `timers` (Node-style `Timeout`/`Immediate` wrappers
  over Slag timers), `tls` (outbound), `tty` (`isatty` on fd 0/1/2 and
  `ReadStream`/`WriteStream` wrappers), `url`, `util`, `worker_threads`
  (worker core: `Worker`, `MessageChannel`/`MessagePort`, `parentPort`,
  `workerData`, `terminate`, `ref`/`unref`, `receiveMessageOnPort`, nested and
  compiled-snapshot workers, `eval`/data-URL entries, port/`ArrayBuffer`
  transfer, `SharedArrayBuffer` sharing across worker realms,
  `resourceLimits.stackSizeMb`, the heap ceiling via `maxOldGenerationSizeMb`
  and the young-generation ceiling via `maxYoungGenerationSizeMb`), `vm` (`Script`, sandbox contexts
  and `compileFunction` over global `eval`/`Function`; not separate realms and
  no timeout), `v8` (`serialize`/`deserialize` over the structured-clone
  encoding, `getHeapStatistics`; minimal space/code statistics), `zlib`;
  `process`
  is a subset
  (`argv`, `execPath`/`argv0`, env, cwd, chdir, platform, arch, version, pid,
  nextTick, `exit`/`exitCode`, `kill` for tracked children, exit listeners run
  at realm finish, `stdout`/`stderr` writable streams, `execArgv = []`, and
  fork IPC `send`/`disconnect`/`connected`/`channel`, `ppid`, and a minimal
  `stdin` readable stream) and `NODE_ENV` is fixed by mode.
- **Native packages:** Node-API 8 bridge (145 functions), async work,
  threadsafe functions, promises, classes, buffers and finalizers; loader
  shims for `node-gyp-build` and `bindings`; package adapters; prebuilt
  target-matching `.node` assets. `napi_get_uv_event_loop` returns failure.
- **WebAssembly:** `.wasm` module imports — project files and npm package
  subpaths (for example `vscode-oniguruma/release/onig.wasm`) both import as
  a bytes module — and `WebAssembly` APIs; emscripten modules instantiate
  from those bytes (`loadWASM({ data })`); assets available by logical path.
- **Web APIs:** pure-JS `TextEncoder`/`TextDecoder`, `URL`, `structuredClone`,
  `EventTarget`, `AbortController`, `MessageEvent`/`CloseEvent`, a `WebSocket`
  client (ws/wss over the socket stack, capability-gated by `net`) and an
  `EventSource` client (`text/event-stream`, Last-Event-ID and reconnects);
  host-backed `requestAnimationFrame`,
  `navigator.clipboard`, `ResizeObserver`, `localStorage`/`sessionStorage`
  (capability-gated) and buffered `fetch` (capability-gated, HTTP/HTTPS only).
- **Filesystem:** `fs`/`fs/promises` capability-gated; text/binary reads,
  binary writes and append, recursive mkdir, rm, rename, copy, realpath,
  symlink/readlink, hard link, chmod, rich stat/lstat metadata and directory
  listing, plus `fs.watch` (a polling watcher emitting `change`/`rename`),
  file descriptors (`openSync`/`readSync`/`writeSync`), `FileHandle` and
  `createReadStream`/`createWriteStream`.
- **OS shell:** app/window handles, window title/close/focus/refresh, clipboard,
  assets and the GPUI renderer. There is no native menu, file dialog, tray,
  single-instance lock, deep-link handler, auto-update, global shortcut or
  process supervisor in the public JS surface.
- **Concurrency:** one Slag realm on the GPUI UI thread for the app, plus
  realm-scoped JS worker threads (`node:worker_threads`, ADR 032) with copied
  message ports and no shared heap. `node:child_process` spawns OS processes
  with pipe stdio streams, exit/close events and kill, and `fork` boots a fresh
  realm from the same bundle with an IPC channel (`process.send`/`child.send`,
  structured-clone subset, Unix domain socket on Unix / named pipe on
  Windows); spawning and fork are
  gated by `[capabilities] process`. Timers/promises run on their realm's
  thread; `fetch` runs its Rust exchange off-thread and settles back on the UI
  thread. Unix signal listeners, Unix process-tree teardown and Windows job
  objects are implemented, and the sync child-process variants block
  the calling realm's thread.
- **Development:** in-process disk loading and reload driven by Korvid's own
  watcher; the watcher is an internal dev mechanism, not an API for apps.

## Gap analysis

Status labels: **Present** (usable), **Partial** (a subset exists but a
meaningful gap remains), **Missing** (not available), **Blocker** (VS Code
cannot start or run without it).

| Subsystem | VS Code requirement | Korvid today | Gap / impact |
|---|---|---|---|
| **Module/runtime** | ESM and CJS packages; VS Code's own AMD/dynamic module loader; `vm`, `module`, `createRequire`; large module graph | ESM; static literal CJS; TypeScript erasure; `import.meta.url`, JSON-only `createRequire` and a sandbox-scoped `node:vm` (no separate realms or timeouts); no runtime `require` of JS or built-ins | **Blocker for unmodified VS Code / extensions.** VS Code's renderer and extension host load modules dynamically and through `amdX`; Korvid's module graph is deliberately static and snapshot-oriented. |
| **Node stdlib** | `stream`, `crypto`, `zlib`, `http`/`https`/`net`/`tls`, `os`, `child_process`, `worker_threads`, `timers`, `dns`, `tty`, `module`, `vm`, `perf_hooks`, `async_hooks`, ... | Node modules listed above, including `worker_threads`, `child_process`, `os`, `timers`, `perf_hooks`, `tty`, `dns`, `vm`, `v8`, `dgram`, `readline`, `string_decoder`, `diagnostics_channel` and `async_hooks` (`AsyncLocalStorage`/`AsyncResource` over engine async-context propagation, no `createHook`); `module` partial (`isBuiltin`/`builtinModules`/JSON-only `createRequire`); `dns` partial (system resolver A/AAAA lookup, no wire-record queries); `vm` partial (sandbox-scoped eval, no separate realms/timeouts) | **Blocker.** Extensions and VS Code services import these directly. Deno's `ext/node` is the natural semantics reference for incremental additions. |
| **Process model** | Electron main process; separate extension-host process; utility processes; child processes for LSP/DAP/tasks; IPC | One Slag realm on the UI thread; `child_process` spawn/exec/execFile and sync variants with pipe stdio and kill, plus `fork` IPC from source bundles and compiled snapshots | **Blocker.** A separate host process is required for an extension host and for keeping long-running work off the UI thread. |
| **Workers/threads** | Web Workers in browser code; `worker_threads` in Node; background language services | `node:worker_threads` worker realms on OS threads with copied MessagePorts; no DOM/Web Workers | **Partial.** Long JS work can move off the UI thread, but extension-host integration and worker limits remain. |
| **Native addons** | Many N-API/native packages, some built or selected per platform; libuv event loop for some addons | N-API 8 bridge; prebuilt assets; adapters; no uv loop; no install scripts | **Partial / blocker depending on package.** Some packages can load today (see compatibility matrix); `node-pty`, storage, watcher and OS integration need either prebuilt assets/adapters or runtime work. |
| **Filesystem** | Full Node `fs`, binary reads/writes, permissions, recursive operations, watching, atomic patterns, rename/link | Text/binary reads and binary writes, append, recursive mkdir/rm, rename/copy, realpath, symlink/link, chmod, stat metadata, a polling `fs.watch`, file descriptors/FileHandle and read/write streams | **Major gap.** VS Code file editing, extension installs, backups, SCM and watchers all need a fuller filesystem contract. |
| **Networking** | Streaming HTTP, WebSockets, TLS/SSH, proxies, cookies, certificate stores, downloads, tunnel/marketplace clients | `fetch` is buffered (capability-gated, absolute HTTP/HTTPS); `node:net`/`tls` sockets (custom `ca` chains and a `"system"` platform-trust-store option) and `node:http`/`https` stream request and response bodies with `upgrade` and an opt-in `http.Agent` keep-alive pool; global `WebSocket` and `EventSource` clients sit on that stack; the agent contract is Node-compatible, so `http-proxy-agent`/`https-proxy-agent` (absolute-URI proxying and `CONNECT` tunneling) and `tough-cookie` run as packages; no built-in proxy configuration, cookie jar, SSH or HTTP/2 | **Major gap narrowed.** Remote development, extension marketplace, GitHub/Copilot depend on these; user-space agents/cookie jars now cover the common cases, SSH and HTTP/2 remain. |
| **Web platform** | DOM, CSSOM, HTML, forms, IndexedDB, Web Workers, WebSockets, Web File System Access, browser history | No DOM/CSSOM; capability-backed storage, RAF, clipboard, ResizeObserver; buffered fetch; WebSocket and EventSource client globals | **Blocker for unmodified UI.** The workbench and Monaco are DOM/CSS applications. |
| **Canvas/WebGL** | Monaco/xterm rendering and optional WebGL terminal addon; HTMLCanvasElement/2D/WebGL | Korvid `canvas` paint callback only; no HTMLCanvasElement/2D/WebGL | **Blocker for xterm/Monaco as-is.** A native terminal/editor would be required, or a web engine. |
| **OS shell** | Menus, file dialogs, tray, single instance, file associations, deep links, auto-update, recent files, global shortcuts, native keymap, process tree, policies, Windows registry/mutex | Window actions, clipboard, title/close/focus, assets | **Major gap.** Needed for desktop parity even before VS Code's own features. |
| **Editor/terminal** | Monaco editor with large-document, multi-cursor, selection, IME, syntax highlighting, decorations, minimap; xterm terminal with PTY | Simple `CodeEditor` kit component; no terminal/PTY; paint-only canvas | **Major UI effort.** Reusing VS Code's editor code would require a DOM/CSS implementation or a deep adapter. |
| **Extension host/API** | Load extension packages, provide `vscode` API, main-thread/ext-host RPC, webviews, language/debug/task services | No extension host, no `vscode` API, no webview, no LSP/DAP client | **Blocker for VS Code extension compatibility.** This is a separate product-scale layer. |
| **Build/distribution** | pnpm/gulp/TypeScript/Electron build, ASAR, marketplace, signing/notarization, auto-update | `korvid.toml`, snapshot payload, CLI build, host plugins, signing ADR | **Different pipeline.** A port would need its own build and distribution model; unmodified VS Code's build assumes Node/Electron. |
| **Dev loop** | Watch, reload, debug, tests, Chrome DevTools | In-process dev reload, watcher, headless tests, no Chrome DevTools | **Different tooling.** Korvid's loop is good for Korvid-native apps; it does not replace Electron's debugging ecosystem. |

## Architectural options

### A. Embed a web engine in GPUI and run VS Code Web

Add a webview/web-engine primitive (WebView2 on Windows, WKWebView on macOS,
WebKitGTK/CEF/Chromium on Linux or a cross-platform engine) and run the browser
workbench inside it. File, process and OS operations are exposed to the page
through a Korvid preload/protocol bridge.

**Pros**

- Fastest path to showing VS Code's actual workbench and Monaco code.
- Keeps browser-oriented dependencies (xterm, DOM, CSS, IndexedDB) inside the
  engine where they already work.
- Also unlocks arbitrary Electron-style web apps and third-party webviews.

**Cons / costs**

- Contradicts the current declarative GPUI renderer as the primary UI model;
  Korvid becomes an embedder of a browser runtime.
- Adds a large binary, a second security boundary, a second event/layout model,
  platform-specific engine versions and a new IPC/lifecycle surface.
- Still does not provide a Node/Electron main process or extension host:
  VS Code Web expects browser services and a worker/extension story, and the
  desktop extension host still needs a Node-compatible process.
- Requires an explicit ADR and a webview capability/permission model.

**Verdict:** only if "run web/Electron apps" is a product requirement. It does
not, by itself, make unmodified desktop VS Code run.

### B. Port the workbench, Monaco and terminal to Korvid's native renderer

Reimplement the workbench parts with Korvid's React/GPUI host tree and kit
components, and build a native editor and terminal.

**Pros**

- Fits Korvid's architecture: small runtime, native rendering, no browser
  dependency, consistent with React custom-renderer work.
- Can produce an IDE that feels native and shares Korvid's capability,
  packaging and signing model.
- Pure JS language services, parsers and WASM components can be reused.

**Cons / costs**

- Monaco and the workbench are not small libraries to port; editor features
  (large files, multi-cursor, selection, IME, syntax highlighting, folding,
  diff, notebooks) are years of work.
- VS Code extensions are written against the DOM-oriented `vscode` API and
  webviews; most will not run unchanged.
- The result is a VS Code-like IDE, not VS Code, and not a drop-in Electron
  replacement.

**Verdict:** good long-term product direction for a Korvid IDE; not a way to
"run VS Code".

### C. DOM/CSS translation layer over GPUI

This boundary is accepted in [ADR 030](adr/0030-dom-css-compatibility-layer.md).
Run browser-oriented JavaScript unchanged against a compatibility surface that
maps `document`, `Element`, CSS and browser events to GPUI. This is the
ambitious path that keeps Korvid's declarative renderer instead of embedding a
browser. It is effectively a browser engine restricted to a declared target —
first the VS Code workbench, Monaco and xterm, not arbitrary web pages.

```mermaid
flowchart TB
  Web["Browser-oriented JS: VS Code workbench, Monaco, xterm"]
  DOM["DOM and CSSOM compatibility surface: nodes, styles, events, observers"]
  Layout["Style resolution and layout: CSS subset, Taffy, text measurement"]
  Bridge["Korvid host bridge: nodes, input, clipboard, capabilities"]
  GPUI["GPUI: retained tree, text shaping, painting, windows"]
  Services["Services: storage, network, workers, filesystem, extension host"]
  Web --> DOM
  DOM --> Layout
  Layout --> Bridge
  Bridge --> GPUI
  DOM --> Services
```

**What has to be translated**

- **DOM and mutation:** `Document`, `Element`, `Text`, attributes, classes,
  style declarations, tree mutation and measured properties. HTML parsing is
  only needed for the APIs the target uses (`innerHTML`, templates, parsing
  webview content); it should not be assumed to be free.
- **CSS and layout:** selectors/cascade/specificity, custom properties,
  inheritance, flex/grid/position/overflow, stacking and clipping, transforms,
  transitions and animations, scrolling and text layout. The current GPUI
  style converter covers a useful flex subset, not CSS semantics.
- **Text editing:** text measurement, line breaking, selection, caret, IME and
  `contenteditable` behavior. This is the hardest part for Monaco; GPUI's
  single-line input bridge is not sufficient.
- **Events and focus:** capture/bubble dispatch, pointer/keyboard/wheel,
  focus/blur, `preventDefault`/`stopPropagation`, synthetic events and
  `ResizeObserver`/`MutationObserver` over host nodes.
- **Measurement and readback:** synchronous `getBoundingClientRect`,
  `getComputedStyle`, `offsetWidth`/`offsetHeight`, `elementFromPoint` and
  scroll metrics. Browser code reads layout immediately after mutation, so
  the translation layer needs a coherent flush/invalidation model.
- **Canvas/2D:** `HTMLCanvasElement` and a 2D context mapped to GPUI paint
  operations for terminal/editor use cases. WebGL/WebGPU is a later, larger
  surface.
- **Browser services:** IndexedDB, Web Workers, WebSockets, streaming fetch,
  history/location and storage where the target requires them. These are not
  renderer translation, but VS Code Web assumes them.
- **Module loading:** VS Code's ESM code still uses its `amdX` loader for some
  packages; Korvid currently has no runtime script/AMD loader. A port may need
  either a build-time bundling step or a dynamic module-loading primitive.
- **Node/Electron services:** the extension host, PTYs, native windows,
  dialogs, menus and process supervision remain separate runtime work.

**Implementation shape**

- Keep a retained DOM tree with stable node ids and incremental mutations;
  do not serialize and rebuild the whole tree every frame. Monaco and xterm
  mutate many nodes and read layout back during editing.
- Parse and resolve CSS in Rust or a shared layer using existing CSS/layout
  building blocks (for example `cssparser`/`lightningcss`-style parsing, Taffy
  layout and GPUI text shaping), then map computed values to GPUI styles.
- Keep the translation layer behind the existing host bridge and capability
  model. The React renderer can remain the native-app path; browser-oriented
  code enters through the compatibility surface.
- Build a conformance corpus from small DOM/CSS tests and VS Code UI fixtures,
  and measure frame time, layout-read cost and memory for representative
  Monaco/xterm workloads.

**Pros**

- Preserves Korvid's native renderer and packaging model instead of embedding
  a second browser runtime.
- Can reuse GPUI's layout, text shaping, painting and input stack; the Rust
  side already has the primitives a translation layer needs.
- Lets existing browser-oriented code and libraries run on Korvid, including
  VS Code's workbench and Monaco, without rewriting them for a new host tree.
- Directly grows a general platform capability (web compatibility) rather
  than only serving one IDE.

**Cons / costs**

- This is a scoped browser engine, not a small adapter. CSS fidelity,
  synchronous layout reads, text selection/IME, canvas and dynamic DOM
  performance are the same hard problems a browser engine solves.
- Partial compatibility can pass simple demos and still fail in Monaco, xterm
  or the workbench's layout paths; the target and test corpus must be explicit.
- It is not a replacement for the Node/extension-host process, native OS shell
  or native packages. Those must be built alongside it.

**Verdict:** ambitious and architecturally aligned; viable if scoped to a
known compatibility target and delivered in measured layers. Pair it with the
service/extension-host work in option D. Do not claim general web compatibility
until the corpus proves it. See [ADR 030](adr/0030-dom-css-compatibility-layer.md)
for the accepted boundary and delivery phases.

### D. Korvid-native shell plus a Node-compatible service/extension-host process

Build the IDE shell (layout, explorer, editor, terminal, panels) on Korvid's
native UI, and run Node-compatible services in a separate process (or a
multi-realm worker host) behind an IPC protocol. Reuse VS Code's pure JS/WASM
language pieces where they do not need the DOM.

```mermaid
flowchart LR
  UI["Korvid native UI: React renderer, Dock, kit"]
  Host["Korvid host bridge and capabilities"]
  Worker["Korvid service process: Node-compatible stdlib, extension host, LSP/DAP"]
  Native["Native packages and adapters: PTY, SQLite, watcher, keymap"]
  Webview["Optional webview primitive"]
  UI <--> Host
  Host <--> Worker
  Host <--> Native
  UI <--> Webview
```

**Pros**

- Uses Korvid's strengths and keeps the declarative renderer.
- A separate process gives a real extension-host boundary, prevents UI stalls,
  and matches VS Code's own process isolation shape.
- Can be delivered incrementally: first language services and tools, then a
  subset of the extension API, then webviews if needed.
- Native packages and PTYs can be implemented as audited host capabilities or
  adapters rather than a full Electron compatibility layer.

**Cons / costs**

- Requires a substantial runtime investment: process/worker spawning, IPC,
  Node stdlib breadth, streaming I/O, full fs, networking and packaging.
- Full VS Code extension API compatibility remains a large compatibility
  project; webviews still need a web engine or a different extension model.
- Two runtimes (Korvid/Slag and the service process) must be packaged, signed
  and updated together.

**Verdict:** the pragmatic delivery path for native Korvid apps and the
service/extension-host process. It is the companion to option C, not a
replacement for it: both need the process model, Node runtime and native
package work.

## Feature investments

### P0 — Electron/Node-class runtime foundations

These are useful for any serious desktop app, not only VS Code.

- **Process and worker model:** spawn child processes, worker threads/realms or
  a service-host process, with message ports/IPC, lifecycle and cancellation.
  This is the prerequisite for an extension host and for keeping JS work off
  the UI thread.
- **Node standard library breadth:** add modules in demand-driven slices,
  using Deno's `ext/node` as a semantics/test oracle: `stream`, `crypto`,
  `zlib`, `os`, `http`/`https`/`net`/`tls`, `child_process`,
  `worker_threads`, `module`, `vm`, `dns`.
- **Full filesystem contract:** binary read/write, rename/link/symlink,
  recursive operations, permissions, atomic-write patterns and a JS-visible
  watcher. Keep capability gating and add per-path policies where needed.
- **Streaming and socket network stack:** streaming request/response bodies
  (done for `node:http`/`https`), WebSocket and EventSource (client globals
  done), TLS certificate handling (custom `ca`, the system trust store and
  PKCS#12 `pfx` done), Node's `http.Agent` contract (done: `http-proxy-agent`
  and `https-proxy-agent` work, including `CONNECT` tunneling and
  `tls.connect({ socket })`; `tough-cookie` runs as a package) and
  a host allowlist model. Preserve the current capability gate and add
  explicit runtime permissions for extensions. A built-in proxy configuration
  or cookie jar is not planned: user-space packages cover them.
| **Native addon gaps:** test real VS Code native packages, add a libuv event
  loop or a compatibility layer for addons that require one, and decide the
  adapter vs prebuilt-asset policy per package. Keep the N-API feature ladder
  (`napi8` baseline) explicit.
- **WASM verification:** prove `vscode-oniguruma`/`@vscode/tree-sitter-wasm`
  load and run under Korvid with thin package shims. This is a high-value,
  low-risk reuse path.
- **OS shell APIs:** native menus, file dialogs, tray, single-instance lock,
  file associations/deep links, recent files, global shortcuts, auto-update
  hooks and platform keymap/elevation services as capability-gated host
  modules.

### P1 — DOM/CSS translation layer (option C)

- **DOM/CSS core:** a retained DOM tree with stable node ids, incremental
  mutations, style/class/attribute updates, CSS parsing and cascade, a GPUI
  style mapping, Taffy-based layout and a coherent synchronous layout-read
  model (`getBoundingClientRect`, `getComputedStyle`, scroll metrics).
- **Interaction:** capture/bubble events, pointer/keyboard/focus, hover/active
  states, `ResizeObserver`/`MutationObserver`, scrolling, clipping, stacking
  and transforms.
- **Text and painting:** multi-line text layout, selection/caret, IME and
  `contenteditable`; images, backgrounds, borders, SVG and a 2D canvas context.
  WebGL/WebGPU is a separate, later scope.
- **Compatibility services:** browser APIs the target uses (Web Workers,
  IndexedDB, WebSocket, streaming fetch, storage, history/location) and a
  dynamic module/AMD loading or build-time bundling strategy.
- **Conformance and performance:** a DOM/CSS corpus, VS Code UI fixtures,
  invalidation/batching rules and frame-time benchmarks for representative
  Monaco and xterm mutations.

### P2 — IDE shell and developer services

- **Editor:** a serious native editor component (or a thin adapter around a
  reusable text engine): large files, selection/copy/paste, undo/redo,
  multi-cursor, IME, syntax highlighting, folding, search, diagnostics and
  decorations. The kit `CodeEditor` is a starting point, not Monaco parity.
- **Terminal:** PTY host API (ConPTY on Windows, forkpty on Unix) plus a
  terminal renderer; xterm's parser/headless pieces may be reusable, but the
  DOM/Canvas/WebGL UI is not portable as-is.
- **Workbench shell:** command palette, keybindings, menus, settings,
  notifications, quick open, file explorer, tabs, split editors, panels and
  status bar using the React renderer, `Dock`, `Table`, `Tree` and overlays.
- **Language/debug services:** LSP and DAP client APIs, process/task
  orchestration, output channels and problem markers. These can be built
  before a full extension host.
- **File watching:** app-level watcher API and change events, with debouncing
  and reload integration for non-React apps too.
- **Webview decision:** if extension webviews are required, add a scoped webview
  primitive with strict capability and scripting boundaries; if not, define
  the supported extension model explicitly.

### P3 — Extension ecosystem compatibility

- A Node-compatible **extension host process** with a message protocol to the
  Korvid UI, extension activation, `vscode` API namespaces, commands,
  configuration, storage, diagnostics, languages, terminals, tasks and
  debugging.
- Extension packaging/install from a marketplace or local VSIX, with
  permission declarations and a migration policy for packages that assume
  DOM, `child_process`, native addons or webviews.
- LSP/DAP/language-server lifecycle, remote SSH/container/tunnel services and
  user-data sync as separate capability modules.
- Source control, notebooks, AI/chat and Copilot integrations are product-level
  layers on top of the core; they should not drive the platform design.

### P4 — Web compatibility deployment

- Ship the translation layer behind a clear compatibility contract (target
  apps/libraries, supported DOM/CSS/API subset, known-unsupported diagnostics)
  and keep the native renderer as the default for Korvid apps.
- Treat an embedded web engine as a fallback only if the product needs full
  browser compatibility before the translation layer is ready. Either way,
  the choice needs an explicit ADR with its own security, packaging and
  performance budget.

## Spikes

These are small, measurable probes that should precede a large feature
commitment.

1. **Module-graph probe.** Build a small subset of VS Code's `out/` and run
   `korvid check` over the compiled ESM plus its package dependencies. Record
   which failures are unsupported Node builtins, dynamic `require`/AMD loader
   usage, unsupported package conditions, or lifecycle-script native packages.
2. **TextMate/oniguruma WASM spike.** Load `vscode-oniguruma` WASM and
   `vscode-textmate`, tokenize a representative file, and measure startup,
   memory and per-edit latency. Success here proves a reusable language stack
   without a browser.
3. **Native-package probe.** Try one or two VS Code native packages (for
   example `@vscode/sqlite3` or `@parcel/watcher`) through the N-API bridge
   using prebuilt assets or an adapter. Record failures caused by
   `napi_get_uv_event_loop`, async work, loaders or missing OS APIs.
4. **Process/worker prototype.** Prototype a second Slag realm or child
   Korvid process with a message channel and a long-running job. Measure UI
   responsiveness and startup cost; this informs the extension-host boundary.
5. **Mini workbench spike.** Build an Explorer + tabbed editor + status bar +
   terminal placeholder using the React renderer, `Dock`, `Table`, `Tree` and
   `CodeEditor` (the `examples/dock` and `examples/kit` apps are the starting
   points). Measure what layout, text, focus and performance gaps appear.
6. **DOM/CSS translation prototype.** Implement the smallest useful
   `document`/`Element`/style/event subset over the existing GPUI host tree,
   render a small browser-style UI and measure mutation, layout-read and paint
   costs. Then try a narrow slice of the VS Code workbench (a panel plus a
   Monaco/terminal surface) to expose the real CSS, selection and IME gaps.
7. **Webview viability spike.** Only if the cheap compatibility route is still
   on the table: evaluate WebView2/CEF/WKWebView/WebKitGTK integration in GPUI
   for packaging, IPC, permissions, binary size and crash isolation.

### Spike results (2026-12-31)

Environment: Windows 11, `x86_64-pc-windows-msvc`, debug `korvid` at
`54cedd1`; Node v24.12.0, npm 11.7.0, pnpm 10.28.2. Scratch projects live in
`scratch/vscode-spike/` (ignored). These are small package-level probes, not a
full VS Code `out/` build.

| Probe | Setup | Result | Gaps found |
|---|---|---|---|
| **TextMate/oniguruma WASM** | `vscode-textmate@9.4.1` + `vscode-oniguruma@1.7.0` (VS Code's pinned versions) from npm; `onig.wasm` imported as a project asset | `korvid install`: 2 packages; `korvid check`: ok, 1,367,144-byte payload. After runtime shims, Oniguruma WASM scans and TextMate tokenizes a small grammar in `korvid test`. | UMD/CJS packages resolve as default-only (`import * as` gives no named exports); host `console.log`/`console.warn`/`console.error` lack `Function.prototype.bind` (emscripten calls `.bind`); `vscode-oniguruma@2.0.1` also needs `TextDecoder("utf-16le")`, which Korvid's pure-JS decoder rejects. |
| **Pure JS package** | `katex@0.16.47` | `korvid check`: ok, 3,360,080-byte payload. | Pure ESM/CJS packages can compile, but snapshot size grows quickly; payload/startup budgeting is required. |
| **Node networking package** | `ws@8.23.1` | `korvid install` warns about optional `bufferutil`/`utf-8-validate`; `korvid check` now succeeds (`15 files`, `2,516,588`-byte payload) after the full socket stack (`stream`, `zlib`, `crypto`, `querystring`, `net`, `tls`, `http`, `https`), optional-peer adapter fallback and the server/listen slice (`net.Server`, `http.createServer`, `https.createServer`) landed. In the scratch probe, a `ws` `WebSocketServer` + client complete a real message round-trip (`echo:ping`) under `korvid run`. | Listen uses a separate optional `[capabilities] net_listen` (inherits `net` when unset); socket writes acknowledge flushes for backpressure, HTTP server timeouts are enforced, and TLS supports PEM client certificates (`ca`/`requestCert`, client `cert`/`key`), and `pfx`/`passphrase` client and server identities decode PKCS#12 in the host. |
| **Headless terminal package** | `@xterm/headless@6.1.0-beta.335` | Initial `korvid check` evaluation failed because the package probes `navigator.userAgent`; the prelude now supplies `navigator.userAgent`/`platform`, so the package evaluates without shims. Its official ESM build (`lib-headless/xterm-headless.mjs`) evaluates without shims and constructs a terminal. The UMD `main` build also constructs a terminal and writes a line after the Slag fix below. | Root cause isolated to a Slag lexical-scoping bug: UMD's `_setupOptions` closes over the module `t`, but a minifier-created `for (const t in ...)` loop variable shadows it; a minimal closure test reproduces the failure, while the ESM build uses different names and works. Fixed upstream in Slag `d9104e9` (scope-aware closure capture resolution); Korvid now pins that revision and the UMD probe passes without shims or a wrapper. |
| **DOM/CSS translation prototype** | JS-only spike: `document.createElement`/text nodes, `id`/`class`/`classList`, inline style, append/remove/insert, simple selector/cascade parser, ~20 CSS properties mapped to GPUI descriptors; workbench-like DOM tree | `korvid check`: ok, 959,556-byte payload; 3 headless tests pass (workbench rendering, cascade/inline override, DOM mutation re-render). | Confirms the descriptor pipeline can express the basic DOM/CSS subset. It does **not** validate ADR 030's host-owned tree, incremental GPUI updates, synchronous layout readback, events/observers, IME/contenteditable, 2D canvas or performance; the prototype rebuilds descriptors per render and is not the accepted architecture. |
| **Host-owned DOM/layout prototype** | Standalone Rust spike over Taffy: retained `DomId` tree, append/remove/style mutations, dirty layout flush on first `bounds()` read, repeated clean reads, viewport 720×520 | Assertions pass for title/workspace/sidebar/content/status bounds; one layout pass for a batch of reads, one more after a width mutation, one more after removal; 3 total layout passes. | Validates host-owned IDs, batched mutation semantics, dirty layout, and synchronous bounds readback in isolation. It does not yet use the Slag bridge, GPUI text/measure/paint, CSS cascade, or incremental Taffy updates; next step is wiring the retained tree into `crates/korvid` behind an opt-in boundary. |

**Changes made after the initial spike:**

- The prelude now wraps host `console.*` methods with normal JS functions, so
  emscripten/UMD packages can call `.bind`; a no-shim oniguruma test passes.
- Named CJS imports are decided in
  [ADR 031](adr/0031-commonjs-named-imports.md): default-only CommonJS plus
  explicit wrappers/adapters.
- `node:stream` (Readable/Writable/Duplex/Transform/PassThrough, `pipeline`,
  `finished`) is implemented and tested.
- `node:zlib` is implemented over a stateful flate2 host bridge: deflate/
  inflate/raw/gzip one-shot helpers and streaming deflate/inflate with
  `Z_SYNC_FLUSH` and context reset; gzip/gunzip streams buffer until end.
- `node:crypto` adds OS randomness (`randomBytes`, `randomFillSync`,
  `randomFill`, `randomUUID`, `randomInt`), one-shot hash objects
  (`createHash` for sha1/sha224/sha256/sha384/sha512), streaming HMAC
  (`createHmac` for the same hashes) and `timingSafeEqual`; the prelude's
  Web Crypto `crypto` global covers `getRandomValues`/`randomUUID` and the
  `subtle` digest + HMAC subset. Symmetric ciphers, key derivation and
  asymmetric crypto remain out of scope for now.
- `node:querystring` adds `parse`/`stringify`/`escape`/`unescape` (pure JS).
- `node:net` adds a native outbound TCP socket path: a worker thread per socket,
  capability-gated `netConnect`, pump-delivered data/end/error/close events and
  a JS `Socket` over `node:stream`'s `Duplex`. Listening servers use the same
  workers: `net.Server` (`listen`/`address`/`close`/`connection`), accepted
  sockets, and capability-gated `netListen`/`netServerClose`.
- `node:tls` layers rustls onto the same workers: SNI, bundled webpki roots,
  default certificate verification, `secureConnect`, and an explicit
  `rejectUnauthorized: false` path.
- `node:http`/`node:https` add the HTTP/1.1 client and server: request
  serialization, streamed request bodies (the head flushes on the first
  write/`flushHeaders()`/`end()`, bodies without `Content-Length` use chunked
  framing, and write callbacks wait for the socket flush), response parsing
  (Content-Length/chunked/close), streaming `IncomingMessage`, the `upgrade`
  event with trailing head bytes, and `http.createServer` with request/response
  handling and `upgrade` sockets. Headless tests exercise a GET, a 101 upgrade
  round-trip, streamed chunked request bodies over a scripted socket and
  `http.createServer`, a TCP echo server, an HTTP server GET + upgrade, and
  capability denial on listen.
- `https.createServer` adds TLS servers: PEM `cert`/`key` options are parsed in
  the host and each accepted socket runs the rustls server handshake in its
  worker before feeding the HTTP parser. A headless test covers an HTTPS GET
  plus a TLS `upgrade` round-trip; workers send `close_notify` on peer EOF.
  `ca` + `requestCert: true` adds mTLS verification; client sockets accept PEM
  `cert`/`key` identities and accepted sockets report `authorized`.
- Socket writes wait for worker acknowledgements (`written` events), so
  `Socket.write()` backpressures and emits `drain`; `http.Server` enforces
  `headersTimeout`, `requestTimeout`, `keepAliveTimeout` and `setTimeout` idle
  timeouts. A headless test asserts the idle-header timeout closes the socket.
- The prelude installs a WHATWG `WebSocket` client (with `MessageEvent` and
  `CloseEvent`) over `node:http`'s `upgrade` socket: ws/wss URLs, subprotocol
  negotiation, masked client frames, fragmentation, ping/pong, close handshake
  and `net`-capability gating via the socket stack. A headless test runs a
  client against an in-app `http.createServer` upgrade endpoint (subprotocol,
  text/binary/ping/close frames and a 404 handshake rejection).
- The prelude also installs an `EventSource` client over
  `node:http`/`node:https`: `text/event-stream` parsing split across chunks
  (comments, `event`/`data`/`id`/`retry` fields, CRLF/CR/LF), `MessageEvent`
  dispatch with `lastEventId`, `Last-Event-ID` reconnects with the server's
  retry delay, and a terminal `error` + `CLOSED` state for non-200 or non-SSE
  responses. `ClientRequest.destroy()` now tears down the socket even after the
  writable side finished, so clients can abort a streaming response. A headless
  test streams two events and rejects a 404 response.
- `node:tls` accepts a custom `ca` list (PEM string, Buffer or array) and
  `ca: "system"` for the OS trust store (loaded in the host via
  `rustls-native-certs` and exposed by `tls.getCACertificates("system")`).
  Handshakes verify the server leaf against only that store when `ca` is
  given. A headless test connects to a CA-signed leaf fixture with `ca` and
  asserts the system store query.
- `pfx` + `passphrase` client identities and HTTPS server certificates decode
  PKCS#12 in the host (pure-Rust `p12` crate, legacy PBE-SHA1-3DES bundles). A
  wrong passphrase fails the integrity check with an error before a socket
  opens. A headless test runs an mTLS HTTPS server and client both configured
  from PKCS#12 fixtures and asserts the server sees `authorized`. Fixing this
  also tightened `ClientRequest._socketReady()`, which previously treated a
  failed connect as ready and surfaced "socket is not connected" instead of
  the real connect/TLS error.
- `node:http.Agent` pools keep-alive connections when `keepAlive: true` is
  set (the default agent still sends `Connection: close`; `agent: false` opens
  a fresh socket per request). Completed HTTP/1.1 responses without a
  `Connection: close` header return the socket to the free pool unless extra
  bytes arrived, `maxSockets` queues waiting requests per host, `maxFreeSockets`
  caps idle sockets, and `agent.destroy()` closes them. A headless test drives
  five requests (three sequential, two concurrent under `maxSockets: 1`) over
  a single connection.
- Missing optional peer requires now fall back to matching built-in adapters
  (`utf-8-validate` and `bufferutil`), so `ws@8.23.1` passes `korvid check` and
  completes a real server+client WebSocket round-trip in the scratch probe.
- `node:async_hooks` now provides `AsyncLocalStorage` and `AsyncResource`
  (plus `executionAsyncId`/`triggerAsyncId`) over an engine-level
  async-context id. Slag captures the current context when a promise,
  timer, microtask or generic job is scheduled and restores it while the
  job runs (promise reactions inherit the source promise's creation
  context; `await` continuations keep the suspended function's context), so
  stores follow async work without per-API engine callbacks. The
  socket/server, `child_process` and `worker_threads` event dispatch in the
  built-ins runs each event in the owning object's creation context.
  `createHook` reports that it is unsupported. Two headless tests run an
  `AsyncLocalStorage` context across promises, timers, microtasks and
  `await`, and a context across `net` socket events.
- User-space proxy and cookie packages now work: `http-proxy-agent@7.0.2`
  routes an HTTP request through an absolute-URI proxy and
  `https-proxy-agent@7.0.6` tunnels an HTTPS request through proxy `CONNECT`
  (upgrading the tunnel with `tls.connect({ socket })`), while
  `tough-cookie@6.1.1` stores the response cookie. Supporting them added
  Node's `http.Agent` contract (`EventEmitter` agent, `addRequest`,
  `createSocket`/`createConnection`/`getName`, `ClientRequest.onSocket`,
  the `socket` event, `_header`/`_implicitHeader()`/`outputData`), the HTTP
  server `connect` event, `netStartTls` for in-place TLS upgrades, paused-mode
  stream `readable` events and writable `readable`/`writable` socket flags.
  A Slag fix was needed too: a nested for-in head inside a register-lowered
  outer loop body jumped past its bind (fixed in Slag `eb808b2e`). The
  network-free conformance test
  `proxy_and_cookie_packages_from_npm_work_against_local_servers` covers it
  with checked-in tarballs under `crates/cli/fixtures/proxy-npm/`.
- The first host-owned DOM/layout spike is recorded above; the JS-only
  descriptor prototype remains scratch evidence only.
- `TextDecoder` now supports UTF-16LE (`utf-16`, `utf-16le`, `ucs-2` labels,
  BOM, streaming); `navigator.userAgent` is `Korvid/<version>` and
  `navigator.platform` maps the host OS. The `@xterm/headless` ESM build now
  constructs a terminal without test shims.
- The Slag closure-scoping bug reproduced by the `@xterm/headless` UMD build
  (outer binding shadowed by a loop variable in a closure) is fixed upstream in
  Slag `d9104e9`; Korvid pins that revision and the UMD build now constructs a
  terminal and writes a line without shims or a wrapper.
- WASM language packages now run with thin wrappers: `vscode-oniguruma`'s
  `onig.wasm` is imported as a package subpath (a bytes module),
  `vscode-textmate` tokenizes a grammar on top of it, and
  `@vscode/tree-sitter-wasm` parses JavaScript/TypeScript and runs queries.
  Slag `4c410233` fixes `new WebAssembly.Memory` rejecting a descriptor whose
  `maximum` exceeds the host ArrayBuffer limit: a declared maximum is judged by
  the wasm32 JS-API bound (2^16 pages), so emscripten's 2 GiB ceiling is
  accepted while `initial` and a shared memory's up-front maximum still must
  fit the host. Slag `df84125c` lets bodies with `call_indirect` compile beside
  an external host when the table entries their declared type can call do not
  reach a host (with JS-API table writes and module table writes staying
  conservative and demoting compiled bodies when they taint a cell). The
  network-free conformance test
  `wasm_language_packages_from_npm_load_and_run` covers oniguruma/textmate,
  tree-sitter and the compiled snapshot's bytes modules with checked-in
  tarballs under `crates/cli/fixtures/wasm-npm/`.

### WASM verification spike (2027-01-01)

Environment: Windows 11, `x86_64-pc-windows-msvc`, debug and release `korvid`
at the revision pinned with Slag `4c410233` (re-measured unchanged at
`df84125c`); Node v24.12.0. Scratch projects
live in `scratch/wasm-probe`, `scratch/ts-probe` and `scratch/ld-probe`
(ignored); the checked-in fixture lives in `crates/cli/fixtures/wasm-npm/`.
The package `.wasm` files are imported directly (`import wasm from
"pkg/release/file.wasm"`) and fed to the packages' own loaders, which is the
"thin shim" goal: the only project-side code is an ADR 031 default-import
wrapper per package.

| Probe | Setup | Result | Gaps found |
|---|---|---|---|
| **Oniguruma + TextMate** | `vscode-oniguruma@1.7.0` + `vscode-textmate@9.4.1` (VS Code's pinned versions); `onig.wasm` imported as the package subpath `vscode-oniguruma/release/onig.wasm`; a small inline JSON grammar | `korvid install`, `check` and `test` pass with no shims beyond the default-import wrapper: `loadWASM({ data })` instantiates the emscripten module and `OnigScanner.findNextMatchSync` matches; `Registry` + `parseRawGrammar` tokenize keyword/string/number scopes with `INITIAL`. | No correctness gap. Earlier blockers (`console.*.bind`, `TextDecoder("utf-16le")`) were fixed before this spike and are no longer needed for 1.7.0. |
| **Tree-sitter** | `@vscode/tree-sitter-wasm@0.3.1` web build (`wasm/tree-sitter.js` + grammar wasms); `Parser.init({ wasmBinary })` fed the package's `tree-sitter.wasm` | `korvid install`, `check` and `test` pass: parses JavaScript to a `function_declaration` tree and runs a `Query` over a TypeScript parse (`lexical_declaration` / `variable_declarator` / `call_expression` captures). | `new WebAssembly.Memory({ maximum: 2 GiB })` (emscripten's declared ceiling) was rejected against the host 1 GiB ArrayBuffer limit; fixed in Slag `4c410233`. All 17 wasm modules in the package decode and validate in Slag. |
| **TextMate single-wasm entry** | `vscode-textmate/wasm` (`release/wasm/main.js` + `vscode-textmate.wasm`, 770,354 bytes) | Now runs unprompted: `korvid install`, `korvid check` and `korvid test` pass (`scratch/wasm-eh-probe`); the module loads, a `Registry` builds and `tokenizeLine` returns the expected scopes. The module is a CommonJS UMD bundle, so the entry is a default import (`textmateWasm.loadWASM(bytes)`); emscripten's `randomFill` uses the prelude's Web Crypto `crypto.getRandomValues`. | ~~Slag's decoder rejected the module's legacy exception handling (`try`/`catch_all`/`rethrow`/`delegate`, opcodes `0x06`/`0x19`/`0x09`/`0x18`); Slag `654c8f94` decodes them and rewrites each body into `try_table` form (`crates/wasm/src/legacy_eh.rs`). The module decodes, validates and compiles 559/559 bodies.~~ |
| **Language detection** | `@vscode/vscode-languagedetection@1.0.23` (webpack UMD bundle with TensorFlow.js CPU backend + guesslang model, 706 KB JS + 856 KB model) | `korvid install` and `check` succeed, but importing the package fails to link: its `module` field names the same UMD file as `main`, so `module`-field ESM classification made the UMD wrapper run as ESM (no exports, and top-level `this` is undefined). Re-classified as CommonJS, it fails to compile on webpack's non-literal `require("./" + r.u(e))` chunk loader; TensorFlow.js would then need browser-environment shims plus a model-asset loader (`ModelOperationsOptions.modelJsonLoaderFunc`/`weightsLoaderFunc` exist for that). | Two separate gaps: (a) a package whose `module` field resolves to the same file as `main` should stay CommonJS, and non-literal `require` in a package should fail at runtime rather than at compile time; (b) TensorFlow.js environment shims and model-asset loading. Not pursued further; ranked below the two working language stacks. |

**Performance observation (release build).** WASM correctness came cheap; speed
is the real gap for a reusable language stack. Compiled wasm bodies themselves
are at V8 parity on compute: a 20-million-iteration loop takes 0.44 ns/iter in
Slag against 0.65 ns/iter in V8, and a call inlined by the direct-call fast path
costs 2.6 ns/iter against 1.9 ns/iter. A JS→wasm export call costs about 0.5 µs,
and a call that goes through the call helper costs ~14 ns (direct) or ~62 ns
(`call_indirect`) against ~1.4 ns in V8.

Those call costs are real but small compared with the actual cliff: **a store
that holds any JS-imported function (an external host) forces every body
containing a `call_indirect` or `call_ref` — plus every body that calls one — to
stay interpreted**, because a compiled frame cannot suspend at an external host
call. Oniguruma imports four emscripten/wasi helper functions from its JS glue;
with those registered as external hosts, 116 of its 209 bodies (62 with
indirect calls, including the regex VM) ran in the interpreter, which is about
340× slower per operation than compiled code (148.7 ns vs 0.44 ns per loop
iteration).

| Measurement (release `korvid test` on Windows) | Korvid (Slag `4c410233`) | Node 24 | Ratio |
|---|---:|---:|---:|
| Oniguruma load (`loadWASM({ data })`) | 8–10 ms | 14 ms | — |
| Scanner creation (4 patterns) | 13 ms | 2.5 ms | ~5× |
| `OnigScanner.findNextMatchSync` × 2000 (one pattern) | 1,851 ms | 2.46 ms | ~750× |
| TextMate `tokenizeLine` × 2000 (4-rule grammar) | 11,183 ms | 20.2 ms | ~550× |
| Plain JS object/loop baseline | < 1 ms | — | — |
| JS→wasm export call × 100,000 | 49–53 ms | — | ~0.5 µs/call |

The large `findNextMatchSync` cost is inside the Oniguruma call: a non-matching
scan over 47 characters costs ~70 µs, a matching one ~900 µs (timing is not
dominated by JS result building).

Slag `df84125c` refines the analysis: a `call_indirect` is now judged from the
table entries its declared type can actually call (the runtime type check),
judging cells whose contents the element segments fix against those contents,
and keeping only cells a module's code can write or a JS-API write tainted
conservative (tainting demotes compiled bodies, safe because JS never runs
while a compiled frame is on the stack). Oniguruma with JS imports compiles
126 of 209 bodies instead of 93, but the regex VM body (9,724 instructions)
has a `call_indirect` of the same type as a `memcpy`-like table entry that
reaches `emscripten_memcpy_big`, so it still runs interpreted and TextMate
tokenization time is unchanged. Moving the needle needs compiled frames to be
able to call an external host synchronously (a re-entrancy/engine-callback
change to the JS-API driver), or the interpreter to get dramatically faster;
the earlier spike's "measure per-edit latency" goal remains the top WASM
follow-up.

**Resolved (Slag `1ef56836` + `3c5adbaf`).** The ~750× gap had two independent
causes, both now fixed:

1. *Compiled frames could not call an external host.* Slag `1ef56836` adds a
   synchronous host-call driver (`wasm::HostCall`): the embedder installs it
   on the store, compiled bodies call token'd JS imports in place without
   leaving the native frame, and the interpreter uses the same driver, so no
   body is held back for host reachability any more (Oniguruma compiles
   209/209). A JS throw parks as a wasm exception (own tag or `JSTag`) and
   unwinds through `try_table`; the runtime leases the wasm store to
   reentrant JS-API access, so a host function may call `memory.grow`,
   `memory.buffer`, a `WebAssembly.Global` or another export mid-run.
2. *`TypedArray.prototype.copyWithin` copied one element at a time* through
   `element_read` + `set_property` with a fresh decimal key string per
   element (~300 ns per byte, ~1 ms per 3.2 KB call). Emscripten's
   `emscripten_memcpy_big` is `HEAPU8.copyWithin(dest, src, src + num)` and
   Oniguruma calls it once per regex match — which is why only matching
   scans were slow (~900 µs vs ~70 µs). Slag `3c5adbaf` moves the live element
   range as one `SharedBuffer::copy_within` memmove (the spec's
   CopyDataBlockBytes); `copyWithin` of 3.2 KB is now in the same class as
   `set`/`subarray` (~100× faster).

Current numbers with both changes, plus the runner's Cranelift JIT (Slag
`jit` feature, installed by the runner since commit `d1b22f5`) and shadowing
lexicals resolved in certified bodies (Slag `64d4d035`, the forward-reference
bail in `e416d9cb` and env-name shadowing in `0a54e130`, pinned in this
commit):

| Measurement (release `korvid test` on Windows) | Korvid (Slag `b52a45d8` + JIT) | Node 24 | Ratio |
|---|---:|---:|---:|
| `OnigScanner.findNextMatchSync` × 2000 (probe scan rows) | 6–35 ms | 2.46 ms | ~3–14× |
| TextMate `tokenizeLine` × 2000 (see the single-wasm benchmark below: this
row's grammar had dead `\b` patterns — only the strings rule scanned; the
live four-rule grammar is 438–450 ms) | 171–211 ms | 20.2 ms | ~9–10× |
| `new OnigString(line)` × 2000 (scratch probe) | 30–37 ms | 2–3 ms | ~12–15× |
| the `OnigString` UTF-8 encoder class alone × 2000 | 15 ms (2nd call; 72 ms first) | 1–2 ms | ~8–15× |

The remaining TextMate cost was concentrated in `new OnigString(line)` for two
reasons, both in the minified `vscode-oniguruma` classes:

1. *A live lexical binding shadowed by a loop head.* The UTF-8 encoder
   constructor declares `const e = _utf8ByteLength(t)` and then iterates with
   `for (let e = 0; …)`. Slag's certified-body scope analysis cannot hold two
   live bindings of one name in its flat slot map, so it left the shadowing
   binding unbound and bailed the whole body to the environment path. Slag
   `64d4d035` gives the shadowing declaration its own scratch frame slot and
   has the compiler mirror the scan's scope frames so references inside the
   scope resolve to it (a reference before the declaration, or a write to a
   shadowing `const`, still bails).
2. *A lexical that shadows an environment read.* The same constructor calls
   `s._utf8ByteLength(t)` — the class binding `s`, a global lexical — and then
   declares `const s = e.charCodeAt(n)` inside the loop. The flat map is
   function-wide, so a fresh slot for that `const s` captured the earlier
   read; `e416d9cb` first made that bail, and `0a54e130` turns it into the same
   shadow-slot treatment: the declaration takes a scratch slot, references
   inside its scope resolve to it, and the earlier env read keeps reading the
   environment. `e416d9cb`'s bail stays for the shapes that cannot shadow
   (destructuring patterns, a captured name, catch parameters, for-in/of
   heads) — it is what `vscode-textmate`'s theme parser needs
   (`(0, s.isValidHexColor)` reads the module-scope `s`, a nested
   `for (let t = 0, s = i.length; …)` declares `s` later).

The `OnigString` wrapper constructor (class `f`) was never itself the cost:
with class `s` certified, `new OnigString` and `new s` run at the same rate
(56–72 ms vs 45–75 ms per 2000 calls). The remaining cost was then attributed
to the certified constructor's own work — three `new Uint8Array`/`Uint32Array`
allocations per string, ~25–30× Node — but the constructor was not compiled at
all (next paragraph).

**Class-constructor JIT (Slag `b52a45d8`).** That constructor was in fact
running *interpreted*: the nested construct lane (`Vm::run_nested_construct_impl`,
and the two certified construct paths in `ordinary_construct`) called
`vm.start` directly and never consulted the JIT — `SLAG_JIT_STATS=3` showed
only the static `_utf8ByteLength` helper compiling, never the constructor.
`run_nested_construct_body` now tries the compiled body first (looping on a
tail-call frame replacement, with the interpreter as the fallback) for both
the certified and the environment/derived construct branches; the same commit
lowers the fused loop-head test (`Step::JumpIfRelLimit`) through
`emit_rel_test2` instead of calling `RelationalSlow` once per iteration
(`JIT_HELPER_STATS` no longer reports it from a loop head). Together they
move `new OnigString` × 2000 from 56–72 ms to 30–37 ms and the encoder class
alone from 45–75 ms to 15 ms warm (2nd call, after the compile); the first
call still pays the ~60 ms Cranelift compile. A derived class constructor
uses an environment body with no scope and stays interpreted.

**TextMate single-wasm benchmark (2027-01-01).** With `vscode-textmate/wasm`
loading (Slag `654c8f94`, prelude `crypto` global, Korvid `512b1e3`), both
language-stack variants were measured on one workload: the four-rule demo
grammar (`keywords`/`strings`/`numbers` with live `\b` boundaries), 2000
`tokenizeLine` calls on the 70-character
`  const value = someObject.property + 42; // a typical source line` and on
the 21-character match-heavy line `if (x) return "hi" + 42`, in
`scratch/wasm-eh-probe` (`vscode-textmate/wasm`) and `scratch/wasm-probe`
(JS `vscode-textmate` + `vscode-oniguruma`), release
`korvid test --filter bench` on Windows; Node 24 on the same two packages and
scripts (`scratch/wasm-eh-probe/tests/bench.test.js`,
`scratch/wasm-probe/tests/bench.test.js`):

| Measurement (2000 calls, ms) | `vscode-textmate/wasm` | JS `vscode-textmate` + `vscode-oniguruma` | Node 24 (wasm / JS) |
|---|---:|---:|---:|
| module load (`loadWASM`) | 44–46 | 51–59 | 2 / 16 |
| grammar load (`loadGrammarWithConfiguration`) | 276–314 | 1–42 | 4 / 1 |
| typical line, state to state (2nd pass) | 965–978 | 438–450 | 11 / 8 |
| match-heavy line, fresh `INITIAL` | 650–658 | 946–992 | 14 / 13 |
| floor: one never-matching rule, typical line | 734–767 | 241–279 | — |
| fixed per-call cost (empty line, floor grammar) | 348 | 221 | — |

Both stacks return the same seven scopes on the check line. Observations:

- The wasm entry is ~2× slower than the JS + oniguruma path on the typical
  line, ~1.5× faster on the match-heavy line, and its grammar load is
  ~7–300× slower (276–314 ms vs 1–42 ms; the wasm entry compiles the
  grammar's rules inside the module). `tokenizeLine2` (packed token ids
  without the per-call JSON the wrapper parses) is no faster (wasm 948–962
  ms, JS 482–502 ms), so the wrapper's JSON parse is not the cost.
- Subtracting the fixed per-call cost (empty line) from the floor line shows
  the per-line regex scan is ~15× slower in the wasm entry (~0.19 ms vs
  ~0.012–0.03 ms for one 70-character scan), which accounts for the whole gap
  on the typical line: the wasm entry carries its own Oniguruma inside the
  module (`vscode-textmate`'s Rust build), and Slag executes that module's
  scanning slower than `onig.wasm`'s. Next investigation if the wasm entry is
  to be preferred for tokenization: why its scan loop is ~15× slower than
  `onig.wasm`'s under the same wasm engine.
- The earlier recorded `tokenizeLine` × 2000 figure (171–211 ms) was measured
  with the `timing.test.js` grammar whose `\b` patterns had become literal
  backspace characters in the JS string (keywords and numbers never matched;
  only the strings rule scanned). The table above uses the live four-rule
  grammar and supersedes it.

**Inlining `charCodeAt` on leaf strings (Slag `bb1f5c0b`, 2027-01-02).**
The encoder class's `e.charCodeAt(n)` loop called the narrow `CharCodeAt`
helper once per code unit (`JIT_HELPER_STATS`). `JsString`'s layout is now
frozen for the JIT (`#[repr(C, u8)]`; `Flat` carries an explicit `(ptr, len)`
pair in a `#[repr(C)]` payload), and both JIT tiers read a leaf string's code
unit inline (`Flat`/`Small`; ropes and sliced views fall back to the helper).
The result is exact for every `ToIntegerOrInfinity` edge case (tests in
`crates/jit`). Measured with the same-binary `SLAG_CHAR_CODE_AT=0` A/B seam:

- `utf8 class` × 2000 (warm, `scratch/wasm-probe` `timing.test.js`): 13.5–14
  ms → 13 ms (~5%), and `JIT_HELPER_STATS` no longer reports `CharCodeAt` from
  the compiled constructor.
- a tight charCodeAt loop (`ccat_ab.js`, 210k calls): 3 ms → 2 ms.
- standalone `class s x2000` (`slag.exe`): 21 ms → 18 ms warm.

No measurable change on `tokenizeLine` / `new OnigString` in the
`vscode-textmate/wasm` benchmark (both arms within noise), so the charCodeAt
helper was only a small share of the encoder constructor: after this change
the encoder class alone is 13–14 ms and `new OnigString` 24–28 ms per 2000
calls (~46–50 ns per character) against Node's 1–2 ms and 2–3 ms. The
remaining cost is the constructor's rest (three typed-array allocations per
call, typed-array element stores in the encoder, `HEAPU8.set`), not the
code-unit read. Re-measuring the 2027-01-01 single-wasm table on the same host
today (Slag `bb1f5c0b`): the JS + `vscode-oniguruma` path and the wasm entry's
match-heavy/empty-line rows match the recorded ranges within ~10% (JS typical
line 469–506 ms, keyword line 1015–1119 ms), while the wasm entry's
typical-line state-to-state rows came in at 903–948 ms first / 1325–1464 ms
second (vs 965–978 recorded). The `SLAG_CHAR_CODE_AT` A/B was identical on
those rows, so the shift is host variance, not this change.

**Small-buffer heap backing and inline `String.length` (Slag `837bb722`,
2027-01-02).** Two more costs from the encoder constructor:

- Under `workers` (Slag's CLI/runtime build and any embedder that enables
  `slag/workers`) every non-empty `ArrayBuffer` / typed array backed its bytes
  with a `VirtualAlloc` reserve + commit pair (~2.3 µs on Windows), so
  `new Uint8Array(70)` x20000 cost ~3.2 µs per allocation. `byteblock` now puts
  blocks whose capacity is at most 4 KiB in one heap allocation of zeroed
  8-byte words (`SLAG_BB_HEAP_LIMIT` overrides the threshold, `0` restores the
  reservation path); large and resizable blocks keep the reserved range with
  page-on-demand commit. Measured crossover of `new Uint8Array(n)` x20000: heap
  wins through 2 KiB (34 ms vs 47 ms), ties at 4 KiB, loses from 8 KiB
  (88 ms vs 50 ms). Korvid does not enable `slag/workers` (its `SharedBuffer`
  is the single-thread `Rc<RefCell<Vec<u8>>>`), so this only affects
  `workers`-enabled builds for now; it becomes relevant to Korvid once
  `SharedArrayBuffer` sharing across worker realms enables the feature.
- `s.length` on a leaf `String` (`Flat`/`Small`) now reads the length inline
  from the frozen `JsString` layout in both tiers; ropes and sliced views keep
  the helper (`SLAG_STRING_LENGTH=0` selects the previous helper-only lane). A
  tight `i < s.length` loop of 140k reads drops from ~2 ms to ~1 ms.

Standalone same-binary A/B on `slag.exe` (release, Windows, `workers`
enabled): `new Uint8Array(70)` x20000 ~65 ms → ~22 ms (3.2 µs → 1.1 µs each);
encoder class x2000 warm 17–19 ms → 9–12 ms; `new S(line)` x2000 44–46 ms →
35–37 ms first round, 14–21 ms steady. In the Korvid probe
(`scratch/wasm-probe`), only the inline `charCodeAt` from `bb1f5c0b` shows up
(`SLAG_CHAR_CODE_AT=0`: `new OnigString` x2000 27–30 ms → 24–27 ms, `utf8
class` x2000 warm 14–15 ms → 13–14 ms); `SLAG_STRING_LENGTH=0` is identical
and the `SLAG_BB_HEAP_LIMIT` seam is inert (non-`workers` build). The encoder
constructor still costs ~13–14 ms per 2000 calls (~6.5–7 µs each) against
Node's 1–2 ms for the class and 2–3 ms for `new OnigString`; what remains is
the byte-length loop, the typed-array element stores, the per-buffer
allocations still made in `new Uint8Array` and the per-instance property
writes.

**Related Slag fix (`a14bc73b`).** While measuring this, a certified-body
divergence turned up: a block-scoped `let`/`const` read before its declaration
(the scope's own TDZ read) threw `ReferenceError` on the first execution but
returned the previous execution's value when a loop, `switch`, `do`/`while` or
`for`/`of` re-entered the block. The report is
`slag/.agents/notes/issue-stale-tdz-loop-reentry.md`; the fix adds
`Step::ResetTdz`, emitted at the entry of a block that has such a read (and at
`switch` entry), so a block with no TDZ read pays nothing. A second
certified-body divergence surfaced in the same test pass: a closure capturing
a lexical declared in a `while` or `do`/`while` body saw the last iteration's
value (the scan never marked those bodies as loop bodies, so the capture never
bailed). Slag `c2884110` fixes it; Korvid pins both.

**Size observation.** Payload growth from a bytes module is small: in a minimal
project the snapshot payload is 1,972,493 bytes with no packages and 2,470,417
bytes with `onig.wasm` (466,610 bytes) — about 6.6% overhead over the raw wasm,
so the compiled bytes module is already stored compactly (the bulk of a payload
is the compiled prelude, not the module). Debug `korvid check` of that project
takes ~1.7 s (release 0.16 s). Compacting the generated
`Uint8Array.from([...])` source would therefore save source-parse time in debug
builds, not snapshot size, and is the lowest-priority item below.

**Actionable follow-ups from the spikes:**

1. ~~Make host-installed functions (at least `console.*`) expose the normal
   function surface~~ — done in the prelude; keep the regression test.
2. ~~Decide CJS named-import handling~~ — decided in
   [ADR 031](adr/0031-commonjs-named-imports.md): default-only CommonJS plus
   explicit wrappers/adapters.
3. ~~Add UTF-16LE decoding to `TextDecoder`~~ — done (oniguruma 2.x can now
   use it; VS Code's pinned 1.7.0 did not need it).
4. ~~Add compatibility fields for common Node/browser probes~~ — done for
   `navigator.userAgent` and `navigator.platform`; revisit when the DOM/CSS
   layer defines its browser identity.
5. Build the Node socket stack after `node:stream`, `node:zlib`, `node:crypto`
   and `node:querystring`: `net`, `tls`, `http`/`https` (proposal in
   [node-sockets.md](node-sockets.md)); keep these demand-driven via real
   package cases.
6. ~~Report the Slag closure-scoping bug reproduced by `@xterm/headless`'s
   UMD `_setupOptions`~~ — fixed upstream in Slag `d9104e9`; Korvid now pins that
   revision and the UMD build passes without a wrapper.
7. Wire the host-owned DOM/layout spike into `crates/korvid` behind an opt-in
   boundary and add Slag/GPUI text measurement, events and readback tests.
8. WASM follow-ups from the verification spike: ~~compile indirect-call bodies
   whose declared type cannot reach a host~~ (Slag `df84125c`) and ~~let
   compiled frames call an external host synchronously~~ (Slag `1ef56836`:
   `wasm::HostCall` driver — Oniguruma now compiles 209/209 bodies);
   ~~`TypedArray.prototype.copyWithin` as one byte block~~ (Slag `3c5adbaf`;
   this was the real `findNextMatchSync` cost, via `emscripten_memcpy_big` =
   `HEAPU8.copyWithin`); ~~resolve live lexical shadowing in certified bodies~~
   (Slag `64d4d035`: a shadowing declaration gets its own scratch frame slot
   and references inside its scope resolve to it; Slag `e416d9cb` adds the
   forward-reference bail that certifying those bodies exposed; Slag
   `0a54e130` gives a lexical that shadows an environment read the same
   shadow-slot treatment); ~~decode and
   validate legacy exception handling (`try`/`catch`/`catch_all`/`delegate`/
   `rethrow`) in Slag's wasm crate to unblock `vscode-textmate/wasm` and other
   Rust-emscripten builds~~ (Slag `654c8f94`: decoded and rewritten into
   `try_table` form at decode; `vscode-textmate/wasm` now loads and tokenizes);
   ~~add a Web Crypto `crypto` global to the prelude (emscripten's `randomFill`
   aborts without it)~~ (`getRandomValues`/`randomUUID` plus the `subtle`
   subset: SHA-1/256/384/512 digest and HMAC keys, installed only when
   absent); ~~inline `charCodeAt` on leaf strings in compiled loops (Slag
   `bb1f5c0b`: the JIT reads a `Flat`/`Small` receiver's code unit inline;
   `utf8 class` × 2000 warm 13.5–14 → 13 ms, a tight loop 3 → 2 ms, no
   change on `tokenizeLine`)~~; ~~heap-back small byte blocks and inline
   `String.length` (Slag `837bb722`: `new Uint8Array(70)` x20000 3.2 → 1.1
   µs per allocation on `workers`-enabled builds, a tight `s.length` loop
   2 → 1 ms; in Korvid only the `charCodeAt` inline is visible, the
   `workers`-only heap path and the loop-bound `.length` are within noise
   in the probe)~~;
   compact the generated bytes-module source
   (debug parse time only — snapshot overhead is already ~7%); next
   performance target: the encoder constructor's remaining cost (~6.5–7 µs
   per call vs Node's ~0.5–1 µs) — the byte-length loop, the typed-array
   element-store gate, the per-buffer allocations still made in
   `new Uint8Array` and the per-instance property writes.
9. Decide the package rule for a `module` field that resolves to the same file
   as `main` (keep it CommonJS) and let a non-literal `require` in a package
   fail at runtime rather than at compile time; then revisit
   `@vscode/vscode-languagedetection` (TensorFlow.js environment shims and a
   model-asset loader).

## Risks and open questions

- **Target ambiguity is the biggest risk.** "Take over from Electron" can mean
  a browser compatibility layer (option C), an embedded web engine (option A)
  or a better native app platform (option D). These lead to very different
  investments; choose explicitly and define the compatibility corpus before
  building.
- **Translation-layer scope and performance.** A DOM/CSS layer is a scoped
  browser engine. Synchronous layout reads, CSS fidelity, contenteditable/IME,
  canvas and dense Monaco/xterm mutations can consume the project if they are
  not constrained by a target and measured per milestone.
- **Security model.** VS Code extensions are arbitrary code with Node/process/
  network access. Korvid's current capability model is compile-time and
  app-scoped, not a runtime extension permission system. An extension host
  needs its own boundary and permission story.
- **Performance.** Keeping all JS on the UI thread is not viable for a
  workbench plus language services. Worker/process support must land before
  measuring editor/extension performance.
- **Snapshot/startup size.** Adding Node stdlib and web APIs grows the snapshot
  payload; incremental, demand-driven modules are required (see the browser API
  plan in `react.md`).
- **Platform packaging.** A second runtime/process, native addons, PTYs,
  signing, updates and crash reporting must work on Windows, Linux and macOS
  without turning every app into a platform engineering project.
- **Webviews and marketplace terms.** A VS Code-compatible product must decide
  what extension sources, marketplace access and webview isolation mean for
  its distribution. This is not only a runtime question.
- **Licensing/compatibility of reused code.** Pure JS/WASM components from VS
  Code and its dependencies can be reused under their licenses, but a port
  must track notices and avoid assuming proprietary services or marketplace
  access.

## Recommended next steps

1. The DOM/CSS translation layer boundary is accepted in [ADR 030](adr/0030-dom-css-compatibility-layer.md);
   keep the native shell + service-host path (option D) as the companion track
   and shared runtime foundation.
2. The first spikes and follow-up fixes are complete (see "Spike results"):
   console wrapping, ADR 031, `node:stream`, UTF-16LE/navigator compatibility,
   the host-owned layout spike, the Slag closure-scoping fix behind the
   `@xterm/headless` UMD build, `node:zlib`, `node:crypto`, and the Node
   socket stack (`net`/`tls`/`http`/`https`, WebSocket/EventSource, keep-alive
   agents, `async_hooks` context propagation, proxy/cookie package
   acceptance, WASM language packages — Oniguruma/TextMate tokenization and
   Tree-sitter parsing). Next: native-addon libuv event loop work, or the WASM
   performance/EH follow-ups above if a language stack is on the critical path.
3. Phase 1 of the DOM/CSS layer is complete: the host-owned tree in
   `crates/web`, the opt-in `"korvid/dom"` bridge and wrappers
   (`crates/korvid`), and the GPUI integration (`domView()` root element, paint
   element, GPUI text measure, window resize, host-side hit testing, pointer/
   key/focus routing and repaint scheduling) are implemented and covered by
   headless and GPUI `test-support` tests. Phase 2 slice 1 is implemented too:
   CSS custom properties with `var()` substitution and computed-value rules,
   scrollable overflow (clamped offsets, content metrics, scroll translation in
   paint/hit test/`getBoundingClientRect`, `scrollTop`/`scrollLeft`/
   `scrollTo`/`scrollBy`/`scrollIntoView`), GPUI wheel routing with a host
   default scroll and synchronous `wheel`/`scroll` events, and
   `NodeList`/`HTMLCollection` with `item()`. Phase 2 slice 2 is implemented
   too: `MutationObserver` (records built in JS after each wrapper mutation,
   microtask delivery) and `ResizeObserver` (host-computed sizes on layout
   flushes, GPUI prepaint delivery before paint with an 8-round per-frame cap,
   coalesced microtask drain headless). Phase 2 slice 3 completes phase 2:
   axis-aligned `transform`/`transform-origin` (`translate*`/`scale*`; rotation,
   skew, matrix and 3D functions are rejected with a named parse warning because
   GPUI paints axis-aligned quads only), transformed paint/hit testing/bounds,
   and a simplified `z-index` stacking order shared by paint and hit testing.
   Phase 3 slice 1 adds the `<canvas>` element and a 2D context prototype: the
   element sizes from its `width`/`height` attributes (default 300×150,
   CSS sizes win per axis), `getContext("2d")` records a display list
   (`fillRect`/`strokeRect`/`clearRect`, `beginPath`/`moveTo`/`lineTo`/
   `closePath`/`rect` + `fill`/`stroke`, `fillText`/`measureText`, with
   `save`/`restore` and `translate`/`scale` state) through the
   `domCanvasOp` bridge, and the DOM window paints it scaled onto the CSS
   content box, clipped to it and listed in `domPaintList` as a `canvas` item.
   The display-list approximations (`clearRect` drops fully contained ops,
   stroke/baseline/text-scaling rules) and the omitted surfaces (`rotate`,
   arcs, curves, images, gradients, `strokeText`, `HTMLCanvasElement`,
   WebGL) are recorded in [`dom-layer.md`](dom-layer.md) "Phase 3" and ADR 030
   amendment log. Phase 3 slice 2 landed the multi-line text-editing/IME
   prototype: the host-owned `web::TextEditModel` (selection, word/visual-line
   movement, IME composition, visual layout and caret/selection geometry),
   `<textarea>` and plain-text `contenteditable` editing where the host model
   is applied to the DOM through JS (`beforeinput`/`input`, resync after an
   `input` listener rewrite, `beforeinput` cancellation restores the model),
   typing/IME through GPUI's `EntityInputHandler` (`DomEditorInput`),
   editing-default key handling (Backspace/Delete/Enter/arrows/Home/End,
   Shift selection, Ctrl/Cmd+A/C/X/V with the clipboard), caret/selection/
   composition overlay painting, and the JS `contentEditable`/
   `isContentEditable`/`value`/`defaultValue`/`selectionStart`/
   `selectionEnd`/`selectionDirection` surface with textarea UA defaults
   (`pre-wrap`, monospace, border/padding and a 300×48 default box). The
   omissions (no undo/redo, rich `contenteditable`, `<input>`, form
   submission, `selectionchange`/`Selection` API, drag-select, click caret
   placement, caret blink, caret-into-view scrolling or accessibility) are
   recorded in [`dom-layer.md`](dom-layer.md) "Phase 3" and the ADR 030
   amendment log. Next: assess the layer against Monaco/xterm's text-editing
   assumptions (IME, clipboard, selection model), then phase 4 browser
   services/target run or hardening. The first real-package target probe
   (`@xterm/xterm`, `@xterm/addon-fit`, `monaco-editor` against
   `"korvid/dom"`) is recorded in [`dom-probe.md`](dom-probe.md), with the
   observed blockers and the ranked phase 4 gap list.
4. Continue the process/worker work from
   [ADR 032](adr/0032-process-worker-model-and-ipc.md) (`worker_threads`,
   `child_process`/`fork`/IPC, `[capabilities] process`): worker threads,
   child processes, source-bundle fork IPC, sync spawn/exec variants, Unix
   signal listeners, process-tree teardown, Windows job objects, Windows
   named-pipe IPC, worker young-generation limits and `SharedArrayBuffer`
   sharing across worker realms have landed; handle passing over fork IPC is
   an explicit `ERR_INVALID_HANDLE_TYPE` error.
5. Start the P0 Node stdlib work using real package acceptance cases; this work
   is shared by options C and D.
