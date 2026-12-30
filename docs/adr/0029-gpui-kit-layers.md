# ADR 029 — gpui-kit through the base/component layers behind a `kit` feature

- Status: Accepted
- Date: 2026-12-30
- Related: ADR 009 (GPUI pin), ADR 010 (direct platform backends),
  ADR 012 (native input), ADR 014 (uniform list), ADR 016/019 (disk reload and
  state preservation), ADR 024 (dynamic plugins), ADR 028 (signing),
  [`docs/gpui-kit.md`](../gpui-kit.md)

## Context

Korvid's UI vocabulary (div/text/img/svg/canvas/input/uniformList) covers the
basics but lacks a window text-selection layer, real scrollbars, markdown
rendering and a large set of styled widgets. `longbridge/gpui-kit` 1.2.0
provides these as `gpui-base` (unstyled behavior), `gpui-component` (styled
widgets and theme) and `gpui-kit-assets` (bundled Lucide icons), all targeting
the `gpui = "=0.3.0"` Korvid already uses.

The obvious dependency, the `gpui-kit` facade, cannot be used in this
workspace as-is. Its `gpui-pre` feature enables `gpui_platform` and the web
platform stack; `gpui_platform_web =0.3.0` (a wasm-target dependency Cargo
resolves into the lockfile) pins `unicode-properties = "=0.1.3"`, which
conflicts with Slag's `unicode` crate (`unicode-properties ^0.1.4`). This is
the same conflict ADR 010 avoided by selecting per-target
`gpui_platform_windows`/`macos`/`linux` instead of the umbrella crate.

## Decision

- **Depend on the layers, not the facade.** Add `gpui-base = "=1.2.0"`,
  `gpui-component = "=1.2.0"` and `gpui-kit-assets = "=1.2.0"`
  (`gpui-pre`, `bundled`) with exact pins. The layer crates depend only on
  `gpui = "=0.3.0"`, which unifies with the workspace `gpui = "0.3"` (locked
  at 0.3.0) and does not pull `gpui_platform`. Only the `gpui-pre` backend is
  supported; `gpui-fast`, `gpui-shell` and the other workspace crates are
  non-goals.
- **One Cargo feature in `crates/korvid`.** `kit = ["dep:gpui-base",
  "dep:gpui-component", "dep:gpui-kit-assets"]` is in `default` so the stock
  runner, in-process dev and generated hosts include it. Embedders and
  generated dynamic-plugin cdylibs (ADR 024) disable default features and stay
  free of GPUI. `gpui-component`'s optional tree-sitter/syntect/speech/
  inspector features stay off.
- **Initialize once per GPUI application.** `kit::ensure_init(cx)` runs at the
  top of `Shared::launch`, guarded by an `App` global so it is idempotent,
  survives dev realm reloads and also covers GPUI view tests. It calls
  `gpui_component::init(cx)` (which runs `gpui_base::init`). Headless paths
  never call it.
- **Every window root is a `gpui_base::Root`.** `Shared::begin_open` wraps the
  `JsView` entity in `Root::new(view, window, cx)`, giving windows the text
  selection layer, overlay plugin slots and Tab/Copy key bindings. Window
  lookup goes through one `window_js_view(handle, cx)` helper that resolves a
  `JsView` directly or through `Root::view()`; the six former
  `downcast::<JsView>()` sites in `host.rs` use it. The `JsView` entity itself
  is still retained across reloads (ADR 016/019).
- **Composite asset source.** `Assets` serves project bundle files first and
  bundled `gpui-kit-assets` icons second (path prefix `icons/`). `has()` also
  consults the kit source so `svg().path("icons/<name>.svg")` passes
  conversion checks. Kit icons are static and unaffected by `replace_from`.
- **JS surface arrives in phases.** Phase 1 adds real `gpui_base::Scrollbar`
  elements for overflow containers and `uniformList`, and a built-in
  `"korvid/kit"` theme module. Phase 2 adds one `kit` descriptor node backed
  by a component registry and stateful entities carried across reloads. The
  full plan, diagrams and risks are in `docs/gpui-kit.md`.

## Consequences

- Korvid gets text selection/copy, overlay infrastructure and the basis for
  real scrollbars and gpui-kit widgets without changing the JSON descriptor
  pipeline or headless mode.
- `crates/korvid` gains build time and binary size from the kit layers;
  Phase 0 records the measurement, and `default-features = false` remains an
  escape hatch. The feature default is revisited if the cost is unacceptable.
- Upstream `gpui-kit` releases weekly and pins GPUI exactly. The workspace
  pins are exact and each bump goes through the workspace gate and kit view
  tests.
- Root brings user-visible focus/key handling and a text selection layer;
  existing input, focus and opaque/transparent background tests must keep
  passing. Any key conflict is resolved by context/binding adjustments.
- Revisiting the facade later (if upstream splits `gpui_platform` out of
  `gpui-pre`) is an import change, not a design change.

## Alternatives considered

- **Facade crate `gpui-kit`** — blocked by the verified `unicode-properties`
  resolution conflict with Slag (ADR 010). Patching or vendoring
  `gpui_platform_web` was rejected as maintaining a stack we do not use on
  desktop.
- **`gpui-fast` backend** — a different engine and platform stack; rejected.
- **Host-plugin-only exposure** — the ADR 024 ABI does not link GPUI, so
  plugins cannot render components, and stock apps would miss them.
- **Continue hand-building primitives** — duplicates behavior gpui-kit already
  tests and maintains; rejected for the long term.
