# Node-API 9 and 10 bridge research

- Status: Implemented — steps 1–4 complete (Phase 3 follow-up to
  [ADR 027](adr/0027-native-npm-packages.md))
- Date: 2026-12-31
- Related: [ADR 027](adr/0027-native-npm-packages.md), [ADR 032](adr/0032-process-worker-model-and-ipc.md),
  [`docs/native-packages.md`](native-packages.md)

## Purpose

`docs/native-packages.md` defers Node-API 9 and 10 until their symbols and
semantics are covered. The repository already has the `napi8` → `napi9` →
`napi10` Cargo feature ladder in `crates/korvid/Cargo.toml`,
`supported_version()` in `crates/korvid/src/napi/bridge.rs`, and capability
checks in the CLI, but the exported symbol list, the bridge functions and the
version-gated semantics are still the Node-API 8 baseline. This record states
exactly what Node-API 9 and 10 add, what has to change, and the order of work.

## Exact symbol delta

Generated from the pinned Node 24.12.0 headers (`js_native_api.h` and
`node_api.h`); the same stable guards are in Node 22.14.0. Counts are
**v8 = 145, v9 = 149 (+4), v10 = 155 (+6)**.

Only `#if NAPI_VERSION >= 9` / `>= 10` symbols are in scope. Experimental
`NAPI_EXPERIMENTAL` symbols (`node_api_post_finalizer`,
`node_api_*sharedarraybuffer*`, `node_api_set_prototype`,
`node_api_create_object_with_properties`) are not part of v9/v10 and stay out
unless an explicit experimental opt-in is designed.

### Node-API 9 additions

| Symbol | Behaviour | Implementation |
|---|---|---|
| `node_api_symbol_for` | Global symbol registry lookup/create | Follow `napi_create_symbol` (`bridge.rs`); Slag already implements `Symbol.for` over the agent's global registry (`slag/crates/runtime/src/builtins/symbol.rs`) |
| `node_api_create_syntax_error` | Create a `SyntaxError` | `create_error_common(..., "SyntaxError")`; `make_error` already constructs `new SyntaxError(...)` |
| `node_api_throw_syntax_error` | Throw a `SyntaxError` | `throw_error_common(..., "SyntaxError")` |
| `node_api_get_module_file_name` | Return a `file://` URL for the loaded `.node` path as a null-terminated string owned by `env` | Add a module-file-name field to `NapiEnv`, set by `loader::load_addon` from the absolute materialized path (`url::Url::from_file_path`). Needs no JS, so use direct env access rather than `with_env` |

### Node-API 10 additions

| Symbol | Behaviour | Implementation |
|---|---|---|
| `node_api_create_external_string_latin1` | String from a caller-owned latin1 buffer; finalizer runs when collected; `*copied` reports whether it was copied | Slag strings are copied: copy using the existing latin1 path, set `*copied = true`, invoke `finalize_callback(env, str, finalize_hint)` synchronously (the documented behaviour when copied), then store the value |
| `node_api_create_external_string_utf16` | Same for UTF-16 | Reuse the existing UTF-16 creator, same copy + finalizer handling |
| `node_api_create_property_key_latin1` | Optimized property-key string | Semantically a normal string; delegate to the latin1 creator |
| `node_api_create_property_key_utf8` | Optimized property-key string | Delegate to the UTF-8 creator |
| `node_api_create_property_key_utf16` | Optimized property-key string | Delegate to the UTF-16 creator |
| `node_api_create_buffer_from_arraybuffer` | Buffer view over an `ArrayBuffer` range; out-of-bounds raises `RangeError` | Validate the `ArrayBuffer` (`napi_arraybuffer_expected`), bounds-check with overflow safety, create `new Uint8Array(arraybuffer, byte_offset, byte_length)` and map the thrown `RangeError` to a pending exception |

## Version-gated semantics

Node-API 9 and 10 are not purely additive: the docs tie two behaviour changes
to the addon's requested `NAPI_VERSION`, not only to the runner's maximum.

