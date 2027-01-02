# DOM/CSS target probe: real packages against `"korvid/dom"`

Probe date: 2027-01-02. This note records what the shipped DOM/CSS layer
(ADR 030 phases 1-3, [`dom-layer.md`](dom-layer.md)) actually lacks when real
browser-oriented target packages touch it. It is the evidence for phase 4's
slice order, not a plan of its own.

**Observed** means the exact error/output/stack was produced in this run;
**inferred** means it was read from the package sources (file:line given)
without the failure being reached. The probe is the oracle for "what breaks";
[ADR 030](adr/0030-dom-css-compatibility-layer.md) is the oracle for "what is
the target".

## Method

Environment: Windows 11, Git Bash (`sh`), `x86_64-pc-windows-msvc`,
Rust 1.100.1, Node v24.12.0, npm 11.7.0, debug CLI `target/debug/korvid.exe`
(`korvid 0.1.0`) built from `e1075690`, starting tree clean except untracked
`slag/` (not touched). The npm registry was reachable (`npm ping` → `PONG`),
so `korvid install` fetched the tarballs below; no fallback package was needed
and nothing came from the local npm cache.

Probe projects live under `scratch/dom-probe/` (gitignored scratch evidence,
never committed). Each is an `examples/*`-shaped project with `korvid.toml`,
`src/main.js` importing `"korvid/dom"` and returning `domView()` in its window,
and `tests/*.test.js`. Commands were run from the project directory:

```sh
cd scratch/dom-probe/<package>
../../../target/debug/korvid.exe install
../../../target/debug/korvid.exe check
../../../target/debug/korvid.exe test [--filter <text>]
```

Layout:

```
scratch/dom-probe/
  xterm/                       @xterm/xterm 6.0.0 + @xterm/addon-fit 0.11.0
    korvid.toml
    src/main.js                imports "korvid/dom" + Terminal/FitAddon
    tests/xterm.test.js        constructs and opens a terminal
    tests/probe.test.js        reads the DOM/window/global surface
    tests/shim.js              scratch-only navigator.language shim
    tests/shim2.js             shim + Element.prototype.ownerDocument shim
    tests/xterm-shim.test.js   open after the navigator shim
    tests/xterm-shim2.test.js  open after both shims
  monaco/                      monaco-editor 0.58.0
    korvid.toml
    src/main.js                imports "korvid/dom" + monaco-editor
    tests/monaco.test.js       creates an editor
```

The shims are scratch-only diagnostic steps to reveal successive failures;
none of this was added to the repository or to the packages.

## Results

| Package | Setup | `korvid install` | `korvid check` | Headless runtime (`korvid test`) | First exact blockers |
|---|---|---|---|---|---|
| **`@xterm/xterm` 6.0.0** (+ `@xterm/addon-fit` 0.11.0) | ESM `lib/xterm.mjs` (344,970 B), CJS `lib/xterm.js` (488,663 B); npm unpacked 5,921,599 B; addon-fit ESM is 1,967 B. | `installed 2 packages (2 downloaded, 0 cached); wrote korvid.lock` — no warnings. | exit 1: build-time evaluation of `navigator.userAgent` hits a host bridge call. | Load fails on `navigator.language` (`TypeError: Cannot read properties of null`); with a scratch shim `new Terminal()` constructs and `terminal.open(container)` fails on missing `Element.ownerDocument`; with an `ownerDocument` shim too, `open` fails on missing `document.createDocumentFragment`. | (1) build-time host call in the `navigator.userAgent` getter; (2) `navigator.language`; (3) `Element.ownerDocument`; (4) `document.createDocumentFragment`; then the window/Selection/CSS/observer gaps listed below. |
| **`monaco-editor` 0.58.0** | 80,070,496 B unpacked / 1,913 files; `esm/` is 1,353 `.js` files (29,190,345 B) + 100 `.css` files (255,152 B); `package.json` has `exports` and `module` but **no `"type": "module"`**. | `warning: optional package \`@types/trusted-types@2.0.7\` was skipped: dependency store error for \`@types/trusted-types@2.0.7\`: invalid package archive: package \`@types/trusted-types@2.0.7\`: entry \`trusted-types/\` is not under the npm \`package/\` root` then `installed 4 packages (4 downloaded, 0 cached, 1 optional skipped); wrote korvid.lock`. | exit 1: `node_modules/.korvid/monaco-editor@0.58.0/node_modules/monaco-editor/esm/vs/index.js:1:1: Cannot use import statement outside a module`. | `korvid test` stops at the same check error before tests run; no DOM/CSS behaviour observed. | (1) module model: ESM `.js` reached through `exports` import conditions is classified CommonJS; (2) static inventory: 135 CSS `import` statements, 107 dynamic `import()`, 6 `require()`, 9 `define()`, AMD `min/` build, Shadow DOM/innerHTML/Workers. |

### `@xterm/xterm` 6.0.0 — exact steps and outputs

`korvid install`:

```
installed 2 packages (2 downloaded, 0 cached); wrote korvid.lock
```

`korvid check` (exit 1):

```
error: evaluating `src/main.js`: Error: korvid: process.versions is not available while modules evaluate at build time; move host calls into a component, effect or event handler
    at <anonymous>:156:21
    at get userAgent (korvid:3055:33)
    at <anonymous> (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:45:2561)
```

Cause (observed): module evaluation is host-free (ADR 017), and the prelude's
`navigator.userAgent` getter calls `bridge().processVersion()`
(`crates/korvid/src/prelude.js:3053-3057`). xterm's top-level platform
detection reads `navigator.userAgent` (`xterm.mjs:45:2561`), so `korvid check`
cannot compile it. At **runtime** the same read succeeds
(`navigator.userAgent === "Korvid/0.1.0"`).

`korvid test` at runtime, before any shim (exit 1):

```
test: 1 test file(s), in-process host
korvid: unhandled promise rejection: Cannot read properties of null
FAIL tests/xterm.test.js > (load)
  test module `tests/xterm.test.js` failed to evaluate: TypeError: Cannot read properties of null
1 test in 1 file: 0 passed, 1 failed
```

