# ADR 026 — npm dependencies in `korvid.toml` via an in-process installer

- Status: Accepted
- Date: 2026-12-29
- Related: [ADR 006](0006-js-module-resolution.md) (module resolution),
  [ADR 007](0007-snapshot-format-v1.md) (snapshot format),
  [ADR 016](0016-disk-execution-and-live-reload.md) (disk execution),
  [ADR 017](0017-compiled-slag-snapshots.md) (compiled snapshots),
  [ADR 025](0025-in-process-typescript-erasure.md) (TypeScript erasure),
  [`docs/dependencies.md`](../dependencies.md), [`docs/cli.md`](../cli.md),
  [`docs/react.md`](../react.md), [`docs/bindings.md`](../bindings.md)

## Context

Korvid rejects every bare import except built-ins (`korvid`, `korvid/*`,
`node:*`) and manifest `[modules]` aliases (ADR 006). Third-party code is
vendored or pre-bundled into `src/`, and the React template commits
`react`/`react-reconciler` vendor bundles. That works, but ordinary npm
packages become a manual copy-and-bundle step outside Korvid.

The design proposal in [`docs/dependencies.md`](../dependencies.md) lays out
an in-process dependency installer and package resolver with no Node, npm,
pnpm or package-manager process on the user's machine, while keeping two
execution paths in agreement (ADR 016/017): `check`/`build` in `crates/cli`
and `run`/`dev`/`test` through the runtime disk source.

## Decision

Accept the design in [`docs/dependencies.md`](../dependencies.md) as the
dependency model. The key decisions are:

### Manifest and `package.json`

- `korvid.toml` is the only app manifest and the only source of truth for
  dependencies. It owns `[dependencies]` (runtime), `[dev.dependencies]`
  (available to `korvid test` and test helpers only; importing a dev-only
  package from app code is a named error), and an optional `[npm]` policy
  section (`registry`, `conditions`, `pnpm_store`, `include_whole`).
  Unknown keys and duplicate entries are manifest errors.
- A root `package.json` is **never read implicitly** by
  `check`/`build`/`dev`/`run`/`test` and is never the app manifest. It is only
  a one-way import source for the explicit command
  `korvid import package.json [--dry-run] [--overwrite]`, which merges
  `dependencies`/`devDependencies`/`optionalDependencies` ranges into
  `korvid.toml` with `toml_edit` (preserving comments/formatting), rejects
  non-registry specifiers (`file:`, `link:`, `workspace:`, `git+...`, URL
  tarballs, `npm:` aliases), writes only `korvid.toml`, and does not install
  or touch the lockfile.
- Dependency packages are still described by their own `package.json` files
  (`exports`, `main`, `type`, dependency maps); only the root manifest is
  Korvid-owned. App source stays ESM per ADR 006.
- Optional entries (`optional = true`) resolve best-effort and are skipped
  with a warning when they fail or need an unsupported platform/native addon;
  importing a skipped package is an error.

### Lockfile

- `korvid.lock` is committed and **written only by `korvid install`**. It is
  a versioned JSON document (`lockfileVersion` 1, serde_json) recording the
  root dependency maps and the resolved package graph keyed by
  `name@version` (with a deterministic peer suffix when peer resolution
  creates variants), plus `resolved`, `integrity`, `dependencies`, `dev` and
  `optional` flags.
- When `[dependencies]`, `[dev.dependencies]` or `[npm]` in `korvid.toml`
  disagrees with `korvid.lock`, or a lockfile is missing while dependency
  entries exist, `check`/`build`/`dev`/`run`/`test` fail asking for
  `korvid install`. A manifest with no dependency entries needs no lockfile.

### Crate boundaries and transport

- Resolution, registry access and installation live in a new CLI-side
  `crates/deps` crate (in-process Rust, blocking `ureq`, no tokio, no
  external process). It has a dependency-light core (lockfile/resolved import
  table types and export resolution) and an install portion; `korvid` depends
  only on the core types needed by `DiskConfig`/`Bundle`, and registry/store
  code must not leak into the runner binary.
- `crates/cli` owns `korvid import package.json`, `korvid install`, project
  loading with merged package files, `check`/`build` validation, the
  `DiskConfig` extension and watcher wiring. Slag is unchanged.
- `deno_semver` is the candidate npm range implementation (with
  `node-semver`/`nodejs-semver` or a small in-crate module as fallback);
  `deno_npm`/`deno_npm_cache` are design reference only while transport stays
  on `ureq`. `toml_edit` is added for the manifest merge.

