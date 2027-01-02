//! Multi-line plain-text editing model (ADR 030, phase 3 slice 2).
//!
//! [`TextEditModel`] owns the text, the selection (`anchor`/`caret` byte
//! offsets) and the IME composition range (`marked`). It is pure Rust with no
//! GPUI, Slag or JSON dependency: the host bridge keeps one model per focused
//! editing element and drives the DOM through JS, the GPUI entity implements
//! `EntityInputHandler` on top of it, and the painter asks it for caret and
//! selection geometry.
//!
//! **Offsets.** Model offsets are byte offsets into the normalized text
//! (`\r` is stripped, `\n` is the only line break). Offsets that cross the
//! GPUI or JS boundary are UTF-16 code units; [`utf16_to_byte`] snaps to the
//! nearest char boundary at or before the offset and [`byte_to_utf16`] snaps
//! the byte offset down to a char boundary first, the same discipline as the
//! single-line input model.
//!
//! **Visual layout.** [`TextEditModel::lay_out`] takes an available width and
//! a measure closure `FnMut(&str, Option<f32>) -> (f32, f32)`. The closure is
//! called with one character at a time and `None` for the width, and must
//! preserve whitespace (the host passes its preformatted single-line measure:
//! every whitespace character advances, including spaces). The first call is
//! `measure("x", None)`, whose width is the cell width (the width of the
//! newline selection cell) and whose height is the line height. Wrapping is
//! greedy: a line breaks after the last space before an overflow, else before
//! the character that overflowed. Lines carry their byte range (excluding the
//! `\n`) and whether a hard `\n` follows.
//!
//! **Geometry.** Line `n` spans `y = n * line_height`; the x offsets are the
//! measured advances from the line start. `caret_rect` returns `(x, y,
//! line_height)` relative to the text content origin; `range_rects` returns
//! one rectangle per visual line segment covered by a byte range. The `\n`
//! byte itself occupies one cell of `cell_width` after the line's content, so
//! a selection that includes a line break has a visible cell at the end of the
//! line (a standalone empty line covered by a selection is one cell wide).
//!
//! **Movement.** `Left`/`Right` move by char, `Up`/`Down` by visual line
//! keeping the x offset when a boundary on the target line has it (the nearest
//! boundary wins, ties prefer the earlier one; there is no stored goal
//! column), `LineStart`/`LineEnd` go to the visual line start/end (before any
//! `\n`), `DocStart`/`DocEnd` to the document ends and `WordLeft`/`WordRight`
//! skip to the previous/next word boundary (word characters are alphanumeric
//! or `_`). Up on the first visual line moves to its start; Down on the last
//! moves to its end.

use std::ops::Range;

use crate::layout::Rect;

/// Snap a byte offset down to a char boundary of `text` (clamping to its
/// length).
pub fn snap_to_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

/// Convert a UTF-16 code-unit offset to a byte offset at or before it.
pub fn utf16_to_byte(text: &str, units: usize) -> usize {
    let mut seen = 0usize;
    for (byte, character) in text.char_indices() {
        if seen + character.len_utf16() > units {
            return byte;
        }
        seen += character.len_utf16();
    }
    text.len()
}

/// Convert a byte offset to a UTF-16 code-unit offset (snapping to a char
/// boundary first).
pub fn byte_to_utf16(text: &str, byte: usize) -> usize {
    let byte = snap_to_boundary(text, byte);
    text[..byte].encode_utf16().count()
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

/// The text a `\n`-only model keeps: `\r` is stripped, every other character
/// (newlines included) is kept.
fn normalize_text(text: &str) -> String {
    if text.contains('\r') {
        text.chars().filter(|character| *character != '\r').collect()
    } else {
        text.to_owned()
    }
}

fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn word_left(text: &str, byte: usize) -> usize {
    let mut byte = snap_to_boundary(text, byte);
    while byte > 0 {
        let previous = char_prev(text, byte);
        let character = text[previous..byte].chars().next();
        if character.is_some_and(is_word_char) {
            break;
        }
        byte = previous;
    }
    while byte > 0 {
        let previous = char_prev(text, byte);
        let character = text[previous..byte].chars().next();
        if !character.is_some_and(is_word_char) {
            break;
        }
        byte = previous;
    }
    byte
}

fn word_right(text: &str, byte: usize) -> usize {
    let mut byte = snap_to_boundary(text, byte);
    while byte < text.len() {
        let next = char_next(text, byte);
        let character = text[byte..next].chars().next();
        if character.is_some_and(is_word_char) {
            break;
        }
        byte = next;
    }
    while byte < text.len() {
        let next = char_next(text, byte);
        let character = text[byte..next].chars().next();
        if !character.is_some_and(is_word_char) {
            break;
        }
        byte = next;
    }
    byte
}

/// One caret movement (`Home`/`End` are visual line ends; Ctrl+Home/End map to
/// `DocStart`/`DocEnd` at the key handler).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextMovement {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocStart,
    DocEnd,
    WordLeft,
    WordRight,
}

/// The layout measure closure: `measure(text, None)` returns the `(width,
/// height)` of one unwrapped line while preserving whitespace (the host passes
/// its preformatted single-line measure). The layout calls it one character at
/// a time and once with `"x"` for the cell width and line height.
pub type EditMeasure<'a> = &'a mut dyn FnMut(&str, Option<f32>) -> (f32, f32);

/// One visual line: its byte range (excluding the trailing `\n`), whether a
/// hard `\n` follows, its measured width and the x offset of every char
/// boundary from `start` to `end` inclusive (relative to the line start).
#[derive(Debug, Clone, PartialEq)]
pub struct VisualLine {
    start: usize,
    end: usize,
    hard_break: bool,
    width: f32,
    offsets: Vec<(usize, f32)>,
}

