# Contributing to Korvid

Korvid packages GPUI applications written in JavaScript on the Slag engine. It
is a Rust workspace with two deliverables sharing one runtime:

- the bindings (`crates/korvid`, JS module `"korvid"`), contracted by
  [`types/korvid.d.ts`](types/korvid.d.ts);
- the `korvid` CLI (`crates/cli`), which packages a project's JavaScript,
  WebAssembly and assets into a single executable.

The accepted decisions live in [`docs/adr/`](docs/adr/README.md), the plan and
remaining open questions in [`docs/plan.md`](docs/plan.md), the design detail in
[`docs/bindings.md`](docs/bindings.md) and [`docs/cli.md`](docs/cli.md).

This is the working agreement: the directions that hold for every change,
whoever makes it. Procedures that have been walked live in `.agents/skills/`;
the history of a decision lives in `docs/adr/`.

## The iron rule

**A passing test is not a passing suite.** The cases that name your change can
pass while one in a crate you never opened fails. Run what CI runs, all of it,
before claiming anything is green.

The `Justfile` is the one place to look for commands. `.github/workflows/ci.yml`
is the truth; if the two disagree, CI wins. A pre-commit hook is a floor, not a
substitute.



## Change workflow

1. Make one focused change.
2. Add or update a test that fails without it. Prove it: revert the change (or
   mutate it), watch the new test fail, restore it. A test that passes on the
   old code proves nothing.
3. Refresh editor diagnostics project-wide. A diagnostic is a failure like a
   compiler warning.
4. Run the whole gate.
5. Commit green, tested changes without asking.
6. Stop and ask only when a decision, a spec ambiguity, or a missing environment
   genuinely blocks progress.

Do not claim a gate passed unless the command was run and its result was
observed. A gate that cannot be run is reported by name, never turned into a
silent pass.

Once every requirement is met and the gate is green, committing is the next
step, including changes to the public surface or the architecture. Code, its
tests, its ADRs, and the documentation that describes them are one commit.

## Verification gates

```sh
just gate       # fmt, clippy, deny, types, test, doc — the whole contract
just fast       # fmt, clippy, types, test — the inner loop, not the gate
just test-crate korvid
just test-napi  # compile the C N-API fixture addon and load it (disk + compiled); needs a C compiler
just test-long  # release mode, the ignored cases included
just types      # regenerate-check types/korvid.d.ts, then strict tsc over it + types/api-usage.ts
just types-fix  # regenerate types/korvid.d.ts from crates/contract/src/korvid.rs
```

- `just fmt` — `cargo fmt --all --check` and `git --no-pager diff --check`. This
  is the whole gate for a docs-only change.
- `just clippy` — `cargo clippy --workspace --all-targets -- -D warnings`.
- `just deny` — licences, advisories, yanked crates and sources. Needs
  `cargo install cargo-deny --locked`; Cargo does not ship it. If the tool is
  missing the pre-commit hook skips it with a warning and CI still runs it.
- `just types` — checks that `types/korvid.d.ts` matches the Rust contract
  schema (`cargo run -p contract -- --check`), then runs `tsc --noEmit --strict`
  over `types/korvid.d.ts` and the usage fixture `types/api-usage.ts`. Needs
  TypeScript (`npm install -g typescript`); a missing `tsc` fails by name, never
  passes silently. The gate catches both a stale generated contract and an
  implementation that drifted from it.
- `just test` — the workspace suite.
- `just doc` — doc tests. There are none yet; the recipe exists so the first
  example that stops compiling fails the gate.
- `just test-long` — the slow `#[ignore]`d cases in release mode. Not in `gate`:
  long fixtures, cross-runner packaging and measurement cases live here.
- `just hooks` — enable `.githooks/pre-commit` for this clone. Set
  `KORVID_PRECOMMIT_TESTS=1` to add the suite.
- `just react` — run `korvid install` then `korvid dev` for the Node-free React
  example; the CLI build compiles and embeds the runner itself (no staging step).

