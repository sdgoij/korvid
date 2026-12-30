//! The stateful kit `Tree` component: a `gpui-base` `TreeState` entity plus
//! its event subscriptions, retained in `HostState` keyed by element id and
//! carried across development realm reloads.

use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{AnyElement, App, Entity, SharedString, Subscription, Window, px};
use gpui_component::list::ListItem;
use gpui_component::tree::{TreeEvent, TreeItem, TreeState};
use serde_json::Value;

use crate::convert::{ConvertError, NodeDesc, StyleFlags};
use crate::host::Shared;
use crate::kit::components::{bool_prop, check_props, string_prop, wrap_with_interactivity};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KitTreeItem {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) expanded: bool,
    pub(crate) disabled: bool,
    pub(crate) folder: bool,
    pub(crate) children: Vec<KitTreeItem>,
}

impl KitTreeItem {
    fn to_tree_item(&self) -> TreeItem {
        let mut item = TreeItem::new(
            SharedString::from(self.id.clone()),
            SharedString::from(self.label.clone()),
        )
        .expanded(self.expanded)
        .disabled(self.disabled)
        .folder(self.folder);
        for child in &self.children {
            item = item.child(child.to_tree_item());
        }
        item
    }
}

#[derive(Debug)]
pub(crate) enum KitTreeSelection {
    Absent,
    Clear,
    Item(String),
}

pub(crate) struct KitTreeSpec {
    pub(crate) items: Vec<KitTreeItem>,
    pub(crate) selection: KitTreeSelection,
    pub(crate) default_selected: Option<String>,
    pub(crate) multiple: bool,
    pub(crate) select_handler: Option<u64>,
    pub(crate) toggle_handler: Option<u64>,
}

pub(crate) struct KitTreeEvents {
    shared: Shared,
    window_id: u64,
    select_handler: Option<u64>,
    toggle_handler: Option<u64>,
    last_id: Option<String>,
    last_ids: Vec<String>,
}

impl KitTreeEvents {
    pub(crate) fn set_handlers(&mut self, select: Option<u64>, toggle: Option<u64>) {
        self.select_handler = select;
        self.toggle_handler = toggle;
    }

    pub(crate) fn set_last(&mut self, id: Option<String>, ids: Vec<String>) {
        self.last_id = id;
        self.last_ids = ids;
    }
}

pub(crate) struct KitTreeSlot {
    state: Entity<TreeState>,
    events: Entity<KitTreeEvents>,
    items: Vec<KitTreeItem>,
    tree_items: Vec<TreeItem>,
    multiple: bool,
    _tree_subscription: Subscription,
    _observe_subscription: Subscription,
}

impl KitTreeSlot {
    pub(crate) fn state(&self) -> Entity<TreeState> {
        self.state.clone()
    }

    pub(crate) fn events(&self) -> Entity<KitTreeEvents> {
        self.events.clone()
    }

    pub(crate) fn items(&self) -> &[KitTreeItem] {
        &self.items
    }

    pub(crate) fn tree_items(&self) -> Vec<TreeItem> {
        self.tree_items.clone()
    }

    pub(crate) fn multiple(&self) -> bool {
        self.multiple
    }

    pub(crate) fn set_items(&mut self, items: Vec<KitTreeItem>, tree_items: Vec<TreeItem>) {
        self.items = items;
        self.tree_items = tree_items;
    }
}

pub(crate) fn parse_items(node: &NodeDesc) -> Result<Vec<KitTreeItem>, ConvertError> {
    let value = match node.props.get("items") {
        Some(value) => value,
        None => {
            return Err(ConvertError::new(&node.path, "items", "Tree requires an `items` array"));
        }
    };
    let Some(items) = value.as_array() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "items",
            "an array of tree item objects",
            value,
        ));
    };
    let mut seen = HashSet::new();
    let mut parsed = Vec::with_capacity(items.len());
    for item in items {
        parsed.push(parse_item(node, item, &mut seen)?);
    }
    Ok(parsed)
}

