# Bindings design

Name: **Korvid** (`korvid` crate, `"korvid"` JS module, CLI binary
`korvid`). The public JS contract lives in [`types/korvid.d.ts`](../types/korvid.d.ts)
and is the source of truth for names, shapes and units. The project name is
intentionally decoupled from Slag ([ADR 0001](adr/0001-name-korvid.md)).

## Goals

- Expose GPUI's element/styling/event/window model to JavaScript with the same
  mental model: builders that read like Tailwind, a window that owns a root
  component, explicit shared state, and re-render on notification.
- Run on the pinned Slag embedding surface
  (`slag = { git = "https://github.com/sdgoij/slag", rev = "d618111ba27207b6e538db4c90edb4dc43a3788f" }`)
  and GPUI `0.3` through the per-target backend crates ([ADR 010](adr/0010-direct-gpui-platform-backends.md)).
- Keep the JS layer thin and portable: components, hooks and state live in a
  JS prelude; Rust converts a plain element description into GPUI elements.
- Make the slow path (basic mode, no Rust toolchain) and the advanced path
  (full mode, custom Rust host) run the *same* runtime code. The only
  difference is where the runner binary came from.

Non-goals for v1: full Node/npm module compatibility, child processes, full CSS
(grid, transitions, media queries), a stock widget library, and a sandbox.
A first-class text input needs GPUI's `EntityInputHandler` and IME wiring; it
is planned as a separate widget layer rather than smuggled into the primitive
binding (see Roadmap).

## Layers

```mermaid
graph TD
    A["User JS modules (snapshot / disk)"] --> B["JS prelude: builders, hooks, h(), Entity"]
    B --> C["JS object element description"]
    C --> D["Rust host: convert to GPUI elements"]
    D --> E["GPUI Render / Window / App"]
    E --> F["Native events, timers, tasks"]
    F --> G["Host -> JS dispatch and job pump"]
    G --> B
```

### 1. Rust host (`korvid` crate)

Owns one `slag::Context` per app and a GPUI `Application`. It:

- installs native functions on a hidden `globalThis.__korvid` object;
- registers the JS prelude as the built-in `"korvid"` ES module
  (`Context::add_module_source("korvid", include_str!(...), ModuleSourceKind::Js)`),
  the `"korvid/react"` adapter, `"korvid/kit"` theme and component module,
  the opt-in `"korvid/dom"` DOM/CSS compatibility layer (ADR 030) and
  `"korvid/test"`
  modules, and the built-in
  `node:` modules (`node:assert`, `node:async_hooks`, `node:buffer`,
  `node:child_process`,
  `node:crypto`, `node:dgram`, `node:diagnostics_channel`, `node:dns`,
  `node:events`,
  `node:fs`, `node:fs/promises`, `node:http`, `node:https`, `node:module`,
  `node:net`, `node:os`, `node:path`, `node:perf_hooks`, `node:process`,
  `node:querystring`, `node:readline`, `node:readline/promises`,
  `node:stream`, `node:string_decoder`, `node:timers`,
  `node:tls`, `node:tty`, `node:url`, `node:util`, `node:v8`, `node:vm`,
  `node:worker_threads`, `node:zlib`) as
  ordinary JS modules resolvable only by the explicit built-in specifier;
  `node:os` exposes host facts from `sysinfo` plus `osHomedir`/`osTmpdir`/
  `osUserInfo`/`osConstants` (`networkInterfaces()` currently returns `{}` and
  `constants` carries `signals` only); `node:timers` wraps Slag timers as
  Node-style `Timeout`/`Immediate` objects with `ref`/`unref`/`refresh`/
  `destroy`, argument pass-through and `setImmediate`; `node:perf_hooks`
  exposes `performance` with `mark`/`measure`/entry accessors and a minimal
  `PerformanceObserver`; `node:tty` exposes `isatty` (host check on fd 0/1/2)
  and `ReadStream`/`WriteStream` wrappers, and `process.stdout`/
  `stderr`/`stdin.isTTY` query the same host check lazily; `node:module`
  exposes `builtinModules`/`isBuiltin` and a `createRequire` that loads JSON
  files synchronously (requiring JavaScript or a built-in throws
  `ERR_KORVID_SYNC_REQUIRE`); `node:dns` resolves hostnames through the host
  system resolver (`dnsLookup`/`dnsGetServers` bridge functions, gated by the
  net capability; `resolve4`/`resolve6` filter those results and other record
  types report `ERR_KORVID_UNSUPPORTED_DNS_RRTYPE`); `node:vm` runs scripts over
  the engine's global `eval`/`Function` with sandbox objects as the scope (not
  separate realms; `timeout` reports `ERR_KORVID_UNSUPPORTED_VM_OPTION`);
  `node:string_decoder` decodes UTF-8, UTF-16LE and base64 incrementally (the
  incomplete tail is carried across writes and flushed by `end()`);
  `node:diagnostics_channel` provides named `Channel` pub/sub plus a
  `tracingChannel` that publishes `start`/`end`/`error` around sync, promise
  and callback calls; `node:async_hooks` provides `AsyncLocalStorage`
  (`run`/`enterWith`/`exit`/`getStore`/`bind`/`snapshot`/`disable`),
  `AsyncResource`, `executionAsyncId` and `triggerAsyncId` over host-captured
  async-context ids (`createHook` throws an unsupported error), where Slag
  records the current context when a job (promise, timer, microtask) is
  scheduled and restores it while the job runs, and the socket/server,
  child-process and worker-thread event dispatch in the built-in modules runs
  each event in the owning object's creation context; `node:dgram`
  provides UDP `createSocket`/`Socket` over the `dgramCreate`/`dgramBind`/
  `dgramConnect`/`dgramSend`/`dgramClose` bridge functions with one worker
  thread per socket, bind and send gated by `net_listen`/`net` (multicast and
  socket options report `ERR_KORVID_UNSUPPORTED_DGRAM`); `node:fs`/
  `node:fs/promises` use a host bridge (`fsWriteFile`/`fsMkdir`/`fsRemove`/
  `fsRename`/`fsCopyFile`/`fsRealpath`/`fsStat`/`fsChmod`/`fsSymlink`/
  `fsReadlink`/`fsLink`) for binary writes, append, recursive mkdir, rm,
  rename, copy, realpath, symlink/link, chmod and stat/lstat metadata with
  Node-style `code` errors, confined by the `fs` capability (including
  `Rooted` escapes reporting `EACCES`); `readFileSync`/`readdirSync` still use
  the Slag `fs` global; `fs.watch` (`fsWatchStart`/`fsWatchClose` bridge
  functions) runs a polling `notify` watcher per watch and delivers
  `change` (`change`/`rename` event type and relative filename) events, while
  open file handles (`openSync`/`readSync`/`writeSync`/`fstatSync`/
  `ftruncateSync`/`closeSync`, `fs.promises.open` → `FileHandle`, and
  `createReadStream`/`createWriteStream`) run over `fsOpen`/`fsReadFd`/
  `fsWriteFd`/`fsCloseFd`/`fsStatFd`/`fsFtruncate` bridge functions;
  `node:v8` provides `serialize`/`deserialize` over the runtime's
  structured-clone encoding (UTF-8 JSON in a Buffer, not V8's binary format)
  and `getHeapStatistics` from the `v8HeapStatistics` bridge (space/code
  statistics and `cachedDataVersionTag` are minimal);
  `node:readline`/`node:readline/promises` split input stream lines (including
  split `\r\n`), answer `question` callbacks/promises (with abort signals),
  expose an async line iterator and cursor-helpers, but do not implement
  terminal raw-mode editing, keypress handling or completion;
  `node:http`/`node:https` run an HTTP/1.1 client (streaming request bodies
  with chunked framing unless `Content-Length` is set, streaming
  `IncomingMessage` responses, `upgrade` with head bytes) and server
  (`createServer`, request parsing with chunked/`Content-Length` request
  `ServerResponse`, `upgrade`, and `connect` for proxy `CONNECT` tunnels) over
  the `node:net`/`node:tls` socket stack, with an `http.Agent` keep-alive pool
  (off by default; `agent: false` opens a fresh socket per request) that
  follows Node's agent contract — `Agent` extends `EventEmitter` and exposes
  `addRequest`/`createSocket`/`createConnection`/`getName` plus the
  `sockets`/`totalSocketCount`/`maxTotalSockets` fields, and `ClientRequest`
  has `onSocket`, the `socket` event, `_header`/`_implicitHeader()` and
  `outputData` — so user-space agents (`http-proxy-agent`,
  `https-proxy-agent`) work; `http.get(url, options, callback)` accepts the
  three-argument form, and a read-only socket is not written to when the
  request is flushed. There is no built-in proxy or cookie jar: userspace
  agents and cookie jars (`tough-cookie`) run as packages. `node:net`
  `Socket` exposes `connecting` and writable `readable`/`writable` flags, and
  the stream `Readable` emits paused-mode `readable` events; `node:tls`
  clients verify against the bundled roots by default, a custom PEM `ca`, or
  `ca: "system"` / `tls.getCACertificates("system")` from the platform trust
  store (`tlsSystemRoots` bridge function), decode PKCS#12 `pfx`/`passphrase`
  identities in the host for both clients and HTTPS servers, and support
  `tls.connect({ socket })` to upgrade an established socket in place through
  the `netStartTls` bridge function (the CONNECT-tunnel path);
  `node:events`'s default export is the `EventEmitter` class with
  `EventEmitter`/`once` statics, matching `require("events")`;
- implements `HostHooks` for the snapshot's module resolution (relative paths,
  dynamic imports, `"korvid"` built-in), sets `import.meta.url` (the specifier
  for built-ins, a `file://` URL for app modules) and routes console output
  through `HostCallbacks`;
- creates one GPUI entity per window whose `Render` implementation asks JS for
  the current element tree and converts it;
- bridges GPUI callbacks/tasks to JS (callbacks via a handler table, promises
  via `Context::promise_capability` + `promise_settle`);
- pumps the Slag job queue so promises and timers keep working while GPUI's
  loop is idle/running;
- offers a display-free mode (`korvid::Headless`) that drives the same host
  bridge and prelude without GPUI windows for tests and smoke checks.

### 2. JS prelude (`"korvid"` module)

A single ES module bundled into the runner. It contains the builder classes
(`div()`, `hFlex()`, `vFlex()`, `text()`, `img()`, `svg()`, `canvas()`), the
`h()` component factory, hooks, contexts, `Entity`, unit/colour helpers, and
the `main(app)` bootstrap. Builders only collect plain data; they are cheap and
easy to unit-test without a window.

`"korvid"` is available to every module in the app. The host may also expose
`globalThis.korvid` as an alias for classic scripts, but imports are the
documented form.

The prelude also installs web-standard basics on `globalThis` when absent
(`TextEncoder`/`TextDecoder`, `atob`/`btoa`, `performance`, `crypto` with
`getRandomValues`/`randomUUID`/`subtle` (SHA-1/256/384/512 `digest` and HMAC
`generateKey`/`importKey`/`exportKey`/`sign`/`verify`) and `CryptoKey`,
`URL`/`URLSearchParams`, `structuredClone`,
`EventTarget`/`Event`/`CustomEvent`,
`AbortController`/`AbortSignal`, `requestAnimationFrame`/`cancelAnimationFrame`,
`navigator` with a clipboard, `MessageEvent`/`CloseEvent`, a `WebSocket`
client over `node:http`'s `upgrade` socket and `node:net` sockets, and an
`EventSource` (`text/event-stream`) client over `node:http`/`node:https`,
gated by the `net` capability) and a `process` object backed by the bridge
(`argv`, `env`, `cwd`, `platform`, `arch`, `version`, `versions`, `pid`,
`nextTick`). Installation is pure JS and never calls a host operation; the
prelude statically imports `node:http`/`node:https`, so the runner and the
compiled-snapshot builder register the built-in node modules before the
prelude is linked.

