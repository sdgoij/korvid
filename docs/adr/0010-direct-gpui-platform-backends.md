# ADR 010 — GPUI backends are selected per target, not through `gpui_platform`

- Status: Accepted
- Date: 2026-12-27
- Related: ADR 009 (runtime stack; amends its GPUI platform selection), `docs/plan.md`

## Context

ADR 009 named GPUI 0.3 through the `gpui_platform` selector crate. Resolving the
workspace with the pinned Slag rev
(`3d84375db69728565047fac4bbea8c20cd7720bc`) fails before any code compiles:
`gpui_platform 0.3.0` depends on `gpui_platform_web`, whose
`unicode-properties = "=0.1.3"` pin conflicts with Slag's `unicode` crate
requirement `unicode-properties = "0.1.4"` (`^0.1.4`). Cargo resolves
target-specific dependencies for every target in a workspace's lockfile, so the
conflict exists on desktop hosts even though the web backend is never built
there.

The alternatives were rejected: relaxing Slag's pin (violates ADR 009's pin),
patching a third-party crate's manifest (`[patch.crates-io]`), or removing the
web backend's feature unification (not possible; it is a target dependency of
`gpui_platform`). The platform crates themselves (`gpui_platform_windows`,
`gpui_platform_macos`, `gpui_platform_linux`) depend on `gpui` and the host's
windowing stack and are unaffected.

## Decision

The `korvid` crate selects GPUI's backend crate directly for the host target
instead of depending on `gpui_platform`:

- Windows: `gpui_platform_windows` (default features, which include the D3D11
  renderer);
- macOS: `gpui_platform_macos` with the `font-kit` feature (otherwise GPUI
  draws no text);
- Linux/FreeBSD: `gpui_platform_linux` with `wayland` and `x11`.

`korvid::runner` builds the `gpui::Application` with
`Application::with_platform(<platform>)`; its private `platform(headless)`
helper is the single place the targets differ. The `wayland`/`x11`/`font-kit`
features are still named explicitly for the same reason ADR 009 gives. The GPUI
version (`0.3`) and the Slag pin are unchanged.

## Consequences

- Workspace resolution succeeds with the Slag pin; `gpui_platform_web` and
  `unicode-properties 0.1.3` never enter the dependency graph.
- Adding a desktop target means adding its `gpui_platform_*` dependency and a
  `platform()` arm in `runner.rs`, not editing a feature list.
- The direct `platform()` function is where platform startup differs; `run`,
  `run_with` and the host are target-independent.
- If `gpui_platform_web` or Slag's `unicode` requirement later changes so the
  versions overlap, returning to `gpui_platform` is a small revert that
  supersedes this ADR.
- The Linux backend's accesskit/ashpd stack resolves `zbus 5.19`, which carries
  RUSTSEC-2026-0724; `deny.toml` ignores it with a pointer to GPUI's Linux
  backends (the fixed `zbus >= 6.9` is outside those crates' `^5` requirement).

## Alternatives considered

| Alternative | Why not |
|---|---|
| Keep `gpui_platform` and bump Slag to a rev compatible with `unicode-properties 0.1.3` | Violates the ADR 009 pin and adds migration work unrelated to M0; the pin is deliberate |
| Patch `gpui_platform_web`'s manifest with `[patch.crates-io]` | Vendoring a third-party crate to change one version constraint is a maintenance burden and hides the incompatibility |
| Depend on `gpui` alone and implement window creation per OS | Rebuilds what the published backend crates already are; higher risk than depending on them directly |
| Drop `unicode-properties` from Slag | The engine is an external dependency and the incompatibility is on the UI side's wasm-only crate |

## Amendment log

None.
