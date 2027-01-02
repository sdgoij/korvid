//! CSS subset parsing: selectors, stylesheets, declarations and typed values.
//!
//! Supported selectors are type, universal `*`, `.class`, `#id`, compounds,
//! descendant (whitespace) and child (`>`) combinators, and selector lists
//! (`,`). Attribute, pseudo-class and sibling selectors are not supported and
//! make the rule invalid (reported in [`ParsedStylesheet::warnings`]).
//!
//! Supported at-rules: none. `@media`, `@import` and other at-rules are skipped
//! with a warning naming the at-rule; their bodies are never parsed as rules.
//!
//! Invalid declarations (unknown properties, unsupported units, malformed
//! values) are dropped individually and reported as [`StyleParseWarning`]s;
//! the rest of the rule still applies, matching CSS error recovery.
//!
//! **Custom properties.** A declaration whose name starts with `--` is a custom
//! property: the name is kept exactly as written (case-sensitive), its value is
//! stored as raw token text (trimmed, `!important` split off and recorded) and
//! an empty value (`--x:;`) is valid. `--` alone is reserved by CSS Variables
//! and rejected; escapes in names and values are not supported (the input is
//! taken literally). A normal property whose value contains a `var()` function
//! token is kept as an [`PropertyName::Unresolved`] declaration with its raw
//! text; the cascade substitutes the `var()` functions and re-parses it (so a
//! shorthand like `padding: var(--p)` expands after substitution). `var()`
//! inside quoted strings is not recognised, and `url()` is not special-cased.

use std::fmt;

use crate::dom::{Dom, DomId, NodeKind};
use crate::style::{
    AlignItems, AlignSelf, BorderStyle, BoxSizing, Display, FlexDirection, FlexWrap, FontSizeValue, JustifyContent,
    LengthValue, LineHeight, Overflow, Position, Rgba, SizeValue, TextAlign, Transform, TransformOp, TransformOrigin,
    Visibility, WhiteSpace, parse_number_token,
};

/// A selector combinator between two compound selectors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combinator {
    /// Whitespace: the right compound matches a descendant of the left.
    Descendant,
    /// `>`: the right compound matches a direct child of the left.
    Child,
}

/// One compound selector: simple selectors that all apply to one element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompoundSelector {
    /// `Some(tag)` for a type selector; `None` for `*` or no type selector.
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
}

/// A complex selector: compounds joined by combinators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    compounds: Vec<CompoundSelector>,
    /// `combinators[i]` connects `compounds[i]` and `compounds[i + 1]`.
    combinators: Vec<Combinator>,
}

/// Specificity `(ids, classes, types)`; larger tuples win.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Specificity {
    pub ids: u32,
    pub classes: u32,
    pub types: u32,
}

impl Selector {
    pub fn specificity(&self) -> Specificity {
        let mut specificity = Specificity::default();
        for compound in &self.compounds {
            if compound.tag.is_some() {
                specificity.types += 1;
            }
            specificity.classes += u32::try_from(compound.classes.len()).unwrap_or(u32::MAX);
            if compound.id.is_some() {
                specificity.ids += 1;
            }
        }
        specificity
    }

    /// Whether the selector matches `node` (elements only; never the document,
    /// text or comment nodes).
    pub fn matches(&self, dom: &Dom, node: DomId) -> bool {
        if self.compounds.is_empty() {
            return false;
        }
        self.matches_from(dom, node, self.compounds.len() - 1)
    }

    fn matches_from(&self, dom: &Dom, node: DomId, index: usize) -> bool {
        if !compound_matches(dom, node, &self.compounds[index]) {
            return false;
        }
        if index == 0 {
            return true;
        }
        match self.combinators[index - 1] {
            Combinator::Child => match dom.parent(node) {
                Some(parent) => self.matches_from(dom, parent, index - 1),
                None => false,
            },
            Combinator::Descendant => {
                let mut current = dom.parent(node);
                while let Some(ancestor) = current {
                    if self.matches_from(dom, ancestor, index - 1) {
                        return true;
                    }
                    current = dom.parent(ancestor);
                }
                false
            }
        }
    }
}

fn compound_matches(dom: &Dom, node: DomId, compound: &CompoundSelector) -> bool {
    let Some(NodeKind::Element { tag }) = dom.kind(node) else {
        return false;
    };
    if let Some(expected) = &compound.tag
        && tag != expected
    {
        return false;
    }
    if let Some(expected_id) = &compound.id
        && dom.get_attribute(node, "id") != Some(expected_id.as_str())
    {
        return false;
    }
    if !compound.classes.is_empty() {
        let Some(class_attribute) = dom.get_attribute(node, "class") else {
            return false;
        };
        let has_class = |name: &str| class_attribute.split_ascii_whitespace().any(|class| class == name);
        if !compound.classes.iter().all(|class| has_class(class)) {
            return false;
        }
    }
    true
}

/// A comma-separated list of selectors.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorList {
    pub selectors: Vec<Selector>,
}

impl SelectorList {
    pub fn matches(&self, dom: &Dom, node: DomId) -> bool {
        self.selectors.iter().any(|selector| selector.matches(dom, node))
    }

    /// The highest specificity among the selectors in the list that match
    /// `node`, or `None` when none match (CSS uses the most specific matching
    /// selector of a list).
    pub fn matching_specificity(&self, dom: &Dom, node: DomId) -> Option<Specificity> {
        self.selectors
            .iter()
            .filter(|selector| selector.matches(dom, node))
            .map(Selector::specificity)
            .max()
    }
}

/// An invalid selector; the rule or CSSOM insertion is rejected with this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectorError {
    pub selector: String,
    pub reason: String,
}

impl fmt::Display for SelectorError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "invalid selector `{}`: {}", self.selector, self.reason)
    }
}

impl std::error::Error for SelectorError {}

/// A declaration that was ignored, with its source line (1-based).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleParseWarning {
    pub line: u32,
    pub property: String,
    pub value: String,
    pub reason: String,
}

impl fmt::Display for StyleParseWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "line {}: `{}: {}` ignored: {}",
            self.line, self.property, self.value, self.reason
        )
    }
}

/// A longhand property in the phase-1 subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Property {
    Display,
    Position,
    Top,
    Right,
    Bottom,
    Left,
    Width,
    Height,
    MinWidth,
    MinHeight,
    MaxWidth,
    MaxHeight,
    MarginTop,
    MarginRight,
    MarginBottom,
    MarginLeft,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    BorderTopWidth,
    BorderRightWidth,
    BorderBottomWidth,
    BorderLeftWidth,
    BorderTopStyle,
    BorderRightStyle,
    BorderBottomStyle,
    BorderLeftStyle,
    BorderTopColor,
    BorderRightColor,
    BorderBottomColor,
    BorderLeftColor,
    BorderRadius,
    BoxSizing,
    OverflowX,
    OverflowY,
    FlexDirection,
    FlexWrap,
    FlexGrow,
    FlexShrink,
    FlexBasis,
    JustifyContent,
    AlignItems,
    AlignSelf,
    RowGap,
    ColumnGap,
    ZIndex,
    Opacity,
    Transform,
    TransformOrigin,
    Color,
    BackgroundColor,
    FontSize,
    FontWeight,
    FontFamily,
    LineHeight,
    TextAlign,
    WhiteSpace,
    Visibility,
}

impl Property {
    /// The CSS property name (longhand).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Display => "display",
            Self::Position => "position",
            Self::Top => "top",
            Self::Right => "right",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Width => "width",
            Self::Height => "height",
            Self::MinWidth => "min-width",
            Self::MinHeight => "min-height",
            Self::MaxWidth => "max-width",
            Self::MaxHeight => "max-height",
            Self::MarginTop => "margin-top",
            Self::MarginRight => "margin-right",
            Self::MarginBottom => "margin-bottom",
            Self::MarginLeft => "margin-left",
            Self::PaddingTop => "padding-top",
            Self::PaddingRight => "padding-right",
            Self::PaddingBottom => "padding-bottom",
            Self::PaddingLeft => "padding-left",
            Self::BorderTopWidth => "border-top-width",
            Self::BorderRightWidth => "border-right-width",
            Self::BorderBottomWidth => "border-bottom-width",
            Self::BorderLeftWidth => "border-left-width",
            Self::BorderTopStyle => "border-top-style",
            Self::BorderRightStyle => "border-right-style",
            Self::BorderBottomStyle => "border-bottom-style",
            Self::BorderLeftStyle => "border-left-style",
            Self::BorderTopColor => "border-top-color",
            Self::BorderRightColor => "border-right-color",
            Self::BorderBottomColor => "border-bottom-color",
            Self::BorderLeftColor => "border-left-color",
            Self::BorderRadius => "border-radius",
            Self::BoxSizing => "box-sizing",
            Self::OverflowX => "overflow-x",
            Self::OverflowY => "overflow-y",
            Self::FlexDirection => "flex-direction",
            Self::FlexWrap => "flex-wrap",
            Self::FlexGrow => "flex-grow",
            Self::FlexShrink => "flex-shrink",
            Self::FlexBasis => "flex-basis",
            Self::JustifyContent => "justify-content",
            Self::AlignItems => "align-items",
            Self::AlignSelf => "align-self",
            Self::RowGap => "row-gap",
            Self::ColumnGap => "column-gap",
            Self::ZIndex => "z-index",
            Self::Opacity => "opacity",
            Self::Transform => "transform",
            Self::TransformOrigin => "transform-origin",
            Self::Color => "color",
            Self::BackgroundColor => "background-color",
            Self::FontSize => "font-size",
            Self::FontWeight => "font-weight",
            Self::FontFamily => "font-family",
            Self::LineHeight => "line-height",
            Self::TextAlign => "text-align",
            Self::WhiteSpace => "white-space",
            Self::Visibility => "visibility",
        }
    }

    /// Whether the property inherits by default.
    pub fn is_inherited(&self) -> bool {
        matches!(
            self,
            Self::Color
                | Self::FontSize
                | Self::FontWeight
                | Self::FontFamily
                | Self::LineHeight
                | Self::TextAlign
                | Self::WhiteSpace
                | Self::Visibility
        )
    }
}

/// A typed CSS value. Shorthands are expanded before a declaration is built,
/// so every declaration pairs a longhand property with one of the matching
/// variants below. `Inherit` and `Initial` are accepted for every property.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Inherit,
    Initial,
    Display(Display),
    Position(Position),
    /// `width`, `height`, `min-*`, `max-*`, `flex-basis`, insets and margins.
    Size(SizeValue),
    /// `padding-*` and gaps.
    Length(LengthValue),
    BorderWidth(f32),
    BorderStyle(BorderStyle),
    Color(Rgba),
    BorderRadius(f32),
    BoxSizing(BoxSizing),
    Overflow(Overflow),
    FlexDirection(FlexDirection),
    FlexWrap(FlexWrap),
    /// `flex-grow`, `flex-shrink`, `opacity`.
    Number(f32),
    JustifyContent(JustifyContent),
    AlignItems(AlignItems),
    AlignSelf(AlignSelf),
    /// `None` is `auto`.
    ZIndex(Option<i32>),
    Transform(Transform),
    TransformOrigin(TransformOrigin),
    FontSize(FontSizeValue),
    FontWeight(u16),
    /// `None` is the initial "no family specified" value.
    FontFamily(Option<String>),
    LineHeight(LineHeight),
    TextAlign(TextAlign),
    WhiteSpace(WhiteSpace),
    Visibility(Visibility),
}

/// What a declaration targets: a typed longhand, a case-sensitive custom
/// property (`--name`), or a supported property whose raw value contains
/// `var()` and is re-parsed in the cascade after substitution.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PropertyName {
    Longhand(Property),
    /// A custom property name including the leading `--`, case preserved.
    Custom(String),
    /// The lowercased name of a supported (shorthand or longhand) property
    /// whose declaration value contains `var()`.
    Unresolved(String),
}

/// A declaration value: parsed for plain declarations, raw token text for
/// custom properties and `var()` declarations.
#[derive(Debug, Clone, PartialEq)]
pub enum DeclarationValue {
    Typed(Value),
    Raw(String),
}

// Ergonomic comparisons so tests can assert a declaration's longhand and typed
// value directly (`assert_eq!(declaration.property, Property::Color)`).
impl PartialEq<Property> for PropertyName {
    fn eq(&self, other: &Property) -> bool {
        matches!(self, Self::Longhand(property) if property == other)
    }
}

impl PartialEq<Value> for DeclarationValue {
    fn eq(&self, other: &Value) -> bool {
        matches!(self, Self::Typed(value) if value == other)
    }
}

/// One longhand, custom-property or unresolved (`var()`) declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Declaration {
    pub property: PropertyName,
    pub value: DeclarationValue,
    pub important: bool,
}

