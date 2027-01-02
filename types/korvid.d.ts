/**
 * Korvid — GPUI bindings for the Slag JavaScript engine.
 *
 * API version: 0.1 (major.minor, carried in the snapshot footer; ADR 007).
 *
 * This file is the contract for the built-in `"korvid"` ES module that the
 * host installs into every Slag realm in a Korvid app, the `"korvid/react"`
 * adapter, the `"korvid/kit"` theme module, the opt-in `"korvid/dom"` DOM/CSS
 * compatibility layer (ADR 030) and the `"korvid/test"` module used
 * by `korvid test` (declared at the end of this file). It is
 * generated from the Rust contract schema in `crates/contract/src/korvid.rs`
 * (run `just types-fix`). The bindings' test suite compiles a fixture against
 * this file and asserts the runtime module exports the same names.
 *
 * Entry contract
 * --------------
 * The runner loads the app's entry module and calls its default export once
 * GPUI's application has launched:
 *
 * ```js
 * import { div, rgb, useState } from "korvid";
 *
 * function Counter() {
 *   const [count, setCount] = useState(0);
 *   return div()
 *     .flex().flexCol().gap(8).p(16)
 *     .child(`Count: ${count}`)
 *     .child(
 *       div()
 *         .id("increment")
 *         .bg(rgb(0x4f46e5))
 *         .rounded(6)
 *         .px(12).py(6)
 *         .cursorPointer()
 *         .child("Increment")
 *         .onClick(() => setCount((n) => n + 1))
 *     );
 * }
 *
 * export default async function main(app) {
 *   await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
 * }
 * ```
 *
 * To get TypeScript checking for a Korvid project, point `tsconfig.json` at
 * this file (or copy it into the project with `korvid init`).
 */

declare module "korvid" {
  /**
   * A length in logical pixels. Raw numbers in length positions are pixels, so
   * `px(8)` and `8` are interchangeable; the helper exists to document intent
   * and to keep the unit explicit in mixed expressions.
   */
  export type Pixels = number;

  /**
   * Identity helper that tags a number as pixels.
   */
  export function px(value: number): Pixels;

  /**
   * A length in `rem` units.
   */
  export interface Rems {
    readonly unit: "rem";
    readonly value: number;
  }

  /**
   * `1rem` in GPUI's text system is the root font size (16px by default).
   */
  export function rem(value: number): Rems;

  /**
   * A fraction of the parent size in the range 0..1.
   */
  export interface RelativeLength {
    readonly unit: "relative";
    readonly value: number;
  }

  export function relative(fraction: number): RelativeLength;

  /**
   * A percentage of the parent size in the range 0..100.
   */
  export function percent(value: number): RelativeLength;

  /**
   * The `auto` keyword for width, height, margin and inset lengths.
   */
  export interface AutoLength {
    readonly unit: "auto";
  }

  export const auto: AutoLength;

  /**
   * Any length accepted by sizing, margins, insets and flex basis.
   */
  export type Length = Pixels | Rems | RelativeLength | AutoLength;

  /**
   * A length that cannot be `auto` (padding, gap, line height).
   */
  export type DefiniteLength = Pixels | Rems | RelativeLength;

  export interface Point {
    x: number;
    y: number;
  }

  export interface Size {
    width: number;
    height: number;
  }

  export interface Bounds {
    origin: Point;
    size: Size;
  }

  /**
   * Values are in logical pixels.
   */
  export function point(x: number, y: number): Point;

  export function size(width: number, height: number): Size;

  export function bounds(
    x: number,
    y: number,
    width: number,
    height: number,
  ): Bounds;

  /**
   * A straight RGBA colour with components in the range 0..1.
   */
  export interface Rgba {
    readonly r: number;
    readonly g: number;
    readonly b: number;
    readonly a: number;
  }

  /**
   * An HSLA colour with components in the range 0..1.
   */
  export interface Hsla {
    readonly h: number;
    readonly s: number;
    readonly l: number;
    readonly a: number;

    /**
     * Return a copy with the alpha channel replaced.
     */
    withAlpha(alpha: number): Hsla;

    /**
     * Return a copy whose alpha is multiplied by `factor`.
     */
    withOpacity(factor: number): Hsla;
  }

  export type Color = Hsla | Rgba;

  /**
   * Build a colour from a 0xRRGGBB hex literal.
   */
  export function rgb(hex: number): Rgba;

  /**
   * Build a colour from a 0xRRGGBBAA hex literal (alpha last).
   */
  export function rgba(hex: number): Rgba;

  export function hsla(
    h: number,
    s: number,
    l: number,
    a: number,
  ): Hsla;

  export function black(): Hsla;

  export function white(): Hsla;

  export function red(): Hsla;

  export function green(): Hsla;

  export function blue(): Hsla;

  export function yellow(): Hsla;

  export function transparentBlack(): Hsla;

  export function transparentWhite(): Hsla;

  export interface BoxShadow {
    color: Color;
    offsetX?: Pixels;
    offsetY?: Pixels;
    blurRadius?: Pixels;
    spreadRadius?: Pixels;
    inset?: boolean;
  }

  export type FontWeight = 100 | 200 | 300 | 400 | 500 | 600 | 700 | 800 | 900;

  export type TextAlign = "left" | "center" | "right";

  export type CursorStyle =
    | "default"
    | "pointer"
    | "text"
    | "move"
    | "grab"
    | "grabbing"
    | "not-allowed"
    | "crosshair"
    | "col-resize"
    | "row-resize";

  /**
   * The static styling surface shared by every element. Methods mutate the
   * style of the element they are called on and return `this` for chaining,
   * following GPUI's tailwind-like naming (snake_case becomes camelCase).
   *
   * A `StyleRefinement` callback (used by `hover`, `active`, `focus`,
   * `focusVisible` and `groupHover`) receives the same surface: mutating the
   * object passed to the callback adds a refinement for that state.
   */
  export interface Style {
    flex(): this;
    block(): this;
    hidden(): this;
    flexRow(): this;
    flexCol(): this;
    flexRowReverse(): this;
    flexColReverse(): this;
    flexWrap(): this;
    flexWrapReverse(): this;
    flexNoWrap(): this;
    justifyStart(): this;
    justifyEnd(): this;
    justifyCenter(): this;
    justifyBetween(): this;
    justifyAround(): this;
    justifyEvenly(): this;
    itemsStart(): this;
    itemsEnd(): this;
    itemsCenter(): this;
    itemsStretch(): this;
    itemsBaseline(): this;
    selfStart(): this;
    selfEnd(): this;
    selfCenter(): this;
    selfStretch(): this;
    selfBaseline(): this;
    contentStart(): this;
    contentCenter(): this;
    contentEnd(): this;
    contentBetween(): this;
    contentAround(): this;
    contentEvenly(): this;
    contentStretch(): this;
    contentNormal(): this;
    flex1(): this;
    flexAuto(): this;
    flexInitial(): this;
    flexNone(): this;
    flexGrow(grow: number): this;
    flexShrink(shrink: number): this;
    flexBasis(basis: Length): this;
    gap(gap: DefiniteLength): this;
    gapX(gap: DefiniteLength): this;
    gapY(gap: DefiniteLength): this;
    aspectRatio(ratio: number): this;
    aspectSquare(): this;
    w(width: Length): this;
    h(height: Length): this;

    /**
     * One argument sets both dimensions; two set width and height.
     */
    size(square: Length): this;
    size(width: Length, height: Length): this;
    minW(width: Length): this;
    maxW(width: Length): this;
    minH(height: Length): this;
    maxH(height: Length): this;
    minSize(square: Length): this;
    minSize(width: Length, height: Length): this;
    maxSize(square: Length): this;
    maxSize(width: Length, height: Length): this;
    p(padding: DefiniteLength): this;
    px(x: DefiniteLength): this;
    py(y: DefiniteLength): this;
    pt(top: DefiniteLength): this;
    pr(right: DefiniteLength): this;
    pb(bottom: DefiniteLength): this;
    pl(left: DefiniteLength): this;
    m(margin: Length): this;
    mx(x: Length): this;
    my(y: Length): this;
    mt(top: Length): this;
    mr(right: Length): this;
    mb(bottom: Length): this;
    ml(left: Length): this;
    relative(): this;
    absolute(): this;
    inset(inset: Length): this;
    top(top: Length): this;
    right(right: Length): this;
    bottom(bottom: Length): this;
    left(left: Length): this;
    overflowHidden(): this;
    overflowXHidden(): this;
    overflowYHidden(): this;

    /**
     * Make the element scroll vertically / horizontally.
     */
    overflowYScroll(): this;
    overflowXScroll(): this;
    visible(): this;
    invisible(): this;
    opacity(opacity: number): this;
    bg(color: Color): this;
    border(width: Pixels): this;
    borderT(width: Pixels): this;
    borderR(width: Pixels): this;
    borderB(width: Pixels): this;
    borderL(width: Pixels): this;
    borderColor(color: Color): this;
    borderDashed(): this;
    rounded(radius: Pixels): this;
    roundedTop(radius: Pixels): this;
    roundedRight(radius: Pixels): this;
    roundedBottom(radius: Pixels): this;
    roundedLeft(radius: Pixels): this;
    roundedTopLeft(radius: Pixels): this;
    roundedTopRight(radius: Pixels): this;
    roundedBottomLeft(radius: Pixels): this;
    roundedBottomRight(radius: Pixels): this;
    roundedNone(): this;
    roundedSm(): this;
    roundedMd(): this;
    roundedLg(): this;
    roundedXl(): this;
    roundedFull(): this;
    shadow(shadow: BoxShadow | readonly BoxShadow[]): this;
    shadowNone(): this;
    shadowSm(): this;
    shadowMd(): this;
    shadowLg(): this;
    shadowXl(): this;
    textColor(color: Color): this;
    textBg(color: Color): this;
    textSize(size: Pixels): this;
    textXs(): this;
    textSm(): this;
    textBase(): this;
    textLg(): this;
    textXl(): this;
    text2xl(): this;
    text3xl(): this;
    fontWeight(weight: FontWeight): this;
    bold(): this;
    semibold(): this;
    medium(): this;
    normal(): this;
    italic(): this;
    notItalic(): this;
    fontFamily(family: string): this;
    lineHeight(height: DefiniteLength): this;
    textAlign(align: TextAlign): this;
    textLeft(): this;
    textCenter(): this;
    textRight(): this;
    truncate(): this;
    truncateStart(): this;
    truncateMiddle(): this;
    lineClamp(lines: number): this;
    whitespaceNormal(): this;
    whitespaceNowrap(): this;
    underline(): this;
    lineThrough(): this;
    textDecorationNone(): this;
    cursor(style: CursorStyle): this;
    cursorDefault(): this;
    cursorPointer(): this;
    cursorText(): this;
    cursorMove(): this;
    cursorGrab(): this;
    cursorGrabbing(): this;
    cursorNotAllowed(): this;
    cursorCrosshair(): this;

    /**
     * Prevent mouse events from reaching elements painted below this one.
     */
    occlude(): this;
    blockMouseExceptScroll(): this;
  }

  /**
   * A callback that refines an element's style for an interaction state.
   * Mutate the `style` argument and/or return it.
   *
   * ```js
   * button.hover((s) => s.bg(rgb(0x374151)))
   * ```
   */
  export type StyleRefinement = (style: Style) => void | Style;

  export type Key = string | number;

  /**
   * ARIA role names accepted by `role()` (ADR 013). Each maps to the matching
   * AccessKit role. `generic` is not listed: GPUI filters generic containers
   * out of the accessibility tree.
   */
  export type Role =
    | "abbr"
    | "alert"
    | "alertdialog"
    | "application"
    | "article"
    | "banner"
    | "blockquote"
    | "button"
    | "caption"
    | "cell"
    | "checkbox"
    | "code"
    | "columnheader"
    | "combobox"
    | "complementary"
    | "contentinfo"
    | "definition"
    | "dialog"
    | "document"
    | "emphasis"
    | "feed"
    | "figure"
    | "footer"
    | "form"
    | "grid"
    | "gridcell"
    | "group"
    | "heading"
    | "img"
    | "link"
    | "list"
    | "listbox"
    | "listitem"
    | "log"
    | "main"
    | "mark"
    | "marquee"
    | "math"
    | "menu"
    | "menubar"
    | "menuitem"
    | "menuitemcheckbox"
    | "menuitemradio"
    | "meter"
    | "navigation"
    | "note"
    | "option"
    | "paragraph"
    | "progressbar"
    | "radio"
    | "radiogroup"
    | "region"
    | "row"
    | "rowgroup"
    | "rowheader"
    | "scrollbar"
    | "search"
    | "searchbox"
    | "section"
    | "sectionfooter"
    | "sectionheader"
    | "separator"
    | "slider"
    | "spinbutton"
    | "status"
    | "strong"
    | "suggestion"
    | "svg"
    | "switch"
    | "tab"
    | "table"
    | "tablist"
    | "tabpanel"
    | "term"
    | "textbox"
    | "time"
    | "timer"
    | "titlebar"
    | "toolbar"
    | "tooltip"
    | "tree"
    | "treegrid"
    | "treeitem"
    | "video"
    | "window";

  export type Orientation = "horizontal" | "vertical";

  /**
   * An accessibility action a screen reader can request.
   */
  export type A11yAction =
    | "click"
    | "focus"
    | "blur"
    | "collapse"
    | "expand"
    | "customAction"
    | "decrement"
    | "increment"
    | "hideTooltip"
    | "showTooltip"
    | "replaceSelectedText"
    | "scrollDown"
    | "scrollLeft"
    | "scrollRight"
    | "scrollUp"
    | "scrollIntoView"
    | "scrollToPoint"
    | "setScrollOffset"
    | "setTextSelection"
    | "setSequentialFocusNavigationStartingPoint"
    | "setValue"
    | "showContextMenu";

  /**
   * The accessibility properties recorded on a descriptor element. The prelude
   * emits this object as `descriptor.accessibility`; the converter applies
   * each field to the GPUI element.
   */
  export interface AccessibilityProps {
    role?: Role;
    accessibilityId?: string;
    label?: string;
    description?: string;
    keyshortcuts?: string;
    activeDescendant?: boolean;
    selected?: boolean;
    expanded?: boolean;
    toggled?: boolean | "mixed";
    value?: string;
    placeholder?: string;
    numericValue?: number;
    numericValueStep?: number;
    minNumericValue?: number;
    maxNumericValue?: number;
    orientation?: Orientation;
    level?: number;
    positionInSet?: number;
    sizeOfSet?: number;
    rowIndex?: number;
    columnIndex?: number;
    rowCount?: number;
    columnCount?: number;
  }

  /**
   * Content a component or element can contain. Booleans, null and undefined
   * are skipped, numbers become text, and arrays are flattened recursively.
   */
  export type Child = Element | string | number | boolean | null | undefined | Child[];

