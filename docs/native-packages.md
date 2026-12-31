# Native npm packages: design proposal

- Status: Accepted by [ADR 027](adr/0027-native-npm-packages.md)
- Date: 2026-12-30
- Related: [ADR 006](adr/0006-js-module-resolution.md),
  [ADR 015](adr/0015-host-plugins-replace-build-modes.md),
  [ADR 016](adr/0016-disk-execution-and-live-reload.md),
  [ADR 017](adr/0017-compiled-slag-snapshots.md),
  [ADR 021](adr/0021-network-capability-and-fetch.md),
  [ADR 023](adr/0023-two-runners-and-in-process-dev.md),
  [ADR 024](adr/0024-dynamic-plugin-loading-for-dev.md),
  [ADR 026](adr/0026-npm-dependencies.md);
  [`docs/dependencies.md`](dependencies.md), [`docs/cli.md`](cli.md),
  [`docs/bindings.md`](bindings.md), [`docs/react.md`](react.md)

## Implementation status

Phases 1–3, the complete Node-API 8 bridge surface, the built-in
`node-gyp-build` and `bindings` loader shims, `--target` parity for
`check`/`build`, cross-target hardening, and an initial real-package
compatibility matrix are implemented, including sibling shared-library staging
and the public adapter/plugin API for packaged shared libraries; platform
signing is implemented per ADR 028, and the matrix continues for packages
outside the N-API bridge.

- `crates/deps/src/target.rs` defines `Target` (`triple`, `os`, `cpu`,
  optional `libc`), Rust-triple parsing, and the npm `os`/`cpu`/`libc` list
  rule. `PackageJson` and registry metadata carry `libc`.
- `korvid.lock` v1 records optional `os`/`cpu`/`libc` lists per package; the
  lockfile is platform-complete (optional packages rejected by the requested
  target stay locked with their metadata, and old locks without the fields
  remain universal). A matching lock is reused across target changes without
  rewriting or registry access.
- Resolution for a target rejects a required package whose platform lists
  reject the target (`UnsupportedPlatform`) and skips an optional package with
  a deterministic warning naming the package, target and reason.
- `korvid install [--offline] [--target <triple>] [--all-targets]` selects
  packages from the lock for one target (host by default) or every platform
  branch. A required package that rejects the selected target is an error;
  skipped optional packages are counted and warned. No lifecycle scripts run.
- `--target` parity for `check`/`build`: `korvid check --target <triple>` and
  `korvid build --target <triple>` parse the triple through `deps::Target`, load
  the project for that target (reached locked packages must support it, and
  native assets are selected/validated for it), and encode the snapshot for the
  same target. Snapshot encoding rejects a target-specific native asset whose
  target does not match the build target, so a host addon cannot be embedded in
  a cross-target app. The store must already contain the target's packages
  (`korvid install --target <triple>`).
- Cross-target hardening: embedded runners record their Node-API capability
  (`napi8`) from the runner crate; `build` (stock runner) and `check` reject a
  `node_api` project when the selected runner lacks the feature. An adapter or
  `include` pattern that declares required assets but selects none for the
  target is a named error with the target and `korvid install --target`
  guidance. Fat Mach-O files are accepted only for slices that are present and
  valid (slice headers and CPU types are checked; truncated or mismatched
  slices are skipped). `check` and `build` report native asset counts and
  sizes; `check` also lists active native packages/adapters and their execution
  mode, and `doctor` reports runner Node-API capabilities.
- The dedicated `native-fixture` platform CI job compiles the C fixture addon
  and a C shared-library fixture with the platform toolchain (gcc/clang or
  MSVC) and runs the disk and compiled tests through `just test-napi` with
  `KORVID_REQUIRE_C_COMPILER=1`; a missing compiler fails the job instead of
  skipping. The shared-library test registers a `korvid_plugin::Plugin` that
  uses `PluginHost::on_native_assets` to list/read/materialize an `include`d
  library and load it through `NativeLibrary::load`.
- The initial real-package compatibility matrix runs in the `native-matrix`
  CI job via `just test-native-matrix` (opt-in with
  `KORVID_NATIVE_MATRIX=1`; the default gate stays offline). Pinned tarball
  URLs and SHA-512 SRIs live in `crates/cli/fixtures/napi-npm/packages.json`;
  missing tarballs are fetched into `cache/` only when the matrix is enabled.
  It loads `bufferutil@4.3.0` through the built-in `node-gyp-build` shim,
  `@reckona/mreact-router-native-<platform>@0.0.235` through a literal `.node`
  require, and `piper-phonemize-*@1.6.1` through a literal `.node` beside a
  sibling shared library (Windows x64 and Linux x64 glibc) in disk and compiled
  builds. The `bindings` path stays covered by the compiled C fixture because
  packages using that loader normally compile during install and ship no
  prebuilt `.node`.
- Legacy N-API module registration (`napi_module_register` / `NAPI_MODULE`) is
  cached per addon path: the CRT initializer runs only on the first load of a
  library, so a second realm in the same process (reload or a compiled run)
  reuses the registered module pointer instead of reporting a missing
  registration.
- Sibling shared libraries selected with `include` are staged into the addon's
  cache directory with their package-relative paths preserved
  (`NativeAssetFile::materialize_with_package`): packages with multiple native
  assets share an aggregate-digest directory so `$ORIGIN`/`RPATH` and Windows'
  addon-directory search find the library beside the addon. Single-asset
  packages keep the plain per-asset digest cache.
- Host plugins and adapters receive the bundle's admitted assets through
  `HostBuilder::on_native_assets` (Rust) and
  `korvid_plugin::PluginHost::on_native_assets` (plugin ABI v2). The public
  `NativeAssets` view exposes `list`, `read`, `has`, and `materialize`;
  `NativeLibrary` is the audited shared-library loader (`load`, `get`,
  `call_c_string`). The native-fixture conformance test covers a plugin
  listing/reading/materializing an included library and loading it in disk and
  compiled builds.
- Lifecycle script diagnostics: `deps::PackageJson::lifecycle_scripts`
  recognises `preinstall`/`install`/`postinstall`. When a script-built `.node`
  artifact or an `include`/adapter asset is missing, loading fails with
  `LifecycleScriptRequired` naming the scripts (and says Korvid does not run
  package scripts). A package that declares install scripts but ships a
  target-matching prebuilt asset (for example `bufferutil`) still loads.

The existing npm pipeline accepts ESM and a static CommonJS layer and does not
run lifecycle scripts (ADR 026).

Phase 2 is also implemented: `[native.packages]` (`adapter`, `node_api`,
`addons`, `include`) is parsed and validated in `crates/cli/src/manifest.rs`;
`builtin:`/`module:` adapter resolution, built-in version-range checks and
`.node` require diagnostics live in `crates/cli/src/packages.rs`; built-in
adapters are `builtin:utf8-validate` for `utf-8-validate` `^6.0.0`
(`korvid/adapter/utf-8-validate`) and `builtin:bufferutil` for `bufferutil`
`^4.0.1` (`korvid/adapter/bufferutil`). When a package declares a peer as
optional and it is absent from the lockfile, a `require` of that peer resolves
to the matching built-in adapter instead of failing graph resolution. `crates/cli/src/native.rs` selects
assets, validates native binary headers (PE/ELF/Mach-O/WebAssembly) against
the target and computes SHA-256 digests; descriptors travel in `DiskConfig`
and snapshot payload format v2 (`NativeAsset`/`NativeAssetKind`/`NativeTarget`
in `crates/korvid/src/native.rs`), and `Bundle::validate` verifies target and
digest at startup.

Phase 3's first load path is implemented:

- `korvid` has the versioned feature ladder `napi8` → `napi9` → `napi10`
  (`napi8` is the baseline). The stock runner, the CLI's in-process dev/run
  host and the generated plugin host depend on `korvid` with `napi8`.
- The Node-API symbol list (`crates/korvid/napi_exports.txt`) is generated from
  the pinned Node headers and split into `[napi8]`/`[napi9]`/`[napi10]`
  sections (145 / 4 / 6 functions). A build exports the sections up to its
  highest enabled feature; the stock runner and CLI host export the
  145-function Node-API 8 surface on all targets: Windows `.drectve` export
  directives in `crates/korvid/build.rs`, and `--export-dynamic` /
  exported-symbol lists in
  `crates/runner/build.rs`, the generated host crate's `build.rs`, and
  `crates/cli/build.rs` for the CLI binary and conformance-test executables
  (the in-process dev/run host also loads addons).
