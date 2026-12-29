# ADR 022 — Module hot replacement and React Fast Refresh

- Status: Accepted; Slag API and pin bump landed (`18787066`), Korvid hot-update planner and adapter `{ fastRefresh }` option landed, dev build tooling implemented
- Date: 2026-12-28
- Related: [ADR 004](0004-state-model.md),
  [ADR 006](0006-js-module-resolution.md),
  [ADR 016](0016-disk-execution-and-live-reload.md),
  [ADR 017](0017-compiled-slag-snapshots.md),
  [ADR 019](0019-state-preserving-dev-reload.md);
  `docs/hot-reload.md`, `docs/react.md`, `docs/bindings.md`, `docs/cli.md`

## Context

Development reload is a realm swap (ADR 016) with a data-only state snapshot
across the swap (ADR 019). That preserves ordinary Korvid hook slots, keyed
entities, inputs and focus, but React component-local `useState`/`useReducer`/
`useRef` still reset because the reconciler and every fiber belong to the old
realm. Arbitrary React state needs the React Fast Refresh model: keep the
realm and reconciler alive, replace the changed component modules in place,
re-register their component types, and let the reconciler swap component
families on the existing fibers.

Slag currently has no module invalidation surface. `Realm.loaded_modules` caches
one `SourceTextModule` per resolved specifier, and module instantiation captures
each import as an indirect binding `(target environment, target binding name)`.
Replacing an entry in the cache or re-registering a source leaves existing
importers bound to the old environment and its old bindings. Module records also
own the cached namespace object, status, evaluation capability and cycle state;
they are designed to be evaluated once.

React 19's `react-reconciler` development build exposes Fast Refresh hooks to
the DevTools global hook (`scheduleRefresh`, `setRefreshHandler`,
`scheduleRoot`). `react-refresh/runtime` drives them: changed component modules
re-evaluate, call `$RefreshReg$` with stable family IDs, and
`performReactRefresh()` updates mounted roots, preserving fiber state when the
component's hook signature is compatible and remounting it when it is not. The
React runtime and transform remain app-bundled (the thin adapter has no React
dependency, ADR 006/`docs/react.md`).

## Decision

### 1. Slag: staged, in-place module replacement

Slag gains an explicit development-only module replacement API (names
indicative; the upstream design is recorded in the Slag repository) with these
semantics:

- **The host passes a batch of resolved module specifiers and new source
  bytes.** All updated modules are parsed and linked together in a staging
  layer that resolves imports over the **old graph for unchanged modules and the
  staged records for updated modules**. Newly imported modules can be compiled
  from the registered source table; missing modules fail the update. Evaluation
  order follows the staged dependency graph.
- **The module identity, handle, namespace object and `loaded_modules` key stay
  the same.** An updated module's cached namespace object keeps working because
  its exported property set is unchanged, and namespace reads resolve through
  the module record's current environment. `import.meta` identity is preserved.
  Source text, AST, module records (`requested_modules`, import/export entries),
  evaluation status and top-level capability are replaced at commit so stack
  traces and dynamic imports see the new code.
- **Stable export interface is required.** For every updated module, every
  exported name must resolve to the same defining module and local binding name
  (or the same namespace/source/deferred kind) as before; the module's **imports
  may change** (added/removed imports resolve in the staged layer). If an export
  is added, removed, renamed or retargeted, the update is reported as
  `IncompatibleExports` and the caller must use the full realm reload; existing
  importers hold indirect bindings by local name and must not be silently
  pointed at a different export.
- **Commit retargets importers, not re-evaluated code.** Staging evaluates each
  updated module into a fresh module environment; existing closures and modules
  are untouched until every staged module links and evaluates synchronously. At
  commit, Slag walks the module environments of loaded modules (and staged
  modules) and retargets every indirect import binding whose target environment
  is an old updated-module environment to the matching new environment. Because
  the export interface is stable, existing indirect bindings and cached
  namespaces become live views of the new environment with no importer rewrite.
  Old environments remain reachable only from old closures and are collected
  normally; module-level state in a re-evaluated module starts fresh.
