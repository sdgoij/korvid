# ADR 005 — Basic mode embeds runners for the supported target matrix; no signing in v1

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 007 (snapshot format), ADR 008 (shared layout)

## Context

`basic` mode packages an app without a Rust toolchain on the user's machine by
appending the snapshot to a prebuilt runner that the CLI embeds at CLI build
time. The open choices were whether the CLI embeds only the host runner or the
whole supported target matrix, and how to handle code signing (especially on
macOS, where appending bytes invalidates an existing signature).

## Decision

- The release CLI embeds prebuilt `runner` executables for the
  **supported target matrix**, not only the host. The initial matrix is
  Windows x86_64 (`x86_64-pc-windows-msvc`), Linux x86_64
  (`x86_64-unknown-linux-gnu`) and macOS arm64/x86_64. The matrix is fixed per
  CLI release; `korvid doctor` reports which runners are embedded.
- `korvid build --mode basic` selects the runner for the host target or
  `--target <triple>` and writes `runner + payload + footer`. If the target's
  runner is not embedded, the CLI fails with an error naming the missing target
  and suggesting `--mode full`.
- The CLI's `build.rs` receives the runner artifacts via
  `KORVID_RUNNERS_DIR` and generates a `runners.rs` table with
  `include_bytes!` entries, following the `pietrs` runner embedding model.
- Runner features are fixed per CLI release. The default runner keeps Slag's
  WebAssembly support (including native wasm compilation) and the Cranelift
  JIT. Lighter variants are not part of v1.
- **No code signing or notarization is performed in v1**, on any platform.
  `korvid build` writes the raw executable bytes.
- On macOS this means the appended payload invalidates any existing code
  signature and the output is not distribution-ready. That caveat is
  documented; a future ADR will define signing/notarization (and the app-bundle
  question) before a macOS release needs it.

## Consequences

- `--target` works offline for every embedded target; the payload is
  architecture-independent.
- The CLI binary grows roughly by the sum of the embedded runners. This is
  accepted for v1 in exchange for cross-packaging without a toolchain.
- Embedding the matrix means the release pipeline builds each runner on its
  own native runner (GPUI links platform graphics libraries) and passes the
  artifacts to the CLI build.
- Missing runner → actionable error; custom features / custom Rust still
  require `--mode full`.
- macOS basic outputs are unsigned and may need manual re-signing; Windows
  signing and installers remain future work. This is a deliberate deferral,
  not a forgotten requirement.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Host-only runner embedded | Smaller CLI, but `--target` cannot work and the main packaging advantage disappears |
| Download runner packs on demand | Network and cache complexity; breaks the offline, single-CLI story |
| Sign inside `korvid build` | Requires platform signing identities and certificates; adds keys/passwords to the tool before there is a release process to own them |
| Make macOS basic-mode only after signing exists | Simpler first target, but leaves the matrix asymmetric; the unsigned caveat is explicit until signing lands |

## Amendment log

- 2026-12-27: the `basic` name and `--mode full` escape hatch are replaced by
  the stock runner and host plugins (ADR 015). The embedded target matrix,
  `KORVID_RUNNERS_DIR` build pipeline and no-signing rule remain unchanged.
- 2026-12-29: The prebuilt runner matrix and `KORVID_RUNNERS_DIR` staging are
  replaced by build-time runner compilation (ADR 023): `crates/cli/build.rs`
  compiles the runner for the host and any cross target whose toolchain is
  available, and `korvid build` selects from the compiled table. Cross-target
  packaging remains supported; the no-signing rule is unchanged.
- 2026-12-30: The no-signing rule is superseded by
  [ADR 028](0028-platform-signing.md): `korvid build` signs the final output
  after appending the payload (macOS ad-hoc by default / Developer ID identity,
  opt-in Windows Authenticode; notarization and app bundles remain open).
