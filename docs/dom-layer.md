# DOM/CSS compatibility layer: phase 1 implementation plan and phase 2 progress

[ADR 030](adr/0030-dom-css-compatibility-layer.md) accepts an opt-in,
host-owned DOM/CSS layer over GPUI and names five delivery phases. This note
records the concrete shape of **phase 1 (boundary and DOM core)** so each
piece can be implemented and tested on its own:

1. `crates/web` — the host-side model (DOM tree, CSS resolution, Taffy layout,
   paint display list). No GPUI, Slag or JSON dependency.
2. `crates/korvid` — bridge functions, the `"korvid/dom"` opt-in module and JS
   wrappers, a deterministic headless readback path, and the GPUI paint element
   with a GPUI text-measure provider.
3. GPUI integration tests over `test-support`: a DOM/CSS window lays out and
   paints, events route to DOM nodes, and a batch of mutations costs one layout
   pass.

The earlier spikes (recorded in
[`docs/vscode-probe.md`](vscode-probe.md)) validated the two halves in
isolation: a JS-only prototype over descriptors (rejected architecture: it
rebuilds the tree every frame) and a standalone Rust tree over Taffy (host
ids, batched mutation, dirty layout, synchronous bounds readback). Phase 1
joins them.

## Status

- Task 1 (`crates/web`: `dom`, `css`/`style`, `layout`, `paint` with unit tests) is
  implemented: 97 unit tests cover the tree rules, selectors/cascade/specificity
  and inheritance, UA defaults, the Taffy layout mapping (box model, flex,
  absolute positioning, text leaves, one layout pass per dirty flush) and the
  paint display list (fills, borders, text, overflow clips, visibility). Task 3
  added `paint::hit_test` (plus tests) so hit testing shares the paint order and
  clip rules.
- Task 2 (`crates/korvid`: `DomHost` in `HostState`, the `dom*` bridge
  functions, the opt-in `"korvid/dom"` module with JS wrappers and installed
  globals, and a deterministic headless readback path) is implemented. Nine
  headless tests (`crates/korvid/tests/dom.rs`) cover the opt-in boundary, tree
  rules and wrapper identity, attributes/classes/inline style, the `<style>`
  cascade and specificity, synchronous layout readback with one layout pass per
  dirty read, the paint list JSON, capture/target/bubble dispatch and realm
  teardown; a CLI conformance case compiles `"korvid/dom"` through
  `korvid check`/`build` and runs it headlessly.
- Task 3 (GPUI integration) is implemented and **phase 1 is complete**. The
  prelude exports `domView()` (descriptor kind `"dom"`, `DomElement`, a leaf
  with no style or events), re-exported by `"korvid/dom"`. `crates/korvid`'s
  `DomView` element fills the window, feeds its bounds into the DOM viewport
  (resize relayouts), flushes styles/layout and paints the `web::PaintList`
  (fills/borders as quads, text through GPUI's `TextSystem::shape_text`, clips
  through grouped `ContentMask`s). `GpuiTextMeasure` replaces the fixed-width
  measure in a window and shares its line-height rule (`line-height`, else
  `font_size * 1.2`) and whitespace collapsing with the painter. The DOM root
  is a tracked-focus GPUI `div` whose pointer listeners hit-test the DOM on the
  host (`web::hit_test`) and dispatch through `__korvid_dom_dispatch`;
  `mousedown`/`mouseup`/`mousemove`/`click`/`keydown`/`keyup` reach the
  hit/active element's capture/target/bubble chain. Focus is host-owned
  (`Element.focus()`/`blur()`, `document.activeElement`, default `<body>`,
  focus/blur events); a `mousedown` focuses the nearest `tabindex` element or
  returns focus to `<body>`. DOM mutations extend `HostState.dirty` for the
  registered DOM windows, so event handlers, timers and promises schedule a
  repaint. Headless tests cover `elementFromPoint`, focus/blur/activeElement,
  the host dispatch entry and the `domView()` descriptor; GPUI `test-support`
  tests cover render/layout/resize, the GPUI measure, pointer/key routing,
  focus and timer-driven repaint.
- Phase 2 slice 1 (CSS custom properties, scrollable overflow with `wheel` and
  `scroll` events, `NodeList`/`HTMLCollection.item`) is implemented; see
  "Phase 2" below for the decisions and the remaining limitations.
- Phase 2 slice 2 (`MutationObserver` and `ResizeObserver`) is implemented;
  `crates/korvid/tests/dom.rs` covers both observers headless and
  `dom_view.rs`'s `test-support` tests cover GPUI prepaint delivery. See
  "Phase 2" below for the decisions and the remaining limitations.
- Phase 2 slice 3 (axis-aligned `transform`/`transform-origin` and `z-index`
  stacking order) is implemented and **phase 2 is complete**; the next work is
  the early text-editing/IME + 2D-canvas prototype (phase 3). `crates/web`
  covers parsing, composition, paint, clips, hit testing, bounds and scrolling
  with transforms plus the stacking-order and hit-order cases;
  `crates/korvid/tests/dom.rs` covers the JS faces (`getComputedStyle`,
  `getBoundingClientRect` vs `offsetWidth`, `elementFromPoint`,
  `domPaintList`) and `dom_view.rs` paints a transformed, scaled-text window
  over GPUI.

