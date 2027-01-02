//! Paint display list built from a flushed layout.
//!
//! Items are emitted in document (pre-)order: a node's background fill and
//! border come before its descendants, and text nodes emit their text when
//! visited. There is no stacking-context/z-index ordering in this slice;
//! `z_index` and `opacity` are parsed into [`crate::style::ComputedStyle`] but
//! the display list does not group them yet (the renderer will add stacking
//! contexts and opacity groups in a later phase).
//!
//! `clip` on every item is the intersection of the padding boxes (border box
//! minus border widths) of all ancestors whose `overflow` is `hidden`, `scroll`
//! or `auto`. A node's own overflow clips its descendants, not itself. When
//! only one axis has a non-visible overflow, the padding box clips both axes;
//! a single `Option<Rect>` cannot express per-axis clipping.
//!
//! **Scroll offsets.** A scrolled node translates its descendants by
//! `-scroll_left`/`-scroll_top` (the node's own background and border do not
//! move) and clips them to its padding box. The translation comes from
//! [`crate::scroll::ScrollState`], matches [`hit_test`] and backs
//! `getBoundingClientRect`.
//!
//! `visibility: hidden` suppresses the node's own items but its children are
//! still visited because they can override `visibility: visible`. A
//! `display: none` subtree has no layout and contributes nothing.

