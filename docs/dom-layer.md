# DOM/CSS compatibility layer: phase 1 plan, phase 2 progress and phase 3 prototypes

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
  stacking order) is implemented and **phase 2 is complete**; `crates/web`
  covers parsing, composition, paint, clips, hit testing, bounds and scrolling
  with transforms plus the stacking-order and hit-order cases;
  `crates/korvid/tests/dom.rs` covers the JS faces (`getComputedStyle`,
  `getBoundingClientRect` vs `offsetWidth`, `elementFromPoint`,
  `domPaintList`) and `dom_view.rs` paints a transformed, scaled-text window
  over GPUI.
- Phase 3 slice 1 (the `<canvas>` element with a 2D context prototype) is
  implemented; see "Phase 3" below for the supported subset and the recorded
  approximations.
- Phase 3 slice 2 (the multi-line text-editing/IME prototype: `TextEditModel`,
  `<textarea>` and `contenteditable`, host-owned caret/selection/composition,
  JS-applied DOM edits with `beforeinput`/`input`, GPUI `EntityInputHandler`)
  is implemented; see "Phase 3" below for the exact supported keys, edits and
  events and the documented omissions.
- Target probe (2027-01-02): real browser-oriented packages (`@xterm/xterm`,
  `@xterm/addon-fit`, `monaco-editor`) were run against `"korvid/dom"`; the
  observed blockers and the ranked gap list are recorded in
  [`dom-probe.md`](dom-probe.md). It is the evidence for phase 4 slice order.
- Phase 4 batch 1 (the "xterm opens" small DOM/window slice: build-time-safe
  `navigator`, `window` global delegation, `Node.ownerDocument`,
  `DocumentFragment`/`document.createDocumentFragment`, `createElementNS`/
  `namespaceURI`, `createEvent`, `document.hasFocus` and the document state
  constants) is implemented; see "Phase 4" below for the supported surface,
  the documented approximations and the re-probe result.
- Phase 4 batch 2 (`window.matchMedia`/`MediaQueryList`, the next observed
  `@xterm/xterm` `open()` blocker) is implemented; see "Phase 4" below for
  the supported media query subset, the change delivery path and the
  documented omissions. The remaining larger phase-4 items (Selection/Range,
  `IntersectionObserver`, CSS features, the module model, `@media` in the CSS
  cascade) are not started.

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
  Phase 4 batch 1 added `domCreateElementNS`, `domCreateDocumentFragment`,
  `domFindByIdIn` and `domHasFocus`; `domKind` also reports the `"fragment"`
  kind and the element `namespace`, `domAppendChild`/`domInsertBefore`/
  `domReplaceChild` expand a fragment through the host tree rules, and
  `domSetTextContent` accepts a fragment.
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
  prepaint delivery path). Phase 4 batch 1 added the `DocumentFragment`
  wrapper (installed as a global), `Node.ownerDocument`, `Element.namespaceURI`,
  `Document.createElementNS`/`createDocumentFragment`/`createEvent`/`hasFocus`,
  `readyState`/`visibilityState`/`hidden`/`currentScript` and `DomWindow`
  delegation onto the realm's globals.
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
a simplified `z-index` stacking order, completing phase 2. The canvas half of
phase 3 landed as "Phase 3" below; text editing/IME is next.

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
  `ResizeObserver` in a realm that imports the DOM layer, while chaining that
  observer for non-node descriptor host nodes/refs and
  `{ windowId, elementId }` targets). The host records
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
  `"korvid/dom"` replaces the prelude's descriptor `ResizeObserver` global but
  delegates non-node descriptor targets (objects with `getBoundingClientRect()`
  or `{ windowId, elementId }` refs) to the prelude observer, so descriptor and
  React-ref observation keeps working in a DOM realm; `options` is ignored on
  that path, and DOM nodes that are not elements are still rejected. Observations
  made before the first GPUI frame may report their initial entry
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

## Phase 3

ADR 030's phase 3 is "text editing and canvas". Slice 1 lands the `<canvas>`
element with a 2D context prototype: a browser-oriented app can create a
canvas, call `getContext("2d")` and draw, and the DOM window paints the
recorded display list. Slice 2 lands the multi-line text-editing/IME prototype
(`<textarea>` and `contenteditable`): a host-owned edit model, JS-applied DOM
mutations with `beforeinput`/`input`, GPUI typing/IME through
`EntityInputHandler`, and caret/selection/composition painting. See "Phase 3
slice 2" below for its architecture, the exact supported keys/edits/events and
the recorded omissions.