On Linux the workspace links GPUI, so the build needs its X11, Wayland, font
and build packages (as GPUI's own CI does): `build-essential`,
`libfontconfig-dev`, `libwayland-dev`, `libx11-xcb-dev`, `libxcb-randr0-dev`,
`libxcb-xfixes0-dev`, `libxkbcommon-dev`, `libxkbcommon-x11-dev`. On macOS the
`font-kit` feature is required or GPUI draws no text; both this project and CI
name it. The per-target `gpui_platform_*` backend crates (ADR 010) compile no
display backend unless `wayland` and `x11` are named and otherwise start
headless without saying so.

## Test layers

Coverage is a review property, not a percentage. A layer is required when it can
catch a failure lower layers cannot: do not add an end-to-end case for a pure
rule, and do not leave a JS API export without a contract case.

| Layer | Home | Required for |
|---|---|---|
| Unit | `#[cfg(test)]` in the module that owns the rule | style/unit conversion, colour parsing, element-path/key ids, event conversion, entity dependency tracking, manifest and glob rules, module specifier normalisation, footer/payload encoding helpers |
| Conformance | `crates/<crate>/tests/conformance/` | snapshot footer/payload bytes against ADR 007, style/event/asset mappings against GPUI/Slag docs, JS API surface against `types/korvid.d.ts`, module kinds against Slag's `ModuleSourceKind` |
| Property | `proptest` in the owning crate | footer/payload round-trips and truncation, path escape rejection, checksum corruption detection, manifest parsing, style value decoding |
| Integration | `crates/<crate>/tests/` | manifest+glob+module graph → payload; runner loads payload from a file; `HostBuilder` registration; the JS prelude runs on a real Slag `Context`; GPUI theme/asset access |
| Acceptance | `crates/cli/tests/acceptance/` | every CLI command, flag, exit code, error code, manifest violation, missing runner, `--target`/`--out`/`--profile`, destructive `clean` confirmation |
| End-to-end | `crates/cli/tests/e2e/` | `init` → `check` → `build` → run on the stock runner; plugin host build with a root `Cargo.toml`; JS-only rebuild does not invoke a Rust rebuild; `dev` disk reload path and failed-reload recovery; `korvid test` on the stock runner and a plugin host |
| Headless UI | `korvid::Headless`, the `"korvid/test"` module, or GPUI `test-support` | component/hook rendering, keyed state, event dispatch, focus/key mapping, re-render coalescing; no display required |
| Host-gated | `#![cfg(...)]` or a crate feature | real-window smoke tests, platform runner startup (Windows/Linux/macOS), macOS signing (when it exists); compiled out on other hosts |
| Fuzz | `fuzz/fuzz_targets/` | snapshot/footer decoder, manifest parser, specifier/path normaliser, any bytes from outside the process |
| Long-running | `#[ignore]` in the owning module | large payloads, runner startup/measurement, cross-target packaging; run by `just test-long`, not correctness gates |

Conformance expectations come from the specification or ADR, never from running
this implementation: ADR 007 is the oracle for the footer/payload, Slag's
`ModuleSourceKind` and module docs for kinds, GPUI's `open_window` and event
docs for the host bridge, and `types/korvid.d.ts` for the JS API.

## Test rules

- **Every bug fix gets a regression test** that fails before the fix and passes
  after it.
- **Every new error path gets a test** asserting the error code/message and
  field, not just `is_err()`.
- **Every CLI command, flag and exit code gets an acceptance case**, and every
  stable error code appears at least once with its hint.
- **Every snapshot format change gets a round-trip and a refusal test**:
  a version mismatch, a bad magic, a truncated payload and a bad checksum each
  fail with the named diagnostic. From the `v0.1.0` tag onward golden pins are
  compatibility boundaries and moving one is a deliberate version bump, not a
  fix-up; before `v0.1.0` formats are not frozen and pins move in the same
  commit (ADR 007 amendment).
- **Every JS API change updates `crates/contract/src/korvid.rs`, regenerates
  `types/korvid.d.ts` with `just types-fix`, and updates the API surface test
  and `types/api-usage.ts` in the same commit.** An export not in the schema is
  a bug even if it runs; the generated file is never edited by hand.
- **Every mapping is tested at the layer that owns it**: style → `StyleRefinement`,
  JS event → GPUI callback, path/key → element id, asset path → `AssetSource`.
- **No sleeps, no network, no shared state.** Use explicit job pumping or a fake
  clock; each test owns its temp directory/fixture. Test order must not matter.
- **No retries to hide flakiness.** A flaky test is a failure to fix.
- **No vacuous tests.** Prove the test fails without the change.
- **No golden re-baseline to make a failure green.** Expected bytes/values come
  from an ADR, a specification, an oracle or a hand-computed example; a
  deliberate re-baseline is explained in the commit.
- **A case the host cannot support is compiled out, not ignored.** `ignore` is
  for slow/expensive cases that can run anywhere; `--include-ignored` must not
  execute a real window on a headless runner. Use `#![cfg(...)]` or a feature
  with its own recipe.
- **Every child process gets a timeout.** The runner/CLI integration harness
  bounds spawned processes; a hang is a failure, not a reason to wait longer.
- **A missing external tool fails by name.** `tsc` and `cargo-deny` are reported
  by name, never turned into a silent pass. CI installs them.
- **Fixtures live next to the test** under
  `crates/<crate>/fixtures/<case>/`, with the expected artefact beside them.
  Snapshot fixtures are generated from a synthetic project, never downloaded.
- **`testkit` owns fakes and golden helpers.** It is a dev-dependency only;
  production crates never depend on it.
- **No `TODO` reaches `main`.** No `todo!()`, `unimplemented!()`, or placeholder
  success. A deferred feature is not exposed.
- **No test-only branches in production logic.** `#[cfg(test)] mod tests` is
  fine; a `cfg(test)` fork inside a production function is not. Put a seam
  behind a feature or in `testkit`.

## Project invariants

These are not style preferences. A change that breaks one is wrong even if its
tests pass.

### Decisions and contracts

- **Decisions live in `docs/adr/`.** The accepted set is in
  [`docs/adr/README.md`](docs/adr/README.md). Changing a boundary, format or
  dependency named by an ADR is a new ADR that supersedes it; do not silently
  edit an accepted decision.
- **`crates/contract/src/korvid.rs` is the Rust-owned JS API contract schema**
  (ADR 018); `types/korvid.d.ts` is generated from it and must not be edited by
  hand. The prelude exports exactly the names it declares. Method names are
  camelCase mirrors of GPUI's API;
  `px()`, `rem()`, `relative()`/`percent()` and `auto` carry units unless a
  style slot documents pixels. Additive changes bump the API minor; breaking
  changes bump major (the values travel in the snapshot footer, ADR 007).
- **The project name is Korvid.** Public identifiers carry no `Slag`/`GPUI`
  token (ADR 001): crate/package names, the `"korvid"` module, CLI binary,
  manifest (`korvid.toml`) and snapshot magic use Korvid. Technical docs,
  dependencies and credits may name Slag and GPUI.
- **The entry contract is a default export** (`export default function
  main(app)`), ADR 002. There is no named-`main` fallback; a missing or
  non-function default export is an entry error before any window opens.
- **`openWindow` is asynchronous** (`Promise<Window>`), ADR 003. It bridges
  GPUI's `open_window` task to a Slag promise; rejections are reported through
  `console.error`; there is no synchronous handle with queued operations.

### State and rendering

- **Hooks are local, `Entity` is shared** (ADR 004). Hooks are called only
  synchronously during a component render; state slots are keyed by tree path
  and `key` and pruned when a component leaves the tree. Effects run after the
  frame commits; cleanups run before the next effect and on unmount.
- **Reading `entity.get()` during render is a dependency.** `set`/`update` mark
  dependents dirty and schedule re-render of affected windows, coalesced to one
  notify per window per JS turn. Reading outside render is untracked.
- **Element identity is path plus key**, overridden by an explicit `.id(...)`.
  Duplicate explicit ids in one parent subtree are a render error, not silent
  state corruption.
- **The JS prelude builds descriptors; Rust converts them to GPUI.** Do not
  make the prelude reach into GPUI directly, and do not move component/hook
  policy into Rust. Invalid style/event values report the element path,
  property name and offending value.
- **Callback ids, not JS handles, cross the frame boundary.** Rust closures hold
  a callback-table id; the prelude keeps the handler alive for the current
  tree. Do not retain a raw JS function pointer across frames.
- **Everything runs on GPUI's UI thread.** After every entry into JS (startup,
  event, timer wake), drain Slag jobs; schedule the next wake from
  `Context::next_timeout_ms()`. No JS worker threads in v1; long handlers block
  the frame and must be chunked.