- `crates/korvid/src/napi/` implements the bridge: an audited `loader.rs`
  boundary (absolute path, explicit Windows DLL search flags, version
  negotiation via `node_api_module_get_api_version_v1`, `napi_register_module_v1`
  and legacy `napi_module_register`), handle scopes, values, properties,
  functions/callbacks, errors, promises, references, wraps/finalizers and
  buffers/typed arrays, externals, dates, BigInt words, detached ArrayBuffers,
  type tags, `napi_run_script`, `napi_define_class` and external memory
  accounting; all 145 Node-API 8 entries are exported. Async work runs its
  execute callback on a worker thread and delivers completion on the realm
  thread; threadsafe functions and callback scopes are implemented with a
  realm-thread pump driven by a 1 ms host timer, and `napi_get_version` reports
  8. `napi_get_node_version` reports Node 20.0.0 for `napi8`, 20.3.0 for
  `napi9` and 22.14.0 for `napi10`, and `napi_get_uv_event_loop` returns
  `napi_generic_failure` with an explanatory message. Node-API 9 symbols
  (`node_api_symbol_for`, `node_api_create_syntax_error`,
  `node_api_throw_syntax_error` and `node_api_get_module_file_name`) are
  implemented behind `napi9`, and the loader records each addon's requested
  version and `file://` module path on the realm environment. Node-API 10
  symbols (`node_api_create_external_string_latin1/utf16`, the three
  `node_api_create_property_key_*` creators and
  `node_api_create_buffer_from_arraybuffer`) are implemented behind `napi10`,
  including the v10 reference-release semantics for all value types and
  threadsafe-function uncaught exceptions dispatched to
  `process.on('uncaughtException')` listeners. The compiled v9/v10 fixtures
  load in disk and compiled builds under `--features napi9`/`--features napi10`
  ([docs/napi-9-10.md](napi-9-10.md)).
  Realm teardown runs environment cleanup hooks, async cleanup hooks,
  the instance finalizer, wrap finalizers and `napi_add_finalizer` records on
  reload, headless drop and app exit; loaded addon libraries stay mapped for
  the process lifetime.
- The built-in `node-gyp-build` shim (`korvid/napi-loader`) is implemented: a
  `node_api = true` package's `require('node-gyp-build')` resolves to the shim
  without needing the loader package's JavaScript, selects the package's
  admitted addon from its virtual root (preferring `.napi.` prebuilds, then
  `build/Release/`, and rejecting ambiguity), and loads it through the bridge
  in both disk and compiled builds. The shim also exports
  `loadPackageAddon(packageName)`, which loads a platform package's admitted
  addon by npm name (`globalThis.__korvid.napiLoadPackage` at runtime; the
  build-time stub records the same `package:<name>` entry in `build_addons`).
  This lets a project adapter for a package whose loader selects an optional
  platform package at runtime (`@napi-rs/image-*`, `@img/sharp-*`) opt each
  platform package into `[native.packages]` with `node_api = true` and load
  the target-matching one through the bridge. The built-in `bindings` shim is
  a generated per-package module (`korvid/napi-bindings/<package virtual
  root>`) that has the package root baked in because the real loader derives
  it from a V8 stack trace; its call argument is ignored and selection uses
  the package's admitted addon. Both shims are registered in `check`,
  `compile` and disk runs, and packages using either loader require the
  `node_api = true` opt-in.
- `node_api = true` packages resolve literal `.node` requires to the selected
  asset's virtual path instead of erroring. `napiLoad` materializes the
  verified bytes into a private digest-keyed cache directory (temporary file +
  atomic rename), creates one `napi_env` per realm, and loads the addon. Disk
  builds call the loader during module evaluation; compiled builds store a
  holder object in the snapshot that the host hydrates after restore and
  before `main`. `process.versions.napi` reports the runner's supported
  version (absent when the feature is off).
- A host plugin whose `korvid` dependency enables no `napiN` feature is
  rejected at project load for `node_api = true` packages with a named
  `napi8` capability error. A network-free conformance test compiles a small C
  fixture addon (skipped when no C compiler is present) and verifies it loads,
  registers and calls back in both disk and compiled builds.

## Summary

“Native package” is used here for an npm package that ships or expects
target-specific executable code: a `.node` addon, a platform-specific package
containing a shared library or executable, a package whose install script
compiles or downloads a binary, or a WASM package with a Node-facing wrapper.
These are not one feature. They have different compatibility costs and need
different answers.

The recommended shape is **target-aware packaging, explicit adapters, and an
optional Node-API bridge**:

1. **Select packages for a target.** Dependency resolution takes a target
   (`os`, `cpu`, `libc`) rather than assuming the host, and optional
   platform-specific packages are selected deterministically per target.
   `korvid build --target` resolves for the target runner.
2. **Never execute package lifecycle scripts.** Install remains in-process and
   offline-capable after caching. A package that only works by running
   `node-gyp`, `prebuild-install`, or a `postinstall` download script is
   unsupported with a named diagnostic, even when its prebuilt addon would be
   N-API compatible.
3. **Support native APIs through explicit adapters.** A package listed in
   `[native.packages]` can map its import specifier to a Korvid adapter:
   built into the runner or supplied by a host plugin. The adapter implements
   the package-compatible API in Rust/WASM/JS. Adapters are still the right
   answer for packages that are not N-API, have a small API surface worth
   implementing natively, or need Korvid-specific behavior.
4. **Offer an optional Node-API bridge for prebuilt `.node` addons.** Korvid
   apps are ordinary desktop apps, not a sandbox. A host plugin can already
   execute arbitrary native code, so there is no security reason to forbid
   N-API. The bridge is optional because of its implementation cost and
   runner/platform footprint, not because native code must be contained. A
   package opts in with `node_api = true`; a runner opts in with the versioned
   `napi8` Cargo feature. The bridge targets Node-API 8 as its baseline; the
   `napi9` feature extends it additively and `napi10` extends it to Node-API
   10. N-API addons
   can then load without a package-specific adapter, while packages whose
   addons use V8/NAN internals remain unsupported.
5. **Package only explicitly requested native assets.** Packages can opt in
   to data files, WASM modules, or target-specific binaries from the package
   store. Assets are verified, target-checked, and carried through the same
   disk/compiled-build paths as other files. The N-API bridge claims only
   `.node` addons for packages that enable it; there is still no generic
   JavaScript `dlopen`/FFI API.

The practical portability ladder is therefore:

| Package shape | Initial answer |
|---|---|
| Pure JS, ESM or static CJS | Existing npm pipeline |
| Portable `.wasm` behind a compatible JS wrapper | Existing `Bytes` assets + Slag WebAssembly, with adapter support for dynamic asset lookup |
| Platform-specific optional package | Target-aware resolution and locking; assets selected for the target |
| Prebuilt `.node` addon using Node-API | Optional `napi8` bridge with package opt-in and runner feature; adapter remains the fallback |
| Prebuilt `.node` addon using V8/NAN or Node internals | Not supported by the N-API bridge; adapter or prebuilt alternative required |
| Shared library or data package | Target assets plus an adapter/host plugin that reads them |
| Package requiring `node-gyp`, `prebuild-install`, or another lifecycle script | Unsupported; diagnostic names the script and suggests a prebuilt package, WASM build, or adapter |
| Command-line tool or `child_process`-based package | Out of scope; a host plugin may expose a specific operation if an app truly needs it |
| Project-specific native extension | Existing `HostPlugin`/`HostBuilder` Rust extension |

## Current model

Relevant existing constraints and seams:

- **Resolver and package metadata**
  (`crates/deps/src/resolve.rs`, `crates/deps/src/package_json.rs`):
  `os`/`cpu` compatibility is checked only for optional dependency paths and
  only against the host platform. A required package with an incompatible
  platform is kept. There is no `libc` model, no build-target parameter, and
  `PackageJson` ignores `libc`, `scripts`, `bin`, `gypfile`, and native
  package metadata such as prebuild fields.
- **Store** (`crates/deps/src/store.rs`): tarballs are integrity-verified and
  extracted into immutable package trees, with traversal and symlink/hardlink
  rejection and Unix mode preservation. No lifecycle scripts run and no
  `.bin` links are created.
- **Package graph** (`crates/cli/src/packages.rs`): the reachable-file graph
  includes JS, JSON, and WASM. Any other file, including `.node`, is
  classified as `FileKind::Bytes`. A literal `require("./x.node")` in a CJS
  package can therefore be rewritten to a bytes default import, while
  `require(expr)` is rejected. Neither outcome is a usable native addon
  contract.
- **Static CJS layer** (`crates/ts/src/cjs.rs`): literal `require("...")`
  becomes an ESM default import; non-literal `require`, `require.resolve`,
  `createRequire`, and loader probing patterns are rejected. This is the main
  reason `node-gyp-build`/`prebuild-install` wrappers fail today.