- **References (v10).** `napi_create_reference` accepts all value types;
  non-object value types (primitives, strings, BigInts, etc.) do not support
  weak reference semantics and are released when the reference count reaches
  0. Implemented: each `napi_ref` records a kind (`Weak` for
  object/function/external/symbol, `ReleasedAtZero` for other value types
  created under v10). Pre-v10 requests reject non-weak-capable values.
  A `ReleasedAtZero` reference clears its slot when the count reaches 0;
  `napi_get_reference_value` then yields a NULL `napi_value` and
  `napi_reference_ref` errors. `napi_reference_unref` at count 0 errors.
  Object references remain strongly rooted (weak collection is not modelled),
  as before.
- **Threadsafe functions (v10).** Uncaught exceptions thrown in `call_js_cb`
  are handled through the `'uncaughtException'` event instead of being
  ignored. Implemented: `TsfnState` captures the requested version at creation;
  under v10 a `call_js_cb` pending exception is dispatched to
  `process.on('uncaughtException')` listeners through the prelude's minimal
  listener shim. With no listener (and for pre-v10 addons) the bridge keeps the
  existing stderr diagnostic.
- **Requested version retention.** The loader reads
  `node_api_module_get_api_version_v1()` and checks it against the runner's
  `supported_version()`. `requested_version` on `NapiEnv` records the highest
  requested version among addons loaded into the realm (legacy/low values
  clamp to 8, values above the runner maximum are rejected); references and
  threadsafe functions capture the version at creation, so mixed-version
  addons keep deterministic per-object behaviour within the shared realm env
  rather than a per-addon env.

## Infrastructure changes

1. **Version-aware export surface.**
   - `crates/korvid/napi_exports.txt`: `[napi8]`, `[napi9]`, `[napi10]`
     sections; `napi_implemented.txt` gains the new names when they are
     implemented.
   - `crates/korvid/build.rs`: select symbols up to the highest enabled
     `CARGO_FEATURE_NAPI*` for the anchor, generated stubs, Windows `.drectve`
     and macOS export list.
   - `crates/runner/build.rs` and `crates/cli/build.rs`: select the same way
     using the crate's `korvid` dependency features. Keep the stock runner and
     CLI in-process host on `napi8` unless a deliberate change is made.
   - `crates/cli/src/host.rs`: the generated host must write a filtered
     `napi_exports.txt` matching the plugin's mirrored `korvid` features
     (`PluginCrate::napi_version()`), and the generated build script must skip
     linker export flags for an empty list.
   - `crates/korvid/src/napi/mod.rs`: tests assert the active surface size
     (145/149/155) and that each version section matches the Node headers.
   - Bridge definitions for v9/v10 functions must be feature-gated
     (`#[cfg(feature = "napi9")]` / `napi10`): Linux links with
     `--export-dynamic`, which exports every global symbol, so ungated
     definitions would leak v9/v10 symbols from a `napi8` build.
2. **Version reporting.**
   - `napi_get_version` continues to report `supported_version()`.
   - `process.versions.napi` is already derived from `korvid::napi_version()`.
   - `napi_get_node_version` hard-codes Node 20.0.0 (consistent with v8 only).
     It should report a Node release that supports the reported Node-API
     version: v9 → 20.3.0+, v10 → 22.14.0+.
   - `crates/cli/src/native.rs::required_napi` stays at the v8 baseline: an
     addon's requested version is only known by calling its exported version
     function after load. Runtime rejection in `loader.rs` remains the check
     unless a manifest-level declaration is added later.
3. **Module filename.** `node_api_get_module_file_name` needs the addon path
   stored in `NapiEnv` before the register function runs. In compiled builds
   the materialized digest-cache path is the correct file location (sibling
   shared libraries are staged beside it). The shared per-realm env means a
   second addon overwrites the value for later calls; it is correct during
   module initialization.
