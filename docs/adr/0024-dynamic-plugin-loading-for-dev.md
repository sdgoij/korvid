# ADR 024 — Dynamic plugin loading is a dev-only option for host plugins

- Status: Accepted
- Date: 2026-12-29
- Related: ADR 015 (host plugins, rejects dylib loading for builds),
  ADR 023 (two runners; generated `host-dev` child), ADR 009 (runtime stack),
  ADR 019 (state-preserving reload), ADR 022 (module hot replacement)

## Context

ADR 015 rejected dynamic plugin loading (`dylib`/ABI) for packaged builds:
the Rust ABI is unstable, `unsafe` loading needs a dedicated boundary, and a
generated linked host binary is simpler and already Cargo-cached.

ADR 023 keeps that decision for packaged apps and introduces a dev-only
process boundary for host-plugin projects: the CLI still builds a generated
`host-dev` binary and spawns it for `korvid run`, `dev` and `test`. JS and
asset changes reload in process inside that child (ADR 016/019/022), but any
change to the plugin crate or root `Cargo.toml` forces a Cargo rebuild, killing
the window and starting a new `host-dev` process.

For stock projects the CLI now runs the dev/run session in its own process
(ADR 023). Host-plugin dev is the only remaining case where a Rust source edit
tears down the GPUI window and loses carried state. Dynamic plugin loading for
*dev only* could remove that last process boundary and reload plugin
registrations into the existing application, at the cost of an audited ABI
boundary and platform loading code.

## Decision

Dynamic plugin loading is **an opt-in, dev-only investigation**, not the
default plugin path and not part of packaged builds.

- **Baseline stays static.** ADR 023's generated `host-dev` child remains the
  correct, supported path for host-plugin `run`, `dev` and `test`. Dynamic
  loading must fall back to that path (or a process restart) on any mismatch,
  load failure or crash.
- **Packaged builds never load dynamic plugins.** `korvid build` keeps
  generating the statically linked packaged `host` binary (ADR 015/023). The
  dynamic loader is only linked/reachable in a CLI dev feature and is never
  invoked by a built app.
- **The plugin is compiled as a `cdylib` for dev.** Cargo builds the project's
  plugin crate for the host target into `target/korvid/plugin-dylib/<profile>/`.
  The CLI's plugin watcher rebuilds this dylib on Rust changes instead of
  rebuilding the whole `host-dev` binary.
- **Cross the boundary through a narrow host-owned interface.** The dylib must
  not statically link its own copy of GPUI/Slag/korvid or pass Rust trait
  objects across the boundary. The host exports a small versioned
  `extern "C"` registration table; the plugin receives an opaque host handle
  and registers its modules/globals/launch hooks through host callbacks
  (`HostBuilder`-equivalent operations). The exact marshalling of `JsValue` and
  `HostBuilder` inputs is part of the prototype. One `korvid-plugin::Plugin`
  implementation is also adapted for the linked static host through `korvid`'s
  blanket `HostPlugin` implementation (`plugin_bridge`), so a plugin needs a
  single implementation rather than a static/dynamic pair.
- **Fingerprint before calling in.** The dylib exports metadata: target triple,
  Rust compiler version, `korvid` API/version identity, Slag/GPUI pin
  fingerprints and an ABI version. The host verifies the metadata before
  invoking registration; a mismatch is a clean error with the expected versus
  actual fingerprint, never an attempt to call into the library.
- **Reload rides the existing realm-swap seam.** The CLI plugin watcher builds
  a new dylib, hands its path to the live GPUI session, and the session
  creates a new host factory from the new dylib and calls `Shared::reload`
  (ADR 019). A failed load or fingerprint check keeps the old realm and shows
  the existing dev error overlay; the next edit retries. Old dylib handles stay
  loaded until their realm is torn down (or until process exit) so no code or
  data in use is unmapped.
- **`unsafe` is confined.** `libloading`/`dlopen`/`LoadLibrary` loading lives
  in one dedicated module with an ADR-backed `#[allow(unsafe_code)]` boundary
  and a `SAFETY:` note per call; the rest of the workspace keeps
  `unsafe_code = "forbid"` (in the implemented prototype `korvid` and
  `korvid-plugin` use `deny` with scoped allows in the audited loader and
  bridge modules). Panics in plugin code must be caught at the plugin wrapper
  boundary or abort; the prototype must measure this and the baseline child
  remains the crash-isolated option.
