//! The `"korvid"` and `"korvid/test"` JS API contract (ADR 018).
//!
//! `types/korvid.d.ts` is generated from this schema by `gen-types`.

use crate::{
    Contract, constant, function, import, interface, method, module, opt_param, opt_prop, param, prop, rest_param,
    ro_prop, string_union, type_alias,
};

pub const CONTRACT: Contract = Contract {
    header: r###"Korvid — GPUI bindings for the Slag JavaScript engine.

API version: 0.1 (major.minor, carried in the snapshot footer; ADR 007).

This file is the contract for the built-in `"korvid"` ES module that the
host installs into every Slag realm in a Korvid app, the `"korvid/react"`
adapter, the `"korvid/kit"` theme module, the opt-in `"korvid/dom"` DOM/CSS
compatibility layer (ADR 030) and the `"korvid/test"` module used
by `korvid test` (declared at the end of this file). It is
generated from the Rust contract schema in `crates/contract/src/korvid.rs`
(run `just types-fix`). The bindings' test suite compiles a fixture against
this file and asserts the runtime module exports the same names.

Entry contract
--------------
The runner loads the app's entry module and calls its default export once
GPUI's application has launched:

```js
import { div, rgb, useState } from "korvid";

function Counter() {
  const [count, setCount] = useState(0);
  return div()
    .flex().flexCol().gap(8).p(16)
    .child(`Count: ${count}`)
    .child(
      div()
        .id("increment")
        .bg(rgb(0x4f46e5))
        .rounded(6)
        .px(12).py(6)
        .cursorPointer()
        .child("Increment")
        .onClick(() => setCount((n) => n + 1))
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
}
```

To get TypeScript checking for a Korvid project, point `tsconfig.json` at
this file (or copy it into the project with `korvid init`)."###,
    modules: &[
        module(
            "korvid",
            &[
                type_alias(
                    "Pixels",
                    "",
                    "number",
                    r###"A length in logical pixels. Raw numbers in length positions are pixels, so
`px(8)` and `8` are interchangeable; the helper exists to document intent
and to keep the unit explicit in mixed expressions."###,
                ),
                function(
                    "px",
                    "",
                    &[param("value", "number")],
                    "Pixels",
                    "Identity helper that tags a number as pixels.",
                ),
                interface(
                    "Rems",
                    "",
                    &[],
                    &[ro_prop("unit", "\"rem\"", ""), ro_prop("value", "number", "")],
                    "A length in `rem` units.",
                ),
                function(
                    "rem",
                    "",
                    &[param("value", "number")],
                    "Rems",
                    "`1rem` in GPUI's text system is the root font size (16px by default).",
                ),
                interface(
                    "RelativeLength",
                    "",
                    &[],
                    &[ro_prop("unit", "\"relative\"", ""), ro_prop("value", "number", "")],
                    "A fraction of the parent size in the range 0..1.",
                ),
                function("relative", "", &[param("fraction", "number")], "RelativeLength", ""),
                function(
                    "percent",
                    "",
                    &[param("value", "number")],
                    "RelativeLength",
                    "A percentage of the parent size in the range 0..100.",
                ),
                interface(
                    "AutoLength",
                    "",
                    &[],
                    &[ro_prop("unit", "\"auto\"", "")],
                    "The `auto` keyword for width, height, margin and inset lengths.",
                ),
                constant("auto", "AutoLength", ""),
                type_alias(
                    "Length",
                    "",
                    "Pixels | Rems | RelativeLength | AutoLength",
                    "Any length accepted by sizing, margins, insets and flex basis.",
                ),
                type_alias(
                    "DefiniteLength",
                    "",
                    "Pixels | Rems | RelativeLength",
                    "A length that cannot be `auto` (padding, gap, line height).",
                ),
                interface(
                    "Point",
                    "",
                    &[],
                    &[prop("x", "number", ""), prop("y", "number", "")],
                    "",
                ),
                interface(
                    "Size",
                    "",
                    &[],
                    &[prop("width", "number", ""), prop("height", "number", "")],
                    "",
                ),
                interface(
                    "Bounds",
                    "",
                    &[],
                    &[prop("origin", "Point", ""), prop("size", "Size", "")],
                    "",
                ),
                function(
                    "point",
                    "",
                    &[param("x", "number"), param("y", "number")],
                    "Point",
                    "Values are in logical pixels.",
                ),
                function(
                    "size",
                    "",
                    &[param("width", "number"), param("height", "number")],
                    "Size",
                    "",
                ),
                function(
                    "bounds",
                    "",
                    &[
                        param("x", "number"),
                        param("y", "number"),
                        param("width", "number"),
                        param("height", "number"),
                    ],
                    "Bounds",
                    "",
                ),
                interface(
                    "Rgba",
                    "",
                    &[],
                    &[
                        ro_prop("r", "number", ""),
                        ro_prop("g", "number", ""),
                        ro_prop("b", "number", ""),
                        ro_prop("a", "number", ""),
                    ],
                    "A straight RGBA colour with components in the range 0..1.",
                ),
                interface(
                    "Hsla",
                    "",
                    &[],
                    &[
                        ro_prop("h", "number", ""),
                        ro_prop("s", "number", ""),
                        ro_prop("l", "number", ""),
                        ro_prop("a", "number", ""),
                        method(
                            "withAlpha",
                            "",
                            &[param("alpha", "number")],
                            "Hsla",
                            "Return a copy with the alpha channel replaced.",
                        ),
                        method(
                            "withOpacity",
                            "",
                            &[param("factor", "number")],
                            "Hsla",
                            "Return a copy whose alpha is multiplied by `factor`.",
                        ),
                    ],
                    "An HSLA colour with components in the range 0..1.",
                ),
                type_alias("Color", "", "Hsla | Rgba", ""),
                function(
                    "rgb",
                    "",
                    &[param("hex", "number")],
                    "Rgba",
                    "Build a colour from a 0xRRGGBB hex literal.",
                ),
                function(
                    "rgba",
                    "",
                    &[param("hex", "number")],
                    "Rgba",
                    "Build a colour from a 0xRRGGBBAA hex literal (alpha last).",
                ),
                function(
                    "hsla",
                    "",
                    &[
                        param("h", "number"),
                        param("s", "number"),
                        param("l", "number"),
                        param("a", "number"),
                    ],
                    "Hsla",
                    "",
                ),
                function("black", "", &[], "Hsla", ""),
                function("white", "", &[], "Hsla", ""),
                function("red", "", &[], "Hsla", ""),
                function("green", "", &[], "Hsla", ""),
                function("blue", "", &[], "Hsla", ""),
                function("yellow", "", &[], "Hsla", ""),
                function("transparentBlack", "", &[], "Hsla", ""),
                function("transparentWhite", "", &[], "Hsla", ""),
                interface(
                    "BoxShadow",
                    "",
                    &[],
                    &[
                        prop("color", "Color", ""),
                        opt_prop("offsetX", "Pixels", ""),
                        opt_prop("offsetY", "Pixels", ""),
                        opt_prop("blurRadius", "Pixels", ""),
                        opt_prop("spreadRadius", "Pixels", ""),
                        opt_prop("inset", "boolean", ""),
                    ],
                    "",
                ),
                type_alias(
                    "FontWeight",
                    "",
                    "100 | 200 | 300 | 400 | 500 | 600 | 700 | 800 | 900",
                    "",
                ),
                string_union("TextAlign", &["left", "center", "right"], ""),
                string_union(
                    "CursorStyle",
                    &[
                        "default",
                        "pointer",
                        "text",
                        "move",
                        "grab",
                        "grabbing",
                        "not-allowed",
                        "crosshair",
                        "col-resize",
                        "row-resize",
                    ],
                    "",
                ),
                interface(
                    "Style",
                    "",
                    &[],
                    &[
                        method("flex", "", &[], "this", ""),
                        method("block", "", &[], "this", ""),
                        method("hidden", "", &[], "this", ""),
                        method("flexRow", "", &[], "this", ""),
                        method("flexCol", "", &[], "this", ""),
                        method("flexRowReverse", "", &[], "this", ""),
                        method("flexColReverse", "", &[], "this", ""),
                        method("flexWrap", "", &[], "this", ""),
                        method("flexWrapReverse", "", &[], "this", ""),
                        method("flexNoWrap", "", &[], "this", ""),
                        method("justifyStart", "", &[], "this", ""),
                        method("justifyEnd", "", &[], "this", ""),
                        method("justifyCenter", "", &[], "this", ""),
                        method("justifyBetween", "", &[], "this", ""),
                        method("justifyAround", "", &[], "this", ""),
                        method("justifyEvenly", "", &[], "this", ""),
                        method("itemsStart", "", &[], "this", ""),
                        method("itemsEnd", "", &[], "this", ""),
                        method("itemsCenter", "", &[], "this", ""),
                        method("itemsStretch", "", &[], "this", ""),
                        method("itemsBaseline", "", &[], "this", ""),
                        method("selfStart", "", &[], "this", ""),
                        method("selfEnd", "", &[], "this", ""),
                        method("selfCenter", "", &[], "this", ""),
                        method("selfStretch", "", &[], "this", ""),
                        method("selfBaseline", "", &[], "this", ""),
                        method("contentStart", "", &[], "this", ""),
                        method("contentCenter", "", &[], "this", ""),
                        method("contentEnd", "", &[], "this", ""),
                        method("contentBetween", "", &[], "this", ""),
                        method("contentAround", "", &[], "this", ""),
                        method("contentEvenly", "", &[], "this", ""),
                        method("contentStretch", "", &[], "this", ""),
                        method("contentNormal", "", &[], "this", ""),
                        method("flex1", "", &[], "this", ""),
                        method("flexAuto", "", &[], "this", ""),
                        method("flexInitial", "", &[], "this", ""),
                        method("flexNone", "", &[], "this", ""),
                        method("flexGrow", "", &[param("grow", "number")], "this", ""),
                        method("flexShrink", "", &[param("shrink", "number")], "this", ""),
                        method("flexBasis", "", &[param("basis", "Length")], "this", ""),
                        method("gap", "", &[param("gap", "DefiniteLength")], "this", ""),
                        method("gapX", "", &[param("gap", "DefiniteLength")], "this", ""),
                        method("gapY", "", &[param("gap", "DefiniteLength")], "this", ""),
                        method("aspectRatio", "", &[param("ratio", "number")], "this", ""),
                        method("aspectSquare", "", &[], "this", ""),
                        method("w", "", &[param("width", "Length")], "this", ""),
                        method("h", "", &[param("height", "Length")], "this", ""),
                        method(
                            "size",
                            "",
                            &[param("square", "Length")],
                            "this",
                            "One argument sets both dimensions; two set width and height.",
                        ),
                        method(
                            "size",
                            "",
                            &[param("width", "Length"), param("height", "Length")],
                            "this",
                            "",
                        ),
                        method("minW", "", &[param("width", "Length")], "this", ""),
                        method("maxW", "", &[param("width", "Length")], "this", ""),
                        method("minH", "", &[param("height", "Length")], "this", ""),
                        method("maxH", "", &[param("height", "Length")], "this", ""),
                        method("minSize", "", &[param("square", "Length")], "this", ""),
                        method(
                            "minSize",
                            "",
                            &[param("width", "Length"), param("height", "Length")],
                            "this",
                            "",
                        ),
                        method("maxSize", "", &[param("square", "Length")], "this", ""),
                        method(
                            "maxSize",
                            "",
                            &[param("width", "Length"), param("height", "Length")],
                            "this",
                            "",
                        ),
                        method("p", "", &[param("padding", "DefiniteLength")], "this", ""),
                        method("px", "", &[param("x", "DefiniteLength")], "this", ""),
                        method("py", "", &[param("y", "DefiniteLength")], "this", ""),
                        method("pt", "", &[param("top", "DefiniteLength")], "this", ""),
                        method("pr", "", &[param("right", "DefiniteLength")], "this", ""),
                        method("pb", "", &[param("bottom", "DefiniteLength")], "this", ""),
                        method("pl", "", &[param("left", "DefiniteLength")], "this", ""),
                        method("m", "", &[param("margin", "Length")], "this", ""),
                        method("mx", "", &[param("x", "Length")], "this", ""),
                        method("my", "", &[param("y", "Length")], "this", ""),
                        method("mt", "", &[param("top", "Length")], "this", ""),
                        method("mr", "", &[param("right", "Length")], "this", ""),
                        method("mb", "", &[param("bottom", "Length")], "this", ""),
                        method("ml", "", &[param("left", "Length")], "this", ""),
                        method("relative", "", &[], "this", ""),
                        method("absolute", "", &[], "this", ""),
                        method("inset", "", &[param("inset", "Length")], "this", ""),
                        method("top", "", &[param("top", "Length")], "this", ""),
                        method("right", "", &[param("right", "Length")], "this", ""),
                        method("bottom", "", &[param("bottom", "Length")], "this", ""),
                        method("left", "", &[param("left", "Length")], "this", ""),
                        method("overflowHidden", "", &[], "this", ""),
                        method("overflowXHidden", "", &[], "this", ""),
                        method("overflowYHidden", "", &[], "this", ""),
                        method(
                            "overflowYScroll",
                            "",
                            &[],
                            "this",
                            "Make the element scroll vertically / horizontally.",
                        ),
                        method("overflowXScroll", "", &[], "this", ""),
                        method("visible", "", &[], "this", ""),
                        method("invisible", "", &[], "this", ""),
                        method("opacity", "", &[param("opacity", "number")], "this", ""),
                        method("bg", "", &[param("color", "Color")], "this", ""),
                        method("border", "", &[param("width", "Pixels")], "this", ""),
                        method("borderT", "", &[param("width", "Pixels")], "this", ""),
                        method("borderR", "", &[param("width", "Pixels")], "this", ""),
                        method("borderB", "", &[param("width", "Pixels")], "this", ""),
                        method("borderL", "", &[param("width", "Pixels")], "this", ""),
                        method("borderColor", "", &[param("color", "Color")], "this", ""),
                        method("borderDashed", "", &[], "this", ""),
                        method("rounded", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedTop", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedRight", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedBottom", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedLeft", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedTopLeft", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedTopRight", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedBottomLeft", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedBottomRight", "", &[param("radius", "Pixels")], "this", ""),
                        method("roundedNone", "", &[], "this", ""),
                        method("roundedSm", "", &[], "this", ""),
                        method("roundedMd", "", &[], "this", ""),
                        method("roundedLg", "", &[], "this", ""),
                        method("roundedXl", "", &[], "this", ""),
                        method("roundedFull", "", &[], "this", ""),
                        method(
                            "shadow",
                            "",
                            &[param("shadow", "BoxShadow | readonly BoxShadow[]")],
                            "this",
                            "",
                        ),
                        method("shadowNone", "", &[], "this", ""),
                        method("shadowSm", "", &[], "this", ""),
                        method("shadowMd", "", &[], "this", ""),
                        method("shadowLg", "", &[], "this", ""),
                        method("shadowXl", "", &[], "this", ""),
                        method("textColor", "", &[param("color", "Color")], "this", ""),
                        method("textBg", "", &[param("color", "Color")], "this", ""),
                        method("textSize", "", &[param("size", "Pixels")], "this", ""),
                        method("textXs", "", &[], "this", ""),
                        method("textSm", "", &[], "this", ""),
                        method("textBase", "", &[], "this", ""),
                        method("textLg", "", &[], "this", ""),
                        method("textXl", "", &[], "this", ""),
                        method("text2xl", "", &[], "this", ""),
                        method("text3xl", "", &[], "this", ""),
                        method("fontWeight", "", &[param("weight", "FontWeight")], "this", ""),
                        method("bold", "", &[], "this", ""),
                        method("semibold", "", &[], "this", ""),
                        method("medium", "", &[], "this", ""),
                        method("normal", "", &[], "this", ""),
                        method("italic", "", &[], "this", ""),
                        method("notItalic", "", &[], "this", ""),
                        method("fontFamily", "", &[param("family", "string")], "this", ""),
                        method("lineHeight", "", &[param("height", "DefiniteLength")], "this", ""),
                        method("textAlign", "", &[param("align", "TextAlign")], "this", ""),
                        method("textLeft", "", &[], "this", ""),
                        method("textCenter", "", &[], "this", ""),
                        method("textRight", "", &[], "this", ""),
                        method("truncate", "", &[], "this", ""),
                        method("truncateStart", "", &[], "this", ""),
                        method("truncateMiddle", "", &[], "this", ""),
                        method("lineClamp", "", &[param("lines", "number")], "this", ""),
                        method("whitespaceNormal", "", &[], "this", ""),
                        method("whitespaceNowrap", "", &[], "this", ""),
                        method("underline", "", &[], "this", ""),
                        method("lineThrough", "", &[], "this", ""),
                        method("textDecorationNone", "", &[], "this", ""),
                        method("cursor", "", &[param("style", "CursorStyle")], "this", ""),
                        method("cursorDefault", "", &[], "this", ""),
                        method("cursorPointer", "", &[], "this", ""),
                        method("cursorText", "", &[], "this", ""),
                        method("cursorMove", "", &[], "this", ""),
                        method("cursorGrab", "", &[], "this", ""),
                        method("cursorGrabbing", "", &[], "this", ""),
                        method("cursorNotAllowed", "", &[], "this", ""),
                        method("cursorCrosshair", "", &[], "this", ""),
                        method(
                            "occlude",
                            "",
                            &[],
                            "this",
                            "Prevent mouse events from reaching elements painted below this one.",
                        ),
                        method("blockMouseExceptScroll", "", &[], "this", ""),
                    ],
                    r###"The static styling surface shared by every element. Methods mutate the
style of the element they are called on and return `this` for chaining,
following GPUI's tailwind-like naming (snake_case becomes camelCase).

A `StyleRefinement` callback (used by `hover`, `active`, `focus`,
`focusVisible` and `groupHover`) receives the same surface: mutating the
object passed to the callback adds a refinement for that state."###,
                ),
                type_alias(
                    "StyleRefinement",
                    "",
                    "(style: Style) => void | Style",
                    r###"A callback that refines an element's style for an interaction state.
Mutate the `style` argument and/or return it.

```js
button.hover((s) => s.bg(rgb(0x374151)))
```"###,
                ),
                type_alias("Key", "", "string | number", ""),
                string_union(
                    "Role",
                    &[
                        "abbr",
                        "alert",
                        "alertdialog",
                        "application",
                        "article",
                        "banner",
                        "blockquote",
                        "button",
                        "caption",
                        "cell",
                        "checkbox",
                        "code",
                        "columnheader",
                        "combobox",
                        "complementary",
                        "contentinfo",
                        "definition",
                        "dialog",
                        "document",
                        "emphasis",
                        "feed",
                        "figure",
                        "footer",
                        "form",
                        "grid",
                        "gridcell",
                        "group",
                        "heading",
                        "img",
                        "link",
                        "list",
                        "listbox",
                        "listitem",
                        "log",
                        "main",
                        "mark",
                        "marquee",
                        "math",
                        "menu",
                        "menubar",
                        "menuitem",
                        "menuitemcheckbox",
                        "menuitemradio",
                        "meter",
                        "navigation",
                        "note",
                        "option",
                        "paragraph",
                        "progressbar",
                        "radio",
                        "radiogroup",
                        "region",
                        "row",
                        "rowgroup",
                        "rowheader",
                        "scrollbar",
                        "search",
                        "searchbox",
                        "section",
                        "sectionfooter",
                        "sectionheader",
                        "separator",
                        "slider",
                        "spinbutton",
                        "status",
                        "strong",
                        "suggestion",
                        "svg",
                        "switch",
                        "tab",
                        "table",
                        "tablist",
                        "tabpanel",
                        "term",
                        "textbox",
                        "time",
                        "timer",
                        "titlebar",
                        "toolbar",
                        "tooltip",
                        "tree",
                        "treegrid",
                        "treeitem",
                        "video",
                        "window",
                    ],
                    r###"ARIA role names accepted by `role()` (ADR 013). Each maps to the matching
AccessKit role. `generic` is not listed: GPUI filters generic containers
out of the accessibility tree."###,
                ),
                string_union("Orientation", &["horizontal", "vertical"], ""),
                string_union(
                    "A11yAction",
                    &[
                        "click",
                        "focus",
                        "blur",
                        "collapse",
                        "expand",
                        "customAction",
                        "decrement",
                        "increment",
                        "hideTooltip",
                        "showTooltip",
                        "replaceSelectedText",
                        "scrollDown",
                        "scrollLeft",
                        "scrollRight",
                        "scrollUp",
                        "scrollIntoView",
                        "scrollToPoint",
                        "setScrollOffset",
                        "setTextSelection",
                        "setSequentialFocusNavigationStartingPoint",
                        "setValue",
                        "showContextMenu",
                    ],
                    "An accessibility action a screen reader can request.",
                ),
                interface(
                    "AccessibilityProps",
                    "",
                    &[],
                    &[
                        opt_prop("role", "Role", ""),
                        opt_prop("accessibilityId", "string", ""),
                        opt_prop("label", "string", ""),
                        opt_prop("description", "string", ""),
                        opt_prop("keyshortcuts", "string", ""),
                        opt_prop("activeDescendant", "boolean", ""),
                        opt_prop("selected", "boolean", ""),
                        opt_prop("expanded", "boolean", ""),
                        opt_prop("toggled", "boolean | \"mixed\"", ""),
                        opt_prop("value", "string", ""),
                        opt_prop("placeholder", "string", ""),
                        opt_prop("numericValue", "number", ""),
                        opt_prop("numericValueStep", "number", ""),
                        opt_prop("minNumericValue", "number", ""),
                        opt_prop("maxNumericValue", "number", ""),
                        opt_prop("orientation", "Orientation", ""),
                        opt_prop("level", "number", ""),
                        opt_prop("positionInSet", "number", ""),
                        opt_prop("sizeOfSet", "number", ""),
                        opt_prop("rowIndex", "number", ""),
                        opt_prop("columnIndex", "number", ""),
                        opt_prop("rowCount", "number", ""),
                        opt_prop("columnCount", "number", ""),
                    ],
                    r###"The accessibility properties recorded on a descriptor element. The prelude
emits this object as `descriptor.accessibility`; the converter applies
each field to the GPUI element."###,
                ),
                type_alias(
                    "Child",
                    "",
                    "Element | string | number | boolean | null | undefined | Child[]",
                    r###"Content a component or element can contain. Booleans, null and undefined
are skipped, numbers become text, and arrays are flattened recursively."###,
                ),
                interface(
                    "Element",
                    "",
                    &["Style"],
                    &[
                        method(
                            "id",
                            "",
                            &[param("id", "string")],
                            "this",
                            r###"Explicit element identity. GPUI state (hover, focus, scroll position,
animation) is keyed by this id within the parent subtree. When omitted
the binding derives a stable id from the element's tree path and key."###,
                        ),
                        method(
                            "key",
                            "",
                            &[param("key", "Key")],
                            "this",
                            r###"Identity across sibling reorders. Defaults to the child index; set it
on list rows so state follows the item rather than the position."###,
                        ),
                    ],
                    "The base of every element: styling, identity and keying.",
                ),
                interface(
                    "InteractiveElement",
                    "",
                    &["Element"],
                    &[
                        method(
                            "focusable",
                            "",
                            &[opt_param("tabIndex", "number")],
                            "this",
                            r###"Make the element focusable (and tab-reachable). Returns a GPUI focus
handle for the element; `window.focus(id)` focuses it by its element id."###,
                        ),
                        method(
                            "role",
                            "",
                            &[param("role", "Role")],
                            "this",
                            r###"Expose this element in the accessibility tree with an ARIA role. The
element also gets an accessibility node id from its element id, so
`window.focus()` targets the same node assistive technology sees."###,
                        ),
                        method(
                            "accessibilityId",
                            "",
                            &[param("id", "string")],
                            "this",
                            r###"Stable author-provided identifier exposed to accessibility clients (UIA
`AutomationId`, macOS `AXIdentifier`, AT-SPI `AccessibleId`)."###,
                        ),
                        method(
                            "ariaLabel",
                            "",
                            &[param("label", "string")],
                            "this",
                            "Accessible name announced for this element.",
                        ),
                        method(
                            "ariaDescription",
                            "",
                            &[param("description", "string")],
                            "this",
                            "Supplementary description announced after name, role and value.",
                        ),
                        method(
                            "ariaKeyshortcuts",
                            "",
                            &[param("keyshortcuts", "string")],
                            "this",
                            r###"Keyboard shortcut(s) that activate this element, e.g. `"Ctrl+S"`.
Declarative only: it tells assistive technology the shortcut; it does
not bind a keymap."###,
                        ),
                        method(
                            "ariaActiveDescendant",
                            "",
                            &[],
                            "this",
                            r###"Report this element as the active descendant of a focused composite
widget (for example the selected option in a focused listbox). Ignored
unless an ancestor currently holds focus."###,
                        ),
                        method(
                            "ariaSelected",
                            "",
                            &[param("selected", "boolean")],
                            "this",
                            "Selection state for options, tabs and rows.",
                        ),
                        method(
                            "ariaExpanded",
                            "",
                            &[param("expanded", "boolean")],
                            "this",
                            "Expanded state for disclosures, comboboxes and tree items.",
                        ),
                        method(
                            "ariaToggled",
                            "",
                            &[param("toggled", "boolean | \"mixed\"")],
                            "this",
                            "Toggle state; `\"mixed\"` is the indeterminate tri-state.",
                        ),
                        method(
                            "ariaValue",
                            "",
                            &[param("value", "string")],
                            "this",
                            "String value, for example the text content of a text field.",
                        ),
                        method(
                            "ariaPlaceholder",
                            "",
                            &[param("placeholder", "string")],
                            "this",
                            "Placeholder text announced for an empty field.",
                        ),
                        method(
                            "ariaNumericValue",
                            "",
                            &[param("value", "number")],
                            "this",
                            "Numeric value for sliders, spin buttons, meters and progress bars.",
                        ),
                        method(
                            "ariaNumericValueStep",
                            "",
                            &[param("step", "number")],
                            "this",
                            "Step by which the numeric value changes.",
                        ),
                        method("ariaMinNumericValue", "", &[param("value", "number")], "this", ""),
                        method("ariaMaxNumericValue", "", &[param("value", "number")], "this", ""),
                        method(
                            "ariaOrientation",
                            "",
                            &[param("orientation", "Orientation")],
                            "this",
                            "",
                        ),
                        method("ariaLevel", "", &[param("level", "number")], "this", "Heading level."),
                        method("ariaPositionInSet", "", &[param("position", "number")], "this", ""),
                        method("ariaSizeOfSet", "", &[param("size", "number")], "this", ""),
                        method("ariaRowIndex", "", &[param("index", "number")], "this", ""),
                        method("ariaColumnIndex", "", &[param("index", "number")], "this", ""),
                        method("ariaRowCount", "", &[param("count", "number")], "this", ""),
                        method("ariaColumnCount", "", &[param("count", "number")], "this", ""),
                        method("hover", "", &[param("style", "StyleRefinement")], "this", ""),
                        method("active", "", &[param("style", "StyleRefinement")], "this", ""),
                        method("focus", "", &[param("style", "StyleRefinement")], "this", ""),
                        method("focusVisible", "", &[param("style", "StyleRefinement")], "this", ""),
                        method(
                            "group",
                            "",
                            &[param("name", "string")],
                            "this",
                            "Name this element as a hover group for descendants' `groupHover`.",
                        ),
                        method(
                            "groupHover",
                            "",
                            &[param("name", "string"), param("style", "StyleRefinement")],
                            "this",
                            "",
                        ),
                        method(
                            "onClick",
                            "",
                            &[param("handler", "(event: ClickEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onAuxClick",
                            "",
                            &[param("handler", "(event: ClickEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onMouseDown",
                            "",
                            &[param("handler", "(event: MouseButtonEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onMouseUp",
                            "",
                            &[param("handler", "(event: MouseButtonEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onMouseMove",
                            "",
                            &[param("handler", "(event: MouseMoveEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onMouseExit",
                            "",
                            &[param("handler", "(ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onHover",
                            "",
                            &[param("handler", "(hovered: boolean, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onScroll",
                            "",
                            &[param("handler", "(event: ScrollEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onKeyDown",
                            "",
                            &[param("handler", "(event: KeyDownEvent, ctx: EventContext) => void")],
                            "this",
                            r###"Key events require focus: bind them on a focusable element (an ancestor
with `focusable()` counts, since key events bubble through the focused
subtree)."###,
                        ),
                        method(
                            "onKeyUp",
                            "",
                            &[param("handler", "(event: KeyUpEvent, ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onFocus",
                            "",
                            &[param("handler", "(ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onBlur",
                            "",
                            &[param("handler", "(ctx: EventContext) => void")],
                            "this",
                            "",
                        ),
                        method(
                            "onA11yAction",
                            "",
                            &[
                                param("action", "A11yAction"),
                                param("handler", "(event: A11yActionEvent, ctx: EventContext) => void"),
                            ],
                            "this",
                            r###"Register a handler for an accessibility action requested by a screen reader.
Call it multiple times to handle several actions. The element needs an accessibility
`role(...)` to appear in the accessibility tree."###,
                        ),
                    ],
                    "An element that can be focused and receive pointer, scroll and key events.",
                ),
                interface(
                    "Div",
                    "",
                    &["InteractiveElement"],
                    &[
                        method(
                            "child",
                            "",
                            &[rest_param("children", "Child[]")],
                            "this",
                            "Append one or more children. Returns `this` for chaining.",
                        ),
                        method(
                            "children",
                            "",
                            &[param("children", "readonly Child[]")],
                            "this",
                            "Append an array of children (same flattening rules as `child`).",
                        ),
                    ],
                    "A container element: the layout and styling primitive (`div()`, `hFlex()`, `vFlex()`).",
                ),
                interface(
                    "Text",
                    "",
                    &["Element"],
                    &[],
                    "A styled text element. Text placed as a child of another element inherits that element's text styles.",
                ),
                interface(
                    "InputSelection",
                    "",
                    &[],
                    &[
                        prop("start", "number", "Start of the selection (always `<= end`)."),
                        prop(
                            "end",
                            "number",
                            "End of the selection; equal to `start` for a collapsed caret.",
                        ),
                    ],
                    "Selection and caret offsets in UTF-16 code units, matching the platform text protocol.",
                ),
                interface(
                    "InputEvent",
                    "",
                    &[],
                    &[
                        prop("value", "string", "The field's current value."),
                        prop("selection", "InputSelection", "The selection right after the change."),
                    ],
                    "Payload handed to `onInput` and `onSubmit`.",
                ),
                interface(
                    "Input",
                    "",
                    &["InteractiveElement"],
                    &[
                        method(
                            "value",
                            "",
                            &[param("value", "string")],
                            "this",
                            "Controlled value: every render sets the field's text to this string.",
                        ),
                        method(
                            "defaultValue",
                            "",
                            &[param("value", "string")],
                            "this",
                            "Initial text for an uncontrolled input (mutually exclusive with `value`).",
                        ),
                        method("placeholder", "", &[param("text", "string")], "this", ""),
                        method("disabled", "", &[opt_param("disabled", "boolean")], "this", ""),
                        method(
                            "onInput",
                            "",
                            &[param("handler", "(event: InputEvent, ctx: EventContext) => void")],
                            "this",
                            "Called after user edits: typing, IME commits, paste, cut and delete.",
                        ),
                        method(
                            "onSubmit",
                            "",
                            &[param("handler", "(event: InputEvent, ctx: EventContext) => void")],
                            "this",
                            "Called when Enter is pressed; receives the current value.",
                        ),
                    ],
                    r###"A single-line text input. Text editing (typing, IME composition, selection,
clipboard) is handled natively by GPUI while the value lives in JS:

```js
function Name() {
  const [name, setName] = useState("");
  return input()
    .id("name")
    .placeholder("Your name")
    .value(name)                         // controlled
    .onInput((event) => setName(event.value));
}
```

Without `.value()`, the input is uncontrolled: `.defaultValue()` sets the
initial text and the native field keeps its own text after that. Inputs are
focusable by default; `window.focus(id)` and the inherited focus/key/click
events work as on any interactive element."###,
                ),
                function(
                    "input",
                    "",
                    &[],
                    "Input",
                    "A single-line native text input (see `Input`).",
                ),
                string_union(
                    "KitComponent",
                    &[
                        "Button",
                        "Label",
                        "Icon",
                        "Checkbox",
                        "Switch",
                        "Input",
                        "Textarea",
                        "Select",
                        "Combobox",
                        "Tooltip",
                        "Popover",
                        "Dialog",
                        "Notification",
                        "Markdown",
                        "Resizable",
                        "Grid",
                        "Chart",
                        "Table",
                        "Tree",
                        "CodeEditor",
                        "Dock",
                    ],
                    "The gpui-kit component a `kit()` element names.",
                ),
                string_union(
                    "KitButtonVariant",
                    &[
                        "default",
                        "primary",
                        "secondary",
                        "danger",
                        "warning",
                        "success",
                        "info",
                        "ghost",
                        "link",
                        "text",
                    ],
                    "Visual variant of a kit `Button`.",
                ),
                string_union(
                    "KitSize",
                    &["xs", "sm", "md", "lg"],
                    "Size token shared by kit components.",
                ),
                string_union(
                    "KitAnchor",
                    &[
                        "topLeft",
                        "topCenter",
                        "topRight",
                        "bottomLeft",
                        "bottomCenter",
                        "bottomRight",
                        "leftCenter",
                        "rightCenter",
                    ],
                    "Anchor corner for a Popover or Notification placement.",
                ),
                string_union(
                    "KitNotificationKind",
                    &["info", "success", "warning", "error"],
                    "Visual kind of a Notification toast.",
                ),
                string_union(
                    "KitChartKind",
                    &[
                        "bar",
                        "line",
                        "area",
                        "pie",
                        "scatter",
                        "radar",
                        "radialBar",
                        "candlestick",
                    ],
                    "Chart kind of a kit `Chart`.",
                ),
                string_union(
                    "KitTableAlign",
                    &["left", "center", "right"],
                    "Horizontal alignment of a kit `Table` column.",
                ),
                string_union(
                    "KitOrientation",
                    &["horizontal", "vertical"],
                    "Axis of a Resizable panel group.",
                ),
                interface(
                    "KitResizeEvent",
                    "",
                    &[],
                    &[prop("sizes", "readonly number[]", "Current panel sizes in pixels.")],
                    "Payload handed to `Kit.onResize` and the kit `onResize` prop.",
                ),
                interface(
                    "KitGridArea",
                    "",
                    &[],
                    &[
                        prop("id", "string", "Stable item identity, paired with a child by order."),
                        opt_prop("col", "number", "Leading column, zero-based (default 0)."),
                        opt_prop("row", "number", "Top row, zero-based (default 0)."),
                        opt_prop("colSpan", "number", "Columns covered (default 1)."),
                        opt_prop("rowSpan", "number", "Rows covered (default 1)."),
                        opt_prop("locked", "boolean", "Keep the item fixed (default false)."),
                    ],
                    "One area of a kit `Grid`, in zero-based grid cells.",
                ),
                interface(
                    "KitChangeEvent",
                    "",
                    &[],
                    &[
                        opt_prop("checked", "boolean", "Checked value requested by a Checkbox or Switch."),
                        opt_prop(
                            "value",
                            "string | null",
                            "Selected value requested by a Select or Combobox; `null` clears it.",
                        ),
                        opt_prop("open", "boolean", "Open state reported by a Popover's `change` event."),
                        opt_prop(
                            "areas",
                            "readonly KitGridArea[]",
                            "Committed grid layout reported by a Grid's `change` event.",
                        ),
                    ],
                    r###"Payload handed to `Kit.onChange` and the kit `onChange` prop. Checkbox
and Switch send `{ checked }`; Select and Combobox send `{ value }` (a string or
`null` when cleared); Popover sends `{ open }`; Grid sends `{ areas }`."###,
                ),
                interface(
                    "KitChartDatum",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "label",
                            "string",
                            "Category label (bar, line, area, pie, radar, radialBar, candlestick).",
                        ),
                        opt_prop(
                            "value",
                            "number",
                            "Numeric value (bar, line, area, pie, radar, radialBar).",
                        ),
                        opt_prop("x", "number", "X coordinate (scatter)."),
                        opt_prop("y", "number", "Y coordinate (scatter)."),
                        opt_prop("open", "number", "Open price (candlestick)."),
                        opt_prop("high", "number", "High price (candlestick)."),
                        opt_prop("low", "number", "Low price (candlestick)."),
                        opt_prop("close", "number", "Close price (candlestick)."),
                    ],
                    "One datum of a kit `Chart`; the required fields depend on `kind`.",
                ),
                interface(
                    "KitTableColumn",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "key",
                            "string",
                            "Field to read from object rows; falls back to `label`.",
                        ),
                        opt_prop("label", "string", "Header text; falls back to `key`."),
                        opt_prop("width", "number", "Fixed column width in pixels."),
                        opt_prop("align", "KitTableAlign", "Cell and header alignment (default `left`)."),
                    ],
                    "One column of a kit `Table`.",
                ),
                type_alias(
                    "KitTableCell",
                    "",
                    "string | number | boolean | null",
                    "One cell of a kit `Table` row.",
                ),
                type_alias(
                    "KitTableRow",
                    "",
                    "readonly KitTableCell[] | Readonly<Record<string, KitTableCell>>",
                    "One row of a kit `Table`: cells by column order or an object keyed by column key.",
                ),
                interface(
                    "KitTreeItem",
                    "",
                    &[],
                    &[
                        prop("id", "string", "Stable item identity, unique across the tree."),
                        opt_prop("label", "string", "Display text; defaults to `id`."),
                        opt_prop("children", "readonly KitTreeItem[]", "Nested child items."),
                        opt_prop("expanded", "boolean", "Start expanded (default false)."),
                        opt_prop("disabled", "boolean", "Render the item non-selectable."),
                        opt_prop("folder", "boolean", "Show a folder even without children."),
                    ],
                    "One node of a kit `Tree`.",
                ),
                interface(
                    "KitTreeSelectEvent",
                    "",
                    &[],
                    &[
                        ro_prop(
                            "id",
                            "string | null",
                            "Selected item id, or `null` when nothing is selected.",
                        ),
                        ro_prop("ids", "readonly string[]", "All selected item ids, in display order."),
                    ],
                    "Payload handed to `Kit.onSelect` and the kit `onSelect` prop.",
                ),
                interface(
                    "KitTreeToggleEvent",
                    "",
                    &[],
                    &[
                        ro_prop("id", "string", "The expanded or collapsed item id."),
                        ro_prop("expanded", "boolean", "Whether the item is now expanded."),
                    ],
                    "Payload handed to `Kit.onToggle` and the kit `onToggle` prop.",
                ),
                interface(
                    "KitDockPanel",
                    "",
                    &[],
                    &[
                        prop("id", "string", "Stable panel identity, unique across the dock."),
                        opt_prop("title", "string", "Tab and title text; defaults to `id`."),
                        opt_prop("closable", "boolean", "Allow the panel to be closed (default true)."),
                        opt_prop("visible", "boolean", "Show the panel in its group (default true)."),
                    ],
                    "One panel of a kit `Dock`; its body is the matching child descriptor.",
                ),
                type_alias(
                    "KitDockNode",
                    "",
                    "{ readonly tabs: readonly string[]; readonly active?: number } | { readonly split: 'horizontal' | 'vertical'; readonly children: readonly KitDockNode[]; readonly sizes?: readonly (number | null)[] }",
                    "One layout node of a kit `Dock`: a tab group or a split of child nodes.",
                ),
                interface(
                    "KitDockRegion",
                    "",
                    &[],
                    &[
                        prop("layout", "KitDockNode", "Layout inside the dock region."),
                        opt_prop("size", "number", "Dock size along its axis in pixels."),
                        opt_prop("open", "boolean", "Whether the dock region is open (default true)."),
                        opt_prop("collapsible", "boolean", "Allow the dock region to collapse."),
                    ],
                    "One side dock (left, right or bottom) of a kit `Dock`.",
                ),
                interface(
                    "KitDockLayout",
                    "",
                    &[],
                    &[
                        opt_prop("center", "KitDockNode", "Layout of the center region."),
                        opt_prop("left", "KitDockRegion", "Layout of the left dock."),
                        opt_prop("right", "KitDockRegion", "Layout of the right dock."),
                        opt_prop("bottom", "KitDockRegion", "Layout of the bottom dock."),
                    ],
                    "Layout of a kit `Dock`; every panel listed in `panels` must appear exactly once.",
                ),
                interface(
                    "KitDockLayoutEvent",
                    "",
                    &[],
                    &[ro_prop(
                        "layout",
                        "KitDockLayout",
                        "Current dock layout in the same schema as the `layout` prop.",
                    )],
                    "Payload handed to `Kit.onLayout` and the kit `onLayout` prop after a user rearranges, moves, closes or selects a dock panel.",
                ),
                interface(
                    "KitSelectOption",
                    "",
                    &[],
                    &[
                        prop(
                            "value",
                            "string",
                            "Value reported by `change` when this option is chosen.",
                        ),
                        opt_prop("label", "string", "Display text; defaults to `value`."),
                        opt_prop("disabled", "boolean", "Render the option non-interactive."),
                    ],
                    "One selectable option of a kit `Select` or `Combobox`.",
                ),
                interface(
                    "KitProps",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "label",
                            "string",
                            "Text label (Button, Checkbox, Switch) or trigger label (Tooltip, Popover, Dialog, Notification).",
                        ),
                        opt_prop(
                            "text",
                            "string",
                            "Label text (Label, required), tooltip text (Tooltip, required), dialog body (Dialog), popover content fallback (Popover), or Markdown source (Markdown, required).",
                        ),
                        opt_prop("title", "string", "Dialog or Notification title."),
                        opt_prop("message", "string", "Notification body text (Notification, required)."),
                        opt_prop("secondary", "string", "Secondary muted text (Label)."),
                        opt_prop(
                            "masked",
                            "boolean",
                            "Mask the label text (Label) or hide the typed value (Input).",
                        ),
                        opt_prop(
                            "value",
                            "string | null",
                            "Controlled value (Input, Textarea, Select, Combobox; mutually exclusive with `defaultValue`).",
                        ),
                        opt_prop(
                            "defaultValue",
                            "string",
                            "Initial text for an uncontrolled field (Input, Textarea; mutually exclusive with `value`).",
                        ),
                        opt_prop(
                            "placeholder",
                            "string",
                            "Placeholder text (Input, Textarea, Select, Combobox).",
                        ),
                        opt_prop(
                            "readonly",
                            "boolean",
                            "Keep the field focusable and copyable but reject edits (Input, Textarea, CodeEditor).",
                        ),
                        opt_prop(
                            "cleanable",
                            "boolean",
                            "Show a clear button while the control has a value (Input, Select, Combobox).",
                        ),
                        opt_prop(
                            "options",
                            "readonly KitSelectOption[]",
                            "Option list (Select, Combobox; required). Values must be unique.",
                        ),
                        opt_prop(
                            "searchable",
                            "boolean",
                            "Show a search field in the dropdown (Select, Combobox).",
                        ),
                        opt_prop(
                            "selectable",
                            "boolean",
                            "Let the text join window text selection (Label, or Markdown; Markdown defaults to `true`).",
                        ),
                        opt_prop(
                            "scrollable",
                            "boolean",
                            "Let the Markdown view scroll its own overflow (Markdown; defaults to `false`).",
                        ),
                        opt_prop(
                            "path",
                            "string",
                            "Bundled icon asset path, for example `icons/search.svg` (Icon).",
                        ),
                        opt_prop(
                            "data",
                            "string | readonly KitChartDatum[]",
                            "Base64-encoded SVG bytes (Icon) or chart data (Chart; required, datum fields depend on `kind`).",
                        ),
                        opt_prop("color", "Color", "Icon colour."),
                        opt_prop(
                            "icon",
                            "string",
                            "Icon asset path (Button, or a trigger when `label` is omitted).",
                        ),
                        opt_prop("variant", "KitButtonVariant", "Button visual variant."),
                        opt_prop("outline", "boolean", "Draw the outlined button style (Button)."),
                        opt_prop(
                            "disabled",
                            "boolean",
                            "Disable the control (Button, Checkbox, Switch, Input, Textarea, Select, Combobox, CodeEditor).",
                        ),
                        opt_prop(
                            "loading",
                            "boolean",
                            "Show a loading spinner and ignore clicks (Button).",
                        ),
                        opt_prop("compact", "boolean", "Reduce button padding (Button)."),
                        opt_prop("checked", "boolean", "Controlled checked value (Checkbox, Switch)."),
                        opt_prop("indeterminate", "boolean", "Show the mixed state (Checkbox)."),
                        opt_prop("size", "KitSize", "Control size token."),
                        opt_prop(
                            "anchor",
                            "KitAnchor",
                            "Popup anchor corner (Popover; defaults to `topLeft`).",
                        ),
                        opt_prop("arrow", "boolean", "Draw an arrow toward the trigger (Popover)."),
                        opt_prop("confirm", "boolean", "Show the Cancel button as well as OK (Dialog)."),
                        opt_prop("okText", "string", "Confirm button label (Dialog)."),
                        opt_prop("cancelText", "string", "Cancel button label (Dialog)."),
                        opt_prop(
                            "kind",
                            "KitNotificationKind | KitChartKind",
                            "Toast kind (Notification; defaults to `info`) or chart kind (Chart; defaults to `bar`).",
                        ),
                        opt_prop("placement", "KitAnchor", "Toast placement corner (Notification)."),
                        opt_prop(
                            "autohide",
                            "boolean",
                            "Dismiss the toast automatically (Notification; defaults to `true`).",
                        ),
                        opt_prop(
                            "orientation",
                            "KitOrientation",
                            "Panel group axis (Resizable; defaults to `horizontal`).",
                        ),
                        opt_prop(
                            "sizes",
                            "readonly number[]",
                            "Initial panel sizes in pixels, one per child (Resizable).",
                        ),
                        opt_prop(
                            "columns",
                            "number | readonly KitTableColumn[]",
                            "Grid column count (Grid; defaults to 12) or table column list (Table; required).",
                        ),
                        opt_prop(
                            "draggable",
                            "boolean",
                            "Allow dragging items (Grid; defaults to `true`).",
                        ),
                        opt_prop(
                            "resizable",
                            "boolean",
                            "Allow resizing items (Grid; defaults to `true`).",
                        ),
                        opt_prop(
                            "rowHeight",
                            "number",
                            "Grid row height in pixels (Grid; defaults to 40).",
                        ),
                        opt_prop(
                            "areas",
                            "readonly KitGridArea[]",
                            "Grid areas, one per child in order (Grid; required).",
                        ),
                        opt_prop(
                            "xAxis",
                            "boolean",
                            "Draw the category/X axis (Chart; defaults to `true`).",
                        ),
                        opt_prop(
                            "yAxis",
                            "boolean",
                            "Draw the value/Y axis (Chart; defaults to `false`).",
                        ),
                        opt_prop("grid", "boolean", "Draw chart grid lines (Chart; defaults to `true`)."),
                        opt_prop(
                            "interactive",
                            "boolean",
                            "Enable chart hover tooltips (Chart; defaults to `true`).",
                        ),
                        opt_prop(
                            "appear",
                            "boolean",
                            "Animate the chart in on first paint (Chart; defaults to `true`).",
                        ),
                        opt_prop(
                            "rows",
                            "readonly KitTableRow[]",
                            "Table rows: arrays of cells by column order or objects keyed by column key.",
                        ),
                        opt_prop("caption", "string", "Table caption shown below the rows."),
                        opt_prop(
                            "items",
                            "readonly KitTreeItem[]",
                            "Tree items (Tree; required). Item ids must be unique.",
                        ),
                        opt_prop(
                            "selected",
                            "string | null",
                            "Controlled selected Tree item id; `null` clears the selection (mutually exclusive with `defaultSelected`).",
                        ),
                        opt_prop(
                            "defaultSelected",
                            "string",
                            "Initial selected Tree item id for an uncontrolled tree.",
                        ),
                        opt_prop(
                            "multiple",
                            "boolean",
                            "Allow several Tree items to be selected (Tree; defaults to `false`).",
                        ),
                        opt_prop(
                            "language",
                            "string",
                            "Language name for syntax highlighting (CodeEditor, for example `rust`).",
                        ),
                        opt_prop(
                            "lineNumbers",
                            "boolean",
                            "Show code editor line numbers (CodeEditor; defaults to `true`).",
                        ),
                        opt_prop(
                            "panels",
                            "readonly KitDockPanel[]",
                            "Panel metadata (Dock; required). Each entry consumes one child as its body.",
                        ),
                        opt_prop(
                            "layout",
                            "KitDockLayout",
                            "Initial/controlled dock layout (Dock). Omit for a center tab group of every panel.",
                        ),
                        opt_prop(
                            "onClick",
                            "(event: ClickEvent, ctx: EventContext) => void",
                            "Click handler prop, equivalent to `.onClick()`.",
                        ),
                        opt_prop(
                            "onChange",
                            "(event: KitChangeEvent, ctx: EventContext) => void",
                            "Change handler prop, equivalent to `.onChange()`. Checkbox and Switch receive `{ checked }`; Select and Combobox receive `{ value }`; Popover receives `{ open }`; Grid receives `{ areas }`.",
                        ),
                        opt_prop(
                            "onResize",
                            "(event: KitResizeEvent, ctx: EventContext) => void",
                            "Resize handler prop for Resizable, equivalent to `.onResize()`.",
                        ),
                        opt_prop(
                            "onSelect",
                            "(event: KitTreeSelectEvent, ctx: EventContext) => void",
                            "Selection handler prop for Tree, equivalent to `.onSelect()`.",
                        ),
                        opt_prop(
                            "onToggle",
                            "(event: KitTreeToggleEvent, ctx: EventContext) => void",
                            "Expand/collapse handler prop for Tree, equivalent to `.onToggle()`.",
                        ),
                        opt_prop(
                            "onLayout",
                            "(event: KitDockLayoutEvent, ctx: EventContext) => void",
                            "Layout handler prop for Dock, equivalent to `.onLayout()`.",
                        ),
                        opt_prop(
                            "onConfirm",
                            "(event: EventContext) => void",
                            "Confirm handler prop for Dialog, equivalent to `.onConfirm()`.",
                        ),
                        opt_prop(
                            "onCancel",
                            "(event: EventContext) => void",
                            "Cancel handler prop for Dialog, equivalent to `.onCancel()`.",
                        ),
                        opt_prop(
                            "onClose",
                            "(event: EventContext) => void",
                            "Close handler prop for Dialog or Notification, equivalent to `.onClose()`.",
                        ),
                        opt_prop(
                            "onInput",
                            "(event: InputEvent, ctx: EventContext) => void",
                            "Input handler prop for Input, Textarea and CodeEditor, equivalent to `.onInput()`.",
                        ),
                        opt_prop(
                            "onSubmit",
                            "(event: InputEvent, ctx: EventContext) => void",
                            "Submit handler prop for Input and Textarea, equivalent to `.onSubmit()`.",
                        ),
                        opt_prop(
                            "onHover",
                            "(hovered: boolean, ctx: EventContext) => void",
                            "Hover handler prop, equivalent to `.onHover()`.",
                        ),
                        opt_prop(
                            "onKeyDown",
                            "(event: KeyDownEvent, ctx: EventContext) => void",
                            "Key-down handler prop, equivalent to `.onKeyDown()`.",
                        ),
                        opt_prop(
                            "onKeyUp",
                            "(event: KeyUpEvent, ctx: EventContext) => void",
                            "Key-up handler prop, equivalent to `.onKeyUp()`.",
                        ),
                        opt_prop(
                            "onFocus",
                            "(ctx: EventContext) => void",
                            "Focus handler prop, equivalent to `.onFocus()`.",
                        ),
                        opt_prop(
                            "onBlur",
                            "(ctx: EventContext) => void",
                            "Blur handler prop, equivalent to `.onBlur()`.",
                        ),
                        opt_prop(
                            "children",
                            "Child | readonly Child[]",
                            "Children to append, equivalent to `.child(...)`. Only `Popover` (popup content), `Resizable`, `Grid` and `Dock` (one body per panel, in order) accept children; other kit components reject them at render time.",
                        ),
                    ],
                    r###"Component props for `kit()`. Only the props the named component
understands are accepted; unknown component names and props are conversion
diagnostics. `options` values must be unique; a `Select` or `Combobox` sends
`{ value }` on `change` and is controlled by its `value` prop (omit it or pass
`null` for no selection). Overlay components (Tooltip, Popover, Dialog,
Notification) render a trigger button configured by `label`/`icon`/`variant`
etc. and open their overlay on click; only `Popover` accepts children, which
become its popup content. Composite components: `Chart` renders JSON `data`
(`kind` selects bar/line/area/pie/scatter/radar/radialBar/candlestick),
`Table` renders `columns` and `rows`, `Tree` renders nested `items` and is
controlled by `selected` or starts from `defaultSelected` (dispatching `select`
and `toggle`), `CodeEditor` is a multi-line code editor dispatching `input`
with the same `{ value, selection }` payload as `Input`, and `Dock` renders
`panels` with one child body per panel in `layout` (dispatching `layout` when
the user rearranges panels)."###,
                ),
                interface(
                    "Kit",
                    "",
                    &["InteractiveElement"],
                    &[
                        method(
                            "child",
                            "",
                            &[rest_param("children", "Child[]")],
                            "this",
                            "Append one or more children. Returns `this` for chaining.",
                        ),
                        method(
                            "children",
                            "",
                            &[param("children", "readonly Child[]")],
                            "this",
                            "Append an array of children.",
                        ),
                        method(
                            "prop",
                            "",
                            &[param("name", "string"), param("value", "unknown")],
                            "this",
                            "Set a component prop; `undefined` removes it.",
                        ),
                        method(
                            "onChange",
                            "",
                            &[param("handler", "(event: KitChangeEvent, ctx: EventContext) => void")],
                            "this",
                            "Called when a Checkbox, Switch, Select, Combobox, Popover or Grid reports a change.",
                        ),
                        method(
                            "onResize",
                            "",
                            &[param("handler", "(event: KitResizeEvent, ctx: EventContext) => void")],
                            "this",
                            "Called when a Resizable panel group changes panel sizes.",
                        ),
                        method(
                            "onSelect",
                            "",
                            &[param(
                                "handler",
                                "(event: KitTreeSelectEvent, ctx: EventContext) => void",
                            )],
                            "this",
                            "Called when a Tree item is selected or the selection is cleared.",
                        ),
                        method(
                            "onToggle",
                            "",
                            &[param(
                                "handler",
                                "(event: KitTreeToggleEvent, ctx: EventContext) => void",
                            )],
                            "this",
                            "Called when a Tree item expands or collapses.",
                        ),
                        method(
                            "onLayout",
                            "",
                            &[param(
                                "handler",
                                "(event: KitDockLayoutEvent, ctx: EventContext) => void",
                            )],
                            "this",
                            "Called when a Dock user rearranges, moves, closes or selects panels.",
                        ),
                        method(
                            "onConfirm",
                            "",
                            &[param("handler", "(event: EventContext) => void")],
                            "this",
                            "Called when a Dialog is confirmed.",
                        ),
                        method(
                            "onCancel",
                            "",
                            &[param("handler", "(event: EventContext) => void")],
                            "this",
                            "Called when a Dialog is canceled.",
                        ),
                        method(
                            "onClose",
                            "",
                            &[param("handler", "(event: EventContext) => void")],
                            "this",
                            "Called when a Dialog or Notification closes.",
                        ),
                        method(
                            "onInput",
                            "",
                            &[param("handler", "(event: InputEvent, ctx: EventContext) => void")],
                            "this",
                            "Called after user edits in an Input or Textarea.",
                        ),
                        method(
                            "onSubmit",
                            "",
                            &[param("handler", "(event: InputEvent, ctx: EventContext) => void")],
                            "this",
                            "Called when Enter is pressed in an Input, or Ctrl/Cmd+Enter in a Textarea.",
                        ),
                    ],
                    r###"A declarative gpui-kit component (`kit("Button", { label: "Save" })`).
Style and interaction methods behave like those of other elements. Controlled
controls (Checkbox, Switch) only change when the `change` handler writes the
requested `checked` back and re-renders; Input, Textarea and CodeEditor keep
their entity state across re-renders and realm reloads and dispatch
`input`/`submit` with the same `{value, selection}` payload as the native
`input()`. Composite components are `Chart`, `Table`, `Tree` (dispatches
`select`/`toggle`), `CodeEditor` (`language`, `lineNumbers`, `readonly`) and
`Dock` (dispatches `layout`).

```js
const [on, setOn] = useState(false);
const [name, setName] = useState("");
kit("Switch", { label: "Enabled", checked: on })
  .onChange((event) => setOn(event.checked));
kit("Input", { value: name, placeholder: "Your name" })
  .onInput((event) => setName(event.value));
```"###,
                ),
                function(
                    "kit",
                    "",
                    &[param("component", "KitComponent"), opt_param("props", "KitProps")],
                    "Kit",
                    "Create a gpui-kit component element (see `Kit`).",
                ),
                string_union(
                    "ListScrollStrategy",
                    &["top", "center", "bottom", "nearest"],
                    "Where `scrollListToItem` places the target item in the list viewport.",
                ),
                interface(
                    "ListScrollOptions",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "strategy",
                            "ListScrollStrategy",
                            "Placement of the target item; defaults to `\"nearest\"`.",
                        ),
                        opt_prop(
                            "offset",
                            "number",
                            "Number of items kept as a margin at the viewport edge.",
                        ),
                        opt_prop(
                            "strict",
                            "boolean",
                            "Always apply the strategy position, even when the item is already visible.",
                        ),
                    ],
                    r###"Options for `window.scrollListToItem`, mirroring GPUI's
`UniformListScrollHandle` methods. `offset` reserves that many items at the
viewport edge when applying the strategy."###,
                ),
                interface(
                    "ListDecorationInfo",
                    "",
                    &[],
                    &[
                        prop("visibleStart", "number", "First visible item index."),
                        prop("visibleEnd", "number", "One past the last visible item index."),
                        prop("bounds", "Bounds", "Content-space bounds passed to the decoration."),
                        prop(
                            "scrollOffset",
                            "Point",
                            "Current list scroll offset (negative when scrolled).",
                        ),
                        prop("itemHeight", "number", "Measured height of one row in pixels."),
                        prop("itemCount", "number", "Total number of items."),
                    ],
                    r###"Frame information passed to a `uniformList().decorate(...)` renderer,
mirroring GPUI's `UniformListDecoration::compute`. The decoration root is
laid out over the list's visible bounds; position overlays with `scrollOffset`
and `itemHeight`."###,
                ),
                interface(
                    "UniformList",
                    "",
                    &["InteractiveElement"],
                    &[
                        method(
                            "count",
                            "",
                            &[param("count", "number")],
                            "this",
                            "Number of items in the list.",
                        ),
                        method(
                            "renderItem",
                            "",
                            &[param("render", "(index: number, ctx: EventContext) => Child")],
                            "this",
                            "Render the item at `index` for the visible range; receives `{ app, window }`.",
                        ),
                        method(
                            "decorate",
                            "",
                            &[param(
                                "render",
                                "(info: ListDecorationInfo, ctx: EventContext) => Child",
                            )],
                            "this",
                            r###"Render a visual overlay over the visible list area on every frame,
mirroring GPUI's `UniformListDecoration`. The returned element is laid out
to the list bounds and painted after the visible items, so the root can hold
absolutely positioned children. The renderer runs during layout like
`renderItem`; use it for guides, separators or backgrounds, not interactive
content."###,
                        ),
                    ],
                    r###"A virtualized list of uniform-height items, backed by GPUI's
`uniform_list`. Only the visible range (plus the item used for measuring)
is rendered each frame; give the list a bounded height so GPUI can compute
the visible range.

`renderItem` runs during layout, not during the component render that
returned the list, so it must not call hooks directly: return elements or
`h(Component, props)` and let components own their state. A component
rendered for an item keeps its hook state while the item stays visible.

```js
uniformList()
  .id("rows")
  .h(240)
  .count(items.length)
  .renderItem((index, ctx) => h(Row, { item: items[index] }));
```"###,
                ),
                function(
                    "uniformList",
                    "",
                    &[],
                    "UniformList",
                    "A virtualized list of uniform-height items (see `UniformList`).",
                ),
                string_union("ObjectFit", &["cover", "contain", "fill", "none", "scale-down"], ""),
                interface(
                    "Img",
                    "",
                    &["InteractiveElement"],
                    &[
                        method("objectFit", "", &[param("fit", "ObjectFit")], "this", ""),
                        method(
                            "externalPath",
                            "",
                            &[param("path", "string")],
                            "this",
                            "Load an image from a path on disk instead of the snapshot asset store.",
                        ),
                        method(
                            "data",
                            "",
                            &[param("data", "Uint8Array"), opt_param("mimeType", "string")],
                            "this",
                            r###"Render inline image bytes (for example a downloaded image). The format
is taken from `mimeType` when given, otherwise sniffed from the bytes."###,
                        ),
                    ],
                    "",
                ),
                interface(
                    "Svg",
                    "",
                    &["Element"],
                    &[
                        method("path", "", &[param("path", "string")], "this", ""),
                        method(
                            "externalPath",
                            "",
                            &[param("path", "string")],
                            "this",
                            "Load an SVG from a path on disk instead of the embedded asset store.",
                        ),
                        method(
                            "data",
                            "",
                            &[param("data", "Uint8Array")],
                            "this",
                            "Render inline SVG bytes (for example `assets.read(\"icon.svg\")`).",
                        ),
                    ],
                    "",
                ),
                interface(
                    "Path",
                    "",
                    &[],
                    &[],
                    "An opaque GPUI path produced by `path().build()`.",
                ),
                interface(
                    "PathBuilder",
                    "",
                    &[],
                    &[
                        method("moveTo", "", &[param("x", "Pixels"), param("y", "Pixels")], "this", ""),
                        method("lineTo", "", &[param("x", "Pixels"), param("y", "Pixels")], "this", ""),
                        method(
                            "curveTo",
                            "",
                            &[
                                param("toX", "Pixels"),
                                param("toY", "Pixels"),
                                param("ctrlX", "Pixels"),
                                param("ctrlY", "Pixels"),
                            ],
                            "this",
                            "Quadratic Bézier: end point first, control point second (as in GPUI's `curve_to`).",
                        ),
                        method(
                            "cubicBezierTo",
                            "",
                            &[
                                param("toX", "Pixels"),
                                param("toY", "Pixels"),
                                param("ctrl1X", "Pixels"),
                                param("ctrl1Y", "Pixels"),
                                param("ctrl2X", "Pixels"),
                                param("ctrl2Y", "Pixels"),
                            ],
                            "this",
                            "",
                        ),
                        method("close", "", &[], "this", ""),
                        method("build", "", &[], "Path", ""),
                    ],
                    "",
                ),
                function("path", "", &[], "PathBuilder", ""),
                interface(
                    "BorderWidths",
                    "",
                    &[],
                    &[
                        opt_prop("top", "Pixels", ""),
                        opt_prop("right", "Pixels", ""),
                        opt_prop("bottom", "Pixels", ""),
                        opt_prop("left", "Pixels", ""),
                    ],
                    "",
                ),
                interface(
                    "CornerRadii",
                    "",
                    &[],
                    &[
                        opt_prop("topLeft", "Pixels", ""),
                        opt_prop("topRight", "Pixels", ""),
                        opt_prop("bottomRight", "Pixels", ""),
                        opt_prop("bottomLeft", "Pixels", ""),
                    ],
                    "",
                ),
                interface(
                    "RectStyle",
                    "",
                    &[],
                    &[
                        opt_prop("background", "Color", ""),
                        opt_prop("borderColor", "Color", ""),
                        opt_prop("borderWidths", "Pixels | BorderWidths", ""),
                        opt_prop("cornerRadii", "Pixels | CornerRadii", ""),
                    ],
                    "",
                ),
                interface(
                    "Painter",
                    "",
                    &[],
                    &[
                        method(
                            "paintRect",
                            "",
                            &[param("bounds", "Bounds"), param("style", "RectStyle")],
                            "void",
                            "",
                        ),
                        method(
                            "paintPath",
                            "",
                            &[
                                param("bounds", "Bounds"),
                                param("path", "Path"),
                                param("color", "Color"),
                            ],
                            "void",
                            "",
                        ),
                    ],
                    r###"The low-level painter handed to a canvas `paint` callback. Canvas bounds
and path coordinates are in window coordinates, matching GPUI's paint API."###,
                ),
                interface(
                    "CanvasOptions",
                    "",
                    &[],
                    &[method(
                        "paint",
                        "",
                        &[
                            param("bounds", "Bounds"),
                            param("painter", "Painter"),
                            param("ctx", "EventContext"),
                        ],
                        "void",
                        r###"Called whenever the canvas is painted. Avoid allocating heavily here;
this runs inside GPUI's paint pass."###,
                    )],
                    "",
                ),
                interface("Canvas", "", &["Element"], &[], ""),
                interface(
                    "DomView",
                    "",
                    &["Element"],
                    &[],
                    r###"The DOM/CSS document root element returned by `domView()` (ADR 030). It is a
leaf that fills the window: the document painted by GPUI is owned by the
`"korvid/dom"` module. It takes no style, events or children (the descriptor
converter rejects them); style and listen on the DOM document instead."###,
                ),
                interface(
                    "Modifiers",
                    "",
                    &[],
                    &[
                        prop("alt", "boolean", ""),
                        prop("control", "boolean", ""),
                        prop("shift", "boolean", ""),
                        prop("platform", "boolean", ""),
                        prop("function", "boolean", ""),
                    ],
                    "",
                ),
                string_union("MouseButton", &["left", "right", "middle", "back", "forward"], ""),
                interface(
                    "ClickEvent",
                    "",
                    &[],
                    &[
                        prop("button", "MouseButton", ""),
                        prop(
                            "position",
                            "Point",
                            "Position in window coordinates, in logical pixels.",
                        ),
                        prop("modifiers", "Modifiers", ""),
                        prop("clickCount", "number", ""),
                    ],
                    "",
                ),
                interface(
                    "MouseButtonEvent",
                    "",
                    &[],
                    &[
                        prop("button", "MouseButton", ""),
                        prop("position", "Point", ""),
                        prop("modifiers", "Modifiers", ""),
                    ],
                    "",
                ),
                interface(
                    "MouseMoveEvent",
                    "",
                    &[],
                    &[
                        prop("position", "Point", ""),
                        prop("pressedButton", "MouseButton | null", ""),
                        prop("modifiers", "Modifiers", ""),
                    ],
                    "",
                ),
                interface(
                    "ScrollEvent",
                    "",
                    &[],
                    &[
                        prop("position", "Point", ""),
                        prop("deltaX", "number", ""),
                        prop("deltaY", "number", ""),
                        prop("modifiers", "Modifiers", ""),
                    ],
                    "",
                ),
                interface(
                    "KeyDownEvent",
                    "",
                    &[],
                    &[
                        prop(
                            "key",
                            "string",
                            "The key name GPUI reports for the keystroke, e.g. `\"enter\"`, `\"a\"`, `\"escape\"`.",
                        ),
                        prop("modifiers", "Modifiers", ""),
                        prop("isHeld", "boolean", ""),
                        prop(
                            "character",
                            "string | null",
                            "The text the keystroke produces, when the platform provides one.",
                        ),
                    ],
                    "",
                ),
                interface(
                    "KeyUpEvent",
                    "",
                    &[],
                    &[prop("key", "string", ""), prop("modifiers", "Modifiers", "")],
                    "",
                ),
                interface(
                    "A11yTextPosition",
                    "",
                    &[],
                    &[prop("node", "number", ""), prop("characterIndex", "number", "")],
                    "A position in a text run reported with a text selection action.",
                ),
                interface(
                    "A11yTextSelection",
                    "",
                    &[],
                    &[
                        prop("anchor", "A11yTextPosition", ""),
                        prop("focus", "A11yTextPosition", ""),
                    ],
                    "",
                ),
                interface(
                    "A11yActionData",
                    "",
                    &[],
                    &[
                        opt_prop("customAction", "number", "Payload of `customAction`."),
                        opt_prop("value", "string", "Payload of actions that replace or set a value."),
                        opt_prop("numericValue", "number", "Payload of numeric value actions."),
                        opt_prop("scrollUnit", "\"item\" | \"page\"", "Scroll unit for scroll actions."),
                        opt_prop(
                            "scrollHint",
                            "\"topLeft\" | \"bottomRight\" | \"topEdge\" | \"bottomEdge\" | \"leftEdge\" | \"rightEdge\"",
                            "Optional target placement for `scrollIntoView`.",
                        ),
                        opt_prop("scrollToPoint", "Point", "Target for `scrollToPoint`."),
                        opt_prop("setScrollOffset", "Point", "Offset for `setScrollOffset`."),
                        opt_prop(
                            "setTextSelection",
                            "A11yTextSelection",
                            "Selection for `setTextSelection`.",
                        ),
                    ],
                    "Action data supplied by the assistive client; the field matches the requested action.",
                ),
                interface(
                    "A11yActionEvent",
                    "",
                    &[],
                    &[
                        prop("action", "A11yAction", ""),
                        prop("data", "A11yActionData | null", ""),
                    ],
                    "",
                ),
                interface(
                    "EventContext",
                    "",
                    &[],
                    &[ro_prop("app", "App", ""), ro_prop("window", "Window", "")],
                    r###"Handed to every event handler. `app` and `window` are handles for the
current GPUI app and the window that delivered the event. Handlers run
synchronously on the UI thread; state setters and `Entity` updates
schedule a re-render automatically."###,
                ),
                string_union("WindowBackground", &["opaque", "transparent", "blurred"], ""),
                interface(
                    "WindowTitlebarOptions",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "transparent",
                            "boolean",
                            "Hide the native titlebar so the app can draw its own (macOS and Windows).",
                        ),
                        opt_prop(
                            "trafficLightPosition",
                            "Point",
                            "Where the macOS traffic light buttons sit, in pixels.",
                        ),
                    ],
                    "",
                ),
                interface(
                    "WindowOptions",
                    "",
                    &[],
                    &[
                        opt_prop("title", "string", ""),
                        opt_prop("width", "Pixels", "Window size in logical pixels. Defaults to 800×600."),
                        opt_prop("height", "Pixels", ""),
                        opt_prop(
                            "x",
                            "Pixels",
                            "Top-left position in logical pixels. Omit to center the window.",
                        ),
                        opt_prop("y", "Pixels", ""),
                        opt_prop(
                            "centered",
                            "boolean",
                            "Open at the center of the active display (the default when no position is given).",
                        ),
                        opt_prop("maximized", "boolean", ""),
                        opt_prop("fullscreen", "boolean", ""),
                        opt_prop("resizable", "boolean", ""),
                        opt_prop("movable", "boolean", ""),
                        opt_prop("minimizable", "boolean", ""),
                        opt_prop(
                            "focus",
                            "boolean",
                            "Whether the window takes focus when created (default `true`).",
                        ),
                        opt_prop(
                            "show",
                            "boolean",
                            "Whether the window is shown when created (default `true`).",
                        ),
                        opt_prop("kind", "\"normal\" | \"popup\"", ""),
                        opt_prop("background", "WindowBackground", ""),
                        opt_prop("titlebar", "WindowTitlebarOptions", ""),
                        opt_prop("minSize", "Size", ""),
                        opt_prop(
                            "appId",
                            "string",
                            "Linux/desktop application identifier used to group windows.",
                        ),
                    ],
                    "",
                ),
                interface(
                    "Clipboard",
                    "",
                    &[],
                    &[
                        method(
                            "readText",
                            "",
                            &[],
                            "string | null",
                            r###"The clipboard text as of the start of the current JS turn. The host
snapshots the platform clipboard before each render and event/timer
dispatch; returns `null` when the clipboard holds no text."###,
                        ),
                        method(
                            "writeText",
                            "",
                            &[param("text", "string")],
                            "void",
                            r###"Write text to the clipboard once the current JS turn finishes. A later
`readText()` in the same turn already sees the new text."###,
                        ),
                    ],
                    "",
                ),
                interface(
                    "Window",
                    "",
                    &[],
                    &[
                        ro_prop("id", "number", "Stable application-level id for this window."),
                        ro_prop("title", "string", ""),
                        ro_prop("bounds", "Bounds", ""),
                        ro_prop("viewportSize", "Size", ""),
                        ro_prop("isActive", "boolean", ""),
                        method("setTitle", "", &[param("title", "string")], "void", ""),
                        method("close", "", &[], "void", ""),
                        method(
                            "refresh",
                            "",
                            &[],
                            "void",
                            "Request a redraw of the window's current element tree.",
                        ),
                        method("activate", "", &[], "void", "Bring the window to the front."),
                        method(
                            "focus",
                            "",
                            &[param("elementId", "string")],
                            "void",
                            r###"Focus an element by its explicit `id`. The element must have been marked
focusable with `.focusable()`."###,
                        ),
                        method(
                            "elementBounds",
                            "",
                            &[param("elementId", "string")],
                            "Bounds | null",
                            r###"The last laid-out bounds of an element in window coordinates, or `null`
when the element has not been laid out yet (or is not in the current tree).
Bounds come from the most recent GPUI prepaint, so a newly mounted element
is visible after the next frame; use `measure()` for a callback after layout."###,
                        ),
                        method(
                            "measure",
                            "",
                            &[
                                param("elementId", "string"),
                                param("callback", "(bounds: Bounds | null) => void"),
                            ],
                            "void",
                            r###"Invoke `callback` once after the next layout pass with the element's
bounds in window coordinates, or `null` if the element is not laid out. In
hosts without a layout pass (headless tests) the callback runs immediately
with the last known bounds (usually `null`)."###,
                        ),
                        method(
                            "scrollListToItem",
                            "",
                            &[
                                param("elementId", "string"),
                                param("index", "number"),
                                opt_param("options", "ListScrollOptions"),
                            ],
                            "void",
                            r###"Scroll the `uniformList` with the given element `id` so item
`index` is visible. The list must have been rendered at least once. Uses
the strategy (default `\"nearest\"`), optional item margin and strict mode
from `options`, matching GPUI's `UniformListScrollHandle`. In hosts without
a layout pass (headless tests) the request is a no-op."###,
                        ),
                    ],
                    r###"A handle to a window, returned by `App.openWindow`. Methods talk to the
GPUI window through its handle; they remain valid until the window closes.
Read-only state (title, bounds, viewportSize, isActive) reflects the most
recent render or window action."###,
                ),
                interface(
                    "App",
                    "",
                    &[],
                    &[
                        method(
                            "openWindow",
                            "",
                            &[param("options", "WindowOptions"), param("component", "Component")],
                            "Promise<Window>",
                            r###"Open a window whose root view is `component`. The returned promise
resolves once GPUI has created the window (GPUI's `open_window` is
asynchronous); the component's first render runs after that."###,
                        ),
                        method("quit", "", &[], "void", "Quit the application and its event loop."),
                        method("activate", "", &[opt_param("ignoringOtherApps", "boolean")], "void", ""),
                        method("activeWindow", "", &[], "Window | null", ""),
                        method("windows", "", &[], "Window[]", ""),
                        ro_prop("clipboard", "Clipboard", ""),
                    ],
                    "The application context passed to the entry module's `main(app)` export.",
                ),
                type_alias(
                    "AppMain",
                    "",
                    "(app: App) => void | Promise<void>",
                    r###"The shape of a Korvid app's entry module: `export default function main(app)`.
The runner calls it once inside GPUI's launch callback. If it returns a
promise, rejections are logged."###,
                ),
                interface(
                    "Props",
                    "",
                    &[],
                    &[opt_prop("children", "Child", ""), opt_prop("key", "Key", "")],
                    "Props every component receives in addition to its own fields.",
                ),
                type_alias(
                    "Component",
                    "<P",
                    "{}> = (props: P & { children?: Child }) => Child",
                    "A component: a plain function rendered by the runtime.",
                ),
                function(
                    "h",
                    "<P extends object = {}>",
                    &[
                        param("component", "Component<P>"),
                        opt_param("props", "(P & { key?: Key }) | null"),
                        rest_param("children", "Child[]"),
                    ],
                    "Element",
                    r###"Create a component element. This is the composition primitive (and the
shape a future JSX transform would target); it gives the component its own
hook and state identity rather than calling it inline.

```js
div().child(h(Label, { text: "hello" }))
```

Extra arguments become `props.children`; a `key` prop is consumed by the
renderer for sibling reconciliation and is not passed to the component."###,
                ),
                type_alias("SetState", "<T>", "(next: T | ((previous: T) => T)) => void", ""),
                type_alias("Dispatch", "<A>", "(action: A) => void", ""),
                interface("RefObject", "<T>", &[], &[prop("current", "T", "")], ""),
                type_alias(
                    "Effect",
                    "",
                    "() => void | (() => void)",
                    "An effect callback; may return a cleanup function.",
                ),
                function(
                    "useState",
                    "<T>",
                    &[param("initial", "T | (() => T)")],
                    "[T, SetState<T>]",
                    "Local component state. The setter schedules a re-render of the window.",
                ),
                function(
                    "useReducer",
                    "<S, A>",
                    &[
                        param("reducer", "(state: S, action: A) => S"),
                        param("initialState", "S"),
                    ],
                    "[S, Dispatch<A>]",
                    "Reducer form of `useState` for state machines and action-based updates.",
                ),
                function(
                    "useRef",
                    "<T>",
                    &[param("initial", "T")],
                    "RefObject<T>",
                    "A mutable box that survives renders without causing one.",
                ),
                function(
                    "useMemo",
                    "<T>",
                    &[param("factory", "() => T"), param("deps", "readonly unknown[]")],
                    "T",
                    "Recompute `factory` only when `deps` change (shallow comparison).",
                ),
                function(
                    "useCallback",
                    "<T extends (...args: any[]) => any>",
                    &[param("callback", "T"), param("deps", "readonly unknown[]")],
                    "T",
                    "A stable function identity that updates when `deps` change.",
                ),
                function(
                    "useEffect",
                    "",
                    &[param("effect", "Effect"), opt_param("deps", "readonly unknown[]")],
                    "void",
                    r###"Run `effect` after the render commits. With `deps`, re-run only when they
change; without `deps`, run after every render. A returned cleanup runs
before the next run and when the component unmounts."###,
                ),
                interface(
                    "ContextProviderProps",
                    "<T>",
                    &[],
                    &[prop("value", "T", ""), opt_prop("children", "Child", "")],
                    "",
                ),
                interface(
                    "Context",
                    "<T>",
                    &[],
                    &[
                        ro_prop("Provider", "Component<ContextProviderProps<T>>", ""),
                        ro_prop("defaultValue", "T", ""),
                    ],
                    "Created by `createContext`. Render its `Provider` through `h()`.",
                ),
                function("createContext", "<T>", &[param("defaultValue", "T")], "Context<T>", ""),
                function("useContext", "<T>", &[param("context", "Context<T>")], "T", ""),
                function(
                    "useApp",
                    "",
                    &[],
                    "App",
                    "The app and window handles for the component currently rendering.",
                ),
                function("useWindow", "", &[], "Window", ""),
                interface(
                    "Entity",
                    "<T>",
                    &[],
                    &[
                        method("get", "", &[], "T", ""),
                        method(
                            "set",
                            "",
                            &[param("next", "T | ((previous: T) => T)")],
                            "void",
                            "Replace the value (or compute the next from the previous).",
                        ),
                        method(
                            "update",
                            "",
                            &[param("updater", "(current: T) => T | void")],
                            "void",
                            "Mutate in place; a returned value replaces the stored value.",
                        ),
                        method(
                            "subscribe",
                            "",
                            &[param("listener", "(value: T) => void")],
                            "() => void",
                            "Low-level change notification. Returns an unsubscribe function.",
                        ),
                    ],
                    r###"A shared, observable value cell, modelled on GPUI's `Entity<T>`: it lives
outside any one component and can be passed through props or closure.

Reading `entity.get()` while a component renders subscribes that component
to the entity; `set`/`update` then schedules a re-render of every window
that read it. Reading outside a render is an untracked snapshot."###,
                ),
                interface(
                    "EntityOptions",
                    "",
                    &[],
                    &[opt_prop(
                        "key",
                        "string",
                        r###"Stable key for state-preserving development reload. A keyed entity restores
its value across realm reloads; an unkeyed entity resets. Keys must be unique
within a realm and are intended for module-scope entities."###,
                    )],
                    "Options for `createEntity`.",
                ),
                function(
                    "createEntity",
                    "<T>",
                    &[param("initial", "T"), opt_param("options", "EntityOptions")],
                    "Entity<T>",
                    r###"Create a shared entity. Pass `{ key }` to preserve its value across
development reloads; the key must be unique in the realm."###,
                ),
                interface(
                    "Assets",
                    "",
                    &[],
                    &[
                        method(
                            "read",
                            "",
                            &[param("path", "string")],
                            "Uint8Array",
                            "Raw bytes; throws if the path is not in the snapshot.",
                        ),
                        method(
                            "readText",
                            "",
                            &[param("path", "string")],
                            "string",
                            "UTF-8 text; throws if missing or not valid UTF-8.",
                        ),
                        method("has", "", &[param("path", "string")], "boolean", ""),
                        method("list", "", &[], "string[]", "All bundled logical paths, sorted."),
                    ],
                    r###"Read-only access to the files bundled into the snapshot (sources, JSON,
WebAssembly modules, images, fonts and any other declared assets), keyed
by project-relative logical path with forward slashes."###,
                ),
                constant("assets", "Assets", ""),
                function(
                    "div",
                    "",
                    &[],
                    "Div",
                    "A flex container with default `display: flex`; the base layout element.",
                ),
                function("hFlex", "", &[], "Div", "`div()` with `.flex().flexRow()` applied."),
                function("vFlex", "", &[], "Div", "`div()` with `.flex().flexCol()` applied."),
                function(
                    "text",
                    "",
                    &[param("content", "string | number")],
                    "Text",
                    "A styled text element. Equivalent to a `div` containing only `content`.",
                ),
                function(
                    "img",
                    "",
                    &[opt_param("path", "string")],
                    "Img",
                    r###"An image from the snapshot asset store (e.g. `img("assets/logo.png")`).
Omit the path to build the source with `externalPath()` or `data()` instead."###,
                ),
                function(
                    "svg",
                    "",
                    &[opt_param("path", "string")],
                    "Svg",
                    r###"An SVG from the snapshot asset store (e.g. `svg("icons/check.svg")`).
The path argument is the same logical asset path `assets.read` accepts.
Omit it to build the source with `externalPath()` or `data()` instead."###,
                ),
                function(
                    "canvas",
                    "",
                    &[param("options", "CanvasOptions")],
                    "Canvas",
                    r###"A custom-painted element. Wrap it in a `div()` if it needs pointer or key
    events; GPUI's canvas is a paint-only primitive."###,
                ),
                function(
                    "domView",
                    "",
                    &[],
                    "DomView",
                    r###"The DOM/CSS document root element (ADR 030), re-exported by
`"korvid/dom"` as `domView`. It fills the window and paints the document from
`"korvid/dom"`; importing `"korvid/dom"` is required. A window component that
returns it shows the rendered DOM document."###,
                ),
            ],
        ),
        module(
            "korvid/test",
            &[
                import(&["AccessibilityProps", "Component"], "korvid"),
                interface(
                    "RenderNode",
                    "",
                    &[],
                    &[
                        prop("type", "string", ""),
                        prop("path", "string", ""),
                        prop(
                            "id",
                            "string",
                            "Explicit element id, or the tree path when no id was set.",
                        ),
                        prop("style", "Record<string, unknown>", ""),
                        prop("events", "Record<string, number>", "Event name to handler id."),
                        prop("children", "(RenderNode | string)[]", ""),
                        opt_prop("props", "Record<string, unknown>", ""),
                        opt_prop("focusable", "number", ""),
                        opt_prop("group", "string", ""),
                        opt_prop("states", "Record<string, unknown>", ""),
                        opt_prop("accessibility", "AccessibilityProps", ""),
                    ],
                    r###"The headless test renderer used by `*.test.js` / `*.test.mjs` modules run
with `korvid test`. It runs the real Slag host and the `"korvid"` prelude
without a GPUI window: `render(Component)` mounts a component in an
isolated test window and returns its element tree; `dispatch(node, "click")`
invokes a handler and re-renders.

Plain JSON description of a rendered element (the converter's input)."###,
                ),
                interface(
                    "TestNode",
                    "",
                    &["RenderNode"],
                    &[
                        prop("children", "(TestNode | string)[]", ""),
                        ro_prop("text", "string", "Concatenated text of this element's subtree."),
                        method(
                            "find",
                            "",
                            &[param("id", "string")],
                            "TestNode | null",
                            "Find the first element with this id (or path) in this subtree.",
                        ),
                    ],
                    "A rendered element node with tree queries and text access.",
                ),
                interface(
                    "TestView",
                    "",
                    &[],
                    &[
                        method("root", "", &[], "TestNode", "Re-render and return the root node."),
                        method(
                            "find",
                            "",
                            &[param("id", "string")],
                            "TestNode | null",
                            "Re-render and find the first element with this id (or path).",
                        ),
                        method(
                            "text",
                            "",
                            &[],
                            "string",
                            "Re-render and return the root's concatenated text.",
                        ),
                        method(
                            "json",
                            "",
                            &[],
                            "RenderNode",
                            "Re-render and return a fresh JSON descriptor of the tree.",
                        ),
                        method(
                            "materializeList",
                            "",
                            &[
                                param("id", "string"),
                                opt_param("start", "number"),
                                opt_param("end", "number"),
                            ],
                            "TestNode[]",
                            r###"Render and return the virtualized items of the `uniformList` with the given
id, in document order. Defaults to the whole list (`0..count`); pass `start`
and `end` to render a slice. Items run the same `renderItem` callback and
item paths as a real list, so components keep their hooks between
materializations and nodes respond to `find`/`text`; `dispatch` works on
materialized nodes too."###,
                        ),
                    ],
                    r###"A component mounted in a headless test window. Queries re-render first so
state changes made outside event handlers are visible too."###,
                ),
                interface(
                    "Matchers",
                    "<T>",
                    &[],
                    &[
                        method("toBe", "", &[param("expected", "T")], "void", ""),
                        method("toEqual", "", &[param("expected", "T")], "void", ""),
                        method("toContain", "", &[param("expected", "unknown")], "void", ""),
                        method("toMatch", "", &[param("pattern", "string | RegExp")], "void", ""),
                        method("toBeTruthy", "", &[], "void", ""),
                        method("toBeFalsy", "", &[], "void", ""),
                        method("toBeNull", "", &[], "void", ""),
                        method("toBeUndefined", "", &[], "void", ""),
                        method("toBeDefined", "", &[], "void", ""),
                    ],
                    "Comparators returned by `expect`; every matcher throws on failure.",
                ),
                interface(
                    "Expectation",
                    "<T>",
                    &["Matchers<T>"],
                    &[ro_prop("not", "Matchers<T>", "")],
                    "",
                ),
                function(
                    "expect",
                    "<T>",
                    &[param("actual", "T")],
                    "Expectation<T>",
                    "Assert on a value; failure messages include both values.",
                ),
                function(
                    "test",
                    "",
                    &[param("name", "string"), param("fn", "() => void | Promise<void>")],
                    "void",
                    "Register a test in the current `*.test.js` / `*.test.mjs` module.",
                ),
                function(
                    "render",
                    "<P extends object = {}>",
                    &[param("component", "Component<P>"), opt_param("props", "P")],
                    "TestView",
                    "Mount `component` in an isolated test window and settle its effects.",
                ),
                function(
                    "dispatch",
                    "",
                    &[
                        param("node", "TestNode"),
                        param("event", "string"),
                        opt_param("payload", "unknown"),
                    ],
                    "TestView",
                    r###"Invoke the `event` handler recorded on `node` (an element from `render()`
or `find()`), run the effects it queues and re-render. Without `payload`,
the contract-shaped default payload for the event is used (a primary click
for `"click"`). Throws when the element has no handler for the event."###,
                ),
            ],
        ),
        module(
            "korvid/react",
            &[
                import(&["App", "Component", "Key", "Window", "WindowOptions"], "korvid"),
                type_alias(
                    "ClientRect",
                    "",
                    "{ x: number; y: number; left: number; top: number; width: number; height: number; right: number; bottom: number }",
                    "Axis-aligned bounds in window coordinates, matching `getBoundingClientRect()`.",
                ),
                interface(
                    "ReactHostNode",
                    "",
                    &[],
                    &[
                        ro_prop("type", "string", "The Korvid host element type (`div`, `text`, ...)."),
                        ro_prop("id", "string", "The explicit id prop, or an empty string."),
                        method(
                            "getBoundingClientRect",
                            "",
                            &[],
                            "ClientRect",
                            r###"The element's last laid-out bounds in window coordinates. Reports zeros
when the element has not been laid out (including headless tests)."###,
                        ),
                        method(
                            "measure",
                            "",
                            &[param(
                                "callback",
                                "(x: number, y: number, width: number, height: number, pageX: number, pageY: number) => void",
                            )],
                            "void",
                            r###"React Native-style measurement callback after the next layout pass.
`pageX`/`pageY` equal `x`/`y` (window coordinates); unavailable layouts report
zeros."###,
                        ),
                        method(
                            "measureInWindow",
                            "",
                            &[param(
                                "callback",
                                "(x: number, y: number, width: number, height: number) => void",
                            )],
                            "void",
                            "React Native-style callback after the next layout pass with window-relative bounds.",
                        ),
                    ],
                    r###"The public instance React refs receive for a Korvid host element. It is also
the container type accepted by `ReactRenderer.createPortal()`."###,
                ),
                type_alias(
                    "ReactHostConfig",
                    "",
                    "Record<string, unknown>",
                    r###"The mutation-mode `react-reconciler` host config for Korvid's descriptor
tree. Pass it to a `react-reconciler` factory; the adapter has no React
dependency of its own."###,
                ),
                function(
                    "createHostConfig",
                    "",
                    &[],
                    "ReactHostConfig",
                    "Build the mutation-mode host config for a react-reconciler factory.",
                ),
                interface(
                    "ReactRenderer",
                    "",
                    &[],
                    &[
                        ro_prop("reconciler", "unknown", "The reconciler returned by the factory."),
                        method(
                            "component",
                            "",
                            &[param("element", "unknown")],
                            "Component",
                            r###"Wrap a React element as a Korvid window component. Pass it to
`app.openWindow(options, component)` or `render(component)` in tests."###,
                        ),
                        method(
                            "openWindow",
                            "",
                            &[
                                param("app", "App"),
                                param("options", "WindowOptions"),
                                param("element", "unknown"),
                            ],
                            "Promise<Window>",
                            "Open a Korvid window whose renderer is a React root for `element`.",
                        ),
                        method(
                            "flushSync",
                            "<T>",
                            &[param("callback", "() => T")],
                            "T",
                            r###"Run `callback` and flush the React updates it schedules synchronously
(`reconciler.flushSyncFromReconciler`)."###,
                        ),
                        method(
                            "createPortal",
                            "",
                            &[
                                param("children", "unknown"),
                                param("container", "ReactHostNode"),
                                opt_param("key", "Key"),
                            ],
                            "unknown",
                            r###"Create a React portal rendered into an existing Korvid host element
(ref current). The target element must be mounted in the same window tree; its
normal style decides how the portal content is presented (for example an
`absolute` + `inset: 0` element for an overlay). Portal events bubble through
the target element's host ancestors."###,
                        ),
                        method(
                            "injectIntoDevTools",
                            "",
                            &[],
                            "boolean",
                            r###"Inject this reconciler into `globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__`
when a React DevTools-compatible hook is installed. The adapter also tries
this automatically before rendering a window; returns `true` once the
reconciler has been injected."###,
                        ),
                    ],
                    r###"A react-reconciler instance bound to Korvid's host config. It keeps one
React root per Korvid window, notifies the window after commits, flushes
passive effects after renders and unmounts roots when a window closes."###,
                ),
                interface(
                    "ReactFastRefresh",
                    "",
                    &[],
                    &[
                        method(
                            "injectIntoGlobalHook",
                            "",
                            &[param("globalObject", "typeof globalThis")],
                            "void",
                            r###"Install the React Fast Refresh DevTools hook on `globalObject` before any
renderer calls `injectIntoDevTools()`."###,
                        ),
                        method(
                            "performReactRefresh",
                            "",
                            &[],
                            "boolean",
                            r###"Re-evaluate updated component families on the live reconciler roots."###,
                        ),
                    ],
                    r###"The `react-refresh/runtime` surface the adapter drives when its
`fastRefresh` option is set."###,
                ),
                interface(
                    "ReactRendererOptions",
                    "",
                    &[],
                    &[opt_prop(
                        "fastRefresh",
                        "ReactFastRefresh",
                        r###"Install the React Fast Refresh runtime hooks and register the prelude
hot-apply handler. Requires the development React build and the app's
refresh preamble; omit it for production bundles."###,
                    )],
                    "Optional settings for `createReactRenderer()`.",
                ),
                function(
                    "createReactRenderer",
                    "",
                    &[
                        param("reconcilerFactory", "(hostConfig: ReactHostConfig) => unknown"),
                        opt_param("options", "ReactRendererOptions"),
                    ],
                    "ReactRenderer",
                    r###"Create a Korvid React renderer from a `react-reconciler` factory (for
example the bundled `Reconciler` default export), optionally with a Fast
Refresh runtime for development hot replacement."###,
                ),
            ],
        ),
        module(
            "korvid/kit",
            &[
                import(&["Kit", "KitComponent", "KitProps"], "korvid"),
                string_union(
                    "ThemeMode",
                    &["light", "dark", "system"],
                    r###"Requested appearance. `"system"` follows the platform window appearance."###,
                ),
                string_union(
                    "ResolvedThemeMode",
                    &["light", "dark"],
                    r###"Appearance after resolving `"system"` from the platform."###,
                ),
                string_union(
                    "ScrollbarMode",
                    &["scrolling", "hover", "always"],
                    r###"When GPUI scrollbars (overflow containers and `uniformList`) are visible."###,
                ),
                interface(
                    "ThemeColorsInput",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "background",
                            "string",
                            "Canvas background (`#rgb`, `#rrggbb` or `#rrggbbaa`).",
                        ),
                        opt_prop("foreground", "string", "Default text colour."),
                        opt_prop("border", "string", "Default border colour."),
                        opt_prop(
                            "surface",
                            "string",
                            "Raised/group surface colour (maps to the component `muted` token).",
                        ),
                    ],
                    "Optional colour overrides for the component theme.",
                ),
                interface(
                    "ThemeColors",
                    "",
                    &[],
                    &[
                        ro_prop("background", "string", "Effective canvas background."),
                        ro_prop("foreground", "string", "Effective default text colour."),
                        ro_prop("border", "string", "Effective default border colour."),
                        ro_prop("surface", "string", "Effective raised surface colour."),
                    ],
                    "Effective theme colours, as hex strings.",
                ),
                interface(
                    "ThemeInput",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "mode",
                            "ThemeMode",
                            "Appearance mode. `system` follows the platform window appearance.",
                        ),
                        opt_prop("accent", "string", "Accent/primary colour as a hex string."),
                        opt_prop("radius", "number", "Base corner radius in pixels."),
                        opt_prop("colors", "ThemeColorsInput", "Colour overrides."),
                        opt_prop("scrollbar", "ScrollbarMode", "Scrollbar visibility mode."),
                    ],
                    r###"A partial theme update passed to `setTheme`. Omitted fields keep their previous
value, so a later call can change only the scrollbar mode or one colour."###,
                ),
                interface(
                    "Theme",
                    "",
                    &[],
                    &[
                        ro_prop(
                            "mode",
                            "ResolvedThemeMode",
                            "The effective appearance (system resolved).",
                        ),
                        ro_prop("accent", "string", "Effective accent/primary colour."),
                        ro_prop("radius", "number", "Effective base corner radius in pixels."),
                        ro_prop("colors", "ThemeColors", "Effective colours."),
                        ro_prop("scrollbar", "ScrollbarMode", "Effective scrollbar visibility mode."),
                    ],
                    r###"The effective gpui-kit theme. Use it to style raw `korvid` elements with the
same palette the component layer uses."###,
                ),
                function(
                    "setTheme",
                    "",
                    &[param("theme", "ThemeInput")],
                    "Theme",
                    r###"Update the gpui-kit theme and return the effective theme. Listeners
registered with `onThemeChange` are notified synchronously. Throws on unknown
fields or invalid colours/modes."###,
                ),
                function("getTheme", "", &[], "Theme", "Return the current effective theme."),
                function(
                    "onThemeChange",
                    "",
                    &[param("listener", "(theme: Theme) => void")],
                    "() => void",
                    r###"Subscribe to theme changes (from `setTheme` or a platform appearance
change while the mode is system). Returns an unsubscribe function."###,
                ),
                function(
                    "kit",
                    "",
                    &[param("component", "KitComponent"), opt_param("props", "KitProps")],
                    "Kit",
                    "Create a gpui-kit component element; re-exported from `\"korvid\"` (see `Kit`).",
                ),
            ],
        ),
        module(
            "korvid/dom",
            &[
                import(&["DomView"], "korvid"),
                interface(
                    "EventListenerOptions",
                    "",
                    &[],
                    &[
                        opt_prop("capture", "boolean", "Run the listener during the capture phase."),
                        opt_prop("once", "boolean", "Remove the listener after its first call."),
                    ],
                    "Options accepted by `addEventListener`/`removeEventListener` (a boolean is `capture`).",
                ),
                type_alias(
                    "EventListener",
                    "",
                    "(event: DomEvent) => void | { handleEvent(event: DomEvent): void }",
                    "An event listener callback.",
                ),
                interface(
                    "DomEvent",
                    "",
                    &[],
                    &[
                        ro_prop("type", "string", "The event type."),
                        ro_prop(
                            "bubbles",
                            "boolean",
                            "Whether the event bubbles after the target phase.",
                        ),
                        ro_prop(
                            "cancelable",
                            "boolean",
                            "Whether `preventDefault` can cancel the event.",
                        ),
                        ro_prop("defaultPrevented", "boolean", "Whether `preventDefault` was called."),
                        ro_prop("eventPhase", "number", "0 none, 1 capture, 2 at target, 3 bubble."),
                        opt_prop(
                            "clientX",
                            "number",
                            "Pointer events: viewport x in pixels (DOM-local; phase 1 has no scale factor).",
                        ),
                        opt_prop("clientY", "number", "Pointer events: viewport y in pixels."),
                        opt_prop(
                            "offsetX",
                            "number",
                            "Pointer events: x relative to the target element's border box.",
                        ),
                        opt_prop(
                            "offsetY",
                            "number",
                            "Pointer events: y relative to the target element's border box.",
                        ),
                        opt_prop(
                            "button",
                            "number",
                            "Pointer events: 0 left, 1 middle, 2 right, 3 back, 4 forward.",
                        ),
                        opt_prop(
                            "detail",
                            "number",
                            "Pointer events: the click count (0 for moves); also the `CustomEvent` detail.",
                        ),
                        opt_prop(
                            "deltaX",
                            "number",
                            "Wheel events: horizontal delta in CSS pixels (`Lines` deltas use 20px/line).",
                        ),
                        opt_prop("deltaY", "number", "Wheel events: vertical delta in CSS pixels."),
                        opt_prop(
                            "matches",
                            "boolean",
                            "`matchMedia` change events: the list's `matches` after the change.",
                        ),
                        opt_prop(
                            "media",
                            "string",
                            "`matchMedia` change events: the list's `media` query string.",
                        ),
                        opt_prop(
                            "key",
                            "string",
                            "Key events: the key name (`a`, `enter`, `escape`, `left`, ...).",
                        ),
                        opt_prop(
                            "inputType",
                            "string",
                            r###"Input events: the edit type (`insertText`, `insertLineBreak`,
`insertCompositionText`, `deleteContentBackward`, `deleteContentForward`,
`deleteWordBackward`, `insertFromPaste` or `deleteByCut`)."###,
                        ),
                        opt_prop(
                            "data",
                            "string | null",
                            "Input events: the inserted text, or `null` for deletions and line breaks.",
                        ),
                        opt_prop(
                            "isComposing",
                            "boolean",
                            "Input events: `true` while an IME composition is active (`insertCompositionText`).",
                        ),
                        opt_prop("shiftKey", "boolean", "Input events: Shift held."),
                        opt_prop("ctrlKey", "boolean", "Input events: Control held."),
                        opt_prop("altKey", "boolean", "Input events: Alt held."),
                        opt_prop(
                            "metaKey",
                            "boolean",
                            "Input events: the platform modifier (Cmd/Windows) held.",
                        ),
                        ro_prop(
                            "target",
                            "DomEventTarget | null",
                            "The node the event was dispatched on.",
                        ),
                        ro_prop(
                            "currentTarget",
                            "DomEventTarget | null",
                            "The node whose listener is running.",
                        ),
                        method("preventDefault", "", &[], "void", "Cancel a cancelable event."),
                        method(
                            "stopPropagation",
                            "",
                            &[],
                            "void",
                            "Stop after the current listener returns.",
                        ),
                        method(
                            "stopImmediatePropagation",
                            "",
                            &[],
                            "void",
                            "Stop the remaining listeners and further propagation.",
                        ),
                        method(
                            "initEvent",
                            "",
                            &[
                                param("type", "string"),
                                opt_param("bubbles", "boolean"),
                                opt_param("cancelable", "boolean"),
                            ],
                            "void",
                            r###"Re-initialize an event created with `document.createEvent("Event")` (or a
plain `Event`); a no-op while the event is being dispatched. The prelude's
`Event` implements this legacy initializer."###,
                        ),
                        opt_prop(
                            "initCustomEvent",
                            "(type: string, bubbles?: boolean, cancelable?: boolean, detail?: unknown) => void",
                            r###"Present on `CustomEvent` instances (including the result of
`document.createEvent("CustomEvent")`): re-initializes the event fields and
`detail` (a no-op while the event is being dispatched); `undefined` on a plain
`Event`."###,
                        ),
                    ],
                    r###"The prelude's `Event`/`CustomEvent` instances travel through DOM dispatch.
