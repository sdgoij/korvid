//! The stateful kit `Grid` component: a `GridLayoutState` entity plus its
//! change subscription, retained in `HostState` keyed by element id and
//! carried across development realm reloads.

use gpui::{App, AppContext as _, Entity, Subscription, Window};
use gpui_base::grid_layout::{GridArea, GridLayoutEvent, GridLayoutState};

use crate::host::Shared;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct KitGridArea {
    pub(crate) id: String,
    pub(crate) col: usize,
    pub(crate) row: usize,
    pub(crate) col_span: usize,
    pub(crate) row_span: usize,
    pub(crate) locked: bool,
}

impl KitGridArea {
    pub(crate) fn to_area(&self) -> GridArea {
        GridArea::new(self.id.clone())
            .col(self.col)
            .row(self.row)
            .col_span(self.col_span)
            .row_span(self.row_span)
            .locked(self.locked)
    }

    pub(crate) fn from_area(area: &GridArea) -> Self {
        Self {
            id: area.id.to_string(),
            col: area.col,
            row: area.row,
            col_span: area.col_span,
            row_span: area.row_span,
            locked: area.locked,
        }
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "col": self.col,
            "row": self.row,
            "colSpan": self.col_span,
            "rowSpan": self.row_span,
            "locked": self.locked,
        })
    }
}

pub(crate) struct KitGridSpec {
    pub(crate) columns: usize,
    pub(crate) draggable: bool,
    pub(crate) resizable: bool,
    pub(crate) areas: Vec<KitGridArea>,
    pub(crate) change_handler: Option<u64>,
}

pub(crate) struct KitGridEvents {
    shared: Shared,
    window_id: u64,
    change_handler: Option<u64>,
}

impl KitGridEvents {
    pub(crate) fn set_change_handler(&mut self, handler: Option<u64>) {
        self.change_handler = handler;
    }
}

pub(crate) struct KitGridSlot {
    state: Entity<GridLayoutState>,
    events: Entity<KitGridEvents>,
    applied_areas: Vec<KitGridArea>,
    columns: usize,
    draggable: bool,
    resizable: bool,
    _subscription: Subscription,
}

impl KitGridSlot {
    pub(crate) fn state(&self) -> Entity<GridLayoutState> {
        self.state.clone()
    }

    pub(crate) fn events(&self) -> Entity<KitGridEvents> {
        self.events.clone()
    }

    pub(crate) fn applied_areas(&self) -> &[KitGridArea] {
        &self.applied_areas
    }

    pub(crate) fn columns(&self) -> usize {
        self.columns
    }

    pub(crate) fn draggable(&self) -> bool {
        self.draggable
    }

    pub(crate) fn resizable(&self) -> bool {
        self.resizable
    }

    pub(crate) fn update_meta(&mut self, spec: &KitGridSpec) {
        self.applied_areas = spec.areas.clone();
        self.columns = spec.columns;
        self.draggable = spec.draggable;
        self.resizable = spec.resizable;
    }
}

pub(crate) fn create_slot(
    shared: Shared,
    window_id: u64,
    spec: &KitGridSpec,
    window: &mut Window,
    cx: &mut App,
) -> KitGridSlot {
    let events = cx.new(|_| KitGridEvents {
        shared,
        window_id,
        change_handler: spec.change_handler,
    });
    let areas: Vec<GridArea> = spec.areas.iter().map(KitGridArea::to_area).collect();
    let columns = spec.columns;
    let draggable = spec.draggable;
    let resizable = spec.resizable;
    let state = cx.new(|cx| {
        GridLayoutState::new(cx)
            .cols(columns)
            .draggable(draggable)
            .resizable(resizable)
            .default_areas(areas)
    });
    let subscription = events.update(cx, |_this, cx| {
        cx.subscribe_in(
            &state,
            window,
            |this: &mut KitGridEvents, _state, event, _window, cx| {
                if let GridLayoutEvent::Change(areas) = event {
                    let Some(handler_id) = this.change_handler else {
                        return;
                    };
                    let areas: Vec<serde_json::Value> = areas
                        .iter()
                        .map(|area| KitGridArea::from_area(area).to_json())
                        .collect();
                    let payload = serde_json::json!({ "areas": areas }).to_string();
                    this.shared.dispatch(this.window_id, handler_id, &payload, cx);
                }
            },
        )
    });
    KitGridSlot {
        state,
        events,
        applied_areas: spec.areas.clone(),
        columns: spec.columns,
        draggable: spec.draggable,
        resizable: spec.resizable,
        _subscription: subscription,
    }
}
