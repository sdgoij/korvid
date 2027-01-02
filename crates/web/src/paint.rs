//! Paint display list built from a flushed layout.
//!
//! **Paint order (simplified CSS stacking).** The root and every positioned
//! (`position: relative | absolute`) element with a numeric `z-index` form a
//! stacking context. Within one context the traversal paints: the context
//! element's own background/border, positioned descendant contexts with a
//! negative `z-index` (ascending `z-index`, document order on ties, each as its
//! own context), in-flow content in document order (non-positioned elements,
//! `z-index: auto` positioned elements, and `z-index: 0` contexts painted
//! atomically where they appear), then positioned descendant contexts with a
//! positive `z-index` (ascending, document order on ties). A descendant context
//! is collected by its nearest ancestor context only; a nested context's
//! descendants stay inside it. `z-index` on a non-positioned element is
//! ignored, and `opacity`/`transform` do not create stacking contexts in this
//! layer (`opacity` is still unapplied). [`build`] and [`hit_test`] share this
//! single ordering walk, so hit testing returns the last-painted (topmost)
//! element.
//!
//! **Transforms.** Supported transforms (`translate*`, `scale*`) compose to an
//! axis-aligned map resolved at paint time (see [`crate::transform`]); the
//! accumulated map transforms every item in a transformed element's subtree
//! (fills, borders, text and clips). Transforms do not affect layout
//! (`offsetWidth`/`offsetHeight` stay untransformed; `getBoundingClientRect`
//! includes them). Text is scaled in font size by the accumulated vertical
//! factor; horizontal stretching is not expressible in GPUI, so a non-uniform
//! `scale(sx, sy)` scales the text box by `(sx, sy)` but lays the glyphs out at
//! a uniform `font_size * sy` (a documented approximation). Border radii scale
//! by the smaller axis factor and border widths by their axis factor.
//!
//! **Scroll offsets and transforms.** A scrolled node translates its
//! descendants by `-scroll_left`/`-scroll_top` (the node's own background and
//! border do not move) in its own local space; its transform then applies to
//! both itself and the scrolled content (scroll first, then the ancestor
//! transform), and its overflow clip is its transformed padding box.
//!
//! `clip` on every item is the intersection, in painted coordinates, of the
//! padding boxes (border box minus border widths) of all ancestors whose
//! `overflow` is `hidden`, `scroll` or `auto`. A node's own overflow clips its
//! descendants, not itself. When only one axis has a non-visible overflow, the
//! padding box clips both axes; a single `Option<Rect>` cannot express per-axis
//! clipping.
//!
//! `visibility: hidden` suppresses the node's own items but its children are
//! still visited because they can override `visibility: visible`. A
//! `display: none` subtree has no layout and contributes nothing.
//!
//! **Canvas.** A `<canvas>` element paints its background and border as usual
//! and then a [`PaintItem::Canvas`] carrying the recorded 2D display list: the
//! CSS content box as `rect`, that content box intersected with the ancestor
//! clips as `clip` (canvas content never draws outside its own box) and the
//! bitmap dimensions the operations' coordinates are in. The operations stay in
//! bitmap coordinates; the renderer maps them onto `rect` (`rect size / bitmap
//! size`). Canvas children are fallback content and paint nothing.

use crate::canvas::{CanvasOp, CanvasState};
use crate::dom::{Dom, DomId, NodeKind};
use crate::layout::{LayoutEngine, Rect, TextStyle};
use crate::scroll::{ScrollState, content_box, effective_offset, padding_box};
use crate::style::{BorderStyle, Display, Edges, Overflow, Position, Rgba, StyleEngine, Visibility};
use crate::transform::{Affine2D, element_transform};

/// One drawing primitive in the paint list.
#[derive(Debug, Clone, PartialEq)]
pub enum PaintItem {
    /// A background fill covering `rect`; `radius` is the uniform
    /// `border-radius` in px.
    Fill {
        rect: Rect,
        color: Rgba,
        radius: f32,
        clip: Option<Rect>,
    },
    /// A border painted on `rect`'s border box. `widths` is the per-side border
    /// width in px (the renderer paints the four edges and corners).
    Border {
        rect: Rect,
        color: Rgba,
        widths: Edges<f32>,
        radius: f32,
        clip: Option<Rect>,
    },
    /// A text run laid out in `rect` with the element's computed text style.
    /// `preserve_whitespace` is true for `white-space: pre`/`pre-wrap` text
    /// (the renderer keeps spaces and newlines instead of collapsing runs).
    Text {
        rect: Rect,
        text: String,
        style: TextStyle,
        color: Rgba,
        preserve_whitespace: bool,
        clip: Option<Rect>,
    },
    /// A `<canvas>` element's recorded 2D display list. `rect` is the canvas
    /// CSS content box (transformed, scroll-adjusted); `clip` is `rect`
    /// intersected with the ancestor clips; `bitmap_width`/`bitmap_height` are
    /// the bitmap dimensions the operations' coordinates are in (the
    /// `width`/`height` attributes, default 300×150). The renderer scales the
    /// bitmap space onto `rect`.
    Canvas {
        rect: Rect,
        clip: Option<Rect>,
        bitmap_width: f32,
        bitmap_height: f32,
        ops: Vec<CanvasOp>,
    },
}

/// The display list for a DOM subtree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PaintList {
    pub items: Vec<PaintItem>,
}

/// Walks the laid-out subtree rooted at `root` and produces its [`PaintList`].
/// Styles must have been flushed (a flush before painting computes every
/// connected node). `scroll` supplies the scroll offsets applied to scrolled
/// containers' descendants and `canvas` the recorded 2D display lists, which
/// become [`PaintItem::Canvas`] items for `<canvas>` elements.
pub fn build(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    canvas: &CanvasState,
    root: DomId,
) -> PaintList {
    let items = collect_entries(dom, styles, layout, scroll, canvas, root)
        .into_iter()
        .filter_map(|entry| match entry {
            PaintEntry::Item(item) => Some(item),
            PaintEntry::Hit { .. } => None,
        })
        .collect();
    PaintList { items }
}

/// Returns the topmost element whose painted (transformed) border box contains
/// `(x, y)` in viewport coordinates, using the same stacking order, scroll
/// translation, transform and clip rules as [`build`].
///
/// The shared ordering walk emits elements in paint order; walking it in
/// reverse returns the last-painted (topmost) element. A `visibility: hidden`
/// element is not hit itself, though a visible descendant still is (the
/// property inherits, so a descendant opts back in with `visibility: visible`).
/// Text and comment nodes are not hit targets: a point over text hits its
/// nearest enclosing element because the parent's box is emitted before its
/// children. The root document node is not an element and is never returned.
/// A `<canvas>` is a normal box, so the recorded display list does not affect
/// hit testing and no canvas state is taken here.
pub fn hit_test(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    root: DomId,
    x: f32,
    y: f32,
) -> Option<DomId> {
    let entries = collect_entries(dom, styles, layout, scroll, &CanvasState::new(), root);
    for entry in entries.into_iter().rev() {
        if let PaintEntry::Hit { node, rect, clip } = entry
            && in_clip(clip, x, y)
            && rect.contains(x, y)
        {
            return Some(node);
        }
    }
    None
}

/// One step of the shared paint-order walk: a drawable item or the hit-test
/// record of a visible element (emitted at the element's own painting stage,
/// before its descendants).
enum PaintEntry {
    Item(PaintItem),
    Hit {
        node: DomId,
        rect: Rect,
        clip: Option<Rect>,
    },
}

fn collect_entries(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    canvas: &CanvasState,
    root: DomId,
) -> Vec<PaintEntry> {
    let mut walker = Walker {
        dom,
        styles,
        layout,
        scroll,
        canvas,
        entries: Vec::new(),
    };
    walker.walk_root(root);
    walker.entries
}

/// Accumulated state on the way down the tree. `scroll_x`/`scroll_y` are the
/// effective layout offsets from scrolling ancestors; `transform` maps those
/// effective layout coordinates to painted coordinates; `clip` is the
/// screen-space clip inherited from clipping ancestors.
#[derive(Debug, Clone, Copy)]
struct WalkState {
    scroll_x: f32,
    scroll_y: f32,
    transform: Affine2D,
    clip: Option<Rect>,
}

