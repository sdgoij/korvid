//! Stateful kit selectors (Select, Combobox): gpui-component states backed by
//! a small searchable delegate built from JS option objects. States are
//! retained in `HostState` keyed by element id and carried across development
//! realm reloads like the kit text fields.

use gpui::{App, AppContext as _, Entity, SharedString, Subscription, Window};
use gpui_component::IndexPath;
use gpui_component::combobox::{ComboboxEvent, ComboboxState};
use gpui_component::searchable_list::{SearchableListDelegate as _, SearchableListItem, SearchableVec};
use gpui_component::select::{SelectEvent, SelectState};

use crate::host::Shared;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KitSelectKind {
    Select,
    Combobox,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KitOption {
    pub(crate) value: String,
    pub(crate) label: String,
    pub(crate) disabled: bool,
}

#[derive(Clone)]
pub(crate) struct KitSelectItem {
    value: SharedString,
    title: SharedString,
    disabled: bool,
}

impl SearchableListItem for KitSelectItem {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &SharedString {
        &self.value
    }

    fn disabled(&self) -> bool {
        self.disabled
    }
}

pub(crate) type KitSelectDelegate = SearchableVec<KitSelectItem>;

pub(crate) struct KitSelectSpec {
    pub(crate) kind: KitSelectKind,
    pub(crate) options: Vec<KitOption>,
    pub(crate) value: Option<String>,
    pub(crate) searchable: bool,
    pub(crate) change_handler: Option<u64>,
}

#[derive(Clone)]
pub(crate) enum KitSelectHandle {
    Select(Entity<SelectState<KitSelectDelegate>>),
    Combobox(Entity<ComboboxState<KitSelectDelegate>>),
}

impl KitSelectHandle {
    pub(crate) fn kind(&self) -> KitSelectKind {
        match self {
            Self::Select(_) => KitSelectKind::Select,
            Self::Combobox(_) => KitSelectKind::Combobox,
        }
    }
}

pub(crate) struct KitSelectEvents {
    shared: Shared,
    window_id: u64,
    change_handler: Option<u64>,
}

impl KitSelectEvents {
    pub(crate) fn set_change_handler(&mut self, handler: Option<u64>) {
        self.change_handler = handler;
    }

    fn dispatch_change(&self, value: Option<SharedString>, cx: &mut App) {
        let Some(handler_id) = self.change_handler else {
            return;
        };
        let payload = serde_json::json!({ "value": value.map(|value| value.to_string()) }).to_string();
        self.shared.dispatch(self.window_id, handler_id, &payload, cx);
    }
}

pub(crate) struct KitSelectSlot {
    handle: KitSelectHandle,
    events: Entity<KitSelectEvents>,
    options: Vec<KitOption>,
    searchable: bool,
    _subscription: Subscription,
}

impl KitSelectSlot {
    pub(crate) fn handle(&self) -> KitSelectHandle {
        self.handle.clone()
    }

    pub(crate) fn events(&self) -> Entity<KitSelectEvents> {
        self.events.clone()
    }

    pub(crate) fn options(&self) -> &[KitOption] {
        &self.options
    }

    pub(crate) fn set_options(&mut self, options: Vec<KitOption>) {
        self.options = options;
    }

    pub(crate) fn kind(&self) -> KitSelectKind {
        self.handle.kind()
    }

    pub(crate) fn searchable(&self) -> bool {
        self.searchable
    }
}

fn delegate_from_options(options: &[KitOption]) -> KitSelectDelegate {
    SearchableVec::new(
        options
            .iter()
            .map(|option| KitSelectItem {
                value: SharedString::from(option.value.clone()),
                title: SharedString::from(option.label.clone()),
                disabled: option.disabled,
            })
            .collect::<Vec<_>>(),
    )
}

pub(crate) fn create_slot(
    shared: Shared,
    window_id: u64,
    spec: &KitSelectSpec,
    window: &mut Window,
    cx: &mut App,
) -> KitSelectSlot {
    let events = cx.new(|_| KitSelectEvents {
        shared,
        window_id,
        change_handler: spec.change_handler,
    });
    let delegate = delegate_from_options(&spec.options);
    let selected = spec.value.as_ref().map(|value| SharedString::from(value.clone()));
    let (handle, subscription) = match spec.kind {
        KitSelectKind::Select => {
            let selected_index = selected.as_ref().and_then(|value| delegate.position(value));
            let searchable = spec.searchable;
            let state = cx.new(|cx| SelectState::new(delegate, selected_index, window, cx).searchable(searchable));
            let subscription = subscribe_select(&events, &state, window, cx);
            (KitSelectHandle::Select(state), subscription)
        }
        KitSelectKind::Combobox => {
            let selected_indices: Vec<IndexPath> =
                selected.iter().filter_map(|value| delegate.position(value)).collect();
            let searchable = spec.searchable;
            let state = cx.new(|cx| ComboboxState::new(delegate, selected_indices, window, cx).searchable(searchable));
            let subscription = subscribe_combobox(&events, &state, window, cx);
            (KitSelectHandle::Combobox(state), subscription)
        }
    };
    KitSelectSlot {
        handle,
        events,
        options: spec.options.clone(),
        searchable: spec.searchable,
        _subscription: subscription,
    }
}

fn subscribe_select(
    events: &Entity<KitSelectEvents>,
    state: &Entity<SelectState<KitSelectDelegate>>,
    window: &mut Window,
    cx: &mut App,
) -> Subscription {
    events.update(cx, |_this, cx| {
        cx.subscribe_in(
            state,
            window,
            |this: &mut KitSelectEvents, _state, event, _window, cx| match event {
                SelectEvent::Confirm(value) => this.dispatch_change(value.clone(), cx),
            },
        )
    })
}

fn subscribe_combobox(
    events: &Entity<KitSelectEvents>,
    state: &Entity<ComboboxState<KitSelectDelegate>>,
    window: &mut Window,
    cx: &mut App,
) -> Subscription {
    events.update(cx, |_this, cx| {
        cx.subscribe_in(
            state,
            window,
            |this: &mut KitSelectEvents, _state, event, _window, cx| match event {
                ComboboxEvent::Change(values) => this.dispatch_change(values.first().cloned(), cx),
                ComboboxEvent::Confirm(_) => {}
            },
        )
    })
}

/// Replace the item list of an existing selector state without recreating it,
/// so the open popup and focus survive.
pub(crate) fn sync_options(handle: &KitSelectHandle, options: &[KitOption], window: &mut Window, cx: &mut App) {
    match handle {
        KitSelectHandle::Select(state) => {
            let delegate = delegate_from_options(options);
            state.update(cx, |state, cx| state.set_items(delegate, window, cx));
        }
        KitSelectHandle::Combobox(state) => {
            let delegate = delegate_from_options(options);
            state.update(cx, |state, cx| state.set_items(delegate, window, cx));
        }
    }
}

/// Apply the controlled `value` prop to the selector state when it differs
/// from the committed selection.
pub(crate) fn sync_value(handle: &KitSelectHandle, value: Option<&str>, window: &mut Window, cx: &mut App) {
    match handle {
        KitSelectHandle::Select(state) => {
            let desired = value.map(SharedString::from);
            let current = state.read(cx).selected_value().cloned();
            if current != desired {
                state.update(cx, |state, cx| match desired {
                    Some(value) => state.set_selected_value(&value, window, cx),
                    None => state.set_selected_index(None, window, cx),
                });
            }
        }
        KitSelectHandle::Combobox(state) => {
            let desired: Vec<SharedString> = value.map(|value| vec![SharedString::from(value)]).unwrap_or_default();
            let current = state.read(cx).selected_values();
            if current != desired {
                state.update(cx, |state, cx| state.set_selected_values(&desired, window, cx));
            }
        }
    }
}
