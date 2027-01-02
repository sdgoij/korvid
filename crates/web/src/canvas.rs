//! Canvas 2D display-list model for the DOM compatibility layer (ADR 030,
//! phase 3).
//!
//! The prototype records drawing operations per `<canvas>` node instead of
//! rasterizing them: [`CanvasState`] holds the `Vec<CanvasOp>` a JS
//! `CanvasRenderingContext2D` produced, [`crate::paint::build`] emits it as
//! `PaintItem::Canvas` and a renderer maps the bitmap coordinate space onto the
//! canvas CSS content box.
//!
//! **Coordinates.** Every recorded coordinate is in the canvas bitmap space
//! (px). The JS context applies its own `translate`/`scale` transform before
//! sending an operation, so the display list carries absolute coordinates and
//! the renderer only applies the bitmap-to-content-box scale
//! (`content box size / bitmap size`). Bitmap dimensions come from the
//! `width`/`height` attributes ([`bitmap_size`]), defaulting to 300×150.
//!
//! **Intrinsic size.** `<canvas>` is a replaced element: its intrinsic content
//! size is the bitmap size (HTML default 300×150, overridden by the
//! `width`/`height` attributes). CSS `width`/`height` win independently: a CSS
//! `width` with `height: auto` keeps the attribute height (no aspect-ratio
//! scaling), because the layout leaf reports the intrinsic size only for the
//! axes CSS leaves `auto`.
//!
//! **clearRect.** The prototype resolves `clearRect` when recording: the host
//! filters the op list instead of storing a clear operation. A recorded op is
//! dropped when its geometric bounds ([`CanvasOp::bounds`]) lie inside the
//! cleared rectangle; an op that only partially overlaps stays untouched,
//! where a raster canvas would erase just the overlapping part. There is
//! therefore no `Clear` variant in [`CanvasOp`].

use std::collections::HashMap;

use crate::dom::{Dom, DomId};
use crate::layout::{Rect, TextStyle};
use crate::style::{Rgba, TextAlign};

/// Intrinsic bitmap width of a `<canvas>` whose `width` attribute is absent or
/// invalid (HTML default).
pub const DEFAULT_CANVAS_WIDTH: u32 = 300;

/// Intrinsic bitmap height of a `<canvas>` whose `height` attribute is absent
/// or invalid (HTML default).
pub const DEFAULT_CANVAS_HEIGHT: u32 = 150;

/// One path command of a recorded canvas path, in bitmap coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathOp {
    MoveTo {
        x: f32,
        y: f32,
    },
    LineTo {
        x: f32,
        y: f32,
    },
    /// Closes the current subpath.
    Close,
}

/// The vertical anchor `CanvasRenderingContext2D.fillText`'s `y` refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasTextBaseline {
    /// `y` is the text baseline (approximated from the shaped line's ascent).
    Alphabetic,
    /// `y` is the top of the shaped line box.
    Top,
    /// `y` is the vertical centre of the shaped line box.
    Middle,
}

/// One recorded 2D canvas drawing operation in bitmap coordinates.
///
/// Colours already carry the context's `globalAlpha` (the JS context multiplies
/// it into the alpha of the `rgba()` colour it sends).
#[derive(Debug, Clone, PartialEq)]
pub enum CanvasOp {
    FillRect {
        rect: Rect,
        color: Rgba,
    },
    StrokeRect {
        rect: Rect,
        color: Rgba,
        line_width: f32,
    },
    FillPath {
        ops: Vec<PathOp>,
        color: Rgba,
    },
    StrokePath {
        ops: Vec<PathOp>,
        color: Rgba,
        line_width: f32,
    },
    FillText {
        x: f32,
        y: f32,
        text: String,
        style: TextStyle,
        color: Rgba,
        align: TextAlign,
        baseline: CanvasTextBaseline,
    },
}