/// A style rule: a selector list and its declarations.
#[derive(Debug, Clone, PartialEq)]
pub struct StyleRule {
    pub selector: SelectorList,
    pub declarations: Vec<Declaration>,
}

/// The result of [`parse_stylesheet`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedStylesheet {
    pub rules: Vec<StyleRule>,
    pub warnings: Vec<StyleParseWarning>,
}

/// The result of [`parse_declarations`]: expanded longhand declarations plus
/// warnings for ignored declarations.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedDeclarations {
    pub declarations: Vec<Declaration>,
    pub warnings: Vec<StyleParseWarning>,
}

fn invalid(property: &str, value: &str, detail: &str) -> String {
    format!("invalid value `{value}` for `{property}`: {detail}")
}

/// The longhands a property name maps to, or `None` for an unsupported name.
/// Shorthands list their expansion order; single properties list themselves.
pub(crate) fn longhand_properties(name: &str) -> Option<&'static [Property]> {
    Some(match name {
        "display" => &[Property::Display],
        "position" => &[Property::Position],
        "top" => &[Property::Top],
        "right" => &[Property::Right],
        "bottom" => &[Property::Bottom],
        "left" => &[Property::Left],
        "width" => &[Property::Width],
        "height" => &[Property::Height],
        "min-width" => &[Property::MinWidth],
        "min-height" => &[Property::MinHeight],
        "max-width" => &[Property::MaxWidth],
        "max-height" => &[Property::MaxHeight],
        "margin" => &[
            Property::MarginTop,
            Property::MarginRight,
            Property::MarginBottom,
            Property::MarginLeft,
        ],
        "margin-top" => &[Property::MarginTop],
        "margin-right" => &[Property::MarginRight],
        "margin-bottom" => &[Property::MarginBottom],
        "margin-left" => &[Property::MarginLeft],
        "padding" => &[
            Property::PaddingTop,
            Property::PaddingRight,
            Property::PaddingBottom,
            Property::PaddingLeft,
        ],
        "padding-top" => &[Property::PaddingTop],
        "padding-right" => &[Property::PaddingRight],
        "padding-bottom" => &[Property::PaddingBottom],
        "padding-left" => &[Property::PaddingLeft],
        "border-width" => &[
            Property::BorderTopWidth,
            Property::BorderRightWidth,
            Property::BorderBottomWidth,
            Property::BorderLeftWidth,
        ],
        "border-top-width" => &[Property::BorderTopWidth],
        "border-right-width" => &[Property::BorderRightWidth],
        "border-bottom-width" => &[Property::BorderBottomWidth],
        "border-left-width" => &[Property::BorderLeftWidth],
        "border-style" => &[
            Property::BorderTopStyle,
            Property::BorderRightStyle,
            Property::BorderBottomStyle,
            Property::BorderLeftStyle,
        ],
        "border-top-style" => &[Property::BorderTopStyle],
        "border-right-style" => &[Property::BorderRightStyle],
        "border-bottom-style" => &[Property::BorderBottomStyle],
        "border-left-style" => &[Property::BorderLeftStyle],
        "border-color" => &[
            Property::BorderTopColor,
            Property::BorderRightColor,
            Property::BorderBottomColor,
            Property::BorderLeftColor,
        ],
        "border-top-color" => &[Property::BorderTopColor],
        "border-right-color" => &[Property::BorderRightColor],
        "border-bottom-color" => &[Property::BorderBottomColor],
        "border-left-color" => &[Property::BorderLeftColor],
        "border-radius" => &[Property::BorderRadius],
        "box-sizing" => &[Property::BoxSizing],
        "overflow" => &[Property::OverflowX, Property::OverflowY],
        "overflow-x" => &[Property::OverflowX],
        "overflow-y" => &[Property::OverflowY],
        "flex" => &[Property::FlexGrow, Property::FlexShrink, Property::FlexBasis],
        "flex-direction" => &[Property::FlexDirection],
        "flex-wrap" => &[Property::FlexWrap],
        "flex-grow" => &[Property::FlexGrow],
        "flex-shrink" => &[Property::FlexShrink],
        "flex-basis" => &[Property::FlexBasis],
        "justify-content" => &[Property::JustifyContent],
        "align-items" => &[Property::AlignItems],
        "align-self" => &[Property::AlignSelf],
        "gap" => &[Property::RowGap, Property::ColumnGap],
        "row-gap" => &[Property::RowGap],
        "column-gap" => &[Property::ColumnGap],
        "z-index" => &[Property::ZIndex],
        "opacity" => &[Property::Opacity],
        "transform" => &[Property::Transform],
        "transform-origin" => &[Property::TransformOrigin],
        "color" => &[Property::Color],
        "background" => &[Property::BackgroundColor],
        "background-color" => &[Property::BackgroundColor],
        "font-size" => &[Property::FontSize],
        "font-weight" => &[Property::FontWeight],
        "font-family" => &[Property::FontFamily],
        "line-height" => &[Property::LineHeight],
        "text-align" => &[Property::TextAlign],
        "white-space" => &[Property::WhiteSpace],
        "visibility" => &[Property::Visibility],
        _ => return None,
    })
}

/// Splits a value into whitespace-separated tokens, keeping parenthesised
/// groups such as `rgb(1, 2, 3)` and quoted strings together.
fn split_value_tokens(value: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut depth = 0u32;
    let mut quote: Option<char> = None;
    for (index, character) in value.char_indices() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => {
                quote = Some(character);
                if start.is_none() {
                    start = Some(index);
                }
            }
            '(' => {
                depth += 1;
                if start.is_none() {
                    start = Some(index);
                }
            }
            ')' => {
                depth = depth.saturating_sub(1);
            }
            _ if character.is_whitespace() && depth == 0 => {
                if let Some(begin) = start.take() {
                    tokens.push(&value[begin..index]);
                }
            }
            _ => {
                if start.is_none() {
                    start = Some(index);
                }
            }
        }
    }
    if let Some(begin) = start {
        tokens.push(&value[begin..]);
    }
    tokens
}

fn shorthand_tokens<'a>(
    name: &str,
    raw: &str,
    trimmed: &'a str,
    minimum: usize,
    maximum: usize,
) -> Result<Vec<&'a str>, String> {
    let tokens = split_value_tokens(trimmed);
    if tokens.len() < minimum || tokens.len() > maximum {
        return Err(invalid(
            name,
            raw,
            &format!("expected between {minimum} and {maximum} values"),
        ));
    }
    Ok(tokens)
}

/// Expands 1-4 CSS box-order values into `[top, right, bottom, left]`.
fn expand_four<T: Copy>(values: &[T]) -> Option<[T; 4]> {
    let first = *values.first()?;
    let second = values.get(1).copied().unwrap_or(first);
    let third = values.get(2).copied().unwrap_or(first);
    let fourth = values.get(3).copied().unwrap_or(second);
    Some([first, second, third, fourth])
}

fn parse_px_token(token: &str) -> Option<f32> {
    let lower = token.to_ascii_lowercase();
    if let Some(number) = lower.strip_suffix("px") {
        return parse_number_token(number);
    }
    match parse_number_token(&lower) {
        Some(0.0) => Some(0.0),
        _ => None,
    }
}

fn parse_length_value(property: &str, value: &str, allow_negative: bool) -> Result<LengthValue, String> {
    let token = value.trim();
    if let Some(percent) = token.strip_suffix('%') {
        let number =
            parse_number_token(percent).ok_or_else(|| invalid(property, value, "expected a number before `%`"))?;
        if !allow_negative && number < 0.0 {
            return Err(invalid(property, value, "negative values are not allowed"));
        }
        return Ok(LengthValue::Percent(number));
    }
    let px = parse_px_token(token).ok_or_else(|| invalid(property, value, "expected a px length or a percentage"))?;
    if !allow_negative && px < 0.0 {
        return Err(invalid(property, value, "negative values are not allowed"));
    }
    Ok(LengthValue::Px(px))
}

fn parse_size_value(property: &str, value: &str, allow_negative: bool) -> Result<SizeValue, String> {
    let token = value.trim();
    if token.eq_ignore_ascii_case("auto") {
        return Ok(SizeValue::Auto);
    }
    match parse_length_value(property, token, allow_negative)? {
        LengthValue::Px(px) => Ok(SizeValue::Px(px)),
        LengthValue::Percent(percent) => Ok(SizeValue::Percent(percent)),
    }
}

fn parse_border_width(property: &str, value: &str) -> Result<f32, String> {
    let token = value.trim();
    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "thin" => return Ok(1.0),
        "medium" => return Ok(3.0),
        "thick" => return Ok(5.0),
        _ => {}
    }
    let px = parse_px_token(&lower)
        .ok_or_else(|| invalid(property, value, "expected a non-negative px width or thin/medium/thick"))?;
    if px < 0.0 {
        return Err(invalid(property, value, "negative border widths are not allowed"));
    }
    Ok(px)
}

fn parse_font_size(property: &str, value: &str) -> Result<FontSizeValue, String> {
    let token = value.trim();
    let lower = token.to_ascii_lowercase();
    let (number_text, kind) = if let Some(number) = lower.strip_suffix("px") {
        (number, 0)
    } else if let Some(number) = lower.strip_suffix("rem") {
        (number, 1)
    } else if let Some(number) = lower.strip_suffix("em") {
        (number, 2)
    } else {
        return Err(invalid(property, value, "expected a px, rem or em font size"));
    };
    let number =
        parse_number_token(number_text).ok_or_else(|| invalid(property, value, "expected a number with the unit"))?;
    if number < 0.0 {
        return Err(invalid(property, value, "font-size cannot be negative"));
    }
    Ok(match kind {
        0 => FontSizeValue::Px(number),
        1 => FontSizeValue::Rem(number),
        _ => FontSizeValue::Em(number),
    })
}

fn parse_line_height(property: &str, value: &str) -> Result<LineHeight, String> {
    let token = value.trim();
    let lower = token.to_ascii_lowercase();
    if lower == "normal" {
        return Ok(LineHeight::Normal);
    }
    if let Some(number) = parse_number_token(&lower) {
        if number < 0.0 {
            return Err(invalid(property, value, "line-height cannot be negative"));
        }
        return Ok(LineHeight::Number(number));
    }
    if let Some(number) = lower.strip_suffix("px").and_then(parse_number_token) {
        if number < 0.0 {
            return Err(invalid(property, value, "line-height cannot be negative"));
        }
        return Ok(LineHeight::Px(number));
    }
    Err(invalid(
        property,
        value,
        "expected `normal`, a unitless number or a px length",
    ))
}

fn parse_integer_token(token: &str) -> Option<i32> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let start = if matches!(bytes[0], b'+' | b'-') { 1 } else { 0 };
    if start == bytes.len() || !bytes[start..].iter().all(u8::is_ascii_digit) {
        return None;
    }
    trimmed.parse::<i32>().ok()
}

fn parse_overflow_keyword(name: &str, raw: &str, keyword: &str) -> Result<Overflow, String> {
    match keyword {
        "visible" => Ok(Overflow::Visible),
        "hidden" => Ok(Overflow::Hidden),
        "scroll" => Ok(Overflow::Scroll),
        "auto" => Ok(Overflow::Auto),
        _ => Err(invalid(name, raw, "expected visible, hidden, scroll or auto")),
    }
}