fn parse_item(node: &NodeDesc, value: &Value, seen: &mut HashSet<String>) -> Result<KitTreeItem, ConvertError> {
    let Some(object) = value.as_object() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "items",
            "a tree item object",
            value,
        ));
    };
    let id = match object.get("id") {
        Some(Value::String(id)) if !id.is_empty() => id.clone(),
        Some(other) => {
            return Err(ConvertError::wrong_type(
                &node.path,
                "items",
                "a non-empty item id string",
                other,
            ));
        }
        None => {
            return Err(ConvertError::new(&node.path, "items", "a tree item requires `id`"));
        }
    };
    if !seen.insert(id.clone()) {
        return Err(ConvertError::new(
            &node.path,
            "items",
            format!("duplicate tree item id `{id}`"),
        ));
    }
    let label = match object.get("label") {
        None | Some(Value::Null) => id.clone(),
        Some(Value::String(label)) => label.clone(),
        Some(other) => {
            return Err(ConvertError::wrong_type(
                &node.path,
                "items",
                "an item label string",
                other,
            ));
        }
    };
    let flag = |key: &str| -> Result<bool, ConvertError> {
        match object.get(key) {
            None | Some(Value::Null) => Ok(false),
            Some(Value::Bool(flag)) => Ok(*flag),
            Some(other) => Err(ConvertError::wrong_type(
                &node.path,
                "items",
                "a boolean item flag",
                other,
            )),
        }
    };
    let expanded = flag("expanded")?;
    let disabled = flag("disabled")?;
    let folder = flag("folder")?;
    let mut children = Vec::new();
    if let Some(value) = object.get("children")
        && !value.is_null()
    {
        let Some(array) = value.as_array() else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "items",
                "an array of child items",
                value,
            ));
        };
        for child in array {
            children.push(parse_item(node, child, seen)?);
        }
    }
    Ok(KitTreeItem {
        id,
        label,
        expanded,
        disabled,
        folder,
        children,
    })
}

pub(crate) fn parse_selection(node: &NodeDesc) -> Result<KitTreeSelection, ConvertError> {
    match node.props.get("selected") {
        None => Ok(KitTreeSelection::Absent),
        Some(Value::Null) => Ok(KitTreeSelection::Clear),
        Some(Value::String(id)) if !id.is_empty() => Ok(KitTreeSelection::Item(id.clone())),
        Some(other) => Err(ConvertError::wrong_type(
            &node.path,
            "selected",
            "an item id string or null",
            other,
        )),
    }
}

pub(crate) fn contains_id(items: &[KitTreeItem], id: &str) -> bool {
    for item in items {
        if item.id == id || contains_id(&item.children, id) {
            return true;
        }
    }
    false
}

pub(crate) fn tree_items(items: &[KitTreeItem]) -> Vec<TreeItem> {
    items.iter().map(KitTreeItem::to_tree_item).collect()
}

