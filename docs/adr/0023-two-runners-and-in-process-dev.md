# ADR 023 — Two runner roles: embedded packaged runner and in-command dev runner

- Status: Accepted
- Date: 2026-12-29
- Related: `docs/cli.md`, `docs/hot-reload.md`, ADR 005 (runner matrix),
  ADR 011 (headless tests), ADR 015 (host plugins), ADR 016 (disk execution),
  ADR 019 (state-preserving reload), ADR 022 (module hot replacement),
  ADR 024 (dev-only dynamic plugin loading, future option)

## Summary

Korvid currently has one runner binary that does three jobs: it is the base of
`korvid build` output, the disk-backed `run`/`dev` host when
`KORVID_DISK_CONFIG` is set, and the headless test host when `KORVID_TEST` is
set. `korvid run`, `dev` and `test` obtain that binary by extracting the
embedded copy (stock projects) or building a generated host (plugin projects)
and spawning it as a child process.

This proposal separates the two roles:

1. **Embedded runner** — `crates/runner`, the base executable for binaries
   produced by `korvid build` (`korvid build` appends the compiled snapshot to
   it). The CLI build compiles and embeds it itself, following `pietrs`: the
   runner artifact is produced from source at CLI build time and its location
   is computed, not supplied by an environment variable. The runner only runs
   the snapshot appended to itself.
2. **Dev/run runner** — a library session in `crates/korvid` invoked directly
   by the `korvid` CLI process. It loads the project from disk, creates the
   GPUI application, starts the project watcher and keeps hot reload/realm
   swap in process. There is no external runner binary and no `KORVID_DISK_CONFIG`
   handoff for stock projects. `korvid test` for a stock project runs the same
   disk bundle headlessly in process.

Host-plugin projects remain the one exception: their plugin is Rust code that
must be linked into a process. The CLI still builds and runs a generated
`host-dev` binary for them, but that binary uses the same dev session library
and is distinctly a plugin host, not the stock runner.

`KORVID_RUNNERS_DIR` is removed. It was a staging convention for prebuilt
runner bytes; the build now determines the runner source and output locations
itself.

## Current architecture

```mermaid
flowchart TB
    subgraph Build["Build path"]
        RUN["crates/runner<br/>run_with_plugin(NullPlugin)"]
        RUN -->|KORVID_RUNNERS_DIR| EMB["CLI embedded runner table"]
        EMB --> BUILD["korvid build"]
        BUILD -->|"runner + payload + footer"| APP["dist/app"]
        HOST["generated plugin host<br/>run_with_plugin(plugin)"] --> BUILD
    end

    subgraph Dev["run / dev / test path"]
        CLI["korvid CLI"]
        CLI -->|stock: extract bytes to cache| EXE["target/korvid/runner/.../runner.exe"]
        CLI -->|plugin: cargo build| HOSTDEV["target/korvid/plugin/.../host.exe"]
        CLI -->|"spawn with KORVID_DISK_CONFIG / KORVID_TEST"| CHILD["child host process"]
        EXE --> CHILD
        HOSTDEV --> CHILD
        CHILD --> RT["korvid host dispatch<br/>KORVID_TEST → headless tests<br/>KORVID_DISK_CONFIG → disk + watcher<br/>else → embedded snapshot"]
    end
```

Relevant code today:

- `crates/runner/src/main.rs` is a thin main over
  `korvid::runner::run_with_plugin(NullPlugin)`.
- `crates/korvid/src/runner.rs::run_with_plugin` calls
  `run_host_with_factory`, which selects test mode (`KORVID_TEST`), disk mode
  (`KORVID_DISK_CONFIG`) or the embedded snapshot.
- `crates/cli/build.rs` reads runner bytes from `KORVID_RUNNERS_DIR` and
  generates the embedded table (`OUT_DIR/runners.rs`). `crates/cli/src/runners.rs`
  wraps it.
- `crates/cli/src/commands.rs::dev` calls `build::host_runner`, writes
  `KORVID_DISK_CONFIG` JSON with `disk_config`, spawns the host as a child and
  polls it while a separate CLI watcher watches the manifest and plugin sources.
- `crates/cli/src/test.rs::run_tests` calls `build::host_runner`, sets
  `KORVID_TEST=1` and spawns the child.