  /**
   * The base of every element: styling, identity and keying.
   */
  export interface Element extends Style {
    /**
     * Explicit element identity. GPUI state (hover, focus, scroll position,
     * animation) is keyed by this id within the parent subtree. When omitted
     * the binding derives a stable id from the element's tree path and key.
     */
    id(id: string): this;

    /**
     * Identity across sibling reorders. Defaults to the child index; set it
     * on list rows so state follows the item rather than the position.
     */
    key(key: Key): this;
  }

  /**
   * An element that can be focused and receive pointer, scroll and key events.
   */
  export interface InteractiveElement extends Element {
    /**
     * Make the element focusable (and tab-reachable). Returns a GPUI focus
     * handle for the element; `window.focus(id)` focuses it by its element id.
     */
    focusable(tabIndex?: number): this;

    /**
     * Expose this element in the accessibility tree with an ARIA role. The
     * element also gets an accessibility node id from its element id, so
     * `window.focus()` targets the same node assistive technology sees.
     */
    role(role: Role): this;

    /**
     * Stable author-provided identifier exposed to accessibility clients (UIA
     * `AutomationId`, macOS `AXIdentifier`, AT-SPI `AccessibleId`).
     */
    accessibilityId(id: string): this;

    /**
     * Accessible name announced for this element.
     */
    ariaLabel(label: string): this;

    /**
     * Supplementary description announced after name, role and value.
     */
    ariaDescription(description: string): this;

    /**
     * Keyboard shortcut(s) that activate this element, e.g. `"Ctrl+S"`.
     * Declarative only: it tells assistive technology the shortcut; it does
     * not bind a keymap.
     */
    ariaKeyshortcuts(keyshortcuts: string): this;

    /**
     * Report this element as the active descendant of a focused composite
     * widget (for example the selected option in a focused listbox). Ignored
     * unless an ancestor currently holds focus.
     */
    ariaActiveDescendant(): this;

    /**
     * Selection state for options, tabs and rows.
     */
    ariaSelected(selected: boolean): this;

    /**
     * Expanded state for disclosures, comboboxes and tree items.
     */
    ariaExpanded(expanded: boolean): this;

    /**
     * Toggle state; `"mixed"` is the indeterminate tri-state.
     */
    ariaToggled(toggled: boolean | "mixed"): this;

    /**
     * String value, for example the text content of a text field.
     */
    ariaValue(value: string): this;

    /**
     * Placeholder text announced for an empty field.
     */
    ariaPlaceholder(placeholder: string): this;

    /**
     * Numeric value for sliders, spin buttons, meters and progress bars.
     */
    ariaNumericValue(value: number): this;

    /**
     * Step by which the numeric value changes.
     */
    ariaNumericValueStep(step: number): this;
    ariaMinNumericValue(value: number): this;
    ariaMaxNumericValue(value: number): this;
    ariaOrientation(orientation: Orientation): this;

    /**
     * Heading level.
     */
    ariaLevel(level: number): this;
    ariaPositionInSet(position: number): this;
    ariaSizeOfSet(size: number): this;
    ariaRowIndex(index: number): this;
    ariaColumnIndex(index: number): this;
    ariaRowCount(count: number): this;
    ariaColumnCount(count: number): this;
    hover(style: StyleRefinement): this;
    active(style: StyleRefinement): this;
    focus(style: StyleRefinement): this;
    focusVisible(style: StyleRefinement): this;

    /**
     * Name this element as a hover group for descendants' `groupHover`.
     */
    group(name: string): this;
    groupHover(name: string, style: StyleRefinement): this;
    onClick(handler: (event: ClickEvent, ctx: EventContext) => void): this;
    onAuxClick(handler: (event: ClickEvent, ctx: EventContext) => void): this;
    onMouseDown(handler: (event: MouseButtonEvent, ctx: EventContext) => void): this;
    onMouseUp(handler: (event: MouseButtonEvent, ctx: EventContext) => void): this;
    onMouseMove(handler: (event: MouseMoveEvent, ctx: EventContext) => void): this;
    onMouseExit(handler: (ctx: EventContext) => void): this;
    onHover(handler: (hovered: boolean, ctx: EventContext) => void): this;
    onScroll(handler: (event: ScrollEvent, ctx: EventContext) => void): this;

    /**
     * Key events require focus: bind them on a focusable element (an ancestor
     * with `focusable()` counts, since key events bubble through the focused
     * subtree).
     */
    onKeyDown(handler: (event: KeyDownEvent, ctx: EventContext) => void): this;
    onKeyUp(handler: (event: KeyUpEvent, ctx: EventContext) => void): this;
    onFocus(handler: (ctx: EventContext) => void): this;
    onBlur(handler: (ctx: EventContext) => void): this;

    /**
     * Register a handler for an accessibility action requested by a screen reader.
     * Call it multiple times to handle several actions. The element needs an accessibility
     * `role(...)` to appear in the accessibility tree.
     */
    onA11yAction(
      action: A11yAction,
      handler: (event: A11yActionEvent, ctx: EventContext) => void,
    ): this;
  }

  /**
   * A container element: the layout and styling primitive (`div()`, `hFlex()`, `vFlex()`).
   */
  export interface Div extends InteractiveElement {
    /**
     * Append one or more children. Returns `this` for chaining.
     */
    child(...children: Child[]): this;

    /**
     * Append an array of children (same flattening rules as `child`).
     */
    children(children: readonly Child[]): this;
  }

  /**
   * A styled text element. Text placed as a child of another element inherits that element's text styles.
   */
  export interface Text extends Element {}

  /**
   * Selection and caret offsets in UTF-16 code units, matching the platform text protocol.
   */
  export interface InputSelection {
    /**
     * Start of the selection (always `<= end`).
     */
    start: number;

    /**
     * End of the selection; equal to `start` for a collapsed caret.
     */
    end: number;
  }

  /**
   * Payload handed to `onInput` and `onSubmit`.
   */
  export interface InputEvent {
    /**
     * The field's current value.
     */
    value: string;

    /**
     * The selection right after the change.
     */
    selection: InputSelection;
  }

  /**
   * A single-line text input. Text editing (typing, IME composition, selection,
   * clipboard) is handled natively by GPUI while the value lives in JS:
   *
   * ```js
   * function Name() {
   *   const [name, setName] = useState("");
   *   return input()
   *     .id("name")
   *     .placeholder("Your name")
   *     .value(name)                         // controlled
   *     .onInput((event) => setName(event.value));
   * }
   * ```
   *
   * Without `.value()`, the input is uncontrolled: `.defaultValue()` sets the
   * initial text and the native field keeps its own text after that. Inputs are
   * focusable by default; `window.focus(id)` and the inherited focus/key/click
   * events work as on any interactive element.
   */
  export interface Input extends InteractiveElement {
    /**
     * Controlled value: every render sets the field's text to this string.
     */
    value(value: string): this;

    /**
     * Initial text for an uncontrolled input (mutually exclusive with `value`).
     */
    defaultValue(value: string): this;
    placeholder(text: string): this;
    disabled(disabled?: boolean): this;

    /**
     * Called after user edits: typing, IME commits, paste, cut and delete.
     */
    onInput(handler: (event: InputEvent, ctx: EventContext) => void): this;

    /**
     * Called when Enter is pressed; receives the current value.
     */
    onSubmit(handler: (event: InputEvent, ctx: EventContext) => void): this;
  }

  /**
   * A single-line native text input (see `Input`).
   */
  export function input(): Input;

  /**
   * The gpui-kit component a `kit()` element names.
   */
  export type KitComponent =
    | "Button"
    | "Label"
    | "Icon"
    | "Checkbox"
    | "Switch"
    | "Input"
    | "Textarea"
    | "Select"
    | "Combobox"
    | "Tooltip"
    | "Popover"
    | "Dialog"
    | "Notification"
    | "Markdown"
    | "Resizable"
    | "Grid"
    | "Chart"
    | "Table"
    | "Tree"
    | "CodeEditor"
    | "Dock";

  /**
   * Visual variant of a kit `Button`.
   */
  export type KitButtonVariant =
    | "default"
    | "primary"
    | "secondary"
    | "danger"
    | "warning"
    | "success"
    | "info"
    | "ghost"
    | "link"
    | "text";

  /**
   * Size token shared by kit components.
   */
  export type KitSize = "xs" | "sm" | "md" | "lg";

  /**
   * Anchor corner for a Popover or Notification placement.
   */
  export type KitAnchor =
    | "topLeft"
    | "topCenter"
    | "topRight"
    | "bottomLeft"
    | "bottomCenter"
    | "bottomRight"
    | "leftCenter"
    | "rightCenter";

  /**
   * Visual kind of a Notification toast.
   */
  export type KitNotificationKind = "info" | "success" | "warning" | "error";

  /**
   * Chart kind of a kit `Chart`.
   */
  export type KitChartKind =
    | "bar"
    | "line"
    | "area"
    | "pie"
    | "scatter"
    | "radar"
    | "radialBar"
    | "candlestick";

  /**
   * Horizontal alignment of a kit `Table` column.
   */
  export type KitTableAlign = "left" | "center" | "right";

  /**
   * Axis of a Resizable panel group.
   */
  export type KitOrientation = "horizontal" | "vertical";

  /**
   * Payload handed to `Kit.onResize` and the kit `onResize` prop.
   */
  export interface KitResizeEvent {
    /**
     * Current panel sizes in pixels.
     */
    sizes: readonly number[];
  }

  /**
   * One area of a kit `Grid`, in zero-based grid cells.
   */
  export interface KitGridArea {
    /**
     * Stable item identity, paired with a child by order.
     */
    id: string;

    /**
     * Leading column, zero-based (default 0).
     */
    col?: number;

    /**
     * Top row, zero-based (default 0).
     */
    row?: number;

    /**
     * Columns covered (default 1).
     */
    colSpan?: number;

    /**
     * Rows covered (default 1).
     */
    rowSpan?: number;

    /**
     * Keep the item fixed (default false).
     */
    locked?: boolean;
  }

  /**
   * Payload handed to `Kit.onChange` and the kit `onChange` prop. Checkbox
   * and Switch send `{ checked }`; Select and Combobox send `{ value }` (a string or
   * `null` when cleared); Popover sends `{ open }`; Grid sends `{ areas }`.
   */
  export interface KitChangeEvent {
    /**
     * Checked value requested by a Checkbox or Switch.
     */
    checked?: boolean;

    /**
     * Selected value requested by a Select or Combobox; `null` clears it.
     */
    value?: string | null;

    /**
     * Open state reported by a Popover's `change` event.
     */
    open?: boolean;

    /**
     * Committed grid layout reported by a Grid's `change` event.
     */
    areas?: readonly KitGridArea[];
  }

  /**
   * One datum of a kit `Chart`; the required fields depend on `kind`.
   */
  export interface KitChartDatum {
    /**
     * Category label (bar, line, area, pie, radar, radialBar, candlestick).
     */
    label?: string;

    /**
     * Numeric value (bar, line, area, pie, radar, radialBar).
     */
    value?: number;

    /**
     * X coordinate (scatter).
     */
    x?: number;

    /**
     * Y coordinate (scatter).
     */
    y?: number;

    /**
     * Open price (candlestick).
     */
    open?: number;

    /**
     * High price (candlestick).
     */
    high?: number;

    /**
     * Low price (candlestick).
     */
    low?: number;

    /**
     * Close price (candlestick).
     */
    close?: number;
  }

  /**
   * One column of a kit `Table`.
   */
  export interface KitTableColumn {
    /**
     * Field to read from object rows; falls back to `label`.
     */
    key?: string;

    /**
     * Header text; falls back to `key`.
     */
    label?: string;

    /**
     * Fixed column width in pixels.
     */
    width?: number;

    /**
     * Cell and header alignment (default `left`).
     */
    align?: KitTableAlign;
  }

  /**
   * One cell of a kit `Table` row.
   */
  export type KitTableCell = string | number | boolean | null;

  /**
   * One row of a kit `Table`: cells by column order or an object keyed by column key.
   */
  export type KitTableRow = readonly KitTableCell[] | Readonly<Record<string, KitTableCell>>;

  /**
   * One node of a kit `Tree`.
   */
  export interface KitTreeItem {
    /**
     * Stable item identity, unique across the tree.
     */
    id: string;

    /**
     * Display text; defaults to `id`.
     */
    label?: string;

    /**
     * Nested child items.
     */
    children?: readonly KitTreeItem[];

    /**
     * Start expanded (default false).
     */
    expanded?: boolean;

    /**
     * Render the item non-selectable.
     */
    disabled?: boolean;

    /**
     * Show a folder even without children.
     */
    folder?: boolean;
  }

  /**
   * Payload handed to `Kit.onSelect` and the kit `onSelect` prop.
   */
  export interface KitTreeSelectEvent {
    /**
     * Selected item id, or `null` when nothing is selected.
     */
    readonly id: string | null;

    /**
     * All selected item ids, in display order.
     */
    readonly ids: readonly string[];
  }

  /**
   * Payload handed to `Kit.onToggle` and the kit `onToggle` prop.
   */
  export interface KitTreeToggleEvent {
    /**
     * The expanded or collapsed item id.
     */
    readonly id: string;

    /**
     * Whether the item is now expanded.
     */
    readonly expanded: boolean;
  }

  /**
   * One panel of a kit `Dock`; its body is the matching child descriptor.
   */
  export interface KitDockPanel {
    /**
     * Stable panel identity, unique across the dock.
     */
    id: string;

    /**
     * Tab and title text; defaults to `id`.
     */
    title?: string;

    /**
     * Allow the panel to be closed (default true).
     */
    closable?: boolean;

    /**
     * Show the panel in its group (default true).
     */
    visible?: boolean;
  }

  /**
   * One layout node of a kit `Dock`: a tab group or a split of child nodes.
   */
  export type KitDockNode = { readonly tabs: readonly string[]; readonly active?: number } | { readonly split: 'horizontal' | 'vertical'; readonly children: readonly KitDockNode[]; readonly sizes?: readonly (number | null)[] };

  /**
   * One side dock (left, right or bottom) of a kit `Dock`.
   */
  export interface KitDockRegion {
    /**
     * Layout inside the dock region.
     */
    layout: KitDockNode;

    /**
     * Dock size along its axis in pixels.
     */
    size?: number;

    /**
     * Whether the dock region is open (default true).
     */
    open?: boolean;

    /**
     * Allow the dock region to collapse.
     */
    collapsible?: boolean;
  }

  /**
   * Layout of a kit `Dock`; every panel listed in `panels` must appear exactly once.
   */
  export interface KitDockLayout {
    /**
     * Layout of the center region.
     */
    center?: KitDockNode;

    /**
     * Layout of the left dock.
     */
    left?: KitDockRegion;

