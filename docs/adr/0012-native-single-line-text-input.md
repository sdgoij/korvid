# ADR 012 — Native single-line text input

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, ADR 004 (state model), ADR 010 (GPUI backends), `types/korvid.d.ts`

## Context

Text input was the largest missing primitive for real apps. GPUI 0.3 has no
ready-made input element; it exposes `EntityInputHandler`, `ElementInputHandler`
and `Window::handle_input` so a view can plug into platform text/IME services,
plus focus and key-event primitives. The JS side needs a simple controlled and
uncontrolled field that fits Korvid's element/event model.

## Decision

- **`input()` is a single-line element** with `value`/`defaultValue`,
  `placeholder`, `disabled`, `onInput` and `onSubmit`; it inherits the normal
  styling and interactive builder surface and is focusable by default.
- **Events carry `{ value, selection: { start, end } }`** with UTF-16
  selection offsets (the platform text protocol's unit). `onInput` fires after
  every user edit (typing, IME commit/composition, paste, cut, delete);
  `onSubmit` fires on Enter. Controlled fields pass `value` each render; the
  converter syncs the native text to it and clamps the selection.
- **One `Entity<TextInputState>` per window and element id** implements
  `EntityInputHandler` and is retained across JS re-renders (cleaned up when
  the element leaves the tree). The element shapes the single line with the
  inherited text style, paints selection and caret, clips and scrolls
  horizontally to keep the caret visible, and registers
  `ElementInputHandler` from `Window::handle_input` during paint.
- **Native text and key events are split**: printable text, IME composition
  and platform paste arrive through `EntityInputHandler`; editable keys
  (backspace/delete, arrows/home/end with shift selection, select-all,
  copy/cut/paste, Enter) are handled in Rust key listeners on the wrapping
  stateful `div`. Consumed keys stop propagation so the platform does not also
  insert their `key_char`. Click positions the caret from the shaped line.
- **The descriptor is a leaf** `{ type: "input", props, events }`; `value` and
  `defaultValue` are mutually exclusive; `input`/`submit` events are valid only
  on input elements.

## Consequences

- Apps get real IME, selection, clipboard and caret behaviour without a JS
  text engine; the same code works on every GPUI backend.
- A controlled input re-renders JS on every keystroke to update `value`; an
  uncontrolled input only reports events.
- Multi-line editing, undo/redo, word navigation, composition underlines,
  controlled selection and accessibility roles/values on the input element are
  follow-ups (accessibility is its own M3 item).
- Headless JS tests can simulate input by dispatching the `input` event; GPUI
  integration tests drive real keystrokes through the test window.

## Alternatives considered

| Alternative | Why not |
|---|---|
| Handle keys/characters entirely in JS | Loses platform IME composition, dead keys and clipboard integration; key events do not carry all typed text reliably |
| Build on an HTML-like contenteditable tree | GPUI has no DOM/text layout for it; a single shaped line is simpler and matches the single-line scope |
| Expose GPUI's raw `EntityInputHandler` to host crates only | Apps need text input without Rust; the element belongs in the bindings contract |
| Uncontrolled only | Controlled inputs are the common React-style pattern for validation/formatting; supporting both is small once sync exists |

## Amendment log

None.