fn split_transform_args(args: &str) -> Vec<&str> {
    args.split(|character: char| character == ',' || character.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect()
}

// Only translate/scale families are accepted: GPUI 0.3 paints axis-aligned
// quads and glyphs, so rotation, skew, matrix and 3D functions cannot be
// represented honestly. Per CSS, any unsupported function makes the whole
// declaration invalid; the warning names every offending function.
fn parse_transform(property: &str, raw: &str) -> Result<Transform, String> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("none") {
        return Ok(Transform::default());
    }
    let tokens = split_value_tokens(trimmed);
    if tokens.is_empty() {
        return Err(invalid(
            property,
            raw,
            "expected `none` or a list of transform functions",
        ));
    }
    let mut ops = Vec::new();
    let mut unsupported: Vec<String> = Vec::new();
    for token in tokens {
        let Some(open) = token.find('(') else {
            return Err(invalid(
                property,
                raw,
                &format!("expected a transform function, found `{token}`"),
            ));
        };
        let Some(body) = token[open + 1..].strip_suffix(')') else {
            return Err(invalid(
                property,
                raw,
                &format!("unterminated transform function `{token}`"),
            ));
        };
        let function = token[..open].trim().to_ascii_lowercase();
        let args = split_transform_args(body);
        match function.as_str() {
            "translate" => {
                if args.is_empty() || args.len() > 2 {
                    return Err(invalid(property, raw, "`translate()` takes one or two lengths"));
                }
                let x = parse_length_value(property, args[0], true)?;
                let y = match args.get(1) {
                    Some(token) => parse_length_value(property, token, true)?,
                    None => LengthValue::Px(0.0),
                };
                ops.push(TransformOp::Translate { x, y });
            }
            "translatex" | "translatey" => {
                if args.len() != 1 {
                    return Err(invalid(property, raw, &format!("`{function}()` takes one length")));
                }
                let value = parse_length_value(property, args[0], true)?;
                ops.push(if function == "translatex" {
                    TransformOp::Translate {
                        x: value,
                        y: LengthValue::Px(0.0),
                    }
                } else {
                    TransformOp::Translate {
                        x: LengthValue::Px(0.0),
                        y: value,
                    }
                });
            }
            "scale" => {
                if args.is_empty() || args.len() > 2 {
                    return Err(invalid(property, raw, "`scale()` takes one or two numbers"));
                }
                let x = parse_scale_factor(property, raw, args[0])?;
                let y = match args.get(1) {
                    Some(token) => parse_scale_factor(property, raw, token)?,
                    None => x,
                };
                ops.push(TransformOp::Scale { x, y });
            }
            "scalex" | "scaley" => {
                if args.len() != 1 {
                    return Err(invalid(property, raw, &format!("`{function}()` takes one number")));
                }
                let factor = parse_scale_factor(property, raw, args[0])?;
                ops.push(if function == "scalex" {
                    TransformOp::Scale { x: factor, y: 1.0 }
                } else {
                    TransformOp::Scale { x: 1.0, y: factor }
                });
            }
            _ => unsupported.push(format!("`{function}()`")),
        }
    }
    if !unsupported.is_empty() {
        let reason = if unsupported.len() == 1 {
            format!("transform {} is not supported by the paint layer", unsupported[0])
        } else {
            format!(
                "transform functions {} are not supported by the paint layer",
                unsupported.join(", ")
            )
        };
        return Err(reason);
    }
    Ok(Transform { ops })
}

fn parse_scale_factor(property: &str, raw: &str, token: &str) -> Result<f32, String> {
    parse_number_token(token).ok_or_else(|| invalid(property, raw, "scale factors must be unitless numbers"))
}

#[derive(Clone, Copy)]
enum OriginComponent {
    Length(LengthValue),
    Left,
    Right,
    Top,
    Bottom,
    Center,
}

fn parse_origin_component(property: &str, token: &str) -> Result<OriginComponent, String> {
    let lower = token.to_ascii_lowercase();
    match lower.as_str() {
        "left" => return Ok(OriginComponent::Left),
        "right" => return Ok(OriginComponent::Right),
        "top" => return Ok(OriginComponent::Top),
        "bottom" => return Ok(OriginComponent::Bottom),
        "center" => return Ok(OriginComponent::Center),
        _ => {}
    }
    Ok(OriginComponent::Length(parse_length_value(property, token, true)?))
}

fn origin_x(component: OriginComponent) -> Option<LengthValue> {
    match component {
        OriginComponent::Left => Some(LengthValue::Percent(0.0)),
        OriginComponent::Right => Some(LengthValue::Percent(100.0)),
        OriginComponent::Center => Some(LengthValue::Percent(50.0)),
        OriginComponent::Length(value) => Some(value),
        OriginComponent::Top | OriginComponent::Bottom => None,
    }
}

fn origin_y(component: OriginComponent) -> Option<LengthValue> {
    match component {
        OriginComponent::Top => Some(LengthValue::Percent(0.0)),
        OriginComponent::Bottom => Some(LengthValue::Percent(100.0)),
        OriginComponent::Center => Some(LengthValue::Percent(50.0)),
        OriginComponent::Length(value) => Some(value),
        OriginComponent::Left | OriginComponent::Right => None,
    }
}

fn parse_transform_origin(property: &str, raw: &str) -> Result<TransformOrigin, String> {
    let tokens = split_value_tokens(raw.trim());
    if tokens.is_empty() || tokens.len() > 2 {
        return Err(invalid(property, raw, "expected one or two origin values"));
    }
    let mut components = Vec::with_capacity(tokens.len());
    for token in &tokens {
        components.push(parse_origin_component(property, token)?);
    }
    match components.as_slice() {
        [single] => {
            let single = *single;
            match single {
                OriginComponent::Top | OriginComponent::Bottom => Ok(TransformOrigin {
                    x: LengthValue::Percent(50.0),
                    y: origin_y(single).unwrap_or(LengthValue::Percent(50.0)),
                }),
                other => Ok(TransformOrigin {
                    x: origin_x(other).unwrap_or(LengthValue::Percent(50.0)),
                    y: LengthValue::Percent(50.0),
                }),
            }
        }
        [first, second] => {
            let (first, second) = (*first, *second);
            if let (Some(x), Some(y)) = (origin_x(first), origin_y(second)) {
                return Ok(TransformOrigin { x, y });
            }
            let keyword_swap = (matches!(first, OriginComponent::Top | OriginComponent::Bottom)
                && matches!(
                    second,
                    OriginComponent::Left | OriginComponent::Right | OriginComponent::Center
                ))
                || (matches!(first, OriginComponent::Center)
                    && matches!(second, OriginComponent::Left | OriginComponent::Right));
            if keyword_swap && let (Some(x), Some(y)) = (origin_x(second), origin_y(first)) {
                return Ok(TransformOrigin { x, y });
            }
            Err(invalid(property, raw, "expected an x value and a y value"))
        }
        _ => Err(invalid(property, raw, "expected one or two origin values")),
    }
}

fn parse_single_value(property: Property, value: &str) -> Result<Value, String> {
    let name = property.as_str();
    let trimmed = value.trim();
    let lower = trimmed.to_ascii_lowercase();
    let keyword = lower.as_str();
    match property {
        Property::Display => Ok(Value::Display(match keyword {
            "block" => Display::Block,
            "inline" => Display::Inline,
            "inline-block" => Display::InlineBlock,
            "flex" => Display::Flex,
            "none" => Display::None,
            _ => {
                return Err(invalid(
                    name,
                    value,
                    "expected block, inline, inline-block, flex or none",
                ));
            }
        })),
        Property::Position => Ok(Value::Position(match keyword {
            "static" => Position::Static,
            "relative" => Position::Relative,
            "absolute" => Position::Absolute,
            _ => return Err(invalid(name, value, "expected static, relative or absolute")),
        })),
        Property::Top
        | Property::Right
        | Property::Bottom
        | Property::Left
        | Property::MarginTop
        | Property::MarginRight
        | Property::MarginBottom
        | Property::MarginLeft => Ok(Value::Size(parse_size_value(name, trimmed, true)?)),
        Property::Width
        | Property::Height
        | Property::MinWidth
        | Property::MinHeight
        | Property::MaxWidth
        | Property::MaxHeight
        | Property::FlexBasis => Ok(Value::Size(parse_size_value(name, trimmed, false)?)),
        Property::PaddingTop
        | Property::PaddingRight
        | Property::PaddingBottom
        | Property::PaddingLeft
        | Property::RowGap
        | Property::ColumnGap => Ok(Value::Length(parse_length_value(name, trimmed, false)?)),
        Property::BorderTopWidth
        | Property::BorderRightWidth
        | Property::BorderBottomWidth
        | Property::BorderLeftWidth => Ok(Value::BorderWidth(parse_border_width(name, trimmed)?)),
        Property::BorderTopStyle
        | Property::BorderRightStyle
        | Property::BorderBottomStyle
        | Property::BorderLeftStyle => Ok(Value::BorderStyle(match keyword {
            "solid" => BorderStyle::Solid,
            "none" => BorderStyle::None,
            _ => return Err(invalid(name, value, "expected solid or none")),
        })),
        Property::BorderTopColor
        | Property::BorderRightColor
        | Property::BorderBottomColor
        | Property::BorderLeftColor
        | Property::Color
        | Property::BackgroundColor => {
            let color = Rgba::parse(trimmed).ok_or_else(|| invalid(name, value, "expected a CSS colour"))?;
            Ok(Value::Color(color))
        }
        Property::BorderRadius => {
            let radius = parse_px_token(&lower)
                .ok_or_else(|| invalid(name, value, "expected a single non-negative px radius"))?;
            if radius < 0.0 {
                return Err(invalid(name, value, "border-radius cannot be negative"));
            }
            Ok(Value::BorderRadius(radius))
        }
        Property::BoxSizing => match keyword {
            "content-box" => Ok(Value::BoxSizing(BoxSizing::ContentBox)),
            "border-box" => Ok(Value::BoxSizing(BoxSizing::BorderBox)),
            _ => Err(invalid(name, value, "expected content-box or border-box")),
        },
        Property::OverflowX | Property::OverflowY => Ok(Value::Overflow(parse_overflow_keyword(name, value, keyword)?)),
        Property::FlexDirection => Ok(Value::FlexDirection(match keyword {
            "row" => FlexDirection::Row,
            "row-reverse" => FlexDirection::RowReverse,
            "column" => FlexDirection::Column,
            "column-reverse" => FlexDirection::ColumnReverse,
            _ => {
                return Err(invalid(
                    name,
                    value,
                    "expected row, row-reverse, column or column-reverse",
                ));
            }
        })),
        Property::FlexWrap => Ok(Value::FlexWrap(match keyword {
            "nowrap" => FlexWrap::NoWrap,
            "wrap" => FlexWrap::Wrap,
            "wrap-reverse" => FlexWrap::WrapReverse,
            _ => return Err(invalid(name, value, "expected nowrap, wrap or wrap-reverse")),
        })),
        Property::FlexGrow | Property::FlexShrink => {
            let number =
                parse_number_token(trimmed).ok_or_else(|| invalid(name, value, "expected a non-negative number"))?;
            if number < 0.0 {
                return Err(invalid(name, value, "flex factors cannot be negative"));
            }
            Ok(Value::Number(number))
        }
        Property::JustifyContent => Ok(Value::JustifyContent(match keyword {
            "flex-start" | "start" => JustifyContent::FlexStart,
            "flex-end" | "end" => JustifyContent::FlexEnd,
            "center" => JustifyContent::Center,
            "space-between" => JustifyContent::SpaceBetween,
            "space-around" => JustifyContent::SpaceAround,
            "space-evenly" => JustifyContent::SpaceEvenly,
            _ => {
                return Err(invalid(
                    name,
                    value,
                    "expected flex-start, flex-end, center, space-between, space-around or space-evenly",
                ));
            }
        })),
        Property::AlignItems => Ok(Value::AlignItems(match keyword {
            "normal" => AlignItems::Normal,
            "start" => AlignItems::Start,
            "end" => AlignItems::End,
            "flex-start" => AlignItems::FlexStart,
            "flex-end" => AlignItems::FlexEnd,
            "center" => AlignItems::Center,
            "stretch" => AlignItems::Stretch,
            _ => {
                return Err(invalid(
                    name,
                    value,
                    "expected normal, start, end, flex-start, flex-end, center or stretch",
                ));
            }
        })),
        Property::AlignSelf => Ok(Value::AlignSelf(match keyword {
            "auto" => AlignSelf::Auto,
            "normal" => AlignSelf::Normal,
            "start" => AlignSelf::Start,
            "end" => AlignSelf::End,
            "flex-start" => AlignSelf::FlexStart,
            "flex-end" => AlignSelf::FlexEnd,
            "center" => AlignSelf::Center,
            "stretch" => AlignSelf::Stretch,
            _ => {
                return Err(invalid(
                    name,
                    value,
                    "expected auto, normal, start, end, flex-start, flex-end, center or stretch",
                ));
            }
        })),
        Property::ZIndex => {
            if keyword == "auto" {
                Ok(Value::ZIndex(None))
            } else {
                let number =
                    parse_integer_token(trimmed).ok_or_else(|| invalid(name, value, "expected an integer or auto"))?;
                Ok(Value::ZIndex(Some(number)))
            }
        }
        Property::Opacity => {
            let number = parse_number_token(trimmed).ok_or_else(|| invalid(name, value, "expected a number"))?;
            Ok(Value::Number(number.clamp(0.0, 1.0)))
        }
        Property::Transform => Ok(Value::Transform(parse_transform(name, value)?)),
        Property::TransformOrigin => Ok(Value::TransformOrigin(parse_transform_origin(name, value)?)),
        Property::FontSize => Ok(Value::FontSize(parse_font_size(name, trimmed)?)),
        Property::FontWeight => {
            let weight = match keyword {
                "normal" => 400,
                "bold" => 700,
                _ => {
                    let number = parse_integer_token(trimmed)
                        .ok_or_else(|| invalid(name, value, "expected normal, bold or a number from 1 to 1000"))?;
                    if !(1..=1000).contains(&number) {
                        return Err(invalid(name, value, "font-weight must be between 1 and 1000"));
                    }
                    u16::try_from(number).map_err(|_| invalid(name, value, "font-weight is out of range"))?
                }
            };
            Ok(Value::FontWeight(weight))
        }
        Property::FontFamily => {
            if trimmed.is_empty() {
                return Err(invalid(name, value, "font-family cannot be empty"));
            }
            Ok(Value::FontFamily(Some(trimmed.to_owned())))
        }
        Property::LineHeight => Ok(Value::LineHeight(parse_line_height(name, trimmed)?)),
        Property::TextAlign => Ok(Value::TextAlign(match keyword {
            "left" => TextAlign::Left,
            "right" => TextAlign::Right,
            "center" => TextAlign::Center,
            "justify" => TextAlign::Justify,
            _ => return Err(invalid(name, value, "expected left, right, center or justify")),
        })),
        Property::WhiteSpace => Ok(Value::WhiteSpace(match keyword {
            "normal" => WhiteSpace::Normal,
            "nowrap" => WhiteSpace::NoWrap,
            "pre" => WhiteSpace::Pre,
            "pre-wrap" => WhiteSpace::PreWrap,
            _ => return Err(invalid(name, value, "expected normal, nowrap, pre or pre-wrap")),
        })),
        Property::Visibility => Ok(Value::Visibility(match keyword {
            "visible" => Visibility::Visible,
            "hidden" => Visibility::Hidden,
            _ => return Err(invalid(name, value, "expected visible or hidden")),
        })),
    }
}

