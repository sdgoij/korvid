//! Scroll offsets and scrollable overflow metrics.
//!
//! Scroll state lives in [`ScrollState`] beside the layout engine rather than
//! inside [`crate::layout::LayoutEngine`]: layout sizes never depend on scroll
//! offsets, but paint, hit testing, bounds readback and the JS bridge all read
//! the same offsets. The decisions are recorded in the ADR 030 amendment.
//!
//! **Model.**
//!
//! - Offsets are per `DomId` (`scroll_left`, `scroll_top` in px). They never
//!   change layout sizes.
//! - A node's scrollable content size is the union of the border boxes of its
//!   laid-out descendants, measured from the node's padding-box origin in the
//!   node's own (un-scrolled) coordinate space; `scroll_width`/`scroll_height`
//!   are that extent clamped from below by the padding-box (client) size.
//!   Nested scroll offsets do not contribute to an ancestor's extent.
//! - Offsets clamp per axis to `[0, max(0, scroll_size - client_size)]`.
//! - **Programmatic scrolling** (`scrollLeft`/`scrollTop` setters, `scrollTo`,
//!   `scrollBy`, `scrollIntoView`) works on axes whose `overflow` is `hidden`,
//!   `scroll` or `auto`: browsers let `overflow: hidden` scroll
//!   programmatically. `visible` never scrolls.
//! - **Wheel scrolling** targets axes whose `overflow` is `scroll` or `auto`;
//!   browsers do not user-scroll `overflow: hidden`. The default action scrolls
//!   the nearest wheel-scrollable ancestor-or-self of the hit node (there is
//!   no propagation to a farther ancestor when the nearest one is already
//!   clamped).
//! - Scrolling is clipped to the padding box of the scrolling element: paint,
//!   hit testing and `getBoundingClientRect` translate a node by
//!   `-scroll_left`/`-scroll_top` for each scrolling ancestor.

use std::collections::HashMap;

use crate::dom::{Dom, DomId, NodeKind};
use crate::layout::{LayoutEngine, Rect};
use crate::style::{ComputedStyle, Edges, LengthValue, Overflow, StyleEngine};
use crate::transform::{Affine2D, element_transform};

/// A stored scroll offset in px.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScrollOffset {
    pub left: f32,
    pub top: f32,
}

/// The scroll metrics of one node, in CSS px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollMetrics {
    pub scroll_width: f32,
    pub scroll_height: f32,
    pub client_width: f32,
    pub client_height: f32,
    pub scroll_left: f32,
    pub scroll_top: f32,
}

/// The outcome of a scroll operation: the resulting metrics and whether the
/// stored offset changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollResult {
    pub changed: bool,
    pub metrics: ScrollMetrics,
}

/// Per-node scroll offsets (px).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ScrollState {
    offsets: HashMap<DomId, ScrollOffset>,
}

impl ScrollState {
    pub fn new() -> Self {
        Self::default()
    }

    /// The stored offset of `node`; `(0, 0)` when it was never scrolled.
    pub fn offset(&self, node: DomId) -> ScrollOffset {
        self.offsets.get(&node).copied().unwrap_or_default()
    }

    fn set(&mut self, node: DomId, offset: ScrollOffset) -> bool {
        let current = self.offset(node);
        if (current.left - offset.left).abs() <= f32::EPSILON && (current.top - offset.top).abs() <= f32::EPSILON {
            return false;
        }
        if offset.left == 0.0 && offset.top == 0.0 {
            self.offsets.remove(&node);
        } else {
            self.offsets.insert(node, offset);
        }
        true
    }
}

/// Whether programmatic scrolling (`scrollTop`/`scrollLeft`/`scrollTo`/
/// `scrollBy`/`scrollIntoView`) can move an axis with this `overflow`.
pub fn scrolls_programmatically(overflow: Overflow) -> bool {
    matches!(overflow, Overflow::Hidden | Overflow::Scroll | Overflow::Auto)
}

/// Whether wheel input scrolls an axis with this `overflow`.
pub fn scrolls_by_wheel(overflow: Overflow) -> bool {
    matches!(overflow, Overflow::Scroll | Overflow::Auto)
}

/// The padding box of a border box: the border box minus the border widths.
pub fn padding_box(rect: Rect, border_width: &Edges<f32>) -> Rect {
    Rect {
        x: rect.x + border_width.left,
        y: rect.y + border_width.top,
        width: (rect.width - border_width.left - border_width.right).max(0.0),
        height: (rect.height - border_width.top - border_width.bottom).max(0.0),
    }
}

