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
//! `visibility: hidden` suppresses the node's own items but its children are
//! still visited because they can override `visibility: visible`. A
//! `display: none` subtree has no layout and contributes nothing.

use crate::dom::{Dom, DomId, NodeKind};
use crate::layout::{LayoutEngine, Rect, TextStyle};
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
/// connected node).
pub fn build(dom: &Dom, styles: &mut StyleEngine, layout: &LayoutEngine, root: DomId) -> PaintList {
    let mut list = PaintList::default();
    walk(dom, styles, layout, root, None, &mut list.items);
    list
}

fn walk(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    node: DomId,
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
    let Some(rect) = layout.bounds(dom, node) else {
        return;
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
    let mut child_clip = clip;
    if matches!(node_ref.kind(), NodeKind::Element { .. }) {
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
        if clips(style.overflow_x) || clips(style.overflow_y) {
            child_clip = intersect(clip, padding_box(rect, &style.border_width));
        }
    }
    for &child in node_ref.children() {
        walk(dom, styles, layout, child, child_clip, items);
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

fn padding_box(rect: Rect, border_width: &Edges<f32>) -> Rect {
    Rect {
        x: rect.x + border_width.left,
        y: rect.y + border_width.top,
        width: (rect.width - border_width.left - border_width.right).max(0.0),
        height: (rect.height - border_width.top - border_width.bottom).max(0.0),
    }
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
            build(&self.dom, &mut self.styles, &self.layout, root)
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
}
