//! Typed CSS values, computed styles, UA defaults and the cascade.
//!
//! Lengths are resolved at computed-value time where CSS requires it:
//! `font-size` accepts `px`, `rem` (1rem = 16px) and `em` (relative to the
//! parent's computed font-size); `line-height` keeps a unitless multiplier so
//! it inherits as a multiplier, and resolves to px when turned into a
//! [`crate::layout::TextStyle`]. Every other length is `px` or a percentage,
//! which Taffy resolves against the containing block.
//!
//! Cascade order (lowest to highest): UA normal, author normal (sorted by
//! specificity then source order), inline normal, author `!important`, inline
//! `!important`, UA `!important`. There are no animations or transitions.
//!
//! **Custom properties and `var()`.** A custom property (`--name`) is
//! case-sensitive, inherits by default and keeps raw token text. The cascade
//! resolves an element's custom properties first: parent values are inherited,
//! winning local declarations override them (or remove them when the value is
//! the guaranteed-invalid value), `var()` functions inside custom values are
//! substituted lazily, and any set of custom properties that forms a
//! dependency cycle (references count in fallbacks too) computes to the
//! guaranteed-invalid value. A normal declaration whose raw value contains
//! `var()` is substituted against the resolved custom map and re-parsed after
//! substitution, so shorthands expand then (`padding: var(--p)` with
//! `--p: 4px 8px` works). A `var()` referencing an undefined or
//! guaranteed-invalid custom property without a fallback, or a substituted
//! value that does not parse, makes the declaration invalid at computed-value
//! time: the longhand becomes *unset* (inherited properties inherit, others
//! revert to initial) and it does not fall back to an earlier declaration.
//!
//! Approximations (documented in the ADR 030 amendment): escapes are treated
//! literally, `var()` inside quoted strings is ignored, `url()` is not
//! special-cased, and `revert` is not a supported CSS-wide keyword.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::css::{
    Declaration, DeclarationValue, ParsedStylesheet, Property, PropertyName, SelectorError, StyleParseWarning,
    StyleRule, Value, is_valid_custom_property_name, is_var_function_at, longhand_properties, parse_declarations,
    parse_selector_list,
};
use crate::dom::{Dom, DomId, NodeKind};

/// 1rem in px, the CSS initial font size.
pub const ROOT_FONT_SIZE_PX: f32 = 16.0;

/// An sRGB colour with premultiplied-free 0..=1 channels (matching CSS
/// `rgba()`); alpha 0 is transparent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const TRANSPARENT: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };
    pub const BLACK: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a: 1.0,
    };

    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub fn from_rgba8(channels: [u8; 4]) -> Self {
        let [r, g, b, a] = channels;
        Self {
            r: f32::from(r) / 255.0,
            g: f32::from(g) / 255.0,
            b: f32::from(b) / 255.0,
            a: f32::from(a) / 255.0,
        }
    }

    /// Parses `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`/`rgba()` with
    /// comma-separated integer or percentage channels, and the named colours in
    /// [`NAMED_COLORS`]. Names are ASCII case-insensitive. The space-separated
    /// `rgb(r g b / a)` form is not supported and returns `None`.
    pub fn parse(input: &str) -> Option<Self> {
        let text = input.trim();
        if let Some(hex) = text.strip_prefix('#') {
            return parse_hex_color(hex);
        }
        let lower = text.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("rgb(") {
            return parse_rgb_function(rest);
        }
        if let Some(rest) = lower.strip_prefix("rgba(") {
            return parse_rgb_function(rest);
        }
        lookup_named_color(&lower)
    }
}

fn parse_hex_color(hex: &str) -> Option<Rgba> {
    let digits: Vec<u8> = hex.bytes().map(hex_value).collect::<Option<Vec<u8>>>()?;
    match digits.as_slice() {
        [r, g, b] => Some(Rgba::from_rgba8([r * 17, g * 17, b * 17, 255])),
        [r, g, b, a] => Some(Rgba::from_rgba8([r * 17, g * 17, b * 17, a * 17])),
        [r1, r2, g1, g2, b1, b2] => Some(Rgba::from_rgba8([r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2, 255])),
        [r1, r2, g1, g2, b1, b2, a1, a2] => Some(Rgba::from_rgba8([
            r1 * 16 + r2,
            g1 * 16 + g2,
            b1 * 16 + b2,
            a1 * 16 + a2,
        ])),
        _ => None,
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_rgb_function(body: &str) -> Option<Rgba> {
    let inner = body.strip_suffix(')')?.trim();
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    match parts.as_slice() {
        [r, g, b] => Some(Rgba::new(
            parse_color_channel(r)?,
            parse_color_channel(g)?,
            parse_color_channel(b)?,
            1.0,
        )),
        [r, g, b, a] => Some(Rgba::new(
            parse_color_channel(r)?,
            parse_color_channel(g)?,
            parse_color_channel(b)?,
            parse_alpha_channel(a)?,
        )),
        _ => None,
    }
}

fn parse_color_channel(token: &str) -> Option<f32> {
    if let Some(percent) = token.strip_suffix('%') {
        let number = parse_number_token(percent)?;
        return Some((number / 100.0).clamp(0.0, 1.0));
    }
    let number = parse_number_token(token)?;
    Some((number / 255.0).clamp(0.0, 1.0))
}

fn parse_alpha_channel(token: &str) -> Option<f32> {
    if let Some(percent) = token.strip_suffix('%') {
        let number = parse_number_token(percent)?;
        return Some((number / 100.0).clamp(0.0, 1.0));
    }
    let number = parse_number_token(token)?;
    Some(number.clamp(0.0, 1.0))
}

/// The CSS named colour table, kept in one place. Covers `transparent`, the 16
/// HTML colours and the `grey`/`magenta`/`cyan` spellings.
pub const NAMED_COLORS: &[(&str, [u8; 4])] = &[
    ("transparent", [0, 0, 0, 0]),
    ("black", [0, 0, 0, 255]),
    ("silver", [192, 192, 192, 255]),
    ("gray", [128, 128, 128, 255]),
    ("grey", [128, 128, 128, 255]),
    ("white", [255, 255, 255, 255]),
    ("maroon", [128, 0, 0, 255]),
    ("red", [255, 0, 0, 255]),
    ("purple", [128, 0, 128, 255]),
    ("fuchsia", [255, 0, 255, 255]),
    ("magenta", [255, 0, 255, 255]),
    ("green", [0, 128, 0, 255]),
    ("lime", [0, 255, 0, 255]),
    ("olive", [128, 128, 0, 255]),
    ("yellow", [255, 255, 0, 255]),
    ("navy", [0, 0, 128, 255]),
    ("blue", [0, 0, 255, 255]),
    ("teal", [0, 128, 128, 255]),
    ("aqua", [0, 255, 255, 255]),
    ("cyan", [0, 255, 255, 255]),
];

fn lookup_named_color(lower_name: &str) -> Option<Rgba> {
    NAMED_COLORS
        .iter()
        .find(|(name, _)| *name == lower_name)
        .map(|(_, channels)| Rgba::from_rgba8(*channels))
}

/// Parses a finite CSS number (`1`, `-2.5`, `.5`, `+1e2`). Rust's `f32` parser
/// accepts `NaN`/`inf`, which are not CSS numbers, so the token is validated
/// first.
pub(crate) fn parse_number_token(token: &str) -> Option<f32> {
    let bytes = token.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let mut index = 0;
    if matches!(bytes[0], b'+' | b'-') {
        index = 1;
    }
    let mut digits = 0;
    let mut dots = 0;
    while index < bytes.len() && (bytes[index].is_ascii_digit() || bytes[index] == b'.') {
        if bytes[index] == b'.' {
            dots += 1;
            if dots > 1 {
                return None;
            }
        } else {
            digits += 1;
        }
        index += 1;
    }
    if digits == 0 {
        return None;
    }
    if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
        index += 1;
        if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
            index += 1;
        }
        let mut exponent_digits = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            exponent_digits += 1;
            index += 1;
        }
        if exponent_digits == 0 {
            return None;
        }
    }
    if index != bytes.len() {
        return None;
    }
    let value = token.parse::<f32>().ok()?;
    value.is_finite().then_some(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Display {
    Block,
    Inline,
    InlineBlock,
    Flex,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    Static,
    Relative,
    Absolute,
}

/// A non-auto length: px or a percentage of the containing block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LengthValue {
    Px(f32),
    Percent(f32),
}

impl LengthValue {
    /// Resolves against `basis` (for percentages) to px.
    pub fn resolve(self, basis: f32) -> f32 {
        match self {
            Self::Px(px) => px,
            Self::Percent(percent) => basis * percent / 100.0,
        }
    }
}

impl Default for LengthValue {
    fn default() -> Self {
        Self::Px(0.0)
    }
}

/// One 2D transform function supported by the axis-aligned paint layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TransformOp {
    /// `translate(x[, y])` / `translateX` / `translateY`; percentages resolve
    /// against the element's own border box width (x) and height (y).
    Translate { x: LengthValue, y: LengthValue },
    /// `scale(s)` / `scale(sx, sy)` / `scaleX` / `scaleY`.
    Scale { x: f32, y: f32 },
}

/// A CSS `transform` value: an ordered list of axis-aligned operations. An
/// empty list is `none` (the identity). The list multiplies left to right
/// (`M = F1 · F2 · …`) as CSS Transforms specifies: the first function is the
/// outermost map and the last function transforms points first. Rotation,
/// skew, matrix and 3D functions are rejected at parse time because GPUI 0.3
/// paints axis-aligned quads and glyphs only.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Transform {
    pub ops: Vec<TransformOp>,
}

impl Transform {
    pub fn is_none(&self) -> bool {
        self.ops.is_empty()
    }

    /// The CSS string `getComputedStyle(el).getPropertyValue("transform")`
    /// returns: `none`, or the supported functions in source order.
    pub fn css_string(&self) -> String {
        if self.ops.is_empty() {
            return "none".to_owned();
        }
        let parts: Vec<String> = self
            .ops
            .iter()
            .map(|op| match op {
                TransformOp::Translate { x, y } => {
                    format!("translate({}, {})", format_css_length(*x), format_css_length(*y))
                }
                TransformOp::Scale { x, y } => {
                    if *x == *y {
                        format!("scale({})", format_css_number(*x))
                    } else {
                        format!("scale({}, {})", format_css_number(*x), format_css_number(*y))
                    }
                }
            })
            .collect();
        parts.join(" ")
    }
}

/// The CSS `transform-origin` centre point, relative to the element's border
/// box. There is no z-offset in this layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TransformOrigin {
    pub x: LengthValue,
    pub y: LengthValue,
}

impl Default for TransformOrigin {
    fn default() -> Self {
        Self {
            x: LengthValue::Percent(50.0),
            y: LengthValue::Percent(50.0),
        }
    }
}

impl TransformOrigin {
    /// The CSS string `getComputedStyle(el).getPropertyValue("transform-origin")`
    /// returns (`<x> <y>`, keywords resolved to percentages).
    pub fn css_string(&self) -> String {
        format!("{} {}", format_css_length(self.x), format_css_length(self.y))
    }
}

fn format_css_number(value: f32) -> String {
    if value == 0.0 {
        "0".to_owned()
    } else {
        // Rust's shortest float formatting prints whole numbers without a
        // decimal point, matching CSSOM serialization.
        format!("{value}")
    }
}

fn format_css_length(value: LengthValue) -> String {
    match value {
        LengthValue::Px(px) => format!("{}px", format_css_number(px)),
        LengthValue::Percent(percent) => format!("{}%", format_css_number(percent)),
    }
}