impl CanvasOp {
    /// Geometric bounds of the operation in bitmap coordinates, used by the
    /// `clearRect` rule.
    ///
    /// - `FillRect` is the rectangle; `StrokeRect` expands it by half the line
    ///   width on each side (the painted stroke region).
    /// - A path op is the bounding box of its points (expanded by half the
    ///   line width for strokes).
    /// - A text op has no known width or height at record time (the display
    ///   list carries no text measure), so its bounds are its anchor point: a
    ///   zero-size rectangle at `(x, y)`. A `clearRect` containing the anchor
    ///   removes it.
    pub fn bounds(&self) -> Rect {
        match self {
            CanvasOp::FillRect { rect, .. } => *rect,
            CanvasOp::StrokeRect { rect, line_width, .. } => expand(*rect, line_width * 0.5),
            CanvasOp::FillPath { ops, .. } => path_bounds(ops).unwrap_or_default(),
            CanvasOp::StrokePath { ops, line_width, .. } => path_bounds(ops)
                .map(|bounds| expand(bounds, line_width * 0.5))
                .unwrap_or_default(),
            CanvasOp::FillText { x, y, .. } => Rect {
                x: *x,
                y: *y,
                width: 0.0,
                height: 0.0,
            },
        }
    }
}

/// Absolute tolerance for the "fully inside" clear test, absorbing float noise
/// from scaled coordinates.
const CLEAR_EPSILON: f32 = 1e-4;

/// Whether `inner` lies completely inside `outer`.
pub fn rect_inside(outer: Rect, inner: Rect) -> bool {
    inner.x >= outer.x - CLEAR_EPSILON
        && inner.y >= outer.y - CLEAR_EPSILON
        && inner.right() <= outer.right() + CLEAR_EPSILON
        && inner.bottom() <= outer.bottom() + CLEAR_EPSILON
}

fn expand(rect: Rect, amount: f32) -> Rect {
    let amount = amount.max(0.0);
    Rect {
        x: rect.x - amount,
        y: rect.y - amount,
        width: rect.width + amount * 2.0,
        height: rect.height + amount * 2.0,
    }
}

fn path_bounds(ops: &[PathOp]) -> Option<Rect> {
    let mut bounds: Option<Rect> = None;
    for op in ops {
        let (x, y) = match op {
            PathOp::MoveTo { x, y } | PathOp::LineTo { x, y } => (*x, *y),
            PathOp::Close => continue,
        };
        bounds = Some(match bounds {
            None => Rect {
                x,
                y,
                width: 0.0,
                height: 0.0,
            },
            Some(current) => {
                let left = current.x.min(x);
                let top = current.y.min(y);
                let right = current.right().max(x);
                let bottom = current.bottom().max(y);
                Rect {
                    x: left,
                    y: top,
                    width: right - left,
                    height: bottom - top,
                }
            }
        });
    }
    bounds
}

/// The recorded display lists of every `<canvas>` in one document, keyed by
/// node. Owned by the host beside the tree (like [`crate::scroll::ScrollState`])
/// and read by [`crate::paint::build`]; an entry is dropped when the canvas
/// leaves the document or its bitmap is resized.
#[derive(Debug, Default)]
pub struct CanvasState {
    ops: HashMap<DomId, Vec<CanvasOp>>,
}

impl CanvasState {
    pub fn new() -> Self {
        Self::default()
    }