**Phase-1 limitations recorded while implementing task 3:**

- **DPI/scale:** the DOM viewport is the element's bounds in GPUI `Pixels` used
  as CSS px 1:1; there is no scale-factor conversion.
- **No scroll state or wheel in phase 1:** `overflow` only clipped (no scroll
  offset) and no wheel/scroll listener was attached; phase 2 slice 1 added both
  (see "Phase 2" below).
- **No pointer capture, hover/active state or `pointer-events`:** only
  `mousedown`/`mouseup`/`mousemove` are forwarded; `click` is dispatched on the
  mouseup hit target (no common-ancestor synthesis of the down/up targets) and
  `preventDefault` only sets `defaultPrevented` — the one host default action
  is the mousedown focus move, which `preventDefault` skips.
- **Focus rules:** mousedown focuses the nearest element with a `tabindex`
  attribute (self or ancestor), otherwise focus returns to `<body>`;
  `Element.focus()`/`blur()` work on any connected element. `focus`/`blur` do
  not bubble (capture listeners on ancestors still run), and returning focus to
  `<body>` fires `blur` on the previous element but no `focus` on the body.
  Focusing a detached element is a no-op.
- **Key delivery:** GPUI delivers keys only while its focus handle is on the DOM
  root, which a click on the window focuses; DOM `activeElement` then chooses
  the JS target. `key` is GPUI's keystroke key name (`a`, `enter`, `escape`,
  `left`); there is no `code`/`keyCode`, and `keyup` only fires when the
  platform emits a key-up event (GPUI's `simulate_keystrokes` sends key-down).
- **Text measure/paint:** advances are summed per `char` (combining marks are
  not clustered as graphemes); whitespace runs collapse to single spaces and
  newlines become spaces, so a text node paints as one wrapped line.
  `text-align` is not applied (text paints left-aligned); shape errors are
  logged. The GPUI test platform's stub text system is fixed-width 0.6em, so
  proportional metrics are a property of the real platform font, not asserted
  in the test platform.
- **Paint:** `opacity` remains unapplied and there are no shadows or images;
  phase 2 slice 3 added axis-aligned transforms and a simplified `z-index`
  stacking order (see "Phase 2").
- **`domView()` rules:** the descriptor rejects style, events, props and
  children (named `ConvertError`) and requires the `"korvid/dom"` module to be
  imported; without it the render fails with
  `domView() requires importing "korvid/dom"`. When the module is imported but
  JS never touched `document`, the render calls `__korvid_dom_ensure_document`
  to build the initial `<html>`/`<head>`/`<body>` tree before painting.
- **Headless parity:** a headless host keeps `FixedWidthMeasure` and registers
  no windows; a GPUI window swaps in `GpuiTextMeasure` and marks layout dirty,
  so text sizes differ between the two paths by design. `setViewport` remains
  for headless reads; a rendering DOM window overwrites the viewport with its
  element bounds each frame.

## Boundaries

- **Owned by `crates/web`:** node storage and identity, tree mutation rules,
  selector matching and the cascade, computed styles, Taffy layout, dirty
  tracking and the paint display list. It is pure Rust over its own types; a
  renderer or bridge adapter only reads it.
- **Owned by `crates/korvid`:** the `document`/`window.document` JS wrappers,
  the bridge functions that mutate the host tree, the GPUI text-measure
  provider, the GPUI element that paints a display list, window/input routing,
  and capability plumbing.
- **Opt-in boundary:** the built-in ES module `"korvid/dom"` (registered next to
  `"korvid/test"`/`"korvid/react"`, ADR 030 "one opt-in feature/module").
  Importing it installs the browser-facing globals (`document`, `window.document`,
  `Node`/`Element`/`Text`/`Event` constructors) for that realm; a native Korvid
  app that never imports it has no DOM globals and pays no runtime cost. A cargo
  feature gate can be layered on later if build cost or binary size requires
  it; the module is the source of truth for "this app opted in".
- **`crates/web` never learns about JSON.** The bridge formats and parses on the
  `korvid` side; `crates/web` types stay typed Rust.

## `crates/web` API shape

A generational arena so stale handles fail loudly: `DomId { index: u32,
generation: u32 }`. Every `Dom` method returns `Option`/`Result<_, DomError>`
naming the DOM exception (`HierarchyRequestError`, `NotFoundError`,
`WrongDocumentError`…).

- `dom.rs`
  - `NodeKind::{Document, Element { tag }, Text { data }, Comment { data }}`.
  - `Node { kind, parent: Option<DomId>, children: Vec<DomId>, attributes:
    Vec<(String, String)> }` (attribute order preserved).
  - `Dom::new()` creates the document node; `create_element`, `create_text`,
    `create_comment`; `append_child`, `insert_before`, `remove_child`,
    `replace_child`, `detach`; `set_attribute`/`remove_attribute`/
    `get_attribute`; `set_text_data`; `text_content`; `tag_name`; document-order
    traversal (`descendants`, `find_by_id`, `query`).
  - Moving an already-attached node detaches it first; appending an ancestor to
    a descendant fails with `HierarchyRequestError`; a text node rejects child
    insertion.
  - **Lifetime:** a removed subtree stays in the arena so a detached node can
    be re-inserted (browser semantics); slots are released when the realm is
    torn down. Releasing detached nodes on JS GC needs a Slag finalizer hook
    and is deferred (ADR 030 risk "Node lifetime and GC").
- `css.rs` / `style.rs`
  - `Selector` (tag, `.class`, `#id`, `*`, compound, descendant and child
    combinators, selector lists), `parse_stylesheet`, `parse_declarations`
    (inline `style` attributes, `!important`).
  - Typed property values for the phase-1 subset:
    - box/flex: `display` (block/inline/inline-block/flex/none), `position`
      (static/relative/absolute), `top/right/bottom/left`,
      `width/height/min-*/max-*` (px, %, `auto`), `margin-*`/`padding-*` (with
      shorthands), `border-*-width`/`border-width`, `box-sizing`, `overflow`/
      `overflow-x`/`overflow-y`, `flex-direction`, `flex-wrap`, `flex-grow`,
      `flex-shrink`, `flex-basis`, `flex` shorthand, `justify-content`,
      `align-items`, `align-self`, `gap`/`row-gap`/`column-gap`, `z-index`,
      `opacity`;
    - visual/text: `color`, `background-color` (`background` color part),
      `border-color`/`border-*-color`/`border-style`, `border-radius`,
      `font-size`, `font-weight`, `font-family`, `line-height`, `text-align`,
      `white-space`, `visibility`, `transform` (`translate`/`translateX`/
      `translateY`/`scale`/`scaleX`/`scaleY`/`none`), `transform-origin`.
  - `ComputedStyle` with typed values; inherited properties (`color`,
    `font-size`, `font-weight`, `font-family`, `line-height`, `text-align`,
    `white-space`, `visibility`); UA defaults (block tags, inline tags,
    `head`/`script`/`style`/`title`/`meta`/`link` → `display: none`,
    `body` margin 8px).
  - Cascade: UA rules < author rules by (specificity, source order) < inline
    style; `!important` beats normal declarations of its origin. A
    `StyleEngine` caches computed styles per `DomId` and recomputes only dirty
    subtrees (a mutation marks the node's subtree and its siblings' inherited
    context as dirty).
- `layout.rs`
  - `TextMeasure` trait (`measure(&mut self, text, &TextStyle,
    available_width: Option<f32>) -> (f32, f32)`) so the crate owns no font
    backend. A deterministic `FixedWidthMeasure` ships for tests and headless
    runs.
  - `LayoutEngine` maps the DOM subtree onto a `taffy::TaffyTree` (element →
    node with the mapped Taffy style; text → measure leaf; comment → skipped;
    `display: none` → absent), tracks dirty nodes, runs `compute_layout` on
    flush, and answers `bounds(DomId) -> Option<Rect>` in viewport coordinates
    by walking the Taffy `location`s up to the root. `layout_passes()` exposes
    the counter tests assert on (one pass per dirty flush, zero for clean
    reads).
  - Dependency: `taffy = "0.16"` (already in `Cargo.lock` through GPUI; no new
    lock entry).
- `paint.rs`
  - `PaintList`/`PaintItem` produced from a flushed layout in the simplified
    CSS stacking order: within a stacking context (the root and every
    positioned element with a numeric `z-index`) the context element's own
    fill/border paints first, then negative-z descendant contexts ascending,
    then in-flow content in document order (a `z-index: 0` context paints
    atomically where it appears), then positive-z contexts ascending. `build`
    and `hit_test` share one ordering walk.
  - `PaintItem` variants: `Fill { rect, color, radius }`, `Border { rect,
    color, widths, radius }`, `Text { rect, text, style, color }`, each with
    the accumulated `clip: Option<Rect>` from `overflow: hidden|scroll|auto`
    ancestors. Rectangles, border radii/widths, text font sizes/line heights
    and clips carry the accumulated axis-aligned transform; a non-uniform
    scale scales the text box on both axes and the font size by the vertical
    factor (no horizontal glyph stretch).
- `transform.rs` (phase 2)
  - `Affine2D` (axis-aligned `scale_x`/`scale_y`/`offset_x`/`offset_y`; no
    rotation or shear terms) and `element_transform` resolving the supported
    `transform` ops around `transform-origin` against the element's own border
    box.
- `scroll.rs` (phase 2)
  - `ScrollState` (per-`DomId` `scroll_left`/`scroll_top`), `content_size`,
    `metrics`, `scroll_to`, `wheel_scroll`, `effective_offset`,
    `ancestor_scroll_translation`, `translated_bounds`, `scroll_into_view`,
    `padding_box` and the `scrolls_programmatically`/`scrolls_by_wheel`
    classification; `paint::build` and `paint::hit_test` take `&ScrollState`
    and apply the same translation and clip. `translated_bounds` composes
    ancestor scroll offsets, ancestor transforms and the node's own transform
    for `getBoundingClientRect`.

## `crates/korvid` bridge and JS surface

- A `Dom` + `StyleEngine` + `LayoutEngine` + deterministic
  `FixedWidthMeasure` live in `HostState` behind `Option<DomHost>`, created by
  the first `dom*` bridge call (so an app that never imports `"korvid/dom"`
  allocates nothing) and released in `teardown_native`. Each realm owns its
  own `DomHost` and therefore its own single document.
- Nodes cross the bridge as opaque string ids allocated by `DomHost`; an
  unknown or stale id is a named `NotFoundError` naming the handle, never a
  panic. Every bridge function returns the JSON envelope `{"ok": true, ...}`
  or `{"ok": false, "error": {"name", "message"}}`; the JS wrapper throws
  `DOMException(message, name)` on failure.
- `<style>` elements drive the cascade like a browser: connecting, removing or
  changing a `<style>` element (including text inside it) marks the stylesheet
  dirty and the next style read or layout flush concatenates every connected
  `style` element's `text_content` in document order, parses it with
  `parse_stylesheet` and installs it with `set_stylesheet`. Parse warnings are
  dropped in phase 1. There is no CSSOM stylesheet mutation API.
- Bridge functions (prefixed `dom`): `domDocument`, `domCreateElement`,
  `domCreateText`, `domCreateComment`, `domAppendChild`, `domInsertBefore`,
  `domRemoveChild`, `domReplaceChild`, `domRemove`, `domSetAttribute`,
  `domRemoveAttribute`, `domGetAttribute`, `domAttributeNames`,
  `domSetTextData`, `domGetTextContent`, `domSetTextContent`, `domParent`,
  `domChildren`, `domChildNodes`, `domKind`, `domIsConnected`, `domFindById`,
  `domQuerySelector`, `domQuerySelectorAll`, `domMatches`, `domElementsByTag`,
  `domSetViewport`, `domViewport`, `domFlushLayout`, `domBounds`,
  `domComputedStyle`, `domLayoutPasses`, `domPaintList` (the last two are for
  headless assertions; the GPUI element reads the host tree directly). Phase 2
  added `domLayoutBounds`, `domScrollTo`, `domScrollMetrics`,
  `domScrollIntoView`, `domElementFromPoint`, `domSetFocus`,
  `domActiveElement` and the `ResizeObserver` bridge (`domResizeObserve`,
  `domResizeUnobserve`, `domResizeClear`, `domResizeTake`);
  `domSetTextContent` now also returns the created text node handle (`textId`).
- **Batching:** a mutation call applies to the host tree synchronously (so a
  DOM exception such as `HierarchyRequestError` is raised at the call, exactly
  as in a browser); style and layout recomputation is what is deferred and
  coalesced. Any number of mutations between two reads costs one style/layout
  flush at the next read (`getBoundingClientRect`, `getComputedStyle`,
  `offsetWidth`…), before paint, and at the end of the turn; a second read with
  no mutations in between runs no layout pass. Reads force a coherent flush
  first, so layout reads never return last frame's bounds.
- **JS wrappers** (`crates/korvid/src/dom_module.js`): `Node`/`Element`/`Text`/
  `Comment`/`Document` with stable host ids, `nodeType`/`nodeName`/`tagName`,
  `parentNode`/`parentElement`, `children`/`childNodes`,
  `firstChild`/`lastChild`/`nextSibling`/`previousSibling`,
  `appendChild`/`insertBefore`/`removeChild`/`remove`/`replaceChild`,
  `textContent`, `id`/`className`/`classList`,
  `getAttribute`/`setAttribute`/`removeAttribute`/`hasAttribute`/
  `getAttributeNames`, `style` (a proxy over
  `setProperty`/`getPropertyValue`/`removeProperty`, `cssText` and camelCase
  accessors over the inline `style` attribute),
  `document.createElement`/`createTextNode`/`createComment`/`getElementById`/
  `querySelector`/`querySelectorAll`/`getElementsByTagName`/
  `documentElement`/`body`/`head`/`title`, `getBoundingClientRect`,
  `offsetWidth`/`offsetHeight`/`offsetLeft`/`offsetTop`, `clientWidth`/
  `clientHeight`, `getComputedStyle().getPropertyValue`, `window.document`,
  `window.innerWidth`/`innerHeight`, and
  `Node.prototype.addEventListener`/`removeEventListener`/`dispatchEvent` with
  capture/target/bubble order. Phase 2 added custom properties, scroll and
  wheel, `NodeList`/`HTMLCollection`, and the `MutationObserver` and
  `ResizeObserver` globals (with `__korvid_dom_deliver_resize` for the GPUI
  prepaint delivery path).
- **Deviation and limitations recorded while implementing task 2:**
  - Module evaluation is host-free (ADR 017) so a compiled build can carry
    `"korvid/dom"` in the snapshot: the module installs the wrapper classes and
    the singleton `document`/`window` wrappers, while the initial
    `<html>`/`<head>`/`<body>` tree and the host document id are resolved on
    first document use.
  - `childNodes`/`children`/`querySelectorAll`/`getElementsByTagName` return
    snapshot `Array`s, not live `NodeList`/`HTMLCollection` objects (`item()` is
    not provided).
  - `clientWidth`/`clientHeight` are the padding box (border box minus computed
    border widths); there is no scrollbar gutter in phase 1.
  - Events reuse the prelude's `Event`/`CustomEvent`/`EventTarget` classes:
    `Node` inherits the prelude's listener storage and overrides
    `dispatchEvent` with DOM capture/target/bubble dispatch over the host-backed
    parent chain (driving the prelude event's internal `_target`/`_currentTarget`
    fields). `window` is a plain event target; no `resize` event is dispatched
    yet.
  - `setViewport(width, height)` is exported by `"korvid/dom"` (and
    `window.innerWidth`/`innerHeight` read the host viewport), because the GPUI
    window that will feed resize events is task 3.
  - `domComputedStyle`/`getComputedStyle` serializes the phase-1 property set
    as CSS strings; `style` camelCase properties round-trip through the `style`
    attribute but are not typed in the contract (`setProperty`/
    `getPropertyValue`/`removeProperty`/`cssText` are).
  - Not exposed in phase 1: `innerText`, `contenteditable`, observers
    (`ResizeObserver`/`MutationObserver`; phase 2 slice 2 adds both),
    `tabIndex` accessors, CSSOM stylesheet mutation, `innerHTML`/HTML parser
    and `document.write`. Task 3
    added `focus`/`blur`/`document.activeElement`, `document.elementFromPoint`,
    `domView()` and pointer/key event routing through GPUI; phase 2 slice 1
    added `NodeList`/`HTMLCollection`, custom properties, scroll and wheel;
    phase 2 slice 2 added `MutationObserver` and `ResizeObserver`.
  - Phase 2 slice 1 (custom properties, scrollable overflow, `NodeList.item`),
    slice 2 (`MutationObserver`/`ResizeObserver`) and slice 3 (axis-aligned
    `transform`/`transform-origin` and `z-index` stacking order) landed — see
    "Phase 2" below; phase 2 is complete.

## Phase 2

ADR 030's phase 2 is "CSS and layout toward the target". Slice 1 is
implemented and covers CSS custom properties, scrollable overflow and
`NodeList`/`HTMLCollection`; slice 2 adds `MutationObserver` and
`ResizeObserver`; slice 3 adds axis-aligned `transform`/`transform-origin` and
a simplified `z-index` stacking order, completing phase 2. The next work is
the text-editing/IME + 2D-canvas prototype (phase 3).

- **CSS custom properties.** Declarations whose name starts with `--` parse
  into raw token text with the name's case preserved and `!important` split
  off (`--x:;` is a valid empty value; `--` alone is reserved and names with
  non-identifier characters warn and drop). The cascade resolves custom
  properties per element before normal declarations: inheritance from the
  parent's computed map, lazy `var()` substitution (`var(--name, fallback)`
  with nested fallbacks and balanced parentheses), dependency-cycle detection
  (references inside fallbacks count) making cycle members
  guaranteed-invalid, and re-parsing of substituted normal declarations so
  shorthands expand after substitution (`padding: var(--p)` with `--p: 4px 8px`
  works). A failed substitution or an unparseable substituted value makes the
  property *unset* (inherit for inherited properties, initial otherwise) and
  does not fall back to an earlier declaration. `ComputedStyle.custom_properties`
  is exposed through `getComputedStyle(el).getPropertyValue("--name")` (exact
  case; unknown → `""`); inline `style="--x: …"` and
  `style.setProperty("--x", …)` keep case and propagate to descendants when
  an ancestor's custom property changes (lazy parent-epoch invalidation).
  Approximations: quoted strings are not scanned for `var()`, `url()` is not
  special-cased, escapes are literal, `revert` is unsupported.
