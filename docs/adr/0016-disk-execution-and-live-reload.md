# ADR 016 — Run and dev execute from disk; dev reloads the realm in process

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 004 (state model), ADR 015 (host plugins),
  ADR 017 (compiled snapshots)

## Context

`dev` used to encode the project into a payload file and launch a runner with
`KORVID_PAYLOAD_FILE`; a CLI polling loop killed and respawned the process when
files changed. `run` built a payload and launched a built app. Both paths did
packaging work to run source the user was still editing, and restarting threw
away the window and recreated the whole GPU/GPUI process.

The comparable `noctis` runtime does the opposite: development runs load
scripts and assets from the project root and reload them in place when a file
changes; only a build embeds anything.

## Decision

- **`run`, `dev` and `test` load the project from disk**, never from an
  embedded payload or a snapshot file. The runtime gains an app source seam:
  `Embedded` (payload appended to the executable, used by `build`) and
  `Disk(root)` (modules and assets read from the project root on demand,
  honouring `include` globs, module-resolution rules and the `fs` capability
  policy). `build` is the only command that embeds anything (ADR 017).
- **`run` is an alias for `dev --no-watch`** for now. It runs from source; a
  built `dist/` executable is launched directly when distribution behaviour is
  wanted. Revisiting this is a future question, not an implied promise.
- **`dev` watches the project in the runner process** (a debounced file
  watcher in `korvid`, not the CLI polling loop). Changes re-run the project
  checks for the changed files; `target/`, `dist/` and `.git` are ignored.
- **Reload is a state-reset realm swap with reused windows.** On a valid
  change the runner creates a new Slag realm, reinstalls the host bridge,
  host modules and plugin registrations, and re-runs `main(app)` in the same
  process. `openWindow` attaches the new component to the existing GPUI window
  slots instead of opening new windows; windows the new `main` does not reopen
  are closed. The process, GPUI window and GPU surfaces survive; JS hooks,
  entities and component state reset. GPUI's retained element state keyed by
  element id may persist where the tree shape matches.
- **A failed reload keeps the running app.** Check, compile, evaluation or
  `main` errors are printed and the previous realm stays live; the next edit
  retries. A failed reload never crashes or blanks the window.
- **State-preserving hot reload is explicitly out of scope** for this step and
  kept open for the future: reload stays behind one seam rather than baking a
  fresh-realm assumption into every API.
- **Rust and manifest changes are CLI-owned**: for a host-plugin project (ADR
  015) the CLI rebuilds the generated host and restarts the process, the only
  case where `dev` still restarts. JS, asset and test changes never restart it.
- **Disk asset source**: `img`, `svg`, `assets.read/readText/has/list` read the
  disk source; GPUI's image/SVG caches are invalidated on reload. `test` loads
  test modules and helpers from disk too, through the same headless runner and
  prelude.
- **`KORVID_PAYLOAD_FILE` is retired**: dev and tests use the disk source, and
  release runners read only their own tail, closing the earlier hardening
  question by removing the hook.

## Consequences

- Development runs need no payload encode or snapshot copy; edits reload in
  place and preserve the window, at the cost of resetting app state.
- Source execution and compiled builds are two paths that must agree: a fixture
  exercised both ways becomes a required parity test once ADR 017 lands.
- The runner carries a dev-only watcher and reload path; it must not be
  reachable from an embedded build (no project root there) and release
  behaviour is unchanged.
- `run` after `build` deliberately runs source; the built executable is the
  artifact to test distribution behaviour.
- A reload closes windows the new `main` does not open; apps with multiple
  windows should open them in a stable order (window slots are reused by open
  order).

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep the CLI polling loop and kill/respawn the runner | Loses the window and GPU state on every save; the watcher belongs where the realm lives |
| Rebuild a snapshot file on disk and restart | Still packages on every edit and still restarts; the disk source is simpler and faster |
| Watch in the CLI and send an IPC reload message | Extra protocol and process plumbing for no gain over an in-runner watcher |
| Reload by patching modules in place | Slag's embedding API has no module-invalidation surface yet; a fresh realm is honest and robust |
| Close and reopen GPUI windows on reload | Flickers and loses window geometry; reusing slots keeps the window in place |

## Amendment log

- 2026-12-28: The runtime disk watcher and the CLI restart watcher use
  filesystem notifications through the `notify` crate instead of polling file
  fingerprints. Events are filtered to include globs (runtime) or the
  manifest/root `Cargo.toml`/plugin sources (CLI) and debounced before a single
  notification.
- 2026-12-28: The "state-preserving hot reload is explicitly out of scope"
  clause is superseded by [ADR 019](0019-state-preserving-dev-reload.md):
  successful dev reloads now carry data-only hook, keyed-entity, input and
  focus state across the realm swap. The disk source, in-process watcher,
  window reuse, failure semantics and CLI restart boundary here stand.
- 2026-12-27: Implemented. `crates/korvid/src/disk.rs` loads the project from
  `KORVID_DISK_CONFIG` (root, entry, include globs, `fs`, watch) and polls a
  debounced watcher; `KORVID_PAYLOAD_FILE` is removed. `Shared` is a stable
  handle over a replaceable realm; `Shared::reload` prepares and runs the new
  realm before swapping, keeps the old realm on any error, reuses GPUI windows
  by open order and closes unclaimed ones. The CLI's `run` is `dev --no-watch`,
  `dev` watches only manifest/root `Cargo.toml`/plugin sources for restarts, and
  `test` passes test globs in the disk config; `glob` shares include patterns
  between the CLI and runtime.
- 2026-12-29: ADR 023 makes stock `run`/`dev`/`test` run in the CLI process via
  `korvid::dev` with `DiskConfig` passed in memory; stock manifest changes push
  a new `DiskConfig` into the live GPUI session, which reloads the realm and
  restarts its watcher. `KORVID_DISK_CONFIG` remains only for the generated
  `host-dev` plugin process; packaged runners no longer read it.
