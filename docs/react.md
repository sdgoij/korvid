# React on Korvid: custom renderer research

- Status: Design proposal; steps 0–5 implemented (including gpui-kit host types)
- Date: 2026-12-28
- Related: [ADR 004](adr/0004-state-model.md), [ADR 006](adr/0006-js-module-resolution.md),
  [ADR 009](adr/0009-runtime-stack.md), [ADR 011](adr/0011-headless-js-tests.md),
  [ADR 012](adr/0012-native-single-line-text-input.md),
  [ADR 017](adr/0017-compiled-slag-snapshots.md),
  [ADR 018](adr/0018-rust-owned-js-contract-schema.md);
  `docs/bindings.md`, `docs/cli.md`

## Summary

Running React on Korvid is feasible and does not require changing the Rust
rendering pipeline. React 19 and `react-reconciler` in mutation mode can own a
plain JavaScript host tree whose commit phase serializes to the same element
description JSON that `crates/korvid/src/convert.rs` already turns into GPUI
elements.

A throwaway spike (React 19.3.1, `react-reconciler` 0.34.0, `scheduler` 0.28.0,
bundled to one ESM module with esbuild) ran on the pinned Slag rev under the
headless `korvid test` runner. Mounting a component, flushing a state update,
keyed reordering, host refs and `useEffect` all worked. The production bundle
also passed the `korvid check` snapshot compile step (ADR 017).

Two Slag prerequisites landed upstream: the parser retries a native-stack
headroom failure on a larger thread (`1a577d34`), and the JSX extension gained
a configurable classic factory with module-source support (`d977d16a`). Korvid
now pins `d977d16a`, so the first implementation step is done: the spike was
re-run on that pin, including the unminified development bundle and a module
using classic `React.createElement` JSX. The pin has since moved to
`18787066`, which adds Slag's development module hot replacement API
(`docs/adr/0022-module-hot-replacement-and-fast-refresh.md`). Step 2 adds the built-in
`"korvid/react"` adapter and `examples/react` fixture (mount, updates, keyed
reorder and effects). Step 3 adds the synthetic React event layer (capture and
bubble, `stopPropagation`/`preventDefault`, update priorities), `input`
change/submit events with controlled values, `onMouseEnter`/`onMouseLeave` via
hover, focus/blur bubbling, and ARIA-to-descriptor accessibility mapping. Step
4 settles the tooling workflow: thin adapter with app-supplied React and a
`korvid init --template react` scaffold with TypeScript `jsx: react-jsx`
configuration. The template and `examples/react` originally committed
esbuild-built vendor bundles; both now declare `react`, `react-reconciler`,
`react-refresh` and `scheduler` as npm `[dependencies]` with a pinned
`korvid.lock` and wire Fast Refresh through a dev-only `korvid-refresh` alias
(`src/refresh.js` in `[dev.modules]`, `src/refresh.prod.js` in `[modules]`) so
production builds never evaluate the throwing `react-refresh` production
runtime (ADR 026, phase 3); neither ships `src/vendor` files.

Two things this document is careful about:

- **Scope**: a custom renderer runs React's component model (function
  components, hooks, context, state, reconciliation) against Korvid host
  primitives. It does not make web React apps run unchanged: there is no DOM,
  no CSS engine, no `className`, no DOM measurement and no `react-dom`.
- **Ownership**: `react-reconciler`'s host config is explicitly experimental and
  does not follow React's versioning (its README says so). The adapter must be
  isolated, pinned in lockstep with `react` and `scheduler`, and covered by
  conformance tests so a version bump has a small, testable blast radius.

## Verified spike

Packages pulled from npm on 2026-12-28:

| Package | Version | Notes |
|---|---|---|
| `react` | 19.3.1 | No `react-dom`; no DOM globals used |
| `react-reconciler` | 0.34.0 | Peer `react ^19.3.0`, depends on `scheduler ^0.28.0` |
| `scheduler` | 0.28.0 | Falls back to `Date.now` and `setTimeout` when `performance`/`MessageChannel` are absent |

Build command that produced the tested module:

```sh
esbuild app.jsx --bundle --format=esm --platform=neutral --jsx=automatic \
  --define:process.env.NODE_ENV='"production"' \
  --external:korvid --external:korvid/* \
  --outfile=src/vendor/react-app.js
```

The test module (about 6 KB of source plus the React runtime) ran in the
existing `tests/react.test.js` flow on the real runner with
`KORVID_DISK_CONFIG` and `KORVID_TEST=1`; `target/debug/runner.exe` was rebuilt
first because the pre-existing binary predated ADR 016.

Spike tests that passed:

| Test | What it proves |
|---|---|
| Render a component | `createInstance` / `createTextInstance` / `appendInitialChild` / `appendChildToContainer` / `resetAfterCommit` path works; JSX through `react/jsx-runtime` works |
| Flush a state update | React 19's sync commit path works through `flushSyncFromReconciler` and mutates host nodes |
| Keyed reorder | `insertBefore` and `commitUpdate` keep child order correct |
| Refs and effects | `getPublicInstance` supplies ref values; `flushPassiveEffects` runs `useEffect` |

Observed facts that matter for the design:

- **Production bundle compiles to a snapshot.** `korvid check` succeeded on the
  production esbuild output (2 files, 943,267-byte payload in the dev-min case;
  3 files, 1,662,632 bytes with the unminified production bundle). No top-level
  host call tripped ADR 017's purity rule. The production `react-reconciler` and
  `scheduler` contain no `eval` or `new Function`; the only `window` reference
  is guarded by `typeof window`.
- **Sizes.** React + reconciler + scheduler + a sample component: about 147 KB
  minified ESM (production), 496 KB unminified (production), 282 KB minified
  (development). Compare with the prelude's own size when pricing startup and
  snapshot bytes.
- **Slag's host environment is enough.** Slag installs `console`, `setTimeout`,
  `setInterval`, `clearTimeout`, `clearInterval` and `queueMicrotask`; it has no
  `MessageChannel`, `requestAnimationFrame` or `setImmediate`. Korvid's prelude
  now installs `performance.now`/`timeOrigin` from a monotonic host clock, so
  `scheduler` 0.28 takes its `performance.now` path; with no `MessageChannel` it
  still schedules through `setTimeout`, and those paths work on Slag.
- **`resolveUpdatePriority` must be stateful.** The spike initially returned a
  constant `DefaultEventPriority` from `resolveUpdatePriority()` while
  `setCurrentUpdatePriority()` stored into a variable. Updates then got a
  default lane, and `flushSyncFromReconciler` never flushed them. Returning the
  stored priority fixed sync updates. This is the React 19 replacement for the
  older `getCurrentEventPriority` host config field.
- **`updateContainerSync` does not flush by itself.** In 0.34.0 it enqueues work
  and returns the lane; `flushSyncFromReconciler(fn)` is the custom-renderer
  form of `flushSync` and flushes in its `finally` path. `flushPassiveEffects()`
  is exported separately for effects.
- **Development build and Slag's parser (fixed in Slag).** The unminified
  development bundle initially failed `korvid check` (and test-module load) with
  `Source is nested too deeply`. Its maximum parser depth was only 26, so the
  refusal was the parser's native-stack headroom probe on the default 1 MiB
  Windows thread, not `MAX_PARSE_DEPTH` (96). Slag now reports the two causes
  distinctly and retries a headroom refusal on a scoped 16 MiB thread
  (`1a577d34`), and Korvid's pin now includes it: the re-run spike confirms an
  824 KB unminified development bundle passes `korvid check`. The minified
  development and production bundles already compiled on the older pin.
- **Headless tests do not advance timers.** An `async` test awaiting
  `setTimeout(30)` failed with `test did not settle after 100 rounds of pending
  jobs`: `run_jobs_headless` drains microtasks but does not wait for timer
  deadlines. Sync updates inside `flushSyncFromReconciler` pass. React's normal
  scheduled work works in the real GPUI host, which pumps timers
  (`next_pump_delay` -> `timer_tick` -> `run_jobs`), but headless tests need
  explicit flush or a way to advance timers.
- **Slag's JSX parser now supports a configurable classic factory and module
  sources.** The parser formerly hardcoded `rlx.h(...)` and was reachable only
  through script eval (`eval_jsx`), not ESM module sources. Slag `d977d16a`
  replaces the boolean switch with `JsxConfig`: a validated classic factory
  path (`React.createElement`) and a fragment strategy (`Array`, `Element` such
  as `React.Fragment`, or `Unsupported`). It adds `parse_script_with_jsx` /
  `parse_module_with_jsx`, script and module runtime configuration
  (`Context::eval_with_jsx`, `set_jsx_config`, per-source
  `add_module_source_with_jsx`), CLI `--jsx-factory` / `--jsx-fragment` flags,
  and per-module snapshot records (`FORMAT_VERSION` 2 -> 3). Classic React JSX
  therefore no longer needs an external transform when a `React` binding is in
  scope, but the automatic runtime (`react/jsx-runtime` imports, `jsx`/`jsxs`,
  `jsxDEV`) remains a Slag phase-2 follow-up. React itself is CommonJS and
  still needs bundling to ESM by the app's toolchain.

## How a React custom renderer is shaped