- **Evaluation is synchronous and staged; failures keep the old graph live.**
  Only modules whose old and new code have no top-level await, are not currently
  evaluating/asynchronously evaluating, and have no evaluation error can be
  replaced. A staged evaluation error discards the staged records and reports
  the error; the old module records, environments and importers remain bound to
  the old version. Top-level side effects performed before the throw are not
  rolled back. Static import cycles among fully evaluated, stable-interface
  modules may be replaced; an active async cycle or a TLA module is rejected as
  `UnsupportedModule`.
- **Read-only graph introspection accompanies the API.** The same Surface
  exposes resolved static dependency/importers (canonical specifier keys) so a
  host can plan propagation without re-parsing JavaScript. Dynamic imports are
  not part of the static graph; subsequent `import()` calls see the updated
  module handle and namespace.
- **No snapshot format change.** Module hot replacement is a runtime,
  development-only API on the embedding context. Compiled snapshots remain
  immutable (ADR 017) and carry no hot-update path; `FORMAT_VERSION` stays
  unchanged.

The implementation is staged so a failed parse/link never mutates committed
modules. Evaluation is the only phase that can run new user code; the old graph
stays live for recovery and the dev error overlay.

### 2. Korvid: hot update planning and fallback

- **Only opt-in hot updates skip the realm swap.** Korvid keeps ADR 019's
  state-preserving realm swap as the default and fallback. A realm opts into
  module hot replacement when JavaScript registers a hot-apply handler (in v1,
  `"korvid/react"` does so when configured with a Fast Refresh runtime). Without
  a handler, all file changes use the existing realm reload exactly as today.
- **Watcher classification.** Manifest, host-plugin, entry-module and stable
  vendor-module changes keep the existing full-realm reload/restart path.
  Changes to non-JavaScript imports/assets (JSON/text/bytes) and module
  interface changes (`IncompatibleExports`), unloaded modules, TLA/active-async
  modules or propagation that reaches the entry module fall back to the realm
  swap (ADR 019), preserving what the snapshot codec can carry. A syntax, link
  or evaluation error in a hot-eligible change shows the existing dev error
  overlay and keeps the old module graph live; the next successful change tries
  a hot update again.
- **Propagation follows boundary modules.** The build's React Refresh transform
  marks modules whose exports are React components only as refresh boundaries
  (the standard Vite/React boundary rule). For each changed module, Korvid asks
  Slag for its static importers and walks upward until every path reaches a
  boundary module; boundary modules are re-evaluated with the changed module in
  the same batch so their top-level code re-registers components. If a path
  reaches the entry or a non-boundary root, the update is not hot-safe and
  falls back to the realm swap. A changed module that is itself a boundary is
  re-evaluated alone. Helpers and hooks propagate to their importing component
  boundaries, so a component module is re-evaluated and re-registered when its
  dependency changes.
- **Commit notification.** After a successful Slag batch commit, the runner
  calls the prelude's hidden hot-apply entry point on the UI thread. The
  prelude invokes registered handlers (React Refresh calls
  `performReactRefresh()`), notifies all live windows, pumps jobs/effects and
  clears the reload error overlay. The adapter's registered handler runs inside
  the existing UI-thread entry, so no JS runs on a worker thread.
- **Reload state and host state.** A successful hot update keeps the realm,
  React roots, reconciler, timers, pending jobs and host state alive. A fallback
  realm reload still runs the ADR 019 export/import and carries inputs, focus
  and storage as today. In-flight module-scope timers/requests from a replaced
  module are not cancelled in v1; new code owns them and React effects clean up
  on refresh.

### 3. React adapter and runtime integration

- **No React dependency in Korvid.** The app keeps bundling `react`,
  `react-reconciler`, `scheduler` and `react-refresh/runtime`. The refresh
  runtime lives in the app's stable vendor module, not in the hot module graph.
- **Refresh preamble contract.** Every transformed app module evaluates after
  the vendor/preamble module that installs the standard globals
  `globalThis.$RefreshReg$` and `globalThis.$RefreshSig$` and calls
  `refreshRuntime.injectIntoGlobalHook(globalThis)` before any renderer calls
  `injectIntoDevTools()`. Transformed modules import React from the stable
  vendor module, so module evaluation order guarantees the preamble runs first.
  The transform emits a boundary marker (a preamble call carrying the stable
  module id) for modules whose exports are components only; the preamble stores
  the boundary set for Korvid's planner.
