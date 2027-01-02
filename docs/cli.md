# CLI design proposal

> **Superseded directions (2026-12-27).** [ADR 015](adr/0015-host-plugins-replace-build-modes.md)
> replaces the `basic`/`full` mode split with stock runners and host plugins,
> [ADR 016](adr/0016-disk-execution-and-live-reload.md) moves `run`/`dev`/`test`
> onto a disk source with in-process reload, and
> [ADR 017](adr/0017-compiled-slag-snapshots.md) compiles build JavaScript to a
> Slag snapshot. The payload, host-plugin and disk-dev material below reflects
> ADRs 015–017, and state-preserving reload is specified by
> [ADR 019](adr/0019-state-preserving-dev-reload.md). The ADRs are the authority
> where they disagree.

Name: **`korvid`** (crate `cli`, binary `korvid`; [ADR 0001](adr/0001-name-korvid.md)).
The tool packages a Korvid project — JavaScript modules, WebAssembly modules and
assets — together with a runner into a single executable. It is modelled on the
`pietrs` packaging pattern (`C:\Users\T\Desktop\pietrs`: a prebuilt runner, an
appended payload and a fixed footer), but the runner hosts GPUI and Slag rather
than a Piet interpreter.

There is one build layout (ADR 008, amended by
[ADR 015](adr/0015-host-plugins-replace-build-modes.md)) with two ways to
obtain the runner bytes:

- **Stock runner** — the runner is compiled and embedded in the CLI at CLI
  build time. Building an app copies a matching runner and appends the payload;
  no Rust toolchain, linker or C compiler runs on the user's machine.
- **Host plugin** — a project that carries Rust is detected from a root
  `Cargo.toml`. The plugin crate implements `korvid::HostPlugin` with
  `#[korvid::plugin]`; the CLI generates (and caches) a small host crate under
  `target/korvid/host/`, builds it with Cargo, and appends the same payload
  afterwards.

Because the payload is attached *after* the runner is built, JS-only changes do
not recompile Rust. Both paths share one runtime loader, one snapshot format
and one JS runtime; only the source of the runner bytes differs.

## Project layout

```text
counter/
  korvid.toml           # manifest (required)
  .gitignore             # target/, dist/
  src/
    main.js              # entry module (default: src/main.js)
    ...
  assets/
    logo.png             # included by the default include glob
  Cargo.toml             # optional; its presence marks a host plugin project
  rust/                  # optional; plugin crate when the root is a workspace
    Cargo.toml           # depends on `korvid`; library with `#[korvid::plugin]`
    src/lib.rs
  tests/
    counter.test.js      # optional; `korvid test` headless test modules (.js/.mjs/.ts/.tsx/.mts)
  korvid.d.ts           # copied by `korvid init`; type contract from the CLI
  tsconfig.json          # optional; created by init to point at korvid.d.ts
  target/                # build cache (generated)
  dist/                  # default build output
