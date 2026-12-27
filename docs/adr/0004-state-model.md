# ADR 004 — Component-local hooks and an auto-tracked shared Entity

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, `types/korvid.d.ts`

## Context

GPUI's model is explicit state: a Rust value implements `Render`, mutates its
fields and calls `cx.notify()` to redraw. JavaScript has no typed structs or
`Context<Self>`; it needs a state model that is ergonomic for components and
still supports shared state across windows without globals.

The alternatives were React-style hooks only, GPUI-style explicit entity
objects only, or a global mutable store with manual notify.

## Decision

Two layers, with distinct responsibilities:

1. **Component-local state** uses hooks (`useState`, `useReducer`, `useRef`,
   `useMemo`, `useCallback`, `useEffect`, `createContext`/`useContext`).
   Slots belong to the component instance identified by its tree path, with
   `key` (on `h()` props or `.key()` on elements) resolving sibling identity
   across reorders. State is pruned when a component path disappears from the
   tree. Hooks may only be called synchronously during a component render;
   calling one elsewhere is an error. Effects run after the frame commits;
   cleanups run before the next effect when deps change and on unmount.
2. **Shared state** uses `createEntity(initial)` returning an `Entity<T>` with
   `get`, `set`, `update` and `subscribe`. Reading `entity.get()` during a
   component's render records a dependency on that component. `set`/`update`
   mark dependents dirty and schedule a re-render of every window that rendered
   them; reading outside a render is an untracked snapshot. `subscribe` is the
   explicit low-level listener for imperative code.

A state update calls GPUI's `Entity<JsView>::update(cx, |_, cx| cx.notify())`
for the affected windows. Updates within one JS turn are coalesced into a
single notify per window. Updates arriving from timers/promises use the same
path after the job pump has run.

Element identity for GPUI's retained state (hover, focus, scroll, animation)
is the tree path plus `key`, overridden by an explicit `.id(...)`. Duplicate
explicit ids in the same parent subtree are a render error.

## Consequences

- Simple widgets need no external state object; shared state is passed by prop
  or closure like a GPUI `Entity`.
- Dependency tracking is a property of component renders, so there is no
  manual subscription bookkeeping in the common case.
- `useState` setters, `entity.set` and `entity.update` always schedule through
  the window's root entity; no view is notified twice in one tick.
- Components must follow the rules of hooks (same order, only during render).
  The prelude enforces this with a clear error rather than silent corruption.
- Shared state has JS identity, not GPUI `Entity<T>` identity; Rust host
  functions that need to observe a JS entity go through the host bridge.

## Alternatives considered

| Alternative | Why not |
|---|---|
| GPUI-style explicit `Entity` only | Every counter and local toggle needs a separate object and prop plumbing; poor JS ergonomics |
| Global store (Redux-like) | Encourages one global mutable graph; manual subscriptions and action boilerplate |
| Signals/Proxy-based fine-grained reactivity | Tempting, but needs change tracking through all JS objects and is harder to make deterministic with GPUI's frame-based render |
| React-like hooks only, no shared entity | Shared state would be a module-level singleton; hard to pass to multiple windows and test in isolation |
| Explicit subscriptions for all entities (`useEntity`) | Requires every component to remember subscriptions; auto-tracking on `get()` matches the read-during-render model already needed for hooks |

## Amendment log

None.