### Resolution, virtual store paths and resolved import table

- Version selection uses registry packuments (abbreviated metadata format)
  with npm-compatible semver, a deterministic breadth-first walk, and the
  lockfile as a pin when unchanged; metadata is cached with
  `ETag`/`Last-Modified`.
- Package entry resolution is an npm-compatible subset evaluated once by
  `crates/deps`: built-ins first, then `[modules]` aliases, then the package
  table, then host-plugin/host-module fallback. `exports` supports subpaths,
  `*` patterns, condition objects, arrays and `null`; conditions are
  `korvid`, `import`, configured `[npm].conditions`, then `default` (`types`
  is not a runtime condition; `require` belongs to the CJS phase). Without
  `exports`, fall back to `main`/`index.js`; `imports`, `browser` maps and
  self-referencing fail with named unsupported-field errors. Bare Node
  builtin names inside packages map to the existing `node:*` shims.
- Package files enter the snapshot and disk bundle under a deterministic
  virtual-store path
  `node_modules/.korvid/<package-key>/node_modules/<name>/<package-relative-path>`,
  so versions and peer variants coexist without symlinks or a real
  `node_modules`; relative imports cannot escape the package's virtual root.
- The resolver precomputes a JSON-serializable **resolved import table**
  (`root` exact-specifier map plus per-package-instance `prefix`/`imports`
  maps) carried in `Bundle`/`DiskConfig` and used by the compile resolver.
  It is computed at `check`/`install`, so disk execution and compiled builds
  resolve identically. The snapshot format is unchanged: package files are
  ordinary file entries/modules with virtual-store paths.
- Builds include a **reachable-file graph** rather than every cached file:
  scan app modules and tests (tests only in test mode) with the existing OXC
  parser for static imports and string-literal `import()`, include imported
  JSON/WASM and non-JS files, skip `.d.ts`, and include a package's remaining
  files with a diagnostic when a non-literal dynamic import is found.
  `[npm].include_whole` is the explicit per-package escape hatch. Disk
  execution uses the same selection so `dev` and `build` cannot diverge.

### Global cache, pnpm reuse and offline behavior

- `korvid install` populates a Cargo-like global content-addressed store under
  `KORVID_HOME` (or the platform cache/data directory), versioned as
  `store/v1/blobs/sha512/<hex>` tarballs and
  `store/v1/packages/<escaped-key>/<hash>` immutable extracted trees, plus a
  `registry/` metadata cache and `tmp/` staging. Tarballs are verified against
  registry integrity (sha512 SRI; legacy sha1 with a warning); extraction
  rejects `..`, absolute paths and escaping symlinks/hardlinks, and stages
  atomically. No lifecycle scripts run and no `.bin` links or native `.node`
  addons are supported.
- An optional pnpm store importer (`crates/deps/src/pnpm.rs`) is **read-only
  and version-gated**: it recognizes a small set of tested pnpm store
  layouts, verifies per-file hashes, and copies files into Korvid's own
  store; it never writes or prunes the pnpm store. Store discovery is
  `[npm].pnpm_store`/`KORVID_PNPM_STORE`, then `node_modules/.modules.yaml`
  `storeDir`, then platform defaults; `"auto"` ignores unknown layouts, an
  explicit invalid path is an error. `pnpm-lock.yaml` parsing and using
  `node_modules` as a runtime source are out of scope.
- `korvid check`/`build`/`dev`/`run`/`test` **never do network IO**; missing
  packages fail with the missing list and "run `korvid install`".
  `korvid install --offline` uses only the metadata cache and available stores.
  Only `korvid install` writes the lockfile or store.
- Changes to `korvid.toml` (dependency sections or `[npm]`) or `korvid.lock`
  trigger the existing CLI restart/reload path; a root `package.json` is not
  watched and cache package files are immutable. An editor/`tsc` `node_modules`
  materializer is a follow-up, not part of the runtime model.

### CommonJS and Node compatibility

- **Phase 1 is ESM-only.** CJS is detected by Node rules (`.cjs`, package
  without `"type": "module"`, `require`-condition entry) and fails with a
  message naming the package and pointing to an ESM build or the existing
  vendor/bundle workflow.
- **Phase 2 is a static in-process CJS layer** built on the existing OXC
  infrastructure: `module.exports`/`exports` map to the default export,
  literal `require("x")` becomes module imports linked through the same
  package resolver, `__filename`/`__dirname` become virtual paths, and
  top-level `this` is emulated; non-literal `require(expr)` and unsupported
  patterns fail at `check` with a package-file location. Circular
  initialization and conditional-exports semantics need conformance tests.
