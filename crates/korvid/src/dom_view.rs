//! GPUI rendering, text measurement and input forwarding for the DOM layer
//! (`"korvid/dom"`, ADR 030, `docs/dom-layer.md` task 3).
//!
//! [`DomView`] is the GPUI `Element` behind `domView()`: it sizes itself to the
//! window's available space, feeds the element's bounds to the host viewport,
//! flushes styles and layout, and paints the host display list with quads and
//! shaped text. `bounds.size` is treated as CSS pixels 1:1 (no scale-factor
//! conversion in phase 1), so DOM coordinates equal window coordinates minus
//! the element's origin.
//!
//! [`GpuiTextMeasure`] is the [`web::TextMeasure`] a real window installs into
//! the host. It measures with GPUI's text system (proportional advances) and
//! exposes the same line-height rule as the painter: `line_height` when the
//! style sets one, else `font_size * DOM_LINE_HEIGHT_FACTOR`. Both paths call
//! [`line_height_px`] so layout and paint cannot drift.
//!
//! Input: the DOM root is a focusable GPUI `div` wrapping the element. Pointer
//! events hit-test the DOM tree on the host and dispatch through JS
//! (`__korvid_dom_dispatch`); key events reach the wrapped element only while
//! the GPUI focus handle is focused (clicking the DOM root focuses it) and are
//! routed by JS to `document.activeElement`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, Bounds, ContentMask, DefiniteLength, Element, ElementId, ElementInputHandler, Entity, FocusHandle,
    Font, FontWeight, GlobalElementId, Hsla, InspectorElementId, LayoutId, Length, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, ScrollDelta, ScrollEvent, SharedString, Style, TextAlign,
    TextRun, Window, div, fill, point, px,
};
use web::canvas::{CanvasOp, CanvasTextBaseline, PathOp};
use web::{PaintItem, TextMeasure, TextStyle};

use crate::dom_editor::DomEditorInput;
use crate::dom_host::{DomFrame, EditorOverlay};
use crate::host::Shared;

/// Line height used when CSS `line-height` is `normal`: a 1.2 × font-size
/// multiple applied identically by [`GpuiTextMeasure`] and the painter.
pub(crate) const DOM_LINE_HEIGHT_FACTOR: f32 = 1.2;

/// CSS pixels per line when GPUI reports an inexact `ScrollDelta::Lines`
/// delta (wheel notches on a non-precise device); `ScrollDelta::Pixels` is
/// already in CSS px.
pub(crate) const WHEEL_LINE_PX: f32 = 20.0;

/// The focus-handle slot the DOM root element uses in a window's focus map.
pub(crate) const DOM_ROOT_FOCUS_ID: &str = "korvid:dom-root";

/// The resolved line height in px for a text style. One helper for measuring
/// and painting so the laid-out text height equals the painted line height.
pub(crate) fn line_height_px(style: &TextStyle) -> f32 {
    style.line_height.unwrap_or(style.font_size * DOM_LINE_HEIGHT_FACTOR)
}

/// Collapses whitespace runs to single spaces and trims, matching CSS
/// `white-space: normal` and [`web::FixedWidthMeasure`]. Both the measure and
/// the painter normalize with this so the laid-out width matches the painted
/// text. Whitespace includes newlines, so a text node renders as one line.
fn normalize_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// The first CSS `font-family` token, with quotes stripped. Generic CSS
/// families and an absent value map to `None` (GPUI's system UI font).
fn first_font_family(list: &str) -> Option<String> {
    for token in list.split(',') {
        let name = token.trim().trim_matches('\'').trim_matches('"').trim();
        if name.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "serif"
                | "sans-serif"
                | "monospace"
                | "cursive"
                | "fantasy"
                | "system-ui"
                | "ui-serif"
                | "ui-sans-serif"
                | "ui-monospace"
                | "ui-rounded"
        ) {
            continue;
        }
        return Some(name.to_owned());
    }
    None
}

/// Maps a `web` text style onto the GPUI font the measure and painter share.
/// The default family is GPUI's `.SystemUIFont`.
pub(crate) fn gpui_font(style: &TextStyle) -> Font {
    let mut font = Font::default();
    if let Some(family) = style.font_family.as_deref().and_then(first_font_family) {
        font.family = SharedString::from(family);
    }
    font.weight = FontWeight(style.font_weight as f32);
    font
}

/// A [`TextMeasure`] backed by GPUI's text system.
///
/// Width is the sum of per-character advances (`TextSystem::layout_width`), so
/// the default proportional font measures `"WWWW"` wider than `"iiii"`. Glyph
/// shaping clusters graphemes, but this measure sums per `char`, so combining
/// marks are not clustered and are counted as separate advances. Wrapping uses
/// GPUI's line wrapper at the available width and reports the widest wrapped
/// line; height is `lines * line_height_px(style)`.
pub(crate) struct GpuiTextMeasure {
    text_system: Arc<gpui::TextSystem>,
}

impl GpuiTextMeasure {
    pub(crate) fn new(text_system: Arc<gpui::TextSystem>) -> Self {
        Self { text_system }
    }
}

impl TextMeasure for GpuiTextMeasure {
    fn measure(&mut self, text: &str, style: &TextStyle, available_width: Option<f32>) -> (f32, f32) {
        let normalized = normalize_whitespace(text);
        if normalized.is_empty() || !style.font_size.is_finite() || style.font_size <= 0.0 {
            return (0.0, 0.0);
        }
        let line_height = line_height_px(style);
        let font = gpui_font(style);
        let font_id = self.text_system.resolve_font(&font);
        let font_size = px(style.font_size);
        // Cumulative advance at each byte offset, so a wrap boundary (a byte
        // index from GPUI's line wrapper) maps straight to a line width.
        let mut prefix: Vec<(usize, f32)> = Vec::with_capacity(normalized.len() + 1);
        prefix.push((0, 0.0));
        let mut total = 0.0f32;
        for (offset, ch) in normalized.char_indices() {
            total += f32::from(self.text_system.layout_width(font_id, font_size, ch));
            prefix.push((offset + ch.len_utf8(), total));
        }
        let Some(max_width) = available_width else {
            return (total, line_height);
        };
        let max_width = if max_width.is_finite() && max_width > 0.0 {
            max_width
        } else {
            0.0
        };
        if total <= max_width {
            return (total, line_height);
        }
        let width_at = |byte: usize| -> f32 {
            match prefix.binary_search_by_key(&byte, |(offset, _)| *offset) {
                Ok(index) => prefix[index].1,
                Err(0) => 0.0,
                Err(index) => prefix[index - 1].1,
            }
        };
        let mut wrapper = self.text_system.line_wrapper(font, font_size);
        let fragments = [gpui::LineFragment::Text {
            text: normalized.as_str(),
        }];
        let boundaries: Vec<gpui::Boundary> = wrapper
            .wrap_line(&fragments, px(max_width), gpui::IndentAdjustment::NoIndent)
            .collect();
        let mut widest = 0.0f32;
        let mut start = 0usize;
        for boundary in &boundaries {
            let end = boundary.ix.clamp(start, normalized.len());
            widest = widest.max(width_at(end) - width_at(start));
            start = end;
        }
        widest = widest.max(width_at(normalized.len()) - width_at(start));
        let lines = boundaries.len() + 1;
        (widest.max(0.0), lines as f32 * line_height)
    }

    fn measure_preformatted(&mut self, text: &str, style: &TextStyle, available_width: Option<f32>) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, line_height_px(style).max(0.0));
        }
        if !style.font_size.is_finite() || style.font_size <= 0.0 {
            return (0.0, 0.0);
        }
        let line_height = line_height_px(style);
        let font = gpui_font(style);
        let font_id = self.text_system.resolve_font(&font);
        let font_size = px(style.font_size);
        let mut lines = 0usize;
        let mut widest = 0.0f32;
        for paragraph in text.split('\n') {
            let mut total = 0.0f32;
            let mut prefix: Vec<(usize, f32)> = Vec::with_capacity(paragraph.len() + 1);
            prefix.push((0, 0.0));
            for (offset, character) in paragraph.char_indices() {
                total += f32::from(self.text_system.layout_width(font_id, font_size, character));
                prefix.push((offset + character.len_utf8(), total));
            }
            let Some(max_width) = available_width.filter(|width| width.is_finite() && *width > 0.0) else {
                lines += 1;
                widest = widest.max(total);
                continue;
            };
            if total <= max_width {
                lines += 1;
                widest = widest.max(total);
                continue;
            }
            let width_at = |byte: usize| -> f32 {
                match prefix.binary_search_by_key(&byte, |(offset, _)| *offset) {
                    Ok(index) => prefix[index].1,
                    Err(0) => 0.0,
                    Err(index) => prefix[index - 1].1,
                }
            };
            let mut wrapper = self.text_system.line_wrapper(font.clone(), font_size);
            let fragments = [gpui::LineFragment::Text { text: paragraph }];
            let boundaries: Vec<gpui::Boundary> = wrapper
                .wrap_line(&fragments, px(max_width), gpui::IndentAdjustment::NoIndent)
                .collect();
            let mut start = 0usize;
            for boundary in &boundaries {
                let end = boundary.ix.clamp(start, paragraph.len());
                widest = widest.max(width_at(end) - width_at(start));
                start = end;
            }
            widest = widest.max(width_at(paragraph.len()) - width_at(start));
            lines += boundaries.len() + 1;
        }
        (widest.max(0.0), lines as f32 * line_height)
    }
}

fn to_gpui_rgba(color: web::Rgba) -> gpui::Rgba {
    gpui::Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: color.a,
    }
}

fn to_hsla(color: web::Rgba) -> Hsla {
    Hsla::from(to_gpui_rgba(color))
}

fn translate_rect(rect: web::Rect, origin: Point<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: point(origin.x + px(rect.x), origin.y + px(rect.y)),
        size: gpui::size(px(rect.width.max(0.0)), px(rect.height.max(0.0))),
    }
}

fn item_clip(item: &PaintItem) -> Option<web::Rect> {
    match item {
        PaintItem::Fill { clip, .. } => *clip,
        PaintItem::Border { clip, .. } => *clip,
        PaintItem::Text { clip, .. } => *clip,
        PaintItem::Canvas { clip, .. } => *clip,
    }
}