- **Intrinsic size.** `<canvas>` is a replaced element whose intrinsic content
  size is the bitmap size: the `width`/`height` attributes parsed as
  non-negative integers, defaulting to 300×150 when absent, non-numeric or too
  large for a `u32`. The Taffy leaf reports that size through its measure
  function (`LeafContext::Intrinsic`) and sets `item_is_replaced` so an `auto`
  width resolves to the intrinsic size instead of stretching to the container;
  a flex item takes its intrinsic size like an image. CSS `width`/`height` win
  per axis: a CSS width with an `auto` height keeps the attribute height, and
  there is **no aspect-ratio scaling**. Canvas children are fallback content:
  they are not mapped, laid out, painted or hit tested.
- **The display list.** `web::canvas::CanvasState` holds one `Vec<CanvasOp>`
  per canvas node (owned by `DomHost` beside `ScrollState`) and `paint::build`
  emits `PaintItem::Canvas { rect, clip, bitmap_width, bitmap_height, ops }`
  after the canvas's own background and border, in the normal paint order and
  z-index stacking. `rect` is the canvas CSS content box (transformed and
  scroll-adjusted); `clip` is that content box intersected with the ancestor
  clips, so canvas content never draws outside its box; `bitmap_width`/
  `bitmap_height` are the bitmap dimensions the operations' coordinates are in
  (an addition to the planned item shape: the painter needs the bitmap size to
  compute the bitmap-to-box scale). Paint, `elementFromPoint`/pointer routing
  and `getBoundingClientRect` treat a canvas as a normal box; the bitmap → CSS
  content-box scale is `content-box size / bitmap size`, computed at paint time,
  so a resize or CSS size change rescales the drawing without touching the ops.
  A zero-width or zero-height bitmap paints nothing.
- **Operations.** `CanvasOp` is `FillRect { rect, color }`,
  `StrokeRect { rect, color, line_width }`, `FillPath { ops, color }`,
  `StrokePath { ops, color, line_width }` and
  `FillText { x, y, text, style, color, align, baseline }` with
  `CanvasTextBaseline::{Alphabetic, Top, Middle}` and
  `PathOp::{MoveTo, LineTo, Close}`. All coordinates are in bitmap space: the
  JS context applies its own `translate`/`scale` before sending an operation, so
  the host records absolute coordinates and keeps the user-space transform only
  in JS.
- **`domPaintList` JSON.** A canvas item serialises as
  `{"kind":"canvas","rect":[x,y,w,h],"clip":[...]|null,"bitmap":[w,h],
  "ops":[...]}`; each op carries its `op` tag and fields (`rect`, `path` as
  `["M",x,y]`/`["L",x,y]`/`["Z"]`, `x`/`y`/`text`, `color` as
  `[r,g,b,a]` with 8-bit channels and alpha like the other paint items,
  `lineWidth`, `style`, `align`, `baseline`).
- **`clearRect` rule (display list, no raster).** There is no `Clear`
  operation: `domCanvasOp` applies the rule when recording and
  `CanvasState::clear_rect` drops every earlier op whose geometric bounds lie
  inside the cleared rectangle (with a 0.0001 px tolerance), keeping the
  remaining ops in order. Bounds are the rectangle for `FillRect`, the
  rectangle expanded by half the line width for `StrokeRect`, the bounding box
  of the path points (expanded by half the line width for strokes) for paths,
  and the anchor point `(x, y)` for `FillText` (the display list has no text
  measure at record time). A full-canvas clear therefore drops everything; an
  op that only partially overlaps the cleared rectangle is left untouched, where
  a raster canvas would erase the overlapping part.
