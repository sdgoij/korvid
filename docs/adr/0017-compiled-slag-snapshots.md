# ADR 017 — Build compiles JavaScript to a Slag snapshot before embedding

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 006 (module resolution), ADR 007 (payload
  format), ADR 009 (Slag pin), ADR 015 (host plugins), ADR 016 (disk execution)

## Context

The build payload ships JavaScript module source and the runner compiles,
links and evaluates the module graph at every startup. Slag can write a realm
as a snapshot blob (`Context::write_snapshot`) and restore it into a fresh
realm (`Context::read_snapshot`), the Deno-shaped value graph `goats` already
uses for its scene: the realm's globals and functions are written once at build
time and restored at startup without re-evaluating the program.

At the pinned Slag rev (`3d84375`) the snapshot facade is narrow:

- it writes **realm global state only** (`items: &[]`, `realm_global: true`);
- it refuses host callbacks, so the build realm must delete the
  `Context::new` globals (`console`, timers) before writing, as `goats` does;
- it refuses functions closing over **module environments**, and the `slag`
  facade does not expose the `runtime::snapshot` module items
  (`SnapshotItem::Module`) that exist internally. The newer snapshot work in
  the `goats` checkout can carry `ModuleEnv` and module records, but still
  does not surface them through the facade;
- the blob header records word size and endianness.

So compiling a Korvid ES-module app to a snapshot needs work on the Slag side
as well as the Korvid build step.

## Decision

- **`korvid build` compiles the application's JS module graph and the prelude
  into one Slag realm snapshot and embeds the snapshot in the payload.**
  Non-JS files (assets, WebAssembly, JSON/text, any file reachable through
  `assets.read`) remain file entries in the payload; only JavaScript is
  compiled. `run`/`dev`/`test` keep source execution from disk (ADR 016).
- **Slag work is done first in a local Slag checkout**, tested there and
  against Korvid, then pushed upstream and the workspace pin bumped. The work
  is to carry ES module graphs (module records and module environments, the
  newer `ModuleEnv`/`SnapshotItem::Module` direction) through write/read
  snapshot and expose the needed API through the `slag` crate facade, so no
  Korvid bundler is required (ADR 006 stays: modules remain ES modules).
- **Compiled programs obey these rules:**
  - Module top-level code is pure and host-free; host calls during module
    evaluation fail the build with a compile error naming the API. The build
    realm has a throwing stub bridge, not the real one.
  - The prelude reads `globalThis.__korvid` lazily at call time rather than
    capturing the bridge at evaluation time, so restored functions find the
    running realm's bridge.
  - The build realm deletes `Context::new` host-callback globals before
    writing; at runtime the known host surface (bridge, host modules, `fs`
    capability) is installed before restoring the snapshot.
  - The entry's default export is recovered from the restored snapshot and
    called as `main(app)`; startup compiles no modules for a compiled build.
  - Non-JS module imports (JSON, text, wasm bytes) are resolved at compile
    time to the values or bytes they stand for in the snapshot, while the
    corresponding files stay available as assets. `.js` sources are compiled
    away and are no longer shipped as file entries or readable as assets.
  - `check` runs the compile step as part of validation, so snapshot refusals
    (top-level host calls, unsupported values, bad imports) fail before
    `build` writes anything.
  - Stack traces and diagnostics keep project-relative file and line
    information through the carried source text; this is verified as part of
    the Slag work, not assumed.
- **Portability:** the supported target matrix is all 64-bit little-endian, so
  one compiled snapshot is expected to stay target-independent within it; CI
  verifies the same payload loads on every target. A 32-bit or big-endian
  target would make snapshots per-ABI and needs a new decision.
- **No format version bump before `v0.1.0`.** The payload/footer format is not
  frozen until the `v0.1.0` tag: this change reshapes format v1 in place (the
  payload table gains the compiled program instead of JS sources). From
  `v0.1.0` onward, any format change requires a new ADR and a format-version
  bump. This amends ADR 007.

## Consequences

- Compiled apps restore the program instead of parsing and evaluating the
  module graph at startup; the payload carries a binary snapshot whose format
  version is tied to the Slag rev.
- The build depends on the upstreamed Slag snapshot work (landed; see the
  amendment log). Until ADR 016 lands, `dev` and `test` still use the source
  payload variant (`program_len = 0`); `build` embeds a compiled program.
- The source-purity rule becomes a visible build constraint: top-level host
  access (asset reads, `fs`, timers, `__korvid`) must move into
  render/effects. Apps that relied on top-level host calls fail at `check`
  with a named error.
- Disk execution and compiled builds are tested for parity with one fixture
  driven both ways.
- `.js` files are no longer assets in a compiled build; code that reads its
  own source through `assets.read` is not supported.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep shipping JS sources (current) | Re-parses, links and evaluates the graph on every launch; misses Slag's snapshot design |
| Add a Korvid bundler to flatten modules into one script | Would make snapshots possible at the current pin, but duplicates a JS transform toolchain and changes ADR 006's module model |
| Snapshot only the prelude, keep app modules as sources | Splits the artifact and still evaluates the app graph; minimal benefit |
| Wait for module bytecode serialization in Slag | No such API exists; the realm snapshot carrying module environments is the designed route |

## Amendment log

- 2026-12-27: the Slag work landed upstream as `7e4208e` (module snapshot
  items surfaced as `Context::write_snapshot_with_modules`,
  `Context::read_snapshot_with_modules` and `JsModule::name`) and the
  workspace pin moved to it.
- 2026-12-27: the remaining Slag work landed upstream through `baa9810b`:
  `Context::loaded_modules` enumerates a realm's modules in specifier order,
  `JsModule::requested_exports` reports the export names an import requests,
  module snapshot records carry their kind (JSON/text/bytes restore as their
  kind), and restored functions carry their declaring script/module name and
  original line/column so stack traces match source execution.
- 2026-12-27: the Korvid compile step landed in `crates/cli/src/compile.rs`:
  it strips the `Context::new` host globals, installs a throwing `__korvid`
  stub for named build-time refusals, evaluates the prelude (which now looks
  up the bridge lazily), evaluates the entry module graph, and writes every
  loaded module into the payload's trailing program section. Host modules are
  represented by placeholder modules whose exports forward to
  `globalThis.__korvid_host_modules` at call time; namespace and star forms of
  host-module imports are refused. The runtime restores the program before
  launch, registers the restored modules by name and runs host launch hooks.
  `check` compiles the project so refusals fail before `build`; conformance
  tests cover compiled round-trips, headless launch, host-module calls and
  stack-trace parity with source execution.
