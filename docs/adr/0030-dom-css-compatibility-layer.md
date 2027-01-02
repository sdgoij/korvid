# ADR 030 — DOM/CSS compatibility layer over GPUI

- Status: Accepted
- Date: 2026-12-31
- Related: ADR 003 (async windows), ADR 010 (direct GPUI backends),
  ADR 012 (native input), ADR 018 (contract schema), ADR 020/021
  (capabilities), ADR 029 (gpui-kit), [`docs/vscode-probe.md`](../vscode-probe.md),
  [`docs/bindings.md`](../bindings.md)

## Context

Korvid's rendering model is a declarative host tree: JavaScript builds
descriptors and Rust converts them to GPUI. That is the right model for
Korvid-native apps and for the React custom renderer, but it cannot run
browser-oriented code unchanged. VS Code's workbench, Monaco and xterm assume
`document`, `Element`, CSS, browser events, synchronous layout reads and
canvas. Running them on Korvid either needs an embedded web engine or a
compatibility surface that maps the browser-facing APIs onto GPUI.

The probe in [`docs/vscode-probe.md`](../vscode-probe.md) concluded that
embedding WebView2/CEF is the cheap compatibility route but abandons Korvid's
declarative renderer as the primary UI model. A DOM/CSS translation layer is
more ambitious, but it keeps the renderer native and grows a capability that
serves web-oriented libraries beyond VS Code. It must be scoped explicitly:
this is not a plan for a general-purpose browser engine.

## Decision

- **Build an opt-in DOM/CSS compatibility layer, not a web-view embed.** The
  layer maps a declared browser-facing subset to GPUI and is enabled only for a
  project or window that asks for it. Native Korvid apps keep the descriptor
  and React-renderer path and do not get `document`/`window` globals by
  default. No WebView2/CEF/Servo dependency is introduced by this decision.
- **Compatibility target is explicit.** The first target is browser-oriented
  code used by the VS Code probe — the workbench, Monaco and xterm — plus
  ordinary packages that exercise the same APIs. Arbitrary web pages, full
  HTML/CSS conformance, WebGL/WebGPU and Service Workers are not implied.
  Supported DOM, CSS and browser APIs live in a tested compatibility matrix;
  unsupported surfaces fail with named diagnostics rather than pretending to
  work.
- **The authoritative DOM tree is host-owned and retained.** The host keeps a
  tree of nodes with stable `NodeId`s; JavaScript objects are wrappers over
  those ids. Mutations are sent through the existing host bridge, batched per
  JS turn, and applied incrementally to the GPUI tree. JavaScript does not
  serialize and rebuild the complete tree on every frame. Removed subtrees
  release their host nodes; wrapper lifetime and node-handle validity are part
  of the bridge contract.
- **CSS resolution and layout stay on the host side.** CSS parsing, selector
  matching/cascade, custom properties, inheritance and computed styles run
  against the retained tree. Layout uses GPUI/Taffy and GPUI text shaping;
  computed values map to GPUI styles through one conversion table. The initial
  subset covers box model, flex and absolute positioning, overflow/scroll,
  stacking/clipping, text, borders/backgrounds, transforms and the
  pseudo-class states the target uses. New CSS features are added only with
  conformance cases and a measurable target need.
- **Layout reads are synchronous at the JS boundary.** `getBoundingClientRect`,
  `getComputedStyle`, `offsetWidth`/`offsetHeight`, scroll metrics and
  `elementFromPoint` force pending style/layout work to a coherent flush before
  returning. The layer therefore needs an explicit invalidation model; it
  cannot return last frame's stale bounds and remain browser-compatible.
- **Input and events cross the host bridge.** GPUI pointer, keyboard, focus,
  wheel and window events route to the focused/target DOM node, then through
  capture/target/bubble dispatch in JavaScript. `preventDefault`,
  `stopPropagation`, focus/blur, hover/active state, `ResizeObserver` and
  `MutationObserver` are part of this boundary. Synthetic event semantics are
  tested against the compatibility corpus.
- **Text editing is its own milestone.** Text measurement, line breaking,
  selection, caret, IME and `contenteditable` are required for Monaco and
  terminal-like UI. The existing single-line GPUI input bridge is not enough;
  the layer reuses GPUI's input handler where it fits and extends it for
  multi-line selection and composition. This is accepted as a large part of
  the work, not hidden behind "DOM support".
- **Painting is native.** The layer maps DOM boxes, text runs, images/SVG,
  borders, backgrounds, clipping and transforms to GPUI painting. A 2D canvas
  context records a display list and paints through GPUI for xterm/editor use
  cases. WebGL/WebGPU is out of scope for the initial phases.
- **Existing capabilities remain authoritative.** Network, storage, filesystem
  and other host-backed browser APIs continue to go through the existing
  capability gates (ADR 020/021). The translation layer must not add a second
  path around them. Browser services that the target needs but Korvid does not
  yet provide — Web Workers, IndexedDB, WebSocket, streaming bodies,
  history/location — are added as explicit, capability-aware slices.
- **Runtime module loading is a separate decision.** The initial compatibility
  target may be bundled at build time so static ESM/CommonJS rules continue to
  apply. VS Code's `amdX`/dynamic script loading is not solved by this ADR; if
  unmodified VS Code loading is required, a separate ADR must define a runtime
  module loader and its security/snapshot implications.
