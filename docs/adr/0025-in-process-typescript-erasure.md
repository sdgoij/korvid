# ADR 025 — In-process TypeScript erasure via OXC in a shared `ts` crate

- Status: Accepted
- Date: 2026-12-29
- Related: ADR 006 (module resolution), ADR 016 (disk execution),
  ADR 017 (compiled snapshots), ADR 018 (contract d.ts),
  ADR 022 (Fast Refresh), `docs/cli.md`, `docs/react.md`

## Context

Korvid projects are currently JavaScript-only at runtime. `docs/cli.md`
scaffolds a `tsconfig.json` so editors and `tsc` can check against
`types/korvid.d.ts`, but any `.ts` source is treated as a binary asset and the
entry must be `.js`/`.mjs`/`.jsx`. `docs/plan.md` lists "TypeScript template"
as an open question.

Two execution paths must agree (ADR 016):

- **Build / check** (`crates/cli`) loads the project, validates static imports
  and compiles every JS module with Slag (`compile.rs`, `check.rs`).
- **Run / dev / test** (`crates/korvid`) reads the same project from disk in
  process (`disk.rs::load_bundle`), compiles modules inside the runner process
  (`host.rs`), watches files and reloads/hot-replaces them (ADR 019/022).

The module model is intentionally small (ADR 006): relative ES modules and
built-in/host modules, no npm/`node_modules` resolution. That removes the
hardest part of a TypeScript integration (package exports and conditional
resolution); what remains is erasing TypeScript syntax, keeping file identity
and import resolution consistent in both paths, and preserving diagnostics.

The MSRV constraint is already satisfied: `korvid/rust-toolchain.toml` pins
Rust `1.100.1`, while the OXC crates under consideration require
`rust-version = "1.99.0"`.

We do **not** want a type checker in Korvid. Type checking stays the editor's
and external `tsc`'s job; Korvid only needs to execute `.ts` and `.tsx`
sources without Node, npm, esbuild or a separate transpile cache. tsrs is
therefore not a candidate: its transpile surface drags the binder/checker chain
and arena allocation model into every runner binary for a feature we do not
want.

## Decision

Korvid adds a small shared workspace crate, `crates/ts` (package and library
name `ts`, not `korvid_ts`), that erases TypeScript to JavaScript with the
OXC parser/transformer/codegen pipeline. `cli` and `korvid` both depend on it
so the two execution paths cannot drift.

### Crate boundary and pipeline

- `crates/ts` uses the OXC crates `oxc_parser`, `oxc_allocator`, `oxc_span`,
  `oxc_semantic`, `oxc_transformer`, `oxc_codegen`, and optionally
  `oxc_sourcemap`. The version is pinned exactly (`=0.165.1`) while the API is
  moving quickly; `cargo deny` verifies the MIT license and the MSRV.
- `oxc_semantic` here is scope analysis only. `oxc_transformer` brings
  `oxc_traverse`/`oxc_compat`, but no type checker. No Node, npm, esbuild or
  external process is added anywhere.
- `ts` needs no `unsafe`; the workspace keeps `unsafe_code = "forbid"`.
  Clippy's `unwrap_used`/`expect_used` warnings apply as elsewhere.
- OXC types do not leak across the crate boundary: `ts` exposes its own
  `TsError`, `Transpiled` and source-map type. Callers never depend on OXC
  directly.

The public shape is:

```rust
pub struct Transpiled {
    pub code: String,
    pub map: Option<SourceMap>,
}

pub fn transpile(path: &str, source: &str) -> Result<Transpiled, TsError>;

pub fn is_ts_path(path: &str) -> bool;
pub fn is_dts_path(path: &str) -> bool;
```

`SourceMap` maps generated JS positions back to the original TypeScript
source. `TsError` carries the original path and line/column (plus message and
labels where OXC provides them). Internal details of the map representation
stay inside `ts`.

### Supported files and fixed semantics

- `.ts`, `.tsx` and `.mts` are TypeScript modules. `.mts` is ESM TypeScript like
  `.ts`. `.cts` is not a module because Korvid has no CommonJS loader; it
  remains an asset. TypeScript's CommonJS interop forms (`import x = require`,
  `export =`) are rejected with a diagnostic rather than silently mis-lowered.
- Declaration files (`.d.ts`, `.d.mts`, `.d.cts`) are always assets, never
  modules. They stay available to editors/`tsc` and as project files, but are
  not fed to Slag and not resolved as runtime modules. Type-only imports that
  refer to declarations must be erased before Slag sees the module.