A custom renderer is `react-reconciler` plus a host config object. React owns
the fiber tree, scheduling, hooks, context, error boundaries, Suspense and
reconciliation; the host config owns "instances" (host nodes) and commit
mutations. Events are **not** part of `react-reconciler`; the renderer implements
them (React Native, react-three-fiber and Ink all do their own event handling).

Ink 8.0.0 (terminal renderer) depends on `react-reconciler ^0.34.0` and
`yoga-layout`; `@react-three/fiber` 9.8.2 develops against
`react-reconciler ^0.34.0`. Both are useful peer references; React Native's
Fabric/Paper configs are the upstream examples linked from the reconciler
README.

### Mode and API surface (verified against 0.34.0)

Use **mutation mode** (`supportsMutation: true`, `supportsPersistence: false`,
`supportsHydration: false`), matching a host that builds a new tree per
response and mutates nodes incrementally otherwise.

Core entry points exported by the package:

```js
const renderer = Reconciler(hostConfig);
const root = renderer.createContainer(
  containerInfo, tag, hydrationCallbacks, isStrictMode,
  concurrentUpdatesByDefaultOverride, identifierPrefix,
  onUncaughtError, onCaughtError, onRecoverableError,
  onDefaultTransitionIndicator,
);
renderer.updateContainer(element, root, null, null);
renderer.flushSyncFromReconciler(() => { /* update */ });
renderer.flushPassiveEffects();
```

`tag` is `ConcurrentRoot` (1) or `LegacyRoot` (0) from
`react-reconciler/constants`. `IdentifierPrefix` can stay empty; error callbacks
should route to Korvid's error reporting rather than throwing out of commit.

Host config members that the spike needed (signatures are the 0.34.0 call
shapes, not the older README wording):

| Group | Members | Notes |
|---|---|---|
| Identity | `rendererVersion`, `rendererPackageName`, `isPrimaryRenderer: true`, `supportsMutation: true`, `supportsPersistence: false`, `supportsHydration: false`, `supportsResources: false`, `supportsSingletons: false`, `supportsTestSelectors: false` | Optional feature flags must be explicitly false or absent |
| Instances | `createInstance(type, props, rootContainer, hostContext, internalHandle)`, `createTextInstance(text, rootContainer, hostContext, internalHandle)`, `appendInitialChild(parent, child)`, `finalizeInitialChildren(instance, type, props, hostContext)`, `shouldSetTextContent(type, props)` | Render phase; do not touch other nodes or register events here |
| Commit | `prepareForCommit(containerInfo)`, `resetAfterCommit(containerInfo)`, `commitUpdate(instance, type, oldProps, newProps, internalHandle)`, `commitTextUpdate(textInstance, oldText, newText)`, `commitMount(instance, type, props, internalHandle)`, `appendChild`, `appendChildToContainer`, `insertBefore`, `insertInContainerBefore`, `removeChild`, `removeChildFromContainer`, `clearContainer`, `resetTextContent`, `detachDeletedInstance` | `resetAfterCommit` is the notify/commit hook |
| Context/refs | `getRootHostContext`, `getChildHostContext`, `getPublicInstance(instance)`, `preparePortalMount` | Return `null`/parent context; public instance becomes `ref.current` |
| Timing | `scheduleTimeout`, `cancelTimeout`, `noTimeout`, `supportsMicrotasks: true`, `scheduleMicrotask: queueMicrotask` | Map to Slag's globals; `noTimeout` can be `-1` |
| Priority | `getCurrentUpdatePriority`, `setCurrentUpdatePriority`, `resolveUpdatePriority` | `resolveUpdatePriority` must return the value stored by `setCurrentUpdatePriority`; event dispatch sets `DiscreteEventPriority`/`ContinuousEventPriority` around handlers |
| Suspense/commits | `maySuspendCommit`, `maySuspendCommitOnUpdate`, `maySuspendCommitInSyncRender`, `preloadInstance`, `startSuspendingCommit`, `suspendInstance`, `waitForCommitToBeReady` | Stub to false/empty/null when suspendy commit is not implemented |
| Hiding | `hideInstance`, `hideTextInstance`, `unhideInstance`, `unhideTextInstance` | Map to hidden style; needed for Suspense fallbacks |

Fields for persistence, hydration, resources, singletons, test selectors and
view transitions can be omitted or left undefined; the reconciler only calls
them when their feature flag is enabled. `commitUpdate` in 0.34.0 passes
`(instance, type, oldProps, newProps, internalHandle)`; `finalizeInitialChildren`
receives `(instance, type, props, hostContext)`. Re-check these signatures on
every reconciler bump.

## Proposed architecture

The existing pipeline is pull-based and already a good seam:

```mermaid
graph TD
    A["React app JSX (bundled with react, react-reconciler)"] --> B["korvid/react adapter: host config + React root"]
    B --> C["Host instances = descriptor tree (plain JS)"]
    C --> D["__korvid_render(windowId): serialize descriptors to JSON"]
    D --> E["Rust view.rs / convert.rs: NodeDesc -> GPUI elements"]
    E --> F["GPUI window"]
    F --> G["Native events: __korvid_dispatch -> adapter -> React synthetic event"]
    G --> B
```

### Seams in the current code

- `JsView::render` (`crates/korvid/src/view.rs`) calls `shared.render_json(window_id)`
  and then `convert::build` on the JSON.
- `Shared::render_json` (`crates/korvid/src/host.rs`) calls the global
  `__korvid_render(windowId)` (installed in `crates/korvid/src/prelude.js`).
- `renderWindow` in the prelude walks the component tree into `NodeDesc`-shaped
  JSON. `NodeDesc` is decoded in `crates/korvid/src/convert.rs`.
- Interactive identity is the descriptor `id`: `convert.rs` calls
  `element.id(node.id.clone())`, and focus handles are keyed by the same string
  (`shared.focus_handle_for(window_id, &node.id, cx)`). React instances must
  therefore emit stable, unique ids.
- Event handlers live in the prelude's private `handlers` table, are referenced
  from descriptors as numeric ids, are pruned per render by `renderWindow`'s
  `usedHandlers` set, and are dispatched by `globalThis.__korvid_dispatch`.
  `__korvid_flush_effects` runs prelude effects after the GPUI conversion;
  `__korvid_window_gone` drops per-window state.
- Windows are registered in the prelude's `windows` map by `app.openWindow`,
  which currently requires a synchronous component function.
- Built-in subpath modules have one pattern already: `"korvid/test"` is a
  source file added with `Context::add_module_source` (`host.rs`), allowed by
  `resolve_specifier` (`paths.rs`), and backed by globals installed by the
  prelude. A new `"korvid/react"` module would follow that shape and also needs
  the ADR 018 contract schema/generator update if it is public API.

No Rust converter change is needed for the tree itself if the adapter emits the
existing descriptor shape. Rust work is limited to registering a built-in
module and, if chosen, adding a small renderer hook.

### Adapter responsibilities

A new built-in `"korvid/react"` module (small, with no React dependency of its
own) would provide:

1. A host-config factory for mutation mode. It creates host instances that
   hold `{ type, props, children, parent, id, ... }` and serialize to `NodeDesc`.
2. A root/window bridge: register a React root as the renderer for a window,
   install `__korvid_render` delegation for that window, call
   `bridge().notify(windowId)` from `resetAfterCommit`, and unmount on window
   close/reload.
3. Access to the prelude's handler table, notify, effect flush and window
   cleanup. Either export narrow internal helpers from `"korvid"` or place the
   adapter's small plumbing in the prelude and have `"korvid/react"` call it.
   `registerHandler` currently derives `windowId` from the prelude's active
   render state, so React handler registration needs an explicit window id or a
   renderer-aware registration path; pruning must also use React's used-handler
   set so stale closures do not leak.

The React runtime itself stays supplied by the app (`react`,
`react-reconciler`, `react/jsx-runtime`): declared as npm `[dependencies]` and
installed into the global store through `korvid install`/`korvid.lock` (the
React template and `examples/react`, ADR 026), or bundled/vendored by the
user's toolchain as an escape hatch. That keeps the adapter independent of a particular
React release. The adapter receives or constructs the renderer through the app
entry (for example an exported helper that takes the reconciler factory and
the element).

**Implemented adapter surface (steps 2–3).** `"korvid/react"` exports
`createHostConfig()` and
`createReactRenderer(reconcilerFactory, options?)`, where the factory is the
app's bundled `react-reconciler` default export; the adapter has no React
dependency. The optional `options.fastRefresh` takes the app's
`react-refresh/runtime` object: the adapter installs its DevTools hook before
its first `reconciler.injectIntoDevTools()` call and registers a prelude
hot-apply handler that runs `performReactRefresh()`, while keeping the module's
exports unchanged and the `injectIntoDevTools()` method intact. The returned
renderer exposes `reconciler`,
`component(element)`, `openWindow(app, options, element)` and
`flushSync(callback)`. `component(element)` returns a component carrying the
window-renderer marker accepted by `app.openWindow` and `korvid test`'s
`render(component)`. Each window gets a concurrent React root;
`resetAfterCommit` notifies that window, `__korvid_flush_effects` runs
`flushPassiveEffects()` and window close/unmount runs `updateContainerSync(null)`
to clean up the root.

