# LSP server: design proposal

- Status: Phases 1–2 and workspace polish implemented (`korvid lsp`:
  lifecycle, incremental document sync over a source overlay, structured
  diagnostics, import-specifier completion, contract-backed module/member
  completion and hover, go-to-definition for relative, alias, package and
  `"korvid"` modules, configuration for `nodeEnv`/`target`/workspace
  diagnostics/trace, watched-file reanalysis, and the virtual
  `korvid://embedded/korvid.d.ts` declaration document when the project has no
  `korvid.d.ts`); an optional `korvid-lsp` binary split remains proposed
- Date: 2026-12-30
- Related: [ADR 006](adr/0006-js-module-resolution.md),
  [ADR 016](adr/0016-disk-execution-and-live-reload.md),
  [ADR 017](adr/0017-compiled-slag-snapshots.md),
  [ADR 018](adr/0018-rust-owned-js-contract-schema.md),
  [ADR 023](adr/0023-two-runners-and-in-process-dev.md),
  [ADR 025](adr/0025-in-process-typescript-erasure.md),
  [ADR 026](adr/0026-npm-dependencies.md),
  [ADR 027](adr/0027-native-npm-packages.md);
  [`docs/cli.md`](cli.md), [`docs/dependencies.md`](dependencies.md),
  [`docs/bindings.md`](bindings.md), [`docs/react.md`](react.md)

## Summary

Editors currently have to shell out to `korvid check` and parse human-oriented
stderr, and have no way to resolve Korvid's manifest aliases, virtual npm store
paths or `"korvid"` API contract while editing. This proposal adds an
editor-agnostic **language server**:

- `korvid lsp` speaks Language Server Protocol 3.17 JSON-RPC over stdio. Editors
  launch that command for a Korvid project; no editor-specific protocol or
  extension is required on the server side.
- The server is **Korvid-specific**, not a replacement for TypeScript or a
  general JavaScript language server. Type checking remains `tsc`'s or the
  editor's job (ADR 025). The server contributes project diagnostics, module
  resolution, completion and navigation that only Korvid knows: `korvid.toml`
  rules, include globs, module aliases, the resolved import table, virtual
  package paths, native package constraints and the generated JS API contract.
- Analysis reuses the existing Rust layers (`cli::manifest`, `cli::project`,
  `cli::check`, `cli::module`, `ts`, `deps`, `contract` and `korvid`'s path and
  resolved-import types). It does not run Node, npm, `tsc`, `korvid build`, or
  the application.
- Unsaved editor buffers are analyzed through an in-memory **source overlay**
  rather than writing to disk. The server is otherwise read-only: it never
  runs `korvid install`, modifies project files, or executes app code. Missing
  dependencies are reported as diagnostics that tell the user to run
  `korvid install`.

The first milestone is diagnostics for open documents; completion, hover and
definition build on the same analysis snapshot in later phases.

## Goals

- Report the same project errors as `korvid check`/`korvid dev` with precise,
  structured positions in the original JS/TS/JSX/TSX file, including errors in
  unsaved buffers.
- Understand Korvid's manifest, include globs, `[modules]`/`[dev.modules]`
  aliases, `[dependencies]`/`[dev.dependencies]`, `korvid.lock`, the virtual
  package store and native package gates.
- Provide completion and hover for the `"korvid"`, `"korvid/react"`,
  `"korvid/kit"` and `"korvid/test"` modules from the same contract schema that
  generates `types/korvid.d.ts`.
- Resolve imports for go-to-definition across project files, manifest aliases,
  `node:` built-ins and package files in the dependency store.
- Stay lightweight, deterministic and dependency-light: no Tokio, no Node
  runtime, no network access, and no type checker.
- Work with any LSP client that supports stdio, incremental document sync and
  UTF-16 positions.

## Non-goals (initial phases)

- JavaScript/TypeScript type checking, full semantic analysis or general
  JS refactoring. `tsc` and the editor's TS language server remain the type
  checkers (ADR 025); Korvid diagnostics must not duplicate or contradict them.
- Executing the app, a debugger/DAP, test running or `korvid build` from the
  server. The server does not replace `korvid dev`.
- Running `korvid install`, registry network access or writing project files.
- Formatting, rename, code actions that modify files, semantic tokens and
  call hierarchies. These can follow once the diagnostics/completion core is
  stable.
