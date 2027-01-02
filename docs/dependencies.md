# npm dependencies and package.json import: design proposal

- Status: Accepted by [ADR 026](adr/0026-npm-dependencies.md)
- Date: 2026-12-29
- Related: [ADR 006](adr/0006-js-module-resolution.md),
  [ADR 007](adr/0007-snapshot-format-v1.md),
  [ADR 016](adr/0016-disk-execution-and-live-reload.md),
  [ADR 017](adr/0017-compiled-slag-snapshots.md),
  [ADR 025](adr/0025-in-process-typescript-erasure.md),
  [ADR 026](adr/0026-npm-dependencies.md);
  [ADR 027](adr/0027-native-npm-packages.md), `docs/cli.md`,
  `docs/react.md`, `docs/bindings.md`

## Implementation status

Implemented so far: the `korvid.toml` dependency sections (`[dependencies]`,
`[dev.dependencies]`, `[npm]`), `korvid import package.json`, `korvid install`
with `korvid.lock` and the global dependency store, package `exports`/entry
resolution, the resolved import table, the reachable package-file graph, the
read-only pnpm store importer (`v10` layout), and CLI `check`/`compile`/`build`
plus disk `dev`/`run`/`test` wiring. The package graph classifies CommonJS
package files by Node rules, resolves `require()` and literal `import()` edges
through `ExportKind::Require`/`ExportKind::Import`, and records their
resolved-import mappings. CommonJS analysis is parameterized by the selected
`process.env.NODE_ENV` mode (`development` for `dev`/`run`/`test`, `production`
for `build`/`check`): statically dead `if`/conditional branches comparing it
against strings, `undefined` or `typeof` are excluded from the import graph and
`require` rewriting while remaining verbatim in the emitted wrapper body, so
development and production branches (including `react-refresh`'s throwing
production runtime) are selected at load/build time. Korvid also installs
`process.env.NODE_ENV` into the runtime context before module evaluation and
preserves the mode in disk configs and `Bundle`; compiled snapshots use
production. The static CommonJS layer is implemented in both the CLI module
loader (`check`/`compile`) and runtime disk loading (`dev`/`run`/`test`):
literal `require("...")` becomes default ESM imports, the `module`/`exports`
wrapper becomes the default export, and unsupported `require` patterns fail at
project load/`check` with package-file locations. The phase 3 React-from-npm
acceptance target is covered by a network-free conformance test using
checked-in `react@19.3.1`, `react-reconciler@0.34.0`, `react-refresh@0.17.0`
and `scheduler@0.28.0` tarballs. The React template declares these packages in
`[dependencies]` with a pinned `korvid.lock`, has no vendor files (run
`korvid install` once), and wires Fast Refresh through
`[dev.modules] "korvid-refresh" = "src/refresh.js"` while
`[modules] "korvid-refresh" = "src/refresh.prod.js"` keeps production builds
from loading the throwing runtime; `examples/react` uses the same npm
dependency setup, pinned `korvid.lock` and dev-only refresh alias, with no
`src/vendor` files. Checked-in tarballs under `crates/cli/fixtures/react-npm/`
remain only for the offline conformance tests. Named CJS export synthesis,
`require` of an ESM module without a default export, arbitrary environment
maps/overrides (and `NODE_ENV=test`; `process.env.NODE_ENV` stays fixed by the
mode) and broader Node builtin/CJS breadth remain open.

Target-aware platform selection (`docs/native-packages.md`, ADR 027) is also
implemented for the package plane: `korvid.lock` records each package's
`os`/`cpu`/`libc` metadata and stays platform-complete, resolution errors on a
required package that rejects the target while locking and warning on optional
ones, and `korvid install --target <triple>`/`--all-targets` select packages
from the lock. Phase 2 adds `[native.packages]` manifest opt-ins, `builtin:` and
`module:` adapter resolution (first built-in adapter: `builtin:utf8-validate`),
native asset selection with binary-header target validation and digests,
`DiskConfig`/snapshot payload v2 native-asset descriptors, and named `.node`
require errors. Lifecycle scripts still never run and native assets are not
loaded at runtime yet; the N-API bridge is a later phase.

## Summary

Korvid originally rejected every bare import except built-ins (`korvid`,
`korvid/*`, `node:*`) and manifest `[modules]` aliases (ADR 006). Third-party
code was vendored or pre-bundled into `src/`, and the React template and
`examples/react` committed `react`/`react-reconciler` vendor bundles. That
worked, but made ordinary npm packages a manual copy-and-bundle step; both now
use npm dependencies and a pinned `korvid.lock` instead.

This proposal adds a **first-class dependency installer and package resolver**:

- **`korvid.toml` declares dependencies** in `[dependencies]` and
  `[dev.dependencies]`; Korvid owns a committed `korvid.lock` for exact
  resolved versions, integrities and the dependency graph. A root
  `package.json` is never read implicitly, but `korvid import package.json`
  can merge its dependency maps into `korvid.toml` once.
- Resolution, registry access and installation are in-process Rust in a new
  `crates/deps` crate (CLI side). No Node, npm, pnpm or package-manager process
  runs on the user's machine.
- Packages live in a **Cargo-like global cache** with content-addressed
  tarballs and immutable extracted package trees, keyed by registry integrity.
  Projects do not need a `node_modules` directory for Korvid to build, run,
  dev or test.
- An optional, read-only **pnpm store importer** can copy already-present
  package files out of an existing pnpm store into Korvid's own cache. The pnpm
  store is never the primary store and is never written to.
- The resolver precomputes package imports into a **resolved import table**
  (root and per-package-instance), which is fed to disk execution and the
  compiled-build resolver. Snapshot paths use a pnpm-like virtual layout so
  two versions of a package can coexist without symlinks or `node_modules`.
