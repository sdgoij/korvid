//! GPUI input handler for the DOM editor (ADR 030 phase 3 slice 2).
//!
//! [`DomEditorInput`] is the `EntityInputHandler` the DOM root registers with
//! `Window::handle_input` while an editable element is focused. It owns no
//! text: every method forwards to the host editor model in `DomHost` through
//! [`Shared`], so typing, IME composition, selection reporting, IME candidate
//! bounds and hit testing all read and mutate one model.

use std::ops::Range;

use gpui::{
    Bounds, Context, EntityInputHandler, Pixels, Point, UTF16Selection, Window, point, px, size as element_size,
};
use web::{byte_to_utf16, utf16_to_byte};

use crate::dom_view::DOM_ROOT_FOCUS_ID;
use crate::host::Shared;

/// The GPUI entity that forwards `EntityInputHandler` calls to the host's
/// attached editor.
pub(crate) struct DomEditorInput {
    shared: Shared,
    window_id: u64,
}

impl DomEditorInput {
    pub(crate) fn new(shared: Shared, window_id: u64) -> Self {
        Self { shared, window_id }
    }

    fn notify_changed(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus_handle = self.shared.focus_handle_for(self.window_id, DOM_ROOT_FOCUS_ID, cx);
        window.notify_text_input_changed(&focus_handle);
        window.refresh();
    }
}

impl EntityInputHandler for DomEditorInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let state = self.shared.dom_editor_state()?;
        let start = utf16_to_byte(&state.text, range_utf16.start);
        let end = utf16_to_byte(&state.text, range_utf16.end).max(start);
        *adjusted_range = Some(byte_to_utf16(&state.text, start)..byte_to_utf16(&state.text, end));
        Some(state.text[start..end].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let state = self.shared.dom_editor_state()?;
        Some(UTF16Selection {
            range: state.selection,
            reversed: state.reversed,
        })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.shared.dom_editor_state().and_then(|state| state.marked)
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shared.dom_editor_unmark(cx) {
            window.refresh();
        }
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shared.dom_editor_replace_text(replacement_range, text, cx) {
            self.notify_changed(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .shared
            .dom_editor_replace_and_mark(range_utf16, new_text, new_selected_range, cx)
        {
            self.notify_changed(window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let geometry = self.shared.dom_editor_geometry()?;
        let start = utf16_to_byte(&geometry.text, range_utf16.start);
        let end = utf16_to_byte(&geometry.text, range_utf16.end).max(start);
        let (x, y, width, height) = if start == end {
            let (x, y, height) = geometry.layout.caret_rect(start);
            (x, y, 1.0, height)
        } else {
            let rects = geometry.layout.range_rects(start..end);
            match (rects.first(), rects.last()) {
                (Some(first), Some(last)) => (
                    first.x,
                    first.y,
                    (last.right() - first.x).max(1.0),
                    (last.bottom() - first.y).max(1.0),
                ),
                _ => {
                    let (x, y, height) = geometry.layout.caret_rect(start);
                    (x, y, 1.0, height)
                }
            }
        };
        Some(Bounds {
            origin: point(element_bounds.origin.x + px(x), element_bounds.origin.y + px(y)),
            size: element_size(px(width), px(height)),
        })
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let geometry = self.shared.dom_editor_geometry()?;
        let (origin_x, origin_y) = self.shared.dom_window_origin(self.window_id).unwrap_or((0.0, 0.0));
        let local_x = f32::from(point.x) - origin_x - geometry.content.x;
        let local_y = f32::from(point.y) - origin_y - geometry.content.y;
        let byte = geometry.layout.byte_for_point(local_x, local_y);
        Some(byte_to_utf16(&geometry.text, byte))
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, _window: &mut Window, cx: &mut Context<Self>) {
        self.shared.dom_editor_select(range_utf16, cx);
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.shared.dom_editor_state()?.length)
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        self.shared.dom_editor_state().is_some()
    }
}