- Transpilation uses fixed modern ECMAScript semantics; Korvid does not read
  `tsconfig.json` `compilerOptions`. `tsconfig.json` remains editor/`tsc`
  configuration. (Any generated tsconfig still lists the project's files for
  that purpose.)
- Emit is isolated-module TypeScript erasure:
  - annotations, interfaces, type aliases, `declare`, `as`/`satisfies`,
    non-null assertions, generics and type parameters are removed;
  - type-only imports/exports are erased using scope analysis (no type
    checker); imports that are used as values survive;
  - runtime-bearing TypeScript constructs that do not need a checker (enums,
    namespaces, parameter properties) are lowered to ordinary JS. Constructs
    that require cross-module type information or CommonJS semantics are
    rejected with a clear diagnostic.
  - import specifiers are kept as authored. OXC's
    `rewrite_import_extensions` is **disabled**; resolution is Korvid's job
    (see below).
- Compilation fails before Slag sees the module if OXC reports parse or
  transform diagnostics. `transpile` returns the first error with original
  coordinates; callers report `path:line:col`.

### JSX and TSX

The preferred pipeline is **TS erasure only, JSX preserved**:

1. Parse a `.tsx` file with the TSX source type and lower TypeScript with
   JSX transformation disabled.
2. Emit JavaScript that still contains JSX.
3. Let Slag parse and lower JSX exactly as it does for `.jsx`: classic
   `React.createElement` / `React.Fragment` via `JsxConfig`. The
   `jsx_config_for_path` helpers in both the CLI and the runtime extend to
   `.tsx`.
4. Run Fast Refresh instrumentation (`refresh::instrument_source`) on the
   emitted JS for `.tsx` modules after erasure, using the original `.ts`
   path as the module id (ADR 022). The instrumentation is append-only, so
   the TS source map remains valid for the original module body.

The first implementation milestone is a spike confirming OXC codegen
round-trips JSX. If it cannot, the fallback decision is fixed here: `.tsx`
files use OXC's classic React JSX lowering to plain JS and Slag's JSX config
is not set for those files; the `.jsx` path stays unchanged. Automatic-runtime
JSX is out of scope for this ADR.

### Module keys and resolution

- The module key remains the original project-relative path, including the
  `.ts`/`.tsx`/`.mts` extension. There is no renaming to `.js`; stack traces,
  hot-reload ids, `korvid check` diagnostics and module aliases all refer to
  the source the user wrote.
- TypeScript-style specifiers are accepted by both build/check and runtime
  resolution. A shared pure helper in `ts`, `resolution_candidates(specifier,
  importer) -> Vec<String>`, normalizes relative specifiers and returns an
  ordered candidate key list:
  1. the exact normalized key, if it is a module file in the project;
  2. extension-swapped TypeScript siblings for emitted-style imports:
     `.js` → `.ts`, `.tsx`; `.jsx` → `.tsx`; `.mjs` → `.mts`;
     `.cjs` → `.cts`;
  3. for extensionless specifiers: append `.ts`, `.tsx`, `.mts`, `.cts`,
     `.js`, `.jsx`, `.mjs`, `.cjs`, then the same list under `/index`.
- The first candidate present in the available module set wins. `crates/cli`
  checks the project's included files; `crates/korvid` checks the disk bundle
  (and host aliases). Built-in specifiers (`korvid`, `korvid/react`,
  `korvid/test`, `node:`) still resolve before relative candidates, and bare
  specifiers remain disallowed except built-ins, host modules and manifest
  aliases (ADR 006).
- A `.js`/`.jsx`/`.ts`/`.tsx` import that resolves to a TypeScript key is
  validated identically in `check`, `compile`, `run`, `dev` and `test`.

### CLI integration

- `FileKind::from_path` classifies `.ts`, `.tsx`, `.mts` as `Js` **after**
  checking declaration-file suffixes, so `.d.ts`/`.d.mts`/`.d.cts` remain
  bytes assets. `FileKind` itself does not gain a TypeScript variant: after
  the loader step every module is JavaScript.
- `compile.rs` and `check.rs` obtain module text through one shared loader
  helper: read source, call `ts::transpile` for TS paths, then compile/parse
  the emitted JS under the original path. Existing JSX handling is selected
  from the original path.
- Static-import validation uses the shared TS-aware candidates and reports
  the original TS path. Slag/parse/import position errors are mapped back
  through `Transpiled::map` before formatting. Slag offsets are UTF-16, as are
  source-map columns; the mapping converts an absolute UTF-16 offset to
  `(line, column)` first, then asks the map.
