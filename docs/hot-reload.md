# State-preserving development reload

- Status: Implemented; all four milestones (prelude snapshot core, Rust reload integration, list/window edge cases and the React state layer) are in place
- Date: 2026-12-28
- Related: [ADR 004](adr/0004-state-model.md), [ADR 016](adr/0016-disk-execution-and-live-reload.md),
  [ADR 017](adr/0017-compiled-slag-snapshots.md),
  [ADR 018](adr/0018-rust-owned-js-contract-schema.md);
  `docs/bindings.md`, `docs/cli.md`, `docs/react.md`; module hot replacement
  and React Fast Refresh are designed in
  [ADR 022](adr/0022-module-hot-replacement-and-fast-refresh.md) (Slag API and
  Korvid planner, React adapter option and dev build tooling landed)

## Summary

`korvid dev` reloads by swapping the whole Slag realm and rerunning `main(app)`
in the same process with reused GPUI windows (ADR 016). Windows, GPU surfaces
and GPUI retained element state survive, but every JS value resets: hook slots,
shared entities, module-level state, timers and React trees.

Making reload state-preserving is a general runtime capability, not a React
feature. The proposed model is a small, explicit snapshot across the realm
boundary:

- **Hook state** survives by the component's existing identity (tree path and
  `key`) for the hook kinds that hold data (`useState`, `useReducer`,
  `useRef.current`).
- **Shared state** survives for entities created with an explicit stable
  `key`; unkeyed entities reset.
- **Rust-owned input state** (text and selection) survives for reused window
  slots and element ids.
- **Reconciliation-owned state** (React fibers, `useMemo`, `useCallback`,
  effect deps and cleanups, closures, timers) is rebuilt by the new realm.
  React components preserve shared state through keyed entities; arbitrary
  React hook state needs a separate Fast Refresh track (module hot replacement
  upstream in Slag), not realm-swap serialization.

State crosses realms as a tagged JSON snapshot produced by the old prelude and
imported by the new one; no JS value or closure crosses realms directly. The
snapshot is read-only on the old realm, so a failed reload still leaves the
previous realm fully intact.

## Current behavior

- `Shared::reload` (`crates/korvid/src/host.rs`) loads and validates the disk
  bundle, calls `Shared::prepare` for a fresh realm, runs the new `main`, and
  only then calls `commit_reload`. On any error the old realm stays live.
- `Shared::prepare` compiles and evaluates the prelude, then leaves the entry
  module unevaluated until `run_main`, so module-scope code runs inside
  `run_main`. The new realm's window ids restart at 1; `commit_reload` moves
  the old GPUI window handles into `HostState.reusable` so the new realm's
  `openWindow` calls claim them in open order.
- Before this change, `commit_reload` replaced `SharedInner.state` with the new
  `HostState`, copying only the window-closed subscription, `reusable` handles
  and `frame_epoch`. `HostState.inputs` (`Entity<TextInputState>` per
  window/element id), `focus`, bounds and pending actions reset; inputs and
  focus entries now carry over for reused window ids (see Host-owned state).
- In `prelude.js`, component frames live in `frames` keyed by the render path
  (`w<windowId>...` plus `key` segments and a `$` suffix for component frames).
  Hook slots are plain objects with `kind` and kind-specific fields (`value`,
  `setter`/`dispatch`, `cleanup`/`deps`, `context`, ...). Entities are objects
  closed over their `value`, `listeners` and `dependents`; they have no stable
  identity beyond JS object identity.
- The React adapter keeps reconciler roots, per-window containers and
  `uniformList` item roots inside the realm. `commit_reload` reuses GPUI
  windows, so GPUI retained state keyed by element id may already survive
  where the tree matches; React remounts from scratch.

## Goals

- Preserve ordinary component and shared state across a successful `dev`
  reload so editing a component does not reset counters, selected tabs,
  scroll-position-driven data, form drafts or app stores.
- Stay realm-agnostic: the mechanism uses only prelude state, the host bridge
  and the existing reload seam; compiled `build` output carries no reload path.
