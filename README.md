# Korvid

Korvid builds desktop applications with [GPUI](https://gpui.rs/) and
JavaScript, running on the [Slag](https://github.com/sdgoij/slag) engine. The
`korvid` tool packages a project's JS, WebAssembly and assets into a single
executable whose UI is rendered natively by GPUI.

The name is intentionally decoupled from Slag ([ADR 001](docs/adr/0001-name-korvid.md)).

## What is in the box

- **Bindings** (`crates/korvid`, the `"korvid"` ES module): a chained builder
  API for flex layout and styling, GPUI interaction states, pointer/key/focus
  events, component-local hooks, contexts, auto-tracked shared entities, async
  `openWindow`, native single-line text input with IME and clipboard support,
  images, SVG and canvas painting, ARIA accessibility properties and a
  virtualized `uniformList`. The contract is
  [`types/korvid.d.ts`](types/korvid.d.ts), generated from the Rust schema in
  [`crates/contract`](crates/contract).
- **CLI** (`korvid`): `init`, `check`, `build`, `run`, `dev`, `test`, `doctor`
  and `clean` over a strict `korvid.toml` manifest. `korvid build` compiles
  the JavaScript module graph and prelude into a Slag realm snapshot and
  appends the target-independent payload to a runner binary; `run`/`dev`/`test`
  read the project from disk and `dev` reloads the JS realm in process while
  reusing the window. Iterating on JavaScript never rebuilds Rust.
- **Stock and plugin hosts**: by default the CLI embeds prebuilt runners at
  CLI build time and needs no Rust toolchain. A project with a root `Cargo.toml`
  carrying a `#[korvid::plugin]` library crate builds its own host with Cargo
  and extends the app through `HostPlugin`/`HostBuilder`.
- **Headless tests**: `korvid test` runs `*.test.js` / `*.test.ts` modules on
  the real host and prelude through the built-in `"korvid/test"` module, with
  no display required; `--filter <text>` selects tests by name or file path.
- **TypeScript in process**: `.ts`/`.tsx`/`.mts` modules are erased with OXC
  inside Korvid (no Node or type checker); `.d.ts` files stay assets, module
  keys keep their source paths and diagnostics map back to TypeScript
  coordinates (ADR 025).
- **React support**: the built-in `"korvid/react"` adapter runs React 19
  apps through `react-reconciler` against Korvid's descriptor tree, with
  synthetic events, controlled inputs, focus and ARIA mapping and no React
  dependency in Korvid itself. See [`docs/react.md`](docs/react.md).

## Quick start

```sh
korvid init my-app
cd my-app
korvid dev
```

`korvid init` scaffolds `korvid.toml`, `src/main.js`, `korvid.d.ts` and
`tsconfig.json`. A minimal app looks like this:

```js
import { div, rgb, useState } from "korvid";

function Counter() {
  const [count, setCount] = useState(0);
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .p(16)
    .child(`Count: ${count}`)
    .child(
      div()
        .id("increment")
        .bg(rgb(0x4f46e5))
        .rounded(6)
        .px(12)
        .py(6)
        .cursorPointer()
        .child("Increment")
        .onClick(() => setCount((n) => n + 1)),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
}
```

For TypeScript, `korvid init --template typescript my-ts-app` scaffolds the
counter fixture as `src/main.ts` + `src/counter.ts` with a `.test.ts` suite
and a `tsconfig.json`; Korvid erases types in process, so no Node or `tsc` is
needed to run or test it (`tsc` can still type-check the project).

For React, `korvid init --template react my-react-app` scaffolds a project with
the built-in `"korvid/react"` adapter, an editable `vendor-src/app.jsx`, a
prebuilt `src/vendor/app.js` bundle (React + `react-reconciler`), a `korvid test`
suite and a `tsconfig.json` with `jsx: react-jsx`. Rebuild the bundle after
editing JSX with `npm install` (once) and `npm run build:vendor`; see
[`docs/react.md`](docs/react.md).

`korvid dev` reloads JS and assets on save without restarting the window;
data-only hook slots, keyed entities, input text/selection and focus survive
the reload; manifest or host-plugin Rust changes restart the process (plugin
projects that depend on `korvid-plugin` can opt in to `korvid dev
--dynamic-plugin` to reload the plugin cdylib in process, ADR 024).
`korvid build` writes the executable to `dist/<name>`: a project without Rust
uses the embedded stock runner; a project with a host plugin builds its host
crate with Cargo. `korvid build --profile dev` selects the debug profile for
plugin hosts, and `korvid run -- --flag` runs once from source, forwarding
arguments to the app as `process.argv`.

## Workspace

| Path | Holds |
|---|---|
| `crates/korvid` | Bindings library: host bootstrap, JS prelude, conversion, dispatch, `HostBuilder`, runner runtime, disk source and dev reload |
| `crates/glob` | Shared include-glob patterns for the manifest and disk source |
| `crates/contract` | Rust-owned JS API schema and generator for `types/korvid.d.ts` |
| `crates/runner` | Thin packaged binary over `korvid::runner::run_packaged_with_plugin(NullPlugin)` used as the embedded runner |
| `crates/cli` | The `korvid` binary: manifest, snapshot encode/decode, stock/plugin builds, dev and test workflows |
| `crates/ts` | Shared in-process TypeScript erasure, source maps and TS-aware resolution (ADR 025) |
| `crates/macros` | `#[korvid::plugin]` proc macro exporting the plugin symbol the generated host links |
| `crates/plugin` | `korvid-plugin`: std-only C-ABI and trampolines for the dev-only dynamic plugin cdylib (ADR 024) |
| `types/korvid.d.ts` | Generated JS API contract (source of truth: `crates/contract/src/korvid.rs`) |
| `docs/` | Plan, design docs and the accepted [ADRs](docs/adr/README.md) |
| `examples/` | Fixture apps: `counter`, `assets`, `input`, `list`, `host`, `react`, `typescript` |

Design details live in [`docs/bindings.md`](docs/bindings.md) (bindings),
[`docs/cli.md`](docs/cli.md) (manifest, snapshot format, CLI),
[`docs/react.md`](docs/react.md) (React custom renderer and tooling) and
[`docs/plan.md`](docs/plan.md) (milestones, remaining questions).

## Building and testing

The workspace pins Rust in `rust-toolchain.toml` (see
[`CONTRIBUTING.md`](CONTRIBUTING.md) for the Linux build packages). GPUI is
`0.3`, Slag is pinned by revision, and all workspace commands live in the
`Justfile`:

```sh
just gate        # fmt, clippy, cargo-deny, strict tsc, workspace tests, doc tests
just fast        # fmt, clippy, types, tests — the inner loop
cargo build -p cli
cargo test --workspace
```

`just gate` is what CI runs. The `dist/` and `target/` directories are build
outputs and are not tracked.

## Status

Korvid is pre-1.0 and both deliverables are usable today: the bindings cover
styling, components and hooks, entities and contexts, events and focus, text
input, assets and canvas, accessibility and virtualized lists; the CLI covers
stock and plugin builds, disk-run `dev` with in-process realm reload, `check`
and headless JS tests, with `examples/` as fixtures exercised in CI. Remaining
work and open questions are tracked in
[`docs/plan.md`](docs/plan.md).

## Contributing

Read [`CONTRIBUTING.md`](CONTRIBUTING.md) before changing code; it is the
working agreement for the gates, tests, invariants and commit rules.
[`AGENTS.md`](AGENTS.md) points to it.

## License

Dual-licensed under either of Apache License, Version 2.0 or the MIT License,
at your option. See [`LICENSE.md`](LICENSE.md).