A window's component may carry a `__korvidWindowRenderer` hook (used by
`"korvid/react"`). The prelude delegates that window's `__korvid_render`,
`__korvid_flush_effects` and `__korvid_window_gone` to the renderer's
`render`/`flush`/`dispose` methods, exposes `__korvid_notify_window` for its
commit notifications, and exposes `__korvid_register_handler(fn, itemPath?)` so
the adapter can register event handlers (and, with `itemPath`, list item
renderers) in the same per-window table (and under the same per-render pruning)
as the prelude's own builders.

### 3. Entry contract

The runner evaluates the entry module and calls its default export with the
`App` context once inside GPUI's launch callback ([ADR 0002](adr/0002-entry-contract.md)).
The export must be a function; a missing or non-function default export is an
entry error. The function may be `async`; a returned promise's rejection is
reported through `console.error`.

```js
// src/main.js
import { div, useState } from "korvid";

function Counter() {
  const [n, setN] = useState(0);
  return div()
    .flex().flexCol().gap(8).p(16)
    .child(`Count: ${n}`)
    .child(div().id("inc").cursorPointer().child("+").onClick(() => setN((x) => x + 1)));
}

export default async function main(app) {
  await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
}
```

GPUI 0.3's `App::open_window` returns a `Task`, so `app.openWindow` returns a
`Promise<Window>`; the promise resolves after GPUI has created the window and
the component renders ([ADR 0003](adr/0003-async-open-window.md)). Apps that
don't need the handle may still ignore it, but they should attach a rejection
handler (unhandled rejections are reported through `console.error` by the host).

## Rendering pipeline

### Element description

The JS prelude lowers builders/components into a small plain tree, roughly:

```js
{
  type: "div" | "text" | "img" | "svg" | "canvas" | "input" | "uniformList",
  key: "row-3",            // sibling identity, null when unkeyed
  id: "inc",               // explicit-ish element id (or derived path)
  style: { display: "flex", flex_direction: "column", gap: ..., bg: ... },
  states: { hover: {...}, active: {...}, focus: {...}, focusVisible: {...}, groupHover: {...} },
  focusable: { tabIndex: 2 }, // omitted when not focusable; tabIndex is null when unset
  group: "card",
  accessibility: { role: "button", label: "Save", ... }, // omitted when no a11y props
  a11yActions: { expand: 15, increment: 16 }, // accessibility action handlers, omitted when empty
  children: [ ... ],
  events: { click: 12, mouseDown: 13, keyDown: 14, ... }, // callback table ids
  props: { src: "assets/logo.png", ... }
}
```

Styling keys mirror GPUI style fields and are validated when converted. Units
are encoded as numbers/tags and decoded back into `Length`, `Pixels`, `Hsla`,
etc. The d.ts is the only place users see types; the internal wire shape can
change freely.

`props` carries element-specific data and is validated by the converter:
`img` takes exactly one of `{ src }`, `{ externalPath }` or `{ data, mimeType? }`
plus `objectFit?`, `svg` takes exactly one of `{ path }`,
`{ externalPath }` or `{ data }` (base64-encoded SVG bytes), `canvas`
takes `{ paint: handlerId }` where the id is registered in the same handler
table as event callbacks, and `input` takes `{ value?, defaultValue?,
placeholder?, disabled? }` (see Text input below), and `uniformList` takes
`{ count, renderItem }` where `renderItem` is a callback-table id (see
Virtualization below). `img`, `svg`, `canvas`, `input` and `uniformList` are
leaf elements: children on them are a render error.

### Conversion to GPUI

Inside `Render for JsView`:

1. Call the prelude's `__korvid_render(windowId)`. The prelude resolves
   components top-down (each component runs with its own hook frame), flattens
   children and returns the tree above.
2. Walk the tree and build GPUI elements:
   - `div` → `gpui::div()`, apply the style refinement, append children as
     `AnyElement`s;
   - `text`/string children → GPUI text styled by the parent's text style
     (strings and numbers become text, matching GPUI's `IntoElement` for
     strings);
   - `img` → `gpui::img(...)` with `.object_fit(...)` when `objectFit` is set;
     `src` must name an asset in the snapshot, `externalPath` loads a path on
     disk, and `data` decodes base64 bytes into a GPUI `Image` using `mimeType`
     or a magic-byte sniff;
   - `svg` → `gpui::svg()` with `.path(asset)`, `.external_path(path)` or
     `.data(bytes)`; `path` must exist in the snapshot, `data` is decoded from
     base64 in the descriptor, and SVGs default to a black text colour because
     GPUI paints SVG masks with `style.text.color`;
   - `canvas` → `gpui::canvas(prepaint, paint)`; the paint pass calls back into
     JS for operations and applies them with `Window::paint_quad` and
     `Window::paint_path`. Canvas is paint-only, so events, state styles,
     focus, hover groups and scroll/occlude styles on a canvas are render
     errors; wrap the canvas in a `div()` for interactivity.
   - `input` → a stateful `div` carrying the descriptor style and
     interactivity around a custom text element; the converter keeps one
     `Entity<TextInputState>` per window and element id (see Text input).
   - `uniformList` → GPUI's `uniform_list` with the descriptor id and style;
     its render closure calls back into JS for the visible range (see
     Virtualization below).
   - event listener closures capture a callback id and a shared
     `Rc<RefCell<Dispatcher>>`; when GPUI invokes them, the dispatcher enters JS
     with the serialized event and the active `App`/`Window` handles, then
     drains Slag jobs.
3. Apply state styles with GPUI's `hover/active/focus/focus_visible/group(hover)`
   style refinements and the accessibility properties (role, label, ARIA
   state). Stateful elements get `.id(...)` automatically when an explicit id
   is absent; the id is derived from the tree path plus the child `key`, so
   GPUI's retained state (hover, focus, scroll, inspector) survives re-renders
   and follows keyed rows across reorders.
4. Return the root as an `AnyElement`.

Explicit `id()` wins over the derived id. Duplicate explicit ids in the same
parent subtree are a render error (reported with both element paths) rather
than silently corrupting GPUI state.

### Events and focus

- `EventContext.app` / `EventContext.window` are JS handles backed by GPUI's
  `AnyWindowHandle` and the currently entered `&mut App`. They stay valid after
  the callback returns, but methods that need live context run on the UI thread
  while JS is executing (which is whenever the host dispatches an event/job).
- Element focus: `.focusable()` creates a per-element `FocusHandle`, tracks it
  on the element and registers it under the element id for the window.
  `window.focus("inc")` looks up that handle and calls `Window::focus`.
  `.onKeyDown`/`.onKeyUp` attach to the same focused subtree; focus/blur
  listeners bridge GPUI's `on_focus_in`/`on_focus_out` subscriptions.
- Pointer events map 1:1 to GPUI's `on_click`, `on_mouse_down`, `on_mouse_up`,
  `on_mouse_move`, `on_mouse_exit`, `on_hover`, `on_scroll`. Button, modifiers
  and positions are converted to the plain object shapes in the d.ts.
- Do not hold onto a raw callback after its frame is replaced; the prelude keeps
  handlers in a table keyed by numeric id and Rust only invokes the ids in the
  element tree it built for the current frame.
- Focus/blur handlers require `.focusable()`; the converter treats an element
  with `onFocus`/`onBlur` but no focus handle as a render error. `onKeyDown`/
  `onKeyUp` simply attach to the element's key listeners and rely on the focused
  subtree.
- GPUI only reports focus paths (and therefore fires `on_focus_in`/`on_focus_out`)
  while the window is active; `window.focus(id)` moves focus, `window.activate()`
  brings the window to the front.

### Element measurement

Every converted element is wrapped in a transparent GPUI element that records
its prepaint `Bounds` under `(window id, element id)` (window coordinates).
The last completed frame's bounds are exposed to JS as:

- `window.elementBounds(elementId)` / the bridge's
  `elementBounds(windowId, elementId)`: synchronous bounds from the most recent
  layout, or `null` when the element is not measured yet. Effects run before
  the first frame's prepaint, so a newly mounted element is absent until the
  next frame; event handlers and timers see the last laid-out frame.
- `window.measure(elementId, callback)`: one-shot callback after the next
  layout pass. `requestMeasure(windowId)` tells the host a frame is needed when
  the caller is outside a render (the host marks the window dirty and flushes
  `__korvid_measurements(windowId)` after prepaint); in hosts without a live
  frame loop (headless tests) the callback runs immediately with the last known
  bounds or `null`.

Bounds are pruned when elements leave the tree or their window closes. The
`"korvid/react"` adapter exposes `getBoundingClientRect()`, `measure(cb)`
(`x, y, width, height, pageX, pageY)` and `measureInWindow(cb)`
(`x, y, width, height`) on React host nodes so refs can measure without IDs;
unmeasurable/headless hosts report zeros, matching DOM rect semantics.
`ResizeObserver` accepts those host nodes/refs or `{ windowId, elementId }`
targets and reports initial and changed content/border box sizes on the frame
loop (`observe`, `unobserve`, `disconnect`). A realm that imports
`"korvid/dom"` keeps this behaviour: the DOM `ResizeObserver` delegates those
non-node descriptor targets to the prelude observer while DOM `Element`
targets use the host layout path.

### Text input

`input()` is a single-line native text field. Its builder inherits the styling
and interactive surface (`hover`, `active`, `focus`, `focusVisible`, pointer,
key and focus events) and adds:

- `value(text)` / `defaultValue(text)` — controlled or uncontrolled text
  (mutually exclusive; `value` syncs the native field on every render and
  clamps the selection);
- `placeholder(text)`, `disabled(flag)`;
- `onInput(handler)` and `onSubmit(handler)` with
  `event = { value, selection: { start, end } }` (selection in UTF-16 code
  units, matching the platform text protocol).

Inputs are focusable by default, take focus on click and are reachable with
`window.focus(id)` and the tab stop registry. The converter keeps one
`Entity<TextInputState>` per window and element id, retained across JS
re-renders and dropped when the element leaves the tree. The entity implements
GPUI's `EntityInputHandler` (text ranges, selection, IME composition through
`replace_and_mark_text_in_range`, the platform paste hook) and the custom
element shapes the single line with the inherited text style, paints the
selection and caret, clips and scrolls horizontally to keep the caret visible,
and registers `ElementInputHandler` through `Window::handle_input` during
paint. Editing keys are handled in Rust listeners on the wrapping `div`:
backspace/delete, left/right/home/end with Shift selection, select-all,
copy/cut/paste with the platform secondary modifier, and Enter (which
submits instead of inserting a newline). Consumed keys stop propagation so
the platform does not also insert their `key_char`; printable text, IME
commits and platform paste arrive through `EntityInputHandler`, and both paths
emit `onInput` with the resulting value and selection. Clicking positions the
caret from the shaped line's geometry. Multi-line editing, undo/redo, word
navigation, composition underlines and controlled selection are follow-ups.
The input wrapper exposes the `textbox` accessibility role by default, with
its live text as the accessible value and its placeholder (see Accessibility).