- Keep failed reloads non-destructive: compile, evaluation or `main` errors
  keep both the old realm and its live state.
- Make state ownership explicit. What survives is documented, keyed and
  serializable; what cannot survive is skipped with a diagnostic, never
  silently corrupted.
- Work for non-React apps and give React apps a supported state path on top.

## Non-goals

- Module hot replacement or in-place patching inside one realm. That is the
  React Fast Refresh track, designed in
  [ADR 022](adr/0022-module-hot-replacement-and-fast-refresh.md); it needs a
  Slag module-replacement surface and falls back to this ADR's realm swap.
- Serializing functions, closures, promises, timers, host objects or class
  instances with methods.
- Preserving module-level plain variables that are not wrapped in a keyed
  entity, or React reconciler fiber state.
- Persisting state across process restarts or to disk; the snapshot is an
  in-memory handoff between two realms in one process.
- Preserving state across host/plugin rebuilds in the static
  `host-dev` baseline; the CLI restarts the process when Rust or the manifest
  changes (ADR 016). With `korvid dev --dynamic-plugin`, a plugin that opts in
  to the dev-only `korvid-plugin` ABI (ADR 024) is rebuilt as a `cdylib` and
  reloaded through the same realm swap without restarting the window; a
  failed build/load keeps the old realm and reports the diagnostic.

## What survives

| State | Survives? | Identity / rule |
|---|---|---|
| `useState` value | Yes | Component frame path/key + hook index; data-only value |
| `useReducer` value | Yes | Component frame path/key + hook index; reducer recreated |
| `useRef.current` | If serializable | Component frame path/key + hook index; else initial value |
| `useMemo`/`useCallback` cache | No | Recomputed by new code |
| `useEffect` deps/cleanup | No | Old cleanup runs on teardown; new effect runs as on mount |
| `useContext` slot | No | New provider/context objects resolved fresh |
| `createEntity(initial)` | No | Unkeyed entity resets |
| `createEntity(initial, { key })` | Yes | Explicit key; data-only value |
| Entity subscribers/listeners | No | Closures belong to the old realm |
| React component state | Yes with Fast Refresh | Components register through Korvid's `.jsx` instrumentation during `korvid dev`; keyed entities + `useSyncExternalStore` remain the realm-swap fallback |
| React host tree / `uniformList` roots | Rebuilt | Adapter remounts roots; item state via keyed entities |
| UniformList item frames (prelude) | Yes | Item render path including list path and index |
| Input text/selection (`HostState.inputs`) | Yes | Reused window slot + element id |
| Window geometry/title, GPU surface | Yes | Existing ADR 016 window reuse |
| GPUI retained hover/focus/scroll | Where ids match | Existing element id rules (ADR 004) |
| Focus handle / focused element | Yes | Focus entries and subscriptions carried for reused window slot + element id |
| Timers, jobs, promises, measure callbacks | No | Old realm teardown drops them |

## Design

### 1. Stable identities

The snapshot is keyed by identities that already exist or are explicitly
declared:

- **Window slot**: GPUI windows are reused by open order (ADR 016), and each
  realm numbers `openWindow` calls from 1. Persisted state is grouped by window
  id, so `main` must open windows in the same order for state to attach to the
  same windows. Opening windows in a different order may drop or misplace
  state; this is the existing window-reuse rule, now visible in state. After
  the new `main` runs, the host calls `__korvid_hot_prune_windows` with the
  window ids it opened, so pending state for slots it did not reopen is
  dropped instead of resurrecting in a later window.
- **Component frame**: the prelude's render path (`w<windowId>...`, `key`
  segments via `.key()`/`props.key`, and `.i<index>` item paths) is already the
  identity for hook slots and pruning (ADR 004). Reordering unkeyed siblings or
  inserting a wrapper changes the path and resets or shifts that frame's
  state, exactly as it does between renders. Dynamic lists must use keys.
- **Hook slot**: index within the frame plus hook kind. If restored hooks no
  longer match the new code's hook kinds at an index, restoration stops for
  that frame and the remaining slots start from their initial values. This
  replaces the intra-realm "hook order changed" error only for the first
  restored render; normal renders keep the existing error.
