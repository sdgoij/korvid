# Dock panels: ownership design

- Status: Implemented (v1) — see "Implementation status" below
- Date: 2026-12-30
- Related: [ADR 029](adr/0029-gpui-kit-layers.md),
  [ADR 004](adr/0004-state-model.md),
  [ADR 016](adr/0016-disk-execution-and-live-reload.md),
  [ADR 019](adr/0019-state-preserving-dev-reload.md),
  [`docs/gpui-kit.md`](gpui-kit.md), [`docs/bindings.md`](bindings.md),
  [`docs/react.md`](react.md)

## Summary

A `Dock` kit component should expose `gpui-component`'s dockable layout to
JavaScript (and to the React adapter), where users can drag tabs, split groups,
close panels and switch tabs. The blocker is not the widget API — `gpui-base`
already exposes a sound, data-first dock engine — but **ownership**: a
`DockArea` owns a long-lived tree of GPUI panel entities that the user
rearranges, while a Korvid window's UI is a per-frame descriptor tree owned by
JavaScript.

This proposal splits ownership along the same seam `Grid` and `Tree` already
use:

1. **JavaScript owns panel content and the requested layout.** A
   `kit("Dock", …)` node lists panels (`panels`) and a layout tree (`layout`),
   and its child descriptors are the panel bodies, matched to panels by order.
2. **`HostState` owns the live dock entities.** A `KitDockSlot` per
   `(window, element id)` holds the `DockArea` entity, a `KitDockPanel` entity
   per JS panel id, and the last JS layout applied.
3. **GPUI owns the live arrangement after it is applied.** User drags, closes
   and tab switches mutate the `DockArea`'s `PaneTree`; Rust reports the new
   layout to JS through an `onLayout` event. JS can ignore it (uncontrolled, the
   live layout persists) or feed it back as the `layout` prop (controlled).
4. **Panels render the JS content themselves.** Each `KitDockPanel` holds the
   current `NodeDesc` (or text) for its body; its `Render` converts that
   descriptor with the existing converter. Because panel entities survive
   moves between tab groups, stateful children (`Input`, `Tree`, `Grid`,
   scroll handles, focus) survive rearrangement for free.

No `gpui-base` `PanelRegistry` / `DockArea::load` persistence is used: the
layout is ordinary JS data, so restoring a workspace means passing the saved
layout back as the `layout` prop.

## Current architecture and the gap

Verified against `gpui-base` 1.2.0 and `gpui-component` 1.2.0:

- `gpui_base::dock::DockArea` owns a `PaneTree` of splits and tab groups per
  region (center, left, right, bottom). `NodeId`s and `PanelId`s are stable
  across edits; a `PanelId` is the panel entity's `EntityId`.
- Panels are live entities implementing `gpui_base::dock::Panel`
  (`EventEmitter<PanelEvent> + Render + Focusable`) and, for appearance,
  `gpui_component::dock::Panel` (`title`, `tab_name`, `toolbar_buttons`,
  `dropdown_menu`, …). `Panel::panel_name()` returns `&'static str` and
  `Panel::dump()` returns a `PanelState` whose `PanelInfo::Panel` carries
  arbitrary JSON.
- Layout is described with `DockLayout::h_split()` / `v_split()` / `tabs()`,
  then installed with `DockArea::set_center` / `set_dock` / `remove_dock` or
  mutated with `add_panel` / `move_panel` / `remove_panel` / `select_panel` /
  `set_split_sizes` / `split_at` / `toggle_dock`.
- `DockArea` emits `DockEvent::LayoutChanged` on every edit; panels receive
  `PanelEvent` (`ZoomIn`/`ZoomOut`/`LayoutChanged`) and lifecycle hooks
  (`on_added_to`, `on_removed`, `set_active`, `set_zoomed`, `visible`,
  `closable`, `zoomable`).
- `gpui_component::dock::DockSkin` is the standard chrome (tab bars, dock
  toggles, dividers, zoom, close/menu controls); `DockSkin::dock_area(id,
  version, window, cx)` builds the `DockArea` and returns the `Rc<DockSkin>`
  handle used to tweak panel style/controls.
- Persisting/restoring through `DockArea::dump`/`load` rebuilds panels through
  a global `PanelRegistry` keyed by `panel_name`, and a builder receives only
  `PanelState` JSON plus `window`/`cx` — not a `Shared` host handle.