- **Runtime** (`crates/korvid/src/runner.rs`, `disk.rs`, `host.rs`,
  `prelude.js`): `FileKind` is `Js`, `Json`, `Text`, or `Bytes`; the bundle
  is target-independent; `process.platform`/`process.arch` report the running
  host; `process.versions` only carries `korvid`. There is no `process.dlopen`
  or Node-API surface. WASM is first-class and can be imported as bytes.
- **Slag seams for a bridge**: Slag exposes host objects with
  `HostOps` finalizers and weak-identity hooks, external/array-buffer values,
  a promise/job pump, and an internal V8-like `api` layer (`Isolate`,
  `Context`, `Local`). These are useful building blocks for N-API handles,
  finalizers, buffers, promises, and async completion, but they are not a
  Node-API implementation by themselves.
- **Native extension path today**: `HostBuilder`/`HostPlugin` registers Rust
  globals and built-in ES modules for a host crate. Dynamic `cdylib` loading
  exists only as the dev-only plugin path (ADR 024) and is not a package
  loader.
- **Execution parity** (ADR 016/017): disk `dev`/`run`/`test` and compiled
  `build` must see the same resolved imports and selected files. Any native
  asset selection must follow this same rule.

## Goals

- Resolve and install platform-specific npm packages for a chosen target
  without a Node, npm, pnpm, or package-manager process, and without changing
  the lockfile merely because the host changed.
- Make native-package failures actionable: state whether the problem is
  platform selection, a lifecycle script, a missing adapter, a target
  mismatch, or an unsupported `.node` load.
- Give applications a supported path to native functionality through
  Korvid-native adapters and, when enabled, an N-API bridge that can load
  prebuilt `.node` addons.
- Keep native assets opt-in, integrity-checked, target-checked, and absent
  from the JavaScript module surface unless an adapter or the N-API bridge
  deliberately exposes an API.
- Preserve `check`/`build` and disk-execution parity and keep
  `korvid install` the only network command.
- Keep the N-API bridge behind a runner feature and package opt-in so a
  runner can be built without it and packages without N-API need no bridge.

## Non-goals

- Running `npm`/`pnpm`/`node`, `node-gyp`, `prebuild-install`, or package
  lifecycle scripts during install, build, dev, or test.
- Loading V8/NAN addons or addons that depend on Node/V8 internals. The
  optional bridge targets the stable Node-API ABI only.
- Exposing a generic JavaScript `dlopen`/FFI API or `process.dlopen`. The
  N-API bridge is a typed compatibility layer, not a general FFI surface.
- Implementing `child_process`, spawning package `.bin` tools, or providing a
  package CLI runner at app runtime.
- Cross-compiling native packages from source. Prebuilt target artifacts are
  selected; compilation remains external.
- Full API parity for every native npm package. An adapter covers the API
  surface an app actually uses, and the bridge covers the N-API surface
  exercised by supported packages; both report unsupported calls explicitly.
- Replacing the existing `HostPlugin` escape hatch for project-specific Rust
  code.
- Sandboxing native code. Korvid apps are trusted desktop applications; a
  native adapter, N-API addon, or host plugin has the same native trust as the
  rest of the process.

## Proposed architecture

```mermaid
flowchart TD
    KT["korvid.toml\n[dependencies] + [native.packages]"] --> R["crates/deps resolver\ntarget-aware"]
    KL["korvid.lock v1\nplatform constraints"] --> R
    TGT["Target\nhost or build --target"] --> R
    R --> SEL["Selected package closure\noptional packages per target"]
    SEL --> INST["korvid install\nstore + verify\ntarget downloads"]
    INST --> STORE["Korvid global store\nimmutable package trees"]
    STORE --> GRAPH["package graph\nJS + native assets"]
    GRAPH --> CHECK["korvid check / build"]
    GRAPH --> DISK["KORVID_DISK_CONFIG\nrun / dev / test"]
    CHECK --> SNAP["Slag snapshot + native asset section"]
    DISK --> RUN["GPUI runner\nadapters + optional N-API bridge"]
    SNAP --> RUN
    ADAPTER["built-in or host-plugin adapter\nRust/WASM/JS API"] --> RUN
    ADDON["prebuilt .node addon"] --> BRIDGE["N-API bridge\nnapi8 runner feature"]
    BRIDGE --> RUN
```

The two planes are deliberately separate:

| Plane | Responsibility |
|---|---|
| Package and asset plane | Target selection, lockfile determinism, store integrity, package-file reachability, native asset packaging. |
| Execution plane | Adapters registered by the runner or a host plugin, plus the optional N-API bridge. Adapters expose a package-compatible API; the bridge maps Node-API calls to Slag values and jobs. |

The N-API bridge is an optional execution path: it is compiled behind a
runner feature and activated only for packages that opt in with
`node_api = true`. It is not a generic FFI surface. Adapters remain the path
for packages that are not N-API, need a narrower/faster API, or cannot be
loaded by the bridge.

## Target model and resolution

Introduce a shared target description in the dependency core, for example:

```text
Target {
    triple: "x86_64-pc-windows-msvc",
    os: "win32",
    cpu: "x64",
    libc: None,
}
```

`Target` is derived from the build target for `korvid build --target`, and
from the running target for `install`, `check`, `dev`, `run`, and `test`
unless a target is passed explicitly. npm platform matching is the existing
conservative `os`/`cpu` rule plus `libc`:

- absent or empty list permits the target;
- `!value` excludes it;
- otherwise at least one positive entry (or `any`) must match.

Rules:

1. **Optional packages** are skipped for an incompatible target, with a
   deterministic warning naming the package and the reason.
2. **Required packages** with incompatible `os`, `cpu`, or `libc` are an
   error naming the target. This fixes the current behavior where a required
   package is kept regardless of platform.
3. **Platform package selection happens in the resolver**, not in package JS.
   Packages such as `@esbuild/win32-x64`, `@img/sharp-win32-x64`, or
   `fsevents` are ordinary optional dependencies with platform fields.
4. **The JS snapshot stays target-independent.** The runner's
   `process.platform`, `process.arch`, and `process.versions.korvid` continue
   to describe the runner. Target selection affects which package assets are
   available and which platform packages are locked/installed, not how JS is
   compiled.
5. **`libc` is added to `PackageJson`** and to registry metadata consumed by
   the resolver. `scripts`, `bin`, `gypfile`, and known prebuild metadata are
   parsed only to produce diagnostics; they never enable execution.

For a target with no matching selection, `check`/`build` should say which
optional package was skipped rather than reporting a generic missing import.
A package that is required but only ships a binary for another platform is a
target error, not a request to compile it.

## Lockfile and install

`korvid.lock` stays at `lockfileVersion: 1` until `v0.1.0` is tagged, and
becomes **target-independent and platform-complete** as a pre-release schema
extension:

- Every optional package in the resolved graph is recorded, including
  packages that do not match the current target, with its `os`, `cpu`,
  `libc`, `optional`, and `dev` metadata. The fields are added to v1 now;
  after `v0.1.0` is tagged, an incompatible schema change needs a version
  bump.
- The root dependency maps remain the reason a re-resolve is required. A
  target change does not rewrite the lockfile.
- Platform selection is a pure function of the lockfile and the requested
  target, so CI on different hosts can use the same committed lock.

Illustrative shape (only the new fields are emphasized):

```json
{
  "lockfileVersion": 1,
  "root": {
    "dependencies": { "sharp": "^0.33.0" },
    "devDependencies": {}
  },
  "packages": {
    "sharp@0.33.5": {
      "name": "sharp",
      "version": "0.33.5",
      "resolved": "https://registry.npmjs.org/sharp/-/sharp-0.33.5.tgz",
      "integrity": "sha512-...",
      "dependencies": { "@img/sharp-win32-x64": "0.33.5" },
      "optional": false,
      "os": null,
      "cpu": null,
      "libc": null
    },
    "@img/sharp-win32-x64@0.33.5": {
      "name": "@img/sharp-win32-x64",
      "version": "0.33.5",
      "resolved": "https://registry.npmjs.org/@img/sharp-win32-x64/-/sharp-win32-x64-0.33.5.tgz",
      "integrity": "sha512-...",
      "dependencies": {},
      "optional": true,
      "os": ["win32"],
      "cpu": ["x64"],
      "libc": null
    }
  }
}
```

Install behavior:

| Command | Behavior |
|---|---|
| `korvid install` | Resolve the target-independent lock, download and extract packages selected for the host target. |
| `korvid install --target <triple>` | Download and extract packages selected for that target; useful before a cross-build. |
| `korvid install --offline` | Same selection rules, using only cached metadata and stores. |
| `korvid install --all-targets` | Populate the store for every platform branch in the lock. Optional convenience; not required for deterministic builds. |
| `korvid build --target <triple>` | Requires the target-selected packages in the store; otherwise fails with `run korvid install --target ...`. |
| `korvid check --target <triple>` | Validates the target selection and assets without writing the snapshot. |

Optional package download/integrity failures remain skippable only when every
path to that package is optional. A package selected for an app import or an
adapter/N-API requirement is required and must fail clearly.

The pnpm store importer and archive extraction rules are unchanged. Lifecycle
scripts are never run. The absence of symlink/hardlink extraction is
acceptable for prebuilt package layouts; a package whose working tree depends
on package-manager links is not a supported runtime input.

## Manifest: opting into native packages

Native handling is opt-in per package. Presence in `[native.packages]` is the
allowlist. A package entry can choose one execution path, or only package
assets for a host plugin:

```toml
[dependencies]
"better-sqlite3" = "^11.0.0"
"some-adapter-package" = "^1.0.0"

[native.packages."better-sqlite3"]
# Load the package's target-matching .node addon through the N-API bridge.
node_api = true

# Optional: pin the addon candidates when the wrapper uses a loader package.
# Paths are package-relative and target-checked at build time.
addons = ["build/Release/better_sqlite3.node"]

[native.packages."some-adapter-package"]
# Bind the package import specifier to an adapter instead of the package's
# own JavaScript entry.
adapter = "builtin:sqlite"

# Optional: extra files from this package's immutable store tree that the
# adapter or bridge needs. Glob patterns are package-relative.
include = ["data/**"]
```

Execution choices:

- `node_api = true` keeps the package's JavaScript entry and allows literal
  `.node` requires (and supported loader shims) to call the N-API bridge.
  The runner must be built with the `napi8` feature (or a later `napiN`
  feature that implies it); otherwise `check` and `build` fail with a
  runner-capability diagnostic. The package's own JavaScript wrapper still
  runs through the normal ESM/static-CJS pipeline.
- `adapter = "builtin:<id>"` selects an adapter compiled into the runner (the
  stock runner advertises the adapter IDs it contains). The adapter supplies a
  JS module and, when needed, native host functions, and replaces the
  package's JavaScript entry.
- `adapter = "module:<project-relative path>"` selects a project JS adapter
  module. The module can import host-plugin modules registered by a
  `HostPlugin`, or use only JS/WASM when the implementation is portable.
- Omitting both is valid when a host plugin consumes packaged assets directly.
  It does **not** enable loading the package's `.node` entry.

`addons` is optional with `node_api = true`. It narrows selection to the named
files and is the explicit fallback when a package's wrapper uses a loader that
cannot be statically followed. Without `addons`, target-matching `.node` files
from the package are candidates for direct literal requires and the built-in
loader shims. The known `node-gyp-build` and `bindings` loaders map to built-in
shims when the consuming package opted into `node_api`; `bindings` resolves to
its per-package shim with the package's virtual root baked in. An unknown
dynamic loader pattern still fails and requires an adapter or a smaller
supported package entry point.

Rules:

- The package must appear in `korvid.lock` (it may be a direct or transitive
  dependency, including a selected optional platform package). An entry for
  an unknown package is an error.
- Unknown keys in `[native.packages.*]` are manifest errors, matching the
  strict manifest style.
- `adapter`, `node_api`, and `addons` are mutually exclusive with the wrong
  execution mode: `addons` requires `node_api = true`, and `adapter` cannot be
  combined with `node_api` or `addons`.
- `adapter` plus a `[modules]` alias for the same bare specifier is a
  contradiction and is rejected. For `node_api`, the package entry remains
  the importer, but literal `.node` resolution and loader shims take priority
  over treating a `.node` file as a module. Resolution order is:
  built-ins → explicit module/native adapters → `[modules]` aliases → package
  import table → host modules → relative paths → native addon bridge for
  opted-in packages.
- Built-in adapters declare the package version ranges they implement. A
  locked version outside those ranges fails `check` with both ranges named.
  A `module:` adapter has no automatic range check; the adapter is project
  code and owns that compatibility. Loader shims similarly declare the
  package versions they emulate.
- If a package is imported but not in `[native.packages]`, its JS entry is
  resolved normally. If that execution reaches a `.node` file, the CJS/JS
  layer reports an unsupported native load and points at `[native.packages]`;
  it must never silently turn the binary into a bytes import.
- A package with lifecycle scripts is not automatically rejected at install
  time. It is rejected at the point where its script-produced artifact would
  be needed, with the script names named. `node_api = true` can load an
  already-present prebuilt addon, but does not make a script-produced artifact
  appear.

## Native asset selection and validation

Only packages listed in `[native.packages]` can contribute native assets. For
such a package, the graph selects:

- for `node_api = true`, target-matching `.node` addon candidates (or the
  explicit `addons` paths) and the package files needed to reach them;
- files matching the adapter's declared asset patterns (for built-in
  adapters), and
- files matching the manifest's `include` globs for that package.

No automatic sweep of every `.node` in every dependency is performed.
`include` may name `.node`, shared libraries, executables, data, or WASM, but
adapter-only files stay opaque package assets. Static `.wasm` imports continue
to use the existing `FileKind::Bytes`/`WebAssembly` path rather than this
table. A `node_api` addon is a native module candidate, not a JS module or a
`Bytes` import.

Every selected binary is checked before it enters a bundle:

| Format | Recognition | Target validation |
|---|---|---|
| Windows PE | `MZ`, `PE\0\0`, COFF machine | x64/arm64 matches target; DLL vs EXE recorded |
| ELF | `\x7fELF`, class, endianness, `e_machine` | x86_64/aarch64 matches target; `ET_DYN`/`ET_EXEC` recorded |
| Mach-O | thin and fat magic, CPU type | accepted only when the target slice is present |
| WebAssembly | `\0asm` | portable; no native target requirement |

Validation is by file contents, not extension. A listed `.node` that is not a
loadable binary format, a DLL tagged as an executable, or a binary for the
wrong architecture is a `check`/`build` error naming the package, virtual
path, detected format, and expected target. `libc` is selected from package
metadata and target metadata; binary-only inspection does not promise a
reliable libc inference.

Path handling stays inside the package root: canonical POSIX paths only,
regular files only, no symlinks, no `..`, and no escape from the virtual
package prefix. Asset order is deterministic (sorted by virtual path), and
each asset records the SHA-256 digest of its bytes. The package's lockfile
integrity remains the outer trust anchor.

A literal `require("./addon.node")` is:

- for a package with `node_api = true`, a bridge call that loads the
  target-matching addon and returns its CommonJS exports (the default export
  for ESM import);
- for any other package, a named error explaining `node_api` and adapters. It
  is never a bytes import.

Loader shims (`node-gyp-build`, `bindings`) follow the same rule: they may
select only `.node` candidates already admitted by the consuming package's
`node_api` config. Arbitrary `.node` paths, computed loader results outside
the package, and V8/NAN-only addons remain errors.

## Packaging and runtime contract

Add a `NativeAsset` descriptor shared by disk configs and compiled snapshots:

```text
NativeAsset {
    path: "node_modules/.korvid/better-sqlite3@11.0.0/node_modules/better-sqlite3/...",
    package: "better-sqlite3@11.0.0",
    kind: NodeAddon | DynamicLibrary | Executable | Data | Wasm,
    target: Option<Target>,
    digest: sha256,
    bytes: ... // embedded in a build, or an absolute store path for disk runs
}
```

- **Disk execution** (`DiskConfig`) carries the same descriptors with the
  extracted store path and digest. `Bundle::validate` verifies the target and
  digest before a host adapter or the N-API bridge can read the bytes.
- **Compiled builds** add an optional native-asset section to the payload next
  to the file table and compiled program. The snapshot file table stays
  unchanged; native assets are not `FileKind` entries and cannot be imported
  as JS. Payload format v2 carries the section; v1 payloads remain readable.
  A payload with target-specific assets is target-specific, so the old
  “payload is always target-independent” statement applies only to payloads
  with no native assets.
- **Startup** checks the asset target against the runner's target. A mismatch
  is a startup error naming the asset and both targets, not a crash.
- **`NativeAssets`** is the public Rust-side view with `list`, `read`, `has`,
  and `materialize` (where an adapter needs a filesystem path). It is stored on
  `Bundle`/`Shared`; host code obtains it in `HostBuilder::on_native_assets`
  and plugin crates receive `PluginNativeAssets` from
  `PluginHost::on_native_assets` (the handle is valid for that hook only). A
  project JS module does not get raw paths unless an adapter's JS bridge
  deliberately exposes a narrow, API-specific operation. `node_api` addons use
  the same descriptor store but are handed to the bridge only after the
  package/config opt-in is checked.