- **Overflow and scrolling.** `web::ScrollState` (per-node offsets in px)
  sits beside the layout engine; offsets never change layout sizes. A node's
  content size is the union of its laid-out descendants' border boxes measured
  from the padding-box origin and at least the padding-box (client) size;
  offsets clamp per axis to `[0, max(0, scroll_size - client_size)]`.
  `overflow: hidden` scrolls programmatically but not by wheel; `auto`/`scroll`
  do both; `visible` never scrolls. Paint, `paint::hit_test` (backing
  `elementFromPoint` and pointer routing) and `getBoundingClientRect`
  (`domBounds`) translate descendants by each scrolling ancestor's offset and
  clip to the scroller's padding box; `offsetLeft`/`offsetTop`
  (`domLayoutBounds`) stay the un-scrolled viewport-relative layout box. New
  bridge functions: `domScrollTo`, `domScrollMetrics`, `domScrollIntoView`,
  `domLayoutBounds`. `Element` gains `scrollTop`/`scrollLeft` (clamped),
  `scrollWidth`/`scrollHeight`, `scrollTo`/`scrollBy` (x/y or
  `{ left?, top?, behavior? }`, `behavior` ignored, non-finite numbers throw
  `TypeError`) and minimal `scrollIntoView`. The GPUI root attaches `on_scroll`:
  `wheel` events bubble and are cancelable, carry `deltaX`/`deltaY` in CSS px
  (`ScrollDelta::Lines` × 20 px/line) and `clientX`/`clientY`, and without
  `preventDefault()` the host scrolls the nearest wheel-scrollable ancestor-or-
  self and dispatches `scroll` on it (marking DOM windows dirty and bumping the
  dirty generation). `scroll` does not bubble and is dispatched synchronously.
