# Korvid plan

**Korvid** packages GPUI applications written in JavaScript on the Slag engine.
The name is intentionally decoupled from Slag ([ADR 001](adr/0001-name-korvid.md);
[naming research](naming.md)). Two deliverables share one runtime:

1. **Bindings** (`crates/korvid`, JS module `"korvid"`) — GPUI bound to Slag
   through the embedding API, with a hand-written API contract in
   [`types/korvid.d.ts`](../types/korvid.d.ts). Design:
   [`docs/bindings.md`](bindings.md).
2. **CLI** (binary `korvid`, crate `cli`) — packages a project's JS,
   WASM and assets into a single executable. A project either uses the stock
   runner (prebuilt and embedded in the CLI; no Rust toolchain) or carries a
   host plugin (a root `Cargo.toml` whose `#[korvid::plugin]` crate Cargo builds
   into a host; the same snapshot is appended afterwards). Design:
   [`docs/cli.md`](cli.md).

Both paths produce the same artifact: `[runner executable][payload][footer]`.
The payload is target-independent and appended after the runner is built, so
iterating on JS never recompiles Rust.

```mermaid
graph LR
    P["Project (JS, WASM, assets, optional Cargo.toml)"] --> C["korvid CLI"]
    C --> S["Snapshot payload"]
    C --> R["Runner (embedded stock / cargo-built plugin host)"]
    S --> A["dist/app (runner + payload + footer)"]
    R --> A
    A --> G["GPUI window + Slag runtime"]
```

## Proposed workspace

```text
crates/
  korvid/          # bindings library: host, JS prelude, runner runtime, HostPlugin/HostBuilder
  glob/            # include-glob patterns shared by the CLI and runtime disk source
  contract/        # Rust-owned JS API schema generating types/korvid.d.ts
  macros/          # `#[korvid::plugin]` proc macro exporting `korvid_plugin()`
  runner/          # packaged-only runner binary compiled at CLI build time (ADR 023)
  cli/             # `korvid` CLI