pub(crate) fn find_item<'a>(items: &'a [TreeItem], id: &str) -> Option<&'a TreeItem> {
    for item in items {
        if item.id == id {
            return Some(item);
        }
        if let Some(found) = find_item(&item.children, id) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn selection_ids(state: &TreeState) -> (Option<String>, Vec<String>) {
    let ids: Vec<String> = state
        .selected_indices()
        .into_iter()
        .filter_map(|ix| state.entry(ix).map(|entry| entry.item().id.to_string()))
        .collect();
    let primary = state.selected_item().map(|item| item.id.to_string());
    (primary, ids)
}

pub(crate) fn replace_items(state: &Entity<TreeState>, items: &[TreeItem], cx: &mut App) {
    state.update(cx, |state, cx| state.set_items(items.to_vec(), cx));
}

pub(crate) fn select_item(state: &Entity<TreeState>, item: Option<&TreeItem>, cx: &mut App) {
    state.update(cx, |state, cx| state.set_selected_item(item, cx));
}

/// Create the tree state, its event entity and the subscriptions to expansion
/// and selection changes.
pub(crate) fn create_slot(
    shared: Shared,
    window_id: u64,
    spec: &KitTreeSpec,
    window: &mut Window,
    cx: &mut App,
) -> KitTreeSlot {
    let initial_id = match &spec.selection {
        KitTreeSelection::Item(id) => Some(id.clone()),
        KitTreeSelection::Clear => None,
        KitTreeSelection::Absent => spec.default_selected.clone(),
    };
    let events = cx.new(|_| KitTreeEvents {
        shared,
        window_id,
        select_handler: spec.select_handler,
        toggle_handler: spec.toggle_handler,
        last_id: initial_id.clone(),
        last_ids: initial_id.iter().cloned().collect(),
    });
    let items = spec.items.clone();
    let tree_items = tree_items(&items);
    let multiple = spec.multiple;
    let state = cx.new(|cx| TreeState::new(cx).multiple(multiple).items(tree_items.clone()));
    if let Some(item) = initial_id.as_deref().and_then(|id| find_item(&tree_items, id)) {
        select_item(&state, Some(item), cx);
    }
    let _tree_subscription = events.update(cx, |_this, cx| {
        cx.subscribe_in(
            &state,
            window,
            |this: &mut KitTreeEvents, _state, event, _window, cx| {
                let (id, expanded) = match event {
                    TreeEvent::Expanded(id) => (id.clone(), true),
                    TreeEvent::Collapsed(id) => (id.clone(), false),
                };
                let Some(handler_id) = this.toggle_handler else {
                    return;
                };
                let payload = serde_json::json!({
                    "id": id.to_string(),
                    "expanded": expanded,
                })
                .to_string();
                this.shared.dispatch(this.window_id, handler_id, &payload, cx);
            },
        )
    });
    let _observe_subscription = events.update(cx, |_this, cx| {
        cx.observe_in(&state, window, |this: &mut KitTreeEvents, state, _window, cx| {
            let (primary, ids) = selection_ids(state.read(cx));
            if primary == this.last_id && ids == this.last_ids {
                return;
            }
            this.last_id = primary.clone();
            this.last_ids = ids.clone();
            let Some(handler_id) = this.select_handler else {
                return;
            };
            let payload = serde_json::json!({
                "id": primary,
                "ids": ids,
            })
            .to_string();
            this.shared.dispatch(this.window_id, handler_id, &payload, cx);
        })
    });
    KitTreeSlot {
        state,
        events,
        items,
        tree_items,
        multiple,
        _tree_subscription,
        _observe_subscription,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_tree(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Tree", &["items", "selected", "defaultSelected", "multiple"])?;
    let items = parse_items(node)?;
    let selection = parse_selection(node)?;
    let default_selected = string_prop(node, "defaultSelected")?;
    if !matches!(selection, KitTreeSelection::Absent) && default_selected.is_some() {
        return Err(ConvertError::new(
            &node.path,
            "selected",
            "Tree cannot set both `selected` and `defaultSelected`",
        ));
    }
    if let KitTreeSelection::Item(id) = &selection
        && !contains_id(&items, id)
    {
        return Err(ConvertError::new(
            &node.path,
            "selected",
            format!("selected item `{id}` is not in `items`"),
        ));
    }
    if let Some(id) = &default_selected
        && !contains_id(&items, id)
    {
        return Err(ConvertError::new(
            &node.path,
            "defaultSelected",
            format!("defaultSelected item `{id}` is not in `items`"),
        ));
    }
    let multiple = bool_prop(node, "multiple")?.unwrap_or(false);
    let spec = KitTreeSpec {
        items,
        selection,
        default_selected,
        multiple,
        select_handler: node.events.get("select").copied(),
        toggle_handler: node.events.get("toggle").copied(),
    };
    let state = shared.kit_tree_for(window_id, &node.id, spec, window, cx);
    let tree_element = gpui_component::tree::tree(&state, |_ix, entry, _selected, _window, _cx| {
        ListItem::new(entry.item().id.clone())
            .h(px(24.0))
            .child(entry.item().label.clone())
    });
    let mut container = gpui::div().w_full().h(px(200.0)).child(tree_element);
    container.style().refine(&style);
    let mut decoration = node.clone();
    decoration.events.remove("select");
    decoration.events.remove("toggle");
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
            "id": "tree",
            "props": props,
        })) {
            Ok(node) => node,
            Err(error) => panic!("fixture: {error}"),
        }
    }

    #[test]
    fn parses_items_and_rejects_invalid_trees() {
        let tree = node(serde_json::json!({
            "component": "Tree",
            "items": [
                { "id": "src", "label": "src", "expanded": true, "children": [{ "id": "main" }] },
                { "id": "readme", "disabled": true },
            ],
            "selected": "main",
        }));
        let items = parse_items(&tree).expect("items");
        assert_eq!(items[0].children[0].label, "main");
        assert!(items[0].expanded);
        assert!(items[1].disabled);
        assert!(contains_id(&items, "main"));
        assert!(matches!(parse_selection(&tree).expect("selection"), KitTreeSelection::Item(id) if id == "main"));

        let duplicate = node(serde_json::json!({
            "component": "Tree",
            "items": [
                { "id": "a" },
                { "id": "a" },
            ],
        }));
        assert!(
            parse_items(&duplicate)
                .expect_err("duplicate id")
                .message
                .contains("duplicate tree item id")
        );

        let missing = node(serde_json::json!({ "component": "Tree", "items": [{ "label": "no id" }] }));
        assert!(parse_items(&missing).expect_err("missing id").message.contains("`id`"));

        let bad_children = node(serde_json::json!({
            "component": "Tree",
            "items": [{ "id": "a", "children": "nope" }],
        }));
        assert!(
            parse_items(&bad_children)
                .expect_err("bad children")
                .message
                .contains("expected")
        );

        let bad_selection = node(serde_json::json!({
            "component": "Tree",
            "items": [],
            "selected": 5,
        }));
        assert!(
            parse_selection(&bad_selection)
                .expect_err("bad selection")
                .message
                .contains("expected")
        );
    }
}