The Korvid side:

```mermaid
flowchart LR
    JS["JS / React render()"] -->|"descriptor JSON"| CONV["convert::build_node"]
    CONV -->|"one element tree"| VIEW["JsView::render"]
    VIEW --> GPUI["GPUI draw"]
    GPUI -->|"callback handler ids"| JS
    STATE[("HostState: kit_fields / selects / grids / trees")] -.->|"entities keyed by element id"| CONV
```

Two facts make Dock different from every existing kit component:

- **Layout outlives a frame.** A `DockArea` keeps container entities (`TabGroup`,
  `ResizableState`, docks) that must not be recreated on every JS render, and
  the user changes their tree directly.
- **Panel bodies are not leaves.** They are arbitrary JS subtrees (stateful
  inputs, lists, trees, nested kit components) that must render inside panel
  entities owned by the dock, not inside the parent descriptor conversion.

## Goals

- A `Dock` kit component (and React host type / `<kit component="Dock">`)
  whose panel bodies are ordinary JS descriptors and whose layout is plain JS
  data.
- Dragging tabs, rearranging panels, splitting, zooming, switching and closing
  panels work through `gpui-component`'s real chrome and interactions.
- Stateful panel content (focus, text caret/selection, tree expansion, grid
  layout, scroll offsets, hooks) survives moving a panel between tab groups or
  docks, and survives dev realm reloads.
- Layout changes are observable from JS (`onLayout`) so an app can persist a
  workspace with the existing `storage`/`fs` capabilities and restore it by
  passing `layout` at startup.
- Validation and errors stay path-scoped conversion diagnostics (no panics),
  and the feature stays inside the existing `kit` Cargo feature (no new heavy
  dependencies).

## Non-goals (for the first implementation)

- A JS-owned dock engine or replacing `PaneTree` drag semantics.
- Nested `Dock` components inside a panel body (rejected in v1; see Risks).
- Restoring GPUI panel entities through `PanelRegistry`/`DockArea::load`;
  layout restoration is prop-driven.