    /**
     * Layout of the right dock.
     */
    right?: KitDockRegion;

    /**
     * Layout of the bottom dock.
     */
    bottom?: KitDockRegion;
  }

  /**
   * Payload handed to `Kit.onLayout` and the kit `onLayout` prop after a user rearranges, moves, closes or selects a dock panel.
   */
  export interface KitDockLayoutEvent {
    /**
     * Current dock layout in the same schema as the `layout` prop.
     */
    readonly layout: KitDockLayout;
  }

  /**
   * One selectable option of a kit `Select` or `Combobox`.
   */
  export interface KitSelectOption {
    /**
     * Value reported by `change` when this option is chosen.
     */
    value: string;

    /**
     * Display text; defaults to `value`.
     */
    label?: string;

    /**
     * Render the option non-interactive.
     */
    disabled?: boolean;
  }

  /**
   * Component props for `kit()`. Only the props the named component
   * understands are accepted; unknown component names and props are conversion
   * diagnostics. `options` values must be unique; a `Select` or `Combobox` sends
   * `{ value }` on `change` and is controlled by its `value` prop (omit it or pass
   * `null` for no selection). Overlay components (Tooltip, Popover, Dialog,
   * Notification) render a trigger button configured by `label`/`icon`/`variant`
   * etc. and open their overlay on click; only `Popover` accepts children, which
   * become its popup content. Composite components: `Chart` renders JSON `data`
   * (`kind` selects bar/line/area/pie/scatter/radar/radialBar/candlestick),
   * `Table` renders `columns` and `rows`, `Tree` renders nested `items` and is
   * controlled by `selected` or starts from `defaultSelected` (dispatching `select`
   * and `toggle`), `CodeEditor` is a multi-line code editor dispatching `input`
   * with the same `{ value, selection }` payload as `Input`, and `Dock` renders
   * `panels` with one child body per panel in `layout` (dispatching `layout` when
   * the user rearranges panels).
   */
  export interface KitProps {
    /**
     * Text label (Button, Checkbox, Switch) or trigger label (Tooltip, Popover, Dialog, Notification).
     */
    label?: string;

    /**
     * Label text (Label, required), tooltip text (Tooltip, required), dialog body (Dialog), popover content fallback (Popover), or Markdown source (Markdown, required).
     */
    text?: string;

    /**
     * Dialog or Notification title.
     */
    title?: string;

    /**
     * Notification body text (Notification, required).
     */
    message?: string;

    /**
     * Secondary muted text (Label).
     */
    secondary?: string;

    /**
     * Mask the label text (Label) or hide the typed value (Input).
     */
    masked?: boolean;

    /**
     * Controlled value (Input, Textarea, Select, Combobox; mutually exclusive with `defaultValue`).
     */
    value?: string | null;

    /**
     * Initial text for an uncontrolled field (Input, Textarea; mutually exclusive with `value`).
     */
    defaultValue?: string;

    /**
     * Placeholder text (Input, Textarea, Select, Combobox).
     */
    placeholder?: string;

    /**
     * Keep the field focusable and copyable but reject edits (Input, Textarea, CodeEditor).
     */
    readonly?: boolean;

    /**
     * Show a clear button while the control has a value (Input, Select, Combobox).
     */
    cleanable?: boolean;

    /**
     * Option list (Select, Combobox; required). Values must be unique.
     */
    options?: readonly KitSelectOption[];

    /**
     * Show a search field in the dropdown (Select, Combobox).
     */
    searchable?: boolean;

    /**
     * Let the text join window text selection (Label, or Markdown; Markdown defaults to `true`).
     */
    selectable?: boolean;

    /**
     * Let the Markdown view scroll its own overflow (Markdown; defaults to `false`).
     */
    scrollable?: boolean;

    /**
     * Bundled icon asset path, for example `icons/search.svg` (Icon).
     */
    path?: string;

    /**
     * Base64-encoded SVG bytes (Icon) or chart data (Chart; required, datum fields depend on `kind`).
     */
    data?: string | readonly KitChartDatum[];

    /**
     * Icon colour.
     */
    color?: Color;

    /**
     * Icon asset path (Button, or a trigger when `label` is omitted).
     */
    icon?: string;

    /**
     * Button visual variant.
     */
    variant?: KitButtonVariant;

    /**
     * Draw the outlined button style (Button).
     */
    outline?: boolean;

    /**
     * Disable the control (Button, Checkbox, Switch, Input, Textarea, Select, Combobox, CodeEditor).
     */
    disabled?: boolean;

    /**
     * Show a loading spinner and ignore clicks (Button).
     */
    loading?: boolean;

    /**
     * Reduce button padding (Button).
     */
    compact?: boolean;

    /**
     * Controlled checked value (Checkbox, Switch).
     */
    checked?: boolean;

    /**
     * Show the mixed state (Checkbox).
     */
    indeterminate?: boolean;

    /**
     * Control size token.
     */
    size?: KitSize;

    /**
     * Popup anchor corner (Popover; defaults to `topLeft`).
     */
    anchor?: KitAnchor;

    /**
     * Draw an arrow toward the trigger (Popover).
     */
    arrow?: boolean;

    /**
     * Show the Cancel button as well as OK (Dialog).
     */
    confirm?: boolean;

    /**
     * Confirm button label (Dialog).
     */
    okText?: string;

    /**
     * Cancel button label (Dialog).
     */
    cancelText?: string;

    /**
     * Toast kind (Notification; defaults to `info`) or chart kind (Chart; defaults to `bar`).
     */
    kind?: KitNotificationKind | KitChartKind;

    /**
     * Toast placement corner (Notification).
     */
    placement?: KitAnchor;

    /**
     * Dismiss the toast automatically (Notification; defaults to `true`).
     */
    autohide?: boolean;

    /**
     * Panel group axis (Resizable; defaults to `horizontal`).
     */
    orientation?: KitOrientation;

    /**
     * Initial panel sizes in pixels, one per child (Resizable).
     */
    sizes?: readonly number[];

    /**
     * Grid column count (Grid; defaults to 12) or table column list (Table; required).
     */
    columns?: number | readonly KitTableColumn[];

    /**
     * Allow dragging items (Grid; defaults to `true`).
     */
    draggable?: boolean;

    /**
     * Allow resizing items (Grid; defaults to `true`).
     */
    resizable?: boolean;

    /**
     * Grid row height in pixels (Grid; defaults to 40).
     */
    rowHeight?: number;

    /**
     * Grid areas, one per child in order (Grid; required).
     */
    areas?: readonly KitGridArea[];

    /**
     * Draw the category/X axis (Chart; defaults to `true`).
     */
    xAxis?: boolean;

    /**
     * Draw the value/Y axis (Chart; defaults to `false`).
     */
    yAxis?: boolean;

    /**
     * Draw chart grid lines (Chart; defaults to `true`).
     */
    grid?: boolean;

    /**
     * Enable chart hover tooltips (Chart; defaults to `true`).
     */
    interactive?: boolean;

    /**
     * Animate the chart in on first paint (Chart; defaults to `true`).
     */
    appear?: boolean;

    /**
     * Table rows: arrays of cells by column order or objects keyed by column key.
     */
    rows?: readonly KitTableRow[];

    /**
     * Table caption shown below the rows.
     */
    caption?: string;

    /**
     * Tree items (Tree; required). Item ids must be unique.
     */
    items?: readonly KitTreeItem[];

    /**
     * Controlled selected Tree item id; `null` clears the selection (mutually exclusive with `defaultSelected`).
     */
    selected?: string | null;

    /**
     * Initial selected Tree item id for an uncontrolled tree.
     */
    defaultSelected?: string;

    /**
     * Allow several Tree items to be selected (Tree; defaults to `false`).
     */
    multiple?: boolean;

    /**
     * Language name for syntax highlighting (CodeEditor, for example `rust`).
     */
    language?: string;

    /**
     * Show code editor line numbers (CodeEditor; defaults to `true`).
     */
    lineNumbers?: boolean;

    /**
     * Panel metadata (Dock; required). Each entry consumes one child as its body.
     */
    panels?: readonly KitDockPanel[];

    /**
     * Initial/controlled dock layout (Dock). Omit for a center tab group of every panel.
     */
    layout?: KitDockLayout;

    /**
     * Click handler prop, equivalent to `.onClick()`.
     */
    onClick?: (event: ClickEvent, ctx: EventContext) => void;

    /**
     * Change handler prop, equivalent to `.onChange()`. Checkbox and Switch receive `{ checked }`; Select and Combobox receive `{ value }`; Popover receives `{ open }`; Grid receives `{ areas }`.
     */
    onChange?: (event: KitChangeEvent, ctx: EventContext) => void;

    /**
     * Resize handler prop for Resizable, equivalent to `.onResize()`.
     */
    onResize?: (event: KitResizeEvent, ctx: EventContext) => void;

    /**
     * Selection handler prop for Tree, equivalent to `.onSelect()`.
     */
    onSelect?: (event: KitTreeSelectEvent, ctx: EventContext) => void;

    /**
     * Expand/collapse handler prop for Tree, equivalent to `.onToggle()`.
     */
    onToggle?: (event: KitTreeToggleEvent, ctx: EventContext) => void;

    /**
     * Layout handler prop for Dock, equivalent to `.onLayout()`.
     */
    onLayout?: (event: KitDockLayoutEvent, ctx: EventContext) => void;

    /**
     * Confirm handler prop for Dialog, equivalent to `.onConfirm()`.
     */
    onConfirm?: (event: EventContext) => void;

    /**
     * Cancel handler prop for Dialog, equivalent to `.onCancel()`.
     */
    onCancel?: (event: EventContext) => void;

    /**
     * Close handler prop for Dialog or Notification, equivalent to `.onClose()`.
     */
    onClose?: (event: EventContext) => void;

    /**
     * Input handler prop for Input, Textarea and CodeEditor, equivalent to `.onInput()`.
     */
    onInput?: (event: InputEvent, ctx: EventContext) => void;

    /**
     * Submit handler prop for Input and Textarea, equivalent to `.onSubmit()`.
     */
    onSubmit?: (event: InputEvent, ctx: EventContext) => void;

    /**
     * Hover handler prop, equivalent to `.onHover()`.
     */
    onHover?: (hovered: boolean, ctx: EventContext) => void;

    /**
     * Key-down handler prop, equivalent to `.onKeyDown()`.
     */
    onKeyDown?: (event: KeyDownEvent, ctx: EventContext) => void;

    /**
     * Key-up handler prop, equivalent to `.onKeyUp()`.
     */
    onKeyUp?: (event: KeyUpEvent, ctx: EventContext) => void;

    /**
     * Focus handler prop, equivalent to `.onFocus()`.
     */
    onFocus?: (ctx: EventContext) => void;

    /**
     * Blur handler prop, equivalent to `.onBlur()`.
     */
    onBlur?: (ctx: EventContext) => void;

    /**
     * Children to append, equivalent to `.child(...)`. Only `Popover` (popup content), `Resizable`, `Grid` and `Dock` (one body per panel, in order) accept children; other kit components reject them at render time.
     */
    children?: Child | readonly Child[];
  }

  /**
   * A declarative gpui-kit component (`kit("Button", { label: "Save" })`).
   * Style and interaction methods behave like those of other elements. Controlled
   * controls (Checkbox, Switch) only change when the `change` handler writes the
   * requested `checked` back and re-renders; Input, Textarea and CodeEditor keep
   * their entity state across re-renders and realm reloads and dispatch
   * `input`/`submit` with the same `{value, selection}` payload as the native
   * `input()`. Composite components are `Chart`, `Table`, `Tree` (dispatches
   * `select`/`toggle`), `CodeEditor` (`language`, `lineNumbers`, `readonly`) and
   * `Dock` (dispatches `layout`).
   *
   * ```js
   * const [on, setOn] = useState(false);
   * const [name, setName] = useState("");
   * kit("Switch", { label: "Enabled", checked: on })
   *   .onChange((event) => setOn(event.checked));
   * kit("Input", { value: name, placeholder: "Your name" })
   *   .onInput((event) => setName(event.value));
   * ```
   */
  export interface Kit extends InteractiveElement {
    /**
     * Append one or more children. Returns `this` for chaining.
     */
    child(...children: Child[]): this;

    /**
     * Append an array of children.
     */
    children(children: readonly Child[]): this;

    /**
     * Set a component prop; `undefined` removes it.
     */
    prop(name: string, value: unknown): this;

    /**
     * Called when a Checkbox, Switch, Select, Combobox, Popover or Grid reports a change.
     */
    onChange(handler: (event: KitChangeEvent, ctx: EventContext) => void): this;

    /**
     * Called when a Resizable panel group changes panel sizes.
     */
    onResize(handler: (event: KitResizeEvent, ctx: EventContext) => void): this;

    /**
     * Called when a Tree item is selected or the selection is cleared.
     */
    onSelect(handler: (event: KitTreeSelectEvent, ctx: EventContext) => void): this;

    /**
     * Called when a Tree item expands or collapses.
     */
    onToggle(handler: (event: KitTreeToggleEvent, ctx: EventContext) => void): this;

    /**
     * Called when a Dock user rearranges, moves, closes or selects panels.
     */
    onLayout(handler: (event: KitDockLayoutEvent, ctx: EventContext) => void): this;

    /**
     * Called when a Dialog is confirmed.
     */
    onConfirm(handler: (event: EventContext) => void): this;

    /**
     * Called when a Dialog is canceled.
     */
    onCancel(handler: (event: EventContext) => void): this;

    /**
     * Called when a Dialog or Notification closes.
     */
    onClose(handler: (event: EventContext) => void): this;

    /**
     * Called after user edits in an Input or Textarea.
     */
    onInput(handler: (event: InputEvent, ctx: EventContext) => void): this;

    /**
     * Called when Enter is pressed in an Input, or Ctrl/Cmd+Enter in a Textarea.
     */
    onSubmit(handler: (event: InputEvent, ctx: EventContext) => void): this;
  }

  /**
   * Create a gpui-kit component element (see `Kit`).
   */
  export function kit(component: KitComponent, props?: KitProps): Kit;

  /**
   * Where `scrollListToItem` places the target item in the list viewport.
   */
  export type ListScrollStrategy = "top" | "center" | "bottom" | "nearest";

  /**
   * Options for `window.scrollListToItem`, mirroring GPUI's
   * `UniformListScrollHandle` methods. `offset` reserves that many items at the
   * viewport edge when applying the strategy.
   */
  export interface ListScrollOptions {
    /**
     * Placement of the target item; defaults to `"nearest"`.
     */
    strategy?: ListScrollStrategy;

    /**
     * Number of items kept as a margin at the viewport edge.
     */
    offset?: number;

    /**
     * Always apply the strategy position, even when the item is already visible.
     */
    strict?: boolean;
  }

