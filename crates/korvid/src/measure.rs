//! Records the laid-out bounds of converted elements so JS refs and
//! `window.elementBounds`/`window.measure` can query them.

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement, LayoutId, Pixels,
    Window,
};

use crate::host::Shared;

/// A transparent element wrapper that reports the bounds GPUI assigned to its
/// inner element during prepaint.
pub(crate) struct MeasuredElement {
    inner: AnyElement,
    shared: Shared,
    window_id: u64,
    element_id: String,
}

pub(crate) fn wrap(inner: AnyElement, shared: &Shared, window_id: u64, element_id: String) -> AnyElement {
    MeasuredElement {
        inner,
        shared: shared.clone(),
        window_id,
        element_id,
    }
    .into_any_element()
}

impl Element for MeasuredElement {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        (
            Element::request_layout(&mut self.inner, id, inspector_id, window, cx).0,
            (),
        )
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.shared
            .record_element_bounds(self.window_id, &self.element_id, bounds);
        Element::prepaint(&mut self.inner, id, inspector_id, bounds, request_layout, window, cx);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        Element::paint(
            &mut self.inner,
            id,
            inspector_id,
            bounds,
            request_layout,
            prepaint,
            window,
            cx,
        );
    }
}