fn parse_flex_factor(name: &str, raw: &str, token: &str) -> Result<f32, String> {
    let number = parse_number_token(token).ok_or_else(|| invalid(name, raw, "expected a flex factor number"))?;
    if number < 0.0 {
        return Err(invalid(name, raw, "flex factors cannot be negative"));
    }
    Ok(number)
}

/// Expands one declaration (property name + value) into longhand pairs.
fn parse_property_declaration(name: &str, value: &str) -> Result<Vec<(Property, Value)>, String> {
    let Some(longhands) = longhand_properties(name) else {
        return Err(format!("`{name}` is not a supported property"));
    };
    let trimmed = value.trim();
    let keyword = if trimmed.eq_ignore_ascii_case("inherit") {
        Some(Value::Inherit)
    } else if trimmed.eq_ignore_ascii_case("initial") {
        Some(Value::Initial)
    } else {
        None
    };
    if let Some(keyword) = keyword {
        return Ok(longhands.iter().map(|&property| (property, keyword.clone())).collect());
    }
    match name {
        "margin" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 4)?;
            let values = tokens
                .iter()
                .map(|token| parse_size_value(name, token, true))
                .collect::<Result<Vec<SizeValue>, String>>()?;
            let [top, right, bottom, left] =
                expand_four(&values).ok_or_else(|| invalid(name, value, "expected 1 to 4 values"))?;
            Ok(vec![
                (Property::MarginTop, Value::Size(top)),
                (Property::MarginRight, Value::Size(right)),
                (Property::MarginBottom, Value::Size(bottom)),
                (Property::MarginLeft, Value::Size(left)),
            ])
        }
        "padding" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 4)?;
            let values = tokens
                .iter()
                .map(|token| parse_length_value(name, token, false))
                .collect::<Result<Vec<LengthValue>, String>>()?;
            let [top, right, bottom, left] =
                expand_four(&values).ok_or_else(|| invalid(name, value, "expected 1 to 4 values"))?;
            Ok(vec![
                (Property::PaddingTop, Value::Length(top)),
                (Property::PaddingRight, Value::Length(right)),
                (Property::PaddingBottom, Value::Length(bottom)),
                (Property::PaddingLeft, Value::Length(left)),
            ])
        }
        "border-width" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 4)?;
            let values = tokens
                .iter()
                .map(|token| parse_border_width(name, token))
                .collect::<Result<Vec<f32>, String>>()?;
            let [top, right, bottom, left] =
                expand_four(&values).ok_or_else(|| invalid(name, value, "expected 1 to 4 values"))?;
            Ok(vec![
                (Property::BorderTopWidth, Value::BorderWidth(top)),
                (Property::BorderRightWidth, Value::BorderWidth(right)),
                (Property::BorderBottomWidth, Value::BorderWidth(bottom)),
                (Property::BorderLeftWidth, Value::BorderWidth(left)),
            ])
        }
        "border-style" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 4)?;
            let values = tokens
                .iter()
                .map(|token| {
                    let style = parse_single_value(Property::BorderTopStyle, token)?;
                    match style {
                        Value::BorderStyle(style) => Ok(style),
                        _ => Err(invalid(name, value, "expected solid or none")),
                    }
                })
                .collect::<Result<Vec<BorderStyle>, String>>()?;
            let [top, right, bottom, left] =
                expand_four(&values).ok_or_else(|| invalid(name, value, "expected 1 to 4 values"))?;
            Ok(vec![
                (Property::BorderTopStyle, Value::BorderStyle(top)),
                (Property::BorderRightStyle, Value::BorderStyle(right)),
                (Property::BorderBottomStyle, Value::BorderStyle(bottom)),
                (Property::BorderLeftStyle, Value::BorderStyle(left)),
            ])
        }
        "border-color" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 4)?;
            let values = tokens
                .iter()
                .map(|token| {
                    Rgba::parse(token).ok_or_else(|| invalid(name, value, &format!("`{token}` is not a colour")))
                })
                .collect::<Result<Vec<Rgba>, String>>()?;
            let [top, right, bottom, left] =
                expand_four(&values).ok_or_else(|| invalid(name, value, "expected 1 to 4 values"))?;
            Ok(vec![
                (Property::BorderTopColor, Value::Color(top)),
                (Property::BorderRightColor, Value::Color(right)),
                (Property::BorderBottomColor, Value::Color(bottom)),
                (Property::BorderLeftColor, Value::Color(left)),
            ])
        }
        "gap" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 2)?;
            let values = tokens
                .iter()
                .map(|token| parse_length_value(name, token, false))
                .collect::<Result<Vec<LengthValue>, String>>()?;
            let (row, column) = match values.as_slice() {
                [both] => (*both, *both),
                [row, column] => (*row, *column),
                _ => return Err(invalid(name, value, "expected 1 or 2 values")),
            };
            Ok(vec![
                (Property::RowGap, Value::Length(row)),
                (Property::ColumnGap, Value::Length(column)),
            ])
        }
        "overflow" => {
            let tokens = shorthand_tokens(name, value, trimmed, 1, 2)?;
            let values = tokens
                .iter()
                .map(|token| {
                    let lower = token.to_ascii_lowercase();
                    parse_overflow_keyword(name, value, &lower)
                })
                .collect::<Result<Vec<Overflow>, String>>()?;
            let (x, y) = match values.as_slice() {
                [both] => (*both, *both),
                [x, y] => (*x, *y),
                _ => return Err(invalid(name, value, "expected 1 or 2 values")),
            };
            Ok(vec![
                (Property::OverflowX, Value::Overflow(x)),
                (Property::OverflowY, Value::Overflow(y)),
            ])
        }
        "flex" => {
            let tokens = split_value_tokens(trimmed);
            let (grow, shrink, basis) = match tokens.as_slice() {
                [] => return Err(invalid(name, value, "expected a flex value")),
                [single] if single.eq_ignore_ascii_case("none") => (0.0, 0.0, SizeValue::Auto),
                [single] if single.eq_ignore_ascii_case("auto") => (1.0, 1.0, SizeValue::Auto),
                [single] => {
                    if let Some(number) = parse_number_token(single) {
                        if number < 0.0 {
                            return Err(invalid(name, value, "flex-grow cannot be negative"));
                        }
                        (number, 1.0, SizeValue::Percent(0.0))
                    } else {
                        let basis = parse_size_value(name, single, false)?;
                        (1.0, 1.0, basis)
                    }
                }
                [first, second] => {
                    let grow = parse_flex_factor(name, value, first)?;
                    if let Some(shrink) = parse_number_token(second) {
                        if shrink < 0.0 {
                            return Err(invalid(name, value, "flex-shrink cannot be negative"));
                        }
                        (grow, shrink, SizeValue::Percent(0.0))
                    } else {
                        let basis = parse_size_value(name, second, false)?;
                        (grow, 1.0, basis)
                    }
                }
                [first, second, third] => {
                    let grow = parse_flex_factor(name, value, first)?;
                    let shrink = parse_flex_factor(name, value, second)?;
                    let basis = parse_size_value(name, third, false)?;
                    (grow, shrink, basis)
                }
                _ => return Err(invalid(name, value, "expected at most 3 flex values")),
            };
            Ok(vec![
                (Property::FlexGrow, Value::Number(grow)),
                (Property::FlexShrink, Value::Number(shrink)),
                (Property::FlexBasis, Value::Size(basis)),
            ])
        }
        "background" => {
            let tokens = split_value_tokens(trimmed);
            let [token] = tokens.as_slice() else {
                return Err(invalid(name, value, "only the color part of `background` is supported"));
            };
            let color = Rgba::parse(token).ok_or_else(|| {
                invalid(
                    name,
                    value,
                    "expected a colour; only the color part of `background` is supported",
                )
            })?;
            Ok(vec![(Property::BackgroundColor, Value::Color(color))])
        }
        _ => {
            let Some(&property) = longhands.first() else {
                return Err(format!("`{name}` is not a supported property"));
            };
            Ok(vec![(property, parse_single_value(property, value)?)])
        }
    }
}

/// Splits `!important` off the end of a declaration value.
fn split_important(text: &str) -> (&str, bool) {
    let trimmed = text.trim_end();
    if trimmed.len() >= 9 && trimmed.as_bytes()[trimmed.len() - 9..].eq_ignore_ascii_case(b"important") {
        let before = trimmed[..trimmed.len() - 9].trim_end();
        if let Some(stripped) = before.strip_suffix('!') {
            return (stripped.trim_end(), true);
        }
    }
    (text.trim(), false)
}

/// Replaces `/* ... */` comments with whitespace/newlines so line numbers in
/// warnings still match the original source.
fn strip_comments_preserving_lines(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '/' && chars.get(index + 1) == Some(&'*') {
            index += 2;
            while index < chars.len() && !(chars[index] == '*' && chars.get(index + 1) == Some(&'/')) {
                if chars[index] == '\n' {
                    out.push('\n');
                }
                index += 1;
            }
            if index < chars.len() {
                index += 2;
            }
            out.push(' ');
        } else {
            out.push(chars[index]);
            index += 1;
        }
    }
    out
}

/// Splits a declaration list on top-level `;`, respecting parentheses and
/// quotes, and returns each non-empty piece with its 1-based line relative to
/// the start of `text`.
fn split_declaration_texts(text: &str) -> Vec<(String, u32)> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut piece_line = 1u32;
    let mut line = 1u32;
    let mut paren_depth = 0u32;
    let mut quote: Option<char> = None;
    for character in text.chars() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            }
            if character == '\n' {
                line += 1;
            }
            current.push(character);
            continue;
        }
        match character {
            '"' | '\'' => {
                quote = Some(character);
                current.push(character);
            }
            '(' => {
                paren_depth += 1;
                current.push(character);
            }
            ')' => {
                paren_depth = paren_depth.saturating_sub(1);
                current.push(character);
            }
            ';' if paren_depth == 0 => {
                push_piece(&mut pieces, &current, piece_line);
                current.clear();
                piece_line = line;
            }
            '\n' => {
                line += 1;
                current.push(character);
            }
            _ => current.push(character),
        }
    }
    push_piece(&mut pieces, &current, piece_line);
    pieces
}

fn push_piece(pieces: &mut Vec<(String, u32)>, raw: &str, start_line: u32) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let leading_bytes = raw.len() - raw.trim_start().len();
    let newlines = raw.as_bytes()[..leading_bytes]
        .iter()
        .filter(|&&byte| byte == b'\n')
        .count() as u32;
    pieces.push((trimmed.to_owned(), start_line + newlines));
}