/// A sizing value: `auto`, px or a percentage.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SizeValue {
    #[default]
    Auto,
    Px(f32),
    Percent(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorderStyle {
    None,
    Solid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoxSizing {
    ContentBox,
    BorderBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    Visible,
    Hidden,
    Scroll,
    Auto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexDirection {
    Row,
    RowReverse,
    Column,
    ColumnReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlexWrap {
    NoWrap,
    Wrap,
    WrapReverse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JustifyContent {
    FlexStart,
    FlexEnd,
    Center,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignItems {
    Normal,
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignSelf {
    Auto,
    Normal,
    Start,
    End,
    FlexStart,
    FlexEnd,
    Center,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FontSizeValue {
    Px(f32),
    Rem(f32),
    Em(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LineHeight {
    Normal,
    /// Unitless multiplier: inherits as a multiplier and resolves against each
    /// element's own font-size.
    Number(f32),
    Px(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Right,
    Center,
    Justify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteSpace {
    Normal,
    NoWrap,
    /// Whitespace and line breaks are preserved; lines break only at hard
    /// newlines (no space collapsing, no wrapping).
    Pre,
    /// Whitespace and line breaks are preserved and lines wrap at the
    /// available width (the `<textarea>` and editing-host default).
    PreWrap,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    Visible,
    Hidden,
}

/// Four-sided edge values in CSS order (`top`, `right`, `bottom`, `left`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edges<T> {
    pub top: T,
    pub right: T,
    pub bottom: T,
    pub left: T,
}

impl<T: Copy> Edges<T> {
    pub const fn all(value: T) -> Self {
        Self {
            top: value,
            right: value,
            bottom: value,
            left: value,
        }
    }

    pub const fn new(top: T, right: T, bottom: T, left: T) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }
}

/// The resolved style of one node. Initial values follow CSS, not Rust's zero
/// values (e.g. `display: inline`, `opacity: 1`). `border_color` resolves
/// `currentColor` to the element's computed `color`; `border_width` is zero on
/// sides whose `border_style` is `none`, matching CSS's computed value.
#[derive(Debug, Clone, PartialEq)]
pub struct ComputedStyle {
    pub display: Display,
    pub position: Position,
    pub top: SizeValue,
    pub right: SizeValue,
    pub bottom: SizeValue,
    pub left: SizeValue,
    pub width: SizeValue,
    pub height: SizeValue,
    pub min_width: SizeValue,
    pub min_height: SizeValue,
    pub max_width: SizeValue,
    pub max_height: SizeValue,
    pub margin: Edges<SizeValue>,
    pub padding: Edges<LengthValue>,
    pub border_width: Edges<f32>,
    pub border_style: Edges<BorderStyle>,
    pub border_color: Edges<Rgba>,
    pub border_radius: f32,
    pub box_sizing: BoxSizing,
    pub overflow_x: Overflow,
    pub overflow_y: Overflow,
    pub flex_direction: FlexDirection,
    pub flex_wrap: FlexWrap,
    pub flex_grow: f32,
    pub flex_shrink: f32,
    pub flex_basis: SizeValue,
    pub justify_content: JustifyContent,
    pub align_items: AlignItems,
    pub align_self: AlignSelf,
    pub row_gap: LengthValue,
    pub column_gap: LengthValue,
    pub z_index: Option<i32>,
    pub opacity: f32,
    pub transform: Transform,
    pub transform_origin: TransformOrigin,
    pub color: Rgba,
    pub background_color: Rgba,
    pub font_size: f32,
    pub font_weight: u16,
    pub font_family: Option<String>,
    pub line_height: LineHeight,
    pub text_align: TextAlign,
    pub white_space: WhiteSpace,
    pub visibility: Visibility,
    /// The element's resolved custom properties (`--name` → substituted value
    /// text). Custom properties inherit; a name absent from the map has the
    /// CSS guaranteed-invalid value (undefined, or invalid at computed-value
    /// time).
    pub custom_properties: BTreeMap<String, String>,
}

impl ComputedStyle {
    /// CSS initial values for every property.
    pub fn initial() -> Self {
        Self {
            display: Display::Inline,
            position: Position::Static,
            top: SizeValue::Auto,
            right: SizeValue::Auto,
            bottom: SizeValue::Auto,
            left: SizeValue::Auto,
            width: SizeValue::Auto,
            height: SizeValue::Auto,
            min_width: SizeValue::Auto,
            min_height: SizeValue::Auto,
            max_width: SizeValue::Auto,
            max_height: SizeValue::Auto,
            margin: Edges::all(SizeValue::Px(0.0)),
            padding: Edges::all(LengthValue::Px(0.0)),
            border_width: Edges::all(0.0),
            border_style: Edges::all(BorderStyle::None),
            // The real initial value is `currentColor`; the cascade resolves
            // it to the element's `color`, and black is the initial `color`.
            border_color: Edges::all(Rgba::BLACK),
            border_radius: 0.0,
            box_sizing: BoxSizing::ContentBox,
            overflow_x: Overflow::Visible,
            overflow_y: Overflow::Visible,
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::NoWrap,
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: SizeValue::Auto,
            justify_content: JustifyContent::FlexStart,
            align_items: AlignItems::Normal,
            align_self: AlignSelf::Auto,
            row_gap: LengthValue::Px(0.0),
            column_gap: LengthValue::Px(0.0),
            z_index: None,
            opacity: 1.0,
            transform: Transform::default(),
            transform_origin: TransformOrigin::default(),
            color: Rgba::BLACK,
            background_color: Rgba::TRANSPARENT,
            font_size: ROOT_FONT_SIZE_PX,
            font_weight: 400,
            font_family: None,
            line_height: LineHeight::Normal,
            text_align: TextAlign::Left,
            white_space: WhiteSpace::Normal,
            visibility: Visibility::Visible,
            custom_properties: BTreeMap::new(),
        }
    }
}

impl Default for ComputedStyle {
    fn default() -> Self {
        Self::initial()
    }
}

const BLOCK_TAGS: &[&str] = &[
    "html",
    "body",
    "div",
    "p",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "ul",
    "ol",
    "li",
    "section",
    "header",
    "footer",
    "main",
    "nav",
    "article",
    "aside",
    "form",
    "hr",
    "pre",
    "blockquote",
    "figure",
    "figcaption",
    "table",
    "tr",
];

const INLINE_TAGS: &[&str] = &[
    "span", "a", "em", "strong", "b", "i", "u", "s", "small", "code", "label", "sub", "sup", "br",
];

const HIDDEN_TAGS: &[&str] = &["head", "script", "style", "title", "meta", "link", "template"];

fn ua(property: Property, value: Value) -> Declaration {
    Declaration {
        property: PropertyName::Longhand(property),
        value: DeclarationValue::Typed(value),
        important: false,
    }
}

/// The textarea's default content-box size when no CSS size is given
/// (browser-like: about 20 columns by 2 rows, approximated as fixed px).
pub const TEXTAREA_DEFAULT_WIDTH_PX: f32 = 300.0;
pub const TEXTAREA_DEFAULT_HEIGHT_PX: f32 = 48.0;

/// Whether a `contenteditable` attribute value makes the element an editing
/// host (`""`, `"true"` or `"plaintext-only"`, ASCII case-insensitive).
/// `"false"` and other values are not an editing host.
pub fn contenteditable_value_is_editable(value: &str) -> bool {
    let lower = value.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "" | "true" | "plaintext-only")
}

/// The user-agent defaults for an element tag: block-level boxes, inline
/// boxes, non-rendered document metadata (`display: none`), the `body` 8px
/// margin, the heading font sizes/weights and the `<textarea>` control
/// defaults (block box, `white-space: pre-wrap`, monospace family, a 1px
/// `#888` border, 2px padding and a 300×48 content-box default size).
pub fn user_agent_style(tag: &str) -> Vec<Declaration> {
    let tag = tag.to_ascii_lowercase();
    let tag = tag.as_str();
    let mut declarations = Vec::new();
    if BLOCK_TAGS.contains(&tag) {
        declarations.push(ua(Property::Display, Value::Display(Display::Block)));
    } else if INLINE_TAGS.contains(&tag) {
        declarations.push(ua(Property::Display, Value::Display(Display::Inline)));
    } else if HIDDEN_TAGS.contains(&tag) {
        declarations.push(ua(Property::Display, Value::Display(Display::None)));
    }
    match tag {
        "body" => {
            declarations.push(ua(Property::MarginTop, Value::Size(SizeValue::Px(8.0))));
            declarations.push(ua(Property::MarginRight, Value::Size(SizeValue::Px(8.0))));
            declarations.push(ua(Property::MarginBottom, Value::Size(SizeValue::Px(8.0))));
            declarations.push(ua(Property::MarginLeft, Value::Size(SizeValue::Px(8.0))));
        }
        "textarea" => {
            let grey = Rgba::from_rgba8([0x88, 0x88, 0x88, 255]);
            declarations.push(ua(Property::Display, Value::Display(Display::Block)));
            declarations.push(ua(Property::WhiteSpace, Value::WhiteSpace(WhiteSpace::PreWrap)));
            declarations.push(ua(
                Property::FontFamily,
                Value::FontFamily(Some("monospace".to_owned())),
            ));
            declarations.push(ua(
                Property::Width,
                Value::Size(SizeValue::Px(TEXTAREA_DEFAULT_WIDTH_PX)),
            ));
            declarations.push(ua(
                Property::Height,
                Value::Size(SizeValue::Px(TEXTAREA_DEFAULT_HEIGHT_PX)),
            ));
            declarations.push(ua(Property::PaddingTop, Value::Length(LengthValue::Px(2.0))));
            declarations.push(ua(Property::PaddingRight, Value::Length(LengthValue::Px(2.0))));
            declarations.push(ua(Property::PaddingBottom, Value::Length(LengthValue::Px(2.0))));
            declarations.push(ua(Property::PaddingLeft, Value::Length(LengthValue::Px(2.0))));
            declarations.push(ua(Property::BorderTopWidth, Value::BorderWidth(1.0)));
            declarations.push(ua(Property::BorderRightWidth, Value::BorderWidth(1.0)));
            declarations.push(ua(Property::BorderBottomWidth, Value::BorderWidth(1.0)));
            declarations.push(ua(Property::BorderLeftWidth, Value::BorderWidth(1.0)));
            declarations.push(ua(Property::BorderTopStyle, Value::BorderStyle(BorderStyle::Solid)));
            declarations.push(ua(Property::BorderRightStyle, Value::BorderStyle(BorderStyle::Solid)));
            declarations.push(ua(Property::BorderBottomStyle, Value::BorderStyle(BorderStyle::Solid)));
            declarations.push(ua(Property::BorderLeftStyle, Value::BorderStyle(BorderStyle::Solid)));
            declarations.push(ua(Property::BorderTopColor, Value::Color(grey)));
            declarations.push(ua(Property::BorderRightColor, Value::Color(grey)));
            declarations.push(ua(Property::BorderBottomColor, Value::Color(grey)));
            declarations.push(ua(Property::BorderLeftColor, Value::Color(grey)));
        }
        "h1" => {
            declarations.push(ua(Property::FontSize, Value::FontSize(FontSizeValue::Em(2.0))));
            declarations.push(ua(Property::FontWeight, Value::FontWeight(700)));
        }
        "h2" => {
            declarations.push(ua(Property::FontSize, Value::FontSize(FontSizeValue::Em(1.5))));
            declarations.push(ua(Property::FontWeight, Value::FontWeight(700)));
        }
        "h3" => {
            declarations.push(ua(Property::FontSize, Value::FontSize(FontSizeValue::Em(1.17))));
            declarations.push(ua(Property::FontWeight, Value::FontWeight(700)));
        }
        "h4" | "h5" | "h6" => {
            declarations.push(ua(Property::FontWeight, Value::FontWeight(700)));
        }
        _ => {}
    }
    declarations
}

const TIER_UA_NORMAL: u8 = 0;
const TIER_AUTHOR_NORMAL: u8 = 1;
const TIER_INLINE_NORMAL: u8 = 2;
const TIER_AUTHOR_IMPORTANT: u8 = 3;
const TIER_INLINE_IMPORTANT: u8 = 4;
const TIER_UA_IMPORTANT: u8 = 5;

const INHERITED_PROPERTIES: &[Property] = &[
    Property::Color,
    Property::FontSize,
    Property::FontWeight,
    Property::FontFamily,
    Property::LineHeight,
    Property::TextAlign,
    Property::WhiteSpace,
    Property::Visibility,
];

/// Reads a property's computed value as a typed [`Value`]; the cascade uses it
/// to implement `inherit` (copy the parent) and `initial` (copy the initial
/// style).
fn computed_value(style: &ComputedStyle, property: Property) -> Value {
    match property {
        Property::Display => Value::Display(style.display),
        Property::Position => Value::Position(style.position),
        Property::Top => Value::Size(style.top),
        Property::Right => Value::Size(style.right),
        Property::Bottom => Value::Size(style.bottom),
        Property::Left => Value::Size(style.left),
        Property::Width => Value::Size(style.width),
        Property::Height => Value::Size(style.height),
        Property::MinWidth => Value::Size(style.min_width),
        Property::MinHeight => Value::Size(style.min_height),
        Property::MaxWidth => Value::Size(style.max_width),
        Property::MaxHeight => Value::Size(style.max_height),
        Property::MarginTop => Value::Size(style.margin.top),
        Property::MarginRight => Value::Size(style.margin.right),
        Property::MarginBottom => Value::Size(style.margin.bottom),
        Property::MarginLeft => Value::Size(style.margin.left),
        Property::PaddingTop => Value::Length(style.padding.top),
        Property::PaddingRight => Value::Length(style.padding.right),
        Property::PaddingBottom => Value::Length(style.padding.bottom),
        Property::PaddingLeft => Value::Length(style.padding.left),
        Property::BorderTopWidth => Value::BorderWidth(style.border_width.top),
        Property::BorderRightWidth => Value::BorderWidth(style.border_width.right),
        Property::BorderBottomWidth => Value::BorderWidth(style.border_width.bottom),
        Property::BorderLeftWidth => Value::BorderWidth(style.border_width.left),
        Property::BorderTopStyle => Value::BorderStyle(style.border_style.top),
        Property::BorderRightStyle => Value::BorderStyle(style.border_style.right),
        Property::BorderBottomStyle => Value::BorderStyle(style.border_style.bottom),
        Property::BorderLeftStyle => Value::BorderStyle(style.border_style.left),
        Property::BorderTopColor => Value::Color(style.border_color.top),
        Property::BorderRightColor => Value::Color(style.border_color.right),
        Property::BorderBottomColor => Value::Color(style.border_color.bottom),
        Property::BorderLeftColor => Value::Color(style.border_color.left),
        Property::BorderRadius => Value::BorderRadius(style.border_radius),
        Property::BoxSizing => Value::BoxSizing(style.box_sizing),
        Property::OverflowX => Value::Overflow(style.overflow_x),
        Property::OverflowY => Value::Overflow(style.overflow_y),
        Property::FlexDirection => Value::FlexDirection(style.flex_direction),
        Property::FlexWrap => Value::FlexWrap(style.flex_wrap),
        Property::FlexGrow => Value::Number(style.flex_grow),
        Property::FlexShrink => Value::Number(style.flex_shrink),
        Property::FlexBasis => Value::Size(style.flex_basis),
        Property::JustifyContent => Value::JustifyContent(style.justify_content),
        Property::AlignItems => Value::AlignItems(style.align_items),
        Property::AlignSelf => Value::AlignSelf(style.align_self),
        Property::RowGap => Value::Length(style.row_gap),
        Property::ColumnGap => Value::Length(style.column_gap),
        Property::ZIndex => Value::ZIndex(style.z_index),
        Property::Opacity => Value::Number(style.opacity),
        Property::Transform => Value::Transform(style.transform.clone()),
        Property::TransformOrigin => Value::TransformOrigin(style.transform_origin),
        Property::Color => Value::Color(style.color),
        Property::BackgroundColor => Value::Color(style.background_color),
        Property::FontSize => Value::FontSize(FontSizeValue::Px(style.font_size)),
        Property::FontWeight => Value::FontWeight(style.font_weight),
        Property::FontFamily => Value::FontFamily(style.font_family.clone()),
        Property::LineHeight => Value::LineHeight(style.line_height),
        Property::TextAlign => Value::TextAlign(style.text_align),
        Property::WhiteSpace => Value::WhiteSpace(style.white_space),
        Property::Visibility => Value::Visibility(style.visibility),
    }
}

/// Builds one element's computed style, tracking border colours separately so
/// `currentColor` resolves against the final `color`.
struct StyleBuild<'a> {
    style: ComputedStyle,
    parent: Option<&'a ComputedStyle>,
    /// `None` means `currentColor`.
    border_color: Edges<Option<Rgba>>,
}

impl<'a> StyleBuild<'a> {
    fn new(parent: Option<&'a ComputedStyle>) -> Self {
        let mut build = Self {
            style: ComputedStyle::initial(),
            parent,
            border_color: Edges {
                top: None,
                right: None,
                bottom: None,
                left: None,
            },
        };
        if let Some(parent) = parent {
            for &property in INHERITED_PROPERTIES {
                let value = computed_value(parent, property);
                build.set(property, &value);
            }
        }
        build
    }

    fn apply(&mut self, property: Property, value: &Value) {
        match value {
            Value::Inherit => self.inherit(property),
            Value::Initial => self.initial(property),
            value => self.set(property, value),
        }
    }

    fn initial(&mut self, property: Property) {
        match property {
            Property::BorderTopColor => self.border_color.top = None,
            Property::BorderRightColor => self.border_color.right = None,
            Property::BorderBottomColor => self.border_color.bottom = None,
            Property::BorderLeftColor => self.border_color.left = None,
            property => {
                let initial = ComputedStyle::initial();
                let value = computed_value(&initial, property);
                self.set(property, &value);
            }
        }
    }

    fn inherit(&mut self, property: Property) {
        let Some(parent) = self.parent else {
            self.initial(property);
            return;
        };
        match property {
            Property::BorderTopColor => self.border_color.top = Some(parent.border_color.top),
            Property::BorderRightColor => self.border_color.right = Some(parent.border_color.right),
            Property::BorderBottomColor => self.border_color.bottom = Some(parent.border_color.bottom),
            Property::BorderLeftColor => self.border_color.left = Some(parent.border_color.left),
            property => {
                let value = computed_value(parent, property);
                self.set(property, &value);
            }
        }
    }

    /// CSS `unset`: inherited properties take the parent value, every other
    /// property reverts to its initial value. A declaration that is invalid at
    /// computed-value time (a failed `var()` or an unparseable substitution)
    /// leaves its longhand unset.
    fn apply_unset(&mut self, property: Property) {
        if INHERITED_PROPERTIES.contains(&property) {
            self.inherit(property);
        } else {
            self.initial(property);
        }
    }

    /// Writes a typed value onto its property. A (property, value) pair from a
    /// different property kind is ignored; the parser only produces matching
    /// pairs.
    fn set(&mut self, property: Property, value: &Value) {
        match (property, value) {
            (Property::Display, Value::Display(value)) => self.style.display = *value,
            (Property::Position, Value::Position(value)) => self.style.position = *value,
            (Property::Top, Value::Size(value)) => self.style.top = *value,
            (Property::Right, Value::Size(value)) => self.style.right = *value,
            (Property::Bottom, Value::Size(value)) => self.style.bottom = *value,
            (Property::Left, Value::Size(value)) => self.style.left = *value,
            (Property::Width, Value::Size(value)) => self.style.width = *value,
            (Property::Height, Value::Size(value)) => self.style.height = *value,
            (Property::MinWidth, Value::Size(value)) => self.style.min_width = *value,
            (Property::MinHeight, Value::Size(value)) => self.style.min_height = *value,
            (Property::MaxWidth, Value::Size(value)) => self.style.max_width = *value,
            (Property::MaxHeight, Value::Size(value)) => self.style.max_height = *value,
            (Property::MarginTop, Value::Size(value)) => self.style.margin.top = *value,
            (Property::MarginRight, Value::Size(value)) => self.style.margin.right = *value,
            (Property::MarginBottom, Value::Size(value)) => self.style.margin.bottom = *value,
            (Property::MarginLeft, Value::Size(value)) => self.style.margin.left = *value,
            (Property::PaddingTop, Value::Length(value)) => self.style.padding.top = *value,
            (Property::PaddingRight, Value::Length(value)) => self.style.padding.right = *value,
            (Property::PaddingBottom, Value::Length(value)) => self.style.padding.bottom = *value,
            (Property::PaddingLeft, Value::Length(value)) => self.style.padding.left = *value,
            (Property::BorderTopWidth, Value::BorderWidth(value)) => self.style.border_width.top = *value,
            (Property::BorderRightWidth, Value::BorderWidth(value)) => self.style.border_width.right = *value,
            (Property::BorderBottomWidth, Value::BorderWidth(value)) => self.style.border_width.bottom = *value,
            (Property::BorderLeftWidth, Value::BorderWidth(value)) => self.style.border_width.left = *value,
            (Property::BorderTopStyle, Value::BorderStyle(value)) => self.style.border_style.top = *value,
            (Property::BorderRightStyle, Value::BorderStyle(value)) => self.style.border_style.right = *value,
            (Property::BorderBottomStyle, Value::BorderStyle(value)) => self.style.border_style.bottom = *value,
            (Property::BorderLeftStyle, Value::BorderStyle(value)) => self.style.border_style.left = *value,
            (Property::BorderTopColor, Value::Color(value)) => self.border_color.top = Some(*value),
            (Property::BorderRightColor, Value::Color(value)) => self.border_color.right = Some(*value),
            (Property::BorderBottomColor, Value::Color(value)) => self.border_color.bottom = Some(*value),
            (Property::BorderLeftColor, Value::Color(value)) => self.border_color.left = Some(*value),
            (Property::BorderRadius, Value::BorderRadius(value)) => self.style.border_radius = *value,
            (Property::BoxSizing, Value::BoxSizing(value)) => self.style.box_sizing = *value,
            (Property::OverflowX, Value::Overflow(value)) => self.style.overflow_x = *value,
            (Property::OverflowY, Value::Overflow(value)) => self.style.overflow_y = *value,
            (Property::FlexDirection, Value::FlexDirection(value)) => self.style.flex_direction = *value,
            (Property::FlexWrap, Value::FlexWrap(value)) => self.style.flex_wrap = *value,
            (Property::FlexGrow, Value::Number(value)) => self.style.flex_grow = *value,
            (Property::FlexShrink, Value::Number(value)) => self.style.flex_shrink = *value,
            (Property::FlexBasis, Value::Size(value)) => self.style.flex_basis = *value,
            (Property::JustifyContent, Value::JustifyContent(value)) => self.style.justify_content = *value,
            (Property::AlignItems, Value::AlignItems(value)) => self.style.align_items = *value,
            (Property::AlignSelf, Value::AlignSelf(value)) => self.style.align_self = *value,
            (Property::RowGap, Value::Length(value)) => self.style.row_gap = *value,
            (Property::ColumnGap, Value::Length(value)) => self.style.column_gap = *value,
            (Property::ZIndex, Value::ZIndex(value)) => self.style.z_index = *value,
            (Property::Opacity, Value::Number(value)) => self.style.opacity = *value,
            (Property::Transform, Value::Transform(value)) => self.style.transform = value.clone(),
            (Property::TransformOrigin, Value::TransformOrigin(value)) => self.style.transform_origin = *value,
            (Property::Color, Value::Color(value)) => self.style.color = *value,
            (Property::BackgroundColor, Value::Color(value)) => self.style.background_color = *value,
            (Property::FontSize, Value::FontSize(value)) => {
                // `em` on font-size is relative to the parent's computed size.
                let base = self.parent.map_or(ROOT_FONT_SIZE_PX, |parent| parent.font_size);
                self.style.font_size = match *value {
                    FontSizeValue::Px(px) => px,
                    FontSizeValue::Rem(rem) => rem * ROOT_FONT_SIZE_PX,
                    FontSizeValue::Em(em) => em * base,
                };
            }
            (Property::FontWeight, Value::FontWeight(value)) => self.style.font_weight = *value,
            (Property::FontFamily, Value::FontFamily(value)) => self.style.font_family = value.clone(),
            (Property::LineHeight, Value::LineHeight(value)) => self.style.line_height = *value,
            (Property::TextAlign, Value::TextAlign(value)) => self.style.text_align = *value,
            (Property::WhiteSpace, Value::WhiteSpace(value)) => self.style.white_space = *value,
            (Property::Visibility, Value::Visibility(value)) => self.style.visibility = *value,
            _ => {}
        }
    }

    fn finish(self) -> ComputedStyle {
        let mut style = self.style;
        style.border_color = Edges {
            top: self.border_color.top.unwrap_or(style.color),
            right: self.border_color.right.unwrap_or(style.color),
            bottom: self.border_color.bottom.unwrap_or(style.color),
            left: self.border_color.left.unwrap_or(style.color),
        };
        // A border with `border-style: none` has a computed width of zero.
        if style.border_style.top == BorderStyle::None {
            style.border_width.top = 0.0;
        }
        if style.border_style.right == BorderStyle::None {
            style.border_width.right = 0.0;
        }
        if style.border_style.bottom == BorderStyle::None {
            style.border_width.bottom = 0.0;
        }
        if style.border_style.left == BorderStyle::None {
            style.border_width.left = 0.0;
        }
        style
    }
}

#[derive(Debug, Clone)]
enum CascadeTarget {
    Longhand { property: Property, value: Value },
    Custom { name: String, raw: String },
    Unresolved { name: String, raw: String },
}

#[derive(Debug, Clone)]
struct Candidate {
    target: CascadeTarget,
    tier: u8,
    specificity: crate::css::Specificity,
    order: u32,
}

fn cascade_target(declaration: &Declaration) -> Option<CascadeTarget> {
    match (&declaration.property, &declaration.value) {
        (PropertyName::Longhand(property), DeclarationValue::Typed(value)) => Some(CascadeTarget::Longhand {
            property: *property,
            value: value.clone(),
        }),
        (PropertyName::Custom(name), DeclarationValue::Raw(raw)) => Some(CascadeTarget::Custom {
            name: name.clone(),
            raw: raw.clone(),
        }),
        (PropertyName::Unresolved(name), DeclarationValue::Raw(raw)) => Some(CascadeTarget::Unresolved {
            name: name.clone(),
            raw: raw.clone(),
        }),
        _ => None,
    }
}

enum WinnerValue {
    Typed(Value),
    Unresolved { name: String, raw: String },
}

#[derive(Clone)]
enum DeclaredCustom {
    Value(String),
    Inherit,
    Initial,
}

/// Resolves the custom properties of one element: the parent's computed map
/// with this element's winning `--name` declarations applied and substituted.
/// A declaration whose value is invalid at computed-value time (a failed
/// `var()` or a dependency cycle) removes an inherited entry: the element's
/// custom property then has the guaranteed-invalid value.
fn resolve_custom_properties(
    parent: Option<&BTreeMap<String, String>>,
    winners: &[(String, String)],
) -> BTreeMap<String, String> {
    let mut declared: HashMap<String, DeclaredCustom> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    for (name, raw) in winners {
        let trimmed = raw.trim();
        let entry = if trimmed.eq_ignore_ascii_case("inherit") || trimmed.eq_ignore_ascii_case("unset") {
            DeclaredCustom::Inherit
        } else if trimmed.eq_ignore_ascii_case("initial") {
            DeclaredCustom::Initial
        } else {
            DeclaredCustom::Value(raw.clone())
        };
        if !declared.contains_key(name) {
            order.push(name.clone());
        }
        declared.insert(name.clone(), entry);
    }
    // Dependency graph over this element's declarations. References inside
    // fallbacks count as edges (CSS Variables), so a cycle through a fallback
    // makes every member guaranteed-invalid even when the fallback is unused.
    let mut edges: HashMap<String, Vec<String>> = HashMap::new();
    for (name, declared_value) in &declared {
        if let DeclaredCustom::Value(raw) = declared_value {
            let mut references = Vec::new();
            collect_var_references(raw, &mut references);
            let local: Vec<String> = references
                .into_iter()
                .filter(|reference| declared.contains_key(reference))
                .collect();
            edges.insert(name.clone(), local);
        }
    }
    let cyclic = find_cycles(&order, &edges);
    let mut scope = CustomScope {
        declared,
        cyclic,
        parent,
        memo: HashMap::new(),
    };
    let mut map: BTreeMap<String, String> = parent.cloned().unwrap_or_default();
    for name in &order {
        match scope.resolve(name) {
            Some(value) => {
                map.insert(name.clone(), value);
            }
            None => {
                map.remove(name);
            }
        }
    }
    map
}

struct CustomScope<'a> {
    declared: HashMap<String, DeclaredCustom>,
    cyclic: HashSet<String>,
    parent: Option<&'a BTreeMap<String, String>>,
    memo: HashMap<String, Option<String>>,
}

impl CustomScope<'_> {
    fn resolve(&mut self, name: &str) -> Option<String> {
        if let Some(cached) = self.memo.get(name) {
            return cached.clone();
        }
        let entry = self.declared.get(name).cloned();
        let resolved = if self.cyclic.contains(name) {
            None
        } else {
            match entry {
                Some(DeclaredCustom::Value(raw)) => {
                    substitute_var_functions(&raw, &mut |referenced| self.resolve(referenced))
                }
                Some(DeclaredCustom::Inherit) => self.parent.and_then(|map| map.get(name).cloned()),
                Some(DeclaredCustom::Initial) => None,
                None => self.parent.and_then(|map| map.get(name).cloned()),
            }
        };
        self.memo.insert(name.to_owned(), resolved.clone());
        resolved
    }
}

/// Finds every local custom property that takes part in a dependency cycle.
fn find_cycles(order: &[String], edges: &HashMap<String, Vec<String>>) -> HashSet<String> {
    fn visit(
        node: &str,
        edges: &HashMap<String, Vec<String>>,
        state: &mut HashMap<String, u8>,
        stack: &mut Vec<String>,
        members: &mut HashSet<String>,
    ) {
        let current = state.get(node).copied().unwrap_or(0);
        if current == 2 {
            return;
        }
        if current == 1 {
            if let Some(start) = stack.iter().position(|entry| entry == node) {
                for member in &stack[start..] {
                    members.insert(member.clone());
                }
            }
            return;
        }
        state.insert(node.to_owned(), 1);
        stack.push(node.to_owned());
        if let Some(targets) = edges.get(node) {
            for target in targets {
                visit(target, edges, state, stack, members);
            }
        }
        stack.pop();
        state.insert(node.to_owned(), 2);
    }
    let mut state = HashMap::new();
    let mut members = HashSet::new();
    for node in order {
        let mut stack = Vec::new();
        visit(node, edges, &mut state, &mut stack, &mut members);
    }
    members
}

/// Collects every custom property name referenced by a `var()` function in
/// `text` (outside quoted strings), descending into fallbacks.
fn collect_var_references(text: &str, out: &mut Vec<String>) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut index = 0usize;
    let mut quote: Option<char> = None;
    while index < chars.len() {
        let (byte_index, character) = chars[index];
        if let Some(active) = quote {
            if character == '\\' {
                index += 2;
                continue;
            }
            if character == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        match character {
            '"' | '\'' => {
                quote = Some(character);
                index += 1;
            }
            _ => {
                if is_var_function_at(text, byte_index) {
                    let open = byte_index + 3;
                    if let Some(close) = closing_paren(text, open) {
                        let inner = &text[open + 1..close];
                        let (name, fallback) = split_var_arguments(inner);
                        if is_valid_custom_property_name(name) {
                            out.push(name.to_owned());
                        }
                        if let Some(fallback) = fallback {
                            collect_var_references(fallback, out);
                        }
                        while index < chars.len() && chars[index].0 <= close {
                            index += 1;
                        }
                        continue;
                    }
                }
                index += 1;
            }
        }
    }
}

/// The byte index of the `)` matching the `(` at `open_byte`, respecting
/// nested parentheses and quoted strings.
fn closing_paren(text: &str, open_byte: usize) -> Option<usize> {
    if text.as_bytes().get(open_byte) != Some(&b'(') {
        return None;
    }
    let mut depth = 1u32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (offset, character) in text[open_byte + 1..].char_indices() {
        let index = open_byte + 1 + offset;
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits the argument list of a `var()` function at its first top-level comma
/// into the custom property name and the optional fallback text.
fn split_var_arguments(inner: &str) -> (&str, Option<&str>) {
    let mut depth = 0u32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, character) in inner.char_indices() {
        if let Some(active) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => return (inner[..index].trim(), Some(&inner[index + 1..])),
            _ => {}
        }
    }
    (inner.trim(), None)
}

/// Replaces every `var()` function in `text` with the value returned by
/// `resolve` (or its fallback when `resolve` returns `None`). Returns `None`
/// when a `var()` has no usable fallback or is malformed.
fn substitute_var_functions(text: &str, resolve: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0usize;
    let mut quote: Option<char> = None;
    while index < chars.len() {
        let (byte_index, character) = chars[index];
        if let Some(active) = quote {
            out.push(character);
            if character == '\\' {
                if let Some(&(_, escaped)) = chars.get(index + 1) {
                    out.push(escaped);
                    index += 2;
                    continue;
                }
            } else if character == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        match character {
            '"' | '\'' => {
                quote = Some(character);
                out.push(character);
                index += 1;
            }
            _ => {
                if is_var_function_at(text, byte_index) {
                    let open = byte_index + 3;
                    let close = closing_paren(text, open)?;
                    let inner = &text[open + 1..close];
                    let substituted = resolve_var_arguments(inner, resolve)?;
                    out.push_str(&substituted);
                    while index < chars.len() && chars[index].0 <= close {
                        index += 1;
                    }
                    continue;
                }
                out.push(character);
                index += 1;
            }
        }
    }
    Some(out)
}

fn resolve_var_arguments(inner: &str, resolve: &mut dyn FnMut(&str) -> Option<String>) -> Option<String> {
    let (name, fallback) = split_var_arguments(inner);
    if !is_valid_custom_property_name(name) {
        return None;
    }
    if let Some(value) = resolve(name) {
        return Some(value);
    }
    match fallback {
        Some(fallback) => substitute_var_functions(fallback.trim(), resolve),
        None => None,
    }
}

/// Parsed longhands of one substituted `var()` declaration, or `None` when the
/// declaration is invalid at computed-value time.
type ResolvedUnresolved = Option<Vec<(Property, Value)>>;

/// Substitutes `var()` in an unresolved declaration and parses the result.
/// `None` means the declaration is invalid at computed-value time.
fn resolve_unresolved_declaration(
    name: &str,
    raw: &str,
    custom: &BTreeMap<String, String>,
) -> Option<Vec<(Property, Value)>> {
    let substituted = substitute_var_functions(raw, &mut |referenced| custom.get(referenced).cloned())?;
    let parsed = parse_declarations(&format!("{name}: {substituted}"));
    if !parsed.warnings.is_empty() || parsed.declarations.is_empty() {
        return None;
    }
    let mut pairs = Vec::with_capacity(parsed.declarations.len());
    for declaration in parsed.declarations {
        if let (PropertyName::Longhand(property), DeclarationValue::Typed(value)) =
            (declaration.property, declaration.value)
        {
            pairs.push((property, value));
        }
    }
    if pairs.is_empty() { None } else { Some(pairs) }
}

/// Computes one node's style from UA defaults, matching author rules (sorted
/// by specificity and source order) and its inline `style` attribute. Returns
/// the style and the inline parse warnings (the caller stores them per node).
fn compute_style(
    rules: &[StyleRule],
    dom: &Dom,
    node: DomId,
    parent: Option<&ComputedStyle>,
) -> Option<(ComputedStyle, Vec<StyleParseWarning>)> {
    let dom_node = dom.node(node)?;
    let is_document = matches!(dom_node.kind(), NodeKind::Document);
    let mut warnings = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut order: u32 = 0;

    if let NodeKind::Element { tag } = dom_node.kind() {
        for declaration in user_agent_style(tag) {
            let tier = if declaration.important {
                TIER_UA_IMPORTANT
            } else {
                TIER_UA_NORMAL
            };
            if let Some(target) = cascade_target(&declaration) {
                candidates.push(Candidate {
                    target,
                    tier,
                    specificity: crate::css::Specificity::default(),
                    order,
                });
                order = order.saturating_add(1);
            }
        }
        // A contenteditable editing host preserves whitespace and line breaks
        // like a browser's `[contenteditable] { white-space: pre-wrap; }`.
        if dom_node
            .attribute("contenteditable")
            .is_some_and(contenteditable_value_is_editable)
        {
            let declaration = ua(Property::WhiteSpace, Value::WhiteSpace(WhiteSpace::PreWrap));
            if let Some(target) = cascade_target(&declaration) {
                candidates.push(Candidate {
                    target,
                    tier: TIER_UA_NORMAL,
                    specificity: crate::css::Specificity::default(),
                    order,
                });
                order = order.saturating_add(1);
            }
        }
        for rule in rules {
            let Some(specificity) = rule.selector.matching_specificity(dom, node) else {
                continue;
            };
            for declaration in &rule.declarations {
                let tier = if declaration.important {
                    TIER_AUTHOR_IMPORTANT
                } else {
                    TIER_AUTHOR_NORMAL
                };
                if let Some(target) = cascade_target(declaration) {
                    candidates.push(Candidate {
                        target,
                        tier,
                        specificity,
                        order,
                    });
                    order = order.saturating_add(1);
                }
            }
        }
        if let Some(style_attribute) = dom.get_attribute(node, "style") {
            let parsed = parse_declarations(style_attribute);
            warnings.extend(parsed.warnings);
            for declaration in &parsed.declarations {
                let tier = if declaration.important {
                    TIER_INLINE_IMPORTANT
                } else {
                    TIER_INLINE_NORMAL
                };
                if let Some(target) = cascade_target(declaration) {
                    candidates.push(Candidate {
                        target,
                        tier,
                        specificity: crate::css::Specificity::default(),
                        order,
                    });
                    order = order.saturating_add(1);
                }
            }
        }
    }

    candidates.sort_by_key(|candidate| (candidate.tier, candidate.specificity, candidate.order));

    // Custom properties resolve first: their substituted values feed the
    // normal declarations whose raw text contains `var()`.
    let mut custom_winners: Vec<(String, String)> = Vec::new();
    for candidate in &candidates {
        if let CascadeTarget::Custom { name, raw } = &candidate.target {
            match custom_winners.iter_mut().find(|(existing, _)| existing == name) {
                Some(entry) => entry.1 = raw.clone(),
                None => custom_winners.push((name.clone(), raw.clone())),
            }
        }
    }
    let custom_map = resolve_custom_properties(parent.map(|style| &style.custom_properties), &custom_winners);

    // The winning declaration per longhand (the last candidate in cascade
    // order). A `var()` declaration claims every longhand its source name
    // expands to, so a later longhand declaration still wins its own axis.
    let mut winners: HashMap<Property, WinnerValue> = HashMap::new();
    for candidate in candidates {
        match candidate.target {
            CascadeTarget::Longhand { property, value } => {
                winners.insert(property, WinnerValue::Typed(value));
            }
            CascadeTarget::Unresolved { name, raw } => {
                let Some(longhands) = longhand_properties(&name) else {
                    continue;
                };
                for &property in longhands {
                    winners.insert(
                        property,
                        WinnerValue::Unresolved {
                            name: name.clone(),
                            raw: raw.clone(),
                        },
                    );
                }
            }
            CascadeTarget::Custom { .. } => {}
        }
    }

    let mut build = StyleBuild::new(parent);
    build.style.custom_properties = custom_map.clone();
    if is_document {
        // The document node is not an element, so no UA or author rule styles
        // it; the layout root is always a block box.
        build.style.display = Display::Block;
    }
    let mut resolved_cache: HashMap<(String, String), ResolvedUnresolved> = HashMap::new();
    for (property, winner) in winners {
        match winner {
            WinnerValue::Typed(value) => build.apply(property, &value),
            WinnerValue::Unresolved { name, raw } => {
                let key = (name.clone(), raw.clone());
                let parsed = resolved_cache
                    .entry(key)
                    .or_insert_with(|| resolve_unresolved_declaration(&name, &raw, &custom_map));
                let value = parsed
                    .as_ref()
                    .and_then(|pairs| pairs.iter().find(|(candidate, _)| *candidate == property))
                    .map(|(_, value)| value.clone());
                match value {
                    Some(value) => build.apply(property, &value),
                    None => build.apply_unset(property),
                }
            }
        }
    }
    Some((build.finish(), warnings))
}

#[derive(Debug, Clone, Copy)]
struct StyleMeta {
    /// Changes whenever this node's style is recomputed; descendants compare
    /// their stored parent epoch so an ancestor recomputation lazily
    /// invalidates the whole subtree.
    epoch: u64,
    parent_epoch: u64,
}

/// Identifier of a rule in a [`StyleEngine`]'s current rule list (its index).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuleId(pub usize);

/// Result of [`StyleEngine::add_rule`].
#[derive(Debug, Clone, PartialEq)]
pub struct AddedRule {
    pub id: RuleId,
    pub warnings: Vec<StyleParseWarning>,
}

/// Caches computed styles per node and recomputes only dirty subtrees.
///
/// Invalidation contract: after a DOM mutation the caller calls
/// [`StyleEngine::mark_dirty`] for the mutated node (or an ancestor whose class,
/// id or style changed). Recomputation propagates lazily to descendants through
/// the parent epoch, so inherited properties and ancestor-dependent selectors
/// see the new context without walking the subtree eagerly. There are no
/// sibling combinators in the supported selector subset, so siblings never need
/// invalidation.
pub struct StyleEngine {
    rules: Vec<StyleRule>,
    cache: HashMap<DomId, ComputedStyle>,
    meta: HashMap<DomId, StyleMeta>,
    dirty: HashSet<DomId>,
    inline_warnings: HashMap<DomId, Vec<StyleParseWarning>>,
    next_epoch: u64,
}

impl StyleEngine {
    pub fn new() -> Self {
        Self {
            rules: Vec::new(),
            cache: HashMap::new(),
            meta: HashMap::new(),
            dirty: HashSet::new(),
            inline_warnings: HashMap::new(),
            next_epoch: 0,
        }
    }

    /// Replaces the author rules with `sheet`'s rules in source order. Every
    /// cached style is invalidated. The sheet's warnings are the caller's to
    /// surface; the engine keeps only the rules.
    pub fn set_stylesheet(&mut self, sheet: ParsedStylesheet) {
        self.rules = sheet.rules;
        self.invalidate_all();
    }

    /// Appends a rule (CSSOM-style insertion) and returns its [`RuleId`] and
    /// any declaration warnings. An invalid selector returns `Err` and inserts
    /// nothing. The returned id is the rule's index in the current list and is
    /// invalidated by `set_stylesheet`.
    pub fn add_rule(&mut self, selector_text: &str, declarations_text: &str) -> Result<AddedRule, SelectorError> {
        let selector = parse_selector_list(selector_text)?;
        let parsed = parse_declarations(declarations_text);
        self.rules.push(StyleRule {
            selector,
            declarations: parsed.declarations,
        });
        self.invalidate_all();
        let id = RuleId(self.rules.len().saturating_sub(1));
        Ok(AddedRule {
            id,
            warnings: parsed.warnings,
        })
    }

    pub fn rules(&self) -> &[StyleRule] {
        &self.rules
    }

    fn invalidate_all(&mut self) {
        self.cache.clear();
        self.meta.clear();
        self.dirty.clear();
        self.inline_warnings.clear();
    }

    /// Marks `node`'s style stale. Its cached descendants are invalidated
    /// lazily because recomputing `node` changes its epoch.
    pub fn mark_dirty(&mut self, node: DomId) {
        self.dirty.insert(node);
    }

    /// The computed style of `node`, computed on demand. Returns `None` for an
    /// id that does not belong to `dom`.
    pub fn computed(&mut self, dom: &Dom, node: DomId) -> Option<&ComputedStyle> {
        dom.node(node)?;
        self.ensure(dom, node);
        self.cache.get(&node)
    }

    /// The version of `node`'s cached style; changes on every recomputation.
    pub fn style_version(&self, node: DomId) -> Option<u64> {
        self.meta.get(&node).map(|meta| meta.epoch)
    }

    /// Computes styles for every node connected to `dom`'s document in
    /// document order and returns the whole cache. Entries for nodes no longer
    /// connected to the document are dropped so the map reflects the live tree.
    pub fn computed_map(&mut self, dom: &Dom) -> &HashMap<DomId, ComputedStyle> {
        let document = dom.document();
        let mut live = Vec::new();
        live.push(document);
        live.extend(dom.descendants(document));
        for &node in &live {
            self.ensure(dom, node);
        }
        let live: HashSet<DomId> = live.into_iter().collect();
        self.cache.retain(|node, _| live.contains(node));
        self.meta.retain(|node, _| live.contains(node));
        self.inline_warnings.retain(|node, _| live.contains(node));
        self.dirty.retain(|node| live.contains(node));
        &self.cache
    }

    /// Warnings recorded while parsing the element's inline `style` attribute
    /// during its last computation.
    pub fn inline_warnings(&self, node: DomId) -> &[StyleParseWarning] {
        self.inline_warnings.get(&node).map(Vec::as_slice).unwrap_or(&[])
    }

    fn ensure(&mut self, dom: &Dom, node: DomId) {
        let Some(dom_node) = dom.node(node) else {
            return;
        };
        let parent = dom_node.parent();
        let parent_epoch = match parent {
            Some(parent_id) => {
                self.ensure(dom, parent_id);
                self.meta.get(&parent_id).map_or(0, |meta| meta.epoch)
            }
            None => 0,
        };
        let needs_recompute = self.dirty.contains(&node)
            || match self.meta.get(&node) {
                Some(meta) => meta.parent_epoch != parent_epoch || !self.cache.contains_key(&node),
                None => true,
            };
        if !needs_recompute {
            return;
        }
        let computed = {
            let parent_style = parent.and_then(|parent_id| self.cache.get(&parent_id));
            compute_style(&self.rules, dom, node, parent_style)
        };
        let Some((style, warnings)) = computed else {
            return;
        };
        self.dirty.remove(&node);
        self.next_epoch = self.next_epoch.wrapping_add(1);
        let epoch = self.next_epoch;
        self.cache.insert(node, style);
        self.meta.insert(node, StyleMeta { epoch, parent_epoch });
        if warnings.is_empty() {
            self.inline_warnings.remove(&node);
        } else {
            self.inline_warnings.insert(node, warnings);
        }
    }
}

impl Default for StyleEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::parse_stylesheet;

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() < 0.001
    }

    fn style_of(engine: &mut StyleEngine, dom: &Dom, node: DomId) -> ComputedStyle {
        match engine.computed(dom, node) {
            Some(style) => style.clone(),
            None => panic!("expected a computed style"),
        }
    }

    fn engine_with(css: &str) -> StyleEngine {
        let mut engine = StyleEngine::new();
        let sheet = crate::css::parse_stylesheet(css);
        assert!(sheet.warnings.is_empty(), "unexpected warnings: {:?}", sheet.warnings);
        engine.set_stylesheet(sheet);
        engine
    }

    fn tree() -> (Dom, DomId, DomId) {
        let mut dom = Dom::new();
        let document = dom.document();
        let html = dom.create_element("html");
        let body = dom.create_element("body");
        if let Err(error) = dom.append_child(document, html) {
            panic!("html should attach: {error}");
        }
        if let Err(error) = dom.append_child(html, body) {
            panic!("body should attach: {error}");
        }
        (dom, html, body)
    }

    fn child(dom: &mut Dom, parent: DomId, tag: &str, id: Option<&str>) -> DomId {
        let node = dom.create_element(tag);
        if let Some(id) = id
            && let Err(error) = dom.set_attribute(node, "id", id)
        {
            panic!("set id failed: {error}");
        }
        if let Err(error) = dom.append_child(parent, node) {
            panic!("append failed: {error}");
        }
        node
    }

    #[test]
    fn rgba_parses_hex_forms() {
        let red = Rgba::parse("#f00");
        assert_eq!(red, Some(Rgba::new(1.0, 0.0, 0.0, 1.0)));
        assert_eq!(Rgba::parse("#ff0000"), Some(Rgba::new(1.0, 0.0, 0.0, 1.0)));
        let half = Rgba::parse("#00ff0080");
        match half {
            Some(color) => {
                assert!(approx(color.r, 0.0));
                assert!(approx(color.g, 1.0));
                assert!(approx(color.a, 128.0 / 255.0));
            }
            None => panic!("#00ff0080 should parse"),
        }
        assert!(Rgba::parse("#f0f8").is_some());
        assert_eq!(Rgba::parse("#ggg"), None);
        assert_eq!(Rgba::parse("#12"), None);
    }

    #[test]
    fn rgba_parses_functional_forms() {
        assert_eq!(Rgba::parse("rgb(255, 0, 0)"), Some(Rgba::new(1.0, 0.0, 0.0, 1.0)));
        assert_eq!(
            Rgba::parse("rgba(0, 128, 255, 0.5)"),
            Some(Rgba::new(0.0, 128.0 / 255.0, 1.0, 0.5))
        );
        assert_eq!(Rgba::parse("rgb(100%, 0%, 50%)"), Some(Rgba::new(1.0, 0.0, 0.5, 1.0)));
        assert_eq!(Rgba::parse("rgb(1, 2)"), None);
        assert_eq!(Rgba::parse("rgb(a, b, c)"), None);
        assert_eq!(Rgba::parse("notacolor"), None);
    }

    #[test]
    fn rgba_parses_the_named_table_and_aliases() {
        assert_eq!(Rgba::parse("black"), Some(Rgba::BLACK));
        assert_eq!(Rgba::parse("WHITE"), Some(Rgba::WHITE));
        assert_eq!(Rgba::parse("transparent"), Some(Rgba::TRANSPARENT));
        assert_eq!(Rgba::parse("red"), Some(Rgba::from_rgba8([255, 0, 0, 255])));
        assert_eq!(Rgba::parse("grey"), Rgba::parse("gray"));
        assert_eq!(Rgba::parse("cyan"), Rgba::parse("aqua"));
        assert_eq!(Rgba::parse("rebeccapurple"), None);
    }

    #[test]
    fn user_agent_defaults_cover_block_inline_hidden_and_body() {
        let mut dom = Dom::new();
        let document = dom.document();
        let html = dom.create_element("html");
        let body = dom.create_element("body");
        let span = dom.create_element("span");
        let div = dom.create_element("div");
        let head = dom.create_element("head");
        let script = dom.create_element("script");
        for (parent, child) in [
            (document, html),
            (html, body),
            (body, span),
            (body, div),
            (body, head),
            (body, script),
        ] {
            if let Err(error) = dom.append_child(parent, child) {
                panic!("attach failed: {error}");
            }
        }
        let mut engine = StyleEngine::new();
        let body_style = style_of(&mut engine, &dom, body);
        assert_eq!(body_style.display, Display::Block);
        assert_eq!(body_style.margin, Edges::all(SizeValue::Px(8.0)));
        assert_eq!(style_of(&mut engine, &dom, span).display, Display::Inline);
        assert_eq!(style_of(&mut engine, &dom, div).display, Display::Block);
        assert_eq!(style_of(&mut engine, &dom, head).display, Display::None);
        assert_eq!(style_of(&mut engine, &dom, script).display, Display::None);
        assert_eq!(user_agent_style("style")[0].value, Value::Display(Display::None));
        assert_eq!(user_agent_style("title")[0].value, Value::Display(Display::None));
        assert_eq!(user_agent_style("meta")[0].value, Value::Display(Display::None));
        assert_eq!(user_agent_style("link")[0].value, Value::Display(Display::None));
        assert_eq!(user_agent_style("template")[0].value, Value::Display(Display::None));
    }

    #[test]
    fn textarea_defaults_and_contenteditable_white_space() {
        assert!(contenteditable_value_is_editable(""));
        assert!(contenteditable_value_is_editable("true"));
        assert!(contenteditable_value_is_editable("TRUE"));
        assert!(contenteditable_value_is_editable("plaintext-only"));
        assert!(!contenteditable_value_is_editable("false"));
        assert!(!contenteditable_value_is_editable("inherit"));

        let mut dom = Dom::new();
        let document = dom.document();
        let html = dom.create_element("html");
        let body = dom.create_element("body");
        let textarea = dom.create_element("textarea");
        let editable = dom.create_element("div");
        let plain = dom.create_element("div");
        let overridden = dom.create_element("div");
        for (parent, child) in [
            (document, html),
            (html, body),
            (body, textarea),
            (body, editable),
            (body, plain),
            (body, overridden),
        ] {
            if let Err(error) = dom.append_child(parent, child) {
                panic!("attach failed: {error}");
            }
        }
        for (node, value) in [
            (textarea, ""),
            (editable, "true"),
            (plain, "false"),
            (overridden, "plaintext-only"),
        ] {
            if let Err(error) = dom.set_attribute(node, "contenteditable", value) {
                panic!("set attribute failed: {error}");
            }
        }
        let mut engine = StyleEngine::new();
        let sheet = parse_stylesheet("div { white-space: normal; } #none { color: red; }");
        engine.set_stylesheet(sheet);
        // The `div { white-space: normal; }` rule overrides the UA pre-wrap
        // default for editing hosts (author normal beats UA normal).
        let textarea_style = style_of(&mut engine, &dom, textarea);
        assert_eq!(textarea_style.display, Display::Block);
        assert_eq!(textarea_style.white_space, WhiteSpace::PreWrap);
        assert_eq!(textarea_style.font_family.as_deref(), Some("monospace"));
        assert_eq!(textarea_style.width, SizeValue::Px(TEXTAREA_DEFAULT_WIDTH_PX));
        assert_eq!(textarea_style.height, SizeValue::Px(TEXTAREA_DEFAULT_HEIGHT_PX));
        assert_eq!(textarea_style.padding, Edges::all(LengthValue::Px(2.0)));
        assert_eq!(textarea_style.border_width, Edges::all(1.0));
        assert_eq!(
            textarea_style.border_color,
            Edges::all(Rgba::from_rgba8([0x88, 0x88, 0x88, 255]))
        );
        assert_eq!(
            style_of(&mut engine, &dom, editable).white_space,
            WhiteSpace::Normal,
            "the author rule wins over the UA editing-host default"
        );
        assert_eq!(
            style_of(&mut engine, &dom, plain).white_space,
            WhiteSpace::Normal,
            "contenteditable=false is not an editing host"
        );
        let title_attr = user_agent_style("textarea");
        assert!(
            title_attr
                .iter()
                .any(|declaration| declaration.value == Value::WhiteSpace(WhiteSpace::PreWrap)),
            "the UA textarea style declares pre-wrap"
        );
    }

    #[test]
    fn editing_host_defaults_to_pre_wrap_when_author_does_not_set_white_space() {
        let mut dom = Dom::new();
        let document = dom.document();
        let html = dom.create_element("html");
        let body = dom.create_element("body");
        let editable = dom.create_element("div");
        let bracketed = dom.create_element("div");
        for (parent, child) in [(document, html), (html, body), (body, editable), (body, bracketed)] {
            if let Err(error) = dom.append_child(parent, child) {
                panic!("attach failed: {error}");
            }
        }
        if let Err(error) = dom.set_attribute(editable, "contenteditable", "plaintext-only") {
            panic!("set attribute failed: {error}");
        }
        if let Err(error) = dom.set_attribute(bracketed, "contenteditable", "false") {
            panic!("set attribute failed: {error}");
        }
        let mut engine = StyleEngine::new();
        assert_eq!(style_of(&mut engine, &dom, editable).white_space, WhiteSpace::PreWrap);
        assert_eq!(style_of(&mut engine, &dom, bracketed).white_space, WhiteSpace::Normal);
    }

    #[test]
    fn headings_get_ua_font_sizes_and_bold_weight() {
        let mut dom = Dom::new();
        let document = dom.document();
        let html = dom.create_element("html");
        let body = dom.create_element("body");
        let h1 = dom.create_element("h1");
        let h2 = dom.create_element("h2");
        let h3 = dom.create_element("h3");
        let h4 = dom.create_element("h4");
        for (parent, child) in [
            (document, html),
            (html, body),
            (body, h1),
            (body, h2),
            (body, h3),
            (body, h4),
        ] {
            if let Err(error) = dom.append_child(parent, child) {
                panic!("attach failed: {error}");
            }
        }
        let mut engine = StyleEngine::new();
        assert!(approx(style_of(&mut engine, &dom, h1).font_size, 32.0));
        assert!(approx(style_of(&mut engine, &dom, h2).font_size, 24.0));
        assert!(approx(style_of(&mut engine, &dom, h3).font_size, 16.0 * 1.17));
        assert_eq!(style_of(&mut engine, &dom, h1).font_weight, 700);
        assert_eq!(style_of(&mut engine, &dom, h4).font_weight, 700);
        assert!(approx(style_of(&mut engine, &dom, h4).font_size, 16.0));
    }

    #[test]
    fn inheritance_copies_inherited_properties_only() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", Some("kid"));
        let mut engine = engine_with(
            "#parent { color: red; font-size: 20px; font-weight: bold; font-family: Inter, sans-serif; \
             line-height: 1.5; text-align: center; white-space: nowrap; visibility: hidden; \
             background-color: blue; }",
        );
        let kid_style = style_of(&mut engine, &dom, kid);
        assert_eq!(kid_style.color, Rgba::parse("red").unwrap_or(Rgba::BLACK));
        assert!(approx(kid_style.font_size, 20.0));
        assert_eq!(kid_style.font_weight, 700);
        assert_eq!(kid_style.font_family, Some("Inter, sans-serif".to_owned()));
        assert_eq!(kid_style.line_height, LineHeight::Number(1.5));
        assert_eq!(kid_style.text_align, TextAlign::Center);
        assert_eq!(kid_style.white_space, WhiteSpace::NoWrap);
        assert_eq!(kid_style.visibility, Visibility::Hidden);
        assert_eq!(kid_style.background_color, Rgba::TRANSPARENT);
    }

    #[test]
    fn font_size_em_resolves_against_the_parent_and_rem_against_the_root() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let em_kid = child(&mut dom, parent, "div", Some("em-child"));
        let rem_kid = child(&mut dom, parent, "div", Some("rem-child"));
        let mut engine =
            engine_with("#parent { font-size: 20px; } #em-child { font-size: 1.5em; } #rem-child { font-size: 2rem; }");
        assert!(approx(style_of(&mut engine, &dom, parent).font_size, 20.0));
        assert!(approx(style_of(&mut engine, &dom, em_kid).font_size, 30.0));
        assert!(approx(style_of(&mut engine, &dom, rem_kid).font_size, 32.0));
    }

    #[test]
    fn inherit_and_initial_keywords_apply_to_any_property() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", Some("kid"));
        let mut engine = engine_with(
            "#parent { color: red; background-color: blue; font-size: 20px; } \
             #kid { color: initial; background-color: inherit; font-size: inherit; }",
        );
        let kid_style = style_of(&mut engine, &dom, kid);
        assert_eq!(kid_style.color, Rgba::BLACK);
        assert_eq!(
            kid_style.background_color,
            Rgba::parse("blue").unwrap_or(Rgba::TRANSPARENT)
        );
        assert!(approx(kid_style.font_size, 20.0));
    }

    #[test]
    fn cascade_orders_ua_author_inline_and_importance() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("target"));
        let mut engine = engine_with(
            "div { color: red; } \
             #target { color: green; } \
             #target { color: blue; } \
             #target { color: yellow !important; }",
        );
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("yellow").unwrap_or(Rgba::BLACK)
        );
        if let Err(error) = dom.set_attribute(node, "style", "color: black;") {
            panic!("set style failed: {error}");
        }
        engine.mark_dirty(node);
        // Author !important beats normal inline.
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("yellow").unwrap_or(Rgba::BLACK)
        );
        if let Err(error) = dom.set_attribute(node, "style", "color: black !important;") {
            panic!("set style failed: {error}");
        }
        engine.mark_dirty(node);
        // Inline !important beats author !important.
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("black").unwrap_or(Rgba::WHITE)
        );
        if let Err(error) = dom.set_attribute(node, "style", "color: black;") {
            panic!("set style failed: {error}");
        }
        let mut engine = engine_with("div { color: red; }");
        // Inline normal beats author normal.
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("black").unwrap_or(Rgba::WHITE)
        );
        // UA normal (body margin) loses to an author rule.
        let mut engine2 = engine_with("body { margin: 0; }");
        let body_style = style_of(&mut engine2, &dom, body);
        assert_eq!(body_style.margin, Edges::all(SizeValue::Px(0.0)));
    }

    #[test]
    fn source_order_breaks_specificity_ties() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("target"));
        let mut engine = engine_with(".a { color: red; } .b { color: green; } .c { color: blue; }");
        if let Err(error) = dom.set_attribute(node, "class", "a b c") {
            panic!("set class failed: {error}");
        }
        engine.mark_dirty(node);
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK)
        );
    }

    #[test]
    fn selector_matching_handles_descendant_child_compound_and_lists() {
        let (mut dom, _, body) = tree();
        let outer = child(&mut dom, body, "section", Some("outer"));
        let inner = child(&mut dom, outer, "div", None);
        if let Err(error) = dom.set_attribute(inner, "class", "panel wide") {
            panic!("set class failed: {error}");
        }
        let deep = child(&mut dom, inner, "span", None);
        let mut engine = engine_with(
            ".panel span { color: red; } \
             section > div { font-size: 20px; } \
             div.panel.wide { font-weight: bold; } \
             * { text-align: center; } \
             span, p { visibility: hidden; }",
        );
        assert_eq!(
            style_of(&mut engine, &dom, deep).color,
            Rgba::parse("red").unwrap_or(Rgba::BLACK)
        );
        assert!(approx(style_of(&mut engine, &dom, inner).font_size, 20.0));
        assert_eq!(style_of(&mut engine, &dom, inner).font_weight, 700);
        assert_eq!(style_of(&mut engine, &dom, outer).text_align, TextAlign::Center);
        assert_eq!(style_of(&mut engine, &dom, deep).visibility, Visibility::Hidden);
        assert_eq!(style_of(&mut engine, &dom, inner).visibility, Visibility::Visible);
    }

    #[test]
    fn child_combinator_does_not_match_grandchildren() {
        let (mut dom, _, body) = tree();
        let outer = child(&mut dom, body, "section", None);
        let inner = child(&mut dom, outer, "div", None);
        let deep = child(&mut dom, inner, "span", None);
        let mut engine = engine_with("section > span { color: red; }");
        assert_eq!(style_of(&mut engine, &dom, deep).color, Rgba::BLACK);
    }

    #[test]
    fn border_color_defaults_to_the_current_color() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("box"));
        let mut engine = engine_with("#box { color: red; border-style: solid; border-width: 2px; }");
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(
            style.border_color,
            Edges::all(Rgba::parse("red").unwrap_or(Rgba::BLACK))
        );
        assert_eq!(style.border_width, Edges::all(2.0));
        assert_eq!(style.border_style, Edges::all(BorderStyle::Solid));
    }

    #[test]
    fn border_width_is_zero_when_the_border_style_is_none() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("box"));
        let mut engine = engine_with("#box { border-width: 5px; }");
        assert_eq!(style_of(&mut engine, &dom, node).border_width, Edges::all(0.0));
    }

    #[test]
    fn mark_dirty_on_a_parent_recomputes_inherited_values_for_descendants() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", None);
        let mut engine = engine_with("#parent { color: red; }");
        assert_eq!(
            style_of(&mut engine, &dom, kid).color,
            Rgba::parse("red").unwrap_or(Rgba::BLACK)
        );
        if let Err(error) = dom.set_attribute(parent, "style", "color: blue;") {
            panic!("set style failed: {error}");
        }
        engine.mark_dirty(parent);
        assert_eq!(
            style_of(&mut engine, &dom, kid).color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK)
        );
    }

    #[test]
    fn mark_dirty_on_a_child_does_not_recompute_the_parent() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", None);
        let mut engine = engine_with("#parent { color: red; } div { font-size: 12px; }");
        let _ = style_of(&mut engine, &dom, parent);
        let _ = style_of(&mut engine, &dom, kid);
        let parent_version = engine.style_version(parent);
        if let Err(error) = dom.set_attribute(kid, "style", "color: blue;") {
            panic!("set style failed: {error}");
        }
        engine.mark_dirty(kid);
        assert_eq!(
            style_of(&mut engine, &dom, kid).color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK)
        );
        assert_eq!(engine.style_version(parent), parent_version);
    }

    #[test]
    fn add_rule_returns_an_id_and_participates_in_the_cascade() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("target"));
        let mut engine = StyleEngine::new();
        let first = match engine.add_rule("#target", "color: red; font-size: 18px;") {
            Ok(added) => added,
            Err(error) => panic!("rule should parse: {error}"),
        };
        assert_eq!(first.id, RuleId(0));
        assert!(first.warnings.is_empty());
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("red").unwrap_or(Rgba::BLACK)
        );
        assert!(approx(style_of(&mut engine, &dom, node).font_size, 18.0));
        let second = match engine.add_rule("#target", "color: blue;") {
            Ok(added) => added,
            Err(error) => panic!("rule should parse: {error}"),
        };
        assert_eq!(second.id, RuleId(1));
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK)
        );
        assert_eq!(engine.rules().len(), 2);
        if let Err(error) = engine.add_rule("div > ", "color: red;") {
            assert!(!error.reason.is_empty());
        } else {
            panic!("an invalid selector should be rejected");
        }
        assert_eq!(engine.rules().len(), 2);
    }

    #[test]
    fn add_rule_reports_declaration_warnings_without_dropping_the_rule() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("target"));
        let mut engine = StyleEngine::new();
        let added = match engine.add_rule("#target", "color: red; width: 10vh;") {
            Ok(added) => added,
            Err(error) => panic!("rule should parse: {error}"),
        };
        assert_eq!(added.warnings.len(), 1);
        assert_eq!(added.warnings[0].property, "width");
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(style.color, Rgba::parse("red").unwrap_or(Rgba::BLACK));
        assert_eq!(style.width, SizeValue::Auto);
    }

    #[test]
    fn inline_style_warnings_are_recorded_per_node() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", None);
        if let Err(error) = dom.set_attribute(node, "style", "color: red; width: 10vh; height: 20px;") {
            panic!("set style failed: {error}");
        }
        let mut engine = StyleEngine::new();
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(style.color, Rgba::parse("red").unwrap_or(Rgba::BLACK));
        assert_eq!(style.width, SizeValue::Auto);
        assert_eq!(style.height, SizeValue::Px(20.0));
        let warnings = engine.inline_warnings(node);
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].property, "width");
        assert_eq!(warnings[0].value, "10vh");
    }

    #[test]
    fn computed_map_covers_the_connected_tree_and_drops_detached_entries() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", None);
        let mut engine = engine_with("div { color: red; }");
        let map = engine.computed_map(&dom);
        assert!(map.contains_key(&dom.document()));
        assert!(map.contains_key(&node));
        if let Err(error) = dom.remove(node) {
            panic!("remove failed: {error}");
        }
        let map = engine.computed_map(&dom);
        assert!(!map.contains_key(&node));
    }

    #[test]
    fn set_stylesheet_replaces_previous_rules() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", None);
        let mut engine = engine_with("div { color: red; }");
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("red").unwrap_or(Rgba::BLACK)
        );
        engine.set_stylesheet(crate::css::parse_stylesheet("div { color: blue; }"));
        assert_eq!(
            style_of(&mut engine, &dom, node).color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK)
        );
    }

    #[test]
    fn text_nodes_inherit_from_their_parent() {
        let (mut dom, _, body) = tree();
        let div = child(&mut dom, body, "div", None);
        let text = dom.create_text("hello");
        if let Err(error) = dom.append_child(div, text) {
            panic!("attach failed: {error}");
        }
        let mut engine = engine_with("div { color: green; font-size: 18px; }");
        let text_style = style_of(&mut engine, &dom, text);
        assert_eq!(text_style.color, Rgba::parse("green").unwrap_or(Rgba::BLACK));
        assert!(approx(text_style.font_size, 18.0));
        assert_eq!(text_style.display, Display::Inline);
    }

    fn custom(style: &ComputedStyle, name: &str) -> Option<String> {
        style.custom_properties.get(name).cloned()
    }

    #[test]
    fn custom_properties_inherit_substitute_fallbacks_and_nest() {
        let (mut dom, _, body) = tree();
        let outer = child(&mut dom, body, "div", Some("outer"));
        let inner = child(&mut dom, outer, "div", Some("inner"));
        let mut engine = engine_with(
            "#outer { --color: red; --size: 4px; --alias: var(--color); color: var(--alias); }
             #inner { --color: blue; color: var(--color); --comma: var(--missing, 1px, 2px);
                      --nested: var(--missing, var(--size, 9px)); }",
        );
        let outer_style = style_of(&mut engine, &dom, outer);
        assert_eq!(outer_style.color, Rgba::parse("red").unwrap_or(Rgba::BLACK));
        assert_eq!(custom(&outer_style, "--color").as_deref(), Some("red"));
        assert_eq!(
            custom(&outer_style, "--alias").as_deref(),
            Some("red"),
            "custom property values substitute var() at computed-value time"
        );
        let inner_style = style_of(&mut engine, &dom, inner);
        assert_eq!(
            inner_style.color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK),
            "the descendant override changes the resolved value"
        );
        assert_eq!(
            custom(&inner_style, "--size").as_deref(),
            Some("4px"),
            "custom properties inherit by default"
        );
        assert_eq!(custom(&inner_style, "--color").as_deref(), Some("blue"));
        assert_eq!(
            custom(&inner_style, "--comma").as_deref(),
            Some("1px, 2px"),
            "a fallback may contain commas"
        );
        assert_eq!(
            custom(&inner_style, "--nested").as_deref(),
            Some("4px"),
            "fallbacks nest var() references"
        );
    }

    #[test]
    fn undefined_and_invalid_var_make_the_property_unset() {
        let (mut dom, _, body) = tree();
        let outer = child(&mut dom, body, "div", Some("outer"));
        let mut engine =
            engine_with("#outer { color: red; color: var(--undefined); background-color: var(--undefined); }");
        let style = style_of(&mut engine, &dom, outer);
        assert_eq!(
            style.color,
            Rgba::BLACK,
            "a failed var() unsets an inherited property (inherit from parent) instead of keeping red"
        );
        assert_eq!(
            style.background_color,
            Rgba::TRANSPARENT,
            "non-inherited reverts to initial"
        );
        // A fallback with a usable value keeps the declaration valid.
        let fallback = child(&mut dom, body, "div", Some("fallback"));
        engine.set_stylesheet(crate::css::parse_stylesheet(
            "#fallback { color: var(--missing, orange); background-color: var(--missing, #010203); }",
        ));
        let style = style_of(&mut engine, &dom, fallback);
        assert_eq!(style.color, Rgba::parse("orange").unwrap_or(Rgba::BLACK));
        assert_eq!(style.background_color, Rgba::from_rgba8([1, 2, 3, 255]));
        // A substituted value that does not parse is invalid at computed-value time.
        let bad = child(&mut dom, body, "div", Some("bad"));
        engine.set_stylesheet(crate::css::parse_stylesheet(
            "#bad { --bad: 4px solid; color: red; color: var(--bad); }",
        ));
        assert_eq!(style_of(&mut engine, &dom, bad).color, Rgba::BLACK);
    }

    #[test]
    fn shorthands_with_var_expand_after_substitution() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("padded"));
        let mut engine = engine_with("#padded { --p: 4px 8px; padding: var(--p); }");
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(style.padding.top, LengthValue::Px(4.0));
        assert_eq!(style.padding.right, LengthValue::Px(8.0));
        assert_eq!(style.padding.bottom, LengthValue::Px(4.0));
        assert_eq!(style.padding.left, LengthValue::Px(8.0));
        // A later longhand declaration still wins its own longhand.
        let node = child(&mut dom, body, "div", Some("override"));
        engine.set_stylesheet(crate::css::parse_stylesheet(
            "#override { --p: 4px 8px; padding: var(--p); padding-top: 1px; }",
        ));
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(style.padding.top, LengthValue::Px(1.0));
        assert_eq!(style.padding.left, LengthValue::Px(8.0));
    }

    #[test]
    fn custom_property_names_are_case_sensitive_and_important_follows_the_cascade() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("cased"));
        let mut engine = engine_with(
            "#cased { --Foo: 1px; --foo: 2px; width: var(--Foo); height: var(--foo);
                      --color: red !important; --color: blue; }",
        );
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(style.width, SizeValue::Px(1.0));
        assert_eq!(style.height, SizeValue::Px(2.0));
        assert_eq!(custom(&style, "--Foo").as_deref(), Some("1px"));
        assert_eq!(custom(&style, "--foo").as_deref(), Some("2px"));
        assert_eq!(custom(&style, "--color").as_deref(), Some("red"));

        // Inline normal loses to author !important; inline !important wins.
        if let Err(error) = dom.set_attribute(node, "style", "--color: green;") {
            panic!("set style failed: {error}");
        }
        engine.set_stylesheet(crate::css::parse_stylesheet("#cased { --color: red !important; }"));
        assert_eq!(
            custom(&style_of(&mut engine, &dom, node), "--color").as_deref(),
            Some("red")
        );
        if let Err(error) = dom.set_attribute(node, "style", "--color: green !important;") {
            panic!("set style failed: {error}");
        }
        engine.mark_dirty(node);
        assert_eq!(
            custom(&style_of(&mut engine, &dom, node), "--color").as_deref(),
            Some("green")
        );
    }

    #[test]
    fn custom_property_cycles_and_self_references_are_guaranteed_invalid() {
        let (mut dom, _, body) = tree();
        let cycle = child(&mut dom, body, "div", Some("cycle"));
        let self_ref = child(&mut dom, body, "div", Some("self"));
        let via_fallback = child(&mut dom, body, "div", Some("fallback-cycle"));
        let mut engine = engine_with(
            "#cycle { --a: var(--b); --b: var(--a); color: var(--a, green); background-color: var(--a); }
             #self { --self: var(--self); color: var(--self, blue); }
             #fallback-cycle { --p: var(--q, var(--p)); --q: 5px; width: var(--p, 3px); height: var(--q); }",
        );
        let style = style_of(&mut engine, &dom, cycle);
        assert_eq!(custom(&style, "--a"), None, "cycle members are guaranteed-invalid");
        assert_eq!(custom(&style, "--b"), None);
        assert_eq!(
            style.color,
            Rgba::parse("green").unwrap_or(Rgba::BLACK),
            "a var() falling back to a constant survives an invalid custom property"
        );
        assert_eq!(style.background_color, Rgba::TRANSPARENT);

        let style = style_of(&mut engine, &dom, self_ref);
        assert_eq!(custom(&style, "--self"), None);
        assert_eq!(style.color, Rgba::parse("blue").unwrap_or(Rgba::BLACK));

        let style = style_of(&mut engine, &dom, via_fallback);
        assert_eq!(
            custom(&style, "--p"),
            None,
            "a reference in a fallback counts as a dependency"
        );
        assert_eq!(custom(&style, "--q").as_deref(), Some("5px"));
        assert_eq!(style.width, SizeValue::Px(3.0));
        assert_eq!(style.height, SizeValue::Px(5.0));
    }

    #[test]
    fn custom_property_empty_and_css_wide_keywords_work() {
        let (mut dom, _, body) = tree();
        let node = child(&mut dom, body, "div", Some("empty"));
        let mut engine = engine_with(
            "#empty { --empty:; --reset: initial; --inherit: inherit; background-color: var(--empty, red); }",
        );
        let style = style_of(&mut engine, &dom, node);
        assert_eq!(custom(&style, "--empty").as_deref(), Some(""));
        assert_eq!(custom(&style, "--reset"), None);
        assert_eq!(custom(&style, "--inherit"), None);
        assert_eq!(
            style.background_color,
            Rgba::TRANSPARENT,
            "an empty custom value substitutes empty and fails to parse"
        );
        // `initial` on a custom property removes an inherited value.
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", Some("kid"));
        engine.set_stylesheet(crate::css::parse_stylesheet(
            "#parent { --keep: red; --drop: blue; } #kid { --drop: initial; color: var(--drop, green); background-color: var(--keep); }",
        ));
        let _ = style_of(&mut engine, &dom, parent);
        let style = style_of(&mut engine, &dom, kid);
        assert_eq!(custom(&style, "--keep").as_deref(), Some("red"));
        assert_eq!(custom(&style, "--drop"), None);
        assert_eq!(style.color, Rgba::parse("green").unwrap_or(Rgba::BLACK));
        assert_eq!(style.background_color, Rgba::parse("red").unwrap_or(Rgba::BLACK));
    }

    #[test]
    fn changing_an_ancestor_custom_property_recomputes_descendants() {
        let (mut dom, _, body) = tree();
        let outer = child(&mut dom, body, "div", Some("outer"));
        let kid = child(&mut dom, outer, "div", Some("kid"));
        let mut engine =
            engine_with("#outer { --color: red; } #kid { color: var(--color); background-color: var(--color); }");
        let style = style_of(&mut engine, &dom, kid);
        assert_eq!(style.color, Rgba::parse("red").unwrap_or(Rgba::BLACK));
        if let Err(error) = dom.set_attribute(outer, "style", "--color: blue;") {
            panic!("set style failed: {error}");
        }
        engine.mark_dirty(outer);
        let style = style_of(&mut engine, &dom, kid);
        assert_eq!(
            style.color,
            Rgba::parse("blue").unwrap_or(Rgba::BLACK),
            "an ancestor's custom property override lazily invalidates descendants"
        );
        assert_eq!(style.background_color, Rgba::parse("blue").unwrap_or(Rgba::BLACK));
    }

    #[test]
    fn transform_and_transform_origin_are_not_inherited_and_var_substitutes() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", Some("kid"));
        let mut engine =
            engine_with("#parent { --dx: 10px; transform: translate(var(--dx), 0); transform-origin: left top; }");
        let parent_style = style_of(&mut engine, &dom, parent);
        assert_eq!(
            parent_style.transform.ops,
            vec![TransformOp::Translate {
                x: LengthValue::Px(10.0),
                y: LengthValue::Px(0.0),
            }],
            "var() substitution feeds transform parsing"
        );
        assert_eq!(parent_style.transform.css_string(), "translate(10px, 0px)");
        assert_eq!(
            parent_style.transform_origin,
            TransformOrigin {
                x: LengthValue::Percent(0.0),
                y: LengthValue::Percent(0.0),
            }
        );
        assert_eq!(parent_style.transform_origin.css_string(), "0% 0%");
        let kid_style = style_of(&mut engine, &dom, kid);
        assert!(kid_style.transform.is_none(), "transform is not inherited");
        assert_eq!(kid_style.transform.css_string(), "none");
        assert_eq!(
            kid_style.transform_origin,
            TransformOrigin::default(),
            "transform-origin is not inherited"
        );
    }

    #[test]
    fn transform_none_and_initial_and_inherit_keywords_apply() {
        let (mut dom, _, body) = tree();
        let parent = child(&mut dom, body, "div", Some("parent"));
        let kid = child(&mut dom, parent, "div", Some("kid"));
        let mut engine = engine_with(
            "#parent { transform: scale(2); } #kid { transform: none; } #parent { transform-origin: 10px 20px; } #kid { transform-origin: inherit; }",
        );
        let parent_style = style_of(&mut engine, &dom, parent);
        assert_eq!(parent_style.transform.ops, vec![TransformOp::Scale { x: 2.0, y: 2.0 }]);
        assert_eq!(
            parent_style.transform_origin,
            TransformOrigin {
                x: LengthValue::Px(10.0),
                y: LengthValue::Px(20.0),
            }
        );
        let kid_style = style_of(&mut engine, &dom, kid);
        assert!(kid_style.transform.is_none(), "none resets to the identity");
        assert_eq!(
            kid_style.transform_origin, parent_style.transform_origin,
            "explicit inherit copies the parent's transform-origin"
        );
    }
}