`korvid/dom` does not define a second event class; declare events with the
global `Event`/`CustomEvent` constructors. Host-dispatched pointer, wheel and
key events additionally carry `clientX`/`clientY`/`offsetX`/`offsetY`/`button`/
`detail`, `deltaX`/`deltaY` or `key`, plus the four modifier booleans; a plain
`new Event(type)` does not. `wheel` bubbles and is cancelable; `scroll` is
dispatched synchronously (the renderer's simplification) and does not bubble."###,
                ),
                interface(
                    "DomEventTarget",
                    "",
                    &[],
                    &[
                        method(
                            "addEventListener",
                            "",
                            &[
                                param("type", "string"),
                                param("listener", "EventListener"),
                                opt_param("options", "EventListenerOptions | boolean"),
                            ],
                            "void",
                            "Register a listener. On nodes it participates in capture/target/bubble dispatch.",
                        ),
                        method(
                            "removeEventListener",
                            "",
                            &[
                                param("type", "string"),
                                param("listener", "EventListener"),
                                opt_param("options", "EventListenerOptions | boolean"),
                            ],
                            "void",
                            "Remove a previously registered listener.",
                        ),
                        method(
                            "dispatchEvent",
                            "",
                            &[param("event", "DomEvent")],
                            "boolean",
                            r###"On `Node`/`Element`/`Document` this dispatches capture (document down to the
target's parent), target, then bubble (when the event bubbles); `DomWindow` is
a plain target."###,
                        ),
                    ],
                    "Shared event-listener surface of nodes and the DOM window.",
                ),
                interface(
                    "DOMException",
                    "",
                    &["Error"],
                    &[prop(
                        "name",
                        "string",
                        "The DOM exception name, e.g. `HierarchyRequestError`.",
                    )],
                    r###"The error class the DOM wrappers throw for failed host operations (host
failures carry the DOM exception name; invalid selectors are `SyntaxError`)."###,
                ),
                interface(
                    "DOMRect",
                    "",
                    &[],
                    &[
                        ro_prop("x", "number", ""),
                        ro_prop("y", "number", ""),
                        ro_prop("width", "number", ""),
                        ro_prop("height", "number", ""),
                        ro_prop("top", "number", ""),
                        ro_prop("right", "number", ""),
                        ro_prop("bottom", "number", ""),
                        ro_prop("left", "number", ""),
                    ],
                    "A laid-out border box in viewport pixels (like `getBoundingClientRect`).",
                ),
                interface(
                    "CanvasTextMetrics",
                    "",
                    &[],
                    &[ro_prop(
                        "width",
                        "number",
                        r###"The advance width in bitmap-space pixels, measured by the host text system
at the context's current font size (the fixed-width measure headless, GPUI's text
system in a window). Neither the context transform nor the bitmap-to-box scale is
applied."###,
                    )],
                    "The result of `measureText`; only `width` is provided.",
                ),
                interface(
                    "CanvasRenderingContext2D",
                    "",
                    &[],
                    &[
                        prop(
                            "fillStyle",
                            "string",
                            r###"A colour string (`#hex`, `rgb()`/`rgba()` or a named colour); the
getter returns the assigned string. An invalid assignment is ignored and keeps the
previous value. `globalAlpha` is multiplied into the alpha of each recorded colour."###,
                        ),
                        prop(
                            "strokeStyle",
                            "string",
                            "Colour string for strokes; same validation rule as `fillStyle`.",
                        ),
                        prop(
                            "lineWidth",
                            "number",
                            r###"Stroke width in user-space px (default `1`); non-positive or non-finite
assignments are ignored. The context's scale multiplies it (a recorded approximation
uses `min(|sx|, |sy|)`)."###,
                        ),
                        prop(
                            "font",
                            "string",
                            r###"The CSS font shorthand subset `[normal|bold] <size>px <family...>`
(default `10px sans-serif`); an invalid assignment is ignored. The getter serializes
the stored weight, size and family."###,
                        ),
                        prop(
                            "textAlign",
                            r###""left" | "center" | "right""###,
                            "Horizontal anchor of `fillText` (default `\"left\"`); any other assignment is ignored.",
                        ),
                        prop(
                            "textBaseline",
                            r###""alphabetic" | "top" | "middle""###,
                            r###"Vertical anchor of `fillText`'s `y` (default `alphabetic`: the baseline,
approximated from the shaped line's ascent); any other assignment is ignored."###,
                        ),
                        prop(
                            "globalAlpha",
                            "number",
                            r###"An alpha factor in `0..1` (default `1`) multiplied into every colour the
context records; a finite assignment is clamped to the range and a non-finite one is
ignored."###,
                        ),
                        method(
                            "save",
                            "",
                            &[],
                            "void",
                            "Push a copy of the drawing state (styles, line width, font, alignment, alpha and the translate/scale transform).",
                        ),
                        method(
                            "restore",
                            "",
                            &[],
                            "void",
                            "Pop the state saved by `save`; a no-op when the stack is empty.",
                        ),
                        method(
                            "translate",
                            "",
                            &[param("dx", "number"), param("dy", "number")],
                            "void",
                            "Translate the context transform; coordinates are baked into recorded operations.",
                        ),
                        method(
                            "scale",
                            "",
                            &[param("sx", "number"), param("sy", "number")],
                            "void",
                            "Scale the context transform; non-finite arguments are ignored.",
                        ),
                        method(
                            "fillRect",
                            "",
                            &[
                                param("x", "number"),
                                param("y", "number"),
                                param("width", "number"),
                                param("height", "number"),
                            ],
                            "void",
                            "Record a filled rectangle in `fillStyle` (negative sizes are normalised).",
                        ),
                        method(
                            "strokeRect",
                            "",
                            &[
                                param("x", "number"),
                                param("y", "number"),
                                param("width", "number"),
                                param("height", "number"),
                            ],
                            "void",
                            "Record a rectangle outline in `strokeStyle` at `lineWidth`.",
                        ),
                        method(
                            "clearRect",
                            "",
                            &[
                                param("x", "number"),
                                param("y", "number"),
                                param("width", "number"),
                                param("height", "number"),
                            ],
                            "void",
                            r###"Drop every earlier recorded operation whose geometric bounds lie fully inside
the rectangle (a full-canvas clear drops everything); an operation that only partially
overlaps the rectangle is kept untouched. This is the display-list prototype's rule, not
a raster erase."###,
                        ),
                        method(
                            "beginPath",
                            "",
                            &[],
                            "void",
                            "Start a new empty path (the current path is discarded).",
                        ),
                        method(
                            "moveTo",
                            "",
                            &[param("x", "number"), param("y", "number")],
                            "void",
                            "Start a new subpath at `(x, y)` in the current transform.",
                        ),
                        method(
                            "lineTo",
                            "",
                            &[param("x", "number"), param("y", "number")],
                            "void",
                            "Add a line segment to the current subpath.",
                        ),
                        method("closePath", "", &[], "void", "Close the current subpath."),
                        method(
                            "rect",
                            "",
                            &[
                                param("x", "number"),
                                param("y", "number"),
                                param("width", "number"),
                                param("height", "number"),
                            ],
                            "void",
                            "Add a closed rectangular subpath to the current path.",
                        ),
                        method(
                            "fill",
                            "",
                            &[],
                            "void",
                            "Fill the current path with `fillStyle`; an empty path is a no-op.",
                        ),
                        method(
                            "stroke",
                            "",
                            &[],
                            "void",
                            "Stroke the current path with `strokeStyle` and `lineWidth`; an empty path is a no-op.",
                        ),
                        method(
                            "fillText",
                            "",
                            &[
                                param("text", "string"),
                                param("x", "number"),
                                param("y", "number"),
                                opt_param("maxWidth", "number"),
                            ],
                            "void",
                            r###"Draw one line of text in `fillStyle` at the anchor `(x, y)`, positioned per
`textAlign` and `textBaseline`. `maxWidth` is accepted and ignored. Whitespace runs
collapse to single spaces (the DOM text measure's rule)."###,
                        ),
                        method(
                            "measureText",
                            "",
                            &[param("text", "string")],
                            "CanvasTextMetrics",
                            "Measure `text` at the current font with the host text measure.",
                        ),
                    ],
                    r###"The 2D context returned by `canvas.getContext("2d")` (cached per canvas). It
records a display list through the host bridge; the DOM window paints it scaled onto
the canvas CSS content box (bitmap-to-box scale = content-box size / bitmap size).
Coordinates are in bitmap space with the context's own `translate`/`scale` baked in.
Only the listed subset exists: `rotate`, arcs, curves, images, gradients, `strokeText`,
`setTransform`, `globalCompositeOperation` and hit regions are omitted (not stubbed),
because the GPUI paint layer is axis-aligned. The class is not exported or installed as
a global; there is no `CanvasGradient`/`CanvasPattern`."###,
                ),
                interface(
                    "ClassList",
                    "",
                    &[],
                    &[
                        ro_prop("length", "number", "Number of class tokens."),
                        method("item", "", &[param("index", "number")], "string | null", ""),
                        method("contains", "", &[param("token", "string")], "boolean", ""),
                        method("add", "", &[rest_param("tokens", "string[]")], "void", ""),
                        method("remove", "", &[rest_param("tokens", "string[]")], "void", ""),
                        method(
                            "toggle",
                            "",
                            &[param("token", "string"), opt_param("force", "boolean")],
                            "boolean",
                            "",
                        ),
                        method(
                            "replace",
                            "",
                            &[param("oldToken", "string"), param("newToken", "string")],
                            "boolean",
                            "",
                        ),
                        method("toString", "", &[], "string", "The class tokens joined by spaces."),
                    ],
                    "A live view over an element's `class` attribute (iterable at runtime).",
                ),
                interface(
                    "CSSStyleDeclaration",
                    "",
                    &[],
                    &[
                        prop(
                            "cssText",
                            "string",
                            "The serialized inline declarations (`color: red;`).",
                        ),
                        method(
                            "setProperty",
                            "",
                            &[
                                param("name", "string"),
                                param("value", "string"),
                                opt_param("priority", "string"),
                            ],
                            "void",
                            "Set an inline declaration (`\"important\"` is honoured; an empty value removes it). Custom property names (`--name`) keep their case.",
                        ),
                        method("getPropertyValue", "", &[param("name", "string")], "string", ""),
                        method("removeProperty", "", &[param("name", "string")], "string", ""),
                    ],
                    r###"An element's inline `style` attribute. At runtime the object also accepts
camelCase property access (`style.backgroundColor` ↔ `background-color`); those
dynamic properties are not typed. Custom properties (`style.setProperty("--x", "red")`)
round-trip through the `style` attribute with their exact case."###,
                ),
                interface(
                    "ComputedStyle",
                    "",
                    &[],
                    &[method(
                        "getPropertyValue",
                        "",
                        &[param("name", "string")],
                        "string",
                        r###"The computed value of a supported CSS property (`rgb(...)`, `<n>px`,
`<n>%`, `auto`, lowercase keywords), or of a custom property (`--name`, exact
case) with its `var()` functions substituted; `\"\"` for an unknown property,
a guaranteed-invalid custom property or a property outside the subset."###,
                    )],
                    "A read-only computed style view returned by `getComputedStyle`.",
                ),
                interface(
                    "NodeList",
                    "",
                    &[],
                    &[
                        ro_prop("length", "number", "Number of nodes in the snapshot."),
                        method(
                            "item",
                            "",
                            &[param("index", "number")],
                            "Node | null",
                            "The node at `index`, or `null` when out of range.",
                        ),
                    ],
                    r###"A snapshot list of nodes returned by `childNodes`/`querySelectorAll`. At
runtime it is an `Array` subclass: numeric indices, iteration and
`Array.isArray` work (it is not live: it does not update on later mutations)."###,
                ),
                interface(
                    "HTMLCollection",
                    "",
                    &["NodeList"],
                    &[],
                    "A snapshot list of elements (`children`/`getElementsByTagName`), an `Array` subclass like `NodeList`.",
                ),
                interface(
                    "MutationRecord",
                    "",
                    &[],
                    &[
                        ro_prop("type", "string", "`childList`, `attributes` or `characterData`."),
                        ro_prop("target", "Node", "The node the mutation applied to."),
                        ro_prop(
                            "addedNodes",
                            "NodeList",
                            "Nodes inserted by a `childList` mutation; empty otherwise.",
                        ),
                        ro_prop(
                            "removedNodes",
                            "NodeList",
                            "Nodes removed by a `childList` mutation; empty otherwise.",
                        ),
                        ro_prop(
                            "previousSibling",
                            "Node | null",
                            "The previous sibling of the inserted/removed node at the mutation; `null` when none or for non-tree records.",
                        ),
                        ro_prop(
                            "nextSibling",
                            "Node | null",
                            "The next sibling of the inserted/removed node at the mutation; `null` when none or for non-tree records.",
                        ),
                        ro_prop(
                            "attributeName",
                            "string | null",
                            "The changed attribute's lowercased name for `attributes` records; `null` otherwise.",
                        ),
                        ro_prop(
                            "attributeNamespace",
                            "string | null",
                            "Always `null` (no namespaced attributes in this subset).",
                        ),
                        ro_prop(
                            "oldValue",
                            "string | null",
                            "The previous attribute or character data value when the observer requested old values; `null` otherwise.",
                        ),
                    ],
                    r###"A `MutationObserver` record. Records are plain objects delivered in the microtask
flush after the mutation; consecutive mutations that the DOM spec would coalesce are
delivered as separate records. A move of an attached node records one `childList`
record on the new parent; `replaceChild` records one `childList` record with added
`[newChild]` and removed `[oldChild]`."###,
                ),
                interface(
                    "MutationObserverInit",
                    "",
                    &[],
                    &[
                        opt_prop("childList", "boolean", "Observe child node additions/removals."),
                        opt_prop("attributes", "boolean", "Observe attribute changes."),
                        opt_prop("characterData", "boolean", "Observe text/comment data changes."),
                        opt_prop("subtree", "boolean", "Also observe descendants of the target."),
                        opt_prop(
                            "attributeOldValue",
                            "boolean",
                            "Record the previous attribute value (`attributes` must be true).",
                        ),
                        opt_prop(
                            "characterDataOldValue",
                            "boolean",
                            "Record the previous character data (`characterData` must be true).",
                        ),
                        opt_prop(
                            "attributeFilter",
                            "string[]",
                            "Only report records for these lowercased attribute names (`attributes` must be true).",
                        ),
                    ],
                    r###"Options accepted by `MutationObserver.observe`; at least one of `childList`,
`attributes` or `characterData` must be true, `attributeOldValue`/`attributeFilter`
require `attributes`, and `characterDataOldValue` requires `characterData`."###,
                ),
                interface(
                    "MutationObserver",
                    "",
                    &[],
                    &[
                        method(
                            "observe",
                            "",
                            &[param("target", "Node"), opt_param("options", "MutationObserverInit")],
                            "void",
                            r###"Start observing `target`. A second call on the same target replaces its
options; observing again after `disconnect` re-registers. Invalid options throw
`TypeError`. The callback is constructed with `new MutationObserver(callback)` and is
called as `callback(records, observer)` in the microtask after the mutation."###,
                        ),
                        method(
                            "disconnect",
                            "",
                            &[],
                            "void",
                            "Stop observing and drop pending records (no callback runs for them).",
                        ),
                        method(
                            "takeRecords",
                            "",
                            &[],
                            "MutationRecord[]",
                            "Return the pending records and empty the queue (no callback runs for them).",
                        ),
                    ],
                    r###"Installed as `globalThis.MutationObserver` by the `"korvid/dom"` module (not a
named export). Records are created in JS right after the host mutation succeeded."###,
                ),
                string_union(
                    "ResizeObserverBoxOptions",
                    &["content-box", "border-box"],
                    "The box a `ResizeObserver` watches.",
                ),
                interface(
                    "ResizeObserverOptions",
                    "",
                    &[],
                    &[opt_prop(
                        "box",
                        "ResizeObserverBoxOptions",
                        "The observed box; `\"content-box\"` when omitted.",
                    )],
                    "Options accepted by `ResizeObserver.observe`.",
                ),
                interface(
                    "ResizeObserverSize",
                    "",
                    &[],
                    &[
                        ro_prop("inlineSize", "number", "Horizontal size in CSS px."),
                        ro_prop("blockSize", "number", "Vertical size in CSS px."),
                    ],
                    "One entry of `borderBoxSize`/`contentBoxSize`.",
                ),
                interface(
                    "ResizeObserverEntry",
                    "",
                    &[],
                    &[
                        ro_prop("target", "Element", "The observed element."),
                        ro_prop(
                            "contentRect",
                            "DOMRect",
                            r###"The content box; `x`/`y` are its offset from the element's border box
origin (border widths plus paddings), `width`/`height` exclude borders and paddings."###,
                        ),
                        ro_prop(
                            "borderBoxSize",
                            "ResizeObserverSize[]",
                            "One element with the laid-out border box size.",
                        ),
                        ro_prop(
                            "contentBoxSize",
                            "ResizeObserverSize[]",
                            "One element with the content box size (border box minus border widths and paddings).",
                        ),
                    ],
                    r###"One size report per observed element in a `ResizeObserver` callback. A node
without a layout box (detached or `display: none`) reports zeros."###,
                ),
                interface(
                    "ResizeObserver",
                    "",
                    &[],
                    &[
                        method(
                            "observe",
                            "",
                            &[
                                param("target", "Element"),
                                opt_param("options", "ResizeObserverOptions"),
                            ],
                            "void",
                            r###"Start observing an element. Observing the same target again replaces the box
options and reports a fresh initial entry. A descriptor target (a non-node object with
`getBoundingClientRect()` or a `{ windowId, elementId }` pair) is delegated to the
prelude's descriptor observer, which ignores `options`; any other non-element target or
an unsupported box throws `TypeError`."###,
                        ),
                        method(
                            "unobserve",
                            "",
                            &[param("target", "Element")],
                            "void",
                            "Stop observing one element.",
                        ),
                        method(
                            "disconnect",
                            "",
                            &[],
                            "void",
                            "Stop observing every element and drop pending entries.",
                        ),
                    ],
                    r###"Installed as `globalThis.ResizeObserver` by the `"korvid/dom"` module (not a
named export; it replaces the global but keeps the prelude's descriptor `ResizeObserver`
behaviour by delegating non-node descriptor host nodes/refs and `{ windowId, elementId }`
targets to it). Constructed with `new ResizeObserver(callback)`; the callback is called
as `callback(entries, observer)`. Element targets use host-computed sizes on layout
flushes; delivery runs from the GPUI prepaint path (before painting) and from a
coalesced microtask drain in headless runs."###,
                ),
                interface(
                    "ScrollToOptions",
                    "",
                    &[],
                    &[
                        opt_prop(
                            "left",
                            "number",
                            "Target horizontal offset in px; omitted keeps the current value.",
                        ),
                        opt_prop(
                            "top",
                            "number",
                            "Target vertical offset in px; omitted keeps the current value.",
                        ),
                        opt_prop(
                            "behavior",
                            "string",
                            "Ignored in phase 2 (`\"auto\"`/`\"instant\"`/`\"smooth\"` scroll instantly).",
                        ),
                    ],
                    "Options accepted by `scrollTo`/`scrollBy`.",
                ),
                interface(
                    "Node",
                    "",
                    &["DomEventTarget"],
                    &[
                        ro_prop(
                            "nodeType",
                            "number",
                            "1 element, 3 text, 8 comment, 9 document, 11 document fragment.",
                        ),
                        ro_prop(
                            "nodeName",
                            "string",
                            "`#document`/`#text`/`#comment`/`#document-fragment` or the tag name.",
                        ),
                        ro_prop(
                            "ownerDocument",
                            "Document | null",
                            r###"The realm's document wrapper for every node except the document itself,
which reports `null`. There is one document per realm in this layer, so a
detached node still reports it."###,
                        ),
                        ro_prop("parentNode", "Node | null", ""),
                        ro_prop("parentElement", "Element | null", ""),
                        ro_prop(
                            "childNodes",
                            "NodeList",
                            "A snapshot `NodeList` of every child (not live in phase 2).",
                        ),
                        ro_prop(
                            "children",
                            "HTMLCollection",
                            "A snapshot `HTMLCollection` of the element children.",
                        ),
                        ro_prop("childElementCount", "number", ""),
                        ro_prop("firstChild", "Node | null", ""),
                        ro_prop("lastChild", "Node | null", ""),
                        ro_prop("firstElementChild", "Element | null", ""),
                        ro_prop("lastElementChild", "Element | null", ""),
                        ro_prop("nextSibling", "Node | null", ""),
                        ro_prop("previousSibling", "Node | null", ""),
                        ro_prop("nextElementSibling", "Element | null", ""),
                        ro_prop("previousElementSibling", "Element | null", ""),
                        prop(
                            "textContent",
                            "string | null",
                            r###"`null` for the document; on an element the getter concatenates descendant
text nodes and the setter replaces all children with one text node (or none
when empty); on a text/comment node it reads or replaces its data."###,
                        ),
                        ro_prop(
                            "isConnected",
                            "boolean",
                            "Whether the node is attached to the document.",
                        ),
                        method("appendChild", "", &[param("child", "Node")], "Node", ""),
                        method(
                            "insertBefore",
                            "",
                            &[param("node", "Node"), param("reference", "Node | null")],
                            "Node",
                            "",
                        ),
                        method(
                            "replaceChild",
                            "",
                            &[param("newChild", "Node"), param("oldChild", "Node")],
                            "Node",
                            "",
                        ),
                        method("removeChild", "", &[param("child", "Node")], "Node", ""),
                        method("remove", "", &[], "void", "Detach this node from its parent, if any."),
                        method("contains", "", &[param("other", "Node")], "boolean", ""),
                    ],
                    r###"The shared node wrapper. Wrappers are cached per host node, so
`a.parentNode === a.parentNode` and `node.firstChild === node` hold."###,
                ),
                interface(
                    "Element",
                    "",
                    &["Node"],
                    &[
                        ro_prop("tagName", "string", "The tag name in uppercase (`DIV`)."),
                        ro_prop("localName", "string", "The tag name in lowercase (`div`)."),
                        ro_prop(
                            "namespaceURI",
                            "string | null",
                            r###"The namespace recorded at creation: `http://www.w3.org/1999/xhtml` for
`document.createElement` and `createElementNS` with a string namespace, `null` for
`createElementNS(null, ...)`. SVG/MathML element names are lowercased like HTML
names and are plain boxes: this layer has no SVG renderer."###,
                        ),
                        prop("id", "string", "The `id` attribute (an empty string when absent)."),
                        prop(
                            "className",
                            "string",
                            "The `class` attribute (an empty string when absent).",
                        ),
                        ro_prop("classList", "ClassList", ""),
                        ro_prop("style", "CSSStyleDeclaration", ""),
                        prop(
                            "contentEditable",
                            r###""true" | "false" | "plaintext-only" | "inherit""###,
                            r###"The `contenteditable` attribute as a keyword: absent or an unknown value
reads `"inherit"`, `""`/`"true"` reads `"true"`, `"false"` reads `"false"`, and
`"plaintext-only"` reads `"plaintext-only"`. Setting `"true"` (or `""`),
`"false"` or `"plaintext-only"` writes the attribute; `"inherit"` removes it; any other
assignment is ignored. See `isContentEditable` for the effective rule."###,
                        ),
                        ro_prop(
                            "isContentEditable",
                            "boolean",
                            r###"Whether the element is editable: walks self and ancestors to the nearest
`contenteditable` attribute — `""`/`"true"`/`"plaintext-only"` (ASCII case-insensitive)
is editable, `"false"` is a non-editable island that also covers its descendants. A
`<textarea>` is editable through the editing model but is not a contenteditable host
(this getter is `false` for it)."###,
                        ),
                        prop(
                            "value",
                            "string",
                            r###"The element's plain-text editing value: in this prototype a `<textarea>`'s live
value is stored in its DOM text like a contenteditable host (one text node, or none
when empty), so the getter returns `textContent` and the setter replaces the children
and, when the element is the focused editor, moves the caret to the end. Meaningful for
`<textarea>` and `contenteditable` elements; on other elements it mirrors their text."###,
                        ),
                        prop(
                            "defaultValue",
                            "string",
                            r###"An alias of `value` in this prototype: the textarea value model has no separate
dirty-value flag, so `defaultValue` reads and writes the element's text content and
`value === defaultValue` always holds (a browser keeps the initial defaultValue apart
from the live value)."###,
                        ),
                        prop(
                            "selectionStart",
                            "number",
                            r###"The selection start as a UTF-16 code-unit offset of the focused editing
element. While the element is not the focused editor it reads `0` and assignments are
ignored; assignments clamp to `0..text length` (a start past the end collapses the
selection at the end). Set on `<textarea>` and `contenteditable` hosts."###,
                        ),
                        prop(
                            "selectionEnd",
                            "number",
                            "The selection end as a UTF-16 code-unit offset; same focus and clamping rules as `selectionStart`.",
                        ),
                        prop(
                            "selectionDirection",
                            r###""forward" | "backward" | "none""###,
                            r###"`"forward"`/`"backward"` while the element is the focused editor (backward
when the caret is before the anchor), `"none"` when unfocused. Assigning `"forward"` or
`"backward"` flips the selection direction while focused; other values are ignored."###,
                        ),
                        prop(
                            "width",
                            "number",
                            r###"The canvas `width` attribute as an unsigned integer (HTML default `300` for
`<canvas>`; invalid attribute values fall back to the default). Setting it converts
per the documented rule (negative and non-finite become `0`), updates the attribute and
clears the canvas bitmap. On a non-canvas element the property only reflects and writes
the attribute."###,
                        ),
                        prop(
                            "height",
                            "number",
                            "The canvas `height` attribute (HTML default `150`); same getter/setter rules as `width`.",
                        ),
                        method(
                            "getContext",
                            "",
                            &[param("contextId", "string")],
                            "CanvasRenderingContext2D | null",
                            r###"`"2d"` returns the cached 2D context of a `<canvas>` element. Any other
context id ("webgl", ...) returns `null`, and so does `getContext` on a non-canvas
element (a browser throws `TypeError` there). `<canvas>` wrappers are `Element`
instances: `instanceof HTMLCanvasElement` is not provided."###,
                        ),
                        method("getAttribute", "", &[param("name", "string")], "string | null", ""),
                        method(
                            "setAttribute",
                            "",
                            &[param("name", "string"), param("value", "string")],
                            "void",
                            "",
                        ),
                        method("removeAttribute", "", &[param("name", "string")], "void", ""),
                        method("hasAttribute", "", &[param("name", "string")], "boolean", ""),
                        method(
                            "getAttributeNames",
                            "",
                            &[],
                            "string[]",
                            "Attribute names in insertion order.",
                        ),
                        method(
                            "getBoundingClientRect",
                            "",
                            &[],
                            "DOMRect",
                            r###"Forces pending style/layout work and returns the border box (zeros when
unlaid out). Like a browser it reflects ancestor scroll offsets, so it matches
what is painted."###,
                        ),
                        ro_prop("offsetWidth", "number", ""),
                        ro_prop("offsetHeight", "number", ""),
                        ro_prop(
                            "offsetLeft",
                            "number",
                            "The un-scrolled layout box's x in viewport px (no `offsetParent` in phase 2).",
                        ),
                        ro_prop(
                            "offsetTop",
                            "number",
                            "The un-scrolled layout box's y in viewport px (no `offsetParent` in phase 2).",
                        ),
                        ro_prop(
                            "clientWidth",
                            "number",
                            "The padding box (border box minus computed border widths; no scrollbar gutter).",
                        ),
                        ro_prop("clientHeight", "number", ""),
                        prop(
                            "scrollLeft",
                            "number",
                            r###"The horizontal scroll offset in px (clamped; `0` when `overflow-x: visible`).
Setting it clamps to the scrollable range and dispatches `scroll` on change."###,
                        ),
                        prop(
                            "scrollTop",
                            "number",
                            r###"The vertical scroll offset in px (clamped; `0` when `overflow-y: visible`).
Setting it clamps to the scrollable range and dispatches `scroll` on change."###,
                        ),
                        ro_prop(
                            "scrollWidth",
                            "number",
                            "The content width: descendant border boxes from the padding-box origin, at least `clientWidth`.",
                        ),
                        ro_prop(
                            "scrollHeight",
                            "number",
                            "The content height: descendant border boxes from the padding-box origin, at least `clientHeight`.",
                        ),
                        method(
                            "scrollTo",
                            "",
                            &[param("x", "number | ScrollToOptions"), opt_param("y", "number")],
                            "void",
                            r###"Sets the scroll offset, clamped. `scrollTo(x, y)` treats a missing `y` as
`0`; `scrollTo({ left?, top? })` leaves absent axes unchanged. `behavior` is
ignored (instant scroll). Non-finite numbers throw `TypeError`."###,
                        ),
                        method(
                            "scrollBy",
                            "",
                            &[param("x", "number | ScrollToOptions"), opt_param("y", "number")],
                            "void",
                            "Adds to the scroll offset, clamped; same argument forms and `TypeError` rule as `scrollTo`.",
                        ),
                        method(
                            "scrollIntoView",
                            "",
                            &[opt_param(
                                "options",
                                "{ block?: string; inline?: string; behavior?: string }",
                            )],
                            "void",
                            r###"Minimal phase-2 behaviour: walks ancestor scroll containers nearest first
and, when this element's border box is not fully inside the ancestor's padding
box, scrolls so its top/left edge sits at the padding-box origin (clamped).
`options` are ignored."###,
                        ),
                        method(
                            "querySelector",
                            "",
                            &[param("selector", "string")],
                            "Element | null",
                            "First matching descendant.",
                        ),
                        method(
                            "querySelectorAll",
                            "",
                            &[param("selector", "string")],
                            "NodeList",
                            "Every matching descendant in document order (a snapshot `NodeList`).",
                        ),
                        method("matches", "", &[param("selector", "string")], "boolean", ""),
                        method(
                            "focus",
                            "",
                            &[],
                            "void",
                            r###"Move DOM focus to this element (`document.activeElement`). Dispatches
`blur` on the previously focused element and `focus` (non-bubbling; capture
listeners on ancestors still run) on the new one. Focusing a detached element
is a no-op; focusing the already-focused element dispatches nothing."###,
                        ),
                        method(
                            "blur",
                            "",
                            &[],
                            "void",
                            r###"If this element is `document.activeElement`, return focus to `<body>` and
fire `blur` on this element; otherwise a no-op."###,
                        ),
                        method(
                            "getElementsByTagName",
                            "",
                            &[param("tag", "string")],
                            "HTMLCollection",
                            "Matching descendants in document order (`*` matches every element).",
                        ),
                    ],
                    r###"An element node. `HTMLElement` is an alias of this class at runtime and in