- **Context state and validation.** The JS `CanvasRenderingContext2D` keeps
  `fillStyle`/`strokeStyle` (string colours validated by the host's
  `web::Rgba::parse` through `domCanvasColor`), `lineWidth`, `font`,
  `textAlign`, `textBaseline`, `globalAlpha` and a `save()`/`restore()` stack of
  all of them plus the translate/scale transform. Invalid assignments are
  ignored and keep the previous value: a non-colour `fillStyle`, a
  non-positive or non-finite `lineWidth`, a non-finite `globalAlpha`, a `font`
  outside the `[normal|bold] <size>px <family...>` subset, a `textAlign` other
  than `left`/`center`/`right` and a `textBaseline` other than
  `alphabetic`/`top`/`middle`. `globalAlpha` is clamped to `0..1` and baked into
  each recorded colour (the JS context multiplies it into the `rgba()` string it
  sends). `translate`/`scale` compose in canvas order and ignore non-finite
  arguments. Path points are transformed when added, not when painted (canvas
  semantics); `rect(x, y, w, h)` adds a closed subpath; an empty path makes
  `fill()`/`stroke()` a no-op; `fillText` ignores `maxWidth`. `measureText`
  returns `{ width }` from the host text measure (the GPUI measure in a window,
  `FixedWidthMeasure` headless) at the current font size in bitmap-space px —
  neither the context transform nor the bitmap-to-box scale applies.
- **Element surface.** `<canvas>` wrappers stay the shared `Element` class:
  `instanceof HTMLCanvasElement` is not provided. `Element.getContext(contextId)`
  returns the cached 2D context for `"2d"` on a canvas, `null` for any other
  id, and `null` on a non-canvas element (a browser throws `TypeError` there).
  `Element.width`/`height` reflect the `width`/`height` attributes as unsigned
  integers with the 300/150 defaults; setters convert with the documented rule
  (truncate toward zero, negative and non-finite become `0`), write the
  attribute and clear the bitmap through `domCanvasReset`. Setting or removing
  the `width`/`height` attribute on a canvas (including through `setAttribute`)
  clears the recorded ops host-side and marks style/layout dirty, so the
  intrinsic size change is laid out on the next flush. A bitmap resize does not
  reset the JS context's styles/transform (a browser resets the drawing state);
  a detached canvas's ops are dropped when it is disconnected, so reattaching
  it starts empty (a browser keeps the bitmap).
- **Bridge.** `domCanvasOp(canvasHandle, opJson)` validates one operation
  (`TypeError` for an invalid colour/rect/number/path/text/font,
  `NotSupportedError` for an unknown op or a non-canvas element, `SyntaxError`
  for malformed JSON, `NotFoundError` for a stale handle) and records it;
  `domCanvasReset(canvasHandle)` clears one canvas; `domCanvasColor(handle,
  text)` validates a colour and returns its `[r, g, b, a]` channels (8-bit r/g/b,
  float alpha); `domCanvasMeasureText(canvasHandle, text, fontJson)` returns
  `{ width }`. Successful mutating calls bump the dirty generation so DOM
  windows repaint; measure and colour validation are reads.
- **GPUI painting.** `DomView` paints `PaintItem::Canvas` inside the existing
  `ContentMask` clip grouping: it scales bitmap coordinates by
  `(rect.width / bitmap_width, rect.height / bitmap_height)` around
  `rect.origin` and then paints each op — `FillRect` as a quad, `StrokeRect` as
  a quad with border widths, paths as `gpui::Path` through `PathBuilder`
  (`fill` uses the default even-odd rule, `stroke` expands the polyline with
  `PathBuilder::stroke`), and text as one `shape_line` at
  `font_size * scale_y`.

**Phase-3 limitations (canvas slice 1):**

- **Display list, not raster.** Only rectangle fills/strokes, line-only paths
  and single-line text are recorded; `rotate`, arcs, curves (`bezierCurveTo`,
  `quadraticCurveTo`), `drawImage`, gradients/patterns, `createLinearGradient`,
  `strokeText`, `setTransform`/`resetTransform`, `globalCompositeOperation`,
  shadows, clipping paths and hit regions are omitted, not stubbed (GPUI's paint
  layer is axis-aligned — the same reason CSS `transform: rotate()` is
  rejected).
- **`clearRect`** follows the record-time bounds rule above; partially
  overlapping ops are not clipped, and a text op counts as its anchor point.