impl VisualLine {
    /// First byte of the line's content.
    pub fn start(&self) -> usize {
        self.start
    }

    /// Byte offset one past the line's content (the `\n` offset when
    /// [`VisualLine::hard_break`] is true).
    pub fn end(&self) -> usize {
        self.end
    }

    /// Whether a hard `\n` immediately follows the line's content.
    pub fn hard_break(&self) -> bool {
        self.hard_break
    }

    /// The measured width of the line's content.
    pub fn width(&self) -> f32 {
        self.width
    }

    /// The x offset of `byte` on this line, clamping to the line's content.
    pub fn x_for_byte(&self, byte: usize) -> f32 {
        let byte = byte.clamp(self.start, self.end);
        match self.offsets.binary_search_by_key(&byte, |(offset, _)| *offset) {
            Ok(index) => self.offsets[index].1,
            Err(0) => 0.0,
            Err(index) => self.offsets[index - 1].1,
        }
    }

    /// The boundary on this line nearest to `x` (ties prefer the earlier one).
    pub fn nearest_byte(&self, x: f32) -> usize {
        let mut best = self.offsets.first().copied().unwrap_or((self.start, 0.0));
        let mut best_distance = (best.1 - x).abs();
        for &(byte, offset) in self.offsets.iter().skip(1) {
            let distance = (offset - x).abs();
            if distance < best_distance - 1e-4 {
                best = (byte, offset);
                best_distance = distance;
            }
        }
        best.0
    }
}

/// The visual layout of a model's text for one width.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLayout {
    lines: Vec<VisualLine>,
    line_height: f32,
    cell_width: f32,
}

impl TextLayout {
    /// The visual lines in order (at least one: an empty document is one empty
    /// line).
    pub fn lines(&self) -> &[VisualLine] {
        &self.lines
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line_height(&self) -> f32 {
        self.line_height
    }

    pub fn cell_width(&self) -> f32 {
        self.cell_width
    }

    /// The visual line holding `byte`. On a hard-broken line the byte at
    /// `end` is the position before the `\n` and belongs to that line (the
    /// byte after it starts the next line); on a wrapped line `end` is the
    /// first byte of the next visual line.
    pub fn line_index_for_byte(&self, byte: usize) -> usize {
        let last = self.lines.len().saturating_sub(1);
        for (index, line) in self.lines.iter().enumerate() {
            if byte < line.end {
                return index;
            }
            if byte == line.end && (line.hard_break || index == last) {
                return index;
            }
        }
        last
    }

    /// The caret rectangle for `byte`: `(x, y, height)` relative to the text
    /// content origin.
    pub fn caret_rect(&self, byte: usize) -> (f32, f32, f32) {
        let index = self.line_index_for_byte(byte);
        let line = &self.lines[index];
        let x = line.x_for_byte(byte);
        (x, index as f32 * self.line_height, self.line_height)
    }

    /// One rectangle per visual line segment covered by `range`, in text
    /// content coordinates. The `\n` at the end of a hard-broken line
    /// contributes a `cell_width`-wide cell.
    pub fn range_rects(&self, range: Range<usize>) -> Vec<Rect> {
        if range.start >= range.end {
            return Vec::new();
        }
        let mut rects = Vec::new();
        for (index, line) in self.lines.iter().enumerate() {
            let selectable_end = line.end + usize::from(line.hard_break);
            let segment_start = range.start.max(line.start);
            let segment_end = range.end.min(selectable_end);
            if segment_end <= segment_start {
                continue;
            }
            let x0 = if segment_start >= line.end {
                line.width
            } else {
                line.x_for_byte(segment_start)
            };
            let x1 = if line.hard_break && segment_end == selectable_end {
                line.width + self.cell_width
            } else if segment_end >= line.end {
                line.width
            } else {
                line.x_for_byte(segment_end)
            };
            if x1 > x0 {
                rects.push(Rect {
                    x: x0,
                    y: index as f32 * self.line_height,
                    width: x1 - x0,
                    height: self.line_height,
                });
            }
        }
        rects
    }

    /// The byte offset nearest to a point relative to the text content origin
    /// (used by `character_index_for_point`).
    pub fn byte_for_point(&self, x: f32, y: f32) -> usize {
        let index = if self.line_height > 0.0 && y.is_finite() {
            let raw = (y / self.line_height).floor();
            if raw <= 0.0 {
                0
            } else {
                (raw as usize).min(self.lines.len().saturating_sub(1))
            }
        } else {
            0
        };
        let line = &self.lines[index];
        let x = if x.is_finite() { x.max(0.0) } else { 0.0 };
        line.nearest_byte(x)
    }
}

fn emit_line(
    lines: &mut Vec<VisualLine>,
    boundaries: &[usize],
    xs: &[f32],
    start_index: usize,
    end_index: usize,
    hard_break: bool,
) {
    let base = xs[start_index];
    let offsets: Vec<(usize, f32)> = (start_index..=end_index)
        .map(|index| (boundaries[index], xs[index] - base))
        .collect();
    lines.push(VisualLine {
        start: boundaries[start_index],
        end: boundaries[end_index],
        hard_break,
        width: xs[end_index] - base,
        offsets,
    });
}

fn lay_out_paragraph(
    text: &str,
    start: usize,
    end: usize,
    hard_break: bool,
    max_width: Option<f32>,
    measure: EditMeasure<'_>,
    lines: &mut Vec<VisualLine>,
) {
    let mut boundaries = Vec::new();
    boundaries.push(start);
    for (offset, character) in text[start..end].char_indices() {
        boundaries.push(start + offset + character.len_utf8());
    }
    let mut xs = Vec::with_capacity(boundaries.len());
    xs.push(0.0f32);
    for index in 1..boundaries.len() {
        let (advance, _) = measure(&text[boundaries[index - 1]..boundaries[index]], None);
        let advance = if advance.is_finite() { advance.max(0.0) } else { 0.0 };
        xs.push(xs[index - 1] + advance);
    }
    let Some(max_width) = max_width else {
        emit_line(lines, &boundaries, &xs, 0, boundaries.len() - 1, hard_break);
        return;
    };
    let mut line_start = 0usize;
    let mut index = 1usize;
    let mut last_break: Option<usize> = None;
    while index < boundaries.len() {
        let character = text[boundaries[index - 1]..boundaries[index]].chars().next();
        if character == Some(' ') {
            last_break = Some(index);
        }
        let width = xs[index] - xs[line_start];
        if width > max_width && index > line_start + 1 {
            let break_at = last_break.filter(|&position| position > line_start && position < index);
            let end_index = break_at.unwrap_or(index - 1).max(line_start + 1);
            emit_line(lines, &boundaries, &xs, line_start, end_index, false);
            line_start = end_index;
            last_break = None;
            index = line_start + 1;
            continue;
        }
        index += 1;
    }
    emit_line(lines, &boundaries, &xs, line_start, boundaries.len() - 1, hard_break);
}

/// The multi-line edit model: text plus selection and composition state.
/// Offsets are byte offsets into the normalized text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEditModel {
    text: String,
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
}

