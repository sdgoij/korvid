# ADR 018 — Rust-owned JS contract schema generates `types/korvid.d.ts`

- Status: Accepted
- Date: 2026-12-28
- Related: `types/korvid.d.ts`, `crates/contract`, `crates/korvid/src/prelude.js`, `crates/korvid/src/convert.rs`

## Context

`types/korvid.d.ts` is the contract for the built-in `"korvid"` and
`"korvid/test"` JS modules, but it was hand-written in parallel with
`prelude.js` and `convert.rs`. Exports were checked by one prelude test, while
the 156 style methods, roles, events, window options and docs could drift
silently. The contract duplicated the implementation in a third place.

Rust already owns the validation and conversion rules that decide what the
runtime accepts, and the prelude owns the JS-facing builders. The missing piece
was an explicit schema that owns the *public declaration* of both.

## Decision

- **The Rust schema in `crates/contract/src/korvid.rs` is the source of truth
  for the JS API contract.** It describes modules, docs, interfaces, type
  aliases, string unions, functions, constants and imports.
- **`crates/contract` generates `types/korvid.d.ts`.** `cargo run -p contract`
  writes the file; `--check` fails when the checked-in file differs.
  `just types-fix` regenerates it and `just types` runs the check before `tsc`
  over the usage fixture (`just gate` therefore rejects a stale declaration
  file).
- **`types/korvid.d.ts` is generated, not edited by hand.** `korvid init` and
  the bindings' tests keep embedding the checked-in file via `include_str!`.
- **The schema is also checked against the runtime inventory.** A prelude
  conformance test compares the `Style` method names in the schema with
  `prelude.js`'s `styleMethods` keys and `convert.rs`'s style keys, so a new
  style method must land in the schema, the prelude and the converter together.
- **The pre-existing export-name test remains**: every runtime export must be
  declared by the generated contract.

## Consequences

- Changing the JS API means editing `crates/contract/src/korvid.rs`, running
  `just types-fix`, and updating `types/api-usage.ts`/tests in the same commit.
- The declaration file is deterministic and carries its JSDoc from the schema;
  generation covers the whole file, including the file header and both
  modules.
- The contract crate depends only on the standard library, so generation is
  cheap and does not link GPUI or Slag.
- The schema is Rust source with a small declaration builder, not a TypeScript
  parser; types inside fields remain TypeScript type strings, which keeps the
  schema expressive without building a second type system.
- A missing type-level difference in interfaces/methods is not caught by the
  style inventory test; `tsc` over `types/api-usage.ts` covers the usage surface
  and new APIs add fixtures as before.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep `types/korvid.d.ts` hand-written and add more drift tests | Still three places to edit; the contract cannot be regenerated and docs stay duplicated |
| Generate only the `Style` block from a Rust table | Solves the largest list, but leaves the rest of the declaration file hand-maintained and does not make the schema authoritative |
| Parse `convert.rs`/`prelude.js` at generation time | Heuristic signatures, overloads and docs cannot be derived reliably from runtime code; a schema makes the intent explicit |
| Write the contract in TypeScript and emit `.d.ts` with `tsc` | Makes TypeScript the source of truth instead of Rust; still needs a separate Rust-side inventory for implementation sync |
| Build a TypeScript type parser and derive the schema from the old file forever | The old file is removed as an input; a parser adds maintenance without improving the generated contract |