- **Strokes** draw `StrokeRect` as GPUI borders inside the rect (a browser
  centres the stroke on the path); path strokes use GPUI's stroke outline
  (butt caps, miter joins — no round caps/joins) and a non-uniform bitmap-to-box
  scale uses `min(scale_x, scale_y)` for the stroke width. The context's own
  `scale()` multiplies `lineWidth` by `min(|sx|, |sy|)` as a recorded
  approximation.
- **Text** is whitespace-collapsed to one line (the DOM measure's rule), the
  font size scales by the vertical factor only (no horizontal glyph stretch),
  `font` is the `[normal|bold] <size>px <family...>` subset (no italic, no
  numeric weights other than bold), `textAlign` defaults to `left` (a browser's
  `start`) and `measureText` reports the advance width without the transform.
  `textBaseline: alphabetic` approximates the baseline from the shaped line's
  ascent (GPUI paints the line at `top + (line_height - ascent - descent) / 2 +
  ascent`); `top` and `middle` anchor the line box.
- **Scaling** maps the bitmap onto the CSS content box with no aspect-ratio
  preservation and a zero-sized bitmap paints nothing; the ops stay in bitmap
  space so a resize only rescales the painted box.
- **State.** The JS context keeps its styles and transform across a bitmap
  resize (a browser resets the drawing state), a canvas's display list is
  dropped when it disconnects so a reattached canvas is blank (a browser keeps
  the bitmap), and the `domPaintList` canvas ops are the record of what was
  drawn, not a rasterized result.

### Phase 3 slice 2: text editing and IME prototype

The edit model is pure Rust (`crates/web/src/text_edit.rs`): `TextEditModel`
holds the text (only `\n` line breaks; `\r` is stripped), the selection
(`anchor`/`caret` byte offsets) and the IME composition range (`marked`). It
implements `insert_text`/`insert_line_break`/`delete_backward`/
`delete_forward`/`delete_word_backward`/`delete_selection`/`select_all`/
`set_selection(_utf16)`/`replace_utf16_range`/`replace_and_mark_utf16`/
`unmark`/`set_text` and `move_caret(Left|Right|Up|Down|LineStart|LineEnd|
DocStart|DocEnd|WordLeft|WordRight, extend)`; offsets crossing GPUI or JS are
UTF-16 code units converted with the same snapping rules as the single-line
input model. Up/Down follow **visual** lines (re-wrapped against the editing
element's content width) keeping the x offset when a boundary has it (nearest
boundary wins, ties prefer the earlier one; there is no stored goal column);
Home/End go to the visual line start/end before any `\n`; WordLeft/WordRight
skip to the previous/next word boundary (word chars are alphanumeric or `_`).
`lay_out(width, measure)` takes a whitespace-preserving per-character measure
(the host passes `TextMeasure::measure_preformatted`) and returns visual lines
with byte ranges and x offsets; greedy wrapping breaks after the last space
before an overflow else before the overflowing character. Geometry is derived
from that layout: `caret_rect()`, `selection_rects()` and `marked_rects()` in
text-content coordinates, with the `\n` byte contributing one `cell_width`
cell so a selection that includes a line break is visible.

**Text storage and layout.** A `contenteditable` host's text is its
`textContent`; a `<textarea>`'s live value is stored the same way (one text
node, or none when empty) instead of a separate dirty-value flag, so
`value === defaultValue` always holds and `defaultValue` is an alias of
`value`. Editable elements are `<textarea>` and any element whose nearest
ancestor-or-self carrying a `contenteditable` attribute has `""`, `"true"` or
`"plaintext-only"` (`"false"` is a non-editable island that also covers its
descendants; `"inherit"`/unknown keeps walking). `<input>` and rich
`contenteditable` are out of this prototype. `white-space` gained `pre` and
`pre-wrap`; `TextMeasure::measure_preformatted`, the Taffy text leaf and the
painter preserve spaces and hard newlines for them (drawn with GPUI
`shape_text`, one shaped line per hard break plus wrapping), and the UA
stylesheet gives `<textarea>` browser-like minimal defaults: `display: block`,
`white-space: pre-wrap`, `font-family: monospace` (generic families still map
to the platform UI font in the painter), a 1px solid `#888` border, 2px
padding and a 300×48 content-box default size (author CSS wins per property;
there is no `cols`/`rows` sizing). A `contenteditable` editing host defaults to
`white-space: pre-wrap` at UA-normal weight, so author CSS overrides it.