fn paint_item(item: &PaintItem, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    match item {
        PaintItem::Fill {
            rect, color, radius, ..
        } => {
            let mut quad = fill(translate_rect(*rect, origin), to_gpui_rgba(*color));
            quad.corner_radii = gpui::Corners::all(px(radius.max(0.0)));
            window.paint_quad(quad);
        }
        PaintItem::Border {
            rect,
            color,
            widths,
            radius,
            ..
        } => {
            let mut quad = fill(translate_rect(*rect, origin), gpui::transparent_black());
            quad.border_color = to_hsla(*color);
            quad.border_widths = gpui::Edges {
                top: px(widths.top.max(0.0)),
                right: px(widths.right.max(0.0)),
                bottom: px(widths.bottom.max(0.0)),
                left: px(widths.left.max(0.0)),
            };
            quad.corner_radii = gpui::Corners::all(px(radius.max(0.0)));
            window.paint_quad(quad);
        }
        PaintItem::Text {
            rect,
            text,
            style,
            color,
            preserve_whitespace,
            ..
        } => {
            let content = if *preserve_whitespace {
                text.clone()
            } else {
                normalize_whitespace(text)
            };
            if content.is_empty() || !style.font_size.is_finite() || style.font_size <= 0.0 {
                return;
            }
            let run = TextRun {
                len: content.len(),
                font: gpui_font(style),
                color: to_hsla(*color),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let wrap_width = px(rect.width.max(0.0));
            let shaped = window.text_system().shape_text(
                SharedString::from(content),
                px(style.font_size),
                &[run],
                Some(wrap_width),
                None,
            );
            let origin = point(origin.x + px(rect.x), origin.y + px(rect.y));
            match shaped {
                Ok(lines) => {
                    let line_height = px(line_height_px(style));
                    for line in &lines {
                        if let Err(error) = line.paint(origin, line_height, TextAlign::Left, None, window, cx) {
                            eprintln!("korvid: DOM text paint failed: {error}");
                        }
                    }
                }
                Err(error) => eprintln!("korvid: DOM text shaping failed: {error}"),
            }
        }
        PaintItem::Canvas {
            rect,
            bitmap_width,
            bitmap_height,
            ops,
            ..
        } => paint_canvas(*rect, *bitmap_width, *bitmap_height, ops, origin, window, cx),
    }
}

/// Paints a `<canvas>` display list: the recorded operations are in bitmap
/// coordinates and are mapped onto the CSS content box `rect` by
/// `(rect size / bitmap size)`, then offset by the DOM root's `origin`.
///
/// Recorded approximations:
/// - `StrokeRect` paints GPUI borders inside the rect (a browser centres the
///   stroke on the path).
/// - Paths use GPUI's `PathBuilder`: fills follow the default even-odd rule
///   (`fill()` cannot select non-zero) and strokes are expanded into a filled
///   outline with butt caps and miter joins by the fill/paint layer, not round
///   caps/joins; a non-uniform bitmap-to-box scale uses the smaller axis factor
///   for the stroke width.
/// - Text is one shaped line; `y` is the baseline (approximated from the
///   shaped line's ascent), the top of the line box or its vertical centre per
///   `textBaseline`; the font size scales by the vertical factor only (GPUI
///   cannot stretch glyphs horizontally).
fn paint_canvas(
    rect: web::Rect,
    bitmap_width: f32,
    bitmap_height: f32,
    ops: &[CanvasOp],
    origin: Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    if !(rect.width > 0.0 && rect.height > 0.0 && bitmap_width > 0.0 && bitmap_height > 0.0) {
        return;
    }
    let scale_x = rect.width / bitmap_width;
    let scale_y = rect.height / bitmap_height;
    if !scale_x.is_finite() || !scale_y.is_finite() {
        return;
    }
    let left = origin.x + px(rect.x);
    let top = origin.y + px(rect.y);
    let map = |x: f32, y: f32| point(left + px(x * scale_x), top + px(y * scale_y));
    let map_rect = |r: web::Rect| Bounds {
        origin: map(r.x, r.y),
        size: gpui::size(px(r.width * scale_x), px(r.height * scale_y)),
    };
    for op in ops {
        match op {
            CanvasOp::FillRect { rect, color } => {
                window.paint_quad(fill(map_rect(*rect), to_gpui_rgba(*color)));
            }
            CanvasOp::StrokeRect {
                rect,
                color,
                line_width,
            } => {
                let mut quad = fill(map_rect(*rect), gpui::transparent_black());
                quad.border_color = to_hsla(*color);
                quad.border_widths = gpui::Edges {
                    top: px(line_width * scale_y),
                    right: px(line_width * scale_x),
                    bottom: px(line_width * scale_y),
                    left: px(line_width * scale_x),
                };
                window.paint_quad(quad);
            }
            CanvasOp::FillPath { ops, color } => {
                if let Some(path) = build_canvas_path(ops, &map, PathBuilder::fill()) {
                    window.paint_path(path, to_hsla(*color));
                }
            }
            CanvasOp::StrokePath { ops, color, line_width } => {
                let width = px(line_width * scale_x.min(scale_y));
                if let Some(path) = build_canvas_path(ops, &map, PathBuilder::stroke(width)) {
                    window.paint_path(path, to_hsla(*color));
                }
            }
            CanvasOp::FillText {
                x,
                y,
                text,
                style,
                color,
                align,
                baseline,
            } => paint_canvas_text(*x, *y, text, style, *color, align, baseline, scale_y, &map, window, cx),
        }
    }
}

fn build_canvas_path(
    ops: &[PathOp],
    map: &impl Fn(f32, f32) -> Point<Pixels>,
    mut builder: PathBuilder,
) -> Option<gpui::Path> {
    for op in ops {
        match op {
            PathOp::MoveTo { x, y } => builder.move_to(map(*x, *y)),
            PathOp::LineTo { x, y } => builder.line_to(map(*x, *y)),
            PathOp::Close => builder.close(),
        }
    }
    match builder.build() {
        Ok(path) => Some(path),
        Err(error) => {
            eprintln!("korvid: DOM canvas path could not be painted: {error}");
            None
        }
    }
}

/// Shapes and paints one canvas text run. `y` is in bitmap coordinates and is
/// interpreted per `baseline`: the shaped line's top edge (`top`), its vertical
/// centre (`middle`) or its baseline (`alphabetic`, the default).
#[allow(clippy::too_many_arguments)]
fn paint_canvas_text(
    x: f32,
    y: f32,
    text: &str,
    style: &TextStyle,
    color: web::Rgba,
    align: &web::TextAlign,
    baseline: &CanvasTextBaseline,
    scale_y: f32,
    map: &impl Fn(f32, f32) -> Point<Pixels>,
    window: &mut Window,
    cx: &mut App,
) {
    let normalized = normalize_whitespace(text);
    if normalized.is_empty() {
        return;
    }
    let mut scaled = style.clone();
    scaled.font_size = style.font_size * scale_y;
    scaled.line_height = style.line_height.map(|height| height * scale_y);
    if !scaled.font_size.is_finite() || scaled.font_size <= 0.0 {
        return;
    }
    let run = TextRun {
        len: normalized.len(),
        font: gpui_font(&scaled),
        color: to_hsla(color),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window
        .text_system()
        .shape_line(SharedString::from(normalized), px(scaled.font_size), &[run], None);
    let line_height = px(line_height_px(&scaled));
    // GPUI paints a shaped line's baseline at
    // `top + (line_height - ascent - descent) / 2 + ascent`.
    let baseline_offset = (line_height - shaped.ascent - shaped.descent) * 0.5 + shaped.ascent;
    let top_offset = match baseline {
        CanvasTextBaseline::Top => px(0.0),
        CanvasTextBaseline::Middle => line_height * 0.5,
        CanvasTextBaseline::Alphabetic => baseline_offset,
    };
    let x_offset = match align {
        web::TextAlign::Center => shaped.width() * -0.5,
        web::TextAlign::Right => -shaped.width(),
        web::TextAlign::Left | web::TextAlign::Justify => px(0.0),
    };
    let anchor = map(x, y);
    let origin = point(anchor.x + x_offset, anchor.y - top_offset);
    if let Err(error) = shaped.paint(origin, line_height, TextAlign::Left, None, window, cx) {
        eprintln!("korvid: DOM canvas text paint failed: {error}");
    }
}

/// The GPUI element that paints one document's display list and the attached
/// editor's caret/selection overlay, and registers the input handler.
pub(crate) struct DomView {
    shared: Shared,
    window_id: u64,
    /// The element's window-space origin, read by the pointer listeners to
    /// turn window coordinates into DOM-local coordinates.
    origin: Rc<RefCell<Point<Pixels>>>,
    focus_handle: FocusHandle,
    editor_input: Entity<DomEditorInput>,
}

impl Element for DomView {
    type RequestLayoutState = ();
    type PrepaintState = DomFrame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = Length::Definite(DefiniteLength::Fraction(1.0));
        style.size.height = Length::Definite(DefiniteLength::Fraction(1.0));
        let layout_id = window.request_layout(style, [], cx);
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        _window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        *self.origin.borrow_mut() = bounds.origin;
        self.shared.dom_prepaint(self.window_id, bounds, cx).unwrap_or_default()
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
        let origin = bounds.origin;
        let items = &prepaint.paint.items;
        let mut index = 0;
        while index < items.len() {
            let clip = item_clip(&items[index]);
            let mut end = index + 1;
            while end < items.len() && item_clip(&items[end]) == clip {
                end += 1;
            }
            let mask = clip.map(|rect| ContentMask {
                bounds: translate_rect(rect, origin),
            });
            window.with_content_mask(mask, |window| {
                for item in &items[index..end] {
                    paint_item(item, origin, window, cx);
                }
            });
            index = end;
        }
        if let Some(editor) = &prepaint.editor {
            paint_editor_overlay(editor, origin, window);
            let input_bounds = translate_rect(editor.content, origin);
            window.handle_input(
                &self.focus_handle,
                ElementInputHandler::new(input_bounds, self.editor_input.clone()),
                cx,
            );
        }
    }
}

/// The selection highlight colour (matching the single-line input).
fn editor_selection_color() -> Hsla {
    Hsla {
        h: 0.6,
        s: 0.85,
        l: 0.55,
        a: 0.35,
    }
}

/// Paints the attached editor's selection, IME composition underline and
/// caret, clipped to the editing element's content box. Selection and marked
/// rectangles are relative to the content box origin (`editor.caret` is in
/// viewport coordinates, matching the selection rectangles).
fn paint_editor_overlay(editor: &EditorOverlay, origin: Point<Pixels>, window: &mut Window) {
    let clip = ContentMask {
        bounds: translate_rect(editor.content, origin),
    };
    window.with_content_mask(Some(clip), |window| {
        for rect in &editor.selection {
            window.paint_quad(fill(translate_rect(*rect, origin), editor_selection_color()));
        }
        let underlined = to_hsla(editor.color);
        for rect in &editor.marked {
            let underline = web::Rect {
                x: rect.x,
                y: rect.bottom() - 1.0,
                width: rect.width,
                height: 1.0,
            };
            window.paint_quad(fill(translate_rect(underline, origin), underlined));
        }
        let (x, y, height) = editor.caret;
        let caret = web::Rect {
            x,
            y,
            width: 1.0,
            height: height.max(1.0),
        };
        window.paint_quad(fill(translate_rect(caret, origin), to_hsla(editor.color)));
    });
}

fn button_name(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Navigate(gpui::NavigationDirection::Back) => "back",
        MouseButton::Navigate(gpui::NavigationDirection::Forward) => "forward",
    }
}