- **Entity**: an explicit key passed at creation. Keys are global per realm
  (`createEntity` throws on a duplicate key) and should be declared at module
  scope so they exist during entry evaluation.
- **UniformList item**: the item path already includes the list path and the
  row index, and item components may add keys below it. Pending item frames
  are restored when the first layout round renders the item; unclaimed items
  are dropped on the next root render after that round (or on the first root
  render when the new tree has no list).

### 2. Snapshot codec and envelope

The old prelude exports one JSON string and the new prelude imports it; no
Slag values cross contexts. The envelope is versioned so future changes can
ignore or migrate old snapshots:

```json
{
  "version": 1,
  "frames": { "w1.0.r.ks%22counter%22$": { "hooks": [ ... ] } },
  "entities": { "todos": { "value": ... } }
}
```

The value encoding is a small tagged JSON codec in the prelude:

- Supported: `undefined`, `null`, booleans, numbers (including `NaN`,
  `Infinity`, `-Infinity` and `-0`), strings, arrays, plain objects, and
  optionally `Date`, `Map` and `Set` using tags. Cycles are rejected or
  supported through an id table; the first cut can reject cycles and log which
  slot was skipped.
- Not supported: functions, symbols, bigint (unless encoded as a string tag),
  class instances with prototypes/methods, promises, host node refs/window
  handles and anything with non-data getters.
- Values are cloned through the snapshot; restored objects do not share
  identity with old objects. This matters for `useRef` objects and entity
  values that are mutated in place: mutation works after restore, but identity
  comparisons against old values cannot exist anyway in a new realm.
- Serialization runs only on `dev` reloads, never in `build` or normal
  renders. The codec lives in the prelude, so keep it small to limit compiled
  snapshot growth.

### 3. Prelude snapshot and restore

New hidden globals (host-only, like the existing `__korvid_*` entry points):

- `__korvid_hot_export()` returns the JSON string for the current realm. It
  reads:
  - each live frame's `state` and `reducer` slot values, and `ref` slot
    `current` when the codec accepts it; `memo`, `effect` and `context` slots
    are omitted;
  - every live keyed entity's current value.
  Values that fail encoding are skipped and reported once per frame/key on
  `console.warn` with the component path or entity key. Export never fails the
  reload.
- `__korvid_hot_import(json)` stores the decoded snapshot in a pending table:
  `pendingFrames` keyed by frame path and `pendingEntities` keyed by entity
  key. Unknown versions or malformed payloads are ignored with a warning.
- `createEntity(initial, options?)` accepts `{ key?: string }`. A keyed entity
  checks `pendingEntities` once on creation: a present value becomes the
  initial value, otherwise `initial` is used; the entity registers in the live
  keyed-entity map for the next export. Unkeyed entities keep today's
  behavior.
- `renderComponent` checks `pendingFrames` when a frame is first created.
  Matching slots seed `frame.hooks` with restored values, skipping non-data
  fields; the frame is marked restored for the first render. The normal
  `nextHook` path then validates kinds: a mismatch clears restored slots from
  that index onward and continues with fresh init; matching trailing slots
  initialize normally.
- After a window's first new render commits, unclaimed non-item `pendingFrames`
  for that window are dropped. Item frames are kept through any `uniformList`
  layout calls in that frame and dropped on the next root render if still
  unclaimed (or immediately when the new tree has no list). `pendingEntities`
  stay available for late keyed creation in that realm and are dropped when
  the next export only includes live entities. The host's
  `__korvid_hot_prune_windows(idsJson)` drops pending frames for window ids the
  new `main` did not open.
- Old-realm teardown (`__korvid_hot_teardown()`) runs effect cleanups and
  window/React-root disposal in the old realm after the new realm has
  successfully run `main`. Errors are logged and do not block the swap.

### 4. Rust reload pipeline

`Shared::reload` keeps the same failure guarantee and adds the handoff:

1. **Export old state.** Call `__korvid_hot_export()` on the old realm. This is
   read-only for the old realm; an export error is logged and starts the new
   realm with empty state rather than failing the reload.