**Architecture: host model, JS mutation.** `DomHost` owns `editor: Option<
DomEditor { node, model }>`. `DomHost::is_editable(node)` returns the editing
element for a node; focusing an editable element (or a node inside one)
attaches an editor over the DOM text with the caret at the end, and leaving
focus (or detaching/removing the attribute) drops it (refocusing attaches a
fresh caret-at-end model; the prototype keeps no selection across blur). The
existing mousedown focus rule now also focuses the nearest `<textarea>` or
`contenteditable` host (else `tabindex`, else `<body>`). The host mutates the
model, then calls the JS global `__korvid_dom_editor_apply({ handle, text,
inputType, data, selectionStart, selectionEnd })`: JS dispatches a bubbling
cancelable `beforeinput` on the editing element, and unless `preventDefault()`
was called sets the element's text through the wrapper (`textContent`, so
`MutationObserver` records and dirty marking are the normal wrapper path),
dispatches a bubbling `input`, and replies `{ applied, text, selectionStart,
selectionEnd }` read from the DOM afterwards. The host resyncs the model from
that reply (an `input` listener that rewrote the text or selection wins; the
next keystroke edits the rewritten text). A prevented `beforeinput` restores
the pre-edit model (text and selection) and fires no `input`. No `HostState`
borrow is held while JS runs; `process_effects_app` schedules the repaint.
`inputType` values: `insertText`, `insertLineBreak`, `insertCompositionText`,
`deleteContentBackward`, `deleteContentForward`, `deleteWordBackward`,
`insertFromPaste`, `deleteByCut`; `data` is the inserted text or `null`;
`input.isComposing` is `true` for `insertCompositionText`.

**Keys, typing and IME.** After a non-prevented DOM `keydown` targeted at (or
inside) the editing element the host applies the default action: Backspace
(`deleteContentBackward`; Ctrl/Cmd+Backspace `deleteWordBackward`), Delete
(`deleteContentForward`), Enter (`insertLineBreak`, a `\n` on both `<textarea>`
and `contenteditable`; there is no form submission), Left/Right by char (with
Ctrl/Cmd or Alt: word movement), Up/Down by visual line, Home/End to the visual
line start/end (Ctrl/Cmd: document start/end), all with Shift extending the
selection, Ctrl/Cmd+A select all, Ctrl/Cmd+C copy, Ctrl/Cmd+X cut,
Ctrl/Cmd+V paste from the GPUI clipboard. Consumed keys and prevented
keydowns stop GPUI propagation so the key is not delivered twice. Printable
text and IME composition arrive through GPUI's `EntityInputHandler`:
`DomEditorInput` (a cached entity per window created by `domView()`) forwards
`text_for_range`, `selected_text_range`, `marked_text_range`, `unmark_text`,
`set_selected_text_range`, `text_length_utf16`, `accepts_text_input`,
`replace_text_in_range` (typing → `insertText`) and
`replace_and_mark_text_in_range` (composition → `insertCompositionText`, the
marked range tracks the inserted composition text and the final commit is a
`replace_text_in_range` that unmarks) to the host model. `DomView` raises
`window.handle_input` only while an editor is attached, with the editing
element's content box as the input bounds; `bounds_for_range` maps a UTF-16
range to caret/selection rectangles one line high and
`character_index_for_point` maps a window point to a UTF-16 offset through the
layout.

**Painting.** `DomView` prepaint returns the display list plus an
`EditorOverlay` computed from the model layout against the editing element's
content box (laid-out border box plus ancestor scroll offsets; transforms on
or above the editable element are ignored by the overlay — a recorded
prototype limitation): translucent blue selection quads, a 1px underline under
the IME composition range and a static 1px caret (no blink timer), all clipped
to the content box.

