# ADR 015 — Host plugins replace the basic/full build modes

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 005 (runner matrix), ADR 008 (shared layout),
  ADR 009 (runtime stack), ADR 016 (disk execution), ADR 017 (compiled snapshots)

## Context

The initial design had two build modes: `basic` appended a payload to a
prebuilt runner embedded in the CLI, and `full` generated a host crate, built
it with Cargo and appended the same payload. The split conflated two separate
questions: *which runner binary runs the app* and *what kind of project it is*.
Every build already produces the same artifact, and custom Rust was the only
real difference; `mode = "auto"` existed mostly to choose between them.

The comparable setup in `noctis` (the GE project) makes the intended model
clear: the stock binary runs with no plugin, and a project that carries Rust is
a plugin crate that the tool links into a generated binary. `noctis` discovers
the project's Rust from its `Cargo.toml`, exports the plugin through a
`#[noctis::plugin]` symbol rather than a manifest entry, and keeps one
`Plugin` trait as the extension point.

## Decision

- **There are no `basic` and `full` modes.** `[build].mode`, the `[full]`
  manifest section and the `--mode` flag are removed. A project either uses the
  **stock runner** or carries a **host plugin**.
- **Stock runner:** the prebuilt runner embedded in the CLI for the supported
  target matrix (ADR 005 still holds for the matrix, embedding pipeline and
  no-signing rule). It is the no-plugin path and needs no Rust toolchain.
- **Host plugin:** a project that carries Rust is detected from a root
  `Cargo.toml` (a package, or a workspace naming its plugin crate — the
  `noctis` discovery rule). The plugin crate implements `korvid::HostPlugin`
  and annotates its plugin type with `#[korvid::plugin]`, which exports the
  `korvid_plugin` symbol the generated host calls. No manifest entry names the
  crate or function. The manifest has no `[host]` table for the crate path.
- **`HostPlugin` trait:** the extension point is
  `trait HostPlugin { fn register(&self, host: &mut HostBuilder) -> HostResult; }`
  (`HostBuilder` stays the registration surface). The old free
  `register(&mut HostBuilder)` function migrates to a trait implementation;
  `NullPlugin` is the stock path.
- **Generated host crate:** for a plugin project the CLI generates a crate
  under `target/korvid/host/` that depends on `korvid` and the discovered
  plugin crate, calls `korvid_plugin()` and runs
  `korvid::runner::run_with_plugin(plugin)`. It mirrors the plugin crate's
  `korvid` dependency source so the trait resolves to one crate identity. The
  same generated host serves `run`, `dev`, `test` and `build`; `build` copies
  it and appends the payload (ADR 017). The stock `runner` binary is the same
  entry point with `NullPlugin`; the CLI remains a driver and does not link the
  plugin itself.
- **Host modules:** a plugin project may import bare specifiers; the plugin is
  the authority for which ones exist. `check` accepts bare specifiers when the
  project carries a host plugin, and an unregistered specifier fails at startup
  naming it. `[full] modules` is removed.
- **Cargo knobs:** the plugin crate's own `Cargo.toml` carries its `korvid`
  dependency and features; the removed `[full] features`/`korvid` manifest
  knobs have no replacement. The generated host mirrors that dependency.
- `korvid test` on a plugin project builds/runs the plugin host headless so
  host globals and modules are visible, as full-mode tests did. `doctor`
  reports stock runner targets and whether Cargo is available for plugin
  projects, with no modes line.
- A new workspace proc-macro crate provides `#[korvid::plugin]`; the CLI
  discovers the exported symbol rather than parsing a function name.

## Consequences

- The manifest names only the app; Rust is opt-in by the presence of
  `Cargo.toml`, and the stock runner path has no stray flags or tables.
- Pre-1.0 migration is a clean break: a manifest with `mode` or `[full]` is
  rejected with a diagnostic pointing at the plugin discovery rule.
- Plugin iteration keeps one host binary per project; JS changes do not relink
  it (ADR 016), Rust changes rebuild and restart it.
- ADR 008 is superseded: stock and plugin runners still share one artifact,
  but the mode split it described is gone. ADR 005's runner matrix, embedding
  pipeline and unsigned-output rule remain the stock-runner policy.
- `check` can no longer verify bare host-module specifiers statically; a typo
  becomes a startup error instead of a build error.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep `basic`/`full` modes | Two names for one artifact; every new capability would need a rule for both |
| Manifest `[host] crate = "..."` plus a convention function | Duplicates what `Cargo.toml` and an exported symbol already say; drifts if the path moves |
| Dynamically load the plugin as a dylib | Needs an unstable ABI, `unsafe` loading and per-platform build details; a generated linked binary is simpler and already cached by Cargo |
| Link the plugin into the CLI itself and dispatch like `noctis`'s tool | The Korvid CLI is a driver; only the host process needs the plugin, so a generated host binary is enough |
| Keep a manifest list of host modules for `check` | The plugin owns its modules; a second list is one more thing to keep in sync until it drifts |

## Amendment log

- 2026-12-27: Implemented in `crates/korvid` (`HostPlugin`, `NullPlugin`,
  `runner::run_with_plugin`), `crates/macros` (`#[korvid::plugin]`,
  exports `korvid_plugin()`), `crates/cli` (`plugin::discover`, generated host
  under `target/korvid/host/` with Cargo cache in `target/korvid/plugin`), the
  stock runner binary, and `examples/host` restructured as a virtual workspace
  whose `rust/` member is the plugin. Manifests with `[full]` or `[build].mode`
  are rejected with plugin-discovery diagnostics; no format-version bump
  because the project is pre-`v0.1.0`.
- 2026-12-29: ADR 023 splits the generated host into a packaged `host` bin
  (`run_packaged_with_plugin`) and a dev/test `host-dev` bin
  (`run_dev_with_plugin`); stock dev/test run in the CLI process and never use
  a generated host. Plugin builds pass `--target <triple>` through to the
  generated host's Cargo build.