- **Node and the extension host are outside this boundary.** A separate
  process/runtime ADR provides `child_process`, `worker_threads`, Node stdlib
  breadth, IPC and the extension-host lifecycle. The DOM/CSS layer only owns
  the browser-rendering compatibility surface.

### Boundary and ownership

- A new crate (working name `crates/web`) owns the retained DOM model, CSS
  resolution, layout invalidation, event dispatch and canvas display list.
- `crates/korvid` owns the host bridge, GPUI integration, window/input routing
  and capability plumbing. It exposes the compatibility surface behind one
  opt-in feature/module; native apps do not pay for it unless enabled.
- `crates/contract` declares the browser-facing JS API that the layer supports;
  `types/korvid.d.ts` remains generated from the contract and must not be
  hand-edited.
- The existing React renderer and descriptor pipeline remain the native path.
  Browser-oriented code enters through the compatibility surface; the two
  trees are not merged implicitly.

```mermaid
flowchart LR
  WebJS["Browser-oriented JS: workbench, Monaco, xterm"]
  Web["crates/web: DOM, CSS, layout invalidation, events, canvas"]
  Host["crates/korvid: host bridge, GPUI routing, capabilities"]
  GPUI["GPUI: retained tree, Taffy, text shaping, paint"]
  Services["Existing capability-backed services"]
  WebJS --> Web
  Web --> Host
  Host --> GPUI
  Web --> Services
```

### Delivery phases

1. **Boundary and DOM core.** Host-owned node tree, wrapper objects, mutation
   batching, node lifetime, basic style/layout/paint, event routing and a
   headless test path. Prove a small DOM/CSS app renders without per-frame JSON
   tree rebuilds.
2. **CSS and layout toward the target.** Cascade/selectors/custom properties,
   measurement/readback, overflow/scroll, transforms, observers and the CSS
   features the workbench panels need. Measure layout-read and mutation costs.
3. **Text editing and canvas.** Multi-line selection/caret, IME,
   `contenteditable`, 2D canvas and the widget assumptions needed for a
   Monaco-like editor and xterm-like terminal.
4. **Browser services and target run.** Workers, IndexedDB, WebSocket,
   streaming fetch, storage/history as required by the chosen target, followed
   by workbench/Monaco/xterm slices. Module loading is decided separately.
5. **Hardening.** Conformance corpus, performance budgets, platform behavior,
   unsupported-surface diagnostics and integration with the separate Node/
   extension-host process.

## Consequences

- Korvid can host browser-oriented libraries without embedding a browser
  runtime, while native apps remain on the smaller descriptor/React path.
- The workspace gains a substantial subsystem with its own CSS/layout
  semantics, performance cliff and maintenance surface. The opt-in boundary
  keeps that cost proportional to apps that use it.
- The host bridge needs high-frequency node/style/event operations and batching;
  the current JSON-per-call design may need a typed/batched path for this
  feature. That change must preserve the existing descriptor bridge contract.
- Synchronous layout reads and `contenteditable`/IME will force careful
  integration with GPUI's frame loop. "Render it next frame" is not sufficient
  for browser-compatible measurement and editing.
- Node/extension-host work is still required for VS Code-like functionality;
  this ADR does not make the platform Node-compatible by itself.
- A compatibility matrix and benchmark corpus become part of the definition of
  done for every DOM/CSS/API addition. A feature that only works in a toy demo
  is not complete.

## Alternatives considered

- **Embed WebView2/CEF/Servo (probe option A).** Fastest to run existing web
  UI, including VS Code Web, and provides webviews/third-party web content. It
  also adds a second engine, binary and security boundary and makes Korvid an
  embedder rather than a native renderer. Rejected as the default; remains a
  possible fallback if full browser compatibility becomes a hard requirement.
- **Port the workbench/Monaco/terminal natively (probe option B).** Keeps the
  small declarative model and is attractive for a Korvid-native IDE, but it
  cannot run existing browser-oriented libraries and is a multi-year rewrite.
  The native path remains available; it is not the browser-compatibility
  solution.
- **JavaScript-only DOM shim that emits descriptors each frame.** Simple to
  prototype, but cannot provide correct synchronous layout, text editing,
  incremental mutation or acceptable performance for Monaco/xterm. Rejected
  because it puts the browser semantics in the wrong layer.
- **Build-time source translation of DOM/CSS calls.** Dynamic DOM construction,
  CSSOM mutation and third-party libraries make static rewriting unreliable;
  the translation belongs at the runtime boundary.
- **Full browser engine from scratch.** Not justified; the target is a scoped
  compatibility surface and a general browser is a much larger project.

## Risks and open questions

- **Scope drift.** "Browser compatibility" can expand without limit. The
  target corpus, supported API list and phase gates are the control; a new
  feature needs a concrete target use case.
- **CSS fidelity and performance.** Selector/cascade correctness, layout
  invalidation and synchronous reads are the main risk. We need benchmarks for
  typical workbench panels and dense Monaco/xterm updates before committing to
  the full target.
- **Text editing.** Selection/caret/IME/`contenteditable` may be the largest
  single piece. It should be prototyped early, before wide DOM/CSS work.