- **Materialization** writes to a private app cache directory keyed by app
  identity and asset digest, using temporary files and atomic rename. The
  directory is owner-only; files are verified against the digest before use.
  Loading never searches `PATH`, the current directory, or an npm package
  tree directly. On Windows a `LoadLibraryEx` call uses an explicit load
  directory and only the system directory fallback; on Unix `dlopen` uses the
  materialized absolute path. Assets of the same package are staged together
  under an aggregate-digest directory so sibling shared libraries are adjacent
  to the addon at the package-relative layout. This loader boundary is a small
  audited module with a scoped `unsafe` allowance, like ADR 024's plugin loader.
  `NativeLibrary` exposes it to adapters (`load`, `get`, `call_c_string`).
  Adapters implemented as Rust crates linked into the runner do not need it;
  the N-API bridge and shared-library adapters do.

### Adapter contract

An adapter is a package-specific implementation, not a generic N-API bridge:

- It declares the package name and supported version range, the assets it
  requires, and the JS module source or host module it exposes.
- It registers a JS API compatible with the subset of the package it
  implements. Unsupported methods throw a named error that includes the
  package, method, and adapter ID.
- It may use Rust libraries linked into the runner/host, packaged data,
  packaged WASM, or (behind the audited loader) a packaged shared library.
- It must not run package lifecycle scripts or load an undeclared file.
- It owns any native state for the realm. On dev reload, adapter
  registrations are re-created through the existing `HostFactory` path;
  native assets and native libraries are process-global, so a change to a
  native asset or adapter is a process restart, not an in-place hot update.

Built-in adapters follow the existing built-in-module pattern (compare
`"korvid/react"`): a built-in JS module plus native host functions.
`adapter = "builtin:sqlite"` maps `"better-sqlite3"` to that module instead
of the package entry. The native implementation is Rust compiled into the
runner, so no `.node` extraction or loading is required for the standard
adapter path.

Third-party adapters are a `HostPlugin` plus a project JS module mapped with
`adapter = "module:src/adapters/sqlite.js"`. The plugin registers host
functions/modules as it already does and can use `on_native_assets` to
materialize included shared libraries and load them with `NativeLibrary` (or
its own loader). Compiled builds keep the existing host-module placeholder
rule (named exports; no namespace/star host imports unless that limitation is
addressed separately), and adapter JS should import named host functions.

### Optional Node-API bridge

The bridge is a **runner feature**, not a package adapter. The `korvid` runner
compiles it behind versioned Cargo features: `napi8` is the baseline, and
`napi9`/`napi10` are additive ladders (`napi9` implies `napi8`, `napi10`
implies `napi9`); both `napi9` and `napi10` are implemented. There is no
unversioned `napi` feature;
the feature name states the guaranteed Node-API surface. Official stock
runners include `napi8`; a custom host plugin build can enable or omit it
explicitly. A runner without the required feature rejects a `node_api = true`
package at `check`/`build` with a named runner-capability error. This feature
gate exists for build size, version clarity, platform support, and
accidental-loading control; it is not a security boundary.

The bridge implements the stable Node-API C ABI for prebuilt addons:

- **ABI surface:** export the complete Node-API 8 surface (145 `napi_*`
  entry points) first, including value creation/conversion, properties,
  functions/classes, exceptions, references and scopes, buffers/typed arrays,
  external values, promises, async work, threadsafe functions, finalizers, and
  environment cleanup. `napi_get_version` reports 8. A missing symbol or
  unimplemented entry point fails with its name and `napi_*` function; it is
  never a silent no-op.
- **Environment and handles:** one `napi_env` per live realm. `napi_value` is
  a handle-table index with handle scopes that release entries at scope close;
  persistent `napi_ref` entries root Slag values through the host's root
  tracking. Object identities, weak references, and finalizers use Slag's host
  object/GC hooks rather than a parallel GC. The internal `api` layer
  (`Isolate`/`Context`/`Local`) and host-object callbacks are the intended
  seams; the bridge must not reach through Slag internals that bypass GC or
  realm checks.
- **Primitive and promise mapping:** strings, numbers, bigints, arrays,
  objects, functions, symbols, typed arrays and buffers map to Slag values;
  `napi_create_promise` and reactions use Slag promise capabilities and jobs.
  `process.nextTick`/microtask ordering follows the existing job pump.
- **Threads and async work:** JavaScript is entered only on the realm's UI
  thread. `napi_create_async_work` runs its execute callback on a worker
  thread and posts its completion to the realm job queue; completion callbacks
  and `napi_threadsafe_function` calls are drained on the realm thread.
  `napi_env` is invalid off-thread except where the N-API contract explicitly
  permits a threadsafe call. The bridge must return a named error or abort
  safely rather than calling into Slag from a worker thread.
- **Loading and symbol delivery:** a `.node` addon is materialized from the
  verified asset table into the private cache directory, then loaded with the
  audited loader. The `napi_*` symbols are exported from the runner executable
  itself on all targets, so node-gyp's delay-load hook and napi-rs's
  current-image lookup both find them (see the resolved research section
  below). Linux/macOS use dynamic export lists and Windows uses a generated
  `.def` file; addons that directly import `node.exe` without the delay-load
  hook are rejected at load with a named diagnostic.
- **Module mapping:** `napi_register_module_v1` returns the addon's exports
  object. A literal `require("./addon.node")` returns that object as the
  CommonJS default export; ESM default import gets the same value. There is no
  named-export synthesis from an addon. The `node-gyp-build` and `bindings`
  shims select only the package's admitted addon candidates and call the same
  loader. A wrapper using an unrecognized dynamic loader fails with a diagnostic
  (use an adapter or a package entry point with a supported loader).
- **Lifecycle:** native libraries are process-global and are not unloaded
  while the process lives. A realm reload creates a new `napi_env` and runs
  addon initialization again; addons that keep global state across module
  initialization may not tolerate a second environment. The conservative rule
  is that a project with active `node_api` addons uses a process restart for
  dev reload unless the addon is known to support multiple environments. A
  changed addon asset always restarts.
- **`process` compatibility:** expose `process.versions.napi` as the runner's
  supported Node-API version (`"8"` for the v8 baseline; `"9"`/`"10"` with the
  higher features), plus the bridge version. Do not claim a full Node version by
  default; if wrappers gate on `process.versions.node`, use the explicit
  compatibility tuple controlled by `napi_get_node_version`. `process.dlopen`,
  `require.extensions` and Node's internal loader hooks remain absent.

The load path is:

```mermaid
sequenceDiagram
    participant JS as Package JS
    participant Resolver as Korvid module loader
    participant Bridge as N-API bridge
    participant Addon as .node addon
    JS->>Resolver: require("./addon.node")
    Resolver->>Bridge: verify package opt-in + target
    Bridge->>Addon: materialize and load
    Bridge->>Addon: napi_register_module_v1(env)
    Addon-->>Bridge: exports object
    Bridge-->>Resolver: addon exports
    Resolver-->>JS: CommonJS default export
```

This bridge is not a generic `dlopen` API: JavaScript cannot choose an
arbitrary path or call a native symbol. Only admitted `.node` addons, through
the N-API ABI, are loaded.

## Resolved Node-API research questions

### Windows symbol delivery

There is no need for a separate `node.exe` or a DLL shim for the mainline
cases:

- **node-gyp addons** link `node.lib` and `delayimp.lib` and, by default
  (`win_delay_load_hook: true`), delay-load the host executable. Node-gyp's
  `win_delay_load_hook.cc` intercepts the load and returns
  `GetModuleHandle(TEXT("libnode.dll"))` if loaded, otherwise
  `GetModuleHandle(NULL)` — the current process image. This is the mechanism
  that lets a node-gyp addon work when Node's executable is renamed or renamed
  again by an embedder.
- **napi-rs addons** default to `napi-sys`'s `dyn-symbols` feature. On
  Windows/MSVC its `find_node_library` probes `libloading::Library::this()`
  first (the current process image), then an already-loaded `libnode`/`node`,
  then loads one. If a symbol is missing, `napi-sys` substitutes a stub that
  logs `Node-API symbol ... has not been loaded` and fails the call; exporting
  the complete baseline surface avoids that path.