### Accessibility

Interactive elements (`div`, `img`, `input`, `uniformList`) expose the ARIA
surface through chained builders that mirror GPUI's `StatefulInteractiveElement`
(ADR 013):

- `role(name)` sets the accessibility role from the ARIA names listed in the
  d.ts `Role` type (`button`, `list`, `listitem`, `checkbox`, `tab`, `slider`,
  `textbox`, `heading`, ...); each maps to the AccessKit role of the same
  meaning. `generic` is not accepted because GPUI drops generic containers.
- `accessibilityId(id)` sets the author-provided id exposed to platform
  accessibility clients (UIA `AutomationId`, macOS `AXIdentifier`, AT-SPI
  `AccessibleId`).
- `ariaLabel`, `ariaDescription` and `ariaKeyshortcuts` carry the accessible
  name, supplementary description and declared shortcut text.
- State and value setters: `ariaSelected`, `ariaExpanded`, `ariaToggled`
  (`true`, `false` or `"mixed"`), `ariaValue`, `ariaPlaceholder`,
  `ariaActiveDescendant`, `ariaNumericValue`, `ariaNumericValueStep`,
  `ariaMinNumericValue`, `ariaMaxNumericValue`, `ariaOrientation`, `ariaLevel`,
  `ariaPositionInSet`, `ariaSizeOfSet`, `ariaRowIndex`, `ariaColumnIndex`,
  `ariaRowCount` and `ariaColumnCount`.
- `onA11yAction(action, handler)` handles a screen-reader action from the
  `A11yAction` union (`click`, `focus`, `expand`, `increment`, `setValue`,
  `scrollIntoView`, `setTextSelection`, ...). The handler receives
  `{ action, data }`; `data` carries the action-specific payload
  (`customAction`, `value`, `numericValue`, `scrollUnit`, `scrollHint`,
  `scrollToPoint`, `setScrollOffset` or `setTextSelection`) or is `null`.

The builders record a `descriptor.accessibility` object and
`descriptor.a11yActions`; the converter validates role names, orientation,
toggled values, counts and action names with the element path
(`accessibility.<property>` / `a11yActions`) in errors, then applies them to
the GPUI stateful element. An element with accessibility properties or actions
is stateful even with no events or styles, because an accessibility node
requires an element id and a role. `input()` fills in the `textbox` role, the
live value and the placeholder when the app does not set them. Actions require
an explicit or derived role to appear in the accessibility tree.

The accessibility tree is verified through GPUI's test platform
(`VisualTestContext::simulate_accessibility_activation` and
`Window::debug_a11y_tree_json`).

### Virtualization

`uniformList()` wraps GPUI's `uniform_list` (ADR 014) for large lists of
uniform-height rows:

```js
uniformList()
  .id("rows")
  .h(240)
  .count(items.length)
  .renderItem((index) => h(Row, { item: items[index] }));
```

- `count(n)` sets the row count and `renderItem(fn)` supplies the renderer;
  both are required before the list renders. The list takes the normal style
  and interactive surface (events, state styles, focus, accessibility) and
  needs a bounded height so GPUI can compute the visible range.
- The descriptor carries `props: { count, renderItem: handlerId }`. During
  layout GPUI calls the converter's closure for the visible range (and the
  measured item); Rust calls `__korvid_render_item(windowId, handlerId, start,
  end)`, JS runs the renderer for those indices and returns item descriptors,
  and Rust converts them to elements.
- `renderItem` runs during layout, not during the component render that
  returned the list, so it cannot call hooks; it receives `(index, { app,
  window })` and returns a `Child`. Components it returns own hooks per item
  path and keep their state while the item stays visible; frames the previous
  layout did not render (scrolled-out rows) are unmounted when the next layout
  starts. Item components may read entities and are notified when they change.
- Item effects are flushed after each range render and applied on the next
  frame; `useEffect` is deduplicated per slot because GPUI renders the measured
  item several times per frame.
- A throwing renderer or invalid item descriptor renders an error element for
  that item and logs `korvid: render error: ...`; the list never panics.
- `window.scrollListToItem(elementId, index, options?)` scrolls a list by its
  `id` through GPUI's `UniformListScrollHandle`: `options.strategy` is
  `"top" | "center" | "bottom" | "nearest"` (default `"nearest"`),
  `options.offset` keeps that many items of margin, and `options.strict`
  always applies the strategy. The list must have rendered at least once; the
  handle survives re-renders and development realm swaps. Headless runs treat
  the call as a no-op.
- `uniformList().decorate(render)` adds a visual overlay, mirroring GPUI's
  `UniformListDecoration`. `render(info, ctx)` receives `visibleStart`,
  `visibleEnd`, content-space `bounds`, `scrollOffset`, `itemHeight` and
  `itemCount`; its returned element is laid out over the visible list bounds
  and painted after the items (use absolute children for guides or
  separators). Like `renderItem`, it runs during layout, so keep it visual
  rather than interactive.
- In `korvid test`, `view.materializeList(id, start?, end?)` runs the list's
  real `renderItem` callback for the requested range (default `0..count`) and
  returns `TestNode`s with the normal item paths, so hooks survive between
  materializations and `find`/`text`/`dispatch` work on the rows.

### gpui-kit layer (`"korvid/kit"`)

Windows are wrapped in `gpui_base::Root` and the host initializes
`gpui_component` once per application ([ADR 029](adr/0029-gpui-kit-layers.md));
the stock runner, `korvid dev` and generated host plugins enable the `kit`
feature by default.

- **Scrollbars.** `overflowYScroll()` / `overflowXScroll()` containers and
  `uniformList()` use a real `gpui_base::Scrollbar` automatically; no JS
  decoration is needed. Scroll offsets live in a per-element handle that
  survives re-renders and development realm reloads.
- **Bundled icons.** `svg("icons/<name>.svg")` resolves against the bundled
  Lucide set from `gpui-kit-assets`; project files with the same path take
  precedence. `assets.list()` still reports only project files.
- **Theme.** `"korvid/kit"` exposes `setTheme`, `getTheme` and `onThemeChange`
  (see the generated `Theme`/`ThemeInput` declarations). `setTheme` merges
  omitted fields with the current theme, accepts `mode` (`"light"`, `"dark"`,
  `"system"`), `accent`, `radius`, `colors` (`background`, `foreground`,
  `border`, `surface`; `#rgb`, `#rrggbb`, `#rrggbbaa`) and `scrollbar`
  (`"scrolling"`, `"hover"`, `"always"`), and returns the effective theme.
  Listeners run synchronously after `setTheme` and when the platform appearance
  changes while the mode is `"system"`; the theme state survives realm reloads.
- **Components.** `kit(component, props)` (exported from `"korvid"` and
  re-exported from `"korvid/kit"`) creates a `"kit"` descriptor resolved by the
  Rust component registry. Supported components are `Button` (`label`, `icon`,
  `variant`, `outline`, `disabled`, `loading`, `compact`, `size`), `Label`
  (`text`, `secondary`, `masked`, `selectable`), `Icon` (`path` or `data`,
  `size`, `color`), `Checkbox` (`label`, `checked`, `indeterminate`, `disabled`,
  `size`), `Switch` (`label`, `checked`, `disabled`, `size`), `Input` (`value`
  or `defaultValue`, `placeholder`, `disabled`, `masked`, `readonly`,
  `cleanable`, `size`), `Textarea` (`value` or `defaultValue`, `placeholder`,
  `disabled`, `readonly`, `size`), `Select` and `Combobox` (`options`,
  `value`, `placeholder`, `disabled`, `searchable`, `cleanable`, `size`), and the
  overlay components `Tooltip`, `Popover`, `Dialog` and `Notification`, which
  render a button trigger (`label`/`icon`/`variant`/`disabled`/`size`) and open
  their overlay on click. `Tooltip` takes `text`; `Popover` takes `anchor`,
  `arrow`, optional `text`, and renders children as its popup content (it also
  reports `change` `{ open }`); `Dialog` takes `title`, `text`, `confirm`,
  `okText`, `cancelText` and dispatches `confirm`/`cancel`/`close`; `Notification`
  pushes a toast with `message`, `title`, `kind` (`info`/`success`/`warning`/
  `error`), `placement` and `autohide`, dispatching `click`/`close`. `Markdown`
  renders `text` as Markdown (`.selectable()` default `true`, `.scrollable()`
  default `false`); links open through `App::open_url` by default. `Resizable`
  lays its children out as draggable panels (`orientation`, optional `sizes`
  pixels one per child; dispatches `resize` `{ sizes }`). `Grid` lays its
  children out as `GridArea`s (`areas` one per child with `id`/`col`/`row`/
  `colSpan`/`rowSpan`/`locked`, plus `columns` default 12, `rowHeight` default 40,
  `draggable`, `resizable`; dispatches `change` `{ areas }`).
  Style and interaction methods (focus, states,
  generic events, accessibility) work like any other element; `onClick` /
  `onChange` / `onConfirm` / `onCancel` / `onClose` / `onResize` / `onInput` /
  `onSubmit` / `onHover` / `onKeyDown` / `onKeyUp` / `onFocus` / `onBlur` may also
  be passed in the props object.
  Checkbox and Switch are controlled: clicking dispatches `change` with
  `{ checked }` and the widget only changes once JS writes the new `checked`
  prop and re-renders. Input and Textarea keep a per-element entity in
  `HostState` (carried across realm reloads) and dispatch `input` with the same
  `{ value, selection }` payload as `input()`; `submit` fires on Enter in an
  Input and on Ctrl/Cmd+Enter in a Textarea. Select and Combobox are controlled
  by their `value` prop (omit it or pass `null` for no selection); a chosen or
  cleared option dispatches `change` with `{ value }`. Their states are carried
  across reloads and their option lists are synced in place when they change.
  Unknown component names or props are path-scoped conversion diagnostics. Only
  `Popover`, `Resizable` and `Grid` accept children; other kit components reject
  them. Composite components are also available:

- **`Chart`.** Renders JSON `data` as `kind` (`bar` default, `line`, `area`,
  `pie`, `scatter`, `radar`, `radialBar`, `candlestick`). Category charts take
  `{ label, value }` data, scatter takes `{ x, y }`, and candlestick takes
  `{ label, open, high, low, close }`. `xAxis` (default `true`), `yAxis`
  (default `false`), `grid` (default `true`), `interactive` (default `true`) and
  `appear` (default `true`) tune the chart; the container defaults to 200 px
  tall and accepts style overrides.
- **`Table`.** Renders `columns` (`{ key, label?, width?, align? }`) and `rows`
  (arrays of cells by column order or objects keyed by column key; cells are
  strings, numbers, booleans or null). Optional `caption` and `size`.
- **`Tree`.** Renders nested `items` (`{ id, label?, children?, expanded?,
  disabled?, folder? }`, unique ids). Controlled by `selected` (string or
  `null`) or initialized with `defaultSelected`; `multiple` enables multi-select.
  Dispatches `select` with `{ id, ids }` when the selection changes and `toggle`
  with `{ id, expanded }` when a folder expands or collapses. Its state is
  carried across realm reloads.
