# ADR 013 — Accessibility properties on interactive elements

- Status: Accepted
- Date: 2026-12-27
- Related: `docs/bindings.md`, ADR 012 (native input), `types/korvid.d.ts`

## Context

GPUI 0.3 exposes AccessKit through `StatefulInteractiveElement`: `role()`,
`accessibility_id()`, the `aria_*` setters and `on_a11y_action()`. An element
appears in the accessibility tree only when it has both an element id and a
role; GPUI filters `GenericContainer` out. Korvid elements already receive a
stable id (explicit or tree-path derived), so the missing piece is a JS way to
set the role and ARIA state.

## Decision

- **Interactive elements (`div`, `img`, `input`, `uniformList`) gain
  accessibility builder methods**: `role(role)`, `accessibilityId(id)`,
  `ariaLabel`, `ariaDescription`, `ariaKeyshortcuts`, `ariaActiveDescendant`,
  `ariaSelected`, `ariaExpanded`, `ariaToggled`, `ariaValue`,
  `ariaPlaceholder`, `ariaNumericValue`, `ariaNumericValueStep`,
  `ariaMinNumericValue`, `ariaMaxNumericValue`, `ariaOrientation`,
  `ariaLevel`, `ariaPositionInSet`, `ariaSizeOfSet`, `ariaRowIndex`,
  `ariaColumnIndex`, `ariaRowCount` and `ariaColumnCount`. Each mirrors the
  GPUI method of the same name.
- **The prelude records the properties in `descriptor.accessibility`** as a
  camelCase object (present only when at least one property is set). Builders
  validate primitive types; the converter validates role names, orientation,
  toggled values and count fields and reports errors with the element path and
  `accessibility.<property>`.
- **Roles are ARIA role names** drawn from a documented union (`Role` in the
  d.ts) mapped to AccessKit roles in one table. `generic` is not accepted: GPUI
  discards generic containers from the tree. `textbox` maps to `TextInput`,
  `img` to `Image`, `separator` to `Splitter`, `progressbar` to
  `ProgressIndicator`, and so on.
- **`input()` defaults to the `textbox` role** and reports its live text as
  `ariaValue` and its placeholder as `ariaPlaceholder`, unless the app sets
  those properties explicitly. The converter reads the default value from the
  retained `TextInputState` so it follows edits.
- **No accessibility actions in v1**: `on_a11y_action` is not exposed yet;
  screen-reader activation goes through the same pointer/click handlers.

## Consequences

- Apps can build labelled buttons, lists, tabs, sliders and form fields that
  screen readers see, without leaving JS.
- The `Role` union must stay in lockstep with `ROLE_TABLE` in `convert.rs`;
  unknown names are render errors, not silent drops.
- `text`, `svg` and `canvas` stay outside the builder surface; GPUI's own text
  accessibility covers text nodes.
- Accessibility actions and live regions are follow-ups.

## Alternatives considered

| Alternative | Why not |
|---|---|
| One `a11y({...})` object method | Chaining mirrors every other style builder and GPUI's own API; no second object shape to validate and document |
| Expose AccessKit roles as numbers or debug names | Apps should write standard ARIA names; the table keeps the mapping in one place |
| Set a default role on every focusable element | Guessing button vs link vs textbox misleads screen readers; only `input` has an unambiguous default |
| Expose `on_a11y_action` now | Needs an action-name surface and `ActionData` mapping; click and focus handlers cover the common flows |

## Amendment log

- 2026-12-29: `onA11yAction(action, handler)` is implemented, superseding the
  "No accessibility actions in v1" bullet and its alternatives row. The
  `A11yAction` string union lists the 22 supported action names mapped to
  `accesskit::Action` in `convert.rs`'s `A11Y_ACTION_TABLE`; handlers receive
  `{ action, data }` where `data` mirrors `accesskit::ActionData` in camelCase
  (`customAction`, `value`, `numericValue`, `scrollUnit`, `scrollHint`,
  `scrollToPoint`, `setScrollOffset`, `setTextSelection`) or is `null`.
  Handlers are registered per action on the element's accessibility node, so
  the element still needs a `role(...)` to appear in the accessibility tree; a
  schema test keeps the union and table in lockstep.