- `crates/cli/src/build.rs::host_runner` extracts the embedded stock runner to
  `target/korvid/runner/<cli-version>/<target>/runner[.exe]` (or builds the
  generated plugin host).
- `crates/cli/src/build.rs::build_stock` uses the embedded runner bytes as the
  base for packaged output.
- `crates/cli/Cargo.toml` only has `korvid` as a dev-dependency; the CLI cannot
  host a runtime session in its own process.
- `Justfile` stages a debug runner with `just runner` into
  `target/korvid/runners/`; `just react` passes `KORVID_RUNNERS_DIR` so
  `cargo run -p cli -- dev` can extract a runner.

## Problems with the current split

1. **Development depends on the packaging artifact.** A CLI built without
   `KORVID_RUNNERS_DIR` cannot run `korvid run`, `dev` or `test` at all
   ("no embedded runner for target ..."), even though none of them packages
   anything. `cargo run -p cli -- run` fails until a runner has been staged.
2. **Runner embedding depends on an external staging variable.** `just runner`
   or a release pipeline must copy runner files into a directory the caller
   names with `KORVID_RUNNERS_DIR` at CLI build time. The runner is already a
   workspace crate with a known source path; the build should compile it and
   know its artifact path itself, as `pietrs` does in
   `crates/aot/build.rs`.
3. **Extracting a runner is pure overhead for source runs.** The CLI copies a
   multi-megabyte binary into `target/korvid/runner/` for every version/target
   just to run scripts from disk.
4. **One binary has three incompatible contracts.** The packaged app runner
   should only read its own appended snapshot. Instead it also contains dev and
   test entry points selected by hidden environment variables; an embedded app
   can be steered into disk mode by environment. `crates/runner` cannot be
   described as "the packaged app entry point".
5. **A process boundary that buys nothing for stock projects.** The CLI spawns
   a child, then polls its exit and restarts it, just to start a runtime the
   CLI could call directly. `korvid test` is headless and needs no separate
   process or GPUI platform at all.
6. **Orchestration is split across two watchers and two loops.** The child owns
   the JS/asset watcher and reload loop; the CLI owns the manifest/plugin
   watcher and restart loop. The stock path pays for the plugin path's process
   lifecycle.
7. **The plugin exception leaks into the stock path.** The generated plugin
   host and the stock runner share one entry point and one env-variable
   protocol, so changing plugin hosting also changes the stock runner contract.

## Goals

- `korvid run`, `dev` and `test` work in a source build of the CLI without any
  runner staging for stock projects.
- `korvid build` keeps producing `[runner][payload][footer]` with no change to
  the artifact layout or footer (ADR 007/017).
- The stock runner is compiled and embedded by the CLI build itself. No
  `KORVID_RUNNERS_DIR`; all runner artifact locations are derived from the
  workspace, target and profile.
- **Cross-compiling GPUI runners from one host to every other desktop target
  is supported.** The build script is target-parametric: it builds the runner
  for the host and, when the target's cross toolchain is configured, for
  additional targets in the desktop matrix using `cargo build --target`.
- **The fixed prebuilt supported-target matrix is removed from `korvid
  build`.** There is no baked-in matrix of prebuilt runner bytes; the target
  set a CLI supports is the set its build compiled and embedded. `korvid build
  --target` selects from that set and reports how to add a target when its
  runner was not compiled.
- **Cross-compiling host plugins is supported** through the same target and
  cross-toolchain path as runners: `korvid build --target <triple>` builds the
  generated plugin host for that target. Plugin discovery may become
  target-aware if the cross build needs target-specific plugin metadata; the
  root-`Cargo.toml` discovery rule is not otherwise assumed to stay
  unchanged.
- The packaged runner (`crates/runner` and the packaged plugin host) only runs
  the snapshot appended to it. Dev/test behavior is not reachable from a built
  app.
- The CLI process hosts stock `run`/`dev` in process: project load, check,
  disk bundle, GPUI application, file watcher and hot reload all happen in the
  command's process.
- Stock `test` runs in process headlessly.
- Host-plugin projects keep working with their Rust plugin linked in a
  generated host binary.

## Non-goals

- Dynamic plugin loading (`dylib`/ABI): still rejected for the same reason as
  ADR 015.
- Changing the reload/hot-update semantics in ADR 019/022; this is about which
  process owns the session and how a session is started.