- **`CodeEditor`.** Multi-line code editor (`value` or `defaultValue`,
  `placeholder`, `language`, `readonly`, `disabled`, `lineNumbers` default
  `true`, `size`); dispatches `input` with the same `{ value, selection }`
  payload as `Input`. Syntax highlighting requires the optional `kit-syntax`
  Cargo feature (`korvid` -> `gpui-component/tree-sitter-*` grammars for
  JavaScript/TypeScript/TSX, JSON, Rust, Python, Markdown, YAML, TOML, HTML, CSS
  and Bash); without it the editor renders plain text with line numbers. Its
  entity state is carried across realm reloads.
- **`Dock`.** Dockable panel layout backed by `gpui-component`'s `DockArea`.
  `panels` (required) lists `{ id, title?, closable?, visible? }`; the node's
  children are the panel bodies matched by order (one child per panel).
  Optional `layout` maps `tabs` (`{ tabs: [id...], active? }`) and `split`
  (`{ split: "horizontal" | "vertical", children, sizes? }`) nodes onto
  `center`, `left`, `right` and `bottom` (`{ layout, size?, open?, collapsible? }`);
  omit it for one center tab group of every panel. Users can drag tabs, split,
  resize, close and toggle docks. `onLayout` receives `{ layout }` in the same
  schema after user edits (pass it back as `layout` to control it; programmatic
  applies do not echo). Panel bodies are converted from snapshots inside the
  panel entities, so stateful children survive tab moves; dock state is carried
  across realm reloads. Nested `Dock` inside a panel is rejected in v1. The
  design is in `docs/dock.md`.
  The `"korvid/react"` adapter exposes the same registry as React host
  types (`<Button ... />` or `<kit component="Button" ... />`), with
  kit-aware event names (`onChange` -> `change`/`input`, `onConfirm`,
  `onCancel`, `onClose`, `onResize`, `onSelect`, `onToggle`, `onLayout`); see
  `docs/react.md`, "Kit host types".

### DOM/CSS compatibility layer (`"korvid/dom"`, ADR 030)

Importing the built-in `"korvid/dom"` module is the opt-in boundary for the
compatibility layer ([`docs/dom-layer.md`](dom-layer.md)): a native Korvid app
that never imports it has no `document`/`window` globals and its realm
allocates no DOM host state. Evaluating the module installs `document`,
`window`, `getComputedStyle`, `Node`, `Element`, `HTMLElement`, `Text`,
`Comment`, `Document`, `DocumentFragment`, `DOMException`, `NodeList`,
`HTMLCollection`, `MutationObserver`, `ResizeObserver` and `matchMedia` on
`globalThis`; the
named exports are
`document`, `window`, `Node`, `Element`, `Text`, `Comment`, `Document`,
`setViewport` and `domView` (re-exported from `"korvid"`). Each realm owns one
`DomHost` (one document), created by the first `dom*` bridge call and released
in `teardown_native`; the retained tree, cascade and Taffy layout live in
`crates/web`. Phase 1 is complete: task 2 (the host bridge, JS wrappers and
headless readback) and task 3 (the `domView()` root element, GPUI paint
`Element`, GPUI-backed text measure, window resize and pointer/key/focus
routing) are implemented. Phase 2 slice 1 is implemented too: CSS custom
properties with `var()` substitution, scrollable overflow with `scrollTop`/
`scrollLeft`/`scrollTo`/`scrollBy`/`scrollIntoView`, wheel and `scroll` events,
and `NodeList`/`HTMLCollection` with `item`. Phase 2 slice 2 adds
`MutationObserver` and `ResizeObserver`. Phase 2 slice 3 adds axis-aligned
`transform`/`transform-origin` (`translate*`/`scale*`), a simplified `z-index`
stacking order and transformed `getBoundingClientRect`/hit testing, completing
phase 2. Phase 3 slice 1 adds `<canvas>` with a 2D context prototype (display
list, painted by the DOM window). Phase 3 slice 2 adds the multi-line
text-editing/IME prototype: a host-owned `TextEditModel`, `<textarea>` and
plain-text `contenteditable` editing, JS-applied DOM mutations with
`beforeinput`/`input`, GPUI typing/IME through `EntityInputHandler`, and
caret/selection/composition painting. Phase 4 batch 1 adds the small
DOM/window slice the xterm probe observed first: build-time-safe static
`navigator` fields (version and platform injected at compile time),
`DomWindow` delegation onto the realm's globals, `Node.ownerDocument`,
`DocumentFragment`/`document.createDocumentFragment`, `document.createElementNS`
with `Element.namespaceURI`, `document.createEvent` for `Event`/`CustomEvent`,
`document.hasFocus` (host-backed active DOM window) and the `readyState`/
`visibilityState`/`hidden`/`currentScript` constants. Phase 4 batch 2 adds
`window.matchMedia(query)`/`MediaQueryList` with `matches`, `media`, the
legacy `addListener`/`removeListener` and `change` events, evaluated against
the DOM viewport (the xterm `DprMonitor` blocker). See
[`dom-layer.md`](dom-layer.md) "Phase 4" for the fragment insertion/observer
rules, the supported media query subset and the remaining approximations.

Phase-1/2 slice-1 supported subset (the first entry in the ADR 030
compatibility matrix):

- **Tree and wrappers.** `createElement`/`createTextNode`/`createComment`,
  `appendChild`/`insertBefore`/`removeChild`/`replaceChild`/`remove` with the
  DOM tree rules and named `HierarchyRequestError`/`NotFoundError`/
  `WrongDocumentError`/`NotSupportedError` exceptions; wrapper identity is
  cached per host node (`el.parentNode === el.parentNode`).