fn modifiers_json(modifiers: gpui::Modifiers) -> serde_json::Value {
    serde_json::json!({
        "alt": modifiers.alt,
        "control": modifiers.control,
        "shift": modifiers.shift,
        "platform": modifiers.platform,
        "function": modifiers.function,
    })
}

fn local_position(origin: &Rc<RefCell<Point<Pixels>>>, position: Point<Pixels>) -> (f32, f32) {
    let origin = *origin.borrow();
    (f32::from(position.x - origin.x), f32::from(position.y - origin.y))
}

fn pointer_payload(
    kind: &str,
    origin: &Rc<RefCell<Point<Pixels>>>,
    position: Point<Pixels>,
    button: Option<MouseButton>,
    click_count: usize,
    modifiers: gpui::Modifiers,
) -> String {
    let (x, y) = local_position(origin, position);
    serde_json::json!({
        "kind": kind,
        "x": x,
        "y": y,
        "button": button.map(button_name),
        "clickCount": click_count,
        "modifiers": modifiers_json(modifiers),
    })
    .to_string()
}

fn key_payload(kind: &str, keystroke: &gpui::Keystroke) -> String {
    serde_json::json!({
        "kind": kind,
        "key": keystroke.key,
        "modifiers": modifiers_json(keystroke.modifiers),
    })
    .to_string()
}

/// The wheel payload: CSS px deltas (`Lines` converted at [`WHEEL_LINE_PX`])
/// and DOM-local (window minus the element origin) CSS px coordinates.
fn wheel_payload(
    origin: &Rc<RefCell<Point<Pixels>>>,
    position: Point<Pixels>,
    delta: ScrollDelta,
    modifiers: gpui::Modifiers,
) -> String {
    let (x, y) = local_position(origin, position);
    let (delta_x, delta_y) = match delta {
        ScrollDelta::Pixels(delta) => (f32::from(delta.x), f32::from(delta.y)),
        ScrollDelta::Lines(delta) => (delta.x * WHEEL_LINE_PX, delta.y * WHEEL_LINE_PX),
    };
    serde_json::json!({
        "kind": "wheel",
        "x": x,
        "y": y,
        "deltaX": delta_x,
        "deltaY": delta_y,
        "modifiers": modifiers_json(modifiers),
    })
    .to_string()
}