the declaration. `<canvas>` elements are this class too; their bitmap size is the
`width`/`height` attributes and `getContext("2d")` returns the recorded 2D context.
`<textarea>` and `contenteditable` hosts share the plain-text editing model:
`value`/`defaultValue`/`selectionStart`/`selectionEnd`/`selectionDirection`,
`contentEditable`/`isContentEditable`, and bubbling cancelable `beforeinput` followed by
bubbling `input` on each host-applied edit (an `input` listener that rewrites the text
is resynced into the host model)."###,
                ),
                type_alias(
                    "HTMLElement",
                    "",
                    "Element",
                    "Alias of `Element` (installed as `globalThis.HTMLElement`).",
                ),
                interface(
                    "Text",
                    "",
                    &["Node"],
                    &[
                        prop("data", "string", "The character data."),
                        prop("nodeValue", "string", "Alias of `data`."),
                        ro_prop("length", "number", "Character count of `data`."),
                    ],
                    "A text node.",
                ),
                interface(
                    "Comment",
                    "",
                    &["Node"],
                    &[
                        prop("data", "string", "The comment text."),
                        prop("nodeValue", "string", "Alias of `data`."),
                    ],
                    "A comment node.",
                ),
                interface(
                    "Clipboard",
                    "",
                    &[],
                    &[
                        method(
                            "readText",
                            "",
                            &[],
                            "Promise<string>",
                            "Read the host clipboard (empty string when it has no text).",
                        ),
                        method(
                            "writeText",
                            "",
                            &[param("text", "string")],
                            "Promise<void>",
                            "Write to the host clipboard.",
                        ),
                    ],
                    "`navigator.clipboard`: the host clipboard bridge (methods call the host lazily).",
                ),
                interface(
                    "Navigator",
                    "",
                    &[],
                    &[
                        ro_prop(
                            "userAgent",
                            "string",
                            r###"`"Korvid/<version>"` where `<version>` is the Korvid host version,
injected into the prelude at compile time from the crate version so a module
that reads it at top level compiles at build time (the same value at runtime)."###,
                        ),
                        ro_prop(
                            "platform",
                            "string",
                            r###"`"Win32"`, `"MacIntel"` or `"Linux x86_64"` (empty otherwise), matching
`process.platform`'s mapping. Injected at compile time as the crate's target OS
constant; a compiled snapshot built by the CLI on another OS carries the build
host's platform string."###,
                        ),
                        ro_prop("language", "string", "Always `\"en-US\"`."),
                        ro_prop("languages", "readonly string[]", "Always `[\"en-US\"]`."),
                        ro_prop("maxTouchPoints", "number", "Always `0`."),
                        ro_prop("clipboard", "Clipboard", "The host clipboard bridge."),
                    ],
                    r###"The `navigator` global installed by the prelude. Everything except `clipboard`
is static data (no host bridge call), so it is identical during host-free
build-time module evaluation and at runtime."###,
                ),
                interface(
                    "Performance",
                    "",
                    &[],
                    &[
                        method("now", "", &[], "number", "Monotonic milliseconds since the first read."),
                        ro_prop(
                            "timeOrigin",
                            "number",
                            "Wall-clock milliseconds matching `now() === 0`.",
                        ),
                    ],
                    "The `performance` global installed by the prelude.",
                ),
                interface(
                    "Crypto",
                    "",
                    &[],
                    &[
                        method(
                            "getRandomValues",
                            "",
                            &[param("array", "Uint8Array")],
                            "Uint8Array",
                            "Fill the array with host random bytes (at most 65536 bytes).",
                        ),
                        method("randomUUID", "", &[], "string", "A random version 4 UUID."),
                    ],
                    "The `crypto` global installed by the prelude (`subtle` exists at runtime as well).",
                ),
                interface(
                    "DocumentFragment",
                    "",
                    &["Node"],
                    &[
                        method(
                            "querySelector",
                            "",
                            &[param("selector", "string")],
                            "Element | null",
                            "First matching descendant of the fragment.",
                        ),
                        method(
                            "querySelectorAll",
                            "",
                            &[param("selector", "string")],
                            "NodeList",
                            "Every matching descendant of the fragment in tree order.",
                        ),
                        method(
                            "getElementById",
                            "",
                            &[param("id", "string")],
                            "Element | null",
                            "First descendant element with the `id` attribute (walks the fragment's subtree).",
                        ),
                    ],
                    r###"A detached container of nodes returned by `document.createDocumentFragment()`.
`nodeType` is 11 and `nodeName` is `#document-fragment`. Inserting a fragment into
a node moves its children in order at that position and leaves the fragment empty;
a fragment is never a child of another node (`parentNode` is always `null` and
`isConnected` is always `false` for it; its children report the fragment as
`parentNode` until moved). A fragment accepts elements, text and comments, never a
document; `textContent` reads and replaces its children like an element; inserting a
fragment into itself or one of its own descendants is a `HierarchyRequestError`."###,
                ),
                interface(
                    "MediaQueryList",
                    "",
                    &["DomEventTarget"],
                    &[
                        ro_prop(
                            "media",
                            "string",
                            "The query string the list was created with (echoed verbatim).",
                        ),
                        ro_prop(
                            "matches",
                            "boolean",
                            r###"Whether the query matches the current DOM viewport (`window.innerWidth`/
`window.innerHeight`, `devicePixelRatio` 1). Re-evaluated when the viewport changes
(`setViewport` or a GPUI window resize) and `change` is dispatched when it flips."###,
                        ),
                        prop(
                            "onchange",
                            "((event: DomEvent) => void) | null",
                            r###"The `change` handler; assigning a non-function clears it to `null`. The
handler is registered as a `change` listener, so `dispatchEvent(new Event("change"))`
reaches it too."###,
                        ),
                        method(
                            "addListener",
                            "",
                            &[param("listener", "EventListener")],
                            "void",
                            r###"Legacy alias for `addEventListener("change", listener)`: the same listener
list, so a function registered either way is deduplicated and reached by either API; a
`null`/`undefined` listener is ignored."###,
                        ),
                        method(
                            "removeListener",
                            "",
                            &[param("listener", "EventListener")],
                            "void",
                            r###"Legacy alias for `removeEventListener("change", listener)`."###,
                        ),
                    ],
                    r###"The object returned by `window.matchMedia(query)`: an event target whose
