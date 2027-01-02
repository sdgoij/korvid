//! Conversion from the element description JSON the prelude produces into
//! GPUI elements. Every invalid style value is reported with the element path
//! and property name; malformed input is a diagnostic, never a panic.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use accesskit::{Action as A11yAction, ActionData, ScrollHint, ScrollUnit};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Background, Bounds, BoxShadow, ClickEvent, Corners, CursorStyle, Edges, FontWeight, Hsla, Image,
    ImageFormat, KeyDownEvent, KeyUpEvent, Length, Modifiers, MouseButton, MouseMoveEvent, NavigationDirection,
    ObjectFit, Orientation, PaintQuad, Path as GpuiPath, PathBuilder, Pixels, Point, Refineable, Rgba, Role,
    ScrollDelta, ScrollEvent, SharedString, Stateful, StyleRefinement, Styled, TextAlign, Toggled, Window, auto,
    canvas, div, fill, img, point, px, relative, rems, size as gpui_size, svg, transparent_black, uniform_list,
};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::base64;
use crate::host::Shared;
use crate::input::{InputElement, InputSpec};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConvertError {
    pub(crate) path: String,
    pub(crate) property: String,
    pub(crate) message: String,
}

impl ConvertError {
    pub(crate) fn new(path: &str, property: &str, message: impl Into<String>) -> Self {
        Self {
            path: path.to_owned(),
            property: property.to_owned(),
            message: message.into(),
        }
    }

    pub(crate) fn invalid(path: &str, property: &str, value: &Value) -> Self {
        Self::new(path, property, format!("invalid value {}", render_value(value)))
    }

    pub(crate) fn wrong_type(path: &str, property: &str, expected: &str, value: &Value) -> Self {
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

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NodeDesc {
    #[serde(rename = "type")]
    pub(crate) kind: String,
    pub(crate) path: String,
    pub(crate) id: String,
    #[serde(default)]
    pub(crate) style: Map<String, Value>,
    #[serde(default)]
    pub(crate) events: BTreeMap<String, u64>,
    #[serde(default)]
    pub(crate) children: Vec<ChildDesc>,
    #[serde(default)]
    pub(crate) states: StatesDesc,
    #[serde(default)]
    pub(crate) focusable: Option<FocusableDesc>,
    #[serde(default)]
    pub(crate) group: Option<String>,
    #[serde(default)]
    pub(crate) accessibility: Option<Map<String, Value>>,
    #[serde(default, rename = "a11yActions")]
    pub(crate) a11y_actions: BTreeMap<String, u64>,
    #[serde(default)]
    pub(crate) props: Map<String, Value>,
}

#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StatesDesc {
    #[serde(default)]
    hover: Option<Map<String, Value>>,
    #[serde(default)]
    active: Option<Map<String, Value>>,
    #[serde(default)]
    focus: Option<Map<String, Value>>,
    #[serde(default)]
    focus_visible: Option<Map<String, Value>>,
    #[serde(default)]
    group_hover: BTreeMap<String, Map<String, Value>>,
}

impl StatesDesc {
    fn is_empty(&self) -> bool {
        self.hover.is_none()
            && self.active.is_none()
            && self.focus.is_none()
            && self.focus_visible.is_none()
            && self.group_hover.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FocusableDesc {
    #[serde(default)]
    tab_index: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub(crate) enum ChildDesc {
    Text(String),
    Element(Box<NodeDesc>),
}

const SUPPORTED_EVENTS: [&str; 12] = [
    "click",
    "auxClick",
    "mouseDown",
    "mouseUp",
    "mouseMove",
    "mouseExit",
    "hover",
    "scroll",
    "keyDown",
    "keyUp",
    "focus",
    "blur",
];

fn is_supported_event(name: &str) -> bool {
    SUPPORTED_EVENTS.contains(&name)
}

fn is_input_event(name: &str) -> bool {
    matches!(name, "input" | "submit")
}

fn is_kit_event(name: &str) -> bool {
    matches!(
        name,
        "change" | "input" | "submit" | "confirm" | "cancel" | "close" | "resize" | "select" | "toggle" | "layout"
    )
}

/// Build the GPUI element tree for one rendered window from the prelude's
/// JSON description.
pub(crate) fn build(
    json: &str,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
    opaque_background: bool,
) -> Result<AnyElement, ConvertError> {
    let node: NodeDesc = serde_json::from_str(json)
        .map_err(|error| ConvertError::new("<root>", "tree", format!("malformed element description: {error}")))?;
    build_node(&node, shared, window_id, window, cx, Some(opaque_background))
}

/// Give the root a platform-independent default canvas and text colour.
/// Opaque windows otherwise show GPUI's platform clear colour (white on
/// Windows, black on macOS) while text defaults to black on both.
fn apply_root_defaults(style: &mut StyleRefinement, opaque_background: bool) {
    if opaque_background && style.background.is_none() {
        style.background = Some(gpui::white().into());
    }
    if style.text.color.is_none() {
        style.text.color = Some(gpui::black());
    }
}

pub(crate) fn build_node(
    node: &NodeDesc,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
    root_opaque: Option<bool>,
) -> Result<AnyElement, ConvertError> {
    if !matches!(
        node.kind.as_str(),
        "div" | "text" | "img" | "svg" | "canvas" | "input" | "uniformList" | "kit" | "dom"
    ) {
        return Err(ConvertError::new(
            &node.path,
            "type",
            format!("unknown element type `{}`", node.kind),
        ));
    }
    if node.kind == "dom" {
        return build_dom(node, shared, window_id, cx);
    }
    for event in node.events.keys() {
        let allowed = is_supported_event(event)
            || (node.kind == "input" && is_input_event(event))
            || (node.kind == "kit" && is_kit_event(event));
        if !allowed {
            return Err(ConvertError::new(
                &node.path,
                "events",
                format!("unsupported event `{event}`"),
            ));
        }
    }
    let has_focus_events = node.events.contains_key("focus") || node.events.contains_key("blur");
    if has_focus_events && node.focusable.is_none() {
        return Err(ConvertError::new(
            &node.path,
            "events",
            "onFocus/onBlur requires the element to be focusable()",
        ));
    }

    let (mut style, flags) = decode_style(&node.style, &node.path)?;
    if let Some(opaque) = root_opaque {
        apply_root_defaults(&mut style, opaque);
    }
    let element = match node.kind.as_str() {
        "div" | "text" => build_box(node, style, flags, shared, window_id, window, cx)?,
        "img" => build_img(node, style, flags, shared, window_id, window, cx)?,
        "svg" => build_svg(node, style, flags, shared, window_id, window, cx)?,
        "canvas" => build_canvas(node, style, flags, shared)?,
        "input" => build_input(node, style, flags, shared, window_id, window, cx)?,
        "uniformList" => build_uniform_list(node, style, flags, shared, window_id, window, cx)?,
        "kit" => build_kit(node, style, flags, shared, window_id, window, cx)?,
        _ => {
            return Err(ConvertError::new(
                &node.path,
                "type",
                format!("unknown element type `{}`", node.kind),
            ));
        }
    };
    Ok(crate::measure::wrap(element, shared, window_id, node.id.clone()))
}

fn ensure_leaf(node: &NodeDesc) -> Result<(), ConvertError> {
    if !node.children.is_empty() {
        return Err(ConvertError::new(
            &node.path,
            "children",
            format!("`{}` elements cannot have children", node.kind),
        ));
    }
    Ok(())
}

/// Validates a `domView()` descriptor: leaf only, no style or events and the
/// `"korvid/dom"` module imported. The DOM layer paints and routes its own
/// input, so a descriptor style or event would be silently lost; rejecting it
/// keeps the mistake visible instead.
fn check_dom_requirements(node: &NodeDesc, module_installed: bool) -> Result<(), ConvertError> {
    ensure_leaf(node)?;
    if !node.style.is_empty() {
        return Err(ConvertError::new(
            &node.path,
            "style",
            "`domView()` takes no style or events; style the document instead",
        ));
    }
    if !node.events.is_empty() {
        return Err(ConvertError::new(
            &node.path,
            "events",
            "`domView()` takes no style or events; style the document instead",
        ));
    }
    if !node.states.is_empty()
        || node.focusable.is_some()
        || node.group.is_some()
        || node.accessibility.is_some()
        || !node.props.is_empty()
        || !node.a11y_actions.is_empty()
    {
        return Err(ConvertError::new(
            &node.path,
            "props",
            "`domView()` takes no style or events; style the document instead",
        ));
    }
    if !module_installed {
        return Err(ConvertError::new(
            &node.path,
            "type",
            "`domView()` requires importing \"korvid/dom\"",
        ));
    }
    Ok(())
}

fn build_dom(node: &NodeDesc, shared: &Shared, window_id: u64, cx: &mut App) -> Result<AnyElement, ConvertError> {
    check_dom_requirements(node, shared.dom_module_installed())?;
    // The document's initial `<html>`/`<head>`/`<body>` tree is built in JS on
    // first document use (ADR 017 keeps module evaluation host-free); make sure
    // that happened before the host renders the tree.
    shared.ensure_dom_document().map_err(|message| {
        ConvertError::new(
            &node.path,
            "type",
            format!("`domView()` could not initialise the document: {message}"),
        )
    })?;
    shared.install_dom_text_system(cx);
    let element = crate::dom_view::build(shared, window_id, cx);
    Ok(crate::measure::wrap(element, shared, window_id, node.id.clone()))
}

#[cfg(feature = "kit")]
fn build_kit(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    crate::kit::components::build(node, style, &flags, shared, window_id, window, cx)
}

#[cfg(not(feature = "kit"))]
fn build_kit(
    node: &NodeDesc,
    _style: StyleRefinement,
    _flags: StyleFlags,
    _shared: &Shared,
    _window_id: u64,
    _window: &mut Window,
    _cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    if !node.children.is_empty() {
        return Err(ConvertError::new(
            &node.path,
            "children",
            "`kit` elements cannot have children",
        ));
    }
    Err(ConvertError::new(
        &node.path,
        "type",
        "kit components require the `kit` Cargo feature",
    ))
}

fn build_box(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    let mut element = div();
    element.style().refine(&style);
    for child in &node.children {
        element = match child {
            ChildDesc::Text(text) => element.child(text.clone()),
            ChildDesc::Element(child) => element.child(build_node(child, shared, window_id, window, cx, None)?),
        };
    }
    decorate_interactive_parent(element, node, &flags, shared, window_id, window, cx)
}

fn build_img(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    ensure_leaf(node)?;
    for key in node.props.keys() {
        if !matches!(key.as_str(), "src" | "externalPath" | "data" | "mimeType" | "objectFit") {
            return Err(ConvertError::new(
                &node.path,
                key,
                format!("unsupported img property `{key}`"),
            ));
        }
    }
    let sources = ["src", "externalPath", "data"]
        .iter()
        .filter(|key| node.props.contains_key(**key))
        .count();
    if sources != 1 {
        return Err(ConvertError::new(
            &node.path,
            "props",
            "img requires exactly one of `src`, `externalPath` or `data`",
        ));
    }
    let mut element = if let Some(value) = node.props.get("src") {
        let src = match value {
            Value::String(src) if !src.is_empty() => src.clone(),
            other => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "src",
                    "a non-empty asset path",
                    other,
                ));
            }
        };
        if !shared.assets().has(&src) {
            return Err(ConvertError::new(
                &node.path,
                "src",
                format!("asset `{src}` is not in the snapshot"),
            ));
        }
        img(src)
    } else if let Some(value) = node.props.get("externalPath") {
        let path = decode_string(value, &node.path, "externalPath")?;
        if path.is_empty() {
            return Err(ConvertError::new(
                &node.path,
                "externalPath",
                "expected a non-empty file path",
            ));
        }
        img(std::path::PathBuf::from(path))
    } else {
        let encoded = decode_string(node.props.get("data").unwrap_or(&Value::Null), &node.path, "data")?;
        let bytes = base64::decode(&encoded)
            .map_err(|error| ConvertError::new(&node.path, "data", format!("invalid base64 image data: {error}")))?;
        if bytes.is_empty() {
            return Err(ConvertError::new(&node.path, "data", "image data must not be empty"));
        }
        let format = match node.props.get("mimeType") {
            Some(value) => {
                let mime = decode_string(value, &node.path, "mimeType")?;
                ImageFormat::from_mime_type(mime.trim().to_ascii_lowercase().as_str()).ok_or_else(|| {
                    ConvertError::new(&node.path, "mimeType", format!("unsupported image MIME type `{mime}`"))
                })?
            }
            None => sniff_image_format(&bytes).ok_or_else(|| {
                ConvertError::new(
                    &node.path,
                    "data",
                    "cannot determine the image format; pass mimeType (for example \"image/png\")",
                )
            })?,
        };
        img(Arc::new(Image::from_bytes(format, bytes)))
    };
    if node.props.contains_key("mimeType") && !node.props.contains_key("data") {
        return Err(ConvertError::new(
            &node.path,
            "mimeType",
            "mimeType is only valid with `data`",
        ));
    }
    let object_fit = match node.props.get("objectFit") {
        Some(value) => Some(decode_object_fit(value, &node.path)?),
        None => None,
    };
    element.style().refine(&style);
    if let Some(fit) = object_fit {
        element = element.object_fit(fit);
    }
    decorate_interactive(element, node, &flags, shared, window_id, window, cx)
}

fn sniff_image_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some(ImageFormat::Jpeg)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if bytes.starts_with(b"BM") {
        Some(ImageFormat::Bmp)
    } else {
        let head = &bytes[..bytes.len().min(1024)];
        std::str::from_utf8(head).ok().and_then(|text| {
            let text = text.trim_start();
            (text.starts_with("<svg") || (text.starts_with("<?xml") && text.contains("<svg")))
                .then_some(ImageFormat::Svg)
        })
    }
}