  /**
   * Frame information passed to a `uniformList().decorate(...)` renderer,
   * mirroring GPUI's `UniformListDecoration::compute`. The decoration root is
   * laid out over the list's visible bounds; position overlays with `scrollOffset`
   * and `itemHeight`.
   */
  export interface ListDecorationInfo {
    /**
     * First visible item index.
     */
    visibleStart: number;

    /**
     * One past the last visible item index.
     */
    visibleEnd: number;

    /**
     * Content-space bounds passed to the decoration.
     */
    bounds: Bounds;

    /**
     * Current list scroll offset (negative when scrolled).
     */
    scrollOffset: Point;

    /**
     * Measured height of one row in pixels.
     */
    itemHeight: number;

    /**
     * Total number of items.
     */
    itemCount: number;
  }

  /**
   * A virtualized list of uniform-height items, backed by GPUI's
   * `uniform_list`. Only the visible range (plus the item used for measuring)
   * is rendered each frame; give the list a bounded height so GPUI can compute
   * the visible range.
   *
   * `renderItem` runs during layout, not during the component render that
   * returned the list, so it must not call hooks directly: return elements or
   * `h(Component, props)` and let components own their state. A component
   * rendered for an item keeps its hook state while the item stays visible.
   *
   * ```js
   * uniformList()
   *   .id("rows")
   *   .h(240)
   *   .count(items.length)
   *   .renderItem((index, ctx) => h(Row, { item: items[index] }));
   * ```
   */
  export interface UniformList extends InteractiveElement {
    /**
     * Number of items in the list.
     */
    count(count: number): this;

    /**
     * Render the item at `index` for the visible range; receives `{ app, window }`.
     */
    renderItem(render: (index: number, ctx: EventContext) => Child): this;

    /**
     * Render a visual overlay over the visible list area on every frame,
     * mirroring GPUI's `UniformListDecoration`. The returned element is laid out
     * to the list bounds and painted after the visible items, so the root can hold
     * absolutely positioned children. The renderer runs during layout like
     * `renderItem`; use it for guides, separators or backgrounds, not interactive
     * content.
     */
    decorate(render: (info: ListDecorationInfo, ctx: EventContext) => Child): this;
  }

  /**
   * A virtualized list of uniform-height items (see `UniformList`).
   */
  export function uniformList(): UniformList;

  export type ObjectFit = "cover" | "contain" | "fill" | "none" | "scale-down";

  export interface Img extends InteractiveElement {
    objectFit(fit: ObjectFit): this;

    /**
     * Load an image from a path on disk instead of the snapshot asset store.
     */
    externalPath(path: string): this;

    /**
     * Render inline image bytes (for example a downloaded image). The format
     * is taken from `mimeType` when given, otherwise sniffed from the bytes.
     */
    data(data: Uint8Array, mimeType?: string): this;
  }

  export interface Svg extends Element {
    path(path: string): this;

    /**
     * Load an SVG from a path on disk instead of the embedded asset store.
     */
    externalPath(path: string): this;

    /**
     * Render inline SVG bytes (for example `assets.read("icon.svg")`).
     */
    data(data: Uint8Array): this;
  }

  /**
   * An opaque GPUI path produced by `path().build()`.
   */
  export interface Path {}

  export interface PathBuilder {
    moveTo(x: Pixels, y: Pixels): this;
    lineTo(x: Pixels, y: Pixels): this;

    /**
     * Quadratic Bézier: end point first, control point second (as in GPUI's `curve_to`).
     */
    curveTo(
      toX: Pixels,
      toY: Pixels,
      ctrlX: Pixels,
      ctrlY: Pixels,
    ): this;
    cubicBezierTo(
      toX: Pixels,
      toY: Pixels,
      ctrl1X: Pixels,
      ctrl1Y: Pixels,
      ctrl2X: Pixels,
      ctrl2Y: Pixels,
    ): this;
    close(): this;
    build(): Path;
  }

  export function path(): PathBuilder;

  export interface BorderWidths {
    top?: Pixels;
    right?: Pixels;
    bottom?: Pixels;
    left?: Pixels;
  }

  export interface CornerRadii {
    topLeft?: Pixels;
    topRight?: Pixels;
    bottomRight?: Pixels;
    bottomLeft?: Pixels;
  }

  export interface RectStyle {
    background?: Color;
    borderColor?: Color;
    borderWidths?: Pixels | BorderWidths;
    cornerRadii?: Pixels | CornerRadii;
  }

  /**
   * The low-level painter handed to a canvas `paint` callback. Canvas bounds
   * and path coordinates are in window coordinates, matching GPUI's paint API.
   */
  export interface Painter {
    paintRect(bounds: Bounds, style: RectStyle): void;
    paintPath(
      bounds: Bounds,
      path: Path,
      color: Color,
    ): void;
  }

  export interface CanvasOptions {
    /**
     * Called whenever the canvas is painted. Avoid allocating heavily here;
     * this runs inside GPUI's paint pass.
     */
    paint(
      bounds: Bounds,
      painter: Painter,
      ctx: EventContext,
    ): void;
  }

  export interface Canvas extends Element {}

  /**
   * The DOM/CSS document root element returned by `domView()` (ADR 030). It is a
   * leaf that fills the window: the document painted by GPUI is owned by the
   * `"korvid/dom"` module. It takes no style, events or children (the descriptor
   * converter rejects them); style and listen on the DOM document instead.
   */
  export interface DomView extends Element {}

  export interface Modifiers {
    alt: boolean;
    control: boolean;
    shift: boolean;
    platform: boolean;
    function: boolean;
  }

  export type MouseButton = "left" | "right" | "middle" | "back" | "forward";

  export interface ClickEvent {
    button: MouseButton;

    /**
     * Position in window coordinates, in logical pixels.
     */
    position: Point;
    modifiers: Modifiers;
    clickCount: number;
  }

  export interface MouseButtonEvent {
    button: MouseButton;
    position: Point;
    modifiers: Modifiers;
  }

  export interface MouseMoveEvent {
    position: Point;
    pressedButton: MouseButton | null;
    modifiers: Modifiers;
  }

  export interface ScrollEvent {
    position: Point;
    deltaX: number;
    deltaY: number;
    modifiers: Modifiers;
  }

  export interface KeyDownEvent {
    /**
     * The key name GPUI reports for the keystroke, e.g. `"enter"`, `"a"`, `"escape"`.
     */
    key: string;
    modifiers: Modifiers;
    isHeld: boolean;

    /**
     * The text the keystroke produces, when the platform provides one.
     */
    character: string | null;
  }

  export interface KeyUpEvent {
    key: string;
    modifiers: Modifiers;
  }

  /**
   * A position in a text run reported with a text selection action.
   */
  export interface A11yTextPosition {
    node: number;
    characterIndex: number;
  }

  export interface A11yTextSelection {
    anchor: A11yTextPosition;
    focus: A11yTextPosition;
  }

  /**
   * Action data supplied by the assistive client; the field matches the requested action.
   */
  export interface A11yActionData {
    /**
     * Payload of `customAction`.
     */
    customAction?: number;

    /**
     * Payload of actions that replace or set a value.
     */
    value?: string;

    /**
     * Payload of numeric value actions.
     */
    numericValue?: number;

    /**
     * Scroll unit for scroll actions.
     */
    scrollUnit?: "item" | "page";

    /**
     * Optional target placement for `scrollIntoView`.
     */
    scrollHint?: "topLeft" | "bottomRight" | "topEdge" | "bottomEdge" | "leftEdge" | "rightEdge";

    /**
     * Target for `scrollToPoint`.
     */
    scrollToPoint?: Point;

    /**
     * Offset for `setScrollOffset`.
     */
    setScrollOffset?: Point;

    /**
     * Selection for `setTextSelection`.
     */
    setTextSelection?: A11yTextSelection;
  }

  export interface A11yActionEvent {
    action: A11yAction;
    data: A11yActionData | null;
  }

  /**
   * Handed to every event handler. `app` and `window` are handles for the
   * current GPUI app and the window that delivered the event. Handlers run
   * synchronously on the UI thread; state setters and `Entity` updates
   * schedule a re-render automatically.
   */
  export interface EventContext {
    readonly app: App;
    readonly window: Window;
  }

  export type WindowBackground = "opaque" | "transparent" | "blurred";

  export interface WindowTitlebarOptions {
    /**
     * Hide the native titlebar so the app can draw its own (macOS and Windows).
     */
    transparent?: boolean;

    /**
     * Where the macOS traffic light buttons sit, in pixels.
     */
    trafficLightPosition?: Point;
  }

  export interface WindowOptions {
    title?: string;

    /**
     * Window size in logical pixels. Defaults to 800×600.
     */
    width?: Pixels;
    height?: Pixels;

    /**
     * Top-left position in logical pixels. Omit to center the window.
     */
    x?: Pixels;
    y?: Pixels;

    /**
     * Open at the center of the active display (the default when no position is given).
     */
    centered?: boolean;
    maximized?: boolean;
    fullscreen?: boolean;
    resizable?: boolean;
    movable?: boolean;
    minimizable?: boolean;

    /**
     * Whether the window takes focus when created (default `true`).
     */
    focus?: boolean;

    /**
     * Whether the window is shown when created (default `true`).
     */
    show?: boolean;
    kind?: "normal" | "popup";
    background?: WindowBackground;
    titlebar?: WindowTitlebarOptions;
    minSize?: Size;

    /**
     * Linux/desktop application identifier used to group windows.
     */
    appId?: string;
  }

  export interface Clipboard {
    /**
     * The clipboard text as of the start of the current JS turn. The host
     * snapshots the platform clipboard before each render and event/timer
     * dispatch; returns `null` when the clipboard holds no text.
     */
    readText(): string | null;

    /**
     * Write text to the clipboard once the current JS turn finishes. A later
     * `readText()` in the same turn already sees the new text.
     */
    writeText(text: string): void;
  }

  /**
   * A handle to a window, returned by `App.openWindow`. Methods talk to the
   * GPUI window through its handle; they remain valid until the window closes.
   * Read-only state (title, bounds, viewportSize, isActive) reflects the most
   * recent render or window action.
   */
  export interface Window {
    /**
     * Stable application-level id for this window.
     */
    readonly id: number;
    readonly title: string;
    readonly bounds: Bounds;
    readonly viewportSize: Size;
    readonly isActive: boolean;
    setTitle(title: string): void;
    close(): void;

    /**
     * Request a redraw of the window's current element tree.
     */
    refresh(): void;

    /**
     * Bring the window to the front.
     */
    activate(): void;

    /**
     * Focus an element by its explicit `id`. The element must have been marked
     * focusable with `.focusable()`.
     */
    focus(elementId: string): void;

    /**
     * The last laid-out bounds of an element in window coordinates, or `null`
     * when the element has not been laid out yet (or is not in the current tree).
     * Bounds come from the most recent GPUI prepaint, so a newly mounted element
     * is visible after the next frame; use `measure()` for a callback after layout.
     */
    elementBounds(elementId: string): Bounds | null;

    /**
     * Invoke `callback` once after the next layout pass with the element's
     * bounds in window coordinates, or `null` if the element is not laid out. In
     * hosts without a layout pass (headless tests) the callback runs immediately
     * with the last known bounds (usually `null`).
     */
    measure(elementId: string, callback: (bounds: Bounds | null) => void): void;

    /**
     * Scroll the `uniformList` with the given element `id` so item
     * `index` is visible. The list must have been rendered at least once. Uses
     * the strategy (default `\"nearest\"`), optional item margin and strict mode
     * from `options`, matching GPUI's `UniformListScrollHandle`. In hosts without
     * a layout pass (headless tests) the request is a no-op.
     */
    scrollListToItem(
      elementId: string,
      index: number,
      options?: ListScrollOptions,
    ): void;
  }

  /**
   * The application context passed to the entry module's `main(app)` export.
   */
  export interface App {
    /**
     * Open a window whose root view is `component`. The returned promise
     * resolves once GPUI has created the window (GPUI's `open_window` is
     * asynchronous); the component's first render runs after that.
     */
    openWindow(options: WindowOptions, component: Component): Promise<Window>;

    /**
     * Quit the application and its event loop.
     */
    quit(): void;
    activate(ignoringOtherApps?: boolean): void;
    activeWindow(): Window | null;
    windows(): Window[];
    readonly clipboard: Clipboard;
  }

  /**
   * The shape of a Korvid app's entry module: `export default function main(app)`.
   * The runner calls it once inside GPUI's launch callback. If it returns a
   * promise, rejections are logged.
   */
  export type AppMain = (app: App) => void | Promise<void>;

  /**
   * Props every component receives in addition to its own fields.
   */
  export interface Props {
    children?: Child;
    key?: Key;
  }

  /**
   * A component: a plain function rendered by the runtime.
   */
  export type Component<P = {}> = (props: P & { children?: Child }) => Child;

  /**
   * Create a component element. This is the composition primitive (and the
   * shape a future JSX transform would target); it gives the component its own
   * hook and state identity rather than calling it inline.
   *
   * ```js
   * div().child(h(Label, { text: "hello" }))
   * ```
   *
   * Extra arguments become `props.children`; a `key` prop is consumed by the
   * renderer for sibling reconciliation and is not passed to the component.
   */
  export function h<P extends object = {}>(
    component: Component<P>,
    props?: (P & { key?: Key }) | null,
    ...children: Child[],
  ): Element;

  export type SetState<T> = (next: T | ((previous: T) => T)) => void;

  export type Dispatch<A> = (action: A) => void;

  export interface RefObject<T> {
    current: T;
  }

  /**
   * An effect callback; may return a cleanup function.
   */
  export type Effect = () => void | (() => void);

  /**
   * Local component state. The setter schedules a re-render of the window.
   */
  export function useState<T>(initial: T | (() => T)): [T, SetState<T>];

  /**
   * Reducer form of `useState` for state machines and action-based updates.
   */
  export function useReducer<S, A>(
    reducer: (state: S, action: A) => S,
    initialState: S,
  ): [S, Dispatch<A>];

  /**
   * A mutable box that survives renders without causing one.
   */
  export function useRef<T>(initial: T): RefObject<T>;

  /**
   * Recompute `factory` only when `deps` change (shallow comparison).
   */
  export function useMemo<T>(factory: () => T, deps: readonly unknown[]): T;

  /**
   * A stable function identity that updates when `deps` change.
   */
  export function useCallback<T extends (...args: any[]) => any>(
    callback: T,
    deps: readonly unknown[],
  ): T;

  /**
   * Run `effect` after the render commits. With `deps`, re-run only when they
   * change; without `deps`, run after every render. A returned cleanup runs
   * before the next run and when the component unmounts.
   */
  export function useEffect(effect: Effect, deps?: readonly unknown[]): void;

  export interface ContextProviderProps<T> {
    value: T;
    children?: Child;
  }