### Module model and assets

- **Snapshot modules are relative ES modules plus the built-in `"korvid"`
  module** (ADR 006). `"korvid"` always means the prelude/host module, never a
  file; relative specifiers normalise against the importer and may not escape
  the snapshot root; otherwise a bare specifier is accepted only when the
  project carries a host plugin, and the plugin is the authority for which
  modules exist (ADR 015). A bare import that resolves to no registered module
  fails at runtime with a named diagnostic.
- **`build` compiles JavaScript into a Slag realm snapshot** (ADR 017). Module
  top-level code is pure and host-free; build-time host calls fail with an
  error naming the API, and `check` runs the compile step. Non-JS files stay
  payload file entries; compiled payloads drop `.js` entries and carry the
  entry inside the Slag program section.
- **No npm resolution and no built-in bundler in v1.** Dependencies are
  pre-bundled or vendored into the included files by the user's toolchain.
- **The snapshot is read-only data.** No extraction directory; the asset source
  and `assets.read` read the same table; `img()`/`svg()` resolve snapshot
  assets only in v1; `.wasm` is a `Bytes` module and uses Slag's WebAssembly
  engine.
- **CommonJS and JSX are not implied by the module model.** If a transform is
  added it is an explicit opt-in with its own ADR/tests.

### Snapshot and build

