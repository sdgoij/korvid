//! The declarative `kit` element kind: a component registry over the
//! `gpui-component` widgets, dispatched on `props.component` (ADR 029).
//!
//! Stateless widgets (Button, Label, Icon) convert directly. Controlled
//! widgets (Checkbox, Switch) report the requested value through the
//! `change` event; the JS side owns the checked value and re-renders with
//! the new `checked` prop. Stateful text fields (Input, Textarea) live in
//! `kit::fields` and dispatch `input`/`submit` with the native `InputEvent`
//! payload.

use gpui::prelude::*;
use gpui::{Anchor, AnyElement, App, Context, SharedString, Styled, Window, px, rems};
use gpui_component::WindowExt as _;
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::combobox::Combobox;
use gpui_component::grid_layout::{GridItem, grid_layout};
use gpui_component::input::{Editor, Input, Textarea};
use gpui_component::label::Label;
use gpui_component::notification::{Notification, NotificationType};
use gpui_component::popover::{Popover, PopoverState};
use gpui_component::resizable::{h_resizable, resizable_panel, v_resizable};
use gpui_component::select::Select;
use gpui_component::switch::Switch;
use gpui_component::text::TextView;
use gpui_component::{Disableable, Icon, Sizable, Size};
use serde_json::Value;

use crate::convert::{self, ConvertError, NodeDesc, StyleFlags};
use crate::host::Shared;
use crate::kit::fields::{KitFieldHandle, KitFieldKind, KitFieldSpec};
use crate::kit::grid::{KitGridArea, KitGridSpec};
use crate::kit::select::{KitOption, KitSelectHandle, KitSelectKind, KitSelectSpec};

/// Build the element for a `kit` node. `style` is applied to the widget
/// itself; interaction (focus, generic events, states, accessibility) is
/// attached to a wrapper when the node needs it.
pub(crate) fn build(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    let component = match node.props.get("component") {
        Some(Value::String(name)) => name.as_str(),
        Some(other) => {
            return Err(ConvertError::wrong_type(
                &node.path,
                "component",
                "a component name string",
                other,
            ));
        }
        None => {
            return Err(ConvertError::new(
                &node.path,
                "component",
                "kit elements require `component`",
            ));
        }
    };
    for event in node.events.keys() {
        let allowed = match event.as_str() {
            "change" => matches!(component, "Checkbox" | "Switch" | "Select" | "Combobox" | "Popover"),
            "input" => matches!(component, "Input" | "Textarea" | "CodeEditor"),
            "submit" => matches!(component, "Input" | "Textarea"),
            "confirm" | "cancel" => component == "Dialog",
            "close" => matches!(component, "Dialog" | "Notification"),
            "resize" => component == "Resizable",
            "select" | "toggle" => component == "Tree",
            "layout" => component == "Dock",
            _ => true,
        };
        if !allowed {
            return Err(ConvertError::new(
                &node.path,
                "events",
                format!("kit component `{component}` does not support `{event}` events"),
            ));
        }
    }
    if !matches!(component, "Popover" | "Resizable" | "Grid" | "Dock") && !node.children.is_empty() {
        return Err(ConvertError::new(
            &node.path,
            "children",
            format!("kit component `{component}` cannot have children"),
        ));
    }
    match component {
        "Button" => build_button(node, style, flags, shared, window_id, window, cx),
        "Label" => build_label(node, style, flags, shared, window_id, window, cx),
        "Icon" => build_icon(node, style, flags, shared, window_id, window, cx),
        "Checkbox" => build_checkbox(node, style, flags, shared, window_id, window, cx),
        "Switch" => build_switch(node, style, flags, shared, window_id, window, cx),
        "Input" => build_input(node, style, flags, shared, window_id, window, cx),
        "Textarea" => build_textarea(node, style, flags, shared, window_id, window, cx),
        "Select" => build_select(node, style, flags, shared, window_id, window, cx),
        "Combobox" => build_combobox(node, style, flags, shared, window_id, window, cx),
        "Tooltip" => build_tooltip(node, style, flags, shared, window_id, window, cx),
        "Popover" => build_popover(node, style, flags, shared, window_id, window, cx),
        "Dialog" => build_dialog(node, style, flags, shared, window_id, window, cx),
        "Notification" => build_notification(node, style, flags, shared, window_id, window, cx),
        "Markdown" => build_markdown(node, style, flags, shared, window_id, window, cx),
        "Resizable" => build_resizable(node, style, flags, shared, window_id, window, cx),
        "Grid" => build_grid(node, style, flags, shared, window_id, window, cx),
        "Chart" => crate::kit::chart::build_chart(node, style, flags, shared, window_id, window, cx),
        "Table" => crate::kit::table::build_table(node, style, flags, shared, window_id, window, cx),
        "Tree" => crate::kit::tree::build_tree(node, style, flags, shared, window_id, window, cx),
        "CodeEditor" => build_code_editor(node, style, flags, shared, window_id, window, cx),
        "Dock" => crate::kit::dock::build_dock(node, style, flags, shared, window_id, window, cx),
        other => Err(ConvertError::new(
            &node.path,
            "component",
            format!("unknown kit component `{other}`"),
        )),
    }
}

