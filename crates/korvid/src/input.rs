//! Native single-line text input: the editing model, the GPUI entity that
//! implements `EntityInputHandler` (IME, clipboard and selection) and the
//! element that paints the text, selection and caret.

use std::cell::RefCell;
use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, DefiniteLength, Element, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, GlobalElementId, Hsla, InspectorElementId, KeyDownEvent, LayoutId, Length, Pixels,
    Point, ShapedLine, SharedString, Style, TextAlign, UTF16Selection, Window, fill, point, px, size as element_size,
};

use crate::host::Shared;

/// The selection highlight colour in the theme-less v1 input.
fn selection_color() -> Hsla {
    Hsla {
        h: 0.6,
        s: 0.85,
        l: 0.55,
        a: 0.35,
    }
}

fn faded(color: Hsla) -> Hsla {
    Hsla {
        a: color.a * 0.5,
        ..color
    }
}

/// Remove the characters a single-line field cannot contain.
fn sanitize_text(text: &str) -> String {
    text.chars()
        .filter(|character| !matches!(character, '\n' | '\r'))
        .collect()
}

fn snap_to_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

fn char_prev(text: &str, byte: usize) -> usize {
    let byte = snap_to_boundary(text, byte);
    text[..byte].char_indices().next_back().map_or(0, |(index, _)| index)
}

fn char_next(text: &str, byte: usize) -> usize {
    let byte = snap_to_boundary(text, byte);
    text[byte..]
        .chars()
        .next()
        .map_or(text.len(), |character| byte + character.len_utf8())
}

/// Convert a UTF-16 code-unit offset to a byte offset at or before it.
fn utf16_to_byte(text: &str, units: usize) -> usize {
    let mut seen = 0usize;
    for (byte, character) in text.char_indices() {
        if seen + character.len_utf16() > units {
            return byte;
        }
        seen += character.len_utf16();
    }
    text.len()
}

/// Convert a byte offset to a UTF-16 code-unit offset.
fn byte_to_utf16(text: &str, byte: usize) -> usize {
    let byte = snap_to_boundary(text, byte);
    text[..byte].encode_utf16().count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaretMove {
    Left,
    Right,
    Home,
    End,
}

/// The pure editing state of a single-line input: text plus the anchor and
/// caret (byte offsets, the selection runs between them). Offsets crossing
/// the GPUI boundary are UTF-16 code units, matching `EntityInputHandler`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InputModel {
    text: String,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
}

impl InputModel {
    fn new(initial: &str) -> Self {
        let text = sanitize_text(initial);
        let end = text.len();
        Self {
            text,
            anchor: end,
            caret: end,
            marked: None,
        }
    }

    fn text(&self) -> &str {
        &self.text
    }