- Supporting a GUI-less `dev` or a remote dev server.

## Proposed architecture

### The two runner roles

| Role | Implementation | Entry point | Used by |
|---|---|---|---|
| Embedded runner (packaged) | `crates/runner` binary, compiled at CLI build time and embedded | `korvid::runner::run_packaged_with_plugin(NullPlugin)` | base bytes of `korvid build` output |
| Dev/run runner | `korvid::dev` library, called directly from the CLI process | `korvid::dev::run_app(config, plugin, control)` | stock `korvid run`, `korvid dev` |
| Headless test session | `korvid::dev::run_tests(config, plugin)` over `testing::run_tests` | called directly from the CLI process | stock `korvid test` |
| Packaged plugin host | generated `host` bin from `target/korvid/host/` | `korvid::runner::run_packaged_with_plugin(plugin)` | base executable of `korvid build` for plugin projects |
| Dev plugin host | generated `host-dev` bin from `target/korvid/host/` | `korvid::runner::run_dev_with_plugin(plugin)` reading process env | plugin `run`/`dev`/`test` (process boundary required) |

The distinction is by *entry point and contract*, not by a new binary kind:
the same `korvid` runtime crate provides the session code. A packaged runner
cannot enter dev mode because its entry point does not inspect disk config or
test environment.

### Runner embedding at CLI build time

`pietrs` does this in `crates/aot/build.rs`: it runs `rustc` on the runner
source for each target, writes the output under `OUT_DIR` and generates a
`runners.rs` table with `include_bytes!` pointing at those known paths. There
is no directory environment variable.

Korvid uses the same shape, with one difference: the Korvid runner is a
multi-crate Cargo binary (it links GPUI and Slag), so a single `rustc`
invocation is not enough. `crates/cli/build.rs` therefore invokes Cargo on the
workspace's `runner` package with a dedicated, known target directory:

```text
# inputs known to build.rs from Cargo's own environment
workspace_root = CARGO_MANIFEST_DIR/../..
target         = TARGET
profile        = PROFILE          # "debug" or "release"

cargo build --package runner --bin runner \
    --target <target> \
    --profile <dev for debug / release for release> \
    --target-dir <workspace_root>/target/korvid/runner-build

# always-known artifact path
<workspace_root>/target/korvid/runner-build/<target>/<debug|release>/runner[.exe]
```

`build.rs` writes `OUT_DIR/runners.rs` with `include_bytes!` entries pointing
at the absolute artifact path, so `crates/cli/src/runners.rs` keeps its
`embedded_targets()` / `runner_for(target)` surface. The host target's runner
is always present in the CLI automatically; a plain `cargo build -p cli` (or
`cargo run -p cli -- build`) needs no staging step.

The nested Cargo build does not depend on `cli`, so it cannot recurse. It uses
its own target directory because the outer Cargo process holds the workspace
target directory; the cost is one extra compiled copy of the runner
dependencies in `target/korvid/runner-build`, cached across rebuilds.
`build.rs` prints `cargo:rerun-if-changed` for the runner/korvid sources and
workspace manifests so Cargo re-runs when the runner changes, and nested Cargo
itself skips an up-to-date build.

**Cross-compilation and the target set.** Runner compilation is
*expected to handle multiple targets*, not the host alone. The target list is
part of the build-time configuration next to `build.rs` (the desktop matrix:
Windows x86_64, Linux x86_64, macOS arm64/x86_64), not a directory of prebuilt
artifacts. For each target, `build.rs` runs the same nested Cargo build with
`--target <triple>` into the same dedicated target directory:

```text
<workspace_root>/target/korvid/runner-build/<triple>/<debug|release>/runner[.exe]
```

The actual linkers, SDKs and sysroots come from Cargo's target configuration
and the cross toolchain installed on the host (for example `cargo-xwin`/
Windows SDK, `zig`/`cross` or a Linux sysroot, an osxcross macOS SDK). The
build script does not invent a toolchain: the host target is always compiled,
and any additional matrix target whose `rustc` target and linker are available
is compiled and embedded. Missing cross toolchains are reported as a build
warning and the target is absent from the embedded table (release CI installs
the full toolchain set so one host produces the whole matrix). `korvid build
--target <triple>` validates against the runners actually compiled into the
CLI and names the missing target otherwise.