2. **Prepare new realm.** Load, validate and `Shared::prepare` as today. No
   host or GPUI change yet.
3. **Import into the new realm.** Call `__korvid_hot_import(snapshot)` after the
   prelude is evaluated and before `run_main`, so module-scope
   `createEntity(..., { key })` calls claim saved values during evaluation.
4. **Run new `main`.** Any load, compile, evaluation, restore or `main` error
   aborts the reload before the old realm is touched; the old realm stays live
   with its full state and the next edit retries.
5. **Tear down old realm.** Call `__korvid_hot_teardown()` on the old realm
   (best-effort) so old effect cleanups and React roots run while their realm
   is still valid.
6. **Commit.** Swap the realm as today, reinstall the bridge, reuse windows and
   notify views. The first render in the new realm adopts pending frames.

`Shared::prepare` temporarily installs the bridge against the new realm; hot
import uses only hidden globals and does not call the bridge.

### 5. Host-owned state

- **Input state**: `commit_reload` carries `HostState.inputs` entries forward
  for window ids that the new realm reuses, keyed by element id. The existing
  per-frame `inputs_used` pruning drops entries whose elements disappeared;
  entries for elements that still exist keep text, selection and composition
  policy in the same GPUI `Entity<TextInputState>`.
- **Focus**: `commit_reload` also carries `HostState.focus` entries for
  reused window ids. Their GPUI focus handles and subscriptions stay alive on
  the reused window, so a focused element keeps focus when its element id is
  still present; per-frame `focus_used` pruning drops entries that left the
  tree.
- **Bounds and measurements**: reset; they are rebuilt from GPUI prepaint.
  Pending `measure` callbacks belong to the old realm and are dropped.
- **Actions and pending opens**: reset; new `main` produces them.

### 6. React state on top

Realm swap rebuilds the React reconciler and its fiber tree, so React's
internal hook state (`useState`, `useReducer`, `useRef`) cannot be restored
through the reconciler's API. React apps get a supported path immediately from
the general runtime:

- Shared/application state lives in module-scope keyed entities and is read in
  components through React's `useSyncExternalStore` (the entity's `get` and
  `subscribe` already match the contract), or through props from a component
  that does. This survives reload with no adapter internals.
- `korvid/react` can expose a small documented helper or example for that
  pattern; no reconciler fiber introspection.

Preserving arbitrary React component-local hooks (`useState` in a component
body) requires keeping the live React tree and swapping component
implementations, which is what Fast Refresh does. The design is recorded in
[ADR 022](adr/0022-module-hot-replacement-and-fast-refresh.md):

- Slag's development-only staged module replacement API landed upstream
  (`18787066`, Slag ADR 019) and is pinned: re-evaluated modules keep their
  identity and cached namespaces, import bindings retarget at commit, and
  export interfaces must stay stable.
- Korvid's watcher now delivers changed paths; `crates/korvid/src/hot.rs`
  propagates each hot-eligible change through static importers until every path
  reaches a registered refresh boundary (or falls back for the entry, the
  stable vendor module, non-JavaScript files, unloaded modules, incompatible
  exports or active async/TLA modules). `Shared::apply_changes` runs the Slag
  batch and the prelude `__korvid_hot_apply` handler, or falls back to this
  ADR's realm swap.
- The prelude exposes internal hooks for the app's refresh preamble:
  `__korvid_hot_register_handler`, `__korvid_hot_boundary`,
  `__korvid_hot_stable`, `__korvid_hot_boundaries`,
  `__korvid_hot_stable_modules`, `__korvid_hot_active` and
  `__korvid_hot_apply`. Boundary/stable ids are project-relative module keys.
- `createReactRenderer(reconcilerFactory, options?)` now accepts an optional
  `{ fastRefresh }` refresh-runtime object: it installs the Fast Refresh
  DevTools hook before reconciler injection and registers the prelude hot-apply
  handler that calls `performReactRefresh()`.