struct NodePlan {
    node: DomId,
    /// The node's own box after transforms and scroll offsets (screen coords).
    rect: Rect,
    /// The node's box with ancestor scroll offsets applied but before any
    /// transform; replaced-element content boxes resolve their border widths
    /// and paddings in this space so transforms scale them exactly like the
    /// border box.
    effective: Rect,
    /// The clip inherited from ancestors (screen coords); the node's own
    /// overflow clip applies to its children only.
    clip: Option<Rect>,
    /// State handed to the node's children (its transformed clip and scroll
    /// offset included).
    child_state: WalkState,
    /// The accumulated transform applied to this node and its subtree.
    transform: Affine2D,
    is_element: bool,
    visible: bool,
    text: Option<String>,
    /// `Some(z)` when the node is a positioned element with a numeric
    /// `z-index`, i.e. a stacking context.
    stacking_z: Option<i32>,
}

struct Walker<'a> {
    dom: &'a Dom,
    styles: &'a mut StyleEngine,
    layout: &'a LayoutEngine,
    scroll: &'a ScrollState,
    canvas: &'a CanvasState,
    entries: Vec<PaintEntry>,
}

impl Walker<'_> {
    fn walk_root(&mut self, root: DomId) {
        let state = WalkState {
            scroll_x: 0.0,
            scroll_y: 0.0,
            transform: Affine2D::identity(),
            clip: None,
        };
        if let Some(plan) = self.plan(root, state) {
            self.paint_context(plan);
        }
    }

    fn plan(&mut self, node: DomId, state: WalkState) -> Option<NodePlan> {
        let node_ref = self.dom.node(node)?;
        let text = match node_ref.kind() {
            // Comments and fragments never paint: a fragment is never a child
            // of another node, so it cannot appear in the connected tree.
            NodeKind::Comment { .. } | NodeKind::DocumentFragment => return None,
            NodeKind::Text { data } => Some(data.clone()),
            NodeKind::Element { .. } | NodeKind::Document => None,
        };
        let is_element = matches!(node_ref.kind(), NodeKind::Element { .. });
        let layout_rect = self.layout.bounds(self.dom, node)?;
        let effective = Rect {
            x: layout_rect.x + state.scroll_x,
            y: layout_rect.y + state.scroll_y,
            ..layout_rect
        };
        let (display, visible, overflow_x, overflow_y, border_width, stacking_z, own) = {
            let style = self.styles.computed(self.dom, node)?;
            let own = if is_element {
                element_transform(style, effective)
            } else {
                Affine2D::identity()
            };
            let stacking_z = if is_element && style.position != Position::Static {
                style.z_index
            } else {
                None
            };
            (
                style.display,
                style.visibility == Visibility::Visible,
                style.overflow_x,
                style.overflow_y,
                style.border_width,
                stacking_z,
                own,
            )
        };
        if display == Display::None {
            return None;
        }
        let transform = Affine2D::compose(state.transform, own);
        let rect = transform.transform_rect(effective);
        let mut child_state = WalkState { transform, ..state };
        if is_element && (clips(overflow_x) || clips(overflow_y)) {
            let padding = padding_box(effective, &border_width);
            child_state.clip = intersect(state.clip, transform.transform_rect(padding));
            let offset = effective_offset(
                self.dom,
                self.layout,
                self.scroll,
                node,
                overflow_x,
                overflow_y,
                border_width,
            );
            child_state.scroll_x = state.scroll_x - offset.left;
            child_state.scroll_y = state.scroll_y - offset.top;
        }
        Some(NodePlan {
            node,
            rect,
            effective,
            clip: state.clip,
            child_state,
            transform,
            is_element,
            visible,
            text,
            stacking_z,
        })
    }

    fn emit_own(&mut self, plan: &NodePlan) {
        if !plan.visible {
            return;
        }
        if let Some(text) = &plan.text {
            if text.is_empty() {
                return;
            }
            let Some(style) = self.styles.computed(self.dom, plan.node) else {
                return;
            };
            let color = style.color;
            let mut text_style = TextStyle::from_computed(style);
            let preserve_whitespace = matches!(
                style.white_space,
                crate::style::WhiteSpace::Pre | crate::style::WhiteSpace::PreWrap
            );
            // GPUI cannot stretch glyphs horizontally, so the font size follows
            // the vertical scale factor and the painted box follows both axes.
            let scale_y = plan.transform.scale_y.abs();
            text_style.font_size *= scale_y;
            text_style.line_height = text_style.line_height.map(|height| height * scale_y);
            self.entries.push(PaintEntry::Item(PaintItem::Text {
                rect: plan.rect,
                text: text.clone(),
                style: text_style,
                color,
                preserve_whitespace,
                clip: plan.clip,
            }));
            return;
        }
        if !plan.is_element {
            return;
        }
        let Some(style) = self.styles.computed(self.dom, plan.node) else {
            return;
        };
        let scale_x = plan.transform.scale_x.abs();
        let scale_y = plan.transform.scale_y.abs();
        let radius = style.border_radius * scale_x.min(scale_y);
        let background_color = style.background_color;
        let border_color = style.border_color;
        let widths = Edges {
            top: painted_width(style.border_style.top, style.border_width.top) * scale_y,
            right: painted_width(style.border_style.right, style.border_width.right) * scale_x,
            bottom: painted_width(style.border_style.bottom, style.border_width.bottom) * scale_y,
            left: painted_width(style.border_style.left, style.border_width.left) * scale_x,
        };
        if background_color.a > 0.0 {
            self.entries.push(PaintEntry::Item(PaintItem::Fill {
                rect: plan.rect,
                color: background_color,
                radius,
                clip: plan.clip,
            }));
        }
        emit_borders(plan.rect, border_color, widths, radius, plan.clip, &mut self.entries);
        if self.dom.tag_name(plan.node) == Some("canvas") {
            // Replaced content: the canvas paints inside its CSS content box
            // and is clipped to it, so its drawing never escapes the box.
            let content = plan.transform.transform_rect(content_box(plan.effective, style));
            let (bitmap_width, bitmap_height) = crate::canvas::bitmap_size(self.dom, plan.node);
            self.entries.push(PaintEntry::Item(PaintItem::Canvas {
                rect: content,
                clip: intersect(plan.clip, content),
                bitmap_width: bitmap_width as f32,
                bitmap_height: bitmap_height as f32,
                ops: self.canvas.ops(plan.node).to_vec(),
            }));
        }
        self.entries.push(PaintEntry::Hit {
            node: plan.node,
            rect: plan.rect,
            clip: plan.clip,
        });
    }

    /// Paints one stacking context: its own background/border, its negative
    /// descendant contexts, its in-flow content, then its positive descendant
    /// contexts.
    fn paint_context(&mut self, plan: NodePlan) {
        self.emit_own(&plan);
        let mut negative: Vec<(i32, NodePlan)> = Vec::new();
        let mut positive: Vec<(i32, NodePlan)> = Vec::new();
        for &child in self.dom.children(plan.node) {
            self.collect_hoisted(child, plan.child_state, &mut negative, &mut positive);
        }
        // Collected in document order and sorted stably by z-index, so ties
        // keep document order.
        negative.sort_by_key(|entry| entry.0);
        for (_, child_plan) in negative {
            self.paint_context(child_plan);
        }
        for &child in self.dom.children(plan.node) {
            self.walk_in_flow(child, plan.child_state);
        }
        positive.sort_by_key(|entry| entry.0);
        for (_, child_plan) in positive {
            self.paint_context(child_plan);
        }
    }

    /// Collects positioned `z-index` contexts in `node`'s subtree for the
    /// enclosing stacking context. Descent stops at any stacking context (a
    /// nested context is collected by its own nearest ancestor).
    fn collect_hoisted(
        &mut self,
        node: DomId,
        state: WalkState,
        negative: &mut Vec<(i32, NodePlan)>,
        positive: &mut Vec<(i32, NodePlan)>,
    ) {
        let Some(plan) = self.plan(node, state) else {
            return;
        };
        if let Some(z) = plan.stacking_z {
            if z < 0 {
                negative.push((z, plan));
            } else if z > 0 {
                positive.push((z, plan));
            }
            return;
        }
        for &child in self.dom.children(plan.node) {
            self.collect_hoisted(child, plan.child_state, negative, positive);
        }
    }

    fn walk_in_flow(&mut self, node: DomId, state: WalkState) {
        let Some(plan) = self.plan(node, state) else {
            return;
        };
        if let Some(z) = plan.stacking_z {
            if z == 0 {
                // `z-index: 0` forms a stacking context painted atomically in
                // its document position within the in-flow group.
                self.paint_context(plan);
            }
            // Non-zero contexts were painted in the negative/positive groups.
            return;
        }
        self.emit_own(&plan);
        for &child in self.dom.children(plan.node) {
            self.walk_in_flow(child, plan.child_state);
        }
    }
}