- **Node lifetime and GC.** Slag wrappers and host `NodeId`s need a clear
  invalidation/lifetime model when nodes are detached or scripts drop
  references.
- **Bridge throughput.** Per-call JSON serialization may not support Monaco's
  mutation rate; a batched or typed host-op layer may be required.
- **Browser services and workers.** VS Code Web/workbench expectations include
  IndexedDB, Web Workers, WebSocket and streaming network. These are not part
  of DOM/CSS and need their own capability and process-model decisions.
- **Module loading.** If the target must load VS Code's `amdX`/dynamic modules
  without a bundling step, a runtime loader is a separate design with snapshot
  and security consequences.
- **Naming and packaging.** Final crate/feature/module names are decided when
  the first implementation lands; the boundary and opt-in rule are fixed here.

## Suggested implementation order

1. Prototype the host-owned DOM tree, wrapper lifetime and batched mutation/
   event bridge behind an opt-in feature; add a headless DOM/CSS smoke test.
2. Add CSS cascade/layout/paint for the first target slice and a synchronous
   layout-read flush; measure mutation and layout costs.
3. Prototype multi-line editing/IME and 2D canvas early; record what GPUI
   already provides and what must be extended.
4. Build the conformance corpus and take the first workbench/Monaco/xterm
   slices; only then decide which browser services and module-loading work are
   required.
5. Write the separate Node/process/extension-host ADR in parallel; do not
   couple it to DOM/CSS delivery.

## Amendment log

- 2027-01-02: phase 1 implementation (`docs/dom-layer.md`) settled the decisions
  this ADR left open. The opt-in surface is the built-in `"korvid/dom"` ES
  module (registered like `"korvid/test"`/`"korvid/react"`); importing it
  installs `document`, `window`, `getComputedStyle`, `Node`,
  `Element`/`HTMLElement`, `Text`, `Comment`, `Document` and `DOMException` in
  that realm and its named exports are `document`, `window`, `Node`,
  `Element`, `Text`, `Comment`, `Document` and `setViewport`. Each realm owns
  one host `Dom` (one document per realm), created by the first `dom*` bridge
  call and released at realm teardown. `crates/web` stays the owner of the
  retained tree, CSS cascade and Taffy layout; `crates/korvid` owns the bridge
  and the JS wrappers. There is no CSSOM stylesheet API in phase 1: the
  concatenated `text_content` of connected `<style>` elements drives
  `StyleEngine::set_stylesheet`. Node handles are opaque strings allocated by
  the host; `dom*` bridge functions answer the JSON envelope
  `{"ok": true, ...}` / `{"ok": false, "error": {"name", "message"}}`.
  Events reuse the prelude's `Event`/`CustomEvent` with a DOM-tree
  `dispatchEvent` on `Node`; GPUI input routing remains task 3, and
  `setViewport` stands in for the window resize feed until then.
- 2027-01-02: phase 1 task 3 completed the GPUI integration and closed phase 1
  (`docs/dom-layer.md`). The DOM root is the prelude's `domView()` element
  (descriptor kind `"dom"`, a leaf that rejects style/events/props/children and
  requires `"korvid/dom"`, re-exported by that module); `crates/korvid`'s
  `DomView` element fills the window, sets the DOM viewport from its bounds as
  CSS px 1:1 (no DPI conversion), flushes styles/layout and paints the
  `web::PaintList` with GPUI quads and `TextSystem::shape_text`, grouping
  items that share a clip under one `ContentMask`. A window installs
  `GpuiTextMeasure` (per-`char` advances from `TextSystem::layout_width`, line
  wrapping via `line_wrapper`, whitespace collapsed to single spaces) in place
  of the headless `FixedWidthMeasure`; measure and painter share one
  line-height rule (`line-height`, else `font_size * 1.2`). Hit testing moved
  into `crates/web::paint::hit_test` (reverse paint order, overflow clips,
  `display: none`/`visibility: hidden` rules; text hits its enclosing element)
  and backs both `document.elementFromPoint` and input routing. Focus is host
  state (`DomHost::focused`, default `<body>`) exposed by `domSetFocus`,
  `domActiveElement`, `Element.focus()`/`blur()` and `document.activeElement`;
  focus/blur do not bubble, a `mousedown` focuses the nearest `tabindex`
  ancestor-or-self (else `<body>`) unless `preventDefault` was called, and
  `click` is dispatched on the mouseup hit target. GPUI pointer and key
  listeners on the tracked-focus DOM root call `Shared::dispatch_dom_event` →
  JS `__korvid_dom_dispatch`; keys route to `document.activeElement` while GPUI
  focus is on the root. `DomHost` records the rendered window ids and a
  mutation counter: successful connected-tree/style mutations extend
  `HostState.dirty`, drained by `process_effects_app`, so handler/timer/promise
  mutations schedule a repaint; headless hosts register no windows and keep the
  fixed-width measure. No wheel listener or scroll state in phase 1.