- Therefore the cross-platform answer is: **export the N-API C symbols from
  the runner executable itself** (and from any generated host-plugin runner
  that embeds a static `korvid`). Windows uses a generated `.def` export list
  (`/DEF:...`); Linux uses a dynamic export list (`--export-dynamic` or a
  version script); macOS uses an exported-symbol list. The bridge object must
  be anchored so the linker retains every exported entry point even when Rust
  code never references it. This also avoids a second DLL/`libnode.dll` shadow
  and matches how napi-rs and node-gyp addons both look up the host image
  first.
- **Addons that do not use the delay-load hook** and import `node.exe`
  directly are a different case: the Windows loader will look for a module
  named `node.exe` and fail even if `korvid.exe` exports the symbols. Those
  addons need an adapter or a rebuilt binary; the loader reports the exact
  import/module rather than trying to install a fake `node.exe`. The same
  unsupported class includes addons that use V8/NAN or libuv symbols beyond
  Node-API.

This removes the previous platform symbol-delivery unknown. The remaining
Windows work is mechanical (export list generation, retention, and loader
error mapping), not an open design question.

### First N-API target and function coverage

Target **Node-API 8** first. In Node's headers `NAPI_VERSION` defaults to 8
when an addon does not define a higher version, and 8 is the strict superset of
v1–v7 supported by every modern Node LTS. Most toolchains and packages are
built for it: napi-rs's default feature set is the lower `napi4` baseline
(higher versions are opt-in), while node-gyp/node-addon-api packages commonly
use the default or an explicit version up to 8. The bridge reports
`napi_get_version() == 8`.

The v8 shape is exactly the `NAPI_VERSION <= 8` surface of Node's
`js_native_api.h` and `node_api.h`: **145 exported functions** across seven
groups:

| Group | Count | Representative functions |
|---|---:|---|
| Errors, status, fatal handling | 10 | `napi_get_last_error_info`, `napi_throw*`, `napi_is_exception_pending`, `napi_fatal_error` |
| Primitive/value creation, conversion, coercion | 33 | `napi_create_*`, `napi_get_value_*`, `napi_typeof`, `napi_coerce_to_*`, `napi_strict_equals` |
| Objects, properties, arrays, functions, callbacks | 23 | `napi_get/set_property`, `napi_define_properties`, `napi_call_function`, `napi_get_cb_info`, `napi_define_class` |
| External values, references, scopes, finalizers, type tags | 20 | `napi_wrap`/`unwrap`, `napi_create_reference`, `napi_open_handle_scope`, `napi_add_finalizer`, `napi_type_tag_object` |
| Buffers, typed arrays, DataView | 17 | `napi_create_arraybuffer`, `napi_get_buffer_info`, `napi_create_typedarray`, `napi_create_dataview`, `napi_detach_arraybuffer` |
| Promises, async work, threadsafe functions, lifecycle | 24 | `napi_create_promise`, `napi_create_async_work`, `napi_make_callback`, `napi_create_threadsafe_function`, cleanup hooks |
| Module/version/script/date/bigint/misc | 18 | `napi_get_version`, `napi_get_node_version`, `napi_run_script`, `napi_create_bigint_*`, `napi_object_freeze`/`seal` |

The exact symbol list should be generated from the pinned Node headers rather
than hand-maintained; an unchecked export list will drift.

Implementation policy for the v8 baseline:

- **Version negotiation:** call the addon's optional
  `node_api_module_get_api_version_v1` export if present (the `NAPI_MODULE_INIT`
  macro defines it); default to 8 when absent. Reject an addon requesting >8
  with its requested version named. `napi_get_version` reports 8.
- **`napi_get_node_version`:** return a configurable compatibility tuple
  rather than pretending to be a full Node implementation. While the bridge
  is v8, a conservative default is Node `20.0.0` (the first Node 20 release,
  whose highest Node-API is 8); expose an explicit override for packages that
  gate features on a newer version. This is a compatibility report, not a
  promise of Node's non-N-API APIs.
- **`napi_get_uv_event_loop`:** no libuv event loop exists, so the symbol must
  exist but return `napi_generic_failure` with an extended error message.
  Addons that require direct libuv access use the adapter path instead.
- **`napi_module_register`:** keep the deprecated symbol for older addons and
  map it to the same module initialization path.
- **Deferred surface:** Node-API 9 adds `node_api_symbol_for`,
  `node_api_get_module_file_name`, `node_api_create_syntax_error`, and
  `node_api_throw_syntax_error`; Node-API 10 adds
  `node_api_create_buffer_from_arraybuffer`, the two external-string creators,
  and three property-key creators (plus a reference-semantics change for all
  value types). Do not report 9/10 until those symbols and semantics are
  implemented. [docs/napi-9-10.md](napi-9-10.md) records the symbol list, the
  version-gated semantics and the implementation order.

### Loader-wrapper consequence

`node-gyp-build` resolves `build/Release/*.node` and `prebuilds/<platform>-<arch>`
by combining `fs.readdirSync`, `path`, `process.versions`, and a dynamic
`require`. It cannot run through the static CJS layer unchanged; its built-in
shim does the same selection from the package graph (ignoring ABI-specific
files when a `napi` tag is present) and calls the bridge. `bindings` derives
its module root from a V8 stack trace, so Korvid resolves it to a generated
per-package shim (`korvid/napi-bindings/<package virtual root>`) that has the
package root baked in and then selects from the same admitted candidates. This
is a loader shim, not a prerequisite for literal `.node` requires or
`node-gyp-build` packages.

## Trust, capabilities, and loading rules

Korvid apps are ordinary desktop applications, not a sandbox. The JS
capability system governs bundled JavaScript APIs (`fs`, `net`, `storage`),
not native code. A Rust adapter, an N-API addon, or a host plugin runs with
the same native trust as the rest of the process. `[native.packages]`,
`node_api = true`, and the runner feature are **build and compatibility gates**,
not a containment boundary.

What still matters operationally:

- **Explicit opt-in:** only packages named in `[native.packages]` can package
  native assets. `node_api = true` additionally admits the package's `.node`
  addons; a runner without the required `napiN` feature refuses them.
- **Not a generic FFI API:** JavaScript cannot call `dlopen`/`LoadLibrary`,
  use `process.dlopen`, or load an arbitrary path. The bridge loads only
  admitted `.node` files through Node-API; adapters are registered Rust/JS
  modules. Project-specific native code uses the existing host-plugin path.
- **No install-time code:** lifecycle scripts never run. Prebuilt artifacts
  are parsed and target-checked without execution. `check`/`build` never run
  package code; `dev`/`run` execute adapters and loaded addons when the app
  runs.
- **Integrity and target checks:** tarball SRI, immutable store trees,
  per-asset digest, and target checks apply before an adapter or the bridge
  receives bytes or a path.
- **Contained paths:** no `PATH` search, no package-relative dynamic loader
  search, no symlink following, owner-only materialization. Platform loader
  search rules are fixed by the audited loader, not by package content.
- **Supply chain:** a valid integrity hash proves the bytes are the package's
  bytes, not that they are safe. Built-in adapters and the bridge are part of
  Korvid; loaded npm addons and third-party plugins are trusted native
  dependencies chosen by the project.
- **Diagnostics:** active `node_api` packages and adapters are reported by
  `korvid check`, including the fact that they execute native code outside the
  JS capability policy; `korvid doctor` reports runner Node-API capabilities.
  This is informational, not a promise of isolation.

## Cross-platform builds and signing

- `korvid build --target` already selects a runner for the target. That target
  now also drives package resolution and native asset selection. A build
  must not embed a Windows addon into a Linux runner.
- Building for a non-host target requires `korvid install --target` (or
  `--all-targets`) first. This is an explicit store pre-population step, not
  an implicit download during build.
- A target with no selected native asset for an adapter that declares one, or
  no target-matching `.node` for a `node_api` package, is a build error naming
  the requirement and target.
- Platform signing is implemented by [ADR 028](adr/0028-platform-signing.md):
  `korvid build` signs the final `[runner][payload][footer]` file after
  writing it (macOS ad-hoc by default or a Developer ID identity with default
  hardened-runtime/JIT/library-validation entitlements; Windows opt-in
  Authenticode via `signtool` and an environment password; Linux unsigned).
  Rust adapters compiled into the runner inherit the runner signature. N-API
  addons and adapter-loaded shared libraries keep their original bytes and
  upstream signatures; macOS's default `disable-library-validation`
  entitlement lets extracted addons load, while re-signing embedded
  third-party binaries and macOS app bundles/notarization remain follow-up
  packaging work. Windows SmartScreen evaluates extracted binaries separately.
  This extraction cost is part of supporting the N-API bridge; adapters
  linked into the runner avoid it. The audited loader must use the
  materialized directory explicitly and must not inherit package-controlled
  search paths.