- **`NodeList`/`HTMLCollection`.** `childNodes`/`querySelectorAll` return
  `NodeList`; `children`/`getElementsByTagName` return `HTMLCollection`. Both
  are `Array` subclasses (snapshot, not live) with `item(i)` returning `null`
  out of range, installed as globals and declared in the contract.
- **`MutationObserver`.** Installed as a global by `"korvid/dom"` (declared in
  the contract but not a named export). Every host mutation originates in a
  JS wrapper, so records are built in JS right after the bridge call succeeds
  (a failed call records nothing) and delivered by one coalesced microtask
  flush with `(records, observer)` in observer registration order. Options are
  validated with `TypeError`s per spec (`attributeOldValue`/`attributeFilter`
  require `attributes`, `characterDataOldValue` requires `characterData`, an
  array-like filter of strings, at least one of `childList`/`attributes`/
  `characterData`). Observed: `appendChild`/`insertBefore`/`removeChild`/
  `replaceChild`/`remove()`; element `textContent` (removed old children,
  added the new text node when non-empty); `Text`/`Comment` `data`/
  `textContent`/`nodeValue` (`characterData` with `oldValue` when requested);
  `setAttribute`/`removeAttribute`, `className`, `id`, `classList` and inline
  `style` writes (`style` attribute). `replaceChild` produces one `childList`
  record (added `[newChild]`, removed `[oldChild]`); sibling pointers are the
  ones at the mutation (removed wrappers stay valid); `subtree` matches
  descendants; detached subtrees are recorded when observed directly; the
  previous value is only read when a matching observer requested old values.
  `attributeNamespace` is always `null`; a callback exception is logged with
  `console.error` without stopping other observers; `takeRecords()` empties
  the queue without a callback; `disconnect()` clears observations and
  pending records; records queued by a callback are delivered in the next
  microtask round, not recursively in the same flush.
