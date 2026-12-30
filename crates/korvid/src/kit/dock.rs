//! The Dock kit component: JS-owned panel descriptors mirrored into a
//! long-lived `gpui-base` `DockArea` (design in `docs/dock.md`).
//!
//! JS owns panel metadata, panel bodies and the requested layout. A
//! [`KitDockSlot`] in `HostState` owns the `DockArea`, one [`KitDockPanel`]
//! entity per JS panel id, and the last JS layout applied. The `DockArea` owns
//! the live arrangement after it is applied; user edits are reported back with
//! a `layout` event in the same schema as the `layout` prop.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, IntoElement, Render, SharedString,
    Subscription, Window, px,
};
use gpui_base::dock::{DockAreaState, Panel as BasePanel, PanelEvent, PanelInfo, PanelState};
use gpui_component::dock::{DockArea, DockEvent, DockLayout, DockPlacement, DockSkin, Panel as SkinPanel};
use serde_json::Value;

use crate::convert::{ChildDesc, ConvertError, NodeDesc, StyleFlags};
use crate::host::Shared;
use crate::kit::components::{check_props, wrap_with_interactivity};

const KIT_DOCK_PANEL_NAME: &str = "korvid-dock-panel";
const DEFAULT_DOCK_HEIGHT: f32 = 300.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KitDockPanelSpec {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) closable: bool,
    pub(crate) visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KitDockAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum KitDockNode {
    Tabs {
        panels: Vec<String>,
        active: usize,
    },
    Split {
        axis: KitDockAxis,
        children: Vec<KitDockNode>,
        sizes: Vec<Option<f32>>,
    },
}