- The selected runner must include the required `napiN` feature when any
  package enables it. For a cross-target build, the CLI checks the embedded
  runner's capabilities; a custom host plugin must enable the feature in its
  `korvid` dependency.
- Fat Mach-O files are accepted only when the target slice is present. If a
  platform needs the slice thinned or re-signed, that is a packaging step, not
  a runtime fallback.

## CLI workflow and diagnostics

No new top-level command is needed:

| Command | Native behavior |
|---|---|
| `korvid install` | Target-aware lock/store population; no scripts. |
| `korvid install --target <triple>` | Populate packages for a build target. |
| `korvid check` / `--target` | Validate selections, adapters, asset paths, formats, and target compatibility; never execute package code. |
| `korvid build --target` | Embed selected assets and check target; fail if deferred install is needed. |
| `korvid dev` / `run` / `test` | Use the host target and registered adapters; native changes restart. |

Diagnostics should be distinguishable and actionable:

| Situation | Message shape |
|---|---|
| Required package excludes target | `package `fsevents@2.3.3` supports `darwin`; target `x86_64-pc-windows-msvc` is not supported` |
| Optional package skipped | `optional package `@img/sharp-linux-x64@...` skipped for target `...` (`os` mismatch)` |
| Package not listed in `[native.packages]` reaches a `.node` | `package `x` loads native addon `build/Release/x.node`; add `node_api = true` or an adapter in `[native.packages]`` |
| Runner lacks the bridge feature | `package `x` requires the `napi8` (or later) runner feature; this runner was built without it` |
| Lifecycle script is required | `package `x` declares `install`/`postinstall`; Korvid does not run package scripts; use a prebuilt package, WASM build, or adapter` |
| Wrong architecture/format | `native asset `...` is PE x64, expected ELF aarch64 for target ...` |
| Missing target assets | `adapter `builtin:sqlite` for `better-sqlite3@11.0.0` needs `...` for target ...; run `korvid install --target ...`` |
| Adapter/version mismatch | `adapter `builtin:sqlite` supports `better-sqlite3` `^11`; `korvid.lock` pins `10.0.0`` |
| Unrecognized loader or unsupported addon | `package `x` uses an unsupported native loader; declare `addons` or use an adapter` / `addon `...` imports missing symbol `napi_...`; this addon may require V8/NAN internals` |
| Addon needs a newer Node-API | `addon `...` requests Node-API 9; this bridge supports Node-API 8` |
| Addon hard-imports `node.exe` | `addon `...` imports `node.exe` directly without a delay-load hook; rebuild it against the N-API baseline or use an adapter` |
| Runtime target mismatch | `asset `...` targets `x86_64-pc-windows-msvc` but this runner is `aarch64-pc-windows-msvc`` |
| Digest mismatch in disk bundle | `native asset `...` failed SHA-256 verification` |

## Tests and validation gates

All tests must be network-free and must not execute untrusted npm binaries.

- **Unit**
  - target parsing/matching for `os`/`cpu`/`libc`, including negation and
    `any`;
  - lockfile serialization/determinism, optional platform entries retained
    across targets, and target selection derived from a lock;
  - manifest parsing and rejection of unknown `[native.packages]` keys,
    duplicate adapter aliases, and missing lock entries;
  - binary header recognition for synthetic PE/ELF/Mach-O/WASM fixtures and
    wrong-target rejection;
  - path containment and symlink rejection for include globs;
  - asset digest computation and deterministic ordering.
- **Conformance**
  - fixture packages with optional platform packages (`win32/x64`,
    `linux/x64`, `darwin/arm64`) resolve, lock, and install per target from a
    fake registry and checked-in tarballs;
  - the same `korvid.lock` validates on every target;
  - `check`/`build` and disk config produce the same native asset selection;
  - a listed package's `include` asset appears in both paths with the same
    virtual path/digest;
  - a WASM asset package continues to work through existing `Bytes` imports;
  - an adapter module resolves instead of the npm package entry.
- **Negative**
  - required package with incompatible platform;
  - a `.node` reachable without `[native.packages]` or an adapter;
  - a package with lifecycle scripts and no adapter/prebuilt target;
  - missing target asset in the store;
  - wrong architecture header and target mismatch at startup;
  - digest mismatch in a disk bundle;
  - adapter version outside the declared range;
  - `[modules]` and `[native.packages]` adapter conflict.
- **Runtime adapter tests**
  - the native-fixture conformance test registers a `korvid_plugin::Plugin`
    that lists/reads/materializes an included shared library through
    `PluginHost::on_native_assets` and loads it with `NativeLibrary`, in disk
    and compiled builds;
  - exercise a built-in adapter's JS API against a real Rust implementation
    where practical (for example a SQLite-backed API), without touching npm
    `.node` files.
- **N-API bridge tests**
  - validate generated exports against the pinned Node-API 8 header symbol
    list and assert the runner exports every required symbol on each platform;
  - unit-test handle scopes, references/roots, value conversions, error
    status/exception mapping, property access, buffers/typed arrays, promise
    settlement, async-work completion ordering, threadsafe-function queues,
    finalizers, and environment cleanup against the bridge's internal API;
  - a dedicated platform CI job (`native-fixture`) compiles a **minimal C N-API
    fixture addon** with the platform toolchain (gcc/clang or MSVC) and loads
    it through the bridge via `just test-napi`, covering literal `.node`
    require, exports mapping, callbacks, a buffer, a promise or async work, a
    threadsafe call, and a finalizer. The fixture uses current-image lookup on
    Windows and `dlsym` on Unix so no import library is needed; a separate
    node-gyp-style delay-load fixture on Windows remains open; build fixtures
    per target rather than committing binaries where possible;
  - test loader-shim fixtures (`node-gyp-build`-style directory layout and
    `bindings`) in disk and compiled builds, and a package with an unrecognized
    loader; the latter must fail with an actionable diagnostic;
  - negative tests: wrong architecture, missing `napi_*` symbol, V8/NAN-only
    addon, runner without the required `napiN` feature, unsupported cross-thread
    `napi_env` use, and digest/path failures before load.
- **Platform CI**
  - the default gate does not load npm-supplied binaries. N-API positive
    tests use only the compiled fixture and run in the `native-fixture` job on
    Linux/Windows/macOS with the platform C toolchain; real-package
    compatibility is tracked in the opt-in `native-matrix` job using the pinned
    tarballs in `crates/cli/fixtures/napi-npm/packages.json` (`--target`
    parity, `node-gyp-build` and literal `.node` loaders in disk and compiled
    builds).

Existing gates (`just gate`, workspace tests, `tsc`, doc tests) continue to
apply. No new dependency is required for target selection, lockfile platform
fields, or header validation; a native adapter implementation and the N-API
bridge may add their own vetted Rust crates and audited loader feature.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Run lifecycle scripts and `node-gyp` during install | Requires Node, Python, a compiler, headers, and network; arbitrary code at install; breaks deterministic offline installs and the no-Node direction. |
| Load `.node` directly with `libloading` | A `.node` addon imports `napi_*`/Node symbols and expects Node runtime services; raw loading has no symbol provider or environment. The bridge supplies that ABI. |
| Adapters only, no N-API bridge | Safe and small, but every native package needs a hand-written adapter (or a project host plugin), which does not scale to ordinary prebuilt addons. An optional bridge avoids that tax without forcing it on runners that do not want it. |
| Implement every Node-API version/function before shipping anything | The full surface is large and versioned; a measured subset with explicit missing-symbol/unsupported-call diagnostics is more useful and testable. Expand coverage from real package demand. |
| Reject N-API for sandboxing/security reasons | Korvid apps are trusted desktop apps and host plugins already run native code. Hiding N-API behind a feature gate is an implementation choice, not a security boundary. |
| Expose generic FFI/`dlopen` to JS | Gives up the typed contract and turns every app into an arbitrary native loader. The N-API bridge is intentionally narrower: admitted `.node` addons through a stable ABI. |
| Spawn package binaries or a Node helper process with `child_process` | Adds a runtime process dependency, platform packaging and capability complexity, and conflicts with single-executable packaging. |
| Bundle all files from every package including all `.node` files | Bloats payloads with unusable cross-platform binaries, hides target mismatches, and makes the module graph misleading. |
| Auto-adapt every package name from its JS API | API compatibility is package-specific; adapters are a deliberate, testable surface with named unsupported methods. |
| Use only vendored/prebundled native code forever | Works as an escape hatch but loses package versioning, platform selection, and reproducibility; the adapter path gives a supported middle ground. |

## Risks and open questions