/// The content box of `border` given a computed style: the border box minus the
/// computed border widths and paddings, clamped at zero on each axis. The
/// result stays in the border box's coordinate space, so its `x`/`y` are the
/// border plus padding offsets from the border box origin.
///
/// Percentage padding resolves against the border box's width for every side
/// (CSS resolves percentages against the containing block's inline size; the
/// border box width is the closest value available from a computed style and
/// layout box alone — a phase-2 approximation recorded in `docs/dom-layer.md`).
pub fn content_box(border: Rect, style: &ComputedStyle) -> Rect {
    let resolve = |value: LengthValue| -> f32 {
        match value {
            LengthValue::Px(px) => px.max(0.0),
            LengthValue::Percent(percent) => (border.width.max(0.0) * percent / 100.0).max(0.0),
        }
    };
    let left = style.border_width.left.max(0.0) + resolve(style.padding.left);
    let right = style.border_width.right.max(0.0) + resolve(style.padding.right);
    let top = style.border_width.top.max(0.0) + resolve(style.padding.top);
    let bottom = style.border_width.bottom.max(0.0) + resolve(style.padding.bottom);
    Rect {
        x: border.x + left,
        y: border.y + top,
        width: (border.width - left - right).max(0.0),
        height: (border.height - top - bottom).max(0.0),
    }
}

/// The node's scrollable content size `(scroll_width, scroll_height)`.
///
/// The content extent is the union of the border boxes of every laid-out
/// descendant in the node's own coordinate space, measured from the node's
/// padding-box origin; the result is clamped from below by the padding-box
/// (client) size. Returns `(0, 0)` for a node without a layout box.
pub fn content_size(dom: &Dom, layout: &LayoutEngine, node: DomId, border_width: Edges<f32>) -> (f32, f32) {
    let Some(rect) = layout.bounds(dom, node) else {
        return (0.0, 0.0);
    };
    let padding = padding_box(rect, &border_width);
    let mut width = padding.width;
    let mut height = padding.height;
    for descendant in dom.descendants(node) {
        let Some(bounds) = layout.bounds(dom, descendant) else {
            continue;
        };
        width = width.max(bounds.right() - padding.x);
        height = height.max(bounds.bottom() - padding.y);
    }
    (width.max(0.0), height.max(0.0))
}

fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

/// Computes `node`'s scroll metrics from the flushed style and layout trees
/// (including the current clamped offsets). `None` when the node has no
/// computed style or no layout box (`display: none`, detached text, ...).
pub fn metrics(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    node: DomId,
) -> Option<ScrollMetrics> {
    let rect = layout.bounds(dom, node)?;
    let (overflow_x, overflow_y, border_width) = {
        let style = styles.computed(dom, node)?;
        (style.overflow_x, style.overflow_y, style.border_width)
    };
    let padding = padding_box(rect, &border_width);
    let (scroll_width, scroll_height) = content_size(dom, layout, node, border_width);
    let stored = scroll.offset(node);
    let max_left = (scroll_width - padding.width).max(0.0);
    let max_top = (scroll_height - padding.height).max(0.0);
    let scroll_left = if scrolls_programmatically(overflow_x) {
        stored.left.clamp(0.0, max_left)
    } else {
        0.0
    };
    let scroll_top = if scrolls_programmatically(overflow_y) {
        stored.top.clamp(0.0, max_top)
    } else {
        0.0
    };
    Some(ScrollMetrics {
        scroll_width,
        scroll_height,
        client_width: padding.width,
        client_height: padding.height,
        scroll_left,
        scroll_top,
    })
}