impl KitDockNode {
    fn to_json(&self) -> Value {
        match self {
            Self::Tabs { panels, active } => serde_json::json!({
                "tabs": panels,
                "active": active,
            }),
            Self::Split { axis, children, sizes } => serde_json::json!({
                "split": match axis {
                    KitDockAxis::Horizontal => "horizontal",
                    KitDockAxis::Vertical => "vertical",
                },
                "children": children.iter().map(Self::to_json).collect::<Vec<_>>(),
                "sizes": sizes
                    .iter()
                    .map(|size| match size {
                        Some(size) => Value::from(f64::from(*size)),
                        None => Value::Null,
                    })
                    .collect::<Vec<_>>(),
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct KitDockRegion {
    pub(crate) layout: KitDockNode,
    pub(crate) size: Option<f32>,
    pub(crate) open: bool,
    pub(crate) collapsible: Option<bool>,
}

impl KitDockRegion {
    fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        object.insert("layout".to_owned(), self.layout.to_json());
        if let Some(size) = self.size {
            object.insert("size".to_owned(), Value::from(f64::from(size)));
        }
        object.insert("open".to_owned(), Value::Bool(self.open));
        if let Some(collapsible) = self.collapsible {
            object.insert("collapsible".to_owned(), Value::Bool(collapsible));
        }
        Value::Object(object)
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub(crate) struct KitDockLayout {
    pub(crate) center: Option<KitDockNode>,
    pub(crate) left: Option<KitDockRegion>,
    pub(crate) right: Option<KitDockRegion>,
    pub(crate) bottom: Option<KitDockRegion>,
}

impl KitDockLayout {
    pub(crate) fn to_json(&self) -> Value {
        let mut object = serde_json::Map::new();
        if let Some(center) = &self.center {
            object.insert("center".to_owned(), center.to_json());
        }
        if let Some(left) = &self.left {
            object.insert("left".to_owned(), left.to_json());
        }
        if let Some(right) = &self.right {
            object.insert("right".to_owned(), right.to_json());
        }
        if let Some(bottom) = &self.bottom {
            object.insert("bottom".to_owned(), bottom.to_json());
        }
        Value::Object(object)
    }

    fn fingerprint(&self) -> String {
        self.to_json().to_string()
    }
}

pub(crate) struct KitDockSpec {
    pub(crate) panels: Vec<KitDockPanelSpec>,
    pub(crate) layout: KitDockLayout,
    pub(crate) layout_handler: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PanelContent {
    Text(String),
    Element(Box<NodeDesc>),
}

impl PanelContent {
    fn from_child(child: &ChildDesc) -> Self {
        match child {
            ChildDesc::Text(text) => Self::Text(text.clone()),
            ChildDesc::Element(node) => Self::Element(Box::new((**node).clone())),
        }
    }
}

pub(crate) struct KitDockPanel {
    shared: Shared,
    window_id: u64,
    panel_id: String,
    title: SharedString,
    closable: bool,
    visible: bool,
    content: PanelContent,
    focus_handle: FocusHandle,
}

impl KitDockPanel {
    fn new(
        shared: Shared,
        window_id: u64,
        spec: &KitDockPanelSpec,
        content: PanelContent,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            shared,
            window_id,
            panel_id: spec.id.clone(),
            title: SharedString::from(spec.title.clone()),
            closable: spec.closable,
            visible: spec.visible,
            content,
            focus_handle: cx.focus_handle(),
        }
    }

    fn sync_from(&mut self, spec: &KitDockPanelSpec, content: PanelContent) -> bool {
        let mut changed = false;
        if self.title.as_ref() != spec.title.as_str() {
            self.title = SharedString::from(spec.title.clone());
            changed = true;
        }
        if self.closable != spec.closable {
            self.closable = spec.closable;
            changed = true;
        }
        if self.visible != spec.visible {
            self.visible = spec.visible;
            changed = true;
        }
        if self.content != content {
            self.content = content;
            changed = true;
        }
        changed
    }
}

impl EventEmitter<PanelEvent> for KitDockPanel {}

impl Focusable for KitDockPanel {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl BasePanel for KitDockPanel {
    fn panel_name(&self) -> &'static str {
        KIT_DOCK_PANEL_NAME
    }

    fn visible(&self, _cx: &App) -> bool {
        self.visible
    }

    fn closable(&self, _cx: &App) -> bool {
        self.closable
    }

    fn dump(&self, _cx: &App) -> PanelState {
        PanelState {
            panel_name: KIT_DOCK_PANEL_NAME.to_owned(),
            children: Vec::new(),
            info: PanelInfo::Panel(serde_json::json!({ "id": self.panel_id })),
        }
    }
}

impl SkinPanel for KitDockPanel {
    fn tab_name(&self, _cx: &App) -> Option<SharedString> {
        Some(self.title.clone())
    }

    fn title(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::div().child(self.title.clone())
    }
}

impl Render for KitDockPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content: AnyElement = match &self.content {
            PanelContent::Text(text) => gpui::div().child(text.clone()).into_any_element(),
            PanelContent::Element(node) => {
                match crate::convert::build_node(node, &self.shared, self.window_id, window, cx, None) {
                    Ok(element) => element,
                    Err(error) => gpui::div()
                        .child(format!("Korvid panel render error: {error}"))
                        .into_any_element(),
                }
            }
        };
        gpui::div().size_full().child(content)
    }
}

struct KitDockEvents {
    shared: Shared,
    window_id: u64,
    layout_handler: Option<u64>,
    programmatic: bool,
    last_emitted: Option<String>,
    panels: Vec<Entity<KitDockPanel>>,
}

impl KitDockEvents {
    fn set_layout_handler(&mut self, handler: Option<u64>) {
        self.layout_handler = handler;
    }

    fn set_panels(&mut self, panels: Vec<Entity<KitDockPanel>>) {
        self.panels = panels;
    }

    fn notify_panels(&self, cx: &mut App) {
        for panel in &self.panels {
            panel.update(cx, |_, cx| cx.notify());
        }
    }
}

pub(crate) struct KitDockSlot {
    area: Entity<DockArea>,
    _skin: Rc<DockSkin>,
    events: Entity<KitDockEvents>,
    panels: HashMap<String, Entity<KitDockPanel>>,
    applied_fingerprint: String,
    _subscription: Subscription,
}

impl KitDockSlot {
    pub(crate) fn area(&self) -> Entity<DockArea> {
        self.area.clone()
    }
}

/// Parse `panels` and the optional `layout` prop, validating references and
/// coverage.
pub(crate) fn parse_spec(node: &NodeDesc) -> Result<(Vec<KitDockPanelSpec>, KitDockLayout), ConvertError> {
    let panels = parse_panels(node)?;
    let layout = parse_layout(node, &panels)?;
    Ok((panels, layout))
}

fn parse_panels(node: &NodeDesc) -> Result<Vec<KitDockPanelSpec>, ConvertError> {
    let value = match node.props.get("panels") {
        Some(value) => value,
        None => {
            return Err(ConvertError::new(
                &node.path,
                "panels",
                "Dock requires a `panels` array",
            ));
        }
    };
    let Some(items) = value.as_array() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "panels",
            "an array of panel objects",
            value,
        ));
    };
    let mut seen = HashSet::new();
    let mut panels = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(ConvertError::wrong_type(&node.path, "panels", "a panel object", item));
        };
        for key in object.keys() {
            if !matches!(key.as_str(), "id" | "title" | "closable" | "visible") {
                return Err(ConvertError::new(
                    &node.path,
                    "panels",
                    format!("unsupported Dock panel property `{key}`"),
                ));
            }
        }
        let id = match object.get("id") {
            Some(Value::String(id)) if !id.is_empty() => id.clone(),
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "panels",
                    "a non-empty panel id string",
                    other,
                ));
            }
            None => {
                return Err(ConvertError::new(&node.path, "panels", "a Dock panel requires `id`"));
            }
        };
        if !seen.insert(id.clone()) {
            return Err(ConvertError::new(
                &node.path,
                "panels",
                format!("duplicate Dock panel id `{id}`"),
            ));
        }
        let title = match object.get("title") {
            None | Some(Value::Null) => id.clone(),
            Some(Value::String(title)) => title.clone(),
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "panels",
                    "a panel title string",
                    other,
                ));
            }
        };
        let flag = |key: &str, default: bool| -> Result<bool, ConvertError> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(default),
                Some(Value::Bool(flag)) => Ok(*flag),
                Some(other) => Err(ConvertError::wrong_type(
                    &node.path,
                    "panels",
                    "a boolean panel flag",
                    other,
                )),
            }
        };
        let closable = flag("closable", true)?;
        let visible = flag("visible", true)?;
        panels.push(KitDockPanelSpec {
            id,
            title,
            closable,
            visible,
        });
    }
    Ok(panels)
}