- **`ResizeObserver`.** Installed as a global by `"korvid/dom"` (declared in
  the contract but not a named export; it replaces the prelude's descriptor
  `ResizeObserver` in a realm that imports the DOM layer). The host records
  watches per element (`content-box` default or `border-box`) and computes
  sizes on layout flushes (`domResizeObserve`/`domResizeUnobserve`/
  `domResizeClear`/`domResizeTake`), keeping at most one pending entry per
  `(observer, target)` with the latest sizes. The border box is the laid-out
  border box; the content box is the border box minus computed border widths
  and paddings (`web::scroll::content_box`, with percentage padding resolved
  against the border box width). `contentRect.x`/`y` are the content box's
  offset from the element's border box origin (border widths plus paddings);
  a node without a layout box (`display: none`, detached) reports a `0×0`
  entry first and its real size once laid out. The `box` option selects the
  box whose size change triggers delivery (`content-box` observes the content
  box, `border-box` the border box); every entry still carries `contentRect`,
  `borderBoxSize[0]` and `contentBoxSize[0]`. `observe` validates the target
  (`Element`) and `options.box` with `TypeError`; observing a target again
  replaces the options (unobserve/observe, so a fresh initial entry is
  reported). **Headless:** a coalesced microtask drain runs after DOM
  mutations, layout reads (`getBoundingClientRect`, `offsetWidth`/`Height`,
  `scroll*`, `clientWidth`/`Height`, `elementFromPoint`, `offsetLeft`/`Top`),
  `setViewport` and `observe` while at least one target is observed;
  `domResizeTake` flushes styles/layout before comparing, so a plain microtask
  after a mutation is enough. A callback that resizes again chains another
  drain (up to 64 consecutive microtask rounds, then a warning is logged and
  further callback-driven rounds stop). **GPUI:** pending entries are
  delivered from `DomView`'s prepaint right after the layout flush and before
  painting (`__korvid_dom_deliver_resize`), with the host releasing its state
  borrow around the JS call and calling `process_effects_app` afterwards; a
  callback that mutates the DOM schedules the next frame, so a resize caused
  by appended content is reported on the following frame. Up to 8 delivery
  rounds run per frame; a callback that forces a layout read after resizing
  queues entries the same frame's loop would take, so the cap bounds that
  feedback loop, logs a warning and leaves the remainder for the next frame.
  Once the host drives delivery for a realm the module stops scheduling
  microtask drains; observations made before the first frame may still report
  their initial entry from the microtask drain. Callback exceptions are
  logged with `console.error` and delivery continues; `disconnect` drops
  pending entries and stops delivery, `unobserve` stops one target.
