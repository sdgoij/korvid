# ADR 007 — Snapshot format v1

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/cli.md`, ADR 005 (basic runners), ADR 006 (module resolution),
  ADR 008 (shared layout)

## Context

Both build modes produce a single executable containing the user's JavaScript,
WebAssembly, assets and application metadata. The runtime must find that
snapshot from the executable itself without extraction, and must refuse a
snapshot built for an incompatible runtime instead of misreading it. The format
is baked into every shipped app, so it is locked here before implementation.

Slag at the pinned rev (`3d84375db69728565047fac4bbea8c20cd7720bc`) exposes
`Context::add_module_source` with `ModuleSourceKind::{Js, Json, Text, Bytes}`,
`compile_module`/`instantiate_module`/`evaluate_module`, and `HostHooks` for
module resolution, so the snapshot can be pure data loaded into Slag without
engine changes.

## Decision

The artifact is:

```text
[runner executable][payload][footer]
```

All integer fields are little-endian. The footer is the last 64 bytes.

### Footer (64 bytes)

| Offset | Size | Field |
|---:|---:|---|
| 0 | 16 | magic: `b"KORVID-SNAP\0\0\0\0\0"` |
| 16 | 4 | `format_version` (u32) = `1` |
| 20 | 4 | `flags` (u32) = `0` (reserved) |
| 24 | 2 | `api_major` (u16) |
| 26 | 2 | `api_minor` (u16) |
| 28 | 8 | `payload_len` (u64) |
| 36 | 8 | `payload_checksum` (u64), FNV-1a 64-bit over the payload bytes |
| 44 | 20 | reserved, zero |

`api_major`/`api_minor` are the JS bindings API version carried by
`types/korvid.d.ts` (initially 0.1). A runner refuses a snapshot when
`format_version` is not understood or when `api_major`/`api_minor` do not match
its own prelude/API version, naming both versions in the error.

### Payload

```text
magic          [u8; 16]  b"KORVID-PAYLOAD\0\0"
format_version u32       = 1
file_count     u32
manifest_len   u32
program_len    u32       length of the compiled Slag snapshot (0 in a source payload)
manifest_json  [u8; manifest_len]   UTF-8 JSON
file_table     file_count entries (sorted by path, byte order):
    path_len   u32
    path       UTF-8, project-relative, '/' separators, no leading '/'
    kind       u8   1=js 2=json 3=text 4=bytes
    flags      u8   = 0
    reserved   [u8; 2] = 0
    offset     u64  distance from the payload start to the file bytes
    size       u64
file_bytes     concatenated in table order; each file starts 8-byte aligned
program_bytes  [u8; program_len]  compiled Slag realm snapshot, 8-byte aligned
```

`manifest_json` contains the app metadata (`name`, `version`), `entry` (module
path), `capabilities` (e.g. `fs`), and the build record (`cli` version, Slag
rev, target triple). File bytes are uncompressed in v1; compression is a future
format-version change.

A **compiled payload** (`program_len > 0`, ADR 017) carries the JS module graph
and prelude as one Slag realm snapshot in `program_bytes`, which ends at the
payload end. Its file table contains only non-JS files (assets, JSON/text,
WebAssembly): JavaScript sources are compiled away and the entry module is not
a file entry. A **source payload** (`program_len = 0`, used by dev/test until
ADR 016 lands) keeps every file, including JavaScript, in the table and
requires the entry to be a `js` file. The encoder and decoder reject a compiled
payload carrying a `js` entry or an entry path in the file table.

The checksum detects corruption, not tampering: the payload has no
authentication (app authors are trusted).

### Loading

1. The runner reads the last 64 bytes of `current_exe()` (or, for development
   only, a payload-path override when implemented), validates the footer magic,
   `format_version`, and API version.
2. It computes the payload offset as `file_len - 64 - payload_len`, reads the
   payload, verifies the FNV-1a checksum, and validates the payload magic and
   `format_version`.
3. It reads the file table and `manifest_json` into memory. No files are
   extracted to disk; files are exposed to the asset source by their logical
   paths. A source payload registers its files with Slag
   (`Context::add_module_source`); a compiled payload installs the host surface
   first and restores `program_bytes` with `Context::read_snapshot_with_modules`.
4. Any failure (missing footer, wrong magic, length overrun, checksum mismatch,
   unsupported version, invalid manifest, table path escape) aborts startup
   with a diagnostic naming the check that failed.

The payload itself is target-independent; only the surrounding runner is
platform-specific. File ordering, alignment and offsets are deterministic so
identical project inputs produce an identical payload.

## Consequences

- The runtime reads its own snapshot in one pass; startup cost is bounded by
  the file read and checksum plus Slag's module parsing.
- Compatibility failures happen before any JS runs, with both versions named.
- The footer has room (flags/reserved) for future fields without a format bump
  only if interpreted as zero in v1; any new meaning bumps `format_version`.
- Debuggers/source maps see project-relative paths from the table and from
  the module names carried in the compiled Slag snapshot.
- Changing the magic, layout, checksum algorithm, or API-version rule requires a
  new ADR and `format_version` bump; apps built under v1 keep working on
  runners that support v1.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Embed snapshot with `include_bytes!` in the runner | Forces a Rust relink whenever JS changes (especially costly in full mode) and cannot reuse one runner for many apps |
| Zip/tar extraction beside the executable | Requires a writable directory, leaves artefacts, and adds extraction failure modes |
| JSON-only snapshot with inline base64 | Bloats binary assets and requires a full parse of large blobs; still needs a footer to find it |
| Footer-less trailing payload with an entry table | Cannot locate the payload reliably without scanning; version fields have no fixed home |
| Signed/authenticated payload | No key management exists and app authors are trusted; the checksum is for corruption only |

## Amendment log

- 2026-12-27: the format is not frozen before the `v0.1.0` tag. Format v1
  changes land in place without a format-version bump; ADR 017 replaces JS
  sources in the payload with a compiled Slag snapshot. From `v0.1.0` onward,
  any change to this format again requires a new ADR and a format-version
  bump.
- 2026-12-27: ADR 017 landed: the payload header gained `program_len` and the
  payload a trailing `program_bytes` section; a compiled payload drops `js`
  entries and carries the entry inside the program, while a source payload
  (`program_len = 0`) keeps the earlier shape.
- 2026-12-30: ADR 027 landed: the payload header gained `native_count`, the
  payload format version is now `2` for new payloads, and a sorted
  native-asset table plus 8-byte-aligned `native_bytes` section follow the
  file table and file bytes (before `program_bytes`). The footer stays
  `format_version = 1`; the decoder reads both payload format `1` (no native
  table) and `2`. Native assets are not file-table entries and cannot be
  imported as JS.