types/korvid.d.ts  # JS API contract (source of truth for the bindings)
docs/               # plan, design proposals and ADRs
examples/           # fixture apps (counter, assets, input, list, host with plugin crate, react, typescript)
```

A crate is created when its first real content exists: `korvid` landed in M0;
`runner` and `cli` land with the CLI milestone; `macros` landed with host
plugins (ADR 015); `glob` landed with the disk source (ADR 016); `contract`
landed with the generated JS contract schema (ADR 018).

Dependencies: Slag at
`rev = "d618111ba27207b6e538db4c90edb4dc43a3788f"`, GPUI `0.3` through the
per-target `gpui_platform_*` backend crates, Rust `1.100.1` ([ADR 009](adr/0009-runtime-stack.md),
[ADR 010](adr/0010-direct-gpui-platform-backends.md)).

## Decisions (accepted)

| ADR | Decision |
|---|---|
| [001](adr/0001-name-korvid.md) | The project is named Korvid (decoupled from Slag) |
| [002](adr/0002-entry-contract.md) | The entry module exports `main(app)` as its default |
| [003](adr/0003-async-open-window.md) | `openWindow` mirrors GPUI's async `open_window` |
| [004](adr/0004-state-model.md) | Component-local hooks and an auto-tracked shared `Entity` |
| [005](adr/0005-basic-runner-matrix.md) | Basic mode embeds runners for the supported target matrix; no signing in v1 |
| [006](adr/0006-js-module-resolution.md) | Relative ES modules plus the built-in `korvid` module; no npm resolution |
| [007](adr/0007-snapshot-format-v1.md) | Snapshot format v1: 64-byte footer and payload table |
| [008](adr/0008-shared-runner-layout.md) | Basic and full modes share one runner/snapshot layout (superseded by ADR 015) |
| [009](adr/0009-runtime-stack.md) | Runtime stack: Slag pin, GPUI 0.3 and workspace boundaries |
| [010](adr/0010-direct-gpui-platform-backends.md) | GPUI backends are selected per target, not through `gpui_platform` |
| [011](adr/0011-headless-js-tests.md) | Headless JS tests run on the host runner via the `"korvid/test"` module |
| [012](adr/0012-native-single-line-text-input.md) | Single-line `input()` backed by GPUI `EntityInputHandler` |
| [013](adr/0013-accessibility-properties.md) | Accessibility properties on interactive elements |
| [014](adr/0014-virtualized-uniform-list.md) | Virtualized lists with `uniformList` |
| [015](adr/0015-host-plugins-replace-build-modes.md) | Host plugins replace the basic/full build modes |
| [016](adr/0016-disk-execution-and-live-reload.md) | Run and dev execute from disk; dev reloads the realm in process |
| [017](adr/0017-compiled-slag-snapshots.md) | Build compiles JavaScript to a Slag snapshot before embedding |
| [018](adr/0018-rust-owned-js-contract-schema.md) | The Rust contract schema generates `types/korvid.d.ts` |
| [019](adr/0019-state-preserving-dev-reload.md) | Development reload preserves data-only hook, keyed-entity, input and focus state across the realm swap |
| [020](adr/0020-capability-backed-storage.md) | Web Storage is an app-scoped, manifest-capability-backed store (`localStorage` persisted, `sessionStorage` in memory) |
| [021](adr/0021-network-capability-and-fetch.md) | Network access is a manifest capability (`[capabilities] net`, disabled by default) gating an async buffered `fetch` with host allowlists and per-hop redirect checks |
| [022](adr/0022-module-hot-replacement-and-fast-refresh.md) | Module hot replacement is a development-only Slag module-graph operation with React Fast Refresh on top |
| [023](adr/0023-two-runners-and-in-process-dev.md) | Packaged runner is compiled at CLI build time for host and cross targets; stock `run`/`dev`/`test` run in the CLI process; host plugins cross-compile |
| [024](adr/0024-dynamic-plugin-loading-for-dev.md) | Dynamic plugin (`cdylib`) loading is an optional, dev-only path for host plugins |
| [025](adr/0025-in-process-typescript-erasure.md) | TypeScript is erased in process by a shared OXC-based `ts` crate; no type checker, original `.ts` paths stay module keys |
| [026](adr/0026-npm-dependencies.md) | npm dependencies, `korvid.lock` and `[npm]` policy are owned by `korvid.toml`; an in-process installer populates a Cargo-like global cache and precomputed resolved import table; root `package.json` is an explicit one-way import source |
| [030](adr/0030-dom-css-compatibility-layer.md) | An opt-in host-owned DOM/CSS compatibility layer over GPUI for a scoped browser-oriented target; no web engine embed, existing capabilities stay authoritative, Node/extension host is separate |
| [031](adr/0031-commonjs-named-imports.md) | CommonJS modules remain default-only; named imports are mediated by explicit wrappers/adapters, with no static named-export synthesis |

## Remaining open questions

- **Plugin module validation**: with no manifest module list, `check` accepts
  bare specifiers when the project carries a host plugin; decide whether
  inspecting the plugin can restore early diagnostics.
- **`run` after `build`**: `run` is currently an alias for `dev --no-watch`
  and always runs source; revisit whether a fresh `dist/` build should be
  preferred.
- **`fs` defaults and capabilities**: full fs access by default versus opt-in
  per project; the first additional capability beyond `fs`.
- **TypeScript React template**: `korvid init --template typescript`
  scaffolds the typed counter app; decide whether to add a `.tsx` React
  template variant as well.
- **Runner variants**: whether lighter embedded runners (JIT off) are worth
  prebuilding.
- **Text input follow-ups**: multi-line (`textarea`), word navigation, undo/redo,
  composition underlines and controlled selection.
- **Signing/notarization**: platform signing is implemented in
  [ADR 028](adr/0028-platform-signing.md) (macOS ad-hoc/Developer ID, opt-in
  Windows Authenticode); notarization and app-bundle packaging remain open.
- **Test runner conveniences**: `korvid test --filter <text>` is implemented;
  watch mode, async test timeouts and snapshot testing remain open.
- **npm dependencies and `package.json` import**: accepted as
  [ADR 026](adr/0026-npm-dependencies.md); implementation tracked in
  [`docs/dependencies.md`](dependencies.md) (ESM packages first; the CJS
  layer and React from npm are follow-up phases).

## Milestones

| # | Outcome |
|---|---|
| 0 | Decisions locked in ADRs; scaffolding (AGENTS/CONTRIBUTING, config, type contract) in place. |
| 1 | Bindings spike (M0 in `bindings.md`): host bootstrap, one window, `div`/text/styles, `onClick`, `useState`, job pump, d.ts skeleton. Creates the Cargo workspace and makes the Justfile gates runnable. |
| 2 | Bindings core (M1): style surface, `h()` components, keys/ids, `Entity`, interaction states, focus/key events, app/window handles. |
| 3 | CLI basic mode: manifest, snapshot/footer format, runner embedding pipeline, `init`/`check`/`build`/`run`/`dev`, counter fixture. |
| 4 | Bindings M2: assets, `img`/`svg`, canvas, error reporting, headless test renderer, API surface + `tsc` checks. |
| 5 | CLI full mode: generated host crate, `HostBuilder`, Cargo build caching, user host crate example. |
| 6 | Rich apps (M3): text input/IME, accessibility, virtualization, animations, actions/keymaps, DevTools; test runner watch/filters and cross-target matrix. |
| 7 | Host plugins and disk development: `HostPlugin` trait + `#[korvid::plugin]` discovery, generated host binary, `run`/`dev`/`test` from a disk source, in-process realm reload with reused windows. |
| 8 | Compiled build: Slag module snapshot work upstreamed and pinned; `build` embeds a compiled realm snapshot and the payload no longer ships JS sources. |