- **Phase 3 acceptance target is React from npm:** `react@19.3.1`,
  `react-reconciler@0.34.0` and `scheduler@0.28.x` declared in
  `[dependencies]` and run through the existing `"korvid/react"` adapter, after
  which the template drops its committed vendor files. The Node environment
  probe policy (`process.env.NODE_ENV`) selects development for `dev`/`run`/
  `test` and production for `build`/`check` and compiled snapshots (see the
  amendment log below); `import.meta.resolve`, `createRequire` and Node loader
  hooks are out of scope with named errors.

## Consequences

- Projects declare normal npm ranges in `korvid.toml` and import packages by
  name without a bundler or Node; once installed, the lockfile plus global
  cache determine every file and byte, and build/run/test never touch the
  network.
- Reproducible offline builds from a warm cache, with package files embedded
  as ordinary snapshot entries (no snapshot format change) and virtual-store
  paths preserved in stack traces.
- `check`/`build` and `dev`/`run`/`test` share one resolved import table and
  one file-selection rule, preserving the ADR 016/017 parity invariant.
- A new CLI-side `crates/deps` crate and `toml_edit` dependency are added;
  registry/store code is fenced out of the runner binary.
- ESM packages work first; CJS-only packages (including React) remain on the
  vendor/bundle workflow until the phase 2 CJS layer and phase 3 React
  acceptance target land.
- There is no `node_modules`, so editors and `tsc` need a later optional
  materializer; users migrating from npm get `korvid import package.json` as
  the explicit one-way step, and the root `package.json` is never watched.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Treat root `package.json` as the app manifest | Duplicates `korvid.toml` and creates two sources of truth; an explicit one-way `korvid import package.json` is enough |
| Keep the manual vendor/bundle workflow only | Every package needs an external bundler/Node step; the React template already shows the cost |
| Shell out to npm/pnpm/Node | Adds a Node dependency, non-deterministic/network-dependent builds, and an external process contradicts the in-process direction |
| Use the pnpm store as the primary cache | Internal versioned layout, pruning/GC by pnpm, no lockfile contract; read-only optional import is safer |
| Materialize a classic `node_modules` and resolve from it | Symlink/junction and Windows privilege complexity, mutable tree drift, and runtime would differ from a packaged build |
| Copy pnpm's per-file CAS layout | Per-package extracted directories are simpler and sufficient; a file-level CAS can be a later optimization |
| Expose Node resolution at runtime | Large compatibility surface and runtime filesystem/network reads; resolution is precomputed in the CLI instead |
| In-process bundler for all packages | Duplicates a JS toolchain and defeats source-path diagnostics; ESM resolution plus a focused CJS layer fits the existing model |
| Use `package-lock.json`/`pnpm-lock.yaml` as the lockfile | Formats belong to other tools; an own `korvid.lock` keeps schema and determinism under Korvid's control |

## Amendment log

- 2026-12-29: The phase 2 static CommonJS layer is implemented and wired into
  `check`/`compile` and disk `dev`/`run`/`test`. App `.cjs` files and package
  `.cjs`/`.js` files without `"type": "module"` are classified by Node rules
  and transformed by the shared `ts::transform_common_js` loader into ESM:
  literal `require("...")` calls become default imports linked through the
  resolved import table (with the `require` export condition and `node:*`
  builtin targets), the Node wrapper (`module`/`exports`,
  `__filename`/`__dirname`, top-level `this`) is emulated, and the transformed
  module exposes only a default export. This supersedes the phase-1-only
  consequence bullet: the vendor/bundle workflow is no longer required for
  CJS-only packages. Phase 3's React-from-npm acceptance, circular
  initialization semantics and the `process.env.NODE_ENV` probe policy remain
  open.
- 2026-12-29: The phase 3 React-from-npm acceptance target landed as the
  network-free conformance test
  `react_packages_from_npm_compile_and_pass_the_example_suite` in
  `crates/cli/tests/conformance.rs`. It extracts checked-in `react@19.3.1`,
  `react-reconciler@0.34.0` and `scheduler@0.28.0` tarballs from
  `crates/cli/fixtures/react-npm/` into a temporary store, compiles the React
  example source using default imports for the CJS packages, and passes the
  example's 18 headless tests from a disk bundle. Both static `require`
  branches are bundled; with `process.env` empty the development branch is
  selected. The React template keeps its vendored files as the offline-first
  default; named CJS export synthesis, `require` of ESM without a default
  export, the Node environment probe policy and broader Node builtins/CJS
  breadth remain open.