    /// The recorded operations for `node` in order (`&[]` when nothing was
    /// drawn or the node is not a canvas).
    pub fn ops(&self, node: DomId) -> &[CanvasOp] {
        self.ops.get(&node).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Whether `node` has a recorded display list.
    pub fn has_ops(&self, node: DomId) -> bool {
        self.ops.contains_key(&node)
    }

    /// Appends one operation to `node`'s display list.
    pub fn push(&mut self, node: DomId, op: CanvasOp) {
        self.ops.entry(node).or_default().push(op);
    }

    /// Replaces `node`'s display list.
    pub fn set_ops(&mut self, node: DomId, ops: Vec<CanvasOp>) {
        if ops.is_empty() {
            self.ops.remove(&node);
        } else {
            self.ops.insert(node, ops);
        }
    }

    /// Applies the `clearRect` rule: every earlier recorded op whose geometric
    /// bounds lie inside `rect` is dropped; the remaining ops keep their order
    /// and partially overlapping ops stay untouched.
    pub fn clear_rect(&mut self, node: DomId, rect: Rect) {
        let Some(list) = self.ops.get_mut(&node) else {
            return;
        };
        list.retain(|op| !rect_inside(rect, op.bounds()));
        if list.is_empty() {
            self.ops.remove(&node);
        }
    }

    /// Clears a canvas display list (a bitmap resize clears the canvas).
    pub fn reset(&mut self, node: DomId) {
        self.ops.remove(&node);
    }

    /// Drops the display lists of `node` and its descendants (a disconnected
    /// canvas forgets what it drew).
    pub fn remove_subtree(&mut self, dom: &Dom, node: DomId) {
        self.ops.remove(&node);
        for descendant in dom.descendants(node) {
            self.ops.remove(&descendant);
        }
    }
}

/// A `<canvas>`'s bitmap size in px: the `width`/`height` attributes parsed as
/// non-negative integers, falling back to 300×150 when absent, non-numeric or
/// too large for `u32`.
pub fn bitmap_size(dom: &Dom, node: DomId) -> (u32, u32) {
    (
        parse_dimension(dom.get_attribute(node, "width"), DEFAULT_CANVAS_WIDTH),
        parse_dimension(dom.get_attribute(node, "height"), DEFAULT_CANVAS_HEIGHT),
    )
}

/// Parses one canvas dimension attribute: a non-negative integer (ASCII digits
/// with optional surrounding whitespace) that fits in a `u32`; anything else
/// yields `default`.
pub fn parse_dimension(value: Option<&str>, default: u32) -> u32 {
    let Some(text) = value else {
        return default;
    };
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return default;
    }
    text.parse::<u32>().unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom::Dom;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    fn color() -> Rgba {
        Rgba::from_rgba8([255, 0, 0, 255])
    }

    #[test]
    fn parse_dimension_accepts_non_negative_integers_and_rejects_the_rest() {
        assert_eq!(parse_dimension(None, DEFAULT_CANVAS_WIDTH), 300);
        assert_eq!(parse_dimension(Some("400"), DEFAULT_CANVAS_WIDTH), 400);
        assert_eq!(parse_dimension(Some("  40 "), DEFAULT_CANVAS_WIDTH), 40);
        assert_eq!(parse_dimension(Some("0"), DEFAULT_CANVAS_WIDTH), 0);
        assert_eq!(parse_dimension(Some(""), DEFAULT_CANVAS_WIDTH), 300);
        assert_eq!(parse_dimension(Some("-5"), DEFAULT_CANVAS_WIDTH), 300);
        assert_eq!(parse_dimension(Some("12.5"), DEFAULT_CANVAS_WIDTH), 300);
        assert_eq!(parse_dimension(Some("abc"), DEFAULT_CANVAS_WIDTH), 300);
        assert_eq!(parse_dimension(Some("99999999999999"), DEFAULT_CANVAS_WIDTH), 300);
    }

    #[test]
    fn bitmap_size_reads_the_width_and_height_attributes_with_html_defaults() {
        let mut dom = Dom::new();
        let canvas = dom.create_element("canvas");
        assert_eq!(bitmap_size(&dom, canvas), (300, 150));
        if let Err(error) = dom.set_attribute(canvas, "width", "640") {
            panic!("set width failed: {error}");
        }
        assert_eq!(bitmap_size(&dom, canvas), (640, 150));
        if let Err(error) = dom.set_attribute(canvas, "height", "480") {
            panic!("set height failed: {error}");
        }
        assert_eq!(bitmap_size(&dom, canvas), (640, 480));
        if let Err(error) = dom.set_attribute(canvas, "width", "wide") {
            panic!("set width failed: {error}");
        }
        assert_eq!(bitmap_size(&dom, canvas), (300, 480));
    }

