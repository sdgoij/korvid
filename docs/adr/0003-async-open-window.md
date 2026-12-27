# ADR 003 — `openWindow` mirrors GPUI's async `open_window`

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, `types/korvid.d.ts`, ADR 002

## Context

GPUI 0.3's `App::open_window` returns a `Task<Result<WindowHandle<V>>>`; the
window is created asynchronously through GPUI's task machinery. The JS API
could hide that behind a synchronous handle with queued operations, or mirror
the underlying operation as a Promise.

## Decision

`app.openWindow(options, component)` returns `Promise<Window>`.

- It starts GPUI's `open_window` and bridges its completion to a Slag promise
  using `Context::promise_capability` and `promise_settle`.
- The promise resolves with the `Window` handle after GPUI has created the
  window and the root component exists. It rejects with an `Error` when GPUI
  refuses the window (for example, the app is quitting or platform creation
  fails).
- Callers may ignore the promise when they do not need the handle; unhandled
  rejections are reported through `console.error` by the host callback path.
- `Window` methods (`setTitle`, `close`, `refresh`, `activate`, `focus` and the
  read-only properties) require a resolved window and operate through GPUI's
  window handle on the UI thread.
- The root component's first render happens after the window exists, so it can
  use `useWindow()`.
- No synchronous handle with queued operations is provided.

```js
// Usually at startup:
const win = await app.openWindow({ title: "Counter" }, Counter);
win.setTitle("Counter (ready)");

// Or without awaiting when the handle is not needed:
app.openWindow({ title: "About" }, About);
```

## Consequences

- The JS API matches GPUI 0.3's real ordering instead of inventing a second
  lifecycle.
- Multi-window apps are naturally asynchronous; `main` may be `async` (ADR 002)
  or open windows later from handlers/timers.
- Error handling is normal JS promise rejection.
- A synchronous-looking API is not available; code that needs the handle must
  `await` it or use `.then`.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Return a synchronous `Window` that queues calls | Fakes ordering, hides creation failures, and needs a second pending-operation state machine |
| Return `Window \| null` and add an `onReady` event | Less idiomatic than a Promise and awkward in async handlers |
| Block until GPUI creates the window | Not possible on the UI thread without blocking the event loop |
| Expose the raw GPUI `Task` | Leaks a GPUI/Rust concept into JS and cannot be awaited with `await` |

## Amendment log

None.