- **ESM packages and a static CommonJS layer are implemented; the
  React-from-npm acceptance target is covered by a network-free conformance
  test.** The package graph accepts CommonJS package files and `require()`
  edges, and `check`/`build` and `dev`/`run`/`test` transform CJS package/app
  modules identically. `react@19.3.1`, `react-reconciler@0.34.0` and
  `scheduler@0.28.0` build from checked-in npm tarballs and run the React
  example suite; the template also depends on `react-refresh@0.17.0` from npm
  and wires Fast Refresh through the `korvid-refresh` alias
  (`src/refresh.js` in `[dev.modules]`, `src/refresh.prod.js` in `[modules]`).
  CommonJS analysis and module transforms use the mode selected by the
  command: `dev`/`run`/`test` are development (`process.env.NODE_ENV =
  "development"`, `[dev.modules]`), `build`/`check` are production
  (`"production"`, `[modules]`), and compiled snapshots run in production.
  Statically dead branches, including react-refresh's throwing production
  runtime in production graphs, are pruned as appropriate; production builds
  alias away the refresh runtime so it is never evaluated even when its
  production branch file is compiled/checked. The static layer does not
  evaluate dynamic requires or synthesize named exports from CJS; `require` of
  an ESM module without a default export, arbitrary environment overrides
  (`process.env.NODE_ENV` is fixed by mode, with no `NODE_ENV=test`), broader
  Node builtin/CJS breadth remain open. The React template and `examples/react`
  use npm dependencies with pinned `korvid.lock` files and no vendor files
  (`korvid install` is the one network step), wiring Fast Refresh through the
  dev-only `korvid-refresh` alias; the checked-in tarballs remain only for the
  offline conformance tests. The vendor/bundle workflow remains an available
  escape hatch.