- **Opt-in only.** The feature is enabled by an explicit dev option or Cargo
  feature (decision left open). Without it, plugin projects continue to use
  the generated `host-dev` child exactly as proposed in ADR 023.

## Sketch of the dev reload flow

```mermaid
sequenceDiagram
    participant CLI as korvid CLI (main thread)
    participant MW as CLI plugin watcher
    participant C as Cargo
    participant RT as GPUI session
    U as User edits plugin Rust
    MW->>C: cargo build --package <plugin> --target host (cdylib)
    C-->>MW: target/korvid/plugin-dylib/<profile>/<lib>
    MW-->>RT: DevCommand::PluginDylib(path)
    RT->>RT: dlopen + verify fingerprint
    alt fingerprint ok
        RT->>RT: create HostBuilder via host-owned C table
        RT->>RT: Shared::reload (new host factory)
    else load/fingerprint failure
        RT->>RT: keep old realm, show dev error overlay
    end
    Note over RT: fallback to generated host-dev restart if needed
```

```mermaid
flowchart LR
    HOST["korvid host process<br/>GPUI + Slag runtime"] --> API["extern \"C\" registration table<br/>versioned + host-owned"]
    API --> LIB["plugin cdylib<br/>same toolchain/fingerprint"]
    LIB -. "metadata checked<br/>before registration" .-> HOST
```

## Prototype requirements

1. Build a minimal plugin crate as a `cdylib` with a C-ABI registration entry
   and metadata export; no plugin-side copy of GPUI/Slag/korvid runtime.
2. Verify loading and registration on Windows, Linux and macOS, including path
   handling, unload/keep-loaded lifetime and fingerprint mismatch errors.
3. Reload a plugin change into a running GPUI window via `Shared::reload`;
   confirm the window survives and whether data-only hook/keyed-entity state
   carries as in ADR 019.
4. Measure rebuild/load time versus the generated `host-dev` restart baseline,
   and compare failure behaviour (panic, missing symbol, mismatched toolchain).
5. Confirm the loader is unreachable from `korvid build` output and that
   `korvid test` can stay on the child baseline.

## Prototype resolution (2026-12-29)

- **Opt-in surface:** `korvid dev --dynamic-plugin` and
  `korvid run --dynamic-plugin` select the dynamic path when the plugin opts
  in; `korvid` exposes the loader behind the `dynamic-plugin` Cargo feature,
  which only the CLI enables. The generated packaged `host` and `host-dev`,
  the stock runner and `korvid test` never enable it.
- **ABI crate:** a new lightweight crate `crates/plugin` (`korvid-plugin`)
  defines the versioned C-ABI tables and safe plugin-side builder. It depends
  on `std` only; a plugin opts in by depending on it and calling
  `korvid_plugin::export_plugin!`. Values cross as opaque `u64` Slag value
  words built/inspected through host-owned `HostOps`; callbacks and launch
  hooks cross as C-ABI trampolines over plugin-owned userdata with a drop
  function. Globals, built-in modules and launch hooks are covered;
  `net_transport` and direct Slag context manipulation are not in the
  prototype (a plugin needing them falls back to `host-dev`).
- **Build and loading:** the CLI generates a small `cdylib` wrapper under
  `target/korvid/host-dylib/` that exports `korvid_plugin_metadata` and
  `korvid_plugin_register`, builds it into `target/korvid/plugin/`, and copies
  each build to a unique path under `target/korvid/plugin-dylib/loaded/`
  before loading so a rebuild never overwrites a mapped library on Windows.
  The loader lives in `crates/korvid/src/dynamic.rs` behind the feature. A
  plugin that makes its static `korvid` dependency optional (as `examples/host`
  does) builds its dynamic wrapper with `default-features = false`, keeping
  GPUI/Slag out of the dynamic graph; the generated static host mirrors
  `korvid` without `optional = true`.
- **Fingerprint:** metadata carries the ABI version, target triple, `rustc -V`
  string and `korvid-plugin` version. Slag/GPUI pins are intentionally absent:
  the plugin dylib links neither (the `korvid-plugin` crate is the ABI
  identity), so there is no second runtime copy to mismatch. A mismatch is
  reported with expected versus actual before registration is called.