/// Sets `node`'s scroll offset to `(left, top)` clamped to its scrollable range
/// (axes whose `overflow` is `visible` stay at zero). Returns the resulting
/// metrics and whether the stored offset changed; `None` for a node without a
/// layout box. Non-finite inputs are treated as `0`.
pub fn scroll_to(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &mut ScrollState,
    node: DomId,
    left: f32,
    top: f32,
) -> Option<ScrollResult> {
    let current = metrics(dom, styles, layout, scroll, node)?;
    let (overflow_x, overflow_y) = {
        let style = styles.computed(dom, node)?;
        (style.overflow_x, style.overflow_y)
    };
    let max_left = (current.scroll_width - current.client_width).max(0.0);
    let max_top = (current.scroll_height - current.client_height).max(0.0);
    let target_left = if scrolls_programmatically(overflow_x) {
        finite(left).clamp(0.0, max_left)
    } else {
        0.0
    };
    let target_top = if scrolls_programmatically(overflow_y) {
        finite(top).clamp(0.0, max_top)
    } else {
        0.0
    };
    let changed = scroll.set(
        node,
        ScrollOffset {
            left: target_left,
            top: target_top,
        },
    );
    Some(ScrollResult {
        changed,
        metrics: ScrollMetrics {
            scroll_left: target_left,
            scroll_top: target_top,
            ..current
        },
    })
}

/// Finds the nearest ancestor-or-self of `node` with a wheel-scrollable axis
/// (`overflow: scroll` or `auto`) and scrolls it by `(delta_x, delta_y)`,
/// clamped. Only wheel-scrollable axes move (`overflow: hidden` is not
/// user-scrolled). Returns the target node and the result.
pub fn wheel_scroll(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &mut ScrollState,
    node: DomId,
    delta_x: f32,
    delta_y: f32,
) -> Option<(DomId, ScrollResult)> {
    let mut current = Some(node);
    while let Some(candidate) = current {
        let (overflow_x, overflow_y) = match styles.computed(dom, candidate) {
            Some(style) => (style.overflow_x, style.overflow_y),
            None => break,
        };
        let wheel_x = scrolls_by_wheel(overflow_x);
        let wheel_y = scrolls_by_wheel(overflow_y);
        if wheel_x || wheel_y {
            let current_metrics = metrics(dom, styles, layout, scroll, candidate)?;
            let target_left = if wheel_x {
                current_metrics.scroll_left + finite(delta_x)
            } else {
                current_metrics.scroll_left
            };
            let target_top = if wheel_y {
                current_metrics.scroll_top + finite(delta_y)
            } else {
                current_metrics.scroll_top
            };
            let result = scroll_to(dom, styles, layout, scroll, candidate, target_left, target_top)?;
            return Some((candidate, result));
        }
        current = dom.parent(candidate);
    }
    None
}

/// The effective scroll offset of `node` for painting, hit testing and bounds
/// readback: the stored offset clamped to the node's current scroll range, with
/// axes whose `overflow` is `visible` forced to zero. `overflow_x`,
/// `overflow_y` and `border_width` are the node's computed values, so callers
/// that already hold the computed style avoid another lookup.
pub fn effective_offset(
    dom: &Dom,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    node: DomId,
    overflow_x: Overflow,
    overflow_y: Overflow,
    border_width: Edges<f32>,
) -> ScrollOffset {
    let stored = scroll.offset(node);
    let left_ok = scrolls_programmatically(overflow_x);
    let top_ok = scrolls_programmatically(overflow_y);
    if (stored.left == 0.0 || !left_ok) && (stored.top == 0.0 || !top_ok) {
        return ScrollOffset::default();
    }
    let Some(rect) = layout.bounds(dom, node) else {
        return ScrollOffset::default();
    };
    let padding = padding_box(rect, &border_width);
    let (scroll_width, scroll_height) = content_size(dom, layout, node, border_width);
    let max_left = (scroll_width - padding.width).max(0.0);
    let max_top = (scroll_height - padding.height).max(0.0);
    ScrollOffset {
        left: if left_ok { stored.left.clamp(0.0, max_left) } else { 0.0 },
        top: if top_ok { stored.top.clamp(0.0, max_top) } else { 0.0 },
    }
}

/// The cumulative translation `(dx, dy)` that the scroll offsets of `node`'s
/// ancestors apply to its laid-out box (negative offsets move it up/left).
/// `node`'s own scroll offset is not included.
pub fn ancestor_scroll_translation(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    node: DomId,
) -> (f32, f32) {
    let mut dx = 0.0;
    let mut dy = 0.0;
    let mut current = dom.parent(node);
    while let Some(ancestor) = current {
        let Some((overflow_x, overflow_y, border_width)) = ({
            styles
                .computed(dom, ancestor)
                .map(|style| (style.overflow_x, style.overflow_y, style.border_width))
        }) else {
            break;
        };
        let offset = effective_offset(dom, layout, scroll, ancestor, overflow_x, overflow_y, border_width);
        dx -= offset.left;
        dy -= offset.top;
        current = dom.parent(ancestor);
    }
    (dx, dy)
}