/// Builds the GPUI element for a `domView()` descriptor: a focusable root that
/// fills the available space, forwards pointer and key events to the host's
/// DOM dispatch and paints the document through [`DomView`].
pub(crate) fn build(shared: &Shared, window_id: u64, cx: &mut App) -> AnyElement {
    let focus_handle = shared.focus_handle_for(window_id, DOM_ROOT_FOCUS_ID, cx);
    let editor_input = shared.dom_editor_input_entity(window_id, cx);
    let origin: Rc<RefCell<Point<Pixels>>> = Rc::new(RefCell::new(point(px(0.0), px(0.0))));

    let down_origin = origin.clone();
    let down_shared = shared.clone();
    let down = move |event: &MouseDownEvent, _window: &mut Window, cx: &mut App| {
        let payload = pointer_payload(
            "mousedown",
            &down_origin,
            event.position,
            Some(event.button),
            event.click_count,
            event.modifiers,
        );
        down_shared.dispatch_dom_event(window_id, "mousedown", &payload, cx);
    };

    let move_origin = origin.clone();
    let move_shared = shared.clone();
    let moved = move |event: &MouseMoveEvent, _window: &mut Window, cx: &mut App| {
        let payload = pointer_payload(
            "mousemove",
            &move_origin,
            event.position,
            event.pressed_button,
            0,
            event.modifiers,
        );
        move_shared.dispatch_dom_event(window_id, "mousemove", &payload, cx);
    };

    let up_origin = origin.clone();
    let up_shared = shared.clone();
    let up = move |event: &MouseUpEvent, _window: &mut Window, cx: &mut App| {
        let payload = pointer_payload(
            "mouseup",
            &up_origin,
            event.position,
            Some(event.button),
            event.click_count,
            event.modifiers,
        );
        up_shared.dispatch_dom_event(window_id, "mouseup", &payload, cx);
    };

    let key_down_shared = shared.clone();
    let key_down = move |event: &gpui::KeyDownEvent, _window: &mut Window, cx: &mut App| {
        let payload = key_payload("keydown", &event.keystroke);
        if key_down_shared.dispatch_dom_key_down(window_id, &payload, cx) {
            cx.stop_propagation();
        }
    };

    let key_up_shared = shared.clone();
    let key_up = move |event: &gpui::KeyUpEvent, _window: &mut Window, cx: &mut App| {
        let payload = key_payload("keyup", &event.keystroke);
        key_up_shared.dispatch_dom_event(window_id, "keyup", &payload, cx);
    };

    let wheel_origin = origin.clone();
    let wheel_shared = shared.clone();
    let wheel = move |event: &ScrollEvent, _window: &mut Window, cx: &mut App| {
        let payload = wheel_payload(&wheel_origin, event.position, event.delta, event.modifiers);
        wheel_shared.dispatch_dom_event(window_id, "wheel", &payload, cx);
    };

    let mut root = div()
        .id("korvid-dom-root")
        .size_full()
        .track_focus(&focus_handle)
        .on_any_mouse_down(down)
        .on_mouse_move(moved)
        .on_scroll(wheel)
        .on_key_down(key_down)
        .on_key_up(key_up);
    root.interactivity().on_any_mouse_up(up);
    root.child(DomView {
        shared: shared.clone(),
        window_id,
        origin,
        focus_handle,
        editor_input,
    })
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use gpui::{EntityInputHandler, Modifiers, TestAppContext, VisualTestContext, px, size};

    use crate::dom_host::MAX_RESIZE_DELIVERY_ROUNDS;
    use crate::host::Shared;
    use crate::host_builder::HostBuilder;
    use crate::runner::Bundle;

    const DOM_WINDOW_APP: &str = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  const style = document.createElement("style");
  style.textContent = [
    "body { margin: 0; }",
    "#header { height: 32px; width: 100%; }",
    "#content { position: relative; display: flex; flex-direction: row; width: 100%; height: 100px; }",
    "#sidebar { width: 200px; height: 100px; }",
    "#pane { width: 100px; height: 100px; }",
    "#cover { position: absolute; left: 0; top: 0; width: 100px; height: 50px; }",
    "#field { position: absolute; left: 300px; top: 32px; width: 50px; height: 20px; }",
    "#scroller { position: absolute; left: 0; top: 150px; width: 200px; height: 100px; overflow: auto; }",
    "#tall { width: 100px; height: 300px; }",
  ].join("\n");
  document.head.appendChild(style);
  const header = document.createElement("div");
  header.id = "header";
  const content = document.createElement("div");
  content.id = "content";
  const sidebar = document.createElement("div");
  sidebar.id = "sidebar";
  sidebar.setAttribute("tabindex", "0");
  const pane = document.createElement("div");
  pane.id = "pane";
  const cover = document.createElement("div");
  cover.id = "cover";
  const field = document.createElement("div");
  field.id = "field";
  field.setAttribute("tabindex", "0");
  const scroller = document.createElement("div");
  scroller.id = "scroller";
  const tall = document.createElement("div");
  tall.id = "tall";
  scroller.appendChild(tall);
  content.appendChild(sidebar);
  content.appendChild(pane);
  content.appendChild(cover);
  content.appendChild(document.createTextNode("hello dom"));
  document.body.appendChild(header);
  document.body.appendChild(content);
  document.body.appendChild(field);
  document.body.appendChild(scroller);

  const events = [];
  globalThis.__domEvents = events;
  const targetName = (target) =>
    target === null || target === undefined ? "null" : target.id || target.nodeName;
  const record = (node, type, capture) => {
    node.addEventListener(
      type,
      (event) => {
        events.push(
          [
            type,
            targetName(event.target),
            event.eventPhase,
            event.clientX === undefined ? "" : event.clientX + "," + event.clientY,
          ].join(":"),
        );
      },
      capture,
    );
  };
  for (const type of ["mousedown", "mouseup", "click", "mousemove", "keydown", "keyup", "focus", "blur"]) {
    record(document, type, true);
    record(document, type, false);
  }
  record(sidebar, "mousedown", false);
  record(sidebar, "click", false);
  record(pane, "click", false);
  record(cover, "click", false);
  record(field, "focus", false);
  record(field, "blur", false);
  field.addEventListener("keydown", (event) => events.push("key:" + event.key));
  field.addEventListener("keyup", (event) => events.push("keyup:" + event.key));
  sidebar.addEventListener("click", () => {
    const added = document.createElement("div");
    added.id = "added";
    added.textContent = "added";
    document.body.appendChild(added);
  });

  globalThis.__domState = function () {
    const rect = (id) => {
      const element = document.getElementById(id);
      if (element === null) {
        return null;
      }
      const r = element.getBoundingClientRect();
      return [r.x, r.y, r.width, r.height];
    };
    return JSON.stringify({
      viewport: [window.innerWidth, window.innerHeight],
      active: targetName(document.activeElement),
      header: rect("header"),
      sidebar: rect("sidebar"),
      added: rect("added"),
      timed: rect("timed"),
      passes: JSON.parse(globalThis.__korvid.domLayoutPasses()).passes,
    });
  };
  globalThis.__domEventsJson = function () {
    return JSON.stringify(events);
  };
  globalThis.__domClearEvents = function () {
    events.length = 0;
    return true;
  };
  globalThis.__domFocusField = function () {
    const element = document.getElementById("field");
    element.focus();
    return document.activeElement === element;
  };
  globalThis.__domBlurField = function () {
    document.getElementById("field").blur();
    return document.activeElement === document.body;
  };
  globalThis.__domScheduleTimed = function () {
    setTimeout(() => {
      const timed = document.createElement("div");
      timed.id = "timed";
      timed.textContent = "timed";
      document.body.appendChild(timed);
    }, 0);
    return true;
  };

  let preventWheel = false;
  let scrollEvents = 0;
  let lastWheel = null;
  scroller.addEventListener("wheel", (event) => {
    lastWheel = {
      target: targetName(event.target),
      currentIsScroller: event.currentTarget === scroller,
      deltaX: event.deltaX,
      deltaY: event.deltaY,
      clientX: event.clientX,
      clientY: event.clientY,
      bubbles: event.bubbles,
      cancelable: event.cancelable,
    };
    if (preventWheel) {
      event.preventDefault();
    }
  });
  scroller.addEventListener("scroll", () => {
    scrollEvents += 1;
  });
  globalThis.__domScroll = function () {
    const box = tall.getBoundingClientRect();
    return JSON.stringify({
      top: scroller.scrollTop,
      height: scroller.scrollHeight,
      client: scroller.clientHeight,
      tall: [box.x, box.y, box.width, box.height],
      scrollEvents: scrollEvents,
      lastWheel: lastWheel,
    });
  };
  globalThis.__domPreventWheel = function (flag) {
    preventWheel = Boolean(flag);
    return true;
  };
  globalThis.__domResetScroll = function () {
    scroller.scrollTop = 0;
    scrollEvents = 0;
    lastWheel = null;
    return true;
  };

  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;

    fn call_string(shared: &Shared, name: &str) -> String {
        match shared.call_global(name, &[]) {
            Ok(value) => match value.as_string() {
                Some(text) => text,
                None => panic!("{name} returned a non-string"),
            },
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    fn call_bool(shared: &Shared, name: &str) -> bool {
        match shared.call_global(name, &[]) {
            Ok(value) => value.as_boolean().unwrap_or(false),
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    fn call_bool_with(shared: &Shared, name: &str, argument: bool) -> bool {
        match shared.call_global(name, &[slag::JsValue::boolean(argument)]) {
            Ok(value) => value.as_boolean().unwrap_or(false),
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    fn scroll_state(shared: &Shared) -> serde_json::Value {
        let text = call_string(shared, "__domScroll");
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad scroll JSON: {error}: {text}"),
        }
    }

    fn scroll_event(position: Point<Pixels>, delta: ScrollDelta) -> ScrollEvent {
        ScrollEvent {
            position,
            delta,
            modifiers: Modifiers::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        }
    }

    fn dom_state(shared: &Shared) -> serde_json::Value {
        let text = call_string(shared, "__domState");
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad state JSON: {error}: {text}"),
        }
    }

    fn dom_events(shared: &Shared) -> Vec<String> {
        let text = call_string(shared, "__domEventsJson");
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad events JSON: {error}: {text}"),
        }
    }

    fn clear_events(shared: &Shared) {
        let _ = call_bool(shared, "__domClearEvents");
    }

    fn redraw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }

    const DOM_RESIZE_APP: &str = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  const style = document.createElement("style");
  style.textContent = [
    "body { margin: 0; }",
    "#fill { width: 100%; height: 40px; }",
    "#auto { width: 100px; }",
    "#loop { width: 100px; height: 10px; }",
  ].join("\n");
  document.head.appendChild(style);
  const fill = document.createElement("div");
  fill.id = "fill";
  const auto = document.createElement("div");
  auto.id = "auto";
  const loop = document.createElement("div");
  loop.id = "loop";
  document.body.appendChild(fill);
  document.body.appendChild(auto);
  document.body.appendChild(loop);
  const log = [];
  globalThis.__resizeLog = log;
  globalThis.__resizeLogJson = () => JSON.stringify(log);
  globalThis.__resizeClear = () => {
    log.length = 0;
    return true;
  };
  globalThis.__resizeFill = () => {
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        log.push({ id: entry.target.id, width: entry.contentRect.width, height: entry.contentRect.height });
      }
    });
    observer.observe(fill);
    globalThis.__fillObserver = observer;
    return true;
  };
  globalThis.__resizeAuto = () => {
    let appended = false;
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        log.push({ id: entry.target.id, width: entry.contentRect.width, height: entry.contentRect.height });
      }
      if (!appended) {
        appended = true;
        const child = document.createElement("div");
        child.style.height = "30px";
        auto.appendChild(child);
      }
    });
    observer.observe(auto);
    globalThis.__autoObserver = observer;
    return true;
  };
  globalThis.__resizeLoop = () => {
    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      log.push({ id: entry.target.id, width: entry.contentRect.width, height: entry.contentRect.height });
      loop.style.height = entry.contentRect.height + 5 + "px";
      loop.getBoundingClientRect();
    });
    observer.observe(loop);
    globalThis.__loopObserver = observer;
    return true;
  };
  globalThis.__resizeDisconnectAll = () => {
    for (const key of ["__fillObserver", "__autoObserver", "__loopObserver"]) {
      const observer = globalThis[key];
      if (observer !== undefined) {
        observer.disconnect();
      }
    }
    return true;
  };
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;

    fn open_dom_app(cx: &mut TestAppContext) -> (Shared, VisualTestContext) {
        open_app(cx, DOM_WINDOW_APP)
    }

    fn open_app(cx: &mut TestAppContext, source: &str) -> (Shared, VisualTestContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", source);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();
        redraw(&mut visual);
        (shared, visual)
    }

    fn resize_log(shared: &Shared) -> Vec<serde_json::Value> {
        let text = call_string(shared, "__resizeLogJson");
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad resize log JSON: {error}: {text}"),
        }
    }

    fn resize_heights(log: &[serde_json::Value]) -> Vec<f64> {
        log.iter()
            .map(|entry| entry["height"].as_f64().unwrap_or(f64::NAN))
            .collect()
    }

    #[gpui::test]
    fn gpui_text_measure_is_proportional_wraps_and_shares_the_paint_line_height(cx: &mut TestAppContext) {
        let mut measure = GpuiTextMeasure::new(cx.text_system().clone());
        let style = TextStyle {
            font_size: 16.0,
            font_weight: 400,
            font_family: None,
            line_height: None,
        };
        let single_line_height = line_height_px(&style);
        assert!(
            (single_line_height - 16.0 * DOM_LINE_HEIGHT_FACTOR).abs() < 0.001,
            "the default line height is font_size * {DOM_LINE_HEIGHT_FACTOR}"
        );
        let (wide, wide_height) = measure.measure("WWWW", &style, None);
        // The GPUI test platform's text system reports a uniform 0.6em advance
        // per glyph; a real window's system font is proportional. Assert the
        // measure follows GPUI's own per-character advances (not the headless
        // fixed-width 0.5em table) so the two backends are distinguishable.
        let font = gpui_font(&style);
        let font_id = cx.text_system().resolve_font(&font);
        let expected: f32 = "WWWW"
            .chars()
            .map(|ch| f32::from(cx.text_system().layout_width(font_id, px(16.0), ch)))
            .sum();
        assert!(
            (wide - expected).abs() < 0.01,
            "GPUI advances sum to {expected}, measured {wide}"
        );
        let headless = web::FixedWidthMeasure::default().measure("WWWW", &style, None);
        assert!(
            (wide - headless.0).abs() > 0.01,
            "the GPUI measure must not use the headless fixed-width table: {wide} vs {}",
            headless.0
        );
        assert!(
            (wide_height - single_line_height).abs() < 0.001,
            "a single line is line_height tall: {wide_height} vs {single_line_height}"
        );
        let (wrapped_width, wrapped_height) = measure.measure("hello world again", &style, Some(40.0));
        assert!(
            wrapped_width <= 40.001,
            "a wrapped line fits the available width: {wrapped_width}"
        );
        assert!(
            wrapped_height > single_line_height * 1.5,
            "a narrow width wraps to multiple lines: {wrapped_height}"
        );
        let lines = (wrapped_height / single_line_height).round() as u32;
        assert!(lines >= 2, "wrapped lines counted from height: {lines}");
        assert!(
            (wrapped_height - lines as f32 * single_line_height).abs() < 0.01,
            "height is lines * line_height: {wrapped_height} vs {lines} * {single_line_height}"
        );
        let mut explicit = style.clone();
        explicit.line_height = Some(20.0);
        let (_, explicit_height) = measure.measure("a", &explicit, None);
        assert!(
            (explicit_height - 20.0).abs() < 0.001,
            "an explicit line-height overrides the factor: {explicit_height}"
        );
    }

    #[gpui::test]
    fn dom_window_renders_lays_out_and_resizes(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_dom_app(cx);
        let window_size = visual.update(|window, _| window.viewport_size());
        let state = dom_state(&shared);
        assert_eq!(
            state["viewport"][0].as_f64().unwrap_or(0.0),
            f64::from(f32::from(window_size.width)).round(),
            "the DOM viewport follows the window width: {state}"
        );
        assert_eq!(
            state["viewport"][1].as_f64().unwrap_or(0.0),
            f64::from(f32::from(window_size.height)),
            "the DOM viewport follows the window height: {state}"
        );
        assert_eq!(state["header"][1].as_f64(), Some(0.0), "header top: {state}");
        assert_eq!(
            state["header"][2].as_f64(),
            Some(f64::from(f32::from(window_size.width)))
        );
        assert_eq!(state["header"][3].as_f64(), Some(32.0), "header height: {state}");
        assert_eq!(
            state["sidebar"][2].as_f64(),
            Some(200.0),
            "the sidebar keeps its 200px width: {state}"
        );
        assert_eq!(state["sidebar"][3].as_f64(), Some(100.0));
        assert_eq!(shared.dom_window_ids(), vec![1], "the DOM window is registered");

        let passes_before = state["passes"].as_u64().unwrap_or(0);
        visual.simulate_resize(size(px(600.0), px(400.0)));
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        let resized = dom_state(&shared);
        assert_eq!(resized["viewport"][0].as_f64(), Some(600.0), "resize: {resized}");
        assert_eq!(resized["viewport"][1].as_f64(), Some(400.0), "resize: {resized}");
        assert_eq!(resized["header"][2].as_f64(), Some(600.0), "header width: {resized}");
        assert_eq!(
            resized["passes"].as_u64(),
            Some(passes_before + 1),
            "the resize relayouts once: {resized}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_routes_pointer_and_key_input_and_repaints_on_mutations(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_dom_app(cx);
        clear_events(&shared);
        let passes_before = dom_state(&shared)["passes"].as_u64().unwrap_or(0);

        // A click inside the sidebar (x 0..200, y 32..132) targets it, not a sibling.
        visual.simulate_click(point(px(150.0), px(100.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let events = dom_events(&shared);
        for expected in [
            "mousedown:sidebar:1:150,100",
            "mousedown:sidebar:2:150,100",
            "mousedown:sidebar:3:150,100",
            "mouseup:sidebar:1:150,100",
            "click:sidebar:2:150,100",
        ] {
            assert!(
                events.iter().any(|line| line == expected),
                "missing `{expected}` in {events:?}"
            );
        }
        assert!(
            !events
                .iter()
                .any(|line| line.contains(":cover:") || line.contains(":pane:")),
            "a sibling outside the point must not receive the click: {events:?}"
        );
        assert!(
            events.iter().any(|line| line == "focus:sidebar:1:"),
            "mousedown on a tabindex element focuses it: {events:?}"
        );
        let state = dom_state(&shared);
        assert_eq!(state["active"], "sidebar", "focus moved on mousedown: {state}");
        assert!(
            state["added"].is_array(),
            "the click handler appended #added to the document: {state}"
        );
        assert_eq!(
            state["added"][2].as_f64(),
            state["viewport"][0].as_f64(),
            "the new block spans the body width: {state}"
        );
        assert_eq!(
            state["added"][3].as_f64(),
            Some(16.0 * f64::from(DOM_LINE_HEIGHT_FACTOR)),
            "the appended text line is painted at the measure's 1.2 line height: {state}"
        );
        assert!(
            state["passes"].as_u64().unwrap_or(0) > passes_before,
            "the mutation scheduled a repaint and layout: {state}"
        );

        // The absolutely positioned cover paints over the sidebar's top-left.
        clear_events(&shared);
        visual.simulate_click(point(px(50.0), px(50.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let events = dom_events(&shared);
        assert!(
            events.iter().any(|line| line == "click:cover:2:50,50"),
            "the covering sibling receives the click: {events:?}"
        );
        assert!(
            !events.iter().any(|line| line.starts_with("click:sidebar")),
            "the covered sidebar must not receive the click: {events:?}"
        );
        let state = dom_state(&shared);
        assert_eq!(
            state["active"], "body",
            "clicking a non-tabindex area returns focus to body: {state}"
        );

        // A sibling inside its own box receives its own click.
        clear_events(&shared);
        visual.simulate_click(point(px(250.0), px(100.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let events = dom_events(&shared);
        assert!(
            events.iter().any(|line| line == "click:pane:2:250,100"),
            "the side-by-side sibling receives its click: {events:?}"
        );

        // Mousemove hit-tests the DOM tree too.
        clear_events(&shared);
        visual.simulate_mouse_move(point(px(150.0), px(100.0)), None::<MouseButton>, Modifiers::none());
        visual.run_until_parked();
        let events = dom_events(&shared);
        assert!(
            events.iter().any(|line| line == "mousemove:sidebar:1:150,100")
                && events.iter().any(|line| line == "mousemove:sidebar:3:150,100"),
            "mousemove must hit-test the DOM tree: {events:?}"
        );

        // Clicking the DOM window focuses the GPUI root, so key events reach it.
        clear_events(&shared);
        visual.simulate_click(point(px(150.0), px(100.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        assert!(call_bool(&shared, "__domFocusField"), "field.focus() focuses the field");
        assert_eq!(dom_state(&shared)["active"], "field");
        clear_events(&shared);
        visual.simulate_keystrokes("a");
        cx.run_until_parked();
        let events = dom_events(&shared);
        assert!(
            events.iter().any(|line| line == "keydown:field:1:"),
            "keydown capture reaches the document for the active element: {events:?}"
        );
        assert!(
            events.iter().any(|line| line == "key:a"),
            "the active element receives keydown with the key: {events:?}"
        );
        let keystroke = match gpui::Keystroke::parse("a") {
            Ok(keystroke) => keystroke,
            Err(error) => panic!("parse keystroke: {error}"),
        };
        visual.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.run_until_parked();
        let events = dom_events(&shared);
        assert!(
            events.iter().any(|line| line == "keyup:a"),
            "the active element receives keyup: {events:?}"
        );

        // blur() returns activeElement to body and later keys target body.
        assert!(call_bool(&shared, "__domBlurField"), "field.blur() succeeds");
        assert_eq!(dom_state(&shared)["active"], "body");
        clear_events(&shared);
        visual.simulate_keystrokes("b");
        cx.run_until_parked();
        let events = dom_events(&shared);
        assert!(
            events.iter().any(|line| line == "keydown:body:1:"),
            "after blur keys target body: {events:?}"
        );

        // A timer mutation marks the DOM window dirty and repaints.
        let passes_before_timer = dom_state(&shared)["passes"].as_u64().unwrap_or(0);
        assert!(call_bool(&shared, "__domScheduleTimed"));
        cx.background_executor.advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
        visual.run_until_parked();
        redraw(&mut visual);
        let after_timer = dom_state(&shared);
        assert!(
            after_timer["timed"].is_array(),
            "the timer mutation rendered: {after_timer}"
        );
        assert!(
            after_timer["timed"][3].as_f64().unwrap_or(0.0) > 0.0,
            "the timed node has laid-out bounds: {after_timer}"
        );
        assert!(
            after_timer["passes"].as_u64().unwrap_or(0) > passes_before_timer,
            "the timer mutation ran a layout pass: {after_timer}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_wheel_scrolls_routes_wheel_and_scroll_events_and_repaints(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_dom_app(cx);
        let initial = scroll_state(&shared);
        assert_eq!(initial["top"].as_f64(), Some(0.0), "{initial}");
        assert_eq!(initial["height"].as_f64(), Some(300.0), "content height: {initial}");
        assert_eq!(initial["client"].as_f64(), Some(100.0), "padding box height: {initial}");
        assert_eq!(initial["tall"][1].as_f64(), Some(150.0), "child layout top: {initial}");
        assert_eq!(initial["tall"][3].as_f64(), Some(300.0), "child height: {initial}");

        let dirty_before = shared.dom_dirty_generation();
        visual.simulate_event(scroll_event(
            point(px(50.0), px(180.0)),
            ScrollDelta::Pixels(point(px(0.0), px(30.0))),
        ));
        visual.run_until_parked();
        cx.run_until_parked();
        let scrolled = scroll_state(&shared);
        assert_eq!(scrolled["top"].as_f64(), Some(30.0), "wheel default scroll: {scrolled}");
        assert_eq!(
            scrolled["scrollEvents"].as_u64(),
            Some(1),
            "scroll fired once on the container: {scrolled}"
        );
        let wheel = &scrolled["lastWheel"];
        assert_eq!(wheel["target"], "tall", "wheel targets the hit node: {scrolled}");
        assert_eq!(
            wheel["currentIsScroller"], true,
            "wheel bubbles to the scroll container: {scrolled}"
        );
        assert_eq!(wheel["deltaX"].as_f64(), Some(0.0), "{scrolled}");
        assert_eq!(wheel["deltaY"].as_f64(), Some(30.0), "{scrolled}");
        assert_eq!(wheel["clientX"].as_f64(), Some(50.0), "DOM-local x: {scrolled}");
        assert_eq!(wheel["clientY"].as_f64(), Some(180.0), "DOM-local y: {scrolled}");
        assert_eq!(wheel["bubbles"], true, "{scrolled}");
        assert_eq!(wheel["cancelable"], true, "{scrolled}");
        assert_eq!(
            scrolled["tall"][1].as_f64(),
            Some(120.0),
            "the child's border box moved up by the scroll offset: {scrolled}"
        );
        assert!(
            shared.dom_dirty_generation() > dirty_before,
            "the wheel default scroll marks DOM windows dirty"
        );
        let paints_before = shared.dom_paint_count();
        redraw(&mut visual);
        assert!(
            shared.dom_paint_count() > paints_before,
            "the scrolled frame was rendered again"
        );

        // Clamped at the content end: 300 content - 100 client = 200.
        visual.simulate_event(scroll_event(
            point(px(50.0), px(180.0)),
            ScrollDelta::Pixels(point(px(0.0), px(500.0))),
        ));
        visual.run_until_parked();
        cx.run_until_parked();
        let capped = scroll_state(&shared);
        assert_eq!(
            capped["top"].as_f64(),
            Some(200.0),
            "scroll caps at the content: {capped}"
        );

        // Line deltas convert at 20 CSS px per line.
        visual.simulate_event(scroll_event(
            point(px(50.0), px(180.0)),
            ScrollDelta::Lines(point(0.0, -2.0)),
        ));
        visual.run_until_parked();
        cx.run_until_parked();
        let lined = scroll_state(&shared);
        assert_eq!(
            lined["lastWheel"]["deltaY"].as_f64(),
            Some(-40.0),
            "2 lines up converts to -40px: {lined}"
        );
        assert_eq!(lined["top"].as_f64(), Some(160.0), "{lined}");

        // preventDefault suppresses the default scroll and the scroll event.
        assert!(call_bool_with(&shared, "__domPreventWheel", true));
        assert!(call_bool(&shared, "__domResetScroll"));
        visual.simulate_event(scroll_event(
            point(px(50.0), px(180.0)),
            ScrollDelta::Pixels(point(px(0.0), px(30.0))),
        ));
        visual.run_until_parked();
        cx.run_until_parked();
        let prevented = scroll_state(&shared);
        assert_eq!(
            prevented["top"].as_f64(),
            Some(0.0),
            "preventDefault suppresses the default scroll: {prevented}"
        );
        assert_eq!(prevented["scrollEvents"].as_u64(), Some(0), "{prevented}");
        assert_eq!(
            prevented["lastWheel"]["deltaY"].as_f64(),
            Some(30.0),
            "the wheel event still fired: {prevented}"
        );
        assert!(call_bool_with(&shared, "__domPreventWheel", false));
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_delivers_resize_observer_entries_during_prepaint(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, DOM_RESIZE_APP);
        let viewport = visual.update(|window, _| window.viewport_size());
        assert!(call_bool(&shared, "__resizeFill"));
        assert!(
            resize_log(&shared).is_empty(),
            "observing alone does not deliver a callback"
        );
        redraw(&mut visual);
        let log = resize_log(&shared);
        assert_eq!(
            log.len(),
            1,
            "the initial entry is delivered during the next paint: {log:?}"
        );
        assert_eq!(log[0]["id"], "fill");
        assert_eq!(
            log[0]["width"].as_f64(),
            Some(f64::from(f32::from(viewport.width))),
            "the initial content width follows the window viewport: {log:?}"
        );
        assert_eq!(log[0]["height"].as_f64(), Some(40.0), "{log:?}");

        // Without a size change no callback runs on later repaints.
        assert!(call_bool(&shared, "__resizeClear"));
        redraw(&mut visual);
        assert!(
            resize_log(&shared).is_empty(),
            "a repaint with no size change delivers nothing: {:?}",
            resize_log(&shared)
        );

        visual.simulate_resize(size(px(600.0), px(400.0)));
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        let resized = resize_log(&shared);
        assert_eq!(
            resized.len(),
            1,
            "a window resize delivers one entry for the resized element: {resized:?}"
        );
        assert_eq!(resized[0]["id"], "fill");
        assert_eq!(resized[0]["width"].as_f64(), Some(600.0), "{resized:?}");
        assert_eq!(resized[0]["height"].as_f64(), Some(40.0), "{resized:?}");

        assert!(call_bool(&shared, "__resizeClear"));
        redraw(&mut visual);
        assert!(
            resize_log(&shared).is_empty(),
            "no callback runs on the next repaint after the resize: {:?}",
            resize_log(&shared)
        );
        assert!(call_bool(&shared, "__resizeDisconnectAll"));
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_resize_observer_appended_content_is_delivered_next_frame(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, DOM_RESIZE_APP);
        assert!(call_bool(&shared, "__resizeAuto"));
        redraw(&mut visual);
        let first = resize_log(&shared);
        assert_eq!(first.len(), 1, "the initial entry reports the empty element: {first:?}");
        assert_eq!(first[0]["id"], "auto");
        assert_eq!(first[0]["width"].as_f64(), Some(100.0), "{first:?}");
        assert_eq!(first[0]["height"].as_f64(), Some(0.0), "{first:?}");

        // The callback appended a 30px child; the resulting resize is delivered
        // on the following frame's prepaint flush, not in the same frame.
        redraw(&mut visual);
        let second = resize_log(&shared);
        assert_eq!(
            second.len(),
            2,
            "the appended content's resize arrives on the following frame: {second:?}"
        );
        assert_eq!(second[1]["id"], "auto");
        assert_eq!(second[1]["width"].as_f64(), Some(100.0), "{second:?}");
        assert_eq!(second[1]["height"].as_f64(), Some(30.0), "{second:?}");

        assert!(call_bool(&shared, "__resizeClear"));
        redraw(&mut visual);
        assert!(
            resize_log(&shared).is_empty(),
            "once stable, further repaints deliver nothing: {:?}",
            resize_log(&shared)
        );
        assert!(call_bool(&shared, "__resizeDisconnectAll"));
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_resize_observer_feedback_is_capped_per_frame(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, DOM_RESIZE_APP);
        assert!(call_bool(&shared, "__resizeLoop"));
        redraw(&mut visual);
        let first = resize_log(&shared);
        assert_eq!(
            first.len(),
            MAX_RESIZE_DELIVERY_ROUNDS,
            "a self-resizing callback stops at the per-frame cap: {first:?}"
        );
        assert_eq!(
            resize_heights(&first),
            (0..MAX_RESIZE_DELIVERY_ROUNDS as u32)
                .map(|round| 10.0 + 5.0 * f64::from(round))
                .collect::<Vec<f64>>(),
            "each round reports the next grown height"
        );
        // The capped frame returned; the leftover entry is delivered on the
        // next frame, again bounded by the cap.
        redraw(&mut visual);
        let second = resize_log(&shared);
        assert_eq!(
            second.len(),
            MAX_RESIZE_DELIVERY_ROUNDS * 2,
            "the next frame delivers another capped batch: {second:?}"
        );
        assert_eq!(
            second[MAX_RESIZE_DELIVERY_ROUNDS]["height"].as_f64(),
            Some(10.0 + 5.0 * MAX_RESIZE_DELIVERY_ROUNDS as f64),
            "the carried-over entry holds the size the cap left pending"
        );
        assert!(call_bool(&shared, "__resizeDisconnectAll"));
        drop(visual);
        cx.run_until_parked();
    }

    const DOM_MATCH_MEDIA_APP: &str = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  const log = [];
  globalThis.__mqlLogJson = () => JSON.stringify(log);
  globalThis.__mqlInstall = () => {
    const list = window.matchMedia("(min-width: 500px)");
    list.addEventListener("change", (event) => {
      log.push({
        matches: event.matches,
        media: event.media,
        listMatches: list.matches,
        isEvent: event instanceof Event,
      });
    });
    globalThis.__mqlMatchesJson = () => JSON.stringify(list.matches);
    return true;
  };
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;

    fn mql_log(shared: &Shared) -> Vec<serde_json::Value> {
        let text = call_string(shared, "__mqlLogJson");
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad matchMedia log JSON: {error}: {text}"),
        }
    }

    #[gpui::test]
    fn dom_window_resize_flips_match_media_lists_and_delivers_change(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, DOM_MATCH_MEDIA_APP);
        let initial = visual.update(|window, _| window.viewport_size());
        assert!(
            f32::from(initial.width) < 500.0,
            "the test window starts under the 500px list query: {initial:?}"
        );
        assert!(call_bool(&shared, "__mqlInstall"));
        assert_eq!(
            call_string(&shared, "__mqlMatchesJson"),
            "false",
            "a 400px window is under `(min-width: 500px)`"
        );
        assert!(
            mql_log(&shared).is_empty(),
            "creating a list does not dispatch a change event"
        );
        redraw(&mut visual);
        assert!(
            mql_log(&shared).is_empty(),
            "a repaint with an unchanged viewport dispatches nothing: {:?}",
            mql_log(&shared)
        );

        visual.simulate_resize(size(px(600.0), px(400.0)));
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        let widened = mql_log(&shared);
        assert_eq!(widened.len(), 1, "the resize flipped the list once: {widened:?}");
        assert_eq!(widened[0]["matches"], serde_json::Value::Bool(true));
        assert_eq!(
            widened[0]["media"],
            serde_json::Value::String("(min-width: 500px)".to_owned())
        );
        assert_eq!(widened[0]["listMatches"], serde_json::Value::Bool(true));
        assert_eq!(widened[0]["isEvent"], serde_json::Value::Bool(true));
        assert_eq!(call_string(&shared, "__mqlMatchesJson"), "true");

        visual.simulate_resize(size(px(300.0), px(200.0)));
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        let narrowed = mql_log(&shared);
        assert_eq!(narrowed.len(), 2, "the second resize flipped it back: {narrowed:?}");
        assert_eq!(narrowed[1]["matches"], serde_json::Value::Bool(false));
        assert_eq!(call_string(&shared, "__mqlMatchesJson"), "false");

        redraw(&mut visual);
        assert_eq!(
            mql_log(&shared).len(),
            2,
            "another repaint with no viewport change dispatches nothing: {:?}",
            mql_log(&shared)
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_paints_transformed_scaled_text_through_the_host_paint_list(cx: &mut TestAppContext) {
        let source = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#box { width: 100px; height: 100px; background-color: red; font-size: 20px;",
    "  transform: translate(20px, 10px) scale(2); transform-origin: 0 0; }",
  ].join("\n");
  document.head.appendChild(style);
  const box = document.createElement("div");
  box.id = "box";
  box.textContent = "hi";
  document.body.appendChild(box);
  globalThis.__domTransformState = function () {
    const rect = box.getBoundingClientRect();
    const paint = JSON.parse(globalThis.__korvid.domPaintList());
    const text = paint.items.find((item) => item.kind === "text");
    return JSON.stringify({
      rect: [rect.x, rect.y, rect.width, rect.height],
      offsetWidth: box.offsetWidth,
      fontSize: text ? text.style.fontSize : null,
      lineHeight: text ? text.style.lineHeight : null,
      hit: document.elementFromPoint(60, 20) === box,
      miss: document.elementFromPoint(10, 5) === document.body,
    });
  };
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;
        let (shared, mut visual) = open_app(cx, source);
        redraw(&mut visual);
        let text = call_string(&shared, "__domTransformState");
        let state: serde_json::Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad transform state JSON: {error}: {text}"),
        };
        let numbers: Vec<f64> = state["rect"]
            .as_array()
            .map(|values| values.iter().filter_map(serde_json::Value::as_f64).collect())
            .unwrap_or_default();
        assert_eq!(numbers.len(), 4, "rect: {state}");
        for (actual, expected, label) in [
            (numbers[0], 20.0, "x"),
            (numbers[1], 10.0, "y"),
            (numbers[2], 200.0, "width"),
            (numbers[3], 200.0, "height"),
        ] {
            assert!(
                (actual - expected).abs() < 0.01,
                "transformed box {label}: expected {expected}, got {actual} in {state}"
            );
        }
        assert_eq!(state["offsetWidth"].as_f64(), Some(100.0), "layout width: {state}");
        assert_eq!(state["fontSize"].as_f64(), Some(40.0), "scaled font size: {state}");
        assert_eq!(
            state["lineHeight"],
            serde_json::Value::Null,
            "normal line height: {state}"
        );
        assert_eq!(state["hit"], serde_json::Value::Bool(true), "hit test: {state}");
        assert_eq!(
            state["miss"],
            serde_json::Value::Bool(true),
            "vacated area hits body: {state}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const DOM_CANVAS_APP: &str = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  const style = document.createElement("style");
  style.textContent = "html, body { margin: 0; } #canvas { display: block; width: 100%; }";
  document.head.appendChild(style);
  const canvas = document.createElement("canvas");
  canvas.id = "canvas";
  canvas.width = 200;
  canvas.height = 100;
  document.body.appendChild(canvas);
  const ctx = canvas.getContext("2d");
  globalThis.__domCanvasState = function () {
    const paint = JSON.parse(globalThis.__korvid.domPaintList());
    const item = paint.items.find((entry) => entry.kind === "canvas");
    if (item === undefined) {
      return JSON.stringify({ present: false });
    }
    return JSON.stringify({
      present: true,
      rect: item.rect,
      clip: item.clip,
      bitmap: item.bitmap,
      kinds: item.ops.map((op) => op.op),
    });
  };
  globalThis.__domCanvasDraw = function () {
    ctx.fillStyle = "#ff0000";
    ctx.fillRect(0, 0, 50, 25);
    ctx.beginPath();
    ctx.moveTo(0, 0);
    ctx.lineTo(20, 10);
    ctx.lineTo(10, 20);
    ctx.closePath();
    ctx.fillStyle = "#00ff00";
    ctx.fill();
    ctx.strokeStyle = "#0000ff";
    ctx.lineWidth = 2;
    ctx.stroke();
    ctx.font = "16px monospace";
    ctx.textAlign = "center";
    ctx.fillText("hi", 60, 40);
    return true;
  };
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;

    #[gpui::test]
    fn dom_window_paints_a_canvas_and_resizing_rescales_its_box(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, DOM_CANVAS_APP);
        let viewport = visual.update(|window, _| window.viewport_size());
        let width = f64::from(f32::from(viewport.width));
        let state: serde_json::Value = {
            let text = call_string(&shared, "__domCanvasState");
            match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(error) => panic!("bad canvas state JSON: {error}: {text}"),
            }
        };
        assert_eq!(state["present"], serde_json::Value::Bool(true), "{state}");
        assert_eq!(state["bitmap"][0].as_f64(), Some(200.0), "bitmap width: {state}");
        assert_eq!(state["bitmap"][1].as_f64(), Some(100.0), "bitmap height: {state}");
        assert_eq!(state["rect"][0].as_f64(), Some(0.0), "rect x: {state}");
        assert_eq!(state["rect"][1].as_f64(), Some(0.0), "rect y: {state}");
        assert_eq!(
            state["rect"][2].as_f64(),
            Some(width),
            "rect follows the 100% CSS width: {state}"
        );
        assert_eq!(state["rect"][3].as_f64(), Some(100.0), "attribute height: {state}");
        assert_eq!(
            state["clip"][3].as_f64(),
            Some(100.0),
            "clip is the content box: {state}"
        );
        assert_eq!(state["kinds"].as_array().map(Vec::len), Some(0), "no ops yet: {state}");

        // Drawing records ops in the host paint list and schedules a repaint.
        let dirty_before = shared.dom_dirty_generation();
        let paints_before = shared.dom_paint_count();
        assert!(call_bool(&shared, "__domCanvasDraw"));
        assert!(
            shared.dom_dirty_generation() > dirty_before,
            "drawing a canvas op must mark DOM windows dirty"
        );
        redraw(&mut visual);
        assert!(
            shared.dom_paint_count() > paints_before,
            "the drawing triggered another frame"
        );
        let state: serde_json::Value = {
            let text = call_string(&shared, "__domCanvasState");
            match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(error) => panic!("bad canvas state JSON: {error}: {text}"),
            }
        };
        let kinds: Vec<String> = state["kinds"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(
            kinds,
            vec!["fillRect", "fillPath", "strokePath", "fillText"],
            "the canvas item carries the recorded ops in order: {state}"
        );

        // A window resize rescales the CSS content box the bitmap maps onto.
        visual.simulate_resize(size(px(600.0), px(400.0)));
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        let resized: serde_json::Value = {
            let text = call_string(&shared, "__domCanvasState");
            match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(error) => panic!("bad canvas state JSON: {error}: {text}"),
            }
        };
        assert_eq!(resized["rect"][2].as_f64(), Some(600.0), "resized rect: {resized}");
        assert_eq!(resized["rect"][3].as_f64(), Some(100.0), "resized rect: {resized}");
        assert_eq!(resized["clip"][2].as_f64(), Some(600.0), "resized clip: {resized}");
        assert_eq!(
            resized["bitmap"][0].as_f64(),
            Some(200.0),
            "bitmap is unchanged: {resized}"
        );
        assert_eq!(
            resized["kinds"].as_array().map(Vec::len),
            Some(4),
            "the ops survive the resize: {resized}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const DOM_EDITOR_APP: &str = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  const style = document.createElement("style");
  style.textContent = [
    "html, body { margin: 0; }",
    "#ta { position: absolute; left: 0; top: 0; width: 100px; height: 80px; }",
    "#ce { position: absolute; left: 0; top: 100px; width: 200px; height: 40px; }",
  ].join("\n");
  document.head.appendChild(style);
  const ta = document.createElement("textarea");
  ta.id = "ta";
  const ce = document.createElement("div");
  ce.id = "ce";
  ce.contentEditable = "true";
  document.body.appendChild(ta);
  document.body.appendChild(ce);
  const log = [];
  globalThis.__editorLog = log;
  const describe = (event) =>
    event.type +
    ":" +
    event.inputType +
    ":" +
    (event.data === null || event.data === undefined ? "null" : event.data) +
    ":" +
    (event.isComposing === true ? "true" : "false");
  for (const element of [ta, ce]) {
    element.addEventListener("beforeinput", (event) => log.push("before:" + describe(event)));
    element.addEventListener("input", (event) => log.push("input:" + describe(event)));
  }
  let blockBefore = false;
  ta.addEventListener("beforeinput", (event) => {
    if (blockBefore) {
      event.preventDefault();
    }
  });
  globalThis.__editorBlockBefore = (flag) => {
    blockBefore = Boolean(flag);
    return true;
  };
  let uppercaseInput = false;
  ta.addEventListener("input", () => {
    if (uppercaseInput && ta.value !== ta.value.toUpperCase()) {
      ta.value = ta.value.toUpperCase();
    }
  });
  globalThis.__editorUppercaseInput = (flag) => {
    uppercaseInput = Boolean(flag);
    return true;
  };
  globalThis.__editorState = () => {
    const active = document.activeElement;
    return JSON.stringify({
      active: active === null ? "null" : active.id || active.tagName,
      ta: ta.value,
      ce: ce.textContent,
      ceChildren: ce.childNodes.length,
      ceSingleText: ce.firstChild !== null && ce.firstChild.nodeType === 3,
      selection: [ta.selectionStart, ta.selectionEnd, ta.selectionDirection],
      ceSelection: [ce.selectionStart, ce.selectionEnd],
      log: log.slice(),
    });
  };
  globalThis.__editorClearLog = () => {
    log.length = 0;
    return true;
  };
  globalThis.__editorFocus = (id) => {
    const element = document.getElementById(id);
    element.focus();
    return document.activeElement === element;
  };
  globalThis.__editorSetValue = (id, text) => {
    document.getElementById(id).value = text;
    return true;
  };
  globalThis.__editorSetSelection = (id, start, end) => {
    const element = document.getElementById(id);
    element.selectionStart = start;
    element.selectionEnd = end;
    return true;
  };
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;

    fn editor_state(shared: &Shared) -> serde_json::Value {
        let text = call_string(shared, "__editorState");
        match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => panic!("bad editor state JSON: {error}: {text}"),
        }
    }

    fn call_with_string(shared: &Shared, name: &str, argument: &str) -> bool {
        match shared.call_global(name, &[slag::JsValue::string(argument)]) {
            Ok(value) => value.as_boolean().unwrap_or(false),
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    fn call_with_strings(shared: &Shared, name: &str, first: &str, second: &str) -> bool {
        match shared.call_global(name, &[slag::JsValue::string(first), slag::JsValue::string(second)]) {
            Ok(value) => value.as_boolean().unwrap_or(false),
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    fn call_with_three_strings(shared: &Shared, name: &str, first: &str, second: &str, third: &str) -> bool {
        match shared.call_global(
            name,
            &[
                slag::JsValue::string(first),
                slag::JsValue::string(second),
                slag::JsValue::string(third),
            ],
        ) {
            Ok(value) => value.as_boolean().unwrap_or(false),
            Err(error) => panic!("{name} failed: {error}"),
        }
    }

    fn log_lines(state: &serde_json::Value) -> Vec<String> {
        state["log"]
            .as_array()
            .map(|values| {
                values
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn selection(state: &serde_json::Value) -> (u64, u64, String) {
        let values = match state["selection"].as_array() {
            Some(values) => values,
            None => panic!("missing selection: {state}"),
        };
        (
            values.first().and_then(serde_json::Value::as_u64).unwrap_or(999),
            values.get(1).and_then(serde_json::Value::as_u64).unwrap_or(999),
            values
                .get(2)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("missing")
                .to_owned(),
        )
    }

    fn open_and_focus(cx: &mut TestAppContext, id: &str) -> (Shared, VisualTestContext) {
        let (shared, mut visual) = open_app(cx, DOM_EDITOR_APP);
        // Clicking an empty area gives the DOM root GPUI focus (which routes
        // keys and lets the input handler register); DOM focus then selects
        // the editing element.
        visual.simulate_click(point(px(350.0), px(250.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        assert!(call_with_string(&shared, "__editorFocus", id), "focus {id}");
        redraw(&mut visual);
        (shared, visual)
    }

    fn draw(visual: &mut VisualTestContext, cx: &mut TestAppContext) {
        cx.run_until_parked();
        visual.run_until_parked();
        redraw(visual);
    }

    #[gpui::test]
    fn dom_window_types_into_a_textarea_records_events_and_repaints(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_and_focus(cx, "ta");
        let initial = editor_state(&shared);
        assert_eq!(initial["active"], "ta", "{initial}");
        assert_eq!(initial["ta"], "", "{initial}");
        assert_eq!(selection(&initial), (0, 0, "forward".to_owned()));
        let dirty_before = shared.dom_dirty_generation();
        let paints_before = shared.dom_paint_count();
        visual.simulate_input("abc");
        draw(&mut visual, cx);
        let typed = editor_state(&shared);
        assert_eq!(typed["ta"], "abc", "typing reached the DOM: {typed}");
        assert_eq!(selection(&typed), (3, 3, "forward".to_owned()));
        assert_eq!(
            log_lines(&typed),
            vec![
                "before:beforeinput:insertText:a:false",
                "input:input:insertText:a:false",
                "before:beforeinput:insertText:b:false",
                "input:input:insertText:b:false",
                "before:beforeinput:insertText:c:false",
                "input:input:insertText:c:false",
            ],
            "GPUI delivers one replace_text_in_range call per character and the host runs beforeinput first"
        );
        assert!(
            shared.dom_dirty_generation() > dirty_before,
            "an edit marks DOM windows dirty"
        );
        assert!(
            shared.dom_paint_count() > paints_before,
            "the edit repainted the window"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_beforeinput_prevent_default_blocks_the_edit_and_restores_the_selection(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_and_focus(cx, "ta");
        visual.simulate_input("ab");
        draw(&mut visual, cx);
        assert!(call_with_three_strings(&shared, "__editorSetSelection", "ta", "1", "2"));
        assert_eq!(selection(&editor_state(&shared)), (1, 2, "forward".to_owned()));
        assert!(call_bool(&shared, "__editorClearLog"));
        assert!(call_bool_with(&shared, "__editorBlockBefore", true));
        visual.simulate_input("z");
        draw(&mut visual, cx);
        let blocked = editor_state(&shared);
        assert_eq!(
            blocked["ta"], "ab",
            "beforeinput's preventDefault blocked the edit: {blocked}"
        );
        assert_eq!(
            selection(&blocked),
            (1, 2, "forward".to_owned()),
            "the model reverted to the pre-edit selection: {blocked}"
        );
        assert_eq!(
            log_lines(&blocked),
            vec!["before:beforeinput:insertText:z:false"],
            "no input event fires for a cancelled edit: {blocked}"
        );
        assert!(call_bool_with(&shared, "__editorBlockBefore", false));
        visual.simulate_input("z");
        draw(&mut visual, cx);
        let applied = editor_state(&shared);
        assert_eq!(
            applied["ta"], "az",
            "the next edit replaces the restored selection (`b`): {applied}"
        );
        assert_eq!(selection(&applied), (2, 2, "forward".to_owned()));
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_editing_keys_move_select_copy_cut_and_paste(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_and_focus(cx, "ta");
        visual.simulate_input("abc");
        draw(&mut visual, cx);
        visual.simulate_keystrokes("left left");
        draw(&mut visual, cx);
        assert_eq!(selection(&editor_state(&shared)), (1, 1, "forward".to_owned()));
        visual.simulate_keystrokes("shift-right");
        draw(&mut visual, cx);
        assert_eq!(selection(&editor_state(&shared)), (1, 2, "forward".to_owned()));
        visual.simulate_keystrokes("shift-left");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (1, 1, "forward".to_owned()),
            "shift-left moves the active end back to the anchor"
        );
        visual.simulate_keystrokes("right shift-left");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (1, 2, "backward".to_owned()),
            "shift-left extends the selection backwards"
        );
        visual.simulate_keystrokes("right");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (2, 2, "forward".to_owned()),
            "right collapses a selection to its end"
        );
        visual.simulate_keystrokes("home");
        draw(&mut visual, cx);
        assert_eq!(selection(&editor_state(&shared)), (0, 0, "forward".to_owned()));
        visual.simulate_keystrokes("end");
        draw(&mut visual, cx);
        assert_eq!(selection(&editor_state(&shared)), (3, 3, "forward".to_owned()));
        visual.simulate_keystrokes("backspace");
        draw(&mut visual, cx);
        let deleted = editor_state(&shared);
        assert_eq!(deleted["ta"], "ab", "{deleted}");
        assert_eq!(selection(&deleted), (2, 2, "forward".to_owned()));
        assert!(
            log_lines(&deleted).contains(&"before:beforeinput:deleteContentBackward:null:false".to_owned()),
            "backspace runs beforeinput with deleteContentBackward: {deleted}"
        );
        visual.simulate_keystrokes("left delete");
        draw(&mut visual, cx);
        let forward = editor_state(&shared);
        assert_eq!(forward["ta"], "a", "{forward}");
        assert_eq!(selection(&forward), (1, 1, "forward".to_owned()));
        assert!(
            log_lines(&forward).contains(&"before:beforeinput:deleteContentForward:null:false".to_owned()),
            "delete runs beforeinput with deleteContentForward: {forward}"
        );
        visual.simulate_keystrokes("secondary-a");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (0, 1, "forward".to_owned()),
            "ctrl+a selects all"
        );
        visual.simulate_keystrokes("secondary-c");
        draw(&mut visual, cx);
        let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some("a"), "ctrl+c copied the selection");
        visual.simulate_keystrokes("secondary-x");
        draw(&mut visual, cx);
        let cut = editor_state(&shared);
        assert_eq!(cut["ta"], "", "ctrl+x cut the selection: {cut}");
        assert!(
            log_lines(&cut).contains(&"before:beforeinput:deleteByCut:null:false".to_owned()),
            "cut runs beforeinput with deleteByCut: {cut}"
        );
        let cut_clipboard = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(cut_clipboard.as_deref(), Some("a"), "ctrl+x copied the selection");
        visual.simulate_keystrokes("secondary-v");
        draw(&mut visual, cx);
        let pasted = editor_state(&shared);
        assert_eq!(pasted["ta"], "a", "ctrl+v pasted the clipboard: {pasted}");
        assert_eq!(selection(&pasted), (1, 1, "forward".to_owned()));
        assert!(
            log_lines(&pasted).contains(&"before:beforeinput:insertFromPaste:a:false".to_owned()),
            "paste runs beforeinput with insertFromPaste: {pasted}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_word_keys_multiline_and_wrapped_line_movement(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_and_focus(cx, "ta");
        visual.simulate_input("foo bar");
        draw(&mut visual, cx);
        assert_eq!(editor_state(&shared)["ta"], "foo bar");
        visual.simulate_keystrokes("secondary-left");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (4, 4, "forward".to_owned()),
            "ctrl+left lands at the start of `bar`"
        );
        visual.simulate_keystrokes("secondary-backspace");
        draw(&mut visual, cx);
        let word_deleted = editor_state(&shared);
        assert_eq!(
            word_deleted["ta"], "bar",
            "ctrl+backspace deleted the word: {word_deleted}"
        );
        assert_eq!(selection(&word_deleted), (0, 0, "forward".to_owned()));
        assert!(
            log_lines(&word_deleted).contains(&"before:beforeinput:deleteWordBackward:null:false".to_owned()),
            "ctrl+backspace runs deleteWordBackward: {word_deleted}"
        );

        assert!(call_with_strings(&shared, "__editorSetValue", "ta", ""));
        draw(&mut visual, cx);
        visual.simulate_input("a");
        visual.simulate_keystrokes("enter");
        visual.simulate_input("b");
        draw(&mut visual, cx);
        let multiline = editor_state(&shared);
        assert_eq!(multiline["ta"], "a\nb", "Enter inserts a line break: {multiline}");
        assert_eq!(
            selection(&multiline),
            (3, 3, "forward".to_owned()),
            "the caret is at the end of line 2: {multiline}"
        );
        assert!(
            log_lines(&multiline).contains(&"before:beforeinput:insertLineBreak:\n:false".to_owned()),
            "Enter runs beforeinput with insertLineBreak: {multiline}"
        );
        visual.simulate_keystrokes("up");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (1, 1, "forward".to_owned()),
            "up from the end of `b` lands at the end of `a`"
        );
        visual.simulate_keystrokes("down");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (3, 3, "forward".to_owned()),
            "down returns to the end of `b`"
        );

        assert!(call_with_strings(&shared, "__editorSetValue", "ta", "abcdefghijkl"));
        draw(&mut visual, cx);
        assert_eq!(selection(&editor_state(&shared)), (12, 12, "forward".to_owned()));
        visual.simulate_keystrokes("up");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (2, 2, "forward".to_owned()),
            "up across a wrapped line keeps the 2-char x offset"
        );
        visual.simulate_keystrokes("down");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (12, 12, "forward".to_owned()),
            "down returns to the end of the wrapped text"
        );
        visual.simulate_keystrokes("home");
        draw(&mut visual, cx);
        assert_eq!(
            selection(&editor_state(&shared)),
            (10, 10, "forward".to_owned()),
            "Home goes to the start of the visual line"
        );
        visual.simulate_keystrokes("end");
        draw(&mut visual, cx);
        assert_eq!(selection(&editor_state(&shared)), (12, 12, "forward".to_owned()));
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_click_focuses_a_textarea_and_contenteditable_edits_its_text_node(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, DOM_EDITOR_APP);
        visual.simulate_click(point(px(50.0), px(40.0)), Modifiers::none());
        draw(&mut visual, cx);
        assert_eq!(
            editor_state(&shared)["active"],
            "ta",
            "a click inside the textarea focuses it"
        );
        visual.simulate_input("hi");
        draw(&mut visual, cx);
        assert_eq!(editor_state(&shared)["ta"], "hi");

        assert!(call_with_string(&shared, "__editorFocus", "ce"));
        draw(&mut visual, cx);
        visual.simulate_input("h");
        visual.simulate_keystrokes("enter");
        visual.simulate_input("y");
        draw(&mut visual, cx);
        let ce = editor_state(&shared);
        assert_eq!(ce["active"], "ce", "{ce}");
        assert_eq!(ce["ce"], "h\ny", "typing edits the div's textContent: {ce}");
        assert_eq!(
            ce["ceChildren"], 1,
            "the edit replaces the children with one text node: {ce}"
        );
        assert_eq!(ce["ceSingleText"], true, "{ce}");
        assert_eq!(
            ce["ceSelection"],
            serde_json::json!([3, 3]),
            "the contenteditable selection getters mirror the host model: {ce}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_ime_composition_marks_commits_and_reports_bounds(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_and_focus(cx, "ta");
        let entity = cx.update(|cx| shared.dom_editor_input_entity(1, cx));
        assert!(call_bool(&shared, "__editorClearLog"));
        visual.update(|window, cx| {
            entity.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(Some(0..0), "にほん", Some(3..3), window, cx);
            });
        });
        draw(&mut visual, cx);
        let composing = editor_state(&shared);
        assert_eq!(composing["ta"], "にほん", "composition text is in the DOM: {composing}");
        assert_eq!(
            log_lines(&composing),
            vec![
                "before:beforeinput:insertCompositionText:にほん:false",
                "input:input:insertCompositionText:にほん:true",
            ],
            "composition dispatches insertCompositionText with isComposing: {composing}"
        );
        let (marked, selected, length) = visual.update(|window, cx| {
            entity.update(cx, |editor, cx| {
                (
                    editor.marked_text_range(window, cx),
                    editor
                        .selected_text_range(true, window, cx)
                        .map(|selection| selection.range),
                    editor.text_length_utf16(window, cx),
                )
            })
        });
        assert_eq!(marked, Some(0..3), "the marked range covers the composition text");
        assert_eq!(selected, Some(3..3), "new_selected_range positions the caret inside it");
        assert_eq!(length, Some(3));
        visual.update(|window, cx| {
            entity.update(cx, |editor, cx| {
                editor.replace_text_in_range(Some(0..3), "日本", window, cx);
            });
        });
        draw(&mut visual, cx);
        let committed = editor_state(&shared);
        assert_eq!(
            committed["ta"], "日本",
            "the final commit replaces the marked range: {committed}"
        );
        assert_eq!(selection(&committed), (2, 2, "forward".to_owned()));
        let (marked_after, bounds, index) = visual.update(|window, cx| {
            entity.update(cx, |editor, cx| {
                let marked = editor.marked_text_range(window, cx);
                let bounds = editor.bounds_for_range(
                    2..2,
                    Bounds {
                        origin: point(px(0.0), px(0.0)),
                        size: gpui::size(px(100.0), px(80.0)),
                    },
                    window,
                    cx,
                );
                let index = editor.character_index_for_point(point(px(3.0 + 19.2), px(3.0 + 5.0)), window, cx);
                (marked, bounds, index)
            })
        });
        assert_eq!(marked_after, None, "the commit unmarks the composition");
        let bounds = bounds.unwrap_or_else(|| panic!("bounds_for_range returns the caret rect"));
        assert!(
            (f32::from(bounds.origin.x) - 19.2).abs() < 0.5,
            "the caret sits 2 chars (2 * 9.6px) from the content origin: {bounds:?}"
        );
        assert!(
            (f32::from(bounds.size.height) - 19.2).abs() < 0.5,
            "the rect is one line tall: {bounds:?}"
        );
        assert_eq!(index, Some(2), "character_index_for_point maps window coordinates");
        drop(visual);
        cx.run_until_parked();
    }

    #[gpui::test]
    fn dom_window_input_listener_rewrite_resyncs_the_host_model(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_and_focus(cx, "ta");
        visual.simulate_input("ab");
        draw(&mut visual, cx);
        assert!(call_bool_with(&shared, "__editorUppercaseInput", true));
        visual.simulate_input("c");
        draw(&mut visual, cx);
        let rewritten = editor_state(&shared);
        assert_eq!(
            rewritten["ta"], "ABC",
            "the input listener rewrote the DOM text: {rewritten}"
        );
        assert_eq!(selection(&rewritten), (3, 3, "forward".to_owned()));
        visual.simulate_input("d");
        draw(&mut visual, cx);
        let next = editor_state(&shared);
        assert_eq!(
            next["ta"], "ABCD",
            "a later keystroke inserts at the resynced caret: {next}"
        );
        assert_eq!(selection(&next), (4, 4, "forward".to_owned()));
        assert!(call_bool_with(&shared, "__editorUppercaseInput", false));
        visual.simulate_input("e");
        draw(&mut visual, cx);
        assert_eq!(editor_state(&shared)["ta"], "ABCDe");
        drop(visual);
        cx.run_until_parked();
    }

    const FOCUS_APP: &str = r##"
import { domView } from "korvid/dom";

function App() {
  return domView();
}

export default async function main(app) {
  globalThis.__documentHasFocus = () => String(document.hasFocus());
  await app.openWindow({ title: "DOM", width: 400, height: 300 }, App);
}
"##;

    #[gpui::test]
    fn dom_document_has_focus_follows_the_active_dom_window(cx: &mut TestAppContext) {
        let (shared, mut visual) = open_app(cx, FOCUS_APP);
        assert_eq!(
            call_string(&shared, "__documentHasFocus"),
            "false",
            "a DOM window that is not the app's active window does not focus the document"
        );
        visual.update(|window, _| window.activate_window());
        cx.run_until_parked();
        cx.update(|cx| shared.sync_app_state(cx));
        assert_eq!(
            call_string(&shared, "__documentHasFocus"),
            "true",
            "the active DOM window reports document.hasFocus() === true"
        );
        drop(visual);
        cx.run_until_parked();
    }
}