**Status (2026-12-27):** M0, M1, the bindings half of M2, CLI basic mode and
CLI full mode are done. Bindings live in
`crates/korvid`: the full `Style` method surface,
`div`/`hFlex`/`vFlex`/`text`/`h`, component-local hooks (`useState`,
`useReducer`, `useRef`, `useMemo`, `useCallback`, `useEffect`), contexts, the
entity store (`createEntity`), interaction state styles
(`hover`/`active`/`focus`/`focusVisible`/`groupHover`), all event types in the
contract, focusable elements with focus/blur bridging, the `openWindow`
promise, the `App`/`Window` handles (including clipboard), the job pump and
console routing, snapshot assets (`assets.read/readText/has/list` and a GPUI
`AssetSource`), `img`/`svg` elements, `canvas` with `path()` custom painting,
and `korvid::Headless` (the display-free test renderer: launch, render,
dispatch, click). Every runtime name in `types/korvid.d.ts` is implemented and
covered by the API-surface, type-check and prelude tests; `examples/counter`, `examples/assets`, `examples/input`, `examples/list` and `examples/typescript`
are the fixture apps, each with a `korvid.toml`. The
basic-mode CLI is in place: `crates/cli` implements the strict `korvid.toml`
manifest, include globs and file collection, snapshot payload/footer encoding
(round-tripped through `korvid::snapshot` by conformance tests), the
`KORVID_RUNNERS_DIR` embedding build script, and `init`/`check`/`build`/`run`/
`dev`/`doctor`/`clean` with exit codes; `crates/runner` is the embedded host
binary. `build`/`run`/`dev` were verified end to end with an embedded host
runner. Full mode is in place too: `korvid::HostBuilder` (globals, host
modules, launch hooks), the generated standalone host crate under
`target/korvid/host`, `[full]` manifest validation and host-module gating,
Cargo build caching with `dev`/`release` profiles, host-source watching in
`dev`, and `examples/host` (a project with its own Rust crate) as the
end-to-end fixture. `build --mode full` compiles the host crate once and only
re-runs Cargo when the host crate or `[full]` inputs change. `korvid test` and
the built-in `"korvid/test"` module are in place: `test`, `expect`, `render`
and `dispatch` on isolated headless test windows, discovery of
`*.test.js`/`*.test.mjs` plus `tests/**` helpers in a test snapshot, test-mode
runs through the embedded runner (basic) or dev host (full, with host
extensions), `check` validation of test modules, and fixtures in
`examples/counter/tests`, `examples/host/tests`, `examples/input/tests` and
`examples/list/tests`.
Single-line text input (`input()`) is also in place: controlled and
uncontrolled values, placeholder and disabled state, `onInput`/`onSubmit`
payloads with UTF-16 selection offsets, native typing and IME through GPUI's
`EntityInputHandler`, selection/caret painting with horizontal scrolling,
clipboard shortcuts, and editing/navigation keys, covered by editing-model
unit tests, prelude contract tests and real-keystroke GPUI integration tests.
Accessibility properties are in place as well: `role`, `accessibilityId`,
`ariaLabel`/`ariaDescription`/`ariaKeyshortcuts`, the state/value/numeric/set
ARIA setters and `ariaOrientation`/`ariaLevel`, mapped to AccessKit through
GPUI's `StatefulInteractiveElement`, with `input()` defaulting to the `textbox`
role and live value/placeholder; accessibility actions via `onA11yAction` are
wired to `accesskit::Action` with an `{ action, data }` event payload; covered
by prelude contract tests, converter unit tests and an AccessKit tree test.
Virtualization is in place via
`uniformList()`: GPUI's `uniform_list` renders only the visible range through
`__korvid_render_item`, keeping item component hooks and entity dependencies
while rows are visible, with `examples/list` as the fixture. The remaining M3
bindings work is actions/keymaps, animations, menus/dialogs/notifications,
drag and drop, DevTools, and the text-input/accessibility/list follow-ups,
plus optional test-runner conveniences.

