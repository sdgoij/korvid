# gpui-kit integration: design proposal

- Status: Accepted by [ADR 029](adr/0029-gpui-kit-layers.md); Phases 0–2
  implemented (Button, Label, Icon, Checkbox, Switch, Input, Textarea, Select,
  Combobox, Tooltip, Popover, Dialog, Notification, Markdown, Resizable, Grid,
  plus React host-type mapping); Phase 3 components implemented (Chart, Table,
  Tree, CodeEditor, Dock v1 — see [docs/dock.md](dock.md))
- Date: 2026-12-30
- Related: [ADR 004](adr/0004-state-model.md),
  [ADR 009](adr/0009-runtime-stack.md),
  [ADR 010](adr/0010-direct-gpui-platform-backends.md),
  [ADR 011](adr/0011-headless-js-tests.md),
  [ADR 012](adr/0012-native-single-line-text-input.md),
  [ADR 014](adr/0014-virtualized-uniform-list.md),
  [ADR 016](adr/0016-disk-execution-and-live-reload.md),
  [ADR 017](adr/0017-compiled-slag-snapshots.md),
  [ADR 018](adr/0018-rust-owned-js-contract-schema.md),
  [ADR 019](adr/0019-state-preserving-dev-reload.md),
  [ADR 023](adr/0023-two-runners-and-in-process-dev.md),
  [ADR 024](adr/0024-dynamic-plugin-loading-for-dev.md);
  [`docs/react.md`](react.md), [`docs/bindings.md`](bindings.md)

## Summary

`longbridge/gpui-kit` is a well-maintained component and behavior library for
GPUI. It packages four layers: a facade crate, `gpui-base` (unstyled behavior:
window root and overlay host, scrollbar element, text selection, markdown/HTML
text views, inputs, theme tokens), `gpui-component` (styled widgets built on
base), and `gpui-kit-assets` (bundled Lucide icons). The latest release,
1.2.0 (2026-12-28), targets the same GPUI version Korvid already uses
(`gpui = "=0.3.0"`).

The proposal is to adopt `gpui-base`, `gpui-component` and `gpui-kit-assets`
as an optional layer inside `crates/korvid`, behind a Cargo feature `kit`, and
to expose them to JavaScript progressively:

1. **Foundation (Phase 0)** — a composite asset source, one-time
   `gpui_component::init`, and wrapping every `JsView` in `gpui_base::Root` so
   windows get text selection/copy, overlay slots and focus traversal.
2. **Base primitives (Phase 1)** — real scrollbars for `overflowYScroll` /
   `overflowXScroll` and `uniformList` (replacing the hand-drawn scrollbar in
   `examples/wiki`), bundled icon assets usable through existing `svg().path`,
   and a `korvid/kit` theme module.
3. **Declarative components (Phase 2)** — a new `kit` descriptor node backed by
   a component registry and stateful GPUI entities, starting with Button,
   Label, Input/Textarea, Checkbox/Switch, Select, Dialog/Tooltip/Toast and
   Markdown text views.
4. **Composite widgets (Phase 3)** — Dock, DataTable, Tree, charts, resizable
   panels and the code editor (only if its optional feature cost is acceptable).