- **Adapter API.** `createReactRenderer(reconcilerFactory, options?)` gains an
  optional second argument with the Fast Refresh runtime
  (`{ fastRefresh: refreshRuntime }`); no new module export is added. When
  present, the adapter ensures `injectIntoGlobalHook(globalThis)` has run
  before its first `injectIntoDevTools()`, registers a prelude hot-apply
  handler that calls `refreshRuntime.performReactRefresh()`, and keeps
  `injectIntoDevTools()` registration intact so the reconciler exposes
  `scheduleRefresh`/`setRefreshHandler` to the refresh runtime. The existing
  `injectIntoDevTools()` export method remains for apps that install their own
  DevTools hook.
- **Component state rules are React Refresh's.** Matching hook signatures
  preserve component-local `useState`/`useReducer`/`useRef`; changed hook order
  or incompatible custom hook signatures mark the family stale and remount that
  component. Class components remount. `memo`/`forwardRef` families are
  handled by `react-refresh/runtime`. Shared state outside React continues to
  use keyed entities; component-local state now survives edits that only touch
  component code. Module-level variables in a replaced module reset (new
  environment). Modules that capture imported values outside components should
  be component boundaries or accept a full realm reload; this matches standard
  Fast Refresh limits.
- **Both real and headless hosts.** The adapter's hot-apply handler works in
  headless tests too: tests can drive a Slag hot update + hot-apply and assert
  state retention and remounting without GPUI. The real host calls the same
  handler and repaints windows through normal notifications.

### 4. Development build tooling

Fast Refresh requires React development builds, module identity stability and
splitting the stable runtime from refreshed app modules. The existing single
`src/vendor/app.js` production bundle is not enough because it embeds React,
reconciler and app code in one module; re-evaluating it would replace the
reconciler itself.

- **Production output is unchanged.** `korvid build` still consumes the app's
  bundled/minified ESM with no refresh instrumentation and `NODE_ENV` set to
  production; Fast Refresh code is not included in compiled snapshots.
- **Dev output is a two-part ESM layout.** The template/example's dev build
  emits:
  1. a stable vendor module containing `react`, `react-reconciler`,
     `scheduler`, `react-refresh/runtime` and the refresh preamble setup
     (globals, `injectIntoGlobalHook`, boundary registry); and
  2. one ESM module per app source file, with JSX compiled, bare React imports
     resolved to the vendor module, and the standard `react-refresh/babel`
     transform applied with a stable project-relative module id.
  Generated dev modules live in a documented project directory included by
  `korvid dev`; `korvid init --template react` and `examples/react` gain a
  `build:dev` script (with a watch mode) using the app's own esbuild/Babel
  toolchain. Korvid does not implement a bundler (ADR 006), and the dev build
  remains opt-in for non-React projects.
- **Tooling is standard.** Use `react-refresh/babel` (MIT) and the
  `react-refresh/runtime` package from npm as normal app dev dependencies, with
  esbuild producing the modules (a small Babel/esbuild plugin wrapper or script)
  and a stable vendor prebundle. No custom Fast Refresh protocol is invented;
  the only Korvid-specific addition is the boundary marker/preamble hook and
  the adapter option.

### 5. Non-React and future hooks

The Slag engine primitive is general and usable by non-React apps, but v1
exposes no user-facing `import.meta.hot` API. Non-React dev reloads keep using
ADR 019's realm swap. A later ADR can layer `accept`/`dispose`/module state
preservation on the same Slag API and boundary planner without another engine
change.

## Consequences

- Editing component code in `korvid dev` preserves React component-local state
  (with React Refresh signature rules) without a realm swap, while edits that
  change exports, the entry, the vendor runtime or non-JS imports fall back to
  the existing state-preserving realm swap.
- Slag must add and test module replacement, import-binding retargeting and
  graph introspection; this is an upstream API/pin bump. Existing compiled
  snapshots and the snapshot format stay compatible.
- Module-level state in re-evaluated modules resets; old closures keep the old
  environment. Side effects from a failed staged evaluation are not rolled back.