Accepted after this status: [ADR 015](adr/0015-host-plugins-replace-build-modes.md) removes the `basic`/`full` modes in favour of stock runners and host plugins, [ADR 016](adr/0016-disk-execution-and-live-reload.md) moves `run`/`dev`/`test` onto a disk source with in-process reload, and [ADR 017](adr/0017-compiled-slag-snapshots.md) makes `build` compile JavaScript to a Slag snapshot. ADR 015 and ADR 017 are implemented: `crates/korvid` exposes `HostPlugin`/`NullPlugin`, `crates/macros` provides `#[korvid::plugin]`, the CLI discovers a root-`Cargo.toml` plugin crate and builds a generated host under `target/korvid/host/` with `target/korvid/plugin` as its Cargo cache, `[build].mode`/`[full]`/`--mode` are removed with plugin-discovery diagnostics, and bare imports are accepted when a plugin is present; `korvid build` embeds a compiled Slag realm snapshot (payload format v1 reshaped in place, `program_len` section, no JS file entries), `check` runs the compile step with named refusals for build-time host calls, host modules are carried as placeholders forwarding to `__korvid_host_modules`, and the runtime restores the program before launch; the Slag additions landed upstream at `baa9810b`. ADR 016 is implemented too: `run`/`dev`/`test` read the project from disk via `KORVID_DISK_CONFIG` (`korvid::disk::DiskConfig`), `KORVID_PAYLOAD_FILE` is gone, the runner watches included files in process and reloads the Slag realm with reused GPUI windows (a failed reload keeps the previous realm; `Shared::reload` is the seam), and the CLI restarts the process only for manifest/plugin changes. `crates/glob` shares the include-glob implementation between the CLI manifest and the disk source. A React custom renderer is in place as an opt-in built-in module: `"korvid/react"` provides the `react-reconciler` host config, per-window React roots, descriptor serialization, synthetic capture/bubble events with priorities, focus/input/ARIA mapping, Suspense hide/unhide, ref measurement (`window.elementBounds`/`window.measure` plus `getBoundingClientRect`/`measure`/`measureInWindow`) host-element portals (`createPortal` with overlay styling through normal layout props), DevTools hook injection (`injectIntoDevTools`) and `uniformList` item roots, while React itself stays supplied by the app (`examples/react` and `korvid init --template react` declare npm `[dependencies]` with pinned `korvid.lock` files; tooling decisions and the TypeScript workflow are in `docs/react.md`, steps 0–4 done plus Suspense, measurement, portals, the DevTools hook, uniformList and performance validation from step 5). State-preserving development reload is implemented too (ADR 019, `docs/hot-reload.md`): successful reloads carry data-only hook slots (`useState`/`useReducer`/`useRef`), keyed entities (`createEntity(initial, { key })`), and host input/focus state for reused windows and element ids across the realm swap, while derived values, effects, unkeyed entities and React reconciler state reset; React apps keep application state in keyed entities with `useSyncExternalStore` (shown by `PersistentPanel` in `examples/react`), while arbitrary React hook state remains on the future Fast Refresh/module hot-replacement track. Failed dev reloads show an in-window error overlay over the still-running app and clear it on the next successful reload. ADR 018 is implemented too: `crates/contract` owns the JS API contract schema in Rust (`korvid.rs`), `cargo run -p contract` generates `types/korvid.d.ts`, `just types` checks the generated file and runs `tsc`, and a prelude conformance test compares the schema's `Style` methods with `prelude.js` and `convert.rs`. ADR 023 is implemented too: `crates/korvid/src/dev.rs` hosts stock `run`/`dev`/`test` in the CLI process (the CLI manifest watcher pushes `DiskConfig` reloads and `Shared::spawn_watcher` restarts the disk watcher with new include globs), `crates/runner` is the packaged-only entry, generated plugin hosts expose `host` and `host-dev` bins (with `KORVID_DISK_CONFIG`/`KORVID_TEST` only across the plugin process boundary), and `crates/cli/build.rs` compiles the runner at CLI build time into `target/korvid/runner-build` with no `KORVID_RUNNERS_DIR` or `just runner`; cross-compilation from Windows to Linux was verified with Zig and a sysroot, while macOS and Windows cross targets remain open. ADR 024's dev-only dynamic plugin loading prototype is implemented: `crates/plugin` (`korvid-plugin`, std-only C-ABI + safe trampolines + `export_plugin!`), `korvid::dynamic` behind the CLI-enabled `dynamic-plugin` feature (fingerprint verification, `libloading` loader, host value ops, `DynamicPlugin` factory), `korvid::dev::run_app_with_factory`, the CLI-generated `target/korvid/host-dylib` cdylib wrapper with `--dynamic-plugin` on `dev`/`run` (falling back to `host-dev` on missing ABI or initial build/load failure), versioned loaded copies under `target/korvid/plugin-dylib/loaded/`, and reload through `Shared::reload` while old libraries stay mapped; integration tests build real cdylibs and cover globals, modules, launch hooks, reload, wrapper symbol export and fingerprint rejection. Packaged builds and `korvid test` remain on the static hosts. The ignored measurement test (`crates/cli/tests/dynamic_bench.rs`, run by `just test-long`) records debug Windows timings with the optional-static-feature layout: cold dynamic cdylib ~1.1 s vs `host-dev` ~70.2 s, warm rebuild ~0.9 s vs ~6.4 s, and fresh library load+register ~28-42 ms. A plugin now writes one `korvid_plugin::Plugin` implementation for both hosts: `korvid` adapts it through a blanket `HostPlugin` implementation (`plugin_bridge`) and `export_plugin!` generates the static `korvid_plugin()` constructor.