The descriptor serializer supports host types `div`, `text`, `img`, `svg` and
`input`, with common props `id`, `style` (Korvid descriptor style keys such as
`flexCol`, `p`, `w`, `h`, `textColor`), state styles (`hoverStyle`,
`activeStyle`, `focusStyle`, `focusVisibleStyle`, `groupHover`), `group`,
`focusable` and `tabIndex`, plus `role`/`aria-*`/`accessibility*` accessibility
props. Explicit ids get duplicate detection; otherwise host instances use
stable synthetic ids (`r<uid>`).

Events (`onClick`, `onClickCapture`, `onAuxClick`, `onMouseDown`, `onMouseUp`,
`onMouseMove`, `onMouseEnter`/`onMouseLeave`, `onScroll`, `onKeyDown`,
`onKeyUp`, `onFocus`/`onBlur`, `onInput`/`onChange`, `onSubmit`, and their
capture variants where applicable) are dispatched by a synthetic event layer:
capture walks from the root to the target, then bubble walks back down the host
ancestor chain; `stopPropagation()` halts the walk and the host bridge's
`stopPropagation()` hook halts GPUI's own bubbling, while `preventDefault()`
sets the synthetic flag. Discrete events (click, key, focus, input, submit) run
under `DiscreteEventPriority` and `flushSyncFromReconciler`; continuous events
(move, scroll, hover) use `ContinuousEventPriority`. `onMouseEnter` and
`onMouseLeave` map to GPUI's `hover` transition (synthetic `mouseenter` and
`mouseleave`), `onFocus`/`onBlur` automatically make the element focusable and
bubble through the ancestor walk, and inputs support `value`, `defaultValue`,
`placeholder`, `disabled`, controlled `onChange`/`onInput` and `onSubmit`.
Disabled inputs emit no handlers and are not focusable. `aria-label`,
`aria-selected`, `aria-expanded`, `aria-checked`/`aria-pressed` (-> `toggled`),
`aria-valuenow`/`min`/`max`/`text`, `aria-orientation`, `level`, `posinset`,
`setsize`, row/column counts and the camelCase/`accessibility*` aliases map
to the descriptor `accessibility` table with string/number normalization.
Unsupported props (`className`, unknown `on*`/`aria-*`, non-function event
handlers, `disabled` outside `<input>`) fail with explicit errors naming the
element path; `canvas` remains an explicit unsupported error until a later
step. `uniformList` is supported with React props `count` and `renderItem`:
`renderItem(index)` must return a React element so each visible index renders
through its own React root; components inside the item may use hooks
and keep per-index state for the lifetime of the list. The item roots are
disposed when the list unmounts or the window closes, and item events bubble
through the list element and its host ancestors. Portals are supported through
`renderer.createPortal(children, container, key?)`, where `container` is a
Korvid host element ref (`ReactHostNode`); the portal's host parent is the
container, so events bubble through the container's host ancestors and the
container's style (for example `absolute` + `inset: 0`) provides overlay
positioning. Suspense hiding is wired through `hideInstance`/
`unhideInstance` (`style.hidden` on the descriptor) and `hideTextInstance`/
`unhideTextInstance` (hidden text serializes as empty); the `examples/react`
test suspends mounted content, checks the hidden subtree and restores it after
the promise resolves. Host node refs expose `getBoundingClientRect()`,
`measure(callback)` (`x, y, width, height, pageX, pageY`) and
`measureInWindow(callback)` (`x, y, width, height`) on top of
`window.elementBounds`/`window.measure`: bounds are recorded from GPUI prepaint
in window coordinates; `window.measure` runs its callback after the next layout
pass (headless tests run it immediately with `null`, so React ref helpers
report zeros there). `renderer.injectIntoDevTools()` injects the reconciler
into `globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__` when a React DevTools-compatible
hook is installed (and the adapter tries this automatically before rendering a
window); with `options.fastRefresh` it installs the Fast Refresh hook first so
the reconciler exposes `scheduleRefresh`/`setRefreshHandler`. No DevTools
frontend is bundled.

`examples/react` is the Node-free example: its sources live in `src/`
(`renderer.js`, `state.js`, `components.jsx`, `elements.jsx`, `app.jsx`,
`refresh.js`, `refresh.prod.js`), and it declares `react`, `react-reconciler`,
`react-refresh` and `scheduler` as npm `[dependencies]` with a pinned
`korvid.lock` (`korvid install` populates the store; no `src/vendor` files) and
the dev-only `korvid-refresh` alias. Korvid compiles `.jsx` with Slag's classic
React JSX factory, instruments components for Fast Refresh in Rust and watches
`src/**` itself. Its `tests/react.test.js` covers mount, sync state update,
keyed reorder, passive effects, click capture/bubble, propagation stops, hover,
keyboard modifiers, focus/blur bubbling, controlled input/change/submit,
accessibility mapping, Suspense, refs, portals, `uniformList`, keyed entities,
the Fast Refresh runtime wiring and unsupported-prop errors through `korvid
test` (19 tests). The CLI conformance suite also runs the example through
`korvid check`, the compiled-snapshot headless path and the offline npm fixture
store.

### Host vocabulary and descriptors

React host types can be the Korvid primitive names directly:

| React type | Descriptor `type` | Notes |
|---|---|---|
| `div` (or a `View` alias) | `div` | Flex container; note `div()` in the prelude defaults to flex; descriptor JSON is explicit |
| `text` / `Text` | `text` | Text children become `ChildDesc::Text` strings; `text` builds through `build_box` |
| `img` | `img` | `src`, `objectFit`; leaf |
| `svg` | `svg` | exactly one of `path`, `externalPath`, `data`; leaf |
| `canvas` | `canvas` | `paint` handler id; leaf and non-interactive |
| `input` | `input` | `value`, `defaultValue`, `placeholder`, `disabled`; input events |
| `uniformList` | `uniformList` | `count` + `renderItem` handler id; needs a separate virtualization story (below) |
| kit component name (`Button`, `Input`, ...) or `kit` | `kit` | `props.component` selects the component; see "Kit host types" below |
| unknown type | render error | The converter rejects unknown types with the node path |

Descriptor fields map as follows:

- `id`: explicit React `id` prop if present (with duplicate detection, as the
  prelude does), otherwise a synthetic id from the stable React host instance
  (for example `r<instanceCounter>`). Do not derive it from position: React
  host instances survive reorders and GPUI retained state (hover/focus/scroll)
  keys on this id.
- `path`: diagnostic path built from the host parent chain and child index;
  converter errors and canvas/event reporting use it.
- `style`: build the snake_case style map from the React `style` prop (or
  direct style props). The valid keys and value shapes are the existing
  converter contract; reuse prelude validation where possible so errors match.
- `states`: pseudo-state refinements (`hover`, `active`, `focus`,
  `focusVisible`, `groupHover`) cannot be expressed with CSS `:hover`; expose
  them as props/objects (for example `hoverStyle`) mapping to the descriptor.
- `focusable`: React `tabIndex` / `focusable` / focus event props turn on the
  focusable descriptor and tab index; `autoFocus` can call `window.focus(id)` in
  `commitMount`.
- `accessibility`: map `role`, `aria-*` / `accessibilityId`, label/description/
  keyshortcuts and state/value props to the existing conversion table.
