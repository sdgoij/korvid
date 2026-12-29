# ADR 019 — State-preserving development reload

- Status: Accepted
- Date: 2026-12-28
- Related: [ADR 004](0004-state-model.md), [ADR 016](0016-disk-execution-and-live-reload.md),
  [ADR 017](0017-compiled-slag-snapshots.md), [ADR 018](0018-rust-owned-js-contract-schema.md);
  `docs/hot-reload.md`, `docs/bindings.md`, `docs/cli.md`, `docs/react.md`

## Context

ADR 016 reloads `dev` by swapping the Slag realm in process and reusing GPUI
windows: windows, GPU surfaces and retained GPUI state survive, but every JS
value resets. Editing a component therefore clears counters, form drafts,
selected tabs, keyed stores and focus, even when the edit is unrelated to that
state. ADR 016 explicitly left state-preserving reload out of scope while
keeping reload behind one seam.

A realm swap cannot share JS values across contexts: functions, closures,
promises, timers and objects belong to the old realm. Any state that survives
must cross as data, be matched to a stable identity in the new realm, and be
adopted before the new app first renders. React's reconciler owns its own
fiber state, so arbitrary React hook state cannot be serialized through public
API.

## Decision

- **Reload stays a realm swap with reused windows; state crosses as a
  versioned data snapshot.** After loading and validating the new project but
  before preparing the new realm, the runner calls the old prelude's
  `__korvid_hot_export()` to produce a tagged-JSON snapshot. After
  `Shared::prepare` evaluates the new prelude, the new realm receives it via
  `__korvid_hot_import(json)` before entry evaluation, so module-scope keyed
  entities can claim saved values. The old realm's `__korvid_hot_teardown()`
  runs only after the new `main` succeeds, just before the realm swap.
- **Failed reloads keep both the old realm and its live state.** Export is
  read-only for the old realm; an export failure is logged and starts the new
  realm with empty state rather than blocking the reload. A load, compile,
  evaluation, restore or `main` error aborts before teardown or commit, so the
  previous realm keeps running with its full state.
- **Hook state survives by render path and index for data hooks.**
  `useState`, `useReducer` and `useRef.current` slot values are exported and
  restored into the new frame when it first renders. Setters and dispatchers
  are rebuilt; `useMemo`, `useCallback`, effect dependencies/cleanups and
  `useContext` bindings are not restored, so derived values recompute, effects
  run as on mount and contexts resolve from the new tree. A hook-kind mismatch
  on the first restored render restarts that frame from the mismatched index
  instead of failing the render; normal renders keep the existing hook-order
  error.
- **Shared state survives for explicitly keyed entities.** `createEntity`
  gains an additive `options?: { key?: string }` parameter (no new export). A
  keyed entity claims its
  pending value on creation, must use a non-empty key unique in the realm, and
  is intended for module-scope entities. Unkeyed entities reset.
- **Rust-owned host state survives for reused window slots.** `commit_reload`
  carries `HostState.inputs` (`Entity<TextInputState>` per window/element id)
  and `HostState.focus` entries (GPUI focus handles and their subscriptions)
  for window ids claimed by the new `main`. Existing per-frame `inputs_used`
  pruning drops entries whose elements leave the tree; carrying focus entries
  preserves the focused element and the input handler's focus handle when
  element ids still match.
- **The codec is data-only and forgiving.** Supported values are booleans,
  strings, finite and special numbers, `undefined`, arrays, plain objects
  (accessor properties rejected), `Date`, `Map` and `Set`. Functions, symbols,
  host objects, class instances and cycles are skipped per slot/entity with a
  `console.warn` diagnostic; malformed or unknown-version snapshots warn and
  start with no state. Values are cloned across the boundary.
- **React state builds on keyed entities.** Realm swap rebuilds the React
  reconciler and host tree, so React component-local `useState`/`useReducer`/
  `useRef` reset. Application state uses module-scope keyed entities with
  React's `useSyncExternalStore`. Preserving arbitrary React hook state needs
  a separate Fast Refresh/module hot-replacement track (a Slag module
  invalidation surface plus a `react-refresh` build transform), not this
  serializer.
- **Dev reload remains unreachable from compiled builds.** The snapshot hooks
  are host-only prelude globals; no public JS reload API is added. `build`
  snapshots include the prelude codec but never run the reload path.

This ADR supersedes the "State-preserving hot reload is explicitly out of
scope" clause of ADR 016; the rest of ADR 016 (disk execution, in-process
watcher, window reuse by open order, failure keeps the old realm, CLI restarts
only for Rust/manifest changes) stands.

## Consequences

- Editing a component keeps ordinary hook state, keyed entity stores, input
  text/selection and focus where tree paths, keys, window open order and
  element ids still match.
- Structural edits remain identity changes: reordering unkeyed siblings,
  inserting wrappers, changing keys or opening windows in a different order
  resets or shifts state, as it already does between renders. Keys and explicit
  ids are the documented control.
- Non-serializable or cyclic values reset individually with a warning instead
  of corrupting the snapshot; large stores add serialization cost to each
  reload. Unclaimed pending `uniformList` item frames are dropped on the next
  root render after the first item round (or immediately when the new tree has
  no list), and pending state for window ids the new `main` did not open is
  pruned by the host.
- Input and focus carry-over rely on stable element ids across the edit;
  changed ids reset naturally.
- The prelude grows by a small codec and three hidden entry points, which
  increases every compiled snapshot slightly.
- Tests cover the prelude snapshot core in `crates/korvid/tests/prelude.rs` and
  disk reload state/input preservation in the GPUI reload tests.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep the old realm alive and share JS values directly | Slag values belong to their context; there is no cross-realm reference, and keeping closures/timers alive leaks the old module graph |
| Snapshot React fibers and import hook state | The reconciler exposes no supported hook-state import; fiber internals drift with every React version |
| Auto-persist all entities without keys | Old and new module graphs share no object identity, so unkeyed entities cannot be matched reliably |
| Persist closures, effects or `useMemo` caches | Functions belong to the old realm; new code must run its own effects, setters and derived computations |
| Reset focus and input state as before | Focus and caret are the most visible losses during editing; carrying the GPUI entities/handles for reused windows is small and keeps forms usable |
| Fast Refresh first (module hot replacement) | Needs a Slag module-invalidation surface and a React build transform; the realm-swap snapshot is a general runtime capability with no upstream dependency |

## Amendment log

- 2026-12-28: Milestone 3 implemented. Unclaimed restored `uniformList` item
  frames are pruned on the next root render after the first item round (or
  immediately when the new tree has no list), and `Shared::reload` calls
  `__korvid_hot_prune_windows` with the window ids the new `main` opened so
  slots it did not reopen cannot resurrect stale state later. Stable open
  order remains the window identity rule.
- 2026-12-28: Milestone 4 implemented. `examples/react` documents and tests the
  keyed-entity + `useSyncExternalStore` pattern for React application state
  (`PersistentPanel`); arbitrary React component hooks remain on the future
  Fast Refresh/module hot-replacement track.
- 2026-12-29: `examples/react` (`PersistentPanel` and its keyed-entity test)
  now runs with npm `react`/`react-reconciler`/`react-refresh`/`scheduler`
  dependencies and a pinned `korvid.lock` instead of committed vendor bundles;
  the state-preserving reload behavior is unchanged.