- Multi-window shared layouts or cross-window drag (each `Dock` is one
  window's element).
- Custom panel toolbars/menus beyond title, close visibility and `DockSkin`
  defaults. `Panel::toolbar_buttons`/`dropdown_menu` return `None` initially.
- Exposing dock-specific keyboard shortcuts beyond what `gpui_component` binds.

## Design

### 1. Descriptor shape

`Dock` is a kit component that accepts children (panel bodies) and two
metadata props:

```js
kit("Dock", {
  panels: [
    { id: "files", title: "Files" },
    { id: "editor", title: "Editor", closable: true },
    { id: "terminal", title: "Terminal" },
  ],
  layout: {
    center: {
      split: "horizontal",
      sizes: [240, null],
      children: [{ tabs: ["files"] }, { tabs: ["editor"] }],
    },
    bottom: { layout: { tabs: ["terminal"] }, size: 180, open: true },
  },
})
  .id("dock")
  .onLayout((event) => saveLayout(event.layout))
  .child(filesTree())
  .child(editor())
  .child(terminal());
```

- `panels` (required): ordered panel metadata, one per child.
  - `id` (required, unique non-empty string): stable identity, used by the
    layout tree, the `onLayout` payload and `HostState` panel entities.
  - `title` (optional, defaults to `id`): tab/title bar text.
  - `closable` (optional, default `true`): maps to `Panel::closable`.
  - `visible` (optional, default `true`): maps to `Panel::visible`; a hidden
    panel keeps its place and tab and reappears when true again.
- `layout` (optional): a `DockLayoutSpec`:
  - Top-level object with optional `center`, `left`, `right`, `bottom`
    entries. Each side entry is `{ layout: <node>, size?: number,
    open?: boolean, collapsible?: boolean }`; `center` is a `<node>`.
  - `<node>` is either
    `{ tabs: string[], active?: number }` or
    `{ split: "horizontal" | "vertical", children: <node>[], sizes?: (number | null)[] }`.
  - When `layout` is omitted, the initial layout is one center tab group
    containing every panel in `panels` order.
  - Validation: every referenced id must exist in `panels`; an id may appear at
    most once; when `layout` is given, every panel must appear exactly once
    (closed panels are removed from the layout by JS in response to
    `onLayout`). `sizes`, when present, has one entry per split child.
- Children: one content descriptor per panel, matched by index. `ChildDesc`
  supports element nodes and text; a panel with a text body renders that text.
  `panels.length` must equal `children.length`.

Why order-matched children rather than a `content` prop per panel: children
are the natural JSX/prelude form (`<Dock>…</Dock>`), keep the React adapter's
child serialization unchanged, and avoid embedding large descriptor subtrees
inside props JSON where they would bypass the normal validation and path
generation.

### 2. Entities and state

New module `crates/korvid/src/kit/dock.rs`, plus `kit_docks` in `HostState`:

```rust
pub(crate) struct KitDockPanel {
    shared: Shared,
    window_id: u64,
    dock_id: String,        // descriptor element id
    panel_id: String,       // JS panel id
    title: SharedString,
    closable: bool,
    visible: bool,
    content: Option<PanelContent>, // NodeDesc or text, replaced every JS frame
    focus_handle: FocusHandle,
}

enum PanelContent {
    Element(NodeDesc),
    Text(SharedString),
    Empty,
}

pub(crate) struct KitDockSlot {
    area: Entity<DockArea>,
    skin: Rc<DockSkin>,
    panels: HashMap<String, Entity<KitDockPanel>>,
    applied_layout: Option<KitDockLayout>, // last JS layout installed
    applied_fingerprint: Option<String>,   // canonical JSON of applied_layout
    last_emitted_fingerprint: Option<String>,
    _subscription: Subscription,           // DockEvent::LayoutChanged
}
```

- `HostState::kit_docks: HashMap<u64, HashMap<String, KitDockSlot>>`, keyed by
  window id and the `Dock` element's descriptor id, carried across dev realm
  reloads and pruned with the existing `kit_fields_used` set exactly like
  `kit_grids` / `kit_trees`.
- Each `KitDockPanel` implements `gpui_base::dock::Panel` (plus
  `gpui_component::dock::Panel`, `Render`, `Focusable`, `EventEmitter<PanelEvent>`):
  - `panel_name()` returns the fixed static name `"korvid-dock-panel"`; panel
    identity lives in the Rust entity and JS `panel_id`, not in a registry
    name.
  - `visible`/`closable`/`zoomable` read the entity fields;
    `set_active`/`set_zoomed`/`on_added_to`/`on_removed` are hooks the panel
    can later use (initially `on_removed` only clears/keeps its content per the
    pruning rule).
  - `title` returns a small label with the panel title; `tab_name` returns the
    title. `toolbar_buttons`/`dropdown_menu` return `None`.
  - `Render` converts `content` with `convert::build_node(&node, &self.shared,
    self.window_id, window, cx, None)` inside its own `Render`, or renders a
    plain empty/text body. Conversion runs inside the panel's `Context`, after
    the JS frame has already produced the descriptor, so handler ids are valid.
- `DockArea` is built with `DockSkin::dock_area(id, None, window, cx)` and
  wrapped in the same styled/interactivity wrapper as other kit nodes. A
  default size of `w_full()` × 300 px applies unless the descriptor styles it.

### 3. Render and update flow

Per window frame, `JsView::render` pulls the descriptor JSON and converts it.
`Dock` conversion (`build_dock`) does **not** convert the child bodies:

```mermaid
sequenceDiagram
    participant JS as JS / React
    participant Conv as convert::build_node
    participant Slot as KitDockSlot (HostState)
    participant Area as DockArea entity
    participant Panel as KitDockPanel entity
    participant GPUI as GPUI draw

    JS->>Conv: descriptor JSON (Dock node + child bodies)
    Conv->>Slot: get/create slot, panel entities for panels[]
    Conv->>Panel: update metadata + content NodeDesc snapshot (no conversion)
    Conv->>Conv: fingerprint layout prop
    alt layout prop changed since applied_layout
        Conv->>Slot: mask programmatic LayoutChanged
        Conv->>Area: set_center / set_dock / remove_dock (DockLayout)
        Conv->>Slot: applied_layout = layout, applied_fingerprint = fp
    end
    Conv-->>GPUI: DockArea element (if interactivity: wrapper)
    GPUI->>Area: render
    Area->>Panel: render active panels
    Panel->>Conv: convert current content NodeDesc
    Panel-->>GPUI: panel body elements
```

Important properties:

- **Content is a snapshot.** `build_dock` clones each child `NodeDesc` into the
  corresponding `KitDockPanel` before `DockArea` renders. Conversion of the
  body happens later in `Panel::render` from that snapshot, not from the outer
  tree. This lets hidden tabs keep up to date (next switch shows current JS
  output without a JS round trip) while keeping one conversion point.
- **No borrow across conversion.** `build_dock` mutates the slot map under a
  short `RefCell` borrow, then updates panel entities, then installs layout;
  `Panel::render`'s `convert::build_node` may touch `HostState` (fields, trees,
  grids) and must not observe a borrowed `kit_docks` map. All slot lookups
  clone the `Entity` handles out before calling `update`.