- The Node-free dev path (`examples/react` and `korvid init --template react`)
  keeps JSX sources in `src/`; Korvid compiles `.jsx` with Slag's classic React
  JSX factory and watches `src/**` itself. `examples/react` maps `react` and
  `react-reconciler` to a committed production vendor ESM module via
  `[modules]` while `[dev.modules]` selects the development vendor with
  `react-refresh/runtime` under `korvid dev`. The React template instead
  declares `react`, `react-reconciler`, `react-refresh` and `scheduler` as npm
  `[dependencies]` with a pinned `korvid.lock` (`korvid install` populates the
  store) and wires Fast Refresh through the `korvid-refresh` alias in
  `src/renderer.js` (`[dev.modules]` maps it to `src/refresh.js` importing
  `react-refresh/runtime`; `[modules]` maps it to `src/refresh.prod.js`
  exporting `null`, so production builds never evaluate the throwing production
  runtime). Development commands (`dev`/`run`/`test`) select
  `process.env.NODE_ENV = "development"`, development CJS branches and
  `[dev.modules]`; `build`/`check` and compiled snapshots use production.
  Korvid's Rust `.jsx` instrumentation appends refresh registrations and
  boundary markers before hot replacement; no Node, Babel or esbuild process is
  involved.
- That track is separate from realm-swap reload and does not block the general
  capability; non-React apps keep using this realm swap.

React host trees and `uniformList` roots remount on reload. GPUI retained
state may still match when explicit or path-derived element ids line up, and
data state can live in keyed entities.

### 7. Public API and contract

- Add `EntityOptions` with an optional `key` to the `"korvid"` contract:
  `createEntity<T>(initial: T, options?: { key?: string }): Entity<T>`.
  This is additive (API minor bump) and leaves existing callers unchanged.
- No public reload API is added; dev reload remains a dev-session/runtime behavior (in the CLI process for stock projects, inside `host-dev` for plugin projects, or in the CLI process with a dynamic plugin library under `--dynamic-plugin`; ADR 023/024).
- Update `crates/contract/src/korvid.rs`, regenerate `types/korvid.d.ts`,
  update `types/api-usage.ts`, and record the semantics in `docs/bindings.md`
  and `docs/cli.md`.
- Record the decision in a new ADR (state-preserving development reload)
  amending/superseding the "state-preserving hot reload is out of scope" clause
  of ADR 016. Done: [ADR 019](adr/0019-state-preserving-dev-reload.md).

### 8. Diagnostics

- Non-serializable hook/entity values: `console.warn` once per skipped slot
  with the component path or entity key, and fall back to initial/unkeyed
  behavior.
- Hook kind mismatch on a restored frame: silently restart that frame from the
  mismatched index (an ordinary code edit), not a render error.
- Malformed or unknown-version snapshot: warn and start with no state; the
  reload itself still succeeds.
- Export/teardown errors: logged as `korvid: hot ...` diagnostics; they never
  block a valid new realm or resurrect a torn-down old one.
- Failed reloads record the error in `Shared` and show it as an in-window dev
  overlay over the still-running app; the next successful reload clears it.

## Tests

- **Prelude/headless integration** (`crates/korvid` with a real Slag context):
  codec round-trips for every supported type and cycle/unsupported refusals;
  export/import of hook slots and keyed entities; unkeyed entity reset;
  duplicate key error; hook kind mismatch resets at the first mismatch;
  `useEffect` runs again on mount after restore with restored state; context
  re-resolves; dropped `memo`/`callback`.
- **GPUI reload test** (extend the disk reload tests in `view.rs`): click a
  counter, edit `main`/component source, `Shared::reload`, assert the displayed
  count is kept and a failed reload keeps both realm and state; edit the
  initial value and confirm restored state wins; rename/remove a component path
  and confirm its state drops; keyed entity persists across reload while an
  unkeyed entity resets; input text/selection survives for the same window and
  element id.
- **UniformList**: item component state survives a reload while the item is
  visible; scrolled-out items do not resurrect; stale pending item frames are
  dropped after the first item round.
- **Conformance/contract**: `EntityOptions` in the contract schema,
  generated `types/korvid.d.ts`, usage test, and prelude export check.
