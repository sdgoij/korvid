//! The declarative `kit` element kind: a component registry over the
//! `gpui-component` widgets, dispatched on `props.component` (ADR 029).
//!
//! Stateless widgets (Button, Label, Icon) convert directly. Controlled
//! widgets (Checkbox, Switch) report the requested value through the
//! `change` event; the JS side owns the checked value and re-renders with
//! the new `checked` prop.

use gpui::prelude::*;
use gpui::{AnyElement, App, SharedString, Styled, Window};
use gpui_component::button::{Button, ButtonVariants};
use gpui_component::checkbox::Checkbox;
use gpui_component::label::Label;
use gpui_component::switch::Switch;
use gpui_component::{Disableable, Icon, Sizable, Size};
use serde_json::Value;

use crate::convert::{self, ConvertError, NodeDesc, StyleFlags};
use crate::host::Shared;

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
    match component {
        "Button" => build_button(node, style, flags, shared, window_id, window, cx),
        "Label" => build_label(node, style, flags, shared, window_id, window, cx),
        "Icon" => build_icon(node, style, flags, shared, window_id, window, cx),
        "Checkbox" => build_checkbox(node, style, flags, shared, window_id, window, cx),
        "Switch" => build_switch(node, style, flags, shared, window_id, window, cx),
        other => Err(ConvertError::new(
            &node.path,
            "component",
            format!("unknown kit component `{other}`"),
        )),
    }
}

fn check_props(node: &NodeDesc, component: &str, allowed: &[&str]) -> Result<(), ConvertError> {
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

fn string_prop(node: &NodeDesc, key: &str) -> Result<Option<String>, ConvertError> {
    match node.props.get(key) {
        Some(value) => Ok(Some(convert::decode_string(value, &node.path, key)?)),
        None => Ok(None),
    }
}

fn bool_prop(node: &NodeDesc, key: &str) -> Result<Option<bool>, ConvertError> {
    match node.props.get(key) {
        Some(Value::Bool(flag)) => Ok(Some(*flag)),
        Some(other) => Err(ConvertError::wrong_type(&node.path, key, "a boolean", other)),
        None => Ok(None),
    }
}

fn size_prop(node: &NodeDesc) -> Result<Option<Size>, ConvertError> {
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
fn wrap_with_interactivity(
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
    let mut button = Button::new(node.id.clone());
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