- **Node/Element API.** `nodeType`/`nodeName`/`tagName`/`localName`,
  `namespaceURI` (HTML namespace for `createElement`, the recorded namespace
  for `createElementNS`, `null` for `createElementNS(null, ...)`; SVG/MathML
  names are lowercased plain boxes without SVG rendering), `ownerDocument`
  (the realm's `Document` for every non-document node, `null` for the document),
  `parentNode`/`parentElement`, `childNodes`/`children`/`childElementCount`/
  `firstChild`/`lastChild`/`firstElementChild`/`lastElementChild`/
  `nextSibling`/`previousSibling`/`nextElementSibling`/`previousElementSibling`
  (`childNodes`/`querySelectorAll` return a snapshot `NodeList`;
  `children`/`getElementsByTagName` return a snapshot `HTMLCollection`; both are
  `Array` subclasses with `item(i)` → `null` out of range),
  `textContent` getter/setter (element replace-children semantics),
  `isConnected`, `contains`; `id`/`className`/`classList`
  (`add`/`remove`/`toggle`/`contains`/`replace`/`item`/`length`/iteration), the
  attribute methods (`getAttribute`/`setAttribute`/`removeAttribute`/
  `hasAttribute`/`getAttributeNames`), inline `style` (`setProperty`/
  `getPropertyValue`/`removeProperty`/`cssText` and camelCase accessors over
  the `style` attribute; custom property names keep their case),
  `querySelector`/`querySelectorAll`/`matches`/`getElementsByTagName`,
  `getBoundingClientRect` (a `DOMRect`-shaped object reflecting ancestor scroll
  offsets and transforms of self and ancestors, matching paint),
  `offsetWidth`/`offsetHeight`, `offsetLeft`/`offsetTop` (the un-scrolled,
  untransformed layout box, viewport-relative; no `offsetParent`),
  `clientWidth`/`clientHeight` (the layout padding box: border box minus
  computed border widths, untransformed; no scrollbar gutter),
  `scrollTop`/`scrollLeft`
  (clamped getters/setters), `scrollWidth`/`scrollHeight`, `scrollTo`/
  `scrollBy` (x/y or `{ left?, top?, behavior? }`, `behavior` ignored,
  non-finite numbers throw `TypeError`) and minimal `scrollIntoView`.
- **Document.** Initial `<html>`/`<head>`/`<body>` tree built on first use;
  `documentElement`/`head`/`body`/`title`/`defaultView`; `createElement`/
  `createElementNS`/`createTextNode`/`createComment`/`createDocumentFragment`/
  `createEvent`/`getElementById`/`querySelector`/`querySelectorAll`/
  `getElementsByTagName`; `hasFocus()` (true when a GPUI window painting this
  document is the app's active window; `false` headless); `readyState`
  (`"complete"`), `visibilityState` (`"visible"`), `hidden` (`false`) and
  `currentScript` (`null`) constants; `nodeType` 9, `nodeName` `#document`.
- **`DocumentFragment`.** `document.createDocumentFragment()` returns a
  detached fragment (`nodeType` 11, `nodeName` `#document-fragment`) with
  `appendChild`/`insertBefore`/`removeChild`/`replaceChild`/`textContent`,
  `querySelector`/`querySelectorAll`/`getElementById`, `ownerDocument` and
  `isConnected` false. Inserting a fragment into a node moves its children in
  order at that position and leaves the fragment empty; inserting it into
  itself or one of its own descendants is a `HierarchyRequestError`. One
  `childList` record with all added nodes is recorded on the receiving parent.
- **Window and `navigator`.** `window` keeps `document`/`innerWidth`/
  `innerHeight`/`getComputedStyle`/event methods and delegates
  `globalThis[name]` on read for the realm's web APIs (`requestAnimationFrame`,
  timers, `queueMicrotask`, `matchMedia`, `navigator`, `performance`, `crypto`,
  observers, the DOM constructors and `Event`/`CustomEvent`/`EventTarget`), with
  `window`/`self`/`parent`/`top`/`frames` returning the window itself and
  `devicePixelRatio` 1; missing globals (`IntersectionObserver`,
  `getSelection`, `localStorage`, `DOMRect`, ...) stay `undefined`. `navigator`
  exposes static `userAgent`/`platform`/`language` (`"en-US"`)/`languages`
  (`["en-US"]`)/`maxTouchPoints` (`0`) with the version and platform injected
  at compile time so top-level reads compile host-free, plus the lazy host
  `clipboard` bridge.
- **`matchMedia` and `MediaQueryList`.** `window.matchMedia(query)` (the same
  function as the `matchMedia` global) returns a `MediaQueryList` (not a global
  constructor) whose `media` echoes `String(query)` and whose `matches` is the
  query evaluated in JS against `domViewport` with `devicePixelRatio` 1 (1 dppx).
  Supported subset: comma-separated query lists; optional `not`/`only` and
  `all`/`screen` media types (`print` and unknown types never match);
  parenthesised `<feature>: <value>` conditions joined by `and` — `width`/
  `min-width`/`max-width`, `height`/`min-height`/`max-height` (px or unitless
  `0`), `orientation`, `resolution`/`min-resolution`/`max-resolution`
  (`dppx`/`x`/`dpi`/`dpcm`), the legacy `-webkit-*-device-pixel-ratio` number
  form and `prefers-color-scheme` (`light` true, `dark` false). An unknown
  feature, a malformed condition or an unparsable query matches nothing rather
  than throwing; boolean features, range syntax and `@media` in the CSS cascade
  are not implemented. The list extends the prelude's `EventTarget`: `change` is
  the prelude `Event` type `"change"` carrying `matches` and `media`, `onchange`
  registers a `change` listener, and `addListener`/`removeListener` are aliases
  for `addEventListener`/`removeEventListener("change", ...)` (duplicates
  deduplicated, `null`/`undefined` ignored); `change` fires only on a `matches`
  flip. Headless `setViewport` re-evaluates synchronously after
  `domSetViewport`; a GPUI window is notified from prepaint
  (`__korvid_dom_sync_media_queries`) only after the first `matchMedia` raised
  `domMediaQueryWatch` and only when the window viewport changed. Lists are
  retained for the realm's lifetime.
- **CSS.** `<style>` elements drive the cascade: every connected `style`
  element's `text_content` is concatenated in document order and re-parsed
  with `parse_stylesheet` when a style element is connected, removed or its
  text changes (parse warnings are dropped in phase 1). Type, universal,
  `.class`, `#id`, compound selectors, descendant and child combinators and
  selector lists; the property subset in `crates/web/src/style.rs`; UA
  defaults, inheritance, specificity and `!important`; inline style
  overrides. Invalid selectors raise `SyntaxError`. `getComputedStyle(el)`
  returns a read-only object with `getPropertyValue(name)` serializing the
  supported property set (colours `rgb()`/`rgba()` with rounded 8-bit
  channels, lengths `<n>px`/`<n>%`/`auto`, lowercase keywords, numeric
  `font-weight`) plus the element's resolved custom properties under their
  exact `--name` keys. `transform` serializes as `none` or the supported
  function list (`translate(10px, 5px) scale(2)`), `transform-origin` as
  `<x> <y>`, and `z-index` as `auto` or the number. **Custom properties:** `--name` declarations keep their
  case and raw token text (`--x:;` is a valid empty value; `--` alone is
  reserved); they inherit and `var(--name)` / `var(--name, fallback)` substitute
  lazily with nested fallbacks, cycles (including fallback references) become
  guaranteed-invalid, and `var()` in normal declarations substitutes then
  re-parses (shorthands expand after substitution); a failed `var()` makes the
  property unset. Quoted strings are not scanned for `var()`, `url()` is not
  special-cased, escapes are literal and `revert` is unsupported.
- **Overflow and scrolling.** `overflow: hidden`/`scroll`/`auto` clip to the
  padding box; `hidden`/`scroll`/`auto` scroll programmatically
  (`scrollTop`/`scrollLeft`/`scrollTo`/`scrollBy`/`scrollIntoView`), wheel
  input scrolls only `scroll`/`auto`, and `visible` never scrolls. Content
  size is the union of descendant border boxes from the padding-box origin (at
  least the client size). Paint, hit testing and `getBoundingClientRect`
  translate descendants by `-scrollLeft`/`-scrollTop` and clip to the
  scroller's padding box. A `wheel` event (bubbling, cancelable, `deltaX`/
  (bubbling, cancelable, `deltaX`/
  `deltaY` in CSS px with `Lines` at 20 px/line, `clientX`/`clientY`) targets
  the hit node; unless `preventDefault()` was called the host scrolls the
  nearest wheel-scrollable ancestor-or-self and dispatches a non-bubbling
  `scroll` event on it. `scroll` is also fired synchronously by offset
  setters; no scrollbars are drawn.
- **Transforms and stacking order.** `transform` supports the axis-aligned
  translate/scale families GPUI can paint: `translate(x[, y])` (px or `%` of the
  element's own border box), `translateX`/`translateY`, `scale(s)`,
  `scale(sx, sy)`, `scaleX`/`scaleY` and `none`; `transform-origin` is one or
  two keywords/px/`%` values (default `50% 50%`). Any other function
  (`rotate`, `skew`, `matrix`, 3D functions, `perspective`) invalidates the
  whole declaration with a named parse warning listing the unsupported
  function names; rotation is not faked. The accumulated axis-aligned map
  transforms painted rects, borders, border radii/widths, text and clip
  rects; a transformed element's overflow clip is its transformed padding box.
  Text scales its font size (and explicit line-height) by the accumulated
  vertical factor, so uniform scale is exact and a non-uniform `scale(sx, sy)`
  scales the text box on both axes without horizontally stretching glyphs
  (recorded approximation). Transforms are paint-only (layout stays put) and
  compose after ancestor scroll offsets (scrolled content is moved first, then
  transformed). `getBoundingClientRect` returns the transformed box;
  `offsetWidth`/`offsetHeight`/`clientWidth`/`clientHeight` stay layout
  metrics. `z-index` on positioned (`relative`/`absolute`) elements orders a
  simplified CSS stacking model: the root and every positioned element with a
  numeric `z-index` form a stacking context; within one, the context
  element's own background/border paints first, then negative-z descendant
  contexts ascending (`z-index`, document order on ties), then in-flow
  content in document order (`z-index: 0` contexts paint atomically in place),
  then positive-z contexts ascending. `z-index` on static elements is ignored;
  `opacity` and `transform` do not create stacking contexts and `opacity`
  remains unapplied. Paint and hit testing share one ordering walk.
- **Observers.** `MutationObserver` is recorded in JS right after each wrapper
  mutation succeeds and delivered in one microtask flush (`observe`/
  `disconnect`/`takeRecords`; `childList`/`attributes`/`characterData`,
  `subtree`, `attributeOldValue`/`characterDataOldValue`, `attributeFilter`;
  `TypeError` validation; callback exceptions logged with `console.error`;
  coalescable mutations delivered as separate records; `replaceChild` is one
  record; `attributeNamespace` always `null`). `ResizeObserver` sizes are
  computed by the host on layout flushes (`content-box` default or
  `border-box`; border box = laid-out border box; content box = border box
  minus computed border widths and paddings; `contentRect.x`/`y` relative to
  the element's border box origin; `display: none`/detached nodes report
  `0×0`), with at most one pending entry per `(observer, target)` holding the
  latest sizes. Headless delivery is a coalesced microtask drain after
  mutations/layout reads/`setViewport`/`observe` (chain capped at 64 rounds);
  GPUI delivery runs from `DomView` prepaint after the layout flush and before
  paint via `__korvid_dom_deliver_resize`, capped at 8 rounds per frame
  (warning logged, leftovers next frame). Callback exceptions are logged and
  delivery continues.
- **Canvas (`<canvas>` 2D prototype).** `<canvas>` is a replaced leaf whose
  intrinsic content size is its bitmap size (the `width`/`height` attributes,
  default 300×150); CSS `width`/`height` win per axis with no aspect-ratio
  scaling, and canvas children are fallback content (not laid out or painted).
  `Element.getContext("2d")` returns a cached `CanvasRenderingContext2D`
  (not exported; `instanceof HTMLCanvasElement` is not provided); any other
  context id and any non-canvas element return `null`.
  `Element.width`/`height` read and write the bitmap-size attributes (unsigned
  integers, default 300/150; a bitmap resize clears the canvas). The context
  keeps `fillStyle`/`strokeStyle` (validated by the host colour parser, invalid
  assignments ignored), `lineWidth`, `font`
  (`[normal|bold] <size>px <family...>`), `textAlign`
  (`left`/`center`/`right`), `textBaseline` (`alphabetic`/`top`/`middle`),
  `globalAlpha` (0..1, baked into recorded colours) and a `save`/`restore`
  stack with `translate`/`scale`; it records `fillRect`/`strokeRect`/
  `clearRect`, line-only paths (`beginPath`/`moveTo`/`lineTo`/`closePath`/
  `rect` + `fill`/`stroke`) and `fillText`/`measureText` through the
  `domCanvasOp` bridge. `rotate`, arcs, curves, images, gradients,
  `strokeText`, `setTransform`, `globalCompositeOperation` and clipping paths
  are omitted, not stubbed. `clearRect` drops every recorded op whose bounds
  lie fully inside the rectangle (no partial erase — a display-list rule, not a
  raster one). `domPaintList` carries the canvas as
  `{"kind":"canvas","rect","clip","bitmap","ops"}` with ops in bitmap
  coordinates; the painter scales the bitmap onto the CSS content box
  (`content-box size / bitmap size`). Recorded approximations: `strokeRect`
  paints borders inside the rect, path strokes use GPUI's stroke outline (butt
  caps, miter joins), non-uniform scaling uses the smaller axis factor for
  stroke widths, and text is one whitespace-collapsed line whose font size
  scales by the vertical factor only.
- **Text editing (`<textarea>` and `contenteditable`, prototype).** Editable
elements are `<textarea>` and any element whose nearest ancestor-or-self with
a `contenteditable` attribute has `""`/`"true"`/`"plaintext-only"`
(`"false"` is a non-editable island). The pure-Rust `web::TextEditModel` owns
the text (`\n` breaks, `\r` stripped), selection and IME composition range; a
mousedown focuses a `<textarea>`/editing host like a `tabindex` element, a
focused editing element attaches an editor with the caret at the end and blur
drops it. Edits mutate the model, then JS sets the element's text through the
wrapper (`textContent`) and dispatches a bubbling cancelable `beforeinput`
first and a bubbling `input` after (an `input` listener's rewrite resyncs the
model; a prevented `beforeinput` restores the pre-edit model and fires no
`input`). `inputType` values: `insertText`, `insertLineBreak`,
`insertCompositionText`, `deleteContentBackward`, `deleteContentForward`,
`deleteWordBackward`, `insertFromPaste`, `deleteByCut`; `data` is the inserted
text or `null`; `input.isComposing` is `true` for composition. Keys:
Backspace (Ctrl/Cmd+Backspace deletes a word), Delete, Enter (inserts `\n` on
both control kinds; no form submission), arrows (Up/Down by visual line,
Ctrl/Cmd or Alt + Left/Right word movement), Home/End (visual line; Ctrl/Cmd
document), Shift extends, Ctrl/Cmd+A/C/X/V via the GPUI clipboard. Typing and
IME go through GPUI's `EntityInputHandler` (`DomEditorInput`, registered by
`DomView` while an editor is attached); the caret, selection and composition
underline are painted as an overlay clipped to the editing element's content
box (static caret, transforms ignored). JS surface: `Element.contentEditable`/
`isContentEditable`, `value`/`defaultValue` (both `textContent`; a textarea has
no separate dirty-value flag), `selectionStart`/`selectionEnd`/
`selectionDirection` (UTF-16, clamped, reporting `0`/`0`/`"none"` while not the
focused editor) and `DomEvent.inputType`/`data`/`isComposing`. UA defaults for
`<textarea>`: `display: block`, `white-space: pre-wrap`, `monospace`, 1px
`#888` border, 2px padding, 300×48 content-box default size; `white-space`
accepts `pre`/`pre-wrap` and editing hosts default to `pre-wrap`. Omitted:
undo/redo, rich `contenteditable`, `<input>` editing, form submission,
`selectionchange`/`Selection` API, drag-select, click caret placement, caret
blink, caret-into-view scrolling, `cols`/`rows` sizing and accessibility.
- **Synchronous layout readback and batching.** `setViewport(width, height)`
  and `window.innerWidth`/`innerHeight` read the host viewport. Any bounds or
  style read forces pending stylesheet and layout work to a coherent flush: N
  mutations between two reads cost one layout pass, a second clean read costs
  none (`domLayoutPasses` on the bridge exposes the counter for headless
  tests). `globalThis.__korvid.domPaintList()` returns the paint display list
  JSON (fill/border/text items with clips) for headless paint assertions.