- Multi-root workspaces in the first version; one server instance owns one
  Korvid project root. Most editors already start one server per workspace
  folder, and this keeps package/native target state unambiguous.
- Inlay hints, diagnostics for files outside the project, or a bundled editor
  extension. The server is editor-agnostic; configuration snippets live in
  the documentation.

## Current model and gaps

The pieces the server needs already exist, but are shaped for fail-fast CLI
commands:

- **Manifest and project loading.** `cli::manifest::Manifest::load` is strict
  and path-aware; `cli::project::Project::load_*` reads `korvid.toml`, applies
  include globs, collects files, resolves package roots and the resolved import
  table, and loads native assets. It reads from disk only and returns the first
  `ProjectError`; there is no overlay for open editor buffers.
- **Validation.** `cli::check::verify_project` validates JS/TS/JSX syntax,
  static imports, aliases, JSON and WebAssembly, and `verify_test_files` adds
  test files. `check_project` then compiles with Slag and measures the snapshot
  payload. Errors are a `Result<(), CheckError>` chain, so only the first error
  is returned. Positions are often formatted into `JsSyntax`/`Import` message
  strings (`"path:line:column: ..."`) instead of being structured fields.
- **TypeScript and imports.** `ts::transpile` erases TypeScript in process and
  returns a source map; `ts::scan_imports` reports ESM/dynamic import
  specifiers; `ts::resolution_candidates` implements extension/index probing.
  `ts::TsError` has structured line/column fields, while `ImportSpecifier` has
  no source range yet and `ts::scan_imports` does not retain import spans.
- **Module resolution.** `korvid::paths` defines built-in modules and `node:`
  built-ins. `korvid::ResolvedImports` plus `PackageRoot` map a specifier from
  a referrer to a virtual package path such as
  `node_modules/.korvid/react@19.3.1/node_modules/react/index.js`, backed by
  immutable files in the `deps::Store`.
- **API contract.** `crates/contract/src/korvid.rs` is the Rust-owned schema
  for every `"korvid"` module declaration, exported function, interface,
  member and doc comment. `types/korvid.d.ts` is generated from it and the CLI
  already embeds the declaration file for `korvid init`.
- **CLI.** `crates/cli/src/lib.rs` is a thin hand-written dispatcher; commands
  live in `commands.rs` or top-level modules. There is no long-running
  command or JSON-RPC server yet.

The main work is therefore not a new analyzer. It is making the existing
analysis **collectable, structured, overlay-aware and incremental**, then
wrapping it in the LSP lifecycle.

## Design

### 1. Process, transport and placement

- The command is `korvid lsp`, run by the editor as a child process. It speaks
  JSON-RPC 2.0 with `Content-Length` framing on stdin/stdout. Stdout carries
  protocol frames only; diagnostics, tracing and internal errors go to stderr.
  `--stdio` is accepted as an explicit spelling of the default so editor
  configurations that always pass it work unchanged.
- One server instance owns one workspace root. The same `korvid` CLI binary is
  used; the server does not initialize GPUI, create a window, compile a runner
  or invoke Slag's application launch path.
- A standalone `korvid-lsp` binary can be split out later if startup time or
  resident memory becomes a problem. Keeping it in `crates/cli` initially
  avoids duplicating `manifest`/`project`/`check` logic or creating a second
  install path for users; the editor already needs the CLI for dev, build,
  install and test.
- **Protocol types:** depend directly on `lsp-types = "0.97"` (MIT; already in
  `Cargo.lock` through `gpui-base`/`gpui-component`) and use `serde_json`.
  Implement the small framing layer and dispatch loop in `crates/cli` rather
  than adding `tower-lsp`/Tokio or a second protocol model. A blocking stdio
  loop matches the CLI's existing thread/channel style and keeps the dependency
  surface small.
- **Threading:** a transport thread reads frames and forwards messages; the
  dispatcher maintains document state, handles lifecycle requests and forwards
  analysis jobs to a worker thread. The worker returns versioned results over a
  channel; the dispatcher writes responses/notifications back through a
  synchronized stdout writer. Results from an older document version or a
  cancelled request are dropped. This keeps a slow project check from blocking
  the next `didChange` or `shutdown` message.

### 2. Lifecycle and capabilities

`initialize` accepts:

- `rootUri`/`workspaceFolders` for the workspace root;
- `capabilities.general.positionEncodings` — advertise and use UTF-16 positions
  (the LSP default), which is also Slag's and the `ts` crate's offset model;
- `capabilities.textDocument` / `workspace` for incremental sync and optional
  watched-file registration.

The server advertises (phase 1–2):

- `textDocumentSync`: incremental open/change/close, with `didSave` supported
  as a notification;
- `publishDiagnostics` push notifications (the diagnostics provider);
- `completionProvider` with trigger characters for `.`, `/`, `"` and `'`;
- `hoverProvider` and `definitionProvider`;
- `workspace.workspaceFolders.supported = false` for v1 (single root).

Lifecycle details: `shutdown` stops analysis, responds `null`, and `exit`
returns exit code `0`; an `exit` before `shutdown` returns `1`, matching LSP.
Unknown methods return `MethodNotFound`; malformed frames or invalid params
return `ParseError`/`InvalidParams` without taking down the server. A
`$/cancelRequest` marks a pending analysis/request token cancelled.

### 3. Workspace root and document model

- On `initialize`, resolve the workspace root and look for `korvid.toml` at
  the root (then nearest ancestor for a single-file open). If no manifest
  exists yet, the server stays alive, does not spam diagnostics, and reports
  the missing manifest once via `window/logMessage`; once `korvid.toml` appears
  (watched file event or document save), it loads the project.
- Only `file://` URIs are accepted as workspace documents. URIs are decoded to
  filesystem paths and canonicalized for map keys (including Windows drive
  letter and percent-escape normalization); non-file URIs are answered with an
  error. Paths are displayed as project-relative paths in messages, matching
  CLI diagnostics.
- The document store keeps every open document at its latest version, with an
  LSP text-edit applier for incremental `didChange` ranges. All positions in
  the store and in analysis use 0-based LSP lines and UTF-16 character columns;
  conversion to `ts::Position` (1-based line/column, UTF-16) happens at the
  analysis boundary.
- `didClose` drops the overlay and falls back to the disk file. A document
  opened under the project root is added to the overlay even if it has not
  been saved yet; if it matches an include/test glob, project analysis sees it
  as a file even before it exists on disk. Overlay files are never written to
  disk.
- **Source overlay:** a `SourceOverlay` map of canonical path/relative path to
  text is passed into project loading and file verification. File reads check
  the overlay first, then the project root, then the immutable package store.
  Package-store files are never overlay targets; opening a store file is
  read-only. The overlay is cloned per analysis generation so worker results
  cannot race with edits.

### 4. Analysis pipeline and diagnostics

Analysis is layered so typing does not pay the cost of a full build:

1. **Document parse/erase** for each open JS/TS/JSX/TSX file: decode UTF-8,
   run `ts::transpile`/`transform_common_js` and `ts::scan_imports` (or the
   equivalent OXC parse), and collect syntax and TypeScript-erasure errors.
   The existing `ts::SourceMap::original_position` maps generated positions
   back to `.ts`/`.tsx` coordinates; Slag parse spans continue to use
   `module::map_position`.
2. **Project graph validation** after a debounce (150–250 ms, coalesced):
   load `Project` with the overlay and run the `check` validation in a
   **collect-all** mode. This covers manifest errors, entry/include errors,
   aliases, relative/package imports, JSON syntax and WebAssembly validation.
   A production `compile_project` pass is optional and delayed to save or
   explicit request; it is not run per keystroke.
3. **Resolution queries** for completion/hover/definition use the latest
   completed workspace snapshot plus the current document overlay. If the
   snapshot is older than the request's document version, the server computes
   the document-local answer immediately or waits for the matching generation.

The key refactor is a structured diagnostic type, for example:

```text
Diagnostic {
  path, range (start/end line + UTF-16 column),
  severity, code, message, related (path, range, message)
}
```

It is produced by a new `cli` analysis entry point (for example
`analysis::diagnose_project(project, overlay)`) and converted to
`lsp_types::Diagnostic` by the server. Existing public `CheckError`/`ProjectError`
display strings remain for CLI exit-code behavior; the analysis layer carries
the structured location alongside them instead of scraping `"path:line:column"`
text. `ts::ImportSpecifier` gains a source range/offset so import diagnostics
can point at the specifier; `verify_js` already has Slag request offsets, so it
can attach that structure to its `Import` diagnostic. Manifest parser errors
use parser-provided spans where available and otherwise anchor at the file's
first line rather than inventing a column.