**One finding changes the dependency choice:** the `gpui-kit` facade crate
cannot be added to this workspace as-is. Its `gpui-pre` feature pulls in the
umbrella `gpui_platform` / `gpui_web` crates, whose wasm-target dependency on
`gpui_platform_web` pins `unicode-properties = "=0.1.3"`, which conflicts with
Slag's `unicode` crate requiring `unicode-properties ^0.1.4` — the exact
resolution problem ADR 010 avoided. A lockfile probe reproduces the failure
(see [Why the facade is not used](#why-the-facade-is-not-used)). Depending on
the layer crates directly avoids `gpui_platform` entirely and resolves
cleanly.

Two things this proposal is careful about:

- **Scope**: the goal is to grow Korvid's native UI vocabulary, not to emulate
  HTML/CSS or jsdom. `gpui-kit` does not make web React apps run unchanged.
- **Weight**: `gpui-base`/`gpui-component` add dependencies (markdown/HTML
  parsing, `rust-i18n`, `resvg` on Windows, etc.) and build time to every
  binary that links `crates/korvid`. Phase 0 measures this before the feature
  is made default for every consumer.

## What gpui-kit contains

| Layer | Crate | What Korvid wants from it |
|---|---|---|
| Facade | `gpui-kit` | Re-exports and facade macros — **not used initially** |
| Behavior | `gpui-base` | `Root` (overlay host, text selection, Tab/Copy bindings), `Scrollbar` element + `ScrollbarHandle`, `Text`/`TextView` (markdown + HTML + selection), `Input`/`Textarea`/`Editor`, `VirtualList`, `Resizable`, `Tooltip`/`Popover`/`Dialog` plumbing, `Theme` globals |
| Styled widgets | `gpui-component` | 75+ styled components (`Button`, `Checkbox`, `Select`, `Combobox`, `Table`, `Dock`, `Notification`, charts, …) plus the component `Theme`, `rust-i18n` locales |
| Assets | `gpui-kit-assets` | Bundled Lucide SVG icons under `icons/<name>.svg`; `Assets` (used set) and `AllAssets` |

Out of scope for now:

- **`gpui-fast` backend.** It is a different GPUI engine with its own platform
  and web crates; Korvid is built on upstream GPUI 0.3 with per-target
  `gpui_platform_*` crates (ADR 010). The `gpui-pre` backend is the only one
  enabled.
- **`gpui-shell`.** It is a separate JavaScript extension host; Korvid embeds
  Slag and does not need it.
- **`gpui-webview`, `gpui-fps`, native HTTP helpers.** Not part of the UI
  toolkit integration.
- **Web compatibility.** No CSS engine, `className`, DOM measurement or
  `react-dom` support.
- **Adopting every component at once.** The component registry grows one
  verified component at a time.

## Verified compatibility

Measured on 2026-12-30 against this workspace's `Cargo.lock` (`gpui 0.3.0`) and
Slag pin `d618111ba27207b6e538db4c90edb4dc43a3788f`.

### Why the facade is not used

A temporary probe crate depending on `gpui-kit = "=1.2.0"`, `gpui = "0.3"`
and the pinned `slag` fails lockfile resolution:

```text
error: failed to select a version for `unicode-properties`.
    ... required by package `unicode v0.2.0 (https://github.com/sdgoij/slag?rev=d618111b...)`
versions that meet the requirements `^0.1.4` are: 0.1.5, 0.1.4

all possible versions conflict with previously selected packages

  previously selected package `unicode-properties v0.1.3`
    ... which satisfies dependency `unicode-properties = "=0.1.3"` of package `gpui_platform_web v0.3.0`
    ... which satisfies dependency `gpui_web = "=0.3.0"` of package `gpui-kit v1.2.0`
```

`gpui-kit`'s `gpui-pre` feature enables `gpui_platform` and the web platform
stack even though the target is desktop, and Cargo resolves target-specific
dependencies into the lockfile. This is the same conflict documented in ADR
010 for the umbrella `gpui_platform` crate.

The same probe depending directly on `gpui-base`, `gpui-component` and
`gpui-kit-assets` (all `=1.2.0`) resolves 600 packages cleanly with `gpui
0.3.0`. Neither layer crate pulls `gpui_platform` outside dev-dependencies;
they only opt into `gpui = "=0.3.0"` through their `gpui-pre` feature.

The facade's other feature combinations are not a workaround:

- `default-features = false, features = ["component", "assets"]` leaves
  `gpui-base` without a backend (it `compile_error!`s) and `gpui-kit`'s own
  `platform` re-export names `::gpui_platform`, which is not compiled.
- `features = ["gpui-fast"]` switches to the other engine, which is a non-goal.

We therefore depend on the three layer crates directly and pin them exactly.
Revisit the facade only if upstream decouples `gpui-pre` from
`gpui_platform`/`gpui_web`; adopting it later would only change imports, not
this design.

### Versions and pins

| Crate | Pin | Notes |
|---|---|---|
| `gpui-base` | `=1.2.0` | default feature `gpui-pre` enables `dep:gpui` |
| `gpui-component` | `=1.2.0` | default feature `gpui-pre` enables `dep:gpui`; tree-sitter/syntect/speech off |
| `gpui-kit-assets` | `=1.2.0` | `default-features = false, features = ["gpui-pre", "bundled"]` |

- The family releases roughly weekly (1.0.0 on 2026-12-14, 1.1.0 on
  2026-12-21, 1.2.0 on 2026-12-28) and pins `gpui = "=0.3.0"`. Exact pins make
  bumps a deliberate, single-place change and keep the blast radius small;
  each bump runs the workspace gate and the kit view tests.
- All three crates are Apache-2.0, already allowed by `deny.toml`.
- `gpui-component` depends on `gpui-kit-assets` with default features off;
  the direct workspace dependency supplies `bundled`, which embeds the icons.
- `gpui-component`'s optional heavy features (`tree-sitter*`, `syntect`,
  `speech`, `inspector`) stay off. The code editor milestone, if it lands,
  will enable only the language features it needs.

## Design

### Cargo layering

```mermaid
graph TD
  subgraph korvid_crate["crates/korvid (feature kit)"]
    host["host.rs / view.rs / convert.rs"]
    kit["kit.rs"]
  end
  host --> gpui["gpui 0.3.0"]
  host --> kit
  kit --> base["gpui-base 1.2.0"]
  kit --> component["gpui-component 1.2.0"]
  kit --> assets["gpui-kit-assets 1.2.0"]
  base --> gpui
  component --> base
  component --> gpui
  assets --> gpui
  subgraph backends["per-target backends (ADR 010)"]
    win["gpui_platform_windows 0.3"]
    mac["gpui_platform_macos 0.3"]
    lin["gpui_platform_linux 0.3"]
  end
  gpui --> win
  gpui --> mac
  gpui --> lin
  facade["gpui-kit facade 1.2.0"] -->|"gpui-pre enables"| umbrella["gpui_platform / gpui_web 0.3.0"]
  umbrella -->|"wasm target"| web["gpui_platform_web 0.3.0"]
  web -->|"unicode-properties =0.1.3"| conflict["conflicts with Slag unicode ^0.1.4"]
```

Changes:

- `Cargo.toml` workspace dependencies: add the three exact-pinned crates with
  a comment pointing to this document and ADR 010.
- `crates/korvid/Cargo.toml`:
  ```toml
  [features]
  default = ["kit"]
  kit = ["dep:gpui-base", "dep:gpui-component", "dep:gpui-kit-assets"]
  ```
  Dependencies are optional. `crates/runner`, `crates/cli` and generated host
  crates use default features, so the stock runner, in-process dev and host
  plugins all get kit. Generated dynamic-plugin cdylibs already disable
  default features when the plugin's `korvid` dependency is optional (ADR 024),
  so they stay GPUI-free. `crates/korvid` can still be consumed with
  `default-features = false` for a lean embedder.
- Whether `kit` stays in `default` is confirmed by the Phase 0 measurement of
  build time and binary size; if the cost is unacceptable, the fallback is to
  make it opt-in in `crates/runner`, `crates/cli` and the host generator
  template, and to report a clear error for `import "korvid/kit"` in a lean
  build.

### Startup and windowing

`Shared::prepare` keeps compiling/linking the realm before GPUI starts, so
headless paths and snapshot builds are unchanged. GPUI-only Kit setup happens
inside the application callback:

- `korvid::kit::ensure_init(cx)` runs at the top of `Shared::launch`. It is
  guarded by a private `KitInitialized` global so it runs once per GPUI `App`,
  survives dev realm swaps, and also covers tests that call `Shared::launch`
  directly. It calls `gpui_component::init(cx)` (which calls
  `gpui_base::init(cx)`: theme globals, root plugins, input, text, dialog,
  popover, tooltip, dock, etc.) and seeds the component theme from the window
  appearance or the JS theme spec.
- `runner::run_with` and `dev::run_app_with_factory` do not need separate init
  calls once `launch` owns it; the `Application::with_assets(shared.assets())`
  call gets the composite source described below.
- `Shared::begin_open` wraps the view:
  ```rust
  cx.open_window(window_options, move |window, cx| {
      let view = cx.new(|_cx| JsView::new(view_shared.clone(), window_id, opaque_background));
      cx.new(|cx| gpui_base::Root::new(view, window, cx))
  })
  ```
  `Root` is non-generic (`AnyView`) and implements `Render`; its `view()`
  accessor returns the wrapped `AnyView`. New windows after a realm swap go
  through the same closure.

```mermaid
sequenceDiagram
  participant Runner as runner::run_with / dev::run_app_with_factory
  participant Shared as Shared
  participant App as GPUI Application
  participant JS as Slag realm and prelude
  participant Window as Window Root
  Runner->>Shared: prepare(bundle, host)
  Note over Shared: compile or restore realm, composite assets
  Runner->>App: with_assets(shared.assets()).run
  App->>App: Shared::launch
  App->>App: kit::ensure_init(cx)
  Note over App: gpui_component::init cx
  App->>JS: evaluate main(app)
  JS->>Shared: app.openWindow(...)
  Shared->>App: cx.open_window
  App->>Window: cx.new Root::new(JsView, window, cx)
  Window->>Shared: render_json(windowId)
  Shared->>JS: __korvid_render
  JS-->>Shared: element descriptor JSON
  Shared->>Window: convert::build
  Window->>Window: Root adds selection layer and plugin overlays
```

#### Window lookup under `Root`

Six places in `host.rs` currently downcast a window handle directly to
`JsView`:

- `try_reuse_window` (`L1536`)
- `commit_reload` (`L981`)
- `close_unused_reusable` (`L1590`)
- `apply_window_action` (`L1674`)
- `notify_window` (`L1747`)
- `schedule_animation_frame` (`L2180`)

With `Root` as the window root these must resolve the inner view instead. Add
one helper in `host.rs` (or `kit.rs`):

```rust
fn window_js_view(handle: AnyWindowHandle, cx: &App) -> Option<Entity<JsView>> {
    if let Some(view) = handle.downcast::<JsView>() {
        return Some(view);
    }
    let root = handle.downcast::<gpui_base::Root>()?;
    let root = root.read(cx);
    root.view().clone().downcast::<JsView>().ok()
}
```

All six call sites use it. Reuse, reload notification, window actions and
animation frames keep working because the `JsView` entity itself is not
replaced during reload (ADR 016/019); only the engine realm is swapped.

`Root` brings behavior changes that Phase 0 must verify with the existing
view tests:

- `TextSelectionLayer` enables window-wide text selection and Ctrl/Cmd+C
  copying via the root `Copy` binding. This is desirable for `text()` content
  but must not break custom key handling in `input()` or tests that assert
  key events.
- `Root::new` registers `Tab`/`Shift+Tab` traversal on the `"Root"` key context
  and observes unfocused keystrokes. Existing focus/tab-order tests need to
  pass unchanged; if a conflict appears, the fix is a key-context/binding
  adjustment, not dropping `Root`.
- `Root` does not paint a background by default. The opaque/transparent root
  background tests remain valid; `apply_root_defaults` in `convert.rs` keeps
  drawing the opaque window background inside `JsView`.

Dev error overlay is drawn by `JsView::render`, so it stays inside the Root
content and below plugin overlays; that ordering is acceptable (an error
overlay should remain visible, and no dialog is expected to be open during a
compile error). If needed, the overlay can move above `Root`'s view later.

### Assets

`Assets` in `crates/korvid/src/assets.rs` currently holds bundle files and
implements `gpui::AssetSource`. Extend it (behind `kit`) with an optional
`gpui_kit_assets::Assets` source:

- `load(path)`: bundle assets first, then kit assets. Bundle-first lets an app
  override an icon intentionally; the risk is that a project-level `icons/`
  directory shadows Lucide names. Document that `icons/` is reserved for
  kit icons unless overridden on purpose.
- `list(path)`: union of both sources, deduplicated and sorted.
- `has(path)` / `read_text` / `base64` used by `convert.rs` also consult the
  kit source, so `svg().path("icons/search.svg")` passes the conversion
  existence check in Phase 1 without a new node type.
- `Assets::replace_from` (ADR 016) only replaces bundle files; the kit icon
  source is static baked data and needs no reload.

### Theme

gpui-kit has two theme globals: `gpui_base::Theme` (appearance, semantic
tokens, scrollbar/resizable/plot styles, caret blink) and
`gpui_component::Theme` (styled component tokens, light/dark registry). The
component theme is the primary source for widgets; base reads its own global
for `Scrollbar`, `Text` and overlays. Components installed by
`gpui_component::init` call `sync_scrollbar_appearance`.

The JS API should be small and explicit. Phase 1 exports from `korvid/kit`:

```js
import { setTheme, getTheme, onThemeChange } from "korvid/kit";

setTheme({
  mode: "dark",            // "light" | "dark" | "system"
  accent: "#4f8cff",       // optional
  radius: 8,               // optional
  colors: {                // optional token overrides
    background: "#111111",
    surface: "#1a1a1a",
    border: "#333333",
    foreground: "#eeeeee",
  },
  scrollbar: "hover",      // "scrolling" | "hover" | "always"
});
```

- `setTheme` stores a normalized `KitThemeSpec` in `Shared` and applies it
  through a host callback on the UI thread. It updates
  `gpui_component::Theme` (via `Theme::change` for light/dark, then token
  fields) and `gpui_base::Theme` (appearance and scrollbar mode), and notifies
  windows.
- `getTheme` returns the effective spec so JS code styling raw `div()`s can
  read the same colors instead of hard-coding them.
- `onThemeChange` fires when the system appearance changes or `setTheme` is
  called; multiple handlers are allowed and cleared on realm reload like other
  event handlers.
- `mode: "system"` resolves from `window.appearance()` and re-resolves when the
  platform notifies appearance changes, if GPUI exposes an observer for it;
  otherwise it resolves on window open and on `setTheme`.
- The spec lives in carried state so a dev realm reload does not reset a
  runtime theme change. `gpui_component::Theme` itself is an `App` global and
  already survives reload because the `App` is not recreated.
- Raw style descriptors (`bg`, `color`, `borderColor`) keep their current
  semantics in Phase 1. Mapping semantic token names (for example
  `color: "accent"` or `bg: "theme.surface"`) into `convert.rs` is deferred to
  Phase 2 once the component palette is settled. Until then, JS reads
  `getTheme()` tokens.

```mermaid
flowchart TD
  js["korvid/kit setTheme"] --> hostfn["host callback on Shared"]
  hostfn --> spec["KitThemeSpec in carried state"]
  spec --> ctheme["gpui_component::Theme"]
  spec --> btheme["gpui_base::Theme"]
  ctheme --> widgets["gpui-component widgets"]
  btheme --> baseparts["Scrollbar, Text, overlays"]
  system["window appearance"] --> ctheme
  spec --> getter["kit.getTheme for JS styles"]
  spec --> reload["survives dev realm reload"]
```

### Headless mode and tests

`korvid test` and `Headless` call `Shared::prepare` + `launch_headless` and
never construct a GPUI `App`. The `korvid/kit` module must therefore exist and
load in a kit-enabled runner even headlessly:

- Theme functions read/write the plain `KitThemeSpec` in `Shared`; applying it
  to GPUI is a no-op without an `App`.
- Kit node descriptors are plain JSON; `render_headless` still returns the
  descriptor tree, so JS tests can assert structure. `convert.rs` is not called
  headlessly, so no component entity is created.
- Any `korvid/kit` helper that inherently needs a window (for example
  imperative component actions) returns a clear error in headless mode rather
  than panicking.

GPUI rendering behavior is covered with `#[gpui::test]` +
`VisualTestContext` in `view.rs`, the same pattern the existing window tests
use.

### JS surface and declarative nodes (Phase 2+)

Phase 1 changes no existing element builder. Phase 2 introduces one new
descriptor kind, `"kit"`, with a component discriminator:

```json
{
  "type": "kit",
  "path": "w1.2",
  "id": "w1.2",
  "props": { "component": "Button", "variant": "primary", "disabled": false },
  "events": { "click": 12 },
  "children": [{ "type": "text", "props": { "text": "Save" } }]
}
```

- A single `kit` kind keeps `NodeDesc` and the prelude's descriptor validation
  stable while the component set grows. `convert.rs` dispatches on
  `props.component` to a Rust component registry in `crates/korvid/src/kit/`.
- Stateless components (Label, Button, icons, badges) convert to
  `gpui-component` elements directly. Stateful components (Input, Textarea,
  Checkbox, Switch, Select, Combobox, Dialog, Tooltip, Notification, Table,
  Dock) are stored as `Entity<...>` in `HostState` keyed by the node's `id`,
  matching how `InputElement` already works (ADR 012). Entities are carried
  across dev realm reloads like inputs/list scroll handles (ADR 019), and
  updated in place only when props change so focus, selection, IME composition
  and scroll position are not reset on every render.
- Events reuse the existing `events` handler map and `Shared::dispatch`
  payloads where the name matches (`click`, `input`, `submit`, `focus`,
  `blur`, `hover`); component-specific events that have no current equivalent
  get new documented names in the contract.
- Props are validated with path-scoped `ConvertError`s, never panics. Unknown
  component names and unsupported props are conversion diagnostics.
- Overlay components (Dialog, Tooltip, Popover, Notification) rely on the
  `RootPlugin` layers installed by `gpui_component::init`. Because every
  `JsView` is wrapped in `Root` from Phase 0, they render above app content
  and are clipped to the window correctly, including popups that extend beyond
  window bounds.
- Markdown/HTML text views use `gpui-base` `Text`/`TextView` and the existing
  `Root` selection layer. A `textView`/`markdown` kit component starts
  read-only; editable code editor support is Phase 3.

The built-in `"korvid/kit"` module is the JavaScript entry point:

- Theme exports in Phase 1.
- From Phase 2, builder helpers for kit nodes (for example
  `kit("Button", { … })` or named builders) and the component list. They are
  implemented alongside the prelude's element classes, and `"korvid/kit"` is a
  thin built-in module over an internal runtime global, following the
  `"korvid/test"` pattern. Node shapes still go through the same validation
  and contract tests.
- `crates/contract` gains a `korvid/kit` module declaration and the `kit`
  descriptor surface where applicable; `just types` regenerates
  `types/korvid.d.ts`, and `types/api-usage.ts` gets a usage example.

React integration is implemented: the adapter serializes host trees to the
same descriptor JSON, and maps React elements whose type is a registered kit
component name (or the generic `<kit component="...">` form) to `kit`
descriptors, validating props and events against the same registry rules. See
`docs/react.md`, "Kit host types". No renderer-side redesign was needed.

### Seam checklist

Every new built-in module and feature touches the same seams the React and
TypeScript integrations touched:

| Area | Files |
|---|---|
| Cargo feature and deps | `Cargo.toml`, `crates/korvid/Cargo.toml`, `crates/runner/Cargo.toml`, `crates/cli/Cargo.toml` |
| Kit module and init | `crates/korvid/src/lib.rs`, new `crates/korvid/src/kit.rs` (and `kit/` for components) |
| App startup | `crates/korvid/src/runner.rs` (`run_with`), `crates/korvid/src/dev.rs` (`run_app_with_factory`), `Shared::launch` |
| Window root and lookup | `crates/korvid/src/host.rs` (`begin_open`, `try_reuse_window`, `commit_reload`, `close_unused_reusable`, `apply_window_action`, `notify_window`, `schedule_animation_frame`) |
| Assets | `crates/korvid/src/assets.rs`, `convert.rs` asset existence checks |
| Conversion | `crates/korvid/src/convert.rs` (scrollbars, `kit` node), `prelude.js` if new builders live there |
| Built-in module registration | `crates/korvid/src/host.rs` (`prepare`), `crates/korvid/src/paths` equivalent, `crates/cli/src/compile.rs`, `crates/cli/src/check.rs`, `crates/cli/src/paths.rs`, `crates/contract` |
| Types | `types/korvid.d.ts`, `types/api-usage.ts` via `just types` |
| Examples and conformance | `examples/wiki` (remove `ResultScrollbar`), a new `examples/kit` or extend an existing fixture; `crates/cli/tests/conformance.rs` file counts |

## Phased plan

### Phase 0 — foundations

1. Add the workspace pins and the `kit` feature/deps; verify `cargo metadata`,
   `cargo check --workspace --all-targets`, `cargo deny check`, Windows debug
   and release build time, and binary delta for `crates/korvid` and the stock
   runner.
2. Add the composite asset source and kit-aware `has`/`list` behavior with
   unit tests.
3. Add `kit::ensure_init`, wrap `begin_open` in `Root`, add `window_js_view`
   and switch all six downcast sites. Run the full workspace suite and fix any
   focus/key/text-selection regressions.
4. Verify existing examples (counter, react, wiki, input, list) render and
   pass `korvid check`/`test`; headless behavior is unchanged.

### Phase 1 — base primitives and theme

1. **Scrollbars.** Create a per-node `ScrollHandle` for `overflowYScroll` /
   `overflowXScroll` stateful divs (stored in `HostState`, carried across
   reload) and attach `gpui_base::Scrollbar::new(&handle)` as an overlay child;
   for `uniformList`, attach `Scrollbar::new(&scroll_handle)` using the
   existing `UniformListScrollHandle`. Global mode comes from `Theme`.
   Update `examples/wiki` to delete `ResultScrollbar` and its decoration prop.
2. **Icons.** Verify `svg().path("icons/<lucide-name>.svg")` resolves through
   the composite asset source; add a small example.
3. **`korvid/kit` theme module.** Add the built-in module, host callbacks,
   carried `KitThemeSpec`, contract schema/types, `setTheme`/`getTheme`/
   `onThemeChange`, scrollbar mode, and tests (including headless behavior and
   reload preservation).
4. Document the JS API in `docs/bindings.md`; add a conformance test for a
   kit-importing project.

### Phase 2 — declarative kit components

1. Add the `kit` descriptor kind, component registry, entity storage in
   `HostState`, event routing, diagnostics, and the `korvid/kit` builder
   helpers.
2. Land components in small groups with view tests: Label/Button/Icon;
   Input/Textarea/Checkbox/Switch; Select/Combobox; Tooltip/Popover/Dialog/
   Notification; Markdown/Text view; Resizable/grid.
3. Map component theme tokens into raw style descriptors only if the curated
   `getTheme()` path proves insufficient.
4. Add React adapter support for kit host types and update `docs/react.md`.

### Phase 3 — composite widgets

Dock/layout, Table/DataTable, Tree, charts, and the code editor. Each group
decides whether its optional `gpui-component` feature (for example
`tree-sitter`/`syntect`) is enabled in the workspace pins; if it is too heavy,
it stays behind an additional Cargo feature rather than becoming default.

Status:

1. **Charts (done).** `Chart` maps JSON data onto `BarChart`, `LineChart`,
   `AreaChart`, `PieChart`, `ScatterChart`, `RadarChart`, `RadialBarChart` and
   `CandlestickChart` with `kind`, `data`, `xAxis`, `yAxis`, `grid`,
   `interactive` and `appear` props. The chart container defaults to 200 px tall.
   Sankey is not exposed yet (it takes a nodes/links graph rather than a flat
   datum list).
2. **Table (done).** `Table` renders JSON `columns` and `rows` through the
   composable `gpui-component::table` primitives (`TableHeader`/`TableBody`/
   `TableRow`/`TableHead`/`TableCell`/`TableCaption`) with column alignment,
   widths, caption and size. The virtualized `DataTable`/`TableDelegate` path
   (sorting, row selection, resizable columns) is deferred until a JS-owned
   delegate story exists.
3. **Tree (done).** `Tree` keeps a `gpui_base::TreeState` entity in `HostState`
   (carried across realm reloads), accepts nested `items`, controlled
   `selected` / `defaultSelected` and `multiple`, and dispatches `select`
   (`{ id, ids }`) and `toggle` (`{ id, expanded }`).
4. **Code editor (done).** `CodeEditor` extends the kit field state with an
   `EditorState` entity (`value`/`defaultValue`, `language`, `readonly`,
   `disabled`, `lineNumbers`, `placeholder`, `size`) and dispatches `input`.
   Syntax highlighting is opt-in through the new `kit-syntax` Cargo feature on
   `crates/korvid` (enables the `gpui-component` `tree-sitter*` grammars for
   JavaScript/TypeScript/TSX, JSON, Rust, Python, Markdown, YAML, TOML, HTML,
   CSS and Bash); it stays out of `default`/`kit` because it adds the
   tree-sitter runtime and grammar crates to every binary that enables it.
   `syntect` is not enabled (the code editor uses the tree-sitter path when the
   feature is on and plain text otherwise).
5. **Dock (done, v1).** `Dock` exposes `gpui-component`'s `DockArea` with
   JS-owned panel bodies and layout: `panels` metadata plus `layout` (`tabs` /
   `split` nodes with optional center/left/right/bottom regions), one child
   body per panel in order, and an `onLayout` event carrying the canonical
   layout JSON. The `DockArea` and `KitDockPanel` entities live in
   `HostState` (`kit_docks`) carried across dev reloads; panel bodies convert
   from per-frame descriptor snapshots inside `KitDockPanel::render`. Nested
   Dock in a panel is rejected in v1; persistence is prop-driven through
   `onLayout` -> app storage -> `layout`. The ownership design and v1 notes
   are in [`docs/dock.md`](dock.md).

## Risks and open questions

- **Upstream churn.** gpui-kit releases weekly and pins `gpui = "=0.3.0"`.
  Exact pins and a kit smoke test in the gate bound the damage. A bump may
  require touching `gpui-base`/`gpui-component` API usage; that is local to
  `kit.rs` and the component registry.
- **Dependency and binary weight.** `gpui-base` adds markdown/HTML parsing,
  `gpui-component` adds `rust-i18n`, `ropey`, `notify 9`, and platform graphics
  helpers (`resvg` on Windows, `core-text` on macOS). Phase 0 must measure
  compile time and output size; keeping `kit` default is contingent on those
  numbers.
- **Cross-target builds.** The workspace supports Windows and Linux fully and
  macOS best-effort. `gpui-component` pulls `core-text = "=21.0.0"` on macOS
  and `resvg` on Windows; cross-target `korvid build --target` for embedded
  runners must still compile on the target toolchain. If a platform-specific
  dependency blocks a cross-target build, resolve it before Phase 1 rather
  than at release time.
- **Root behavior changes.** Focus traversal, Tab/Copy key bindings and text
  selection are user-visible. Existing input/focus/accessibility tests are the
  guardrail; any conflict is resolved by key context adjustments, not by
  bypassing `Root`.
- **Entity lifetime across reloads.** Rust-held component entities must be
  carried explicitly in `HostState` like `inputs` and `list_scroll`; a
  forgotten field resets widget state on dev reload. The reload tests should
  cover one stateful kit component (for example checkbox focus/selection).
- **Headless parity.** JS tests using kit nodes only see descriptors, not
  rendered widgets. Keep the contract tests on the descriptor shape and use
  `#[gpui::test]` for rendering.
- **Theme semantics.** Whether raw style descriptors should accept semantic
  theme tokens is open until the component palette exists; the initial API
  exposes `getTheme()` instead.
- **Locale.** `gpui-component` uses `rust-i18n`. A `kit.setLocale` hook is not
  planned for the first phases; the default locale applies. Revisit if
  component labels need localization from JS.
- **Feature capability reporting.** If `kit` is ever made opt-in, a project
  importing `korvid/kit` on a lean runner should fail at `korvid build`/check
  with a capability error (similar to the `napi8` runner check), not at
  runtime. This is only needed in the opt-in branch.

## Alternatives considered

1. **Keep building primitives manually.** Korvid already has its own input and
   scrollbar workarounds, but matching gpui-kit's 75+ widgets and behavior
   quality is a large ongoing effort. Rejected.
2. **Depend on the `gpui-kit` facade.** Simplest imports, but verified to
   recreate ADR 010's `unicode-properties` conflict through the wasm-target
   `gpui_platform_web` pin. Rejected; direct layer crates reach the same
   functionality.
3. **Patch or vendor `gpui_platform_web`.** Would mean maintaining a fork of
   the platform stack to satisfy a dependency we do not use on desktop.
   Rejected.
4. **Use the `gpui-fast` backend.** Different engine, platform crates and
   rendering stack; incompatible with the current GPUI 0.3 setup. Rejected as
   a non-goal.
5. **Expose kit only through host plugins.** Plugins cross the ADR 024 ABI
   (numbers/strings/JSON) and do not link GPUI, so they cannot render
   components; stock apps would also miss them. Rejected.
6. **Adopt gpui-kit through the same declarative node model or through an
   immediate-mode Rust API.** The JSON descriptor pipeline is already how JS
   reaches GPUI and how React mounts; extending it with one `kit` node kind
   keeps one rendering path and one set of tests. Chosen.

## Suggested next step

After review, record the dependency decision (direct `gpui-base` /
`gpui-component` / `gpui-kit-assets` layers instead of the facade, `kit`
feature, `Root` wrapping and the `kit` node strategy) as ADR 029, then execute
Phase 0.