- 2027-01-02: phase 2 slice 1 (`docs/dom-layer.md` "Phase 2") landed CSS custom
  properties, scrollable overflow and `NodeList`/`HTMLCollection.item`.
  Decisions settled:
  - **Custom properties resolve in `crates/web::style`.** Declarations parse
    into `PropertyName::{Longhand, Custom, Unresolved}` and
    `DeclarationValue::{Typed, Raw}`: `--name` keeps its exact case and raw
    token text (an empty value is valid; `--` alone is reserved and
    non-identifier names warn and drop); a supported property whose value
    contains a `var(` token stays unresolved with its source shorthand name.
    Per element the cascade picks the winning custom declarations, inherits
    the parent's computed map, substitutes `var()` lazily (fallbacks included,
    balanced parentheses, quoted strings skipped, escapes/`url()` taken
    literally), marks every member of a dependency cycle (fallback references
    count) guaranteed-invalid, then substitutes and re-parses the winning
    normal declarations. A failed substitution or unparseable substituted
    value makes the longhand *unset* (inherit for inherited properties,
    initial otherwise) without falling back to an earlier declaration.
    `ComputedStyle.custom_properties` carries the resolved map, merged into
    `domComputedStyle` under exact `--name` keys; inline `style="--x: …"` and
    `style.setProperty("--x", …)` keep case and propagate through the existing
    parent-epoch invalidation.
  - **Scroll model.** Offsets live in `web::ScrollState` (per `DomId`, px)
    beside the layout engine and never change layout sizes. `scroll_width`/
    `scroll_height` are the union of descendant border boxes measured from the
    node's padding-box origin, clamped from below by the padding-box (client)
    size; offsets clamp per axis to `[0, max(0, scroll_size - client_size)]`.
    Programmatic scrolling (`scrollTop`/`scrollLeft`/`scrollTo`/`scrollBy`/
    `scrollIntoView`) works on `hidden`, `scroll` and `auto` axes; wheel input
    targets only `scroll`/`auto`; `visible` never scrolls. Paint, `hit_test`
    (backing `elementFromPoint` and pointer routing) and
    `getBoundingClientRect` (`domBounds`) translate descendants by each
    scrolling ancestor's offset and clip to its padding box; `offsetLeft`/
    `offsetTop` (`domLayoutBounds`) stay the un-scrolled viewport-relative
    layout box (no `offsetParent`).
  - **Wheel and scroll events.** The DOM root attaches GPUI `on_scroll`
    (`ScrollEvent`): `Pixels` deltas pass through as CSS px and `Lines`
    convert at 20 px/line. `wheel` bubbles, is cancelable, and
    `__korvid_dom_dispatch` returns `{"prevented": bool}`; without
    `preventDefault()` the host scrolls the nearest wheel-scrollable
    ancestor-or-self (no chaining when already clamped) and dispatches
    `scroll` on the scrolled node. `scroll` does not bubble, is not
    cancelable, and fires synchronously at the end of the offset setter or
    wheel default action rather than at the next frame — a recorded
    simplification. Both paths bump the dirty generation and mark DOM windows
    dirty. `scrollTo`/`scrollBy`/`scrollTop`/`scrollLeft` coerce with
    `Number(value)` and throw `TypeError` for non-finite values.
  - **`NodeList`/`HTMLCollection`.** `childNodes`/`querySelectorAll` return a
    `NodeList` and `children`/`getElementsByTagName` an `HTMLCollection`, both
    snapshots implemented as `Array` subclasses with `item(i)` returning
    `null` out of range; installed as globals and declared in the contract.
- 2027-01-02: phase 2 slice 2 (`docs/dom-layer.md` "Phase 2") landed
  `MutationObserver` and `ResizeObserver`, installed as globals by
  `"korvid/dom"` and declared in the contract without becoming named exports.
  Decisions settled:
  - **MutationObserver records live in JS.** All host mutations come from the
    JS wrappers (host-initiated focus/wheel actions do not mutate the tree), so
    each wrapper records right after the bridge call succeeded and a failed
    call records nothing. Consecutive mutations the DOM spec would coalesce
    are delivered as separate records (one per wrapper call) in a microtask
    flush; a move of an attached node records one `childList` record on the
    new parent, `replaceChild` records one `childList` record with
    `addedNodes = [newChild]` and `removedNodes = [oldChild]`, sibling pointers
    are the ones at the mutation, and `attributeNamespace` is always `null`.
    The previous value is read only when a matching observer requested
    `attributeOldValue`/`characterDataOldValue`; without it a same-value
    `setAttribute` or an absent `removeAttribute` still records. `attributeFilter`
    matches ASCII-lowercased attribute names. Invalid options throw
    `TypeError`; a second `observe` on the same target replaces its options;
    callback exceptions are logged with `console.error` without stopping the
    flush; `takeRecords`/`disconnect` empty pending records; callback-queued
    records are delivered in the next microtask round. `document.textContent`
    keeps its `NotSupportedError` and records nothing. `domSetTextContent`
    now returns the created text node's handle (`textId`) so the wrapper can
    report it in `addedNodes`.
  - **ResizeObserver is host-assisted.** `DomHost` tracks per-node watches
    (`content-box` default or `border-box`, several observers per node) and
    computes sizes on every style/layout flush: the border box is the laid-out
    border box, the content box subtracts computed border widths and paddings
    through a new `web::scroll::content_box` helper (percentage padding
    resolves against the border box width). `contentRect.x`/`y` are the
    content box's offset from the element's border box origin; a node without
    a layout box reports a `0×0` entry until laid out. At most one pending
    entry per `(observer, target)` is kept with the latest sizes and replaced
    by later flushes before delivery. The watched box selects change
    detection; entries always carry `contentRect`, `borderBoxSize` and
    `contentBoxSize`. New bridge functions: `domResizeObserve` (returns
    `hostDriven`, true once a GPUI window paints the document),
    `domResizeUnobserve`, `domResizeClear`, `domResizeTake` (flushes
    styles/layout before comparing). Headless delivery is a coalesced
    microtask drain after mutations, layout reads, `setViewport` and `observe`
    (chain capped at 64 microtask rounds); GPUI delivery runs from `DomView`
    prepaint after the layout flush and before paint via
    `__korvid_dom_deliver_resize`, with the state borrow released around the
    JS call and `process_effects_app` afterwards, capped at 8 delivery rounds
    per frame (warning logged, leftovers next frame). Once the host drives
    delivery the module suppresses microtask drains. Importing `"korvid/dom"`
    replaces the prelude's descriptor `ResizeObserver` in that realm.
