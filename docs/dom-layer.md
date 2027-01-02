# DOM/CSS compatibility layer: phase 1 implementation plan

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
  paint display list (fills, borders, text, overflow clips, visibility).
- Tasks 2 and 3 are next.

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
      `white-space`, `visibility`.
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
  - `PaintList`/`PaintItem` produced from a flushed layout in DOM order:
    `Fill { rect, color, radius }`, `Border { rect, color, widths, radius }`,
    `Text { rect, text, style, color }`, each with the accumulated `clip:
    Option<Rect>` from `overflow: hidden|scroll|auto` ancestors. Later phases
    add stacking contexts, transforms and canvas items.

## `crates/korvid` bridge and JS surface

- A `Dom` + `StyleEngine` + `LayoutEngine` + paint list live in `HostState`
  behind `Option<DomHost>` (created when `"korvid/dom"` is imported).
- Bridge functions (prefixed `dom`): `domCreateElement`, `domCreateText`,
  `domCreateComment`, `domAppendChild`, `domInsertBefore`, `domRemoveChild`,
  `domSetAttribute`, `domRemoveAttribute`, `domSetText`, `domGetText`,
  `domAddStyleSheet`/`domAddRule` (or `domParseStylesheet`), `domFlushLayout`,
  `domBounds`, `domComputedStyle`, `domPaintList` (the last is for headless
  assertions; the GPUI element reads the host tree directly).
- **Batching:** JS wrappers enqueue mutation ops per JS turn; the host applies
  the batch before any layout read (`domFlushLayout`/`domBounds`/
  `domComputedStyle`), before paint, and at the end of the turn. Reads force a
  coherent flush first, so `getBoundingClientRect` never returns last frame's
  bounds.
- **JS wrappers** (`crates/korvid/src/dom_module.js`): `Node`/`Element`/`Text`/
  `Comment`/`Document` with stable host ids, `nodeType`/`nodeName`/`tagName`,
  `parentNode`/`parentElement`, `children`/`childNodes`, `firstChild`/
  `lastChild`/`nextSibling`/`previousSibling`, `appendChild`/`insertBefore`/
  `removeChild`/`remove`/`replaceChild`, `textContent`, `id`/`className`/
  `classList`, `getAttribute`/`setAttribute`/`removeAttribute`/`hasAttribute`,
  `style` (a proxy over `setProperty`/`getPropertyValue`/`removeProperty` and
  camelCase accessors), `document.createElement`/`createTextNode`/
  `createComment`/`getElementById`/`querySelector`/`querySelectorAll`/
  `documentElement`/`body`/`head`/`title`, `getBoundingClientRect`,
  `offsetWidth`/`offsetHeight`/`offsetLeft`/`offsetTop`, `clientWidth`/
  `clientHeight`, `getComputedStyle().getPropertyValue`, `window.document`,
  `window.innerWidth`/`innerHeight`, `window.addEventListener('resize')`, and
  `Node.prototype.addEventListener`/`removeEventListener`/`dispatchEvent` with
  capture/target/bubble order.
- Events and observers (`ResizeObserver`/`MutationObserver`, pointer/key/focus
  routing) follow in phase 1.3/2; a surface that is not implemented throws a
  named `korvid: "... is not supported by the DOM layer yet"` error rather
  than silently doing nothing.

## Task order

1. `crates/web`: `dom`, `css`/`style`, `layout`, `paint` with unit tests
   (tree rules, selectors/cascade/specificity/inheritance, UA defaults,
   layout bounds for a small workbench-like tree, dirty-pass counting,
   display-list shapes). Add the crate to the workspace and CI's test set.
2. `crates/korvid`: `DomHost` in `HostState`, bridge functions, batching,
   JS wrappers, `"korvid/dom"` registration, a deterministic headless text
   measure and headless tests (`korvid::Headless`): create a tree, mutate it,
   read bounds/computed style synchronously, assert one layout pass per dirty
   read, and assert a second identical read is free.
3. GPUI: `DomView`-style element painting a `PaintList` (backgrounds, borders,
   text via `Window::text_system()`/`App::text_system()`), text measure backed
   by GPUI, window resize feeding the viewport, event routing from pointer/key
   input to DOM dispatch, and `test-support` integration tests.

## What phase 1 deliberately does not do

- No text editing/IME/`contenteditable`, no 2D canvas, no transforms or
  stacking contexts beyond document order, no `innerHTML` parser (the HTML
  parser is its own slice; DOM construction is programmatic in phase 1).
- No observers or pointer/key event routing until task 3, no CSS custom
  properties (phase 2), no `box-shadow`/`outline`/animations.
- No JS GC hook for detached nodes and no wrapper finalizers; the realm
  teardown releases the whole `Dom`.
- No runtime module loading and no browser services; the target package is
  bundled at build time as any other Korvid app.