fn build_svg(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    ensure_leaf(node)?;
    for key in node.props.keys() {
        if !matches!(key.as_str(), "path" | "externalPath" | "data") {
            return Err(ConvertError::new(
                &node.path,
                key,
                format!("unsupported svg property `{key}`"),
            ));
        }
    }
    let sources = ["path", "externalPath", "data"]
        .iter()
        .filter(|key| node.props.contains_key(**key))
        .count();
    if sources != 1 {
        return Err(ConvertError::new(
            &node.path,
            "props",
            "svg requires exactly one of `path`, `externalPath` or `data`",
        ));
    }
    let mut element = svg();
    if let Some(value) = node.props.get("path") {
        let asset_path = decode_string(value, &node.path, "path")?;
        if !shared.assets().has(&asset_path) {
            return Err(ConvertError::new(
                &node.path,
                "path",
                format!("asset `{asset_path}` is not in the snapshot"),
            ));
        }
        element = element.path(asset_path);
    } else if let Some(value) = node.props.get("externalPath") {
        element = element.external_path(decode_string(value, &node.path, "externalPath")?);
    } else if let Some(value) = node.props.get("data") {
        let encoded = decode_string(value, &node.path, "data")?;
        let bytes = base64::decode(&encoded)
            .map_err(|error| ConvertError::new(&node.path, "data", format!("invalid base64 SVG data: {error}")))?;
        element = element.data(&bytes);
    }
    let style = if style.text.color.is_none() {
        style.text_color(gpui::black())
    } else {
        style
    };
    element.style().refine(&style);
    decorate_interactive(element, node, &flags, shared, window_id, window, cx)
}

fn build_canvas(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
) -> Result<AnyElement, ConvertError> {
    ensure_leaf(node)?;
    for key in node.props.keys() {
        if key != "paint" {
            return Err(ConvertError::new(
                &node.path,
                key,
                format!("unsupported canvas property `{key}`"),
            ));
        }
    }
    let handler_id = match node.props.get("paint") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| ConvertError::wrong_type(&node.path, "paint", "a paint handler id", value))?,
        None => {
            return Err(ConvertError::new(
                &node.path,
                "paint",
                "canvas requires a paint function",
            ));
        }
    };
    if !node.events.is_empty()
        || !node.states.is_empty()
        || node.focusable.is_some()
        || node.group.is_some()
        || node.accessibility.is_some()
        || !node.a11y_actions.is_empty()
    {
        return Err(ConvertError::new(
            &node.path,
            "type",
            "canvas elements do not support interactivity",
        ));
    }
    if flags.occlude || flags.block_mouse_except_scroll || flags.overflow_x_scroll || flags.overflow_y_scroll {
        return Err(ConvertError::new(
            &node.path,
            "style",
            "canvas elements do not support occlude, blockMouseExceptScroll or overflow scroll styles",
        ));
    }
    let shared = shared.clone();
    let element_path = node.path.clone();
    let mut element: gpui::Canvas<()> = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, _state, window, _cx| {
            paint_canvas(&shared, handler_id, &element_path, bounds, window);
        },
    );
    element.style().refine(&style);
    Ok(element.into_any_element())
}

/// ARIA role names mapped to AccessKit roles. The same list is the `Role`
/// string union in `crates/contract/src/korvid.rs` (and generated into
/// `types/korvid.d.ts`); `generic` is omitted because GPUI filters
/// `GenericContainer` out of the accessibility tree.
const ROLE_TABLE: &[(&str, Role)] = &[
    ("abbr", Role::Abbr),
    ("alert", Role::Alert),
    ("alertdialog", Role::AlertDialog),
    ("application", Role::Application),
    ("article", Role::Article),
    ("banner", Role::Banner),
    ("blockquote", Role::Blockquote),
    ("button", Role::Button),
    ("caption", Role::Caption),
    ("cell", Role::Cell),
    ("checkbox", Role::CheckBox),
    ("code", Role::Code),
    ("columnheader", Role::ColumnHeader),
    ("combobox", Role::ComboBox),
    ("complementary", Role::Complementary),
    ("contentinfo", Role::ContentInfo),
    ("definition", Role::Definition),
    ("dialog", Role::Dialog),
    ("document", Role::Document),
    ("emphasis", Role::Emphasis),
    ("feed", Role::Feed),
    ("figure", Role::Figure),
    ("footer", Role::Footer),
    ("form", Role::Form),
    ("grid", Role::Grid),
    ("gridcell", Role::GridCell),
    ("group", Role::Group),
    ("heading", Role::Heading),
    ("img", Role::Image),
    ("link", Role::Link),
    ("list", Role::List),
    ("listbox", Role::ListBox),
    ("listitem", Role::ListItem),
    ("log", Role::Log),
    ("main", Role::Main),
    ("mark", Role::Mark),
    ("marquee", Role::Marquee),
    ("math", Role::Math),
    ("menu", Role::Menu),
    ("menubar", Role::MenuBar),
    ("menuitem", Role::MenuItem),
    ("menuitemcheckbox", Role::MenuItemCheckBox),
    ("menuitemradio", Role::MenuItemRadio),
    ("meter", Role::Meter),
    ("navigation", Role::Navigation),
    ("note", Role::Note),
    ("option", Role::ListBoxOption),
    ("paragraph", Role::Paragraph),
    ("progressbar", Role::ProgressIndicator),
    ("radio", Role::RadioButton),
    ("radiogroup", Role::RadioGroup),
    ("region", Role::Region),
    ("row", Role::Row),
    ("rowgroup", Role::RowGroup),
    ("rowheader", Role::RowHeader),
    ("scrollbar", Role::ScrollBar),
    ("search", Role::Search),
    ("searchbox", Role::SearchInput),
    ("section", Role::Section),
    ("sectionfooter", Role::SectionFooter),
    ("sectionheader", Role::SectionHeader),
    ("separator", Role::Splitter),
    ("slider", Role::Slider),
    ("spinbutton", Role::SpinButton),
    ("status", Role::Status),
    ("strong", Role::Strong),
    ("suggestion", Role::Suggestion),
    ("svg", Role::SvgRoot),
    ("switch", Role::Switch),
    ("tab", Role::Tab),
    ("table", Role::Table),
    ("tablist", Role::TabList),
    ("tabpanel", Role::TabPanel),
    ("term", Role::Term),
    ("textbox", Role::TextInput),
    ("time", Role::Time),
    ("timer", Role::Timer),
    ("titlebar", Role::TitleBar),
    ("toolbar", Role::Toolbar),
    ("tooltip", Role::Tooltip),
    ("tree", Role::Tree),
    ("treegrid", Role::TreeGrid),
    ("treeitem", Role::TreeItem),
    ("video", Role::Video),
    ("window", Role::Window),
];

#[derive(Default)]
struct ParsedAccessibility {
    role: Option<Role>,
    accessibility_id: Option<String>,
    label: Option<String>,
    description: Option<String>,
    keyshortcuts: Option<String>,
    active_descendant: bool,
    selected: Option<bool>,
    expanded: Option<bool>,
    toggled: Option<Toggled>,
    value: Option<String>,
    placeholder: Option<String>,
    numeric_value: Option<f64>,
    numeric_value_step: Option<f64>,
    min_numeric_value: Option<f64>,
    max_numeric_value: Option<f64>,
    orientation: Option<Orientation>,
    level: Option<usize>,
    position_in_set: Option<usize>,
    size_of_set: Option<usize>,
    row_index: Option<usize>,
    column_index: Option<usize>,
    row_count: Option<usize>,
    column_count: Option<usize>,
}

fn parse_node_accessibility(node: &NodeDesc) -> Result<ParsedAccessibility, ConvertError> {
    match &node.accessibility {
        Some(map) => parse_accessibility(map, &node.path),
        None => Ok(ParsedAccessibility::default()),
    }
}

fn decode_role(value: &Value, path: &str) -> Result<Role, ConvertError> {
    let name = decode_string(value, path, "accessibility.role")?;
    ROLE_TABLE
        .iter()
        .find(|(role_name, _)| *role_name == name)
        .map(|(_, role)| *role)
        .ok_or_else(|| ConvertError::invalid(path, "accessibility.role", value))
}

fn accessibility_flag(value: &Value, path: &str, property: &str) -> Result<bool, ConvertError> {
    value
        .as_bool()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a boolean", value))
}

fn accessibility_number(value: &Value, path: &str, property: &str) -> Result<f64, ConvertError> {
    let number = value
        .as_f64()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a finite number", value))?;
    if !number.is_finite() {
        return Err(ConvertError::invalid(path, property, value));
    }
    Ok(number)
}

fn accessibility_count(value: &Value, path: &str, property: &str) -> Result<usize, ConvertError> {
    let number = value
        .as_u64()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a non-negative integer", value))?;
    usize::try_from(number).map_err(|_| ConvertError::invalid(path, property, value))
}

