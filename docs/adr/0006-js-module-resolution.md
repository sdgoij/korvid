# ADR 006 — Relative ES modules plus the built-in `korvid` module; no npm resolution

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 007 (snapshot format), `types/korvid.d.ts`

## Context

Slag implements ECMAScript modules/realms and can host module sources by
specifier (`Context::add_module_source`, `HostHooks`). The project needs a
predictable, packaging-friendly module model for single-executable apps. Node
package resolution (`node_modules`, `exports`, conditional resolution, native
addons) is a large surface that does not belong in a GPUI desktop runtime.

## Decision

- The snapshot contains every file matched by the project include globs
  (default `src/**` and `assets/**`). Each file has a logical POSIX path
  relative to the project root and a module kind: `.js`/`.mjs` → `Js`, `.json`
  → `Json`, `.wasm` → `Bytes`, other files → `Bytes` (also available through
  `assets.read`). Import attributes follow Slag's source-kind rules.
- The runner registers all snapshot files with
  `Context::add_module_source(path, bytes, kind)` and installs the built-in
  `"korvid"` module for the JS prelude (and any full-mode built-in modules).
- Module specifiers are resolved relative to the importing module:
  - `"korvid"` (and future built-in modules) resolves to the prelude/host
    module, never to a snapshot file;
  - relative specifiers (`"./x.js"`, `"../y.json"`) normalize against the
    importer's directory and may not escape the snapshot root;
  - any other bare specifier is a build error and a runtime resolution error.
- `korvid check` (and the build gate) parses every JS module with Slag and
  validates static import specifiers resolve. Dynamic `import()` uses the same
  runtime resolver; a specifier is valid if the file is in the snapshot (the
  default `src/**` include makes lazy imports inside the source tree work).
- No npm resolution and no built-in bundler in v1. Third-party packages are
  pre-bundled or vendored by the user's own toolchain into the included files
  (for example esbuild/rollup output under `src/`). A future bundler would be
  an explicit addition, not an implicit package manager.

## Consequences

- Snapshot membership is deterministic and inspectable; every import has one
  canonical target.
- Error messages are early and actionable: unresolved imports fail at `check`,
  not as a runtime module-not-found deep in an event handler.
- Users cannot `import "lodash"` directly; they must bundle or vendor. This is
  documented as the v1 dependency model, not an accidental omission.
- The prelude is shipped as an ordinary JS module source (`ModuleSourceKind::Js`)
  with the native surface installed under a hidden global, so standard ESM
  imports work in every user module.
- Adding a future package/bundler feature is additive and does not change the
  snapshot format; the module table already stores paths and kinds.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Node/npm resolution in the runtime | Huge compatibility surface (package exports, builtins, native addons) unrelated to GPUI packaging |
| Bundle npm packages with an embedded bundler | Extra large dependency in the CLI and a second JS toolchain to keep current; users can already use their bundler of choice |
| Require a single prebuilt `.js` bundle | Simple, but loses source paths in stack traces and dynamic loading in dev; the `src/**` include is still small and debuggable |
| Import bare names from `src/` map | Non-standard and surprising; relative paths are the JS standard |

## Amendment log

- 2026-12-27: `"korvid/test"` is added as a built-in subpath of the reserved
  `korvid` namespace for the headless test API (ADR 011). Host modules cannot
  register specifiers in the `korvid/` namespace.