The fixed "supported-target matrix" of prebuilt runner bytes from ADR 005 is
therefore removed from `korvid build`: `crates/cli/src/runners.rs` exposes the
targets the build compiled, and `doctor` reports them. There is no
`target/korvid/runners` collection directory and no `KORVID_RUNNERS_DIR`.

### Proposed build-time and runtime flow

```mermaid
flowchart TB
    subgraph BuildTime["CLI build time (crates/cli/build.rs)"]
        SRC["crates/runner + crates/korvid"] --> NEST["nested cargo build per target<br/>--package runner --target TRIPLE<br/>cross toolchain for extra targets<br/>--target-dir target/korvid/runner-build"]
        NEST --> ART["known artifacts per target<br/>runner-build/TRIPLE/profile/runner[.exe]"]
        ART --> TABLE["OUT_DIR/runners.rs<br/>include_bytes!(known path)"]
        TABLE --> CLIBIN["korvid CLI binary"]
    end

    subgraph Packaged["Packaged path (unchanged artifact)"]
        STOCK["crates/runner<br/>run_packaged_with_plugin(NullPlugin)"]
        STOCK --> CLIBIN
        CLIBIN --> BUILD["korvid build"]
        PHOST["generated host bin<br/>run_packaged_with_plugin(plugin)"] --> BUILD
        BUILD -->|"runner + snapshot + footer"| APP["dist/app<br/>snapshot only"]
    end

    subgraph InProcess["In-command dev/run path (stock project)"]
        CLI["korvid CLI process<br/>links korvid runtime"]
        CLI --> PREP["project load + check"]
        PREP --> DEV["korvid::dev::run_app<br/>DiskConfig + NullPlugin"]
        DEV --> GPUI["GPUI Application<br/>Shared realm from disk"]
        GPUI --> RW["runtime disk watcher<br/>included JS/assets"]
        RW --> HOT["hot update or state-preserving reload"]
        CLI --> MW["CLI manifest watcher thread<br/>korvid.toml + project model"]
        MW -->|"new DiskConfig"| GPUI
        CLI --> TEST["korvid::dev::run_tests<br/>headless, no GPUI"]
    end

    subgraph Plugin["Plugin path (Rust linked into host)"]
        CLI -->|"cargo build --bin host-dev"| DHOST["generated host-dev process"]
        DHOST --> DEV2["same korvid::dev session<br/>with the plugin's HostBuilder"]
    end
```

### Crate and dependency boundaries

```mermaid
flowchart LR
    runner["crates/runner<br/>packaged binary"] --> korvid["crates/korvid<br/>runtime + dev session + testing"]
    cli["crates/cli<br/>korvid command"] --> korvid
    cli -. "build.rs compiles + embeds runner" .-> runner
    host["generated plugin host<br/>host / host-dev"] --> korvid
    cli --> slag["slag engine<br/>(check parser)"]
```

- `crates/korvid` owns runtime behavior: `runner` packaged entries, `dev`
  session, disk source, watcher, hot update/reload, headless tests.
- `crates/cli` owns the project model, manifest parsing, `check`, snapshot
  compilation, runner compilation/embedding, and the lifecycle of a dev
  command. To run stock dev in process it gains a normal dependency on
  `korvid` (currently only a dev-dependency). `korvid` does not depend on
  `cli`.
- `crates/runner` remains a thin binary that calls the packaged entry with
  `NullPlugin`; `crates/cli/build.rs` compiles it and embeds the result.

Tradeoff: the CLI binary now links GPUI/Slag runtime code in addition to the
embedded host runner bytes. That is the cost of in-process dev; the workspace
already builds GPUI and Slag for tests.

### `korvid` dev session API

`DiskConfig` becomes the public Rust description of a disk-backed session (it
already carries root, entry, includes, capabilities, module aliases and watch).
The CLI builds it from `Project` directly instead of serializing JSON and
passing it through an environment variable.

The shape of the new surface (names are indicative):

```rust
// korvid::dev — used in process by the CLI for stock projects and by the
// generated host-dev binary for plugin projects.

pub struct DevSession {
    pub disk: DiskConfig,
    pub watch: bool,
    pub argv: Vec<String>,
}

pub enum DevCommand {
    Reload(DiskConfig), // manifest/config change from the CLI
}

pub fn run_app(
    session: DevSession,
    plugin: impl HostPlugin + 'static,
    control: Option<DevControlReceiver>,
) -> Result<(), RunnerError>;

pub fn run_tests(
    config: DiskConfig,
    argv: Vec<String>,
    plugin: impl HostPlugin + 'static,
) -> Result<TestReport, RunnerError>;
```