/// Finds the colon separating a property name from its value, ignoring colons
/// inside parentheses or quotes.
fn find_declaration_colon(text: &str) -> Option<usize> {
    let mut paren_depth = 0u32;
    let mut quote: Option<char> = None;
    for (index, character) in text.char_indices() {
        if let Some(active) = quote {
            if character == active {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '(' => paren_depth += 1,
            ')' => paren_depth = paren_depth.saturating_sub(1),
            ':' if paren_depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

/// Whether `name` is a valid `<custom-property-name>`: `--` followed by at
/// least one identifier character. `--` alone is reserved by CSS Variables;
/// escapes are not supported and non-identifier characters are rejected.
pub(crate) fn is_valid_custom_property_name(name: &str) -> bool {
    match name.strip_prefix("--") {
        Some(rest) => !rest.is_empty() && rest.chars().all(is_ident_char),
        None => false,
    }
}

/// Whether `text` contains a `var(` function token outside quoted strings. The
/// token must not be preceded by an identifier character (`myvar(` is not a
/// `var()`), and `var` is matched ASCII case-insensitively.
fn contains_var_function(text: &str) -> bool {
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
                    return true;
                }
                index += 1;
            }
        }
    }
    false
}

/// Whether a `var(` function token starts at `byte_index` (the `v`), not
/// preceded by an identifier character.
pub(crate) fn is_var_function_at(text: &str, byte_index: usize) -> bool {
    let bytes = text.as_bytes();
    if byte_index + 4 > bytes.len() {
        return false;
    }
    if !bytes[byte_index..byte_index + 3].eq_ignore_ascii_case(b"var") || bytes[byte_index + 3] != b'(' {
        return false;
    }
    !text[..byte_index].chars().next_back().is_some_and(is_ident_char)
}

fn parse_declarations_at(source: &str, start_line: u32) -> ParsedDeclarations {
    let cleaned = strip_comments_preserving_lines(source);
    let mut declarations = Vec::new();
    let mut warnings = Vec::new();
    for (text, line_offset) in split_declaration_texts(&cleaned) {
        let line = start_line.saturating_add(line_offset.saturating_sub(1));
        let Some(colon) = find_declaration_colon(&text) else {
            warnings.push(StyleParseWarning {
                line,
                property: String::new(),
                value: text,
                reason: "declaration has no `:` separating property and value".to_owned(),
            });
            continue;
        };
        let raw_name = text[..colon].trim();
        let raw_value = text[colon + 1..].trim();
        let (value_text, important) = split_important(raw_value);
        if raw_name.is_empty() {
            warnings.push(StyleParseWarning {
                line,
                property: String::new(),
                value: value_text.to_owned(),
                reason: "declaration has an empty property name".to_owned(),
            });
            continue;
        }
        if raw_name.starts_with("--") {
            if !is_valid_custom_property_name(raw_name) {
                warnings.push(StyleParseWarning {
                    line,
                    property: raw_name.to_owned(),
                    value: value_text.to_owned(),
                    reason: "invalid custom property name".to_owned(),
                });
                continue;
            }
            // Custom properties are case-sensitive keyed and accept any
            // (including empty) value text.
            declarations.push(Declaration {
                property: PropertyName::Custom(raw_name.to_owned()),
                value: DeclarationValue::Raw(value_text.to_owned()),
                important,
            });
            continue;
        }
        let name = raw_name.to_ascii_lowercase();
        if value_text.is_empty() {
            warnings.push(StyleParseWarning {
                line,
                property: name,
                value: String::new(),
                reason: "declaration has an empty value".to_owned(),
            });
            continue;
        }
        if contains_var_function(value_text) {
            if longhand_properties(&name).is_none() {
                warnings.push(StyleParseWarning {
                    line,
                    property: name.clone(),
                    value: value_text.to_owned(),
                    reason: format!("`{name}` is not a supported property"),
                });
                continue;
            }
            declarations.push(Declaration {
                property: PropertyName::Unresolved(name),
                value: DeclarationValue::Raw(value_text.to_owned()),
                important,
            });
            continue;
        }
        match parse_property_declaration(&name, value_text) {
            Ok(pairs) => {
                for (property, value) in pairs {
                    declarations.push(Declaration {
                        property: PropertyName::Longhand(property),
                        value: DeclarationValue::Typed(value),
                        important,
                    });
                }
            }
            Err(reason) => warnings.push(StyleParseWarning {
                line,
                property: name,
                value: value_text.to_owned(),
                reason,
            }),
        }
    }
    ParsedDeclarations { declarations, warnings }
}

/// Parses inline `style` attribute declarations (`prop: value; ...`), with
/// shorthands expanded to longhands and `!important` suffix detection.
/// Invalid declarations are dropped and reported in `warnings`.
pub fn parse_declarations(source: &str) -> ParsedDeclarations {
    parse_declarations_at(source, 1)
}

/// Parses a selector list; errors name the offending selector and the reason.
pub fn parse_selector_list(input: &str) -> Result<SelectorList, SelectorError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SelectorError {
            selector: input.to_owned(),
            reason: "the selector list is empty".to_owned(),
        });
    }
    let mut selectors = Vec::new();
    for part in trimmed.split(',') {
        selectors.push(parse_complex_selector(part, input)?);
    }
    Ok(SelectorList { selectors })
}

fn selector_error(whole: &str, reason: &str) -> SelectorError {
    SelectorError {
        selector: whole.trim().to_owned(),
        reason: reason.to_owned(),
    }
}

fn is_ident_start(character: char) -> bool {
    character.is_ascii_alphabetic() || matches!(character, '_' | '-') || !character.is_ascii()
}

fn is_ident_char(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-') || !character.is_ascii()
}

fn parse_complex_selector(part: &str, whole: &str) -> Result<Selector, SelectorError> {
    let chars: Vec<char> = part.trim().chars().collect();
    if chars.is_empty() {
        return Err(selector_error(whole, "empty selector in the selector list"));
    }
    let mut compounds = Vec::new();
    let mut combinators = Vec::new();
    let mut index = 0;
    loop {
        let start = index;
        while index < chars.len() && !chars[index].is_whitespace() && chars[index] != '>' {
            index += 1;
        }
        if start == index {
            return Err(selector_error(whole, "expected a compound selector"));
        }
        compounds.push(parse_compound(&chars[start..index], whole)?);
        let mut saw_whitespace = false;
        while index < chars.len() && chars[index].is_whitespace() {
            saw_whitespace = true;
            index += 1;
        }
        if index >= chars.len() {
            break;
        }
        if chars[index] == '>' {
            combinators.push(Combinator::Child);
            index += 1;
            while index < chars.len() && chars[index].is_whitespace() {
                index += 1;
            }
            if index >= chars.len() {
                return Err(selector_error(whole, "selector ends with a combinator"));
            }
        } else {
            if !saw_whitespace {
                return Err(selector_error(whole, "expected whitespace or `>` between compounds"));
            }
            combinators.push(Combinator::Descendant);
        }
    }
    Ok(Selector { compounds, combinators })
}

fn read_identifier(chars: &[char], index: &mut usize, whole: &str) -> Result<String, SelectorError> {
    let start = *index;
    if *index >= chars.len() || !is_ident_start(chars[*index]) {
        return Err(selector_error(whole, "expected an identifier"));
    }
    *index += 1;
    while *index < chars.len() && is_ident_char(chars[*index]) {
        *index += 1;
    }
    Ok(chars[start..*index].iter().collect())
}

fn parse_compound(chars: &[char], whole: &str) -> Result<CompoundSelector, SelectorError> {
    let mut compound = CompoundSelector {
        tag: None,
        id: None,
        classes: Vec::new(),
    };
    let mut index = 0;
    let mut saw_any = false;
    if chars.first() == Some(&'*') {
        index = 1;
        saw_any = true;
    }
    while index < chars.len() {
        match chars[index] {
            '.' => {
                index += 1;
                let class = read_identifier(chars, &mut index, whole)?;
                compound.classes.push(class);
            }
            '#' => {
                index += 1;
                let id = read_identifier(chars, &mut index, whole)?;
                if compound.id.is_some() {
                    return Err(selector_error(whole, "a compound selector cannot have two ids"));
                }
                compound.id = Some(id);
            }
            character if is_ident_start(character) => {
                if compound.tag.is_some() {
                    return Err(selector_error(whole, "unexpected type selector in compound"));
                }
                let tag = read_identifier(chars, &mut index, whole)?;
                compound.tag = Some(tag.to_ascii_lowercase());
            }
            character => {
                return Err(selector_error(
                    whole,
                    &format!("unexpected character `{character}` in selector"),
                ));
            }
        }
        saw_any = true;
    }
    if !saw_any {
        return Err(selector_error(whole, "empty compound selector"));
    }
    Ok(compound)
}

/// Scanner state for the stylesheet parser (characters with 1-based line
/// tracking).
struct Scanner {
    chars: Vec<char>,
    position: usize,
    line: u32,
}

impl Scanner {
    fn new(source: &str) -> Self {
        Self {
            chars: source.chars().collect(),
            position: 0,
            line: 1,
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.position).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.position + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let character = self.peek()?;
        self.position += 1;
        if character == '\n' {
            self.line += 1;
        }
        Some(character)
    }

    fn skip_comment(&mut self) -> bool {
        if self.peek() != Some('/') || self.peek_at(1) != Some('*') {
            return false;
        }
        self.bump();
        self.bump();
        while self.position < self.chars.len() {
            if self.peek() == Some('*') && self.peek_at(1) == Some('/') {
                self.bump();
                self.bump();
                break;
            }
            self.bump();
        }
        true
    }

    fn skip_trivia(&mut self) {
        loop {
            while matches!(self.peek(), Some(character) if character.is_whitespace()) {
                self.bump();
            }
            if !self.skip_comment() {
                break;
            }
        }
    }

    /// Reads the contents of a declaration block after its opening `{`, up to
    /// and including the matching `}`. Comments are stripped preserving line
    /// breaks; braces and semicolons inside strings are kept.
    fn read_block_contents(&mut self) -> (String, bool) {
        let mut out = String::new();
        let mut depth = 0u32;
        let mut quote: Option<char> = None;
        while let Some(character) = self.peek() {
            if let Some(active) = quote {
                if character == active {
                    quote = None;
                }
                out.push(character);
                self.bump();
                continue;
            }
            if character == '/' && self.peek_at(1) == Some('*') {
                self.bump();
                self.bump();
                while let Some(inner) = self.peek() {
                    if inner == '*' && self.peek_at(1) == Some('/') {
                        self.bump();
                        self.bump();
                        break;
                    }
                    if inner == '\n' {
                        out.push('\n');
                    }
                    self.bump();
                }
                out.push(' ');
                continue;
            }
            match character {
                '"' | '\'' => {
                    quote = Some(character);
                    out.push(character);
                    self.bump();
                }
                '{' => {
                    depth += 1;
                    out.push(character);
                    self.bump();
                }
                '}' => {
                    self.bump();
                    if depth == 0 {
                        return (out, true);
                    }
                    depth -= 1;
                    out.push(character);
                }
                _ => {
                    out.push(character);
                    self.bump();
                }
            }
        }
        (out, false)
    }