fn decode_toggled(value: &Value, path: &str) -> Result<Toggled, ConvertError> {
    match value {
        Value::Bool(true) => Ok(Toggled::True),
        Value::Bool(false) => Ok(Toggled::False),
        Value::String(text) if text == "mixed" => Ok(Toggled::Mixed),
        _ => Err(ConvertError::wrong_type(
            path,
            "accessibility.toggled",
            "a boolean or \"mixed\"",
            value,
        )),
    }
}

fn decode_orientation(value: &Value, path: &str) -> Result<Orientation, ConvertError> {
    match decode_string(value, path, "accessibility.orientation")?.as_str() {
        "horizontal" => Ok(Orientation::Horizontal),
        "vertical" => Ok(Orientation::Vertical),
        _ => Err(ConvertError::invalid(path, "accessibility.orientation", value)),
    }
}

fn parse_accessibility(map: &Map<String, Value>, path: &str) -> Result<ParsedAccessibility, ConvertError> {
    let mut parsed = ParsedAccessibility::default();
    for (key, value) in map {
        match key.as_str() {
            "role" => parsed.role = Some(decode_role(value, path)?),
            "accessibilityId" => {
                parsed.accessibility_id = Some(decode_string(value, path, "accessibility.accessibilityId")?);
            }
            "label" => parsed.label = Some(decode_string(value, path, "accessibility.label")?),
            "description" => {
                parsed.description = Some(decode_string(value, path, "accessibility.description")?);
            }
            "keyshortcuts" => {
                parsed.keyshortcuts = Some(decode_string(value, path, "accessibility.keyshortcuts")?);
            }
            "activeDescendant" => {
                parsed.active_descendant = accessibility_flag(value, path, "accessibility.activeDescendant")?;
            }
            "selected" => parsed.selected = Some(accessibility_flag(value, path, "accessibility.selected")?),
            "expanded" => parsed.expanded = Some(accessibility_flag(value, path, "accessibility.expanded")?),
            "toggled" => parsed.toggled = Some(decode_toggled(value, path)?),
            "value" => parsed.value = Some(decode_string(value, path, "accessibility.value")?),
            "placeholder" => {
                parsed.placeholder = Some(decode_string(value, path, "accessibility.placeholder")?);
            }
            "numericValue" => {
                parsed.numeric_value = Some(accessibility_number(value, path, "accessibility.numericValue")?);
            }
            "numericValueStep" => {
                parsed.numeric_value_step = Some(accessibility_number(value, path, "accessibility.numericValueStep")?);
            }
            "minNumericValue" => {
                parsed.min_numeric_value = Some(accessibility_number(value, path, "accessibility.minNumericValue")?);
            }
            "maxNumericValue" => {
                parsed.max_numeric_value = Some(accessibility_number(value, path, "accessibility.maxNumericValue")?);
            }
            "orientation" => parsed.orientation = Some(decode_orientation(value, path)?),
            "level" => parsed.level = Some(accessibility_count(value, path, "accessibility.level")?),
            "positionInSet" => {
                parsed.position_in_set = Some(accessibility_count(value, path, "accessibility.positionInSet")?);
            }
            "sizeOfSet" => parsed.size_of_set = Some(accessibility_count(value, path, "accessibility.sizeOfSet")?),
            "rowIndex" => parsed.row_index = Some(accessibility_count(value, path, "accessibility.rowIndex")?),
            "columnIndex" => {
                parsed.column_index = Some(accessibility_count(value, path, "accessibility.columnIndex")?);
            }
            "rowCount" => parsed.row_count = Some(accessibility_count(value, path, "accessibility.rowCount")?),
            "columnCount" => {
                parsed.column_count = Some(accessibility_count(value, path, "accessibility.columnCount")?);
            }
            other => {
                return Err(ConvertError::new(
                    path,
                    "accessibility",
                    format!("unsupported accessibility property `{other}`"),
                ));
            }
        }
    }
    Ok(parsed)
}

struct UniformListProps {
    count: usize,
    render_item: u64,
    decorate: Option<u64>,
}

fn parse_uniform_list_props(map: &Map<String, Value>, path: &str) -> Result<UniformListProps, ConvertError> {
    for key in map.keys() {
        if !matches!(key.as_str(), "count" | "renderItem" | "decorate") {
            return Err(ConvertError::new(
                path,
                key,
                format!("unsupported uniformList property `{key}`"),
            ));
        }
    }
    let count = match map.get("count") {
        Some(value) => {
            let count = value
                .as_u64()
                .ok_or_else(|| ConvertError::wrong_type(path, "count", "a non-negative integer", value))?;
            usize::try_from(count).map_err(|_| ConvertError::invalid(path, "count", value))?
        }
        None => return Err(ConvertError::new(path, "count", "uniformList requires a count")),
    };
    let render_item = match map.get("renderItem") {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| ConvertError::wrong_type(path, "renderItem", "a renderItem handler id", value))?,
        None => {
            return Err(ConvertError::new(
                path,
                "renderItem",
                "uniformList requires a renderItem function",
            ));
        }
    };
    Ok(UniformListProps {
        count,
        render_item,
        decorate: match map.get("decorate") {
            Some(value) => Some(
                value
                    .as_u64()
                    .ok_or_else(|| ConvertError::wrong_type(path, "decorate", "a decorate handler id", value))?,
            ),
            None => None,
        },
    })
}

fn build_uniform_list(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    ensure_leaf(node)?;
    let props = parse_uniform_list_props(&node.props, &node.path)?;
    let list_shared = shared.clone();
    let handler_id = props.render_item;
    let scroll_handle = shared.list_scroll_handle(window_id, &node.id);
    let mut element = uniform_list(node.id.clone(), props.count, move |range, window, cx| {
        render_list_items(&list_shared, window_id, handler_id, range, window, cx)
    })
    .track_scroll(&scroll_handle);
    if let Some(decorate) = props.decorate {
        element = element.with_decoration(JsListDecoration {
            shared: shared.clone(),
            window_id,
            handler_id: decorate,
        });
    }
    #[cfg(feature = "kit")]
    {
        element = element.with_decoration(ListScrollbarDecoration {
            handle: scroll_handle.clone(),
            id: node.id.clone(),
        });
    }
    element.style().refine(&style);
    decorate_interactive(element, node, &flags, shared, window_id, window, cx)
}

/// The real GPUI scrollbar drawn over a `uniformList` (ADR 029).
#[cfg(feature = "kit")]
struct ListScrollbarDecoration {
    handle: gpui::UniformListScrollHandle,
    id: String,
}

#[cfg(feature = "kit")]
impl gpui::UniformListDecoration for ListScrollbarDecoration {
    fn compute(
        &self,
        _visible_range: std::ops::Range<usize>,
        _bounds: Bounds<Pixels>,
        _scroll_offset: Point<Pixels>,
        _item_height: Pixels,
        _item_count: usize,
        _window: &mut Window,
        _cx: &mut App,
    ) -> AnyElement {
        div()
            .relative()
            .size_full()
            .child(
                gpui_base::Scrollbar::new(&self.handle)
                    .id(format!("{}::scrollbar", self.id))
                    .axis(gpui_base::ScrollbarAxis::Both),
            )
            .into_any_element()
    }
}

fn render_list_items(
    shared: &Shared,
    window_id: u64,
    handler_id: u64,
    range: std::ops::Range<usize>,
    window: &mut Window,
    cx: &mut App,
) -> Vec<AnyElement> {
    if range.is_empty() {
        return Vec::new();
    }
    let json = match shared.render_items(window_id, handler_id, range.start, range.end) {
        Ok(json) => json,
        Err(error) => {
            eprintln!("korvid: render error: {error}");
            return vec![crate::view::error_element(&error)];
        }
    };
    let nodes: Vec<NodeDesc> = match serde_json::from_str(&json) {
        Ok(nodes) => nodes,
        Err(error) => {
            let message = format!("malformed uniformList item description: {error}");
            eprintln!("korvid: render error: {message}");
            return vec![crate::view::error_element(&message)];
        }
    };
    let mut items = Vec::with_capacity(nodes.len());
    for node in &nodes {
        match build_node(node, shared, window_id, window, cx, None) {
            Ok(element) => items.push(element),
            Err(error) => {
                eprintln!("korvid: render error: {error}");
                items.push(crate::view::error_element(&error.to_string()));
            }
        }
    }
    if let Err(error) = shared.flush_effects(window_id) {
        eprintln!("korvid: effect error: {error}");
    }
    shared.schedule_effects_if_pending(cx);
    items
}

struct JsListDecoration {
    shared: Shared,
    window_id: u64,
    handler_id: u64,
}

impl gpui::UniformListDecoration for JsListDecoration {
    fn compute(
        &self,
        visible_range: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        scroll_offset: Point<Pixels>,
        item_height: Pixels,
        item_count: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let info = serde_json::json!({
            "visibleStart": visible_range.start,
            "visibleEnd": visible_range.end,
            "bounds": {
                "origin": {
                    "x": f32::from(bounds.origin.x),
                    "y": f32::from(bounds.origin.y),
                },
                "size": {
                    "width": f32::from(bounds.size.width),
                    "height": f32::from(bounds.size.height),
                },
            },
            "scrollOffset": {
                "x": f32::from(scroll_offset.x),
                "y": f32::from(scroll_offset.y),
            },
            "itemHeight": f32::from(item_height),
            "itemCount": item_count,
        })
        .to_string();
        let element = match self.shared.render_decoration(self.window_id, self.handler_id, &info) {
            Ok(json) => decode_list_decoration(&self.shared, self.window_id, &json, window, cx),
            Err(error) => {
                eprintln!("korvid: render error: {error}");
                crate::view::error_element(&error)
            }
        };
        div()
            .relative()
            .w(relative(1.0))
            .h(relative(1.0))
            .child(element)
            .into_any_element()
    }
}

fn decode_list_decoration(
    shared: &Shared,
    window_id: u64,
    json: &str,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if json == "null" {
        return div().into_any_element();
    }
    let node: NodeDesc = match serde_json::from_str(json) {
        Ok(node) => node,
        Err(error) => {
            let message = format!("malformed uniformList decoration description: {error}");
            eprintln!("korvid: render error: {message}");
            return crate::view::error_element(&message);
        }
    };
    match build_node(&node, shared, window_id, window, cx, None) {
        Ok(element) => element,
        Err(error) => {
            eprintln!("korvid: render error: {error}");
            crate::view::error_element(&error.to_string())
        }
    }
}

