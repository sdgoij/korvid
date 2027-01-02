# Architecture decision records

A decision that constrains future code lives here. The plan describes what is
being built; an ADR records why a boundary, a format or a dependency was chosen,
and what was rejected.

| ADR | Decision |
|---|---|
| [001](0001-name-korvid.md) | The project is named Korvid (decoupled from Slag) |
| [002](0002-entry-contract.md) | The entry module exports `main(app)` as its default |
| [003](0003-async-open-window.md) | `openWindow` mirrors GPUI's async `open_window` |
| [004](0004-state-model.md) | Component-local hooks and an auto-tracked shared `Entity` |
| [005](0005-basic-runner-matrix.md) | Basic mode embeds runners for the supported target matrix; no signing in v1 |
| [006](0006-js-module-resolution.md) | Relative ES modules plus the built-in `korvid` module; no npm resolution |
| [007](0007-snapshot-format-v1.md) | Snapshot format v1: 64-byte footer and payload table |
| [008](0008-shared-runner-layout.md) | Basic and full modes share one runner/snapshot layout (superseded by ADR 015) |
| [009](0009-runtime-stack.md) | Runtime stack: Slag pin, GPUI 0.3 and workspace boundaries |
| [010](0010-direct-gpui-platform-backends.md) | GPUI backends are selected per target, not through `gpui_platform` |
| [011](0011-headless-js-tests.md) | Headless JS tests run on the host runner via the `"korvid/test"` module |
| [012](0012-native-single-line-text-input.md) | Single-line `input()` backed by GPUI `EntityInputHandler` |
| [013](0013-accessibility-properties.md) | Accessibility properties on interactive elements |
| [014](0014-virtualized-uniform-list.md) | Virtualized lists with `uniformList` |
| [015](0015-host-plugins-replace-build-modes.md) | Host plugins replace the basic/full build modes |
| [016](0016-disk-execution-and-live-reload.md) | Run and dev execute from disk; dev reloads the realm in process |
| [017](0017-compiled-slag-snapshots.md) | Build compiles JavaScript to a Slag snapshot before embedding |
| [018](0018-rust-owned-js-contract-schema.md) | The Rust contract schema generates `types/korvid.d.ts` |
| [019](0019-state-preserving-dev-reload.md) | Development reload preserves data-only hook, keyed-entity, input and focus state across the realm swap |
| [020](0020-capability-backed-storage.md) | Web Storage is an app-scoped, manifest-capability-backed store (`localStorage` persisted, `sessionStorage` in memory) |
| [021](0021-network-capability-and-fetch.md) | Network access is a manifest capability (`[capabilities] net`, disabled by default) gating an async buffered `fetch` with host allowlists and per-hop redirect checks |
| [022](0022-module-hot-replacement-and-fast-refresh.md) | Module hot replacement is a development-only Slag module-graph operation (staged evaluation, stable export interfaces, commit-time import retargeting) with React Fast Refresh on top |
| [023](0023-two-runners-and-in-process-dev.md) | Packaged runner is compiled at CLI build time for host and cross targets; stock `run`/`dev`/`test` run in the CLI process; host plugins cross-compile |
| [024](0024-dynamic-plugin-loading-for-dev.md) | Dynamic plugin (`cdylib`) loading is an optional, dev-only path for host plugins; the generated `host-dev` child stays the baseline (dev-only prototype implemented) |
| [025](0025-in-process-typescript-erasure.md) | TypeScript is erased in process by a shared OXC-based `ts` crate; no type checker, original `.ts` paths stay module keys |
| [026](0026-npm-dependencies.md) | npm dependencies, `korvid.lock` and `[npm]` policy are owned by `korvid.toml`; an in-process installer populates a Cargo-like global cache and precomputed resolved import table; root `package.json` is an explicit one-way import source |
| [027](0027-native-npm-packages.md) | Native npm packages: target-aware `os`/`cpu`/`libc` selection in a platform-complete lockfile, no lifecycle scripts, explicit adapters, and an optional `napi8` N-API bridge |
| [028](0028-platform-signing.md) | Platform signing after packaging: macOS ad-hoc/Developer ID `codesign` with default hardened-runtime entitlements, opt-in Windows Authenticode `signtool`, cross-target unsigned rule |
| [029](0029-gpui-kit-layers.md) | gpui-kit is adopted through the `gpui-base`/`gpui-component`/`gpui-kit-assets` layers behind a default-on `kit` feature; no facade crate, windows wrapped in `gpui_base::Root`, composite icon assets |
| [030](0030-dom-css-compatibility-layer.md) | An opt-in host-owned DOM/CSS compatibility layer over GPUI for a scoped browser-oriented target; no web engine embed, existing capabilities stay authoritative, Node/extension host is separate |
| [031](0031-commonjs-named-imports.md) | CommonJS modules remain default-only; named imports are mediated by explicit wrappers/adapters, with no static named-export synthesis |
| [032](0032-process-worker-model-and-ipc.md) | Child processes (`child_process`, `fork` + IPC) and worker threads (`worker_threads`, `MessageChannel`) share one copy-based message transport; spawn is gated by `[capabilities] process`; `SharedArrayBuffer` shares memory across worker realms (fork IPC rejects it) and `sendHandle` throws `ERR_INVALID_HANDLE_TYPE` |

A superseded ADR stays in the tree with its status changed; the replacement
names it. Do not silently edit an accepted decision: write the new one and link
both.