Subsequent status: development reloads now use filesystem notifications and show
failed reloads in an in-window overlay; `ResizeObserver` is available for host
nodes/refs; and Web Storage is implemented as a manifest capability (ADR 020,
`[capabilities] storage` with persistent `localStorage` and in-memory
`sessionStorage`). Network access is implemented per
[ADR 021](adr/0021-network-capability-and-fetch.md): `[capabilities] net`
(disabled by default, optional host allowlist), buffered `fetch`/`Headers`/
`Request`/`Response` with absolute http/https URLs, per-hop redirect checks, a
64 MiB body cap, and an off-thread blocking `ureq` transport behind an
injectable `HostBuilder` seam. No tests perform real network I/O.

Module hot replacement and React Fast Refresh are designed in
[ADR 022](adr/0022-module-hot-replacement-and-fast-refresh.md). The Slag API
(development staged replacement, stable export interfaces, commit-time import
retargeting, graph introspection) landed at `18787066` and is pinned; Korvid's
watcher now delivers changed paths and `crates/korvid/src/hot.rs` plans
boundary propagation with fallback to the ADR 019 realm swap, running through
`Shared::apply_changes` and the prelude hot hooks. `createReactRenderer` takes
an optional `{ fastRefresh }` refresh-runtime object. The React example
(`examples/react`) and the `korvid init --template react` template are
Node-free: JSX sources live in `src/`, Korvid compiles `.jsx` with Slag's
classic React JSX config, both declare
`react`/`react-reconciler`/`react-refresh`/`scheduler` as npm `[dependencies]`
with pinned `korvid.lock` files (`korvid install` populates the store; no vendor
files) and wire Fast Refresh through the `korvid-refresh` alias (`[dev.modules]`
-> `src/refresh.js` importing `react-refresh/runtime`, `[modules]` ->
`src/refresh.prod.js` exporting `null`), and Korvid's Rust `.jsx`
instrumentation appends refresh registrations and boundary markers before disk
execution/hot replacement. `korvid dev`/`run`/
`test` use development mode (`process.env.NODE_ENV = "development"`, dev CJS
branches and aliases); `korvid build`/`check` and compiled snapshots use
production. `korvid dev` watches
`src/**` itself; there is no external build or watcher process. The compile step also keeps plain
console/timer probe stubs for development libraries during module evaluation
while still refusing top-level console output and timer calls.