fn apply_accessibility<E>(mut stateful: Stateful<E>, accessibility: ParsedAccessibility) -> Stateful<E>
where
    E: Element + InteractiveElement + Styled + 'static,
{
    if let Some(role) = accessibility.role {
        stateful = stateful.role(role);
    }
    if let Some(id) = accessibility.accessibility_id {
        stateful = stateful.accessibility_id(id);
    }
    if let Some(label) = accessibility.label {
        stateful = stateful.aria_label(label);
    }
    if let Some(description) = accessibility.description {
        stateful = stateful.aria_description(description);
    }
    if let Some(keyshortcuts) = accessibility.keyshortcuts {
        stateful = stateful.aria_keyshortcuts(keyshortcuts);
    }
    if accessibility.active_descendant {
        stateful = stateful.aria_active_descendant();
    }
    if let Some(selected) = accessibility.selected {
        stateful = stateful.aria_selected(selected);
    }
    if let Some(expanded) = accessibility.expanded {
        stateful = stateful.aria_expanded(expanded);
    }
    if let Some(toggled) = accessibility.toggled {
        stateful = stateful.aria_toggled(toggled);
    }
    if let Some(value) = accessibility.value {
        stateful = stateful.aria_value(value);
    }
    if let Some(placeholder) = accessibility.placeholder {
        stateful = stateful.aria_placeholder(placeholder);
    }
    if let Some(value) = accessibility.numeric_value {
        stateful = stateful.aria_numeric_value(value);
    }
    if let Some(step) = accessibility.numeric_value_step {
        stateful = stateful.aria_numeric_value_step(step);
    }
    if let Some(value) = accessibility.min_numeric_value {
        stateful = stateful.aria_min_numeric_value(value);
    }
    if let Some(value) = accessibility.max_numeric_value {
        stateful = stateful.aria_max_numeric_value(value);
    }
    if let Some(orientation) = accessibility.orientation {
        stateful = stateful.aria_orientation(orientation);
    }
    if let Some(level) = accessibility.level {
        stateful = stateful.aria_level(level);
    }
    if let Some(position) = accessibility.position_in_set {
        stateful = stateful.aria_position_in_set(position);
    }
    if let Some(size) = accessibility.size_of_set {
        stateful = stateful.aria_size_of_set(size);
    }
    if let Some(index) = accessibility.row_index {
        stateful = stateful.aria_row_index(index);
    }
    if let Some(index) = accessibility.column_index {
        stateful = stateful.aria_column_index(index);
    }
    if let Some(count) = accessibility.row_count {
        stateful = stateful.aria_row_count(count);
    }
    if let Some(count) = accessibility.column_count {
        stateful = stateful.aria_column_count(count);
    }
    stateful
}

struct InputProps {
    value: Option<String>,
    default_value: Option<String>,
    placeholder: String,
    disabled: bool,
}

fn parse_input_props(map: &Map<String, Value>, path: &str) -> Result<InputProps, ConvertError> {
    for key in map.keys() {
        if !matches!(key.as_str(), "value" | "defaultValue" | "placeholder" | "disabled") {
            return Err(ConvertError::new(
                path,
                key,
                format!("unsupported input property `{key}`"),
            ));
        }
    }
    let value = match map.get("value") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => return Err(ConvertError::wrong_type(path, "value", "a string", other)),
        None => None,
    };
    let default_value = match map.get("defaultValue") {
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => return Err(ConvertError::wrong_type(path, "defaultValue", "a string", other)),
        None => None,
    };
    if value.is_some() && default_value.is_some() {
        return Err(ConvertError::new(
            path,
            "value",
            "input cannot set both `value` and `defaultValue`",
        ));
    }
    let placeholder = match map.get("placeholder") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => return Err(ConvertError::wrong_type(path, "placeholder", "a string", other)),
        None => String::new(),
    };
    let disabled = match map.get("disabled") {
        Some(Value::Bool(flag)) => *flag,
        Some(other) => return Err(ConvertError::wrong_type(path, "disabled", "a boolean", other)),
        None => false,
    };
    Ok(InputProps {
        value,
        default_value,
        placeholder,
        disabled,
    })
}

fn build_input(
    node: &NodeDesc,
    style: StyleRefinement,
    flags: StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    ensure_leaf(node)?;
    let props = parse_input_props(&node.props, &node.path)?;
    let spec = InputSpec {
        value: props.value,
        default_value: props.default_value,
        placeholder: props.placeholder.clone(),
        disabled: props.disabled,
        input_handler: node.events.get("input").copied(),
        submit_handler: node.events.get("submit").copied(),
    };
    let focus_handle = shared.focus_handle_for(window_id, &node.id, cx);
    let entity = shared.input_entity_for(window_id, &node.id, focus_handle.clone(), spec, window, cx);
    let mut accessibility = parse_node_accessibility(node)?;
    if accessibility.role.is_none() {
        accessibility.role = Some(Role::TextInput);
    }
    if accessibility.value.is_none() {
        accessibility.value = Some(entity.read(cx).text().to_owned());
    }
    if accessibility.placeholder.is_none() && !props.placeholder.is_empty() {
        accessibility.placeholder = Some(props.placeholder);
    }
    let inner = InputElement::new(entity.clone(), focus_handle);
    let mut outer = div();
    outer.style().refine(&style);
    outer = outer.child(inner);
    let stateful = decorate_stateful(outer.id(node.id.clone()), node, &flags, shared, window_id, window, cx)?;
    #[cfg(feature = "kit")]
    let stateful = attach_scrollbars(stateful, node, &flags, shared, window_id);
    let stateful = apply_accessibility(stateful, accessibility);
    let key_entity = entity.clone();
    let stateful = stateful.on_key_down(move |event, window, cx| {
        let handled = key_entity.update(cx, |input, cx| input.handle_key_down(event, window, cx));
        if handled {
            cx.stop_propagation();
        }
    });
    let click_entity = entity;
    let stateful = stateful.on_mouse_down(MouseButton::Left, move |event, window, cx| {
        click_entity.update(cx, |input, _cx| {
            input.place_caret(event.position, window);
        });
    });
    Ok(stateful.into_any_element())
}

pub(crate) fn has_interactivity(node: &NodeDesc, flags: &StyleFlags) -> bool {
    !node.events.is_empty()
        || !node.states.is_empty()
        || node.focusable.is_some()
        || node.group.is_some()
        || node.accessibility.is_some()
        || !node.a11y_actions.is_empty()
        || flags.occlude
        || flags.block_mouse_except_scroll
        || flags.overflow_x_scroll
        || flags.overflow_y_scroll
}