pub(crate) fn check_props(node: &NodeDesc, component: &str, allowed: &[&str]) -> Result<(), ConvertError> {
    for key in node.props.keys() {
        if key == "component" || allowed.contains(&key.as_str()) {
            continue;
        }
        return Err(ConvertError::new(
            &node.path,
            key,
            format!("unsupported property `{key}` for kit component `{component}`"),
        ));
    }
    Ok(())
}

pub(crate) fn string_prop(node: &NodeDesc, key: &str) -> Result<Option<String>, ConvertError> {
    match node.props.get(key) {
        Some(value) => Ok(Some(convert::decode_string(value, &node.path, key)?)),
        None => Ok(None),
    }
}

pub(crate) fn bool_prop(node: &NodeDesc, key: &str) -> Result<Option<bool>, ConvertError> {
    match node.props.get(key) {
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(other) => Err(ConvertError::wrong_type(&node.path, key, "a boolean", other)),
        None => Ok(None),
    }
}

pub(crate) fn nullable_string_prop(node: &NodeDesc, key: &str) -> Result<Option<String>, ConvertError> {
    match node.props.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(_) => string_prop(node, key),
    }
}

pub(crate) fn size_prop(node: &NodeDesc) -> Result<Option<Size>, ConvertError> {
    let Some(value) = node.props.get("size") else {
        return Ok(None);
    };
    let name = convert::decode_string(value, &node.path, "size")?;
    let size = match name.as_str() {
        "xs" | "xsmall" => Size::XSmall,
        "sm" | "small" => Size::Small,
        "md" | "medium" => Size::Medium,
        "lg" | "large" => Size::Large,
        other => {
            return Err(ConvertError::new(
                &node.path,
                "size",
                format!("unknown size `{other}`; expected xs, sm, md or lg"),
            ));
        }
    };
    Ok(Some(size))
}

fn require_asset(shared: &Shared, path: &str, property: &str, asset: &str) -> Result<(), ConvertError> {
    if shared.assets().has(asset) {
        Ok(())
    } else {
        Err(ConvertError::new(
            path,
            property,
            format!("asset `{asset}` is not in the snapshot"),
        ))
    }
}

/// Wrap a widget in an interactive container when the node carries style
/// interaction that the widget itself cannot express (focus tracking, generic
/// pointer/key events, state styles, accessibility, group membership).
/// Returns the widget unchanged when there is nothing to attach.
#[allow(clippy::too_many_arguments)]
pub(crate) fn wrap_with_interactivity(
    element: AnyElement,
    node: &NodeDesc,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    if !convert::has_interactivity(node, flags) {
        return Ok(element);
    }
    let wrapper = gpui::div().child(element);
    convert::decorate_interactive(wrapper, node, flags, shared, window_id, window, cx)
}

fn button_widget(node: &NodeDesc, shared: &Shared, id: String) -> Result<Button, ConvertError> {
    let mut button = Button::new(id);
    if let Some(label) = string_prop(node, "label")? {
        button = button.label(SharedString::from(label));
    }
    if let Some(icon) = string_prop(node, "icon")? {
        require_asset(shared, &node.path, "icon", &icon)?;
        button = button.icon(Icon::default().path(icon));
    }
    if let Some(variant) = string_prop(node, "variant")? {
        button = match variant.as_str() {
            "default" => button,
            "primary" => button.primary(),
            "secondary" => button.secondary(),
            "danger" => button.danger(),
            "warning" => button.warning(),
            "success" => button.success(),
            "info" => button.info(),
            "ghost" => button.ghost(),
            "link" => button.link(),
            "text" => button.text(),
            other => {
                return Err(ConvertError::new(
                    &node.path,
                    "variant",
                    format!("unknown button variant `{other}`"),
                ));
            }
        };
    }
    if bool_prop(node, "outline")?.unwrap_or(false) {
        button = button.outline();
    }
    if let Some(disabled) = bool_prop(node, "disabled")? {
        button = button.disabled(disabled);
    }
    if let Some(loading) = bool_prop(node, "loading")? {
        button = button.loading(loading);
    }
    if bool_prop(node, "compact")?.unwrap_or(false) {
        button = button.compact();
    }
    if let Some(size) = size_prop(node)? {
        button = button.with_size(size);
    }
    Ok(button)
}

fn require_trigger(node: &NodeDesc, component: &str) -> Result<(), ConvertError> {
    if node.props.contains_key("label") || node.props.contains_key("icon") {
        Ok(())
    } else {
        Err(ConvertError::new(
            &node.path,
            "label",
            format!("{component} requires `label` or `icon` for its trigger"),
        ))
    }
}