fn in_clip(clip: Option<Rect>, x: f32, y: f32) -> bool {
    match clip {
        Some(clip) => clip.contains(x, y),
        None => true,
    }
}

fn emit_borders(
    rect: Rect,
    colors: Edges<Rgba>,
    widths: Edges<f32>,
    radius: f32,
    clip: Option<Rect>,
    entries: &mut Vec<PaintEntry>,
) {
    if widths.top <= 0.0 && widths.right <= 0.0 && widths.bottom <= 0.0 && widths.left <= 0.0 {
        return;
    }
    if colors.top == colors.right && colors.right == colors.bottom && colors.bottom == colors.left {
        entries.push(PaintEntry::Item(PaintItem::Border {
            rect,
            color: colors.top,
            widths,
            radius,
            clip,
        }));
        return;
    }
    // Differing per-side colours: the item carries one colour, so emit one
    // item per painted side with widths isolated to that side.
    if widths.top > 0.0 {
        entries.push(PaintEntry::Item(PaintItem::Border {
            rect,
            color: colors.top,
            widths: Edges::new(widths.top, 0.0, 0.0, 0.0),
            radius,
            clip,
        }));
    }
    if widths.right > 0.0 {
        entries.push(PaintEntry::Item(PaintItem::Border {
            rect,
            color: colors.right,
            widths: Edges::new(0.0, widths.right, 0.0, 0.0),
            radius,
            clip,
        }));
    }
    if widths.bottom > 0.0 {
        entries.push(PaintEntry::Item(PaintItem::Border {
            rect,
            color: colors.bottom,
            widths: Edges::new(0.0, 0.0, widths.bottom, 0.0),
            radius,
            clip,
        }));
    }
    if widths.left > 0.0 {
        entries.push(PaintEntry::Item(PaintItem::Border {
            rect,
            color: colors.left,
            widths: Edges::new(0.0, 0.0, 0.0, widths.left),
            radius,
            clip,
        }));
    }
}

fn painted_width(border_style: BorderStyle, width: f32) -> f32 {
    if border_style == BorderStyle::Solid && width > 0.0 {
        width
    } else {
        0.0
    }
}

