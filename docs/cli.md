# CLI design proposal

> **Superseded directions (2026-12-27).** [ADR 015](adr/0015-host-plugins-replace-build-modes.md)
> replaces the `basic`/`full` mode split with stock runners and host plugins,
> [ADR 016](adr/0016-disk-execution-and-live-reload.md) moves `run`/`dev`/`test`
> onto a disk source with in-process reload, and
> [ADR 017](adr/0017-compiled-slag-snapshots.md) compiles build JavaScript to a
> Slag snapshot. The payload section below already reflects the compiled
> program section (ADR 007 amendment); the mode and dev material records the
> initial design until ADR 015/016 are implemented. The ADRs are the authority
> where they disagree.

Name: **`korvid`** (crate `cli`, binary `korvid`; [ADR 0001](adr/0001-name-korvid.md)).
The tool packages a Korvid project — JavaScript modules, WebAssembly modules and
assets — together with a runner into a single executable. It is modelled on the
`pietrs` packaging pattern (`C:\Users\T\Desktop\pietrs`: a prebuilt runner, an
appended payload and a fixed footer), but the runner hosts GPUI and Slag rather
than a Piet interpreter.

There are two modes with the same output layout ([ADR 0008](adr/0008-shared-runner-layout.md)):

- **`basic`** — the runner is compiled and embedded in the CLI at CLI build
  time. Building an app copies a matching runner and appends the payload; no
  Rust toolchain, linker or C compiler runs on the user's machine. The user
  cannot add custom Rust.
- **`full`** — requires a Rust toolchain. The CLI generates (and caches) a small
  host crate, builds it with Cargo, and appends the same payload afterwards.
  The project may bring its own Rust crate into the app. Advanced use case.

Because the payload is attached *after* the runner is built, JS-only changes do
not recompile Rust in either mode. Both modes share one runtime loader, one
snapshot format and one JS runtime; only the source of the runner bytes
differs.

## Project layout

```text
counter/
  korvid.toml           # manifest (required)
  src/
    main.js              # entry module (default: src/main.js)
    ...
  assets/
    logo.png             # included by the default include glob
  rust/                  # optional; full mode only
    Cargo.toml           # a library crate with `pub fn register(&mut HostBuilder)`
    src/lib.rs
  tests/
    counter.test.js      # optional; `korvid test` headless test modules
  korvid.d.ts           # copied by `korvid init`; type contract from the CLI
  tsconfig.json          # optional; created by init to point at korvid.d.ts
  target/                # build cache (generated)
  dist/                  # default build output
```

`korvid init` creates the manifest, `src/main.js` (the counter fixture),
`assets/.gitkeep` (so the default `assets/**` include matches), `korvid.d.ts`,
and a `tsconfig.json` that includes the declaration file so editors and `tsc`
can check JS/TS against the API. TypeScript compilation is the user's choice;
the runtime executes JavaScript modules (TypeScript may be pre-compiled into
`src/` by any tool the user prefers). `init` refuses to overwrite any scaffold
file that already exists.

### Manifest (`korvid.toml`)

```toml
[package]
name = "counter"
version = "0.1.0"
entry = "src/main.js"        # module specifier/path, relative to the project root

[build]
# "auto" picks "full" when a [full] host is configured, otherwise "basic".
mode = "auto"                # "auto" | "basic" | "full"
# Files bundled into the snapshot. Default: ["src/**", "assets/**"].
include = ["src/**", "assets/**"]

[full]
# Optional path to a library crate exposing `pub fn register(&mut HostBuilder)`.
# Leaving this out still builds a Rust host in full mode (useful for custom
# features/profiles) but adds no user Rust code.
host = "rust"
# Cargo features of the `korvid` crate compiled into the host.
features = []
# Bare module specifiers the host crate registers as built-in ES modules
# (`HostBuilder::register_module`). `check` accepts imports of these only when
# the build resolves to full mode.
modules = ["host_info"]
# Where the generated host crate gets `korvid` from; the default is the exact
# CLI version. A `path` is relative to the project root; `git` takes an optional
# `rev`; `version` pins an exact version.
# korvid = { path = "../../crates/korvid" }
# korvid = { git = "https://github.com/sdgoij/korvid", rev = "..." }
# korvid = { version = "0.1.0" }

[capabilities]
# `true` (default) installs Slag's `fs` global with full access.
# `false` omits it. A string confines access to that directory relative to
# the executable (or current directory for dev runs).
fs = true
```