- `run_app` creates the GPUI application on the calling (main) thread, loads
  the disk bundle, calls `Shared::prepare`, launches `main(app)`, spawns the
  runtime disk watcher when `watch` is true, and blocks until the app exits.
  It returns the startup error (if any) through `RunnerError`.
- `run_tests` loads the disk bundle and calls `testing::run_tests` on the
  current host without touching GPUI. The CLI prints the report and maps
  failures to a non-zero exit code.
- `DevCommand::Reload` is delivered by an async task on the GPUI context; it
  applies a new `DiskConfig` by restarting the runtime watcher with the new
  include globs and calling the existing `Shared::reload` (state-preserving
  realm swap, ADR 019). On failure the old realm and old config stay live and
  the error overlay path is used, exactly like a failed file reload.

### `runner` packaged API

- `crates/runner` and the generated packaged plugin host call
  `run_packaged_with_plugin`: load the snapshot appended to the running
  executable (`load_default_snapshot`) and run it with the given plugin. It
  never reads `KORVID_DISK_CONFIG` or `KORVID_TEST` and never loads a project
  from disk.
- `run_with_plugin`/`run_host_with_factory` are refactored around two
  explicit entry points:
  - `run_packaged_with_plugin(plugin) -> u8` (packaged apps, also used by
    `crates/runner` with `NullPlugin`).
  - `run_dev_with_plugin(plugin) -> u8` (generated `host-dev` only): reads the
    internal dev handoff (`KORVID_DISK_CONFIG`, optionally `KORVID_TEST`) and
    calls `korvid::dev::run_app` or `korvid::dev::run_tests`.
- `run_default`, `run_default_with`, `run_bundle`, `run_host` keep their
  packaged behavior. `test_mode_requested`/`KORVID_TEST` handling in the
  packaged path is removed.

### Generated plugin host

The generated host crate keeps one manifest (one dependency block, one plugin
crate) but exposes two binaries:

```toml
[[bin]]
name = "host"
path = "src/main.rs"      # packaged: run_packaged_with_plugin(plugin())

[[bin]]
name = "host-dev"
path = "src/dev.rs"       # dev/test: run_dev_with_plugin(plugin())
```

- `korvid build` for a plugin project builds `--bin host` and appends the
  snapshot. A packaged plugin app cannot enter dev mode.
- **Host plugins cross-compile with the same target path as the stock
  runner.** `korvid build --target <triple>` passes `--target <triple>` to the
  generated host's Cargo build and uses the same cross-toolchain configuration
  as runner compilation. The plugin crate's own dependencies must be
  cross-compilable for the target; failures name the target and the cargo
  error. Plugin discovery may be extended to expose target-specific metadata
  (features, supported targets) rather than assuming the current root
  `Cargo.toml` rule is sufficient for cross builds.
- Stock and plugin `run`/`dev`/`test` build `--bin host-dev` for the host
  target with the dev profile and spawn it. This is the unavoidable process
  boundary for a linked Rust plugin; the CLI still owns the manifest/plugin
  watcher and restart lifecycle for this case.
- `KORVID_DISK_CONFIG` and `KORVID_TEST` remain only as the internal handoff
  across this plugin-host process boundary. They are not read by stock dev or
  by any packaged app.

### CLI command flows

`korvid run` (stock):

```mermaid
sequenceDiagram
    participant U as User
    participant CLI as korvid process (main thread)
    participant RT as korvid::dev session
    U->>CLI: korvid run -- app args
    CLI->>CLI: load Project, verify_project
    CLI->>RT: run_app(DiskConfig, watch=false, argv, NullPlugin)
    RT->>RT: create GPUI app, prepare disk realm
    RT->>RT: launch main(app), process events
    U->>RT: closes window / app quits
    RT-->>CLI: Ok(()) or RunnerError
    CLI-->>U: exit code
```

`korvid dev` (stock):