TypeScript support is implemented per
[ADR 025](adr/0025-in-process-typescript-erasure.md): `crates/ts` erases
`.ts`/`.tsx`/`.mts` with OXC in process, shared by the CLI (`check`/`compile`)
and the runtime disk source (`run`/`dev`/`test`); module keys stay the original
source paths, `.d.ts` files remain assets, TypeScript-aware candidate
resolution covers emitted-style and extensionless imports, source maps keep
research, diagnostics in original coordinates, and `.tsx` reuses Slag's classic JSX
factory plus Fast Refresh instrumentation. No snapshot format change.

Accessibility actions landed after the above status: `InteractiveElement`
gained `onA11yAction(action, handler)` over the 22-name `A11yAction` union,
converted to `accesskit::Action` and delivered as `{ action, data }` payloads
(`A11yActionEvent`/`A11yActionData`), with `input()` still defaulting to the
`textbox` role and an element needing a role to expose actions in the tree.
Programmatic `uniformList` scrolling is exposed through
`window.scrollListToItem(elementId, index, options?)`: GPUI's
`UniformListScrollHandle` supports `strategy`, item `offset` and `strict`
mode, handles survive re-renders and development realm swaps, and headless
runs treat the request as a no-op. List decorations are exposed through
`uniformList().decorate(render)` (`ListDecorationInfo` from GPUI's
`UniformListDecoration`), and `korvid test` views have
`materializeList(id, start?, end?)` to render virtualized rows into
`TestNode`s for queries and `dispatch`.

The Wikipedia SearchIndex example (`examples/wiki`) combines a Rust host plugin
using bundled SQLite with FTS5, a network-gated Wikipedia client, HTML to
Markdown conversion, original images stored in SQLite BLOBs with resized WebP
display variants cached through the `@napi-rs/image` native npm package (opt-in
`node_api` platform packages with a project adapter), inline `img().data`
rendering, and endless-scroll `uniformList` search results with a scrollbar
overlay and article reading.

Worker-thread support has started per
[ADR 032](adr/0032-process-worker-model-and-ipc.md): `node:worker_threads`
runs a worker script on its own OS thread with a fresh Slag realm and stock
bridge, `MessageChannel`/`MessagePort` copy messages between realms (with port
transfer), `parentPort`/`workerData`/`terminate`/`ref`/`unref`, nested workers
and compiled-snapshot workers are available, and dev reload terminates the old
realm's workers. Port messages copy the structured-clone subset and transfer
ports/`ArrayBuffer`s, and `receiveMessageOnPort` dequeues synchronously. Child processes are
implemented too: `node:child_process` `spawn`/`execFile`/`exec` with pipe
stdio streams and `exit`/`close`/`error` events, `kill`, and the
`[capabilities] process` manifest policy (default disabled, allowlists match
executable basenames). `fork` and IPC have landed for source bundles: the
child reuses the current Korvid executable, loads the same bundle, and exchanges
cloned values through `child.send`/`process.send` and `message`/`disconnect`
events (Unix domain socket on Unix, named pipe on Windows, with a token
handshake), including children from
compiled snapshot builds. Synchronous `spawnSync`/`execFileSync`/`execSync` are
implemented and block the calling realm's thread (documented for the main UI
realm). `process.kill` terminates tracked children, `process.exit`/
`process.exitCode` set the fork/worker exit status, `process.on('exit')`
listeners run when a realm finishes, and `process.stdout`/`stderr` are minimal
writable streams, a minimal `process.stdin` readable stream, `process.ppid`
and Unix `process.on('SIGINT')`-style signal listeners are available.
`process.chdir` is gated by the fs capability and confined to a rooted fs.
Process-tree teardown on Unix is implemented; worker `eval`/data-URL entries
(including compiled builds), `resourceLimits.stackSizeMb`,
`resourceLimits.maxOldGenerationSizeMb` and
`resourceLimits.maxYoungGenerationSizeMb` are supported. Windows job objects
and named-pipe IPC are implemented. `SharedArrayBuffer` memory is shared across
worker realms in the same process (not over fork IPC), and `sendHandle` throws
`ERR_INVALID_HANDLE_TYPE`.