Rules:

- `name` must be a valid base filename; `build` derives `dist/<name>` (with
  `.exe` when the target is Windows).
- `entry` must resolve to a file in the snapshot with module kind `js`.
- Every file in the snapshot is available as an asset by its project-relative
  POSIX path; every file also has a module kind determined by extension
  (below).
- `[full] modules` entries are bare specifiers (`korvid` and the `korvid/*`
  namespace are reserved for built-ins) of host modules; `[full] korvid` sets
  exactly one of `path`, `git` or `version`, and
  `rev` only with `git`. `features` entries are unique non-empty Cargo feature
  names.
- The manifest is strict: unknown keys and capabilities are errors.

## Snapshot artifact

The build output has the same shape in both modes:

```text
+----------------------------------+
| runner executable                |  ELF / PE, unmodified
+----------------------------------+
| payload                          |  header + file table + file bytes + program
+----------------------------------+
| footer (64 bytes, fixed size)    |  magic, versions, length, checksum
+----------------------------------+
```

Reading is offset-based: the runner reads the last 64 bytes, validates the
footer, computes the payload offset from its length and reads the payload
directly from its own executable file. No extraction directory is needed. The
layout is locked in [ADR 0007](adr/0007-snapshot-format-v1.md).

### Footer (64 bytes)

| Field | Size | Meaning |
|---|---|---|
| magic | 16 | `KORVID-SNAP\0\0\0\0\0` (16 bytes) |
| format_version | u32 | payload/footer layout version (1) |
| flags | u32 | reserved; e.g. "checksum verified/skipped" if ever needed |
| api_major | u16 | JS bindings API major version (the d.ts major) |
| api_minor | u16 | JS bindings API minor version |
| payload_len | u64 | byte length of the payload preceding the footer |
| payload_checksum | u64 | FNV-1a 64-bit checksum of the payload (corruption check, not authentication) |
| reserved | 20 | zero; room for a target tag or future fields |

A runner refuses a snapshot whose `format_version` it does not understand or
whose `api_major`/`api_minor` is incompatible with its own prelude, with a
message telling the user to rebuild with the matching CLI/runner. The checksum
is a fast non-cryptographic hash so startup cost stays negligible; app authors
are trusted and payload authenticity is not a threat model.

### Payload

```text
payload:
  magic            [u8; 16]   "KORVID-PAYLOAD\0\0"
  format_version   u32
  file_count       u32
  manifest_len     u32
  program_len      u32        compiled Slag snapshot length (0 for a source payload)
  manifest_json    [u8; manifest_len]
  file_table: file_count entries
      path_len     u32
      path         UTF-8, project-relative, '/' separators
      kind         u8         1=js 2=json 3=text 4=bytes
      flags        u8         0
      reserved     u8, u8
      offset       u64        relative to the payload start
      size         u64
  file_bytes       concatenated, 8-byte aligned between files
  program_bytes    [u8; program_len], 8-byte aligned, ends the payload
```

`manifest_json` is generated from the project manifest and contains the app
metadata (`name`, `version`), the entry module path, capabilities, and the
build record (CLI version, Slag rev, target triple). The file table is sorted
by path and offsets are deterministic so identical inputs produce identical
payloads.

`korvid build` compiles the JavaScript module graph and the prelude into the
Slag realm snapshot carried in `program_bytes`; its file table keeps non-JS
files only (assets, JSON/text, WebAssembly) and the entry is not a file entry
(ADR 017). `dev` and `test` still write source payloads (`program_len = 0`)
until ADR 016 lands.

Module kinds by extension:

| Extension | Kind | Slag `ModuleSourceKind` |
|---|---|---|
| `.js`, `.mjs` | js | `Js` |
| `.json` | json | `Json` |
| `.wasm` | bytes | `Bytes` |
| any other file | bytes | `Bytes` (used through `assets.read`; import attributes can request `Text` when needed) |

Every entry is also an asset (`assets.read(path)`), so images, fonts and
arbitrary data use the same table. SVG/PNG files for `img()`/`svg()` resolve
through the same path namespace.

### Including files

- Default `include` globs are `["src/**", "assets/**"]`. All matching files are
  added; `entry` must be inside the set, and a glob that matches no files is an
  error. Patterns are project-relative: `*` and `?` match within one segment,
  `**` as a whole segment matches zero or more segments. The collection walk
  skips `.git/`, `target/` and `dist/` and follows no symlinks.