Diagnostic policy:

- Source is always `"korvid"`; severity is `Error` for invalid syntax,
  manifest/entry/import failures, missing packages/targets and capability or
  native-package failures; `Warning` for non-fatal skipped optional packages
  and lint-like advice; `Information` is unused initially.
- Stable codes group the producer, not individual messages:
  `korvid.syntax`, `korvid.typescript`, `korvid.module`, `korvid.manifest`,
  `korvid.package`, `korvid.native`, `korvid.json`, `korvid.wasm`. Messages
  keep the existing actionable wording, including `run \`korvid install\``
  hints; no new auto-fix or network behavior is implied.
- Diagnostics are published for open documents and for `korvid.toml`/
  `korvid.lock` when they exist in the workspace. Project-level errors that
  have no better location are attached to `korvid.toml` (if present) or the
  importing document, never to a closed store path. On a new analysis the
  server publishes a fresh list (including an empty list to clear stale
  diagnostics); a closed document's published diagnostics are cleared unless
  the workspace itself still has an error attributable to it.
- `nodeEnv`: analysis defaults to development mode (`dev`/`run`/`test`, with
  `[dev.modules]` and `[dev.dependencies]`) so editing matches the live dev
  loop. A client setting can request production mode (`build`/`check`) for
  release-oriented diagnostics; the mode is stamped into the analysis key so
  switching it invalidates results. Test modules use the existing
  `verify_test_files` inclusion rules and dev dependency resolution.

### 5. Language features

#### Phase 1 — diagnostics

- Publish diagnostics from the pipeline above for open documents, manifest and
  lockfile.
- Debounce changes; cancel or discard stale analyses by document version and
  workspace generation.
- Report missing/stale `korvid.lock`, missing packages in the global store,
  `korvid install` guidance and native target constraints in the same shape
  as `check`, without running the installer.

#### Phase 2 — resolution, completion and hover

- **Module specifier completion** in `import ... from "..."` and literal
  `import("...")`: built-in modules (`korvid`, `korvid/react`, `korvid/kit`,
  `korvid/test`, supported `node:` built-ins), manifest aliases, relative
  files from `ts::resolution_candidates`, and declared package names from
  `korvid.lock`/resolved imports. The completion range covers the specifier
  string contents; invalid suggestions are filtered against the project's
  known files and resolved import table.
- **Go-to-definition:** relative and alias imports resolve to project files;
  package imports resolve through `ResolvedImports`/`PackageRoot` to the
  immutable store path (read-only); `"korvid"` modules resolve to the
  project's `korvid.d.ts` when present or to the server-provided virtual
  document `korvid://embedded/korvid.d.ts`, whose content is the embedded
  `types/korvid.d.ts` (served through `workspace/textDocumentContent`; the
  server also accepts its `didOpen`/`didClose` notifications without writing
  it to disk). Definition targets work for both saved and overlay files.
- **API completion and hover:** build a small completion index directly from
  `contract::CONTRACT` (module names, exported functions/constants/types,
  interface members, string-union values and doc comments), not by
  shelling out to `tsc`. The index covers `"korvid"`, `"korvid/react"`,
  `"korvid/kit"` and `"korvid/test"` and is compiled into the binary alongside
  the declaration generator. Identifier completions use the module import
  bindings; member completions use a lightweight syntactic receiver model
  (builder chains such as `div().`, `input().`, `uniformList().` and the
  `Style`/`StyleRefinement` callback surfaces). It is intentionally a helpful
  editor index, not a type checker; if the receiver cannot be identified
  confidently, the server offers only the module-level names and leaves deep
  member type checking to the editor's TS server.

Common completion/hover/definition behavior:

- Return `null` rather than an error when the cursor is outside a Korvid
  construct.
- Hover includes the signature and the contract doc comment; definitions
  include a readable project-relative/store path.
- If the client sends a request for a document version newer than the current
  workspace snapshot, use the document-local parse/scan result and schedule a
  workspace refresh rather than answering from a stale tree.

#### Later phases (not prerequisites)