  /**
   * Created by `createContext`. Render its `Provider` through `h()`.
   */
  export interface Context<T> {
    readonly Provider: Component<ContextProviderProps<T>>;
    readonly defaultValue: T;
  }

  export function createContext<T>(defaultValue: T): Context<T>;

  export function useContext<T>(context: Context<T>): T;

  /**
   * The app and window handles for the component currently rendering.
   */
  export function useApp(): App;

  export function useWindow(): Window;

  /**
   * A shared, observable value cell, modelled on GPUI's `Entity<T>`: it lives
   * outside any one component and can be passed through props or closure.
   *
   * Reading `entity.get()` while a component renders subscribes that component
   * to the entity; `set`/`update` then schedules a re-render of every window
   * that read it. Reading outside a render is an untracked snapshot.
   */
  export interface Entity<T> {
    get(): T;

    /**
     * Replace the value (or compute the next from the previous).
     */
    set(next: T | ((previous: T) => T)): void;

    /**
     * Mutate in place; a returned value replaces the stored value.
     */
    update(updater: (current: T) => T | void): void;

    /**
     * Low-level change notification. Returns an unsubscribe function.
     */
    subscribe(listener: (value: T) => void): () => void;
  }

  /**
   * Options for `createEntity`.
   */
  export interface EntityOptions {
    /**
     * Stable key for state-preserving development reload. A keyed entity restores
     * its value across realm reloads; an unkeyed entity resets. Keys must be unique
     * within a realm and are intended for module-scope entities.
     */
    key?: string;
  }

  /**
   * Create a shared entity. Pass `{ key }` to preserve its value across
   * development reloads; the key must be unique in the realm.
   */
  export function createEntity<T>(initial: T, options?: EntityOptions): Entity<T>;

  /**
   * Read-only access to the files bundled into the snapshot (sources, JSON,
   * WebAssembly modules, images, fonts and any other declared assets), keyed
   * by project-relative logical path with forward slashes.
   */
  export interface Assets {
    /**
     * Raw bytes; throws if the path is not in the snapshot.
     */
    read(path: string): Uint8Array;

    /**
     * UTF-8 text; throws if missing or not valid UTF-8.
     */
    readText(path: string): string;
    has(path: string): boolean;

    /**
     * All bundled logical paths, sorted.
     */
    list(): string[];
  }

  export const assets: Assets;

  /**
   * A flex container with default `display: flex`; the base layout element.
   */
  export function div(): Div;

  /**
   * `div()` with `.flex().flexRow()` applied.
   */
  export function hFlex(): Div;

  /**
   * `div()` with `.flex().flexCol()` applied.
   */
  export function vFlex(): Div;

  /**
   * A styled text element. Equivalent to a `div` containing only `content`.
   */
  export function text(content: string | number): Text;

  /**
   * An image from the snapshot asset store (e.g. `img("assets/logo.png")`).
   * Omit the path to build the source with `externalPath()` or `data()` instead.
   */
  export function img(path?: string): Img;

  /**
   * An SVG from the snapshot asset store (e.g. `svg("icons/check.svg")`).
   * The path argument is the same logical asset path `assets.read` accepts.
   * Omit it to build the source with `externalPath()` or `data()` instead.
   */
  export function svg(path?: string): Svg;

  /**
   * A custom-painted element. Wrap it in a `div()` if it needs pointer or key
   *     events; GPUI's canvas is a paint-only primitive.
   */
  export function canvas(options: CanvasOptions): Canvas;

  /**
   * The DOM/CSS document root element (ADR 030), re-exported by
   * `"korvid/dom"` as `domView`. It fills the window and paints the document from
   * `"korvid/dom"`; importing `"korvid/dom"` is required. A window component that
   * returns it shows the rendered DOM document.
   */
  export function domView(): DomView;
}

declare module "korvid/test" {
  import { AccessibilityProps, Component } from "korvid";

  /**
   * The headless test renderer used by `*.test.js` / `*.test.mjs` modules run
   * with `korvid test`. It runs the real Slag host and the `"korvid"` prelude
   * without a GPUI window: `render(Component)` mounts a component in an
   * isolated test window and returns its element tree; `dispatch(node, "click")`
   * invokes a handler and re-renders.
   *
   * Plain JSON description of a rendered element (the converter's input).
   */
  export interface RenderNode {
    type: string;
    path: string;

    /**
     * Explicit element id, or the tree path when no id was set.
     */
    id: string;
    style: Record<string, unknown>;

    /**
     * Event name to handler id.
     */
    events: Record<string, number>;
    children: (RenderNode | string)[];
    props?: Record<string, unknown>;
    focusable?: number;
    group?: string;
    states?: Record<string, unknown>;
    accessibility?: AccessibilityProps;
  }

  /**
   * A rendered element node with tree queries and text access.
   */
  export interface TestNode extends RenderNode {
    children: (TestNode | string)[];

    /**
     * Concatenated text of this element's subtree.
     */
    readonly text: string;

    /**
     * Find the first element with this id (or path) in this subtree.
     */
    find(id: string): TestNode | null;
  }

  /**
   * A component mounted in a headless test window. Queries re-render first so
   * state changes made outside event handlers are visible too.
   */
  export interface TestView {
    /**
     * Re-render and return the root node.
     */
    root(): TestNode;

    /**
     * Re-render and find the first element with this id (or path).
     */
    find(id: string): TestNode | null;

    /**
     * Re-render and return the root's concatenated text.
     */
    text(): string;

    /**
     * Re-render and return a fresh JSON descriptor of the tree.
     */
    json(): RenderNode;

    /**
     * Render and return the virtualized items of the `uniformList` with the given
     * id, in document order. Defaults to the whole list (`0..count`); pass `start`
     * and `end` to render a slice. Items run the same `renderItem` callback and
     * item paths as a real list, so components keep their hooks between
     * materializations and nodes respond to `find`/`text`; `dispatch` works on
     * materialized nodes too.
     */
    materializeList(
      id: string,
      start?: number,
      end?: number,
    ): TestNode[];
  }

  /**
   * Comparators returned by `expect`; every matcher throws on failure.
   */
  export interface Matchers<T> {
    toBe(expected: T): void;
    toEqual(expected: T): void;
    toContain(expected: unknown): void;
    toMatch(pattern: string | RegExp): void;
    toBeTruthy(): void;
    toBeFalsy(): void;
    toBeNull(): void;
    toBeUndefined(): void;
    toBeDefined(): void;
  }

  export interface Expectation<T> extends Matchers<T> {
    readonly not: Matchers<T>;
  }

  /**
   * Assert on a value; failure messages include both values.
   */
  export function expect<T>(actual: T): Expectation<T>;

  /**
   * Register a test in the current `*.test.js` / `*.test.mjs` module.
   */
  export function test(name: string, fn: () => void | Promise<void>): void;

  /**
   * Mount `component` in an isolated test window and settle its effects.
   */
  export function render<P extends object = {}>(component: Component<P>, props?: P): TestView;

  /**
   * Invoke the `event` handler recorded on `node` (an element from `render()`
   * or `find()`), run the effects it queues and re-render. Without `payload`,
   * the contract-shaped default payload for the event is used (a primary click
   * for `"click"`). Throws when the element has no handler for the event.
   */
  export function dispatch(
    node: TestNode,
    event: string,
    payload?: unknown,
  ): TestView;
}

declare module "korvid/react" {
  import { App, Component, Key, Window, WindowOptions } from "korvid";

  /**
   * Axis-aligned bounds in window coordinates, matching `getBoundingClientRect()`.
   */
  export type ClientRect = { x: number; y: number; left: number; top: number; width: number; height: number; right: number; bottom: number };

  /**
   * The public instance React refs receive for a Korvid host element. It is also
   * the container type accepted by `ReactRenderer.createPortal()`.
   */
  export interface ReactHostNode {
    /**
     * The Korvid host element type (`div`, `text`, ...).
     */
    readonly type: string;

    /**
     * The explicit id prop, or an empty string.
     */
    readonly id: string;

    /**
     * The element's last laid-out bounds in window coordinates. Reports zeros
     * when the element has not been laid out (including headless tests).
     */
    getBoundingClientRect(): ClientRect;

    /**
     * React Native-style measurement callback after the next layout pass.
     * `pageX`/`pageY` equal `x`/`y` (window coordinates); unavailable layouts report
     * zeros.
     */
    measure(
      callback: (x: number, y: number, width: number, height: number, pageX: number, pageY: number) => void,
    ): void;

    /**
     * React Native-style callback after the next layout pass with window-relative bounds.
     */
    measureInWindow(callback: (x: number, y: number, width: number, height: number) => void): void;
  }

  /**
   * The mutation-mode `react-reconciler` host config for Korvid's descriptor
   * tree. Pass it to a `react-reconciler` factory; the adapter has no React
   * dependency of its own.
   */
  export type ReactHostConfig = Record<string, unknown>;

  /**
   * Build the mutation-mode host config for a react-reconciler factory.
   */
  export function createHostConfig(): ReactHostConfig;

  /**
   * A react-reconciler instance bound to Korvid's host config. It keeps one
   * React root per Korvid window, notifies the window after commits, flushes
   * passive effects after renders and unmounts roots when a window closes.
   */
  export interface ReactRenderer {
    /**
     * The reconciler returned by the factory.
     */
    readonly reconciler: unknown;

    /**
     * Wrap a React element as a Korvid window component. Pass it to
     * `app.openWindow(options, component)` or `render(component)` in tests.
     */
    component(element: unknown): Component;

    /**
     * Open a Korvid window whose renderer is a React root for `element`.
     */
    openWindow(
      app: App,
      options: WindowOptions,
      element: unknown,
    ): Promise<Window>;

    /**
     * Run `callback` and flush the React updates it schedules synchronously
     * (`reconciler.flushSyncFromReconciler`).
     */
    flushSync<T>(callback: () => T): T;

    /**
     * Create a React portal rendered into an existing Korvid host element
     * (ref current). The target element must be mounted in the same window tree; its
     * normal style decides how the portal content is presented (for example an
     * `absolute` + `inset: 0` element for an overlay). Portal events bubble through
     * the target element's host ancestors.
     */
    createPortal(
      children: unknown,
      container: ReactHostNode,
      key?: Key,
    ): unknown;

    /**
     * Inject this reconciler into `globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__`
     * when a React DevTools-compatible hook is installed. The adapter also tries
     * this automatically before rendering a window; returns `true` once the
     * reconciler has been injected.
     */
    injectIntoDevTools(): boolean;
  }

  /**
   * The `react-refresh/runtime` surface the adapter drives when its
   * `fastRefresh` option is set.
   */
  export interface ReactFastRefresh {
    /**
     * Install the React Fast Refresh DevTools hook on `globalObject` before any
     * renderer calls `injectIntoDevTools()`.
     */
    injectIntoGlobalHook(globalObject: typeof globalThis): void;

    /**
     * Re-evaluate updated component families on the live reconciler roots.
     */
    performReactRefresh(): boolean;
  }

  /**
   * Optional settings for `createReactRenderer()`.
   */
  export interface ReactRendererOptions {
    /**
     * Install the React Fast Refresh runtime hooks and register the prelude
     * hot-apply handler. Requires the development React build and the app's
     * refresh preamble; omit it for production bundles.
     */
    fastRefresh?: ReactFastRefresh;
  }

  /**
   * Create a Korvid React renderer from a `react-reconciler` factory (for
   * example the bundled `Reconciler` default export), optionally with a Fast
   * Refresh runtime for development hot replacement.
   */
  export function createReactRenderer(
    reconcilerFactory: (hostConfig: ReactHostConfig) => unknown,
    options?: ReactRendererOptions,
  ): ReactRenderer;
}

declare module "korvid/kit" {
  import { Kit, KitComponent, KitProps } from "korvid";

  /**
   * Requested appearance. `"system"` follows the platform window appearance.
   */
  export type ThemeMode = "light" | "dark" | "system";

  /**
   * Appearance after resolving `"system"` from the platform.
   */
  export type ResolvedThemeMode = "light" | "dark";

  /**
   * When GPUI scrollbars (overflow containers and `uniformList`) are visible.
   */
  export type ScrollbarMode = "scrolling" | "hover" | "always";

  /**
   * Optional colour overrides for the component theme.
   */
  export interface ThemeColorsInput {
    /**
     * Canvas background (`#rgb`, `#rrggbb` or `#rrggbbaa`).
     */
    background?: string;

    /**
     * Default text colour.
     */
    foreground?: string;

    /**
     * Default border colour.
     */
    border?: string;

    /**
     * Raised/group surface colour (maps to the component `muted` token).
     */
    surface?: string;
  }

  /**
   * Effective theme colours, as hex strings.
   */
  export interface ThemeColors {
    /**
     * Effective canvas background.
     */
    readonly background: string;

    /**
     * Effective default text colour.
     */
    readonly foreground: string;

    /**
     * Effective default border colour.
     */
    readonly border: string;

    /**
     * Effective raised surface colour.
     */
    readonly surface: string;
  }

  /**
   * A partial theme update passed to `setTheme`. Omitted fields keep their previous
   * value, so a later call can change only the scrollbar mode or one colour.
   */
  export interface ThemeInput {
    /**
     * Appearance mode. `system` follows the platform window appearance.
     */
    mode?: ThemeMode;

    /**
     * Accent/primary colour as a hex string.
     */
    accent?: string;

    /**
     * Base corner radius in pixels.
     */
    radius?: number;

    /**
     * Colour overrides.
     */
    colors?: ThemeColorsInput;

    /**
     * Scrollbar visibility mode.
     */
    scrollbar?: ScrollbarMode;
  }

  /**
   * The effective gpui-kit theme. Use it to style raw `korvid` elements with the
   * same palette the component layer uses.
   */
  export interface Theme {
    /**
     * The effective appearance (system resolved).
     */
    readonly mode: ResolvedThemeMode;

    /**
     * Effective accent/primary colour.
     */
    readonly accent: string;

    /**
     * Effective base corner radius in pixels.
     */
    readonly radius: number;

    /**
     * Effective colours.
     */
    readonly colors: ThemeColors;

    /**
     * Effective scrollbar visibility mode.
     */
    readonly scrollbar: ScrollbarMode;
  }

  /**
   * Update the gpui-kit theme and return the effective theme. Listeners
   * registered with `onThemeChange` are notified synchronously. Throws on unknown
   * fields or invalid colours/modes.
   */
  export function setTheme(theme: ThemeInput): Theme;

  /**
   * Return the current effective theme.
   */
  export function getTheme(): Theme;

  /**
   * Subscribe to theme changes (from `setTheme` or a platform appearance
   * change while the mode is system). Returns an unsubscribe function.
   */
  export function onThemeChange(listener: (theme: Theme) => void): () => void;