- 2027-01-02: phase 2 slice 3 (`docs/dom-layer.md` "Phase 2") landed axis-
  aligned `transform`/`transform-origin` and a simplified `z-index` stacking
  order, completing phase 2. GPUI 0.3 paints only axis-aligned quads, clipped
  masks and glyphs at an origin (`PaintQuad` has no rotation or affine
  transform), so the transform subset is scoped to what that layer can draw
  honestly and the rest is refused rather than approximated. Decisions
  settled:
  - **Parsing.** `transform` accepts a left-to-right list (CSS matrix order,
    `M = F1 · F2 · …`) of `translate(x[, y])`/`translateX`/`translateY` (px or
    `%` against the element's own border box width/height) and
    `scale(s)`/`scale(sx, sy)`/`scaleX`/`scaleY` (unitless) plus `none`;
    `transform-origin` accepts one or two keywords/px/`%` values (default
    `50% 50%`, no z offset). Any unsupported function (`rotate`, `skew`,
    `matrix`, 3D functions, `perspective`) makes the whole declaration invalid
    per CSS and drops it with a named `StyleParseWarning` listing every
    offending function; rotation is never faked. `Transform`/`TransformOrigin`
    are typed on `ComputedStyle`, non-inherited, and go through the existing
    `var()` substitution. `getComputedStyle` serializes `transform` (`none` or
    the function list) and `transform-origin` (`<x> <y>`).
  - **Resolution and painting.** Percentage translates and the default origin
    need the border box, so transforms resolve at paint/bounds time into an
    accumulated axis-aligned map (`Affine2D`: `x' = sx*x + tx`, `y' = sy*y +
    ty`, no rotation/shear fields) built as `translate(origin) · ops ·
    translate(-origin)` and composed parent-outermost down the subtree. Paint
    transforms every item in the subtree (fills, borders, texts, clips); a
    transformed element's own overflow clip is its transformed padding box.
    Border radii scale by `min(|sx|, |sy|)` and border widths by their axis
    factor. Uniform scale is exact for rects and text; a non-uniform
    `scale(sx, sy)` scales the text box by both axes but the font size (and an
    explicit `line-height`) by `|sy|` only, because GPUI cannot stretch glyphs
    horizontally (recorded approximation). Transforms are paint-only: layout
    and `offsetWidth`/`offsetHeight`/`clientWidth`/`clientHeight` stay
    untransformed while `getBoundingClientRect` returns the transformed border
    box including ancestors (`translated_bounds` composes scroll offsets and
    ancestor transforms). Scroll offsets move the scrolled content in the
    scroller's local space and the scroller's transform then applies to it
    (scroll first, then the ancestor transform).
  - **Hit testing.** `paint::build` and `paint::hit_test` share one ordering
    walk over an internal ordered-entry list (drawable items plus element hit
    records emitted at the element's own painting stage); hit testing scans it
    in reverse against transformed border boxes and transformed clips, so it
    matches what is painted.
  - **Stacking order.** A documented simplification of the CSS model: the
    root and every positioned (`relative`/`absolute`) element with a numeric
    `z-index` form a stacking context. Within a context the walk paints the
    context element's own background/border, then negative-z descendant
    contexts ascending (`z-index`; document order on ties; each as its own
    context), then in-flow content in document order (non-positioned and
    `z-index: auto` positioned elements, with a `z-index: 0` context painted
    atomically where it appears), then positive-z descendant contexts
    ascending. A nested context is collected by its nearest ancestor context
    only. `z-index` on a non-positioned element is ignored; `opacity` and
    `transform` do not create stacking contexts in this layer (`opacity`
    remains unapplied); `position: fixed` does not exist; there are no
    transitions/animations.
  - 2027-01-02: phase 3 slice 1 (`docs/dom-layer.md` "Phase 3") landed the
    `<canvas>` element with a 2D context prototype recording a display list;
    text editing/IME is the next slice. Decisions settled:
    - **The canvas is a replaced leaf sized by its bitmap.** The intrinsic content
      size comes from the `width`/`height` attributes (non-negative integers,
      default 300×150); the Taffy leaf reports it from a measure context and sets
      `item_is_replaced`, so an `auto` CSS size resolves to the intrinsic size (a
      flex item included) while CSS `width`/`height` win per axis with no
      aspect-ratio scaling. Canvas children are fallback content and are not
      mapped, laid out, painted or hit tested.
    - **A display list, not a raster.** `web::canvas::CanvasState` records
      `CanvasOp::{FillRect, StrokeRect, FillPath, StrokePath, FillText}` per
      `<canvas>` node in bitmap coordinates (the JS context bakes its own
      `translate`/`scale` before sending), owned by `DomHost` beside
      `ScrollState`. `paint::build` emits `PaintItem::Canvas { rect, clip,
      bitmap_width, bitmap_height, ops }` after the element's background/border in
      the normal stacking order: `rect` is the CSS content box, `clip` that box
      intersected with ancestor clips, and the painter scales the bitmap onto
      `rect` (`rect size / bitmap size`). Carrying the bitmap size on the item is
      the one addition to the planned paint-item shape.
    - **`clearRect` is resolved while recording.** `domCanvasOp` applies the rule
      and `CanvasState::clear_rect` drops every earlier op whose geometric bounds
      lie fully inside the cleared rectangle, in order; there is no `Clear` op in
      the display list. A full-canvas clear drops everything; an op that only
      partially overlaps is kept untouched (a recorded deviation from raster
      `clearRect`), and a `FillText` op counts as its anchor point because the
      list carries no text measure.
    - **The JS context owns the user-space state.** `CanvasRenderingContext2D`
      (not exported, not installed as a global) keeps `fillStyle`/`strokeStyle`
      (validated by the host's `web::Rgba::parse` via `domCanvasColor`; invalid
      assignments are ignored), `lineWidth`, `font` (the `[normal|bold] <size>px
      <family...>` subset), `textAlign` (`left`/`center`/`right`),
      `textBaseline` (`alphabetic`/`top`/`middle`), `globalAlpha` (0..1 clamped,
      baked into each recorded `rgba()` colour) and a `save()`/`restore()` stack of
      state plus the translate/scale transform. Only the listed subset exists:
      `rotate`, arcs, curves, images, gradients, `strokeText`, `setTransform`,
      `globalCompositeOperation` and clipping paths are omitted rather than
      stubbed, because the GPUI paint layer is axis-aligned.
    - **Element surface.** `<canvas>` wrappers stay the shared `Element` class
      (`instanceof HTMLCanvasElement` is not provided); `Element.getContext(
      "2d")` returns the cached context, any other id returns `null`, and
      `getContext` on a non-canvas element returns `null` (a browser throws
      `TypeError`). `Element.width`/`height` reflect and set the `width`/`height`
      attributes (unsigned integers, negative and non-finite become 0); the
      host clears a canvas's ops when those attributes change and the setters call
      `domCanvasReset` too, while a disconnected canvas drops its ops
      (recorded deviations: a browser keeps the bitmap across detachment and
      resets the JS drawing state on a bitmap resize).
    - **Bridge.** `domCanvasOp`, `domCanvasReset`, `domCanvasMeasureText` (host
      text measure: GPUI in a window, `FixedWidthMeasure` headless) and
      `domCanvasColor`; mutating calls bump the dirty generation so DOM windows
      repaint. GPUI paints the item inside the existing `ContentMask` grouping
      with quads, `PathBuilder` paths and one `shape_line` per text op; strokes
      and baseline anchoring are recorded approximations documented in
      `docs/dom-layer.md`.
  - 2027-01-02: phase 3 slice 2 (`docs/dom-layer.md` "Phase 3") landed the
    multi-line text-editing/IME prototype for `<textarea>` and plain-text
    `contenteditable`. Decisions settled:
    - **The edit model is pure Rust and host-owned.**
      `crates/web/src/text_edit.rs` holds `TextEditModel` (text with `\n` line
      breaks and `\r` stripped, `anchor`/`caret` byte offsets, `marked` IME
      range) with all edit, movement, selection and composition operations,
      UTF-16 conversion helpers shared with the single-line input discipline,
      a visual-line `lay_out(width, measure)` over a whitespace-preserving
      per-character measure, and caret/selection/marked geometry. Up/Down move
      by visual line keeping the x offset (nearest boundary, no stored goal
      column); Home/End are visual line ends and Ctrl+Home/End document ends;
      the `\n` byte occupies one `cell_width` selection cell. `white-space`
      gained `pre`/`pre-wrap`: `TextMeasure::measure_preformatted`, the Taffy
      text leaf and the painter preserve spaces and hard newlines for them,
      and the UA stylesheet gives `<textarea>` block display, `pre-wrap`,
      `monospace`, a 1px `#888` border, 2px padding and a 300×48 content-box
      default size (author CSS wins; no `cols`/`rows`); editing hosts default
      to `pre-wrap` at UA-normal weight.
    - **The host owns the caret/selection/IME model; JS owns the DOM mutation
      and events.** `DomHost` attaches one `DomEditor { node, model }` when
      focus moves to an editable element (or inside one) with the caret at
      the end and drops it on blur; mousedown focus now also targets a
      `<textarea>` or `contenteditable` host. `<textarea>` and
      `contenteditable` text both live in the DOM text (`textContent`, one
      text node or none), so a textarea's live value has no separate
      dirty-value flag and `value === defaultValue`. Each host edit calls JS
      `__korvid_dom_editor_apply({ handle, text, inputType, data,
      selectionStart, selectionEnd })`: a bubbling cancelable `beforeinput`
      fires first, the text is set through the wrapper (so `MutationObserver`
      and dirty marking follow the normal path), a bubbling `input` fires and
      the DOM state is returned for the host to resync (an `input` listener's
      rewrite wins); a prevented `beforeinput` restores the pre-edit model and
      fires no `input`. No `HostState` borrow is held across the JS call.
    - **Typing and IME go through GPUI `EntityInputHandler`.** `DomEditorInput`
      (one cached entity per window, created by `domView()`) forwards
      `text_for_range`, selection/marked ranges, `replace_text_in_range`
      (typing → `insertText`) and `replace_and_mark_text_in_range` (IME →
      `insertCompositionText`, commit via `replace_text_in_range`) to the
      host model; `DomView` raises `window.handle_input` only while an editor
      is attached, with the editing element's content box, and implements
      `bounds_for_range`/`character_index_for_point` from the model layout.
      The GPUI key handler applies the editing default actions after a
      non-prevented DOM keydown (Backspace/Delete/Enter/arrows/Home/End with
      Shift and Ctrl/Cmd variants, Ctrl/Cmd+A/C/X/V with the GPUI clipboard)
      and stops propagation for consumed or prevented keys; `inputType` values,
      events and geometry are recorded in `docs/dom-layer.md`.
    - **Painting and JS API.** `DomView` prepaint returns the paint list plus
      an editor overlay (translucent selection quads, 1px composition
      underline, static 1px caret) clipped to the editing element's content
      box and shifted by ancestor scroll offsets (transforms ignored).
      `Element.contentEditable`/`isContentEditable`, `value`/`defaultValue`,
      `selectionStart`/`selectionEnd`/`selectionDirection` (focused-editor
      only, clamped UTF-16) and `DomEvent.inputType`/`data`/`isComposing` are
      in the contract; new bridge functions `domEditorSelection`,
      `domEditorSetSelection` and `domEditorTextChanged`. Documented
      omissions: no undo/redo, rich `contenteditable`, `<input>`, form
      submission, `selectionchange`/`Selection` API, drag-select, click caret
      placement, caret blink, caret-into-view scrolling or accessibility; IME
      is tested by driving the entity's `EntityInputHandler` methods over a
      `VisualTestContext` window.
- 2027-01-02: the target-assumption probe (`docs/dom-probe.md`) found that
  importing `"korvid/dom"` shadowed the prelude's descriptor `ResizeObserver`,
  so `new ResizeObserver(cb).observe(target)` threw
  `TypeError: ResizeObserver.observe: target is not an Element` for descriptor
  host nodes/refs and `{ windowId, elementId }` targets (the React adapter's
  `getBoundingClientRect()` refs included). Decision: one global, two paths.
  The DOM module captures the prelude class in `installGlobals` before
  replacing the global; `observe`/`unobserve` delegate non-node descriptor
  targets (objects with `getBoundingClientRect()` or
  `{ windowId, elementId }`) to a lazily created prelude observer (callback
  called as `callback(entries, observer)` with the DOM wrapper as observer,
  `options` ignored on that path), while DOM `Element` targets keep the host
  layout path and other DOM nodes still throw `TypeError`. `disconnect`
  The contract description was updated and `types/korvid.d.ts`
  regenerated; the regression test is
  `dom_resize_observer_chains_the_prelude_observer_for_descriptor_targets`
  in `crates/korvid/tests/dom.rs`.
- 2027-01-02: phase 4 batch 1 (`docs/dom-layer.md` "Phase 4") implemented the
  small DOM/window slice the target probe observed first for xterm. Decisions
  settled:
  - **Injected navigator constants.** `navigator.userAgent`,
    `navigator.platform`, `navigator.language` (`"en-US"`),
    `navigator.languages` (`["en-US"]`) and `navigator.maxTouchPoints` (`0`) are
    static data so top-level reads evaluate host-free at build time (ADR 017).
    `korvid::prelude_source()` substitutes the workspace version
    (`HOST_VERSION`, giving `"Korvid/<version>"`) and the compile-target OS
    platform (`Win32`/`MacIntel`/`Linux x86_64`, matching `processPlatform()`)
    into the prelude source, and both the runtime host and the CLI compile path
    use it; a cross-target snapshot carries the build host's platform string.
    `navigator.clipboard` keeps its lazy host bridge. `process.platform`,
    `process.arch`, `process.version` and `process.versions.korvid` are static
    data from the same injected constants (`PROCESS_PLATFORM`/`PROCESS_ARCH`,
    Node's names, matching `processPlatform()`/`processArch()`);
    `process.versions` is a cached object that adds `napi` when the bridge is
    installed (the host-free build-time read sees only `korvid`). The other
    `process` getters (`pid`/`ppid`, `cwd`, …) remain runtime-only
    bridge calls and are the next build-time hazard if a package reads them at
    module top level.
  - **`DomWindow` delegation.** `DomWindow` keeps its own members and exposes
    the realm's web APIs through getters resolving `globalThis[name]` on read
    (`requestAnimationFrame`, timers, `queueMicrotask`, `navigator`,
    `performance`, `crypto`, `ResizeObserver`, `MutationObserver`, the DOM
    constructors and `Event`/`CustomEvent`/`EventTarget`), with
    `window`/`self`/`parent`/`top`/`frames` returning the window itself and
    `devicePixelRatio` 1. Globals the realm does not provide (`matchMedia`,
    `IntersectionObserver`, `getSelection`, `localStorage`, `DOMRect`, ...)
    stay `undefined` rather than being stubbed. `Node.ownerDocument` returns
    the realm's `Document` wrapper for every non-document node.
  - **`DocumentFragment` is a host node kind.** `web::Dom` gained
    `NodeKind::DocumentFragment`; `appendChild`/`insertBefore`/`replaceChild`
    with a fragment insert its children in order at that position and empty the
    fragment, reject inserting a fragment into itself or a descendant with
    `HierarchyRequestError`, and apply the document child rules to the expanded
    children. Fragments never appear in the connected tree, so layout and paint
    skip the kind by invariant. JS inserts record one `childList` record on the
    receiving parent with all added nodes (empty for an empty fragment).
  - **`createElementNS` creates plain elements.** The tag is lowercased in
    every namespace and the namespace is recorded on the host node for
    `Element.namespaceURI`; SVG/MathML elements are plain boxes with no SVG
    rendering. `document.createElement` records the HTML namespace.
  - **`createEvent` is a subset.** `"Event"` returns the prelude `Event` and
    `"CustomEvent"` the prelude `CustomEvent` (now with `initCustomEvent`);
    unsupported interface names throw `DOMException` `NotSupportedError`.
  - **Document state is constant, focus is host-backed.** `readyState` is
    `"complete"`, `visibilityState` `"visible"`, `hidden` `false` and
    `currentScript` `null`. `document.hasFocus()` is true when a GPUI window
    that painted the DOM root is the app's active window and false on a
    headless host (no DOM window registered).
- 2027-01-02: phase 4 batch 2 (`docs/dom-layer.md` "Phase 4") added
  `window.matchMedia(query)` and `MediaQueryList`, the next observed
  `@xterm/xterm` `open()` blocker (`DprMonitor._updateDpr`). Decisions settled:
  - **`matchMedia` is a global delegated by `window`.** Importing `"korvid/dom"`
    installs `globalThis.matchMedia`; `window.matchMedia` resolves it through
    the existing delegate getters, so both are the same function (this
    supersedes the batch 1 bullet's `matchMedia` mention in the
    non-delegated list). The `MediaQueryList` class is not installed as a
    global constructor (only `matchMedia` creates one); the contract declares
    it as an interface. `media` echoes `String(query)` verbatim; a missing
    argument or a non-coercible input throws `TypeError`.
  - **`matches` is evaluated in JS against the host viewport.** The query
    parser covers the subset browser-oriented packages use: comma-separated
    query lists; optional `not`/`only` and `all`/`screen` media types (`print`
    and unknown types never match); parenthesised `<feature>: <value>`
    conditions joined by `and` (`width`/`min-width`/`max-width`,
    `height`/`min-height`/`max-height` in px or unitless `0`, `orientation`,
    `resolution`/`min-resolution`/`max-resolution` in `dppx`/`x`/`dpi`/`dpcm`,
    the legacy `-webkit-*-device-pixel-ratio` number form, and
    `prefers-color-scheme` with `light` true and `dark` false).
    `devicePixelRatio` stays 1, so the device resolution is 1 dppx. An unknown
    feature, a malformed condition or an unparsable query matches nothing
    rather than throwing; boolean features and range syntax are not
    supported. `@media` in the CSS cascade is deliberately not part of this
    slice.
  - **Change delivery is host-driven, like `ResizeObserver`.** A
    `MediaQueryList` extends the prelude's `EventTarget`; a `change` event is
    the prelude `Event` type `"change"` (neither bubbling nor cancelable)
    carrying `matches` and `media`. `onchange` registers a `change` listener
    through the same listener list, and `addListener`/`removeListener` are
    aliases for `addEventListener`/`removeEventListener("change", ...)` that
    ignore `null`/`undefined` listeners and deduplicate by function identity.
    A `change` fires only when `matches` flips. Headless `setViewport`
    re-evaluates synchronously after `domSetViewport`; a GPUI window is
    notified from prepaint (`Shared::dom_prepaint` →
    `__korvid_dom_sync_media_queries`) after the bounds were fed into the
    viewport. The first `matchMedia` call raises the new `domMediaQueryWatch`
    bridge function, which stamps the host viewport
    (`DomHost::media_query_viewport`); prepaint calls into JS only while that
    stamp differs from the window viewport, so a window that never uses
    `matchMedia` makes no extra JS call. `process_effects_app` runs after the
    call so a listener that mutates the DOM schedules the next frame. Lists
    are retained for the realm's lifetime and released at realm teardown.
    Covered by `window_match_media_evaluates_the_supported_query_subset`,
    `media_query_list_dispatches_change_only_on_matches_flips`,
    `media_query_list_is_an_event_target_with_legacy_and_onchange_edges`
    (`crates/korvid/tests/dom.rs`) and
    `dom_window_resize_flips_match_media_lists_and_delivers_change`
    (`crates/korvid/src/dom_view.rs`).