- **The v1 snapshot format is fixed by ADR 007.** Footer is 64 bytes,
  little-endian, magic `KORVID-SNAP` padded with NULs; payload magic
  `KORVID-PAYLOAD` padded with NULs; FNV-1a 64-bit checksum over the payload;
  API major/minor and format version checked before any JS runs. The payload
  header carries `program_len`; a compiled payload's program section is a Slag
  realm snapshot and its file table carries no `js` entries (ADR 017), while a
  source payload has `program_len = 0` and keeps all files. Before the `v0.1.0`
  tag the format is not frozen and changes land in place (ADR 007 amendment);
  from `v0.1.0` onward, changing any of these is a new ADR and a
  format-version bump.
- **Determinism:** file table sorted by path, 8-byte aligned file offsets,
  deterministic manifest serialization; identical inputs give identical
  payload bytes.
- **The runner never modifies Cargo's artifact.** A plugin host build copies
  the built host binary and appends the payload/footer to the copy. JS-only
  changes do not trigger a Rust rebuild (ADR 008).
- **The stock runner embeds the supported target matrix**, not just the host
  (ADR 005). A missing target runner is an error naming the target and
  suggesting a host plugin build. No signing or notarization in v1; macOS
  output is unsigned and not distribution-ready until a later ADR defines
  signing.
- **The payload is target-independent.** Only the runner bytes are
  platform-specific. `manifest_json` records the target triple and Slag rev
  for diagnostics.
- **A version mismatch is refused with both versions named**; never try to
  interpret a snapshot from another format/API version.

### Dependencies and workspace

- **Slag is pinned** to
  `rev = "5e4949a6a8fcb9b79230551087b298494ee44584"`; **GPUI is `0.3`** through
  the per-target `gpui_platform_*` backend crates (with `wayland`/`x11` on Linux
  and `font-kit` on macOS; ADR 010); **Rust is pinned to `1.100.1`** in
  `rust-toolchain.toml` (ADR 009).