  /**
   * Create a gpui-kit component element; re-exported from `"korvid"` (see `Kit`).
   */
  export function kit(component: KitComponent, props?: KitProps): Kit;
}

declare module "korvid/dom" {
  import { DomView } from "korvid";

  /**
   * Options accepted by `addEventListener`/`removeEventListener` (a boolean is `capture`).
   */
  export interface EventListenerOptions {
    /**
     * Run the listener during the capture phase.
     */
    capture?: boolean;

    /**
     * Remove the listener after its first call.
     */
    once?: boolean;
  }

  /**
   * An event listener callback.
   */
  export type EventListener = (event: DomEvent) => void | { handleEvent(event: DomEvent): void };

  /**
   * The prelude's `Event`/`CustomEvent` instances travel through DOM dispatch.
   * `korvid/dom` does not define a second event class; declare events with the
   * global `Event`/`CustomEvent` constructors. Host-dispatched pointer, wheel and
   * key events additionally carry `clientX`/`clientY`/`offsetX`/`offsetY`/`button`/
   * `detail`, `deltaX`/`deltaY` or `key`, plus the four modifier booleans; a plain
   * `new Event(type)` does not. `wheel` bubbles and is cancelable; `scroll` is
   * dispatched synchronously (the renderer's simplification) and does not bubble.
   */
  export interface DomEvent {
    /**
     * The event type.
     */
    readonly type: string;

    /**
     * Whether the event bubbles after the target phase.
     */
    readonly bubbles: boolean;

    /**
     * Whether `preventDefault` can cancel the event.
     */
    readonly cancelable: boolean;

    /**
     * Whether `preventDefault` was called.
     */
    readonly defaultPrevented: boolean;

    /**
     * 0 none, 1 capture, 2 at target, 3 bubble.
     */
    readonly eventPhase: number;

    /**
     * Pointer events: viewport x in pixels (DOM-local; phase 1 has no scale factor).
     */
    clientX?: number;

    /**
     * Pointer events: viewport y in pixels.
     */
    clientY?: number;

    /**
     * Pointer events: x relative to the target element's border box.
     */
    offsetX?: number;

    /**
     * Pointer events: y relative to the target element's border box.
     */
    offsetY?: number;

    /**
     * Pointer events: 0 left, 1 middle, 2 right, 3 back, 4 forward.
     */
    button?: number;

    /**
     * Pointer events: the click count (0 for moves); also the `CustomEvent` detail.
     */
    detail?: number;

    /**
     * Wheel events: horizontal delta in CSS pixels (`Lines` deltas use 20px/line).
     */
    deltaX?: number;

    /**
     * Wheel events: vertical delta in CSS pixels.
     */
    deltaY?: number;

    /**
     * `matchMedia` change events: the list's `matches` after the change.
     */
    matches?: boolean;

    /**
     * `matchMedia` change events: the list's `media` query string.
     */
    media?: string;

    /**
     * Key events: the key name (`a`, `enter`, `escape`, `left`, ...).
     */
    key?: string;

    /**
     * Input events: the edit type (`insertText`, `insertLineBreak`,
     * `insertCompositionText`, `deleteContentBackward`, `deleteContentForward`,
     * `deleteWordBackward`, `insertFromPaste` or `deleteByCut`).
     */
    inputType?: string;

    /**
     * Input events: the inserted text, or `null` for deletions and line breaks.
     */
    data?: string | null;

    /**
     * Input events: `true` while an IME composition is active (`insertCompositionText`).
     */
    isComposing?: boolean;

    /**
     * Input events: Shift held.
     */
    shiftKey?: boolean;

    /**
     * Input events: Control held.
     */
    ctrlKey?: boolean;

    /**
     * Input events: Alt held.
     */
    altKey?: boolean;

    /**
     * Input events: the platform modifier (Cmd/Windows) held.
     */
    metaKey?: boolean;

    /**
     * The node the event was dispatched on.
     */
    readonly target: DomEventTarget | null;

    /**
     * The node whose listener is running.
     */
    readonly currentTarget: DomEventTarget | null;

    /**
     * Cancel a cancelable event.
     */
    preventDefault(): void;

    /**
     * Stop after the current listener returns.
     */
    stopPropagation(): void;

    /**
     * Stop the remaining listeners and further propagation.
     */
    stopImmediatePropagation(): void;

    /**
     * Re-initialize an event created with `document.createEvent("Event")` (or a
     * plain `Event`); a no-op while the event is being dispatched. The prelude's
     * `Event` implements this legacy initializer.
     */
    initEvent(
      type: string,
      bubbles?: boolean,
      cancelable?: boolean,
    ): void;

    /**
     * Present on `CustomEvent` instances (including the result of
     * `document.createEvent("CustomEvent")`): re-initializes the event fields and
     * `detail` (a no-op while the event is being dispatched); `undefined` on a plain
     * `Event`.
     */
    initCustomEvent?: (type: string, bubbles?: boolean, cancelable?: boolean, detail?: unknown) => void;
  }

  /**
   * Shared event-listener surface of nodes and the DOM window.
   */
  export interface DomEventTarget {
    /**
     * Register a listener. On nodes it participates in capture/target/bubble dispatch.
     */
    addEventListener(
      type: string,
      listener: EventListener,
      options?: EventListenerOptions | boolean,
    ): void;

    /**
     * Remove a previously registered listener.
     */
    removeEventListener(
      type: string,
      listener: EventListener,
      options?: EventListenerOptions | boolean,
    ): void;

    /**
     * On `Node`/`Element`/`Document` this dispatches capture (document down to the
     * target's parent), target, then bubble (when the event bubbles); `DomWindow` is
     * a plain target.
     */
    dispatchEvent(event: DomEvent): boolean;
  }

  /**
   * The error class the DOM wrappers throw for failed host operations (host
   * failures carry the DOM exception name; invalid selectors are `SyntaxError`).
   */
  export interface DOMException extends Error {
    /**
     * The DOM exception name, e.g. `HierarchyRequestError`.
     */
    name: string;
  }

  /**
   * A laid-out border box in viewport pixels (like `getBoundingClientRect`).
   */
  export interface DOMRect {
    readonly x: number;
    readonly y: number;
    readonly width: number;
    readonly height: number;
    readonly top: number;
    readonly right: number;
    readonly bottom: number;
    readonly left: number;
  }

  /**
   * The result of `measureText`; only `width` is provided.
   */
  export interface CanvasTextMetrics {
    /**
     * The advance width in bitmap-space pixels, measured by the host text system
     * at the context's current font size (the fixed-width measure headless, GPUI's text
     * system in a window). Neither the context transform nor the bitmap-to-box scale is
     * applied.
     */
    readonly width: number;
  }

  /**
   * The 2D context returned by `canvas.getContext("2d")` (cached per canvas). It
   * records a display list through the host bridge; the DOM window paints it scaled onto
   * the canvas CSS content box (bitmap-to-box scale = content-box size / bitmap size).
   * Coordinates are in bitmap space with the context's own `translate`/`scale` baked in.
   * Only the listed subset exists: `rotate`, arcs, curves, images, gradients, `strokeText`,
   * `setTransform`, `globalCompositeOperation` and hit regions are omitted (not stubbed),
   * because the GPUI paint layer is axis-aligned. The class is not exported or installed as
   * a global; there is no `CanvasGradient`/`CanvasPattern`.
   */
  export interface CanvasRenderingContext2D {
    /**
     * A colour string (`#hex`, `rgb()`/`rgba()` or a named colour); the
     * getter returns the assigned string. An invalid assignment is ignored and keeps the
     * previous value. `globalAlpha` is multiplied into the alpha of each recorded colour.
     */
    fillStyle: string;

    /**
     * Colour string for strokes; same validation rule as `fillStyle`.
     */
    strokeStyle: string;

    /**
     * Stroke width in user-space px (default `1`); non-positive or non-finite
     * assignments are ignored. The context's scale multiplies it (a recorded approximation
     * uses `min(|sx|, |sy|)`).
     */
    lineWidth: number;

    /**
     * The CSS font shorthand subset `[normal|bold] <size>px <family...>`
     * (default `10px sans-serif`); an invalid assignment is ignored. The getter serializes
     * the stored weight, size and family.
     */
    font: string;

    /**
     * Horizontal anchor of `fillText` (default `"left"`); any other assignment is ignored.
     */
    textAlign: "left" | "center" | "right";

    /**
     * Vertical anchor of `fillText`'s `y` (default `alphabetic`: the baseline,
     * approximated from the shaped line's ascent); any other assignment is ignored.
     */
    textBaseline: "alphabetic" | "top" | "middle";

    /**
     * An alpha factor in `0..1` (default `1`) multiplied into every colour the
     * context records; a finite assignment is clamped to the range and a non-finite one is
     * ignored.
     */
    globalAlpha: number;

    /**
     * Push a copy of the drawing state (styles, line width, font, alignment, alpha and the translate/scale transform).
     */
    save(): void;

    /**
     * Pop the state saved by `save`; a no-op when the stack is empty.
     */
    restore(): void;

    /**
     * Translate the context transform; coordinates are baked into recorded operations.
     */
    translate(dx: number, dy: number): void;

    /**
     * Scale the context transform; non-finite arguments are ignored.
     */
    scale(sx: number, sy: number): void;

    /**
     * Record a filled rectangle in `fillStyle` (negative sizes are normalised).
     */
    fillRect(
      x: number,
      y: number,
      width: number,
      height: number,
    ): void;

    /**
     * Record a rectangle outline in `strokeStyle` at `lineWidth`.
     */
    strokeRect(
      x: number,
      y: number,
      width: number,
      height: number,
    ): void;

    /**
     * Drop every earlier recorded operation whose geometric bounds lie fully inside
     * the rectangle (a full-canvas clear drops everything); an operation that only partially
     * overlaps the rectangle is kept untouched. This is the display-list prototype's rule, not
     * a raster erase.
     */
    clearRect(
      x: number,
      y: number,
      width: number,
      height: number,
    ): void;

    /**
     * Start a new empty path (the current path is discarded).
     */
    beginPath(): void;

    /**
     * Start a new subpath at `(x, y)` in the current transform.
     */
    moveTo(x: number, y: number): void;

    /**
     * Add a line segment to the current subpath.
     */
    lineTo(x: number, y: number): void;

    /**
     * Close the current subpath.
     */
    closePath(): void;

    /**
     * Add a closed rectangular subpath to the current path.
     */
    rect(
      x: number,
      y: number,
      width: number,
      height: number,
    ): void;

    /**
     * Fill the current path with `fillStyle`; an empty path is a no-op.
     */
    fill(): void;

    /**
     * Stroke the current path with `strokeStyle` and `lineWidth`; an empty path is a no-op.
     */
    stroke(): void;

    /**
     * Draw one line of text in `fillStyle` at the anchor `(x, y)`, positioned per
     * `textAlign` and `textBaseline`. `maxWidth` is accepted and ignored. Whitespace runs
     * collapse to single spaces (the DOM text measure's rule).
     */
    fillText(
      text: string,
      x: number,
      y: number,
      maxWidth?: number,
    ): void;

    /**
     * Measure `text` at the current font with the host text measure.
     */
    measureText(text: string): CanvasTextMetrics;
  }

  /**
   * A live view over an element's `class` attribute (iterable at runtime).
   */
  export interface ClassList {
    /**
     * Number of class tokens.
     */
    readonly length: number;
    item(index: number): string | null;
    contains(token: string): boolean;
    add(...tokens: string[]): void;
    remove(...tokens: string[]): void;
    toggle(token: string, force?: boolean): boolean;
    replace(oldToken: string, newToken: string): boolean;

    /**
     * The class tokens joined by spaces.
     */
    toString(): string;
  }

  /**
   * An element's inline `style` attribute. At runtime the object also accepts
   * camelCase property access (`style.backgroundColor` ↔ `background-color`); those
   * dynamic properties are not typed. Custom properties (`style.setProperty("--x", "red")`)
   * round-trip through the `style` attribute with their exact case.
   */
  export interface CSSStyleDeclaration {
    /**
     * The serialized inline declarations (`color: red;`).
     */
    cssText: string;

    /**
     * Set an inline declaration (`"important"` is honoured; an empty value removes it). Custom property names (`--name`) keep their case.
     */
    setProperty(
      name: string,
      value: string,
      priority?: string,
    ): void;
    getPropertyValue(name: string): string;
    removeProperty(name: string): string;
  }

  /**
   * A read-only computed style view returned by `getComputedStyle`.
   */
  export interface ComputedStyle {
    /**
     * The computed value of a supported CSS property (`rgb(...)`, `<n>px`,
     * `<n>%`, `auto`, lowercase keywords), or of a custom property (`--name`, exact
     * case) with its `var()` functions substituted; `\"\"` for an unknown property,
     * a guaranteed-invalid custom property or a property outside the subset.
     */
    getPropertyValue(name: string): string;
  }

  /**
   * A snapshot list of nodes returned by `childNodes`/`querySelectorAll`. At
   * runtime it is an `Array` subclass: numeric indices, iteration and
   * `Array.isArray` work (it is not live: it does not update on later mutations).
   */
  export interface NodeList {
    /**
     * Number of nodes in the snapshot.
     */
    readonly length: number;

    /**
     * The node at `index`, or `null` when out of range.
     */
    item(index: number): Node | null;
  }

  /**
   * A snapshot list of elements (`children`/`getElementsByTagName`), an `Array` subclass like `NodeList`.
   */
  export interface HTMLCollection extends NodeList {}

  /**
   * A `MutationObserver` record. Records are plain objects delivered in the microtask
   * flush after the mutation; consecutive mutations that the DOM spec would coalesce are
   * delivered as separate records. A move of an attached node records one `childList`
   * record on the new parent; `replaceChild` records one `childList` record with added
   * `[newChild]` and removed `[oldChild]`.
   */
  export interface MutationRecord {
    /**
     * `childList`, `attributes` or `characterData`.
     */
    readonly type: string;

    /**
     * The node the mutation applied to.
     */
    readonly target: Node;

    /**
     * Nodes inserted by a `childList` mutation; empty otherwise.
     */
    readonly addedNodes: NodeList;

    /**
     * Nodes removed by a `childList` mutation; empty otherwise.
     */
    readonly removedNodes: NodeList;

    /**
     * The previous sibling of the inserted/removed node at the mutation; `null` when none or for non-tree records.
     */
    readonly previousSibling: Node | null;

    /**
     * The next sibling of the inserted/removed node at the mutation; `null` when none or for non-tree records.
     */
    readonly nextSibling: Node | null;

    /**
     * The changed attribute's lowercased name for `attributes` records; `null` otherwise.
     */
    readonly attributeName: string | null;

    /**
     * Always `null` (no namespaced attributes in this subset).
     */
    readonly attributeNamespace: string | null;