pub(crate) fn decorate_interactive<E>(
    element: E,
    node: &NodeDesc,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError>
where
    E: Element + InteractiveElement + Styled + 'static,
{
    if !has_interactivity(node, flags) {
        return Ok(element.into_any_element());
    }
    let accessibility = parse_node_accessibility(node)?;
    let stateful = element.id(node.id.clone());
    let stateful = decorate_stateful(stateful, node, flags, shared, window_id, window, cx)?;
    Ok(apply_accessibility(stateful, accessibility).into_any_element())
}

/// Like [`decorate_interactive`] for parent elements (divs): overflow scroll
/// containers also track a `ScrollHandle` and overlay a real GPUI scrollbar.
fn decorate_interactive_parent<E>(
    element: E,
    node: &NodeDesc,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError>
where
    E: Element + InteractiveElement + Styled + gpui::ParentElement + 'static,
{
    if !has_interactivity(node, flags) {
        return Ok(element.into_any_element());
    }
    let accessibility = parse_node_accessibility(node)?;
    let stateful = element.id(node.id.clone());
    let stateful = decorate_stateful(stateful, node, flags, shared, window_id, window, cx)?;
    #[cfg(feature = "kit")]
    let stateful = attach_scrollbars(stateful, node, flags, shared, window_id);
    Ok(apply_accessibility(stateful, accessibility).into_any_element())
}

#[cfg(feature = "kit")]
fn attach_scrollbars<E>(
    stateful: Stateful<E>,
    node: &NodeDesc,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
) -> Stateful<E>
where
    E: Element + InteractiveElement + Styled + gpui::ParentElement + 'static,
{
    use gpui::StatefulInteractiveElement as _;
    use gpui_component::scroll::ScrollableElement as _;
    let axis = match (flags.overflow_x_scroll, flags.overflow_y_scroll) {
        (true, true) => gpui_base::ScrollbarAxis::Both,
        (true, false) => gpui_base::ScrollbarAxis::Horizontal,
        (false, true) => gpui_base::ScrollbarAxis::Vertical,
        (false, false) => return stateful,
    };
    let handle = shared.scroll_handle_for(window_id, &node.id);
    stateful.track_scroll(&handle).scrollbar(&handle, axis)
}

fn decorate_stateful<E>(
    mut stateful: Stateful<E>,
    node: &NodeDesc,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<Stateful<E>, ConvertError>
where
    E: Element + InteractiveElement + Styled + 'static,
{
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
    if let Some(group) = &node.group {
        stateful = stateful.group(group.clone());
    }
    if let Some(map) = &node.states.hover {
        let refinement = decode_state_style(map, &node.path, "states.hover")?;
        stateful = stateful.hover(move |mut base| {
            base.refine(&refinement);
            base
        });
    }
    if let Some(map) = &node.states.active {
        let refinement = decode_state_style(map, &node.path, "states.active")?;
        stateful = stateful.active(move |mut base| {
            base.refine(&refinement);
            base
        });
    }
    if let Some(map) = &node.states.focus {
        let refinement = decode_state_style(map, &node.path, "states.focus")?;
        stateful = stateful.focus(move |mut base| {
            base.refine(&refinement);
            base
        });
    }
    if let Some(map) = &node.states.focus_visible {
        let refinement = decode_state_style(map, &node.path, "states.focusVisible")?;
        stateful = stateful.focus_visible(move |mut base| {
            base.refine(&refinement);
            base
        });
    }
    for (group_name, map) in &node.states.group_hover {
        let refinement = decode_state_style(map, &node.path, "states.groupHover")?;
        stateful = stateful.group_hover(group_name.clone(), move |mut base| {
            base.refine(&refinement);
            base
        });
    }
    if let Some(focusable) = &node.focusable {
        let mut handle = shared.focus_handle_for(window_id, &node.id, cx).tab_stop(true);
        if let Some(tab_index) = focusable.tab_index {
            let tab_index = isize::try_from(tab_index).map_err(|_| {
                ConvertError::new(
                    &node.path,
                    "focusable.tabIndex",
                    format!("tabIndex {tab_index} does not fit in a tab index"),
                )
            })?;
            handle = handle.tab_index(tab_index);
        }
        stateful = stateful.track_focus(&handle);
    }
    if let Some(&handler_id) = node.events.get("click") {
        let shared = shared.clone();
        stateful = stateful.on_click(move |event, _window, cx| {
            let payload = click_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("auxClick") {
        let shared = shared.clone();
        stateful = stateful.on_aux_click(move |event, _window, cx| {
            let payload = click_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("mouseDown") {
        let shared = shared.clone();
        stateful = stateful.on_any_mouse_down(move |event, _window, cx| {
            let payload = mouse_button_event_json(event.button, event.position, event.modifiers);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("mouseUp") {
        let shared = shared.clone();
        stateful.interactivity().on_any_mouse_up(move |event, _window, cx| {
            let payload = mouse_button_event_json(event.button, event.position, event.modifiers);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("mouseMove") {
        let shared = shared.clone();
        stateful = stateful.on_mouse_move(move |event, _window, cx| {
            let payload = mouse_move_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("mouseExit") {
        let shared = shared.clone();
        stateful = stateful.on_mouse_exit(move |_event, _window, cx| {
            shared.dispatch(window_id, handler_id, "{}", cx);
        });
    }
    if let Some(&handler_id) = node.events.get("hover") {
        let shared = shared.clone();
        stateful = stateful.on_hover(move |hovered, _window, cx| {
            let payload = if *hovered { "true" } else { "false" };
            shared.dispatch(window_id, handler_id, payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("scroll") {
        let shared = shared.clone();
        stateful = stateful.on_scroll(move |event, _window, cx| {
            let payload = scroll_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("keyDown") {
        let shared = shared.clone();
        stateful = stateful.on_key_down(move |event, _window, cx| {
            let payload = key_down_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if let Some(&handler_id) = node.events.get("keyUp") {
        let shared = shared.clone();
        stateful = stateful.on_key_up(move |event, _window, cx| {
            let payload = key_up_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    if node.events.contains_key("focus") || node.events.contains_key("blur") {
        shared.set_focus_handlers(
            window_id,
            &node.id,
            node.events.get("focus").copied(),
            node.events.get("blur").copied(),
            window,
            cx,
        );
    }
    let mut a11y_actions = Vec::with_capacity(node.a11y_actions.len());
    for (name, &handler_id) in &node.a11y_actions {
        let action = decode_a11y_action(name, &node.path)?;
        a11y_actions.push((action, name.clone(), handler_id));
    }
    for (action, action_name, handler_id) in a11y_actions {
        let shared = shared.clone();
        stateful = stateful.on_a11y_action(action, move |data, _window, cx| {
            let payload = a11y_action_event_json(&action_name, data);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    Ok(stateful)
}

/// Accessibility action names mapped to AccessKit actions. The same list is
/// the `A11yAction` string union in `crates/contract/src/korvid.rs` (generated
/// into `types/korvid.d.ts`).
const A11Y_ACTION_TABLE: &[(&str, A11yAction)] = &[
    ("click", A11yAction::Click),
    ("focus", A11yAction::Focus),
    ("blur", A11yAction::Blur),
    ("collapse", A11yAction::Collapse),
    ("expand", A11yAction::Expand),
    ("customAction", A11yAction::CustomAction),
    ("decrement", A11yAction::Decrement),
    ("increment", A11yAction::Increment),
    ("hideTooltip", A11yAction::HideTooltip),
    ("showTooltip", A11yAction::ShowTooltip),
    ("replaceSelectedText", A11yAction::ReplaceSelectedText),
    ("scrollDown", A11yAction::ScrollDown),
    ("scrollLeft", A11yAction::ScrollLeft),
    ("scrollRight", A11yAction::ScrollRight),
    ("scrollUp", A11yAction::ScrollUp),
    ("scrollIntoView", A11yAction::ScrollIntoView),
    ("scrollToPoint", A11yAction::ScrollToPoint),
    ("setScrollOffset", A11yAction::SetScrollOffset),
    ("setTextSelection", A11yAction::SetTextSelection),
    (
        "setSequentialFocusNavigationStartingPoint",
        A11yAction::SetSequentialFocusNavigationStartingPoint,
    ),
    ("setValue", A11yAction::SetValue),
    ("showContextMenu", A11yAction::ShowContextMenu),
];

fn decode_a11y_action(name: &str, path: &str) -> Result<A11yAction, ConvertError> {
    A11Y_ACTION_TABLE
        .iter()
        .find(|(action_name, _)| *action_name == name)
        .map(|(_, action)| *action)
        .ok_or_else(|| {
            ConvertError::new(
                path,
                "a11yActions",
                format!("unsupported accessibility action `{name}`"),
            )
        })
}

fn a11y_action_event_json(action: &str, data: Option<&ActionData>) -> String {
    let data = match data {
        Some(data) => a11y_action_data_json(data),
        None => Value::Null,
    };
    serde_json::json!({
        "action": action,
        "data": data,
    })
    .to_string()
}

fn a11y_action_data_json(data: &ActionData) -> Value {
    match data {
        ActionData::CustomAction(value) => serde_json::json!({ "customAction": value }),
        ActionData::Value(value) => serde_json::json!({ "value": value.as_ref() }),
        ActionData::NumericValue(value) => serde_json::json!({ "numericValue": value }),
        ActionData::ScrollUnit(unit) => serde_json::json!({
            "scrollUnit": match unit {
                ScrollUnit::Item => "item",
                ScrollUnit::Page => "page",
            }
        }),
        ActionData::ScrollHint(hint) => serde_json::json!({
            "scrollHint": match hint {
                ScrollHint::TopLeft => "topLeft",
                ScrollHint::BottomRight => "bottomRight",
                ScrollHint::TopEdge => "topEdge",
                ScrollHint::BottomEdge => "bottomEdge",
                ScrollHint::LeftEdge => "leftEdge",
                ScrollHint::RightEdge => "rightEdge",
            }
        }),
        ActionData::ScrollToPoint(point) => serde_json::json!({
            "scrollToPoint": { "x": point.x, "y": point.y },
        }),
        ActionData::SetScrollOffset(point) => serde_json::json!({
            "setScrollOffset": { "x": point.x, "y": point.y },
        }),
        ActionData::SetTextSelection(selection) => serde_json::json!({
            "setTextSelection": {
                "anchor": {
                    "node": selection.anchor.node.0,
                    "characterIndex": selection.anchor.character_index,
                },
                "focus": {
                    "node": selection.focus.node.0,
                    "characterIndex": selection.focus.character_index,
                },
            },
        }),
    }
}

fn decode_object_fit(value: &Value, path: &str) -> Result<ObjectFit, ConvertError> {
    match decode_string(value, path, "objectFit")?.as_str() {
        "cover" => Ok(ObjectFit::Cover),
        "contain" => Ok(ObjectFit::Contain),
        "fill" => Ok(ObjectFit::Fill),
        "none" => Ok(ObjectFit::None),
        "scale-down" => Ok(ObjectFit::ScaleDown),
        _ => Err(ConvertError::invalid(path, "objectFit", value)),
    }
}

fn paint_canvas(shared: &Shared, handler_id: u64, element_path: &str, bounds: Bounds<Pixels>, window: &mut Window) {
    let bounds_json = bounds_json_value(bounds).to_string();
    let ops_json = match shared.paint_canvas(handler_id, &bounds_json) {
        Ok(ops) => ops,
        Err(error) => {
            eprintln!("korvid: canvas paint error: {error}");
            return;
        }
    };
    let ops: Vec<Value> = match serde_json::from_str(&ops_json) {
        Ok(ops) => ops,
        Err(error) => {
            eprintln!(
                "korvid: canvas paint error: element `{element_path}` returned malformed paint operations: {error}"
            );
            return;
        }
    };
    for op in &ops {
        if let Err(error) = apply_canvas_op(op, element_path, window) {
            eprintln!("korvid: canvas paint error: {error}");
        }
    }
}

fn apply_canvas_op(op: &Value, element_path: &str, window: &mut Window) -> Result<(), ConvertError> {
    let object = op
        .as_object()
        .ok_or_else(|| ConvertError::new(element_path, "paint", "each paint operation must be an object"))?;
    let kind = object
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| ConvertError::new(element_path, "paint", "paint operation is missing `op`"))?;
    match kind {
        "rect" => {
            let bounds_value = object
                .get("bounds")
                .ok_or_else(|| ConvertError::new(element_path, "paintRect", "missing `bounds`"))?;
            let bounds = decode_bounds(bounds_value, element_path, "paintRect.bounds")?;
            let empty = Map::new();
            let style = match object.get("style") {
                Some(Value::Object(map)) => map,
                Some(other) => {
                    return Err(ConvertError::wrong_type(
                        element_path,
                        "paintRect.style",
                        "a style object",
                        other,
                    ));
                }
                None => &empty,
            };
            let quad = decode_paint_quad(bounds, style, element_path)?;
            window.paint_quad(quad);
        }
        "path" => {
            let path_ops = object
                .get("path")
                .and_then(Value::as_array)
                .ok_or_else(|| ConvertError::new(element_path, "paintPath", "missing `path` operations"))?;
            let path = decode_path(path_ops, element_path)?;
            let color_value = object
                .get("color")
                .ok_or_else(|| ConvertError::new(element_path, "paintPath", "missing `color`"))?;
            let color = decode_color(color_value, element_path, "paintPath.color")?;
            window.paint_path(path, color);
        }
        other => {
            return Err(ConvertError::new(
                element_path,
                "paint",
                format!("unknown paint operation `{other}`"),
            ));
        }
    }
    Ok(())
}

fn decode_bounds(value: &Value, path: &str, property: &str) -> Result<Bounds<Pixels>, ConvertError> {
    let object = value
        .as_object()
        .ok_or_else(|| ConvertError::wrong_type(path, property, "a bounds object", value))?;
    for key in object.keys() {
        if !matches!(key.as_str(), "origin" | "size") {
            return Err(ConvertError::new(
                path,
                property,
                format!("unsupported bounds field `{key}`"),
            ));
        }
    }
    let origin = object
        .get("origin")
        .and_then(Value::as_object)
        .ok_or_else(|| ConvertError::new(path, property, "bounds need an `origin` object"))?;
    let bounds_size = object
        .get("size")
        .and_then(Value::as_object)
        .ok_or_else(|| ConvertError::new(path, property, "bounds need a `size` object"))?;
    let x = bounds_number(origin, "x", path, property)?;
    let y = bounds_number(origin, "y", path, property)?;
    let width = bounds_size_number(bounds_size, "width", path, property)?;
    let height = bounds_size_number(bounds_size, "height", path, property)?;
    Ok(Bounds {
        origin: point(px(x), px(y)),
        size: gpui_size(px(width), px(height)),
    })
}

fn bounds_number(object: &Map<String, Value>, key: &str, path: &str, property: &str) -> Result<f32, ConvertError> {
    let value = object
        .get(key)
        .ok_or_else(|| ConvertError::new(path, property, format!("missing `{key}`")))?;
    decode_number(value, path, property)
}

fn bounds_size_number(object: &Map<String, Value>, key: &str, path: &str, property: &str) -> Result<f32, ConvertError> {
    let value = object
        .get(key)
        .ok_or_else(|| ConvertError::new(path, property, format!("missing `{key}`")))?;
    decode_non_negative(value, path, property)
}

fn decode_paint_quad(
    bounds: Bounds<Pixels>,
    style: &Map<String, Value>,
    path: &str,
) -> Result<PaintQuad, ConvertError> {
    for key in style.keys() {
        if !matches!(
            key.as_str(),
            "background" | "borderColor" | "borderWidths" | "cornerRadii"
        ) {
            return Err(ConvertError::new(
                path,
                "paintRect.style",
                format!("unsupported property `{key}`"),
            ));
        }
    }
    let background: Background = match style.get("background") {
        Some(value) => decode_color(value, path, "paintRect.background")?.into(),
        None => transparent_black().into(),
    };
    let border_color = match style.get("borderColor") {
        Some(value) => decode_color(value, path, "paintRect.borderColor")?,
        None => transparent_black(),
    };
    let border_widths = match style.get("borderWidths") {
        Some(value) => decode_edges(value, path, "paintRect.borderWidths")?,
        None => Edges::default(),
    };
    let corner_radii = match style.get("cornerRadii") {
        Some(value) => decode_corners(value, path, "paintRect.cornerRadii")?,
        None => Corners::default(),
    };
    let mut quad = fill(bounds, background);
    quad.border_color = border_color;
    quad.border_widths = border_widths;
    quad.corner_radii = corner_radii;
    Ok(quad)
}

fn decode_edges(value: &Value, path: &str, property: &str) -> Result<Edges<Pixels>, ConvertError> {
    if let Some(object) = value.as_object() {
        for key in object.keys() {
            if !matches!(key.as_str(), "top" | "right" | "bottom" | "left") {
                return Err(ConvertError::new(path, property, format!("unsupported edge `{key}`")));
            }
        }
        return Ok(Edges {
            top: edge_value(object, "top", path, property)?,
            right: edge_value(object, "right", path, property)?,
            bottom: edge_value(object, "bottom", path, property)?,
            left: edge_value(object, "left", path, property)?,
        });
    }
    let width = decode_non_negative_pixels(value, path, property)?;
    Ok(Edges {
        top: width,
        right: width,
        bottom: width,
        left: width,
    })
}

fn edge_value(object: &Map<String, Value>, key: &str, path: &str, property: &str) -> Result<Pixels, ConvertError> {
    match object.get(key) {
        Some(value) => decode_non_negative_pixels(value, path, property),
        None => Ok(px(0.0)),
    }
}

fn decode_corners(value: &Value, path: &str, property: &str) -> Result<Corners<Pixels>, ConvertError> {
    if let Some(object) = value.as_object() {
        for key in object.keys() {
            if !matches!(key.as_str(), "topLeft" | "topRight" | "bottomRight" | "bottomLeft") {
                return Err(ConvertError::new(path, property, format!("unsupported corner `{key}`")));
            }
        }
        return Ok(Corners {
            top_left: edge_value(object, "topLeft", path, property)?,
            top_right: edge_value(object, "topRight", path, property)?,
            bottom_right: edge_value(object, "bottomRight", path, property)?,
            bottom_left: edge_value(object, "bottomLeft", path, property)?,
        });
    }
    let radius = decode_non_negative_pixels(value, path, property)?;
    Ok(Corners {
        top_left: radius,
        top_right: radius,
        bottom_right: radius,
        bottom_left: radius,
    })
}

fn decode_path(ops: &[Value], path: &str) -> Result<GpuiPath, ConvertError> {
    let mut builder = PathBuilder::fill();
    for op in ops {
        let parts = op
            .as_array()
            .ok_or_else(|| ConvertError::new(path, "paintPath.path", "path operation must be an array"))?;
        let Some(Value::String(tag)) = parts.first() else {
            return Err(ConvertError::new(
                path,
                "paintPath.path",
                "path operation is missing a command",
            ));
        };
        let coordinate = |index: usize| -> Result<Pixels, ConvertError> {
            let value = parts.get(index).ok_or_else(|| {
                ConvertError::new(
                    path,
                    "paintPath.path",
                    format!("path command `{tag}` is missing coordinate {index}"),
                )
            })?;
            Ok(px(decode_number(value, path, "paintPath.path")?))
        };
        match tag.as_str() {
            "M" => builder.move_to(point(coordinate(1)?, coordinate(2)?)),
            "L" => builder.line_to(point(coordinate(1)?, coordinate(2)?)),
            "Q" => {
                let to = point(coordinate(1)?, coordinate(2)?);
                let ctrl = point(coordinate(3)?, coordinate(4)?);
                builder.curve_to(to, ctrl);
            }
            "C" => {
                let to = point(coordinate(1)?, coordinate(2)?);
                let ctrl_a = point(coordinate(3)?, coordinate(4)?);
                let ctrl_b = point(coordinate(5)?, coordinate(6)?);
                builder.cubic_bezier_to(to, ctrl_a, ctrl_b);
            }
            "Z" => builder.close(),
            other => {
                return Err(ConvertError::new(
                    path,
                    "paintPath.path",
                    format!("unknown path command `{other}`"),
                ));
            }
        }
    }
    builder
        .build()
        .map_err(|error| ConvertError::new(path, "paintPath.path", format!("invalid path: {error:?}")))
}

fn bounds_json_value(bounds: Bounds<Pixels>) -> Value {
    serde_json::json!({
        "origin": position_json(bounds.origin),
        "size": {
            "width": f32::from(bounds.size.width),
            "height": f32::from(bounds.size.height),
        },
    })
}

fn decode_state_style(map: &Map<String, Value>, path: &str, property: &str) -> Result<StyleRefinement, ConvertError> {
    let (style, flags) = decode_style(map, path)?;
    if flags.occlude || flags.block_mouse_except_scroll || flags.overflow_x_scroll || flags.overflow_y_scroll {
        return Err(ConvertError::new(
            path,
            property,
            "state styles only accept style properties",
        ));
    }
    Ok(style)
}

#[derive(Debug, Default)]
pub(crate) struct StyleFlags {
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

pub(crate) fn decode_string(value: &Value, path: &str, property: &str) -> Result<String, ConvertError> {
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

pub(crate) fn decode_color(value: &Value, path: &str, property: &str) -> Result<Hsla, ConvertError> {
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

fn position_json(position: Point<Pixels>) -> Value {
    serde_json::json!({
        "x": f32::from(position.x),
        "y": f32::from(position.y),
    })
}

fn mouse_button_event_json(button: MouseButton, position: Point<Pixels>, modifiers: Modifiers) -> String {
    serde_json::json!({
        "button": mouse_button_name(button),
        "position": position_json(position),
        "modifiers": modifiers_json(modifiers),
    })
    .to_string()
}

fn mouse_move_event_json(event: &MouseMoveEvent) -> String {
    serde_json::json!({
        "position": position_json(event.position),
        "pressedButton": event.pressed_button.map(mouse_button_name),
        "modifiers": modifiers_json(event.modifiers),
    })
    .to_string()
}

fn scroll_event_json(event: &ScrollEvent) -> String {
    let (delta_x, delta_y) = match event.delta {
        ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
        ScrollDelta::Lines(delta) => (delta.x, delta.y),
    };
    serde_json::json!({
        "position": position_json(event.position),
        "deltaX": delta_x,
        "deltaY": delta_y,
        "modifiers": modifiers_json(event.modifiers),
    })
    .to_string()
}

fn key_down_event_json(event: &KeyDownEvent) -> String {
    serde_json::json!({
        "key": event.keystroke.key.as_str(),
        "modifiers": modifiers_json(event.keystroke.modifiers),
        "isHeld": event.is_held,
        "character": event.keystroke.key_char,
    })
    .to_string()
}

fn key_up_event_json(event: &KeyUpEvent) -> String {
    serde_json::json!({
        "key": event.keystroke.key.as_str(),
        "modifiers": modifiers_json(event.keystroke.modifiers),
    })
    .to_string()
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
                "position": position_json(up.position),
                "modifiers": modifiers_json(up.modifiers),
                "clickCount": up.click_count,
            })
        }
        ClickEvent::Keyboard(click) => serde_json::json!({
            "button": "left",
            "position": position_json(click.bounds.origin),
            "modifiers": modifiers_json(Modifiers::default()),
            "clickCount": 1,
        }),
        ClickEvent::Touch(click) => serde_json::json!({
            "button": "left",
            "position": position_json(click.position),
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
    fn root_defaults_fill_opaque_windows_and_keep_explicit_colours() {
        let mut opaque = StyleRefinement::default();
        apply_root_defaults(&mut opaque, true);
        assert_eq!(opaque.background, Some(gpui::white().into()));
        assert_eq!(opaque.text.color, Some(gpui::black()));

        let mut transparent = StyleRefinement::default();
        apply_root_defaults(&mut transparent, false);
        assert!(transparent.background.is_none());
        assert_eq!(transparent.text.color, Some(gpui::black()));

        let (mut explicit, _) = ok(style(
            r#"{"bg":{"r":1.0,"g":0.0,"b":0.0,"a":1.0},"textColor":{"r":0.0,"g":0.0,"b":1.0,"a":1.0}}"#,
            "root",
        ));
        apply_root_defaults(&mut explicit, true);
        assert_ne!(explicit.background, Some(gpui::white().into()));
        assert_ne!(explicit.text.color, Some(gpui::black()));
    }

    #[test]
    fn parses_input_props_and_rejects_bad_values() {
        let props: Map<String, Value> =
            match serde_json::from_str(r#"{"value":"hi","placeholder":"name","disabled":true}"#) {
                Ok(props) => props,
                Err(error) => panic!("fixture: {error}"),
            };
        let parsed = match parse_input_props(&props, "el") {
            Ok(parsed) => parsed,
            Err(error) => panic!("valid input props rejected: {error}"),
        };
        assert_eq!(parsed.value.as_deref(), Some("hi"));
        assert_eq!(parsed.default_value, None);
        assert_eq!(parsed.placeholder, "name");
        assert!(parsed.disabled);

        let bad = |json: &str| -> String {
            let props: Map<String, Value> = match serde_json::from_str(json) {
                Ok(props) => props,
                Err(error) => panic!("fixture: {error}"),
            };
            match parse_input_props(&props, "el") {
                Ok(_) => panic!("`{json}` should be rejected"),
                Err(error) => error.to_string(),
            }
        };
        assert!(bad(r#"{"value":"a","defaultValue":"b"}"#).contains("both `value` and `defaultValue`"));
        assert!(bad(r#"{"value":4}"#).contains("expected a string"));
        assert!(bad(r#"{"defaultValue":4}"#).contains("expected a string"));
        assert!(bad(r#"{"placeholder":4}"#).contains("expected a string"));
        assert!(bad(r#"{"disabled":"yes"}"#).contains("expected a boolean"));
        assert!(bad(r#"{"bogus":true}"#).contains("unsupported input property `bogus`"));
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

    fn parse_payload(text: &str) -> Value {
        match serde_json::from_str(text) {
            Ok(payload) => payload,
            Err(error) => panic!("payload is not valid JSON: {error}"),
        }
    }

    #[test]
    fn state_styles_decode_and_reject_flags() {
        let map: Map<String, Value> = match serde_json::from_str(r#"{"opacity": 0.5}"#) {
            Ok(map) => map,
            Err(error) => panic!("test fixture: {error}"),
        };
        let style = ok(decode_state_style(&map, "el", "states.hover"));
        assert_eq!(style.opacity, Some(0.5));

        let map: Map<String, Value> = match serde_json::from_str(r#"{"occlude": true}"#) {
            Ok(map) => map,
            Err(error) => panic!("test fixture: {error}"),
        };
        let error = err(decode_state_style(&map, "el", "states.hover"));
        assert_eq!(error.property, "states.hover");
        assert!(error.message.contains("state styles only accept style properties"));
        let (_, flags) = ok(decode_style(&map, "el"));
        assert!(flags.occlude);
    }

    #[test]
    fn mouse_and_scroll_payloads_match_the_contract() {
        let down = gpui::MouseDownEvent {
            button: MouseButton::Right,
            position: point(px(5.0), px(6.0)),
            modifiers: Modifiers {
                alt: true,
                ..Modifiers::default()
            },
            click_count: 1,
            first_mouse: false,
        };
        let payload = parse_payload(&mouse_button_event_json(down.button, down.position, down.modifiers));
        assert_eq!(payload["button"], "right");
        assert_eq!(payload["position"]["x"], 5.0);
        assert_eq!(payload["position"]["y"], 6.0);
        assert_eq!(payload["modifiers"]["alt"], true);
        assert!(payload.get("clickCount").is_none());

        let moved = MouseMoveEvent {
            position: point(px(7.0), px(8.0)),
            pressed_button: Some(MouseButton::Middle),
            modifiers: Modifiers::default(),
        };
        let payload = parse_payload(&mouse_move_event_json(&moved));
        assert_eq!(payload["position"]["x"], 7.0);
        assert_eq!(payload["pressedButton"], "middle");
        let idle = MouseMoveEvent::default();
        let payload = parse_payload(&mouse_move_event_json(&idle));
        assert!(payload["pressedButton"].is_null());

        let scroll = ScrollEvent {
            position: point(px(10.0), px(20.0)),
            delta: ScrollDelta::Pixels(point(px(1.5), px(-2.5))),
            modifiers: Modifiers {
                shift: true,
                ..Modifiers::default()
            },
            ..ScrollEvent::default()
        };
        let payload = parse_payload(&scroll_event_json(&scroll));
        assert_eq!(payload["position"]["x"], 10.0);
        assert_eq!(payload["position"]["y"], 20.0);
        assert_eq!(payload["deltaX"], 1.5);
        assert_eq!(payload["deltaY"], -2.5);
        assert_eq!(payload["modifiers"]["shift"], true);

        let lines = ScrollEvent {
            delta: ScrollDelta::Lines(point(1.0, -3.0)),
            ..ScrollEvent::default()
        };
        let payload = parse_payload(&scroll_event_json(&lines));
        assert_eq!(payload["deltaX"], 1.0);
        assert_eq!(payload["deltaY"], -3.0);
    }

    #[test]
    fn key_payloads_match_the_contract() {
        let down = KeyDownEvent {
            keystroke: gpui::Keystroke {
                modifiers: Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                key: "enter".to_owned(),
                key_char: Some("\n".to_owned()),
            },
            is_held: true,
            prefer_character_input: false,
        };
        let payload = parse_payload(&key_down_event_json(&down));
        assert_eq!(payload["key"], "enter");
        assert_eq!(payload["isHeld"], true);
        assert_eq!(payload["character"], "\n");
        assert_eq!(payload["modifiers"]["shift"], true);

        let up = KeyUpEvent {
            keystroke: gpui::Keystroke {
                modifiers: Modifiers::default(),
                key: "a".to_owned(),
                key_char: None,
            },
        };
        let payload = parse_payload(&key_up_event_json(&up));
        assert_eq!(payload["key"], "a");
        assert!(payload.get("isHeld").is_none());
        assert!(payload.get("character").is_none());
    }

    fn object(json: &str, path: &str) -> Map<String, Value> {
        match serde_json::from_str(json) {
            Ok(map) => map,
            Err(error) => panic!("bad fixture for {path}: {error}"),
        }
    }

    #[test]
    fn decodes_bounds_edges_and_corners_for_painting() {
        let bounds = ok(decode_bounds(
            &serde_json::json!({
                "origin": {"x": -1.5, "y": 2.0},
                "size": {"width": 30.0, "height": 40.0}
            }),
            "el",
            "paintRect.bounds",
        ));
        assert_eq!(bounds.origin, point(px(-1.5), px(2.0)));
        assert_eq!(bounds.size, gpui_size(px(30.0), px(40.0)));

        let error = err(decode_bounds(
            &serde_json::json!({
                "origin": {"x": 0, "y": 0},
                "size": {"width": -1, "height": 1}
            }),
            "el",
            "paintRect.bounds",
        ));
        assert_eq!(error.property, "paintRect.bounds");
        let error = err(decode_bounds(
            &serde_json::json!({
                "origin": {"x": 0, "y": 0},
                "size": {"width": 1, "height": 1},
                "extra": 1
            }),
            "el",
            "paintRect.bounds",
        ));
        assert!(error.message.contains("unsupported bounds field"), "{}", error.message);
        let error = err(decode_bounds(
            &serde_json::json!({"origin": {"x": 0}, "size": {"width": 1, "height": 1}}),
            "el",
            "paintRect.bounds",
        ));
        assert!(error.message.contains("missing `y`"), "{}", error.message);

        let uniform = ok(decode_edges(&serde_json::json!(2), "el", "paintRect.borderWidths"));
        assert_eq!(
            uniform,
            Edges {
                top: px(2.0),
                right: px(2.0),
                bottom: px(2.0),
                left: px(2.0)
            }
        );
        let partial = ok(decode_edges(
            &serde_json::json!({"top": 1, "left": 2.5}),
            "el",
            "paintRect.borderWidths",
        ));
        assert_eq!(
            partial,
            Edges {
                top: px(1.0),
                right: px(0.0),
                bottom: px(0.0),
                left: px(2.5)
            }
        );
        let error = err(decode_edges(
            &serde_json::json!({"middle": 1}),
            "el",
            "paintRect.borderWidths",
        ));
        assert!(error.message.contains("unsupported edge `middle`"), "{}", error.message);
        let error = err(decode_edges(&serde_json::json!(-2), "el", "paintRect.borderWidths"));
        assert_eq!(error.property, "paintRect.borderWidths");

        let corners = ok(decode_corners(&serde_json::json!(4), "el", "paintRect.cornerRadii"));
        assert_eq!(
            corners,
            Corners {
                top_left: px(4.0),
                top_right: px(4.0),
                bottom_right: px(4.0),
                bottom_left: px(4.0)
            }
        );
        let mixed = ok(decode_corners(
            &serde_json::json!({"topLeft": 1, "bottomRight": 2}),
            "el",
            "paintRect.cornerRadii",
        ));
        assert_eq!(
            mixed,
            Corners {
                top_left: px(1.0),
                top_right: px(0.0),
                bottom_right: px(2.0),
                bottom_left: px(0.0)
            }
        );
        let error = err(decode_corners(
            &serde_json::json!({"top": 1}),
            "el",
            "paintRect.cornerRadii",
        ));
        assert!(error.message.contains("unsupported corner `top`"), "{}", error.message);
    }

    #[test]
    fn builds_paint_quads_from_rect_styles() {
        let bounds = Bounds {
            origin: point(px(1.0), px(2.0)),
            size: gpui_size(px(10.0), px(20.0)),
        };
        let quad = ok(decode_paint_quad(
            bounds,
            &object(
                r#"{
                    "background": {"r": 1.0, "g": 0.0, "b": 0.0, "a": 1.0},
                    "borderColor": {"h": 0.5, "s": 1.0, "l": 0.5, "a": 1.0},
                    "borderWidths": 2,
                    "cornerRadii": {"topLeft": 3}
                }"#,
                "el",
            ),
            "el",
        ));
        assert_eq!(quad.bounds, bounds);
        let red = Hsla::from(Rgba {
            r: 1.0,
            g: 0.0,
            b: 0.0,
            a: 1.0,
        });
        assert_eq!(format!("{:?}", quad.background), format!("{:?}", Background::from(red)));
        assert_eq!(
            quad.border_color,
            Hsla {
                h: 0.5,
                s: 1.0,
                l: 0.5,
                a: 1.0
            }
        );
        assert_eq!(
            quad.border_widths,
            Edges {
                top: px(2.0),
                right: px(2.0),
                bottom: px(2.0),
                left: px(2.0)
            }
        );
        assert_eq!(
            quad.corner_radii,
            Corners {
                top_left: px(3.0),
                top_right: px(0.0),
                bottom_right: px(0.0),
                bottom_left: px(0.0)
            }
        );

        let plain = ok(decode_paint_quad(bounds, &Map::new(), "el"));
        assert_eq!(plain.bounds, bounds);
        assert_eq!(plain.border_color, transparent_black());
        assert_eq!(plain.border_widths, Edges::default());
        assert_eq!(plain.corner_radii, Corners::default());

        let error = err(decode_paint_quad(bounds, &object(r#"{"gradient": 1}"#, "el"), "el"));
        assert!(
            error.message.contains("unsupported property `gradient`"),
            "{}",
            error.message
        );
    }

    #[test]
    fn decodes_canvas_path_commands() {
        let operations = vec![
            serde_json::json!(["M", 0, 0]),
            serde_json::json!(["L", 10, 0]),
            serde_json::json!(["Q", 10, 10, 5, 0]),
            serde_json::json!(["C", 0, 10, 2, 4, 3, 5]),
            serde_json::json!(["Z"]),
        ];
        let built = ok(decode_path(&operations, "el"));
        let mut builder = PathBuilder::fill();
        builder.move_to(point(px(0.0), px(0.0)));
        builder.line_to(point(px(10.0), px(0.0)));
        builder.curve_to(point(px(10.0), px(10.0)), point(px(5.0), px(0.0)));
        builder.cubic_bezier_to(
            point(px(0.0), px(10.0)),
            point(px(2.0), px(4.0)),
            point(px(3.0), px(5.0)),
        );
        builder.close();
        let expected = match builder.build() {
            Ok(path) => path,
            Err(error) => panic!("expected path failed: {error}"),
        };
        assert_eq!(format!("{built:?}"), format!("{expected:?}"));

        let error = err(decode_path(&[serde_json::json!(["X", 0, 0])], "el"));
        assert!(error.message.contains("unknown path command `X`"), "{}", error.message);
        let error = err(decode_path(&[serde_json::json!(["M", 0])], "el"));
        assert!(error.message.contains("missing coordinate 2"), "{}", error.message);
        let error = err(decode_path(&[serde_json::json!(42)], "el"));
        assert!(
            error.message.contains("path operation must be an array"),
            "{}",
            error.message
        );
        let error = err(decode_path(&[serde_json::json!([])], "el"));
        assert!(
            error.message.contains("path operation is missing a command"),
            "{}",
            error.message
        );
        let error = err(decode_path(&[serde_json::json!(["M", "a", 0])], "el"));
        assert_eq!(error.property, "paintPath.path");
    }

    #[test]
    fn decodes_object_fit_names() {
        let name = |fit: ObjectFit| match fit {
            ObjectFit::Cover => "cover",
            ObjectFit::Contain => "contain",
            ObjectFit::Fill => "fill",
            ObjectFit::None => "none",
            ObjectFit::ScaleDown => "scale-down",
        };
        for expected in ["cover", "contain", "fill", "none", "scale-down"] {
            let fit = ok(decode_object_fit(&Value::String(expected.to_owned()), "el"));
            assert_eq!(name(fit), expected);
        }
        let error = err(decode_object_fit(&serde_json::json!("stretch"), "el"));
        assert_eq!(error.property, "objectFit");
        let error = err(decode_object_fit(&serde_json::json!(3), "el"));
        assert_eq!(error.property, "objectFit");
        assert!(error.message.contains("a string"), "{}", error.message);
    }

    #[test]
    fn decodes_the_supported_roles() {
        for (name, role) in ROLE_TABLE {
            let decoded = ok(decode_role(&Value::String((*name).to_owned()), "el"));
            assert_eq!(decoded, *role, "role `{name}`");
        }
        assert!(ROLE_TABLE.iter().all(|(name, _)| *name != "generic"));
        let error = err(decode_role(&serde_json::json!("generic"), "el"));
        assert_eq!(error.property, "accessibility.role");
        assert!(error.message.contains("invalid value"), "{}", error.message);
        let error = err(decode_role(&serde_json::json!(3), "el"));
        assert_eq!(error.property, "accessibility.role");
        assert!(error.message.contains("expected a string"), "{}", error.message);
    }

    #[test]
    fn decodes_the_supported_accessibility_actions() {
        for (name, action) in A11Y_ACTION_TABLE {
            let decoded = ok(decode_a11y_action(name, "el"));
            assert_eq!(decoded, *action, "action `{name}`");
        }
        let error = err(decode_a11y_action("activate", "el"));
        assert_eq!(error.property, "a11yActions");
        assert!(
            error.message.contains("unsupported accessibility action `activate`"),
            "{}",
            error.message
        );
    }

    #[test]
    fn a11y_action_event_payloads_match_the_contract() {
        let payload = parse_payload(&a11y_action_event_json("expand", None));
        assert_eq!(payload["action"], "expand");
        assert!(payload["data"].is_null());

        let cases = [
            (ActionData::CustomAction(7), serde_json::json!({ "customAction": 7 })),
            (ActionData::Value("text".into()), serde_json::json!({ "value": "text" })),
            (
                ActionData::NumericValue(1.5),
                serde_json::json!({ "numericValue": 1.5 }),
            ),
            (
                ActionData::ScrollUnit(ScrollUnit::Item),
                serde_json::json!({ "scrollUnit": "item" }),
            ),
            (
                ActionData::ScrollUnit(ScrollUnit::Page),
                serde_json::json!({ "scrollUnit": "page" }),
            ),
            (
                ActionData::ScrollHint(ScrollHint::TopLeft),
                serde_json::json!({ "scrollHint": "topLeft" }),
            ),
            (
                ActionData::ScrollHint(ScrollHint::BottomRight),
                serde_json::json!({ "scrollHint": "bottomRight" }),
            ),
            (
                ActionData::ScrollHint(ScrollHint::TopEdge),
                serde_json::json!({ "scrollHint": "topEdge" }),
            ),
            (
                ActionData::ScrollHint(ScrollHint::BottomEdge),
                serde_json::json!({ "scrollHint": "bottomEdge" }),
            ),
            (
                ActionData::ScrollHint(ScrollHint::LeftEdge),
                serde_json::json!({ "scrollHint": "leftEdge" }),
            ),
            (
                ActionData::ScrollHint(ScrollHint::RightEdge),
                serde_json::json!({ "scrollHint": "rightEdge" }),
            ),
            (
                ActionData::ScrollToPoint(accesskit::Point { x: 3.0, y: 4.0 }),
                serde_json::json!({ "scrollToPoint": { "x": 3.0, "y": 4.0 } }),
            ),
            (
                ActionData::SetScrollOffset(accesskit::Point { x: 5.0, y: 6.0 }),
                serde_json::json!({ "setScrollOffset": { "x": 5.0, "y": 6.0 } }),
            ),
            (
                ActionData::SetTextSelection(accesskit::TextSelection {
                    anchor: accesskit::TextPosition {
                        node: accesskit::NodeId(1),
                        character_index: 2,
                    },
                    focus: accesskit::TextPosition {
                        node: accesskit::NodeId(3),
                        character_index: 4,
                    },
                }),
                serde_json::json!({
                    "setTextSelection": {
                        "anchor": { "node": 1, "characterIndex": 2 },
                        "focus": { "node": 3, "characterIndex": 4 },
                    },
                }),
            ),
        ];
        for (data, expected) in cases {
            let payload = parse_payload(&a11y_action_event_json("action", Some(&data)));
            assert_eq!(payload["data"], expected);
        }
    }

    #[test]
    fn node_descriptors_accept_a11y_actions() {
        let node: NodeDesc =
            match serde_json::from_str(r#"{"type":"div","path":"w1.0.0","id":"w1.0.0","a11yActions":{"expand":7}}"#) {
                Ok(node) => node,
                Err(error) => panic!("fixture: {error}"),
            };
        assert_eq!(node.a11y_actions.get("expand"), Some(&7));
        let flags = StyleFlags::default();
        assert!(has_interactivity(&node, &flags));
        let plain: NodeDesc = match serde_json::from_str(r#"{"type":"div","path":"w1.0.0","id":"w1.0.0"}"#) {
            Ok(node) => node,
            Err(error) => panic!("fixture: {error}"),
        };
        assert!(!has_interactivity(&plain, &flags));
    }

    #[test]
    fn parses_accessibility_properties_and_rejects_bad_values() {
        let parsed = ok(parse_accessibility(
            &object(
                r#"{
                    "role": "button",
                    "accessibilityId": "save",
                    "label": "Save",
                    "description": "Save the file",
                    "keyshortcuts": "Ctrl+S",
                    "activeDescendant": true,
                    "selected": false,
                    "expanded": true,
                    "toggled": "mixed",
                    "value": "draft",
                    "placeholder": "p",
                    "numericValue": 1.5,
                    "numericValueStep": 0.5,
                    "minNumericValue": 0,
                    "maxNumericValue": 10,
                    "orientation": "horizontal",
                    "level": 2,
                    "positionInSet": 1,
                    "sizeOfSet": 3,
                    "rowIndex": 4,
                    "columnIndex": 5,
                    "rowCount": 6,
                    "columnCount": 7
                }"#,
                "el",
            ),
            "el",
        ));
        assert_eq!(parsed.role, Some(Role::Button));
        assert_eq!(parsed.accessibility_id.as_deref(), Some("save"));
        assert_eq!(parsed.label.as_deref(), Some("Save"));
        assert_eq!(parsed.description.as_deref(), Some("Save the file"));
        assert_eq!(parsed.keyshortcuts.as_deref(), Some("Ctrl+S"));
        assert!(parsed.active_descendant);
        assert_eq!(parsed.selected, Some(false));
        assert_eq!(parsed.expanded, Some(true));
        assert_eq!(parsed.toggled, Some(Toggled::Mixed));
        assert_eq!(parsed.value.as_deref(), Some("draft"));
        assert_eq!(parsed.placeholder.as_deref(), Some("p"));
        assert_eq!(parsed.numeric_value, Some(1.5));
        assert_eq!(parsed.numeric_value_step, Some(0.5));
        assert_eq!(parsed.min_numeric_value, Some(0.0));
        assert_eq!(parsed.max_numeric_value, Some(10.0));
        assert_eq!(parsed.orientation, Some(Orientation::Horizontal));
        assert_eq!(parsed.level, Some(2));
        assert_eq!(parsed.position_in_set, Some(1));
        assert_eq!(parsed.size_of_set, Some(3));
        assert_eq!(parsed.row_index, Some(4));
        assert_eq!(parsed.column_index, Some(5));
        assert_eq!(parsed.row_count, Some(6));
        assert_eq!(parsed.column_count, Some(7));

        assert_eq!(
            ok(parse_accessibility(&object(r#"{"toggled": true}"#, "el"), "el")).toggled,
            Some(Toggled::True)
        );
        assert_eq!(
            ok(parse_accessibility(
                &object(r#"{"orientation": "vertical"}"#, "el"),
                "el"
            ))
            .orientation,
            Some(Orientation::Vertical)
        );

        let bad = |json: &str| -> ConvertError { err(parse_accessibility(&object(json, "el"), "el")) };
        assert!(bad(r#"{"role":"generic"}"#).message.contains("invalid value"));
        assert!(bad(r#"{"orientation":"diagonal"}"#).message.contains("invalid value"));
        assert!(bad(r#"{"toggled":"maybe"}"#).message.contains("a boolean or \"mixed\""));
        assert!(bad(r#"{"selected":"yes"}"#).message.contains("a boolean"));
        assert!(bad(r#"{"activeDescendant":1}"#).message.contains("a boolean"));
        assert!(bad(r#"{"label":4}"#).message.contains("a string"));
        assert!(bad(r#"{"level":-1}"#).message.contains("a non-negative integer"));
        assert!(bad(r#"{"level":1.5}"#).message.contains("a non-negative integer"));
        assert!(bad(r#"{"numericValue":"big"}"#).message.contains("a finite number"));
        let error = bad(r#"{"role":"bogus","label":"x"}"#);
        assert_eq!(error.property, "accessibility.role");
        assert!(error.message.contains("bogus"));
        assert!(
            bad(r#"{"bogus":true}"#)
                .message
                .contains("unsupported accessibility property `bogus`")
        );
    }

    #[test]
    fn parses_uniform_list_props_and_rejects_bad_values() {
        let parsed = ok(parse_uniform_list_props(
            &object(r#"{"count":1000,"renderItem":7}"#, "el"),
            "el",
        ));
        assert_eq!(parsed.count, 1000);
        assert_eq!(parsed.render_item, 7);

        let bad = |json: &str| -> ConvertError { err(parse_uniform_list_props(&object(json, "el"), "el")) };
        assert!(bad(r#"{"renderItem":7}"#).message.contains("requires a count"));
        assert!(bad(r#"{"count":3}"#).message.contains("requires a renderItem function"));
        assert!(
            bad(r#"{"count":-1,"renderItem":7}"#)
                .message
                .contains("non-negative integer")
        );
        assert!(
            bad(r#"{"count":1.5,"renderItem":7}"#)
                .message
                .contains("non-negative integer")
        );
        assert!(
            bad(r#"{"count":"3","renderItem":7}"#)
                .message
                .contains("non-negative integer")
        );
        assert!(bad(r#"{"count":3,"renderItem":"x"}"#).message.contains("handler id"));
        assert!(
            bad(r#"{"count":3,"renderItem":7,"height":10}"#)
                .message
                .contains("unsupported uniformList property `height`")
        );
    }

    #[test]
    fn sniffs_inline_image_formats_from_headers() {
        assert_eq!(sniff_image_format(b"\x89PNG\r\n\x1a\nrest"), Some(ImageFormat::Png));
        assert_eq!(sniff_image_format(&[0xFF, 0xD8, 0xFF, 0xE0]), Some(ImageFormat::Jpeg));
        assert_eq!(sniff_image_format(b"GIF89a-rest"), Some(ImageFormat::Gif));
        assert_eq!(sniff_image_format(b"RIFF1234WEBP-rest"), Some(ImageFormat::Webp));
        assert_eq!(sniff_image_format(b"BMrest"), Some(ImageFormat::Bmp));
        assert_eq!(
            sniff_image_format(br##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"##),
            Some(ImageFormat::Svg)
        );
        assert_eq!(sniff_image_format(b"plain text"), None);
    }

    #[test]
    fn dom_view_descriptors_require_the_dom_module_and_take_no_style_or_events() {
        let parse = |json: &str| -> NodeDesc {
            match serde_json::from_str(json) {
                Ok(node) => node,
                Err(error) => panic!("bad descriptor: {error}"),
            }
        };
        let bare = parse(r#"{"type":"dom","path":"root","id":"root"}"#);
        assert!(check_dom_requirements(&bare, true).is_ok());

        let missing = match check_dom_requirements(&bare, false) {
            Ok(()) => panic!("domView() without korvid/dom must fail"),
            Err(error) => error,
        };
        assert_eq!(missing.path, "root");
        assert_eq!(missing.property, "type");
        assert_eq!(missing.message, "`domView()` requires importing \"korvid/dom\"");

        let styled = parse(r#"{"type":"dom","path":"root","id":"root","style":{"opacity":0.5}}"#);
        let error = match check_dom_requirements(&styled, true) {
            Ok(()) => panic!("a styled domView() must fail"),
            Err(error) => error,
        };
        assert_eq!(error.property, "style");
        assert!(error.message.contains("takes no style or events"), "{}", error.message);

        let with_events = parse(r#"{"type":"dom","path":"root","id":"root","events":{"click":1}}"#);
        let error = match check_dom_requirements(&with_events, true) {
            Ok(()) => panic!("a domView() with events must fail"),
            Err(error) => error,
        };
        assert_eq!(error.property, "events");
        assert!(error.message.contains("takes no style or events"), "{}", error.message);

        let with_child = parse(r#"{"type":"dom","path":"root","id":"root","children":["x"]}"#);
        let error = match check_dom_requirements(&with_child, true) {
            Ok(()) => panic!("a domView() with children must fail"),
            Err(error) => error,
        };
        assert_eq!(error.property, "children");

        let with_props = parse(r#"{"type":"dom","path":"root","id":"root","props":{"x":1}}"#);
        let error = match check_dom_requirements(&with_props, true) {
            Ok(()) => panic!("a domView() with props must fail"),
            Err(error) => error,
        };
        assert_eq!(error.property, "props");
    }
}