- Static imports are validated at build time (see `check`): each relative
  specifier must resolve to a bundled file, and bare specifiers other than
  `"korvid"` are errors. Because the whole `src/**` tree is bundled by default,
  dynamic `import("./lazy.js")` also works for files under `src/`, resolved
  at runtime against the same table.
- Specifiers are resolved relative to the importing module's snapshot path;
  `..` is normalised and may not escape the snapshot root. `"korvid"` and
  `"korvid/test"` are built-in modules supplied by the runner.
- Import attributes (`with { type: "json" }`, `"text"`, `"bytes"`) follow
  Slag's module source-kind rules; the extension table is the default kind.
- Third-party packages are out of scope for v1: bundle dependencies with your
  own tool (esbuild, rollup, ...) into `src/` before building, or vendor the
  needed modules there. A built-in bundler may be a future opt-in.

## Runtime loader (`runner`)

The runner binary is a thin main over the `korvid` crate
(`korvid::runner::run(host)`). Its startup sequence:

1. **Locate the snapshot.** Read the footer from the end of `current_exe()`.
   For dev runs only, if `KORVID_PAYLOAD_FILE` is set, load the snapshot from
   that file instead; the file is `[payload][footer]` (the same tail layout
   without a runner prefix), and a relative `fs` root resolves against the
   current directory for a payload-file run and against the executable's
   directory otherwise.
2. **Validate** the footer magic/version/API compatibility and the payload
   magic/format/checksum. Errors are printed to stderr and exit non-zero; a
   raw runner run with no payload prints a short usage message.
3. **Read the file table** into module/asset maps.
4. **Create the Slag context** and install:
   - the `"korvid"` prelude module (embedded in the runner, identical in both
     modes) and the native host functions;
   - each snapshot file with `Context::add_module_source(path, bytes, kind)`;
   - the module resolver (`HostHooks`) mapping relative specifiers to snapshot
     paths and `"korvid"` (and any full-mode built-in modules) to their
     virtual modules;
   - the asset source for GPUI `img`/`svg` backed by the snapshot bytes;
   - the capability policy from the manifest (`fs` global on/off/rooted through
     `Context::install_fs_in`, argv through `install_process_argv`);
   - `console` callbacks routed to stdout/stderr.
5. **Launch GPUI** (`gpui::Application::with_platform(...).run(|cx| { ... })`
   over the target's `gpui_platform_*` backend crate, [ADR 010](adr/0010-direct-gpui-platform-backends.md)), connect
   the host state to the live app, compile/instantiate/evaluate the entry
   module, and invoke its `main` export with the JS `App` context.
6. **Pump** Slag jobs and timers alongside GPUI's event loop (same mechanism as
   the bindings) and resolve host promises (`openWindow`) from GPUI tasks.

When `KORVID_TEST` is set (by `korvid test`), the runner skips GPUI and instead
evaluates the snapshot's test modules on the same host and prelude, printing a
report and exiting non-zero on failures ([ADR 011](adr/0011-headless-js-tests.md)).

The runner and the bindings prelude share the JS API version; the footer is the
only contract between a snapshot and a runner. A payload is target-independent;
only the runner bytes are platform-specific.

## Basic mode

### Runners embedded at CLI build time

`runner` is a normal Rust binary depending on `korvid`, `gpui` and the target's
`gpui_platform_*` backend crate ([ADR 010](adr/0010-direct-gpui-platform-backends.md)). Building the CLI with runners looks like the `pietrs` approach,
with one difference: the runner is a multi-crate `cargo` build, not a single
`rustc` invocation, so the heavy compilation happens before the CLI build.

Build pipeline:

1. CI builds `runner --release --target <triple>` for every supported
   target and publishes the raw runner binaries as artifacts.