/// The border box of `node` in viewport coordinates with its ancestors' scroll
/// offsets and transforms (and its own transform) applied — the box
/// `getBoundingClientRect` returns and paint draws. Transform origins and
/// percentage translations resolve against the element's own laid-out border
/// box, so the walk composes the ancestor chain top-down.
pub fn translated_bounds(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &ScrollState,
    node: DomId,
) -> Option<Rect> {
    let mut chain = Vec::new();
    let mut current = Some(node);
    while let Some(id) = current {
        chain.push(id);
        current = dom.parent(id);
    }
    chain.reverse();
    let last = *chain.last()?;
    let mut transform = Affine2D::identity();
    let mut scroll_x = 0.0f32;
    let mut scroll_y = 0.0f32;
    for &id in &chain {
        let layout_rect = layout.bounds(dom, id)?;
        let effective = Rect {
            x: layout_rect.x + scroll_x,
            y: layout_rect.y + scroll_y,
            ..layout_rect
        };
        let is_element = matches!(dom.kind(id), Some(NodeKind::Element { .. }));
        let (own, overflow_x, overflow_y, border_width) = {
            let style = styles.computed(dom, id)?;
            let own = if is_element {
                element_transform(style, effective)
            } else {
                Affine2D::identity()
            };
            (own, style.overflow_x, style.overflow_y, style.border_width)
        };
        let node_transform = Affine2D::compose(transform, own);
        if id == last {
            return Some(node_transform.transform_rect(effective));
        }
        if is_element && (scrolls_programmatically(overflow_x) || scrolls_programmatically(overflow_y)) {
            let offset = effective_offset(dom, layout, scroll, id, overflow_x, overflow_y, border_width);
            scroll_x -= offset.left;
            scroll_y -= offset.top;
        }
        transform = node_transform;
    }
    None
}