    #[test]
    fn ops_keep_record_order_and_clear_drops_fully_contained_ops() {
        let mut dom = Dom::new();
        let canvas = dom.create_element("canvas");
        let mut state = CanvasState::new();
        state.push(
            canvas,
            CanvasOp::FillRect {
                rect: rect(0.0, 0.0, 100.0, 50.0),
                color: color(),
            },
        );
        state.push(
            canvas,
            CanvasOp::FillRect {
                rect: rect(150.0, 0.0, 100.0, 50.0),
                color: color(),
            },
        );
        state.push(
            canvas,
            CanvasOp::FillText {
                x: 10.0,
                y: 20.0,
                text: "hi".to_owned(),
                style: TextStyle::default(),
                color: color(),
                align: TextAlign::Left,
                baseline: CanvasTextBaseline::Alphabetic,
            },
        );
        assert_eq!(state.ops(canvas).len(), 3);
        // A partial clear (0..120) drops the first rect only: the second rect
        // lies outside and the text anchor (10, 20) is fully inside.
        state.clear_rect(canvas, rect(0.0, 0.0, 120.0, 50.0));
        let remaining = state.ops(canvas);
        assert_eq!(remaining.len(), 1, "remaining: {remaining:?}");
        assert_eq!(
            remaining[0].bounds(),
            rect(150.0, 0.0, 100.0, 50.0),
            "the partially overlapping op stays in order"
        );
        // A full-canvas clear drops everything, including the remaining rect.
        state.clear_rect(canvas, rect(0.0, 0.0, 300.0, 150.0));
        assert!(state.ops(canvas).is_empty());
        assert!(!state.has_ops(canvas), "an emptied canvas drops its map entry");
    }

    #[test]
    fn stroke_bounds_include_half_the_line_width_and_text_bounds_are_its_anchor() {
        let stroke = CanvasOp::StrokeRect {
            rect: rect(10.0, 10.0, 20.0, 20.0),
            color: color(),
            line_width: 4.0,
        };
        assert_eq!(stroke.bounds(), rect(8.0, 8.0, 24.0, 24.0));
        let path = CanvasOp::StrokePath {
            ops: vec![
                PathOp::MoveTo { x: 5.0, y: 5.0 },
                PathOp::LineTo { x: 15.0, y: 5.0 },
                PathOp::Close,
            ],
            color: color(),
            line_width: 2.0,
        };
        assert_eq!(path.bounds(), rect(4.0, 4.0, 12.0, 2.0));
        let text = CanvasOp::FillText {
            x: 7.0,
            y: 9.0,
            text: "x".to_owned(),
            style: TextStyle::default(),
            color: color(),
            align: TextAlign::Center,
            baseline: CanvasTextBaseline::Top,
        };
        assert_eq!(text.bounds(), rect(7.0, 9.0, 0.0, 0.0));
    }

    #[test]
    fn removing_a_subtree_drops_the_canvas_display_lists_inside_it() {
        let mut dom = Dom::new();
        let document = dom.document();
        let wrapper = dom.create_element("div");
        let canvas = dom.create_element("canvas");
        if let Err(error) = dom.append_child(document, wrapper) {
            panic!("append failed: {error}");
        }
        if let Err(error) = dom.append_child(wrapper, canvas) {
            panic!("append failed: {error}");
        }
        let mut state = CanvasState::new();
        state.push(
            canvas,
            CanvasOp::FillRect {
                rect: rect(0.0, 0.0, 1.0, 1.0),
                color: color(),
            },
        );
        if let Err(error) = dom.remove_child(document, wrapper) {
            panic!("remove failed: {error}");
        }
        state.remove_subtree(&dom, wrapper);
        assert!(state.ops(canvas).is_empty());
        // Resetting clears one canvas only.
        let other = dom.create_element("canvas");
        state.push(
            canvas,
            CanvasOp::FillRect {
                rect: rect(0.0, 0.0, 1.0, 1.0),
                color: color(),
            },
        );
        state.push(
            other,
            CanvasOp::FillRect {
                rect: rect(0.0, 0.0, 2.0, 2.0),
                color: color(),
            },
        );
        state.reset(canvas);
        assert!(state.ops(canvas).is_empty());
        assert_eq!(state.ops(other).len(), 1);
    }
}