```mermaid
sequenceDiagram
    participant CLI as korvid process (main thread)
    participant MW as CLI manifest watcher thread
    participant RT as GPUI session with runtime watcher
    participant FS as Project files
    FS-->>RT: JS/asset change (included globs)
    RT->>RT: hot update or state-preserving reload
    FS-->>MW: manifest change (korvid.toml)
    MW->>MW: load Project + check
    alt valid
        MW-->>RT: DevCommand::Reload(new DiskConfig)
        RT->>RT: restart watched globs + Shared::reload
    else invalid
        MW->>CLI: print diagnostic (keep current session)
    end
```

- The main thread is owned by the GPUI application; the CLI spawns the
  manifest watcher on a background thread and sends `DevCommand` values over a
  channel into the app. No polling loop, child process or kill/restart exists
  on the stock path.
- A manifest change updates config in the live session: include globs, module
  aliases, entry, capabilities and assets are re-read by `Shared::reload`
  (which prepares a fresh realm from the new bundle and swaps it in). No
  second GPUI application is created.
- `korvid test` (stock) does not create a GPUI application at all; it loads
  the test globs and calls `korvid::dev::run_tests` in process.
- `korvid run`/`dev`/`test` for a plugin project use the same CLI orchestration
  but launch `host-dev` instead of `korvid::dev` in process.

### Watcher and restart ownership

| Change | Stock project | Plugin project |
|---|---|---|
| included JS/asset | runtime watcher in `korvid::dev` → hot update (ADR 022) or state-preserving realm swap (ADR 019) in the same GPUI app | same, inside `host-dev` child |
| `korvid.toml` / manifest/capabilities/modules | CLI watcher thread reloads/checks the project and sends a new `DiskConfig` into the live session | CLI rebuilds/restarts `host-dev` child |
| root `Cargo.toml` / plugin Rust | not applicable (stock) | CLI rebuilds `host-dev` and restarts child |
| app exit | GPUI loop returns; CLI exits with the app's result | child exits; CLI exits with child status |

## Environment variables and caches

- **`KORVID_RUNNERS_DIR` is removed.** Runner source and output locations are
  derived by `crates/cli/build.rs` from the workspace, target and profile:
  every compiled target (host and cross) lands at
  `target/korvid/runner-build/<triple>/<debug|release>/runner[.exe]` and is
  embedded from that known path.
- The fixed prebuilt target matrix and the `target/korvid/runners/` collection
  directory are removed; the embedded target set is whatever the CLI build
  compiled (host always, cross targets whose toolchains are configured).
- `just runner` is removed; `just react` runs `cargo run -p cli -- dev` (or
  `korvid dev`) directly. `korvid doctor` lists embedded targets and no longer
  prints the `KORVID_RUNNERS_DIR` instruction.
- `target/korvid/runner/<cli-version>/<target>/` extraction is removed. Stock
  dev/test no longer extracts a binary.
- `KORVID_DISK_CONFIG` and `KORVID_TEST` are reduced to the internal plugin
  `host-dev` process handoff. `DiskConfig::from_env` moves out of the
  stock/packaged path and is only used by `run_dev_with_plugin`.
- `KORVID_PAYLOAD_FILE` stays retired (ADR 016).
- `korvid clean` still removes the project's `target/korvid`, which now
  contains only plugin build caches (and no extracted dev runner).

## Compatibility and tests

- **Packaged artifact**: byte layout and footer unchanged. Acceptance/e2e
  tests for `korvid build` continue to assert `[runner][payload][footer]`.
- **Embedded runner table**: `crates/cli/tests/cli.rs` currently assumes the
  test build has no embedded runners. With automatic host-runner compilation,
  the host target is always embedded; update the "no embedded runner" cases to
  use an unsupported/other target or a feature-built CLI without embedded
  runners, and assert the host target is present in `doctor`/build.
- **Build script**: test that `build.rs` outputs a runner table containing the
  host target and every cross target with an available toolchain, and that
  each artifact path exists and is non-empty; keep the nested build's cache
  directory under `target/korvid/runner-build` ignored by git. Add a
  cross-compilation case for at least one target whose toolchain is available
  in CI.
- **Unit**: `korvid::dev` session tests for `DiskConfig` → bundle, config-change
  reload and test report; `runner` tests assert packaged entry ignores dev/test
  environment.