impl TextEditModel {
    /// A model over `text` (with `\r` stripped) and the caret collapsed at its
    /// end, which is where the host places it when an editable element is
    /// focused.
    pub fn new(initial: &str) -> Self {
        let text = normalize_text(initial);
        let end = text.len();
        Self {
            text,
            anchor: end,
            caret: end,
            marked: None,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// The selection's anchor byte offset (the fixed end).
    pub fn anchor(&self) -> usize {
        self.anchor
    }

    /// The caret byte offset (the moving end).
    pub fn caret(&self) -> usize {
        self.caret
    }

    /// The selected byte range, ordered.
    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    /// The selection in UTF-16 code units plus whether the caret is before the
    /// anchor (a reversed selection).
    pub fn selection_utf16(&self) -> (Range<usize>, bool) {
        let range = self.selection();
        (
            byte_to_utf16(&self.text, range.start)..byte_to_utf16(&self.text, range.end),
            self.caret < self.anchor,
        )
    }

    /// The IME composition range in UTF-16 code units.
    pub fn marked_utf16(&self) -> Option<Range<usize>> {
        self.marked
            .as_ref()
            .map(|range| byte_to_utf16(&self.text, range.start)..byte_to_utf16(&self.text, range.end))
    }

    /// The IME composition range in bytes.
    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    /// The text length in UTF-16 code units.
    pub fn length_utf16(&self) -> usize {
        self.text.encode_utf16().count()
    }

    /// The substring covered by a UTF-16 range (clamped to char boundaries).
    pub fn text_for_utf16_range(&self, range: Range<usize>) -> String {
        let start = utf16_to_byte(&self.text, range.start);
        let end = utf16_to_byte(&self.text, range.end).max(start);
        self.text[start..end].to_owned()
    }

    /// Replaces the text (a programmatic rewrite): the selection is clamped to
    /// the new length and the marked range is cleared. Returns whether the
    /// text changed.
    pub fn set_text(&mut self, value: &str) -> bool {
        let text = normalize_text(value);
        if text == self.text {
            return false;
        }
        self.text = text;
        self.anchor = snap_to_boundary(&self.text, self.anchor);
        self.caret = snap_to_boundary(&self.text, self.caret);
        self.marked = None;
        true
    }

    /// Replaces `range` with `replacement`; returns the inserted byte range.
    /// `\r` is stripped, `\n` is kept. The caret collapses after the inserted
    /// text and the marked range is cleared.
    fn replace_byte_range(&mut self, range: Range<usize>, replacement: &str) -> Range<usize> {
        let start = snap_to_boundary(&self.text, range.start);
        let end = snap_to_boundary(&self.text, range.end).max(start);
        let clean = normalize_text(replacement);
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

    /// Inserts `text` at the selection, replacing any selected text. `\r` is
    /// stripped; `\n` is allowed (multi-line). Returns whether anything
    /// changed (inserting nothing into a collapsed selection is a no-op).
    pub fn insert_text(&mut self, text: &str) -> bool {
        let clean = normalize_text(text);
        if clean.is_empty() && self.selection().is_empty() {
            return false;
        }
        self.replace_byte_range(self.selection(), &clean);
        true
    }

    /// Inserts a line break (`\n`) at the selection.
    pub fn insert_line_break(&mut self) -> bool {
        self.insert_text("\n")
    }

    /// Deletes the selected text (returns whether there was a selection).
    pub fn delete_selection(&mut self) -> bool {
        let range = self.selection();
        if range.is_empty() {
            return false;
        }
        self.replace_byte_range(range, "");
        true
    }

    /// Deletes the selection, or the character before the caret. At a line
    /// start the previous character is the `\n`, so this joins the lines.
    pub fn delete_backward(&mut self) -> bool {
        let range = self.selection();
        if !range.is_empty() {
            return self.delete_selection();
        }
        if self.caret == 0 {
            return false;
        }
        let start = char_prev(&self.text, self.caret);
        self.replace_byte_range(start..self.caret, "");
        true
    }

    /// Deletes the selection, or the character after the caret. At a line end
    /// the next character is the `\n`, so this joins the lines.
    pub fn delete_forward(&mut self) -> bool {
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

    /// Deletes the selection, or the word before the caret (Ctrl+Backspace).
    pub fn delete_word_backward(&mut self) -> bool {
        let range = self.selection();
        if !range.is_empty() {
            return self.delete_selection();
        }
        if self.caret == 0 {
            return false;
        }
        let start = word_left(&self.text, self.caret);
        self.replace_byte_range(start..self.caret, "");
        true
    }

    /// Replaces a UTF-16 range (or the marked range, else the selection, when
    /// `None`) with `text`. Returns the inserted byte range and whether the
    /// text or selection changed.
    pub fn replace_utf16_range(&mut self, range: Option<Range<usize>>, text: &str) -> (Range<usize>, bool) {
        let before_text = self.text.clone();
        let before_selection = self.selection_utf16();
        let target = self.resolve_utf16_range(range);
        let inserted = self.replace_byte_range(target, text);
        let changed = self.text != before_text || self.selection_utf16() != before_selection;
        (inserted, changed)
    }

    /// Replaces a range with `new_text` and marks the inserted text as an IME
    /// composition. `new_selected_range` is relative to the inserted text
    /// (UTF-16 units); `None` collapses the caret after it. Returns whether
    /// the text or selection changed.
    pub fn replace_and_mark_utf16(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
    ) -> bool {
        let before_text = self.text.clone();
        let before_selection = self.selection_utf16();
        let target = self.resolve_utf16_range(range);
        let inserted = self.replace_byte_range(target, new_text);
        let clean = normalize_text(new_text);
        match new_selected_range {
            Some(selected) => {
                let relative_start = utf16_to_byte(&clean, selected.start);
                let relative_end = utf16_to_byte(&clean, selected.end).max(relative_start);
                let start = inserted.start + relative_start;
                let end = inserted.start + relative_end;
                self.anchor = snap_to_boundary(&self.text, start);
                self.caret = snap_to_boundary(&self.text, end);
            }
            None => {
                self.anchor = inserted.end;
                self.caret = inserted.end;
            }
        }
        self.marked = if clean.is_empty() { None } else { Some(inserted) };
        self.text != before_text || self.selection_utf16() != before_selection
    }

    /// Clears the IME composition range. Returns whether one was set.
    pub fn unmark(&mut self) -> bool {
        self.marked.take().is_some()
    }

    /// Selects the whole document. Returns whether the selection changed.
    pub fn select_all(&mut self) -> bool {
        let changed = self.anchor != 0 || self.caret != self.text.len();
        self.anchor = 0;
        self.caret = self.text.len();
        self.marked = None;
        changed
    }

    /// Sets the selection from byte offsets (clamping to char boundaries). The
    /// marked range is cleared.
    pub fn set_selection(&mut self, anchor: usize, caret: usize) -> bool {
        let anchor = snap_to_boundary(&self.text, anchor);
        let caret = snap_to_boundary(&self.text, caret);
        let changed = (self.anchor, self.caret) != (anchor, caret);
        self.anchor = anchor;
        self.caret = caret;
        self.marked = None;
        changed
    }

    /// Sets the selection from a UTF-16 range (ordered, forward). The marked
    /// range is cleared.
    pub fn set_selection_utf16(&mut self, range: Range<usize>) -> bool {
        let start = utf16_to_byte(&self.text, range.start);
        let end = utf16_to_byte(&self.text, range.end).max(start);
        self.set_selection(start, end)
    }

    /// Sets the selection from a UTF-16 range with an explicit direction:
    /// `backward` puts the caret at the range start and the anchor at its end.
    pub fn set_selection_utf16_directed(&mut self, range: Range<usize>, backward: bool) -> bool {
        let start = utf16_to_byte(&self.text, range.start);
        let end = utf16_to_byte(&self.text, range.end).max(start);
        if backward {
            self.set_selection(end, start)
        } else {
            self.set_selection(start, end)
        }
    }

    fn collapse_to(&mut self, byte: usize) {
        self.anchor = byte;
        self.caret = byte;
        self.marked = None;
    }

    /// Moves the caret by `movement`; with `extend` the anchor stays put so
    /// the selection grows. `layout` supplies the visual lines for
    /// `Up`/`Down`/`LineStart`/`LineEnd`. Returns whether the selection
    /// changed.
    pub fn move_caret(&mut self, movement: TextMovement, extend: bool, layout: &TextLayout) -> bool {
        let before = (self.anchor, self.caret);
        let selection = self.selection();
        let mut caret = self.caret;
        if !extend && !selection.is_empty() {
            match movement {
                TextMovement::Left => {
                    self.collapse_to(selection.start);
                    return (self.anchor, self.caret) != before;
                }
                TextMovement::Right => {
                    self.collapse_to(selection.end);
                    return (self.anchor, self.caret) != before;
                }
                TextMovement::Up | TextMovement::LineStart => caret = selection.start,
                TextMovement::Down | TextMovement::LineEnd => caret = selection.end,
                _ => {}
            }
        }
        let target = match movement {
            TextMovement::Left => char_prev(&self.text, caret),
            TextMovement::Right => char_next(&self.text, caret),
            TextMovement::DocStart => 0,
            TextMovement::DocEnd => self.text.len(),
            TextMovement::LineStart => {
                let line = layout.line_index_for_byte(caret);
                layout.lines()[line].start()
            }
            TextMovement::LineEnd => {
                let line = layout.line_index_for_byte(caret);
                layout.lines()[line].end()
            }
            TextMovement::Up => {
                let line = layout.line_index_for_byte(caret);
                if line == 0 {
                    layout.lines()[0].start()
                } else {
                    let x = layout.lines()[line].x_for_byte(caret);
                    layout.lines()[line - 1].nearest_byte(x)
                }
            }
            TextMovement::Down => {
                let line = layout.line_index_for_byte(caret);
                if line + 1 >= layout.line_count() {
                    layout.lines()[line].end()
                } else {
                    let x = layout.lines()[line].x_for_byte(caret);
                    layout.lines()[line + 1].nearest_byte(x)
                }
            }
            TextMovement::WordLeft => word_left(&self.text, caret),
            TextMovement::WordRight => word_right(&self.text, caret),
        };
        self.caret = snap_to_boundary(&self.text, target);
        if !extend {
            self.anchor = self.caret;
        }
        self.marked = None;
        (self.anchor, self.caret) != before
    }

    /// Lays out the text at `available_width`: lines wrap when a finite
    /// positive width is given, and only at `\n` otherwise. `measure` returns
    /// `(width, height)` for one unwrapped string and must preserve whitespace
    /// (see the module docs).
    pub fn lay_out(&self, available_width: Option<f32>, measure: EditMeasure<'_>) -> TextLayout {
        let (cell_width, line_height) = measure("x", None);
        let cell_width = if cell_width.is_finite() && cell_width > 0.0 {
            cell_width
        } else {
            0.0
        };
        let line_height = if line_height.is_finite() && line_height > 0.0 {
            line_height
        } else {
            0.0
        };
        let max_width = available_width.filter(|width| width.is_finite() && *width > 0.0);
        let mut lines = Vec::new();
        let mut start = 0usize;
        loop {
            let rest = &self.text[start..];
            match rest.find('\n') {
                Some(offset) => {
                    let end = start + offset;
                    lay_out_paragraph(&self.text, start, end, true, max_width, measure, &mut lines);
                    start = end + 1;
                }
                None => {
                    lay_out_paragraph(
                        &self.text,
                        start,
                        self.text.len(),
                        false,
                        max_width,
                        measure,
                        &mut lines,
                    );
                    break;
                }
            }
        }
        TextLayout {
            lines,
            line_height,
            cell_width,
        }
    }

    /// The caret rectangle (x, y, height) relative to the text content origin.
    pub fn caret_rect(&self, layout: &TextLayout) -> (f32, f32, f32) {
        layout.caret_rect(self.caret)
    }

    /// One rectangle per visual line segment of the selection, relative to the
    /// text content origin.
    pub fn selection_rects(&self, layout: &TextLayout) -> Vec<Rect> {
        layout.range_rects(self.selection())
    }

    /// One rectangle per visual line segment of the IME composition range.
    pub fn marked_rects(&self, layout: &TextLayout) -> Vec<Rect> {
        match &self.marked {
            Some(range) => layout.range_rects(range.clone()),
            None => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic measure: every char is 10px wide, every line 20px tall.
    fn measure(text: &str, _width: Option<f32>) -> (f32, f32) {
        (text.chars().count() as f32 * 10.0, 20.0)
    }

    fn layout_of(model: &TextEditModel, width: Option<f32>) -> TextLayout {
        model.lay_out(width, &mut measure)
    }

    fn rect_tuples(rects: &[Rect]) -> Vec<(f32, f32, f32, f32)> {
        rects
            .iter()
            .map(|rect| (rect.x, rect.y, rect.width, rect.height))
            .collect()
    }

    #[test]
    fn utf16_conversion_snaps_to_char_boundaries() {
        let text = "a😀b";
        assert_eq!(text.len(), 6);
        assert_eq!(text.encode_utf16().count(), 4);
        assert_eq!(utf16_to_byte(text, 0), 0);
        assert_eq!(utf16_to_byte(text, 1), 1);
        assert_eq!(
            utf16_to_byte(text, 2),
            1,
            "the middle of a surrogate pair snaps before the char"
        );
        assert_eq!(utf16_to_byte(text, 3), 5);
        assert_eq!(utf16_to_byte(text, 4), 6);
        assert_eq!(utf16_to_byte(text, 99), 6);
        assert_eq!(byte_to_utf16(text, 1), 1);
        assert_eq!(byte_to_utf16(text, 5), 3);
        assert_eq!(byte_to_utf16(text, 2), 1, "a mid-char byte snaps down first");
        assert_eq!(byte_to_utf16(text, 99), 4);
        assert_eq!(snap_to_boundary(text, 3), 1);
    }

    #[test]
    fn insert_text_replaces_selection_strips_cr_and_keeps_newlines() {
        let mut model = TextEditModel::new("");
        assert!(!model.insert_text(""));
        assert!(!model.insert_text("\r"));
        assert!(model.insert_text("ab"));
        assert_eq!(model.text(), "ab");
        assert_eq!(model.selection(), 2..2);
        assert!(model.insert_line_break());
        assert_eq!(model.text(), "ab\n");
        assert_eq!(model.caret(), 3);
        assert!(model.set_selection(0, 2));
        assert!(model.insert_text("X\r\nY"));
        assert_eq!(model.text(), "X\nY\n");
        assert_eq!(model.selection(), 3..3);
        assert!(model.set_selection(0, 0));
        assert!(model.set_selection(0, 1));
        assert!(model.insert_text(""));
        assert_eq!(model.text(), "\nY\n", "an empty insert deletes the selection");
    }

    #[test]
    fn delete_backward_and_forward_join_lines_at_the_boundaries() {
        let mut model = TextEditModel::new("ab\ncd");
        assert!(model.set_selection(3, 3));
        assert!(model.delete_backward());
        assert_eq!(model.text(), "abcd", "backspace at a line start joins the lines");
        assert_eq!(model.caret(), 2);
        assert!(!model.set_selection(2, 2));
        assert!(model.delete_forward());
        assert_eq!(model.text(), "abd", "delete at a line end joins the lines");
        assert_eq!(model.caret(), 2);
        assert!(model.set_selection(1, 2));
        assert!(model.delete_backward());
        assert_eq!(model.text(), "ad");
        assert_eq!(model.caret(), 1);
        assert!(model.delete_backward());
        assert_eq!(model.text(), "d");
        assert!(!model.delete_backward(), "backspace at the document start is a no-op");
        assert!(model.select_all());
        assert!(model.delete_forward());
        assert_eq!(model.text(), "");
        assert!(!model.delete_forward());
        assert!(!model.delete_backward());
    }

    #[test]
    fn word_movement_and_word_backspace() {
        let mut model = TextEditModel::new("foo  bar_baz!");
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::WordLeft, false, &layout));
        assert_eq!(model.caret(), 5, "word left skips the `!` run and lands at `bar_baz`");
        assert!(model.move_caret(TextMovement::WordLeft, false, &layout));
        assert_eq!(model.caret(), 0, "word left skips the spaces and `foo`");
        assert!(!model.move_caret(TextMovement::WordLeft, false, &layout));
        assert!(model.move_caret(TextMovement::WordRight, false, &layout));
        assert_eq!(model.caret(), 3, "word right lands at the end of `foo`");
        assert!(model.move_caret(TextMovement::WordRight, false, &layout));
        assert_eq!(model.caret(), 12, "word right lands at the end of `bar_baz`");
        assert!(model.move_caret(TextMovement::WordRight, false, &layout));
        assert_eq!(model.caret(), 13, "punctuation ends the last word");
        assert!(!model.move_caret(TextMovement::WordRight, false, &layout));
        assert!(model.delete_word_backward());
        assert_eq!(model.text(), "foo  ", "deletes the `!` run and the word before it");
        assert!(model.delete_word_backward());
        assert_eq!(model.text(), "", "deletes the whitespace run and `foo`");
        assert!(!model.delete_word_backward());
    }

    #[test]
    fn word_delete_at_the_end_of_a_word() {
        let mut model = TextEditModel::new("one two");
        assert!(model.delete_word_backward());
        assert_eq!(model.text(), "one ");
        assert!(model.delete_word_backward());
        assert_eq!(model.text(), "");
        assert!(!model.delete_word_backward());
    }

    #[test]
    fn arrows_home_end_and_document_ends() {
        let mut model = TextEditModel::new("abc\ndef");
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::Left, false, &layout));
        assert_eq!(model.caret(), 6);
        assert!(model.move_caret(TextMovement::Left, true, &layout));
        assert_eq!(model.selection(), 5..6);
        let (range, reversed) = model.selection_utf16();
        assert_eq!(range, 5..6);
        assert!(reversed);
        assert!(model.move_caret(TextMovement::Right, false, &layout));
        assert_eq!(
            model.selection(),
            6..6,
            "right collapses a reversed selection to its end"
        );
        assert!(model.set_selection(4, 4));
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::Left, false, &layout));
        assert_eq!(model.caret(), 3, "left from a line start steps over the newline");
        assert!(
            !model.move_caret(TextMovement::LineEnd, false, &layout),
            "line end is before the newline, where the caret already is"
        );
        assert!(model.move_caret(TextMovement::LineStart, false, &layout));
        assert_eq!(model.caret(), 0);
        assert!(model.move_caret(TextMovement::LineEnd, true, &layout));
        assert_eq!(model.selection(), 0..3);
        assert!(model.move_caret(TextMovement::DocEnd, false, &layout));
        assert_eq!(model.selection(), 7..7);
        assert!(model.move_caret(TextMovement::DocStart, false, &layout));
        assert_eq!(model.selection(), 0..0);
        assert!(!model.move_caret(TextMovement::DocStart, false, &layout));
    }