fn parse_layout(node: &NodeDesc, panels: &[KitDockPanelSpec]) -> Result<KitDockLayout, ConvertError> {
    let value = match node.props.get("layout") {
        None | Some(Value::Null) => {
            if panels.is_empty() {
                return Err(ConvertError::new(
                    &node.path,
                    "panels",
                    "Dock requires at least one panel",
                ));
            }
            return Ok(KitDockLayout {
                center: Some(KitDockNode::Tabs {
                    panels: panels.iter().map(|panel| panel.id.clone()).collect(),
                    active: 0,
                }),
                left: None,
                right: None,
                bottom: None,
            });
        }
        Some(value) => value,
    };
    let Some(object) = value.as_object() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "layout",
            "a Dock layout object",
            value,
        ));
    };
    for key in object.keys() {
        if !matches!(key.as_str(), "center" | "left" | "right" | "bottom") {
            return Err(ConvertError::new(
                &node.path,
                "layout",
                format!("unsupported Dock layout key `{key}`"),
            ));
        }
    }
    let center = match object.get("center") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_layout_node(value, node)?),
    };
    let side = |key: &str| -> Result<Option<KitDockRegion>, ConvertError> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(value) => Ok(Some(parse_region(value, key, node)?)),
        }
    };
    let layout = KitDockLayout {
        center,
        left: side("left")?,
        right: side("right")?,
        bottom: side("bottom")?,
    };
    if layout.center.is_none() && layout.left.is_none() && layout.right.is_none() && layout.bottom.is_none() {
        return Err(ConvertError::new(
            &node.path,
            "layout",
            "Dock layout must place at least one panel",
        ));
    }
    let known: HashSet<&str> = panels.iter().map(|panel| panel.id.as_str()).collect();
    let mut used = HashSet::new();
    if let Some(center) = &layout.center {
        collect_used(center, &node.path, &known, &mut used)?;
    }
    for region in [&layout.left, &layout.right, &layout.bottom].into_iter().flatten() {
        collect_used(&region.layout, &node.path, &known, &mut used)?;
    }
    for panel in panels {
        if !used.contains(&panel.id) {
            return Err(ConvertError::new(
                &node.path,
                "layout",
                format!("Dock panel `{}` is missing from `layout`", panel.id),
            ));
        }
    }
    Ok(layout)
}

fn collect_used(
    layout_node: &KitDockNode,
    path: &str,
    known: &HashSet<&str>,
    used: &mut HashSet<String>,
) -> Result<(), ConvertError> {
    match layout_node {
        KitDockNode::Tabs { panels: ids, .. } => {
            for id in ids {
                if !known.contains(id.as_str()) {
                    return Err(ConvertError::new(
                        path,
                        "layout",
                        format!("layout references unknown Dock panel `{id}`"),
                    ));
                }
                if !used.insert(id.clone()) {
                    return Err(ConvertError::new(
                        path,
                        "layout",
                        format!("Dock panel `{id}` appears more than once in `layout`"),
                    ));
                }
            }
        }
        KitDockNode::Split { children, .. } => {
            for child in children {
                collect_used(child, path, known, used)?;
            }
        }
    }
    Ok(())
}