- `events`: React event props map to descriptor event keys with handler ids.
- `props`: leaf-specific props (`img`, `svg`, `canvas`, `input`, `uniformList`).
- Children: text and numbers become descriptor text children; arrays are
  flattened (React already flattens children into the element's props);
  elements become child descriptors.

### Kit host types

The gpui-kit component registry is exposed to React as host types. A React
element is treated as a kit node when its type is a registered component name
(`<Button label="Save" variant="primary" />`) or the generic `<kit
component="Button" ... />` form; both serialize as `type: "kit"` with
`props.component` set. Accepted props and children rules mirror the Rust
registry (`docs/bindings.md`, "gpui-kit layer"):

- **Components.** Button, Label, Icon, Checkbox, Switch, Input, Textarea,
  Select, Combobox, Tooltip, Popover, Dialog, Notification, Markdown,
  Resizable, Grid, Chart, Table, Tree, CodeEditor and Dock. Each accepts exactly
  its registry props plus the common
  React props (`id`, `style`, `hoverStyle`/`activeStyle`/`focusStyle`/
  `focusVisibleStyle`, `group`, `groupHover`, `focusable`, `tabIndex`),
  accessibility props and supported events. Unknown components, unknown props
  and event props a component does not dispatch fail at render time with a
  path-scoped error (for example `<Button>`, which has no change event,
  rejects `onChange`).
- **Children.** Only Popover (popup content), Resizable (panels), Grid
  (grid areas) and Dock (one body per panel, in `panels` order) accept
  children; every other kit component rejects them.
- **Events.** Generic events (`onClick`, `onAuxClick`, `onMouseDown`,
  `onMouseUp`, `onMouseMove`, `onKeyDown`, `onKeyUp`, `onFocus`, `onBlur`,
  `onScroll`, plus `onMouseEnter`/`onMouseLeave` via hover) attach to the kit
  node the same way they do to primitive hosts. `onChange` maps to `change`
  on Checkbox, Switch, Select, Combobox, Popover and Grid, and to `input` on
  Input/Textarea (which also accept `onSubmit`); CodeEditor accepts `onInput`.
  Tree maps `onSelect`/`onToggle` (payloads `{ id, ids }` and
  `{ id, expanded }`); Dock maps `onLayout` (`{ layout }`, the same schema as
  the `layout` prop); Dialog maps `onConfirm`/`onCancel`/`onClose`, Notification
  `onClose`, and Resizable `onResize`; payloads are the prelude's
  (`{ checked }`, `{ value }`, `{ open }`, `{ areas }`, `{ sizes }`,
  `{ value, selection }`, `{}`). Event props are lifted into the descriptor
  `events` map and never leak into `props`.
- **State.** Checkbox/Switch/Select/Combobox/Popover/Grid are controlled (the
  handler updates React state and re-renders with the new prop). Input,
  Textarea, CodeEditor, Select, Grid, Tree and Dock entities live in `HostState`
  keyed by element id and are carried across dev realm reloads, so uncontrolled
  `defaultValue`/`defaultSelected`, selection, tree expansion, dock layout and
  grid layout survive a reload the same way primitive `input()` state does.
  `Chart` and `Table` are stateless (their props render directly), and a tree
  should pass `selected` when it wants the selection controlled. A Dock should
  pass `layout` when it wants the arrangement controlled (feed `onLayout` back
  into state and pass it back, or ignore the event to keep the live layout).

A typical kit element therefore looks like:

```jsx
import { useState } from "react";

function Toolbar() {
  const [wrap, setWrap] = useState(false);
  const [name, setName] = useState("");
  return (
    <div style={{ display: "flex", gap: 8 }}>
      <Button label="Save" variant="primary" onClick={() => console.log(name, wrap)} />
      <Checkbox label="Wrap" checked={wrap} onChange={(e) => setWrap(e.checked)} />
      <Input value={name} onChange={(e) => setName(e.value)} placeholder="Name" />
    </div>
  );
}
```

### Events

Because React reconciler does not provide events, the adapter implements the
React-facing event model:

- Map React props (`onClick`, `onAuxClick`, `onMouseDown`, `onMouseUp`,
  `onMouseMove`, `onMouseEnter`, `onMouseLeave`, `onKeyDown`, `onKeyUp`,
  `onFocus`, `onBlur`, `onScroll`, `onInput`, `onChange`, `onSubmit`, ...) to
  the descriptor `events` map and the prelude handler table.
- Build a synthetic event object with the fields React components expect
  (`type`, `target`, `currentTarget`, `nativeEvent`, `preventDefault`,
  `stopPropagation`, plus Korvid payload fields such as position, modifiers,
  key, value and selection). `target`/`currentTarget` should be public host
  instances, not raw internal nodes.
- Emulate bubbling/capture by walking the React host parent chain in the
  adapter. GPUI bubbles nested click/key listeners itself, so the adapter
  registers the inherited event kinds on descendants to hit the deepest
  handler, runs React's single capture+bubble pass there, and calls the
  bridge's `stopPropagation()` so GPUI's native bubbling does not dispatch the
  same event again. `event.stopPropagation()` stops the JS walk;
  `preventDefault()` is a synthetic flag unless a host action exists.
- Set update priority for the duration of dispatch and restore it afterwards:
  discrete events (click, key, input) -> `DiscreteEventPriority`; continuous
  events (move, scroll) -> `ContinuousEventPriority`; otherwise default. This is
  what makes `resolveUpdatePriority` produce the right lane.
- `onFocus`/`onBlur` require a focusable element in the descriptor; React
  bubbles focus/blur, so the adapter may need to walk ancestors or register
  focus handlers where the host requires them.
- For `input`, React's `onChange` is the text-change event; map it to Korvid's
  input event (UTF-16 selection offsets, IME/commit payloads already exist per
  ADR 012). Controlled `value` updates must flow through descriptor updates
  without clobbering an active native selection.
- `disabled` and `tabIndex` need to suppress pointer/focus dispatch according to
  React semantics.

### Lifecycle, re-render, effects

- `resetAfterCommit(container)` marks the window dirty and notifies GPUI; the
  next `JsView::render` pulls `__korvid_render(windowId)`, which serializes the
  React root's current descriptor tree. This matches the prelude's existing
  pull model and needs no incremental native tree protocol.
- Passive effects: `useLayoutEffect` runs inside React's commit;
  `useEffect` runs when the adapter calls `renderer.flushPassiveEffects()`.
  Hook that into the existing post-render effect flush (`__korvid_flush_effects`
  / `flush_effects`) so effects run after the frame is built, matching the
  prelude's effect timing. React's scheduler may also schedule the flush on its
  own; `flushPassiveEffects` is idempotent.
- One React root per Korvid window (`openWindow` promise still resolves after
  the first render). Closing a window or `__korvid_window_gone` should unmount
  the React root, clear its container, and prune its handlers. `korvid dev`
  realm reloads recreate React roots and reset React component state; Korvid
  hook slots, keyed entities, input and focus are preserved by the general
  reload snapshot (ADR 019), and React app state can live in keyed entities
  with `useSyncExternalStore`.
- `commitContainer`/portal targets: portals render into an existing Korvid
  host element obtained from a ref (`renderer.createPortal(children, container,
  key)`). The target element's normal style decides presentation (for example
  `absolute` + `inset: 0` for an overlay); there is no separate window overlay
  root yet. The target must be mounted in the same window tree.

### State across dev reload

`korvid dev` swaps the realm and recreates React roots, so React
component-local `useState`/`useReducer`/`useRef` reset on reload. Korvid's
reload snapshot (ADR 019) preserves data-only Korvid hook slots, keyed
entities, input and focus, so React application state belongs in a
module-scope keyed entity read with React's `useSyncExternalStore`:

```jsx
import React from "react";
import { createEntity, text } from "korvid";

const store = createEntity({ count: 0 }, { key: "app-store" });

function Counter() {
  const state = React.useSyncExternalStore(
    (listener) => store.subscribe(listener),
    () => store.get(),
  );
  return <text>Count: {state.count}</text>;
}
```

A keyed entity restores across reload because it is part of the snapshot;
unkeyed entities and React component hooks reset. `examples/react` exercises
this pattern with `PersistentPanel` and
`tests/react.test.js`'s keyed-entity test. Arbitrary React component-local
hooks use the Fast Refresh/module hot-replacement track designed in
[ADR 022](adr/0022-module-hot-replacement-and-fast-refresh.md): the Slag
module-replacement API, Korvid's hot-update planner, the adapter's optional
`{ fastRefresh }` wiring and the Node-free dev pipeline (Slag JSX, npm React
dependencies, the dev-only `korvid-refresh` alias and Rust refresh
instrumentation) are all in place. Run `korvid dev`; edits to component
modules hot-apply through `performReactRefresh` and fall back to the ADR 019
realm swap when exports, the entry, the refresh runtime module or non-JS files
change.

### Styling and web compatibility

Korvid's style surface is GPUI flexbox with lengths, colours, gap, padding,
borders, text styling and interaction states. There is no CSS cascade, selector
engine, media query support, grid, or animation engine yet. A React adapter
should therefore target a React Native-like style prop (inline style objects or
direct style props) rather than `className`. If web React compatibility is a
goal later, a CSS subset compiler (or Tailwind-to-style compilation) is a
separate large project.

HTML tag names could be accepted as aliases for host primitives, but doing so
without DOM/CSS semantics creates surprising expectations; explicit Korvid host
components (or documented lowercase aliases with a small style mapping) are the
safer first cut.

## Limitations and out-of-scope items

- **Web React apps are not drop-in.** Anything importing `react-dom`, using
  `className`/CSS, refs with DOM methods, `document`/`window` APIs, portals with
  DOM targets, or layout measurement will not work. Libraries that only depend
  on `react` (hooks, context, reducers, state libraries, sync external stores)
  are candidates.
- **Measurement, not DOM layout APIs.** Korvid records element bounds from
  GPUI prepaint and exposes them through `window.elementBounds`,
  `window.measure` and the React ref helpers (`getBoundingClientRect`,
  `measure`, `measureInWindow`). `ResizeObserver` accepts Korvid host nodes/
  refs or `{ windowId, elementId }` targets and reports content/border box sizes
  as the frame loop observes changes; there is no DOM `Element`/observer
  surface, newly mounted elements only have bounds after the next layout pass,
  and headless tests have no layout (bounds are `null`/zero).
- **Web Storage is app-scoped and opt-in.** `[capabilities] storage` gates
  `localStorage`/`sessionStorage` (disabled by default, ADR 020). There is no
  origin partition and no cross-window `storage` event; named property access
  and `Storage` brand checks beyond methods are limited, and top-level storage
  reads during module evaluation are rejected by snapshot purity (read inside
  `main`, components, effects or event handlers).
- **Network is capability-gated and buffered.** `[capabilities] net` (ADR 021)
  defaults off; only absolute `http`/`https` URLs are fetchable; request and
  response bodies are buffered with a 64 MiB cap; `Blob`/`FormData`/streams,
  cookies, CORS/preflight, cache, proxy configuration and platform certificate
  stores are deferred. In-flight work is abandoned on dev reload.
- **`canvas` + React.** The adapter currently rejects `canvas` with an
  explicit unsupported error; it needs a paint callback-to-handler bridge.
- **`uniformList` item lifetime.** `uniformList` renders each visible index
  through a dedicated React root; item components keep hooks/state across
  re-renders and scrolled-out indices keep their roots until the list unmounts
  or the window closes. `renderItem` itself is called outside a React render
  (return an element; components inside it own the hooks).
