# ADR 020 — Capability-backed Web Storage

- Status: Accepted
- Date: 2026-12-28
- Related: [ADR 016](0016-disk-execution-and-live-reload.md),
  [ADR 017](0017-compiled-slag-snapshots.md),
  [ADR 019](0019-state-preserving-dev-reload.md);
  `docs/cli.md`, `docs/bindings.md`, `docs/react.md`

## Context

React-era app and library code expects Web Storage (`localStorage` and
`sessionStorage`). The browser API plan deferred it because a browser's
storage is partitioned by origin, has quota and privacy expectations, and is
synchronous; Korvid has no origin model and must not silently create user
data on disk. The existing `[capabilities] fs` policy is the pattern to
follow: the manifest carries the policy, the CLI records it in the snapshot
manifest, and the runner applies it.

Korvid apps are desktop apps with one app-level store, not sandboxed web
origins. A storage area shared by every window of the app is the useful
model, and `localStorage` must persist across launches while `sessionStorage`
lives for one run. Both are synchronous APIs, so calls must not fake a sync
layout result or require awaiting a GPUI operation.

## Decision

- **The manifest carries a `storage` capability.** `[capabilities] storage`
  accepts `false`, `true` or a directory string, with `false` as the default:

  ```toml
  [capabilities]
  storage = false      # default: no storage access, no disk side effects
  storage = true       # persistent local store under the platform app-data dir
  storage = "cache"    # persistent local store under this directory
  ```

  A rooted directory resolves like `fs`: relative to the executable's
  directory for a built snapshot, and relative to the project root for disk
  runs (`run`/`dev`/`test`). `true` uses the platform app-data directory for
  the package name (`%LOCALAPPDATA%/<name>/korvid` on Windows,
  `~/Library/Application Support/<name>/korvid` on macOS,
  `$XDG_DATA_HOME/<name>/korvid` or `~/.local/share/<name>/korvid` on other
  Unix systems), falling back to `<base>/.korvid/storage/<name>`.

- **Storage is app-scoped, not origin-scoped.** One `localStorage` and one
  `sessionStorage` exist per app realm and are shared by every window. There
  is no origin, profile or per-window partition.

- **Disabled storage is visible and throws.** The prelude always defines
  `Storage`, `localStorage` and `sessionStorage` so `typeof`-style feature
  detection behaves like a browser. When the capability is disabled, every
  `Storage` method throws an `Error` naming the disabled area and pointing at
  `[capabilities] storage`; no file is created or read. This matches browsers
  where storage is blocked and throws on access instead of pretending an
  in-memory store is durable.

- **`localStorage` persists as one small versioned JSON file per app.**
  `localStorage.setItem`/`removeItem`/`clear` update an in-memory
  `BTreeMap<String, String>` and write `storage.json` (`{"version":1,
  "values":{...}}`) under the storage directory synchronously, matching the
  synchronous Web Storage API and Slag's synchronous `fs`. A write failure
  leaves the previous in-memory value intact and throws; a missing file
  starts empty; an unreadable, corrupt or unsupported-version file is logged
  and starts empty rather than preventing launch. Keys are kept in sorted
  order so `key(index)`, `length` and the persisted file are deterministic.

- **`sessionStorage` is in-memory only.** It uses the same bridge and API but
  never touches disk and starts empty on each launch.

- **JS semantics follow Web Storage's string coercion.** Keys and values are
  converted with `String(...)` (symbols throw a `TypeError`); `getItem`
  returns `string | null`; `key(index)` returns `null` out of range;
  `length` is a getter; `Storage` is exposed as a non-constructable global.
  Named property access (`localStorage.foo`) is not implemented in v1; it
  needs a `Proxy` whose serialization in compiled snapshots is unproven, and
  the documented method surface covers the common app and library usage.

- **The bridge stays synchronous and capability-checked.** The prelude calls
  `storageGet`, `storageSet`, `storageRemove`, `storageClear` and
  `storageKeys` on `globalThis.__korvid` with the area (`"local"` or
  `"session"`). The native callbacks validate arguments, check the capability
  and access the host state; `storageKeys` returns a JSON array. The file is
  never touched at module evaluation: build-time compilation keeps its
  host-free stub, and top-level storage calls fail with the existing
  "move host calls into a component, effect or event handler" diagnostic.

- **The policy travels with snapshots and disk runs.** The CLI writes
  `capabilities.storage` in the snapshot manifest (same JSON shape as `fs`);
  the runtime decoder treats a missing field in older payloads as disabled.
  `DiskConfig` carries the package name and `storage` setting. `Bundle` carries
  a resolved `StorageCapability` (`Disabled` or `Persistent(dir)`), defaulting
  to disabled for hand-built bundles.

- **Development reload preserves storage.** `commit_reload` carries the
  in-memory `localStorage` and `sessionStorage` stores into the new realm
  alongside focus and input state, so a dev reload behaves like a page reload:
  both areas survive the code swap and `sessionStorage` still ends with the
  run.

## Consequences

- Existing apps and tests keep no storage side effects until a project opts in
  with `[capabilities] storage`; a built app writes only inside the directory
  or platform app-data location it was configured with.
- Every `localStorage` mutation rewrites a small JSON file synchronously on
  the UI thread. That matches Slag's synchronous `fs` and typical small app
  settings, but a large store could stall a frame; batching or an async
  persistence path is future work if measurements show a cost.
- Services that write in a tight loop, or `storage` events across windows, are
  not implemented: the storage area is shared by reference in one realm, so
  there is no `StorageEvent` to dispatch.
- Named property access and `Storage.prototype` brand checks are limited;
  methods are on the exposed `Storage` prototype and values are coerced per
  Web Storage.
- Top-level storage reads at module scope remain rejected by ADR 017 snapshot
  purity; apps should read storage inside `main`, components, effects or
  event handlers.
- Tests cover manifest parsing/validation, snapshot encode/decode and
  round-trip, prelude API semantics, capability gating and persistence across
  launches, and reload state carry.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Enable an in-memory store by default | Makes apps believe data persists when it vanishes on exit; hidden side effects are the privacy problem this ADR avoids |
| Persist under the project root unconditionally | Built apps have no project root, and writing beside an installed executable can fail or pollute it |
| Reuse the `fs` capability | `fs` grants arbitrary file access; storage should be its own scoped policy, and `fs = false` must not remove storage or vice versa |
| A browser-like origin partition | There is no origin model in Korvid; app-scoped storage matches the desktop app boundary |
| Async file IO behind synchronous methods | `setItem` cannot await; an in-memory map plus synchronous small-file persistence is honest and matches Slag's `fs` |
| `Proxy`-backed named properties | The snapshot format's serialization of proxy objects is not established; methods cover the documented surface |