**JS API.** `Element.contentEditable` (getter keywords `"true"`/`"false"`/
`"plaintext-only"`/`"inherit"`; setter writes the attribute, `"inherit"`
removes it, unknown values are ignored) and `Element.isContentEditable` (walks
ancestors); `Element.value`/`defaultValue` (getter = `textContent`, setter
replaces the children and, while focused, resets the caret to the end);
`Element.selectionStart`/`selectionEnd`/`selectionDirection` (UTF-16 offsets,
clamped; they report `0`/`0`/`"none"` and ignore assignments while the element
is not the focused editor, and maintain the selection on the host model only
while focused). New bridge functions: `domEditorSelection(node)` (returns
`{ active, start, end, backward, length }`), `domEditorSetSelection(node,
start, end, backward)` (clamped; no-op when not the editing node) and
`domEditorTextChanged(node)` (resyncs the model from the DOM text and moves
the caret to the end after a JS `value`/`defaultValue` write).

**How IME is tested.** GPUI `test-support` cannot drive the platform text
protocol, so `dom_view.rs` drives the cached `DomEditorInput` entity directly
inside a `VisualTestContext` window: `replace_and_mark_text_in_range(Some(0..0),
"にほん", Some(3..3))` asserts the composition text in the DOM, the
`insertCompositionText` `beforeinput`/`input` events (with `isComposing: true`),
the `marked_text_range`/`selected_text_range`/`text_length_utf16` replies,
`replace_text_in_range(Some(0..3), "日本")` commits and unmarks, and
`bounds_for_range`/`character_index_for_point` return the expected geometry.
Typing, keys, clipboard, paste, `beforeinput` cancellation, contenteditable
edits, listener rewrites and repaint are driven through
`simulate_input`/`simulate_keystrokes` and JS state readback.