    fn caret(&self) -> usize {
        self.caret
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn selection_utf16(&self) -> (Range<usize>, bool) {
        let range = self.selection();
        (
            byte_to_utf16(&self.text, range.start)..byte_to_utf16(&self.text, range.end),
            self.caret < self.anchor,
        )
    }

    fn marked_utf16(&self) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|range| byte_to_utf16(&self.text, range.start)..byte_to_utf16(&self.text, range.end))
    }

    fn length_utf16(&self) -> usize {
        self.text.encode_utf16().count()
    }

    fn text_for_utf16_range(&self, range: Range<usize>) -> String {
        let start = utf16_to_byte(&self.text, range.start);
        let end = utf16_to_byte(&self.text, range.end).max(start);
        self.text[start..end].to_owned()
    }

    fn clamp_selection(&mut self) {
        self.anchor = snap_to_boundary(&self.text, self.anchor);
        self.caret = snap_to_boundary(&self.text, self.caret);
        self.marked = None;
    }

    /// Set the text (controlled updates). Returns whether it changed.
    fn set_text(&mut self, value: &str) -> bool {
        let text = sanitize_text(value);
        if text == self.text {
            return false;
        }
        self.text = text;
        self.clamp_selection();
        true
    }

    /// Replace `range` with `replacement`; returns the inserted byte range.
    fn replace_byte_range(&mut self, range: Range<usize>, replacement: &str) -> Range<usize> {
        let start = snap_to_boundary(&self.text, range.start);
        let end = snap_to_boundary(&self.text, range.end).max(start);
        let clean = sanitize_text(replacement);
        let inserted_end = start + clean.len();
        let mut next = String::with_capacity(self.text.len() - (end - start) + clean.len());
        next.push_str(&self.text[..start]);
        next.push_str(&clean);
        next.push_str(&self.text[end..]);
        self.text = next;
        self.anchor = inserted_end;
        self.caret = inserted_end;
        self.marked = None;
        start..inserted_end
    }

    fn resolve_utf16_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        match range {
            Some(range) => {
                let start = utf16_to_byte(&self.text, range.start);
                let end = utf16_to_byte(&self.text, range.end).max(start);
                start..end
            }
            None => self.marked.clone().unwrap_or_else(|| self.selection()),
        }
    }

    /// Replace a UTF-16 range (or the selection/marked range) with `text`.
    fn replace_utf16_range(&mut self, range: Option<Range<usize>>, text: &str) -> (Range<usize>, bool) {
        let before_text = self.text.clone();
        let before_selection = self.selection_utf16().0;
        let target = self.resolve_utf16_range(range);
        let inserted = self.replace_byte_range(target, text);
        let changed = self.text != before_text || self.selection_utf16().0 != before_selection;
        (inserted, changed)
    }

    /// Replace a range and mark the inserted text as an IME composition.
    fn replace_and_mark_utf16(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
    ) -> bool {
        let before_text = self.text.clone();
        let before_selection = self.selection_utf16().0;
        let target = self.resolve_utf16_range(range);
        let inserted = self.replace_byte_range(target, new_text);
        match new_selected_range {
            Some(selected) => {
                let clean = sanitize_text(new_text);
                let start = inserted.start + utf16_to_byte(&clean, selected.start);
                let end = inserted.start + utf16_to_byte(&clean, selected.end).max(start);
                self.anchor = snap_to_boundary(&self.text, start);
                self.caret = snap_to_boundary(&self.text, end);
            }
            None => {
                self.anchor = inserted.end;
                self.caret = inserted.end;
            }
        }
        self.marked = if new_text.is_empty() { None } else { Some(inserted) };
        self.text != before_text || self.selection_utf16().0 != before_selection
    }

    fn unmark(&mut self) {
        self.marked = None;
    }

    fn select_all(&mut self) -> bool {
        let changed = self.anchor != 0 || self.caret != self.text.len();
        self.anchor = 0;
        self.caret = self.text.len();
        changed
    }

    fn set_selection_utf16(&mut self, range: Range<usize>) -> bool {
        let before = self.selection_utf16();
        let start = utf16_to_byte(&self.text, range.start);
        let end = utf16_to_byte(&self.text, range.end).max(start);
        self.anchor = start;
        self.caret = end;
        let (after_range, reversed) = self.selection_utf16();
        after_range != before.0 || reversed != before.1
    }

    fn set_caret_byte(&mut self, byte: usize, extend: bool) -> bool {
        let before = (self.anchor, self.caret);
        let byte = snap_to_boundary(&self.text, byte);
        self.caret = byte;
        if !extend {
            self.anchor = byte;
        }
        self.marked = None;
        (self.anchor, self.caret) != before
    }

    fn insert(&mut self, text: &str) -> bool {
        let range = self.selection();
        if range.is_empty() && sanitize_text(text).is_empty() {
            return false;
        }
        self.replace_byte_range(range, text);
        true
    }

    fn delete_selection(&mut self) -> bool {
        let range = self.selection();
        if range.is_empty() {
            return false;
        }
        self.replace_byte_range(range, "");
        true
    }

    fn backspace(&mut self) -> bool {
        let range = self.selection();
        if !range.is_empty() {
            return self.delete_selection();
        }
        if self.caret == 0 {
            return false;
        }
        let start = char_prev(&self.text, self.caret);
        let range = start..self.caret;
        self.replace_byte_range(range, "");
        true
    }

    fn delete_forward(&mut self) -> bool {
        let range = self.selection();
        if !range.is_empty() {
            return self.delete_selection();
        }
        if self.caret >= self.text.len() {
            return false;
        }
        let end = char_next(&self.text, self.caret);
        self.replace_byte_range(self.caret..end, "");
        true
    }

    fn move_caret(&mut self, movement: CaretMove, extend: bool) -> bool {
        let before = (self.anchor, self.caret);
        let selection = self.selection();
        if !extend && !selection.is_empty() && matches!(movement, CaretMove::Left | CaretMove::Right) {
            let target = match movement {
                CaretMove::Left => selection.start,
                CaretMove::Right => selection.end,
                _ => self.caret,
            };
            self.anchor = target;
            self.caret = target;
            self.marked = None;
            return true;
        }
        self.caret = match movement {
            CaretMove::Left => char_prev(&self.text, self.caret),
            CaretMove::Right => char_next(&self.text, self.caret),
            CaretMove::Home => 0,
            CaretMove::End => self.text.len(),
        };
        if !extend {
            self.anchor = self.caret;
        }
        self.marked = None;
        (self.anchor, self.caret) != before
    }
}