    #[test]
    fn up_and_down_move_by_visual_line_keeping_the_x_offset() {
        let mut model = TextEditModel::new("a\nbb\nccc");
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::Up, false, &layout));
        assert_eq!(
            model.caret(),
            4,
            "line 1 is `bb` (bytes 2..4); x=3 chars clamps to its end"
        );
        assert!(model.move_caret(TextMovement::Up, false, &layout));
        assert_eq!(model.caret(), 1, "line 0 is `a` (1 char); x=2 chars clamps to its end");
        assert!(model.move_caret(TextMovement::Up, false, &layout));
        assert_eq!(model.caret(), 0, "up on the first line moves to its start");
        assert!(model.move_caret(TextMovement::Down, false, &layout));
        assert_eq!(model.caret(), 2, "down from x=0 lands at the start of line 1");
    }

    #[test]
    fn up_and_down_keep_the_x_offset_within_a_line() {
        let mut model = TextEditModel::new("abcdef\ngh");
        assert!(model.set_selection(2, 2));
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::Down, false, &layout));
        assert_eq!(
            model.caret(),
            9,
            "x=2 chars on line 1 (`gh` has 2 chars) lands at its end"
        );
        assert!(model.set_selection(8, 8));
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::Down, false, &layout));
        assert_eq!(model.caret(), 9, "down on the last line moves to its end");
    }

    #[test]
    fn wrapped_line_movement_follows_visual_lines() {
        let mut model = TextEditModel::new("abcdefghijkl");
        let layout = layout_of(&model, Some(100.0));
        assert_eq!(layout.line_count(), 2);
        assert_eq!((layout.lines()[0].start(), layout.lines()[0].end()), (0, 10));
        assert_eq!((layout.lines()[1].start(), layout.lines()[1].end()), (10, 12));
        assert!(model.move_caret(TextMovement::Up, false, &layout));
        assert_eq!(
            model.caret(),
            2,
            "caret keeps its 2-char x offset on the first visual line"
        );
        assert!(model.move_caret(TextMovement::Down, false, &layout));
        assert_eq!(model.caret(), 12);
        assert!(model.move_caret(TextMovement::LineStart, false, &layout));
        assert_eq!(model.caret(), 10, "Home goes to the visual line start");
        assert!(model.move_caret(TextMovement::LineEnd, false, &layout));
        assert_eq!(model.caret(), 12);
    }

    #[test]
    fn wrapping_breaks_at_spaces_before_hard_breaking() {
        let model = TextEditModel::new("hello world again");
        let layout = layout_of(&model, Some(120.0));
        assert_eq!(layout.line_count(), 2);
        assert_eq!(layout.lines()[0].end(), 12, "the line holds `hello world ` (12 chars)");
        assert!(!layout.lines()[0].hard_break());
        assert_eq!(layout.lines()[1].start(), 12);
        assert_eq!(layout.lines()[1].end(), 17);
        let narrow = layout_of(&model, Some(110.0));
        assert_eq!(
            narrow.lines()[0].end(),
            11,
            "the overflowing space moves to the next line"
        );
        assert_eq!(narrow.lines()[1].start(), 11);
    }

    #[test]
    fn select_all_set_text_and_selection_direction() {
        let mut model = TextEditModel::new("hello");
        assert!(model.select_all());
        assert_eq!(model.selection(), 0..5);
        assert!(!model.select_all());
        assert!(model.set_text("hi"));
        assert_eq!(model.text(), "hi");
        assert_eq!(model.selection(), 0..2, "the selection clamps to the new length");
        assert!(!model.set_text("hi"));
        assert!(model.set_text("line\r\nbreak"));
        assert_eq!(model.text(), "line\nbreak");
        assert!(model.set_selection_utf16_directed(0..4, true));
        let (range, reversed) = model.selection_utf16();
        assert_eq!(range, 0..4);
        assert!(reversed, "a backward selection puts the caret at the start");
        assert_eq!(model.caret(), 0);
        assert_eq!(model.anchor(), 4);
        assert!(model.set_selection_utf16(1..3));
        assert_eq!(model.selection(), 1..3);
        assert!(!model.set_selection_utf16(1..3));
        assert!(!model.unmark(), "no composition range to clear");
    }

    #[test]
    fn replace_range_and_mark_track_the_composition() {
        let mut model = TextEditModel::new("ab");
        assert!(model.select_all());
        let (inserted, changed) = model.replace_utf16_range(Some(0..2), "xy");
        assert!(changed);
        assert_eq!(inserted, 0..2);
        assert_eq!(model.text(), "xy");
        assert_eq!(model.selection_utf16(), (2..2, false));
        assert!(model.set_selection(0, 0));
        assert!(model.replace_and_mark_utf16(Some(0..0), "にほん", Some(3..3)));
        assert_eq!(model.text(), "にほんxy");
        assert_eq!(model.marked_utf16(), Some(0..3));
        assert_eq!(model.selection_utf16().0, 3..3);
        assert!(model.replace_and_mark_utf16(None, "日本", Some(1..1)));
        assert_eq!(model.text(), "日本xy");
        assert_eq!(model.marked_utf16(), Some(0..2));
        assert_eq!(model.selection_utf16().0, 1..1);
        assert!(model.unmark());
        assert_eq!(model.marked_utf16(), None);
        let (_, changed) = model.replace_utf16_range(None, "!");
        assert!(changed);
        assert_eq!(model.text(), "日!本xy", "after unmark, edits follow the caret");
        assert_eq!(model.length_utf16(), 5);
        assert_eq!(model.text_for_utf16_range(0..1), "日");
        assert_eq!(model.text_for_utf16_range(1..2), "!");
        let mut empty = TextEditModel::new("");
        assert!(!empty.replace_and_mark_utf16(Some(0..0), "", None));
        assert_eq!(empty.marked_utf16(), None);
    }

    #[test]
    fn utf16_ranges_respect_astral_characters() {
        let mut model = TextEditModel::new("a😀b");
        assert_eq!(model.length_utf16(), 4);
        assert_eq!(model.text_for_utf16_range(0..2), "a");
        assert_eq!(model.text_for_utf16_range(1..3), "😀");
        assert_eq!(model.text_for_utf16_range(3..4), "b");
        assert!(model.set_selection(1, 1));
        let layout = layout_of(&model, None);
        assert!(model.move_caret(TextMovement::Right, false, &layout));
        assert_eq!(model.caret(), 5, "moves over the whole astral char");
        assert!(model.move_caret(TextMovement::Left, false, &layout));
        assert_eq!(model.caret(), 1);
        let (_, changed) = model.replace_utf16_range(Some(1..3), "X");
        assert!(changed);
        assert_eq!(model.text(), "aXb");
        assert_eq!(model.selection(), 2..2);
        assert!(model.set_selection_utf16(0..4));
        assert_eq!(model.selection(), 0..3, "the range clamps to the text length");
    }

    #[test]
    fn layout_of_empty_trailing_newline_and_hard_breaks() {
        let empty = TextEditModel::new("");
        let layout = layout_of(&empty, Some(100.0));
        assert_eq!(layout.line_count(), 1);
        assert_eq!((layout.lines()[0].start(), layout.lines()[0].end()), (0, 0));
        assert!(!layout.lines()[0].hard_break());
        assert_eq!(layout.line_height(), 20.0);
        assert_eq!(layout.cell_width(), 10.0);
        assert_eq!(empty.caret_rect(&layout), (0.0, 0.0, 20.0));

        let trailing = TextEditModel::new("a\n");
        let layout = layout_of(&trailing, None);
        assert_eq!(layout.line_count(), 2);
        assert_eq!((layout.lines()[0].start(), layout.lines()[0].end()), (0, 1));
        assert!(layout.lines()[0].hard_break());
        assert_eq!((layout.lines()[1].start(), layout.lines()[1].end()), (2, 2));
        assert!(!layout.lines()[1].hard_break());
        assert_eq!(
            trailing.caret_rect(&layout),
            (0.0, 20.0, 20.0),
            "the caret sits on the empty last line"
        );
        assert_eq!(
            layout.caret_rect(1),
            (10.0, 0.0, 20.0),
            "caret before the newline is at line 0 end"
        );
        assert_eq!(
            layout.caret_rect(2),
            (0.0, 20.0, 20.0),
            "caret after the newline starts line 1"
        );

        let breaks = TextEditModel::new("ab\n\ncd");
        let layout = layout_of(&breaks, Some(50.0));
        assert_eq!(
            layout.line_count(),
            3,
            "an empty hard-broken line still occupies a line"
        );
        assert_eq!(
            layout
                .lines()
                .iter()
                .map(|line| (line.start(), line.end(), line.hard_break()))
                .collect::<Vec<_>>(),
            vec![(0, 2, true), (3, 3, true), (4, 6, false)]
        );
    }

    #[test]
    fn caret_and_selection_geometry_with_wrapping_and_reversed_selection() {
        let mut model = TextEditModel::new("abcd\nefghij");
        let layout = layout_of(&model, Some(40.0));
        assert_eq!(
            layout
                .lines()
                .iter()
                .map(|line| (line.start(), line.end(), line.hard_break()))
                .collect::<Vec<_>>(),
            vec![(0, 4, true), (5, 9, false), (9, 11, false)],
            "a 40px width wraps `efghij` after 4 chars"
        );
        assert_eq!(
            model.caret_rect(&layout),
            (20.0, 40.0, 20.0),
            "caret at the document end"
        );
        assert_eq!(
            model.selection_rects(&layout),
            Vec::new(),
            "a collapsed selection paints nothing"
        );

        assert!(model.set_selection(0, 6));
        let (selected, reversed) = model.selection_utf16();
        assert_eq!(selected, 0..6);
        assert!(!reversed);
        assert_eq!(
            rect_tuples(&model.selection_rects(&layout)),
            vec![(0.0, 0.0, 50.0, 20.0), (0.0, 20.0, 10.0, 20.0),],
            "the newline cell is one character wide and the selection continues on the next line"
        );

        assert!(model.set_selection(6, 0));
        let (selected, reversed) = model.selection_utf16();
        assert_eq!(selected, 0..6);
        assert!(reversed, "the painted rectangles do not depend on direction");
        assert_eq!(
            rect_tuples(&model.selection_rects(&layout)),
            vec![(0.0, 0.0, 50.0, 20.0), (0.0, 20.0, 10.0, 20.0)]
        );

        assert!(model.set_selection(4, 5));
        let layout = layout_of(&model, Some(40.0));
        assert_eq!(
            rect_tuples(&model.selection_rects(&layout)),
            vec![(40.0, 0.0, 10.0, 20.0)],
            "selecting only the newline paints its cell at the line end"
        );

        assert!(model.set_selection(2, 8));
        let layout = layout_of(&model, Some(40.0));
        assert_eq!(
            rect_tuples(&model.selection_rects(&layout)),
            vec![(20.0, 0.0, 30.0, 20.0), (0.0, 20.0, 30.0, 20.0),]
        );
    }

    #[test]
    fn marked_rects_cover_the_composition_range() {
        let mut model = TextEditModel::new("ab");
        assert!(model.set_selection(1, 1));
        assert!(model.replace_and_mark_utf16(Some(1..1), "XY", Some(0..0)));
        let layout = layout_of(&model, None);
        assert_eq!(model.text(), "aXYb");
        assert_eq!(model.marked(), Some(1..3));
        assert_eq!(rect_tuples(&model.marked_rects(&layout)), vec![(10.0, 0.0, 20.0, 20.0)]);
        let mut wrapped = TextEditModel::new("abcdef");
        assert!(wrapped.select_all());
        assert!(wrapped.replace_and_mark_utf16(Some(0..6), "abcd\nef", None));
        let layout = layout_of(&wrapped, Some(100.0));
        assert_eq!(
            rect_tuples(&wrapped.marked_rects(&layout)),
            vec![(0.0, 0.0, 50.0, 20.0), (0.0, 20.0, 20.0, 20.0),],
            "the composition range spans the hard break"
        );
    }

    #[test]
    fn byte_for_point_maps_coordinates_to_boundaries() {
        let model = TextEditModel::new("abc\ndef");
        let layout = layout_of(&model, None);
        assert_eq!(layout.byte_for_point(0.0, 0.0), 0);
        assert_eq!(
            layout.byte_for_point(25.0, 0.0),
            2,
            "x=25 is nearest the boundary at 30"
        );
        assert_eq!(layout.byte_for_point(99.0, 0.0), 3, "clamps to the end of the line");
        assert_eq!(
            layout.byte_for_point(5.0, 35.0),
            4,
            "y in the second line maps to line 1"
        );
        assert_eq!(layout.byte_for_point(-5.0, -5.0), 0);
        assert_eq!(layout.byte_for_point(f32::NAN, f32::NAN), 0);
    }
}