4. **Documentation.** Update `docs/native-packages.md` (deferred-surface
   paragraph, 145 counts and implementation status), ADR 027 (v9/v10 are
   reserved) and the "Node-API 8" doc comments in the build script and `napi`
   module once the symbols are implemented.

## Tests

- `crates/korvid/src/napi/mod.rs`: active surface counts 145/149/155, unique
  symbols, implemented subset of the full list, Node-API 9/10 section deltas,
  and `supported_version()` matching the enabled features.
- C fixture (`crates/cli/tests/conformance.rs`): export
  `node_api_module_get_api_version_v1()` so a fixture can request 9 or 10;
  load and self-test the new symbols through `korvid_lookup`.
- Negative case: an addon requesting Node-API 9/10 must fail on the stock
  `napi8` runner with the existing `requests Node-API ...; this bridge supports
  Node-API ...` message.
- Positive 9/10 cases need a binding compiled with `korvid` features
  `napi9`/`napi10`; the CLI crate currently pins `napi8` and the stock runner
  pins `napi8`, so add an explicit feature-gated test build path rather than
  changing the stock capabilities. Existing conformance assertions expect
  `napi:8` and stay valid if the CLI host stays on `napi8`.
- `crates/cli/src/runners.rs` asserts the embedded runner reports 8; it stays
  valid while the stock runner remains `napi8`.
- Extend `just test-napi` with the new fixture test.

## Order of work

1. Version-aware export surface plumbing while every build still enables only
   `napi8`, so the exported surface and gates are unchanged.
2. Implement the four Node-API 9 functions, persist the addon's requested
   version in `NapiEnv`, and add the module-filename plumbing.
3. Implement the six Node-API 10 functions and update `napi_get_node_version`.
4. Implement the v10 behaviour changes (per-type references, threadsafe
   function uncaught exceptions) and settle the shared-env version question.
5. Update ADR 027, `docs/native-packages.md` and the implementation status;
   extend the real-package matrix where relevant.

## Progress

- Step 1 is implemented: `napi_exports.txt` has `[napi8]`/`[napi9]`/`[napi10]`
  sections, and the `korvid`, runner, CLI and generated-host build scripts
  select the surface from their enabled `napiN` feature.
- Step 2 is implemented: `node_api_symbol_for`,
  `node_api_create_syntax_error`, `node_api_throw_syntax_error` and
  `node_api_get_module_file_name` are in the bridge behind `napi9`; the loader
  records the addon's requested version and `file://` module path on `NapiEnv`.
  The compiled C v9 fixture loads in disk and compiled builds under
  `cargo test -p cli --features napi9` (part of `just test-napi`) and is
  rejected by the `napi8` bridge with the named version diagnostic.
- Step 3 is implemented: `node_api_create_external_string_latin1`,
  `node_api_create_external_string_utf16`,
  `node_api_create_property_key_latin1`, `_utf8` and `_utf16`, and
  `node_api_create_buffer_from_arraybuffer` are in the bridge behind `napi10`;
  `napi_get_node_version` reports Node 20.0.0/20.3.0/22.14.0 for v8/v9/v10.
  The compiled v10 fixture loads in disk and compiled builds under
  `cargo test -p cli --features napi10` and is rejected by a lower bridge.
  Step 4 is implemented. References created under Node-API 10 accept all value
  types; non-object values are released when their reference count reaches 0
  (`napi_get_reference_value` returns a NULL value and `napi_reference_ref`
  errors), while pre-10 requests still reject non-object/function/external/
  symbol values; `napi_reference_unref` at count 0 errors. Threadsafe-function
  state captures the requested version at creation and v10 `call_js_cb`
  pending exceptions dispatch to `process.on('uncaughtException')` listeners
  (a minimal `process.on`/`process.off` shim in the prelude), falling back to
  the existing diagnostic when no listener is registered. The shared per-realm
  env records the highest requested version, and references/threadsafe
  functions keep their creation-time version so a later addon does not change
  existing objects' behaviour.