- **Proxy/cookie package acceptance (implemented).** Checked-in tarballs under
  `crates/cli/fixtures/proxy-npm/` (`http-proxy-agent@7.0.2`,
  `https-proxy-agent@7.0.6`, `tough-cookie@6.1.1` and their dependencies) back
  a network-free conformance test that runs both agents against in-process
  proxy and origin servers: an HTTP request through an absolute-URI proxy with
  a `tough-cookie` jar storing the response's cookie, and an HTTPS request
  tunneled through a proxy `CONNECT` (with the origin TLS handshake verified
  against the fixture CA). Supporting them required: archive extraction
  accepting `.` path components and byte-identical repeated entries (as
  `agent-base@7.1.4` ships), compiling `module`-field targets and their
  relative subtree as ESM even when the package has no `"type": "module"`
  (`tldts`), and compiling a `try { require("optional") } catch {}` probe of a
  missing module to a catchable runtime `MODULE_NOT_FOUND` throw instead of a
  build error (`debug`'s optional `supports-color`). The packages expose their
  names through the ADR 031 wrapper pattern (`src/adapters/*.js`).
- **WASM language package acceptance (implemented).** Checked-in tarballs
  under `crates/cli/fixtures/wasm-npm/` (`vscode-oniguruma@1.7.0`,
  `vscode-textmate@9.4.1`, `@vscode/tree-sitter-wasm@0.3.1`) back a
  network-free conformance test that loads each package's `.wasm` through a
  package subpath import (`import wasm from
  "vscode-oniguruma/release/onig.wasm"`, a `FileKind::Bytes` module), runs
  `loadWASM({ data })` and `OnigScanner`, tokenizes a small JSON grammar with
  TextMate's `Registry`, and parses/queries JavaScript and TypeScript with
  Tree-sitter (`Parser.init({ wasmBinary })`, `Language.load`, `Query`). The
  same test asserts the compiled snapshot keeps the wasm files as `Bytes`
  modules and launches headlessly with the entry module validating them. The
  only project code is the ADR 031 default-import wrapper per package. It
  also pinned a Slag fix (`4c410233`): a `WebAssembly.Memory` descriptor's
  declared `maximum` is judged by the wasm32 JS-API bound (2^16 pages), not
  the host ArrayBuffer limit, so emscripten's 2 GiB ceiling is accepted.

## Current model

Relevant existing constraints:

- **Module model (ADR 006):** ESM only, snapshot-relative paths, bare imports
  are errors except built-ins and `[modules]`/`[dev.modules]` aliases. No
  `node_modules`, `exports`, conditional resolution or native addons.
- **Runtime resolver (`crates/korvid/src/paths.rs`, `host.rs`):** resolves
  built-ins, aliases and relative specifiers against the bundle's file set.
  `ModuleResolver` is a `HostHooks` implementation driven by the bundle.
- **Disk execution (ADR 016):** the CLI sends `KORVID_DISK_CONFIG` (root,
  includes, aliases, capabilities) and the runtime reads matching files from
  disk into a `Bundle`. The watcher reloads on project file changes.
- **Compiled build (ADR 017):** `crates/cli/src/compile.rs` compiles the JS
  module graph into a Slag realm snapshot; only modules loaded during build
  become snapshot records. `CompileResolver` resolves imports while compiling.
- **TypeScript and JSX (ADR 025):** `.ts`/`.tsx` are erased in process with
  OXC before parsing; `.jsx`/`.tsx` use Slag's classic React JSX factory.
- **Node built-ins:** a small set of `node:*` shims (`assert`, `buffer`,
  `crypto`, `events`, `fs`, `fs/promises`, `http`, `https`, `net`, `path`,
  `process`, `querystring`, `stream`, `tls`, `url`, `util`, `zlib`) is bundled
  with the runtime; bare `path`/`fs` are not accepted.
- **React template and example:** `react`/`react-reconciler`/`react-refresh`/
  `scheduler` declared in `[dependencies]` with matching `korvid.lock` files and
  no vendor files; `[modules]` and `[dev.modules]` map the `korvid-refresh`
  alias to the production (`export default null`) and development
  (`react-refresh/runtime`) shims. Neither ships `src/vendor/*.js` modules; the
  checked-in fixture tarballs exist only for offline conformance tests.

## Goals

- A project can declare normal npm ranges (`[dependencies]` /
  `[dev.dependencies]`) and import packages by name without a build/bundler
  step. Existing `package.json` dependencies can be imported explicitly. 
- Reproducible and offline-capable once installed: `korvid.lock` plus the
  global cache determines every file and byte; `check`/`build`/`dev`/`test`
  never hit the network implicitly.
- In-process, cross-platform, no Node. Existing `ureq` blocking HTTP client is
  reused for the CLI; no tokio runtime is required.
- Package files end up inside the single-executable build (compiled snapshot
  for JS, file table for assets/JSON/WASM), with project-relative/package
  paths preserved in stack traces.
- Development and compiled execution resolve imports identically (the
  ADR 016/017 parity rule).
- No package lifecycle scripts run during install. No native `.node` addons.
- An already-installed pnpm store can be reused opportunistically without
  depending on pnpm's internal format as a long-term contract.

## Non-goals (initial phases)

- Running `npm`/`pnpm`/`node`, reading `.npmrc` auth, private registries, or
  publishing packages. (Private registry support can be added later behind
  explicit config.)
- Treating a root `package.json` as the app manifest or reading it implicitly;
  it is only an explicit one-way import source.
- Node's full package surface: native addons, `require()` emulation for
  arbitrary dynamic code, `exports` edge cases that rely on the Node runtime
  condition graph, package self-referencing beyond normal `exports`.
- A general-purpose bundler or tree-shaking; the ESM module model stays.
- Workspace/monorepo package linking (`workspaces` in dependency packages) in
  the first phase; local workspace packages can be added later.
- Type checking packages or shipping `.d.ts` files into the runtime snapshot.
  `tsc`/editor integration can use a later optional `node_modules`
  materialization helper.

## Proposed architecture

```mermaid
flowchart TD
    KT["korvid.toml\n[dependencies] / [dev.dependencies]"] --> R["crates/deps resolver"]
    PJ["root package.json\n(optional import source)"] -.-> IMP["korvid import package.json"] -.-> KT
    KL["korvid.lock"] --> R
    META["registry metadata cache"] --> R
    STORE["Korvid global store\n(tarballs + extracted packages)"] --> R
    PNPM["existing pnpm store\n(optional read-only import)"] -.-> STORE
    R --> PLAN["install plan + resolved import table"]
    PLAN --> CACHE["populate cache"]
    CACHE --> PROJ["Project files +\nvirtual package files"]
    PROJ --> CHECK["korvid check / build"]
    PROJ --> DISK["KORVID_DISK_CONFIG\n(evaluation, test)"]
    CHECK --> SNAP["Slag compiled snapshot\n+ asset file table"]
    DISK --> RUN["GPUI dev/run/test"]
```

The split of responsibilities:

| Layer | Responsibility |
|---|---|
| `crates/deps` (CLI) | Read dependency sections from `korvid.toml`, resolve versions and package entries (reading dependency packages' own `package.json`s), verify registry tarballs, manage the global cache, optionally import from a pnpm store, emit the lockfile and resolved import table. |
| `crates/cli` | `korvid import package.json`, `korvid install`, project loading (merge package files), `check`/`build` validation, `DiskConfig` extension, watcher restarting on package inputs. |
| `crates/korvid` | Accept a precomputed resolution table in `Bundle`/`DiskConfig` and consult it from `ModuleResolver`; no registry, semver or package manifest logic in the runner. |
| Slag engine | Unchanged: receives module sources keyed by canonical paths and asks `HostHooks` for resolved specifiers. |

`crates/deps` has a dependency-light core (lockfile/resolution table types plus
export resolution) and an install portion. `korvid` depends only on the core
types needed by `DiskConfig`/`Bundle`; the CLI depends on the full crate.
Registry/store code must not leak into the runner binary.

## `korvid.toml` dependency surface

### Dependencies in `korvid.toml`

`korvid.toml` is the only manifest and the only source of truth for app
dependencies. App configuration (`entry`, include globs, capabilities,
`[modules]` aliases) and dependency lists live together:

```toml
[package]
name = "my-app"
entry = "src/main.js"

[dependencies]
zustand = "^5.0.0"
sharp = { version = "^0.33", optional = true }

[dev.dependencies]
# test-only dependencies

[npm]
registry = "https://registry.npmjs.org/"
conditions = ["browser"]
pnpm_store = "auto"
```

- `[dependencies]`: runtime dependencies for `check`/`build`/`dev`/`run`/`test`.
  A value is an npm range/tag string, or an inline table with `version` and
  `optional = true`.
- `[dev.dependencies]`: available for `korvid test` and test/check helper
  modules, but **not** for the app's `check`/`build` module graph. Importing a
  dev-only package from app code is a named error suggesting a move to
  `[dependencies]`. (This prevents accidentally depending on test tooling at
  runtime.)
- Optional entries (`optional = true`) are resolved best-effort. Packages that
  fail to fetch or declare an unsupported platform/native addon are skipped
  with a warning; importing a skipped package is an error. `os`/`cpu` matching
  follows npm's conservative rule (only reject when explicit and incompatible
  with the host; the packaged app still targets the host's target in phase 1).
- Dependency names follow npm's naming rules (including `@scope/name`). Each
  entry accepts only a range/tag string or `{ version = "...", optional = true }`;
  other keys are manifest errors. Range syntax is validated when the manifest
  is loaded at `install`; duplicates between `[dependencies]` and
  `[dev.dependencies]` are errors.
- Dependency packages' own `package.json` files are still parsed normally for
  `exports`, `main`, `type`, their `dependencies`/`peerDependencies`/
  `optionalDependencies`, and metadata. Only the **root project** manifest is
  Korvid-owned; a dependency package must always be described by its own
  `package.json`.
- App source is always ESM per ADR 006 and the entry remains `korvid.toml`'s
  `entry`; a root `package.json`'s `type`/`main`/`exports` does not change app
  module behavior.

### Resolution policy: `[npm]`

An optional `[npm]` section holds policy, not dependency lists:

```toml
[npm]
# Registry base URL. Default: "https://registry.npmjs.org/".
registry = "https://registry.npmjs.org/"

# Extra conditions inserted after "korvid" and "import" (before "default").
# Default: [] — "browser" and "node" are opt-in because Korvid has neither a
# DOM nor full Node; applications can choose a condition for packages that
# need one.
conditions = ["browser"]

# Optional pnpm store reuse: "off" (default), "auto", or an explicit path.
pnpm_store = "auto"

# Escape hatch for packages with runtime-generated module names or assets
# that the reachable-file walk cannot discover statically.
include_whole = ["some-package"]
```

The manifest stays strict: unknown `[npm]` keys are errors. `[npm]` without any
`[dependencies]`/`[dev.dependencies]` entry is rejected with guidance (no
dependencies to resolve). Without dependency sections the existing ADR 006
behavior is unchanged.

### Importing from a root `package.json`

A root `package.json` is optional input for one explicit command, never the
app manifest and never read implicitly by `check`/`build`/`dev`/`run`/`test`:

```sh
korvid import package.json [--dry-run] [--overwrite]
```

- Reads the root `package.json` dependency maps and merges them into
  `korvid.toml` using `toml_edit` (a new direct workspace dependency; `toml`
  stays for reading), preserving comments and formatting:
  - `dependencies` → `[dependencies]` range strings.
  - `devDependencies` → `[dev.dependencies]` range strings.
  - `optionalDependencies` → `[dependencies]` entries with
    `{ version = "...", optional = true }`. Following npm, an entry present in
    both `dependencies` and `optionalDependencies` becomes optional with the
    `optionalDependencies` range.
- Existing `korvid.toml` entries are preserved. A same-name entry with a
  different range is a conflict: the command fails unless `--overwrite` is
  passed; identical entries are no-ops. `--dry-run` prints the merge result
  without writing.
- Rejects dependency values that are not registry ranges/tags (`file:`,
  `link:`, `workspace:`, `git+...`, URL tarballs, `npm:` aliases) with a named
  diagnostic; those are out of scope until explicitly designed.
- Ignores non-dependency fields (`name`, `version`, `scripts`, `bin`,
  `exports`, `workspaces`, `peerDependencies`, `overrides`, ...); the summary
  may list ignored fields so users know only dependencies were imported.
- Writes only `korvid.toml`; it does not install or touch `korvid.lock`. After
  importing, run `korvid install`.
- The import is one-way and explicit. Later edits to `package.json` do not
  change the project until the user re-runs the import. Dependency packages
  still bring their own `package.json` files, which the resolver always reads.

### Lockfile

`korvid.lock` is committed and written only by `korvid install`. It is a
versioned JSON document (serde_json is already a workspace dependency; a
custom TOML decoder is unnecessary):

```json
{
  "lockfileVersion": 1,
  "root": {
    "dependencies": { "zustand": "^5.0.0" },
    "devDependencies": {}
  },
  "packages": {
    "zustand@5.0.0": {
      "name": "zustand",
      "version": "5.0.0",
      "resolved": "https://registry.npmjs.org/zustand/-/zustand-5.0.0.tgz",
      "integrity": "sha512-...",
      "dependencies": { "use-sync-external-store": "1.2.0" },
      "dev": false,
      "optional": false
    },
    "use-sync-external-store@1.2.0": {
      "name": "use-sync-external-store",
      "version": "1.2.0",
      "resolved": "https://registry.npmjs.org/use-sync-external-store/-/use-sync-external-store-1.2.0.tgz",
      "integrity": "sha512-...",
      "dependencies": {},
      "dev": false,
      "optional": false
    }
  }
}
```

Rules:

- Package instance keys are `name@version`, with a deterministic peer suffix
  when peer resolution creates distinct variants for the same version (the
  same key is used in the virtual store path). The lockfile records exact
  versions and integrities; the resolver doesn't re-resolve ranges when the
  lock is in sync with the dependency sections in `korvid.toml`.
- `korvid.lock` includes the resolved dependency graph and flags (`dev`,
  `optional`); it does not need a file manifest because the tarball SRI
  identifies the package contents (the pnpm importer has its own verification
  note below).
- If `[dependencies]`, `[dev.dependencies]` or `[npm]` in `korvid.toml` and
  `korvid.lock` disagree (added/removed/changed ranges, conditions or
  registry), `check`/`build`/`dev`/`test` fail with "`korvid.toml` dependency
  inputs changed; run `korvid install`". `korvid install` rewrites the lock
  deterministically.
- If a lockfile is absent but dependency entries exist, the same error asks
  for `korvid install`. A manifest with no dependency entries needs no
  lockfile.

## Resolution and package graph

### Version selection and registry metadata

The installer fetches packument metadata from the configured registry using
the abbreviated registry format (`Accept:
application/vnd.npm.install-v1+json`) and selects the highest version
satisfying each range with npm-compatible semver semantics (`^`, `~`, `||`,
hyphen ranges, x-ranges, prerelease rules, dist-tags where used). Resolution is
a deterministic breadth-first walk from the root dependencies (including
transitive dependencies, peers and optional entries), with the lockfile acting
as a pin when unchanged.

Candidate implementation building blocks (to be verified for MSRV, feature
weight and `cargo deny` before adoption):

- `deno_semver` (MIT, 0.10.x) for npm range parsing and matching — the same
  semantics Deno uses for npm/JSR specifiers. `node-semver` / `nodejs-semver`
  are fallbacks; a small in-crate npm semver module is the last resort.
- `deno_npm` / `deno_npm_cache` (MIT) are the reference implementation for
  Deno's resolver and cache, but they are async/tokio-oriented and tied to
  Deno types. This proposal keeps transport on Korvid's existing blocking
  `ureq` client and uses `deno_semver` plus a small graph resolver; if a
  direct `deno_npm` integration proves lighter than expected, that can replace
  the registry/resolution portion without changing the public design.
- Registry metadata is cached under the global cache with `ETag`/`Last-Modified`
  and an expiry policy; `--offline` only reads the metadata cache and store.

### Package entry resolution

Package resolution follows an npm-compatible subset, evaluated once by
`crates/deps` and stored in the resolved import table:

1. Built-ins (`korvid`, `korvid/*`, supported `node:*`) resolve first and are
   never sourced from packages.
2. Explicit `[modules]`/`[dev.modules]` aliases override package resolution for
   the app root, preserving the existing escape hatch.
3. A bare specifier in the app root resolves to a declared dependency (or
   optional/dev dependency depending on the mode). A bare specifier inside a
   package resolves through that package's dependency instances (declared +
   ancestor/graph resolution), never by searching a host `node_modules`.
4. A package's subpath resolves through its `exports` map when present:
   subpath keys, `*` patterns, condition objects, array fallbacks and `null`
   exclusions are supported. Conditions are `korvid`, `import`, configured
   `[npm].conditions`, then `default`. `"types"` is not a runtime condition.
   The active module condition follows the referrer: app and package ESM
   imports and literal `import()` use `import`, while CommonJS `require()`
   edges use `require` (with `main`/`module` fallback per mode). Targets
   selected by the `import` condition (and `.mjs` targets) compile as ESM even
   when the package has no `"type": "module"`, and their relative `.js`/`.jsx`
   imports inherit ESM; `require`-condition and plain string targets stay under
   the package `type` rule.
5. Without `exports`, fall back to `main` (and `module` as an opt-in bundler
   convention before `main` if needed), then `index.js`; extensionless and
   directory-index resolution follow npm rules for package files.
6. `imports` (`#internal`), `browser` field maps and package self-referencing
   are follow-ups; they must fail with a clear "unsupported package field"
   error rather than silently selecting the wrong file.
7. Bare Node builtin names (`path`, `fs`, `url`, `util`, `events`, `buffer`,
   `assert`, `process`) inside packages map to the existing `node:` shims.
   Unsupported builtins fail with a message naming the package and the
   missing builtin.

The app root is deliberately not treated as a generic Node package: app
source imports must still use relative paths, `korvid`, aliases or declared
dependencies. This keeps the app's include/graph model explicit.

### Virtual store paths

Package files enter the snapshot under a deterministic virtual-store prefix so
multiple versions and peer variants can coexist without symlinks or a real
`node_modules` tree:

```text
node_modules/.korvid/<package-key>/node_modules/<name>/<package-relative-path>
```

For example, `react@19.3.1` lives at
`node_modules/.korvid/react@19.3.1/node_modules/react/index.js`; a peer-suffixed
instance adds the suffix to the package key. Relative imports inside a package
resolve against this prefix, and cannot escape the package's virtual root
(this matches the existing "no escaping the project root" rule and avoids
accidental host filesystem reads).

The package key is also the runtime package-instance identity. `package.json`
of each reached package is included when needed (for example a package
importing its own `./package.json` with a JSON import attribute).

### Resolved import table

The runtime and compile resolver receive a JSON-serializable
`ResolvedImports` value (inside `Bundle`/`DiskConfig` or produced by the CLI
compile resolver):

```json
{
  "root": {
    "zustand": "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/esm/index.mjs"
  },
  "packages": [
    {
      "prefix": "node_modules/.korvid/zustand@5.0.0/node_modules/zustand/",
      "imports": {
        "use-sync-external-store/shim": "node_modules/.korvid/use-sync-external-store@1.2.0/node_modules/use-sync-external-store/shim/index.js"
      }
    }
  ]
}
```

- Bare imports use the exact-specifier map for the root or the longest matching
  package `prefix` for the importer's path.
- Relative imports use the normal path resolver against the bundle file set
  inside the same package prefix (extended with npm's extension/index
  fallbacks for package files).
- Unknown bare specifiers from packages are errors naming the package and
  specifier; no implicit network or host lookup occurs at runtime.
- The table is evaluated during `check`/`install`, so it is identical for
  disk execution and compiled builds. Compiled builds resolve imports while
  `compile.rs` runs and restore the resulting module names; runtime disk
  execution uses the same table in `ModuleResolver`.
- Precedence at resolution time is: built-ins, manifest aliases, resolved
  package table, then host-plugin modules / host modules. A bare specifier
  that resolves to a package is never silently reinterpreted as a host module;
  unresolved bare specifiers in a plugin project keep the existing host-module
  fallback.

### Which package files enter a build

`korvid install` caches whole packages, but a build should not ship every file
of every dependency. The default is a **reachable-file graph**:

- Start from the app's JS modules and tests (tests only in test mode), collect
  static `import`/`export ... from` specifiers and string-literal `import()`
  specifiers (using the existing OXC parser infrastructure in `crates/ts`).
- Resolve through `exports`/package entry rules and repeat for each package
  module. Include JSON/WASM and other non-JS imported files with the same
  extension rules as project files; skip `.d.ts` and type-only files.
- A non-literal dynamic `import(expr)` inside a package is detected. The
  package's remaining JS/JSON/WASM files are included so relative dynamic
  imports can resolve, with a diagnostic naming the package; computed bare
  specifiers still fail at runtime with a clear message.
- Optional escape hatch: `[npm].include_whole = ["package-name"]` (name
  placeholder, decide in the ADR) for packages with runtime-generated module
  names or assets not discoverable statically. Default off; report payload
  impact.

Dev/disk execution uses the same file selection and import table so behavior
cannot diverge between `dev` and `build`.

## Global cache and pnpm store reuse

### Korvid store (Cargo-like, recommended primary)

Cache root: `KORVID_HOME` if set, otherwise the platform cache/data directory
(Windows `%LOCALAPPDATA%\korvid`, macOS `~/Library/Caches/korvid`, Linux
`$XDG_CACHE_HOME/korvid` or `~/.cache/korvid`). Layout, versioned:

```text
$KORVID_HOME/
  registry/<host>/<package>.json          # packument cache + validators
  store/v1/blobs/sha512/<hex>             # downloaded tarballs (SRI keyed)
  store/v1/packages/<escaped-key>/<hash>/ # extracted immutable package tree
  store/v1/imports/<key>-<tree-hash>.json # pnpm import provenance records
  store/v1/tmp/                           # atomic staging
```

- Every downloaded tarball is verified against the registry `integrity`
  (sha512 SRI, tolerating legacy sha1 when a package only publishes it, with a
  warning). A mismatch aborts the install; nothing is extracted.
- Extraction rejects `..`, absolute paths and symlinks/hardlinks escaping the
  package root (defense in depth beyond tar parsing); files are staged in
  `tmp` and atomically renamed into the immutable package directory.
- Package keys include name, version and peer suffix; the integrity hash makes
  cache reuse across projects safe and prevents mutable-tag surprises.
- Extraction writes no lifecycle scripts and no `.bin` links by default.
- Missing packages in `korvid check`/`build`/`dev`/`test` are an error with
  the missing list and "run `korvid install`"; these commands never start
  network IO. `korvid install --offline` resolves only from the metadata cache
  and store.
- A read-only mode for CI is achieved by a pre-populated or read-only
  `KORVID_HOME`; no lock writes happen outside `korvid install`.

Why this shape rather than pnpm's hardlink/virtual-store layout: on Windows,
directory junctions and hardlinks add privilege/filesystem edge cases;
Cargo-style extracted package directories are simple, immutable and
content-addressable, and Korvid does not need a `node_modules` tree to run.
Package-level dedup is sufficient for the initial product; a per-file CAS
(files/<xx>/<hash>) can be added later if disk usage warrants it.

### Optional pnpm store importer

pnpm's global store already contains content-addressed package files and
index metadata for packages installed by pnpm. Reusing it can avoid downloads
on machines that already use pnpm, but its layout is an internal pnpm contract
that changes between major versions.

Implemented behavior (verified with pnpm 10.28.2):

- A dedicated adapter (`crates/deps/src/pnpm.rs`) is **read-only and
  version-gated**. It recognizes the tested pnpm `v10` store layout:
  `v10/index/<2hex>/<126hex>-*.json` package index entries and
  `v10/files/<2hex>/<126hex>[-exec]` content-addressed files. It walks the
  index for `name@version` entries, verifies each file's size and sha512 hash
  against the index, and copies the bytes into Korvid's own immutable package
  store under the locked key/integrity. It never writes or prunes the pnpm
  store.
- Importing writes a deterministic provenance record under
  `store/v1/imports/` naming the key, tree digest, file count and pnpm store
  root, and emits a warning that the per-file pnpm hashes were verified but the
  first import was not checked against the registry tarball.
- Store discovery order: explicit `[npm].pnpm_store = "path"` or
  `KORVID_PNPM_STORE`; then `node_modules/.modules.yaml`'s `storeDir` in the
  project if present; then platform default pnpm store directories. An explicit
  manifest path takes precedence over the environment variable, which takes
  precedence over `.modules.yaml` and platform defaults. `"auto"` uses the
  first valid candidate silently and ignores unknown layouts; an explicit path
  that is invalid is an error. `"off"` (the default) discovers nothing unless
  `KORVID_PNPM_STORE` is set.
- Reuse policy: an explicit store is used for packages missing from Korvid's
  store regardless of `--offline`; an auto-discovered store is used only for
  offline installs. Packages already present in the Korvid store are reused
  directly. If the package is absent from the pnpm index, offline installs
  report the missing package and online installs download and verify the
  registry tarball as before. Integrity/size mismatches and other import errors
  fail the package with a named diagnostic.
- `pnpm-lock.yaml` parsing and pnpm workspace layouts are **not** required for
  the importer. Korvid continues to resolve versions from the dependency
  ranges in `korvid.toml` + registry metadata or its own `korvid.lock`; feeding
  a pnpm lockfile in as a hint can be evaluated later if users want fully
  offline lock conversion.
- The existing `node_modules` created by npm/pnpm is not used as a runtime
  dependency source. Reading from `node_modules` would make builds depend on
  an external mutable tree; `korvid install` always resolves from the
  lockfile and cache.

### Editor/`tsc` interoperability (follow-up)

Because Korvid does not need `node_modules`, editors and `tsc` will not find
package types unless a tree exists. A later `korvid install --node-modules` (or
`korvid link`) can materialize a pnpm-style virtual store and top-level
symlinks/junctions from the cache for external tools; Korvid's own resolver
ignores that tree. This is separate from the runtime dependency model and not
required for the first phase.

## CommonJS and Node compatibility

CJS is the central compatibility risk: npm packages still ship CommonJS
(`require`, `module.exports`), React 19 and `react-reconciler` included.
Korvid/Slag is ESM-only and ADR 025 deliberately rejects `.cts`/CommonJS
interop.

Phases (phase 1, the static part of phase 2 and the phase 3 React-from-npm
acceptance target are covered):

1. **ESM packages first (implemented).** ESM packages with
   `exports.import`/`default` and `.mjs` work directly, including Node builtins
   through the shim table. Package files are classified by Node rules: `.cjs`
   is always CommonJS, `.mjs` is always ESM, and `.js` is CommonJS unless the
   owning `package.json` has `"type": "module"`.
2. **Static CJS compatibility layer (implemented).** Using OXC (already in
   `crates/ts`), the package graph scans CommonJS package files: literal
   `require("x")` edges resolve through the same package resolver with the
   `require` export condition (relative requires resolve within the package
   virtual root; Node builtins map to `node:*` shims), and their resolved
   specifiers are recorded in the resolved import table. Literal `import()`
   edges use the ESM `import` condition; a non-literal `import(expr)` still
   includes the package's remaining supported files with a warning. Dynamic
   `require(expr)`, `require.resolve` and other unsupported `require` patterns
   fail at project load/`check` with the package virtual-file location. The
   OXC-to-ESM transform (`module.exports`/`exports`, `__filename`/`__dirname`,
   top-level `this`) is wired through the shared CLI module loader
   (`check`/`compile`) and runtime disk loading (`dev`/`run`/`test`): literal
   `require("...")` becomes default ESM imports linked through the same table,
   `module.exports` becomes the default export (no named-export synthesis),
   and app `.cjs` files use the same transform while app `.js` stays ESM.
   Circular dependency semantics and conditional exports need broader
   conformance tests; Deno's npm/CJS compatibility implementation is the
   reference for edge cases. `require()` of an ESM module without a default
   export is also not supported by this mapping.
3. **React from npm (acceptance target implemented in template and example).**
   `react@19.3.1`, `react-reconciler@0.34.0`, `react-refresh@0.17.0` and
   `scheduler@0.28.0` declared in `[dependencies]` resolve through the CJS
   layer and run the existing `"korvid/react"` adapter; network-free
   conformance tests extract their checked-in tarballs and run the template
   and React example test suites. Both the `korvid init --template react`
   template and `examples/react` use `[dependencies]` with pinned
   `korvid.lock` files and no vendor files (`korvid install` populates the
   store) and wire Fast Refresh through the `korvid-refresh` alias in
   `src/renderer.js`: `[dev.modules]` maps it to `src/refresh.js` (`import
   RefreshRuntime from "react-refresh/runtime"`) and `[modules]` maps it to
   `src/refresh.prod.js` (`export default null`), so production builds never
   evaluate `react-refresh`'s throwing production runtime. CommonJS analysis and runtime execution use the selected
   mode (`dev`/`run`/`test` development, `build`/`check` and compiled snapshots
   production) and install `process.env.NODE_ENV` accordingly. Broader Node
   builtins/CJS breadth and named CJS export synthesis remain open, and
   `process.env.NODE_ENV` is fixed by mode (no arbitrary environment map or
   `NODE_ENV=test`).

Named imports from CommonJS are wrapper/adaptor-mediated (ADR 031): the
mapping exposes only a default export, so `import * as` carries only `.default`
and `import { name }` is a link error. Packages that need named imports use a
small project wrapper (for example under `[modules]`) that imports the default
and re-exports the supported names; static named-export synthesis is rejected
because UMD/webpack bundles and runtime mutations make it unreliable.

Other Node compatibility notes:

- Existing shims are extended as packages need them (for example `stream` or
  `crypto` only if a real use case requires it); unsupported builtin imports
  are hard errors, not empty stubs.
- `process.env.NODE_ENV` and package environment probes are handled explicitly:
  `korvid dev`/`run`/`test` install `"development"`, `korvid build`/`check`
  and compiled snapshots use `"production"`, CommonJS analysis prunes dead
  branches for the selected mode, and the prelude preserves the installed
  `process.env.NODE_ENV` while adding its process basics. The value is fixed by
  the mode; an arbitrary env map/override or `NODE_ENV=test` is not supported.
- `import.meta.resolve`, `import.meta.env`, `createRequire` and Node ESM
  loader hooks are out of scope and should fail with named diagnostics.

## CLI workflow

New command surface:

- `korvid import package.json [--dry-run] [--overwrite]`: one-way merge of
  root `package.json` dependency maps into `korvid.toml` (see above).
- `korvid install`: resolve the dependency sections in `korvid.toml`, select
  versions (using `korvid.lock` when unchanged), fetch missing registry
  metadata/tarballs into the global cache, verify integrity, optionally import
  from a pnpm store, and write `korvid.lock`. No scripts run. Prints a small
  summary (added/unchanged/optional-skipped/imported-from-pnpm).
- `korvid install --offline`: no network; requires metadata cache/lockfile and
  packages in a store (Korvid or allowed pnpm store).
- `korvid check`/`build`/`dev`/`run`/`test`: read `korvid.toml` +
  `korvid.lock` and the global cache only; fail with actionable messages when
  install is needed. `check` reports resolved package counts and payload size
  like it does for project files.

Watcher behavior:

- Project `src/**`/`assets/**` changes keep the existing in-process reload
  paths.
- Changes to `korvid.toml` (including dependency sections or `[npm]`) or
  `korvid.lock` trigger the same CLI-level reload/restart path as
  manifest/plugin changes (re-resolve and restart the disk session); package
  files themselves are immutable in the cache.
- A root `package.json` is not watched; it only affects the project after an
  explicit `korvid import package.json`.
- A package file change in the cache is not watched; reinstalling updates the
  package key/integrity.

The disk config gains serialized `resolved_imports` and package file entries
(or a separate package file root description) so the runner can load package
files and answer imports; compiled builds bake the same resolution into the
compile resolver and snapshot module names. The snapshot format itself does
not need a new section: package files are ordinary file entries/program
modules with virtual-store paths.

## Tests and validation gates

Implementation should land with tests before feature wiring:

- **Unit:** `korvid.toml` dependency-section validation, import merge/diff
  (`package.json` mapping, conflicts, `--dry-run`), npm semver ranges (fixtures
  from node-semver/deno_semver), `exports` condition/subpath/pattern
  resolution, lockfile determinism, tarball extraction safety and SRI
  verification, resolved import table lookup.
- **Conformance:** fetch-free fixtures using a fake registry/server or
  prebuilt tarballs; install → lock → check/build round trip; compiled build
  and disk test execution resolve the same package import; package stack
  traces keep virtual paths; offline install with a warm cache; pnpm adapter
  fixtures for each supported store layout (hash mismatch rejected).
- **Negative:** missing lockfile/out-of-date `korvid.toml` dependency inputs,
  missing package in cache, CJS package diagnostic, unsupported Node builtin,
  `..`/symlink traversal in a tarball, integrity mismatch, dev-only import
  from app code, invalid `package.json` import values.
- **End-to-end fixtures:** a small ESM dependency package fixture with
  transitive deps and conditional exports; a peer-dependency fixture; a
  workspace-style test that `korvid test` can import test-only dev dependencies
  while `korvid build` rejects app imports of them. The React template and
  `examples/react` now run from npm rather than committed vendor files; the
  checked-in fixture tarballs are used only by these offline tests.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Treat root `package.json` as the app manifest | Duplicates `korvid.toml` (entry, aliases, capabilities), drags in npm tooling fields/scripts that do not belong in an app manifest, and creates two sources of truth. `korvid import package.json` converts existing dependency lists once. |
| Keep ADR 006's manual vendor/bundle workflow only | Works today, but every package requires a bundler/Node step outside Korvid; the React template is already showing the cost. |
| Shell out to npm/pnpm/Node | Adds a Node dependency, makes builds non-deterministic/network-dependent and conflicts with the in-process no-external-process direction. |
| Use pnpm's store as Korvid's primary cache | Internal layout/versioning, no tarball-level integrity, pruning/GC by pnpm, and no lockfile contract; read-only optional import is safer. |
| Materialize a classic `node_modules` and resolve from it | Symlink/junction and Windows privilege complexity; mutable tree drifts from lockfile; runtime would behave differently from a packaged build. |
| Copy pnpm's content-addressed file store layout | File-level dedup is attractive, but per-package extracted directories are simpler and enough; CAS can be a later optimization. |
| Expose Node resolution at runtime | Large compatibility surface (conditional exports, CJS, native addons) and runtime network/filesystem reads; resolve statically in the CLI instead. |
| In-process bundler (esbuild/rollup) for all packages | Duplicates a JS toolchain and defeats source-path diagnostics; ESM module resolution plus a focused CJS layer is closer to the existing model. |
| `package-lock.json`/`pnpm-lock.yaml` as the only lockfile | Formats belong to other tools; an own `korvid.lock` keeps schema and determinism under our control. Optional import can come later. |

## Risks and open questions

- **Package.json expectations:** users coming from npm may edit `package.json`
  and expect changes to take effect. The import is explicit and one-way;
  diagnostics from out-of-date locks point at `korvid.toml`, and the docs must
  show `korvid import package.json` as the migration step. Never auto-read the
  root `package.json` to avoid drift and two manifests.
- **CJS breadth:** the static CJS layer covers literal `require`, the
  `module`/`exports` wrapper and Node builtin mapping, but not dynamic
  `require`, `require.resolve`, `createRequire` or named-export synthesis;
  circular initialization order and `exports` interop still need validation
  against real packages, with React 19
  (`react`/`react-reconciler`/`scheduler`) as the phase 3 acceptance target.
  Existing bundling remains the escape hatch.
- **Semver/registry edge cases:** npm range semantics, prerelease selection,
  dist-tags and peer dependency resolution are subtle; using Deno-derived
  crates or a well-tested range implementation is important.
- **Peer dependency variants:** pnpm-style peer instance suffixing in paths
  and lockfiles adds graph complexity; start with a conservative
  nearest-ancestor resolution and fail clearly on conflicts, then refine.
- **Conditions:** `browser` vs `node` vs `default` choice can make packages
  pick code that needs DOM or Node APIs Korvid lacks. Defaulting to
  `korvid`/`import`/`default` and keeping conditions configurable is safer
  than guessing, but may mean some packages need a project setting.
- **Node environment probes:** `process.env.NODE_ENV` has a stable mode
  policy (development for `dev`/`run`/`test`, production for `build`/`check` and
  compiled snapshots), drives CommonJS dead-branch selection, and is installed
  in the runtime context; verify React/scheduler behavior in dev and build and
  keep the fixed-mode limitation (no arbitrary env overrides) explicit.
- **pnpm store format drift:** support only tested layouts, keep the adapter
  read-only and versioned, and make failures fall back to normal registry
  fetching unless the user explicitly configured the store.
- **Payload growth:** reachable-file selection can under-include packages with
  runtime-generated imports; whole-package mode and size reporting need clear
  diagnostics. Compiled snapshots embed package modules and may grow
  substantially.
- **Private registries/auth:** `.npmrc` and credentials are out of scope;
  decide whether `KORVID_NPM_TOKEN` or a config file is needed later.
- **Editor tooling:** `tsc` and language servers expect `node_modules`; decide
  whether a link-farm materializer is needed or whether tooling remains the
  user's responsibility.
- **Host plugin interaction:** a plugin project can also have bare host
  modules; document and test precedence (packages win when resolvable, host
  fallback only for unresolved specifiers).

## Suggested implementation order

1. **`crates/deps` core + lockfile:** `[dependencies]`/`[dev.dependencies]`/
   `[npm]` manifest parsing, `korvid import package.json` merge command, npm
   semver range handling (`deno_semver` spike), lockfile format, registry
   metadata cache, tarball download/SRI verification, deterministic extraction
   into the global store; `korvid install` with `--offline`; unit/conformance
   tests and a fake registry fixture. No runtime changes yet.
2. **Package resolver + virtual file graph:** `exports`/`main` resolution,
   conditions, Node builtin mapping, resolved import table, reachable-file
   walk with OXC import scanning, package file merging into `Project`; `check`
   validates package imports and reports sizes. Disk execution and compile
   resolver consume the table; dev/build parity test for an ESM package fixture
   including relative dynamic imports.
3. **Watcher/CLI polish + pnpm importer:** manifest/lockfile change restart,
   offline/store diagnostics, read-only pnpm adapter with version-gated
   fixtures, `--node-modules` follow-up decision.
4. **CJS compatibility layer:** OXC-based static CJS-to-ESM wrapping and its
   resolver rules (static layer implemented); conformance suite; React
   `react`/`react-reconciler` from npm as the acceptance target. The React
   template now declares these packages (including `react-refresh@0.17.0`) in
   `[dependencies]` with a pinned `korvid.lock`, wires Fast Refresh through the
   dev-only `korvid-refresh` alias (`src/refresh.js` vs `src/refresh.prod.js`),
   and has no vendor files; `examples/react` uses the same npm setup and pinned
   lockfile with no vendor files.
5. **Broader Node compatibility:** additional builtins/polyfills as real
   packages require them, package fields (`imports`, `browser`), workspace
   packages, private registry/auth, and editor link-farm support.

## Research notes

- `deno_semver` 0.10.2 (MIT) — npm/JSR semver parsing and ranges; verified on
  crates.io during this proposal.
- `deno_npm` 0.74.0, `deno_npm_cache` 0.81.0, `deno_npm_installer` 0.57.0
  (MIT) — Deno's npm registry/resolver/cache; useful as design reference and
  possible implementation if its async/tokio coupling is acceptable. The
  proposal's default is `deno_semver` + `ureq` to match Korvid's synchronous
  workspace.
- `node-semver` 2.2.0 / `nodejs-semver` 8.0.1 — fallback semver candidates.
- pnpm store layout facts to validate against a real pnpm installation before
  implementing the importer; do not treat this proposal's adapter description
  as a promise for every pnpm major version.