use crate::dom::{Dom, DomId, NodeKind};
use crate::layout::{LayoutEngine, Rect, TextStyle};
use crate::scroll::{ScrollState, effective_offset, padding_box, scrolls_programmatically};
use crate::style::{BorderStyle, ComputedStyle, Display, Edges, Overflow, Rgba, StyleEngine, Visibility};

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
    Text {
        rect: Rect,
        text: String,
        style: TextStyle,
        color: Rgba,
        clip: Option<Rect>,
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
/// containers' descendants.
pub fn build(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    root: DomId,
) -> PaintList {
    let mut list = PaintList::default();
    walk(dom, styles, layout, scroll, root, 0.0, 0.0, None, &mut list.items);
    list
}

/// Returns the topmost element whose border box contains `(x, y)` in viewport
/// coordinates, using the same paint order, scroll translation and clip rules as
/// [`build`].
///
/// Later siblings paint over earlier siblings and descendants paint over their
/// ancestors, so children are searched in reverse document order before the
/// node itself. `display: none` subtrees are skipped; a `visibility: hidden`
/// node is not hit by the point itself, though a visible descendant still is
/// (the property inherits, so a descendant opts back in with
/// `visibility: visible`). An `overflow: hidden|scroll|auto` ancestor clips
/// its descendants to its padding box and translates them by its scroll
/// offset. Text and comment nodes are not hit targets: a point over text hits
/// its nearest enclosing element because the parent's box is tested after its
/// children. The root document node is not an element and is never returned.
pub fn hit_test(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    root: DomId,
    x: f32,
    y: f32,
) -> Option<DomId> {
    hit_test_node(dom, styles, layout, scroll, root, 0.0, 0.0, None, x, y)
}

#[allow(clippy::too_many_arguments)]
fn hit_test_node(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    node: DomId,
    tx: f32,
    ty: f32,
    clip: Option<Rect>,
    x: f32,
    y: f32,
) -> Option<DomId> {
    let node_ref = dom.node(node)?;
    let is_element = matches!(node_ref.kind(), NodeKind::Element { .. });
    if !is_element && !matches!(node_ref.kind(), NodeKind::Document) {
        return None;
    }
    let (display, visibility, overflow_x, overflow_y, border_width) = {
        let style = styles.computed(dom, node)?;
        (
            style.display,
            style.visibility,
            style.overflow_x,
            style.overflow_y,
            style.border_width,
        )
    };
    if display == Display::None {
        return None;
    }
    let layout_rect = layout.bounds(dom, node)?;
    let rect = Rect {
        x: layout_rect.x + tx,
        y: layout_rect.y + ty,
        ..layout_rect
    };
    let mut child_clip = clip;
    let mut child_tx = tx;
    let mut child_ty = ty;
    if is_element && (clips(overflow_x) || clips(overflow_y)) {
        child_clip = intersect(clip, padding_box(rect, &border_width));
        let offset = effective_offset(dom, layout, scroll, node, overflow_x, overflow_y, border_width);
        child_tx -= offset.left;
        child_ty -= offset.top;
    }
    for &child in node_ref.children().iter().rev() {
        if let Some(hit) = hit_test_node(dom, styles, layout, scroll, child, child_tx, child_ty, child_clip, x, y) {
            return Some(hit);
        }
    }
    if is_element && visibility == Visibility::Visible && in_clip(clip, x, y) && rect.contains(x, y) {
        return Some(node);
    }
    None
}

fn in_clip(clip: Option<Rect>, x: f32, y: f32) -> bool {
    match clip {
        Some(clip) => clip.contains(x, y),
        None => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn walk(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    node: DomId,
    tx: f32,
    ty: f32,
    clip: Option<Rect>,
    items: &mut Vec<PaintItem>,
) {
    let Some(node_ref) = dom.node(node) else {
        return;
    };
    let text = match node_ref.kind() {
        NodeKind::Comment { .. } => return,
        NodeKind::Text { data } => Some(data.clone()),
        NodeKind::Element { .. } | NodeKind::Document => None,
    };
    let Some(style) = styles.computed(dom, node) else {
        return;
    };
    if style.display == Display::None {
        return;
    }
    let Some(layout_rect) = layout.bounds(dom, node) else {
        return;
    };
    let rect = Rect {
        x: layout_rect.x + tx,
        y: layout_rect.y + ty,
        ..layout_rect
    };
    let visible = style.visibility == Visibility::Visible;
    if let Some(text) = text {
        if visible && !text.is_empty() {
            items.push(PaintItem::Text {
                rect,
                text,
                style: TextStyle::from_computed(style),
                color: style.color,
                clip,
            });
        }
        return;
    }
    let is_element = matches!(node_ref.kind(), NodeKind::Element { .. });
    // Scroll offsets can only be non-zero on an element whose overflow clips.
    let mut child_clip = clip;
    let mut child_tx = tx;
    let mut child_ty = ty;
    if is_element {
        if visible {
            if style.background_color.a > 0.0 {
                items.push(PaintItem::Fill {
                    rect,
                    color: style.background_color,
                    radius: style.border_radius,
                    clip,
                });
            }
            emit_borders(style, rect, clip, items);
        }
        let (overflow_x, overflow_y, border_width) = (style.overflow_x, style.overflow_y, style.border_width);
        if scrolls_programmatically(overflow_x) || scrolls_programmatically(overflow_y) {
            child_clip = intersect(clip, padding_box(rect, &border_width));
            let offset = effective_offset(dom, layout, scroll, node, overflow_x, overflow_y, border_width);
            child_tx -= offset.left;
            child_ty -= offset.top;
        }
    }
    for &child in node_ref.children() {
        walk(
            dom, styles, layout, scroll, child, child_tx, child_ty, child_clip, items,
        );
    }
}

fn emit_borders(style: &ComputedStyle, rect: Rect, clip: Option<Rect>, items: &mut Vec<PaintItem>) {
    let widths = Edges {
        top: painted_width(style.border_style.top, style.border_width.top),
        right: painted_width(style.border_style.right, style.border_width.right),
        bottom: painted_width(style.border_style.bottom, style.border_width.bottom),
        left: painted_width(style.border_style.left, style.border_width.left),
    };
    if widths.top <= 0.0 && widths.right <= 0.0 && widths.bottom <= 0.0 && widths.left <= 0.0 {
        return;
    }
    let colors = style.border_color;
    if colors.top == colors.right && colors.right == colors.bottom && colors.bottom == colors.left {
        items.push(PaintItem::Border {
            rect,
            color: colors.top,
            widths,
            radius: style.border_radius,
            clip,
        });
        return;
    }
    // Differing per-side colours: the item carries one colour, so emit one
    // item per painted side with widths isolated to that side.
    if widths.top > 0.0 {
        items.push(PaintItem::Border {
            rect,
            color: colors.top,
            widths: Edges::new(widths.top, 0.0, 0.0, 0.0),
            radius: style.border_radius,
            clip,
        });
    }
    if widths.right > 0.0 {
        items.push(PaintItem::Border {
            rect,
            color: colors.right,
            widths: Edges::new(0.0, widths.right, 0.0, 0.0),
            radius: style.border_radius,
            clip,
        });
    }
    if widths.bottom > 0.0 {
        items.push(PaintItem::Border {
            rect,
            color: colors.bottom,
            widths: Edges::new(0.0, 0.0, widths.bottom, 0.0),
            radius: style.border_radius,
            clip,
        });
    }
    if widths.left > 0.0 {
        items.push(PaintItem::Border {
            rect,
            color: colors.left,
            widths: Edges::new(0.0, 0.0, 0.0, widths.left),
            radius: style.border_radius,
            clip,
        });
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
            build(&self.dom, &mut self.styles, &self.layout, &self.scroll, root)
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
                clip,
            } => {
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

    #[test]
    fn paint_uses_document_order_and_ignores_z_index() {
        let css = "
            #first { width: 10px; height: 10px; background-color: red; position: relative; z-index: 10; }
            #second { width: 10px; height: 10px; background-color: blue; z-index: -5; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", None);
        let first = fixture.element(wrapper, "div", Some("first"));
        let second = fixture.element(wrapper, "div", Some("second"));
        if let Err(error) = fixture.dom.set_attribute(second, "style", "position: static;") {
            panic!("set style failed: {error}");
        }
        fixture.styles.mark_dirty(second);
        let list = fixture.paint(document);
        assert_eq!(list.items.len(), 2, "items: {:?}", list.items);
        match (&list.items[0], &list.items[1]) {
            (
                PaintItem::Fill { color: first_color, .. },
                PaintItem::Fill {
                    color: second_color, ..
                },
            ) => {
                assert_eq!(*first_color, Rgba::from_rgba8([255, 0, 0, 255]));
                assert_eq!(*second_color, Rgba::from_rgba8([0, 0, 255, 255]));
            }
            other => panic!("expected two fills in document order, got {other:?}"),
        }
        // Sanity check that the style layer parsed the z-index values.
        let first_style = fixture
            .styles
            .computed(&fixture.dom, first)
            .cloned()
            .unwrap_or_default();
        let second_style = fixture
            .styles
            .computed(&fixture.dom, second)
            .cloned()
            .unwrap_or_default();
        assert_eq!(first_style.z_index, Some(10));
        assert_eq!(second_style.z_index, Some(-5));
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
}