    /// Skips a balanced `{ ... }` body of an at-rule (the opening `{` was
    /// already consumed).
    fn skip_block_body(&mut self) {
        let mut depth = 0u32;
        let mut quote: Option<char> = None;
        while let Some(character) = self.peek() {
            if let Some(active) = quote {
                if character == active {
                    quote = None;
                }
                self.bump();
                continue;
            }
            if character == '/' && self.peek_at(1) == Some('*') {
                self.skip_comment();
                continue;
            }
            match character {
                '"' | '\'' => {
                    quote = Some(character);
                    self.bump();
                }
                '{' => {
                    depth += 1;
                    self.bump();
                }
                '}' => {
                    self.bump();
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                _ => {
                    self.bump();
                }
            }
        }
    }
}

/// Parses a stylesheet into rules in source order plus warnings. At-rules are
/// skipped with a warning naming the at-rule; invalid selectors drop the rule
/// with a warning; invalid declarations are dropped individually.
pub fn parse_stylesheet(source: &str) -> ParsedStylesheet {
    let mut scanner = Scanner::new(source);
    let mut rules = Vec::new();
    let mut warnings = Vec::new();
    loop {
        scanner.skip_trivia();
        if scanner.peek().is_none() {
            break;
        }
        let rule_line = scanner.line;
        if scanner.peek() == Some('@') {
            scanner.bump();
            let mut name = String::new();
            while let Some(character) = scanner.peek() {
                if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                    name.push(character);
                    scanner.bump();
                } else {
                    break;
                }
            }
            let mut prelude = String::new();
            loop {
                match scanner.peek() {
                    None | Some(';') | Some('{') | Some('}') => break,
                    Some('/') if scanner.peek_at(1) == Some('*') => {
                        scanner.skip_comment();
                        prelude.push(' ');
                    }
                    Some(character) => {
                        prelude.push(character);
                        scanner.bump();
                    }
                }
            }
            match scanner.peek() {
                Some(';') => {
                    scanner.bump();
                }
                Some('{') => {
                    scanner.bump();
                    scanner.skip_block_body();
                }
                Some('}') => {
                    scanner.bump();
                }
                _ => {}
            }
            warnings.push(StyleParseWarning {
                line: rule_line,
                property: format!("@{name}"),
                value: prelude.trim().to_owned(),
                reason: "at-rules are not supported and were skipped".to_owned(),
            });
            continue;
        }
        let mut selector_text = String::new();
        let mut opened = false;
        loop {
            match scanner.peek() {
                None => break,
                Some('{') => {
                    scanner.bump();
                    opened = true;
                    break;
                }
                Some('}') => {
                    scanner.bump();
                    break;
                }
                Some('/') if scanner.peek_at(1) == Some('*') => {
                    scanner.skip_comment();
                    selector_text.push(' ');
                }
                Some(character) => {
                    selector_text.push(character);
                    scanner.bump();
                }
            }
        }
        if !opened {
            let trimmed = selector_text.trim();
            if !trimmed.is_empty() {
                warnings.push(StyleParseWarning {
                    line: rule_line,
                    property: "selector".to_owned(),
                    value: trimmed.to_owned(),
                    reason: "expected `{` after the selector".to_owned(),
                });
            }
            continue;
        }
        let block_line = scanner.line;
        let (block, closed) = scanner.read_block_contents();
        if !closed {
            warnings.push(StyleParseWarning {
                line: rule_line,
                property: "selector".to_owned(),
                value: selector_text.trim().to_owned(),
                reason: "declaration block is not closed".to_owned(),
            });
        }
        let parsed = parse_declarations_at(&block, block_line);
        warnings.extend(parsed.warnings);
        match parse_selector_list(&selector_text) {
            Ok(selector) => rules.push(StyleRule {
                selector,
                declarations: parsed.declarations,
            }),
            Err(error) => warnings.push(StyleParseWarning {
                line: rule_line,
                property: "selector".to_owned(),
                value: error.selector,
                reason: error.reason,
            }),
        }
    }
    ParsedStylesheet { rules, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Overflow, WhiteSpace};