- **Layout is applied on change only.** The live `DockArea` layout may diverge
  from `applied_layout` after a user drag/close. Next JS frame compares the
  incoming `layout` prop's canonical fingerprint to `applied_fingerprint`:
  - equal → leave the live layout alone (uncontrolled drags persist);
  - different → rebuild/install (JS takes control again, e.g. after handling
    `onLayout` or loading a saved workspace).
  Canonicalization normalizes defaults (missing `active` = 0, missing `sizes` =
  unconstrained, omitted side = absent) so equal layouts compare equal.
- **Programmatic applies do not echo.** `DockArea` emits
  `DockEvent::LayoutChanged` for `set_center`/`set_dock` too. The slot
  subscription compares the dumped layout fingerprint against
  `last_emitted_fingerprint` (and/or a `programmatic` flag held across the
  apply call); only user-driven changes dispatch `onLayout`. When a user
  change is reported, `last_emitted_fingerprint` is updated so repeated edits
  report each distinct layout once.

### 4. Layout events

`DockEvent::LayoutChanged` subscribes once per slot and dispatches a `layout`
kit event with the canonical schema from §1:

```json
{
  "layout": {
    "center": { "split": "horizontal", "children": [{ "tabs": ["files", "editor"], "active": 0 }] },
    "bottom": { "layout": { "tabs": ["terminal"], "active": 0 }, "size": 180, "open": true }
  }
}
```

- JS element API: `.onLayout(handler)` / `onLayout` prop; React
  `onLayout={(event) => …}`; `Kit` contract gains `onLayout`, `KitDockPanel`,
  `KitDockLayout`/node types, and `KitDockLayoutEvent { readonly layout:
  KitDockLayout }`. The kit event allow-list in `convert.rs` gains `layout`
  for `Dock`.
- Event frequency: `DockEvent::LayoutChanged` fires on every edit (including
  intermediate drag ends); Rust coalesces by dispatching only when the dumped
  fingerprint differs from the last dispatched one. JS is expected to debounce
  persistence (the same contract note as `DockEvent`).
- Closing a panel is a layout change; the payload simply no longer contains
  that panel id. If JS removes the panel from `panels`/children in response,
  `build_dock` drops the panel entity (`DockArea::remove_panel` if still
  attached, then remove from the map). If JS keeps it listed but out of the
  controlled layout, the entity is retained (content still updated) but not
  attached; passing a layout that includes it re-adds the same entity and its
  state.
- No separate `close` event is needed in v1; `onLayout` carries enough
  information. A future revision can add per-panel events if apps need to veto
  close or distinguish close from move.

### 5. Dev reload and persistence

- **Dev realm reload (ADR 019):** `kit_docks` joins `kit_fields`/`kit_selects`/
  `kit_grids`/`kit_trees` in the carry list and prune list. `Shared` is stable
  across reloads by design, so carried `KitDockPanel` entities remain valid;
  their `content` is replaced by the new realm's first render. The live
  `DockArea` layout and user drags survive. If the app controls layout from
  state that resets on reload and passes a different layout, the fingerprint
  check installs it (JS wins on an explicit change).
- **App restart persistence:** nothing is written by Rust. An app stores
  `event.layout` via `localStorage`/`window.storage` or `fs` (existing
  capabilities) and passes the saved layout as `layout` at startup. Since the
  schema is the same one `onLayout` emits, restore is a plain prop round trip
  and does not depend on `gpui_base`'s `PanelRegistry` or on window/entity ids
  that do not survive process restarts.