- **`unsafe` is forbidden workspace-wide.** A boundary that needs it is an ADR
  with a module-level allow and a `SAFETY:` note per call.
- **The crate ring is the architecture** (ADR 009): `korvid` owns the host,
  prelude, conversion, event dispatch, disk source/reload and runner runtime;
  `glob` owns include-glob patterns shared by the manifest and disk source;
  `contract` owns the JS API schema and `types/korvid.d.ts` generator;
  `macros` owns the `#[korvid::plugin]` proc macro; `runner` is
  a thin binary over it; `cli` owns project/manifest/snapshot/host-build
  tooling; `testkit` is dev-only; `types/korvid.d.ts` is the JS contract. An
  edge that bypasses this is a design error, not a `Cargo.toml` edit.
- **No new dependency without a reason in the commit.** Prefer what the
  workspace already has; state the licence and the alternative in the body.
- **No decorative comments.** No banners, box-drawing separators, or
  section headings that only group visually. Comments explain why: a constant's
  origin, a non-obvious constraint, a trade-off. Keep existing comments when
  the code they describe still exists.
- **No `let _ =` on I/O or fallible conversion** unless a comment says why the
  result is deliberately ignored.

### Errors, capabilities and security

- **Malformed input is a diagnostic, never a panic.** A bad manifest, corrupt
  snapshot, unresolved import, invalid style value or rejected promise is
  reported with a path/field and a message. No stub success.
- **Apps are trusted desktop apps, not a sandbox.** The snapshot manifest
  carries the capability policy (`fs` on/off or rooted); the runner applies it.
  There is no network capability in v1. The checksum detects corruption, not
  tampering.
- **No secrets in fixtures, snapshots or logs.** The snapshot contains user
  source and assets only; never embed credentials or machine paths in a fixture.

### Repository

- **Tracked text is LF in the index and working tree.** `.gitattributes` pins
  it; `just lf` repairs a working tree rewritten to CRLF.
- **Stage explicit paths.** `git add -A` has swept scratch files into commits;
  the message file is `.commit-msg-tmp` and is ignored.
- **Keep the tree clean after committing.** Never commit `target/`, `dist/`,
  `scratch/`, snapshots built from untracked files, or local caches.
- **Updates travel with their code.** Code, tests, ADR changes, the d.ts
  contract, docs and notes are one commit.

## Commit rules

`<type>(<scope>): <imperative subject>`, no trailing period, and a body that
explains what changed and why.

- Examples: `feat(bindings): add async openWindow`, `fix(cli): reject snapshot
  checksum mismatch`, `docs(adr): accept snapshot format v1`.
- Titles use keywords and real names (`Slag`, `korvid`, `prelude`, `openWindow`),
  not plan identifiers such as `M0`, `M1` or `Phase 2`.
- Write each body paragraph as one unwrapped line. Do not hard-wrap at a
  column; blank lines are the only meaningful breaks.
- Code, tests, ADR and documentation updates are **one** commit. Never split
  code and the docs that describe it: reverting the code would leave the docs
  describing a mechanism that no longer exists.
- A docs-only commit is legitimate when the document is the deliverable (an ADR,
  a plan, a naming record, a policy).
- A dependency addition explains its licence and its alternative in the body.
- Commit green, tested changes without asking. Once every requirement is met
  and the gate has passed in this session, committing is the next step. A gate
  that cannot be run is reported, not turned into a silent commit.

## Where things live