Isolated with a probe (observed): `navigator.language` is `undefined` and
`navigator.language.toLowerCase()` throws `TypeError: Cannot read properties of
null` (Slag's message for a property read on `undefined`). xterm's top-level
platform detection does exactly that:

```js
Ir=globalThis._VSCODE_NLS_LANGUAGE||Nt,Tr=navigator.language.toLowerCase(),bo=Tr
```

(`xterm.mjs:45`, in the `typeof navigator == "object"` branch; xterm takes that
branch because `process.versions` has keys `korvid,napi` and no `node`, so
`xe` stays undefined). `navigator.platform` exists (`"Win32"`);
`navigator.maxTouchPoints` does not.

With a scratch `navigator.language` shim (`tests/shim.js`), xterm evaluates and
`new Terminal({ cols: 80, rows: 24 })` constructs. `terminal.open(container)`
throws (observed):

```
XTERM_PROBE={"terminalCtor":"function","constructed":true,"error":"TypeError: Cannot read properties of null","stack":"TypeError: Cannot read properties of null //     at open (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs) //     at open (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:51:39751) //     at <anonymous> (tests/xterm-shim.test.js:16:14) //     at <anonymous> (korvid:9369:22)"}
```

The inner `open(e)` does `this._document=e.ownerDocument` and then
`this._document.createElement("div")`; `Element.ownerDocument` is `undefined`
(observed in `tests/probe.test.js`). With a scratch `Element.prototype`
`ownerDocument` getter too (`tests/shim2.js`), `terminal.open(container)` fails
on the next missing API (observed):

```
XTERM_PROBE2={"constructed":true,"error":"TypeError: undefined is not a function","stack":"TypeError: undefined is not a function //     at open (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:51:19098) //     at open (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:51:39751) //     at <anonymous> (tests/xterm-shim2.test.js:15:14) //     at <anonymous> (korvid:9369:22)"}
```

`xterm.mjs:51:19098` is `let i=this._document.createDocumentFragment();`;
`document.createDocumentFragment` is `undefined` (observed).

Observed DOM/window/global surface in a `"korvid/dom"` realm (from
`tests/probe.test.js`, `korvid test`):

- `window` is the `DomWindow` wrapper (`document.defaultView === window` is
  true). Defined on it: `document`, `innerWidth`/`innerHeight`,
  `getComputedStyle`, `addEventListener`/`removeEventListener`/`dispatchEvent`.
  **Undefined** on `window`: `requestAnimationFrame`, `cancelAnimationFrame`,
  `setTimeout`, `setInterval`, `clearTimeout`, `clearInterval`,
  `devicePixelRatio`, `matchMedia`, `getSelection`, `postMessage`, `open`,
  `localStorage`, `sessionStorage`, `queueMicrotask`, `ResizeObserver`,
  `MutationObserver`, `IntersectionObserver`, `HTMLElement`, `location`,
  `screen`, `history`, `visualViewport`, `parent`/`self`/`top`.
- `document` has `elementFromPoint`; **undefined**: `hasFocus`,
  `queryCommandSupported`, `fonts`, `getSelection`, `createDocumentFragment`,
  `createElementNS`, `createEvent`, `currentScript`, `readyState`,
  `visibilityState`.
- `Element` warnings: `ownerDocument` **undefined**; also undefined:
  `closest`, `append`, `replaceChildren`, `insertAdjacentHTML`, `dataset`,
  `cloneNode`, `compareDocumentPosition`, `innerHTML`, `outerHTML`,
  `setAttributeNS`/`getAttributeNS`/`removeAttributeNS`. Present:
  `remove`, `contains`, `matches`, `classList.*`, `style.setProperty`,
  `style.cssText`.
- `globalThis` defines `getComputedStyle`, `ResizeObserver`,
  `MutationObserver`, `requestAnimationFrame`, `performance`, `atob`/`btoa`,
  `TextDecoder`/`TextEncoder`, `queueMicrotask`, `structuredClone`.
  **Undefined** globally: `getSelection`, `Selection`, `Range`, `matchMedia`,
  `IntersectionObserver`, `devicePixelRatio`, `Image`, `HTMLCanvasElement`,
  `CanvasRenderingContext2D`, `KeyboardEvent`, `MouseEvent`, `ClipboardEvent`,
  `WheelEvent`, `PointerEvent`, `InputEvent`, `DragEvent`, `DOMRect`,
  `DOMParser`, `CSS`, `OffscreenCanvas`, `screen`, `location`, `history`,
  `visualViewport`.

API inventory from reading `lib/xterm.mjs` (inferred unless observed above),
with `xterm.mjs` line:column where useful:

| API / feature | Use in xterm | State in `"korvid/dom"` |
|---|---|---|
| `navigator.userAgent` at module eval | top-level platform detection (`xterm.mjs:45:2561`) | runtime works; **build-time host call** (observed check failure) |
| `navigator.language`, `navigator.maxTouchPoints` | top-level platform detection (`Tr=navigator.language.toLowerCase()`) | missing (**observed** runtime load failure) |
| `Element.ownerDocument` | `open(e)` gets the document from the container; 18 uses incl. `ownerDocument.defaultView`, `.body`, `.documentElement`, `.addEventListener`, `.hasFocus` | missing (**observed** `open` failure) |
| `document.createDocumentFragment` | `open(e)` builds the viewport/screen/helper subtree in a fragment | missing (**observed** next `open` failure) |
| `document.createElementNS`, `document.createEvent` | emmet helper (`Ho`), gesture events (`newGestureEvent`) | missing |
| `document.hasFocus` | `CoreBrowserService._isFocused` | missing |
| `document.queryCommandSupported` | clipboard capability probe (`aa.clipboard.writeText`) | missing (guarded, soft) |
| `document.getSelection()` / `Selection` / `Range` | selection service (`_handleSelectionChange`, `SelectionService`) | missing |
| `window.requestAnimationFrame` / `cancelAnimationFrame` | scheduler, refresh callbacks, scroll sync, decorations | missing **on `window`** (global exists; xterm calls `window.requestAnimationFrame` via `_coreBrowserService.window`) |
| `window.setTimeout`/`clearTimeout`/`setInterval`/`clearInterval` | render debounce, mouse drag timers, splash/timeouts | missing on `window` (global timers exist) |
| `window.devicePixelRatio` | `DprMonitor` (`_screenDprMonitor`) | missing |
| `window.matchMedia` + MediaQueryList `change` | standalone/display-mode detection (`typeof fe.matchMedia == "function"` guard, `xterm.mjs:45`) | missing; silently disabled |
| `window.IntersectionObserver` property | `_registerIntersectionObserver` (`"IntersectionObserver" in window` guard) | missing; silently disabled |
| `window.getComputedStyle` | `@xterm/addon-fit` (`proposeDimensions`) and helpers | present on `DomWindow` |
| `window.open` (+ `confirm`) | link activation (`Ol`) | missing |
| `MutationObserver` | `LinkProvider` / mutation tracking | present globally |
| `ResizeObserver` | not used by xterm itself | present globally; fixed chaining for descriptor targets (below) |
| `<style>` injection (`textContent`) | scrollbar slider rules and the terminal's internal style element | supported (`<style>` drives cascade) |
| CSS `@keyframes` | cursor blink (`blink_underline_*`, `blink_bar_*`, `blink_block_*`) | omitted (no animations; parser drops) |
| CSS `box-shadow`, `outline`, `transition`, `user-select`, `pointer-events`, `letter-spacing`, `opacity` (unapplied), `display: inline` (in `css/xterm.css`), `position: fixed` | `css/xterm.css` and injected rules | see phase-2/3 limitations: no shadows/outlines/animations, `opacity` unapplied, `pointer-events` absent, `user-select` absent, `letter-spacing` unsupported, `display: inline` parsed but layout is block/inline-block/flex only, `position: fixed` absent |
| Canvas 2D | overview-ruler `<canvas>` and `getContext("2d")`; a `createLinearGradient` feature probe inside `try/catch` (`xterm.mjs` color utils); `OffscreenCanvas(100,100)` + `measureText("W")` requiring `fontBoundingBoxAscent`/`fontBoundingBoxDescent` inside `try/catch` | `<canvas>` + 2D subset exists; `createLinearGradient`/`OffscreenCanvas` missing (both caught, so xterm falls back); `measureText` returns only `{ width }` |
| `<textarea>` helper | `.xterm-helper-textarea`: `value`, `selectionStart`/`End`, `focus`, `setAttribute`, key/input/composition listeners | `<textarea>` editor prototype exists with a host edit model; click caret placement/selection API/drag-select are documented omissions |
| `offsetWidth`/`offsetHeight` | char measurement fallback `<span>` measure element (`_measure`) | implemented (layout-backed) |
| `getBoundingClientRect` / `parentElement` / `contains` / `classList` | scrollbar/scrollable element, gesture handling | implemented |

`@xterm/addon-fit` 0.11.0 (installed in the same project; **inferred** from its
1,967-byte `addon-fit.mjs`): it needs `terminal.open()` to have succeeded, then
reads `terminal.element.parentElement` and calls
`window.getComputedStyle(...).getPropertyValue("width"/"height"/"padding-*")`
on the parent/terminal elements, and `terminal._core._renderService.dimensions`
(`css.cell.width`/`height`). It was never reached in the runtime probe because
the xterm import/open fails first.

### `monaco-editor` 0.58.0 — exact steps and outputs

`korvid install` (exit 0):

```
warning: optional package `@types/trusted-types@2.0.7` was skipped: dependency store error for `@types/trusted-types@2.0.7`: invalid package archive: package `@types/trusted-types@2.0.7`: entry `trusted-types/` is not under the npm `package/` root
installed 4 packages (4 downloaded, 0 cached, 1 optional skipped); wrote korvid.lock
```

`korvid check` (exit 1) for `import * as monaco from "monaco-editor"`:

```
error: node_modules/.korvid/monaco-editor@0.58.0/node_modules/monaco-editor/esm/vs/index.js:1:1: Cannot use import statement outside a module
```

`korvid test` stops at the same error before running the test:

```
error: node_modules/.korvid/monaco-editor@0.58.0/node_modules/monaco-editor/esm/vs/index.js:1:1: Cannot use import statement outside a module
```

Root cause (inferred from `crates/cli/src/packages.rs` and
`crates/deps/src/exports.rs`): the package has no `"type": "module"`, so its
`.js` files are classified CommonJS unless they are reached through the
package's `module` field. `deps::uses_module_field` returns `false` whenever
`package.exports` is present (exports is authoritative), so Monaco's
`exports["."].import` -> `./esm/vs/index.js` is scanned as CommonJS and the CJS
parser rejects the top-level `import` statement.

Subpath probes (observed, both exit 1):

- `import * as monaco from "monaco-editor/esm/vs/editor/editor.main.js"` (the
  `module` field path) fails first at specifier resolution:
  `error: cannot resolve \`monaco-editor/esm/vs/editor/editor.main.js\` for package \`monaco-editor@0.58.0\`: package \`monaco-editor\` entry \`esm/vs/esm/vs/editor/editor.main.js\` was not found`
  (the `exports` wildcard `"./*.js": "./esm/vs/*.js"` rewrites the path; this
  matches the package's export map, so the specifier is not valid under
  `exports`).
- `import * as monaco from "monaco-editor/editor/editor.api.js"` resolves to
  `esm/vs/editor/editor.api.js` and fails with the same module-kind error:
  `error: node_modules/.korvid/monaco-editor@0.58.0/node_modules/monaco-editor/esm/vs/editor/editor.api.js:1:1: Cannot use import statement outside a module`.

Static inventory of `monaco-editor/esm` (inferred, counted from the unpacked
package):

- 1,353 JS files, 29,190,345 bytes of JS; 100 CSS files, 255,152 bytes; 1,913
  files and 80,070,496 bytes unpacked for the whole package (includes `dev/`,
  `min/`, `esm/`, typings).
- 135 static CSS `import` statements (`import './button.css'` etc.), e.g.
  `esm/vs/base/browser/ui/actionbar/actionbar.js` imports `./actionbar.css`.
- 107 dynamic `import(` call sites, 6 `require(` call sites, 9 `define(`
  call sites.
- `min/` build is AMD: `min/vs/index.js` starts
  `define("vs/index",["exports","./index-BVflv2uG",...])` and
  `min/vs/editor/editor.main.js` uses AMD loader plugins
  (`"vs/nls.messages-loader!"`) and worker entries. Reaching it needs an AMD
  runtime loader (explicitly a separate decision per ADR 030).
- Browser/DOM features present in the ESM sources (files referencing each):
  ShadowRoot 18, `attachShadow` 2, `innerHTML` 14, `DOMParser` 2, `dataset` 6,
  `createDocumentFragment` 6, `createElementNS` 3, `ownerDocument` 36,
  `getSelection` 89, `Selection` 239, `createRange` 11, `matchMedia` 5,
  `ResizeObserver` 12, `MutationObserver` 4, `IntersectionObserver` 2,
  `requestAnimationFrame` 4, `devicePixelRatio` 15, `getComputedStyle` 14,
  `queryCommandSupported` 3, `execCommand` 8, `clipboardData` 4,
  `new Worker` 12, `MonacoEnvironment` 5, `getWorker` 6, `FileReader` 1,
  `localStorage` 1, `indexedDB` 1, canvas `getContext(` 22.
- CSS feature counts in `esm/**/*.css`: `@font-face` 1
  (`codicon.css`), `@keyframes` 10, `box-shadow` 25, `user-select` 13,
  `pointer-events` 22, `position: fixed` 4, `display: grid` 2 (diff editor
  styles), `display: inline-block` 23.
- Size itself is a phase-4 concern independent of DOM: at ~29 MB of ESM JS
  plus CSS, a compiled snapshot would dwarf the 3.36 MB KaTeX probe already
  recorded in [`vscode-probe.md`](vscode-probe.md).

Because `korvid check`/`korvid test` stop at the module-kind error, no Monaco
DOM/CSS failure is observed — only the module-model blockers above and the
static inventory.

### After batch 1 (phase 4 batch 1, 2027-01-02)

The small DOM/window slice (build-time-safe `navigator`, `window` delegation,
`ownerDocument`, `DocumentFragment`, `createElementNS`/`createEvent`,
`document.hasFocus` and the document state constants) was implemented and the
probe was rerun with a debug CLI built from the change. No shim was added to
the probe; the existing `tests/shim.js` and `tests/shim2.js` are now no-ops
because `navigator.language` and `Element.prototype.ownerDocument` exist, so
their logged `XTERM_PROBE`/`XTERM_PROBE2` results are the unshimmed behaviour.

`korvid check` (exit 1):

```
error: evaluating `src/main.js`: Error: korvid: process.versions is not available while modules evaluate at build time; move host calls into a component, effect or event handler
    at <anonymous>:160:21
    at get:7695:43
    at <anonymous> (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:45:3012)
```

Observed: the build-time `navigator.userAgent` failure is gone (`xterm.mjs`
line 45 now reads the static constant); the next build-time host call was the
prelude's `process.versions` getter (prelude line 7695). Reading `xterm.mjs`
line 45 shows the only `process?.versions` read there is xterm's Node
environment detection (`typeof process<"u"&&typeof process?.versions?.node=="string"`
around character 3509; the reported stack column 3012 is the compiled span for
the surrounding statement).

**Follow-up (same day): `process.platform`/`arch`/`version`/`versions` made
build-time-safe.** The prelude source now injects the target platform
(`win32`/`darwin`/`linux`), architecture (`x64`/`arm64`/`ia32`) and version
constants alongside the navigator ones (`crates/korvid/src/prelude_source.rs`),
so those four `process` fields are plain data (same values at build time and at
runtime); `process.versions` is a cached object with `korvid` and, when the
bridge is installed, `napi`. `korvid check` then gets past xterm's module
evaluation and fails later, in the compiled-snapshot encoder:

```
error: cannot compile the project into a snapshot: a data view (a data view's
buffer and geometry are not carried yet, and an ordinary object is not what it
is)
```

**Remaining blocker (observed, Slag):** the compiled snapshot cannot carry a
`DataView` (xterm keeps a `DataView` in module-level state); Slag's snapshot
encoder refuses it at `crates/runtime/src/snapshot.rs:2754-2759`. Carrying a
DataView (buffer + byte offset + byte length, like a typed array's buffer) in
the Slag snapshot is the next step before `korvid check` can compile xterm.

**Follow-up (same day): Slag snapshot carries `DataView`.** Slag commit
`15260b56` (`feat(snapshot): carry DataView in the compiled snapshot`, local
until pushed; snapshot format version 4) writes a `DataView` as its own record
(buffer serial, byte offset, fixed byte length or the auto-length flag, plus
the object part) and restores it through a prototype-direct helper. With a
debug CLI built against that Slag revision, `korvid check` in the xterm probe
now succeeds (exit 0):

```
ok: dom-probe-xterm (2 files, snapshot payload 4776655 bytes, 4 test files)
```

The snapshot-payload `DataView` blocker is gone. Headless `korvid test`
behaviour is unchanged (the disk runner compiles modules directly, not via the
snapshot): `open(container)` still stops at `DprMonitor._updateDpr` → missing
`window.matchMedia` (observed above). Monaco's `korvid check` failed earlier,
at module classification (`esm/vs/index.js: Cannot use import statement
outside a module`), unrelated to the snapshot.

**Follow-up (same day): module-model slice — `exports` import conditions.**
The package graph now marks files resolved through a package's `exports`
under an `import`/`module` condition as ESM even without `"type": "module"`
(the `module`-field override's sibling in `crates/deps/src/exports.rs`
`uses_esm_export` / `crates/cli/src/packages.rs` `mark_esm_override`), and
their relative `.js`/`.jsx` imports inherit ESM; `require`-condition targets
and plain string targets stay under the package `type` rule. With the rebuilt
debug CLI, `korvid check` in `scratch/dom-probe/monaco` gets past compilation
and now fails during build-time module evaluation:

```
error: evaluating `src/main.js`: TypeError: Cannot read properties of null
```

The `esm/vs/index.js` classification blocker is gone (observed); this next
error is left for the next slice (inferred: monaco reads a null
`document.currentScript` or similar during module evaluation — not yet
traced). xterm `korvid check` is unchanged and still passes.

**Follow-up (same day): matchMedia slice — `window.matchMedia`.**
`window.matchMedia(query)` and `MediaQueryList` are now provided by
`"korvid/dom"` (`crates/korvid/src/dom_module.js`): `media`/`matches`,
`onchange`, `addEventListener("change")`, legacy `addListener`/`removeListener`,
`matches` evaluated against the host viewport (1:1 CSS px, dpr 1) for a
supported query subset (comma lists, `not`/`only`, media type `all`/`screen`,
`width`/`height` min/max in px, `orientation`, `resolution` and the legacy
`-webkit-*-device-pixel-ratio`, `prefers-color-scheme`; unknown features match
nothing), `change` dispatched only when `matches` flips. Headless `setViewport`
syncs synchronously; GPUI prepaint calls back into JS when the window viewport
changed (only after the first `matchMedia` raises `domMediaQueryWatch`, so a
window without media queries never calls into JS). `matchMedia` is
build-time-safe: while the build stubs are active it evaluates against the
host's default 800×600 viewport without touching the bridge, the watch is
registered on the first runtime use (`ensureDocument` or a later call), and
the list is re-evaluated against the real window viewport on first render
(`module_top_level_match_media_compiles_and_syncs_to_the_runtime_viewport`
conformance test). Not included: `@media` in the CSS cascade, boolean/range
features, and `MediaQueryList` as a global constructor.

With the rebuilt debug CLI, `scratch/dom-probe/xterm` headless `korvid test`
now gets `Terminal.open()` and `write()` through (exit 0, 4 files, 4 passed):

```
XTERM_PROBE={"terminalCtor":"function","constructed":true,"opened":true,"wrote":true}
XTERM_PROBE2={"constructed":true,"opened":true,"wrote":true}
```

The previous `XTERM_PROBE` failure (`_updateDpr` → `matchMedia` undefined) is
gone. `korvid check` in the same probe still passes (payload grew with the
`korvid/dom` module change):

```
ok: dom-probe-xterm (2 files, snapshot payload 4833525 bytes, 4 test files)
```

Monaco is unchanged (`evaluating src/main.js: TypeError: Cannot read
properties of null` at build-time module evaluation). The DOM wrapper surface
probe still reports the same gaps listed below.

`korvid test` (exit 0, 4 test files, 4 passed):

```
XTERM_PROBE={"terminalCtor":"function","constructed":true,"error":"TypeError: undefined is not a function","stack":"TypeError: undefined is not a function //     at _updateDpr (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:47:36245) //     at gs (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:47:35541) //     at Jr (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:47:34366) //     at createInstance (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:49:16485) //     at open (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:51:20316) //     at open (node_modules/.korvid/@xterm/xterm@6.0.0/node_modules/@xterm/xterm/lib/xterm.mjs:51:39751) //     at <anonymous> (tests/xterm-shim.test.js:16:14)"}
```

Observed headless progression since the earlier probe:

1. `navigator.language` no longer fails module evaluation (static `"en-US"`).
2. `new Terminal({ cols: 80, rows: 24 })` constructs (`constructed: true`).
3. `terminal.open(container)` gets past `e.ownerDocument`,
   `this._document.createElement(...)` and
   `this._document.createDocumentFragment()` (all present now) and constructs
   the terminal's internal services up to `DprMonitor`.
4. The exact next failure is xterm's `DprMonitor._updateDpr`
   (`xterm.mjs:47:36245`): it reads
   `this._parentWindow.devicePixelRatio` (now `1`) and then calls
   `this._parentWindow.matchMedia("screen and (resolution: ...dppx)")`, which
   is `undefined`; the legacy `MediaQueryList.addListener`/`removeListener`
   are also expected by the same method. Reading `xterm.mjs:47` shows
   `_updateDpr` is unguarded, so `open` cannot proceed without
   `window.matchMedia`. **Remaining blocker (observed):**
   `window.matchMedia` + a `MediaQueryList` with `matches`, `addListener` and
   `removeListener` (inferred from the same source; the earlier probe noted
   matchMedia was only guarded at the standalone/display-mode detection).

The DOM wrapper surface probe (`tests/probe.test.js`) now reports
`ownerDocument: object`, `hasFocus: function`, `createDocumentFragment:
function`, `createElementNS: function`, `createEvent: function` and
`currentScript: object` (null); still `undefined` (observed):
`queryCommandSupported`, `append`, `closest`, `replaceChildren`,
`insertAdjacentHTML`, `innerHTML`/`outerHTML`, `dataset`, the `*AttributeNS`
methods, `cloneNode` and `compareDocumentPosition`. The probe tests only log
these surfaces and do not assert native behaviour, so the 4 passed tests do not
mean `open()` succeeded.

Next batch candidates (ordered): `getSelection`/`Selection`/`Range` (phase 3's
editing model), then CSS features as in the recommended order above. The
`window.matchMedia` blocker is resolved (see the follow-ups above; `@media`
in the CSS cascade is still open), as is the Monaco ESM module-classification
slice. `document.queryCommandSupported` remains a soft, guarded gap; Monaco's
`korvid check` next fails at build-time module evaluation
(`evaluating src/main.js: TypeError: Cannot read properties of null`).

## Global conflict: `ResizeObserver` (observed, fixed)

`crates/korvid/src/prelude.js` defines a descriptor `ResizeObserver`
(`~line 2433`) that accepts a descriptor host node/ref with
`getBoundingClientRect()` or `{ windowId, elementId }` and delivers on the
frame loop. `crates/korvid/src/dom_module.js` installed its DOM `ResizeObserver`
with an unconditional `defineGlobal("ResizeObserver", ResizeObserver)`, so
importing `"korvid/dom"` shadowed the prelude observer and any descriptor/React
app that used the global afterwards threw.

Observed before the fix (new headless test, before implementation):

```
korvid: unhandled error from main(): TypeError: ResizeObserver.observe: target is not an Element
    at observe (korvid/dom:2636:13)
    at main (src/main.js:29:12)
```

after which the window never opens (`render requested for unknown window 1`).
The same break hit both accepted descriptor target shapes
(`{ getBoundingClientRect() }` refs and `{ windowId, elementId }` pairs);
DOM `Element` targets were unaffected because the DOM observer shadowed the
prelude one. `MutationObserver` has no prelude counterpart, so no conflict
there.

Resolution (implemented, small): one global, two paths.
`installGlobals` captures the prelude class in `descriptorResizeObserverClass`
before replacing the global; the DOM class's `observe`/`unobserve` delegate
non-`Node` targets that match the prelude's target shape
(`getBoundingClientRect()` function or numeric `windowId` + string
`elementId`) to a lazily created prelude observer, calling the callback as
`callback(entries, observer)` with the DOM wrapper as observer (`options` is
accepted and ignored on that path). DOM `Element` targets keep the host layout
path; DOM `Text`/`Comment` and other non-element targets still throw
`TypeError`; `disconnect` clears both paths. Test:
`dom_resize_observer_chains_the_prelude_observer_for_descriptor_targets` in
`crates/korvid/tests/dom.rs` (fails before, passes after). The contract text
for `ResizeObserver` was updated and `types/korvid.d.ts` regenerated; the ADR
030 amendment log records the decision.

Still open on the same theme (not fixed, inferred): `DomWindow` does not
expose the globals either — `window.requestAnimationFrame`,
`window.setTimeout`, `window.ResizeObserver`, `window.MutationObserver`,
`window.navigator`, `window.HTMLElement` etc. are `undefined` even though the
corresponding `globalThis` names exist. xterm reads several of them from its
`window` object (`_coreBrowserService.window.requestAnimationFrame`,
`window.setTimeout`, `window.devicePixelRatio`), so this is the next concrete
window-level gap.

## Gap list, ranked by what it unlocks

Sizes are guesses: S ~ one small slice/wrappers + tests, M ~ a slice with a new
subsystem or contract work, L ~ a milestone or needs GPUI/paint work.

### 1. Missing browser APIs/globals

| Gap | Used by | What it would take | Size guess |
|---|---|---|---|
| Build-time-safe `navigator.userAgent` (and static `navigator` fields) | xterm (observed `korvid check` failure); any package that probes `navigator` at module eval | make prelude `navigator.userAgent`/`process` getters usable during host-free module evaluation (static "Korvid/0.1.0" fallback or host-free snapshot), or expose a build-time navigator; add `navigator.language`, `maxTouchPoints` | S |
| `DomWindow` as the global view (`window.requestAnimationFrame`, timers, `devicePixelRatio`, `matchMedia`, `getSelection`, observers, constructors, `navigator`, `location`, `screen`, `history`, `parent`/`self`/`top`, `queueMicrotask`, `postMessage`) | xterm (window scheduler/timers/dpr; observed undefined); any code using `window.<api>` instead of bare globals | make `DomWindow` delegate/getters onto `globalThis`-provided web APIs where the DOM layer has no specific value, keeping `document`, viewport, `getComputedStyle` specific | S-M |
| `Element.ownerDocument` (plus `Node.ownerDocument`?) | xterm `open()` (observed); Monaco (36 files) | wrapper getter returning the document wrapper, in JS wrappers + contract | S |
| `document.createDocumentFragment` + `DocumentFragment` | xterm `open()` (observed); Monaco (6 files) | wrapper class/light fragment that `appendChild` accepts and can be inserted; bridge support for moving fragment children or JS-side expansion | S-M |
| `document.createElementNS` | xterm emmet helper; Monaco (3 files) | accept namespace argument, map to `createElement` (named diagnostic for unsupported SVG/XML namespaces) | S |
| `document.createEvent("CustomEvent")` + `initEvent` | xterm gesture events | wrapper over the prelude `Event`/`CustomEvent` | S |
| `document.hasFocus`, `document.visibilityState`/`readyState`, `document.currentScript` | xterm focus state; general library guards | host-backed focus flag (exists as `DomHost::focused`), constants for the rest | S |
| `getSelection()` / `Selection` / `Range` API (`anchorNode`, `focusNode`, `isCollapsed`, `getRangeAt`, `removeAllRanges`, `createRange`, `selectionchange`) | xterm selection service (observed missing); Monaco (89 files, 239 `Selection` references) | host-owned selection model exposed to JS; interacts with phase-3 `TextEditModel` and DOM selection geometry; medium-large contract surface | M-L |
| `matchMedia` / `MediaQueryList` + change events (and `@media` CSS) | xterm top-level display-mode detection (guarded, observed missing); Monaco (5 files) | media-query parser + MQL object + resize-driven change events; `@media` in cascade | S-M (MQL) / M (cascade) |
| `IntersectionObserver` | xterm renderer pause when off-screen (guarded); Monaco (2 files) | host intersection computation on layout flush, callback delivery like `ResizeObserver` | M |
| `window.devicePixelRatio` / DPI scale | xterm `DprMonitor`, canvas sizing; Monaco (15 files) | expose the window scale factor (currently 1:1 viewport, phase-1 limitation) | S-M |
| `OffscreenCanvas` + `measureText` font metrics (`fontBoundingBoxAscent`/`Descent`, `actualBoundingBox*`) | xterm char-size fallback (guarded try/catch; falls back to DOM measure) | either implement OffscreenCanvas over the host measure or return the extra metric fields from `domCanvasMeasureText` | S-M |
| Canvas gradients (`createLinearGradient`) / arcs / curves / `drawImage` / `clip` / `globalCompositeOperation` / `rotate` | xterm overview ruler/colors (gradient probe is guarded); Monaco canvas usage (22 `getContext`) | extends `web::canvas` display list and GPUI painter beyond axis-aligned rects/lines/text; GPUI rotation limitation applies | L |
| `Event` subclasses (`KeyboardEvent`, `MouseEvent`, `WheelEvent`, `PointerEvent`, `InputEvent`, `ClipboardEvent`, `DragEvent`) and `DOMRect` constructor | libraries that construct or `instanceof`-check events/rects (xterm constructs plain events mostly; Monaco/common code checks classes) | named classes over the prelude `Event`; `DOMRect` class returned by `getBoundingClientRect` (currently a plain object) | S-M |

### 2. DOM/CSS/editing gaps the packages actually hit

Cross-referenced to the limitations already recorded in
[`dom-layer.md`](dom-layer.md):

- **Module model (blocks all of Monaco before DOM/CSS):**
  - `package.json` without `"type": "module"` but with `exports` import targets
    (`.js` ESM) is classified CommonJS and fails
    `Cannot use import statement outside a module`
    (observed; `deps::uses_module_field` ignores the `module` field when
    `exports` exists, `crates/deps/src/exports.rs:227`). Monaco's ESM entry is
    ESM by `exports`; this is a build-time classification gap, not a runtime
    loader. Also the `monaco-editor/esm/vs/...` specifier double-prefixes under
    the package's own `exports` wildcard (observed resolution error), which is
    the package's export map, not a layers bug.
  - **CSS imports** (`import './button.css'`, 135 in Monaco): no CSS module
    handling; after the module-kind fix this is the next module-model blocker.
    Needs an explicit decision (e.g. CSS import = style injection/asset entry)
    before Monaco can get past `check`.
  - **AMD/`require`/dynamic imports:** 107 dynamic `import(`, 6 `require(`, and
    the entire `min/` AMD build with loader plugins (`vs/nls.messages-loader!`)
    and worker entries. ADR 030 already says runtime module loading is a
    separate decision; the AMD `min/` build cannot be reached without it.
- **DOM tree/editing surface** (`dom-layer.md` "Not exposed in phase 1" and
  phase-3 editing omissions):
  - `ownerDocument`, `createDocumentFragment`, `createElementNS`,
    `createEvent`, `document.hasFocus`, `queryCommandSupported`,
    `innerHTML`/HTML parser, `DOMParser`, `ShadowRoot`/`attachShadow`
    (Monaco: 18 ShadowRoot files, 14 innerHTML files, 2 DOMParser files),
    `dataset`, `closest`, `cloneNode`, `append`/`replaceChildren`.
  - `Selection`/`Range`/`selectionchange` and drag-select/click caret
    placement are explicit phase-3 omissions and are required by xterm's
    selection service and Monaco's editor.
  - xterm's helper `<textarea>` relies on browser textarea behaviour (value,
    selectionStart/End, composition, key/input events, focus); the phase-3
    `<textarea>` model is a host editor with a 300×48 UA box and documented
    omissions (no click caret, no selection API, no caret-into-view, no
    accessibility). Its off-screen-styled usage needs validation once `open`
    is reached.
  - `Event` object shapes from GPUI: `key` is GPUI's key name, no `code` /
    `keyCode` (phase-1 limitation), which xterm's key handling and Monaco's
    keybindings expect (`KeyboardEvent.code`).
- **CSS/layout/paint** (phase-2 and phase-3 limitations actually used):
  - No `@keyframes`/animations/transitions (xterm cursor blink, Monaco
    progress/cursor animations; 10 `@keyframes` files).
  - No `box-shadow` (xterm CSS + 25 Monaco CSS files), no `outline`, no
    `opacity` application (xterm/Monaco rely on opacity for disabled/hover
    states), no `visibility` beyond hidden.
  - No `letter-spacing` (xterm terminal cells), no `user-select`,
    `pointer-events` (22 Monaco CSS files), `cursor` is parsed but not
    painted; `display: inline` exists in the parser but layout has no inline
    formatting context (block/inline-block/flex only); `display: grid` absent
    (2 Monaco diff-editor files); `position: fixed` absent (4 Monaco files).
  - `@font-face`/`url()` asset loading absent (Monaco codicon font).
  - Non-uniform text scaling/rotation limits (GPUI axis-aligned quads) make
    xterm's canvas/glyph scaling and Monaco's rotated pieces approximate or
    impossible.
  - No scrollbar gutter/drawing in the layer (xterm draws its own scrollbar
    DOM, so this is less of a blocker than for `overflow: auto` apps).
  - `transform: rotate`/`skew`/`matrix` refused with a warning; no transitions
    to animate transforms.
- **Canvas prototype** (phase-3 slice 1 limitations hit or adjacent): no
  gradients (xterm's feature probe is caught), no `drawImage`/arcs/curves,
  no `rotate`/`setTransform`, no `strokeText`, no font metrics beyond
  `{ width }`, no `OffscreenCanvas`, no `fontBoundingBoxAscent/Descent`.
- **Browser services (out of DOM/CSS scope, phase 4's other half):** Monaco
  needs `new Worker`/`MonacoEnvironment.getWorker` (12 files), `FileReader`,
  `indexedDB`, `localStorage`; xterm needs none of these. These belong to a
  capability-aware services slice, not the DOM layer.

### 3. Global conflicts

- **`ResizeObserver`**: fixed (chained delegation; see above). The remaining
  related conflict shape is `DomWindow` not exposing globals (`window.*`
  undefined) — not a shadowing conflict but the same "one wrapper, two
  surfaces" issue; make window properties delegate so a package reading
  `window.requestAnimationFrame` sees the prelude implementation instead of
  `undefined`.
- **`requestAnimationFrame`**: prelude-only global; not shadowed by
  `"korvid/dom"`, but missing on `DomWindow` (observed).
- **`MutationObserver`**: DOM-only global; no prelude counterpart, no conflict.
- **`navigator.userAgent`**: a prelude property whose getter reaches the host
  bridge, which conflicts with ADR 017's host-free module evaluation; this is
  a build-time conflict rather than a global-name conflict.

### 4. Recommended next-slice order (phase 4)

1. **"xterm opens" small DOM/window slice.** Fix the observed blockers in
   order: build-time-safe `navigator.userAgent`/`navigator.language`; window
   delegation for the web APIs the realm already provides globally
   (`requestAnimationFrame`, timers, `devicePixelRatio`, observers,
   constructors); `Element.ownerDocument`;
   `document.createDocumentFragment`; `document.createElementNS`/`createEvent`;
   `document.hasFocus`. Each is small and testable headless; together they
   take a real `@xterm/xterm` from `korvid check` through `Terminal.open()` to
   its first paint decisions. Re-probe `open`/`write` in
   `scratch/dom-probe/xterm` after each step and record the next blocker.
   Status: `korvid check` now passes (Slag `15260b56` carries `DataView` in the
   snapshot); the remaining observed `open()` blocker is
   `window.matchMedia` (item 3).
2. **Module-model slice (CLI/deps, not DOM).** Classify ESM `.js` files reached
   through `exports` import conditions as ESM even without `"type": "module"`
   (Monaco unblocks `korvid check` here). This is a build-time rule, distinct
   from runtime loading. Then decide CSS imports (needs an explicit decision,
   likely an ADR amendment or a new ADR with tests): plain `import './x.css'`
   needs a defined result (style injection/asset) before Monaco can compile.
   Do not attempt AMD/`min/` loading here.
   Status: the `exports` import-condition classification is done (see "After
   batch 1" follow-up); Monaco's observed `korvid check` error is now
   `evaluating src/main.js: TypeError: Cannot read properties of null`
   at build-time module evaluation. CSS imports remain open.
3. **Selection + matchMedia slice.** `getSelection()`/`Selection`/`Range` and
   `selectionchange` backed by the host selection model, plus
   `matchMedia`/`MediaQueryList` and `@media` in the cascade. Both xterm and
   Monaco need them; they touch phase 3's editing model and the CSS engine
   respectively.
   Status: `matchMedia`/`MediaQueryList` with change events is done (see the
   "After batch 1" follow-up; `matches` evaluation, the viewport sync and the
   tested query subset are recorded there and in `docs/dom-layer.md`).
   `@media` in the CSS cascade and `getSelection`/`Selection`/`Range` remain
   open.
4. **CSS features the target uses:** `pointer-events`, `user-select`,
   `letter-spacing`, `box-shadow`, `outline`, `opacity` application,
   `position: fixed`, `display: grid` (if Monaco's diff editor is in the
   slice), `@font-face`/`url()` assets, and a decision on `@keyframes`
   (at minimum cursor blink / static hidden states). Each needs conformance
   cases against the target's CSS.
5. **Shadow DOM / HTML parser slice** (`innerHTML`, `DOMParser`, `ShadowRoot`,
   `attachShadow`, `dataset`, `closest`, `cloneNode`) before Monaco can build
   its widgets; larger than the above and dependent on the CSS/layout work.
6. **Canvas/font-metric upgrade** (gradients, arcs/curves, images, rotation,
   `OffscreenCanvas`, font metrics) — only if a slice actually needs it; xterm
   falls back to DOM measurement and guards its gradient probe, so it is not
   first.
7. **Browser services** (Workers, IndexedDB, FileReader, WebSocket, streaming
   fetch) as their own capability-aware slice/ADR; Monaco's workers live here,
   not in the DOM/CSS layer.

### 5. Explicitly out of scope / needs a new ADR

- **Runtime module loading** (ADR 030 already defers it): AMD `define`/
  `require`, loader plugins (`vs/nls.messages-loader!`), runtime script
  loading, and any remote module resolution. Monaco's `min/` build and
  unmodified VS Code loading need this; it is a new ADR with snapshot and
  security consequences.
- **ESM package classification through `exports` without `type: module` and
  CSS import semantics**: a build/module-model decision (CLI + `crates/deps`),
  record it before implementing; CSS imports have no existing rule.
- **Bundler workarounds** (wrapping or transforming Monaco into a bundle in
  `scratch/`): deliberately not attempted; the probe records what the shipped
  package and the layer lack.
- **Full browser semantics hit incidentally**: WebGL/WebGPU, Service Workers,
  full HTML parsing/Shadow DOM conformance, CSS animations engine, full
  Selection editing across shadow roots, `@font-face` shaping fidelity.
- **Monaco's DOM/CSS failures**: not observed because the module-model error
  stops `check`/`test` first; the static inventory above is inferred and must
  be re-probed after the module-model slice.
- **`@types/trusted-types@2.0.7` optional archive warning**: the package
  archive roots at `trusted-types/` instead of `package/`; the store skips it
  as an optional package. Worth a small store-archive diagnostic follow-up if
  optional packages should be consumable, but it did not block install.

## What this probe does not prove

- It does not measure DOM/CSS performance under xterm/Monaco workloads; no
  terminal or editor rendered.
- It does not test the GPUI window path for these packages (probe tests are
  headless); the DOM layer's GPUI tests in `crates/korvid` remain the
  authority for paint/input wiring.
- It does not assert Monaco's DOM/CSS needs beyond the static source counts;
  those are inferred until the module-model blockers are removed and the
  probe is rerun.
