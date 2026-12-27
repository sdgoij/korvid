# ADR 002 — The entry module exports `main(app)` as its default

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, `types/korvid.d.ts`, ADR 003

## Context

The runner loads the project's entry module and must start the application
after GPUI has launched. The options were a default-exported function that
receives an `App` context, a named `main` export, or a module that calls a
`korvid.run(...)` function itself.

The design uses `App` as the application handle (`openWindow`, `quit`,
`windows`, `activeWindow`, `clipboard`), mirroring GPUI's `Application::run`
callback. A module calling `korvid.run(...)` would make the runner unable to
distinguish load-time side effects from the launch moment and would give up the
host's control of the event loop setup.

## Decision

The entry module must have a **default export** of the shape
`export default function main(app)`.

- The runner evaluates the entry module, then calls the default export with a
  single `App` context once inside GPUI's launch callback.
- The function may be synchronous or `async`; its return value is `void` or a
  `Promise<void>`. A rejected promise is reported through `console.error`.
- If the default export is missing or is not a function, the runner reports an
  entry error naming the entry module and does not open any window.
- The type in the contract is `AppMain = (app: App) => void | Promise<void>`.
- Only the default export is recognized. A named `main` export is not a
  fallback; a project that wants a named helper may still export it, but the
  runner ignores it.

```js
// src/main.js
export default async function main(app) {
  await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
}
```

## Consequences

- One obvious launch point per app, with no ambiguity between module side
  effects and application startup.
- The host owns `Application` creation, snapshot loading, host registration and
  job-pump setup before calling `main`.
- The app can open as many windows as it wants from `main` or later callbacks.
- Error reporting is deterministic: a bad entry export is reported before any
  window is created.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Named `export function main(app)` | A second accepted shape adds no value and causes errors when both exports exist; default is the single contract |
| A top-level call to `korvid.run(app => …)` | Blurs module evaluation with launch and prevents the runner from preparing the host first |
| Auto-mount a default component export | Restricts the app to one window and hides `App`; windows are an explicit app concern |
| `export const app = ...` | A value cannot represent the launch-time context and async setup cleanly |

## Amendment log

None.