/// Minimal `Element.scrollIntoView()`: walks `node`'s ancestors from nearest to
/// farthest and, when `node`'s border box is not fully inside an ancestor's
/// padding box, scrolls that ancestor so `node`'s top/left edge sits at the
/// padding-box origin (clamped). Only ancestors that scroll programmatically
/// are adjusted. Returns the ancestor ids whose offset changed, nearest first.
pub fn scroll_into_view(
    dom: &Dom,
    styles: &mut StyleEngine,
    layout: &LayoutEngine,
    scroll: &mut ScrollState,
    node: DomId,
) -> Vec<DomId> {
    let mut changed = Vec::new();
    let mut ancestors = Vec::new();
    let mut current = dom.parent(node);
    while let Some(ancestor) = current {
        ancestors.push(ancestor);
        current = dom.parent(ancestor);
    }
    for ancestor in ancestors {
        let Some((overflow_x, overflow_y, border_width)) = ({
            styles
                .computed(dom, ancestor)
                .map(|style| (style.overflow_x, style.overflow_y, style.border_width))
        }) else {
            continue;
        };
        let scroll_x = scrolls_programmatically(overflow_x);
        let scroll_y = scrolls_programmatically(overflow_y);
        if !scroll_x && !scroll_y {
            continue;
        }
        let Some(node_rect) = translated_bounds(dom, styles, layout, scroll, node) else {
            break;
        };
        let Some(ancestor_rect) = translated_bounds(dom, styles, layout, scroll, ancestor) else {
            continue;
        };
        let padding = padding_box(ancestor_rect, &border_width);
        let Some(current_metrics) = metrics(dom, styles, layout, scroll, ancestor) else {
            continue;
        };
        let mut target_left = current_metrics.scroll_left;
        let mut target_top = current_metrics.scroll_top;
        if scroll_x && (node_rect.x < padding.x || node_rect.right() > padding.right()) {
            target_left += node_rect.x - padding.x;
        }
        if scroll_y && (node_rect.y < padding.y || node_rect.bottom() > padding.bottom()) {
            target_top += node_rect.y - padding.y;
        }
        if (target_left - current_metrics.scroll_left).abs() <= f32::EPSILON
            && (target_top - current_metrics.scroll_top).abs() <= f32::EPSILON
        {
            continue;
        }
        if let Some(result) = scroll_to(dom, styles, layout, scroll, ancestor, target_left, target_top)
            && result.changed
        {
            changed.push(ancestor);
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::parse_stylesheet;
    use crate::dom::Dom;
    use crate::layout::FixedWidthMeasure;

    const BASE_CSS: &str = "
        html, body { margin: 0; }
        #auto { width: 100px; height: 100px; overflow: auto; }
        #hidden { width: 100px; height: 100px; overflow: hidden; }
        #visible { width: 100px; height: 100px; }
        #tall { width: 50px; height: 200px; }
    ";

    struct Fixture {
        dom: Dom,
        styles: StyleEngine,
        layout: LayoutEngine,
        scroll: ScrollState,
        measure: FixedWidthMeasure,
    }

    impl Fixture {
        fn new(css: &str) -> Self {
            let mut styles = StyleEngine::new();
            styles.set_stylesheet(parse_stylesheet(css));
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

        fn flush(&mut self) {
            let _ = self.layout.flush(&self.dom, &mut self.styles, &mut self.measure);
        }

        fn metrics(&mut self, node: DomId) -> ScrollMetrics {
            self.flush();
            match metrics(&self.dom, &mut self.styles, &self.layout, &self.scroll, node) {
                Some(metrics) => metrics,
                None => panic!("node has no layout box"),
            }
        }

        fn scroll_to(&mut self, node: DomId, left: f32, top: f32) -> ScrollResult {
            self.flush();
            match scroll_to(
                &self.dom,
                &mut self.styles,
                &self.layout,
                &mut self.scroll,
                node,
                left,
                top,
            ) {
                Some(result) => result,
                None => panic!("node has no layout box"),
            }
        }
    }

    fn container_tree() -> (Fixture, DomId, DomId, DomId) {
        let mut fixture = Fixture::new(BASE_CSS);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let auto = fixture.element(body, "div", Some("auto"));
        fixture.element(auto, "div", Some("tall"));
        (fixture, html, body, auto)
    }

    #[test]
    fn content_extent_is_descendant_union_and_offsets_clamp() {
        let (mut fixture, _html, _body, auto) = container_tree();
        let metrics = fixture.metrics(auto);
        assert_eq!(metrics.client_width, 100.0);
        assert_eq!(metrics.client_height, 100.0);
        assert_eq!(metrics.scroll_width, 100.0, "no horizontal overflow");
        assert_eq!(metrics.scroll_height, 200.0, "the 200px child extends the content");
        assert_eq!((metrics.scroll_left, metrics.scroll_top), (0.0, 0.0));
        let result = fixture.scroll_to(auto, 50.0, 1000.0);
        assert!(result.changed);
        assert_eq!(
            result.metrics.scroll_left, 0.0,
            "left clamps to 0 with no horizontal overflow"
        );
        assert_eq!(
            result.metrics.scroll_top, 100.0,
            "top clamps to scroll_height - client_height"
        );
        assert!(
            !fixture.scroll_to(auto, 0.0, 100.0).changed,
            "clamped no-op reports no change"
        );
    }

    #[test]
    fn wheel_scrolls_only_auto_and_scroll_containers() {
        let mut fixture = Fixture::new(BASE_CSS);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let auto = fixture.element(body, "div", Some("auto"));
        let auto_tall = fixture.element(auto, "div", Some("tall"));
        let hidden = fixture.element(body, "div", Some("hidden"));
        let hidden_tall = fixture.element(hidden, "div", Some("tall"));
        let visible = fixture.element(body, "div", Some("visible"));
        let visible_tall = fixture.element(visible, "div", Some("tall"));
        fixture.flush();

        // Wheel over the auto container scrolls it; the hit node's nearest
        // wheel-scrollable ancestor-or-self is the container itself.
        let wheeled = wheel_scroll(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            auto_tall,
            0.0,
            30.0,
        );
        match wheeled {
            Some((node, result)) => {
                assert_eq!(node, auto);
                assert!(result.changed);
                assert_eq!(result.metrics.scroll_top, 30.0);
            }
            None => panic!("the auto container is wheel-scrollable"),
        }
        // overflow: hidden can be scrolled programmatically but not by wheel.
        let hidden_wheel = wheel_scroll(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            hidden_tall,
            0.0,
            30.0,
        );
        assert!(hidden_wheel.is_none(), "overflow: hidden is not user-scrollable");
        let hidden_programmatic = fixture.scroll_to(hidden, 0.0, 30.0);
        assert!(hidden_programmatic.changed, "overflow: hidden scrolls programmatically");
        assert_eq!(hidden_programmatic.metrics.scroll_top, 30.0);
        // overflow: visible never scrolls.
        let visible_wheel = wheel_scroll(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            visible_tall,
            0.0,
            30.0,
        );
        assert!(visible_wheel.is_none(), "overflow: visible does not scroll by wheel");
        assert!(
            !fixture.scroll_to(visible, 0.0, 30.0).changed,
            "overflow: visible does not scroll"
        );
    }

    #[test]
    fn wheel_scroll_walks_to_the_nearest_wheel_scrollable_ancestor() {
        let mut fixture = Fixture::new(BASE_CSS);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let auto = fixture.element(body, "div", Some("auto"));
        let inner = fixture.element(auto, "div", None);
        let leaf = fixture.element(inner, "div", Some("tall"));
        fixture.flush();
        let wheeled = wheel_scroll(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            leaf,
            0.0,
            40.0,
        );
        match wheeled {
            Some((node, result)) => {
                assert_eq!(node, auto, "the wheel targets the nearest scroll container");
                assert_eq!(result.metrics.scroll_top, 40.0);
            }
            None => panic!("a wheel-scrollable ancestor exists"),
        }
    }

    #[test]
    fn content_box_subtracts_borders_and_padding_including_percentages() {
        use crate::style::{ComputedStyle, Edges, LengthValue};
        let mut style = ComputedStyle::initial();
        style.border_width = Edges {
            top: 2.0,
            right: 4.0,
            bottom: 6.0,
            left: 8.0,
        };
        style.padding = Edges {
            top: LengthValue::Px(10.0),
            right: LengthValue::Percent(10.0),
            bottom: LengthValue::Px(1.0),
            left: LengthValue::Px(3.0),
        };
        let border = Rect {
            x: 100.0,
            y: 50.0,
            width: 200.0,
            height: 100.0,
        };
        let content = content_box(border, &style);
        // Percentage padding resolves against the border box width (10% of 200).
        assert_eq!(content.x, 100.0 + 8.0 + 3.0);
        assert_eq!(content.y, 50.0 + 2.0 + 10.0);
        assert_eq!(content.width, 200.0 - 11.0 - 24.0);
        assert_eq!(content.height, 100.0 - 12.0 - 7.0);
        let tiny = Rect {
            x: 0.0,
            y: 0.0,
            width: 4.0,
            height: 4.0,
        };
        let clamped = content_box(tiny, &style);
        assert_eq!(
            (clamped.width, clamped.height),
            (0.0, 0.0),
            "content edges clamp at zero"
        );
    }

    #[test]
    fn scroll_into_view_aligns_an_outside_element_to_the_padding_origin() {
        let css = "
            html, body { margin: 0; }
            #scroller { width: 100px; height: 100px; overflow: auto; }
            #first { width: 50px; height: 100px; }
            #second { width: 50px; height: 100px; }
        ";
        let mut fixture = Fixture::new(css);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let scroller = fixture.element(body, "div", Some("scroller"));
        let first = fixture.element(scroller, "div", Some("first"));
        let second = fixture.element(scroller, "div", Some("second"));
        fixture.flush();
        // #first is already visible: no scroll.
        let changed = scroll_into_view(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            first,
        );
        assert!(changed.is_empty(), "an already visible element does not scroll");
        // #second starts at y=100, outside the 100px scroller: its top aligns
        // to the scroller's padding-box origin.
        let changed = scroll_into_view(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &mut fixture.scroll,
            second,
        );
        assert_eq!(changed, vec![scroller]);
        assert_eq!(fixture.scroll.offset(scroller).top, 100.0);
        // Its scrolled border box matches the painted position.
        let bounds = translated_bounds(
            &fixture.dom,
            &mut fixture.styles,
            &fixture.layout,
            &fixture.scroll,
            second,
        )
        .unwrap_or_else(|| panic!("the element has bounds"));
        assert_eq!(bounds.y, 0.0, "the scrolled rect reflects the ancestor offset");
        let layout_bounds = fixture
            .layout
            .bounds(&fixture.dom, second)
            .unwrap_or_else(|| panic!("the layout box exists"));
        assert_eq!(layout_bounds.y, 100.0, "layout bounds stay un-scrolled");
    }
}