/// The fields an `input` descriptor supplies for one render.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct InputSpec {
    pub(crate) value: Option<String>,
    pub(crate) default_value: Option<String>,
    pub(crate) placeholder: String,
    pub(crate) disabled: bool,
    pub(crate) input_handler: Option<u64>,
    pub(crate) submit_handler: Option<u64>,
}

struct InputSnap {
    line: ShapedLine,
    line_height: Pixels,
    bounds: Bounds<Pixels>,
    scroll_x: Pixels,
}

pub(crate) struct TextInputState {
    model: InputModel,
    placeholder: SharedString,
    disabled: bool,
    input_handler: Option<u64>,
    submit_handler: Option<u64>,
    shared: Shared,
    window_id: u64,
    focus_handle: FocusHandle,
    last_layout: RefCell<Option<InputSnap>>,
}

impl TextInputState {
    pub(crate) fn new(shared: Shared, window_id: u64, focus_handle: FocusHandle, spec: InputSpec) -> Self {
        let initial = spec.value.as_deref().or(spec.default_value.as_deref()).unwrap_or("");
        Self {
            model: InputModel::new(initial),
            placeholder: SharedString::from(spec.placeholder),
            disabled: spec.disabled,
            input_handler: spec.input_handler,
            submit_handler: spec.submit_handler,
            shared,
            window_id,
            focus_handle,
            last_layout: RefCell::new(None),
        }
    }

    /// Refresh the mutable props from the latest descriptor. A controlled
    /// `value` replaces the text (and clamps the selection); an uncontrolled
    /// input keeps what the user typed.
    pub(crate) fn sync(&mut self, spec: InputSpec, window: &mut Window) {
        self.placeholder = SharedString::from(spec.placeholder);
        self.disabled = spec.disabled;
        self.input_handler = spec.input_handler;
        self.submit_handler = spec.submit_handler;
        if let Some(value) = spec.value
            && self.model.set_text(&value)
        {
            window.notify_text_input_changed(&self.focus_handle);
        }
    }

    /// The current text, for the accessible value of the input wrapper.
    pub(crate) fn text(&self) -> &str {
        self.model.text()
    }

    fn payload(&self) -> String {
        let (range, _) = self.model.selection_utf16();
        serde_json::json!({
            "value": self.model.text(),
            "selection": { "start": range.start, "end": range.end },
        })
        .to_string()
    }