fn parse_region(value: &Value, key: &str, node: &NodeDesc) -> Result<KitDockRegion, ConvertError> {
    let Some(object) = value.as_object() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "layout",
            "a dock region object",
            value,
        ));
    };
    for field in object.keys() {
        if !matches!(field.as_str(), "layout" | "size" | "open" | "collapsible") {
            return Err(ConvertError::new(
                &node.path,
                "layout",
                format!("unsupported Dock `{key}` region property `{field}`"),
            ));
        }
    }
    let layout_value = match object.get("layout") {
        Some(value) => value,
        None => {
            return Err(ConvertError::new(
                &node.path,
                "layout",
                format!("Dock `{key}` region requires `layout`"),
            ));
        }
    };
    let layout = parse_layout_node(layout_value, node)?;
    let size = match object.get("size") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let Some(size) = value.as_f64() else {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "layout",
                    "a positive dock size number",
                    value,
                ));
            };
            if !size.is_finite() || size <= 0.0 {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    format!("Dock `{key}` region size must be a positive finite number"),
                ));
            }
            Some(size as f32)
        }
    };
    let open = match object.get("open") {
        None | Some(Value::Null) => true,
        Some(Value::Bool(open)) => *open,
        Some(other) => {
            return Err(ConvertError::wrong_type(
                &node.path,
                "layout",
                "a boolean dock open flag",
                other,
            ));
        }
    };
    let collapsible = match object.get("collapsible") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(collapsible)) => Some(*collapsible),
        Some(other) => {
            return Err(ConvertError::wrong_type(
                &node.path,
                "layout",
                "a boolean dock collapsible flag",
                other,
            ));
        }
    };
    Ok(KitDockRegion {
        layout,
        size,
        open,
        collapsible,
    })
}

fn parse_layout_node(value: &Value, node: &NodeDesc) -> Result<KitDockNode, ConvertError> {
    let Some(object) = value.as_object() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "layout",
            "a layout node object",
            value,
        ));
    };
    if let Some(tabs) = object.get("tabs") {
        for field in object.keys() {
            if !matches!(field.as_str(), "tabs" | "active") {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    format!("unsupported Dock tab node property `{field}`"),
                ));
            }
        }
        let Some(array) = tabs.as_array() else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "layout",
                "an array of panel ids",
                tabs,
            ));
        };
        if array.is_empty() {
            return Err(ConvertError::new(
                &node.path,
                "layout",
                "a Dock tab group needs at least one panel",
            ));
        }
        let mut panels = Vec::with_capacity(array.len());
        for item in array {
            let Some(id) = item.as_str() else {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "layout",
                    "a panel id string",
                    item,
                ));
            };
            if id.is_empty() {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    "a Dock panel id cannot be empty",
                ));
            }
            panels.push(id.to_owned());
        }
        let active = match object.get("active") {
            None | Some(Value::Null) => 0,
            Some(value) => {
                let Some(index) = value.as_u64() else {
                    return Err(ConvertError::wrong_type(
                        &node.path,
                        "layout",
                        "a non-negative active index",
                        value,
                    ));
                };
                let index = usize::try_from(index).unwrap_or(usize::MAX);
                if index >= panels.len() {
                    return Err(ConvertError::new(
                        &node.path,
                        "layout",
                        format!(
                            "active index {index} is out of range for a tab group of {}",
                            panels.len()
                        ),
                    ));
                }
                index
            }
        };
        return Ok(KitDockNode::Tabs { panels, active });
    }
    if let Some(split) = object.get("split") {
        for field in object.keys() {
            if !matches!(field.as_str(), "split" | "children" | "sizes") {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    format!("unsupported Dock split node property `{field}`"),
                ));
            }
        }
        let axis = match split.as_str() {
            Some("horizontal") => KitDockAxis::Horizontal,
            Some("vertical") => KitDockAxis::Vertical,
            Some(other) => {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    format!("unknown Dock split direction `{other}`; expected horizontal or vertical"),
                ));
            }
            None => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "layout",
                    "a split direction string",
                    split,
                ));
            }
        };
        let children_value = match object.get("children") {
            Some(value) => value,
            None => {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    "a Dock split requires `children`",
                ));
            }
        };
        let Some(children_array) = children_value.as_array() else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "layout",
                "an array of layout nodes",
                children_value,
            ));
        };
        if children_array.is_empty() {
            return Err(ConvertError::new(
                &node.path,
                "layout",
                "a Dock split needs at least one child",
            ));
        }
        let mut children = Vec::with_capacity(children_array.len());
        for child in children_array {
            children.push(parse_layout_node(child, node)?);
        }
        let mut sizes = vec![None; children.len()];
        if let Some(value) = object.get("sizes")
            && !value.is_null()
        {
            let Some(array) = value.as_array() else {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "layout",
                    "an array of split sizes",
                    value,
                ));
            };
            if array.len() != children.len() {
                return Err(ConvertError::new(
                    &node.path,
                    "layout",
                    format!(
                        "Dock split `sizes` must have one entry per child ({} children, {} sizes)",
                        children.len(),
                        array.len()
                    ),
                ));
            }
            for (index, item) in array.iter().enumerate() {
                if item.is_null() {
                    continue;
                }
                let Some(size) = item.as_f64() else {
                    return Err(ConvertError::wrong_type(
                        &node.path,
                        "layout",
                        "a positive size number or null",
                        item,
                    ));
                };
                if !size.is_finite() || size <= 0.0 {
                    return Err(ConvertError::new(
                        &node.path,
                        "layout",
                        "Dock split sizes must be positive finite numbers or null",
                    ));
                }
                sizes[index] = Some(size as f32);
            }
        }
        return Ok(KitDockNode::Split { axis, children, sizes });
    }
    Err(ConvertError::new(
        &node.path,
        "layout",
        "a Dock layout node must be `{ tabs: [...] }` or `{ split: ..., children: [...] }`",
    ))
}