- 2026-12-29: The `korvid init --template react` template switched from
  committed vendored React bundles to npm dependencies. Its manifest now
  declares `[dependencies]` `react = "19.3.1"`,
  `react-reconciler = "0.34.0"` and `scheduler = "0.28.0"`, ships a pinned
  `korvid.lock` matching the checked-in fixture packages, and no longer
  creates `src/vendor/*` or `[modules]`/`[dev.modules]` React aliases;
  `src/renderer.js` imports the reconciler with a default import.
  `korvid install` is now the required setup step to populate the store; after
  it, `check`/`test`/`dev`/`build` work offline from the store and lockfile.
  The template ships no react-refresh runtime, so Fast Refresh falls back to
  realm reload until one is wired; wiring `react-refresh` from npm remains a
  follow-up. `examples/react` keeps its vendored files and the fixture
  tarballs are unchanged.
- 2026-12-29: CommonJS analysis now prunes statically dead
  `process.env.NODE_ENV` branches under the development policy (`NODE_ENV` is
  treated as unset because Korvid's runtime `process.env` is an empty object).
  Excluded from the import graph and `require` rewriting while remaining
  verbatim in the emitted wrapper body, production-only CJS files — including
  `react-refresh`'s throwing production runtime — are not bundled. This is
  compile-time reachability reasoning, not a runtime environment policy, which
  remains a follow-up. The React template now depends on
  `react-refresh@0.17.0` (checked-in fixture tarball and `korvid.lock`) and
  wires Fast Refresh through the npm `react-refresh/runtime` in
  `src/renderer.js`; the previous amendment's "ships no react-refresh runtime"
  follow-up is resolved. `examples/react` keeps its vendored dev bundle and
  alias setup.
- 2026-12-29: The `process.env.NODE_ENV` build/run policy is implemented end to
  end. `korvid dev`, `korvid run` and `korvid test` load projects in
  development mode (`process.env.NODE_ENV = "development"`, development CJS
  dead-branch selection, `[dev.modules]` aliases), while `korvid build` and
  `korvid check`/`check_with_store` load in production mode
  (`process.env.NODE_ENV = "production"`, production CJS branch selection and
  production module aliases). `Project::load`/`load_with_store` keep the
  Development default and `load_with_env`/`load_with_store_env` select a mode
  explicitly; `Project.node_env` is preserved through `with_test_files`. The
  compile step installs `process.env.NODE_ENV` before the prelude evaluates so
  production React/react-reconciler/react-refresh files run their guarded
  build-time bodies, and disk configs carry `node_env` (`DiskNodeEnv`) into
  `Bundle`; `Shared::prepare` installs the selected value before prelude
  evaluation or compiled-snapshot restore, and compiled snapshots use
  Production. `korvid test` uses development module aliases. This resolves the
  previous amendments' open "runtime `NODE_ENV` environment policy" and
  "production selection follow-up" items; `process.env.NODE_ENV` remains fixed
  by mode (no arbitrary env map/override and no `NODE_ENV=test`), and the
  template's Fast Refresh is now dev-only: its manifest maps
  `[modules] "korvid-refresh" = "src/refresh.prod.js"` and
  `[dev.modules] "korvid-refresh" = "src/refresh.js"`, `src/renderer.js`
  imports that alias and wires the runtime only when non-null, and production
  builds never evaluate `react-refresh`'s throwing production runtime (though
  the reachable production branch file stays in the checked/bundled file graph
  because `src/refresh.js` is still scanned). The React template therefore has
  15 project files in both Development and Production graphs.
- 2026-12-29: `examples/react` switched from committed vendor modules to npm
  dependencies with a pinned `korvid.lock` (`react@19.3.1`,
  `react-reconciler@0.34.0`, `react-refresh@0.17.0`, `scheduler@0.28.0`) and
  the dev-only `korvid-refresh` alias (`src/refresh.js` in `[dev.modules]`,
  `src/refresh.prod.js` in `[modules]`); its `src/vendor/` files are removed
  and its headless suite has 19 tests. `just react` runs `korvid install`
  before `korvid dev`. The checked-in tarballs under
  `crates/cli/fixtures/react-npm/` remain only for the offline conformance
  tests.