    #[test]
    fn selector_specificity_counts_ids_classes_and_types() {
        let id = parse_selector_list("#main").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            id.selectors[0].specificity(),
            Specificity {
                ids: 1,
                classes: 0,
                types: 0
            }
        );
        let classes = parse_selector_list(".a.b").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            classes.selectors[0].specificity(),
            Specificity {
                ids: 0,
                classes: 2,
                types: 0
            }
        );
        let compound = parse_selector_list("div.panel#main").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            compound.selectors[0].specificity(),
            Specificity {
                ids: 1,
                classes: 1,
                types: 1
            }
        );
        let universal = parse_selector_list("*").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(universal.selectors[0].specificity(), Specificity::default());
        let descendant = parse_selector_list("ul li").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            descendant.selectors[0].specificity(),
            Specificity {
                ids: 0,
                classes: 0,
                types: 2
            }
        );
        let child = parse_selector_list("div > span").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(
            child.selectors[0].specificity(),
            Specificity {
                ids: 0,
                classes: 0,
                types: 2
            }
        );
        let list = parse_selector_list("div, #main, .a.b.c").unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(list.selectors.len(), 3);
        assert_eq!(
            list.selectors[1].specificity(),
            Specificity {
                ids: 1,
                classes: 0,
                types: 0
            }
        );
        assert_eq!(
            list.selectors[2].specificity(),
            Specificity {
                ids: 0,
                classes: 3,
                types: 0
            }
        );
    }

    #[test]
    fn selectors_reject_unsupported_syntax() {
        for bad in [
            "",
            "   ",
            "div >",
            "> div",
            "div > > span",
            ".",
            "#",
            "div[attr]",
            "a:hover",
        ] {
            assert!(parse_selector_list(bad).is_err(), "`{bad}` should be rejected");
        }
        let error = match parse_selector_list("div:hover") {
            Ok(_) => panic!("pseudo-classes are not supported"),
            Err(error) => error,
        };
        assert_eq!(error.selector, "div:hover");
    }

    #[test]
    fn stylesheet_parses_rules_in_source_order_and_skips_comments() {
        let sheet = parse_stylesheet(
            "/* header */\nbody { margin: 0; display: flex }\n\n/* between */\n.panel > .title { height: 32px; }",
        );
        assert!(sheet.warnings.is_empty(), "unexpected warnings: {:?}", sheet.warnings);
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(sheet.rules[0].selector.selectors.len(), 1);
        // `margin: 0` expands to four longhands plus `display: flex`.
        assert_eq!(sheet.rules[0].declarations.len(), 5);
        assert_eq!(sheet.rules[0].declarations[4].property, Property::Display);
        assert_eq!(sheet.rules[1].declarations.len(), 1);
        assert_eq!(sheet.rules[1].declarations[0].property, Property::Height);
        assert_eq!(sheet.rules[1].declarations[0].value, Value::Size(SizeValue::Px(32.0)));
    }

    #[test]
    fn stylesheet_tolerates_a_missing_trailing_semicolon() {
        let sheet = parse_stylesheet("div { width: 10px; height: 20px }");
        assert!(sheet.warnings.is_empty(), "unexpected warnings: {:?}", sheet.warnings);
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].declarations.len(), 2);
        assert_eq!(sheet.rules[0].declarations[1].property, Property::Height);
    }

    #[test]
    fn at_rules_are_skipped_with_a_warning_names_the_at_rule() {
        let sheet = parse_stylesheet(
            "@import url(\"x.css\");\n@media (min-width: 600px) { body { color: red; } }\n@charset \"utf-8\";\ndiv { color: blue; }",
        );
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].declarations.len(), 1);
        let at_rules: Vec<&StyleParseWarning> = sheet
            .warnings
            .iter()
            .filter(|warning| warning.property.starts_with('@'))
            .collect();
        assert_eq!(at_rules.len(), 3);
        assert_eq!(at_rules[0].property, "@import");
        assert_eq!(at_rules[1].property, "@media");
        assert_eq!(at_rules[2].property, "@charset");
        assert!(at_rules[1].reason.contains("at-rules"));
        // The @media body must not become a rule: only `div { color: blue }` is parsed.
        assert_eq!(
            sheet.rules[0].declarations[0].value,
            Value::Color(Rgba::from_rgba8([0, 0, 255, 255]))
        );
    }

    #[test]
    fn invalid_declarations_are_dropped_without_dropping_the_rule() {
        let sheet = parse_stylesheet("div { width: 10vh; color: red; padding: 1px 2px 3px 4px 5px; }");
        assert_eq!(sheet.rules.len(), 1);
        let declarations = &sheet.rules[0].declarations;
        assert_eq!(declarations.len(), 1);
        assert_eq!(declarations[0].property, Property::Color);
        let warnings: Vec<&StyleParseWarning> = sheet.warnings.iter().filter(|warning| warning.line == 1).collect();
        assert_eq!(warnings.len(), 2);
        assert_eq!(warnings[0].property, "width");
        assert_eq!(warnings[0].value, "10vh");
        assert_eq!(warnings[1].property, "padding");
    }

    #[test]
    fn warning_lines_follow_the_source() {
        let sheet = parse_stylesheet("div {\n  color: red;\n  width: 10vh;\n  height: 20px;\n}");
        let warnings: Vec<&StyleParseWarning> = sheet
            .warnings
            .iter()
            .filter(|warning| warning.property == "width")
            .collect();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].line, 3);
        assert_eq!(warnings[0].value, "10vh");
    }

    #[test]
    fn invalid_selector_drops_the_rule_with_a_warning() {
        let sheet = parse_stylesheet("div:hover { color: red; }\nspan { color: blue; }");
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].declarations[0].property, Property::Color);
        assert_eq!(
            sheet.rules[0].declarations[0].value,
            Value::Color(Rgba::from_rgba8([0, 0, 255, 255]))
        );
        let selector_warnings: Vec<&StyleParseWarning> = sheet
            .warnings
            .iter()
            .filter(|warning| warning.property == "selector")
            .collect();
        assert_eq!(selector_warnings.len(), 1);
        assert_eq!(selector_warnings[0].value, "div:hover");
    }

    #[test]
    fn parse_declarations_handles_importance_and_shorthand_expansion() {
        let parsed = parse_declarations("color: red; margin: 1px 2px !important; background-color: #00f;");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 6);
        assert_eq!(parsed.declarations[0].property, Property::Color);
        assert!(!parsed.declarations[0].important);
        assert_eq!(parsed.declarations[1].property, Property::MarginTop);
        assert_eq!(parsed.declarations[1].value, Value::Size(SizeValue::Px(1.0)));
        assert!(parsed.declarations[1].important);
        assert_eq!(parsed.declarations[2].value, Value::Size(SizeValue::Px(2.0)));
        assert_eq!(parsed.declarations[3].property, Property::MarginBottom);
        assert_eq!(parsed.declarations[3].value, Value::Size(SizeValue::Px(1.0)));
        assert_eq!(parsed.declarations[4].property, Property::MarginLeft);
        assert_eq!(parsed.declarations[4].value, Value::Size(SizeValue::Px(2.0)));
        assert_eq!(parsed.declarations[5].property, Property::BackgroundColor);
    }

    #[test]
    fn margin_and_padding_shorthands_expand_one_to_four_values() {
        fn values(style: &str, name: &str) -> Vec<(Property, Value)> {
            let parsed = parse_declarations(&format!("{name}: {style};"));
            assert!(
                parsed.warnings.is_empty(),
                "unexpected warnings for `{name}: {style}`: {:?}",
                parsed.warnings
            );
            parsed
                .declarations
                .into_iter()
                .map(|declaration| match (declaration.property, declaration.value) {
                    (PropertyName::Longhand(property), DeclarationValue::Typed(value)) => (property, value),
                    other => panic!("expected a typed longhand declaration, got {other:?}"),
                })
                .collect()
        }
        let one = values("5px", "margin");
        assert_eq!(
            one,
            vec![
                (Property::MarginTop, Value::Size(SizeValue::Px(5.0))),
                (Property::MarginRight, Value::Size(SizeValue::Px(5.0))),
                (Property::MarginBottom, Value::Size(SizeValue::Px(5.0))),
                (Property::MarginLeft, Value::Size(SizeValue::Px(5.0))),
            ]
        );
        let two = values("1px auto", "margin");
        assert_eq!(
            [two[0].1.clone(), two[1].1.clone(), two[2].1.clone(), two[3].1.clone()],
            [
                Value::Size(SizeValue::Px(1.0)),
                Value::Size(SizeValue::Auto),
                Value::Size(SizeValue::Px(1.0)),
                Value::Size(SizeValue::Auto),
            ]
        );
        let three = values("1px 2px 3px", "padding");
        assert_eq!(
            [
                three[0].1.clone(),
                three[1].1.clone(),
                three[2].1.clone(),
                three[3].1.clone()
            ],
            [
                Value::Length(LengthValue::Px(1.0)),
                Value::Length(LengthValue::Px(2.0)),
                Value::Length(LengthValue::Px(3.0)),
                Value::Length(LengthValue::Px(2.0)),
            ]
        );
        let four = values("1px 2px 3px 4px", "padding");
        assert_eq!(
            [
                four[0].1.clone(),
                four[1].1.clone(),
                four[2].1.clone(),
                four[3].1.clone()
            ],
            [
                Value::Length(LengthValue::Px(1.0)),
                Value::Length(LengthValue::Px(2.0)),
                Value::Length(LengthValue::Px(3.0)),
                Value::Length(LengthValue::Px(4.0)),
            ]
        );
        assert_eq!(
            values("10% 20px", "padding")[0].1,
            Value::Length(LengthValue::Percent(10.0))
        );
    }

    #[test]
    fn flex_shorthand_expands_none_auto_number_and_three_values() {
        fn flex(text: &str) -> (f32, f32, SizeValue) {
            let parsed = parse_declarations(&format!("flex: {text};"));
            assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
            assert_eq!(parsed.declarations.len(), 3);
            let grow = match &parsed.declarations[0].value {
                DeclarationValue::Typed(Value::Number(number)) => *number,
                other => panic!("flex-grow should be a number, got {other:?}"),
            };
            let shrink = match &parsed.declarations[1].value {
                DeclarationValue::Typed(Value::Number(number)) => *number,
                other => panic!("flex-shrink should be a number, got {other:?}"),
            };
            let basis = match &parsed.declarations[2].value {
                DeclarationValue::Typed(Value::Size(size)) => *size,
                other => panic!("flex-basis should be a size, got {other:?}"),
            };
            (grow, shrink, basis)
        }
        assert_eq!(flex("none"), (0.0, 0.0, SizeValue::Auto));
        assert_eq!(flex("auto"), (1.0, 1.0, SizeValue::Auto));
        assert_eq!(flex("1"), (1.0, 1.0, SizeValue::Percent(0.0)));
        assert_eq!(flex("2 50%"), (2.0, 1.0, SizeValue::Percent(50.0)));
        assert_eq!(flex("2 3"), (2.0, 3.0, SizeValue::Percent(0.0)));
        assert_eq!(flex("2 3 40px"), (2.0, 3.0, SizeValue::Px(40.0)));
        assert_eq!(flex("1 1 auto"), (1.0, 1.0, SizeValue::Auto));
    }

    #[test]
    fn border_gap_and_overflow_shorthands_expand() {
        let parsed = parse_declarations(
            "border-width: thin 2px thick 4px; border-style: solid none; border-color: red blue green; \
             gap: 4px 8px; overflow: hidden auto;",
        );
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        let properties: Vec<Property> = parsed
            .declarations
            .iter()
            .map(|declaration| match declaration.property {
                PropertyName::Longhand(property) => property,
                ref other => panic!("expected a longhand declaration, got {other:?}"),
            })
            .collect();
        assert_eq!(
            properties,
            vec![
                Property::BorderTopWidth,
                Property::BorderRightWidth,
                Property::BorderBottomWidth,
                Property::BorderLeftWidth,
                Property::BorderTopStyle,
                Property::BorderRightStyle,
                Property::BorderBottomStyle,
                Property::BorderLeftStyle,
                Property::BorderTopColor,
                Property::BorderRightColor,
                Property::BorderBottomColor,
                Property::BorderLeftColor,
                Property::RowGap,
                Property::ColumnGap,
                Property::OverflowX,
                Property::OverflowY,
            ]
        );
        assert_eq!(parsed.declarations[0].value, Value::BorderWidth(1.0));
        assert_eq!(parsed.declarations[1].value, Value::BorderWidth(2.0));
        assert_eq!(parsed.declarations[2].value, Value::BorderWidth(5.0));
        assert_eq!(parsed.declarations[3].value, Value::BorderWidth(4.0));
        assert_eq!(parsed.declarations[4].value, Value::BorderStyle(BorderStyle::Solid));
        assert_eq!(parsed.declarations[5].value, Value::BorderStyle(BorderStyle::None));
        assert_eq!(parsed.declarations[6].value, Value::BorderStyle(BorderStyle::Solid));
        assert_eq!(parsed.declarations[7].value, Value::BorderStyle(BorderStyle::None));
        assert_eq!(
            parsed.declarations[8].value,
            Value::Color(Rgba::parse("red").unwrap_or(Rgba::BLACK))
        );
        assert_eq!(
            parsed.declarations[9].value,
            Value::Color(Rgba::parse("blue").unwrap_or(Rgba::BLACK))
        );
        assert_eq!(
            parsed.declarations[10].value,
            Value::Color(Rgba::parse("green").unwrap_or(Rgba::BLACK))
        );
        assert_eq!(
            parsed.declarations[11].value,
            Value::Color(Rgba::parse("blue").unwrap_or(Rgba::BLACK))
        );
        assert_eq!(parsed.declarations[12].value, Value::Length(LengthValue::Px(4.0)));
        assert_eq!(parsed.declarations[13].value, Value::Length(LengthValue::Px(8.0)));
        assert_eq!(parsed.declarations[14].value, Value::Overflow(Overflow::Hidden));
        assert_eq!(parsed.declarations[15].value, Value::Overflow(Overflow::Auto));
        let single = parse_declarations("gap: 10px; overflow: hidden;");
        assert_eq!(single.declarations[0].value, single.declarations[1].value);
        assert_eq!(single.declarations[2].value, single.declarations[3].value);
    }

    #[test]
    fn functional_colors_with_commas_survive_shorthand_tokenization() {
        let parsed = parse_declarations("border-color: rgb(255, 0, 0) rgba(0, 0, 255, 0.5);");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 4);
        assert_eq!(
            parsed.declarations[0].value,
            Value::Color(Rgba::new(1.0, 0.0, 0.0, 1.0))
        );
        assert_eq!(
            parsed.declarations[1].value,
            Value::Color(Rgba::new(0.0, 0.0, 1.0, 0.5))
        );
    }

    #[test]
    fn inherit_and_initial_expand_through_shorthands() {
        let parsed = parse_declarations("margin: inherit; padding: initial;");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 8);
        for declaration in &parsed.declarations[0..4] {
            let property = match declaration.property {
                PropertyName::Longhand(property) => property,
                ref other => panic!("expected a longhand declaration, got {other:?}"),
            };
            assert!(!property.is_inherited());
            assert_eq!(declaration.value, Value::Inherit);
        }
        for declaration in &parsed.declarations[4..8] {
            assert_eq!(declaration.value, Value::Initial);
        }
        // CSS-wide keywords are only valid as the whole value, not mixed into a
        // shorthand's value list.
        let mixed = parse_declarations("padding: 1px initial;");
        assert!(mixed.declarations.is_empty());
        assert_eq!(mixed.warnings.len(), 1);
    }

    #[test]
    fn unsupported_units_and_properties_warn_and_drop() {
        let parsed = parse_declarations(
            "width: 10rem; height: 10vh; color: notacolor; border: 1px solid red; font-size: 2vw; \
             opacity: 0.5; background: #fff url(x.png);",
        );
        assert_eq!(parsed.declarations.len(), 1);
        assert_eq!(parsed.declarations[0].property, Property::Opacity);
        assert_eq!(parsed.declarations[0].value, Value::Number(0.5));
        let properties: Vec<&str> = parsed
            .warnings
            .iter()
            .map(|warning| warning.property.as_str())
            .collect();
        assert_eq!(
            properties,
            vec!["width", "height", "color", "border", "font-size", "background"]
        );
        assert!(parsed.warnings[0].reason.contains("px length or a percentage"));
        assert!(parsed.warnings[3].reason.contains("not a supported property"));
        assert!(parsed.warnings[5].reason.contains("color part of `background`"));
    }

    #[test]
    fn supported_units_parse_per_property() {
        let parsed = parse_declarations(
            "width: 50%; margin: -4px auto; padding: 10%; top: auto; font-size: 1.5rem; \
             line-height: 1.5; line-height: 20px; z-index: auto; z-index: -3; white-space: nowrap; \
             color: rgb(1, 2, 3); background-color: transparent; opacity: 2; font-weight: bold; \
             font-weight: 550;",
        );
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        let find = |property: Property, index: usize| -> Vec<Value> {
            parsed
                .declarations
                .iter()
                .filter(|declaration| declaration.property == property)
                .map(|declaration| match &declaration.value {
                    DeclarationValue::Typed(value) => value.clone(),
                    other => panic!("expected a typed value, got {other:?}"),
                })
                .skip(index)
                .collect()
        };
        assert_eq!(find(Property::Width, 0)[0], Value::Size(SizeValue::Percent(50.0)));
        let margin_top = find(Property::MarginTop, 0);
        assert_eq!(margin_top[0], Value::Size(SizeValue::Px(-4.0)));
        let margin_right = find(Property::MarginRight, 0);
        assert_eq!(margin_right[0], Value::Size(SizeValue::Auto));
        assert_eq!(
            find(Property::PaddingTop, 0)[0],
            Value::Length(LengthValue::Percent(10.0))
        );
        assert_eq!(find(Property::Top, 0)[0], Value::Size(SizeValue::Auto));
        assert_eq!(find(Property::FontSize, 0)[0], Value::FontSize(FontSizeValue::Rem(1.5)));
        let line_heights: Vec<Value> = find(Property::LineHeight, 0);
        assert_eq!(line_heights[0], Value::LineHeight(LineHeight::Number(1.5)));
        assert_eq!(line_heights[1], Value::LineHeight(LineHeight::Px(20.0)));
        let z_indices: Vec<Value> = find(Property::ZIndex, 0);
        assert_eq!(z_indices[0], Value::ZIndex(None));
        assert_eq!(z_indices[1], Value::ZIndex(Some(-3)));
        assert_eq!(find(Property::WhiteSpace, 0)[0], Value::WhiteSpace(WhiteSpace::NoWrap));
        assert_eq!(find(Property::Opacity, 0)[0], Value::Number(1.0));
        let weights: Vec<Value> = find(Property::FontWeight, 0);
        assert_eq!(weights[0], Value::FontWeight(700));
        assert_eq!(weights[1], Value::FontWeight(550));
    }

    #[test]
    fn remaining_box_flex_and_visual_properties_parse_into_typed_values() {
        let parsed = parse_declarations(
            "position: relative; top: 4px; right: 1%; bottom: auto; left: -2px; \
             min-width: 10px; max-width: 50%; min-height: auto; max-height: 80px; \
             flex-direction: column-reverse; flex-wrap: wrap-reverse; justify-content: space-between; \
             align-items: center; align-self: flex-end; overflow-x: scroll; overflow-y: visible; \
             border-radius: 6px; box-sizing: border-box; z-index: 4; opacity: 0.25; \
             font-family: 'Inter', sans-serif; text-align: justify; visibility: hidden; \
             white-space: nowrap; line-height: normal; font-weight: 600; background: #ff000080; \
             border-left-color: rgb(1, 2, 3); flex-grow: 2; flex-shrink: 0.5; flex-basis: 25%; \
             row-gap: 3px; column-gap: 5%; top: 10px !important;",
        );
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        let value = |property: Property| -> Option<Value> {
            parsed
                .declarations
                .iter()
                .rev()
                .find(|declaration| declaration.property == property)
                .map(|declaration| match &declaration.value {
                    DeclarationValue::Typed(value) => value.clone(),
                    other => panic!("expected a typed value, got {other:?}"),
                })
        };
        let important_top = parsed
            .declarations
            .iter()
            .filter(|declaration| declaration.property == Property::Top)
            .collect::<Vec<_>>();
        assert_eq!(important_top.len(), 2);
        assert!(important_top[1].important);
        assert_eq!(important_top[1].value, Value::Size(SizeValue::Px(10.0)));
        assert_eq!(value(Property::Position), Some(Value::Position(Position::Relative)));
        assert_eq!(value(Property::Right), Some(Value::Size(SizeValue::Percent(1.0))));
        assert_eq!(value(Property::Bottom), Some(Value::Size(SizeValue::Auto)));
        assert_eq!(value(Property::Left), Some(Value::Size(SizeValue::Px(-2.0))));
        assert_eq!(value(Property::MinWidth), Some(Value::Size(SizeValue::Px(10.0))));
        assert_eq!(value(Property::MaxWidth), Some(Value::Size(SizeValue::Percent(50.0))));
        assert_eq!(value(Property::MinHeight), Some(Value::Size(SizeValue::Auto)));
        assert_eq!(value(Property::MaxHeight), Some(Value::Size(SizeValue::Px(80.0))));
        assert_eq!(
            value(Property::FlexDirection),
            Some(Value::FlexDirection(FlexDirection::ColumnReverse))
        );
        assert_eq!(value(Property::FlexWrap), Some(Value::FlexWrap(FlexWrap::WrapReverse)));
        assert_eq!(
            value(Property::JustifyContent),
            Some(Value::JustifyContent(JustifyContent::SpaceBetween))
        );
        assert_eq!(value(Property::AlignItems), Some(Value::AlignItems(AlignItems::Center)));
        assert_eq!(value(Property::AlignSelf), Some(Value::AlignSelf(AlignSelf::FlexEnd)));
        assert_eq!(value(Property::OverflowX), Some(Value::Overflow(Overflow::Scroll)));
        assert_eq!(value(Property::OverflowY), Some(Value::Overflow(Overflow::Visible)));
        assert_eq!(value(Property::BorderRadius), Some(Value::BorderRadius(6.0)));
        assert_eq!(value(Property::BoxSizing), Some(Value::BoxSizing(BoxSizing::BorderBox)));
        assert_eq!(value(Property::ZIndex), Some(Value::ZIndex(Some(4))));
        assert_eq!(value(Property::Opacity), Some(Value::Number(0.25)));
        assert_eq!(
            value(Property::FontFamily),
            Some(Value::FontFamily(Some("'Inter', sans-serif".to_owned())))
        );
        assert_eq!(value(Property::TextAlign), Some(Value::TextAlign(TextAlign::Justify)));
        assert_eq!(value(Property::Visibility), Some(Value::Visibility(Visibility::Hidden)));
        assert_eq!(value(Property::WhiteSpace), Some(Value::WhiteSpace(WhiteSpace::NoWrap)));
        assert_eq!(value(Property::LineHeight), Some(Value::LineHeight(LineHeight::Normal)));
        assert_eq!(value(Property::FontWeight), Some(Value::FontWeight(600)));
        assert_eq!(
            value(Property::BackgroundColor),
            Some(Value::Color(Rgba::from_rgba8([255, 0, 0, 128])))
        );
        assert_eq!(
            value(Property::BorderLeftColor),
            Some(Value::Color(Rgba::from_rgba8([1, 2, 3, 255])))
        );
        assert_eq!(value(Property::FlexGrow), Some(Value::Number(2.0)));
        assert_eq!(value(Property::FlexShrink), Some(Value::Number(0.5)));
        assert_eq!(value(Property::FlexBasis), Some(Value::Size(SizeValue::Percent(25.0))));
        assert_eq!(value(Property::RowGap), Some(Value::Length(LengthValue::Px(3.0))));
        assert_eq!(
            value(Property::ColumnGap),
            Some(Value::Length(LengthValue::Percent(5.0)))
        );
    }

    #[test]
    fn font_size_parses_px_rem_and_em() {
        let parsed = parse_declarations("font-size: 12px; font-size: 2rem; font-size: 1.5em;");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations[0].value, Value::FontSize(FontSizeValue::Px(12.0)));
        assert_eq!(parsed.declarations[1].value, Value::FontSize(FontSizeValue::Rem(2.0)));
        assert_eq!(parsed.declarations[2].value, Value::FontSize(FontSizeValue::Em(1.5)));
    }

    #[test]
    fn custom_properties_keep_case_raw_values_and_importance() {
        let parsed = parse_declarations("--Foo: 1px; --foo: red; --empty:; --spaced: 4px   8px !important;");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 4);
        match (&parsed.declarations[0].property, &parsed.declarations[0].value) {
            (PropertyName::Custom(name), DeclarationValue::Raw(raw)) => {
                assert_eq!(name, "--Foo", "custom property names are case-sensitive");
                assert_eq!(raw, "1px");
            }
            other => panic!("expected a custom property, got {other:?}"),
        }
        match &parsed.declarations[1].property {
            PropertyName::Custom(name) => assert_eq!(name, "--foo"),
            other => panic!("expected a custom property, got {other:?}"),
        }
        match &parsed.declarations[2].value {
            DeclarationValue::Raw(raw) => assert_eq!(raw, "", "an empty custom property value is valid"),
            other => panic!("expected a raw value, got {other:?}"),
        }
        assert!(!parsed.declarations[2].important);
        match &parsed.declarations[3].value {
            DeclarationValue::Raw(raw) => assert_eq!(raw, "4px   8px", "raw token text keeps inner whitespace"),
            other => panic!("expected a raw value, got {other:?}"),
        }
        assert!(parsed.declarations[3].important, "!important is stripped and recorded");
        assert_ne!(parsed.declarations[0].property, parsed.declarations[1].property);
    }

    #[test]
    fn reserved_and_malformed_custom_property_names_warn_and_drop() {
        let parsed = parse_declarations("--: red; --has space: red; ---: blue; color: green;");
        assert_eq!(
            parsed.declarations.len(),
            2,
            "only `---` and `color` survive: {parsed:?}"
        );
        assert!(
            parsed
                .warnings
                .iter()
                .any(|warning| warning.property == "--" && warning.reason.contains("invalid custom property name"))
        );
        assert!(parsed.warnings.iter().any(
            |warning| warning.property == "--has space" && warning.reason.contains("invalid custom property name")
        ));
        match &parsed.declarations[0].property {
            PropertyName::Custom(name) => assert_eq!(name, "---"),
            other => panic!("expected a custom property, got {other:?}"),
        }
        assert_eq!(parsed.declarations[1].property, Property::Color);
    }

    #[test]
    fn var_declarations_stay_unresolved_with_raw_text() {
        let parsed =
            parse_declarations("padding: var(--p); color: red; width: calc(var(--w) * 2); font-family: \"var(--x)\";");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 4);
        match (&parsed.declarations[0].property, &parsed.declarations[0].value) {
            (PropertyName::Unresolved(name), DeclarationValue::Raw(raw)) => {
                assert_eq!(name, "padding", "the source shorthand name is kept for re-parsing");
                assert_eq!(raw, "var(--p)");
            }
            other => panic!("expected an unresolved declaration, got {other:?}"),
        }
        assert_eq!(parsed.declarations[1].property, Property::Color);
        match &parsed.declarations[2].property {
            PropertyName::Unresolved(name) => assert_eq!(name, "width"),
            other => panic!("expected an unresolved declaration, got {other:?}"),
        }
        // var() inside a quoted string is not recognised (the string parses as
        // a normal font-family value).
        match &parsed.declarations[3].property {
            PropertyName::Longhand(property) => assert_eq!(*property, Property::FontFamily),
            other => panic!("expected font-family to parse as a longhand, got {other:?}"),
        }
        // `myvar(` is not a var() function token: the declaration parses as a
        // normal margin value and fails with a warning.
        let not_a_var = parse_declarations("margin: myvar(--x);");
        assert_eq!(not_a_var.warnings.len(), 1, "{not_a_var:?}");
        assert_eq!(not_a_var.warnings[0].property, "margin");
    }

    #[test]
    fn var_in_unsupported_property_warns_and_drops() {
        let parsed = parse_declarations("foo: var(--x); color: var(--y);");
        assert_eq!(parsed.declarations.len(), 1);
        assert_eq!(parsed.warnings.len(), 1);
        assert_eq!(parsed.warnings[0].property, "foo");
        assert!(parsed.warnings[0].reason.contains("not a supported property"));
        assert!(matches!(parsed.declarations[0].property, PropertyName::Unresolved(ref name) if name == "color"));
    }

    #[test]
    fn transform_parses_the_supported_functions_in_order() {
        let parsed = parse_declarations(
            "transform: translate(10px, 5%) translateX(-3px) translateY(2%) \
             scale(2) scale(1.5, 2) scaleX(3) scaleY(0.5);",
        );
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 1);
        let expected = Transform {
            ops: vec![
                TransformOp::Translate {
                    x: LengthValue::Px(10.0),
                    y: LengthValue::Percent(5.0),
                },
                TransformOp::Translate {
                    x: LengthValue::Px(-3.0),
                    y: LengthValue::Px(0.0),
                },
                TransformOp::Translate {
                    x: LengthValue::Px(0.0),
                    y: LengthValue::Percent(2.0),
                },
                TransformOp::Scale { x: 2.0, y: 2.0 },
                TransformOp::Scale { x: 1.5, y: 2.0 },
                TransformOp::Scale { x: 3.0, y: 1.0 },
                TransformOp::Scale { x: 1.0, y: 0.5 },
            ],
        };
        assert_eq!(parsed.declarations[0].property, Property::Transform);
        assert_eq!(parsed.declarations[0].value, Value::Transform(expected));
        let none = parse_declarations("transform: none;");
        assert!(none.warnings.is_empty(), "unexpected warnings: {:?}", none.warnings);
        assert_eq!(none.declarations[0].value, Value::Transform(Transform::default()));
    }

    #[test]
    fn unsupported_transform_functions_drop_the_declaration_with_a_named_warning() {
        let rotate = parse_declarations("width: 10px; transform: rotate(45deg); height: 20px;");
        assert_eq!(
            rotate.declarations.len(),
            2,
            "the declaration is dropped, not the rest: {rotate:?}"
        );
        assert_eq!(rotate.warnings.len(), 1);
        assert_eq!(rotate.warnings[0].property, "transform");
        assert_eq!(rotate.warnings[0].value, "rotate(45deg)");
        assert_eq!(
            rotate.warnings[0].reason,
            "transform `rotate()` is not supported by the paint layer"
        );

        let mixed = parse_declarations("transform: translate(10px, 0) scale(2) skew(10deg);");
        assert!(
            mixed.declarations.is_empty(),
            "one unsupported function invalidates the whole declaration: {mixed:?}"
        );
        assert_eq!(mixed.warnings.len(), 1);
        assert_eq!(
            mixed.warnings[0].reason,
            "transform `skew()` is not supported by the paint layer"
        );

        let several = parse_declarations(
            "transform: translate(10px, 0) rotate(1deg) matrix(1, 0, 0, 1, 0, 0) translate3d(1px, 2px, 0) perspective(10px);",
        );
        assert!(several.declarations.is_empty());
        assert_eq!(several.warnings.len(), 1);
        let reason = &several.warnings[0].reason;
        for name in ["`rotate()`", "`matrix()`", "`translate3d()`", "`perspective()`"] {
            assert!(reason.contains(name), "warning names {name}: {reason}");
        }
        assert!(reason.contains("not supported by the paint layer"));
    }

    #[test]
    fn malformed_transform_values_warn_and_drop() {
        for declaration in [
            "transform: translate(10px, 5px, 1px);",
            "transform: scale(10px);",
            "transform: translateX();",
            "transform: translate(1em, 0);",
            "transform: rotate(1deg) scaleX(nope);",
        ] {
            let parsed = parse_declarations(declaration);
            assert!(parsed.declarations.is_empty(), "`{declaration}` must drop: {parsed:?}");
            assert_eq!(parsed.warnings.len(), 1, "`{declaration}` must warn: {parsed:?}");
            assert_eq!(parsed.warnings[0].property, "transform");
        }
    }

    #[test]
    fn transform_origin_parses_keywords_lengths_and_defaults() {
        let parsed = parse_declarations(
            "transform-origin: left top; transform-origin: right bottom; \
             transform-origin: 10px 20%; transform-origin: center; \
             transform-origin: bottom; transform-origin: top right;",
        );
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations.len(), 6);
        let origin = |index: usize| match &parsed.declarations[index].value {
            DeclarationValue::Typed(Value::TransformOrigin(origin)) => *origin,
            other => panic!("expected a transform-origin at {index}, got {other:?}"),
        };
        assert_eq!(
            origin(0),
            TransformOrigin {
                x: LengthValue::Percent(0.0),
                y: LengthValue::Percent(0.0)
            }
        );
        assert_eq!(
            origin(1),
            TransformOrigin {
                x: LengthValue::Percent(100.0),
                y: LengthValue::Percent(100.0)
            }
        );
        assert_eq!(
            origin(2),
            TransformOrigin {
                x: LengthValue::Px(10.0),
                y: LengthValue::Percent(20.0)
            }
        );
        assert_eq!(origin(3), TransformOrigin::default());
        assert_eq!(
            origin(4),
            TransformOrigin {
                x: LengthValue::Percent(50.0),
                y: LengthValue::Percent(100.0)
            }
        );
        assert_eq!(
            origin(5),
            TransformOrigin {
                x: LengthValue::Percent(100.0),
                y: LengthValue::Percent(0.0)
            }
        );
        assert_eq!(TransformOrigin::default().css_string(), "50% 50%");
        let invalid = parse_declarations(
            "transform-origin: left right; transform-origin: top 10px; transform-origin: 1px 2px 3px;",
        );
        assert!(invalid.declarations.is_empty(), "{invalid:?}");
        assert_eq!(invalid.warnings.len(), 3);
    }

    #[test]
    fn transform_css_string_round_trips_supported_functions() {
        let parsed = parse_declarations("transform: translate(10px, 5px) scale(2);");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        match &parsed.declarations[0].value {
            DeclarationValue::Typed(Value::Transform(transform)) => {
                assert_eq!(transform.css_string(), "translate(10px, 5px) scale(2)");
            }
            other => panic!("expected a transform, got {other:?}"),
        }
        let non_uniform = parse_declarations("transform: scale(1.5, 2) translateX(4px);");
        match &non_uniform.declarations[0].value {
            DeclarationValue::Typed(Value::Transform(transform)) => {
                assert_eq!(transform.css_string(), "scale(1.5, 2) translate(4px, 0px)");
            }
            other => panic!("expected a transform, got {other:?}"),
        }
        let none = parse_declarations("transform: none;");
        match &none.declarations[0].value {
            DeclarationValue::Typed(Value::Transform(transform)) => assert_eq!(transform.css_string(), "none"),
            other => panic!("expected a transform, got {other:?}"),
        }
    }

    #[test]
    fn white_space_accepts_pre_and_pre_wrap() {
        let parsed = parse_declarations("white-space: pre;");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations[0].value, Value::WhiteSpace(WhiteSpace::Pre));
        let parsed = parse_declarations("white-space: pre-wrap;");
        assert!(parsed.warnings.is_empty(), "unexpected warnings: {:?}", parsed.warnings);
        assert_eq!(parsed.declarations[0].value, Value::WhiteSpace(WhiteSpace::PreWrap));
        let invalid = parse_declarations("white-space: pre-line;");
        assert!(invalid.declarations.is_empty());
        assert_eq!(invalid.warnings.len(), 1);
    }
}