fn clips(overflow: Overflow) -> bool {
    matches!(overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
}

fn intersect(outer: Option<Rect>, inner: Rect) -> Option<Rect> {
    let Some(outer) = outer else {
        return Some(inner);
    };
    let x = outer.x.max(inner.x);
    let y = outer.y.max(inner.y);
    let right = outer.right().min(inner.right());
    let bottom = outer.bottom().min(inner.bottom());
    Some(Rect {
        x,
        y,
        width: (right - x).max(0.0),
        height: (bottom - y).max(0.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::parse_stylesheet;
    use crate::dom::Dom;
    use crate::layout::FixedWidthMeasure;

    struct Fixture {
        dom: Dom,
        styles: StyleEngine,
        layout: LayoutEngine,
        scroll: ScrollState,
        canvas: CanvasState,
        measure: FixedWidthMeasure,
    }

    impl Fixture {
        fn new(css: &str) -> Self {
            let sheet = parse_stylesheet(css);
            assert!(
                sheet.warnings.is_empty(),
                "unexpected CSS warnings: {:?}",
                sheet.warnings
            );
            let mut styles = StyleEngine::new();
            styles.set_stylesheet(sheet);
            let mut layout = LayoutEngine::new();
            layout.set_viewport(400.0, 300.0);
            Self {
                dom: Dom::new(),
                styles,
                layout,
                scroll: ScrollState::new(),
                canvas: CanvasState::new(),
                measure: FixedWidthMeasure::default(),
            }
        }

        fn element(&mut self, parent: DomId, tag: &str, id: Option<&str>) -> DomId {
            let node = self.dom.create_element(tag);
            if let Some(id) = id
                && let Err(error) = self.dom.set_attribute(node, "id", id)
            {
                panic!("set id failed: {error}");
            }
            if let Err(error) = self.dom.append_child(parent, node) {
                panic!("append failed: {error}");
            }
            node
        }

        fn paint(&mut self, root: DomId) -> PaintList {
            let _ = self.layout.flush(&self.dom, &mut self.styles, &mut self.measure);
            build(
                &self.dom,
                &mut self.styles,
                &self.layout,
                &self.scroll,
                &self.canvas,
                root,
            )
        }

        fn hit(&mut self, x: f32, y: f32) -> Option<DomId> {
            let _ = self.layout.flush(&self.dom, &mut self.styles, &mut self.measure);
            let document = self.dom.document();
            hit_test(&self.dom, &mut self.styles, &self.layout, &self.scroll, document, x, y)
        }

        fn scroll_to(&mut self, node: DomId, left: f32, top: f32) -> bool {
            let _ = self.layout.flush(&self.dom, &mut self.styles, &mut self.measure);
            match crate::scroll::scroll_to(
                &self.dom,
                &mut self.styles,
                &self.layout,
                &mut self.scroll,
                node,
                left,
                top,
            ) {
                Some(result) => result.changed,
                None => panic!("node has no layout box to scroll"),
            }
        }
    }

    fn assert_approx(actual: f32, expected: f32, label: &str) {
        assert!(
            (actual - expected).abs() <= 0.01,
            "{label}: expected {expected}, got {actual}"
        );
    }

    fn assert_rect(actual: Rect, expected: Rect, label: &str) {
        assert_approx(actual.x, expected.x, &format!("{label}.x"));
        assert_approx(actual.y, expected.y, &format!("{label}.y"));
        assert_approx(actual.width, expected.width, &format!("{label}.width"));
        assert_approx(actual.height, expected.height, &format!("{label}.height"));
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    #[test]
    fn paint_list_emits_fill_border_and_text_in_document_order() {
        let css = "
            #box { width: 200px; height: 100px; background-color: #112233; border-width: 4px;
                   border-style: solid; border-color: red; border-radius: 5px; overflow: hidden;
                   box-sizing: border-box; color: blue; font-size: 20px; }
            #inner { width: 50px; height: 40px; background-color: white; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let root = fixture.element(document, "div", Some("box"));
        let _inner = fixture.element(root, "div", Some("inner"));
        let text = fixture.dom.create_text("hi");
        if let Err(error) = fixture.dom.append_child(root, text) {
            panic!("append failed: {error}");
        }
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 4, "items: {:?}", list.items);

        let box_rect = rect(0.0, 0.0, 200.0, 100.0);
        match &list.items[0] {
            PaintItem::Fill {
                rect: fill_rect,
                color,
                radius,
                clip,
            } => {
                assert_rect(*fill_rect, box_rect, "box fill");
                assert_eq!(*color, Rgba::from_rgba8([0x11, 0x22, 0x33, 255]));
                assert_approx(*radius, 5.0, "radius");
                assert_eq!(*clip, None);
            }
            other => panic!("expected the box fill first, got {other:?}"),
        }
        match &list.items[1] {
            PaintItem::Border {
                rect: border_rect,
                color,
                widths,
                radius,
                clip,
            } => {
                assert_rect(*border_rect, box_rect, "border rect");
                assert_eq!(*color, Rgba::from_rgba8([255, 0, 0, 255]));
                assert_eq!(*widths, Edges::all(4.0));
                assert_approx(*radius, 5.0, "border radius");
                assert_eq!(*clip, None);
            }
            other => panic!("expected the border second, got {other:?}"),
        }
        let padding_box = rect(4.0, 4.0, 192.0, 92.0);
        match &list.items[2] {
            PaintItem::Fill {
                rect: inner_rect,
                color,
                clip,
                ..
            } => {
                assert_rect(*inner_rect, rect(4.0, 4.0, 50.0, 40.0), "inner fill");
                assert_eq!(*color, Rgba::WHITE);
                assert_eq!(
                    clip.map(|value| (value.x, value.y, value.width, value.height)),
                    Some((4.0, 4.0, 192.0, 92.0))
                );
                assert_rect(clip.unwrap_or_default(), padding_box, "inner clip");
            }
            other => panic!("expected the inner fill third, got {other:?}"),
        }
        match &list.items[3] {
            PaintItem::Text {
                rect: text_rect,
                text: content,
                style,
                color,
                preserve_whitespace,
                clip,
            } => {
                assert!(!preserve_whitespace);
                assert_eq!(content, "hi");
                assert_rect(*text_rect, rect(4.0, 44.0, 192.0, 24.0), "text rect");
                assert_approx(style.font_size, 20.0, "text font size");
                assert_eq!(*color, Rgba::from_rgba8([0, 0, 255, 255]));
                assert!(clip.is_some());
            }
            other => panic!("expected the text last, got {other:?}"),
        }
    }

    #[test]
    fn hidden_visibility_skips_the_node_but_paints_visible_descendants() {
        let css = "
            #parent { width: 100px; height: 50px; background-color: red; visibility: hidden; }
            #child { width: 20px; height: 10px; background-color: blue; visibility: visible; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let parent = fixture.element(document, "div", Some("parent"));
        let _child = fixture.element(parent, "div", Some("child"));
        let hidden_text = fixture.dom.create_text("not painted");
        if let Err(error) = fixture.dom.append_child(parent, hidden_text) {
            panic!("append failed: {error}");
        }
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 1, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Fill { color, .. } => {
                assert_eq!(*color, Rgba::from_rgba8([0, 0, 255, 255]));
            }
            other => panic!("expected only the visible child fill, got {other:?}"),
        }
    }

    #[test]
    fn display_none_nodes_and_their_subtrees_are_skipped() {
        let css = "
            #gone { display: none; width: 50px; height: 50px; background-color: red; }
            #nested { width: 20px; height: 20px; background-color: blue; }
            #keep { width: 30px; height: 30px; background-color: green; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let gone = fixture.element(wrapper, "div", Some("gone"));
        let _nested = fixture.element(gone, "div", Some("nested"));
        let keep = fixture.element(wrapper, "div", Some("keep"));
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 1, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Fill { color, rect: fill, .. } => {
                assert_eq!(*color, Rgba::from_rgba8([0, 128, 0, 255]));
                assert_rect(*fill, rect(0.0, 0.0, 30.0, 30.0), "keep fill");
            }
            other => panic!("expected only the kept fill, got {other:?}"),
        }
        assert_eq!(fixture.layout.bounds(&fixture.dom, gone), None);
        assert!(fixture.layout.bounds(&fixture.dom, keep).is_some());
    }

    #[test]
    fn clip_accumulates_nested_overflow_padding_boxes() {
        let css = "
            #outer { width: 200px; height: 150px; border-width: 10px; border-style: solid;
                     padding: 5px; overflow: hidden; box-sizing: border-box; }
            #middle { width: 100px; height: 80px; border-width: 2px; border-style: solid;
                      overflow: scroll; box-sizing: border-box; }
            #leaf { width: 40px; height: 30px; background-color: red; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let outer = fixture.element(document, "div", Some("outer"));
        let middle = fixture.element(outer, "div", Some("middle"));
        let leaf = fixture.element(middle, "div", Some("leaf"));
        let list = fixture.paint(document);
        let fills: Vec<&PaintItem> = list
            .items
            .iter()
            .filter(|item| matches!(item, PaintItem::Fill { .. }))
            .collect();
        assert_eq!(fills.len(), 1, "items: {:?}", list.items);
        let fill = fills[0];
        match fill {
            PaintItem::Fill {
                rect: fill_rect,
                color,
                clip,
                ..
            } => {
                assert_eq!(*color, Rgba::from_rgba8([255, 0, 0, 255]));
                assert_rect(*fill_rect, rect(17.0, 17.0, 40.0, 30.0), "leaf fill");
                let Some(clip) = clip else {
                    panic!("the leaf must be clipped by both overflow ancestors");
                };
                // outer padding box: (10,10,180,130); middle padding box:
                // (17,17,96,76); the intersection is the middle's padding box.
                assert_rect(*clip, rect(17.0, 17.0, 96.0, 76.0), "accumulated clip");
            }
            other => panic!("expected a fill, got {other:?}"),
        }
        let leaf_bounds = fixture
            .layout
            .bounds(&fixture.dom, leaf)
            .unwrap_or_else(|| panic!("leaf should be laid out"));
        assert_rect(leaf_bounds, rect(17.0, 17.0, 40.0, 30.0), "leaf bounds");
        assert!(fixture.layout.bounds(&fixture.dom, outer).is_some());
    }

    #[test]
    fn per_side_border_colors_emit_one_border_item_per_painted_side() {
        let css = "
            #box { width: 100px; height: 50px; border-width: 1px 2px 3px 4px; border-style: solid;
                   border-color: red green blue yellow; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let _box = fixture.element(document, "div", Some("box"));
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 4, "items: {:?}", list.items);
        let expected = [
            (Rgba::parse("red"), Edges::new(1.0, 0.0, 0.0, 0.0)),
            (Rgba::parse("green"), Edges::new(0.0, 2.0, 0.0, 0.0)),
            (Rgba::parse("blue"), Edges::new(0.0, 0.0, 3.0, 0.0)),
            (Rgba::parse("yellow"), Edges::new(0.0, 0.0, 0.0, 4.0)),
        ];
        for (item, (color, widths)) in list.items.iter().zip(expected) {
            match item {
                PaintItem::Border {
                    color: actual_color,
                    widths: actual_widths,
                    ..
                } => {
                    assert_eq!(Some(*actual_color), color);
                    assert_eq!(*actual_widths, widths);
                }
                other => panic!("expected a border item, got {other:?}"),
            }
        }
    }

    #[test]
    fn borders_are_not_painted_without_a_solid_style() {
        let css = "
            #box { width: 100px; height: 50px; border-width: 4px; background-color: white; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let _box = fixture.element(document, "div", Some("box"));
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 1, "items: {:?}", list.items);
        assert!(matches!(list.items[0], PaintItem::Fill { .. }));
    }

    fn fill_colors(list: &PaintList) -> Vec<Rgba> {
        list.items
            .iter()
            .filter_map(|item| match item {
                PaintItem::Fill { color, .. } => Some(*color),
                _ => None,
            })
            .collect()
    }

    fn red() -> Rgba {
        Rgba::from_rgba8([255, 0, 0, 255])
    }

    fn blue() -> Rgba {
        Rgba::from_rgba8([0, 0, 255, 255])
    }

    fn green() -> Rgba {
        Rgba::from_rgba8([0, 128, 0, 255])
    }

    fn yellow() -> Rgba {
        Rgba::from_rgba8([255, 255, 0, 255])
    }

    #[test]
    fn z_index_orders_paint_within_the_root_stacking_context() {
        let css = "
            #neg { position: relative; z-index: -1; width: 10px; height: 10px; background-color: red; }
            #flow { width: 10px; height: 10px; background-color: blue; }
            #pos { position: relative; z-index: 2; width: 10px; height: 10px; background-color: green; }
            #later { width: 10px; height: 10px; background-color: yellow; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let _neg = fixture.element(wrapper, "div", Some("neg"));
        let _flow = fixture.element(wrapper, "div", Some("flow"));
        let _pos = fixture.element(wrapper, "div", Some("pos"));
        let _later = fixture.element(wrapper, "div", Some("later"));
        let list = fixture.paint(document);
        assert_eq!(
            fill_colors(&list),
            vec![red(), blue(), yellow(), green()],
            "negative z first, then in-flow in document order, then positive z"
        );
    }

    #[test]
    fn equal_z_index_ties_paint_in_document_order() {
        let css = "
            #a { position: relative; z-index: 3; width: 10px; height: 10px; background-color: red; }
            #b { position: relative; z-index: 3; width: 10px; height: 10px; background-color: blue; }
            #c { position: relative; z-index: -2; width: 10px; height: 10px; background-color: green; }
            #d { position: relative; z-index: -2; width: 10px; height: 10px; background-color: yellow; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let _a = fixture.element(wrapper, "div", Some("a"));
        let _b = fixture.element(wrapper, "div", Some("b"));
        let _c = fixture.element(wrapper, "div", Some("c"));
        let _d = fixture.element(wrapper, "div", Some("d"));
        let list = fixture.paint(document);
        assert_eq!(fill_colors(&list), vec![green(), yellow(), red(), blue()]);
    }

    #[test]
    fn z_index_on_static_elements_is_ignored_by_paint_order() {
        let css = "
            #first { width: 100px; height: 100px; margin-top: 0px; background-color: red; z-index: 10; }
            #second { width: 100px; height: 100px; margin-top: -100px; background-color: blue; z-index: -5; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let _first = fixture.element(wrapper, "div", Some("first"));
        let second = fixture.element(wrapper, "div", Some("second"));
        let list = fixture.paint(document);
        assert_eq!(
            fill_colors(&list),
            vec![red(), blue()],
            "z-index on non-positioned elements does not reorder paint"
        );
        assert_eq!(
            fixture.hit(50.0, 50.0),
            Some(second),
            "hit testing follows paint order, not the ignored z-index"
        );
    }

    #[test]
    fn nested_stacking_contexts_are_confined_to_their_parent_context() {
        let css = "
            #outer { position: relative; z-index: 1; width: 100px; height: 100px; background-color: #010101; }
            #outer-neg { position: relative; z-index: -10; width: 10px; height: 10px; background-color: red; }
            #outer-flow { width: 10px; height: 10px; background-color: blue; }
            #outer-pos { position: relative; z-index: 10; width: 10px; height: 10px; background-color: green; }
            #after { width: 10px; height: 10px; background-color: yellow; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let outer = fixture.element(wrapper, "div", Some("outer"));
        let _neg = fixture.element(outer, "div", Some("outer-neg"));
        let _flow = fixture.element(outer, "div", Some("outer-flow"));
        let _pos = fixture.element(outer, "div", Some("outer-pos"));
        let _after = fixture.element(wrapper, "div", Some("after"));
        let list = fixture.paint(document);
        assert_eq!(
            fill_colors(&list),
            vec![yellow(), Rgba::from_rgba8([1, 1, 1, 255]), red(), blue(), green()],
            "the outer context paints after in-flow #after, and its own negative/positive children stay inside it"
        );
    }

    #[test]
    fn zero_z_index_context_paints_at_its_document_position_and_confines_descendants() {
        let css = "
            #zero { position: relative; z-index: 0; width: 50px; height: 50px; background-color: blue; }
            #inner { position: relative; z-index: 100; width: 10px; height: 10px; background-color: red; }
            #after { width: 10px; height: 10px; background-color: green; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let zero = fixture.element(wrapper, "div", Some("zero"));
        let _inner = fixture.element(zero, "div", Some("inner"));
        let _after = fixture.element(wrapper, "div", Some("after"));
        let list = fixture.paint(document);
        assert_eq!(
            fill_colors(&list),
            vec![blue(), red(), green()],
            "a z-index:0 context is atomic in the in-flow group; its z-index:100 child stays inside it"
        );
    }

    #[test]
    fn hit_test_prefers_in_flow_over_a_negative_z_context_and_finds_the_negative_context_outside() {
        let css = "
            #wrapper { position: relative; width: 100px; height: 100px; }
            #neg { position: absolute; left: 0; top: 0; z-index: -1; width: 200px; height: 200px; background-color: red; }
            #flow { width: 50px; height: 50px; background-color: blue; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", Some("wrapper"));
        let neg = fixture.element(wrapper, "div", Some("neg"));
        let flow = fixture.element(wrapper, "div", Some("flow"));
        assert_eq!(
            fixture.hit(25.0, 25.0),
            Some(flow),
            "in-flow content paints over a negative-z context"
        );
        assert_eq!(
            fixture.hit(150.0, 150.0),
            Some(neg),
            "outside the wrapper and in-flow child the negative-z context is hit"
        );
    }

    #[test]
    fn hit_test_prefers_a_positive_z_context_over_a_later_in_flow_sibling() {
        let css = "
            #wrapper { position: relative; width: 100px; height: 100px; }
            #pos { position: absolute; left: 0; top: 0; z-index: 1; width: 100px; height: 100px; background-color: green; }
            #flow { width: 100px; height: 100px; background-color: blue; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", Some("wrapper"));
        let pos = fixture.element(wrapper, "div", Some("pos"));
        let _flow = fixture.element(wrapper, "div", Some("flow"));
        assert_eq!(
            fixture.hit(50.0, 50.0),
            Some(pos),
            "the positive-z context paints last even though it is earlier in document order"
        );
    }

    #[test]
    fn hit_test_prefers_the_last_painted_sibling_and_the_deepest_child() {
        let css = "
            #wrapper { position: relative; width: 200px; height: 100px; }
            #first { position: absolute; left: 0; top: 0; width: 100px; height: 100px; }
            #second { position: absolute; left: 0; top: 0; width: 100px; height: 100px; }
            #child { width: 20px; height: 20px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", Some("wrapper"));
        let first = fixture.element(wrapper, "div", Some("first"));
        let second = fixture.element(wrapper, "div", Some("second"));
        let child = fixture.element(first, "div", Some("child"));
        assert_eq!(fixture.hit(10.0, 10.0), Some(second), "the last sibling paints on top");
        assert_eq!(
            fixture.hit(150.0, 50.0),
            Some(wrapper),
            "outside both siblings hits the wrapper"
        );
        assert_eq!(fixture.hit(999.0, 999.0), None, "outside every box hits nothing");
        assert!(fixture.layout.bounds(&fixture.dom, child).is_some());
        // Moving the second sibling away exposes the first and its child.
        if let Err(error) = fixture
            .dom
            .set_attribute(second, "style", "position: absolute; left: 100px; top: 0;")
        {
            panic!("set style failed: {error}");
        }
        fixture.styles.mark_dirty(second);
        fixture.layout.mark_dirty(second);
        assert_eq!(
            fixture.hit(10.0, 10.0),
            Some(child),
            "the child of the first sibling wins"
        );
        assert_eq!(
            fixture.hit(50.0, 50.0),
            Some(first),
            "the first sibling outside the child"
        );
        assert_eq!(fixture.hit(150.0, 10.0), Some(second));
    }

    #[test]
    fn hit_test_respects_overflow_clips_and_skips_hidden_subtrees() {
        let css = "
            #clipper { width: 100px; height: 50px; border-width: 10px; border-style: solid;
                       box-sizing: border-box; overflow: hidden; }
            #tall { width: 40px; height: 200px; background-color: red; }
            #gone { display: none; width: 100px; height: 100px; }
            #unseen { visibility: hidden; width: 30px; height: 30px; }
            #visible { visibility: visible; width: 10px; height: 10px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let root = fixture.element(document, "div", Some("root"));
        let clipper = fixture.element(root, "div", Some("clipper"));
        let tall = fixture.element(clipper, "div", Some("tall"));
        let gone = fixture.element(tall, "div", Some("gone"));
        let unseen = fixture.element(root, "div", Some("unseen"));
        let visible = fixture.element(unseen, "div", Some("visible"));
        // Inside the clip: the overflowing child is hit.
        assert_eq!(fixture.hit(20.0, 20.0), Some(tall));
        let root_bounds = fixture.layout.bounds(&fixture.dom, root).unwrap_or_default();
        assert_eq!(Some(root_bounds.height), Some(80.0), "root bounds: {root_bounds:?}");
        // Below the clip (the child extends past it) the child is not hit and
        // the clipping ancestor's border box does not cover the point either.
        assert_eq!(fixture.hit(20.0, 80.0), None);
        // display: none has no layout and is never hit; its parent is.
        assert_eq!(fixture.hit(15.0, 15.0), Some(tall));
        assert!(fixture.layout.bounds(&fixture.dom, gone).is_none());
        // A visibility: hidden element is skipped, a visible descendant is hit.
        assert_eq!(fixture.hit(15.0, 15.0), Some(tall));
        let unseen_bounds = fixture
            .layout
            .bounds(&fixture.dom, unseen)
            .unwrap_or_else(|| panic!("the hidden element still lays out"));
        assert_eq!((unseen_bounds.x, unseen_bounds.y), (0.0, 50.0));
        // (15, 55) lies over #unseen but outside #visible (10x10 at its origin):
        // the hidden element is skipped and the point falls through to #root.
        assert_eq!(fixture.hit(15.0, 55.0), Some(root));
        assert_eq!(fixture.hit(5.0, 55.0), Some(visible));
    }

    #[test]
    fn hit_test_maps_a_point_over_text_to_its_parent_element() {
        let css = "
            #label { width: 100px; height: 40px; font-size: 16px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let label = fixture.element(document, "div", Some("label"));
        let text = fixture.dom.create_text("hello");
        if let Err(error) = fixture.dom.append_child(label, text) {
            panic!("append failed: {error}");
        }
        let text_bounds = {
            let _ = fixture
                .layout
                .flush(&fixture.dom, &mut fixture.styles, &mut fixture.measure);
            fixture
                .layout
                .bounds(&fixture.dom, text)
                .unwrap_or_else(|| panic!("the text leaf is laid out"))
        };
        let x = text_bounds.x + text_bounds.width / 2.0;
        let y = text_bounds.y + text_bounds.height / 2.0;
        assert_eq!(fixture.hit(x, y), Some(label));
    }

    fn scroll_fixture() -> (Fixture, DomId, DomId, DomId) {
        let css = "
            html, body { margin: 0; }
            #scroller { width: 100px; height: 100px; overflow: scroll; background-color: blue; }
            #child { width: 50px; height: 50px; background-color: red; }
            #below { width: 50px; height: 150px; background-color: green; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let scroller = fixture.element(body, "div", Some("scroller"));
        let child = fixture.element(scroller, "div", Some("child"));
        let below = fixture.element(scroller, "div", Some("below"));
        (fixture, scroller, child, below)
    }

    #[test]
    fn scroll_translates_and_clips_descendants_but_not_the_scroller() {
        let (mut fixture, scroller, _child, _below) = scroll_fixture();
        assert!(
            fixture.scroll_to(scroller, 0.0, 30.0),
            "scrolling by 30px inside 200px of content changes the offset"
        );
        let list = fixture.paint(fixture.dom.document());
        assert_eq!(list.items.len(), 3, "scroller fill, child fill, below fill: {list:?}");
        match &list.items[0] {
            PaintItem::Fill { rect: item_rect, .. } => {
                assert_rect(*item_rect, rect(0.0, 0.0, 100.0, 100.0), "scroller fill stays put");
            }
            other => panic!("expected the scroller fill first, got {other:?}"),
        }
        match &list.items[1] {
            PaintItem::Fill {
                rect: item_rect, clip, ..
            } => {
                // The child (layout y 0..50) is painted 30px higher.
                assert_rect(
                    *item_rect,
                    rect(0.0, -30.0, 50.0, 50.0),
                    "child moves up by the scroll offset",
                );
                assert_eq!(
                    *clip,
                    Some(rect(0.0, 0.0, 100.0, 100.0)),
                    "child is clipped to the padding box"
                );
            }
            other => panic!("expected the child fill second, got {other:?}"),
        }
        match &list.items[2] {
            PaintItem::Fill { rect: item_rect, .. } => {
                assert_rect(
                    *item_rect,
                    rect(0.0, 20.0, 50.0, 150.0),
                    "the following sibling moves up too",
                );
            }
            other => panic!("expected the below fill third, got {other:?}"),
        }
    }

    #[test]
    fn scroll_offsets_clamp_to_the_scrollable_range() {
        let (mut fixture, scroller, _child, _below) = scroll_fixture();
        let _ = fixture
            .layout
            .flush(&fixture.dom, &mut fixture.styles, &mut fixture.measure);
        let metrics = crate::scroll::metrics(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &fixture.scroll,
            scroller,
        )
        .unwrap_or_else(|| panic!("the scroller has metrics"));
        assert_approx(metrics.scroll_width, 100.0, "scroll width");
        assert_approx(metrics.scroll_height, 200.0, "scroll height");
        assert_approx(metrics.client_width, 100.0, "client width");
        assert_approx(metrics.client_height, 100.0, "client height");
        assert!(
            crate::scroll::scroll_to(
                &fixture.dom,
                &mut fixture.styles,
                &fixture.layout,
                &mut fixture.scroll,
                scroller,
                1000.0,
                1000.0,
            )
            .is_some_and(|result| result.changed)
        );
        let clamped = fixture.scroll.offset(scroller);
        assert_approx(clamped.left, 0.0, "no horizontal overflow clamps left to 0");
        assert_approx(
            clamped.top,
            100.0,
            "vertical offset clamps to scroll_height - client_height",
        );
        assert!(!fixture.scroll_to(scroller, 0.0, 100.0), "same offset is not a change");
    }

    #[test]
    fn visible_overflow_does_not_scroll() {
        let css = "
            html, body { margin: 0; }
            #visible { width: 100px; height: 100px; }
            #child { width: 50px; height: 200px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let container = fixture.element(body, "div", Some("visible"));
        let _child = fixture.element(container, "div", Some("child"));
        assert!(
            !fixture.scroll_to(container, 0.0, 30.0),
            "overflow: visible never scrolls"
        );
        assert_eq!(fixture.scroll.offset(container).top, 0.0);
    }

    #[test]
    fn hit_test_applies_scroll_translation_and_clips_scrolled_children() {
        let (mut fixture, scroller, child, below) = scroll_fixture();
        assert!(fixture.scroll_to(scroller, 0.0, 30.0));
        // After scrolling by 30, #child occupies y=-30..20 and #below y=20..170.
        assert_eq!(
            fixture.hit(25.0, 10.0),
            Some(child),
            "the scrolled child is hit at its new position"
        );
        assert_eq!(
            fixture.hit(25.0, 25.0),
            Some(below),
            "the original child box now belongs to the next sibling"
        );
        assert_eq!(fixture.hit(25.0, 50.0), Some(below));
        // Below the body's laid-out box nothing is hit (html/body are 100px tall).
        assert_eq!(fixture.hit(25.0, 150.0), None);
        // Scroll to the bottom: #child is clipped out entirely at y=-100..-50,
        // and the top of the box now shows #below.
        assert!(fixture.scroll_to(scroller, 0.0, 100.0));
        assert_eq!(fixture.hit(25.0, 10.0), Some(below));
    }

    #[test]
    fn transform_scales_and_translates_painted_rects_text_and_line_height() {
        let css = "
            #box { width: 100px; height: 50px; background-color: #112233; color: blue;
                   font-size: 10px; line-height: 15px;
                   transform: translate(10px, 5px) scale(2); transform-origin: 0 0; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let box_node = fixture.element(document, "div", Some("box"));
        let text = fixture.dom.create_text("hi");
        if let Err(error) = fixture.dom.append_child(box_node, text) {
            panic!("append failed: {error}");
        }
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 2, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Fill {
                rect: fill_rect, clip, ..
            } => {
                // translate(10px, 5px) scale(2) with origin (0, 0) maps
                // (x, y) -> (2x + 10, 2y + 5).
                assert_rect(*fill_rect, rect(10.0, 5.0, 200.0, 100.0), "transformed fill");
                assert_eq!(*clip, None);
            }
            other => panic!("expected a fill, got {other:?}"),
        }
        match &list.items[1] {
            PaintItem::Text {
                rect: text_rect, style, ..
            } => {
                assert_rect(*text_rect, rect(10.0, 5.0, 200.0, 30.0), "transformed text box");
                assert_approx(style.font_size, 20.0, "font size follows the scale factor");
                assert!(
                    style.line_height.is_some_and(|height| (height - 30.0).abs() <= 0.01),
                    "explicit line-height scales with the font: {:?}",
                    style.line_height
                );
            }
            other => panic!("expected a text item, got {other:?}"),
        }
    }

    #[test]
    fn non_uniform_scale_scales_the_box_by_both_axes_and_the_font_by_the_vertical_factor() {
        let css = "
            #box { width: 100px; height: 50px; background-color: red; color: black;
                   font-size: 10px; transform: scale(2, 3); transform-origin: 0 0; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let box_node = fixture.element(document, "div", Some("box"));
        let text = fixture.dom.create_text("hi");
        if let Err(error) = fixture.dom.append_child(box_node, text) {
            panic!("append failed: {error}");
        }
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 2, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Fill { rect: fill_rect, .. } => {
                assert_rect(*fill_rect, rect(0.0, 0.0, 200.0, 150.0), "non-uniform fill");
            }
            other => panic!("expected a fill, got {other:?}"),
        }
        match &list.items[1] {
            PaintItem::Text {
                rect: text_rect, style, ..
            } => {
                // Documented approximation: the box follows (sx, sy) but the
                // glyphs are laid out at font_size * sy, not stretched in x.
                assert_rect(*text_rect, rect(0.0, 0.0, 200.0, 36.0), "non-uniform text box");
                assert_approx(style.font_size, 30.0, "font size uses the vertical factor");
                assert_eq!(style.line_height, None, "normal line height follows font_size");
            }
            other => panic!("expected a text item, got {other:?}"),
        }
    }

    #[test]
    fn transform_scales_border_radius_by_the_smaller_axis_and_border_widths_by_axis() {
        let css = "
            #box { width: 100px; height: 50px; box-sizing: border-box;
                   border-width: 4px; border-style: solid; border-color: red; border-radius: 5px;
                   transform: scale(2, 3); transform-origin: 0 0; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let _box_node = fixture.element(document, "div", Some("box"));
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 1, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Border {
                rect: border_rect,
                widths,
                radius,
                ..
            } => {
                assert_rect(*border_rect, rect(0.0, 0.0, 200.0, 150.0), "transformed border");
                assert_eq!(*widths, Edges::new(12.0, 8.0, 12.0, 8.0));
                assert_approx(*radius, 10.0, "radius scales by min(sx, sy)");
            }
            other => panic!("expected a border, got {other:?}"),
        }
    }

    #[test]
    fn transformed_overflow_clip_is_the_transformed_padding_box_and_clips_children() {
        let css = "
            #clipper { width: 100px; height: 100px; border-width: 10px; border-style: solid;
                       box-sizing: border-box; overflow: hidden; background-color: blue;
                       transform: translate(5px, 0px) scale(2); transform-origin: 0 0; }
            #child { width: 40px; height: 30px; background-color: red; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let clipper = fixture.element(document, "div", Some("clipper"));
        let _child = fixture.element(clipper, "div", Some("child"));
        let list = fixture.paint(document);
        match &list.items[0] {
            PaintItem::Fill { rect: fill_rect, .. } => {
                assert_rect(*fill_rect, rect(5.0, 0.0, 200.0, 200.0), "transformed clipper fill");
            }
            other => panic!("expected the clipper fill, got {other:?}"),
        }
        let child_item = list
            .items
            .iter()
            .find(|item| matches!(item, PaintItem::Fill { color, .. } if *color == red()))
            .unwrap_or_else(|| panic!("expected the child fill in {list:?}"));
        match child_item {
            PaintItem::Fill {
                rect: child_rect, clip, ..
            } => {
                // Child is at layout (10, 10, 40, 30); (x, y) -> (2x + 5, 2y).
                assert_rect(*child_rect, rect(25.0, 20.0, 80.0, 60.0), "transformed child");
                // Padding box (10, 10, 80, 80) -> (25, 20, 160, 160).
                assert_rect(
                    clip.unwrap_or_default(),
                    rect(25.0, 20.0, 160.0, 160.0),
                    "transformed clip",
                );
            }
            other => panic!("expected a fill, got {other:?}"),
        }
    }

    #[test]
    fn hit_test_under_transform_uses_transformed_bounds_and_child_positions() {
        let css = "
            #parent { width: 100px; height: 100px;
                      transform: translate(50px, 0px) scale(0.5); transform-origin: 0 0; }
            #child { width: 40px; height: 40px; transform: translate(20px, 0px); }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let parent = fixture.element(document, "div", Some("parent"));
        let child = fixture.element(parent, "div", Some("child"));
        // Parent box 0..100 x 0..100 maps to 50..100 x 0..50. The child box
        // 0..40 translated 20 -> 20..60 maps to 60..80 x 0..20.
        assert_eq!(
            fixture.hit(55.0, 10.0),
            Some(parent),
            "the parent is hit inside its transformed bounds"
        );
        assert_eq!(
            fixture.hit(70.0, 10.0),
            Some(child),
            "the child is hit at its transformed position"
        );
        assert_eq!(fixture.hit(10.0, 10.0), None, "the vacated untransformed area misses");
        assert_eq!(
            fixture.hit(95.0, 45.0),
            Some(parent),
            "the far corner of the transformed parent is still inside"
        );
        assert_eq!(fixture.hit(105.0, 10.0), None, "outside the transformed parent misses");
    }

    #[test]
    fn scroll_and_transform_compose_scroll_first_then_ancestor_transform() {
        let css = "
            #scroller { width: 100px; height: 100px; overflow: scroll; background-color: blue;
                        transform: translate(10px, 0px); }
            #child { width: 50px; height: 50px; background-color: red; }
            #below { width: 50px; height: 150px; background-color: green; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let scroller = fixture.element(document, "div", Some("scroller"));
        let child = fixture.element(scroller, "div", Some("child"));
        let _below = fixture.element(scroller, "div", Some("below"));
        assert!(
            fixture.scroll_to(scroller, 0.0, 30.0),
            "scrolling inside the scrollable content range changes the offset"
        );
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 3, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Fill { rect: fill_rect, .. } => {
                assert_rect(*fill_rect, rect(10.0, 0.0, 100.0, 100.0), "translated scroller");
            }
            other => panic!("expected the scroller fill, got {other:?}"),
        }
        match &list.items[1] {
            PaintItem::Fill {
                rect: child_rect, clip, ..
            } => {
                // The child is scrolled up 30 first, then translated by the
                // scroller's transform: (10, -30).
                assert_rect(*child_rect, rect(10.0, -30.0, 50.0, 50.0), "scrolled+translated child");
                assert_rect(
                    clip.unwrap_or_default(),
                    rect(10.0, 0.0, 100.0, 100.0),
                    "clip is the transformed padding box",
                );
            }
            other => panic!("expected the child fill, got {other:?}"),
        }
        match &list.items[2] {
            PaintItem::Fill { rect: fill_rect, .. } => {
                assert_rect(*fill_rect, rect(10.0, 20.0, 50.0, 150.0), "scrolled+translated sibling");
            }
            other => panic!("expected the below fill, got {other:?}"),
        }
        assert_eq!(
            fixture.hit(25.0, 10.0),
            Some(child),
            "hit testing matches the scrolled+translated child"
        );
        assert_eq!(
            fixture.hit(5.0, 10.0),
            None,
            "the untransformed x position is outside the translated scroller"
        );
        assert_eq!(
            fixture.hit(25.0, -10.0),
            None,
            "the transformed clip still excludes points above the scroller"
        );
        let bounds = crate::scroll::translated_bounds(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &fixture.scroll,
            child,
        );
        assert_rect(
            bounds.unwrap_or_default(),
            rect(10.0, -30.0, 50.0, 50.0),
            "getBoundingClientRect-style bounds include scroll and transforms",
        );
    }

    #[test]
    fn translated_bounds_applies_own_and_ancestor_transforms_while_layout_stays_put() {
        let css = "
            html, body { margin: 0; }
            #parent { width: 100px; height: 100px;
                      transform: translate(50px, 0px) scale(0.5); transform-origin: 0 0; }
            #child { width: 40px; height: 40px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let parent = fixture.element(body, "div", Some("parent"));
        let child = fixture.element(parent, "div", Some("child"));
        let _ = fixture
            .layout
            .flush(&fixture.dom, &mut fixture.styles, &mut fixture.measure);
        let parent_bounds = crate::scroll::translated_bounds(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &fixture.scroll,
            parent,
        );
        assert_rect(
            parent_bounds.unwrap_or_default(),
            rect(50.0, 0.0, 50.0, 50.0),
            "parent transformed border box",
        );
        let child_bounds = crate::scroll::translated_bounds(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &fixture.scroll,
            child,
        );
        assert_rect(
            child_bounds.unwrap_or_default(),
            rect(50.0, 0.0, 20.0, 20.0),
            "child transformed border box includes the ancestor transform",
        );
        assert_rect(
            fixture.layout.bounds(&fixture.dom, child).unwrap_or_default(),
            rect(0.0, 0.0, 40.0, 40.0),
            "layout bounds stay untransformed",
        );
    }

    #[test]
    fn transforms_are_paint_only_on_positioned_elements() {
        let css = "
            #box { position: relative; left: 10px; top: 20px; width: 60px; height: 40px;
                   background-color: red;
                   transform: translate(5px, 5px) scale(2); transform-origin: 0 0; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let box_node = fixture.element(document, "div", Some("box"));
        let list = fixture.paint(document);
        assert_rect(
            fixture.layout.bounds(&fixture.dom, box_node).unwrap_or_default(),
            rect(10.0, 20.0, 60.0, 40.0),
            "the positioned layout box ignores the transform",
        );
        assert_eq!(list.items.len(), 1, "items: {:?}", list.items);
        match &list.items[0] {
            PaintItem::Fill { rect: fill_rect, .. } => {
                // Origin (10, 20); ops apply T(5, 5) · S(2) around it.
                assert_rect(*fill_rect, rect(15.0, 25.0, 120.0, 80.0), "transformed positioned box");
            }
            other => panic!("expected a fill, got {other:?}"),
        }
    }

    fn canvas_op(rect: Rect, color: Rgba) -> CanvasOp {
        CanvasOp::FillRect { rect, color }
    }

    #[test]
    fn canvas_paints_its_content_box_clipped_to_itself_with_ops_in_order() {
        let css = "
            html, body { margin: 0; }
            #wrapper { width: 400px; height: 300px; overflow: hidden; }
            /* Replaced-element sizing: default 300x150 content box in the flow. */
            canvas { display: block; padding: 5px; border-width: 2px; border-style: solid; }
            #small { width: 20px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let wrapper = fixture.element(body, "div", Some("wrapper"));
        let canvas = fixture.element(wrapper, "canvas", None);
        let color_a = Rgba::from_rgba8([255, 0, 0, 255]);
        let color_b = Rgba::from_rgba8([0, 0, 255, 128]);
        fixture
            .canvas
            .push(canvas, canvas_op(rect(0.0, 0.0, 100.0, 50.0), color_a));
        fixture.canvas.push(
            canvas,
            CanvasOp::StrokePath {
                ops: vec![
                    crate::canvas::PathOp::MoveTo { x: 1.0, y: 2.0 },
                    crate::canvas::PathOp::LineTo { x: 30.0, y: 40.0 },
                    crate::canvas::PathOp::Close,
                ],
                color: color_b,
                line_width: 2.0,
            },
        );
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 2, "items: {:?}", list.items);
        assert!(
            matches!(&list.items[0], PaintItem::Border { .. }),
            "the canvas border paints before its content: {:?}",
            list.items[0]
        );
        match &list.items[1] {
            PaintItem::Canvas {
                rect: content,
                clip,
                bitmap_width,
                bitmap_height,
                ops,
            } => {
                // Border 2 + padding 5 inset the default 300x150 content box.
                assert_rect(*content, rect(7.0, 7.0, 300.0, 150.0), "content box");
                assert_rect(clip.unwrap_or_default(), rect(7.0, 7.0, 300.0, 150.0), "own clip");
                assert_eq!(*bitmap_width, 300.0);
                assert_eq!(*bitmap_height, 150.0);
                assert_eq!(
                    ops,
                    &vec![
                        canvas_op(rect(0.0, 0.0, 100.0, 50.0), color_a),
                        CanvasOp::StrokePath {
                            ops: vec![
                                crate::canvas::PathOp::MoveTo { x: 1.0, y: 2.0 },
                                crate::canvas::PathOp::LineTo { x: 30.0, y: 40.0 },
                                crate::canvas::PathOp::Close,
                            ],
                            color: color_b,
                            line_width: 2.0,
                        },
                    ],
                    "ops keep their record order"
                );
            }
            other => panic!("expected a canvas item, got {other:?}"),
        }
        // The wrapper clips to its own box (400x300 from the origin).
        assert!(matches!(&list.items[1], PaintItem::Canvas { .. }));
        // Canvas children are fallback content: no paint items, no bounds.
        let fallback = fixture.dom.create_element("div");
        if let Err(error) = fixture.dom.append_child(canvas, fallback) {
            panic!("append failed: {error}");
        }
        fixture.styles.mark_dirty(canvas);
        fixture.layout.mark_dirty(canvas);
        let _ = fixture
            .layout
            .flush(&fixture.dom, &mut fixture.styles, &mut fixture.measure);
        assert_eq!(fixture.layout.bounds(&fixture.dom, fallback), None);
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 2, "items: {:?}", list.items);
        // Hit testing still treats the canvas as a normal box.
        assert_eq!(fixture.hit(20.0, 20.0), Some(canvas));
        assert_eq!(fixture.hit(350.0, 20.0), Some(wrapper));
    }

    #[test]
    fn canvas_item_follows_clips_transforms_and_scroll_offsets() {
        let css = "
            html, body { margin: 0; }
            #clipper { width: 100px; height: 80px; overflow: hidden; }
            #scroller { width: 100px; height: 80px; overflow: auto; }
            #inner { width: 200px; height: 200px; }
            #moved { transform: translate(10px, 20px); transform-origin: 0 0; }
            canvas { display: block; width: 100px; height: 50px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let clipper = fixture.element(body, "div", Some("clipper"));
        let clipped_canvas = fixture.element(clipper, "canvas", None);
        let scroller = fixture.element(body, "div", Some("scroller"));
        let inner = fixture.element(scroller, "div", Some("inner"));
        let scrolled_canvas = fixture.element(inner, "canvas", None);
        let moved = fixture.element(body, "div", Some("moved"));
        let moved_canvas = fixture.element(moved, "canvas", None);

        let list = fixture.paint(document);
        let canvases: Vec<(Rect, Option<Rect>)> = list
            .items
            .iter()
            .filter_map(|item| match item {
                PaintItem::Canvas { rect, clip, .. } => Some((*rect, *clip)),
                _ => None,
            })
            .collect();
        assert_eq!(canvases.len(), 3, "items: {:?}", list.items);
        // #clipper: canvas 100x50 at 0,0 clipped to the clipper's 100x80 box.
        assert_rect(canvases[0].0, rect(0.0, 0.0, 100.0, 50.0), "clipped canvas");
        assert_rect(
            canvases[0].1.unwrap_or_default(),
            rect(0.0, 0.0, 100.0, 50.0),
            "clipped clip",
        );
        // #scroller: the scroller's padding box clips its content.
        assert_rect(canvases[1].0, rect(0.0, 80.0, 100.0, 50.0), "scrolled canvas");
        assert_rect(
            canvases[1].1.unwrap_or_default(),
            rect(0.0, 80.0, 100.0, 50.0),
            "scrolled clip",
        );
        // #moved: the block sits at y 160 and its canvas is translated 10/20.
        assert_rect(canvases[2].0, rect(10.0, 180.0, 100.0, 50.0), "moved canvas");
        assert_rect(
            canvases[2].1.unwrap_or_default(),
            rect(10.0, 180.0, 100.0, 50.0),
            "moved clip",
        );
        let _ = (clipped_canvas, scrolled_canvas, moved_canvas);

        // Scrolling the container translates the canvas box and its clip.
        let Some(_) = crate::scroll::scroll_to(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            scroller,
            0.0,
            30.0,
        ) else {
            panic!("the scroller has no layout box");
        };
        let list = fixture.paint(document);
        let scrolled = list
            .items
            .iter()
            .filter_map(|item| match item {
                PaintItem::Canvas { rect, clip, .. } => Some((*rect, *clip)),
                _ => None,
            })
            .nth(1)
            .unwrap_or_else(|| panic!("expected the scrolled canvas, got {:?}", list.items));
        // The scroller clips to its padding box (0, 80, 100, 80) while the
        // canvas box moves up by the 30px scroll offset and is clipped to it.
        assert_rect(scrolled.0, rect(0.0, 50.0, 100.0, 50.0), "scrolled canvas rect");
        assert_rect(
            scrolled.1.unwrap_or_default(),
            rect(0.0, 80.0, 100.0, 20.0),
            "scrolled canvas clip",
        );
    }
}