`matches` is `query` evaluated against the DOM viewport. It is not installed as a
global constructor (only `matchMedia` creates one). A `change` event is the prelude's
`Event` (type `"change"`, not bubbling, not cancelable) carrying `matches` and
`media`. Supported query subset: a comma-separated list, an optional `not`/`only`
prefix and `all`/`screen` media types (other types do not match), and the
parenthesised features `width`/`min-width`/`max-width`/`height`/`min-height`/
`max-height` (px lengths or unitless `0`), `orientation`, `resolution`/
`min-resolution`/`max-resolution` (`dppx`/`x`/`dpi`/`dpcm`), the legacy
`-webkit-*-device-pixel-ratio` number form and `prefers-color-scheme` (`light`
matches, `dark` does not), joined by `and`. An unknown feature, a malformed
condition or an unparsable query matches nothing instead of throwing; `@media` in
the CSS cascade is not implemented."###,
                ),
                interface(
                    "DomWindow",
                    "",
                    &["DomEventTarget"],
                    &[
                        ro_prop("document", "Document", "The realm's document."),
                        ro_prop("innerWidth", "number", "Viewport width in px (`setViewport`)."),
                        ro_prop("innerHeight", "number", "Viewport height in px (`setViewport`)."),
                        ro_prop(
                            "devicePixelRatio",
                            "number",
                            "Always `1`: the DOM viewport is 1:1 CSS px (no DPI conversion).",
                        ),
                        ro_prop("window", "DomWindow", "The window itself (`window.window === window`)."),
                        ro_prop("self", "DomWindow", "The window itself."),
                        ro_prop("parent", "DomWindow", "The window itself (no frame hierarchy)."),
                        ro_prop("top", "DomWindow", "The window itself (no frame hierarchy)."),
                        ro_prop("frames", "DomWindow", "The window itself (no frames)."),
                        ro_prop(
                            "requestAnimationFrame",
                            "(callback: (time: number) => void) => number",
                            "The prelude's `requestAnimationFrame` global.",
                        ),
                        ro_prop(
                            "cancelAnimationFrame",
                            "(handle: number) => void",
                            "The prelude's `cancelAnimationFrame` global.",
                        ),
                        ro_prop(
                            "setTimeout",
                            "(callback: () => void, delay?: number) => number",
                            "The realm's `setTimeout` global.",
                        ),
                        ro_prop(
                            "clearTimeout",
                            "(handle: number) => void",
                            "The realm's `clearTimeout` global.",
                        ),
                        ro_prop(
                            "setInterval",
                            "(callback: () => void, delay?: number) => number",
                            "The realm's `setInterval` global.",
                        ),
                        ro_prop(
                            "clearInterval",
                            "(handle: number) => void",
                            "The realm's `clearInterval` global.",
                        ),
                        ro_prop(
                            "queueMicrotask",
                            "(callback: () => void) => void",
                            "The realm's `queueMicrotask` global.",
                        ),
                        ro_prop("navigator", "Navigator", "The realm's `navigator` global."),
                        ro_prop("performance", "Performance", "The prelude's `performance` global."),
                        ro_prop("crypto", "Crypto", "The prelude's `crypto` global."),
                        ro_prop(
                            "ResizeObserver",
                            "new (callback: (entries: ResizeObserverEntry[], observer: ResizeObserver) => void) => ResizeObserver",
                            "The `ResizeObserver` constructor installed by this module.",
                        ),
                        ro_prop(
                            "MutationObserver",
                            "new (callback: (records: MutationRecord[], observer: MutationObserver) => void) => MutationObserver",
                            "The `MutationObserver` constructor installed by this module.",
                        ),
                        ro_prop("Node", "{ prototype: Node }", "The `Node` constructor."),
                        ro_prop("Element", "{ prototype: Element }", "The `Element` constructor."),
                        ro_prop(
                            "HTMLElement",
                            "{ prototype: Element }",
                            "The `HTMLElement` constructor (alias of `Element`).",
                        ),
                        ro_prop("Text", "{ prototype: Text }", "The `Text` constructor."),
                        ro_prop("Comment", "{ prototype: Comment }", "The `Comment` constructor."),
                        ro_prop("Document", "{ prototype: Document }", "The `Document` constructor."),
                        ro_prop(
                            "DocumentFragment",
                            "{ prototype: DocumentFragment }",
                            "The `DocumentFragment` constructor.",
                        ),
                        ro_prop(
                            "DOMException",
                            "{ prototype: DOMException }",
                            "The `DOMException` constructor.",
                        ),
                        ro_prop("NodeList", "{ prototype: NodeList }", "The `NodeList` constructor."),
                        ro_prop(
                            "HTMLCollection",
                            "{ prototype: HTMLCollection }",
                            "The `HTMLCollection` constructor.",
                        ),
                        ro_prop(
                            "DOMRect",
                            "({ prototype: DOMRect } | undefined)",
                            "Not provided by this layer: reads `undefined`.",
                        ),
                        ro_prop(
                            "Event",
                            "new (type: string, init?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean }) => DomEvent",
                            "The prelude's `Event` constructor.",
                        ),
                        ro_prop(
                            "CustomEvent",
                            r###"new (type: string, init?: { bubbles?: boolean; cancelable?: boolean; composed?: boolean; detail?: unknown }) => DomEvent"###,
                            "The prelude's `CustomEvent` constructor.",
                        ),
                        ro_prop(
                            "EventTarget",
                            "new () => DomEventTarget",
                            "The prelude's `EventTarget` constructor.",
                        ),
                        method(
                            "getComputedStyle",
                            "",
                            &[param("element", "Element")],
                            "ComputedStyle",
                            "The same function as the `getComputedStyle` global.",
                        ),
                        method(
                            "matchMedia",
                            "",
                            &[param("query", "string")],
                            "MediaQueryList",
                            r###"Evaluate a media query against the DOM viewport and return a live
`MediaQueryList`; the same function as the `matchMedia` global. A missing argument, or an
input `String()` cannot convert, throws `TypeError`."###,
                        ),
                    ],
                    r###"The DOM window object installed as `globalThis.window` (not the Korvid
`Window` handle returned by `app.openWindow`). It is a plain event target; no
`resize` event is dispatched yet in phase 1. Web APIs the realm provides
globally are delegated by resolving `globalThis[name]` on read (so a
late-installed global and hot reload keep working); a name the realm does not
provide (`IntersectionObserver`, `getSelection`, `localStorage`,
`DOMRect`, ...) reads `undefined` rather than a stub."###,
                ),
                interface(
                    "Document",
                    "",
                    &["Node"],
                    &[
                        ro_prop("documentElement", "Element", "The `<html>` element."),
                        ro_prop("head", "Element", "The `<head>` element."),
                        ro_prop("body", "Element", "The `<body>` element."),
                        ro_prop("defaultView", "DomWindow", "The DOM window object."),
                        ro_prop(
                            "readyState",
                            r###""complete""###,
                            r###"Always `"complete"`: the document is evaluated after load in this layer."###,
                        ),
                        ro_prop(
                            "visibilityState",
                            r###""visible""###,
                            r###"Always `"visible"` (no document visibility changes are tracked)."###,
                        ),
                        ro_prop("hidden", r###"false"###, "Always `false`."),
                        ro_prop(
                            "currentScript",
                            r###"null"###,
                            r###"Always `null` (there is no script loader in this layer)."###,
                        ),
                        method(
                            "hasFocus",
                            "",
                            &[],
                            "boolean",
                            r###"Whether the document's window is focused: true when at least one GPUI
window that has rendered this document's `domView()` root is the app's active
window. A headless host registers no DOM window and returns `false`."###,
                        ),
                        ro_prop(
                            "activeElement",
                            "Element",
                            r###"The focused element, or `<body>` when nothing is focused (the default).
Moved by `Element.focus()`/`blur()` and by a `mousedown` on an element inside a
`tabindex` ancestor (otherwise back to `<body>`)."###,
                        ),
                        prop(
                            "title",
                            "string",
                            "The text of the first `<title>` element; setting it creates one in `head`.",
                        ),
                        method("createElement", "", &[param("tag", "string")], "Element", ""),
                        method(
                            "createElementNS",
                            "",
                            &[param("namespace", "string | null"), param("qualifiedName", "string")],
                            "Element",
                            r###"Both arguments are validated (`namespace` must be a string or
`null`/`undefined`, `qualifiedName` a string; other values throw `TypeError`). The
qualified name is ASCII-lowercased and stored as a plain element tag in every
namespace, and the namespace is recorded for `Element.namespaceURI`; SVG/MathML
elements are plain boxes with no SVG rendering."###,
                        ),
                        method(
                            "createDocumentFragment",
                            "",
                            &[],
                            "DocumentFragment",
                            "Create an empty detached document fragment.",
                        ),
                        method(
                            "createEvent",
                            "",
                            &[param("interfaceName", "string")],
                            "DomEvent",
                            r###"Create an uninitialized event for `"Event"` (a prelude `Event`, initialized
with `initEvent`) or `"CustomEvent"` (a prelude `CustomEvent`, initialized with
`initCustomEvent`); any other interface name throws `DOMException` with name
`NotSupportedError`."###,
                        ),
                        method("createTextNode", "", &[param("text", "string")], "Text", ""),
                        method("createComment", "", &[param("text", "string")], "Comment", ""),
                        method("getElementById", "", &[param("id", "string")], "Element | null", ""),
                        method(
                            "querySelector",
                            "",
                            &[param("selector", "string")],
                            "Element | null",
                            "",
                        ),
                        method("querySelectorAll", "", &[param("selector", "string")], "NodeList", ""),
                        method(
                            "getElementsByTagName",
                            "",
                            &[param("tag", "string")],
                            "HTMLCollection",
                            "",
                        ),
                        method(
                            "elementFromPoint",
                            "",
                            &[param("x", "number"), param("y", "number")],
                            "Element | null",
                            r###"The topmost element whose border box contains the viewport point `(x, y)`,
or `null` outside every element. Forces pending style/layout work first. Uses the
paint order and the same scroll translation: later siblings and descendants win,
`display: none` subtrees are skipped, `visibility: hidden` nodes are skipped,
`overflow` clips and scroll offsets apply, and text points map to the enclosing
element."###,
                        ),
                    ],
                    r###"The document wrapper. The initial tree is built on first use: `<html>`