    fn emit(&self, handler: Option<u64>, cx: &mut Context<Self>) {
        let Some(handler_id) = handler else {
            return;
        };
        let payload = self.payload();
        self.shared.dispatch(self.window_id, handler_id, &payload, cx);
    }

    fn after_edit(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.emit(self.input_handler, cx);
        window.notify_text_input_changed(&self.focus_handle);
        window.refresh();
    }

    fn after_selection(&self, window: &mut Window) {
        window.notify_text_selection_changed(&self.focus_handle);
        window.refresh();
    }

    fn copy_selection(&self, cx: &mut Context<Self>) -> bool {
        let range = self.model.selection();
        if range.is_empty() {
            return false;
        }
        let text = self.model.text()[range].to_owned();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        true
    }

    pub(crate) fn place_caret(&mut self, position: Point<Pixels>, window: &mut Window) -> bool {
        let snapshot = self
            .last_layout
            .borrow()
            .as_ref()
            .map(|snap| (snap.line.clone(), snap.bounds, snap.scroll_x));
        let Some((line, bounds, scroll_x)) = snapshot else {
            return false;
        };
        let local_x = position.x - bounds.origin.x + scroll_x;
        let byte = line.closest_index_for_x(local_x);
        let changed = self.model.set_caret_byte(byte, false);
        if changed {
            self.after_selection(window);
        }
        changed
    }

    /// Handle editing and navigation keys. Returns true when the key was
    /// consumed so the caller can stop propagation (and keep GPUI from sending
    /// the key's `key_char` to the input handler).
    pub(crate) fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.disabled {
            return false;
        }
        let secondary = event.keystroke.modifiers.secondary(cx);
        let key = event.keystroke.key.to_ascii_lowercase();
        if secondary && !event.keystroke.modifiers.alt {
            match key.as_str() {
                "a" => {
                    if self.model.select_all() {
                        self.after_selection(window);
                    }
                    return true;
                }
                "c" => {
                    self.copy_selection(cx);
                    return true;
                }
                "x" => {
                    if self.copy_selection(cx) && self.model.delete_selection() {
                        self.after_edit(window, cx);
                    }
                    return true;
                }
                "v" => {
                    if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text())
                        && self.model.insert(&text)
                    {
                        self.after_edit(window, cx);
                    }
                    return true;
                }
                _ => {}
            }
        }
        match key.as_str() {
            "backspace" => {
                if self.model.backspace() {
                    self.after_edit(window, cx);
                }
                true
            }
            "delete" => {
                if self.model.delete_forward() {
                    self.after_edit(window, cx);
                }
                true
            }
            "left" | "right" | "home" | "end" => {
                let movement = match key.as_str() {
                    "left" => CaretMove::Left,
                    "right" => CaretMove::Right,
                    "home" => CaretMove::Home,
                    _ => CaretMove::End,
                };
                if self.model.move_caret(movement, event.keystroke.modifiers.shift) {
                    self.after_selection(window);
                }
                true
            }
            "enter" => {
                self.emit(self.submit_handler, cx);
                true
            }
            _ => false,
        }
    }
}

