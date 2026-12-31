# ADR 027 — Native npm packages: target-aware selection, adapters and an optional N-API bridge

- Status: Accepted
- Date: 2026-12-30
- Related: [ADR 006](0006-js-module-resolution.md) (module resolution),
  [ADR 015](0015-host-plugins-replace-build-modes.md) (host plugins),
  [ADR 016](0016-disk-execution-and-live-reload.md) (disk execution),
  [ADR 017](0017-compiled-slag-snapshots.md) (compiled snapshots),
  [ADR 021](0021-network-capability-and-fetch.md) (network capability),
  [ADR 023](0023-two-runners-and-in-process-dev.md) (runners),
  [ADR 024](0024-dynamic-plugin-loading-for-dev.md) (dynamic plugins),
  [ADR 026](0026-npm-dependencies.md) (npm dependencies),
  [`docs/native-packages.md`](../native-packages.md), [`docs/cli.md`](../cli.md)

## Context

ADR 026's in-process installer handles ordinary ESM/WASM packages and a static
CommonJS layer, but deliberately does not run lifecycle scripts or load
`.node` addons. Packages that ship prebuilt platform binaries (for example
`@esbuild/win32-x64`, `@img/sharp-*` and `fsevents`) are ordinary optional
dependencies with `os`/`cpu`/`libc` metadata, and packages with native addons
or install-time compilation need an explicit policy: what is selected for a
target, what may execute, and how Node APIs are reached without a Node process
or package scripts.

## Decision

Accept the design in [`docs/native-packages.md`](../native-packages.md) as the
native-package model. The key decisions are:

### Target model and lockfile

- Dependency resolution takes a target (`triple`, `os`, `cpu`, optional
  `libc`) rather than assuming the host. npm's conservative list rule applies
  to `os`/`cpu`/`libc`: absent or empty permits the target, `!value` excludes
  it, and otherwise a positive entry (or `any`) must match.
- `korvid.lock` stays at `lockfileVersion: 1` until `v0.1.0` is tagged and is
  **target-independent and platform-complete**: every resolved package records
  its `os`/`cpu`/`libc` metadata, including optional packages that do not match
  the requested target. Platform selection is a pure function of the lockfile
  and the requested target, so a target change never rewrites the lock.
- A required package whose platform lists reject the target is a named error.
  An optional package whose lists reject the target is skipped with a
  deterministic warning naming the package, target and reason.
- `korvid install --target <triple>` selects packages for a build target and
  `korvid install --all-targets` selects every platform branch; `install`
  without a flag uses the host target. `korvid build --target` requires the
  target-selected packages to be in the store.

### Native code and lifecycle

- Lifecycle scripts (`install`, `postinstall`, `node-gyp`, prebuild download
  scripts) never run. A package that only works by executing one is
  unsupported with a named diagnostic, even when a prebuilt addon exists.
- Native APIs are reached through explicit per-package opt-in in
  `[native.packages]`: a built-in `adapter`, a `module:` adapter from a host
  plugin, or the optional N-API bridge (`node_api = true`, optional pinned
  `addons` paths).
- The N-API bridge is a runner Cargo feature ladder starting at `napi8`
  (`napi9`/`napi10` reserved), not an unversioned feature. It exports the
  Node-API C symbols from the runner executable and loads only admitted
  target-checked `.node` files through an audited loader.
- Korvid is not a sandbox for native code: addons and third-party plugins are
  trusted native dependencies chosen by the project. Integrity, target and
  path checks are supply-chain and correctness guards, not isolation.

## Consequences

- Platform-split packages select deterministically per target from one
  committed lockfile; CI on different hosts can share it, and `check`/`build`
  can explain a skipped optional package instead of a generic missing import.
- The lockfile grows with platform packages that were previously omitted;
  `install` output and warnings summarize per-target selections.
- Native code requires either a built-in/plugin adapter or a runner built with
  the matching `napiN` feature. Stock runners keep the default adapter set
  small; a host plugin can add adapters or enable the bridge.
- Addons and adapter-loaded shared libraries are embedded and extracted at
  runtime, so macOS signing/library validation, Windows DLL search rules and
  Linux permissions become part of native packaging (see the proposal's
  cross-platform build section).

## Implementation status

Phase 1 of the proposal is implemented: the shared `Target` model and
`os`/`cpu`/`libc` matching in `crates/deps`, lockfile platform metadata,
target-aware resolution (required mismatch error, optional skip warning with
platform-complete lock), and `korvid install --target`/`--all-targets` with
network-free tests.

Phase 2 is implemented: `[native.packages]` manifest parsing and validation in
`crates/cli/src/manifest.rs`; `builtin:`/`module:` adapter resolution with
built-in version-range checks in `crates/cli/src/packages.rs`; the first
built-in adapter (`builtin:utf8-validate` for `utf-8-validate` `^6.0.0`) in
`crates/korvid/src/adapters.rs`; native asset selection, binary-header target
validation (PE/ELF/Mach-O/WebAssembly) and SHA-256 digesting in
`crates/cli/src/native.rs`; `NativeAsset` descriptors on `DiskConfig` and
`Bundle` with startup target/digest validation; the optional native-asset
table in snapshot payload format v2 (v1 payloads remain readable); and named
errors for `.node` requires. Disk and compiled builds both run the built-in
adapter in network-free conformance tests.