- **Adapter coverage is the real cost.** Each adapter covers a chosen API
  subset and must track package releases. Start with a small number of
  high-value adapters and make unsupported methods explicit rather than
  promising drop-in compatibility.
- **N-API compatibility is the largest engineering risk.** The v8 baseline is
  145 exported functions across value handles/scopes, references, host objects
  and finalizers, buffers and external memory, promises, async work, threadsafe
  functions, environment cleanup, and per-version behavior. Implement the
  complete v8 header surface first; defer v9/v10 until their symbols and
  semantics are covered. Test against a compiled fixture and a small matrix of
  real packages, and report missing symbols/unsupported calls explicitly.
  V8/NAN addons are a permanent non-goal unless a separate V8-level bridge is
  ever justified.
- **Exported-symbol maintenance and unsupported addons.** The runner must export
  the full v8 symbol list; generate it from pinned Node headers and keep the
  bridge object anchored so the linker retains it. Addons that directly import
  `node.exe` without node-gyp's delay-load hook, or that use V8/NAN/libuv
  internals, are rejected at load with a named diagnostic. The loader still
  needs a scoped `unsafe` boundary and signing/notarization handling on macOS.
- **Loader wrappers and dynamic requires.** `node-gyp-build` selects
  `build/Release/*.node` or `prebuilds/<platform>-<arch>` using dynamic
  `require`/filesystem probes; the built-in shim can perform the same selection
  from the package graph and ignore ABI-specific files for `napi` prebuilds.
  `bindings` derives its module root from a V8 stack trace, so it resolves to a
  generated per-package shim with the package root baked in. Unknown dynamic
  loaders need an explicit `addons` entry or an adapter; do not widen the CJS
  layer into arbitrary runtime `require` emulation just to chase loaders.
- **N-API addon lifecycle across reloads.** Libraries are process-global, and
  many addons assume one environment/process. The conservative restart rule
  for active `node_api` projects should be the default until an addon is known
  to support multiple environments.
- **Lockfile churn.** Recording all optional platform packages makes the lock
  larger and may surprise users who expect skipped packages to disappear.
  `korvid install` output should summarize per-target selections and skipped
  optional packages; installation must remain fast and targeted.
- **Platform metadata accuracy.** `os`/`cpu`/`libc` fields can be missing or
  wrong, and Mach-O fat binaries/ELF compatibility are subtle. Keep header
  checks conservative and report both detected and expected values.
- **Payload growth.** Native binaries can be very large. Report their size in
  `check`, keep selection explicit, and consider compression only after real
  measurements.
- **Extraction and signing.** The N-API bridge necessarily materializes and
  loads native binaries. macOS library validation/signing, Windows DLL search
  rules and AV reputation, Linux permissions, and cleanup all need explicit
  handling. Rust adapters linked into the runner avoid this cost; the bridge
  cannot.
- **WASI and dynamic asset lookup.** Slag’s WebAssembly support covers the
  core engine, but WASI imports and packages that locate `.wasm` through
  `fs`/`__dirname` probing need an adapter or a dedicated compatibility
  layer. Document the supported subset.
- **Native state and reload.** Adapter state may outlive a JS realm if kept
  outside the host factory. The contract must say which state is per realm
  and which changes force a process restart; native assets and libraries are
  process-global.
- **Built-in adapter set and runner size.** Stock runners are prebuilt and
  embedded (ADR 023). Adding every adapter and the N-API bridge to every
  runner increases size; expose the bridge as a runner feature, keep the
  default adapter set small, and let heavier adapters use a host plugin or a
  separately built runner variant.
- **`process.platform` in build-time analysis.** The runtime reports the
  runner target, but static CJS analysis does not currently evaluate platform
  branches. If a package wrapper requires target-conditional static analysis,
  add it explicitly rather than treating host values as target values.
- **Package `bin`/CLI packages.** A package may be a command-line tool rather
  than a runtime library. Do not conflate native assets with running its
  `.bin`; that remains a separate, explicit feature if ever added.

## Suggested implementation order

1. **Target model and lockfile platform fields (no native assets).**
   Add `Target`, `libc` metadata, target-aware optional selection, required
   package mismatch errors, platform fields to `korvid.lock` v1, and
   `install --target`/`--all-targets` with fake-registry conformance tests.
   This alone fixes platform package selection for prebuilt/WASM packages.
2. **Manifest, adapters, and native asset pipeline.**
   Add `[native.packages]` (`adapter`, `node_api`, `addons`, `include`),
   `builtin:`/`module:` adapter resolution, version range checks, target
   header validation, digesting, `DiskConfig` entries, the optional snapshot
   payload section, and a first small built-in adapter to prove the contract
   in both disk and compiled builds. The package graph stops treating `.node`
   as a JS import. Native assets are not loaded yet.
3. **Optional N-API bridge: `napi8` exports and first load.**
   Add the `napi8` runner feature (with the `napi9`/`napi10` feature ladder)
   and the audited loader boundary. Generate
   and export the complete Node-API 8 symbol surface from the runner executable
   (`.def` on Windows, dynamic export list on Linux/macOS), implement the core
   handle/scope/value/env surface and finalizers, and load a minimal compiled C
   fixture addon through a literal `.node` require in both disk and compiled
   builds. Cover both a node-gyp-style delay-load hook and a napi-rs-style
   current-image lookup. This is the first point where an npm addon can
   execute.
4. **N-API bridge completion and loader shims.**
   Complete the 145-function v8 surface (promises, async work, threadsafe
   functions, buffers/external memory, environment cleanup, type tags,
   freeze/seal, BigInt/dates, and the unsupported `napi_get_uv_event_loop`
   policy), add `node-gyp-build` and `bindings` loader shims, and build a matrix
   of pinned real prebuilt packages. The first real-package matrix is implemented
   (`bufferutil` via `node-gyp-build`, `@reckona/mreact-router-native` via
   literal `.node`, `piper-phonemize` via literal `.node` + sibling shared
   library, opt-in in `native-matrix` CI); keep extending it and keep v9/v10 and
   V8/NAN addons as named unsupported cases until explicitly added.
5. **Cross-target hardening and adapter fallback.**
   Cross-target hardening is implemented (runner capability metadata/checks,
   adapter asset requirement errors, fat Mach-O slice validation, native size
   and diagnostics), as are the compiled fixture and real-package matrix CI
   jobs, sibling shared-library staging, and the public adapter/plugin
   `NativeAssets`/`NativeLibrary` API with its plugin-scripting coverage.
   Platform signing is implemented per ADR 028. Remaining: additional
   compatibility-matrix packages not covered by the N-API bridge, and
   notarization/app-bundle packaging.

## Research notes

- The Deno npm compatibility work is a useful reference for platform-specific
  optional package selection and explicit native permission gates; Korvid
  keeps its own lockfile, store, and capability policy rather than adopting
  Deno’s runtime package service.
- Node’s `os`/`cpu`/`libc` package fields and optional dependency layout are
  the resolution contract; packages such as `fsevents` and the `@img`/`@esbuild`
  platform families are representative fixtures.
- Node-API is the stable native-addon ABI for the optional bridge. Prebuilt
  addons link against `napi_*`/Node symbols rather than a Slag-specific ABI;
  the bridge supplies an environment, handle model, and those symbols. Node
  headers default `NAPI_VERSION` to 8; the `NAPI_VERSION <= 8` surface of
  `js_native_api.h` + `node_api.h` is 145 functions. This is the intended v8
  baseline, while V8/NAN addons and v9/v10-only functions remain out of scope.
- Node-gyp's default Windows delay-load hook redirects the host executable
  import to `libnode.dll` if loaded, otherwise `GetModuleHandle(NULL)`; napi-rs
  `napi-sys`'s default Windows `dyn-symbols` path probes
  `libloading::Library::this()` first. Exporting the N-API C symbols from the
  runner executable is therefore the common solution; addons that hard-import
  `node.exe` without the hook need an adapter. Sources checked: node-gyp
  `addon.gypi`/`src/win_delay_load_hook.cc`, napi-rs `crates/sys/src/lib.rs` and
  `functions.rs`, and Node's `js_native_api.h`/`node_api.h`.
- Slag already exposes host objects with `HostOps` finalizers and
  weak-identity hooks, external/array-buffer values, a promise/job pump, and an
  internal V8-like `api` layer. The N-API work is to map the stable C ABI onto
  those facilities plus a platform export/loader strategy; the remaining
  unknowns are semantic coverage and real-package compatibility, not symbol
  delivery.
- WASI and `.wasm` packages remain the preferred portable native path where a
  package already ships them; the existing WebAssembly support in Slag and
  the `Bytes` module kind are the starting point.