- **Reload and lifetime:** the CLI watcher rebuilds the library, calls
  `DynamicPlugin::set_path`, and sends `DevCommand::Reload` to the live
  session; `korvid::dev::run_app_with_factory` creates a fresh `HostBuilder`
  from the new path inside `Shared::reload`. A failed load keeps the old
  realm and shows the overlay; an initial build/load failure or a plugin
  without `korvid-plugin` falls back to the `host-dev` child. Old libraries
  stay mapped for the session in the factory's loaded list so callbacks from
  an older realm never lose their code.
- **Panics:** plugin registration, callbacks and launch hooks use
  `catch_unwind` at the trampoline boundary and return an error status/throw.
  A `panic = "abort"` plugin build still aborts; the child baseline remains
  the crash-isolated option for that case.

## Consequences

- Host-plugin dev can potentially keep the GPUI window and carried UI state
  across Rust plugin edits, and the CLI can host plugin sessions in process for
  dev once the dynamic path is trusted.
- The project takes on a new platform/ABI surface (dylib loading, symbol
  visibility, unsafe boundary, version fingerprints) for a dev-only benefit.
- Two dev paths for plugin projects (static child baseline and optional dylib)
  must both be tested; the static path remains the fallback and the test path.
- Packaged builds, cross-target packaging and the `host`/`host-dev` split from
  ADR 023 are unchanged unless a later ADR promotes dynamic loading.

## Alternatives considered

| Alternative | Why not (yet) |
|---|---|
| Direct Rust ABI trait objects across the dylib boundary | Requires identical compiler and dependency layout and risks UB; still useful as an experiment but not a safe contract |
| Use a stable Rust ABI crate (`abi_stable`/`stabby`) | Adds a dependency and derive constraints to `HostBuilder`/Slag types; a narrow `extern "C"` host table keeps the boundary explicit |
| WASM plugin for host extensions | Cannot host the native GPUI/GPUI-platform surface a host plugin needs; also a new runtime boundary |
| Keep the generated `host-dev` child only | Simplest and crash-isolated; this ADR keeps it as baseline, but it restarts the window on every plugin Rust edit |
| Load dynamic plugins in packaged builds too | ADR 015's reasons still hold for distribution; the payoff here is dev iteration only |

## Open questions

- Can the narrow C table cover all `HostBuilder`/`HostModule` registration
  surfaces (JS values, callbacks, launch hooks) without exposing Rust layouts?
- How is the fingerprint computed and embedded so it changes whenever any
  runtime dependency differs (toolchain, `korvid`, Slag/GPUI pins, features)?
- Should plugin dylibs be kept loaded for the session, or unloaded after the
  old realm is torn down? What is the Windows/macOS behaviour for loaded code
  on exit?
- Is `panic` handling across the plugin boundary safe enough, or should
  dynamic dev always run plugin work on a guarded thread / preserve a fast
  restart fallback?
- Does `korvid test` benefit from the same loader, or should it stay on the
  child baseline?
- What opt-in surface should select it (CLI dev flag, manifest field, Cargo
  feature), keeping default behaviour identical to ADR 023?

The prototype resolved these questions (the CLI flag plus Cargo feature, the
fingerprint fields, keep-loaded lifetime, panic-to-error conversion and the
child baseline for tests); rich JS object/array interop, `net_transport` and
direct Slag context control stay out of prototype scope.

## Amendment log

- 2026-12-29: Proposed. No implementation yet.
- 2026-12-29: Prototype implemented: `crates/plugin` (`korvid-plugin` C-ABI +
  trampolines, `export_plugin!`), `crates/korvid/src/dynamic.rs` behind the
  `dynamic-plugin` feature (fingerprint check, `libloading` loader, host value
  ops, registration table, `DynamicPlugin` factory), `dev::run_app_with_factory`,
  `crates/cli/src/dynamic.rs` (generated `host-dylib` wrapper + versioned
  loaded copies), `--dynamic-plugin` on `dev`/`run` with `host-dev` fallback,
  and `examples/host` exercising both static and dynamic registration.
  Integration tests build real cdylibs and cover globals, modules, launch
  hooks, reload while the old library stays mapped, wrapper symbol export and
  fingerprint rejection.