- **Not using `DockArea::load`:** it rebuilds panels through the global
  `PanelRegistry`, whose builder receives only `PanelState` JSON and
  `window`/`cx` (no `Shared`, no JS realm), and `Panel::panel_name()` must be
  a `&'static str`. A registry-based restore would require a global runtime
  indirection and would create panel entities outside a JS render. Prop-driven
  restore keeps a single creation path (descriptor conversion) and matches the
  pull model.

### 6. Styling, accessibility and skin

- The `Dock` descriptor's style applies to the container around the
  `DockArea`; default is `w_full()` with a 300 px height, overridable by the
  usual style methods (`.size(w, h)`, `.h(…)`).
- Generic descriptors (states, focusable, generic events, accessibility) use
  the existing `wrap_with_interactivity` wrapper around the area, removing
  only the handled `layout` event like `Grid` removes `change`.
- Chrome comes from `gpui_component::dock::DockSkin`; `DockSkin::dock_area`
  installs it and the slot keeps the `Rc<DockSkin>` handle. Initial props may
  expose `closeButton`, `panelStyle` ("auto"/"tabBar"), and `toggleButton`
  mapped to the skin setters; anything not exposed uses `DockSkin` defaults
  and the active kit theme.
- Accessibility is provided by `gpui-component`'s tab bars/dock controls for
  chrome and by the panel body descriptors for content (converted with their
  own roles/labels as usual).

### 7. Errors and diagnostics

Path-scoped `ConvertError`s in `build_dock`:

- `panels` missing/not an array, a panel entry not an object, missing/empty/
  duplicate `id`, wrong types for `title`/`closable`/`visible`.
- `panels.length` differs from the child count (message names both counts).
- `layout` not an object, unknown node shape, unknown split direction, `tabs`
  empty or referencing an unknown/duplicate panel id, `sizes` length mismatch,
  a panel in `panels` missing from `layout` when a layout is provided, an
  `active` index out of range (clamped later by the engine, but a negative or
  non-integer active is a conversion error).
- Nested `Dock` in a panel body (see Risks): rejected with a clear message.

Unknown props, wrong child kinds and unsupported events reuse `check_props` and
the existing event allow-list logic.

## Alternatives considered

1. **Reimplement docking as JS-owned `div`s.** Rejected: it would throw away
   `gpui-base`'s `PaneTree` algebra, drag/drop, zoom, tab groups and the
   `DockSkin` chrome, and would duplicate behavior the platform layer already
   tests.
2. **A separate JS app root per panel** (render each panel body with its own
   `__korvid_render_panel(windowId, panelId)` pull, like `uniformList` item
   roots). Rejected for v1: it needs per-panel hook/context ownership in JS,
   reentrant JS rendering from inside a GPUI render, and handler-table churn
   when tabs mount/unmount. Snapshotting the already-produced `NodeDesc` into
   the panel entity avoids all three while keeping panel state in `HostState`.
3. **Store converted `AnyElement`s in panel entities.** Rejected: GPUI
   elements are per-frame values; holding them across frames is not the
   retained-entity model and can keep stale window state.
4. **Use `DockArea::dump`/`load` with `PanelRegistry` for restore.** Rejected
   for v1 for the reasons in §5; the layout JSON prop already round-trips.
5. **Let Rust own the layout and mirror it back into JS props only.** Rejected:
   JS needs to construct initial layouts (splits, docks, active tabs) and to
   restore saved workspaces; an explicit `layout` prop plus `onLayout` event is
   the same controlled/uncontrolled pattern as `Grid` and `Tree`, and leaves
   the live layout intact when JS ignores events.

## Risks and open questions

- **Reentrancy and borrow discipline.** `Panel::render` calls
  `convert::build_node`, which can create stateful kit entities and borrow
  `HostState`. The slot map must never be borrowed across that call, and
  conversion must not be triggered while `JsView::render` is mid-conversion.
  Enforce by cloning entity handles out of the map before any `update`.
- **Handler lifetime inside hidden/closed panels.** Descriptor serialization
  registers handlers for every node in the JS tree, including all `Dock`
  children, so a hidden tab's handlers stay allocated while the panel is listed
  in `panels`. If JS removes a panel body, its snapshot becomes `Empty` on the
  next frame and no stale handler is rendered.
