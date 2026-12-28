# ADR 009 — Runtime stack: Slag pin, GPUI 0.3 and workspace boundaries

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, `docs/cli.md`, ADR 001 (name), ADR 005, ADR 008

## Context

The bindings depend on two moving external projects: the Slag JavaScript engine
(a git dependency) and GPUI (a rapidly evolving Rust UI framework). The project
also needs a crate layout that keeps the runtime boundary clear before the
first implementation milestone.

## Decision

### Dependencies

- **Slag** is pinned to
  `{ git = "https://github.com/sdgoij/slag", rev = "187870662928f711bf60bb7c41f02fc3acea1d1f" }`.
  Changing the rev is a deliberate dependency change with a reason in the
  commit (and a test run against the embedding API it touches).
- **GPUI** is `0.3.0`. On Linux the `wayland` and `x11` features are named
  explicitly, and on macOS `font-kit` is named, because GPUI compiles those
  backends to no-ops or omits text without them. ADR 010 selects the
  per-target `gpui_platform_*` backend crates directly instead of the
  `gpui_platform` selector, whose web backend conflicts with Slag's
  `unicode-properties` requirement at resolution time.
- **Rust** is pinned to `1.100.1` in `rust-toolchain.toml` (`rustfmt` and
  `clippy` included, minimal profile). GPUI 0.3 requires this generation of the
  toolchain (`std::ops::DropGuard` stabilised); bumping the pin follows a GPUI
  or dependency requirement, in the same commit.

### Workspace boundaries

| Crate | Responsibility |
|---|---|
| `korvid` | Bindings library: Slag host bootstrap, JS prelude (`"korvid"` module), element conversion, event dispatch, job pump, `HostPlugin`/`HostBuilder`, runner runtime (`korvid::runner::run_with_plugin`), disk source and dev reload |
| `glob` | Include-glob patterns shared by the CLI manifest and the runtime disk source |
| `contract` | Rust-owned JS API schema and `gen-types` generator for `types/korvid.d.ts` (ADR 018) |
| `macros` | `#[korvid::plugin]` proc macro exporting the `korvid_plugin()` symbol |
| `runner` | Thin binary over `korvid::runner::run_with_plugin(NullPlugin)` used for prebuilt/stock runners |
| `cli` | The `korvid` CLI: manifest, plugin discovery, module collection, snapshot payload/footer encoding, runner selection, dev/build/plugin-host workflows; may use Slag's parser/wasm validation for `check` |
| `testkit` | Dev-only fakes/helpers when a test needs shared fixtures; never a production dependency |
| `types/korvid.d.ts` | The JS API contract (not a crate) |

- `korvid` is the only crate that installs the host functions and talks to GPUI
  and the Slag embedding API at runtime. `runner` and plugin-host generated
  hosts depend on `korvid`; `cli` packs data and invokes runners.
- `unsafe` is forbidden workspace-wide; a boundary that needs it is an ADR with
  a module-level allow and a `SAFETY:` note per call.
- Shared helper types live with their owner; no `utils` crate is created until
  two crates genuinely share a primitive.
- The JS API version is the major/minor carried in the snapshot footer
  (ADR 007) and declared in `types/korvid.d.ts`; additive changes bump minor,
  breaking changes bump major.

## Consequences

- A single engine pin and a single GPUI version keep the host and prebuilt
  runners consistent.
- The `korvid` crate boundary is the one place to audit for native/host
  surface; CLI and packaging changes cannot accidentally change the runtime
  ABI.
- Linux builds need GPUI's system packages (X11/Wayland/fontconfig dev
  packages); CI and CONTRIBUTING name the set. macOS builds need `font-kit`.
- Switching GPUI or Slag later is a dependency change with a known blast radius:
  `korvid` plus the runner artifacts, not the CLI's project format.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Track Slag `main` or a floating branch | An embedding API change would break the host without a deliberate pin bump and test run |
| Bind GPUI 0.2.x (the earlier hello-gpui example) | GPUI 0.3 is current and uses `gpui_platform`; starting on the older API would need a migration immediately |
| Put the runner logic in `cli` | The CLI would link GPUI/the engine and duplicate runtime behavior; the runner needs to be a standalone executable |
| A single `korvid` crate containing CLI too | Mixes runtime ABI with project tooling and makes prebuilt runner artifacts harder to reason about |
| No pinned Rust toolchain | GPUI's minimum moves; a pinned toolchain makes builds reproducible and keeps `rustfmt`/`clippy` versions aligned with CI |

## Amendment log

- 2026-12-27: The GPUI platform selection changed from `gpui_platform` to the
  per-target backend crates; see ADR 010. The dependency pins and workspace
  boundaries above are unchanged.
- 2026-12-27: The Slag pin moved to `7e4208e` for the module snapshot embed API
  (ADR 017).
- 2026-12-27: The Slag pin moved to `baa9810b` for the compiled-build API:
  `Context::loaded_modules`, `JsModule::requested_exports`, module kinds in
  module snapshot records, and restored functions keeping their declaring
  script/module name and source line/column (ADR 017).
- 2026-12-27: The workspace gained `macros` (originally `korvid-macros`) and the `HostPlugin`
  extension point for host plugins (ADR 015); dependency pins are unchanged.
- 2026-12-27: The workspace gained `glob` (originally `korvid-glob`) so the CLI manifest and the
  runtime's disk source share one include-glob implementation (ADR 016).
- 2026-12-28: The workspace gained `contract`, the Rust-owned JS API schema
  that generates `types/korvid.d.ts` (ADR 018); dependency pins are unchanged.
- 2026-12-28: The Slag pin moved to `d977d16a` for the parser headroom retry
  (`1a577d34`) and configurable classic/module JSX (`d977d16a`). Slag's snapshot
  format moved to version 3, so compiled snapshots from the old pin are
  refused and must be regenerated.
- 2026-12-28: The Slag pin moved to `18787066` for the development module hot
  replacement API (`Context::replace_modules`, `module_dependencies`,
  `module_importers`; Slag ADR 019). The Slag snapshot format is unchanged.
