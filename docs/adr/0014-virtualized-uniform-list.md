# ADR 014 — Virtualized lists with `uniformList`

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, ADR 004 (state model), `types/korvid.d.ts`

## Context

GPUI's `uniform_list(id, count, f)` lays out uniform-height rows and calls `f`
only for the visible range (and for the measured item). Korvid renders one
descriptor tree before GPUI lays it out, so items rendered lazily need the JS
prelude to stay alive between the root render and layout, keeping item
components' hooks and entity dependencies across frames.

## Decision

- **`uniformList()` is an interactive element** with `count(n)` and
  `renderItem((index, ctx) => Child)`; its descriptor is
  `{ type: "uniformList", props: { count, renderItem: handlerId } }`, where the
  handler id uses the same callback table as canvas paint. `uniformList` is a
  leaf in the descriptor.
- **The converter builds GPUI's `uniform_list`** with the descriptor id and
  applies the style through `Styled`; events, state styles, focus, groups and
  accessibility work through the normal stateful decoration.
- **The JS prelude renders items on demand** through
  `__korvid_render_item(windowId, handlerId, start, end)`: Rust calls it from
  the `uniform_list` closure with the visible range, converts the returned
  descriptors and returns them as `AnyElement`s. `renderItem` runs outside a
  component render, so it cannot call hooks directly; components it returns
  own hooks under the item path (`<list path>.i<index>...`).
- **Item frames and handlers live for the layout pass**: the root render opens
  a round; the first item render prunes frames the previous layout did not
  render (scrolled-out items); item frames commit their entity dependencies
  after each item range; item renders queue effects that Rust flushes after the
  range and applies on the next frame. `useEffect` is deduplicated per slot
  within a round because GPUI renders the measured item several times per
  frame.
- **Errors are per item**: a throwing `renderItem` or an invalid item
  descriptor renders an error element and logs `korvid: render error: ...`
  instead of panicking.

## Consequences

- Lists of thousands of rows render only the visible window; item state
  survives parent re-renders while the item is in range and unmounts after it
  scrolls out.
- Items are identified by index (GPUI's uniform list is index-based), so apps
  key item data by `index`.
- Programmatic scrolling (`UniformListScrollHandle::scroll_to_item`) and list
  decorations are not exposed yet.
- Headless JS tests see the list descriptor and can render row components
  directly; materializing virtualized items in a JS test tree needs a
  dedicated helper (follow-up).

## Alternatives considered

| Alternative | Why not |
|---|---|
| Render all items into the descriptor tree and let GPUI drop overflow | Defeats virtualization and recreates every row's JS state |
| A JS-side windowing component that guesses the viewport | Duplicates GPUI's layout and scroll state and breaks on style changes |
| Expose GPUI's `List` (variable-height) as well | Different API and measurement model; uniform rows cover the large-list case first |
| Let `renderItem` call hooks directly | It runs during layout, outside any component frame; hooks belong to components |

## Amendment log

- 2026-12-29: Programmatic scrolling is exposed as
  `window.scrollListToItem(elementId, index, options?)`. The converter keeps
  one GPUI `UniformListScrollHandle` per window and list element id, attaches
  it with `track_scroll`, and carries handles across development realm swaps
  like input/focus state. Options mirror the handle's methods: `strategy`
  (`"top" | "center" | "bottom" | "nearest"`, default `"nearest"`), `offset`
  (item margin) and `strict` (apply even when visible). Headless runs keep the
  request as a no-op.
- 2026-12-29: `uniformList().decorate(render)` exposes GPUI's
  `UniformListDecoration`: the renderer receives `ListDecorationInfo`
  (`visibleStart`/`visibleEnd`, content-space `bounds`, `scrollOffset`,
  `itemHeight`, `itemCount`) and returns an element laid out over the visible
  list bounds and painted after items. `korvid test` views gain
  `materializeList(id, start?, end?)`, which runs the real `renderItem`
  callback for a range and returns `TestNode`s (dispatchable, with item hook
  state kept between materializations).