- **Portal placement.** Portals target a mounted Korvid host element ref; there
  is no dedicated window overlay layer and no DOM `document.body` target. The
  target must be part of the same window's host tree, and portal events bubble
  through the target's host ancestors rather than the React portal owner's
  tree.
- **Third-party renderer dependencies.** Components built for React Native
  (e.g. `react-native` views/Yoga/measure APIs) and web (DOM) do not work
  without a compatibility layer; only Korvid host components (including the
  gpui-kit component registry, see "Kit host types") and React-only libraries
  are in scope initially.
- **Kit components are not DOM components.** Their props are the registry's
  snake-free camelCase names, not web attributes: `className`, `disabled` on
  most kit components, arbitrary children (except Popover/Resizable/Grid) and
  web-only props are rejected at render time. Controlled kit components keep
  their value in React state (they do not mutate themselves); only the
  entity-backed state (Input/Textarea fields, Select popup, Grid layout) is
  carried across a dev reload when the React root is recreated.
- **Server components / Next.js / SSR** are out of scope. The reconciler used
  here is the client renderer.
- **React DevTools / Fast Refresh**: the adapter can inject the reconciler into
  an installed `__REACT_DEVTOOLS_GLOBAL_HOOK__` (explicitly or automatically
  before rendering), but Korvid ships no DevTools frontend/panel. Slag module
  hot replacement, Korvid's planner, the adapter's `{ fastRefresh }` option and
  the Node-free dev pipeline are in place (ADR 022). `examples/react` and the
  React template declare the packages as npm `[dependencies]` with a pinned
  `korvid.lock` and import the `korvid-refresh` alias in `src/renderer.js`,
  which `[dev.modules]` maps to `src/refresh.js` (`react-refresh/runtime`) and
  `[modules]` maps to `src/refresh.prod.js` (`export default null`), so
  production builds never evaluate `react-refresh`'s throwing production
  runtime (see "Using React from npm"). Korvid instruments disk-loaded `.jsx`
  modules in Rust. When a hot update is not safe, dev reload falls back to the realm swap:
  Korvid hook slots, keyed entities, input and focus are preserved (ADR 019),
  while React component-local hooks reset unless backed by keyed entities.
- **View transitions, resources, singletons, hydration, suspendy commits** are
  deliberately unimplemented stubs. Suspense fallbacks plus element/text
  `hide`/`unhide` are supported; automatic retries after a promise resolves use
  React's scheduler timers (the real GPUI host pumps them; headless tests force
  a retry after resolving the promise).

## Distribution and JSX workflow options

ADR 006 said no npm resolution and no bundled package manager; third-party
packages were pre-bundled or vendored by the user's toolchain. ADR 026 later
added in-process npm dependencies and a lockfile; this section records the
options considered. Three ways to ship React support:

1. **Thin adapter + user-bundled React (recommended first step).** Korvid ships
   the `"korvid/react"` adapter only. The app bundles `react`,
   `react-reconciler` and its JSX with its own esbuild/Vite/etc. output into
   `src/` (the spike used esbuild with `--jsx=automatic` and `korvid`/`korvid/*`
   marked external). Korvid keeps no React copy, and the user controls the
   pinned React version. Cost: the app needs a JS build/watch step before or
   alongside `korvid dev`; the adapter must be version-tolerant or pinned to a
   tested reconciler range. With Slag's classic JSX lowering (after the pin
   bump), the bundler can leave classic JSX in place if `React` is in scope;
   `--jsx=automatic` still needs esbuild until Slag's automatic runtime lands.
2. **Built-in vendored React module.** Ship a pre-bundled React + reconciler as
   a Korvid built-in module (maybe `"korvid/react"` exposing React and
   `createRoot`). Zero setup for classic JSX with Slag's classic lowering and a
   bundled React binding (the automatic runtime still needs Slag phase 2 or an
   external transform), but adds ~150 KB (minified) to the runtime artifact,
   makes Korvid the React version owner, needs a NOTICE/license decision, and
   conflicts with users wanting a different React version. Only worth it after
   the adapter is proven.
3. **CLI transform/bundler.** Add esbuild/oxc-based TypeScript/JSX transform
   (and possibly npm resolution) to `korvid build`/`dev`. This is the largest
   change and conflicts with ADR 006 v1; it would need a new ADR. It might be
   phased as "transform only" (input stays ESM, dependencies still vendored)
   before any package resolution.

Upstream Slag option: this has largely landed for classic JSX in Slag
`d977d16a`. The parser and runtime accept `JsxConfig` in scripts and ES
modules, snapshots carry per-module config, and the CLI exposes
`--jsx-factory React.createElement --jsx-fragment React.Fragment`. What remains
upstream is the automatic runtime (synthetic `react/jsx-runtime` imports,
`jsx`/`jsxs`/`Fragment`, dev mode and key/spread rules), so esbuild's
`--jsx=automatic` is still required for that workflow. Korvid pins
`18787066`, which carries Slag's development module hot replacement API
alongside the format 3 module records; compiled snapshots from pins before
`d977d16a` carry Slag snapshot format version 2 and are refused, so regenerate
any cached compiled snapshots.

### Project setup and tooling decisions (step 4)

**Decision: option 1, thin adapter + app-supplied React.** Korvid ships only
the `"korvid/react"` adapter; React, `react-reconciler`, `react-refresh`,
`scheduler` and the app's JSX stay in the app's own toolchain. Korvid does not
vendor React and does not run `npm` during `check`/`build`/`dev`/`test`; the
React template and `examples/react` declare the four packages in
`[dependencies]` pinned to `react = "19.3.1"`, `react-reconciler = "0.34.0"`,
`react-refresh = "0.17.0"` and `scheduler = "0.28.0"` with matching
`korvid.lock` files (ADR 026). `korvid install` is the one network step that populates
the global store; afterwards `check`/`build`/`dev`/`test` work offline from the
store and lockfile.

**Decision: keep JSX sources in `src/*.jsx` and lower them in process.** Slag's
classic JSX factory (`React.createElement`, `React.Fragment`) compiles `.jsx`
and `.tsx` sources with no external transform; JSX modules import React.
`tsconfig.json` carries `jsx: react-jsx`/`jsxImportSource: react` for editor
and `tsc` type checking, which Korvid does not read. React and
`react-reconciler` are CommonJS, handled by the static CommonJS layer (ADR 026)
and imported with default imports (`import React from "react"`,
`import Reconciler from "react-reconciler"`).

`korvid init --template react <dir>` scaffolds:

```text
korvid.toml            # entry src/main.js; [dependencies] react/react-reconciler/react-refresh/scheduler; korvid-refresh aliases
korvid.lock            # pinned resolved versions and integrities for the template
src/main.js            # opens a Korvid window with the React app
src/app.jsx            # app entry re-exporting renderer + components
src/renderer.js        # createReactRenderer + korvid-refresh fast-refresh wiring
src/refresh.js         # dev alias target: react-refresh/runtime
src/refresh.prod.js    # production alias target: export default null
src/components.jsx     # editable JSX components
tests/app.test.js      # two headless tests via korvid test
assets/.gitkeep
.gitignore             # target/, dist/
korvid.d.ts
tsconfig.json          # jsx: react-jsx and src/tests includes
```