- `korvid check` gains TS syntax-erasure diagnostics with original
  coordinates. It still does not type-check; the optional external `tsc`
  step remains as documented.
- Test discovery extends `is_test_module` to `.test.ts`, `.test.tsx`,
  `.test.mts` and adds `**/*.test.ts` / `**/*.test.tsx` to
  `discover_test_files`. `tests/**` already picks up TS helpers.
- Compiled builds are unchanged in format (ADR 017): the snapshot drops JS
  module entries, and TS modules are compiled exactly like JS. If a payload
  ever carries uncompiled module bytes, they are the transpiled JS under the
  original key; `.d.ts` stays a bytes asset. No snapshot format bump.

### Runtime disk integration

- `disk.rs::load_bundle` reads each file, and for TS paths calls
  `ts::transpile` before adding it to the `Bundle` as `FileKind::Js` under
  the original relative path. `.tsx` output then goes through the existing
  Fast Refresh instrumentation. `.d.ts` files go through the normal asset
  path.
- The in-memory bundle keeps the transpiled source map beside the generated
  module (not serialized into a snapshot). Runtime compile diagnostics map
  back to original TS coordinates when a map is present; without a map the
  existing JS positions are used.
- `host.rs::ModuleResolver` and `paths::resolve_specifier` grow TS-aware
  resolution using the same `ts::resolution_candidates` helper against the
  bundle's file set. `jsx_config_for` also recognizes `.tsx` when JSX is
  preserved.
- The disk watcher continues to watch the original `.ts`/`.tsx` files through
  the existing include globs. Every reload re-reads and re-transpiles from
  disk, so `dev`/hot updates always reflect the current TypeScript source.
  Module HMR and Fast Refresh module ids use the original TS path.
- `.mts` is treated like `.ts`; `.cts` cannot be an entry, module or test and
  is served as an asset.

```mermaid
flowchart LR
    SRC[project sources<br/>.ts .tsx .mts .js .jsx] --> TS["ts crate<br/>OXC parse + TS erasure + codegen<br/>(no type checker)"]
    TS -->|code + source map| CLI["cli<br/>check / compile"]
    TS -->|code + source map| DISK["korvid disk bundle<br/>run / dev / test"]
    CLI --> SLAG["Slag parser / compiler<br/>JSX classic factory"]
    DISK --> SLAG
    SLAG --> PROG["compiled snapshot<br/>(build)"]
    SLAG --> REALM["GPUI realm / hot reload<br/>(run/dev)"]
    TS --> MAP["diagnostics mapped<br/>back to .ts coordinates"]
```

```mermaid
sequenceDiagram
    participant W as disk watcher
    participant D as disk::load_bundle
    participant T as ts::transpile
    participant H as host / Slag
    participant G as GPUI window
    W->>D: src/App.tsx changed
    D->>T: read TS source
    T-->>D: JS (JSX preserved) + source map
    D->>D: refresh instrument(src/App.tsx)
    D->>H: compile module key src/App.tsx
    H-->>G: hot update / realm swap
    Note over D: single file that changed is re-transpiled;<br/>other files keep their existing modules
```

### Tests and fixture

The implementation adds:

- `ts` unit tests: annotation/interface/type-alias/generic erasure, enum /
  namespace / parameter-property lowering, type-only import removal with
  value imports retained, JSX-preserved `.tsx` output, JSX fallback spike
  coverage, source-map position mapping, original-coordinate syntax errors,
  `.d.ts`/`.cts` path classification, and the resolution candidate table.
- CLI tests: a `.ts`/`.tsx` entry builds and checks; `.js` → `.ts` and
  extensionless imports resolve in both `check` and `compile`; `.d.ts` is an
  asset and never compiled; `.test.ts` discovery; diagnostics point at the
  original TS line; compiled snapshots still carry no JS file entries.
- Runtime tests: `load_bundle` transpiles `.ts`/`.tsx`; runtime resolution
  falls back to TS keys; `dev` reload and Fast Refresh instrumentation work
  for `.tsx` whose id is the source path; `test` executes `.test.ts`; state
  preservation still works across reloads of a TS module.
- A small TypeScript fixture project (separate from `examples/react`, with
  its own `korvid.toml` and `tsconfig.json`) exercises both disk `dev`/`run`
  and compiled `build` paths so the ADR 016 parity rule applies to TS too.

## Consequences

- Korvid can read, check, compile, run, dev-watch and test `.ts`/`.tsx`/`.mts`
  projects in process with no Node/npm/esbuild toolchain.
- Type checking is explicitly not part of Korvid; editors and `tsc` (including
  the existing `just types` gate over the contract) remain the type-safety
  layer. Some TypeScript constructs that rely on cross-module type information
  are rejected rather than emulated.
