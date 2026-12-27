//! Conversion from the element description JSON the prelude produces into
//! GPUI elements. Every invalid style value is reported with the element path
//! and property name; malformed input is a diagnostic, never a panic.

use std::collections::BTreeMap;
use std::fmt;

use gpui::prelude::*;
use gpui::{
    AnyElement, BoxShadow, ClickEvent, CursorStyle, FontWeight, Hsla, Length, Modifiers, MouseButton,
    NavigationDirection, Refineable, Rgba, SharedString, StyleRefinement, Styled, TextAlign, auto, div, point, px,
    relative, rems,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::host::Shared;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConvertError {
    pub(crate) path: String,
    pub(crate) property: String,
    pub(crate) message: String,
}

impl ConvertError {
    fn new(path: &str, property: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            property: property.to_owned(),
            message: message.into(),
        }
    }

    fn invalid(path: &str, property: &str, value: &Value) -> Self {
        Self::new(path, property, format!("invalid value {}", render_value(value)))
    }

    fn wrong_type(path: &str, property: &str, expected: &str, value: &Value) -> Self {
        Self::new(
            path,
            property,
            format!("expected {expected}, got {}", render_value(value)),
        )
    }
}

impl fmt::Display for ConvertError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "element `{}` property `{}`: {}",
            self.path, self.property, self.message
        )
    }
}