/// Convert a `DockAreaState` dump back into the canonical JS layout schema.
pub(crate) fn layout_from_state(state: &DockAreaState) -> KitDockLayout {
    KitDockLayout {
        center: node_from_state(&state.center),
        left: state.left_dock.as_ref().map(|dock| KitDockRegion {
            layout: node_from_state(dock.panel()).unwrap_or(KitDockNode::Tabs {
                panels: Vec::new(),
                active: 0,
            }),
            size: Some(f32::from(dock.size())),
            open: dock.open(),
            collapsible: None,
        }),
        right: state.right_dock.as_ref().map(|dock| KitDockRegion {
            layout: node_from_state(dock.panel()).unwrap_or(KitDockNode::Tabs {
                panels: Vec::new(),
                active: 0,
            }),
            size: Some(f32::from(dock.size())),
            open: dock.open(),
            collapsible: None,
        }),
        bottom: state.bottom_dock.as_ref().map(|dock| KitDockRegion {
            layout: node_from_state(dock.panel()).unwrap_or(KitDockNode::Tabs {
                panels: Vec::new(),
                active: 0,
            }),
            size: Some(f32::from(dock.size())),
            open: dock.open(),
            collapsible: None,
        }),
    }
}

fn panel_id_from_state(state: &PanelState) -> Option<String> {
    match &state.info {
        PanelInfo::Panel(value) => value.get("id").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

fn node_from_state(state: &PanelState) -> Option<KitDockNode> {
    match &state.info {
        PanelInfo::Stack { sizes, axis } => {
            let children: Vec<KitDockNode> = state.children.iter().filter_map(node_from_state).collect();
            if children.is_empty() {
                return None;
            }
            let sizes: Vec<Option<f32>> = (0..children.len())
                .map(|index| sizes.get(index).map(|size| f32::from(*size)).filter(|size| *size > 0.0))
                .collect();
            Some(KitDockNode::Split {
                axis: if *axis == 0 {
                    KitDockAxis::Horizontal
                } else {
                    KitDockAxis::Vertical
                },
                children,
                sizes,
            })
        }
        PanelInfo::Tabs { active_index } => {
            let panels: Vec<String> = state.children.iter().filter_map(panel_id_from_state).collect();
            if panels.is_empty() {
                return None;
            }
            Some(KitDockNode::Tabs {
                active: (*active_index).min(panels.len().saturating_sub(1)),
                panels,
            })
        }
        PanelInfo::Panel(_) => panel_id_from_state(state).map(|id| KitDockNode::Tabs {
            panels: vec![id],
            active: 0,
        }),
    }
}

fn build_layout(node: &KitDockNode, panels: &HashMap<String, Entity<KitDockPanel>>, cx: &App) -> DockLayout {
    match node {
        KitDockNode::Tabs { panels: ids, active } => {
            let mut tabs = DockLayout::tabs().active_index(*active);
            for id in ids {
                if let Some(entity) = panels.get(id) {
                    tabs = tabs.panel_view(gpui_component::dock::panel_handle(entity.clone()), cx);
                }
            }
            tabs
        }
        KitDockNode::Split { axis, children, sizes } => {
            let mut split = match axis {
                KitDockAxis::Horizontal => DockLayout::h_split(),
                KitDockAxis::Vertical => DockLayout::v_split(),
            };
            for (index, child) in children.iter().enumerate() {
                let size = sizes.get(index).copied().flatten().map(px);
                split = split.child(build_layout(child, panels, cx), size);
            }
            split
        }
    }
}

fn apply_layout(slot: &KitDockSlot, layout: &KitDockLayout, window: &mut Window, cx: &mut App) {
    slot.events.update(cx, |this, _| this.programmatic = true);
    let area = slot.area.clone();
    let events = slot.events.clone();
    let panels = &slot.panels;
    let center_layout = layout.center.as_ref().map(|node| build_layout(node, panels, cx));
    let left = layout
        .left
        .as_ref()
        .map(|region| (region, build_layout(&region.layout, panels, cx)));
    let right = layout
        .right
        .as_ref()
        .map(|region| (region, build_layout(&region.layout, panels, cx)));
    let bottom = layout
        .bottom
        .as_ref()
        .map(|region| (region, build_layout(&region.layout, panels, cx)));
    area.update(cx, |area, cx| {
        match center_layout {
            Some(center) => area.set_center(center, window, cx),
            None => area.set_center(DockLayout::h_split(), window, cx),
        }
        for (placement, dock) in [
            (DockPlacement::Left, left),
            (DockPlacement::Right, right),
            (DockPlacement::Bottom, bottom),
        ] {
            match dock {
                Some((region, dock_layout)) => {
                    area.set_dock(placement, dock_layout, window, cx);
                    if let Some(size) = region.size {
                        area.set_dock_size(placement, px(size), window, cx);
                    }
                    if area.is_dock_open(placement) != region.open {
                        area.toggle_dock(placement, window, cx);
                    }
                    if let Some(collapsible) = region.collapsible {
                        area.set_dock_collapsible(placement, collapsible, window, cx);
                    }
                }
                None => area.remove_dock(placement, window, cx),
            }
        }
    });
    let dumped = area.read(cx).dump(cx);
    let fingerprint = layout_from_state(&dumped).fingerprint();
    slot.events.update(cx, |this, _| this.last_emitted = Some(fingerprint));
    for panel in slot.panels.values() {
        panel.update(cx, |_, cx| cx.notify());
    }
    // DockArea queues its `LayoutChanged` effects; keep the programmatic flag
    // up until those effects have been delivered, then enable reporting.
    cx.defer(move |cx| {
        events.update(cx, |this, _| this.programmatic = false);
    });
}

/// Create the slot or sync an existing one: update panel metadata/content,
/// add or remove panel entities, and apply the layout when it changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn sync_slot(
    existing: Option<KitDockSlot>,
    shared: Shared,
    window_id: u64,
    element_id: &str,
    spec: &KitDockSpec,
    contents: Vec<PanelContent>,
    window: &mut Window,
    cx: &mut App,
) -> KitDockSlot {
    let mut slot = match existing {
        Some(slot) => slot,
        None => create_slot(
            shared.clone(),
            window_id,
            element_id,
            spec,
            contents.clone(),
            window,
            cx,
        ),
    };
    let layout_handler = spec.layout_handler;
    slot.events
        .update(cx, |this, _| this.set_layout_handler(layout_handler));

    let desired: HashSet<&str> = spec.panels.iter().map(|panel| panel.id.as_str()).collect();
    let mut changed = false;
    let mut retired = Vec::new();
    for id in slot.panels.keys() {
        if !desired.contains(id.as_str()) {
            retired.push(id.clone());
        }
    }
    for id in retired {
        if let Some(entity) = slot.panels.remove(&id) {
            slot.area.update(cx, |area, cx| area.remove_panel(entity, window, cx));
            changed = true;
        }
    }

    let mut content_ids = Vec::new();
    for content in &contents {
        if let PanelContent::Element(node) = content {
            collect_content_ids(node, &mut content_ids);
        }
    }
    // Panel content lives in persistent child views that may not re-prepaint
    // on every JsView frame; keep its recorded bounds alive while the
    // descriptor still names the elements.
    shared.mark_element_bounds_used(window_id, &content_ids);

    for (panel_spec, content) in spec.panels.iter().zip(contents) {
        match slot.panels.get(&panel_spec.id) {
            Some(entity) => {
                let updated = entity.update(cx, |panel, _| panel.sync_from(panel_spec, content));
                if updated {
                    changed = true;
                }
            }
            None => {
                let entity = cx.new(|cx| KitDockPanel::new(shared.clone(), window_id, panel_spec, content, cx));
                slot.panels.insert(panel_spec.id.clone(), entity);
                changed = true;
            }
        }
    }
    if changed {
        slot.area.update(cx, |_, cx| cx.notify());
    }
    let panel_entities: Vec<Entity<KitDockPanel>> = spec
        .panels
        .iter()
        .filter_map(|panel| slot.panels.get(&panel.id).cloned())
        .collect();
    slot.events.update(cx, |this, _| this.set_panels(panel_entities));

    let fingerprint = spec.layout.fingerprint();
    if slot.applied_fingerprint != fingerprint {
        apply_layout(&slot, &spec.layout, window, cx);
        slot.applied_fingerprint = fingerprint;
    }

    slot
}

fn create_slot(
    shared: Shared,
    window_id: u64,
    element_id: &str,
    spec: &KitDockSpec,
    contents: Vec<PanelContent>,
    window: &mut Window,
    cx: &mut App,
) -> KitDockSlot {
    let events = cx.new(|_| KitDockEvents {
        shared: shared.clone(),
        window_id,
        layout_handler: spec.layout_handler,
        programmatic: false,
        last_emitted: None,
        panels: Vec::new(),
    });
    let (area, skin) = DockSkin::dock_area(SharedString::from(element_id.to_owned()), None, window, cx);
    let mut panels = HashMap::new();
    for (panel_spec, content) in spec.panels.iter().zip(contents) {
        let entity = cx.new(|cx| KitDockPanel::new(shared.clone(), window_id, panel_spec, content, cx));
        panels.insert(panel_spec.id.clone(), entity);
    }
    let subscription = events.update(cx, |_this, cx| {
        cx.subscribe_in(&area, window, |this: &mut KitDockEvents, area, event, _window, cx| {
            if !matches!(event, DockEvent::LayoutChanged) || this.programmatic {
                return;
            }
            this.notify_panels(cx);
            let state = area.read(cx).dump(cx);
            let layout = layout_from_state(&state);
            let json = layout.to_json();
            let fingerprint = json.to_string();
            if this.last_emitted.as_deref() == Some(fingerprint.as_str()) {
                return;
            }
            this.last_emitted = Some(fingerprint);
            let Some(handler_id) = this.layout_handler else {
                return;
            };
            let payload = serde_json::json!({ "layout": json }).to_string();
            this.shared.dispatch(this.window_id, handler_id, &payload, cx);
        })
    });
    let fingerprint = spec.layout.fingerprint();
    let slot = KitDockSlot {
        area,
        _skin: skin,
        events,
        panels,
        applied_fingerprint: fingerprint,
        _subscription: subscription,
    };
    apply_layout(&slot, &spec.layout, window, cx);
    slot
}

fn collect_content_ids(node: &NodeDesc, ids: &mut Vec<String>) {
    if !node.id.is_empty() {
        ids.push(node.id.clone());
    }
    for child in &node.children {
        if let ChildDesc::Element(child) = child {
            collect_content_ids(child, ids);
        }
    }
}

fn child_contains_dock(child: &ChildDesc) -> bool {
    match child {
        ChildDesc::Text(_) => false,
        ChildDesc::Element(node) => node_contains_dock(node),
    }
}

fn node_contains_dock(node: &NodeDesc) -> bool {
    if node.kind == "kit" && matches!(node.props.get("component"), Some(Value::String(name)) if name == "Dock") {
        return true;
    }
    node.children.iter().any(child_contains_dock)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_dock(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Dock", &["panels", "layout"])?;
    let (panels, layout) = parse_spec(node)?;
    if panels.len() != node.children.len() {
        return Err(ConvertError::new(
            &node.path,
            "children",
            format!(
                "Dock has {} panels but {} children (one child per panel, in order)",
                panels.len(),
                node.children.len()
            ),
        ));
    }
    for child in &node.children {
        if child_contains_dock(child) {
            return Err(ConvertError::new(
                &node.path,
                "children",
                "a nested Dock inside a Dock panel is not supported",
            ));
        }
    }
    let contents = node.children.iter().map(PanelContent::from_child).collect();
    let spec = KitDockSpec {
        panels,
        layout,
        layout_handler: node.events.get("layout").copied(),
    };
    let existing = shared.take_kit_dock(window_id, &node.id);
    let slot = sync_slot(
        existing,
        shared.clone(),
        window_id,
        &node.id,
        &spec,
        contents,
        window,
        cx,
    );
    let area = slot.area();
    shared.put_kit_dock(window_id, &node.id, slot);

    let mut container = gpui::div().w_full().h(px(DEFAULT_DOCK_HEIGHT)).child(area);
    container.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("layout");
    decoration.children.clear();
    wrap_with_interactivity(
        container.into_any_element(),
        &decoration,
        flags,
        shared,
        window_id,
        window,
        cx,
    )
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn node(props: Value) -> NodeDesc {
        match serde_json::from_value(serde_json::json!({
            "type": "kit",
            "path": "root.0",
            "id": "dock",
            "props": props,
        })) {
            Ok(node) => node,
            Err(error) => panic!("fixture: {error}"),
        }
    }

    #[test]
    fn parses_panels_and_default_layout() {
        let spec = node(serde_json::json!({
            "component": "Dock",
            "panels": [
                { "id": "files", "title": "Files" },
                { "id": "editor", "closable": false, "visible": false },
            ],
        }));
        let (panels, layout) = parse_spec(&spec).expect("parse spec");
        assert_eq!(panels.len(), 2);
        assert_eq!(panels[0].title, "Files");
        assert!(!panels[1].closable);
        assert!(!panels[1].visible);
        assert!(matches!(
            layout.center,
            Some(KitDockNode::Tabs { ref panels, active: 0 }) if panels == &vec!["files".to_owned(), "editor".to_owned()]
        ));
    }

    #[test]
    fn parses_explicit_splits_and_docks() {
        let spec = node(serde_json::json!({
            "component": "Dock",
            "panels": [
                { "id": "files" },
                { "id": "editor" },
                { "id": "terminal" },
            ],
            "layout": {
                "center": {
                    "split": "horizontal",
                    "sizes": [240, null],
                    "children": [
                        { "tabs": ["files"] },
                        { "tabs": ["editor"], "active": 0 },
                    ],
                },
                "bottom": {
                    "layout": { "tabs": ["terminal"] },
                    "size": 180,
                    "open": true,
                    "collapsible": false,
                },
            },
        }));
        let (_, layout) = parse_spec(&spec).expect("parse spec");
        let Some(KitDockNode::Split { axis, children, sizes }) = &layout.center else {
            panic!("expected center split");
        };
        assert_eq!(*axis, KitDockAxis::Horizontal);
        assert_eq!(children.len(), 2);
        assert_eq!(sizes, &vec![Some(240.0), None]);
        let bottom = layout.bottom.as_ref().expect("bottom dock");
        assert_eq!(bottom.size, Some(180.0));
        assert!(bottom.open);
        assert_eq!(bottom.collapsible, Some(false));
    }

    #[test]
    fn rejects_invalid_layouts() {
        let unknown_panel = node(serde_json::json!({
            "component": "Dock",
            "panels": [{ "id": "a" }],
            "layout": { "center": { "tabs": ["nope"] } },
        }));
        let error = parse_spec(&unknown_panel).expect_err("unknown panel");
        assert!(error.message.contains("unknown Dock panel `nope`"), "{}", error.message);

        let duplicate = node(serde_json::json!({
            "component": "Dock",
            "panels": [{ "id": "a" }, { "id": "b" }],
            "layout": {
                "center": { "tabs": ["a", "b"] },
                "bottom": { "layout": { "tabs": ["a"] } },
            },
        }));
        let error = parse_spec(&duplicate).expect_err("duplicate placement");
        assert!(error.message.contains("appears more than once"), "{}", error.message);

        let missing = node(serde_json::json!({
            "component": "Dock",
            "panels": [{ "id": "a" }, { "id": "b" }],
            "layout": { "center": { "tabs": ["a"] } },
        }));
        let error = parse_spec(&missing).expect_err("missing panel");
        assert!(error.message.contains("missing from `layout`"), "{}", error.message);

        let bad_active = node(serde_json::json!({
            "component": "Dock",
            "panels": [{ "id": "a" }],
            "layout": { "center": { "tabs": ["a"], "active": 3 } },
        }));
        let error = parse_spec(&bad_active).expect_err("bad active");
        assert!(error.message.contains("out of range"), "{}", error.message);

        let bad_sizes = node(serde_json::json!({
            "component": "Dock",
            "panels": [{ "id": "a" }, { "id": "b" }],
            "layout": {
                "center": {
                    "split": "vertical",
                    "sizes": [10],
                    "children": [{ "tabs": ["a"] }, { "tabs": ["b"] }],
                },
            },
        }));
        let error = parse_spec(&bad_sizes).expect_err("bad sizes");
        assert!(error.message.contains("one entry per child"), "{}", error.message);
    }

    #[test]
    fn layout_json_round_trips_through_the_parser() {
        let original = KitDockLayout {
            center: Some(KitDockNode::Split {
                axis: KitDockAxis::Vertical,
                children: vec![
                    KitDockNode::Tabs {
                        panels: vec!["a".to_owned(), "b".to_owned()],
                        active: 1,
                    },
                    KitDockNode::Tabs {
                        panels: vec!["c".to_owned()],
                        active: 0,
                    },
                ],
                sizes: vec![Some(120.0), None],
            }),
            left: Some(KitDockRegion {
                layout: KitDockNode::Tabs {
                    panels: vec!["left".to_owned()],
                    active: 0,
                },
                size: Some(200.0),
                open: true,
                collapsible: Some(true),
            }),
            right: None,
            bottom: Some(KitDockRegion {
                layout: KitDockNode::Tabs {
                    panels: vec!["bottom".to_owned()],
                    active: 0,
                },
                size: None,
                open: false,
                collapsible: None,
            }),
        };
        let spec = node(serde_json::json!({
            "component": "Dock",
            "panels": [
                { "id": "a" }, { "id": "b" }, { "id": "c" },
                { "id": "left" }, { "id": "bottom" },
            ],
            "layout": original.to_json(),
        }));
        let (_, parsed) = parse_spec(&spec).expect("parse json layout");
        assert_eq!(parsed, original);
    }
}