fn anchor_prop(node: &NodeDesc, key: &str) -> Result<Option<Anchor>, ConvertError> {
    let Some(value) = node.props.get(key) else {
        return Ok(None);
    };
    let name = convert::decode_string(value, &node.path, key)?;
    let anchor = match name.as_str() {
        "topLeft" => Anchor::TopLeft,
        "topCenter" => Anchor::TopCenter,
        "topRight" => Anchor::TopRight,
        "bottomLeft" => Anchor::BottomLeft,
        "bottomCenter" => Anchor::BottomCenter,
        "bottomRight" => Anchor::BottomRight,
        "leftCenter" => Anchor::LeftCenter,
        "rightCenter" => Anchor::RightCenter,
        other => {
            return Err(ConvertError::new(
                &node.path,
                key,
                format!(
                    "unknown anchor `{other}`; expected topLeft, topCenter, topRight, bottomLeft, bottomCenter, bottomRight, leftCenter or rightCenter"
                ),
            ));
        }
    };
    Ok(Some(anchor))
}

#[allow(clippy::too_many_arguments)]
fn build_button(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Button",
        &[
            "label", "icon", "variant", "outline", "disabled", "loading", "compact", "size",
        ],
    )?;
    let mut button = button_widget(node, shared, node.id.clone())?;
    if let Some(&handler_id) = node.events.get("click") {
        let shared = shared.clone();
        button = button.on_click(move |event, _window, cx| {
            let payload = convert::click_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    button.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("click");
    wrap_with_interactivity(
        button.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_label(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Label", &["text", "secondary", "masked", "selectable"])?;
    let Some(text) = string_prop(node, "text")? else {
        return Err(ConvertError::new(&node.path, "text", "Label requires `text`"));
    };
    let mut label = Label::new(SharedString::from(text)).id(node.id.clone());
    if let Some(secondary) = string_prop(node, "secondary")? {
        label = label.secondary(SharedString::from(secondary));
    }
    if let Some(masked) = bool_prop(node, "masked")? {
        label = label.masked(masked);
    }
    if let Some(selectable) = bool_prop(node, "selectable")? {
        label = label.selectable(selectable);
    }
    label.style().refine(&style);
    wrap_with_interactivity(label.into_any_element(), node, flags, shared, window_id, window, cx)
}

#[allow(clippy::too_many_arguments)]
fn build_icon(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Icon", &["path", "data", "size", "color"])?;
    let path = string_prop(node, "path")?;
    let data = string_prop(node, "data")?;
    let mut icon = Icon::default();
    match (path, data) {
        (Some(_), Some(_)) => {
            return Err(ConvertError::new(
                &node.path,
                "path",
                "Icon accepts either `path` or `data`, not both",
            ));
        }
        (None, None) => {
            return Err(ConvertError::new(&node.path, "path", "Icon requires `path` or `data`"));
        }
        (Some(path), None) => {
            require_asset(shared, &node.path, "path", &path)?;
            icon = icon.path(path);
        }
        (None, Some(encoded)) => {
            let bytes = crate::base64::decode(&encoded)
                .map_err(|error| ConvertError::new(&node.path, "data", format!("invalid base64 SVG data: {error}")))?;
            icon = icon.data(&bytes);
        }
    }
    if let Some(size) = size_prop(node)? {
        icon = icon.with_size(size);
    }
    if let Some(color) = node.props.get("color") {
        let color = convert::decode_color(color, &node.path, "color")?;
        icon = icon.text_color(color);
    }
    icon.style().refine(&style);
    wrap_with_interactivity(icon.into_any_element(), node, flags, shared, window_id, window, cx)
}

fn build_checkbox(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Checkbox",
        &["label", "checked", "indeterminate", "disabled", "size"],
    )?;
    let mut checkbox = Checkbox::new(node.id.clone());
    if let Some(label) = string_prop(node, "label")? {
        checkbox = checkbox.label(label);
    }
    if let Some(checked) = bool_prop(node, "checked")? {
        checkbox = checkbox.checked(checked);
    }
    if let Some(indeterminate) = bool_prop(node, "indeterminate")? {
        checkbox = checkbox.indeterminate(indeterminate);
    }
    if let Some(disabled) = bool_prop(node, "disabled")? {
        checkbox = checkbox.disabled(disabled);
    }
    if let Some(size) = size_prop(node)? {
        checkbox = checkbox.with_size(size);
    }
    if let Some(&handler_id) = node.events.get("change") {
        let shared = shared.clone();
        checkbox = checkbox.on_change(move |checked, _window, cx| {
            let payload = change_event_json(*checked);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    checkbox.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("change");
    wrap_with_interactivity(
        checkbox.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

fn build_switch(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Switch", &["label", "checked", "disabled", "size"])?;
    let mut switch = Switch::new(node.id.clone());
    if let Some(label) = string_prop(node, "label")? {
        switch = switch.label(label);
    }
    if let Some(checked) = bool_prop(node, "checked")? {
        switch = switch.checked(checked);
    }
    if let Some(disabled) = bool_prop(node, "disabled")? {
        switch = switch.disabled(disabled);
    }
    if let Some(size) = size_prop(node)? {
        switch = switch.with_size(size);
    }
    if let Some(&handler_id) = node.events.get("change") {
        let shared = shared.clone();
        switch = switch.on_change(move |checked, _window, cx| {
            let payload = change_event_json(*checked);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    switch.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("change");
    wrap_with_interactivity(
        switch.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

fn change_event_json(checked: bool) -> String {
    format!("{{\"checked\":{checked}}}")
}

fn parse_options(node: &NodeDesc) -> Result<Vec<KitOption>, ConvertError> {
    let Some(value) = node.props.get("options") else {
        return Err(ConvertError::new(
            &node.path,
            "options",
            "Select and Combobox require `options`",
        ));
    };
    let Some(array) = value.as_array() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "options",
            "an array of options",
            value,
        ));
    };
    let mut options: Vec<KitOption> = Vec::with_capacity(array.len());
    for (index, entry) in array.iter().enumerate() {
        let Some(object) = entry.as_object() else {
            return Err(ConvertError::new(
                &node.path,
                "options",
                format!("option {index} must be an object"),
            ));
        };
        for key in object.keys() {
            if !matches!(key.as_str(), "value" | "label" | "disabled") {
                return Err(ConvertError::new(
                    &node.path,
                    "options",
                    format!("unsupported option property `{key}` at index {index}"),
                ));
            }
        }
        let value = match object.get("value") {
            Some(Value::String(value)) => value.clone(),
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "options",
                    "a string `value`",
                    other,
                ));
            }
            None => {
                return Err(ConvertError::new(
                    &node.path,
                    "options",
                    format!("option {index} requires `value`"),
                ));
            }
        };
        if options.iter().any(|existing| existing.value == value) {
            return Err(ConvertError::new(
                &node.path,
                "options",
                format!("duplicate option value `{value}`"),
            ));
        }
        let label = match object.get("label") {
            None | Some(Value::Null) => value.clone(),
            Some(Value::String(label)) => label.clone(),
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "options",
                    "a string `label`",
                    other,
                ));
            }
        };
        let disabled = match object.get("disabled") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "options",
                    "a boolean `disabled`",
                    other,
                ));
            }
        };
        options.push(KitOption { value, label, disabled });
    }
    Ok(options)
}