- **Layout fingerprinting.** Sizes emitted back from `dump` are measured pixels
  while JS may pass ratios/unconstrained slots. If `onLayout` feeds pixels back
  into `layout`, the fingerprint must be computed after canonicalization, and
  JS round-trips must not oscillate (apply → dump → apply). Test user drag →
  event → JS state update → re-render as a stability case.
- **Nested `Dock`.** A `Dock` inside a panel body would create a nested
  `DockArea`; conversion happens recursively inside `Panel::render`, which can
  work if slot lookups stay short, but panel close/reload/pruning interactions
  and focus traps are untested. Reject in v1, revisit with a deterministic
  nested test.
- **Focus and zoom.** Focus lives on `KitDockPanel`'s `FocusHandle`; when tabs
  switch or a panel is zoomed, the panel must be able to focus content
  (`window.focus(elementId)` still works by element id). Confirm `DockArea`
  focus trapping does not swallow text input keystrokes.
- **Headless tests.** GPUI test windows can render and drive `DockArea`; tests
  should cover render, tab select, close, programmatic layout changes, state
  survival across moves, and dev-reload carry. Drag simulation may stay at the
  `DockArea` method level (`move_panel`/`split_at`) rather than pointer
  geometry.
- **Default sizing.** A 300 px default height matches `Chart`/`Tree`; apps
  wanting a full-window dock style it explicitly. Confirm this is comfortable
  inside the example and docs.
- **`visible` propagation.** Changing a panel's `visible` flag may require
  notifying the `DockArea` so its reconcile collapses/restores a group; verify
  whether `cx.notify()` on the panel alone is enough or the area needs
  `cx.notify()`.

## Implementation status (v1)

Steps 1–6 below are implemented:

- `crates/korvid/src/kit/dock.rs` owns parsing/validation, `KitDockPanel`,
  `KitDockSlot`, layout apply and the `layout_from_state` dump conversion;
  `HostState::kit_docks` carries slots across realm reloads and prunes them
  with the other kit state.
- `Dock` is in the component registry, accepts children (one per panel) and
  the `layout` event; the prelude/React adapter/contract expose `panels`,
  `layout` and `onLayout`; `KitDockPanel` bodies render through the normal
  converter and panel content bounds are retained across cached frames.
- Programmatic layout applies are masked with a deferred `programmatic` flag
  until the `DockArea`'s queued `LayoutChanged` effects have been delivered,
  so applying `layout` never echoes `onLayout`; feeding `onLayout` back into
  `layout` settles without a second event.
- `examples/dock` is a small IDE-like demo and `examples/kit` still covers the
  Phase 3 widgets.
- Deliberately not in v1: nested `Dock` in a panel (rejected with a
  diagnostic), `DockSkin` control props (`closeButton`/`panelStyle`), panel
  toolbars/menus, and per-panel close events (`onLayout` reports closes).

## Implementation order

1. **Schema and parsing:** `KitDockPanelSpec` / `KitDockLayout` types and
   validation in `kit/dock.rs`; unit tests for layout parsing and error cases.
2. **Panel entity and slot:** `KitDockPanel` (Panel traits, `Render` from a
   `NodeDesc` snapshot, focus), `KitDockSlot`, `HostState::kit_docks` with
   carry/prune, `kit_dock_for`.
3. **`build_dock`:** create/update panel entities, fingerprint and apply
   layouts (`set_center`/`set_dock`/`remove_dock`), no-echo subscription,
   `onLayout` dispatch, wrapper/styling, nested-Dock rejection.
4. **Kit surface:** dispatch `Dock` in `components.rs`, child allow-list,
   event allow-list (`layout`), prelude `onLayout` method/prop, React adapter
   props/events/child rules, contract types and regenerated `types/korvid.d.ts`
   + `types/api-usage.ts`.
5. **Tests:** prelude descriptor/event test, React adapter mapping test, GPUI
   view test rendering tabs/panels, switching/closing via `DockArea`, content
   update and state survival across a move, reload carry, overflow layout
   stability.
6. **Example and docs:** extend `examples/kit` or add `examples/dock` with an
   IDE-like layout and persistence via `onLayout`; update `docs/bindings.md`,
   `docs/react.md`, `docs/gpui-kit.md` (mark Dock done, link this document),
   and `examples` lists in `docs/cli.md`/conformance tests.
