# ADR 011 — Headless JS tests on the host runner (`"korvid/test"`)

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 006 (module resolution), ADR 008 (shared runner layout), `types/korvid.d.ts`

## Context

App authors need component tests without a display and without a second JS
engine. `korvid::Headless` already runs the real host and prelude without GPUI,
but there was no JS-facing test API or CLI entry point. A separate test runner
binary would duplicate the runner matrix, snapshot format and version checks,
and full-mode tests need the project's `HostBuilder` extensions.

## Decision

- **`"korvid/test"` is a built-in module** beside `"korvid"` (a subpath of the
  reserved `korvid` namespace; host modules cannot register `korvid/*`). It
  exports `test(name, fn)`, `expect(actual)` with a small matcher set plus
  `.not`, `render(Component, props?)` and `dispatch(node, event, payload?)`.
  Its contract is declared in `types/korvid.d.ts` like the main module.
- **Test files are ES modules matching `*.test.js` / `*.test.mjs`** that
  register tests at module scope with `test(...)`. Files under `tests/` join
  the test snapshot as support modules so helpers resolve; test files are not
  part of the app snapshot unless `build.include` includes them.
- **`render` mounts the component in an isolated headless test window** backed
  by the prelude's existing window and rendering machinery (no GPUI platform
  and no native window state). It renders and flushes effects until no state
  update requests another render (bounded so a runaway effect fails the test),
  and returns a view whose `root`/`find`/`text`/`json` re-render first.
  `dispatch` looks up the handler on a fresh render by element path, invokes it
  with the contract-shaped default payload (or the caller's payload),
  re-renders and returns the view.
- **`korvid::testing::run_tests(bundle, host)`** prepares the bundle on a real
  `Shared` host, evaluates each test module in turn (resetting the JS test
  registry per file), runs the tests it registered and pumps jobs for `async`
  tests. Load failures are reported as failed tests so other files still run.
  The report formats as `PASS`/`FAIL` lines and a summary.
- **The runner gains a test mode** selected by the internal `KORVID_TEST`
  environment variable (`KORVID_PAYLOAD_FILE` supplies the test snapshot).
  `korvid::runner::run_host(host)` runs the tests and prints the report in that
  mode, otherwise runs the app; both the prebuilt `runner` binary and generated
  full-mode host mains call it. `korvid test` builds the test snapshot under
  `target/korvid/`, reuses the embedded runner (basic) or the Cargo dev host
  (full), and propagates the runner's exit code. Full-mode tests therefore see
  the host crate's globals, modules and launch hooks.
- **`korvid check` validates test modules too**: test files (and `tests/**` JS)
  are parsed and their imports resolved against the app + test file set;
  `"korvid/test"` is an allowed built-in specifier.

## Consequences

- No new executable, snapshot format or version axis: tests share the runner
  binaries, snapshot layout, API version and host modules with the app.
- `render` and `dispatch` are synchronous and display-free; tests run on every
  target with a runner or a Cargo toolchain, including CI without a display.
- Test files stay out of app builds by default unless `build.include` includes
  them, while `tests/` helpers are available to test modules.
- GPUI-level behaviour (real focus routing, IME, painting) stays covered by
  headless GPUI integration tests; the JS test renderer covers component logic,
  hooks, effects and event handlers with contract payloads.

## Alternatives considered

| Alternative | Why not |
|---|---|
| A separate embedded test runner binary | Duplicates the runner matrix and versioning, and cannot apply the full-mode host crate's extensions |
| Tests as `main(app)` apps driven by `Headless` | Forces app-style boilerplate per test and cannot mount individual components without window setup |
| A JS test library bundled in the snapshot | Still needs engine and host integration for render/dispatch; a built-in module keeps one implementation and one contract |
| Run tests on the GPUI headless platform | Heavier, needs a display-free GPUI backend on every target, and entangles tests with platform setup; `korvid::Headless` already exercises the host and prelude wiring |

## Amendment log

- 2026-12-27: ADR 016 retires `KORVID_PAYLOAD_FILE`; `korvid test` now passes
  `KORVID_TEST=1` and a `KORVID_DISK_CONFIG` whose includes add the test globs,
  so test modules and helpers are read from disk. The test API and runner test
  mode are unchanged.
- 2026-12-29: ADR 023 moves stock `korvid test` in process: the CLI calls
  `korvid::dev::run_tests` over `testing::run_tests` with the disk bundle and
  no GPUI. `KORVID_TEST`/`KORVID_DISK_CONFIG` are now only the internal handoff
  to the generated `host-dev` plugin host; packaged runners no longer read test
  mode.
