# ADR 008 — Basic and full modes share one runner/snapshot layout

- Status: Superseded by ADR 015
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 005 (basic runners), ADR 007 (snapshot format),
  ADR 015 (host plugins)

## Context

The CLI has two build modes: `basic` uses a prebuilt runner embedded in the
CLI, and `full` builds a host with Cargo so the project can bring custom Rust
and custom crate features. It would be easy to give each mode its own output
format, but then the runtime loader, footer handling and testing would fork.

## Decision

Both modes produce the **same artifact** — `[runner executable][payload][footer]`
(ADR 007) — and use the same runtime loader and JS prelude.

- **Basic:** the runner bytes come from the CLI's embedded runner table (ADR
  005); the CLI concatenates them with the newly built payload and footer.
- **Full:** the CLI generates a small host crate under `target/korvid/host/`
  (depending on `korvid` at the CLI version, plus the project's optional
  `[full] host` crate), runs `cargo build --release|--profile dev [--target T]`,
  copies the produced binary to the output path, and appends the payload and
  footer to that copy. Cargo's own target artifact is never modified.
- The host crate's `src/main.rs` constructs a `HostBuilder`, calls the user
  crate's `register(&mut host)` when configured, and calls
  `korvid::runner::run(host)`. The prebuilt `runner` binary is the same
  pattern with the default host (`korvid::runner::run_default()`).
- The generated host crate is regenerated when the manifest/host configuration
  changes; Cargo caching applies to its dependencies.
- Because the snapshot is attached after the Rust binary is built, changing
  only project JS/WASM/assets makes the next full-mode `korvid build` a Cargo
  no-op followed by a file copy/append; it does not relink the host.
- The user host crate contract is a library exposing
  `pub fn register(host: &mut korvid::HostBuilder) -> korvid::HostResult`.
  The `register` boundary and the settled `HostBuilder` surface
  (`register_fn`, `register_module`, `on_launch`; see `docs/cli.md`) are fixed
  here.
- The mode is chosen from `korvid.toml` (`mode = "auto" | "basic" | "full"`;
  `auto` selects `full` when a `[full] host` is configured, otherwise `basic`)
  and overridable with `--mode`.

## Consequences

- One loader, one footer reader, one compatibility check and one test suite
  cover both modes.
- Full-mode iteration on JS is cheap; only Rust changes pay the Cargo cost.
- Basic mode is a strict subset of full mode's runtime behavior: same prelude,
  same snapshot, same JS API version. It only lacks custom Rust/features.
- The generated crate is a build cache under `target/korvid/host/`, not a
  user-edited source tree; power users who need to change the runner's own main
  can use the `korvid` crate directly in their own Rust binary.
- Two runners exist for the same app surface; CI must smoke-test both modes.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Embed snapshot in full mode via `include_bytes!` | Requires a Rust rebuild for every JS edit; defeats the fast full-mode loop |
| Separate full-mode bundle layout | Duplicate loader, footer and compatibility logic; harder to test |
| Have the CLI build a full-mode host for basic too | Requires the Rust toolchain in basic mode, which is the thing basic exists to avoid |
| Modify the Cargo output binary in place | Corrupts a build cache artifact that Cargo may reuse; copying first keeps Cargo's output intact |

## Amendment log

- 2026-12-27: full mode supports `--profile dev|release` (`build` defaults to
  release, `dev` uses dev); the `HostBuilder` surface is settled and recorded
  in `docs/cli.md`.
- 2026-12-27: host binaries enter through `korvid::runner::run_host`, which
  also serves headless test runs when `KORVID_TEST` is set (ADR 011).
- 2026-12-27: superseded by ADR 015. The shared `[runner][payload][footer]`
  artifact and the copy-then-append rule survive for stock and plugin runners;
  the `basic`/`full` mode split and the `[full]` manifest section are removed.