**Phase-3 limitations (text editing slice 2).** No undo/redo, no rich
`contenteditable` (the model is plain text and every edit replaces the
editing element's children with one text node), no `<input>` editing, no form
submission, no `selectionchange` event or `Selection`/`Range` API, no drag
selection, mouse caret placement inside the editable element (a click focuses
the element; it does not place the caret at the click point), no caret blink
(static caret), no dead keys beyond GPUI's own IME handling, no accessibility,
no caret-into-view scrolling, no `cols`/`rows` textarea sizing and no separate
textarea dirty-value flag (`value === defaultValue`), and the overlay/paint
geometry ignores transforms on the editable element and its ancestors. Direct
script mutations of a focused editable element's DOM text through
`textContent` (not `value`) are not pushed into the host model until the next
focus or `input`-listener resync.

## Phase 4

ADR 030's phase 4 takes real browser-oriented packages from `check` through a
headless run, one probe-driven slice at a time. Batch 1 is the small DOM/window
slice the [`dom-probe.md`](dom-probe.md) probe observed first for
`@xterm/xterm`; batch 2 adds `matchMedia`/`MediaQueryList`. Selection/Range,
`IntersectionObserver`, CSS features and the module model stay later slices.

- **Build-time-safe `navigator`.** `navigator.userAgent`,
  `navigator.platform`, `navigator.language` (`"en-US"`), `navigator.languages`
  (`["en-US"]`) and `navigator.maxTouchPoints` (`0`) are plain data, not
  bridge-calling getters, so a module that reads them at top level compiles
  during host-free build-time evaluation (ADR 017). The version and platform
  constants are injected into the prelude source once by
  `korvid::prelude_source()` (used by both the runtime host and the CLI compile
  path): `userAgent` is `"Korvid/<version>"` from the workspace crate version
  (`korvid::prelude_source::HOST_VERSION`), and `platform` is the compile-target
  OS constant `Win32`/`MacIntel`/`Linux x86_64` (matching the runtime
  `processPlatform()` mapping). A compiled snapshot is evaluated by the CLI at
  build time, so a cross-target build (CLI on one OS, runner for another)
  carries the build host's platform string; the payload itself stays
  target-independent. `navigator.clipboard` is unchanged (its methods call the
  host lazily). `process.platform`, `process.arch`, `process.version` and
  `process.versions.korvid` are static data from the same injected constants
  (`PROCESS_PLATFORM`/`PROCESS_ARCH`, Node's names); `process.versions` is a
  cached object that adds `napi` when the bridge is installed. The other
  `process` getters (`pid`/`ppid`, `cwd`, …) remain runtime-only bridge calls.
- **`window` as a view of the realm's globals.** `DomWindow` keeps its own
  members (`document`, `innerWidth`/`innerHeight`, `getComputedStyle`,
  `addEventListener`/`removeEventListener`/`dispatchEvent`) and adds getters
  resolving `globalThis[name]` on read for `requestAnimationFrame`,
  `cancelAnimationFrame`, `setTimeout`, `clearTimeout`, `setInterval`,
  `clearInterval`, `queueMicrotask`, `matchMedia`, `navigator`, `performance`,
  `crypto`, `ResizeObserver`, `MutationObserver`, `Node`, `Element`,
  `HTMLElement`, `Text`, `Comment`, `Document`, `DocumentFragment`,
  `DOMException`, `DOMRect`, `NodeList`, `HTMLCollection`, `Event`,
  `CustomEvent` and `EventTarget`. Reading on demand keeps a late-installed
  global and hot reload working. A name the realm does not provide stays
  `undefined` (`DOMRect`, and the deliberately non-delegated
  `IntersectionObserver`, `getSelection`, `localStorage`, `sessionStorage`,
  `open`, `postMessage`, `location`, `screen`, `history`, `visualViewport`);
  nothing is stubbed. `window.window`/`self`/`parent`/`top`/`frames` return
  the window itself and `devicePixelRatio` is `1` (the layer's viewport is
  1:1 CSS px).
- **`Node.ownerDocument`.** Every node wrapper except the document itself
  reports the realm's `Document` wrapper (`el.ownerDocument === document`);
  `document.ownerDocument` is `null`. There is one document per realm, so a
  detached node still reports it.
- **`DocumentFragment` as a host node kind.** `web::Dom` gained
  `NodeKind::DocumentFragment` and `document.createDocumentFragment()`/
  `DocumentFragment` (nodeType 11, nodeName `#document-fragment`). A fragment
  accepts elements, text and comments (never a document) and is never a child
  of another node: `appendChild`/`insertBefore`/`replaceChild` with a fragment
  insert its children in order at that position (before the reference, or at
  the replaced child's slot) and leave the fragment empty; appending or
  inserting a fragment into itself or one of its own descendants is a
  `HierarchyRequestError`; document child rules apply to the expanded children
  (a fragment holding text cannot be inserted into the document; two fragment
  elements conflict). `textContent` reads and replaces a fragment's children
  like an element; `querySelector`/`querySelectorAll`/`getElementById` walk the
  fragment's subtree (`domFindByIdIn`). Fragments never appear in the connected
  tree, so layout and paint skip the kind by invariant (no layout or paint
  behaviour was added). A fragment's `parentNode` is always `null` and
  `isConnected` always `false`; its children report the fragment as
  `parentNode` until moved and become connected when inserted into a connected
  parent. **MutationObserver rule:** inserting a fragment records one
  `childList` record on the receiving parent whose `addedNodes` are the
  fragment's children in order at the mutation (an empty fragment records one
  record with empty `addedNodes`; the fragment itself is never in `addedNodes`
  and no removal record is recorded on the fragment); mutations inside a
  detached observed fragment record normally, including `subtree: true`.
- **`createElementNS`/`namespaceURI`.** `document.createElementNS(namespace,
  qualifiedName)` validates the arguments (`namespace` a string or
  `null`/`undefined`, `qualifiedName` a string; otherwise `TypeError`) and
  creates the element with the namespace recorded in the host node;
  `Element.namespaceURI` reports it. `document.createElement` elements report
  `"http://www.w3.org/1999/xhtml"` and `createElementNS(null, ...)` reports
  `null`. Tag names are ASCII-lowercased in every namespace (the existing HTML
  rule): SVG/MathML elements are plain boxes and there is no SVG renderer.
- **`createEvent` subset.** `document.createEvent("Event")` returns a prelude
  `Event` and `"CustomEvent"` a prelude `CustomEvent` (which gained the legacy
  `initCustomEvent`), both with type `""` until initialized with
  `initEvent`/`initCustomEvent`; they work with `dispatchEvent` and listeners.
  Any other interface name (e.g. `"MouseEvent"`) throws `DOMException` with
  name `NotSupportedError` rather than approximating the subclass.
- **Document state and focus.** `readyState` is `"complete"` (the document is
  evaluated after load in this layer), `visibilityState` `"visible"`, `hidden`
  `false` and `currentScript` `null`; these are constants, not host state.
  `document.hasFocus()` is host-backed: true when at least one GPUI window that
  has rendered this document's `domView()` root is the app's active window
  (`WindowSlot::info.is_active`, refreshed by `sync_app_state`), read through
  `domHasFocus`. A headless host registers no DOM window, so `hasFocus()` is
  `false` there; a GPUI `test-support` window is not active until
  `activate_window()` and then reports true (covered in `dom_view.rs`).
  `window` has no `hasFocus` member.
- **`window.matchMedia(query)` and `MediaQueryList`.** Importing the module
  installs `globalThis.matchMedia`; `window.matchMedia` resolves it through the
  delegate getters, so both are the same function. `matchMedia` returns a
  `MediaQueryList` (a value type, not a global constructor) whose `media`
  echoes `String(query)` and whose `matches` is the query evaluated against the
  host viewport (`domViewport`; `devicePixelRatio` is 1, so the device
  resolution is 1 dppx). A missing argument, or an input `String()` cannot
  convert, throws `TypeError`. **Supported query subset:** a comma-separated
  list of queries (true when any matches); an optional `not` (negates the
  query) or `only` prefix and a media type (`all` and `screen` match; `print`
  and unknown types do not); parenthesised `<feature>: <value>` conditions
  joined by `and`: `width`/`min-width`/`max-width` and `height`/`min-height`/
  `max-height` (px lengths, or unitless `0`), `orientation` (`portrait` =
  height >= width, `landscape` = width > height), `resolution`/
  `min-resolution`/`max-resolution` (`dppx`/`x`, `dpi` = 96 per dppx, `dpcm`),
  the legacy `-webkit-device-pixel-ratio`/`-webkit-min-`/`-webkit-max-`
  number form and `prefers-color-scheme` (`light` matches, `dark` does not). An
  unknown feature, a malformed condition or an unparsable query evaluates to
  no match rather than throwing; boolean features such as `(color)`, range
  syntax (`(width < 600px)`) and `@media` in the CSS cascade are not
  implemented (no layout reacts to a media query). **Events:** a list is an
  `EventTarget` (the prelude's) whose `change` event is the prelude's `Event`
  type `"change"` (neither bubbling nor cancelable) carrying `matches` and
  `media`; `onchange` registers a `change` listener in the same listener list,
  and `addListener`/`removeListener` are aliases for
  `addEventListener`/`removeEventListener("change", ...)` that ignore a
  `null`/`undefined` listener. `change` fires only when `matches` flips.
  **Delivery:** headless `setViewport` re-evaluates synchronously right after
  `domSetViewport`; a GPUI window is notified from prepaint
  (`Shared::dom_prepaint` → `__korvid_dom_sync_media_queries`) after the bounds
  were fed into the viewport, and `process_effects_app` then schedules the next
  frame for a listener that mutated the DOM. The first `matchMedia` call raises
  `domMediaQueryWatch`, which stamps the host viewport
  (`DomHost::media_query_viewport`); prepaint calls into JS only while that
  stamp differs from the window viewport, so a window that never uses
  `matchMedia` makes no extra JS call. Lists are retained for the realm's
  lifetime (there is no remove/dispose API on a `MediaQueryList`); realm
  teardown releases them. Covered headless in `crates/korvid/tests/dom.rs` and
  over GPUI `test-support` in `dom_view.rs`
  (`dom_window_resize_flips_match_media_lists_and_delivers_change`).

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

- No text editing/IME/`contenteditable` in phase 1, no 2D canvas, no
  transforms or stacking contexts beyond document order (phase 2 slice 3 adds
  axis-aligned transforms and a simplified `z-index` stacking order, phase 3
  slice 1 adds the `<canvas>` 2D context prototype, phase 3 slice 2 adds the
  multi-line text-editing/IME prototype), no `innerHTML` parser
  (the HTML parser is its own slice; DOM construction is programmatic in
  phase 1).
- No observers, scroll state or wheel events in phase 1; no CSS custom
  properties (phase 2), no `box-shadow`/`outline`/animations.
- No JS GC hook for detached nodes and no wrapper finalizers; the realm
  teardown releases the whole `Dom`.
- No runtime module loading and no browser services; the target package is
  bundled at build time as any other Korvid app.