```

`korvid init` creates the manifest, `src/main.js` (the counter fixture),
`assets/.gitkeep` (so the default `assets/**` include matches), `.gitignore`
(`target/`, `dist/`), `korvid.d.ts`,
and a `tsconfig.json` that includes the declaration file so editors and `tsc`
can check JS/TS against the API. Korvid accepts TypeScript modules
(`.ts`, `.tsx`, `.mts`) and erases type syntax in process with OXC before the
engine parses the result (ADR 025); type checking remains the editor's or
`tsc`'s job and `tsconfig.json` is not read by Korvid. Declaration files
(`.d.ts`, `.d.mts`, `.d.cts`) stay assets. `.cjs` app modules (and `.js` files
in packages without `"type": "module"`) run through the static CommonJS
layer and expose only a default export; TypeScript `.cts`/CommonJS interop
remains unsupported because the module model is ESM-only. `init` refuses to
overwrite any scaffold file that already exists.

### TypeScript template

`korvid init --template typescript <dir>` scaffolds the counter fixture in
TypeScript rather than JavaScript. It writes:

```text
korvid.toml           # entry src/main.ts
src/main.ts            # typed app entry opening the counter window
src/counter.ts         # typed Counter component
tests/counter.test.ts  # headless test suite
assets/.gitkeep
.gitignore             # target/, dist/
korvid.d.ts
tsconfig.json          # covers src/tests .ts/.tsx plus korvid.d.ts
```

Korvid erases type syntax in process (ADR 025); `tsc` can check the project
against `korvid.d.ts` through the generated tsconfig.

### React template

`korvid init --template react <dir>` scaffolds a React app using the built-in
`"korvid/react"` adapter rather than the counter fixture. It writes:

```text
korvid.toml            # declares [dependencies] react/react-reconciler/react-refresh/scheduler and korvid-refresh aliases
korvid.lock            # pinned resolved versions and integrities for the template
src/main.js            # opens a window with the React app
src/app.jsx            # app entry re-exporting renderer + components
src/renderer.js        # createReactRenderer + korvid-refresh fast-refresh wiring
src/refresh.js         # dev alias target: react-refresh/runtime
src/refresh.prod.js    # production alias target: export default null
src/components.jsx     # editable JSX components
tests/app.test.js      # two headless tests via korvid test
assets/.gitkeep
.gitignore             # target/, dist/
korvid.d.ts
tsconfig.json          # jsx: react-jsx and src/tests includes
```

The template is Node-free: Korvid compiles `.jsx` (and `.tsx` after TypeScript
erasure) with Slag's classic JSX factory (`React.createElement` /
`React.Fragment`). Its manifest declares `[dependencies]` pinned to
`react = "19.3.1"`, `react-reconciler = "0.34.0"`,
`react-refresh = "0.17.0"` and `scheduler = "0.28.0"` and ships a matching
`korvid.lock`; run `korvid install` once (the one network step) to fetch and
verify those tarballs into the global store. Afterwards `korvid check`,
`korvid test`, `korvid dev` and `korvid build` work offline from the store and
lockfile. The template imports the CommonJS packages with default imports
(`import React from "react"`, `import Reconciler from "react-reconciler"`) and
uses `"korvid/react"` as the adapter; `src/renderer.js` imports the
`korvid-refresh` alias and wires Fast Refresh only when the runtime is non-null.
The manifest maps `[modules] "korvid-refresh" = "src/refresh.prod.js"`
(`export default null`) and `[dev.modules] "korvid-refresh" =
"src/refresh.js"` (`react-refresh/runtime`), so production builds never
load/evaluate the throwing production runtime while development runs wire Fast
Refresh. The template does not map React vendor files and ships no `src/vendor`
files; `examples/react` uses the same npm dependency setup, pinned `korvid.lock`
and `korvid-refresh` alias, with no `src/vendor` files. `korvid dev`,
`run` and `test` run in development mode (`process.env.NODE_ENV =
"development"`, development CJS branches, `[dev.modules]`), while `korvid
build` and `korvid check` run in production mode (`"production"`, production
branches, `[modules]`); compiled snapshots use production. The selected mode
controls CommonJS dead-branch pruning and disk configs carry it into the
runtime, which installs `process.env.NODE_ENV` before modules evaluate.
`process.env.NODE_ENV` is fixed by the mode (no arbitrary env map/override and
no `NODE_ENV=test`). No npm/esbuild/Babel/Node process is run at check, test,
dev or build time. See [`docs/react.md`](react.md) for the layout and
TypeScript setup.

### Manifest (`korvid.toml`)

```toml
[package]
name = "counter"
version = "0.1.0"
entry = "src/main.js"        # module specifier/path, relative to the project root

[build]
# Files bundled into the snapshot. Default: ["src/**", "assets/**"].
include = ["src/**", "assets/**"]

# Optional bare-specifier module aliases pointing at project JS modules
# (generic alias example; the React template uses one `korvid-refresh` alias).
# `[dev.modules]` overrides entries for development mode (`korvid dev`/`run`/
# `test`); `[modules]` applies to production builds and `korvid check`.
[modules]
"my-alias" = "src/alias.js"

[dev.modules]
"my-alias" = "src/alias.dev.js"

[capabilities]
# `true` (default) installs Slag's `fs` global with full access.
# `false` omits it. A string confines access to that directory relative to
# the executable (or current directory for dev runs).
fs = true
# `false` (default) disables Web Storage; `true` persists `localStorage`
# under the platform app-data directory; a string selects that directory
# relative to the executable (or project root for dev runs).
storage = false
# `false` (default) makes `fetch()` reject; `true` allows any http/https host;
# a string or array lists allowed host patterns (for example "api.example.com"
# or "*.example.com").
net = false
# Optional separate listener policy for `node:net`/`node:http(s)` servers;
# absent inherits `net`, accepting the same true/false/host-pattern forms.
# net_listen = "127.0.0.1"
# `false` (default) disables child-process spawning; `true` allows any
# executable; a string or array matches executable basenames (same pattern
# grammar as `net`). Worker threads are not gated by this capability.
process = false

# npm dependencies (ADR 026; `korvid import package.json` merges these and
# `korvid install` resolves and installs them — see the rules below).
[dependencies]
zustand = "^5.0.0"
sharp = { version = "^0.33", optional = true }

[dev.dependencies]
vitest = "^2.0.0"

[npm]
registry = "https://registry.npmjs.org/"
conditions = ["browser"]
pnpm_store = "auto"
include_whole = ["some-package"]
```

The React template's manifest uses `[dependencies]` with `react = "19.3.1"`,
`react-reconciler = "0.34.0"`, `react-refresh = "0.17.0"` and
`scheduler = "0.28.0"`, a matching `korvid.lock`, and the `korvid-refresh`
aliases (`[modules]` production null shim, `[dev.modules]` `react-refresh/runtime`).

Rules:

- `name` must be a valid base filename; `build` derives `dist/<name>` (with
  `.exe` when the target is Windows).
- `entry` must resolve to a file in the snapshot with module kind `js`
  (`.js`, `.mjs`, `.jsx`, `.ts`, `.tsx`, `.mts`; `.jsx` and `.tsx` parse with
  Slag's classic React JSX factory). TypeScript modules are transpiled in
  process before compilation (ADR 025).
- `[modules]` and `[dev.modules]` alias bare import specifiers to project
  module paths; both keys and targets are validated, and targets must be
  included JS modules. `[dev.modules]` overrides `[modules]` in development
  mode (`korvid dev`/`run`/`test`); production mode (`korvid build`,
  `korvid check`) uses `[modules]`.
- Every file in the snapshot is available as an asset by its project-relative
  POSIX path; every file also has a module kind determined by extension
  (below).
- A project carries Rust through a root `Cargo.toml` (a plugin package, or a
  workspace whose `default-members`/`members` names the plugin crate). The
  plugin crate declares its `korvid` dependency (including its features) and
  implements `HostPlugin`. Bare module specifiers are accepted by `check` when
  a host plugin is present (other than the built-in `korvid`/`korvid/react`/
  `korvid/test` and `node:` modules); the plugin decides which modules exist. `[full]`
  and `[build].mode` are rejected with plugin-discovery guidance.
- `[dependencies]` declares runtime npm packages as a range/tag string or an
  inline table `{ version = "...", optional = true }`; other keys are
  rejected. `[dev.dependencies]` declares test-only packages as range/tag
  strings; a table value (including `optional`) is a type error. Names follow
  npm naming (`name` or `@scope/name`), ranges must be valid npm ranges, and a
  package cannot appear in both sections.
- `[npm]` is optional resolution policy: `registry` (http/https URL, default
  `https://registry.npmjs.org/`), `conditions` (extra export conditions;
  non-empty, excluding the implicit `default` and non-runtime `types`),
  `pnpm_store` (`"off"` default, `"auto"` or a directory path; discovery and
  reuse rules are under `korvid install` below) and `include_whole` (package
  names). `[npm]` requires at least one dependency entry. Without dependency
  sections the existing behavior is unchanged.
- `[native.packages]` opts specific npm packages into native handling (ADR 027,
  [docs/native-packages.md](native-packages.md)). Each entry names a locked
  package and chooses at most one execution path: `adapter = "builtin:<id>"`
  (an adapter compiled into the runner, version-checked against the lockfile),
  `adapter = "module:<project-relative path>"` (a project JS adapter module), or
  `node_api = true` with optional package-relative `addons = ["..."]` `.node`
  paths. `include = ["glob"]` selects extra package files as native assets for
  adapters or host plugins; the fields are mutually exclusive as documented in
  the native packages proposal, unknown keys are errors, and the package must
  appear in `korvid.lock`. Native assets are validated by content for target
  (`os`/`cpu`) and digest, recorded in the snapshot payload's native-asset table
  (payload format v2) or `DiskConfig`, and checked again at startup; they are
  not file-table entries and cannot be imported as JS. A package's `.node`
  require without an opt-in is a named error pointing at `[native.packages]`.
- `korvid import package.json` is implemented: it merges the root
  `package.json` dependency maps (`dependencies`, `optionalDependencies`,
  `devDependencies`) into `[dependencies]` and `[dev.dependencies]` using
  `toml_edit`, preserving comments and untouched sections. `optionalDependencies`
  wins over `dependencies` for the same name, and a package present in both a
  runtime map and `devDependencies` keeps the runtime entry. Existing entries
  with the same version and optional flag are unchanged; a different value is a
  conflict unless `--overwrite` is passed. Non-registry specifiers (`file:`,
  `link:`, `workspace:`, `git+...`, URL tarballs, `npm:` aliases) and invalid
  ranges are rejected. It writes only `korvid.toml` and never installs or
  touches `korvid.lock`; `--dry-run` prints the merged manifest without
  writing.
- `korvid install [--offline] [--target <triple>] [--all-targets]` is
  implemented: it resolves the dependency
  sections in `korvid.toml` into `korvid.lock` (reusing the lockfile unchanged
  when the manifest inputs still match), downloads and verifies missing locked
  tarballs into the global store, extracts them under immutable package paths,
  and writes `korvid.lock` only when its content changes. `--offline` uses only
  cached registry metadata and the local store. No lifecycle scripts run. `korvid.lock`
  records each package's `os`/`cpu`/`libc` metadata and is platform-complete: a
  target selects packages from the lock without rewriting it. `--target
  <triple>` selects packages for a build target (host target by default) and
  `--all-targets` selects every platform branch. A required package that
  rejects the selected target is an error; skipped optional packages are
  counted and warned. For
  packages missing from the Korvid store it can also import read-only from a
  pnpm store in the supported `v10` layout. Discovery order is an explicit
  `[npm].pnpm_store` path, `KORVID_PNPM_STORE`, `node_modules/.modules.yaml`
  `storeDir`, then platform default pnpm store directories. An explicit invalid
  path is an error; `"auto"` ignores unknown layouts and is used only for
  offline installs, while explicit stores are also used online for packages
  missing from the Korvid store. Per-file pnpm hashes are verified, and a
  warning plus a provenance record under `store/v1/imports/` note that the
  first import was not checked against the registry tarball. `pnpm-lock.yaml`
  is not read and `node_modules` is never a runtime source.
- Package imports are wired into `check`, `build`, `dev`, `run` and `test`:
  they read `korvid.lock` and the global store, failing with `korvid install`
  guidance when the lockfile is missing or out of date or a locked package is
  absent. App code resolves `[dependencies]` imports; `[dev.dependencies]`
  imports resolve from tests and test helpers only (importing one from app
  code is a named error). Reachable package files enter the project under
  `node_modules/.korvid/<package-key>/node_modules/<name>/...`, not a classic
  `node_modules` tree. Bare Node builtin names inside packages map to the
  existing `node:*` shims; unsupported builtins fail naming the package.
  Packages are pre-scanned for static imports and string-literal dynamic
  imports; a non-literal dynamic import includes the remaining JS/JSON/WASM
  package files with a diagnostic, and `[npm].include_whole` is the explicit
  per-package opt-in. CommonJS package files are classified by Node rules
  (`.cjs` always, `.js` unless the owning `package.json` has
  `"type": "module"`, and `require`-condition entries) and transformed
  statically into ESM identically in `check`/`build` and `dev`/`run`/`test`:
  literal `require("...")` calls become default module imports linked through
  the same resolver (so `require` export conditions and `node:*` builtin
  mappings apply), the Node wrapper is emulated (`module.exports`/`exports`
  become the default export, `__filename`/`__dirname` are virtual paths, and
  top-level `this` is the exports object), and CommonJS modules expose only a
  default export—named exports are never synthesized. Non-literal or
  otherwise unsupported `require` patterns (including `require.resolve`) fail
  at `check` with the package virtual-file path and line/column. CommonJS
  analysis and module transforms use the selected mode: `korvid dev`/`run`/
  `test` use development (`process.env.NODE_ENV = "development"`, development
  branches, `[dev.modules]`), while `korvid build` and `korvid check` use
  production (`"production"`, production branches, `[modules]`); the runtime
  installs the selected value before modules evaluate and compiled snapshots
  use production. The vendor/bundle escape hatch remains available and is no
  longer required for CJS-only packages, and the React template and
  `examples/react` now use npm dependencies with pinned `korvid.lock` files
  (phase 3 acceptance). `korvid.lock` changes trigger the same reload/restart
  path as `korvid.toml`.
- The manifest is strict: unknown keys and capabilities are errors.

## Snapshot artifact

The build output has the same shape for stock runners and plugin hosts:

```text
+----------------------------------+----------------------------------------------------------+
| runner executable                |  ELF / PE, unmodified                                    |
+----------------------------------+----------------------------------------------------------+
| payload                          |  header + tables + file bytes + native bytes + program    |
+----------------------------------+----------------------------------------------------------+
| footer (64 bytes, fixed size)    |  magic, versions, length, checksum                        |
+----------------------------------+----------------------------------------------------------+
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
payload (format v2; v1 payloads without `native_count` remain readable):
  magic            [u8; 16]   "KORVID-PAYLOAD\0\0"
  format_version   u32        2
  file_count       u32
  manifest_len     u32
  program_len      u32        compiled Slag snapshot length (0 for a source payload)
  native_count     u32        selected native assets (v2)
  manifest_json    [u8; manifest_len]
  file_table: file_count entries
      path_len     u32
      path         UTF-8, project-relative, '/' separators
      kind         u8         1=js 2=json 3=text 4=bytes
      flags        u8         0
      reserved     u8, u8
      offset       u64        relative to the payload start
      size         u64
  native_table: native_count entries (v2), sorted by path
      path_len     u32
      path         UTF-8, project-relative, '/' separators
      package_len  u32
      package      UTF-8 locked package key (`name@version`)
      kind         u8         1=node-addon 2=dynamic-library 3=executable 4=data 5=wasm
      flags        u8         0
      reserved     u8, u8
      target       u32 triple length (0 = portable); when present:
                   triple, os, cpu, libc as length-prefixed UTF-8 (libc length 0 = none)
      digest       [u8; 32]   SHA-256 of the asset bytes
      offset       u64        relative to the payload start
      size         u64
  file_bytes       concatenated, 8-byte aligned between files
  native_bytes     concatenated, 8-byte aligned between assets (v2)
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
until ADR 016 lands. Payload format v2 adds the native-asset table (ADR 027);
a payload without native assets stays target-independent, while a payload with
target-specific assets records the target in each descriptor and the runtime
rejects a mismatch at startup.

Module kinds by extension:

| Extension | Kind | Slag `ModuleSourceKind` |
|---|---|---|
| `.js`, `.mjs`, `.jsx`, `.cjs` | js | `Js` (`.cjs`, and package `.js` without `"type": "module"`, transformed from CommonJS) |
| `.ts`, `.tsx`, `.mts` | js | `Js` (TypeScript erased in process; ADR 025) |
| `.d.ts`, `.d.mts`, `.d.cts` | bytes | `Bytes` (declaration assets, never modules) |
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
  specifier must resolve to a bundled file, and bare specifiers other than the
  built-ins (`korvid`, `korvid/react`, `korvid/test` and the supported `node:`
  modules: `node:assert`, `node:async_hooks`, `node:buffer`,
  `node:child_process`,
  `node:crypto`, `node:dgram`, `node:diagnostics_channel`, `node:dns`,
  `node:events`,
  `node:fs`, `node:fs/promises`, `node:http`, `node:https`, `node:module`,
  `node:net`, `node:os`, `node:path`, `node:perf_hooks`, `node:process`,
  `node:querystring`, `node:readline`, `node:readline/promises`,
  `node:stream`, `node:string_decoder`, `node:timers`,
  `node:tls`, `node:tty`, `node:url`, `node:util`, `node:v8`, `node:vm`,
  `node:worker_threads`, `node:zlib`) are
  errors. Because the
  whole `src/**` tree is bundled by default, dynamic `import("./lazy.js")` also
  works for files under `src/`, resolved at runtime against the same table.
- Specifiers are resolved relative to the importing module's snapshot path;
  `..` is normalised and may not escape the snapshot root. The module key stays
  the original source path, including `.ts`/`.tsx`/`.mts`. Relative resolution
  tries the exact path first, then TypeScript-style candidates
  (`.js` → `.ts`/`.tsx`, `.jsx` → `.tsx`, `.mjs` → `.mts`, `.cjs` → `.cts`),
  then extensionless `.ts`/`.tsx`/`.mts`/`.cts`/`.js`/`.jsx`/`.mjs`/`.cjs`
  files and their `index.*` forms. `"korvid"`, `"korvid/react"`,
  `"korvid/test"` and the accepted `node:` modules are built-in modules supplied
  by the runner; the `node:` modules require the explicit `node:` prefix.
- Import attributes (`with { type: "json" }`, `"text"`, `"bytes"`) follow
  Slag's module source-kind rules; the extension table is the default kind.
- Package imports declared in `korvid.toml` are resolved into builds and the
  runtime: the reachable package file graph is merged under
  `node_modules/.korvid/<package-key>/node_modules/<name>/...` (see the
  Manifest section for lockfile/store requirements, Node builtin mapping,
  dynamic-import inclusion and `[npm].include_whole`). CommonJS package files
  (`.cjs`, or `.js` in a package without `"type": "module"`) are transformed
  statically to ESM by the same shared loader in compiled builds and disk
  execution: literal `require("...")` edges become default imports resolved
  through the precomputed table (using the `require` export condition and
  mapping Node builtins to `node:*`), the CommonJS wrapper (`module`,
  `exports`, `__filename`, `__dirname`, top-level `this`) is emulated, and the
  module exports only a default value. Bundling or vendoring into `src/`
  remains an escape hatch but is no longer required for CJS-only packages;
  phase 3 React-from-npm acceptance is covered by the React template,
  `examples/react` and their conformance tests.

## Runtime loader (`runner` and `dev`)

There are two runtime roles (ADR 023):

- **Packaged runner** — `crates/runner` (a thin main over
  `korvid::runner::run_packaged_with_plugin(NullPlugin)`), embedded in the CLI
  at build time and used as the base of `korvid build` output. It reads only
  the snapshot appended to `current_exe()`; dev and test modes are not
  reachable from it.
- **Dev/run session** — `korvid::dev::run_app` / `korvid::dev::run_tests`,
  called directly in the CLI process for stock projects. The generated
  `host-dev` binary calls the same session for host-plugin projects, with
  `KORVID_DISK_CONFIG` (and `KORVID_TEST`) crossing only that process boundary.
  With `--dynamic-plugin`, plugin dev runs also use the in-process session via
  `korvid::dev::run_app_with_factory` and a factory that loads the rebuilt
  plugin `cdylib` (ADR 024; see “Dynamic plugin loading for dev”).
  Dev runs read included files from the project root and never touch the
  executable tail (ADR 016).

The packaged runner startup sequence:

1. **Locate the app source.** Read the footer and snapshot from the end of
   `current_exe()`; a relative `fs` root resolves against the executable's
   directory.
2. **Validate** the footer magic/version/API compatibility and the payload
   magic/format/checksum. Errors are printed to stderr and exit non-zero; a raw
   runner run with no payload prints a short usage message.
3. **Read the file table** into module/asset maps.
4. **Create the Slag context** and install:
   - the `"korvid"` prelude module (embedded in the runner, identical for stock
     runners and plugin hosts) and the native host functions;
   - each snapshot file with `Context::add_module_source(path, bytes, kind)`;
   - the module resolver (`HostHooks`) mapping relative specifiers to snapshot
     paths and `"korvid"` (and any host-plugin built-in modules) to their
     virtual modules;
   - the asset source for GPUI `img`/`svg` backed by the snapshot bytes;
   - the capability policy from the manifest (`fs` global on/off/rooted through
     `Context::install_fs_in`; `storage` on/off/rooted into the app-scoped Web
     Storage store; `process.argv` reaches JS through the prelude's `process`
     bridge getters);
   - `process.env.NODE_ENV` from the bundle's mode (`"production"` for
     compiled snapshots, the disk config's selected mode for `dev`/`run`/`test`)
     before the prelude installs its process basics;
   - `console` callbacks routed to stdout/stderr.
5. **Launch GPUI** (`gpui::Application::with_platform(...).run(|cx| { ... })`
   over the target's `gpui_platform_*` backend crate, [ADR 010](adr/0010-direct-gpui-platform-backends.md)), connect
   the host state to the live app, compile/instantiate/evaluate the entry
   module, and invoke its `main` export with the JS `App` context.
6. **Pump** Slag jobs and timers alongside GPUI's event loop (same mechanism as
   the bindings) and resolve host promises (`openWindow`) from GPUI tasks.

The dev session uses the same host preparation steps 3–6 with the disk bundle,
and runs `testing::run_tests` without GPUI for `korvid test`
([ADR 011](adr/0011-headless-js-tests.md)).

The runner and the bindings prelude share the JS API version; the footer is the
only contract between a snapshot and a runner. A payload with no native assets
is target-independent; only the runner bytes are platform-specific. A payload
that carries target-specific native assets records their target, and startup
rejects an asset whose target or digest does not match (ADR 027).

## Stock runner

### Runner compiled at CLI build time

`runner` is a normal Rust binary depending on `korvid`, `gpui` and the target's
`gpui_platform_*` backend crate ([ADR 010](adr/0010-direct-gpui-platform-backends.md)).
The CLI build compiles it itself, following the `pietrs` approach:
`crates/cli/build.rs` invokes Cargo for `crates/runner` (the runner is a
multi-crate build, unlike `pietrs`' single-file `rustc` runner) and embeds the
result from a known path.

Build pipeline:

1. `crates/cli/build.rs` builds the host runner into
   `target/korvid/runner-build/<triple>/<debug|release>/runner[.exe]` with
   `cargo build --package runner --bin runner --target <triple> --profile
   <profile> --target-dir target/korvid/runner-build`.
2. It also compiles any additional desktop matrix target whose Rust target and
   cross toolchain are available on this host (`cargo build --target <triple>`).
   Missing cross toolchains are skipped with a build warning and the target is
   absent from the table. Release CI installs the full toolchain set so one
   host can compile the matrix. There is no prebuilt runner matrix and no
   `KORVID_RUNNERS_DIR`.
3. `build.rs` writes `OUT_DIR/runners.rs` with `include_bytes!` entries for the
   `(<target>, path)` pairs it compiled; `crates/cli/src/runners.rs` exposes
   `embedded_targets()` / `runner_for(target)` from that table.
4. `korvid doctor` lists the compiled targets; `korvid build --target <triple>`
   accepts any target in the table and names the missing target otherwise.

Runner features are fixed per CLI release. The default runner enables Slag's
WebAssembly support (including native wasm compilation) and the Cranelift JIT.
That keeps the performance story simple at the cost of a larger runner; a
lighter runner variant (no JIT) can be added later if size becomes a problem.

### Building a stock app

`korvid build` for a project without a host plugin:

1. Validate the project (`check`) and collect files into the snapshot payload.
2. Select the runner for the host target (or `--target`).
3. Write `runner_bytes + payload + footer` to `dist/<name>[.exe]`, set the
   executable bit on Unix, then sign the completed file ([ADR 028](adr/0028-platform-signing.md)).
   For a macOS output the appended bytes are folded into the Mach-O
   `__LINKEDIT` segment and the runner's linker signature is removed before
   `codesign` runs, because macOS strict validation rejects bytes trailing
   outside the image. On a macOS host signing is ad-hoc (`codesign --sign -`)
   by default, or a Developer ID via `--macos-identity` /
   `KORVID_MACOS_SIGN_IDENTITY`; Windows
   signing is opt-in via `--windows-certificate` / `KORVID_WINDOWS_SIGN_CERTIFICATE`
   with the password only in `KORVID_WINDOWS_SIGN_PASSWORD`; Linux outputs are
   unsigned. Cross-target macOS/Windows builds stay unsigned unless explicit
   signing configuration is rejected as unsupported on the host. Notarization
   and app-bundle packaging are deferred.

Properties:

- **No toolchain on the user machine** — nothing is compiled or linked when
  building a stock app, so builds are fast and can cross-package any target
  whose runner was compiled into the CLI.
- **Cross-compilation is a build-time capability.** The payload is
  architecture-independent. `crates/cli/build.rs` compiles the host runner and
  any cross target whose Rust target and cross toolchain are available; a Linux
  app from a Windows CLI needs that target's runner compiled into the CLI build.
  Verified from Windows x86_64 to `x86_64-unknown-linux-gnu` with Zig
  `cc`/`c++` wrappers (`CC_<target>`, `CXX_<target>`,
  `CARGO_TARGET_<TARGET>_LINKER`), `RUST_FONTCONFIG_DLOPEN=1`, and a sysroot
  containing the Linux `libxcb`/`libxkbcommon`/`libxkbcommon-x11` libraries;
  macOS and Windows cross targets still need their own SDK/linker.
- **Fixed capabilities/features** — whatever the compiled runner offers. Custom
  host functions, different Cargo features, or a different GPUI build require a
  host plugin.
- **Size** — the runner carries GPUI's graphics stack and the Slag engine, so
  it is large (expect tens of MB). Embedding several target runners grows the
  CLI binary by roughly the sum of the runners; this is accepted for v1 in
  exchange for offline cross-packaging (ADR 0005).

## Host plugins

Host plugins are for projects that need custom Rust or custom crate
features/profiles. A host plugin still appends the JS/WASM/assets snapshot, so
regular iteration on JS does not recompile the host.

### Plugin discovery

A project carries Rust when its root holds a `Cargo.toml`:

- If it has a `[package]`, that package is the plugin crate.
- Otherwise it must be a `[workspace]`; the first `default-members` entry (else
  the first `members` entry) is the plugin crate and must be a project-relative
  path, not a glob.

The plugin crate must depend on `korvid`; that dependency (including a
workspace-inherited one, its features, and an absolute normalized `path`) is
mirrored into the generated host so the trait resolves to one crate identity.

### Generated host crate

The CLI generates a small standalone crate (`[workspace]`) under
`target/korvid/host/` (wiped by `korvid clean`) with:

- a `Cargo.toml` for package `korvid-host` with two binaries, `host` and
  `host-dev`, depending on `korvid` with the plugin crate's dependency line,
  and on the plugin crate itself (`<extern_name> = { package = "<package>", path = "<absolute path>" }`);
- a `src/main.rs` (packaged `host`) that starts the packaged runner with the
  plugin the macro exported:

```rust
fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(korvid::runner::run_packaged_with_plugin(demo_plugin::korvid_plugin()))
}
```

- a `src/dev.rs` (`host-dev`) that starts the disk-backed dev session:

```rust
fn main() -> std::process::ExitCode {
    std::process::ExitCode::from(korvid::runner::run_dev_with_plugin(demo_plugin::korvid_plugin()))
}
```

All generated files are rewritten only when their content changes, so Cargo's
fingerprints survive JS-only rebuilds. The crate's target dir is kept under
`target/korvid/plugin` so Cargo caches dependencies there without disturbing
the project root. `host` is the packaged app base; `host-dev` is used only by
plugin `run`/`dev`/`test` across the process boundary.

### User plugin contract

A plugin crate is an ordinary Rust library implementing `korvid::HostPlugin`
and annotated with `#[korvid::plugin]`, which exports the `korvid_plugin()`
symbol the generated host links:

```rust
// rust/src/lib.rs
use korvid::slag::JsValue;
use korvid::{HostBuilder, HostPlugin, HostResult};

#[korvid::plugin]
pub struct HostDemo;

impl HostPlugin for HostDemo {
    fn register(&self, host: &mut HostBuilder) -> HostResult {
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
}
```

The stock runner runs `NullPlugin`, which registers nothing.

`HostBuilder` is the settled extension surface:

- `register_fn(name, arity, callback)` installs a global function on
  `globalThis`. The callback receives Slag's `FunctionCall` and returns
  `Result<JsValue, JsError>`; `korvid` re-exports the engine crate as
  `korvid::slag` so a host crate does not pin a second copy.
- `register_module(specifier, |module| ...)` defines a built-in ES module
  importable as `specifier`; `module.export_fn(name, arity, callback)` adds an
  identifier-named export. A plugin project may import bare specifiers; an
  import whose module the plugin did not register fails at startup naming the
  specifier.
- `on_launch(|context| ...)` runs once with the Slag `Context` after the
  prelude is evaluated and before the app's entry module is compiled; it can
  install extra globals/module sources directly. The `fs` capability policy
  and `process.argv` still come from the snapshot manifest.
- `on_native_assets(|assets| ...)` runs once per realm with the bundle's
  admitted native assets (`NativeAssets`: `list`, `read`, `has`,
  `materialize`); adapters use it to locate packaged shared libraries and load
  them with `NativeLibrary` (ADR 027).

All registrations run on GPUI's UI thread. Invalid or duplicate names and
specifiers, and failing launch hooks, abort startup with a diagnostic naming
the registration.

The plugin crate's `Cargo.toml` owns the `korvid` dependency source and
features; the generated host mirrors it. In-repo development can point that
dependency at a path or git checkout (see `examples/host`).

A plugin can instead implement the `korvid-plugin` `Plugin` trait (see
[Dynamic plugin loading for dev](#dynamic-plugin-loading-for-dev---dynamic-plugin)):
`korvid` adapts it to `HostPlugin` with a blanket implementation,
`korvid_plugin::export_plugin!` also generates the `korvid_plugin()` constructor
for the static host, and the same implementation serves both the static host
and the optional dynamic cdylib. `PluginHost::on_native_assets(|assets| ...)`
exposes `PluginNativeAssets` (`list`, `read`, `materialize`) for adapter code.
The legacy `#[korvid::plugin]`/`HostPlugin` contract above remains supported
for static-only plugins.

### Building a plugin host

`korvid build` for a project with a host plugin:

1. Discover and validate the plugin crate (failures are reported before Cargo
   runs).
2. Generate `target/korvid/host/`; run
   `cargo build --manifest-path <host>/Cargo.toml --bin host --target <T>
   --target-dir <project>/target/korvid/plugin [--release] [--quiet]` and
   stream Cargo output through.
3. Validate and compile the snapshot payload; bare module imports are
   accepted.
4. Copy the produced binary to `dist/<name>[.exe]` (or `--out`) and append
   `payload + footer`. Never modify Cargo's target artifact.

If only project JS/assets changed, the host build is a near-instant Cargo no-op
and only the append runs. `--profile dev` keeps a debug build in the same
target dir. Cross-compilation is delegated to Cargo: the user supplies the
target toolchain and platform libraries; the CLI only passes `--target` and
looks in the right directory. `dev` in a plugin project builds `--bin host-dev`
with the dev profile and restarts it when either the snapshot files or the
plugin crate's sources change; stock projects host their dev session in the
CLI process instead (ADR 023).

### Dynamic plugin loading for dev (`--dynamic-plugin`)

Dynamic plugin loading is an opt-in dev-only prototype (ADR 024); packaged
builds and `korvid test` stay on the static generated hosts. A plugin writes
one implementation against the lightweight `korvid-plugin` crate (which does
not link GPUI or Slag); the same implementation serves both the linked static
host and the dev-only dynamic cdylib. Keep `korvid` as an optional dependency
so the CLI can mirror the host runtime pin and the dynamic wrapper can skip
compiling GPUI/Slag entirely:

```toml
# rust/Cargo.toml
[dependencies]
korvid = { path = "...", optional = true }
korvid-plugin = { path = "..." }
```

```rust
// rust/src/lib.rs
use korvid_plugin::{Plugin, PluginHost};

pub struct HostDemo;

impl Plugin for HostDemo {
    fn register(&self, host: &mut PluginHost) -> Result<(), String> {
        host.register_fn("host_platform", 0, |call| {
            Ok(call.value_string(std::env::consts::OS))
        })?;
        host.register_module("host_info", |module| {
            module.export_fn("host_pid", 0, |call| {
                Ok(call.value_number(f64::from(std::process::id())))
            })?;
            Ok(())
        })?;
        host.on_launch(|context| {
            let value = context.value_string("ready");
            context.set_global("host_note", value)
        })?;
        Ok(())
    }
}

korvid_plugin::export_plugin!(HostDemo, HostDemo);
```

`export_plugin!` generates both the `korvid_plugin()` constructor the static
host calls and the C-ABI `__korvid_plugin_register` entry the dynamic wrapper
exports. `korvid` implements `HostPlugin` for any `korvid_plugin::Plugin`, so
the static generated host (and `korvid::dev`/`run_tests`) adapt the same
implementation through the shared `plugin_bridge`. A static-only plugin can
still implement the legacy `korvid::HostPlugin`/`#[korvid::plugin]` contract;
do not implement both traits for the same type.

When `korvid` is optional, the generated static host mirrors it without
`optional = true` (the host itself calls `korvid`) and the plugin's optional
dependency is never compiled into the plugin crate. The dynamic wrapper
depends on the plugin crate with `default-features = false`, so the dynamic
build never compiles GPUI/Slag. When `korvid` is not optional, the dynamic
wrapper keeps default features (older plugin manifests still work; linker GC
removes unreferenced runtime code, though Cargo still compiles it). Dynamic
values are opaque host-owned `u64` words built and inspected through
`PluginCall`/`PluginContext` helpers (`value_string`, `value_number`,
`number_of`, `string_of`, ...), never Slag types across the boundary. Launch
hooks in the prototype can set globals; `net_transport` and direct Slag
context control are not part of the dynamic ABI.

`korvid dev --dynamic-plugin` / `korvid run --dynamic-plugin` generates a small
`cdylib` wrapper under `target/korvid/host-dylib/`, builds it into
`target/korvid/plugin/`, and copies the library to
`target/korvid/plugin-dylib/loaded/<stamp>/` before loading so a rebuild never
overwrites a mapped library. The loader (`crates/korvid/src/dynamic.rs`, behind
the CLI-only `korvid` `dynamic-plugin` feature) checks the library's exported
metadata (ABI version, target triple, `rustc -V` and `korvid-plugin` version)
before calling registration; a mismatch names expected versus actual and
never calls into the library. Old libraries stay mapped for the session.

Reload goes through the existing realm swap (`Shared::reload`): the CLI watcher
rebuilds the cdylib, updates the `DynamicPlugin` path and sends a reload; the
session creates a new host builder from the new library and keeps the old realm
if the load or fingerprint fails. A failed initial build/load, or a plugin
without the `korvid-plugin` dependency, falls back to the `host-dev` child
baseline with a diagnostic. `korvid test` remains on `host-dev`. Plugin crates
must not enable `korvid`'s `dynamic-plugin` feature (the CLI owns it; plugin
crates use `korvid-plugin` instead), and plugin discovery rejects that.

For power users who need to change the runner's own main, the realistic path is
to skip the CLI: depend on the `korvid` crate directly in their own binary and
use the library's runner/payload APIs. Host plugins are a convenience around
that, not the only way to embed the bindings.

## Commands

| Command | Purpose |
|---|---|
| `korvid init [--template counter\|typescript\|react] [dir]` | Scaffold a project: default counter fixture, the TypeScript counter template (`.ts` sources, `.test.ts` suite, tsconfig), or the React template (JSX sources, pinned npm React dependencies and `korvid.lock`, test and tsconfig), plus `korvid.toml`, `.gitignore`, `korvid.d.ts`, `tsconfig.json`. |
| `korvid check [--target <triple>]` | Validate manifest, entry, static imports and specifiers, JS/TS/JSON syntax, WebAssembly modules, asset globs, capabilities; report snapshot size, native asset count/size and active native packages. `--target` loads the project and selects native assets for that build target. TypeScript syntax is erased in process (ADR 025); optional type check when a `tsconfig.json` is present and `tsc` is available. |
| `korvid build` | Produce the single executable in `dist/<name>[.exe]`. Flags: `--target <triple>`, `--out <path>`, `--profile dev|release` (host plugins). `--target` also drives package checks and native asset selection for the snapshot; the summary reports native asset size when present. |
| `korvid run` | Run once from disk (alias for `dev --no-watch`), forwarding app arguments after `--`. Stock projects run in the CLI process; plugin projects use `host-dev` unless `--dynamic-plugin` is given. Flags: `--quiet`, `--dynamic-plugin`. |
| `korvid dev` | Run from disk and reload the JS realm in process on JS/asset changes; stock manifest changes reload the live CLI session, and plugin manifest/Rust changes restart `host-dev` (or reload a dynamic plugin library with `--dynamic-plugin`). Flags: `--no-watch`, `--quiet`, `--dynamic-plugin`. |
| `korvid test` | Run `*.test.js`, `*.test.mjs`, `*.test.ts`, `*.test.tsx` or `*.test.mts` modules headlessly on the real host and prelude (see Testing). Executes in process for stock projects and in `host-dev` for plugin projects. Flags: `--quiet`, `--filter <text>` (case-insensitive substring of the test name or module path). |
| `korvid import package.json` | Merge the root `package.json` dependency maps into `korvid.toml` with `toml_edit`, preserving comments and untouched sections. Existing equivalent entries are unchanged; different ranges conflict unless `--overwrite` is passed. Rejects non-registry specifiers and invalid ranges, writes only `korvid.toml` (never `korvid.lock`), and does not install. Flags: `--dry-run`, `--overwrite`. |
| `korvid install [--offline] [--target <triple>] [--all-targets]` | Resolve the `korvid.toml` dependency sections using `korvid.lock` when unchanged, fetch/verify/extract missing locked tarballs into the global store, and write `korvid.lock` deterministically (no rewrite when unchanged). `--offline` uses only cached registry metadata and the store. Target selection uses the lockfile's `os`/`cpu`/`libc` metadata: `--target` selects packages for a build target (host by default), `--all-targets` selects every platform branch; a required package rejecting the target is an error and skipped optional packages are warned. No lifecycle scripts run. Package imports are then resolved by `check`/`build`/`dev`/`run`/`test`. |
| `korvid completions [bash\|zsh\|powershell] [--print]` | Install shell completions by writing the script under `${XDG_DATA_HOME:-~/.local/share}/korvid/completions` (or `%LOCALAPPDATA%/korvid/completions` when `XDG_DATA_HOME` is unset on Windows) and adding an idempotent `# >>> korvid completions >>>` source block to `~/.bashrc`, `~/.zshrc` (`$ZDOTDIR/.zshrc` when set), or the PowerShell profile (`$XDG_CONFIG_HOME/powershell/Microsoft.PowerShell_profile.ps1`, or `Documents/PowerShell/Microsoft.PowerShell_profile.ps1` on Windows; `KORVID_POWERSHELL_PROFILE` overrides it). Without a shell argument the shell is detected from `$SHELL` (falling back to PowerShell on Windows when `SHELL` is unset; an unsupported `SHELL` is an error asking for an explicit shell). `--print` writes the completion script to stdout instead; `--shell <shell>` is accepted as an alternative to the positional shell. |
| `korvid lsp [--stdio]` | Run the read-only Language Server Protocol server over stdio for editors: incremental open-buffer sync through an in-memory overlay, structured diagnostics from the same manifest/project/import checks as `korvid check`, import-specifier and contract-backed API completion, hover, and go-to-definition for relative, alias, package and `"korvid"` modules (see [`docs/lsp.md`](lsp.md)). `--stdio` is accepted as an explicit spelling of the default transport. No installs, builds, network access or file writes. |
| `korvid doctor` | Show CLI version, compiled runner targets, available toolchain (for host plugins), and platform prerequisites. |
| `korvid clean` | Remove `target/korvid` caches (no extracted dev runners). |

Conventions:

- A project with a root `Cargo.toml` uses a host plugin; otherwise the
  embedded stock runner. There is no mode flag or manifest mode key.
- App arguments: `korvid run -- --flag value` passes everything after `--` to
  the app, exposed to JS as `process.argv` (plus the executable path, Node
  style) through the prelude's `process` bridge getters. Internal dev options
  live in environment variables so they never collide with app argv.
  For stock projects no environment variable is involved: the CLI calls
  `korvid::dev::run_app`/`run_tests` with the configuration in memory. Only a
  generated `host-dev` plugin host receives `KORVID_DISK_CONFIG` (and
  `KORVID_TEST` for `korvid test`, with the include globs adding the test
  modules) across the process boundary.
- Output is verbose by default in `build` (file count, sizes, host kind, target) and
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
- Mode policy: `dev`, `run` and `test` run in development mode
  (`process.env.NODE_ENV = "development"`, development CJS branches and
  `[dev.modules]`); `build` and `check` validate/compile in production mode
  (`"production"`, production branches and `[modules]`). Compiled snapshots
  carry the compiled program and run in production. `process.env.NODE_ENV` is
  fixed by the mode; arbitrary environment overrides and `NODE_ENV=test` are
  not supported.

### `dev` workflow

1. Load the project and run `check`. Stock projects call
   `korvid::dev::run_app` directly in the `korvid` process with the disk
   configuration in memory; host-plugin projects build and spawn the generated
   `host-dev` binary with `KORVID_DISK_CONFIG`, unless `--dynamic-plugin` is
   given and the plugin opts in to the dynamic ABI (then the CLI hosts the
   session in process with a dynamic factory). Nothing is packaged on an edit.
2. The runtime watches the included JS/assets with debounced filesystem
   notifications, hot-updates or reloads its Slag realm when they settle, and
   keeps the GPUI window by reusing window slots in open order. Data-only hook
   slots (`useState`, `useReducer`, `useRef`), keyed `Entity` values, input
   text/selection and focus survive the swap where paths, keys and element ids
   match. A failed reload keeps the previous realm live with its state.
3. For stock projects the CLI watches the manifest on a background thread and
   sends a new `DiskConfig` into the live GPUI session; the session reloads the
   realm and restarts its file watcher with the new include globs. For plugin
   projects the CLI watches the manifest, root `Cargo.toml` and plugin sources
   and restarts `host-dev` when those change. With `--dynamic-plugin` the
   watcher rebuilds the plugin cdylib, copies it to a fresh loaded path,
   updates the dynamic factory's path and sends a reload into the live
   session; a failed build or load keeps the old realm running.
4. Stdio stays attached to the terminal so `console.log` and JS errors appear
   with project-relative source paths.

Reload is a state-preserving realm swap (ADR 019): windows, data-only hook and
keyed-entity state, input text/selection and focus survive; derived values,
effects, unkeyed entities, closures and React reconciler state reset. A failed
reload prints its diagnostic and shows an in-window dev error overlay while the
old realm keeps running with its state; the next successful reload clears the
overlay. Arbitrary React hook state needs the separate Fast Refresh/module
hot-replacement track. `--inspect` can later expose Slag's inspector/CDP
endpoint for Chrome DevTools.

## `check` details

`check` is the build gate used by `build`; `run`/`dev` validate their
development-mode project with the same file checks. `check` loads the project
in production mode (`process.env.NODE_ENV = "production"`, production module
aliases) so it validates what `build` ships:

- manifest schema and paths;
- every `include` glob resolves, entry is present and is a JS module;
- parse every JS module as an ES module with Slag's parser and walk its static
  import requests; reject unresolved relative imports and bare specifiers
  other than `korvid`/`korvid/react`/`korvid/test` and the supported `node:`
  built-ins
  (unless the project carries a host plugin, which is the authority for its
  built-in modules); report `path:line:col` for syntax errors;
- parse JSON entries (Slag's `Json` kind validation) and validate `.wasm`
  binaries (Slag's wasm decoder/validator, so a bad wasm file is a build error
  rather than a runtime error);
- report total payload size and warn on files outside `src/`/`assets/` being
  included by broad globs;
- parse and validate discovered test modules and `tests/**` JS helpers with the
  same rules (relative imports may target project files or other test files;
  `"korvid/react"` and `"korvid/test"` are built-in specifiers like `"korvid"`,
  and the supported `node:` built-ins are accepted there too);
- compare the project's `korvid.d.ts` with the CLI's API version and warn if
  stale.

The CLI depends on the `slag` crate (parser + wasm validation) for this step,
and on `korvid` to host stock dev/run/test in process (ADR 023).

## Testing the tool

- **Payload/footer unit tests**: round-trip encode/decode, footer offsets,
  version rejection, checksum mismatch, deterministic output for identical
  inputs, malformed tables.
- **Manifest/glob tests**: default includes, path normalisation, duplicate or
  escaping paths, unknown keys/capabilities.
- **Example apps**: `examples/counter`, `examples/typescript` (in-process
  TypeScript erasure), `examples/input` (controlled text input and submit),
  `examples/list` (virtualized `uniformList`), `examples/kit` (Chart, Table,
  Tree and CodeEditor kit components), `examples/dock` (DockArea panels and
  `onLayout`), `examples/assets`,
  `examples/wiki` (host plugin with SQLite FTS5, Wikipedia ingestion,
  `@napi-rs/image` native resize to WebP, and endless-scroll results) and
  `examples/host` are built in CI with the stock
  runner on all supported
  targets and with the host plugin on the host. A headless
  smoke path is desirable: a runner `--check`/`--smoke` mode that loads the
  snapshot, evaluates the entry module and renders the first frame without
  presenting a window, so CI catches runtime wiring errors without a display. The engine-level half exists as `korvid::Headless`
  (launch, render, dispatch, click on the real host and prelude, no GPUI).
- **Bindings headless tests**: component/hook tests against the vnode layer
  need no GPUI window and can run anywhere (`korvid::Headless`).
- **App tests (`korvid test`)**: discover `*.test.js`, `*.test.mjs`,
  `*.test.ts`, `*.test.tsx` and `*.test.mts` modules (plus `tests/**` helper
  files) into a test bundle, validate them with the `check` rules, and run them
  from disk on the real host and prelude. Stock
  projects run headlessly in the CLI process; plugin projects run in the
  Cargo-built `host-dev` binary so tests see the host crate's globals and
  modules (ADR 023). The built-in `"korvid/test"` module exports `test(name, fn)`,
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
  together. A stock-runner app always uses the runner embedded in the CLI that
  built it, so runner/prelude/snapshot versions match by construction.
- The footer carries `format_version` and the JS API major/minor. A runner
  refuses an incompatible snapshot with an actionable message. Snapshots carry
  no lockfile today; the only external dependency is Cargo's lock for host
  plugins.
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

Web Storage is a separate capability ([ADR 020](adr/0020-capability-backed-storage.md)):

- `storage = false` (default) keeps `Storage`, `localStorage` and
  `sessionStorage` detectable but every method throws a capability error; no
  file is read or written;
- `storage = true` persists `localStorage` as `storage.json` under the
  platform app-data directory for the package name, with `sessionStorage` in
  memory for the run;
- `storage = "some/dir"` persists `localStorage` under that directory
  (relative to the executable, or the project root for disk runs).

Storage is app-scoped with no origin model. Development reloads preserve both
areas across the realm swap.

Network access is its own capability ([ADR 021](adr/0021-network-capability-and-fetch.md)):

- `net = false` (default) keeps `fetch` feature-detectable but every call
  rejects with a capability error; no transport or socket is created;
- `net = true` allows any `http://` or `https://` destination and any
  `node:net`/`node:tls` connect host;
- `net = "host"` or `net = ["host", "*.example.com"]` allows only matching
  hostnames, with wildcard subdomain matching and ports ignored. Redirects are
  followed up to 10 hops and each hop is checked against the allowlist. The same
  allowlist checks `node:net` outbound connects.
- `net_listen` optionally overrides listening (`node:net`/`node:http`/
  `node:https` server binds) with the same forms; when absent it inherits
  `net`, so existing configs keep working. `net = false` with
  `net_listen = "127.0.0.1"` allows local servers without outbound access, and
  `net_listen = false` blocks binds even when `net` allows outbound access. The
  listen allowlist checks the bind host the same way.

Child processes are gated by `[capabilities] process` (ADR 032):

- `process = false` (default) makes `child_process.spawn`/`execFile`/`exec`
  and `fork` throw a capability error before any process starts; `child.kill`
  is gated the same way;
- `process = true` allows spawning any executable;
- `process = "git"` or `process = ["git", "node"]` matches the basename of the
  resolved executable using the same `host`/`*.suffix` grammar as `net`;
- worker threads are not gated by `process` (they share the realm's
  privileges). `fork` launches the current Korvid executable (or
  `options.execPath`) with an internal entry handoff and loads the module from
  the same bundle; an allowlist therefore needs to include that executable's
  name. The fork child loads the project from `KORVID_DISK_CONFIG` in dev,
  stock and test runs, or from the snapshot appended to the executable in a
  packaged build; `options.execPath` runs that executable's own snapshot.
  IPC uses a mode-0600 Unix domain socket in the temp directory on Unix, and a
  named pipe on Windows (`\\.\pipe\korvid-ipc-<random>`), with a random token
  handshake (no transfer lists; `sendHandle` throws `ERR_INVALID_HANDLE_TYPE`;
  `SharedArrayBuffer` is rejected with `DataCloneError` over fork IPC; the
  structured-clone subset preserves shared references and cycles).
  `spawnSync`/`execFileSync`/`execSync` are available and block the calling
  realm's thread until the child exits (in the main UI realm that blocks the
  window/event loop; use them from tests, fork children or with care). Async
  `exec`/`execFile` honor `maxBuffer`, `timeout`, `killSignal`, `encoding` and
  an `AbortSignal` (a timeout, `maxBuffer` overflow or abort signals the
  child's process group on Unix, so a command the shell forked instead of
  exec'ing dies too, and reports `AbortError`).
  `process.kill(pid, signal)` is gated by the same capability and signals
  children tracked by the current realm (it does not signal arbitrary PIDs);
  on Unix named/numeric signals are forwarded to the child and a negative pid
  targets the child's process group (every child leads its own group), while
  Windows terminates the child's job object (its whole process tree);
  `process.exit`/`process.exitCode` record the exit status used by fork
  children and worker realms (the main realm quits after the current turn).
  `process.on('exit')` listeners run once with the exit code when a realm
  finishes, `process.stdout`/`stderr` are minimal writable streams over the
  host console (following the child's stdio pipe/inherit/ignore), and
  `process.stdin` is a minimal readable stream over shared stdin (`data`/`end`
  events, `setEncoding`, `resume`/`pause`, `pipe`). `process.chdir(directory)`
  changes the host working directory for the whole process (all realms) and is
  gated by the fs capability: with `fs = false` it throws `EPERM`, and a rooted
  fs refuses targets outside its root with `EACCES`. On Unix
  `process.on('SIGINT')`/`SIGTERM`/`SIGHUP`/`SIGQUIT`/`SIGUSR1`/`SIGUSR2`/
  `SIGWINCH`/`SIGCONT`/`SIGCHLD`/`SIGALRM` listeners receive OS signals sent
  to the process (a signal without any listener keeps its default action; a
  realm with a signal listener stays alive); other names, and all names on
  Windows, remain ordinary process events.
  On realm teardown non-detached children receive `SIGTERM` for their whole
  process group first, then `SIGKILL` after a short grace period on Unix
  (Windows terminates the child's job object, so its descendants die too);
  terminal termination signals received by the
  parent (`SIGHUP`/`SIGINT`/`SIGQUIT`/`SIGTERM`) are forwarded to those groups
  so descendants are torn down too.
  Spawned processes are ordinary OS processes under the user's account, so the
  allowlist is a guardrail, not a sandbox.

`fetch` is buffered (no streaming; request and response bodies are capped at
64 MiB), has no cookie jar, origin/CORS or proxy model, requires absolute
`http`/`https` URLs and follows redirects up to 10 hops with every hop checked.
The default transport is a blocking `ureq` client on a background worker (built
only when `net` is enabled); tests and host plugins can inject a transport
through `HostBuilder`. GPUI's HTTP client is not used for remote images in v1.
Adding capabilities should grow this table rather than silently enabling
globals.

## Targets and release

Proposed workspace:

```text
crates/
  korvid/         # bindings library, JS prelude, runner runtime, HostPlugin/HostBuilder
  glob/           # include-glob patterns shared by the CLI and runtime disk source
  contract/       # Rust-owned JS API schema generating types/korvid.d.ts
  macros/         # `#[korvid::plugin]` proc macro exporting `korvid_plugin()`
  runner/         # thin packaged binary `korvid::runner::run_packaged_with_plugin(NullPlugin)`
  cli/            # `korvid` binary; build.rs compiles and embeds runner bytes; hosts stock dev in process
types/korvid.d.ts
examples/counter/
```

Release pipeline:

1. Build the CLI normally; its `build.rs` compiles the host runner into
   `target/korvid/runner-build` and embeds it, and compiles any cross target
   whose toolchain is configured on the build host. Release CI installs the
   cross toolchains so the CLI release embeds the desktop matrix (ADR 023).
2. The CLI release archives include the binary (with compiled runners
   embedded) and the d.ts.
3. A feature-free CLI build without embedded runners is still useful for host
   plugins and `check` if needed; stock dev/run/test work from source regardless
   because they run in process.

Target matrix ([ADR 0005](adr/0005-basic-runner-matrix.md)):

- Windows x86_64 (`x86_64-pc-windows-msvc`) — primary, stock + plugin.
- Linux x86_64 (`x86_64-unknown-linux-gnu`) — stock + plugin; CI runner built on
  Linux. "Single executable" means all app code/assets are bundled; it still
  links/ships against the platform graphics stack (X11/Wayland, Vulkan/GL,
  fontconfig), as any GPUI binary does.
- macOS arm64/x86_64 — stock + plugin; the stock runner is embedded. Builds
  on a macOS host are ad-hoc signed by default and can use a Developer ID via
  `--macos-identity`/`KORVID_MACOS_SIGN_IDENTITY` ([ADR 028](adr/0028-platform-signing.md)).
  Notarization and app-bundle packaging remain follow-up work.
- Other targets — only if a runner is built and embedded; host plugins support
  whatever GPUI/Cargo can cross-compile with the user's toolchain.

## Open questions

The `basic`/`full` mode, dev payload override and plugin-host distribution
questions were resolved by ADRs 015–017; remaining:

1. **`fs` defaults and capability surface**: full fs access by default (as
   proposed) versus opt-in per project; storage (ADR 020) and network access
   (ADR 021) are implemented as additional capabilities, and the remaining
   capability questions are dialogs and clipboard surface design.
2. **TypeScript React template**: `korvid init --template typescript` covers
   the typed counter app (ADR 025); decide whether to add a `.tsx` React
   template variant as well.
3. **Runner variants**: beyond the default embedded runner, are lighter
   variants (JIT off) or per-app feature selection worth prebuilding?
4. **Notarization/app bundles**: platform signing itself is implemented in
   [ADR 028](adr/0028-platform-signing.md); notarization, macOS app-bundle
   layout and re-signing embedded npm binaries remain open.
5. **Test runner conveniences**: `korvid test --filter <text>` selects tests
   by test name or module path; watch mode, timeouts for async tests and
   snapshot testing remain open, to decide based on real app tests.