fn render_value(value: &Value) -> String {
    let rendered = value.to_string();
    if rendered.chars().count() > 120 {
        let truncated: String = rendered.chars().take(120).collect();
        format!("{truncated}…")
    } else {
        rendered
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeDesc {
    #[serde(rename = "type")]
    kind: String,
    path: String,
    id: String,
    #[serde(default)]
    style: Map<String, Value>,
    #[serde(default)]
    events: BTreeMap<String, u64>,
    #[serde(default)]
    children: Vec<ChildDesc>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ChildDesc {
    Text(String),
    Element(Box<NodeDesc>),
}

/// Build the GPUI element tree for one rendered window from the prelude's
/// JSON description.
pub(crate) fn build(json: &str, shared: &Shared, window_id: u64) -> Result<AnyElement, ConvertError> {
    let node: NodeDesc = serde_json::from_str(json)
        .map_err(|error| ConvertError::new("<root>", "tree", format!("malformed element description: {error}")))?;
    build_node(&node, shared, window_id)
}

fn build_node(node: &NodeDesc, shared: &Shared, window_id: u64) -> Result<AnyElement, ConvertError> {
    if node.kind != "div" && node.kind != "text" {
        return Err(ConvertError::new(
            &node.path,
            "type",
            format!("unknown element type `{}`", node.kind),
        ));
    }
    for event in node.events.keys() {
        if event != "click" {
            return Err(ConvertError::new(
                &node.path,
                "events",
                format!("unsupported event `{event}`"),
            ));
        }
    }

    let (style, flags) = decode_style(&node.style, &node.path)?;
    let mut element = div();
    element.style().refine(&style);
    for child in &node.children {
        element = match child {
            ChildDesc::Text(text) => element.child(text.clone()),
            ChildDesc::Element(child) => element.child(build_node(child, shared, window_id)?),
        };
    }

    let interactive = !node.events.is_empty()
        || flags.occlude
        || flags.block_mouse_except_scroll
        || flags.overflow_x_scroll
        || flags.overflow_y_scroll;
    if !interactive {
        return Ok(element.into_any_element());
    }

    let mut stateful = element.id(node.id.clone());
    if flags.occlude {
        stateful = stateful.occlude();
    }
    if flags.block_mouse_except_scroll {
        stateful = stateful.block_mouse_except_scroll();
    }
    if flags.overflow_y_scroll {
        stateful = stateful.overflow_y_scroll();
    }
    if flags.overflow_x_scroll {
        stateful = stateful.overflow_x_scroll();
    }
    if let Some(&handler_id) = node.events.get("click") {
        let shared = shared.clone();
        stateful = stateful.on_click(move |event, _window, cx| {
            let payload = click_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    Ok(stateful.into_any_element())
}

#[derive(Debug, Default)]
struct StyleFlags {
    occlude: bool,
    block_mouse_except_scroll: bool,
    overflow_y_scroll: bool,
    overflow_x_scroll: bool,
}

fn decode_style(map: &Map<String, Value>, path: &str) -> Result<(StyleRefinement, StyleFlags), ConvertError> {
    let mut style = StyleRefinement::default();
    let mut flags = StyleFlags::default();

    for (key, value) in map {
        match key.as_str() {
            // display and flex layout
            "flex" => style = style.flex(),
            "block" => style = style.block(),
            "hidden" => style = style.hidden(),
            "flexRow" => style = style.flex_row(),
            "flexCol" => style = style.flex_col(),
            "flexRowReverse" => style = style.flex_row_reverse(),
            "flexColReverse" => style = style.flex_col_reverse(),
            "flexWrap" => style = style.flex_wrap(),
            "flexWrapReverse" => style = style.flex_wrap_reverse(),
            "flexNoWrap" => style = style.flex_nowrap(),
            "justifyStart" => style = style.justify_start(),
            "justifyEnd" => style = style.justify_end(),
            "justifyCenter" => style = style.justify_center(),
            "justifyBetween" => style = style.justify_between(),
            "justifyAround" => style = style.justify_around(),
            "justifyEvenly" => style = style.justify_evenly(),
            "itemsStart" => style = style.items_start(),
            "itemsEnd" => style = style.items_end(),
            "itemsCenter" => style = style.items_center(),
            "itemsStretch" => style = style.items_stretch(),
            "itemsBaseline" => style = style.items_baseline(),
            "selfStart" => style = style.self_start(),
            "selfEnd" => style = style.self_end(),
            "selfCenter" => style = style.self_center(),
            "selfStretch" => style = style.self_stretch(),
            "selfBaseline" => style = style.self_baseline(),
            "contentStart" => style = style.content_start(),
            "contentCenter" => style = style.content_center(),
            "contentEnd" => style = style.content_end(),
            "contentBetween" => style = style.content_between(),
            "contentAround" => style = style.content_around(),
            "contentEvenly" => style = style.content_evenly(),
            "contentStretch" => style = style.content_stretch(),
            "contentNormal" => style = style.content_normal(),
            "flex1" => style = style.flex_1(),
            "flexAuto" => style = style.flex_auto(),
            "flexInitial" => style = style.flex_initial(),
            "flexNone" => style = style.flex_none(),
            "flexGrow" => style = style.flex_grow(decode_non_negative(value, path, key)?),
            "flexShrink" => style = style.flex_shrink(decode_non_negative(value, path, key)?),
            "flexBasis" => style = style.flex_basis(decode_length(value, path, key)?),
            "gap" => style = style.gap(decode_definite(value, path, key)?),
            "gapX" => style = style.gap_x(decode_definite(value, path, key)?),
            "gapY" => style = style.gap_y(decode_definite(value, path, key)?),
            "aspectRatio" => {
                let ratio = decode_number(value, path, key)?;
                if ratio <= 0.0 {
                    return Err(ConvertError::invalid(path, key, value));
                }
                style = style.aspect_ratio(ratio);
            }
            "aspectSquare" => style = style.aspect_square(),

            // dimensions
            "w" => style = style.w(decode_length(value, path, key)?),
            "h" => style = style.h(decode_length(value, path, key)?),
            "size" => {
                let (width, height) = decode_size_pair(value, path, key)?;
                style = style.w(width).h(height);
            }
            "minW" => style = style.min_w(decode_length(value, path, key)?),
            "maxW" => style = style.max_w(decode_length(value, path, key)?),
            "minH" => style = style.min_h(decode_length(value, path, key)?),
            "maxH" => style = style.max_h(decode_length(value, path, key)?),
            "minSize" => {
                let (width, height) = decode_size_pair(value, path, key)?;
                style = style.min_w(width).min_h(height);
            }
            "maxSize" => {
                let (width, height) = decode_size_pair(value, path, key)?;
                style = style.max_w(width).max_h(height);
            }

            // spacing
            "p" => style = style.p(decode_definite(value, path, key)?),
            "px" => style = style.px(decode_definite(value, path, key)?),
            "py" => style = style.py(decode_definite(value, path, key)?),
            "pt" => style = style.pt(decode_definite(value, path, key)?),
            "pr" => style = style.pr(decode_definite(value, path, key)?),
            "pb" => style = style.pb(decode_definite(value, path, key)?),
            "pl" => style = style.pl(decode_definite(value, path, key)?),
            "m" => style = style.m(decode_length(value, path, key)?),
            "mx" => style = style.mx(decode_length(value, path, key)?),
            "my" => style = style.my(decode_length(value, path, key)?),
            "mt" => style = style.mt(decode_length(value, path, key)?),
            "mr" => style = style.mr(decode_length(value, path, key)?),
            "mb" => style = style.mb(decode_length(value, path, key)?),
            "ml" => style = style.ml(decode_length(value, path, key)?),

            // positioning
            "relative" => style = style.relative(),
            "absolute" => style = style.absolute(),
            "inset" => style = style.inset(decode_length(value, path, key)?),
            "top" => style = style.top(decode_length(value, path, key)?),
            "right" => style = style.right(decode_length(value, path, key)?),
            "bottom" => style = style.bottom(decode_length(value, path, key)?),
            "left" => style = style.left(decode_length(value, path, key)?),

            // overflow, visibility and opacity
            "overflowHidden" => style = style.overflow_hidden(),
            "overflowXHidden" => style = style.overflow_x_hidden(),
            "overflowYHidden" => style = style.overflow_y_hidden(),
            "overflowYScroll" => flags.overflow_y_scroll = true,
            "overflowXScroll" => flags.overflow_x_scroll = true,
            "visible" => style = style.visible(),
            "invisible" => style = style.invisible(),
            "opacity" => {
                let opacity = decode_number(value, path, key)?;
                if !(0.0..=1.0).contains(&opacity) {
                    return Err(ConvertError::invalid(path, key, value));
                }
                style = style.opacity(opacity);
            }

            // background, border and shadow
            "bg" => style = style.bg(decode_color(value, path, key)?),
            "border" => style = style.border(decode_non_negative_pixels(value, path, key)?),
            "borderT" => style = style.border_t(decode_non_negative_pixels(value, path, key)?),
            "borderR" => style = style.border_r(decode_non_negative_pixels(value, path, key)?),
            "borderB" => style = style.border_b(decode_non_negative_pixels(value, path, key)?),
            "borderL" => style = style.border_l(decode_non_negative_pixels(value, path, key)?),
            "borderColor" => style = style.border_color(decode_color(value, path, key)?),
            "borderDashed" => style = style.border_dashed(),
            "rounded" => style = style.rounded(decode_non_negative_pixels(value, path, key)?),
            "roundedTop" => style = style.rounded_t(decode_non_negative_pixels(value, path, key)?),
            "roundedRight" => {
                style = style.rounded_r(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedBottom" => {
                style = style.rounded_b(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedLeft" => {
                style = style.rounded_l(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedTopLeft" => {
                style = style.rounded_tl(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedTopRight" => {
                style = style.rounded_tr(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedBottomLeft" => {
                style = style.rounded_bl(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedBottomRight" => {
                style = style.rounded_br(decode_non_negative_pixels(value, path, key)?);
            }
            "roundedNone" => style = style.rounded_none(),
            "roundedSm" => style = style.rounded_sm(),
            "roundedMd" => style = style.rounded_md(),
            "roundedLg" => style = style.rounded_lg(),
            "roundedXl" => style = style.rounded_xl(),
            "roundedFull" => style = style.rounded_full(),
            "shadow" => style = style.shadow(decode_shadows(value, path, key)?),
            "shadowNone" => style = style.shadow_none(),
            "shadowSm" => style = style.shadow_sm(),
            "shadowMd" => style = style.shadow_md(),
            "shadowLg" => style = style.shadow_lg(),
            "shadowXl" => style = style.shadow_xl(),

            // text
            "textColor" => style = style.text_color(decode_color(value, path, key)?),
            "textBg" => style = style.text_bg(decode_color(value, path, key)?),
            "textSize" => style = style.text_size(decode_non_negative_pixels(value, path, key)?),
            "textXs" => style = style.text_xs(),
            "textSm" => style = style.text_sm(),
            "textBase" => style = style.text_base(),
            "textLg" => style = style.text_lg(),
            "textXl" => style = style.text_xl(),
            "text2xl" => style = style.text_2xl(),
            "text3xl" => style = style.text_3xl(),
            "fontWeight" => {
                let weight = decode_number(value, path, key)?;
                if !(100.0..=900.0).contains(&weight) {
                    return Err(ConvertError::invalid(path, key, value));
                }
                style = style.font_weight(FontWeight::from(weight));
            }
            "bold" => style = style.font_weight(FontWeight::BOLD),
            "semibold" => style = style.font_weight(FontWeight::SEMIBOLD),
            "medium" => style = style.font_weight(FontWeight::MEDIUM),
            "normal" => style = style.font_weight(FontWeight::NORMAL),
            "italic" => style = style.italic(),
            "notItalic" => style = style.not_italic(),
            "fontFamily" => {
                let family = decode_string(value, path, key)?;
                style = style.font_family(SharedString::from(family));
            }
            "lineHeight" => style = style.line_height(decode_definite(value, path, key)?),
            "textAlign" => style = style.text_align(decode_text_align(value, path, key)?),
            "textLeft" => style = style.text_left(),
            "textCenter" => style = style.text_center(),
            "textRight" => style = style.text_right(),
            "truncate" => style = style.truncate(),
            "truncateStart" => {
                style = style.overflow_hidden().whitespace_nowrap().text_ellipsis_start();
            }
            "truncateMiddle" => {
                style = style.overflow_hidden().whitespace_nowrap().text_ellipsis_middle();
            }
            "lineClamp" => {
                let lines = decode_number(value, path, key)?;
                if lines.fract() != 0.0 || lines < 0.0 {
                    return Err(ConvertError::invalid(path, key, value));
                }
                style = style.line_clamp(lines as usize);
            }
            "whitespaceNormal" => style = style.whitespace_normal(),
            "whitespaceNowrap" => style = style.whitespace_nowrap(),
            "underline" => style = style.underline(),
            "lineThrough" => style = style.line_through(),
            "textDecorationNone" => style = style.text_decoration_none(),

            // pointer and misc
            "cursor" => style = style.cursor(decode_cursor(value, path, key)?),
            "cursorDefault" => style = style.cursor(CursorStyle::Arrow),
            "cursorPointer" => style = style.cursor(CursorStyle::PointingHand),
            "cursorText" => style = style.cursor(CursorStyle::IBeam),
            "cursorMove" => style = style.cursor(CursorStyle::ClosedHand),
            "cursorGrab" => style = style.cursor(CursorStyle::OpenHand),
            "cursorGrabbing" => style = style.cursor(CursorStyle::ClosedHand),
            "cursorNotAllowed" => style = style.cursor(CursorStyle::OperationNotAllowed),
            "cursorCrosshair" => style = style.cursor(CursorStyle::Crosshair),
            "occlude" => flags.occlude = true,
            "blockMouseExceptScroll" => flags.block_mouse_except_scroll = true,

            other => {
                return Err(ConvertError::new(path, other, "unsupported style property"));
            }
        }
    }

    Ok((style, flags))
}

fn decode_string(value: &Value, path: &str, property: &str) -> Result<String, ConvertError> {
    value
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a string", value))
}

fn decode_number(value: &Value, path: &str, property: &str) -> Result<f32, ConvertError> {
    let number = value
        .as_f64()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a number", value))?;
    if !number.is_finite() {
        return Err(ConvertError::invalid(path, property, value));
    }
    Ok(number as f32)
}

fn decode_non_negative(value: &Value, path: &str, property: &str) -> Result<f32, ConvertError> {
    let number = decode_number(value, path, property)?;
    if number < 0.0 {
        return Err(ConvertError::invalid(path, property, value));
    }
    Ok(number)
}

fn decode_non_negative_pixels(value: &Value, path: &str, property: &str) -> Result<gpui::Pixels, ConvertError> {
    Ok(px(decode_non_negative(value, path, property)?))
}

fn unit_component(value: &Value, path: &str, property: &str) -> Result<f32, ConvertError> {
    let number = decode_number(value, path, property)?;
    if !(0.0..=1.0).contains(&number) {
        return Err(ConvertError::invalid(path, property, value));
    }
    Ok(number)
}

fn decode_color(value: &Value, path: &str, property: &str) -> Result<Hsla, ConvertError> {
    let object = value
        .as_object()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a colour object", value))?;
    if object.contains_key("h") {
        let component = |key: &str| -> Result<f32, ConvertError> {
            let value = object
                .get(key)
                .ok_or_else(|| ConvertError::new(path, property, format!("missing `{key}`")))?;
            unit_component(value, path, property)
        };
        return Ok(Hsla {
            h: component("h")?,
            s: component("s")?,
            l: component("l")?,
            a: component("a")?,
        });
    }
    if object.contains_key("r") {
        let component = |key: &str| -> Result<f32, ConvertError> {
            let value = object
                .get(key)
                .ok_or_else(|| ConvertError::new(path, property, format!("missing `{key}`")))?;
            unit_component(value, path, property)
        };
        let rgba = Rgba {
            r: component("r")?,
            g: component("g")?,
            b: component("b")?,
            a: component("a")?,
        };
        return Ok(Hsla::from(rgba));
    }
    Err(ConvertError::invalid(path, property, value))
}

fn length_unit_parts(value: &Value, path: &str, property: &str) -> Result<Option<(String, f32)>, ConvertError> {
    if let Some(number) = value.as_f64() {
        if !number.is_finite() {
            return Err(ConvertError::invalid(path, property, value));
        }
        return Ok(Some(("px".to_owned(), number as f32)));
    }
    let object = value
        .as_object()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a length", value))?;
    let unit = object
        .get("unit")
        .and_then(Value::as_str)
        .ok_or_else(|| ConvertError::invalid(path, property, value))?;
    if unit == "auto" {
        return Ok(None);
    }
    let number = object
        .get("value")
        .ok_or_else(|| ConvertError::new(path, property, format!("missing `value` for unit `{unit}`")))?;
    let number = decode_number(number, path, property)?;
    match unit {
        "rem" => Ok(Some(("rem".to_owned(), number))),
        "relative" => {
            if !(0.0..=1.0).contains(&number) {
                return Err(ConvertError::invalid(path, property, value));
            }
            Ok(Some(("relative".to_owned(), number)))
        }
        other => Err(ConvertError::new(
            path,
            property,
            format!("unknown length unit `{other}`"),
        )),
    }
}

fn decode_length(value: &Value, path: &str, property: &str) -> Result<Length, ConvertError> {
    match length_unit_parts(value, path, property)? {
        Some((unit, number)) if unit == "px" => Ok(px(number).into()),
        Some((unit, number)) if unit == "rem" => Ok(rems(number).into()),
        Some((unit, number)) if unit == "relative" => Ok(Length::Definite(relative(number))),
        _ => Ok(auto()),
    }
}

fn decode_definite(value: &Value, path: &str, property: &str) -> Result<gpui::DefiniteLength, ConvertError> {
    match length_unit_parts(value, path, property)? {
        Some((unit, number)) if unit == "px" => Ok(px(number).into()),
        Some((unit, number)) if unit == "rem" => Ok(rems(number).into()),
        Some((unit, number)) if unit == "relative" => Ok(relative(number)),
        _ => Err(ConvertError::wrong_type(
            path,
            property,
            "a definite length (auto is not allowed here)",
            value,
        )),
    }
}

fn decode_size_pair(value: &Value, path: &str, property: &str) -> Result<(Length, Length), ConvertError> {
    let array = value
        .as_array()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a [width, height] pair", value))?;
    match array.as_slice() {
        [only] => {
            let length = decode_length(only, path, property)?;
            Ok((length, length))
        }
        [width, height] => Ok((
            decode_length(width, path, property)?,
            decode_length(height, path, property)?,
        )),
        _ => Err(ConvertError::invalid(path, property, value)),
    }
}

fn decode_text_align(value: &Value, path: &str, property: &str) -> Result<TextAlign, ConvertError> {
    match decode_string(value, path, property)?.as_str() {
        "left" => Ok(TextAlign::Left),
        "center" => Ok(TextAlign::Center),
        "right" => Ok(TextAlign::Right),
        _ => Err(ConvertError::invalid(path, property, value)),
    }
}

fn decode_cursor(value: &Value, path: &str, property: &str) -> Result<CursorStyle, ConvertError> {
    match decode_string(value, path, property)?.as_str() {
        "default" => Ok(CursorStyle::Arrow),
        "pointer" => Ok(CursorStyle::PointingHand),
        "text" => Ok(CursorStyle::IBeam),
        "move" => Ok(CursorStyle::ClosedHand),
        "grab" => Ok(CursorStyle::OpenHand),
        "grabbing" => Ok(CursorStyle::ClosedHand),
        "not-allowed" => Ok(CursorStyle::OperationNotAllowed),
        "crosshair" => Ok(CursorStyle::Crosshair),
        "col-resize" => Ok(CursorStyle::ResizeColumn),
        "row-resize" => Ok(CursorStyle::ResizeRow),
        _ => Err(ConvertError::invalid(path, property, value)),
    }
}

fn decode_shadows(value: &Value, path: &str, property: &str) -> Result<Vec<BoxShadow>, ConvertError> {
    match value {
        Value::Array(items) => items.iter().map(|item| decode_shadow(item, path, property)).collect(),
        Value::Object(_) => Ok(vec![decode_shadow(value, path, property)?]),
        _ => Err(ConvertError::wrong_type(
            path,
            property,
            "a shadow or an array of shadows",
            value,
        )),
    }
}

fn decode_shadow(value: &Value, path: &str, property: &str) -> Result<BoxShadow, ConvertError> {
    let object = value
        .as_object()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a shadow object", value))?;
    let fail = |message: &str| ConvertError::new(path, property, message.to_owned());

    let color = object
        .get("color")
        .ok_or_else(|| fail("shadow is missing `color`"))
        .and_then(|value| decode_color(value, path, property))?;
    let number = |key: &str| -> Result<f32, ConvertError> {
        match object.get(key) {
            Some(value) => decode_number(value, path, property),
            None => Ok(0.0),
        }
    };
    let inset = match object.get("inset") {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| ConvertError::wrong_type(path, property, "a boolean `inset`", value))?,
        None => false,
    };
    Ok(BoxShadow {
        color,
        offset: point(px(number("offsetX")?), px(number("offsetY")?)),
        blur_radius: px(number("blurRadius")?),
        spread_radius: px(number("spreadRadius")?),
        inset,
    })
}

fn mouse_button_name(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Navigate(NavigationDirection::Back) => "back",
        MouseButton::Navigate(NavigationDirection::Forward) => "forward",
    }
}

fn modifiers_json(modifiers: Modifiers) -> Value {
    serde_json::json!({
        "alt": modifiers.alt,
        "control": modifiers.control,
        "shift": modifiers.shift,
        "platform": modifiers.platform,
        "function": modifiers.function,
    })
}

/// Serialize a GPUI click event into the `ClickEvent` shape in the d.ts.
/// Keyboard and touch activations have no mouse button; the contract types
/// `button` as a mouse button, so they report the left button.
pub(crate) fn click_event_json(event: &ClickEvent) -> String {
    let payload = match event {
        ClickEvent::Mouse(click) => {
            let up = &click.up;
            serde_json::json!({
                "button": mouse_button_name(up.button),
                "position": {
                    "x": f32::from(up.position.x),
                    "y": f32::from(up.position.y),
                },
                "modifiers": modifiers_json(up.modifiers),
                "clickCount": up.click_count,
            })
        }
        ClickEvent::Keyboard(click) => serde_json::json!({
            "button": "left",
            "position": {
                "x": f32::from(click.bounds.origin.x),
                "y": f32::from(click.bounds.origin.y),
            },
            "modifiers": modifiers_json(Modifiers::default()),
            "clickCount": 1,
        }),
        ClickEvent::Touch(click) => serde_json::json!({
            "button": "left",
            "position": {
                "x": f32::from(click.position.x),
                "y": f32::from(click.position.y),
            },
            "modifiers": modifiers_json(Modifiers::default()),
            "clickCount": click.tap_count,
        }),
    };
    payload.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(json: &str, path: &str) -> Result<(StyleRefinement, StyleFlags), ConvertError> {
        let map: Map<String, Value> = serde_json::from_str(json)
            .map_err(|error| ConvertError::new(path, "style", format!("test fixture: {error}")))?;
        decode_style(&map, path)
    }

    fn ok<T>(result: Result<T, ConvertError>) -> T {
        match result {
            Ok(value) => value,
            Err(error) => panic!("expected Ok, got {error}"),
        }
    }

    fn err<T>(result: Result<T, ConvertError>) -> ConvertError {
        match result {
            Ok(_) => panic!("expected an error"),
            Err(error) => error,
        }
    }

    #[test]
    fn decodes_lengths_and_units() {
        assert_eq!(
            decode_length(&serde_json::json!(8), "p", "w").ok(),
            Some(px(8.0).into())
        );
        assert_eq!(
            decode_length(&serde_json::json!({"unit": "rem", "value": 1.5}), "p", "w").ok(),
            Some(rems(1.5).into())
        );
        assert_eq!(
            decode_length(&serde_json::json!({"unit": "relative", "value": 0.5}), "p", "w").ok(),
            Some(Length::Definite(relative(0.5)))
        );
        assert_eq!(
            decode_length(&serde_json::json!({"unit": "auto"}), "p", "w").ok(),
            Some(auto())
        );
    }

    #[test]
    fn rejects_auto_for_padding_and_unknown_units() {
        let error = err(decode_definite(&serde_json::json!({"unit": "auto"}), "el", "p"));
        assert_eq!(error.property, "p");
        assert!(error.message.contains("auto"));
        let error = err(decode_length(
            &serde_json::json!({"unit": "vmin", "value": 4}),
            "el",
            "w",
        ));
        assert!(error.message.contains("vmin"));
    }

    #[test]
    fn decodes_rgba_and_hsla_colors() {
        let rgba = ok(decode_color(
            &serde_json::json!({"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0}),
            "el",
            "bg",
        ));
        assert_eq!(
            rgba,
            Hsla::from(Rgba {
                r: 1.0,
                g: 0.0,
                b: 0.0,
                a: 1.0
            })
        );
        let hsla = ok(decode_color(
            &serde_json::json!({"h": 0.5, "s": 1.0, "l": 0.5, "a": 0.25}),
            "el",
            "bg",
        ));
        assert_eq!(hsla.h, 0.5);
        assert_eq!(hsla.a, 0.25);
    }

    #[test]
    fn rejects_out_of_range_color_and_missing_components() {
        let error = err(decode_color(
            &serde_json::json!({"r": 2.0, "g": 0.0, "b": 0.0, "a": 1.0}),
            "el",
            "bg",
        ));
        assert_eq!(error.property, "bg");
        let error = err(decode_color(
            &serde_json::json!({"h": 0.5, "s": 1.0, "l": 0.5}),
            "el",
            "bg",
        ));
        assert!(error.message.contains("missing `a`"));
        let error = err(decode_color(&serde_json::json!("red"), "el", "bg"));
        assert!(error.message.contains("colour object"));
    }

    #[test]
    fn style_order_is_preserved_for_shorthands() {
        let (refinement, _) = ok(style(r#"{"p": 8, "px": 4}"#, "el"));
        assert_eq!(refinement.padding.top, Some(px(8.0).into()));
        assert_eq!(refinement.padding.left, Some(px(4.0).into()));
        let (refinement, _) = ok(style(r#"{"px": 4, "p": 8}"#, "el"));
        assert_eq!(refinement.padding.left, Some(px(8.0).into()));
    }

    #[test]
    fn unknown_style_property_names_the_path_and_property() {
        let error = err(style(r#"{"flexGroww": 1}"#, "w1.0.0"));
        assert_eq!(error.path, "w1.0.0");
        assert_eq!(error.property, "flexGroww");
        assert!(error.message.contains("unsupported style property"));
    }

    #[test]
    fn invalid_style_value_names_the_path_and_property() {
        let error = err(style(r#"{"opacity": 4}"#, "w1.0.1"));
        assert_eq!(error.path, "w1.0.1");
        assert_eq!(error.property, "opacity");
        let error = err(style(r#"{"fontWeight": 42}"#, "w1.0.1"));
        assert_eq!(error.property, "fontWeight");
        let error = err(style(r#"{"gap": "big"}"#, "w1.0.1"));
        assert_eq!(error.property, "gap");
    }

    #[test]
    fn decodes_shadow_object_and_array() {
        let one = ok(decode_shadows(
            &serde_json::json!({
                "color": {"h": 0.0, "s": 0.0, "l": 0.0, "a": 0.5},
                "offsetX": 1,
                "offsetY": 2,
                "blurRadius": 3,
                "spreadRadius": 4,
                "inset": true
            }),
            "el",
            "shadow",
        ));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].offset, point(px(1.0), px(2.0)));
        assert_eq!(one[0].blur_radius, px(3.0));
        assert_eq!(one[0].spread_radius, px(4.0));
        assert!(one[0].inset);

        let two = ok(decode_shadows(
            &serde_json::json!([
                {"color": {"h": 0.0, "s": 0.0, "l": 0.0, "a": 0.5}},
                {"color": {"r": 0.0, "g": 0.0, "b": 0.0, "a": 1.0}, "blurRadius": 2}
            ]),
            "el",
            "shadow",
        ));
        assert_eq!(two.len(), 2);
    }

    #[test]
    fn click_event_json_matches_the_contract() {
        let click = ClickEvent::Mouse(gpui::MouseClickEvent {
            down: gpui::MouseDownEvent::default(),
            up: gpui::MouseUpEvent {
                button: MouseButton::Right,
                position: point(px(12.5), px(30.0)),
                modifiers: Modifiers {
                    shift: true,
                    control: true,
                    ..Modifiers::default()
                },
                click_count: 2,
            },
        });
        let payload: Value = match serde_json::from_str(&click_event_json(&click)) {
            Ok(payload) => payload,
            Err(error) => panic!("click payload is not valid JSON: {error}"),
        };
        assert_eq!(payload["button"], "right");
        assert_eq!(payload["position"]["x"], 12.5);
        assert_eq!(payload["position"]["y"], 30.0);
        assert_eq!(payload["clickCount"], 2);
        assert_eq!(payload["modifiers"]["shift"], true);
        assert_eq!(payload["modifiers"]["control"], true);
        assert_eq!(payload["modifiers"]["alt"], false);
    }
}