    /**
     * The previous attribute or character data value when the observer requested old values; `null` otherwise.
     */
    readonly oldValue: string | null;
  }

  /**
   * Options accepted by `MutationObserver.observe`; at least one of `childList`,
   * `attributes` or `characterData` must be true, `attributeOldValue`/`attributeFilter`
   * require `attributes`, and `characterDataOldValue` requires `characterData`.
   */
  export interface MutationObserverInit {
    /**
     * Observe child node additions/removals.
     */
    childList?: boolean;

    /**
     * Observe attribute changes.
     */
    attributes?: boolean;

    /**
     * Observe text/comment data changes.
     */
    characterData?: boolean;

    /**
     * Also observe descendants of the target.
     */
    subtree?: boolean;

    /**
     * Record the previous attribute value (`attributes` must be true).
     */
    attributeOldValue?: boolean;

    /**
     * Record the previous character data (`characterData` must be true).
     */
    characterDataOldValue?: boolean;

    /**
     * Only report records for these lowercased attribute names (`attributes` must be true).
     */
    attributeFilter?: string[];
  }

  /**
   * Installed as `globalThis.MutationObserver` by the `"korvid/dom"` module (not a
   * named export). Records are created in JS right after the host mutation succeeded.
   */
  export interface MutationObserver {
    /**
     * Start observing `target`. A second call on the same target replaces its
     * options; observing again after `disconnect` re-registers. Invalid options throw
     * `TypeError`. The callback is constructed with `new MutationObserver(callback)` and is
     * called as `callback(records, observer)` in the microtask after the mutation.
     */
    observe(target: Node, options?: MutationObserverInit): void;

    /**
     * Stop observing and drop pending records (no callback runs for them).
     */
    disconnect(): void;

    /**
     * Return the pending records and empty the queue (no callback runs for them).
     */
    takeRecords(): MutationRecord[];
  }

  /**
   * The box a `ResizeObserver` watches.
   */
  export type ResizeObserverBoxOptions = "content-box" | "border-box";

  /**
   * Options accepted by `ResizeObserver.observe`.
   */
  export interface ResizeObserverOptions {
    /**
     * The observed box; `"content-box"` when omitted.
     */
    box?: ResizeObserverBoxOptions;
  }

  /**
   * One entry of `borderBoxSize`/`contentBoxSize`.
   */
  export interface ResizeObserverSize {
    /**
     * Horizontal size in CSS px.
     */
    readonly inlineSize: number;

    /**
     * Vertical size in CSS px.
     */
    readonly blockSize: number;
  }

  /**
   * One size report per observed element in a `ResizeObserver` callback. A node
   * without a layout box (detached or `display: none`) reports zeros.
   */
  export interface ResizeObserverEntry {
    /**
     * The observed element.
     */
    readonly target: Element;

    /**
     * The content box; `x`/`y` are its offset from the element's border box
     * origin (border widths plus paddings), `width`/`height` exclude borders and paddings.
     */
    readonly contentRect: DOMRect;

    /**
     * One element with the laid-out border box size.
     */
    readonly borderBoxSize: ResizeObserverSize[];

    /**
     * One element with the content box size (border box minus border widths and paddings).
     */
    readonly contentBoxSize: ResizeObserverSize[];
  }

  /**
   * Installed as `globalThis.ResizeObserver` by the `"korvid/dom"` module (not a
   * named export; it replaces the global but keeps the prelude's descriptor `ResizeObserver`
   * behaviour by delegating non-node descriptor host nodes/refs and `{ windowId, elementId }`
   * targets to it). Constructed with `new ResizeObserver(callback)`; the callback is called
   * as `callback(entries, observer)`. Element targets use host-computed sizes on layout
   * flushes; delivery runs from the GPUI prepaint path (before painting) and from a
   * coalesced microtask drain in headless runs.
   */
  export interface ResizeObserver {
    /**
     * Start observing an element. Observing the same target again replaces the box
     * options and reports a fresh initial entry. A descriptor target (a non-node object with
     * `getBoundingClientRect()` or a `{ windowId, elementId }` pair) is delegated to the
     * prelude's descriptor observer, which ignores `options`; any other non-element target or
     * an unsupported box throws `TypeError`.
     */
    observe(target: Element, options?: ResizeObserverOptions): void;

    /**
     * Stop observing one element.
     */
    unobserve(target: Element): void;

    /**
     * Stop observing every element and drop pending entries.
     */
    disconnect(): void;
  }

  /**
   * Options accepted by `scrollTo`/`scrollBy`.
   */
  export interface ScrollToOptions {
    /**
     * Target horizontal offset in px; omitted keeps the current value.
     */
    left?: number;

    /**
     * Target vertical offset in px; omitted keeps the current value.
     */
    top?: number;

    /**
     * Ignored in phase 2 (`"auto"`/`"instant"`/`"smooth"` scroll instantly).
     */
    behavior?: string;
  }

  /**
   * The shared node wrapper. Wrappers are cached per host node, so
   * `a.parentNode === a.parentNode` and `node.firstChild === node` hold.
   */
  export interface Node extends DomEventTarget {
    /**
     * 1 element, 3 text, 8 comment, 9 document, 11 document fragment.
     */
    readonly nodeType: number;

    /**
     * `#document`/`#text`/`#comment`/`#document-fragment` or the tag name.
     */
    readonly nodeName: string;

    /**
     * The realm's document wrapper for every node except the document itself,
     * which reports `null`. There is one document per realm in this layer, so a
     * detached node still reports it.
     */
    readonly ownerDocument: Document | null;
    readonly parentNode: Node | null;
    readonly parentElement: Element | null;

    /**
     * A snapshot `NodeList` of every child (not live in phase 2).
     */
    readonly childNodes: NodeList;

    /**
     * A snapshot `HTMLCollection` of the element children.
     */
    readonly children: HTMLCollection;
    readonly childElementCount: number;
    readonly firstChild: Node | null;
    readonly lastChild: Node | null;
    readonly firstElementChild: Element | null;
    readonly lastElementChild: Element | null;
    readonly nextSibling: Node | null;
    readonly previousSibling: Node | null;
    readonly nextElementSibling: Element | null;
    readonly previousElementSibling: Element | null;

    /**
     * `null` for the document; on an element the getter concatenates descendant
     * text nodes and the setter replaces all children with one text node (or none
     * when empty); on a text/comment node it reads or replaces its data.
     */
    textContent: string | null;

    /**
     * Whether the node is attached to the document.
     */
    readonly isConnected: boolean;
    appendChild(child: Node): Node;
    insertBefore(node: Node, reference: Node | null): Node;
    replaceChild(newChild: Node, oldChild: Node): Node;
    removeChild(child: Node): Node;

    /**
     * Detach this node from its parent, if any.
     */
    remove(): void;
    contains(other: Node): boolean;
  }

  /**
   * An element node. `HTMLElement` is an alias of this class at runtime and in
   * the declaration. `<canvas>` elements are this class too; their bitmap size is the
   * `width`/`height` attributes and `getContext("2d")` returns the recorded 2D context.
   * `<textarea>` and `contenteditable` hosts share the plain-text editing model:
   * `value`/`defaultValue`/`selectionStart`/`selectionEnd`/`selectionDirection`,
   * `contentEditable`/`isContentEditable`, and bubbling cancelable `beforeinput` followed by
   * bubbling `input` on each host-applied edit (an `input` listener that rewrites the text
   * is resynced into the host model).
   */
  export interface Element extends Node {
    /**
     * The tag name in uppercase (`DIV`).
     */
    readonly tagName: string;

    /**
     * The tag name in lowercase (`div`).
     */
    readonly localName: string;

    /**
     * The namespace recorded at creation: `http://www.w3.org/1999/xhtml` for
     * `document.createElement` and `createElementNS` with a string namespace, `null` for
     * `createElementNS(null, ...)`. SVG/MathML element names are lowercased like HTML
     * names and are plain boxes: this layer has no SVG renderer.
     */
    readonly namespaceURI: string | null;

    /**
     * The `id` attribute (an empty string when absent).
     */
    id: string;

    /**
     * The `class` attribute (an empty string when absent).
     */
    className: string;
    readonly classList: ClassList;
    readonly style: CSSStyleDeclaration;

    /**
     * The `contenteditable` attribute as a keyword: absent or an unknown value
     * reads `"inherit"`, `""`/`"true"` reads `"true"`, `"false"` reads `"false"`, and
     * `"plaintext-only"` reads `"plaintext-only"`. Setting `"true"` (or `""`),
     * `"false"` or `"plaintext-only"` writes the attribute; `"inherit"` removes it; any other
     * assignment is ignored. See `isContentEditable` for the effective rule.
     */
    contentEditable: "true" | "false" | "plaintext-only" | "inherit";

    /**
     * Whether the element is editable: walks self and ancestors to the nearest
     * `contenteditable` attribute — `""`/`"true"`/`"plaintext-only"` (ASCII case-insensitive)
     * is editable, `"false"` is a non-editable island that also covers its descendants. A
     * `<textarea>` is editable through the editing model but is not a contenteditable host
     * (this getter is `false` for it).
     */
    readonly isContentEditable: boolean;

    /**
     * The element's plain-text editing value: in this prototype a `<textarea>`'s live
     * value is stored in its DOM text like a contenteditable host (one text node, or none
     * when empty), so the getter returns `textContent` and the setter replaces the children
     * and, when the element is the focused editor, moves the caret to the end. Meaningful for
     * `<textarea>` and `contenteditable` elements; on other elements it mirrors their text.
     */
    value: string;

    /**
     * An alias of `value` in this prototype: the textarea value model has no separate
     * dirty-value flag, so `defaultValue` reads and writes the element's text content and
     * `value === defaultValue` always holds (a browser keeps the initial defaultValue apart
     * from the live value).
     */
    defaultValue: string;

    /**
     * The selection start as a UTF-16 code-unit offset of the focused editing
     * element. While the element is not the focused editor it reads `0` and assignments are
     * ignored; assignments clamp to `0..text length` (a start past the end collapses the
     * selection at the end). Set on `<textarea>` and `contenteditable` hosts.
     */
    selectionStart: number;

    /**
     * The selection end as a UTF-16 code-unit offset; same focus and clamping rules as `selectionStart`.
     */
    selectionEnd: number;

    /**
     * `"forward"`/`"backward"` while the element is the focused editor (backward
     * when the caret is before the anchor), `"none"` when unfocused. Assigning `"forward"` or
     * `"backward"` flips the selection direction while focused; other values are ignored.
     */
    selectionDirection: "forward" | "backward" | "none";

    /**
     * The canvas `width` attribute as an unsigned integer (HTML default `300` for
     * `<canvas>`; invalid attribute values fall back to the default). Setting it converts
     * per the documented rule (negative and non-finite become `0`), updates the attribute and
     * clears the canvas bitmap. On a non-canvas element the property only reflects and writes
     * the attribute.
     */
    width: number;

    /**
     * The canvas `height` attribute (HTML default `150`); same getter/setter rules as `width`.
     */
    height: number;

    /**
     * `"2d"` returns the cached 2D context of a `<canvas>` element. Any other
     * context id ("webgl", ...) returns `null`, and so does `getContext` on a non-canvas
     * element (a browser throws `TypeError` there). `<canvas>` wrappers are `Element`
     * instances: `instanceof HTMLCanvasElement` is not provided.
     */
    getContext(contextId: string): CanvasRenderingContext2D | null;
    getAttribute(name: string): string | null;
    setAttribute(name: string, value: string): void;
    removeAttribute(name: string): void;
    hasAttribute(name: string): boolean;

    /**
     * Attribute names in insertion order.
     */
    getAttributeNames(): string[];

    /**
     * Forces pending style/layout work and returns the border box (zeros when
     * unlaid out). Like a browser it reflects ancestor scroll offsets, so it matches
     * what is painted.
     */
    getBoundingClientRect(): DOMRect;
    readonly offsetWidth: number;
    readonly offsetHeight: number;

    /**
     * The un-scrolled layout box's x in viewport px (no `offsetParent` in phase 2).
     */
    readonly offsetLeft: number;

    /**
     * The un-scrolled layout box's y in viewport px (no `offsetParent` in phase 2).
     */
    readonly offsetTop: number;

    /**
     * The padding box (border box minus computed border widths; no scrollbar gutter).
     */
    readonly clientWidth: number;
    readonly clientHeight: number;

    /**
     * The horizontal scroll offset in px (clamped; `0` when `overflow-x: visible`).
     * Setting it clamps to the scrollable range and dispatches `scroll` on change.
     */
    scrollLeft: number;

    /**
     * The vertical scroll offset in px (clamped; `0` when `overflow-y: visible`).
     * Setting it clamps to the scrollable range and dispatches `scroll` on change.
     */
    scrollTop: number;

    /**
     * The content width: descendant border boxes from the padding-box origin, at least `clientWidth`.
     */
    readonly scrollWidth: number;

    /**
     * The content height: descendant border boxes from the padding-box origin, at least `clientHeight`.
     */
    readonly scrollHeight: number;

    /**
     * Sets the scroll offset, clamped. `scrollTo(x, y)` treats a missing `y` as
     * `0`; `scrollTo({ left?, top? })` leaves absent axes unchanged. `behavior` is
     * ignored (instant scroll). Non-finite numbers throw `TypeError`.
     */
    scrollTo(x: number | ScrollToOptions, y?: number): void;

    /**
     * Adds to the scroll offset, clamped; same argument forms and `TypeError` rule as `scrollTo`.
     */
    scrollBy(x: number | ScrollToOptions, y?: number): void;

    /**
     * Minimal phase-2 behaviour: walks ancestor scroll containers nearest first
     * and, when this element's border box is not fully inside the ancestor's padding
     * box, scrolls so its top/left edge sits at the padding-box origin (clamped).
     * `options` are ignored.
     */
    scrollIntoView(options?: { block?: string; inline?: string; behavior?: string }): void;

    /**
     * First matching descendant.
     */
    querySelector(selector: string): Element | null;

    /**
     * Every matching descendant in document order (a snapshot `NodeList`).
     */
    querySelectorAll(selector: string): NodeList;
    matches(selector: string): boolean;

    /**
     * Move DOM focus to this element (`document.activeElement`). Dispatches
     * `blur` on the previously focused element and `focus` (non-bubbling; capture
     * listeners on ancestors still run) on the new one. Focusing a detached element
     * is a no-op; focusing the already-focused element dispatches nothing.
     */
    focus(): void;

    /**
     * If this element is `document.activeElement`, return focus to `<body>` and
     * fire `blur` on this element; otherwise a no-op.
     */
    blur(): void;

    /**
     * Matching descendants in document order (`*` matches every element).
     */
    getElementsByTagName(tag: string): HTMLCollection;
  }

  /**
   * Alias of `Element` (installed as `globalThis.HTMLElement`).
   */
  export type HTMLElement = Element;