#[allow(clippy::too_many_arguments)]
fn build_select(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Select",
        &[
            "options",
            "value",
            "placeholder",
            "disabled",
            "searchable",
            "cleanable",
            "size",
        ],
    )?;
    let options = parse_options(node)?;
    let spec = KitSelectSpec {
        kind: KitSelectKind::Select,
        options,
        value: nullable_string_prop(node, "value")?,
        searchable: bool_prop(node, "searchable")?.unwrap_or(false),
        change_handler: node.events.get("change").copied(),
    };
    let placeholder = string_prop(node, "placeholder")?.unwrap_or_default();
    let disabled = bool_prop(node, "disabled")?.unwrap_or(false);
    let cleanable = bool_prop(node, "cleanable")?.unwrap_or(false);
    let handle = shared.kit_select_for(window_id, &node.id, spec, window, cx);
    let state = match handle {
        KitSelectHandle::Select(state) => state,
        KitSelectHandle::Combobox(_) => {
            return Err(ConvertError::new(&node.path, "component", "kit select kind mismatch"));
        }
    };
    let mut select = Select::new(&state)
        .placeholder(placeholder)
        .disabled(disabled)
        .cleanable(cleanable);
    if let Some(size) = size_prop(node)? {
        select = select.with_size(size);
    }
    select.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("change");
    wrap_with_interactivity(
        select.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_combobox(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Combobox",
        &[
            "options",
            "value",
            "placeholder",
            "disabled",
            "searchable",
            "cleanable",
            "size",
        ],
    )?;
    let options = parse_options(node)?;
    let spec = KitSelectSpec {
        kind: KitSelectKind::Combobox,
        options,
        value: nullable_string_prop(node, "value")?,
        searchable: bool_prop(node, "searchable")?.unwrap_or(false),
        change_handler: node.events.get("change").copied(),
    };
    let placeholder = string_prop(node, "placeholder")?.unwrap_or_default();
    let disabled = bool_prop(node, "disabled")?.unwrap_or(false);
    let cleanable = bool_prop(node, "cleanable")?.unwrap_or(false);
    let handle = shared.kit_select_for(window_id, &node.id, spec, window, cx);
    let state = match handle {
        KitSelectHandle::Combobox(state) => state,
        KitSelectHandle::Select(_) => {
            return Err(ConvertError::new(&node.path, "component", "kit select kind mismatch"));
        }
    };
    let mut combobox = Combobox::new(&state)
        .placeholder(placeholder)
        .disabled(disabled)
        .cleanable(cleanable);
    if let Some(size) = size_prop(node)? {
        combobox = combobox.with_size(size);
    }
    combobox.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("change");
    wrap_with_interactivity(
        combobox.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_code_editor(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "CodeEditor",
        &[
            "value",
            "defaultValue",
            "placeholder",
            "language",
            "readonly",
            "disabled",
            "lineNumbers",
            "size",
        ],
    )?;
    let value = nullable_string_prop(node, "value")?;
    let default_value = nullable_string_prop(node, "defaultValue")?;
    if value.is_some() && default_value.is_some() {
        return Err(ConvertError::new(
            &node.path,
            "value",
            "CodeEditor cannot set both `value` and `defaultValue`",
        ));
    }
    let disabled = bool_prop(node, "disabled")?.unwrap_or(false);
    let readonly = bool_prop(node, "readonly")?.unwrap_or(false);
    let spec = KitFieldSpec {
        kind: KitFieldKind::Editor,
        value,
        default_value,
        placeholder: string_prop(node, "placeholder")?.unwrap_or_default(),
        masked: false,
        language: string_prop(node, "language")?,
        line_numbers: bool_prop(node, "lineNumbers")?,
        input_handler: node.events.get("input").copied(),
        submit_handler: None,
    };
    let handle = shared.kit_field_for(window_id, &node.id, spec, window, cx);
    let state = match handle {
        KitFieldHandle::Editor(state) => state,
        KitFieldHandle::Input(_) | KitFieldHandle::Textarea(_) => {
            return Err(ConvertError::new(&node.path, "component", "kit field kind mismatch"));
        }
    };
    let mut editor = Editor::new(&state).disabled(disabled).readonly(readonly);
    if let Some(size) = size_prop(node)? {
        editor = editor.with_size(size);
    }
    editor.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("input");
    wrap_with_interactivity(
        editor.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

fn build_input(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Input",
        &[
            "value",
            "defaultValue",
            "placeholder",
            "disabled",
            "masked",
            "readonly",
            "cleanable",
            "size",
        ],
    )?;
    let value = nullable_string_prop(node, "value")?;
    let default_value = nullable_string_prop(node, "defaultValue")?;
    if value.is_some() && default_value.is_some() {
        return Err(ConvertError::new(
            &node.path,
            "value",
            "Input cannot set both `value` and `defaultValue`",
        ));
    }
    let disabled = bool_prop(node, "disabled")?.unwrap_or(false);
    let masked = bool_prop(node, "masked")?.unwrap_or(false);
    let readonly = bool_prop(node, "readonly")?.unwrap_or(false);
    let cleanable = bool_prop(node, "cleanable")?.unwrap_or(false);
    let spec = KitFieldSpec {
        kind: KitFieldKind::Input,
        value,
        default_value,
        placeholder: string_prop(node, "placeholder")?.unwrap_or_default(),
        masked,
        language: None,
        line_numbers: None,
        input_handler: node.events.get("input").copied(),
        submit_handler: node.events.get("submit").copied(),
    };
    let handle = shared.kit_field_for(window_id, &node.id, spec, window, cx);
    let state = match handle {
        KitFieldHandle::Input(state) => state,
        KitFieldHandle::Textarea(_) | KitFieldHandle::Editor(_) => {
            return Err(ConvertError::new(&node.path, "component", "kit field kind mismatch"));
        }
    };
    let mut input = Input::new(&state)
        .disabled(disabled)
        .readonly(readonly)
        .cleanable(cleanable);
    if let Some(size) = size_prop(node)? {
        input = input.with_size(size);
    }
    input.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("input");
    decoration.events.remove("submit");
    wrap_with_interactivity(
        input.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_textarea(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Textarea",
        &["value", "defaultValue", "placeholder", "disabled", "readonly", "size"],
    )?;
    let value = nullable_string_prop(node, "value")?;
    let default_value = nullable_string_prop(node, "defaultValue")?;
    if value.is_some() && default_value.is_some() {
        return Err(ConvertError::new(
            &node.path,
            "value",
            "Textarea cannot set both `value` and `defaultValue`",
        ));
    }
    let disabled = bool_prop(node, "disabled")?.unwrap_or(false);
    let readonly = bool_prop(node, "readonly")?.unwrap_or(false);
    let spec = KitFieldSpec {
        kind: KitFieldKind::Textarea,
        value,
        default_value,
        placeholder: string_prop(node, "placeholder")?.unwrap_or_default(),
        masked: false,
        language: None,
        line_numbers: None,
        input_handler: node.events.get("input").copied(),
        submit_handler: node.events.get("submit").copied(),
    };
    let handle = shared.kit_field_for(window_id, &node.id, spec, window, cx);
    let state = match handle {
        KitFieldHandle::Textarea(state) => state,
        KitFieldHandle::Input(_) | KitFieldHandle::Editor(_) => {
            return Err(ConvertError::new(&node.path, "component", "kit field kind mismatch"));
        }
    };
    let mut textarea = Textarea::new(&state).disabled(disabled).readonly(readonly);
    if let Some(size) = size_prop(node)? {
        textarea = textarea.with_size(size);
    }
    textarea.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("input");
    decoration.events.remove("submit");
    wrap_with_interactivity(
        textarea.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

fn notification_kind(node: &NodeDesc) -> Result<Option<NotificationType>, ConvertError> {
    let Some(value) = node.props.get("kind") else {
        return Ok(None);
    };
    let name = convert::decode_string(value, &node.path, "kind")?;
    let kind = match name.as_str() {
        "info" => NotificationType::Info,
        "success" => NotificationType::Success,
        "warning" => NotificationType::Warning,
        "error" => NotificationType::Error,
        other => {
            return Err(ConvertError::new(
                &node.path,
                "kind",
                format!("unknown notification kind `{other}`; expected info, success, warning or error"),
            ));
        }
    };
    Ok(Some(kind))
}

#[allow(clippy::too_many_arguments)]
fn build_tooltip(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Tooltip",
        &[
            "text", "label", "icon", "variant", "outline", "disabled", "loading", "compact", "size",
        ],
    )?;
    require_trigger(node, "Tooltip")?;
    let Some(text) = string_prop(node, "text")? else {
        return Err(ConvertError::new(&node.path, "text", "Tooltip requires `text`"));
    };
    let mut button = button_widget(node, shared, format!("{}::trigger", node.id))?;
    button = button.tooltip(SharedString::from(text));
    if let Some(&handler_id) = node.events.get("click") {
        let shared = shared.clone();
        button = button.on_click(move |event, _window, cx| {
            let payload = convert::click_event_json(event);
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    button.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("click");
    wrap_with_interactivity(
        button.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_popover(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Popover",
        &[
            "label", "icon", "variant", "outline", "disabled", "loading", "compact", "size", "text", "anchor", "arrow",
        ],
    )?;
    require_trigger(node, "Popover")?;
    let trigger = button_widget(node, shared, format!("{}::trigger", node.id))?;
    let anchor = anchor_prop(node, "anchor")?;
    let arrow = bool_prop(node, "arrow")?.unwrap_or(false);
    let fallback_text = nullable_string_prop(node, "text")?;
    let children = node.children.clone();
    let content_shared = shared.clone();
    let mut popover = Popover::new(node.id.clone()).trigger(trigger).arrow(arrow).content(
        move |_state: &mut PopoverState, window: &mut Window, cx: &mut Context<PopoverState>| {
            let mut container = gpui::div().flex().flex_col();
            if children.is_empty() {
                if let Some(text) = &fallback_text {
                    container = container.child(text.clone());
                }
            } else {
                for child in &children {
                    match child {
                        crate::convert::ChildDesc::Text(text) => {
                            container = container.child(text.clone());
                        }
                        crate::convert::ChildDesc::Element(child) => {
                            match crate::convert::build_node(child, &content_shared, window_id, window, cx, None) {
                                Ok(element) => container = container.child(element),
                                Err(error) => container = container.child(error.to_string()),
                            }
                        }
                    }
                }
            }
            container.into_any_element()
        },
    );
    if let Some(anchor) = anchor {
        popover = popover.anchor(anchor);
    }
    if let Some(&handler_id) = node.events.get("change") {
        let shared = shared.clone();
        popover = popover.on_open_change(move |open, _window, cx| {
            let payload = format!("{{\"open\":{open}}}");
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    popover.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("change");
    decoration.children.clear();
    wrap_with_interactivity(
        popover.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_dialog(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Dialog",
        &[
            "label",
            "icon",
            "variant",
            "outline",
            "disabled",
            "loading",
            "compact",
            "size",
            "title",
            "text",
            "confirm",
            "okText",
            "cancelText",
        ],
    )?;
    require_trigger(node, "Dialog")?;
    let title = nullable_string_prop(node, "title")?;
    let text = nullable_string_prop(node, "text")?;
    let confirm = bool_prop(node, "confirm")?.unwrap_or(false);
    let ok_text = nullable_string_prop(node, "okText")?;
    let cancel_text = nullable_string_prop(node, "cancelText")?;
    let click_handler = node.events.get("click").copied();
    let confirm_handler = node.events.get("confirm").copied();
    let cancel_handler = node.events.get("cancel").copied();
    let close_handler = node.events.get("close").copied();
    let mut button = button_widget(node, shared, format!("{}::trigger", node.id))?;
    let trigger_shared = shared.clone();
    button = button.on_click(move |event, window, cx| {
        if let Some(handler_id) = click_handler {
            let payload = convert::click_event_json(event);
            trigger_shared.dispatch(window_id, handler_id, &payload, cx);
        }
        let shared = trigger_shared.clone();
        let title = title.clone();
        let text = text.clone();
        let ok_text = ok_text.clone();
        let cancel_text = cancel_text.clone();
        window.open_alert_dialog(cx, move |alert, _window, _cx| {
            let mut alert = alert;
            if confirm {
                alert = alert.confirm();
            }
            if let Some(title) = title.clone() {
                alert = alert.title(title);
            }
            if let Some(text) = text.clone() {
                alert = alert.description(text);
            }
            if let Some(text) = ok_text.clone() {
                alert = alert.ok_text(text);
            }
            if let Some(text) = cancel_text.clone() {
                alert = alert.cancel_text(text);
            }
            let shared_ok = shared.clone();
            alert = alert.on_ok(move |_event, _window, cx| {
                if let Some(handler_id) = confirm_handler {
                    shared_ok.dispatch(window_id, handler_id, "{}", cx);
                }
                true
            });
            let shared_cancel = shared.clone();
            alert = alert.on_cancel(move |_event, _window, cx| {
                if let Some(handler_id) = cancel_handler {
                    shared_cancel.dispatch(window_id, handler_id, "{}", cx);
                }
                true
            });
            if let Some(handler_id) = close_handler {
                let shared_close = shared.clone();
                alert = alert.on_close(move |_event, _window, cx| {
                    shared_close.dispatch(window_id, handler_id, "{}", cx);
                });
            }
            alert
        });
    });
    button.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("click");
    decoration.events.remove("confirm");
    decoration.events.remove("cancel");
    decoration.events.remove("close");
    wrap_with_interactivity(
        button.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_notification(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Notification",
        &[
            "label",
            "icon",
            "variant",
            "outline",
            "disabled",
            "loading",
            "compact",
            "size",
            "message",
            "title",
            "kind",
            "placement",
            "autohide",
        ],
    )?;
    require_trigger(node, "Notification")?;
    let Some(message) = string_prop(node, "message")? else {
        return Err(ConvertError::new(
            &node.path,
            "message",
            "Notification requires `message`",
        ));
    };
    let title = nullable_string_prop(node, "title")?;
    let kind = notification_kind(node)?;
    let placement = anchor_prop(node, "placement")?;
    let autohide = bool_prop(node, "autohide")?.unwrap_or(true);
    let click_handler = node.events.get("click").copied();
    let close_handler = node.events.get("close").copied();
    let mut button = button_widget(node, shared, format!("{}::trigger", node.id))?;
    let trigger_shared = shared.clone();
    button = button.on_click(move |_event, window, cx| {
        let mut note = Notification::new().message(message.clone()).autohide(autohide);
        if let Some(title) = &title {
            note = note.title(title.clone());
        }
        if let Some(kind) = kind {
            note = note.with_type(kind);
        }
        if let Some(placement) = placement {
            note = note.placement(placement);
        }
        if let Some(handler_id) = click_handler {
            let shared = trigger_shared.clone();
            note = note.on_click(move |_event, _window, cx| {
                shared.dispatch(window_id, handler_id, "{}", cx);
            });
        }
        if let Some(handler_id) = close_handler {
            let shared = trigger_shared.clone();
            note = note.on_close(move |_window, cx| {
                shared.dispatch(window_id, handler_id, "{}", cx);
            });
        }
        window.push_notification(note, cx);
    });
    button.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("click");
    decoration.events.remove("close");
    wrap_with_interactivity(
        button.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_markdown(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Markdown", &["text", "selectable", "scrollable"])?;
    let Some(text) = string_prop(node, "text")? else {
        return Err(ConvertError::new(&node.path, "text", "Markdown requires `text`"));
    };
    let selectable = bool_prop(node, "selectable")?.unwrap_or(true);
    let scrollable = bool_prop(node, "scrollable")?.unwrap_or(false);
    let mut view = TextView::markdown(node.id.clone(), SharedString::from(text))
        .selectable(selectable)
        .scrollable(scrollable);
    gpui::Styled::style(&mut view).refine(&style);
    wrap_with_interactivity(view.into_any_element(), node, flags, shared, window_id, window, cx)
}

fn unsigned_prop(node: &NodeDesc, key: &str, default: usize) -> Result<usize, ConvertError> {
    let Some(value) = node.props.get(key) else {
        return Ok(default);
    };
    let number = value
        .as_u64()
        .ok_or_else(|| ConvertError::wrong_type(&node.path, key, "a non-negative integer", value))?;
    usize::try_from(number).map_err(|_| ConvertError::new(&node.path, key, "value is too large"))
}

fn parse_areas(node: &NodeDesc) -> Result<Vec<KitGridArea>, ConvertError> {
    let Some(value) = node.props.get("areas") else {
        return Err(ConvertError::new(&node.path, "areas", "Grid requires `areas`"));
    };
    let Some(array) = value.as_array() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "areas",
            "an array of grid areas",
            value,
        ));
    };
    let mut areas: Vec<KitGridArea> = Vec::with_capacity(array.len());
    for (index, entry) in array.iter().enumerate() {
        let Some(object) = entry.as_object() else {
            return Err(ConvertError::new(
                &node.path,
                "areas",
                format!("area {index} must be an object"),
            ));
        };
        for key in object.keys() {
            if !matches!(key.as_str(), "id" | "col" | "row" | "colSpan" | "rowSpan" | "locked") {
                return Err(ConvertError::new(
                    &node.path,
                    "areas",
                    format!("unsupported area property `{key}` at index {index}"),
                ));
            }
        }
        let id = match object.get("id") {
            Some(Value::String(id)) if !id.is_empty() => id.clone(),
            Some(Value::String(_)) => {
                return Err(ConvertError::new(
                    &node.path,
                    "areas",
                    format!("area {index} id must not be empty"),
                ));
            }
            Some(other) => {
                return Err(ConvertError::wrong_type(&node.path, "areas", "a string `id`", other));
            }
            None => {
                return Err(ConvertError::new(
                    &node.path,
                    "areas",
                    format!("area {index} requires `id`"),
                ));
            }
        };
        if areas.iter().any(|existing| existing.id == id) {
            return Err(ConvertError::new(
                &node.path,
                "areas",
                format!("duplicate area id `{id}`"),
            ));
        }
        let field = |key: &str, default: usize| -> Result<usize, ConvertError> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(default),
                Some(value) => {
                    let number = value.as_u64().ok_or_else(|| {
                        ConvertError::wrong_type(&node.path, "areas", &format!("a non-negative integer `{key}`"), value)
                    })?;
                    usize::try_from(number)
                        .map_err(|_| ConvertError::new(&node.path, "areas", format!("`{key}` is too large")))
                }
            }
        };
        let col = field("col", 0)?;
        let row = field("row", 0)?;
        let col_span = field("colSpan", 1)?.max(1);
        let row_span = field("rowSpan", 1)?.max(1);
        let locked = match object.get("locked") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(flag)) => *flag,
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "areas",
                    "a boolean `locked`",
                    other,
                ));
            }
        };
        areas.push(KitGridArea {
            id,
            col,
            row,
            col_span,
            row_span,
            locked,
        });
    }
    Ok(areas)
}

#[allow(clippy::too_many_arguments)]
fn build_resizable(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Resizable", &["orientation", "sizes"])?;
    let orientation = string_prop(node, "orientation")?.unwrap_or_else(|| "horizontal".to_owned());
    let horizontal = match orientation.as_str() {
        "horizontal" => true,
        "vertical" => false,
        other => {
            return Err(ConvertError::new(
                &node.path,
                "orientation",
                format!("unknown orientation `{other}`; expected horizontal or vertical"),
            ));
        }
    };
    let sizes = match node.props.get("sizes") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let Some(array) = value.as_array() else {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "sizes",
                    "an array of pixel sizes",
                    value,
                ));
            };
            let mut numbers = Vec::with_capacity(array.len());
            for item in array {
                let number = item
                    .as_f64()
                    .ok_or_else(|| ConvertError::wrong_type(&node.path, "sizes", "a number", item))?;
                if !number.is_finite() || number < 0.0 {
                    return Err(ConvertError::new(
                        &node.path,
                        "sizes",
                        "sizes must be finite and non-negative",
                    ));
                }
                numbers.push(number as f32);
            }
            Some(numbers)
        }
    };
    if let Some(sizes) = &sizes
        && sizes.len() != node.children.len()
    {
        return Err(ConvertError::new(
            &node.path,
            "sizes",
            "`sizes` must have one entry per child",
        ));
    }
    let mut group = if horizontal {
        h_resizable(node.id.clone())
    } else {
        v_resizable(node.id.clone())
    };
    for (index, child) in node.children.iter().enumerate() {
        let element = match child {
            crate::convert::ChildDesc::Text(text) => gpui::div().child(text.clone()).into_any_element(),
            crate::convert::ChildDesc::Element(child) => {
                crate::convert::build_node(child, shared, window_id, window, cx, None)?
            }
        };
        let mut panel = resizable_panel().child(element);
        if let Some(sizes) = &sizes {
            panel = panel.size(px(sizes[index]));
        }
        group = group.child(panel);
    }
    if let Some(&handler_id) = node.events.get("resize") {
        let shared = shared.clone();
        group = group.on_resize(move |state, _window, cx| {
            let sizes: Vec<f32> = state.read(cx).sizes().iter().map(|size| f32::from(*size)).collect();
            let payload = serde_json::json!({ "sizes": sizes }).to_string();
            shared.dispatch(window_id, handler_id, &payload, cx);
        });
    }
    let mut wrapper = gpui::div();
    wrapper.style().refine(&style);
    let wrapper = wrapper.child(group);
    let mut decoration = node.clone();
    decoration.events.remove("resize");
    decoration.children.clear();
    wrap_with_interactivity(
        wrapper.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_grid(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Grid",
        &["columns", "draggable", "resizable", "rowHeight", "areas"],
    )?;
    let areas = parse_areas(node)?;
    if areas.len() != node.children.len() {
        return Err(ConvertError::new(
            &node.path,
            "areas",
            "`areas` must have one entry per child",
        ));
    }
    let columns = unsigned_prop(node, "columns", 12)?;
    if columns == 0 {
        return Err(ConvertError::new(&node.path, "columns", "columns must be at least 1"));
    }
    let draggable = bool_prop(node, "draggable")?.unwrap_or(true);
    let resizable = bool_prop(node, "resizable")?.unwrap_or(true);
    let row_height = match node.props.get("rowHeight") {
        None | Some(Value::Null) => 40.0f32,
        Some(value) => {
            let number = value
                .as_f64()
                .ok_or_else(|| ConvertError::wrong_type(&node.path, "rowHeight", "a number", value))?;
            if !number.is_finite() || number <= 0.0 {
                return Err(ConvertError::new(
                    &node.path,
                    "rowHeight",
                    "rowHeight must be a positive number",
                ));
            }
            number as f32
        }
    };
    let spec = KitGridSpec {
        columns,
        draggable,
        resizable,
        areas: areas.clone(),
        change_handler: node.events.get("change").copied(),
    };
    let state = shared.kit_grid_for(window_id, &node.id, spec, window, cx);
    let mut grid = grid_layout(node.id.clone(), &state, cx).row_height(rems(row_height / 16.0));
    for (index, child) in node.children.iter().enumerate() {
        let mut item = GridItem::new(SharedString::from(areas[index].id.clone()));
        item = match child {
            crate::convert::ChildDesc::Text(text) => item.child(text.clone()),
            crate::convert::ChildDesc::Element(child) => {
                let element = crate::convert::build_node(child, shared, window_id, window, cx, None)?;
                item.child(element)
            }
        };
        grid = grid.item(item);
    }
    grid.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("change");
    decoration.children.clear();
    wrap_with_interactivity(
        grid.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}