- Both execution paths share one kind classifier, one transpiler and one
  resolution candidate table, so `check`/`build` and `dev`/`run`/`test` do not
  diverge on TS files.
- Existing `.jsx` behavior is unchanged; `.tsx` reuses Slag's JSX pipeline and
  Fast Refresh instrumentation. No snapshot/payload format change.
- Runtime and build error coordinates can refer to original `.ts` positions;
  source maps add a small in-memory overhead only to disk/dev sessions and to
  one-shot checks/compiles.
- `korvid.toml` entry validation, test discovery and scaffolding need explicit
  TS extension rules; docs (`cli.md`, `react.md`, `plan.md`) and the generated
  tsconfig notes are updated with the implementation.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Integrate tsrs and type-check | Explicit non-goal: drags binder/checker and arena machinery into runner binaries; type checking belongs to editors/`tsc` |
| Use `tsc`, esbuild or Node as an external step | Breaks the Node-free, in-process disk execution model (ADR 016) and would need a cache that fights in-process reload |
| Strip types with a lexical pass or regex | Fails on generics, JSX, enums/namespaces, parameter properties and source positions; OXC already does it correctly |
| Put transpilation only in the CLI and cache JS on disk | `dev`/`run`/`test` reload from disk in process inside the runner; a cache adds staleness and a second path to keep in sync |
| Expose OXC types from the crate | Couples every caller to a fast-moving dependency and complicates errors/maps; keep the `ts` surface small |
| Rewrite import extensions in the transformer | Module keys stay original source paths; rewriting `.js` → `.ts` would require changing keys and diagnostics and contradicts ADR 006's canonical path model |
| Parse `tsconfig.json` compiler options | Full option semantics (targets, module resolution, paths, decorators) are a large surface and belong to `tsc`; Korvid fixes modern ESM semantics |
| Treat `.cts`/CommonJS as supported | Korvid has no CommonJS loader; pretending would silently mis-lower `require`/`export =` |
| Name the crate `korvid_ts` | The repository owns the `ts` name within its workspace; `crates/ts` matches the other short crate names (`glob`, `contract`, `macros`) |

## Risks and open questions

- **OXC JSX round-trip:** confirmed by the implementation spike before `.tsx`
  is wired. The fallback (OXC classic JSX lowering) is fixed above; automatic
  runtime JSX remains a later feature.
- **OXC release cadence:** pinning `=0.165.1` trades updates for stable APIs;
  upgrading is a deliberate change with `cargo deny` and test review.
- **Type-only elision without a checker:** OXC's scope-based elision should
  match TypeScript's isolated-module behavior, but edge cases (re-exports,
  `import =`, side-effect imports) need tests. A construct we cannot lower
  safely must fail with a diagnostic, never emit broken JS silently.
- **Diagnostic fidelity:** Slag reports UTF-16 offsets; source-map lookups for
  transformed code (enums, parameter properties) may point at the nearest
  original token. Tests should pin line/column behavior for common cases.
- **Extensionless/index resolution:** expands the resolution surface beyond
  exact paths; the deterministic candidate order above is documented and
  tested so CLI and runtime agree.
- **No CJS:** `.cts` and CommonJS interop syntax stay unsupported until a
  CommonJS loader exists; errors should explain that module model is ESM-only.

## Suggested implementation order

1. Spike the OXC pipeline (parse `.ts`/`.tsx`, semantic scope, transform,
   codegen, source map) and confirm JSX preservation or trigger the fallback.
2. Add `crates/ts` (`Cargo.toml`, `lib.rs`, path helpers, transpile contract,
   resolution candidates, unit tests); add it to workspace members/deps and to
   `cli`/`korvid`.
3. Wire CLI classification (`FileKind`, `.d.ts` assets, test discovery) and
   the shared module loader into `compile.rs` and `check.rs`; add CLI tests.
4. Wire runtime `disk.rs::load_bundle`, `host.rs` resolver and JSX config,
   refresh instrumentation for `.tsx`, and in-memory source maps; add
   dev/run/test tests.
5. Add the TS fixture project and parity tests (disk vs compiled snapshot).
6. Update `docs/cli.md`, `docs/react.md`, `docs/plan.md` and the ADR index;
   run `just gate` and commit.

## Amendment log

- 2026-12-29: Test discovery also includes `**/*.test.mts` (matching `.mts`
  module support); `korvid init`'s generated `tsconfig.json` include lists gain
  `.ts`/`.tsx` globs for editors.