under the document node, `<head>` then `<body>` under `<html>`."###,
                ),
                constant(
                    "document",
                    "Document",
                    "The realm's document; also installed as `globalThis.document`.",
                ),
                constant(
                    "window",
                    "DomWindow",
                    "The DOM window; also installed as `globalThis.window`.",
                ),
                constant(
                    "Node",
                    "{ prototype: Node }",
                    "The node base class constructor (installed as `globalThis.Node`).",
                ),
                constant(
                    "Element",
                    "{ prototype: Element }",
                    "The element class constructor (installed as `globalThis.Element` and `globalThis.HTMLElement`).",
                ),
                constant(
                    "Text",
                    "{ prototype: Text }",
                    "The text node constructor (installed as `globalThis.Text`).",
                ),
                constant(
                    "Comment",
                    "{ prototype: Comment }",
                    "The comment node constructor (installed as `globalThis.Comment`).",
                ),
                constant(
                    "Document",
                    "{ prototype: Document }",
                    "The document class constructor (installed as `globalThis.Document`).",
                ),
                function(
                    "setViewport",
                    "",
                    &[param("width", "number"), param("height", "number")],
                    "void",
                    r###"Set the layout viewport in pixels (the host marks layout dirty; the next
`getBoundingClientRect`/paint read lays out against it). `window.innerWidth`/
`innerHeight` read the viewport, so they stay in sync. A window that renders
`domView()` overrides it with the element's bounds on every frame."###,
                ),
                function(
                    "domView",
                    "",
                    &[],
                    "DomView",
                    r###"Re-exported from `"korvid"`: the DOM/CSS document root element. Return it
from a window component to paint the document in that window's DOM viewport."###,
                ),
            ],
        ),
    ],
};