Phase 3's first N-API load path is implemented: the `napi8` feature ladder and
stock runner/CLI/generated-host `napi8` dependencies; the exported Node-API 8
symbol surface (Windows `.drectve`, Unix link flags); the audited `.node`
loader and bridge (value handling, properties, functions, errors, promises,
references, buffers, externals, dates, BigInt words, detached ArrayBuffers,
type tags, scripts, class definition, async work, threadsafe functions and
callback scopes, all 145/145 entries); `.node`
require resolution for `node_api = true` packages; asset materialization into
a digest-keyed private cache; disk and compiled-build loading (holder hydration
for snapshots); `process.versions.napi`; and a compiled C fixture conformance
test. The built-in `node-gyp-build` shim selects an admitted addon by package
virtual root and loads it through the bridge; `bindings` resolves per importer
package to a generated `korvid/napi-bindings/<package virtual root>` shim with
the root baked in and selects from the same admitted addon candidates. Realm
teardown runs environment and async cleanup hooks, the instance finalizer, wrap
finalizers and `napi_add_finalizer` records on reload, headless drop and app
exit (loaded libraries stay mapped for the process lifetime). The
`korvid check --target` and `korvid build --target` flags select native assets
and validate reached packages for the requested target, and snapshot encoding
rejects a target-specific asset that does not match the build target.
Cross-target hardening covers embedded runner Node-API capability metadata and
build/check capability errors, adapter/include asset requirement errors naming
the target, target-slice validation for fat Mach-O files, and native asset
size/diagnostics in check, build summaries and doctor. The `native-fixture` CI
job compiles the C fixture addon with the platform toolchain (gcc/clang or
MSVC) and runs the disk/compiled addon tests with `KORVID_REQUIRE_C_COMPILER=1`.
The initial real-package compatibility matrix runs in the `native-matrix` CI
job via `just test-native-matrix` (opt-in; default gate stays offline) over
pinned tarballs in `crates/cli/fixtures/napi-npm/packages.json`, covering
`node-gyp-build` (`bufferutil`), literal `.node`
(`@reckona/mreact-router-native`), and literal `.node` with a sibling shared
library (`piper-phonemize`) loaders in disk and compiled builds. Legacy
Node-API 9 is implemented behind `napi9`: `node_api_symbol_for`,
`node_api_create_syntax_error`, `node_api_throw_syntax_error` and
`node_api_get_module_file_name`, with the addon's requested version and
`file://` module path recorded on the realm environment. Node-API 10 symbols
are implemented behind `napi10`: the external-string creators, the
property-key creators and `node_api_create_buffer_from_arraybuffer`
([`docs/napi-9-10.md`](../napi-9-10.md)), including the v10 reference-release
semantics and threadsafe-function `uncaughtException` dispatch. Legacy
`napi_module_register` modules are cached per addon path so a second realm in
the same process can call their init function again; `bindings` stays covered
by the compiled C fixture because those packages ship no prebuilds. Sibling
shared libraries selected with `include` are staged into the addon's cache
directory with package-relative paths preserved. Host adapters and plugins get
the admitted assets through `HostBuilder::on_native_assets` and
`korvid_plugin::PluginHost::on_native_assets` (plugin ABI v2), using the public
`NativeAssets` view and the audited `NativeLibrary` loader; a compiled C
shared-library fixture verifies plugin registration, materialization and
loading in disk and compiled builds. Lifecycle script diagnostics name
`preinstall`/`install`/`postinstall` when a script-built native artifact is
missing, while packages with target-matching prebuilt assets still load.
Platform signing is implemented by [ADR 028](0028-platform-signing.md);
notarization/app-bundle packaging and additional matrix packages remain
follow-up work.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep platform packages unselected and install everything | Downloads and extracts foreign binaries; a required package for another platform would look like a runtime failure instead of a target error |
| Bump `lockfileVersion` for platform fields | Pre-release (`v0.1.0` not tagged): fields land additively in v1; old locks parse as universal |
| Omit skipped optional packages from the lock | Makes the lock host-dependent and forces re-resolution on every target/CI host |
| Support `node-gyp`/lifecycle scripts for compatibility | Requires a compiler toolchain and arbitrary package execution at install time, contradicting ADR 026's in-process/offline installer |
| Generic FFI/dlopen from JavaScript | Unbounded native surface; explicit adapters and an audited N-API loader keep the boundary reviewable |
| Full Node/V8 embedding (NAN/V8 internals) | V8 ABI is not a stable contract; N-API (v8 baseline) is the supported addon ABI |
| Treat the native bridge as a security sandbox | Korvid apps are normal desktop apps; presenting native plugins as sandboxed would be misleading |