- **Transforms and stacking order.** GPUI 0.3 paints axis-aligned quads,
  clipped masks and glyphs at an origin (its `PaintQuad` has no rotation or
  affine transform), so the transform subset is exactly what that layer can
  draw honestly. `transform` accepts a left-to-right list (CSS matrix order) of
  `translate(x[, y])`/`translateX`/`translateY` (px or `%` against the
  element's own border box width/height) and `scale(s)`/`scale(sx, sy)`/
  `scaleX`/`scaleY` (unitless), plus `none`. Any other function (`rotate`,
  `skew`, `matrix`, 3D functions, `perspective`) invalidates the whole
  declaration with a named `StyleParseWarning` listing every offending
  function (`transform `rotate()` is not supported by the paint layer`);
  rotation is never faked. `transform-origin` takes one or two keywords
  (`left`/`center`/`right`, `top`/`center`/`bottom`), px or `%` (default
  `50% 50%`; there is no z offset). Both properties live typed on
  `ComputedStyle` (`Transform`/`TransformOrigin`), are not inherited and
  resolve `var()` like any other property. Because percentage translates and
  origins need the border box, transforms resolve at paint/bounds time into an
  accumulated axis-aligned map (`crates/web/src/transform.rs`: `x' = sx*x +
  tx`, `y' = sy*y + ty` with no shear/rotation terms) built as `translate(origin)
  · ops · translate(-origin)` and composed parent-outermost down the subtree.
  Paint transforms every item in the subtree (fills, borders, texts and the
  transformed padding-box clip of a scrolling/clipping element); border radii
  scale by `min(|sx|, |sy|)` and border widths by their axis factor. Uniform
  scale is exact for both rects and text; a non-uniform `scale(sx, sy)` scales
  the text box on both axes and the font size (and an explicit `line-height`)
  by `sy` only, because GPUI cannot stretch glyphs horizontally — a recorded
  approximation. `paint::hit_test` shares the same ordering/transform walk and
  checks the transformed border box, so hit testing matches what is painted.
  Transforms are paint-only: layout bounds and `offsetWidth`/`offsetHeight`/
  `clientWidth`/`clientHeight` stay untransformed while `getBoundingClientRect`
  (`domBounds`) returns the transformed border box including ancestors.
  `getComputedStyle` serializes `transform` (`none` or the function list) and
  `transform-origin` (`<x> <y>`). Scroll composes with transforms as CSS does:
  scroll offsets move the scrolled content in the scroller's local space and
  the scroller's transform then applies to both itself and its content; a
  transformed scroller's overflow clip is its transformed padding box.
  **Stacking order** is a documented simplification of the CSS model: the
  root and every positioned (`relative`/`absolute`) element with a numeric
  `z-index` form a stacking context, and within a context the walk paints the
  context element's own background/border, then negative-z descendant contexts
  ascending (`z-index` order, document order on ties, each as its own context),
  then in-flow content in document order (non-positioned and `z-index: auto`
  positioned elements, with a `z-index: 0` context painted atomically where it
  appears), then positive-z descendant contexts ascending. A nested context is
  collected by its nearest ancestor context only. `z-index` on a non-positioned
  element is ignored, and `opacity`/`transform` do not create stacking contexts
  in this layer (`opacity` remains unapplied). `paint::build` and
  `paint::hit_test` share this single ordering walk (an internal ordered-entry
  list of drawable items and element hit records), so the topmost painted
  element is the one hit tested. `getComputedStyle(...)` still serializes
  `z-index` as `auto` or the number.

**Phase-2 limitations (slice 1):**

- No scrollbars are drawn and there is no scrollbar gutter: `clientWidth`/
  `clientHeight` remain the padding box.
- `scroll` events are synchronous (end of the offset setter / wheel default
  action), not queued to the next frame as in browsers.
- Wheel `Lines` deltas convert at a fixed 20 CSS px per line; there is no
  scroll chaining when the nearest wheel-scrollable ancestor is already
  clamped; `overflow: hidden` is skipped by the wheel.
- `scrollTo`/`scrollBy` ignore `behavior`; non-finite coordinates throw
  `TypeError` (the chosen rule, not browser normalisation).
- `scrollIntoView` ignores `block`/`inline`/`behavior` and only aligns top/left
  to a scroller's padding-box origin when the element is outside the visible
  area; there is no `offsetParent`.
- A nested scroll container's scroll offset does not contribute to an
  ancestor's content extent, and overflow clipped by a nested scroller still
  counts in the outer extent.
- Custom property escapes are literal, `var()` inside quoted strings is not
  recognised, `url()` is not special-cased, and `revert` is unsupported.

**Phase-2 limitations (slice 2, observers):**

- `MutationObserver` records are created in JS right after the host mutation
  succeeded; there is no host-side observer queue. Consecutive mutations the
  DOM spec would coalesce (e.g. two `setAttribute` calls) are delivered as
  separate records, one per wrapper call; delivery is a microtask flush after
  the mutation rather than the browser's exact notify timing. A move of an
  already-attached node detaches silently on the host and records one
  `childList` record on the new parent (no removal record on the old parent);
  `replaceChild(node, node)` and `insertBefore(node, node)` are host no-ops and
  record nothing. `attributeNamespace` is always `null`. Without
  `attributeOldValue` no previous value is read, so a same-value `setAttribute`
  or a `removeAttribute` of an absent attribute still records; an
  `attributeFilter` entry matches the ASCII-lowercased attribute name (HTML
  semantics). `document.textContent` still throws `NotSupportedError` and
  records nothing.
- `ResizeObserver`: headless delivery is a microtask drain after mutations and
  reads (a documented simplification of "before paint in the same frame"); a
  callback that resizes again is chained through microtask rounds capped at 64
  per chain. GPUI delivers from prepaint after the layout flush and before
  paint, with at most 8 delivery rounds per frame (warning logged; leftovers
  next frame). At most one pending entry per `(observer, target)` is kept and
  replaced with the latest sizes before delivery (browser batching reports the
  current size once per delivery round). `contentRect.x`/`y` are relative to
  the element's border box origin (border + padding offsets), not the
  viewport; percentage padding resolves against the border box width. Nodes
  without a layout box (`display: none`, detached) report `0×0` entries until
  laid out. Re-observing a target reports a fresh initial entry. Importing
  `"korvid/dom"` replaces the prelude's descriptor `ResizeObserver` global.
  Observations made before the first GPUI frame may report their initial entry
  from the microtask drain instead of prepaint.
**Phase-2 limitations (slice 3, transforms and stacking):**

- Transforms are limited to the axis-aligned translate/scale families GPUI can
  paint; `rotate`, `skew`, `matrix`, 3D functions and `perspective` are
  rejected with a named parse warning and the declaration is dropped (a
  companion declaration or `transform: none` is not synthesized). There are no
  transitions or animations, and `transform-origin`/`perspective-origin` have
  no z component.
- A non-uniform `scale(sx, sy)` scales the text box by both axes but lays the
  glyphs out at a uniform `font_size * |sy|` (and an explicit `line-height` by
  `|sy|`); horizontal glyph stretching is not expressible in GPUI. Negative
  scales mirror the rectangle but font size uses the absolute factor.
- Border radius scales by `min(|sx|, |sy|)`; per-side border widths scale by
  their axis factor.
- `opacity` is still unapplied, and neither `opacity` nor `transform` creates a
  stacking context in this simplified order. `position: fixed` does not exist
  in this layer, and `z-index` only applies to positioned elements.
- `position: relative`/`absolute` elements with a transform keep their layout
  position (transforms are paint-only); `getBoundingClientRect` reflects the
  transform while `offsetLeft`/`offsetTop`/`offsetWidth`/`offsetHeight` stay
  layout metrics.

## Task order

1. `crates/web`: `dom`, `css`/`style`, `layout`, `paint` with unit tests
   (tree rules, selectors/cascade/specificity/inheritance, UA defaults,
   layout bounds for a small workbench-like tree, dirty-pass counting,
   display-list shapes). Add the crate to the workspace and CI's test set.
2. `crates/korvid`: `DomHost` in `HostState`, bridge functions, batching,
   JS wrappers, `"korvid/dom"` registration, a deterministic headless text
   measure and headless tests (`korvid::Headless`): create a tree, mutate it,
   read bounds/computed style synchronously, assert one layout pass per dirty
   read, and assert a second identical read is free. (Implemented; see Status.)
3. GPUI: `DomView`-style element painting a `PaintList` (backgrounds, borders,
   text via `Window::text_system()`/`App::text_system()`), text measure backed
   by GPUI, window resize feeding the viewport, event routing from pointer/key
   input to DOM dispatch, and `test-support` integration tests.

## What phase 1 deliberately does not do

- No text editing/IME/`contenteditable`, no 2D canvas, no transforms or
  stacking contexts beyond document order (phase 2 slice 3 adds axis-aligned
  transforms and a simplified `z-index` stacking order), no `innerHTML` parser
  (the HTML parser is its own slice; DOM construction is programmatic in
  phase 1).
- No observers, scroll state or wheel events in phase 1; no CSS custom
  properties (phase 2), no `box-shadow`/`outline`/animations.
- No JS GC hook for detached nodes and no wrapper finalizers; the realm
  teardown releases the whole `Dom`.
- No runtime module loading and no browser services; the target package is
  bundled at build time as any other Korvid app.