- Workspace-wide diagnostics and a `workspace/diagnostic` / code-action path.
- Code actions that suggest `korvid install` or adding `korvid.d.ts`; the
  server may return an action label/command description, but execution stays
  in the editor/client and no file/process side effect is performed by the
  server.
- Editor interoperability with a `node_modules` link farm for the TypeScript
  language server (`docs/dependencies.md` follow-up); the Korvid LSP must work
  without `node_modules`.

### 6. Configuration and editor integration

Server settings (from `initializationOptions` or
`workspace/didChangeConfiguration`, all optional):

| Setting | Default | Meaning |
|---|---|---|
| `korvid.nodeEnv` | `"development"` | `"development"` uses dev aliases/deps; `"production"` matches `check`/`build` |
| `korvid.target` | host target | Target triple for native package selection and diagnostics |
| `korvid.diagnostics.workspace` | `false` | Also publish project diagnostics for closed workspace files |
| `korvid.trace` | off | Log protocol/analysis events to stderr (standard `$/setTrace` also honored) |

The editor command is simply `korvid lsp`. Typical client configuration
(snippets in the eventual docs):

- Neovim: `vim.lsp.start({ name = "korvid", cmd = { "korvid", "lsp" }, root_dir = ... })`
  with `root_markers = { "korvid.toml" }`.
- VS Code: a thin generic LSP client entry launching `korvid lsp` for
  `javascript`/`javascriptreact`/`typescript`/`typescriptreact`/`toml`
  documents and the `korvid.toml` pattern.
- Zed: an extension `language_servers` entry invoking `korvid lsp` for the
  same language IDs, with the project's `korvid.toml` as worktree root.

The server does not require an extension-provided client capability; all
features degrade to plain LSP requests when optional capabilities are absent.

### 7. Errors, logging and security

- Protocol errors are valid JSON-RPC error responses. Internal analysis errors
  become diagnostics/log messages (stderr and, for fatal startup problems,
  `window/showMessage`), never panics or protocol stdout noise.
- The server is read-only and offline: it reads the workspace, `korvid.lock`,
  and the content-addressed dependency store selected by the existing
  `deps::Store` environment (`KORVID_HOME` or platform cache). It never calls
  the registry, extracts tarballs, invokes `cargo`, or writes files.
- File-URI reads are constrained to workspace files, overlay documents, the
  embedded contract declaration, and dependency-store files reachable from the
  project's resolved import table. Commands that would mutate state are never
  dispatched from the server.
- Logs are opt-in (`korvid.trace`, standard `$/setTrace`) and go to stderr so
  an editor can surface them in its language-server log without corrupting
  JSON-RPC framing.

### 8. Testing and validation

- **Protocol unit tests** in `crates/cli` with in-memory reader/writer streams:
  Content-Length framing (including split reads, extra headers and malformed
  input), initialize/shutdown/exit ordering, unknown method, cancel and
  document version handling.
- **Acceptance tests** `crates/cli/tests/lsp.rs` spawn the real `korvid` binary
  with `korvid lsp`, write framed JSON-RPC messages to stdin and assert framed
  responses/publishDiagnostics on stdout. Cases:
  - `initialize`/`initialized`/`shutdown`/`exit` and clean process exit;
  - opening a JS or TS/TSX document with a syntax error and asserting the
    published range (including a multi-byte/emoji column) and source/code;
  - unsaved incremental `didChange` adding/removing an error;
  - invalid manifest and unresolved import/alias diagnostics at the right
    file/range;
  - missing lock/store package diagnostic with `korvid install` guidance;
  - relative/alias/package definitions and `"korvid"` completion/hover from
    the contract schema;
  - `didClose` clearing diagnostics and stale-analysis cancellation.
- **Shared analysis tests** in the owning crates: structured diagnostic
  conversion for every `CheckError`/`ProjectError`/`TsError` variant touched,
  overlay project loading and include/test glob interaction, and import span
  tests in `crates/ts`.
- **No format changes:** snapshots, footer/payload, JS API contract and
  `types/korvid.d.ts` stay unchanged. `just gate` and the existing acceptance
  suite remain the compatibility baseline; the new server must not write to
  the project or store during tests (fixtures use a temporary `KORVID_HOME`).

### 9. Implementation order

1. **Protocol skeleton and lifecycle** (`crates/cli/src/lsp/` + `korvid lsp`):
   framing, dispatcher, initialize/shutdown/exit, document store with
   incremental edits, stderr tracing, protocol unit tests.