The template is Node-free at check/test/dev/build time: JSX stays in `src/`
and Korvid compiles it with Slag's classic factory (`React.createElement`,
`React.Fragment`; JSX modules import React). TypeScript `.tsx` modules are
supported too: Korvid erases type syntax in process (ADR 025), preserves JSX
for the same classic factory and instruments `.tsx` components for Fast Refresh
under their source path. The template declares `[dependencies]`
(`react = "19.3.1"`, `react-reconciler = "0.34.0"`,
`react-refresh = "0.17.0"`, `scheduler = "0.28.0"`) and ships a matching
`korvid.lock`; run `korvid install` once to populate the global store (one
network step), then `korvid check`, `korvid test`, `korvid dev` and `korvid
`build` work offline. It imports the CommonJS packages with default imports and
uses `"korvid/react"` as the adapter; it maps no React vendor files and ships
none. Its only module aliases are
`[modules] "korvid-refresh" = "src/refresh.prod.js"` and
`[dev.modules] "korvid-refresh" = "src/refresh.js"`: `src/renderer.js` imports
`RefreshRuntime` from `"korvid-refresh"` and wires it only when non-null,
installing the hook, `globalThis.__korvid_fast_refresh` and `$RefreshSig$` and
passing `{ fastRefresh }` to `createReactRenderer`. Development commands
(`korvid dev`/`run`/`test`) set `process.env.NODE_ENV = "development"` and use
`[dev.modules]`, so the dev runtime is selected and its development CJS branch
is loaded; `korvid build` and `korvid check` set `"production"` and use
`[modules]`, selecting `refresh.prod.js` (`export default null`) so production
builds never evaluate `react-refresh`'s throwing production runtime even
though the production branch file remains in the scanned file graph because
`src/refresh.js` is still bundled. CommonJS dead-branch pruning uses the
selected mode; compiled snapshots run with production. `process.env.NODE_ENV`
is fixed by the mode (there is no arbitrary env map/override or `NODE_ENV=test`).
`examples/react` uses the same npm dependency setup, pinned `korvid.lock` and
`korvid-refresh` alias, with no `src/vendor` files; its development run
installs the refresh preamble and marks the module stable through
`src/refresh.js`. Korvid's Rust `.jsx` instrumentation appends component
registrations (exported PascalCase bindings) and refresh-boundary markers; Slag
hot replacement keeps the module's JSX config. `korvid dev` watches `src/**`
itself — no Node, npm, esbuild, Babel or second watcher process. Component edits
hot-apply through `performReactRefresh()`; changes to the entry, exports, the
refresh runtime or non-JS files fall back to the realm swap. From the
repository root, `just react` runs `korvid install` and then `korvid dev` in
the example; the CLI build compiles and embeds the runner itself (ADR 023), so
no runner staging is needed.

The compile step keeps plain console/timer probe stubs for development libraries
during module evaluation while still refusing top-level logging/timer calls and
other build-time host calls.

```json
{
  "compilerOptions": {
    "target": "ES2022",
    "module": "ESNext",
    "moduleResolution": "bundler",
    "lib": ["ES2022"],
    "jsx": "react-jsx",
    "jsxImportSource": "react",
    "allowJs": true,
    "noEmit": true,
    "strict": true
  },
  "include": ["src/**/*.js", "src/**/*.jsx", "src/**/*.ts", "src/**/*.tsx", "tests/**/*.js", "tests/**/*.ts", "tests/**/*.tsx", "korvid.d.ts"]
}
```

The template's headless test runs through `korvid test`; CLI unit,
conformance and acceptance tests check the scaffold, its `korvid check`
compile, and its test module.

### Using React from npm (phase 3)

This is now the default for both the React template and `examples/react`
(ADR 026). Both declare the packages in `korvid.toml`:

```toml
[dependencies]
react = "19.3.1"
react-reconciler = "0.34.0"
react-refresh = "0.17.0"
scheduler = "0.28.0"
```

and ship matching `korvid.lock` files. Run `korvid install` once to verify the
locked integrities and populate the global store; after that `check`/`test`/
`dev`/`build` work offline from the store and lockfile. Neither creates
`src/vendor` files and neither maps React vendor aliases; their
`korvid-refresh` alias is mapped to `src/refresh.js` (`import RefreshRuntime
from "react-refresh/runtime"`) under `[dev.modules]` and to `src/refresh.prod.js`
(`export default null`) under `[modules]`. They import the CommonJS packages
with default imports: `import React from "react"` in components, `import
RefreshRuntime from "korvid-refresh"` and `import Reconciler from
"react-reconciler"` in `src/renderer.js`. CommonJS exposes only a default
export, so named imports such as `import { Reconciler }` are not synthesized.

`"korvid/react"` stays as the adapter; only where React comes from changes.
CommonJS analysis and module transforms run under the selected mode:
`korvid dev`/`run`/`test` use development (`process.env.NODE_ENV =
"development"`, development CJS branches and `[dev.modules]`), while
`korvid build` and `korvid check` use production (`"production"`, production
branches and `[modules]`). Compiled snapshots use production and install
`process.env.NODE_ENV` in the runtime context; disk configs carry the selected
mode. Statically dead branches are excluded from the import graph and `require`
rewriting while remaining verbatim in the emitted wrapper body. Both include
`react-refresh = "0.17.0"` and wire Fast Refresh through the `korvid-refresh`
alias (`src/refresh.js` in development, `src/refresh.prod.js` in production), so
production builds never evaluate the throwing production runtime; the
production branch file still enters the production graph because
`src/refresh.js` is scanned, but it is compiled/checked without being imported
or evaluated at runtime. `process.env.NODE_ENV` is fixed by the mode (no
arbitrary env map/override and no `NODE_ENV=test`). The fixture tarballs in
`crates/cli/fixtures/react-npm/` remain only for the offline conformance tests;
they are not project files. The npm path is covered end to end by
`react_packages_from_npm_compile_and_pass_the_example_suite` and
`react_template_scaffolds_and_runs_its_test` in
`crates/cli/tests/conformance.rs`, which extract those tarballs, compile and
run the app test suites headlessly; the example conformance tests load
`examples/react` against the same fixture store.

## Risks and open questions

- **Reconciler version churn**: host config signatures and required stubs
  changed between React 18 and 19 (and between 0.34 minor releases it is
  experimental). Pin `react`, `react-reconciler`, `scheduler` together; add a
  conformance test that builds a small tree, updates it, reorders keys, and
  exercises input/focus/effects. Consider supporting an explicit tested range
  or mapping to a specific React version.
- **Slag pin and snapshot compatibility**: Korvid pins `18787066`, which
  includes the parser headroom fix (`1a577d34`), configurable JSX
  (`d977d16a`) and Slag's development module hot replacement API (Slag ADR 019,
  no snapshot format change). The pin brings unminified dev bundle support and
  module-level classic JSX; snapshot records from pins before `d977d16a`
  changed (`FORMAT_VERSION` 2 -> 3) and are refused, so cached compiled
  snapshots from those pins must be regenerated (`target/korvid` extracts and
  artifacts).
- **Automatic JSX runtime gap**: Slag's configurable JSX is classic-only today.
  `jsx=automatic` output imports `react/jsx-runtime`. The Node-free path uses Slag's classic factory lowering instead: React must be imported in JSX modules and JSX lowers to `React.createElement` / `React.Fragment`. Slag's phase-2 automatic runtime remains a future improvement.
- **Scheduler/timing**: in the real GPUI host, React's scheduler timers go
  through Slag's job pump; verify discrete-event latency and whether the
  microtask flush after `__korvid_dispatch` happens before the next GPUI frame.
  Headless tests do not advance timers, so either add a test-mode timer advance
  or require `flushSync` in tests.
- **Handler table ownership (resolved)**: the prelude exposes
  `__korvid_register_handler`, and the adapter registers its closures during
  the window render so the prelude's per-frame `usedHandlers` pruning drops
  stale handlers with the old tree.
- **Stable ids**: synthetic ids must be unique across the tree and stable across
  updates; user-supplied ids can collide with synthetic ones. This also affects
  `window.focus(id)` and accessibility node ids.
- **Snapshot size and startup (measured)**: a React app carries ~150 KB of JS
  source (larger in Slag's compiled snapshot representation) plus VDOM work per
  update. `cargo run -q -p cli -- check` reported a ~2.08 MB snapshot payload
  for the earlier vendored `examples/react` against ~676 KB for
  `examples/counter` (1 file each); the npm-backed example now ships the
  packages' production CJS files instead of a minified vendor bundle, so its
  payload is larger.
  In release builds on Windows x64, averaged over 20 fresh headless apps
  (`crates/korvid/tests/performance.rs`, 100 updates and 200 idle renders), the
  React template app launches in 176 ms vs 105 ms (1.7x) and mounts in 33.8 ms
  vs 25.4 ms (1.3x) compared with an equivalent prelude component; updates
  cost 1.17 ms vs 0.38 ms (3.1x) and idle renders 0.71 ms vs 0.57 ms (1.3x).
  The adapter stays within a small multiple of the prelude's direct component
  walk, so React is acceptable as the authoring layer, while snapshot size
  grows with the bundled React source and should stay in mind for `build`.
- **Capability surface**: React's production build uses no `eval`, but dev
  builds or third-party libraries may; `check` will reject host calls during
  module evaluation per ADR 017, so the UX for third-party bundles needs
  documentation and named diagnostics.
- **Licensing/notice** if React is ever vendored into the Korvid artifact
  (MIT requires retaining the notice).

## Suggested path

0. **Spike (done)**: validate React 19 + reconciler 0.34 + scheduler 0.28 on
   Slag, headless test runner, snapshot compile, sizes, and host-config
   gotchas. Slag now carries the prerequisites upstream: the headroom retry
   (`1a577d34`) and configurable classic/module JSX (`d977d16a`).
1. **Pin bump and smoke test (done)**: `Cargo.toml` moved to `d977d16a`,
   which carries both fixes. Re-ran the spike: the unminified development bundle
   passes `korvid check`, the production bundle passes the React tests
   headlessly, and a classic `React.createElement` JSX module runs through
   Slag's CLI with `--jsx-factory React.createElement --jsx-fragment
   React.Fragment`. Snapshots from the old pin are refused (`FORMAT_VERSION`
   2 -> 3); regenerate cached artifacts.
2. **Adapter module and fixture (done)**: `"korvid/react"` is the built-in
   adapter with no React dependency (`createHostConfig`, `createReactRenderer`,
   descriptor serializer, per-window root registration, notify, effect flush
   and unmount); `examples/react` is the example app whose
   `tests/react.test.js` covers mount/update/keyed reorder/effects in
   `korvid test`. It originally shipped an esbuild-built vendor bundle and now
   uses npm `[dependencies]` with a pinned `korvid.lock` (ADR 026). The
   contract schema/generator declares the new module and `types/korvid.d.ts` is
   regenerated.
3. **Events, input, focus, accessibility (done)**: synthetic event dispatch
   with capture/bubble/priorities and native-propagation stop, hover-based
   `onMouseEnter`/`onMouseLeave`, keyboard modifiers, focus/blur bubbling,
   `onChange`/`onInput`/`onSubmit` with controlled input values, automatic
   focusable mapping, and ARIA-to-descriptor accessibility mapping. Covered by
   the `examples/react` headless tests; GPUI-level dispatch behavior is
   covered by the existing host event/bubbling tests.
4. **Tooling/template (done)**: chose option 1 (thin adapter + app-supplied
   React). `korvid init --template react` scaffolds `korvid.toml` (with
   `[dependencies]` pinned to `react = "19.3.1"`, `react-reconciler = "0.34.0"`,
   `react-refresh = "0.17.0"` and `scheduler = "0.28.0"`), a matching
   `korvid.lock`, `src/main.js`, editable `src/*.jsx` with Slag's classic JSX
   lowering, a headless test, `tsconfig.json` with `jsx: react-jsx`,
   `.gitignore`, `korvid.d.ts` and assets, plus
   `src/refresh.js`/`src/refresh.prod.js` for the dev-only `korvid-refresh`
   alias. `examples/react` uses the same npm dependency setup and pinned
   lockfile; neither ships `src/vendor` files, and `korvid install` populates
   the store (`just react` runs it before `korvid dev`).
5. **Advanced (in progress)**: Suspense hide/unhide is implemented and covered
   by the `examples/react` suite (hidden host instances map to descriptor
   `style.hidden`, hidden text serializes as empty, and a resolved promise
   restores the subtree). Ref measurement is implemented too: every converted
   element records its GPUI prepaint bounds, `window.elementBounds` returns the
   last laid-out bounds, `window.measure` invokes a callback after the next
   layout pass, and React refs expose `getBoundingClientRect`/`measure`/
   `measureInWindow` (see `docs/bindings.md`); covered by host, prelude, GPUI
   layout and `examples/react` tests. Portals are implemented through
   `renderer.createPortal(children, container, key?)` into mounted host element
   refs, with overlay presentation via normal `absolute`/`inset` style props
   (no separate overlay root yet). DevTools hook injection is wired through
   `renderer.injectIntoDevTools()` and attempted automatically when a hook is
   installed, without bundling a frontend. `uniformList` integration uses
   per-index React item roots with `renderItem(index) => element`, preserving
   item hook state and reporting item descriptors through the prelude's item
   path. Performance validation is measured against the prelude path in
   `crates/korvid/tests/performance.rs` (run with `cargo test --release -p
   korvid --test performance -- --ignored --nocapture`): launch ~1.7x, mount
   ~1.3x, updates ~3.1x and idle renders ~1.3x of an equivalent prelude
   component (see the risks section for the numbers). State-preserving dev
   reload is implemented in the general runtime (ADR 019): hook slots, keyed
   entities (`createEntity(initial, { key })`), input and focus cross the realm
   swap. React application state builds on keyed entities with
   `useSyncExternalStore`, demonstrated by `PersistentPanel` in
   `examples/react` and documented above; arbitrary React hook state uses the
   Fast Refresh/module hot-replacement track designed in
   [ADR 022](adr/0022-module-hot-replacement-and-fast-refresh.md). The Slag
   instrumented. The Slag
   module-replacement API, hot-update planner, adapter `{ fastRefresh }` option
   and the Node-free dev pipeline (Slag JSX, npm React dependencies with pinned
   `korvid.lock` files in the template and `examples/react`, the dev-only
   `korvid-refresh` alias, and Rust refresh instrumentation) are implemented.
   The final Phase 2 item from `docs/gpui-kit.md` is done: the adapter maps the
   gpui-kit component registry to `kit` descriptors ("Kit host types"). Phase 3
   composite components (Chart, Table, Tree, CodeEditor, Dock) use the same
   mapping.

## Browser and Node API plan

- Status: Proposal; milestones 1-5 implemented, later milestones pending
- Scope: the basics needed by React-era app and library code, not a DOM
  emulator and not full Node compatibility

### Principles

- **Separate neutral standards from host-backed operations.** Environment-
  neutral APIs (`TextEncoder`/`TextDecoder`, `atob`/`btoa`, `URL`/
  `URLSearchParams`, `structuredClone`, `EventTarget`, `AbortController`,
  `performance.now`) are pure JS or engine built-ins. APIs with real side
  effects or window state (`requestAnimationFrame`, clipboard, layout
  measurement, storage, network) map through the Korvid host bridge or GPUI.
  DOM, CSSOM, HTML parsing, forms, XHR, WebGL/WebAudio, iframes, Service
  Workers and browser history are explicit non-goals; React uses its custom
  host tree and synthetic events instead.
- **Korvid owns its JS environment.** Slag supplies the ECMA-262 core plus the
  existing host-installed facilities (`console`, timers, `queueMicrotask`, `fs`,
  `process.argv`). Web-standard basics that need no GPUI operation start as
  pure JS in `crates/korvid/src/prelude.js`; they are installed on `globalThis`
  only when absent so a future Slag or host built-in wins. Host-backed methods
  look up the `__korvid` bridge at call time.
- **Snapshot purity (ADR 017).** Installing globals or evaluating built-in
  modules must not call host operations. Async APIs return promises settled by
  the job pump; host operations are capability-gated by `korvid.toml`.
- **Deno is a semantics and test oracle, not a dependency.** Deno's `ext/node`
  and `ext/web` polyfills are MIT-licensed JS over Deno ops. Port small pure-JS
  modules and tests with attribution/NOTICE, and rewrite ops as Korvid bridge
  functions or Slag host calls. Do not pull `deno_core`/tokio; Slag is
  single-threaded and snapshot-based.
- **Node modules are built-in ES modules.** Register the accepted `node:*`
  specifiers beside `"korvid"` and `"korvid/test"` (resolved explicitly, no
  npm/bare-package resolution; ADR 006 unchanged). The CLI `check` static import
  scan must accept the same allow-list, and snapshots carry them as ordinary JS
  modules with no new Slag module kind.

### Already present

- Slag: `console`, `setTimeout`/`setInterval`/clear, `queueMicrotask`, `Date`,
  `JSON`, typed arrays, promises/async, `fs` global (manifest-gated),
  `process.argv`.
- Korvid: `app`/`Window` handles, window actions/info, clipboard read/write,
  events/focus/input, canvas painting, assets, `korvid/test`, the `__korvid`
  native bridge and `[capabilities] fs`.
- Milestone 1 adds pure-JS `TextEncoder`, UTF-8 and UTF-16LE `TextDecoder`,
  `atob`/`btoa` and `performance.now`/`timeOrigin` (via the host bridge's
  `monotonicNow()`).
- Milestone 2 adds `URL`/`URLSearchParams` (hierarchical URLs, relative
  resolution, live `searchParams`), `structuredClone` (structured data, cycles,
  maps/sets, typed arrays; transfer lists and IDN hosts are deferred), plus
  `EventTarget`/`Event`/`CustomEvent` and
  `AbortController`/`AbortSignal`/`AbortSignal.timeout`.
- Milestone 3 adds the built-in `node:` modules `node:assert`,
  `node:async_hooks`, `node:buffer`, `node:crypto`, `node:dgram`,
  `node:diagnostics_channel`,
  `node:dns`, `node:events`, `node:fs`, `node:fs/promises`, `node:http`,
  `node:https`,
  `node:module`, `node:net`, `node:os`, `node:path`, `node:perf_hooks`,
  `node:process`, `node:querystring`, `node:readline`, `node:readline/promises`,
  `node:stream`, `node:string_decoder`, `node:timers`, `node:tls`, `node:tty`,
  `node:url`, `node:util`, `node:v8`, `node:vm` and `node:zlib`, resolved only
  as explicit `node:`
  specifiers, plus a prelude-installed `process` object (`argv`, `env`, `cwd`,
  `platform`, `arch`, `version`, `versions`, `pid`, `nextTick`) backed by host
  bridge functions.
- Milestone 4 adds `requestAnimationFrame`/`cancelAnimationFrame` (a prelude
  queue driven by the `requestFrame` bridge: the next GPUI frame runs callbacks
  before drawing, with a 16 ms timer fallback, and each headless render advances
  one frame), `navigator.clipboard` (`readText`/`writeText` promises over the
  existing clipboard bridge), `navigator.userAgent` (`Korvid/<version>`) and
  `navigator.platform` compatibility fields, `ResizeObserver` over host nodes/refs using the
  existing element-bounds host op and frame loop, and capability-backed
  `localStorage`/`sessionStorage` (ADR 020: app-scoped store, disabled by
  default, persistent `localStorage` JSON, in-memory `sessionStorage`).
- Milestone 5 adds network access: `fetch`/`Headers`/`Request`/`Response`,
  capability-gated by `[capabilities] net` (ADR 021).

### Milestones

1. **Encoding and clock basics (done).** Pure-JS `TextEncoder` and
   UTF-8/UTF-16LE `TextDecoder` (label aliases, `fatal`, `ignoreBOM`, streaming,
   `encodeInto`), `atob`/`btoa` (forgiving-base64 whitespace), and
   `performance.now`/`timeOrigin` backed by a Rust monotonic clock on the host
   bridge. Legacy encodings (windows-1252, UTF-16BE, Shift_JIS, ...) are deferred;
   errors that browsers report as `DOMException` carry the spec error name on
   `Error.name` until a `DOMException` type lands.
2. **Core neutral objects (done).** `URL`/`URLSearchParams`, `structuredClone`
   (cycles, `Map`/`Set`/`Date`/`RegExp`/`ArrayBuffer`/typed arrays; transfer
   lists and IDN host mapping remain deferred), `EventTarget`/`Event`/
   `CustomEvent`, `AbortController`/`AbortSignal`.
3. **Node core subset (done).** `node:path` (posix + win32, selected from
   `process.platform` at call time), `node:url`, `node:events`, `node:util`
   subset (`format`/`inspect` basics, `promisify`/`callbackify`, `inherits`,
   `isDeepStrictEqual`), `node:buffer`, `node:process` subset (`argv`, `env`,
   `cwd`, `platform`, `arch`, `version`, `versions`, `pid`, `nextTick`),
   `node:fs` and `node:fs/promises` (capability-gated; Slag `fs` reads plus a
   host bridge for binary writes, append, mkdir/rm/rename/copy, realpath,
   symlink/link, chmod and stat metadata, a polling `watch`, file descriptors
   (`openSync`/`readSync`/`writeSync`), `FileHandle` and read/write streams),
   `node:assert`, and a
   core `node:stream` subset (`Readable`/`Writable`/`Duplex`/`Transform`/
   `PassThrough`, `pipeline`, `finished`), `node:zlib` (deflate/inflate/gzip
   sync helpers plus streaming raw deflate/inflate with sync flush), and a
   core `node:crypto` subset (`randomBytes`/`randomFill`/`randomUUID`/
   `randomInt`, `createHash` and `createHmac` for
   sha1/sha224/sha256/sha384/sha512, `timingSafeEqual`), `node:querystring`,
   `node:os` (host facts via
   `sysinfo`, `networkInterfaces()` returns `{}`), `node:timers` (Node-style
   `Timeout`/`Immediate` wrappers), `node:perf_hooks` (`performance`
   `marks`/`measures`), `node:tty` (`isatty` and minimal stream wrappers),
   `node:module` (`builtinModules`/`isBuiltin` and JSON-only `createRequire`;
   JS/builtin `require` throws), `node:dns` (host-resolver `lookup`, `resolve4`/
   `resolve6` filtered from the same lookup, `promises`, net-capability gated;
   other record types report a named error), `node:v8` (`serialize`/`deserialize`
   over the structured-clone encoding and host heap statistics), `node:vm`
   (`Script`, sandbox
   contexts and `compileFunction` over global `eval`/`Function`; not separate
   realms, no timeout), `node:string_decoder` (incremental UTF-8/UTF-16LE/
   base64 decoding), `node:diagnostics_channel` (named channels and a basic
   tracing channel), `node:async_hooks` (`AsyncLocalStorage`/`AsyncResource`
   over engine-level async-context propagation across promises, timers,
   microtasks and built-in event dispatch; no `createHook`), `node:dgram` (UDP sockets
   over per-socket worker threads, capability gated; no multicast options),
   `node:readline`/`node:readline/promises` (stream line events, question
   callbacks/promises and an async iterator; no raw-mode terminal editing),
   an outbound `node:net` socket
   (`Socket.connect`/`write`/`end`/`destroy`, data/end/error/close events,
   capability-gated), an outbound `node:tls` client over rustls
   (`tls.connect`, `secureConnect`, SNI, bundled roots and
   `rejectUnauthorized: false`), and the `node:http`/`node:https` HTTP/1.1
   client (`request`/`get`, `IncomingMessage` bodies, `upgrade` with head bytes;
   servers/listen are next).
   Deferred: DNS wire-record queries. Each accepted module
   gets Deno/Node-derived conformance cases and named unsupported-surface
   diagnostics.
4. **Host-backed web APIs (done, network deferred).**
   `requestAnimationFrame`/`cancelAnimationFrame` map to the host frame loop
   (GPUI window `on_next_frame` plus a 16 ms timer fallback; headless renders
   advance one frame each). `navigator.clipboard` maps to the existing clipboard
   bridge as promises; `navigator.userAgent` reports `Korvid/<version>` and
   `navigator.platform` maps the host OS to a browser-style platform string.
   `ResizeObserver` observes host nodes/refs (or
   `{ windowId, elementId }`) with `getBoundingClientRect`/element-bounds
   measurements on the frame loop. `localStorage`/`sessionStorage` are
   app-scoped stores gated by `[capabilities] storage` (ADR 020): disabled by
   default, persistent `localStorage` under the configured directory or
   platform app-data directory, memory-only `sessionStorage`, both preserved
   across development reloads.
5. **Network `fetch` (done).** `[capabilities] net` gates `fetch`/`Headers`/
   `Request`/`Response` (disabled by default; `true`, a host pattern or a list),
   checked at request start and on every redirect hop. Only `http`/`https`
   absolute URLs are allowed; request and buffered response bodies are capped at
   64 MiB; transport runs off the UI thread through an injectable seam with
   `ureq` as the default backend; no cookies, CORS or proxy model. See
   [ADR 021](adr/0021-network-capability-and-fetch.md).
6. **Deferred/non-goals.** DOM/document/window emulation, CSSOM, HTML entity
   parsing, forms, XHR, WebSocket/EventSource in v1, IndexedDB, WebGL/WebAudio,
   iframes/shadow DOM, browser history. `getBoundingClientRect` is exposed on
   React refs and `ResizeObserver` observes host nodes/refs; canvases remain the
   Korvid `canvas` element and paint callback, not `HTMLCanvasElement`/2D
   contexts.

### Browser API mapping

| Browser API | Korvid mapping | Status |
|---|---|---|
| `setTimeout`/`setInterval`/`queueMicrotask` | Slag timer/job queue + GPUI pump | exists |
| `TextEncoder`/`TextDecoder` (UTF-8, UTF-16LE), `atob`/`btoa` | pure-JS prelude globals | milestone 1 |
| `performance.now`/`timeOrigin` | Rust `Instant` via host bridge | milestone 1 |
| `requestAnimationFrame`/`cancelAnimationFrame` | prelude queue on `requestFrame`: next GPUI frame before draw, 16 ms timer fallback | milestone 4 |
| `navigator.clipboard` | existing clipboard bridge as Promise-based `readText`/`writeText` | milestone 4 |
| `navigator.userAgent`/`platform` | `Korvid/<version>` and host OS mapped to `Win32`/`MacIntel`/`Linux x86_64` | compatibility fields |
| `window`/`document`/elements | not mapped; use Korvid `app`/`Window` and the React host tree | non-goal |
| `fetch`/`Headers`/`Request`/`Response` | buffered async HTTP via host bridge, gated by `[capabilities] net` (host allowlist, redirect checks) | milestone 5 |
| `localStorage`/`sessionStorage` | app-scoped store gated by `[capabilities] storage` (persistent `localStorage`, session-only `sessionStorage`) | milestone 4 |
| `getBoundingClientRect`/`ResizeObserver` | React refs expose rects; `ResizeObserver` observes host nodes/refs on the frame loop | milestone 4 |
| `canvas`/WebGL/WebAudio | Korvid `canvas` paint callback only | non-goal |
| `history`/`location` | app-level navigation/title; no browser history | non-goal |

### Risks and open questions

- **Snapshot size and startup**: every built-in JS byte is captured in compiled
  snapshots; keep prelude additions small and measure `korvid check` payload
  growth for each slice. Node modules should be added individually rather than
  as one large bundle.
- **Sync/async mismatch**: web APIs such as storage and layout measurement are
  synchronous while GPUI operations and IO may be async. Prefer explicit Korvid
  async APIs or defer an API rather than block the UI thread or fake a sync
  layout result. Storage serves calls from an in-memory map and persists a
  small JSON file synchronously, matching Slag's synchronous `fs`.
- **Capability and privacy defaults**: `process.env` and network access can leak
  host secrets; decide allow-lists/defaults in an ADR before enabling. The
  existing `[capabilities] fs` row is the pattern; storage follows it in
  ADR 020 (`[capabilities] storage`, disabled by default) and network access in
  ADR 021 (`[capabilities] net`, disabled by default, optional host allowlist).
- **Conformance oracle**: Deno's tests are the reference for accepted Node/web
  behavior, but version differences and unsupported families need an explicit
  skip list so a "basic" module is not claimed compatible before its tests
  pass.

## Reproduction notes

The spike lived outside the repository (a temporary project with
`korvid.toml`, `src/main.js` and a generated `tests/react.test.js`) and was not
committed. To reproduce:

1. In a temp directory install `react@19.3.1`, `react-reconciler@0.34.0`,
   `scheduler@0.28.0` and `esbuild`.
2. Write a host config implementing the table above with a plain host tree
   (`createNode`, `attach`, `insert`, `detach`), and a tiny component using
   `React.useState`, keys, `ref` and `useEffect`.
3. Bundle the test (which imports `test`/`expect` from `"korvid/test"`) with
   the esbuild command from the top of this document, marking `korvid` and
   `korvid/*` external.
4. Run the rebuilt runner headlessly:

```sh
KORVID_TEST=1 \
KORVID_DISK_CONFIG='{"root":"<project>","entry":"src/main.js","includes":["src/**","tests/**"],"fs":false,"watch":false}' \
target/debug/runner.exe
```

5. Optionally run `korvid check` in the project directory to exercise the
   compiled-snapshot path.