- 2026-12-29: Closed follow-up gaps: plugin discovery rejects enabling
  `korvid`'s `dynamic-plugin` feature so packaged hosts never mirror the
  dev-only loader; a GPUI test reloads a dynamic plugin into a running
  `Shared` window via `Shared::reload`, verifying the window id survives,
  hook state carries and a failed load keeps the old realm with the overlay;
  plugin-side panic-to-error conversion is covered for registration and
  callbacks.
- 2026-12-29: Measured warm rebuild/load on Windows 11 (`x86_64-pc-windows-msvc`,
  debug profile) with `crates/cli/tests/dynamic_bench.rs` (`#[ignore]`, runs
  with `just test-long`). A temp plugin implementing both static and dynamic
  registration, after warm-up sharing one target dir: incremental plugin edit
  + rebuild median **6.1 s** for `host-dev` (samples 6.0, 6.1, 8.9 s) versus
  **3.7 s** for the dynamic cdylib (samples 6.6, 3.7, 3.7 s), plus the
  in-process reload avoids the child restart/window teardown and preserves
  ADR 019 state. Fresh copied-library load + fingerprint + register took
  ~250-270 ms (3 samples; OS file cache makes repeated loads of the same
  path ~0.2 ms). Warm-up was 81.7 s for `host-dev` and 6.8 s for the dynamic
  cdylib **after** `host-dev` had compiled the shared target dir; building
  the dynamic wrapper first in a cold target still compiles the plugin
  crate's `korvid` dependency (GPUI/Slag) even though linker GC removes it
  from the cdylib. Functional tests cover mismatch, missing library and
  panic-to-error conversion; `panic = "abort"` plugin builds still abort, so
  the child baseline remains the crash-isolated option. Follow-up option:
  let plugin crates make their static `korvid` dependency/feature optional so
  the generated dynamic wrapper can disable it and avoid the cold GPUI/Slag
  compile too.
- 2026-12-29: Follow-up implemented. Plugin discovery records whether `korvid`
  is optional; the generated static host mirrors `korvid` without
  `optional = true` (the host itself calls it), while the dynamic wrapper adds
  `default-features = false` to the plugin dependency when `korvid` is
  optional. `examples/host` gates its static `HostPlugin` behind
  `default = ["static-host"]` / `static-host = ["dep:korvid"]` with
  `korvid` optional; plugin authors opting in keep the `korvid-plugin`
  implementation unconditional. A poison-stub test proves the dynamic wrapper
  does not compile an optional `korvid` (`compile_error!` stub is never
  built). Refreshed benchmark with the optional layout on the same Windows
  debug setup: cold build dynamic cdylib **1.1 s** versus `host-dev`
  **70.2 s**; warm rebuild median **0.9 s** (samples 1.2, 0.9, 0.6 s) versus
  **6.4 s** (6.4, 7.4, 5.3 s); fresh copied-library load + fingerprint +
  register **28-42 ms** (3 samples; repeated same path ~0.1-0.2 ms).
- 2026-12-29: Unified the plugin implementation. `korvid-plugin::Plugin` is
  now the single implementation: `korvid` always compiles the shared
  `plugin_bridge` (host ops, registration table, value/launch adaptation) and
  implements `HostPlugin` for any `korvid_plugin::Plugin`; `export_plugin!`
  also generates the `korvid_plugin()` constructor the static generated host
  calls, so static and dynamic builds run the same registration code. The
  legacy `korvid::HostPlugin`/`#[korvid::plugin]` contract remains for
  static-only plugins, but plugins opting into dynamic dev implement only
  `korvid_plugin::Plugin` (no `korvid` imports, no duplicate registration).
  `examples/host` now has one implementation and keeps `korvid` only as an
  optional host-runtime pin; `dynamic-plugin` now gates only the `libloading`
  loader, not the bridge. A static-host integration test drives the same
  `korvid_plugin::Plugin` type through `HostBuilder` and `Headless`.
- 2026-12-29: Prototype requirements complete. One implementation serves both
  hosts; the dev loader is gated behind the CLI-only feature and the
  fingerprint/registration/reload/fallback/measurement paths are covered by
  unit, integration and GPUI tests. Measured timings are Windows debug numbers;
  the platform-aware tests run in the three-OS CI gate. Known limits stay out
  of scope: `panic = "abort"`/segfaults are not supervised back to `host-dev`,
  rich JS object/array/function marshalling and `net_transport`/direct context
  access need the static host baseline.