- **E2E**: stock `run`/`dev`/`test` without any runner staging; JS hot
  update and state-preserving reload still work in the in-process session;
  manifest capability/include change reloads the live session; plugin project
  still builds `host-dev`/`host` and runs; built stock app cannot enter dev
  mode via `KORVID_DISK_CONFIG`/`KORVID_TEST`.
- **Docs**: update `docs/cli.md` (runtime loader, runner build/embedding, cross
  compilation, dev workflow, clean, doctor), `docs/hot-reload.md` (watcher
  ownership), ADR 011 amendment (in-process stock tests), ADR 015 amendment
  (two generated bins and cross-compiled plugin hosts), ADR 016 amendment
  (in-process stock dev and CLI config channel), ADR 005 amendment (prebuilt
  target matrix and `KORVID_RUNNERS_DIR` replaced by build-time host + cross
  compilation), and `Justfile` comments/recipes.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep `KORVID_RUNNERS_DIR` staging | Requires the caller to prepare a directory, keeps `just runner` and the env var in every build workflow, and says nothing about where runners come from |
| Keep the prebuilt supported-target matrix and native-only runner collection | Leaves cross-target packaging dependent on external artifact staging and a fixed matrix instead of build-time compilation; cross-compiling from one host is an explicit goal |
| Compile only the host runner at CLI build time | Simpler, but fails the cross-compilation and cross-target host-plugin goals and keeps `--target` a release-only prebuilt feature |
| `rustc` single-file compile like `pietrs`'s `crates/aot/build.rs` | The Korvid runner links GPUI and Slag through Cargo; it is not a std-only source file, so `rustc` directly would need reimplementing Cargo's dependency graph |
| Self-copy the CLI binary as the stock runner | Embeds CLI commands in every app and still leaves cross-target packaging without a runner source; a dedicated runner binary keeps the packaged contract clear |
| Keep spawning the stock runner child but skip extraction and use the CLI binary itself | The CLI binary is not a packaged runner; it would mix CLI commands into every app or require a second entry mode |
| Keep extracting the embedded runner for dev | Couples source execution to the packaging matrix and fails in runner-less source builds; extraction is pure overhead |
| Keep one universal runner binary with env-selected modes | Preserves the confusing contract and lets a packaged app enter dev mode through the environment |
| Load host plugins as dylibs | Rejected in ADR 015 (unstable ABI, unsafe loading, per-platform build details) |
| Spawn `korvid` itself for manifest restart on stock projects | Recreates process/kill plumbing and loses window state; a live config reload fits the existing realm-swap seam |
| Move dev session into `crates/runner` as a library | Would make the packaged runner binary depend on CLI-side project policy and still not be called in process by the CLI unless the CLI links it; keeping the session in `korvid` gives both CLI and plugin hosts one implementation |

## Open questions

- **Nested Cargo build cost.** Compiling the runner in `build.rs` needs its own
  target directory (`target/korvid/runner-build`), so the runner's dependency
  graph is built once there in addition to the workspace target directory.
  Verify the caching behaviour on a clean tree and whether a future stable
  Cargo artifact dependency can share the workspace target directory.
- **Cross-toolchain strategy.** Decide the supported way to provide each target's
  linker/SDK/sysroot so `build.rs` can cross-compile runners from one host
  (for example `cargo-xwin` or Windows SDK, `zig`/`cross` or a Linux sysroot,
  osxcross for macOS), whether a missing cross target is a warning (skipped) or
  an error in release builds, and how plugin discovery exposes any
  target-specific metadata needed to cross-compile host plugins.
- **GPUI application lifetime for live config changes.** The proposal keeps one
  GPUI application for a stock session and relies on `Shared::reload` plus a
  watcher restart for manifest changes. Verify that `Shared::reload` with a new
  `DiskConfig` and a replaced watcher is sufficient for include/capability
  changes, and that no GPUI app-level state (asset source registration, window
  handles) requires a new application. If it does, fall back to a documented
  process restart for that manifest-change case only.
- **Reload of `main(app)` after entry/manifest changes.** The existing reload
  re-runs `main(app)` and reuses windows by open order; confirm this applies
  when the entry path or `[build].include` changes.
- **CLI dependency cost.** Linking the runtime into `cli` increases CLI build
  time and size. Decide whether the stock dev path is always linked or behind
  a default feature (`dev-host`), and how a feature-less CLI reports it.