  /**
   * A text node.
   */
  export interface Text extends Node {
    /**
     * The character data.
     */
    data: string;

    /**
     * Alias of `data`.
     */
    nodeValue: string;

    /**
     * Character count of `data`.
     */
    readonly length: number;
  }

  /**
   * A comment node.
   */
  export interface Comment extends Node {
    /**
     * The comment text.
     */
    data: string;

    /**
     * Alias of `data`.
     */
    nodeValue: string;
  }

  /**
   * `navigator.clipboard`: the host clipboard bridge (methods call the host lazily).
   */
  export interface Clipboard {
    /**
     * Read the host clipboard (empty string when it has no text).
     */
    readText(): Promise<string>;

    /**
     * Write to the host clipboard.
     */
    writeText(text: string): Promise<void>;
  }

  /**
   * The `navigator` global installed by the prelude. Everything except `clipboard`
   * is static data (no host bridge call), so it is identical during host-free
   * build-time module evaluation and at runtime.
   */
  export interface Navigator {
    /**
     * `"Korvid/<version>"` where `<version>` is the Korvid host version,
     * injected into the prelude at compile time from the crate version so a module
     * that reads it at top level compiles at build time (the same value at runtime).
     */
    readonly userAgent: string;

    /**
     * `"Win32"`, `"MacIntel"` or `"Linux x86_64"` (empty otherwise), matching
     * `process.platform`'s mapping. Injected at compile time as the crate's target OS
     * constant; a compiled snapshot built by the CLI on another OS carries the build
     * host's platform string.
     */
    readonly platform: string;

    /**
     * Always `"en-US"`.
     */
    readonly language: string;

    /**
     * Always `["en-US"]`.
     */
    readonly languages: readonly string[];

    /**
     * Always `0`.
     */
    readonly maxTouchPoints: number;

    /**
     * The host clipboard bridge.
     */
    readonly clipboard: Clipboard;
  }

  /**
   * The `performance` global installed by the prelude.
   */
  export interface Performance {
    /**
     * Monotonic milliseconds since the first read.
     */
    now(): number;

    /**
     * Wall-clock milliseconds matching `now() === 0`.
     */
    readonly timeOrigin: number;
  }

  /**
   * The `crypto` global installed by the prelude (`subtle` exists at runtime as well).
   */
  export interface Crypto {
    /**
     * Fill the array with host random bytes (at most 65536 bytes).
     */
    getRandomValues(array: Uint8Array): Uint8Array;

    /**
     * A random version 4 UUID.
     */
    randomUUID(): string;
  }

  /**
   * A detached container of nodes returned by `document.createDocumentFragment()`.
   * `nodeType` is 11 and `nodeName` is `#document-fragment`. Inserting a fragment into
   * a node moves its children in order at that position and leaves the fragment empty;
   * a fragment is never a child of another node (`parentNode` is always `null` and
   * `isConnected` is always `false` for it; its children report the fragment as
   * `parentNode` until moved). A fragment accepts elements, text and comments, never a
   * document; `textContent` reads and replaces its children like an element; inserting a
   * fragment into itself or one of its own descendants is a `HierarchyRequestError`.
   */
  export interface DocumentFragment extends Node {
    /**
     * First matching descendant of the fragment.
     */
    querySelector(selector: string): Element | null;

    /**
     * Every matching descendant of the fragment in tree order.
     */
    querySelectorAll(selector: string): NodeList;

    /**
     * First descendant element with the `id` attribute (walks the fragment's subtree).
     */
    getElementById(id: string): Element | null;
  }

  /**
   * The object returned by `window.matchMedia(query)`: an event target whose
   * `matches` is `query` evaluated against the DOM viewport. It is not installed as a
   * global constructor (only `matchMedia` creates one). A `change` event is the prelude's
   * `Event` (type `"change"`, not bubbling, not cancelable) carrying `matches` and
   * `media`. Supported query subset: a comma-separated list, an optional `not`/`only`
   * prefix and `all`/`screen` media types (other types do not match), and the
   * parenthesised features `width`/`min-width`/`max-width`/`height`/`min-height`/
   * `max-height` (px lengths or unitless `0`), `orientation`, `resolution`/
   * `min-resolution`/`max-resolution` (`dppx`/`x`/`dpi`/`dpcm`), the legacy
   * `-webkit-*-device-pixel-ratio` number form and `prefers-color-scheme` (`light`
   * matches, `dark` does not), joined by `and`. An unknown feature, a malformed
   * condition or an unparsable query matches nothing instead of throwing; `@media` in
   * the CSS cascade is not implemented.
   */
  export interface MediaQueryList extends DomEventTarget {
    /**
     * The query string the list was created with (echoed verbatim).
     */
    readonly media: string;

    /**
     * Whether the query matches the current DOM viewport (`window.innerWidth`/
     * `window.innerHeight`, `devicePixelRatio` 1). Re-evaluated when the viewport changes
     * (`setViewport` or a GPUI window resize) and `change` is dispatched when it flips.
     */
    readonly matches: boolean;

    /**
     * The `change` handler; assigning a non-function clears it to `null`. The
     * handler is registered as a `change` listener, so `dispatchEvent(new Event("change"))`
     * reaches it too.
     */
    onchange: ((event: DomEvent) => void) | null;

    /**
     * Legacy alias for `addEventListener("change", listener)`: the same listener
     * list, so a function registered either way is deduplicated and reached by either API; a
     * `null`/`undefined` listener is ignored.
     */
    addListener(listener: EventListener): void;

    /**
     * Legacy alias for `removeEventListener("change", listener)`.
     */
    removeListener(listener: EventListener): void;
  }

  /**
   * The DOM window object installed as `globalThis.window` (not the Korvid
   * `Window` handle returned by `app.openWindow`). It is a plain event target; no
   * `resize` event is dispatched yet in phase 1. Web APIs the realm provides
   * globally are delegated by resolving `globalThis[name]` on read (so a
   * late-installed global and hot reload keep working); a name the realm does not
   * provide (`IntersectionObserver`, `getSelection`, `localStorage`,
   * `DOMRect`, ...) reads `undefined` rather than a stub.
   */
  export interface DomWindow extends DomEventTarget {
    /**
     * The realm's document.
     */
    readonly document: Document;

    /**
     * Viewport width in px (`setViewport`).
     */
    readonly innerWidth: number;

    /**
     * Viewport height in px (`setViewport`).
     */
    readonly innerHeight: number;

    /**
     * Always `1`: the DOM viewport is 1:1 CSS px (no DPI conversion).
     */
    readonly devicePixelRatio: number;

    /**
     * The window itself (`window.window === window`).
     */
    readonly window: DomWindow;

    /**
     * The window itself.
     */
    readonly self: DomWindow;

    /**
     * The window itself (no frame hierarchy).
     */
    readonly parent: DomWindow;

    /**
     * The window itself (no frame hierarchy).
     */
    readonly top: DomWindow;

    /**
     * The window itself (no frames).
     */
    readonly frames: DomWindow;

    /**
     * The prelude's `requestAnimationFrame` global.
     */
    readonly requestAnimationFrame: (callback: (time: number) => void) => number;

    /**
     * The prelude's `cancelAnimationFrame` global.
     */
    readonly cancelAnimationFrame: (handle: number) => void;

    /**
     * The realm's `setTimeout` global.
     */
    readonly setTimeout: (callback: () => void, delay?: number) => number;

    /**
     * The realm's `clearTimeout` global.
     */
    readonly clearTimeout: (handle: number) => void;

    /**
     * The realm's `setInterval` global.
     */
    readonly setInterval: (callback: () => void, delay?: number) => number;

    /**
     * The realm's `clearInterval` global.
     */
    readonly clearInterval: (handle: number) => void;

    /**
     * The realm's `queueMicrotask` global.
     */
    readonly queueMicrotask: (callback: () => void) => void;

    /**
     * The realm's `navigator` global.
     */
    readonly navigator: Navigator;

    /**
     * The prelude's `performance` global.
     */
    readonly performance: Performance;

    /**
     * The prelude's `crypto` global.
     */
    readonly crypto: Crypto;

    /**
     * The `ResizeObserver` constructor installed by this module.
     */
    readonly ResizeObserver: new (callback: (entries: ResizeObserverEntry[], observer: ResizeObserver) => void) => ResizeObserver;

    /**
     * The `MutationObserver` constructor installed by this module.
     */
    readonly MutationObserver: new (callback: (records: MutationRecord[], observer: MutationObserver) => void) => MutationObserver;

    /**
     * The `Node` constructor.
     */
    readonly Node: { prototype: Node };

    /**
     * The `Element` constructor.
     */
    readonly Element: { prototype: Element };

    /**
     * The `HTMLElement` constructor (alias of `Element`).
     */
    readonly HTMLElement: { prototype: Element };

    /**
     * The `Text` constructor.
     */
    readonly Text: { prototype: Text };

    /**
     * The `Comment` constructor.
     */
    readonly Comment: { prototype: Comment };

    /**
     * The `Document` constructor.
     */
    readonly Document: { prototype: Document };

    /**
     * The `DocumentFragment` constructor.
     */
    readonly DocumentFragment: { prototype: DocumentFragment };

    /**
     * The `DOMException` constructor.
     */
    readonly DOMException: { prototype: DOMException };

    /**
     * The `NodeList` constructor.
     */
    readonly NodeList: { prototype: NodeList };

    /**
     * The `HTMLCollection` constructor.
     */
    readonly HTMLCollection: { prototype: HTMLCollection };

    /**
     * Not provided by this layer: reads `undefined`.
     */
    readonly DOMRect: ({ prototype: DOMRect } | undefined);

    /**
     * The prelude's `Event` constructor.
     */
    readonly Event: new (type: string, init?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean }) => DomEvent;

    /**
     * The prelude's `CustomEvent` constructor.
     */
    readonly CustomEvent: new (type: string, init?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean; detail?: unknown }) => DomEvent;

    /**
     * The prelude's `EventTarget` constructor.
     */
    readonly EventTarget: new () => DomEventTarget;

    /**
     * The same function as the `getComputedStyle` global.
     */
    getComputedStyle(element: Element): ComputedStyle;

    /**
     * Evaluate a media query against the DOM viewport and return a live
     * `MediaQueryList`; the same function as the `matchMedia` global. A missing argument, or an
     * input `String()` cannot convert, throws `TypeError`.
     */
    matchMedia(query: string): MediaQueryList;
  }

  /**
   * The document wrapper. The initial tree is built on first use: `<html>`
   * under the document node, `<head>` then `<body>` under `<html>`.
   */
  export interface Document extends Node {
    /**
     * The `<html>` element.
     */
    readonly documentElement: Element;

    /**
     * The `<head>` element.
     */
    readonly head: Element;

    /**
     * The `<body>` element.
     */
    readonly body: Element;

    /**
     * The DOM window object.
     */
    readonly defaultView: DomWindow;

    /**
     * Always `"complete"`: the document is evaluated after load in this layer.
     */
    readonly readyState: "complete";

    /**
     * Always `"visible"` (no document visibility changes are tracked).
     */
    readonly visibilityState: "visible";

    /**
     * Always `false`.
     */
    readonly hidden: false;

    /**
     * Always `null` (there is no script loader in this layer).
     */
    readonly currentScript: null;

    /**
     * Whether the document's window is focused: true when at least one GPUI
     * window that has rendered this document's `domView()` root is the app's active
     * window. A headless host registers no DOM window and returns `false`.
     */
    hasFocus(): boolean;

    /**
     * The focused element, or `<body>` when nothing is focused (the default).
     * Moved by `Element.focus()`/`blur()` and by a `mousedown` on an element inside a
     * `tabindex` ancestor (otherwise back to `<body>`).
     */
    readonly activeElement: Element;

    /**
     * The text of the first `<title>` element; setting it creates one in `head`.
     */
    title: string;
    createElement(tag: string): Element;

    /**
     * Both arguments are validated (`namespace` must be a string or
     * `null`/`undefined`, `qualifiedName` a string; other values throw `TypeError`). The
     * qualified name is ASCII-lowercased and stored as a plain element tag in every
     * namespace, and the namespace is recorded for `Element.namespaceURI`; SVG/MathML
     * elements are plain boxes with no SVG rendering.
     */
    createElementNS(namespace: string | null, qualifiedName: string): Element;

    /**
     * Create an empty detached document fragment.
     */
    createDocumentFragment(): DocumentFragment;

    /**
     * Create an uninitialized event for `"Event"` (a prelude `Event`, initialized
     * with `initEvent`) or `"CustomEvent"` (a prelude `CustomEvent`, initialized with
     * `initCustomEvent`); any other interface name throws `DOMException` with name
     * `NotSupportedError`.
     */
    createEvent(interfaceName: string): DomEvent;
    createTextNode(text: string): Text;
    createComment(text: string): Comment;
    getElementById(id: string): Element | null;
    querySelector(selector: string): Element | null;
    querySelectorAll(selector: string): NodeList;
    getElementsByTagName(tag: string): HTMLCollection;

    /**
     * The topmost element whose border box contains the viewport point `(x, y)`,
     * or `null` outside every element. Forces pending style/layout work first. Uses the
     * paint order and the same scroll translation: later siblings and descendants win,
     * `display: none` subtrees are skipped, `visibility: hidden` nodes are skipped,
     * `overflow` clips and scroll offsets apply, and text points map to the enclosing
     * element.
     */
    elementFromPoint(x: number, y: number): Element | null;
  }

  /**
   * The realm's document; also installed as `globalThis.document`.
   */
  export const document: Document;

  /**
   * The DOM window; also installed as `globalThis.window`.
   */
  export const window: DomWindow;

  /**
   * The node base class constructor (installed as `globalThis.Node`).
   */
  export const Node: { prototype: Node };

  /**
   * The element class constructor (installed as `globalThis.Element` and `globalThis.HTMLElement`).
   */
  export const Element: { prototype: Element };

  /**
   * The text node constructor (installed as `globalThis.Text`).
   */
  export const Text: { prototype: Text };

  /**
   * The comment node constructor (installed as `globalThis.Comment`).
   */
  export const Comment: { prototype: Comment };

  /**
   * The document class constructor (installed as `globalThis.Document`).
   */
  export const Document: { prototype: Document };

  /**
   * Set the layout viewport in pixels (the host marks layout dirty; the next
   * `getBoundingClientRect`/paint read lays out against it). `window.innerWidth`/
   * `innerHeight` read the viewport, so they stay in sync. A window that renders
   * `domView()` overrides it with the element's bounds on every frame.
   */
  export function setViewport(width: number, height: number): void;

  /**
   * Re-exported from `"korvid"`: the DOM/CSS document root element. Return it
   * from a window component to paint the document in that window's DOM viewport.
   */
  export function domView(): DomView;
}
