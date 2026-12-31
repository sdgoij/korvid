# ADR 031 — CommonJS named imports are wrapper/adaptor-mediated

- Status: Accepted
- Date: 2026-12-31
- Related: ADR 026 (npm dependencies), ADR 027 (native packages),
  ADR 030 (DOM/CSS compatibility layer), [`docs/dependencies.md`](../dependencies.md),
  [`docs/vscode-probe.md`](../vscode-probe.md)

## Context

Korvid's mapping layer deliberately runs CommonJS package files through a
static transform that imports literal `require("...")` calls and exposes the
final `module.exports` as the ESM default export. ADR 026 recorded named
CommonJS export synthesis as an open follow-up.

The VS Code probe exposed how this behaves with real browser-oriented packages.
`vscode-oniguruma` and `vscode-textmate` ship as UMD bundles: their exports are
created by a bundled module factory (`module.exports = t()`) or are mutated on
a local `exports` object inside a webpack runtime. Default imports work;
`import * as oniguruma` exposes only `default`, and a named import fails at
link time with `Module vscode-oniguruma does not export loadWASM`.

There is no reliable static shape to synthesize for these packages. A bundle
can create and mutate export objects at runtime, and CommonJS permits runtime
addition/deletion. ESM named exports are static and live-linked; a transform
that guesses a snapshot from the source would silently expose the wrong surface
or break at runtime.

## Decision

- **CommonJS modules continue to expose only a default export.** The transform,
  resolver and runtime loader keep the existing default-only mapping.
- **Named imports from CommonJS require an explicit wrapper or adapter.**
  Projects map a compatibility specifier to a small wrapper module that
  imports the package default and re-exports the supported names explicitly.
  Package-specific built-in adapters follow the existing adapter model
  (ADR 027) when a shared wrapper is warranted.
- **No static named-export synthesis.** Do not infer named exports from
  `module.exports = { ... }`, `exports.foo = ...`, `Object.defineProperty`, or
  UMD/webpack bundle structure. The inference is either incomplete or
  misleading, and partial support would make the compatibility contract depend
  on each package's minification/bundling.
- **Keep the link diagnostic.** A named import from a default-only CommonJS
  module remains a named link error identifying the module. `import * as`
  remains legal but exposes the default under `.default`.
- **Wrappers make the supported subset visible.** A wrapper is a normal project
  module, so it is checked, bundled and hot-reloaded like app code; the
  package's unsupported names stay absent rather than appearing as `undefined`.

An adapter wrapper is intentionally small, for example:

```js
// src/adapters/oniguruma.js
import oniguruma from "vscode-oniguruma";

export const loadWASM = oniguruma.loadWASM;
export const createOnigScanner = oniguruma.createOnigScanner;
export const createOnigString = oniguruma.createOnigString;
export const { OnigScanner, OnigString } = oniguruma;
```

```toml
[modules]
"oniguruma" = "src/adapters/oniguruma.js"
```

App code imports `"oniguruma"`; the wrapper imports the actual package specifier.

## Consequences

- Most CommonJS packages that only need a default import work without extra
  work; named-import packages need a small, explicit wrapper.
- A VS Code port will need a set of these wrappers for its UMD/bundled
  dependencies (or upstream ESM builds where available). This is a visible
  compatibility surface rather than hidden magician logic.
- The package graph stays simple: no module evaluation during static analysis
  and no runtime export-name enumeration.
- If a real package later proves that static synthesis is safe and worthwhile,
  it requires a new ADR; this decision does not add a partial path.

## Alternatives considered

- **Static named-export synthesis.** Fast for simple `module.exports = { a }`
  files, but cannot see through UMD/webpack factories and can disagree with
  runtime mutations. Rejected as incomplete and misleading.
- **Runtime export-name enumeration / namespace proxy.** Could expose whatever
  the evaluated object contains, but ESM imports are statically linked before
  evaluation and Slag's module linker requires declared exports. Rejected.
- **Install-time generated wrappers.** Would need to evaluate or bundle the
  package during install (and guess names for UMD bundles), violating the
  no-scripts, no-evaluation install model. Rejected.
- **Require upstream ESM only.** Many important packages (including VS Code's
  dependencies) are still CommonJS; default-import support plus wrappers is
  the practical compatibility layer.

## Suggested implementation order

1. Document the wrapper pattern in `docs/dependencies.md` and the probe.
2. Add package adapters/wrappers only when a concrete app or probe needs named
   imports; keep each wrapper's supported names and tests minimal.
3. Revisit shipped built-in wrappers if several apps need the same package
   (for example oniguruma/textmate for the DOM/CSS compatibility track).