- **Events and input.** `addEventListener`/`removeEventListener`/
  `dispatchEvent` with capture (document to the target's parent), target and
  bubble phases, `capture`/`once` options, `bubbles`, `preventDefault`,
  `stopPropagation` and `stopImmediatePropagation`, reusing the prelude's
  `Event`/`CustomEvent` classes (`DomWindow` is a plain event target; no
  `resize` event yet). A window whose component returns `domView()` paints the
  document through GPUI: pointer events are hit-tested on the host
  (`web::hit_test` / `document.elementFromPoint`, same paint order and clips as
  the display list) and dispatched as `mousedown`/`mouseup`/`click`/`mousemove`
  with `clientX`/`clientY`/`offsetX`/`offsetY`/`button`/`detail` and modifier
  booleans (`button` 0 left, 1 middle, 2 right). Key events go to
  `document.activeElement` as `keydown`/`keyup` with `key` and the modifier
  booleans while GPUI focus is on the DOM root. `Element.focus()`/`blur()` move
  host focus (`document.activeElement`, default `<body>`) firing non-bubbling
  `blur`/`focus` events; a `mousedown` focuses the nearest `tabindex` ancestor
  or returns to `<body>` unless `preventDefault` was called. `click` fires on
  the mouseup hit target. The viewport follows the DOM element's bounds (window
  resize relayouts); text is measured and painted with GPUI's text system using
  a shared line-height rule (`line-height`, else `font_size * 1.2`). Successful
  mutations mark every window painting a DOM root dirty for repaint; scrolling
  (bridge or wheel default action) bumps the dirty generation and marks DOM
  windows dirty too.

Not supported yet (omitted rather than stubbed): `innerText`, `tabIndex`
accessors, HTML parsing/`innerHTML`/`document.write`, CSSOM stylesheet
mutation, `@media`/animations/`box-shadow`, `rotate`/`skew`/`matrix`/3D
transforms, `perspective`, `position: fixed`, `opacity` application,
scrollbar drawing, pointer capture, DPI scaling, rich `contenteditable`
(plain-text editing, IME and `selectionStart`/`selectionEnd` are supported;
undo/redo, `Selection`/`Range`, `selectionchange`, drag-select, click caret
placement and `<input>` editing are not), and the unlisted canvas surfaces
(`rotate`, arcs, curves, `drawImage`, gradients, `strokeText`, `setTransform`,
`globalCompositeOperation`, `HTMLCanvasElement`, WebGL).

### Host bridge surface

`globalThis.__korvid` is installed by the Rust host before the prelude module is
compiled (or before a compiled program snapshot is restored); the prelude looks
the bridge up lazily at call time and only talks to GPUI through it:

| Function | Purpose |
|---|---|
| `openWindow(windowId, optionsJson)` | Queue a GPUI window for `windowId`. |
| `notify(windowId)` | Mark a window dirty so the host notifies `JsView`. |
| `stopPropagation()` | Stop GPUI's native bubbling for the event currently being dispatched (`"korvid/react"` calls it after its own synthetic dispatch). |
| `requestFrame()` | Request an animation frame for `requestAnimationFrame` callbacks. |
| `windowAction(windowId, action, value)` | `setTitle`, `close`, `refresh`, `activate`, `focus` (value is the element id), `scrollListToItem` (value is a JSON `ListScrollOptions` payload with the list id and index). |
| `appAction(action, value)` | `quit`, `activate`. |
| `windowInfo(windowId)` | Cached window JSON (`title`, `bounds`, `viewportSize`, `isActive`) or `null`. |
| `elementBounds(windowId, elementId)` | Last laid-out bounds JSON (`origin`, `size`) for the element, or `null`. |
| `requestMeasure(windowId)` | Mark a measurement pending for the live window (returns `false` without a frame loop). |
| `asyncContextCurrent()` | The realm's current async-context id (`node:async_hooks`; captured per scheduled job by Slag and restored while it runs). |
| `asyncContextSet(id)` | Set the realm's current async-context id and return the previous one, so JS callbacks can scope work and restore it in `finally`. |
| `clipboardRead()` / `clipboardWrite(text)` | Snapshot read / queued write. |
| `activeWindow()` | The id of the cached active window, or `null`. |
| `monotonicNow()` | Milliseconds from the host's monotonic clock (`performance.now`). |
| `processArgv()` | JSON array of the app's argument vector (`process.argv`). |
| `processCwd()` | The host's current working directory (`process.cwd()`). |
| `processChdir(directory)` | Change the host working directory for `process.chdir`; returns `{ ok: true }` or `{ error, message }` JSON, gated by the fs capability (rooted fs confines the target). |
| `osSystemInfo()` | JSON host facts for `node:os` (`type`, `release`, `version`, `hostname`, memory, `uptime`, `loadavg`, `cpus`, `endianness`, `machine`, `availableParallelism`). |
| `osHomedir()` / `osTmpdir()` | Home and temporary directory paths (`os.homedir()`/`os.tmpdir()`). |
| `osUserInfo()` | JSON user record `{ uid, gid, username, homedir, shell }` for `os.userInfo()`. |
| `osConstants()` | JSON `{ signals }` map for `os.constants` (derived from rustix on Unix, fixed libuv-compatible values on Windows). |
| `ttyIsatty(fd)` | Whether file descriptor 0/1/2 is attached to a terminal (`node:tty` and `process.*.isTTY`). |
| `processPlatform()` | Node platform name (`win32`, `darwin`, `linux`, ...). |
| `processArch()` | Node architecture name (`x64`, `arm64`, ...). |
| `processVersion()` | The runner's package version (`process.version`/`versions`). |
| `processPid()` | The runner process id (`process.pid`). |
| `processPpid()` | The runner parent process id (`process.ppid`). |
| `processExecPath()` | The current executable path (`process.execPath`/`process.argv0`). |
| `processStdout(dataBase64)` / `processStderr(dataBase64)` | Write bytes to the host process stdout/stderr for the `process.stdout`/`stderr` streams. |
| `processStdinStart()` | Subscribe the realm to the shared stdin reader for `process.stdin`. |
| `processSignalSubscribe(name)` / `processSignalUnsubscribe(name)` | Add or remove the realm's subscription to an OS signal for `process.on('SIGINT')`-style listeners (Unix; returns `false` for unknown names or unsupported platforms). |
| `processExit(code)` | Request a realm exit with `code` (`process.exit`); `process.exitCode` itself is kept in JS and read through the `__korvid_process_exit_code` hook when a fork child or worker loop ends. |
| `processKillPid(pid, signal)` | Terminate a child tracked by the realm for `process.kill` (`0` only probes); gated by `[capabilities] process`. |
| `processSpawnSync(command, argsJson, optionsJson)` | Run a child to completion on the calling thread (`spawnSync`), returning JSON status/signal/stdout/stderr/error. |
| `processFork(modulePath, argsJson, optionsJson)` | Resolve and spawn a `fork` child from the current executable, returning `{ id, pid }` JSON or `{ error }`. |
| `processSend(id, dataJson)` / `processDisconnect(id)` | Queue an IPC frame or close the IPC channel of a child process. |
| `ipcSend(dataJson)` / `ipcDisconnect()` / `ipcConnected()` / `ipcRef(refed)` | Fork-child side of the IPC channel (`process.send`, `process.disconnect`, `process.connected`, `process.channel`). |
| `assetList()` | JSON array of every snapshot path, sorted. |
| `assetHas(path)` | Whether the path exists in the snapshot. |
| `assetReadBase64(path)` | Base64 bytes, or `null` when the path is missing. |
| `assetReadText(path)` | UTF-8 text, or `null` when missing; throws for non-UTF-8 bytes. |
| `storageGet(area, key)` / `storageSet(area, key, value)` / `storageRemove(area, key)` / `storageClear(area)` | Web Storage operations for `"local"` or `"session"`; throws when `[capabilities] storage` is disabled. |
| `storageKeys(area)` | JSON array of keys in sorted order (`Storage.length`/`key(index)`). |
| `fetchStart(requestJson)` | Validate a normalized fetch request and capability, queue it off the UI thread, and return its numeric id; throws a `TypeError` for capability/scheme/argument failures. |
| `fetchAbort(id)` | Mark an in-flight request abandoned (the promise already rejected in JS). |
| `domDocument()` | The realm's document node handle (`"korvid/dom"`; the first call creates the realm's `DomHost`). |
| `domCreateElement(tag)` / `domCreateElementNS(tag, namespace \| null)` / `domCreateText(text)` / `domCreateComment(text)` / `domCreateDocumentFragment()` | Create a detached node and return its opaque handle; `domCreateElement` records the HTML namespace and `domCreateElementNS` records the given namespace (both lowercase the tag); a fragment is a detached `NodeKind::DocumentFragment`. |
| `domAppendChild(parent, child)` / `domInsertBefore(parent, node, reference)` / `domRemoveChild(parent, child)` / `domReplaceChild(parent, newChild, oldChild)` / `domRemove(node)` | Tree mutations applied synchronously (DOM exceptions raise at the call); children are marked dirty for style and layout. Inserting a `DocumentFragment` expands its children in order at that position and empties the fragment (`HierarchyRequestError` for a fragment into itself or a descendant). |
| `domSetAttribute(node, name, value)` / `domRemoveAttribute(node, name)` / `domGetAttribute(node, name)` / `domAttributeNames(node)` / `domSetTextData(node, data)` / `domGetTextContent(node)` / `domSetTextContent(node, text)` | Attributes, character data and `textContent` (element/fragment replace-children semantics; `domSetTextContent` returns the created text node's handle as `textId` for `MutationObserver`). |
| `domParent(node)` / `domChildren(node)` / `domChildNodes(node)` / `domKind(node)` / `domIsConnected(node)` | Read tree links, the node kind (`document`/`element`/`text`/`comment`/`fragment`), tag, element namespace and connectivity. |
| `domFindById(id)` / `domFindByIdIn(root, id)` / `domQuerySelector(root, selector)` / `domQuerySelectorAll(root, selector)` / `domMatches(node, selector)` / `domElementsByTag(root, tag)` | Selector queries against the host tree (invalid selectors raise `SyntaxError`); `domFindByIdIn` walks a fragment's subtree for `DocumentFragment.getElementById`. |
| `domSetViewport(width, height)` / `domViewport()` | Set or read the layout viewport in px (`setViewport`, `window.innerWidth`/`innerHeight`). |
| `domMediaQueryWatch()` | Raised by JS on the first `window.matchMedia` call; stamps the host viewport the first `MediaQueryList` was evaluated against so a GPUI window's prepaint path knows to call `__korvid_dom_sync_media_queries` once per viewport change. |
| `domFlushLayout()` / `domBounds(node)` / `domComputedStyle(node)` / `domLayoutPasses()` / `domPaintList()` | Style/layout readback: flush, border-box bounds (with ancestor scroll offsets applied, matching paint), computed style map (including resolved `--name` custom properties), layout-pass counter and the paint display list (headless assertions). |
| `domLayoutBounds(node)` / `domScrollTo(node, left, top)` / `domScrollMetrics(node)` / `domScrollIntoView(node)` | The un-scrolled layout box behind `offsetLeft`/`offsetTop`; clamped scrolling (returns `changed` and the clamped offsets, bumping the dirty generation); scroll/client metrics (`scrollWidth`/`scrollHeight`/`clientWidth`/`clientHeight`/`scrollLeft`/`scrollTop`); minimal scroll-into-view returning the scrolled ancestor handles. |
| `domElementFromPoint(x, y)` / `domSetFocus(node \| null)` / `domActiveElement()` / `domHasFocus()` | Host hit testing with scroll translation and clipping (flushes style/layout) and the host focus slot behind `document.elementFromPoint`, `Element.focus()`/`blur()` and `document.activeElement`; `domSetFocus` returns the previous/current handles and whether the previous focus was explicit. `domHasFocus` reports `focused: true` when a GPUI window that rendered the DOM root is the app's active window (`false` headless). |
| `domResizeObserve(node, observerId, box)` / `domResizeUnobserve(node, observerId)` / `domResizeClear(observerId)` / `domResizeTake()` | `ResizeObserver` watches (`box` is `"content-box"` or `"border-box"`; `observe` replies with `hostDriven` true when a GPUI window paints the DOM); `domResizeTake` flushes styles/layout, collects size changes and returns and clears the pending entries (`observer`, `target`, `contentRect`, `borderBoxSize`, `contentBoxSize`, at most one per `(observer, target)` with the latest sizes). |
| `domCanvasOp(canvasHandle, opJson)` / `domCanvasReset(canvasHandle)` | Record one validated 2D canvas operation (`fillRect`/`strokeRect`/`clearRect`/`fillPath`/`strokePath`/`fillText`; `TypeError` for a bad colour, rect, number, path, text or font, `NotSupportedError` for an unknown op or a non-canvas node, `SyntaxError` for malformed JSON) or clear a canvas's display list; both bump the dirty generation so DOM windows repaint. |
| `domCanvasColor(canvasHandle, text)` / `domCanvasMeasureText(canvasHandle, text, fontJson)` | Validate a canvas colour with the host parser and return its `[r, g, b, a]` channels (reads, no dirty bump), and measure text at the context font with the host text measure returning `{ width }`. |
| `domEditorSelection(node)` / `domEditorSetSelection(node, start, end, backward)` / `domEditorTextChanged(node)` | The focused editing element's selection (`{ active, start, end, backward, length }`, UTF-16 offsets; other nodes report `active: false`, `0..0` and their text length), a clamped selection assignment (`active: false` no-op when `node` is not the editing element; a change bumps the dirty generation) and the model resync after JS wrote `value`/`defaultValue` (takes the DOM text, caret at the end). The host also calls the JS global `__korvid_dom_editor_apply(payloadJson)` per edit (see the text-editing bullet). |

Every `dom*` function returns the JSON envelope `{"ok": true, ...}` on success
and `{"ok": false, "error": {"name": "...", "message": "..."}}` on failure;
the `"korvid/dom"` wrappers turn a failed envelope into a thrown
`DOMException(message, name)`. An unknown or stale node handle is a
`NotFoundError` naming the handle, never a panic.

Binary asset data crosses the JSON bridge as base64 text because the pinned
Slag callback surface has no ergonomic way to hand a Rust-owned buffer to a
JS caller. The prelude decodes the base64 with its own small implementation
(this Slag pin has no `atob`/`TextDecoder`; the prelude now installs web
basics when absent, but the asset path keeps its private decoder so a script
replacing those globals cannot break asset loading), and
`assets.read`/`assets.readText` turn a `null` reply into a "not in the snapshot"
error naming the path.

Window state is cached from the live `Window` when `openWindow` resolves and on
every `JsView::render`, because native callbacks run inside Slag without a
`&mut App`. `windowInfo` answers the handle getters from that cache; the window
title is tracked from options and `setTitle` (GPUI's `window_title()` is
macOS-only).

Clipboard reads are snapshots: the host reads the platform clipboard before
each entry into JS (initial launch, event/focus dispatch, timer wake, window
open resolution and each render). `writeText` queues the write for when JS
returns and updates the snapshot immediately so a later `readText()` in the same
turn sees the new text.

Web Storage is app-scoped (ADR 020) and capability-gated by
`[capabilities] storage`. `localStorage` keeps an in-memory string map and
writes it synchronously to `storage.json` under the configured directory
(versioned JSON); `sessionStorage` is memory-only and lasts the run. Both
areas are carried across a development reload. With storage disabled the
prelude globals still exist, but every method throws an `Error` naming the
capability. `Storage` methods coerce keys/values with `String(...)` (symbols
throw a `TypeError`), expose `getItem`/`setItem`/`removeItem`/`clear`/`key` and
a `length` getter; named property access is not implemented.

Network access is capability-gated by `[capabilities] net` (ADR 021). The
prelude installs `fetch`, `Headers`, `Request` and `Response` in every realm;
when disabled or outside the host allowlist, `fetch` returns a rejected
`TypeError` before any transport or socket work. URLs must be absolute and use
`http`/`https`. Request bodies accept strings, `URLSearchParams`,
`ArrayBuffer` and `ArrayBufferView` (no `Blob`/`FormData`/streams); response
bodies are buffered (no `ReadableStream`) and exposed through `text()`, `json()`,
`arrayBuffer()`, `bytes()` and `clone()`. Redirects are followed up to 10 hops
in the Korvid network layer, with the capability re-checked on every hop and
Fetch method rewrites on 301/302/303; `redirect: "error"` rejects and
`redirect: "manual"` returns the raw redirect response. Both request and
response bodies are capped at 64 MiB. There is no origin/CORS, cookie jar, HTTP
cache or proxy emulation, and `AbortSignal` aborts reject promptly through
`fetchAbort` (an in-flight blocking exchange finishes in the background and is
discarded).

`fetchStart` queues a `FetchJob` in host state; `process_effects_app` runs it on
a GPUI background worker and delivers the pre-encoded result to the UI thread
via `globalThis.__korvid_fetch_settle(id, resultJson)`, while headless settling
runs the injected transport synchronously. Pending request ids are tracked in
host state so aborted or reload-abandoned completions are dropped. Tests inject
a deterministic transport with `HostBuilder::net_transport(Arc<dyn
NetTransport>)`; the default `ureq` transport is lazily constructed only when
the capability is enabled and follows no redirects itself. A request JSON
carries `method`, `url`, `headers` (`[name, value]` pairs), base64 `body` and
`redirect`; a response result carries `status`, `statusText`, `url`,
`redirected`, `headers` pairs and base64 `body`, or `{ error: { kind, message } }`.

Animation frames are queued in the prelude; the first pending callback calls
`requestFrame()`. The host then runs `__korvid_animation_frame(timestamp)`
before drawing the next GPUI frame (`Window::on_next_frame`), with a 16 ms
timer fallback so a closing or idle window cannot stall animations. Each
headless `render` advances one frame, and the timestamp uses the same monotonic
clock as `performance.now()`.

GPUI takes a window out of `App::windows()` while it is being updated, which is
where event handlers run. Window actions and re-render notifications issued from
a handler are therefore deferred with `cx.defer`, to be retried once the update
finishes (a window that actually closed is dropped by the close observer first,
so the retry is a no-op). Externally closed windows are detected through
`App::on_window_closed`: the host drops the window's focus handles and
subscriptions and calls `globalThis.__korvid_window_gone(windowId)`, which runs
effect cleanups and forgets the window's frames and handlers on the JS side.
`window.close()` forgets the window immediately on the JS side; the host call is
idempotent.

## State model

Korvid offers two layers deliberately, so simple widgets and shared state both
feel natural.

1. **Component-local state** (`useState`, `useReducer`, `useRef`, `useMemo`,
   `useCallback`, `useEffect`, `createContext`/`useContext`). This mirrors
   React and rlx's per-path slots. Slots are keyed by the component's position
   in the tree, with `key` (on `h()` props or `.key()` on elements) resolving
   sibling identity. Hooks must be called unconditionally during a component's
   render; calling one outside a render throws a clear JS error.
2. **Shared state** (`createEntity(initial, { key? })`). An `Entity<T>` is an
   observable cell with `get/set/update/subscribe`. Reading `get()` during a
   render records a dependency on the rendering component; `set`/`update`
   marks dependent components dirty and schedules their windows to re-render.
   This is the GPUI-entity idea in JS form: a single source of truth passed
   around by prop or closure without global variables. An optional `key` opts
   the entity into state-preserving development reload: its data-only value
   crosses the realm swap, while an unkeyed entity resets. Keys are unique per
   realm and intended for module-scope entities (see `docs/hot-reload.md`).

`useEffect` runs after the tree commits (after a render returns and the GPUI
element tree is built). Cleanups run before the next effect when deps change
and on unmount, when the component path disappears from the tree. Effects
should be treated as fire-and-forget: do not rely on running during GPUI's
prepaint.

Re-rendering is scheduled through GPUI: state updates call the host to
`Entity<JsView>::update(cx, |_, cx| cx.notify())` for each affected window.
Updates made during one JS turn are coalesced into a single notify, so a batch
of `set` calls produces one render.

## Event loop and threads

Everything that touches Slag, GPUI or DOM-like state runs on GPUI's UI thread.
Input callbacks run synchronously inside a GPUI event; a long JS handler blocks
the frame, so expensive work must be chunked (or moved to a worker thread).
`node:worker_threads` (ADR 032) runs a worker script on its own OS thread with
a fresh Slag realm, stock bridge and 8 MiB stack, exchanging copied messages
through the host pump; workers are realm-scoped, run from source or compiled
snapshot bundles, may spawn nested workers (worker ids are process-global in
the shared port hub) and are terminated on dev reload. Port messages copy the
structured-clone subset, can transfer `MessagePort`s and `ArrayBuffer`s (the
sender's buffer is detached via `ArrayBuffer.prototype.transfer`), share
`SharedArrayBuffer` memory across worker realms in the same process (the
sender's block rides with the message and the receiver gets a new JS SAB over
the same storage, so `Atomics` and `structuredClone` share memory; worker
realms may block in `Atomics.wait`), and `receiveMessageOnPort` dequeues a
pending message synchronously. Worker
entries may be bundle modules, `data:` URLs or `eval: true` inline sources
(compiled builds compile the inline source into the restored realm), and
`resourceLimits.stackSizeMb` sizes the worker thread stack,
`resourceLimits.maxOldGenerationSizeMb` sets Slag's max-old-space heap ceiling
(worker execution terminates with an error when exceeded) and
`resourceLimits.maxYoungGenerationSizeMb` sets the young-generation byte
ceiling that paces minor collections (`codeRangeSizeMb` is accepted but not
enforced). One shared
reader thread
fans `process.stdin` chunks out to realms that started consuming stdin.
`node:child_process` runs children as OS processes with pipe stdio and, for
`fork`, an IPC channel (a mode-0600 Unix domain socket in the temp directory on
Unix, a named pipe on Windows, with a random token handshake). A
fork child boots a fresh realm from the same bundle, evaluates the requested
module, and pumps its IPC queue in a headless loop until the channel closes or
no referenced work remains; its structured clone subset covers primitives,
arrays, plain objects, Date/RegExp/Error with `cause`, Map/Set and binary
views (including `DataView`) as base64, preserving shared references and
cycles; `SharedArrayBuffer` is rejected with `DataCloneError` and `sendHandle`
throws `ERR_INVALID_HANDLE_TYPE` (no transferables for fork IPC). Async
`exec`/`execFile`
honor `maxBuffer`, `timeout`, `killSignal`, `encoding` and an `AbortSignal`;
a timeout, `maxBuffer` overflow or abort signals the child's process group on
Unix (on Windows the child's job object), so a command the shell forked
instead of exec'ing dies too.
`spawnSync`/`execFileSync`/`execSync` run inline on the
calling realm's thread and block it until the child exits; use them from tests,
worker threads or fork children rather than the main UI realm. Spawning, fork
and the sync variants are gated by `[capabilities] process`.
The `fetch` transport is the one other off-thread operation: only its Rust HTTP
exchange and JSON/base64 preparation run on a background worker, and the Slag
promise is settled after returning to the UI thread through
`__korvid_fetch_settle`.

Slag's `Context` has its own promise and timer queues (`setTimeout`,
`setInterval`, `queueMicrotask`, promises). The host keeps them alive:

- After every entry into JS (startup, event dispatch, timer wake), run
  `context.run_jobs()`.
- Ask `context.next_timeout_ms()` for the next deadline and schedule a GPUI
  foreground task (`cx.spawn` + `foreground_executor().timer(duration).await`)
  that re-enters JS, drains jobs and reschedules. Pending promise jobs without a
  timer are drained immediately after the current entry.
- GPUI tasks that must resolve JS promises (e.g. `openWindow`) capture the
  promise capability and settle it after `cx.update` on the main thread.

This gives normal JS `await`/`Promise`, `setTimeout` and `setInterval` inside
components and handlers without exposing GPUI's executor to JS in v1.

## Styling, units and colour

- Lengths accept plain numbers (pixels) and the explicit `px()`, `rem()`,
  `relative()`/`percent()` and `auto` helpers. The converter maps `auto` only
  where GPUI permits it (sizing/inset/margins) and rejects it in padding/gap.
- Colours are `Hsla`/`Rgba` values constructed with `rgb(0xRRGGBB)`,
  `rgba(0xRRGGBBAA)`, `hsla()`, named helpers, or `.withAlpha()`/`.withOpacity()`.
- Style keys map directly to `StyleRefinement` fields rather than calling the
  builder methods one by one; this keeps conversion in Rust a single table and
  makes invalid values report the offending element path and property.
- `hover/active/focus/focusVisible/groupHover` take a `StyleRefinement` callback.
  The prelude applies the callback to a temporary style object, and the Rust
  converter turns that record into GPUI's `StyleRefinement` closure. `group`
  names a hover group (`div().group("card")`) that descendants reference with
  `.groupHover("card", s => ...)`.
- The root element supplies a theme-less default: an opaque window paints a
  white background behind the app when the root sets no `bg`, and text defaults
  to black. This keeps apps identical across platforms (GPUI clears opaque
  windows white on Windows and black on macOS); transparent and blurred
  windows leave the default background clear.
- v1 covers the subset in the d.ts: flex layout, spacing/sizing, borders,
  radii, shadows, text, opacity, overflow, scroll containers, cursor, and
  custom painting. Grid templates, gradients, transforms and animations are
  future additions; the d.ts is the place they will appear.

### Custom painting

`canvas({ paint(bounds, painter, ctx) { ... } })` exposes GPUI's `paint_quad`
and `paint_path` through `painter.paintRect` and `painter.paintPath`.
`path()` mirrors GPUI's `PathBuilder` (`moveTo`, `lineTo`, quadratic
`curveTo`, `cubicBezierTo`, `close`, `build`). Canvas is paint-only in GPUI,
so event handling is done by wrapping it in a `div()`; bounds and path
coordinates are window coordinates, as in GPUI.

During GPUI's paint pass the converter calls
`globalThis.__korvid_paint_canvas(handlerId, boundsJson)`. The prelude looks up
the paint callback, invokes it with the canvas bounds and a recording
`painter`, and returns a JSON array of operations: `rect` (bounds plus
background, border colour, border widths and corner radii) and `path` (bounds,
recorded path commands and a colour). The converter decodes each operation and
paints it. A paint callback that throws, or an operation with malformed
bounds, style, path or colour, is logged as a canvas paint error and skipped
rather than panicking the host; unknown commands and missing coordinates are
reported the same way. The paint callback receives the current `{ app, window }`
handles as its third argument.

## Assets and WebAssembly

- Every file in the snapshot is available by project-relative logical path
  through `assets.read(path)`, `assets.readText(path)`, `assets.has(path)` and
  `assets.list()`.
- `img(path)` and `svg(path)` resolve through a GPUI `AssetSource`
  implementation backed by the same snapshot bytes, so images and icons are
  embedded in the executable without extraction. With the `kit` feature, the
  bundled Lucide icon set (`icons/*.svg`) is a second source behind project
  files (see `"korvid/kit"` above). `img()` and `svg()` without a path can
  instead load from a path on disk (`externalPath`) or inline bytes
  (`data`, for example `assets.read("icons/check.svg")` or a downloaded image).
  Remote image URLs are not fetched by `img()` itself.
- `.wasm` files are registered as `ModuleSourceKind::Bytes` modules and can be
  imported directly (npm package `.wasm` subpaths too, for example
  `import onig from "vscode-oniguruma/release/onig.wasm"`):
  ```js
  import addBytes from "./add.wasm";
  const { instance } = await WebAssembly.instantiate(addBytes);
  ```
  Slag's WebAssembly engine and JS API (`WebAssembly.*`) are compiled into the
  native runner (compiled wasm bodies enabled by default on native targets).
  `assets.read("add.wasm")` returns the same bytes for code that prefers not to
  import them as a module. A `new WebAssembly.Memory` descriptor's `maximum` is
  checked against the wasm32 2^16-page bound while `initial` (and a shared
  memory's up-front maximum) must fit the host's ArrayBuffer limit.
- JSON and text files can be imported with Slag's module kinds (`Json`, `Text`),
  and are also readable as assets.

## Errors and diagnostics

- JS exceptions thrown during render or event dispatch are caught at the host
  boundary. The host prints the JS stack (source paths are the project-relative
  snapshot paths) and an error source location. They never panic the Rust host.
- A failed development reload keeps the previous realm running and shows an
  in-window error overlay at the bottom of each window; the next successful
  reload clears it. An uncaught render error replaces the view with the
  render-error element.
- Invalid style/event conversions report the element path, property name and
  offending JS value. Missing assets and unresolvable imports produce explicit
  errors naming the specifier and importer.
- `console.log`/`warn`/`error` route through `HostCallbacks` to the terminal;
  the runner also surfaces unhandled promise rejections.
- A `JsView`'s first render is where missing `main` exports and component
  contract errors are surfaced clearly.

## Implementation notes on the pinned Slag rev

- `slag::Context` already provides the embedding surface needed here:
  `eval`, `compile_module`, `add_module_source`, `compile_module`/`instantiate_module`/
  `evaluate_module`, `register_fn`, `create_function`, `create_object`,
  `define_accessor`, `promise_capability`/`promise_then`/`promise_settle`,
  `run_jobs`/`drain_jobs`, `next_timeout_ms`, `install_process_argv`,
  `install_fs_in` and the wasm compile/instantiate helpers.
- `HostFn` is `Fn(&FunctionCall) -> Result<JsValue, JsError> + 'static` and the
  engine is single-threaded, so host state is `Rc<RefCell<...>>`; there is no
  cross-thread sharing. Callbacks must not flush/re-enter the engine in ways
  that double-borrow the host state; event and job pumps keep entries
  serialized.
- Persistent JS values held across callbacks (component functions, listener
  tables) are kept in a JS-side registry rooted through the realm's global
  object, keyed by numeric handles. Rust holds only ids; this avoids relying on
  a Rust-side GC root for every callback and keeps the ABI simple.
- The JS prelude is included with `include_str!` into the `korvid` crate; the
  d.ts is not compiled into the binary, only shipped with the CLI and used by
  the type-check tests.

## Testing and enforcement

1. **API surface test**: a Rust/JS test loads the installed `"korvid"` module
   and asserts its exports are exactly the names declared by the d.ts (a
   checked-in name list, or names parsed from the d.ts in a test).
2. **Type-check fixture**: a small `.ts` fixture importing `"korvid"` is
   compiled with `tsc --noEmit` against `types/korvid.d.ts` in CI. This catches
   missing methods, wrong return types and accidental `any` leaks.
3. **Headless tree tests**: the JS prelude is backend-agnostic, so component/hook
   tests run through Slag without GPUI. `korvid::Headless` is the vnode test
   renderer: `Headless::launch(bundle)` runs the real host and prelude with no
   GPUI window, `render(window_id)` returns the element description JSON and
   runs the effects and jobs of a frame, `dispatch`/`click` invoke handler ids
   with contract payloads, and `app.openWindow` resolves immediately with a
   synthesized window whose title and geometry come from the options. Window
   actions update the cached window state (`setTitle`, `close`, activation),
   while focus/blur and live GPUI routing stay in the GPUI integration tests.
   The JS-facing half of the same renderer is the built-in `"korvid/test"`
   module (`test`, `expect`, `render`, `dispatch`), run by `korvid test` through
   the host runner (ADR 011); its contract lives in `types/korvid.d.ts` beside
   `"korvid"`. Test views also expose `materializeList` for virtualized
   `uniformList` rows.
4. **GPUI integration tests**: a small fixture app uses GPUI's `test-support`
   headless platform to open a window, render, click and verify state; this
   exercises the converter, ids, event dispatch and job pump.
5. **Example apps**: `examples/counter`, `examples/typescript` (typed counter
   with a `.test.ts` suite), `examples/assets` (images, SVG,
   `assets.readText` and canvas painting), `examples/input` (controlled text
   input and submit), `examples/list` (virtualized `uniformList` with
   accessibility) and `examples/kit` (Chart, Table, Tree and CodeEditor kit
   components) and `examples/dock` (DockArea panels with `onLayout`) are built
   by CI in both CLI modes; the assets fixture is
   also rendered and clicked through `Headless`, and the counter, input, list,
   kit and host fixtures carry `korvid test` suites (`tests/*.test.js`). The input,
   list and assets/interaction paths are driven through real GPUI test windows
   (`text_input_focuses_edits_and_submits`,
   `text_input_handles_uncontrolled_selection_and_disabled_fields`,
   `uniform_list_virtualizes_rows_and_keeps_item_state`) and the accessibility
   props through
   `accessibility_properties_reach_the_accesskit_tree`.

## Milestones

| Milestone | Scope |
|---|---|
| **M0 — spike** | `korvid` crate with host bootstrap, prelude `"korvid"` module, `main(app)`, `div/vFlex/hFlex`, text children, basic style subset, `onClick`, `useState`, one window, job pump, `console.log`, d.ts skeleton. |
| **M1 — core API** | Full d.ts style surface, `h()` components, `key`/ids, `Entity`, hover/active/focus/groupHover, focusable + key events, `App`/`Window` handles, `openWindow` promise, `useEffect`/context. |
| **M2 — assets & paint** | Snapshot asset source, `img`/`svg`, `text` helper, canvas + path builder, effects cleanup, error reporting, headless test renderer, API surface tests, example apps. |
| **M3 — rich apps** | Single-line text input (IME + clipboard + selection), accessibility props, virtualization (`uniformList`), actions/keymaps, animations (GPUI `Animation`), menus/dialogs/notifications, drag & drop, DevTools via Slag's inspector/CDP. Single-line input, accessibility props/actions and `uniformList` have landed; the rest remain. |

## Open questions

- Multi-line text input (`textarea`), word navigation, undo/redo, composition
  underlines and controlled selection are follow-ups.
- Whether to expose `Application` configuration (quit mode, asset source
  overrides) to JS or only through the full-mode Rust host.
- When remote image URLs should be supported by `img()`/`svg()` (v1 resolves
  snapshot assets only).