| Path | Holds |
|---|---|
| `docs/plan.md` | The implementation plan, milestone status and remaining open questions |
| `docs/adr/` | Accepted decisions that constrain future code |
| `docs/bindings.md` | Bindings design: layers, rendering pipeline, state, event loop, assets, milestones |
| `docs/cli.md` | CLI design: manifest, snapshot artifact, stock runner and host plugins, commands, releases |
| `docs/naming.md` | Naming research and the record behind ADR 001 |
| `types/korvid.d.ts` | The generated JS API contract (source of truth: `crates/contract/src/korvid.rs`) |
| `types/api-usage.ts` | Strict TypeScript usage fixture compiled by `just types` |
| `CONTRIBUTING.md` | This working agreement |
| `AGENTS.md` | Pointer to this file for tools that look for the name |
| `crates/korvid` | Bindings library: host bootstrap, JS prelude, conversion, dispatch, job pump, `HostPlugin`/`HostBuilder`, runner runtime, disk source and dev reload |
| `crates/glob` | Include-glob patterns shared by the CLI manifest and the runtime disk source |
| `crates/contract` | Rust-owned JS API schema and the `gen-types` generator for `types/korvid.d.ts` |
| `crates/macros` | `#[korvid::plugin]` proc macro that exports `korvid_plugin()` |
| `crates/runner` | Thin packaged binary over `korvid::runner::run_packaged_with_plugin(NullPlugin)`; compiled and embedded by the CLI build |
| `crates/cli` | The `korvid` binary: manifest, module collection, plugin discovery, snapshot encode/decode, build-time Slag compile, stock/plugin builds, dev and test workflows |
| `crates/testkit` | Dev-only fakes and golden helpers (created when the first shared fixture needs one) |
| `examples/` | Fixture apps (counter, assets, input, list, host with its own plugin workspace, react with a bundled React app; `tests/` suites for `korvid test`) used by tests and docs |
| `Justfile` | The one place for gate commands |
| `.githooks/pre-commit` | Formatting/lint/dependency floor; installed with `just hooks` |
| `.agents/skills/` | Proven procedures, one area per skill |

## Documentation and rules hygiene

- `AGENTS.md` is a pointer; this file is the working agreement. Product and
  architecture decisions go in `docs/adr/`. A procedure that has been walked
  goes in `.agents/skills/<name>/SKILL.md`; a crate-specific trap goes in
  `crates/<crate>/AGENTS.md` and is referenced from here once it exists.
- Update the affected doc, ADR decision log and `docs/plan.md` status in the
  same commit as the change. A change that moves a rule moves the paragraph
  that explains it.
- A rule is a trap a change must avoid or follow: non-obvious, repeatedly
  encountered, and actionable. It is not a map of the code and not a lesson in
  method.
- Do not add rules inline during feature work. Propose them under "Suggested
  AGENTS.md additions" in the PR; reviewers decide what lands.
- Keep this file high-signal. If a draft rule grows past a sentence or two, it
  is a skill or an area note wearing the wrong name.
- The code is the documentation for day-to-day structure. Comments explain why,
  not what.

## Definition of done

A change is done when:

- the behaviour or format is implemented in the owning crate and matches the
  accepted ADR(s);
- the contract schema in `crates/contract/src/korvid.rs` is updated (if the JS
  API changed), `just types-fix` regenerated `types/korvid.d.ts`, and
  `types/api-usage.ts` still compiles;
- unit, conformance, property and integration coverage is present where the
  matrix above requires it, and CLI commands have acceptance cases;
- new error paths have tests asserting the error, not just failure;
- the snapshot format or versioning is unchanged, or a new ADR records the
  format/major change;
- `just gate` is green, and the whole gate was run in this session;
- the tree is clean and LF-only, with no generated artefacts.

## Review checklist

- Is there a test that fails without this change, and did I prove it?
- Did I run the whole gate, in CI order, not only the test named after the
  change?
- Does every new public item, CLI command, error code, snapshot field, state
  transition and JS export have a case?
- Is each rule tested at the lowest layer that can prove it, with an end-to-end
  case for the user-visible flow?
- Are malformed inputs diagnostics rather than panics?
- Is the JS contract (`crates/contract/src/korvid.rs`, generated
  `types/korvid.d.ts`, prelude exports + usage fixture) consistent in this
  commit?
- Is the snapshot footer/payload or API version touched, and if so is it
  reflected in an ADR and refusal tests?
- Are the ADR, plan, design docs and README status updated in this commit?
- Is the tree clean, LF-only, with no generated artefacts or secrets?