- **`run` exit code.** The current child path propagates the child exit code;
  in process the GPUI loop returns and `Shared::take_fatal` gives startup
  errors. Decide whether JS-level quit should expose an explicit exit code.

## Suggested implementation order

1. Replace `crates/cli/build.rs`'s `KORVID_RUNNERS_DIR` scan with the
   build-time runner compilation loop (host always, additional desktop targets
   with available cross toolchains) into `target/korvid/runner-build`, and the
   generated `runners.rs`; remove `just runner` and update `doctor`/error
   text/tests.
2. Split `korvid::runner` entry points: packaged entry (`run_packaged_with_plugin`)
   with no disk/test environment reads; add `korvid::dev` with `run_app` and
   `run_tests` wrapping the existing disk watcher, reload and testing code.
3. Move `crates/cli` to depend on `korvid` and route stock `run`, `dev` and
   `test` through the in-process dev session. Remove stock runner extraction
   from `build::host_runner` and add the CLI manifest-watch → `DevCommand`
   channel for live config reload.
4. Change generated plugin hosts to `host` (packaged) and `host-dev` (dev/test)
   bins; keep env handoff only for `host-dev`; make plugin host builds
   target-parametric so `korvid build --target` cross-compiles them with the
   same toolchain path as runners, and extend plugin discovery if needed.
5. Update `crates/runner` main to the packaged entry, then update tests,
   `just react`, and docs/ADRs.

## Amendment log

- 2026-12-29: Proposed. No implementation yet.
- 2026-12-29: Replaced the `KORVID_RUNNERS_DIR` embedding design with
  build-time runner compilation in `crates/cli/build.rs` (modeled on
  `pietrs`'s `crates/aot/build.rs`) and a fixed cross-runner path.
- 2026-12-29: Cross-compiling runners from one host, removing the fixed
  prebuilt target matrix from `korvid build`, and cross-compiling host plugins
  (including any needed plugin-discovery changes) are goals, not non-goals;
  the build script compiles host and available cross targets itself.
- 2026-12-29: Implemented. `crates/korvid/src/dev.rs` owns `DevSession`,
  `DevCommand`, `run_app` and `run_tests`; the CLI links `korvid` and hosts
  stock `run`/`dev`/`test` in process, with its manifest watcher pushing
  `DiskConfig` updates into the live session and an in-session control task
  restarting the disk watcher. `Shared::spawn_watcher` accepts the control
  receiver and config reloads. `crates/korvid/src/runner.rs` splits
  `run_packaged_with_plugin`/`run_dev_with_plugin`; `crates/runner` is
  packaged-only. Generated plugin hosts have `host` and `host-dev` bins;
  `KORVID_DISK_CONFIG`/`KORVID_TEST` are only used by `host-dev`.
  `crates/cli/build.rs` compiles `crates/runner` into
  `target/korvid/runner-build/<target>/<profile>/` and embeds the known paths;
  `KORVID_RUNNERS_DIR`, runner extraction and `just runner` are removed.
- 2026-12-29: Cross-toolchain verification from Windows x86_64 to Linux
  (`x86_64-unknown-linux-gnu`): installed the Rust target std, built the runner
  with Zig 0.17 `cc`/`c++` wrappers for `CC_x86_64_unknown_linux_gnu`,
  `CXX_x86_64_unknown_linux_gnu` and
  `CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER`, target
  `x86_64-linux-gnu.2.38`, `RUST_FONTCONFIG_DLOPEN=1`, and a sysroot with
  Linux `libxcb`, `libxkbcommon` and `libxkbcommon-x11`. `crates/cli/build.rs`
  embedded host + Linux targets (`doctor` listed both), and
  `korvid build --target x86_64-unknown-linux-gnu` produced an ELF that ran
  under Fedora 45 WSL. macOS-from-Windows and Linux-to-Windows runners were not
  verified; each still needs its own linker/SDK/sysroot (osxcross for macOS,
  an MSVC/Windows SDK cross or native build for Windows).
- 2026-12-29: Added the GPUI test
  `view::tests::config_reload_restarts_the_watcher_with_new_includes`, which
  pushes a new `DiskConfig` into a live session, confirms the realm reload
  uses the new include globs, and confirms the restarted watcher reports edits
  in the newly included tree. Live config reload therefore happens in the
  existing GPUI application without a second application or process restart.