2. **Overlay project loading and structured diagnostics** in `cli`/`ts`:
   `SourceOverlay`, collect-all analysis entry point, import spans, diagnostic
   codes/severity, conversion to LSP ranges; no new language features yet.
3. **Phase 1 diagnostics** over stdio with debounce, worker generation tokens,
   manifest/lock/package diagnostics and `korvid.toml`/`korvid.lock` publish;
   end-to-end LSP acceptance tests.
4. **Phase 2 navigation and completion**: import/alias/package definition,
   specifier completion, contract-backed module/API completion and hover;
   virtual `korvid.d.ts` document.
5. **Workspace polish**: watched manifest/lock/plugin changes, configuration
   (`nodeEnv`/`target`), workspace diagnostics option, editor integration
   docs and (if needed) a lightweight `korvid-lsp` binary split.

## Alternatives considered

| Alternative | Why not (for the first implementation) |
|---|---|
| Separate `korvid-lsp` binary from day one | Requires moving or feature-gating `manifest`/`project`/`check` out of the CLI crate to avoid linking GPUI/Slag; the CLI is already required by users. Keep the server in `crates/cli` and split only if measured startup/RSS justifies it. |
| `tower-lsp` or another async LSP framework | Adds Tokio and an async runtime to a blocking CLI for a small protocol surface; `lsp-types` + a hand-written channel loop fits the repository's stack and keeps cancellation/versioning explicit. |
| Reuse the editor's TypeScript language server only | It cannot resolve Korvid manifest aliases, virtual package paths, native package rules or `korvid check` diagnostics, and there is no `node_modules` by design. The two servers complement each other. |
| Parse `korvid check` stderr and forward it | Fail-fast output loses multiple errors, positions live in formatted strings, and there is no overlay or incremental invalidation. A shared structured analysis API is cheaper and more testable. |
| Run `korvid check`/`tsc` as a child process per edit | Process startup, duplicate parsing, no unsaved-buffer overlay, and `tsc` is not a Korvid dependency. The in-process OXC/Slag layers are already available. |
| Auto-run `korvid install`, `build` or app code from the server | Side effects, network access and security boundaries belong to explicit CLI commands; editors should only display diagnostics and suggestions. |
| Pull diagnostics (`textDocument/diagnostic`) first | Push `publishDiagnostics` works with every LSP client and matches the worker/notification model; pull diagnostics can be added later without changing analysis. |
| Analyze every project file on every keystroke | Too expensive for large JS/TS projects and duplicates the editor's incremental parser; document-local analysis plus debounced workspace validation gives fast feedback. |

## Risks and open questions

- **CLI process weight.** Launching the full `korvid` binary as an editor child
  process links GPUI/Slag even though the server does not initialize them.
  Measure startup time and RSS before committing to the embedded placement; if
  it is noticeable, extract a lightweight `analysis` library and
  `korvid-lsp` binary.
- **Structured diagnostics refactor.** `CheckError`/`ProjectError` currently
  mix machine fields and display strings (`path:line:column` in `Import` and
  `WasmInvalid` messages). The analysis layer needs a deliberate conversion
  table and tests for every new/changed variant; otherwise the LSP will
  diverge from `korvid check`.
- **Manifest spans.** The `toml` parser may not expose a precise span for every
  semantic validation error. Start with parser spans where available and
  file-start anchors for semantic rules; do not fabricate columns.
- **Package/editor interoperability.** Definition targets inside the immutable
  store are read-only and virtual package paths are not a `node_modules` tree.
  Decide later whether to add a virtual `korvid://` document scheme or a
  link-farm bridge for `tsc`/other editors.
- **Overlap with the editor's TS server.** Completion/hover for general JS
  identifiers is out of scope; Korvid must not emit duplicate diagnostics or
  misleading type suggestions. Keep the contract-backed index clearly
  scoped and let the TS server own general type semantics.
- **Watch/reload behavior.** `korvid.lock` and the dependency store can change
  while an editor is open; the server must invalidate workspace snapshots and
  republish without dropping open-buffer contents. Watched-file capability
  support varies by client; the fallback is save/open events.
- **Multi-root and multi-project sessions.** One root per server is assumed;
  editors that open several Korvid folders in one workspace need one server
  instance per folder until multi-root analysis is designed.