impl EntityInputHandler for TextInputState {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let start = utf16_to_byte(self.model.text(), range_utf16.start);
        let end = utf16_to_byte(self.model.text(), range_utf16.end).max(start);
        *adjusted_range = Some(byte_to_utf16(self.model.text(), start)..byte_to_utf16(self.model.text(), end));
        Some(self.model.text_for_utf16_range(range_utf16))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.disabled {
            return None;
        }
        let (range, reversed) = self.model.selection_utf16();
        Some(UTF16Selection { range, reversed })
    }

    fn marked_text_range(&self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.model.marked_utf16()
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.model.unmark();
    }

    fn replace_text_in_range(
        &mut self,
        replacement_range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.disabled {
            return;
        }
        let (_, changed) = self.model.replace_utf16_range(replacement_range, text);
        if changed {
            self.after_edit(window, cx);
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
        if self.disabled {
            return;
        }
        if self
            .model
            .replace_and_mark_utf16(range_utf16, new_text, new_selected_range)
        {
            self.after_edit(window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let snapshot = self.last_layout.borrow();
        let Some(snapshot) = snapshot.as_ref() else {
            return Some(element_bounds);
        };
        let start = utf16_to_byte(self.model.text(), range_utf16.start);
        let end = utf16_to_byte(self.model.text(), range_utf16.end).max(start);
        let x0 = snapshot.line.x_for_index(start) - snapshot.scroll_x;
        let x1 = snapshot.line.x_for_index(end) - snapshot.scroll_x;
        Some(Bounds {
            origin: point(element_bounds.origin.x + x0, element_bounds.origin.y),
            size: element_size((x1 - x0).max(px(1.0)), snapshot.line_height),
        })
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let snapshot = self.last_layout.borrow();
        let snapshot = snapshot.as_ref()?;
        let local_x = point.x - snapshot.bounds.origin.x + snapshot.scroll_x;
        let byte = snapshot.line.closest_index_for_x(local_x);
        Some(byte_to_utf16(self.model.text(), byte))
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, _cx: &mut Context<Self>) {
        if self.model.set_selection_utf16(range_utf16) {
            self.after_selection(window);
        }
    }

    fn text_length_utf16(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> Option<usize> {
        Some(self.model.length_utf16())
    }

    fn accepts_text_input(&self, _window: &mut Window, _cx: &mut Context<Self>) -> bool {
        !self.disabled
    }
}

/// The innermost input element: lays out one line high, shapes the value (or
/// placeholder), paints selection and caret and registers the input handler.
pub(crate) struct InputElement {
    state: Entity<TextInputState>,
    focus_handle: FocusHandle,
}

impl InputElement {
    pub(crate) fn new(state: Entity<TextInputState>, focus_handle: FocusHandle) -> Self {
        Self { state, focus_handle }
    }
}

pub(crate) struct InputPrepaint {
    line: ShapedLine,
    placeholder: Option<ShapedLine>,
    line_height: Pixels,
    text_color: Hsla,
    selection: Option<(Pixels, Pixels)>,
    caret_x: Pixels,
    scroll_x: Pixels,
    disabled: bool,
}

impl Element for InputElement {
    type RequestLayoutState = ();
    type PrepaintState = InputPrepaint;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let line_height = window
            .text_style()
            .line_height_in_pixels(window.rem_size())
            .max(px(1.0));
        let mut style = Style::default();
        style.size.width = Length::Definite(DefiniteLength::Fraction(1.0));
        style.size.height = Length::Definite(DefiniteLength::Absolute(line_height.into()));
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (text, selection, caret, placeholder_text, disabled) = {
            let state = self.state.read(cx);
            (
                state.model.text().to_owned(),
                state.model.selection(),
                state.model.caret(),
                state.placeholder.to_string(),
                state.disabled,
            )
        };
        let text_is_empty = text.is_empty();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = text_style.line_height_in_pixels(window.rem_size()).max(px(1.0));
        let text_color = if disabled {
            faded(text_style.color)
        } else {
            text_style.color
        };
        let mut run = text_style.to_run(text.len());
        run.color = text_color;
        let line = window
            .text_system()
            .shape_line(SharedString::from(text), font_size, &[run], None);
        let caret_x = line.x_for_index(caret);
        let max_width = bounds.size.width;
        let previous_scroll = self
            .state
            .read(cx)
            .last_layout
            .borrow()
            .as_ref()
            .map_or(px(0.0), |snap| snap.scroll_x);
        let mut scroll_x = previous_scroll;
        if max_width <= px(0.0) {
            scroll_x = px(0.0);
        } else {
            if caret_x - scroll_x > max_width {
                scroll_x = caret_x - max_width;
            }
            if caret_x - scroll_x < px(0.0) {
                scroll_x = caret_x;
            }
            if scroll_x < px(0.0) {
                scroll_x = px(0.0);
            }
        }
        let selection = if selection.is_empty() {
            None
        } else {
            Some((line.x_for_index(selection.start), line.x_for_index(selection.end)))
        };
        let placeholder = if text_is_empty && !placeholder_text.is_empty() {
            let mut placeholder_run = text_style.to_run(placeholder_text.len());
            placeholder_run.color = faded(text_style.color);
            Some(window.text_system().shape_line(
                SharedString::from(placeholder_text),
                font_size,
                &[placeholder_run],
                None,
            ))
        } else {
            None
        };
        self.state.read(cx).last_layout.replace(Some(InputSnap {
            line: line.clone(),
            line_height,
            bounds,
            scroll_x,
        }));
        InputPrepaint {
            line,
            placeholder,
            line_height,
            text_color,
            selection,
            caret_x,
            scroll_x,
            disabled,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focused = self.focus_handle.is_focused(window);
        let mask = ContentMask { bounds };
        window.with_content_mask(Some(mask), |window| {
            if let Some((start_x, end_x)) = prepaint.selection {
                let origin = point(bounds.origin.x + start_x - prepaint.scroll_x, bounds.origin.y);
                window.paint_quad(fill(
                    Bounds {
                        origin,
                        size: element_size((end_x - start_x).max(px(1.0)), prepaint.line_height),
                    },
                    selection_color(),
                ));
            }
            let text_origin = point(bounds.origin.x - prepaint.scroll_x, bounds.origin.y);
            if let Some(placeholder) = &prepaint.placeholder {
                let _ = placeholder.paint(text_origin, prepaint.line_height, TextAlign::Left, None, window, cx);
            } else {
                let _ = prepaint
                    .line
                    .paint(text_origin, prepaint.line_height, TextAlign::Left, None, window, cx);
            }
            if focused && !prepaint.disabled {
                let origin = point(bounds.origin.x + prepaint.caret_x - prepaint.scroll_x, bounds.origin.y);
                window.paint_quad(fill(
                    Bounds {
                        origin,
                        size: element_size(px(1.0), prepaint.line_height),
                    },
                    prepaint.text_color,
                ));
            }
        });
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, self.state.clone()),
            cx,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(text: &str) -> InputModel {
        InputModel::new(text)
    }

    #[test]
    fn inserts_replaces_and_sanitizes_newlines() {
        let mut value = model("ac");
        assert!(value.set_caret_byte(1, false));
        assert!(value.insert("b"));
        assert_eq!(value.text(), "abc");
        assert_eq!(value.selection(), 2..2);
        assert!(!value.insert(""));
        assert!(value.insert("X\nY\rZ"));
        assert_eq!(value.text(), "abXYZc");
        assert_eq!(value.selection(), 5..5);
        assert_eq!(value.length_utf16(), 6);
        assert_eq!(value.text_for_utf16_range(1..4), "bXY");
    }

    #[test]
    fn backspace_and_delete_remove_selection_or_characters() {
        let mut value = model("hello");
        assert!(value.backspace());
        assert_eq!(value.text(), "hell");
        assert!(!value.delete_forward());
        value.set_caret_byte(1, false);
        assert!(value.delete_forward());
        assert_eq!(value.text(), "hll");
        assert!(value.select_all());
        assert!(value.backspace());
        assert_eq!(value.text(), "");
        assert!(!value.backspace());
        assert!(!value.delete_forward());
        assert!(!value.select_all());
    }

    #[test]
    fn arrow_keys_move_and_shift_extends_the_selection() {
        let mut value = model("abc");
        assert!(value.move_caret(CaretMove::Left, false));
        assert!(value.move_caret(CaretMove::Left, false));
        assert_eq!(value.selection(), 1..1);
        assert!(value.move_caret(CaretMove::Left, true));
        assert_eq!(value.selection(), 0..1);
        let (range, reversed) = value.selection_utf16();
        assert_eq!(range, 0..1);
        assert!(reversed, "caret is before the anchor");
        assert!(value.move_caret(CaretMove::Right, false));
        assert_eq!(value.selection(), 1..1);
        assert!(value.move_caret(CaretMove::Right, true));
        assert!(value.move_caret(CaretMove::Right, true));
        assert_eq!(value.selection(), 1..3);
        assert!(value.move_caret(CaretMove::Left, false));
        assert_eq!(value.selection(), 1..1);
        assert!(value.move_caret(CaretMove::End, false));
        assert_eq!(value.selection(), 3..3);
        assert!(value.move_caret(CaretMove::Home, false));
        assert_eq!(value.selection(), 0..0);
        assert!(!value.move_caret(CaretMove::Home, false));
    }

    #[test]
    fn respects_utf16_offsets_and_multibyte_boundaries() {
        let mut value = model("a😀b");
        assert_eq!(value.length_utf16(), 4);
        assert_eq!(value.text_for_utf16_range(0..2), "a");
        assert_eq!(value.text_for_utf16_range(1..3), "😀");
        assert_eq!(value.text_for_utf16_range(3..4), "b");
        value.set_caret_byte(1, false);
        assert!(value.move_caret(CaretMove::Right, false));
        assert_eq!(value.selection(), 5..5, "moved over the whole emoji");
        assert!(value.move_caret(CaretMove::Left, false));
        assert_eq!(value.selection(), 1..1);
        assert!(value.replace_utf16_range(Some(1..3), "X").1);
        assert_eq!(value.text(), "aXb");
        assert_eq!(value.selection(), 2..2);
    }

    #[test]
    fn replace_and_mark_tracks_the_composition_range() {
        let mut value = model("ab");
        assert!(value.select_all());
        assert!(value.replace_and_mark_utf16(None, "にほん", Some(3..3)));
        assert_eq!(value.text(), "にほん");
        assert_eq!(value.marked_utf16(), Some(0..3));
        let (range, _) = value.selection_utf16();
        assert_eq!(range, 3..3, "new_selected_range is relative to the inserted text");
        assert!(value.replace_and_mark_utf16(None, "日本", Some(1..1)));
        assert_eq!(value.text(), "日本");
        assert_eq!(value.marked_utf16(), Some(0..2));
        let (range, _) = value.selection_utf16();
        assert_eq!(range, 1..1);
        value.unmark();
        assert_eq!(value.marked_utf16(), None);
        assert!(value.replace_utf16_range(None, "!").1);
        assert_eq!(value.text(), "日!本", "after unmark, edits follow the caret");
    }

    #[test]
    fn controlled_text_clamps_selection_and_ignores_noops() {
        let mut value = model("hello");
        assert!(value.select_all());
        assert!(value.set_text("hi"));
        assert_eq!(value.text(), "hi");
        assert_eq!(value.selection(), 0..2, "the selection is clamped to the new length");
        assert!(!value.set_text("hi"));
        assert!(value.set_text("line\nbreak"));
        assert_eq!(value.text(), "linebreak");
        assert_eq!(value.selection(), 0..2);
    }

    #[test]
    fn selection_edits_and_caret_placement_use_utf16_payloads() {
        let mut value = model("a😀b");
        assert!(value.set_selection_utf16(1..3));
        assert!(value.insert("!"));
        assert_eq!(value.text(), "a!b");
        assert_eq!(value.selection(), 2..2);
        assert!(value.set_selection_utf16(0..4));
        assert!(value.delete_selection());
        assert_eq!(value.text(), "", "the UTF-16 range clamps to the document length");
        assert!(value.insert("xy"));
        assert!(value.set_caret_byte(0, false));
        assert!(value.set_caret_byte(99, false));
        assert_eq!(value.selection(), 2..2, "out-of-range clicks clamp to the end");
        let mut value = model("");
        assert!(!value.select_all());
        assert!(!value.insert(""));
        assert!(!value.insert("\n"));
    }
}