- **Regression**: compiled `build` path unchanged (no hot globals called);
  `korvid test` unaffected; failed reload remains the previous realm's state.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep the old realm alive and move JS values directly | Slag values belong to their context; there is no cross-realm value transfer. A JSON snapshot is the portable boundary. |
| Keep the old realm as the state owner and expose it to the new realm | Requires cross-realm references or an RPC layer for every read/write and keeps all old closures/timeouts alive; defeats the clean realm swap and leaks old module graph. |
| Snapshot React fibers and restore hook state into a new tree | React's reconciler exposes no supported hook-state import; fiber internals are experimental and drift with every React version. |
| Auto-persist every entity with no key | Old and new module graphs have no shared object identity to match entities; explicit keys are the only stable identity. Deriving from call sites is unreliable. |
| Persist closures/effects across realms | Functions belong to the old realm; new code must run its own effects and setters against the new realm. |
| Keep `useMemo`/effect deps and skip new effects | New code may have changed effect bodies or dependencies; running effects fresh is safer and matches mount semantics. |
| Fast Refresh first (module hot replacement) | Needs a Slag module-invalidation API and a build transform for React; the realm-swap snapshot gives general headless/desktop apps state preservation with no upstream dependency. |

## Risks and open questions

- **Path identity is structural.** Inserting wrappers, reordering unkeyed
  siblings or changing `uniformList` keys resets or shifts state. This is
  already true between renders; reload makes it worth documenting keying rules
  prominently.
- **State size and cost.** Every reload serializes all keyed hook/entity
  values. Large stores or expensive getters could make reloads slow; the codec
  should cap/flag oversized values and document that keyed entities should
  hold data, not caches.
- **Multi-window order (decided).** State attaches by window slot/open order:
  `main` must open windows in the same order (as ADR 016 already requires for
  window reuse). `openWindow` calls the new `main` did not make have their
  pending state pruned by the host, so a later window cannot resurrect old
  state; reordering windows still attaches state by slot rather than by kind
  or title.
- **Getters and proxies.** Encoding plain objects rejects accessor properties
  instead of invoking getters, and skips the slot with a warning; proxy traps
  can still run when reading. Document the data-only rule for keyed state.
- **Entity creation timing.** Module-scope keyed entities restore during entry
  evaluation; keyed entities created lazily in a component still restore when
  first created, but unclaimed pending values live until the next reload.
  Document module scope as the intended pattern.
- **React expectations.** Users may expect `useState` to survive too. The
  keyed-entity + `useSyncExternalStore` pattern is documented in `docs/react.md`
  and exercised by `PersistentPanel` in `examples/react`; arbitrary React hooks
  still need Fast Refresh/module hot replacement.
- **Input transfer across changed layouts.** Reusing input text by element id
  assumes stable element ids; explicit ids or keyed paths are needed for
  dynamic forms.
- **Compiled snapshot size.** Hidden hot globals and codec add bytes to every
  runtime snapshot; keep the codec minimal and measure payload growth.

## Suggested implementation order

1. **Prelude snapshot core (done)**: tagged codec, `__korvid_hot_export` /
   `__korvid_hot_import` / `__korvid_hot_teardown`, pending frame/entity
   tables, keyed `createEntity` option, hook restore/mismatch rules, warnings;
   prelude/headless integration tests.
2. **Rust reload integration (done)**: export/import/teardown ordering in
   `Shared::reload`, input and focus carry-over in `commit_reload`, GPUI disk
   reload tests (state kept, failed reload intact, input text/caret/focus),
   contract/type/docs updates, new ADR 019 amending ADR 016.
3. **UniformList and multi-window edge cases (done)**: pending item frame
   restore and deferred pruning, unopened-window pending pruning via
   `__korvid_hot_prune_windows`, stable open-order rule; prelude and GPUI
   reload tests.
4. **React layer (done)**: document and test the keyed-entity +
   `useSyncExternalStore` pattern in `examples/react` (`PersistentPanel` and
   the keyed-entity test); arbitrary React hook state moves to the Fast
   Refresh/module hot-replacement design in ADR 022.