- React apps need a dev-specific multi-module build and development React
  bundles; production bundles and runtime behaviour are unchanged. Fast Refresh
  only works with the reconciler's development build.
- `"korvid/react"` gains an optional constructor argument (additive contract
  update) and prelude hidden hooks for hot-apply registration; no new module
  export is introduced. Preloaded UI state stays on the existing ADR 019 path
  when hot update falls back.
- Tests must cover both layers: Slag unit tests for staged replacement, live
  import bindings, namespace/dynamic-import visibility, cycles, new imports,
  evaluator rollback and interface rejection; Korvid headless/GPUI tests for
  state-preserving component edits, hook-signature remounts, helper propagation
  to boundaries, fallback on incompatible changes, error overlay and non-React
  fallback.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Serialize React fibers/hook state across the realm swap (ADR 019 extended) | Reconciler fiber internals are private and version-fragile; Fast Refresh is React's supported hook-swap mechanism |
| Replace module records in the cache and re-run the whole app graph | Re-evaluates React/reconciler and bootstrap modules, destroying the renderer and all component state; not a hot update |
| Mutate the old module environment in place | An evaluation error leaves the live graph half-updated; fresh staged environments with a commit-time binding retarget keep the old graph recoverable |
| Allow export interface changes and rewrite importer bindings | Indirect import bindings are keyed by local names and may be shared through re-exports and namespaces; rejecting interface changes and falling back is simpler and safe |
| Bundle React and app code into one hot module | Re-evaluating the bundle recreates the reconciler and React runtime; the vendor module must stay stable |
| Ship a fixed Fast Refresh transform/runtime in Korvid | Keeps Korvid tied to a React version and contradicts the thin-adapter/no-React-dependency boundary; the app already owns its React build |
| Use Slag module hot replacement for every non-React change | Existing callbacks may capture old values at setup; non-React apps keep the predictable realm swap until a general accept/dispose contract is designed |
| Add a Korvid bundler/Vite dev server | Out of scope (ADR 006); the app's existing esbuild/Babel toolchain can emit the dev module layout |

## Amendment log

- 2026-12-29: Section 4's app-side esbuild/Babel toolchain was replaced by a
  Node-free layout. The React template/example keep `.jsx` sources in `src/`;
  Korvid compiles them with Slag's classic React JSX config, manifest
  `[modules]`/`[dev.modules]` select committed production/development React +
  reconciler + refresh vendor ESM modules, and Korvid's Rust `.jsx`
  instrumentation appends refresh registrations and boundary markers before
  disk execution and hot replacement. `korvid dev` watches `src/**` itself; no
  Node watcher or external build command runs. Slag `5e4949a6` fixes snapshot
  restore for functions declared in JSX modules.
- 2026-12-29: The React template (ADR 026 amendment) switched from committed
  vendor modules with `[modules]`/`[dev.modules]` aliases to npm
  `[dependencies]` (`react`, `react-reconciler`, `scheduler`) with a pinned
  `korvid.lock` populated by `korvid install`. It ships no react-refresh
  runtime, so component hot updates fall back to realm reload until one is
  wired; `examples/react` keeps the vendored production/development modules
  and aliases for the Fast Refresh demo.
- 2026-12-29: The React template now depends on `react-refresh@0.17.0` from
  npm and wires Fast Refresh through `react-refresh/runtime` in
  `src/renderer.js`. CommonJS analysis prunes statically dead
  `process.env.NODE_ENV` branches under the development policy, so the
  throwing production runtime is not bundled. `examples/react` keeps its
  vendored production/development modules and aliases.
- 2026-12-29: `examples/react` switched to the same npm dependency setup as
  the React template: `[dependencies]` `react`/`react-reconciler`/
  `react-refresh`/`scheduler` with a pinned `korvid.lock`, `src/refresh.js`
  (`react-refresh/runtime`) in `[dev.modules]` and `src/refresh.prod.js`
  (`export default null`) in `[modules]` under the `korvid-refresh` alias, and
  no committed `src/vendor` files. The example's headless suite now has 19
  tests, including the Fast Refresh runtime wiring assertion.
