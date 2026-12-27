# ADR 001 — The project is named Korvid

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/naming.md`, ADR 007 (snapshot magic), ADR 008 (crate layout)

## Context

The project needs a name for the bindings crate, the JavaScript module, the CLI
and the snapshot format. The working name was `slagpui`, a literal union of the
engine (Slag) and the UI framework (GPUI). It is seven letters with an awkward
`gp` cluster and couples the product name to the engine; the decision was to
keep the public name decoupled from Slag for now.

`docs/naming.md` records the namespace research (crates.io, npm, `.com`/`.dev`/
`.app` RDAP, GitHub handles and repository search). Most short dictionary words
in the smelting and UI vocabulary are already taken on crates.io and npm, and
nearly every 4–6 letter `.com` is registered.

## Decision

The project is named **Korvid** (lowercase `korvid` for identifiers).

- crates: `korvid`, `runner`, `cli`
- CLI binary: `korvid`
- JavaScript module: `"korvid"`
- manifest: `korvid.toml`
- declaration file: `types/korvid.d.ts`
- snapshot magic: `KORVID-SNAP` / `KORVID-PAYLOAD` (ADR 007)

The public names carry no `Slag` or `GPUI` token. Technical documentation,
dependencies and licence/credits may name Slag as the JavaScript engine and
GPUI as the UI framework.

The name comes from *corvid*: crows, ravens and magpies are tool-using problem
solvers, and they are coal-black like slag. It is short (six letters), easy to
type, and worked as a standalone product name rather than an engine prefix.

Availability at the time of the decision (2026-12-27): crates.io and npm free;
`korvid.dev` and `korvid.app` free; `korvid.com` parked for sale; the GitHub
handle `korvid` is taken by an unrelated user; 13 small/unrelated repositories
matched a name search. Those facts were recorded in `docs/naming.md`.

## Consequences

- All design documents and code use `Korvid`/`korvid`; the repository directory
  name is not a compatibility surface but should be renamed when convenient.
- The name is independent of the engine, so a future engine change does not
  force a rename.
- `korvid.com` is not owned; if it is wanted, it must be acquired. Development
  and documentation can start on `.dev`/GitHub without it.

## Alternatives considered

| Alternative | Why not |
|---|---|
| `slagpui` | Working name; couples brand to Slag and is awkward to type |
| `slagui` | Clean availability, but still carries the engine name; rejected to keep the brand decoupled |
| `slagio` | Strong brand, but carries the engine name and the GitHub handle is taken |
| `slago` | Five letters, but `.com` and GitHub handle are taken and it reads like Slag |
| `spelter`, `pyral` | Good metallurgy/fire stories, but `.com`/`.app` and GitHub handles are taken |
| `pumice`, `fabbro`, `fucina` | Domains and handles taken, or too obscure to type |

## Amendment log

None.