2. The CLI release build runs with `KORVID_RUNNERS_DIR` pointing at those
   artifacts. Its `build.rs` writes `OUT_DIR/runners.rs` containing
   `include_bytes!` entries for each `(<target>, bytes)` (the same table shape
   as `pietrs`' `runners::RUNNERS`), and the CLI embeds the bytes directly. The
   CLI release therefore embeds runners for every supported target, not only
   the host ([ADR 0005](adr/0005-basic-runner-matrix.md)).
3. For local development, build `runner`, copy it into a directory as
   `<host-triple>` (or `<host-triple>.exe`), and build `cli` with
   `KORVID_RUNNERS_DIR` pointing there. A plain `cargo build` without runner
   artifacts yields a CLI that reports "no runner embedded for `<target>`" and
   suggests `--mode full`; the CLI still works for `full` mode and `check`.
   `korvid doctor` lists the embedded targets.

Runner features are fixed per CLI release. The default runner enables Slag's
WebAssembly support (including native wasm compilation) and the Cranelift JIT.
That keeps the performance story simple at the cost of a larger runner; a
lighter runner variant (no JIT) or per-app feature selection in basic mode can
be added later if size becomes a problem.

### Building a basic app

`korvid build`:

1. Validate the project (`check`) and collect files into the snapshot payload.
2. Select the runner for the host target (or `--target`).
3. Write `runner_bytes + payload + footer` to `dist/<name>[.exe]`, set the
   executable bit on Unix. No code signing or notarization is performed in v1
   ([ADR 0005](adr/0005-basic-runner-matrix.md)); signing is deliberately left
   to a later ADR (it matters on macOS, where appending bytes invalidates an
   existing signature, and for Windows installers/distribution).

Properties:

- **No toolchain on the user machine** — nothing is compiled or linked when
  building an app, so basic builds are fast and can cross-package any target
  whose runner is embedded.
- **Cross-compilation is bounded by the embedded runner set.** The payload is
  architecture-independent, but shipping a Linux app from a Windows CLI needs
  a Linux runner in the CLI build. The CLI embeds the supported target matrix
  (ADR 0005); release engineering fixes the matrix in the release pipeline.
- **Fixed capabilities/features** — whatever the embedded runner offers. Custom
  host functions, different Cargo features, or a different GPUI build require
  full mode.
- **Size** — the runner carries GPUI's graphics stack and the Slag engine, so
  it is large (expect tens of MB). Embedding several target runners grows the
  CLI binary by roughly the sum of the runners; this is accepted for v1 in
  exchange for offline cross-packaging (ADR 0005).

## Full mode

Full mode is for projects that need custom Rust or custom crate
features/profiles. It still appends the JS/WASM/assets snapshot, so regular
iteration on JS does not recompile the host.

### Generated host crate

The CLI generates a small standalone crate (`[workspace]`) under
`target/korvid/host/` (wiped by `korvid clean`) with:

- a `Cargo.toml` for package `korvid-host`, binary `host`, depending on
  `korvid` from `[full] korvid` (default: `version = "=<cli version>"`) with the
  manifest's `[full] features`, and, when `[full] host` is set, on that crate
  renamed `app_host` (its Cargo package name is read from its `Cargo.toml` and
  its path is resolved against the project root);
- a `src/main.rs` that constructs a `HostBuilder`, calls the user crate's
  `register` function when configured, and starts the runner. `runner::run`
  accepts either a `Bundle` or a `HostBuilder`; a host loads the snapshot from
  the executable (or `KORVID_PAYLOAD_FILE`) like `run_default` does:

```rust
fn main() {
    let mut host = korvid::HostBuilder::new();
    if let Err(error) = app_host::register(&mut host) {
        eprintln!("host registration failed: {error}");
        std::process::exit(1);
    }
    if let Err(error) = korvid::runner::run(host) {
        eprintln!("korvid host: {error}");
        std::process::exit(1);
    }
}
```

Both files are rewritten only when their content changes, so Cargo's
fingerprints survive JS-only rebuilds. The crate's target dir is kept under
`target/korvid/full` so Cargo caches dependencies there without disturbing the
project root.

### User host crate contract

A `[full] host` crate is an ordinary Rust library with one required function:

```rust
// rust/src/lib.rs
use korvid::HostBuilder;
use korvid::slag::JsValue;

pub fn register(host: &mut HostBuilder) -> korvid::HostResult {
    host.register_fn("host_platform", 0, |_call| {
        Ok(JsValue::string(std::env::consts::OS))
    })?;
    host.register_module("host_info", |module| {
        module.export_fn("host_pid", 0, |_call| {
            Ok(JsValue::number(f64::from(std::process::id())))
        })?;
        Ok(())
    })?;
    host.on_launch(|context| {
        context
            .set_global("host_note", JsValue::string("ready"))
            .map_err(|error| error.message.clone())
    })?;
    Ok(())
}
```

`HostBuilder` is the settled extension surface:

- `register_fn(name, arity, callback)` installs a global function on
  `globalThis`. The callback receives Slag's `FunctionCall` and returns
  `Result<JsValue, JsError>`; `korvid` re-exports the engine crate as
  `korvid::slag` so a host crate does not pin a second copy.
- `register_module(specifier, |module| ...)` defines a built-in ES module
  importable as `specifier`; `module.export_fn(name, arity, callback)` adds an
  identifier-named export. The specifier must also be listed in
  `[full] modules` so `check` accepts the import.
- `on_launch(|context| ...)` runs once with the Slag `Context` after the
  prelude is evaluated and before the app's entry module is compiled; it can
  install extra globals/module sources directly. The `fs` capability policy
  and `process.argv` still come from the snapshot manifest.

All registrations run on GPUI's UI thread. Invalid or duplicate names and
specifiers, and failing launch hooks, abort startup with a diagnostic naming
the registration.

The generated host crate uses the published `korvid` crate version that
matches the CLI by default. In-repo development can point `[full] korvid` at a
path or git checkout (see `examples/host`).

### Building a full app

`korvid build --mode full`:

1. Validate and build the snapshot payload (same as basic; host module imports
   are accepted when the build resolves to full).
2. Ensure `target/korvid/host/` matches the manifest; run
   `cargo build --manifest-path <host>/Cargo.toml --bin host --target <T>
   --target-dir <project>/target/korvid/full [--release] [--quiet]` and stream
   Cargo output through.
3. Copy the produced binary to `dist/<name>[.exe]` (or `--out`).
4. Append `payload + footer` to the copy. Never modify Cargo's target artifact.

If only project JS/assets changed, step 2 is a near-instant Cargo no-op and only
the append runs. `--profile dev` (used by `dev`) keeps a separate debug build
under `target/korvid/full/<target>/debug/`. Cross-compilation is delegated to
Cargo: the user supplies the target toolchain and platform libraries; the CLI
only passes `--target` and looks in the right directory. `dev` in a full-mode
project builds the host with the dev profile and restarts it when either the
snapshot files or the `[full] host` crate's sources change.

For power users who need to change the runner's own main, the realistic path is
to skip the CLI: depend on the `korvid` crate directly in their own binary and
use the library's runner/payload APIs. Full mode is a convenience around that,
not the only way to embed the bindings.

## Commands

| Command | Purpose |
|---|---|
| `korvid init [dir]` | Scaffold a project: `korvid.toml`, `src/main.js` (counter example), `korvid.d.ts`, `tsconfig.json`. |
| `korvid check` | Validate manifest, entry, static imports and specifiers, JS/JSON syntax, WebAssembly modules, asset globs, capabilities; report snapshot size. Optional TypeScript check when a `tsconfig.json` is present and `tsc` is available. |
| `korvid build` | Produce the single executable in `dist/<name>[.exe]`. Flags: `--mode basic|full`, `--target <triple>`, `--out <path>`, `--profile dev|release` (full). |
| `korvid run` | Build (respecting the manifest mode) and launch once, forwarding app arguments after `--`. |
| `korvid dev` | Build the snapshot, launch, watch project files, rebuild the payload and restart on changes. `--no-watch` disables watching. |
| `korvid test` | Run `*.test.js` / `*.test.mjs` modules headlessly on the real host and prelude (see Testing). Flags: `--mode basic|full` (default: manifest), `--quiet`. |
| `korvid doctor` | Show CLI version, embedded runner targets, available toolchain (for full mode), and platform prerequisites. |
| `korvid clean` | Remove `target/korvid` caches and extracted dev runners. |

Conventions:

- The manifest mode is the default for `build`/`run`/`dev`; `--mode` overrides
  it. `mode = "auto"` resolves to `full` when `[full] host` is configured,
  otherwise `basic`.
- App arguments: `korvid run -- --flag value` passes everything after `--` to
  the app, exposed to JS as `process.argv` (plus the executable path, Node
  style) through Slag's `install_process_argv`. Internal runner options, if
  any, live in environment variables so they never collide with app argv.
  `korvid test` uses `KORVID_PAYLOAD_FILE=<test snapshot>` and `KORVID_TEST=1`;
  the runner then runs the snapshot's test modules instead of opening a window.
- Output is verbose by default in `build` (file count, sizes, mode, target) and
  quiet-able with `--quiet`.
- Exit codes: `0` success, `1` command failure (diagnostic on stderr), `2`
  usage error (unknown command, option or value).
- `build`, `run` and `dev` run `check` first: manifest rules, include globs,
  module syntax, static import resolution, JSON and WebAssembly validation
  (syntax errors report `path:line:col`; import errors report the importer and
  the specifier position).
- `clean` removes `target/korvid`; on a terminal it asks `[y/N]`, and with a
  non-terminal stdin it refuses without `--yes`.
- `run` propagates the launched app's exit code.

### `dev` workflow

1. Build/refresh the snapshot payload into the cache and (in full mode) build
   the host binary if needed.
2. Write the snapshot to `target/korvid/<name>.snapshot` and launch the host
   runner with `KORVID_PAYLOAD_FILE=<snapshot path>` so the runner reads it
   from a file rather than its own tail. In basic mode the embedded host
   runner is extracted once to
   `target/korvid/runner/<cli-version>/<target>/runner[.exe]`.
3. Watch the project (`korvid.toml`, include globs, and `[full] host` sources
   in full mode), debounce changes, rebuild the payload, and restart the
   process.
4. Inherit stdio so `console.log` and JS errors appear in the terminal with
   project-relative source paths.

Restarting loses app state; it is the honest v1 behaviour. In-process JS
reload (re-evaluating modules while keeping GPUI and window state alive) and
the development error overlay are future improvements. `--inspect` can later
expose Slag's inspector/CDP endpoint for Chrome DevTools.

## `check` details

`check` is the build gate used by `build`, `run` and `dev`:

- manifest schema and paths;
- every `include` glob resolves, entry is present and is a JS module;
- parse every JS module as an ES module with Slag's parser and walk its static
  import requests; reject unresolved relative imports and bare specifiers
  other than `korvid`; report `path:line:col` for syntax errors;
- parse JSON entries (Slag's `Json` kind validation) and validate `.wasm`
  binaries (Slag's wasm decoder/validator, so a bad wasm file is a build error
  rather than a runtime error);
- report total payload size and warn on files outside `src/`/`assets/` being
  included by broad globs;
- parse and validate discovered test modules and `tests/**` JS helpers with the
  same rules (relative imports may target project files or other test files;
  `"korvid/test"` is a built-in specifier like `"korvid"`);
- compare the project's `korvid.d.ts` with the CLI's API version and warn if
  stale.

The CLI is expected to depend on the `slag` crate (parser + wasm validation)
for this step. If binary size/build time becomes a concern, the same check can
move behind a hidden runner subcommand (`runner --check`) so the engine is not
linked twice; either way the validation logic lives in one place.

## Testing the tool

- **Payload/footer unit tests**: round-trip encode/decode, footer offsets,
  version rejection, checksum mismatch, deterministic output for identical
  inputs, malformed tables.
- **Manifest/glob tests**: default includes, path normalisation, duplicate or
  escaping paths, unknown keys/capabilities.
- **Example apps**: `examples/counter`, `examples/input` (controlled text
  input and submit), `examples/list` (virtualized `uniformList`), `examples/assets`
  and `examples/host` are built in CI in basic mode on all supported targets
  and in full mode on the host. A headless
  smoke path is desirable: a runner `--check`/`--smoke` mode that loads the
  snapshot, evaluates the entry module and renders the first frame without
  presenting a window, so CI catches runtime wiring errors without a display. The engine-level half exists as `korvid::Headless`
  (launch, render, dispatch, click on the real host and prelude, no GPUI).
- **Bindings headless tests**: component/hook tests against the vnode layer
  need no GPUI window and can run anywhere (`korvid::Headless`).
- **App tests (`korvid test`)**: discover `*.test.js` / `*.test.mjs` modules
  (plus `tests/**` helper files) into a test snapshot, validate them with the
  `check` rules, and run them on the real host and prelude through the runner
  for the resolved mode (extracted embedded runner in basic mode, Cargo-built
  dev host in full mode, so full-mode tests see the host crate's globals and
  modules). The built-in `"korvid/test"` module exports `test(name, fn)`,
  `expect(actual)` with a small matcher set and `.not`, `render(Component,
  props?)` and `dispatch(node, event, payload?)`. `render` mounts the component in an
  isolated headless test window, renders and flushes effects until no state
  change requests another render, and returns a view whose `root`/`find`/
  `text`/`json` re-render first; `dispatch` invokes the handler with the
  contract payload (or the caller's), re-renders and returns the view.
  `korvid::testing::run_tests` evaluates each test module, runs the tests it
  registered (awaiting `async` tests via the job pump), prints `PASS`/`FAIL`
  lines and a summary, and exits non-zero when a test fails. Load failures are
  reported as failed tests without stopping other files. GPUI-level behaviour
  (focus routing, IME, painting) stays covered by headless GPUI integration tests.

## Versioning and compatibility

- Format and API versions are only tracked from the `v0.1.0` tag onward;
  before it the format is not frozen and changes land in place (ADR 007
  amendment). After `v0.1.0`, a payload/format change bumps `format_version`.
- The CLI version, `korvid` crate version and embedded runners are released
  together. A basic-mode app always uses the runner embedded in the CLI that
  built it, so runner/prelude/snapshot versions match by construction.
- The footer carries `format_version` and the JS API major/minor. A runner
  refuses an incompatible snapshot with an actionable message. Snapshots carry
  no lockfile today; the only external dependency is Cargo's lock for full
  mode.
- The JS API version is tracked by `types/korvid.d.ts`; additive changes bump
  minor, breaking changes bump major.

## Capabilities and security

Korvid apps are trusted desktop applications, not a sandbox for untrusted
code. Slag's `fs` global is the main OS surface:

- `fs = true` (default) installs `fs` with full filesystem access, matching the
  convenience of a Node/Electron main process;
- `fs = false` omits it;
- `fs = "some/dir"` installs Slag's rooted `install_fs_in`, which canonicalises
  every path and rejects reads/writes outside the root.

The policy is stored in the snapshot manifest and applied by the runner.
Network access is not part of v1 (no `fetch`/sockets host module); GPUI's HTTP
client is only relevant if remote images are added later. Adding capabilities
should grow this table rather than silently enabling globals.

## Targets and release

Proposed workspace:

```text
crates/
  korvid/   # bindings library, JS prelude, runner runtime, HostBuilder
  runner/   # thin binary `korvid::runner::run_default()` for embedded runners
  cli/      # `korvid` binary; build.rs embeds runner table
types/korvid.d.ts
examples/counter/
```

Release pipeline:

1. Build `runner` release binaries for the target matrix on their own
   platform runners (GPUI links platform graphics libraries, so native builds
   are the reliable path).
2. Collect them and build `cli` with `KORVID_RUNNERS_DIR`; the CLI
   release archives include the binary (with runners embedded) and the d.ts.
3. A `--no-default-features` CLI build without embedded runners can still use
   full mode and `check`; it is useful for source builds.

Target matrix ([ADR 0005](adr/0005-basic-runner-matrix.md)):

- Windows x86_64 (`x86_64-pc-windows-msvc`) — primary, basic + full.
- Linux x86_64 (`x86_64-unknown-linux-gnu`) — basic + full; CI runner built on
  Linux. "Single executable" means all app code/assets are bundled; it still
  links/ships against the platform graphics stack (X11/Wayland, Vulkan/GL,
  fontconfig), as any GPUI binary does.
- macOS arm64/x86_64 — basic + full; the basic runner is embedded and packages
  unsigned output in v1. Signing/notarization is deferred to a later decision
  ([ADR 0005](adr/0005-basic-runner-matrix.md)); until then a macOS basic build
  is not distribution-ready and may need manual re-signing by the app author.
- Other targets — only if a runner is built and embedded; full mode supports
  whatever GPUI/Cargo can cross-compile with the user's toolchain.

## Open questions

The `basic`/`full` mode, dev payload override and full-mode distribution
questions were resolved by ADRs 015–017; remaining:

1. **`fs` defaults and capability surface**: full fs access by default (as
   proposed) versus opt-in per project; what is the first additional capability
   (dialogs/clipboard/network)?
2. **TypeScript template**: `korvid init` currently scaffolds the `.js` counter
   fixture plus a `tsconfig.json` for checking; decide whether it should also
   offer a `.ts` template with a documented compile step.
3. **Runner variants**: beyond the default embedded runner, are lighter
   variants (JIT off) or per-app feature selection worth prebuilding?
4. **Signing/notarization** (deferred): define the macOS and Windows signing
   story before a release needs it; see ADR 0005.
5. **Test runner conveniences**: filters (name/file), watch mode, timeouts for
   async tests and snapshot testing are not part of v1; decide which are worth
   adding based on real app tests.
