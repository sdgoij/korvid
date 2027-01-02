//! Taffy-backed layout of the DOM subtree.
//!
//! Mapping choices (Taffy 0.16 has no inline formatting context):
//! - `display: block`, `inline` and `inline-block` all map to Taffy's
//!   `Display::Block`. An inline element therefore lays out as a block-level
//!   box; inline formatting is a later phase.
//! - `display: none` subtrees are absent from the Taffy tree and have no
//!   bounds; comments are absent too.
//! - `overflow: hidden` maps to `Overflow::Hidden`, `scroll` to
//!   `Overflow::Scroll` (with `scrollbar_width` 0, so it is layout-identical to
//!   `Hidden` until scrolling exists), and `auto` to `Overflow::Hidden`.
//! - The document node is the Taffy root, sized to the viewport with
//!   `box-sizing: border-box`; its element child is laid out inside it.
//! - `box-sizing` is always set from the CSS computed value (CSS initial is
//!   `content-box`, which differs from Taffy's `BorderBox` default).
//! - Taffy's layout rounding is disabled so bounds are exact floats.
//! - `text-align` is parsed and inherited into `ComputedStyle` but is not
//!   applied to the laid-out text rects in this slice.
//! - `<canvas>` is a replaced leaf: its measure leaf reports the intrinsic
//!   bitmap size (the `width`/`height` attributes, default 300×150) as its
//!   content size, so a flex or block container sizes it like an image. CSS
//!   `width`/`height` win per axis (a CSS width with an `auto` height keeps the
//!   attribute height; there is no aspect-ratio scaling). Canvas children are
//!   fallback content: they are not mapped, laid out or painted.
//!
//! `TaffyTree::layout(...).location` is relative to the parent's border box
//! for in-flow nodes and to the containing block's border box for
//! `position: absolute` nodes (confirmed in Taffy 0.16's `compute/oof.rs` and
//! `round_layout`); [`LayoutEngine::bounds`] follows Taffy's own
//! `hoisted_children` records to find an absolutely positioned box's
//! containing block before walking up to the viewport.

use std::collections::{HashMap, HashSet};

use crate::dom::{Dom, DomId, NodeKind};
use crate::style::{
    AlignItems as CssAlignItems, AlignSelf as CssAlignSelf, BoxSizing, ComputedStyle, Display, FlexDirection, FlexWrap,
    JustifyContent as CssJustifyContent, LengthValue, LineHeight, Overflow as CssOverflow, Position, SizeValue,
    StyleEngine, WhiteSpace,
};

/// The text properties a [`TextMeasure`] needs, with `line_height` resolved to
/// px (unitless CSS line-heights are multiplied by `font_size`).
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    pub font_size: f32,
    pub font_weight: u16,
    pub font_family: Option<String>,
    /// Absolute line height in px, or `None` for the measure's own default.
    pub line_height: Option<f32>,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font_size: crate::style::ROOT_FONT_SIZE_PX,
            font_weight: 400,
            font_family: None,
            line_height: None,
        }
    }
}

impl TextStyle {
    pub fn from_computed(style: &ComputedStyle) -> Self {
        Self {
            font_size: style.font_size,
            font_weight: style.font_weight,
            font_family: style.font_family.clone(),
            line_height: match style.line_height {
                LineHeight::Normal => None,
                LineHeight::Number(factor) => Some(factor * style.font_size),
                LineHeight::Px(px) => Some(px),
            },
        }
    }
}

/// Measures text without owning a font backend. Returns `(width, height)` in
/// px. When `available_width` is `Some(width)`, wrapping is allowed and the
/// returned height is the height of the wrapped lines; `None` means no width
/// constraint (a single line).
pub trait TextMeasure {
    fn measure(&mut self, text: &str, style: &TextStyle, available_width: Option<f32>) -> (f32, f32);

    /// Measures `text` without collapsing whitespace or turning line breaks
    /// into spaces: every whitespace character advances, `\n` starts a hard
    /// line break, and lines wrap at `available_width` when it is given. Used
    /// by `white-space: pre`/`pre-wrap` text leaves and by the text-editing
    /// model's layout. The default falls back to [`TextMeasure::measure`].
    fn measure_preformatted(&mut self, text: &str, style: &TextStyle, available_width: Option<f32>) -> (f32, f32) {
        self.measure(text, style, available_width)
    }
}

/// A deterministic monospace measure for tests and headless runs.
///
/// Every character is `font_size * char_width_em` wide; each line is
/// `line_height` (or `font_size * line_height_factor`) tall. Whitespace runs
/// collapse to single spaces. Wrapping breaks at spaces and hard-breaks a word
/// that is wider than the line one character at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedWidthMeasure {
    pub char_width_em: f32,
    pub line_height_factor: f32,
}

impl Default for FixedWidthMeasure {
    fn default() -> Self {
        Self {
            char_width_em: 0.5,
            line_height_factor: 1.2,
        }
    }
}

impl FixedWidthMeasure {
    pub fn new(char_width_em: f32, line_height_factor: f32) -> Self {
        Self {
            char_width_em,
            line_height_factor,
        }
    }
}

impl TextMeasure for FixedWidthMeasure {
    fn measure(&mut self, text: &str, style: &TextStyle, available_width: Option<f32>) -> (f32, f32) {
        let char_width = style.font_size * self.char_width_em;
        let line_height = style.line_height.unwrap_or(style.font_size * self.line_height_factor);
        if char_width <= 0.0 || !char_width.is_finite() {
            return (0.0, 0.0);
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            return (0.0, 0.0);
        }
        let Some(max_width) = available_width else {
            let characters: usize =
                words.iter().map(|word| word.chars().count()).sum::<usize>() + words.len().saturating_sub(1);
            return (characters as f32 * char_width, line_height);
        };
        let max_width = if max_width.is_finite() && max_width > 0.0 {
            max_width
        } else {
            0.0
        };
        let mut lines = 0usize;
        let mut current = 0.0f32;
        let mut widest = 0.0f32;
        for word in &words {
            let character_count = word.chars().count();
            let word_width = character_count as f32 * char_width;
            if current > 0.0 && current + char_width + word_width <= max_width {
                current += char_width + word_width;
                widest = widest.max(current);
                continue;
            }
            if current > 0.0 {
                lines += 1;
                current = 0.0;
            }
            if word_width <= max_width {
                current = word_width;
                widest = widest.max(current);
                continue;
            }
            // Hard-break a word that is wider than a line, one character at a time.
            for _ in 0..character_count {
                if current > 0.0 && current + char_width > max_width {
                    lines += 1;
                    current = 0.0;
                }
                current += char_width;
                widest = widest.max(current);
            }
        }
        if current > 0.0 {
            lines += 1;
        }
        (widest, lines as f32 * line_height)
    }

    fn measure_preformatted(&mut self, text: &str, style: &TextStyle, available_width: Option<f32>) -> (f32, f32) {
        let char_width = style.font_size * self.char_width_em;
        let line_height = style.line_height.unwrap_or(style.font_size * self.line_height_factor);
        if char_width <= 0.0 || !char_width.is_finite() {
            return (0.0, 0.0);
        }
        let max_chars = match available_width {
            Some(width) if width.is_finite() && width > 0.0 => Some(((width / char_width).floor() as usize).max(1)),
            Some(_) => Some(1),
            None => None,
        };
        let mut lines = 0usize;
        let mut widest = 0usize;
        for paragraph in text.split('\n') {
            let chars: Vec<char> = paragraph.chars().collect();
            let Some(max) = max_chars else {
                lines += 1;
                widest = widest.max(chars.len());
                continue;
            };
            // Same greedy rule as the text-editing layout: break after the
            // last space before an overflow, else before the overflowing char.
            let mut start = 0usize;
            let mut index = 1usize;
            let mut last_break: Option<usize> = None;
            while index <= chars.len() {
                if chars[index - 1] == ' ' {
                    last_break = Some(index);
                }
                let width = index - start;
                if width > max && index > start + 1 {
                    let break_at = last_break.filter(|&position| position > start && position < index);
                    let end = break_at.unwrap_or(index - 1).max(start + 1);
                    lines += 1;
                    widest = widest.max(end - start);
                    start = end;
                    last_break = None;
                    index = start + 1;
                    continue;
                }
                index += 1;
            }
            lines += 1;
            widest = widest.max(chars.len() - start);
        }
        (widest as f32 * char_width, lines as f32 * line_height)
    }
}

/// An axis-aligned rectangle in viewport coordinates (px).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    /// Half-open hit test: the left/top edges are inside, the right/bottom
    /// edges are outside.
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

type TaffyNode = taffy::NodeId;

#[derive(Debug, Clone, PartialEq)]
struct TextLeaf {
    text: String,
    style: TextStyle,
    wrap: bool,
    preformatted: bool,
}

/// The measure context a Taffy leaf carries: a text run or a replaced element
/// (`<canvas>`) with an intrinsic content size.
#[derive(Debug, Clone, PartialEq)]
enum LeafContext {
    Text(TextLeaf),
    /// Intrinsic content size in px (paddings and borders are added by Taffy
    /// around it, as for a replaced element).
    Intrinsic {
        width: f32,
        height: f32,
    },
}

#[derive(Debug, Clone)]
struct Mapped {
    taffy: TaffyNode,
    version: u64,
    children: Vec<TaffyNode>,
    leaf: Option<LeafContext>,
    position: Position,
}

/// Maps the document subtree onto a `taffy::TaffyTree` and answers bounds.
pub struct LayoutEngine {
    taffy: taffy::TaffyTree<LeafContext>,
    nodes: HashMap<DomId, Mapped>,
    dirty: HashSet<DomId>,
    viewport_width: f32,
    viewport_height: f32,
    viewport_changed: bool,
    needs_layout: bool,
    layout_passes: u64,
}

impl LayoutEngine {
    pub fn new() -> Self {
        let mut taffy = taffy::TaffyTree::new();
        taffy.disable_rounding();
        Self {
            taffy,
            nodes: HashMap::new(),
            dirty: HashSet::new(),
            viewport_width: 0.0,
            viewport_height: 0.0,
            viewport_changed: false,
            needs_layout: false,
            layout_passes: 0,
        }
    }

    /// Sets the viewport size used for the document root and `compute_layout`.
    /// A changed size marks the root dirty for the next [`LayoutEngine::flush`].
    pub fn set_viewport(&mut self, width: f32, height: f32) {
        if width != self.viewport_width || height != self.viewport_height {
            self.viewport_width = width;
            self.viewport_height = height;
            self.viewport_changed = true;
        }
    }

    /// Marks `node` as needing its taffy style re-applied on the next flush.
    /// The caller marks the mutated node (or its subtree root) after a DOM or
    /// style change that the style-version check cannot see by itself.
    pub fn mark_dirty(&mut self, node: DomId) {
        self.dirty.insert(node);
    }

    /// Number of `compute_layout` passes run so far; tests use it to verify
    /// that clean reads do not trigger layout.
    pub fn layout_passes(&self) -> u64 {
        self.layout_passes
    }

    /// Synchronizes the Taffy tree with the DOM subtree rooted at the document:
    /// creates, updates, reparents and removes Taffy nodes, applying computed
    /// styles and text leaf contexts. Returns whether anything in the Taffy
    /// tree changed (in which case the layout is stale). `measure` is accepted
    /// for symmetry with [`LayoutEngine::flush`]; text is measured only during
    /// the layout pass.
    pub fn sync(&mut self, dom: &Dom, styles: &mut StyleEngine, _measure: &mut dyn TextMeasure) -> bool {
        let document = dom.document();
        let viewport_changed = std::mem::take(&mut self.viewport_changed);
        let forced = std::mem::take(&mut self.dirty);
        let mut live: HashSet<DomId> = HashSet::new();
        let mut changed = false;
        self.sync_node(
            dom,
            styles,
            document,
            &forced,
            viewport_changed,
            &mut live,
            &mut changed,
        );
        let stale: Vec<DomId> = self.nodes.keys().filter(|node| !live.contains(node)).copied().collect();
        for node in stale {
            if let Some(mapped) = self.nodes.remove(&node) {
                // The mapping and the taffy tree are updated together; an id
                // taffy no longer knows is already in the desired state.
                let _ = self.taffy.remove(mapped.taffy);
                changed = true;
            }
        }
        if changed {
            self.needs_layout = true;
        }
        changed
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_node(
        &mut self,
        dom: &Dom,
        styles: &mut StyleEngine,
        node: DomId,
        forced: &HashSet<DomId>,
        viewport_changed: bool,
        live: &mut HashSet<DomId>,
        changed: &mut bool,
    ) -> Option<TaffyNode> {
        let dom_node = dom.node(node)?;
        let is_document = matches!(dom_node.kind(), NodeKind::Document);
        // Comments and document fragments never have a layout box: a fragment
        // is never a child of another node (its children move into the parent
        // on insertion), so it cannot appear in the connected tree.
        if matches!(dom_node.kind(), NodeKind::Comment { .. } | NodeKind::DocumentFragment) {
            return None;
        }
        let (taffy_style, leaf, position, is_canvas) = {
            let style = styles.computed(dom, node)?;
            if !is_document && style.display == Display::None {
                return None;
            }
            let is_canvas = dom.tag_name(node) == Some("canvas");
            let taffy_style = if is_document {
                let mut base = taffy_style_from_computed(style);
                base.display = taffy::Display::Block;
                base.box_sizing = taffy::BoxSizing::BorderBox;
                base.size = taffy::Size {
                    width: taffy::Dimension::length(self.viewport_width),
                    height: taffy::Dimension::length(self.viewport_height),
                };
                base
            } else {
                let mut base = taffy_style_from_computed(style);
                // A canvas is a replaced leaf: an auto width resolves to its
                // intrinsic size instead of stretching to the container.
                base.item_is_replaced = is_canvas;
                base
            };
            let leaf = match dom_node.kind() {
                NodeKind::Text { data } => Some(LeafContext::Text(TextLeaf {
                    text: data.clone(),
                    style: TextStyle::from_computed(style),
                    wrap: matches!(style.white_space, WhiteSpace::Normal | WhiteSpace::PreWrap),
                    preformatted: matches!(style.white_space, WhiteSpace::Pre | WhiteSpace::PreWrap),
                })),
                NodeKind::Element { .. } if is_canvas => {
                    let (width, height) = crate::canvas::bitmap_size(dom, node);
                    Some(LeafContext::Intrinsic {
                        width: width as f32,
                        height: height as f32,
                    })
                }
                _ => None,
            };
            (taffy_style, leaf, style.position, is_canvas)
        };
        let version = styles.style_version(node).unwrap_or(0);
        let force_here = forced.contains(&node) || (is_document && viewport_changed);
        let existing = self
            .nodes
            .get(&node)
            .map(|mapped| (mapped.taffy, mapped.version, mapped.leaf.clone()));
        let taffy_node = match existing {
            Some((taffy_node, old_version, old_leaf)) => {
                let style_changed = force_here || old_version != version;
                if style_changed {
                    check_taffy(self.taffy.set_style(taffy_node, taffy_style));
                    *changed = true;
                }
                if let Some(leaf) = leaf {
                    let leaf_changed = old_leaf.as_ref() != Some(&leaf);
                    if style_changed || leaf_changed {
                        check_taffy(self.taffy.set_node_context(taffy_node, Some(leaf.clone())));
                        if let Some(mapped) = self.nodes.get_mut(&node) {
                            mapped.leaf = Some(leaf);
                        }
                        *changed = true;
                    }
                }
                if let Some(mapped) = self.nodes.get_mut(&node) {
                    mapped.version = version;
                    mapped.position = position;
                }
                taffy_node
            }
            None => {
                let taffy_node = match leaf {
                    Some(leaf) => {
                        let stored_leaf = leaf.clone();
                        let Ok(created) = self.taffy.new_leaf_with_context(taffy_style, leaf) else {
                            return None;
                        };
                        self.nodes.insert(
                            node,
                            Mapped {
                                taffy: created,
                                version,
                                children: Vec::new(),
                                leaf: Some(stored_leaf),
                                position,
                            },
                        );
                        created
                    }
                    None => {
                        let Ok(created) = self.taffy.new_leaf(taffy_style) else {
                            return None;
                        };
                        self.nodes.insert(
                            node,
                            Mapped {
                                taffy: created,
                                version,
                                children: Vec::new(),
                                leaf: None,
                                position,
                            },
                        );
                        created
                    }
                };
                *changed = true;
                taffy_node
            }
        };
        let mut child_nodes = Vec::new();
        // A canvas is a replaced leaf: its children are fallback content and
        // are not mapped, laid out or painted.
        if !is_canvas && matches!(dom_node.kind(), NodeKind::Document | NodeKind::Element { .. }) {
            for &child in dom_node.children() {
                if let Some(child_node) = self.sync_node(dom, styles, child, forced, viewport_changed, live, changed) {
                    child_nodes.push(child_node);
                }
            }
        }
        let children_changed = self
            .nodes
            .get(&node)
            .map(|mapped| mapped.children != child_nodes)
            .unwrap_or(true);
        if children_changed {
            check_taffy(self.taffy.set_children(taffy_node, &child_nodes));
            if let Some(mapped) = self.nodes.get_mut(&node) {
                mapped.children = child_nodes;
            }
            *changed = true;
        }
        live.insert(node);
        Some(taffy_node)
    }

    /// Runs a layout pass if anything is dirty since the previous flush and
    /// returns whether a pass ran. A clean repeated flush performs no layout
    /// and leaves [`LayoutEngine::layout_passes`] unchanged.
    pub fn flush(&mut self, dom: &Dom, styles: &mut StyleEngine, measure: &mut dyn TextMeasure) -> bool {
        let _ = self.sync(dom, styles, measure);
        if !self.needs_layout {
            return false;
        }
        let Some(root) = self.nodes.get(&dom.document()).map(|mapped| mapped.taffy) else {
            return false;
        };
        let available = taffy::Size {
            width: taffy::AvailableSpace::Definite(self.viewport_width),
            height: taffy::AvailableSpace::Definite(self.viewport_height),
        };
        let mut measure_function =
            |inputs: taffy::LayoutInput, _node: TaffyNode, context: Option<&mut LeafContext>, style: &taffy::Style| {
                match context {
                    Some(LeafContext::Text(leaf)) => {
                        let text = leaf.text.as_str();
                        let text_style = leaf.style.clone();
                        let wrap = leaf.wrap;
                        let preformatted = leaf.preformatted;
                        taffy::compute_leaf_layout(
                            inputs,
                            style,
                            |_, _| 0.0,
                            |known_dimensions, available_space| {
                                let available_width = match known_dimensions.width {
                                    Some(width) => Some(width),
                                    None => match available_space.width {
                                        taffy::AvailableSpace::Definite(width) => Some(width),
                                        taffy::AvailableSpace::MinContent => Some(0.0),
                                        taffy::AvailableSpace::MaxContent => None,
                                    },
                                };
                                let available_width = if wrap { available_width } else { None };
                                let (width, height) = if preformatted {
                                    measure.measure_preformatted(text, &text_style, available_width)
                                } else {
                                    measure.measure(text, &text_style, available_width)
                                };
                                taffy::Size { width, height }
                            },
                        )
                    }
                    Some(LeafContext::Intrinsic { width, height }) => {
                        // A replaced leaf ignores the available space: its
                        // intrinsic size is the content box, and CSS sizes win
                        // for the axes they set (Taffy applies `node_size`).
                        let intrinsic = taffy::Size {
                            width: *width,
                            height: *height,
                        };
                        taffy::compute_leaf_layout(inputs, style, |_, _| 0.0, |_, _| intrinsic)
                    }
                    None => taffy::compute_leaf_layout(inputs, style, |_, _| 0.0, |_, _| taffy::Size::ZERO),
                }
            };
        if self
            .taffy
            .compute_layout_with_measure(root, available, &mut measure_function)
            .is_err()
        {
            return false;
        }
        self.needs_layout = false;
        self.layout_passes += 1;
        true
    }

    /// The border-box rectangle of `node` in viewport coordinates, or `None`
    /// for unknown nodes, comments, and anything inside a `display: none`
    /// subtree.
    pub fn bounds(&self, dom: &Dom, node: DomId) -> Option<Rect> {
        let mapped = self.nodes.get(&node)?;
        let layout = self.taffy.layout(mapped.taffy).ok()?;
        let (x, y) = self.absolute_origin(dom, node)?;
        Some(Rect {
            x,
            y,
            width: layout.size.width,
            height: layout.size.height,
        })
    }

    fn absolute_origin(&self, dom: &Dom, node: DomId) -> Option<(f32, f32)> {
        let mapped = self.nodes.get(&node)?;
        let layout = self.taffy.layout(mapped.taffy).ok()?;
        let offset = layout.location;
        let origin = match mapped.position {
            Position::Absolute => self.containing_block_origin(dom, node)?,
            Position::Static | Position::Relative => match dom.parent(node) {
                Some(parent) => {
                    if self.nodes.contains_key(&parent) {
                        self.absolute_origin(dom, parent)?
                    } else {
                        return None;
                    }
                }
                None => (0.0, 0.0),
            },
        };
        Some((origin.0 + offset.x, origin.1 + offset.y))
    }

    /// The absolute origin of the containing block for an absolutely positioned
    /// `node`. Taffy records the boxes each node is the containing block for in
    /// `hoisted_children`; following that list avoids guessing the CSS
    /// containing-block rule. A box claimed by the root's initial-containing-
    /// block pass is found on the document node (origin 0,0), and the fallback
    /// is the viewport origin for the same reason.
    fn containing_block_origin(&self, dom: &Dom, node: DomId) -> Option<(f32, f32)> {
        let taffy_node = self.nodes.get(&node)?.taffy;
        let mut ancestor = dom.parent(node);
        while let Some(current) = ancestor {
            if let Some(mapped) = self.nodes.get(&current) {
                let owns = self
                    .taffy
                    .hoisted_children(mapped.taffy)
                    .map(|hoisted| hoisted.contains(&taffy_node))
                    .unwrap_or(false);
                if owns {
                    return self.absolute_origin(dom, current);
                }
            }
            ancestor = dom.parent(current);
        }
        Some((0.0, 0.0))
    }
}

impl Default for LayoutEngine {
    fn default() -> Self {
        Self::new()
    }
}

/// Taffy rejects operations on unknown node ids; every id used here was created
/// by this engine and is tracked in its map, so a rejection is a programming
/// error caught in debug builds and a no-op in release.
fn check_taffy(result: taffy::TaffyResult<()>) {
    debug_assert!(result.is_ok(), "taffy rejected an operation on a mapped node");
}

fn map_length_percentage(value: LengthValue) -> taffy::LengthPercentage {
    match value {
        LengthValue::Px(px) => taffy::LengthPercentage::length(px),
        // Taffy percentages are fractions in 0..=1, CSS percentages are 0..=100.
        LengthValue::Percent(percent) => taffy::LengthPercentage::percent(percent / 100.0),
    }
}

fn map_length_percentage_auto(value: SizeValue) -> taffy::LengthPercentageAuto {
    match value {
        SizeValue::Auto => taffy::LengthPercentageAuto::auto(),
        SizeValue::Px(px) => taffy::LengthPercentageAuto::length(px),
        SizeValue::Percent(percent) => taffy::LengthPercentageAuto::percent(percent / 100.0),
    }
}

fn map_dimension(value: SizeValue) -> taffy::Dimension {
    match value {
        SizeValue::Auto => taffy::Dimension::auto(),
        SizeValue::Px(px) => taffy::Dimension::length(px),
        SizeValue::Percent(percent) => taffy::Dimension::percent(percent / 100.0),
    }
}

fn map_overflow(value: CssOverflow) -> taffy::Overflow {
    match value {
        CssOverflow::Visible => taffy::Overflow::Visible,
        CssOverflow::Hidden => taffy::Overflow::Hidden,
        CssOverflow::Scroll => taffy::Overflow::Scroll,
        // `auto` only reserves a scrollbar when content overflows, which Taffy
        // cannot know; with scrollbar width 0 it is layout-identical to hidden.
        CssOverflow::Auto => taffy::Overflow::Hidden,
    }
}

fn map_flex_direction(value: FlexDirection) -> taffy::FlexDirection {
    match value {
        FlexDirection::Row => taffy::FlexDirection::Row,
        FlexDirection::RowReverse => taffy::FlexDirection::RowReverse,
        FlexDirection::Column => taffy::FlexDirection::Column,
        FlexDirection::ColumnReverse => taffy::FlexDirection::ColumnReverse,
    }
}

fn map_flex_wrap(value: FlexWrap) -> taffy::FlexWrap {
    match value {
        FlexWrap::NoWrap => taffy::FlexWrap::NoWrap,
        FlexWrap::Wrap => taffy::FlexWrap::Wrap,
        FlexWrap::WrapReverse => taffy::FlexWrap::WrapReverse,
    }
}

fn map_justify_content(value: CssJustifyContent) -> taffy::JustifyContent {
    match value {
        CssJustifyContent::FlexStart => taffy::JustifyContent::FLEX_START,
        CssJustifyContent::FlexEnd => taffy::JustifyContent::FLEX_END,
        CssJustifyContent::Center => taffy::JustifyContent::CENTER,
        CssJustifyContent::SpaceBetween => taffy::JustifyContent::SPACE_BETWEEN,
        CssJustifyContent::SpaceAround => taffy::JustifyContent::SPACE_AROUND,
        CssJustifyContent::SpaceEvenly => taffy::JustifyContent::SPACE_EVENLY,
    }
}

fn map_align_items(value: CssAlignItems) -> taffy::AlignItems {
    match value {
        CssAlignItems::Normal => taffy::AlignItems::NORMAL,
        CssAlignItems::Start => taffy::AlignItems::START,
        CssAlignItems::End => taffy::AlignItems::END,
        CssAlignItems::FlexStart => taffy::AlignItems::FLEX_START,
        CssAlignItems::FlexEnd => taffy::AlignItems::FLEX_END,
        CssAlignItems::Center => taffy::AlignItems::CENTER,
        CssAlignItems::Stretch => taffy::AlignItems::STRETCH,
    }
}

fn map_align_self(value: CssAlignSelf) -> Option<taffy::AlignSelf> {
    match value {
        CssAlignSelf::Auto => None,
        CssAlignSelf::Normal => Some(taffy::AlignSelf::NORMAL),
        CssAlignSelf::Start => Some(taffy::AlignSelf::START),
        CssAlignSelf::End => Some(taffy::AlignSelf::END),
        CssAlignSelf::FlexStart => Some(taffy::AlignSelf::FLEX_START),
        CssAlignSelf::FlexEnd => Some(taffy::AlignSelf::FLEX_END),
        CssAlignSelf::Center => Some(taffy::AlignSelf::CENTER),
        CssAlignSelf::Stretch => Some(taffy::AlignSelf::STRETCH),
    }
}

fn taffy_style_from_computed(style: &ComputedStyle) -> taffy::Style {
    taffy::Style {
        display: match style.display {
            Display::Block | Display::Inline | Display::InlineBlock => taffy::Display::Block,
            Display::Flex => taffy::Display::Flex,
            Display::None => taffy::Display::None,
        },
        box_sizing: match style.box_sizing {
            BoxSizing::ContentBox => taffy::BoxSizing::ContentBox,
            BoxSizing::BorderBox => taffy::BoxSizing::BorderBox,
        },
        position: match style.position {
            Position::Static => taffy::Position::Static,
            Position::Relative => taffy::Position::Relative,
            Position::Absolute => taffy::Position::Absolute,
        },
        inset: taffy::Rect {
            left: map_length_percentage_auto(style.left),
            right: map_length_percentage_auto(style.right),
            top: map_length_percentage_auto(style.top),
            bottom: map_length_percentage_auto(style.bottom),
        },
        size: taffy::Size {
            width: map_dimension(style.width),
            height: map_dimension(style.height),
        },
        min_size: taffy::Size {
            width: map_length_percentage_auto(style.min_width),
            height: map_length_percentage_auto(style.min_height),
        },
        max_size: taffy::Size {
            width: map_length_percentage_auto(style.max_width),
            height: map_length_percentage_auto(style.max_height),
        },
        margin: taffy::Rect {
            left: map_length_percentage_auto(style.margin.left),
            right: map_length_percentage_auto(style.margin.right),
            top: map_length_percentage_auto(style.margin.top),
            bottom: map_length_percentage_auto(style.margin.bottom),
        },
        padding: taffy::Rect {
            left: map_length_percentage(style.padding.left),
            right: map_length_percentage(style.padding.right),
            top: map_length_percentage(style.padding.top),
            bottom: map_length_percentage(style.padding.bottom),
        },
        border: taffy::Rect {
            left: taffy::LengthPercentage::length(style.border_width.left),
            right: taffy::LengthPercentage::length(style.border_width.right),
            top: taffy::LengthPercentage::length(style.border_width.top),
            bottom: taffy::LengthPercentage::length(style.border_width.bottom),
        },
        overflow: taffy::Point {
            x: map_overflow(style.overflow_x),
            y: map_overflow(style.overflow_y),
        },
        flex_direction: map_flex_direction(style.flex_direction),
        flex_wrap: map_flex_wrap(style.flex_wrap),
        flex_grow: style.flex_grow,
        flex_shrink: style.flex_shrink,
        flex_basis: map_dimension(style.flex_basis),
        justify_content: map_justify_content(style.justify_content),
        align_items: map_align_items(style.align_items),
        align_self: map_align_self(style.align_self),
        gap: taffy::Size {
            width: map_length_percentage(style.column_gap),
            height: map_length_percentage(style.row_gap),
        },
        ..taffy::Style::DEFAULT
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::css::parse_stylesheet;

    fn approx(actual: f32, expected: f32) -> bool {
        (actual - expected).abs() <= 0.01
    }

    fn assert_rect(rect: Option<Rect>, expected: Rect, label: &str) {
        let Some(rect) = rect else {
            panic!("{label}: expected bounds {expected:?}, got None");
        };
        assert!(
            approx(rect.x, expected.x)
                && approx(rect.y, expected.y)
                && approx(rect.width, expected.width)
                && approx(rect.height, expected.height),
            "{label}: expected {expected:?}, got {rect:?}"
        );
    }

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect { x, y, width, height }
    }

    struct Fixture {
        dom: Dom,
        styles: StyleEngine,
        layout: LayoutEngine,
        measure: FixedWidthMeasure,
    }

    impl Fixture {
        fn new(css: &str, width: f32, height: f32) -> Self {
            let sheet = parse_stylesheet(css);
            assert!(
                sheet.warnings.is_empty(),
                "unexpected CSS warnings: {:?}",
                sheet.warnings
            );
            let mut styles = StyleEngine::new();
            styles.set_stylesheet(sheet);
            let mut layout = LayoutEngine::new();
            layout.set_viewport(width, height);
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

        fn flush(&mut self) -> bool {
            self.layout.flush(&self.dom, &mut self.styles, &mut self.measure)
        }

        fn bounds(&self, node: DomId) -> Option<Rect> {
            self.layout.bounds(&self.dom, node)
        }
    }

    const WORKBENCH_CSS: &str = "
        html { height: 100%; }
        body { margin: 0; height: 100%; display: flex; flex-direction: column; }
        #titlebar { height: 32px; }
        #workspace { flex: 1; display: flex; flex-direction: row; }
        #sidebar { width: 200px; }
        #content { flex: 1; }
        #status { height: 24px; }
    ";

    #[test]
    fn text_style_resolves_line_height_to_px() {
        let style = ComputedStyle::initial();
        let text_style = TextStyle::from_computed(&style);
        assert!(approx(text_style.font_size, 16.0));
        assert_eq!(text_style.font_weight, 400);
        assert_eq!(text_style.font_family, None);
        assert_eq!(text_style.line_height, None);
        let mut styled = ComputedStyle::initial();
        styled.font_size = 20.0;
        styled.line_height = LineHeight::Number(1.5);
        styled.font_weight = 700;
        styled.font_family = Some("Inter".to_owned());
        let text_style = TextStyle::from_computed(&styled);
        assert!(approx(text_style.line_height.unwrap_or(0.0), 30.0));
        styled.line_height = LineHeight::Px(24.0);
        assert!(approx(
            TextStyle::from_computed(&styled).line_height.unwrap_or(0.0),
            24.0
        ));
    }

    #[test]
    fn fixed_width_measure_measures_single_line_and_nowrap() {
        let mut measure = FixedWidthMeasure::default();
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        let (width, height) = measure.measure("hello world", &style, None);
        assert!(approx(width, 55.0));
        assert!(approx(height, 12.0));
        let (empty_width, empty_height) = measure.measure("   ", &style, Some(10.0));
        assert_eq!((empty_width, empty_height), (0.0, 0.0));
        let custom = TextStyle {
            font_size: 10.0,
            line_height: Some(20.0),
            ..TextStyle::default()
        };
        let (_, height) = measure.measure("hi", &custom, None);
        assert!(approx(height, 20.0));
        let wide = FixedWidthMeasure::new(1.0, 2.0);
        let mut wide = wide;
        let (width, height) = wide.measure("abc", &style, None);
        assert!(approx(width, 30.0));
        assert!(approx(height, 20.0));
    }

    #[test]
    fn fixed_width_measure_wraps_at_spaces_and_hard_breaks_long_words() {
        let mut measure = FixedWidthMeasure::default();
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        // char width = 5px, line height = 12px
        let (width, height) = measure.measure("hello world", &style, Some(40.0));
        assert!(approx(width, 25.0));
        assert!(approx(height, 24.0));
        let (width, height) = measure.measure("hello world", &style, Some(55.0));
        assert!(approx(width, 55.0));
        assert!(approx(height, 12.0));
        // "abcdef" is 30px; 12px lines hold two characters (10px).
        let (width, height) = measure.measure("abcdef", &style, Some(12.0));
        assert!(approx(width, 10.0));
        assert!(approx(height, 36.0));
        // Zero or negative widths still make progress: one character per line.
        let (width, height) = measure.measure("abc", &style, Some(0.0));
        assert!(approx(width, 5.0));
        assert!(approx(height, 36.0));
    }

    #[test]
    fn fixed_width_measure_preformatted_keeps_spaces_and_newlines() {
        let mut measure = FixedWidthMeasure::default();
        let style = TextStyle {
            font_size: 10.0,
            ..TextStyle::default()
        };
        // char width = 5px, line height = 12px
        let (width, height) = measure.measure_preformatted("a b", &style, None);
        assert!(approx(width, 15.0), "spaces advance: {width}");
        assert!(approx(height, 12.0));
        let (width, _) = measure.measure_preformatted("  a", &style, None);
        assert!(approx(width, 15.0), "leading spaces advance: {width}");
        let (width, height) = measure.measure_preformatted("a\nbb", &style, None);
        assert!(approx(width, 10.0), "the widest line: {width}");
        assert!(approx(height, 24.0), "the newline starts a new line: {height}");
        let (width, height) = measure.measure_preformatted("abcd", &style, Some(10.0));
        assert!(approx(width, 10.0));
        assert!(approx(height, 24.0), "two chars fit per 10px line: {height}");
        let (width, height) = measure.measure_preformatted("a b c", &style, Some(10.0));
        assert!(approx(width, 10.0), "the widest wrapped line: {width}");
        assert!(approx(height, 36.0), "word wrapping mirrors the edit layout: {height}");
        let (_, height) = measure.measure_preformatted("", &style, None);
        assert!(approx(height, 12.0), "an empty string is still one line: {height}");
    }

    #[test]
    fn textarea_defaults_give_a_non_zero_box_and_wrap_their_text_inside_it() {
        let mut fixture = Fixture::new("body { margin: 0; }", 800.0, 600.0);
        let document = fixture.dom.document();
        let body = fixture.element(document, "body", None);
        let textarea = fixture.element(body, "textarea", None);
        let value = "a".repeat(40);
        let text = fixture.dom.create_text(&value);
        if let Err(error) = fixture.dom.append_child(textarea, text) {
            panic!("append failed: {error}");
        }
        fixture.flush();
        assert_rect(
            fixture.bounds(textarea),
            rect(0.0, 0.0, 306.0, 54.0),
            "300x48 content box plus border and padding",
        );
        assert_rect(
            fixture.bounds(text),
            rect(3.0, 3.0, 300.0, 38.4),
            "the wrapped text leaf fills the content box width and wraps to two lines",
        );
        let text_rect = fixture
            .bounds(text)
            .unwrap_or_else(|| panic!("the textarea's text node is laid out"));
        assert!(
            text_rect.width <= 300.0,
            "the text wraps to the content width: {text_rect:?}"
        );
        assert!(
            text_rect.height > 19.2,
            "40 chars at 8px wrap to two lines: {text_rect:?}"
        );
        let style = fixture
            .styles
            .computed(&fixture.dom, textarea)
            .cloned()
            .unwrap_or_else(|| panic!("textarea style"));
        assert_eq!(style.white_space, WhiteSpace::PreWrap);
        assert_eq!(style.font_family.as_deref(), Some("monospace"));
    }

    #[test]
    fn preformatted_text_leaf_keeps_newlines_and_author_sizes_override_textarea_defaults() {
        let mut fixture = Fixture::new(
            "body { margin: 0; } textarea { width: 100px; height: 20px; }",
            800.0,
            600.0,
        );
        let document = fixture.dom.document();
        let body = fixture.element(document, "body", None);
        let textarea = fixture.element(body, "textarea", None);
        let text = fixture.dom.create_text("ab\ncd");
        if let Err(error) = fixture.dom.append_child(textarea, text) {
            panic!("append failed: {error}");
        }
        let edit = fixture.element(body, "div", Some("edit"));
        if let Err(error) = fixture.dom.set_attribute(edit, "contenteditable", "") {
            panic!("set contenteditable failed: {error}");
        }
        let edit_text = fixture.dom.create_text("x\ny");
        if let Err(error) = fixture.dom.append_child(edit, edit_text) {
            panic!("append failed: {error}");
        }
        fixture.flush();
        assert_rect(
            fixture.bounds(textarea),
            rect(0.0, 0.0, 106.0, 26.0),
            "author width/height win over the UA defaults",
        );
        // 100px content width at 8px/char holds 12 chars per line; "ab" and
        // "cd" are two hard-broken lines.
        let text_rect = fixture.bounds(text).unwrap_or_else(|| panic!("text laid out"));
        assert!(approx(text_rect.height, 2.0 * 19.2), "two lines: {text_rect:?}");
        assert!(
            approx(text_rect.width, 100.0),
            "the block text leaf spans the content box: {text_rect:?}"
        );
        let edit_text_rect = fixture
            .bounds(edit_text)
            .unwrap_or_else(|| panic!("contenteditable text laid out"));
        assert!(
            approx(edit_text_rect.height, 2.0 * 19.2),
            "the contenteditable text keeps its newline: {edit_text_rect:?}"
        );
    }

    #[test]
    fn rect_edges_and_contains() {
        let value = rect(10.0, 20.0, 30.0, 40.0);
        assert!(approx(value.right(), 40.0));
        assert!(approx(value.bottom(), 60.0));
        assert!(value.contains(10.0, 20.0));
        assert!(value.contains(39.9, 59.9));
        assert!(!value.contains(40.0, 60.0));
        assert!(!value.contains(9.9, 20.0));
    }

    #[test]
    fn workbench_tree_lays_out_title_sidebar_content_and_status() {
        let mut fixture = Fixture::new(WORKBENCH_CSS, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let titlebar = fixture.element(body, "div", Some("titlebar"));
        let workspace = fixture.element(body, "div", Some("workspace"));
        let sidebar = fixture.element(workspace, "div", Some("sidebar"));
        let content = fixture.element(workspace, "div", Some("content"));
        let status = fixture.element(body, "div", Some("status"));
        assert!(fixture.flush(), "the first flush should run a layout pass");
        assert_rect(fixture.bounds(document), rect(0.0, 0.0, 720.0, 520.0), "document");
        assert_rect(fixture.bounds(html), rect(0.0, 0.0, 720.0, 520.0), "html");
        assert_rect(fixture.bounds(body), rect(0.0, 0.0, 720.0, 520.0), "body");
        assert_rect(fixture.bounds(titlebar), rect(0.0, 0.0, 720.0, 32.0), "titlebar");
        assert_rect(fixture.bounds(workspace), rect(0.0, 32.0, 720.0, 464.0), "workspace");
        assert_rect(fixture.bounds(sidebar), rect(0.0, 32.0, 200.0, 464.0), "sidebar");
        assert_rect(fixture.bounds(content), rect(200.0, 32.0, 520.0, 464.0), "content");
        assert_rect(fixture.bounds(status), rect(0.0, 496.0, 720.0, 24.0), "status");
        assert_eq!(fixture.layout.layout_passes(), 1);
    }

    #[test]
    fn repeated_clean_flushes_do_not_run_layout() {
        let mut fixture = Fixture::new(WORKBENCH_CSS, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let _titlebar = fixture.element(body, "div", Some("titlebar"));
        assert!(fixture.flush());
        let passes = fixture.layout.layout_passes();
        assert!(!fixture.flush(), "a clean flush must not run layout");
        assert!(!fixture.flush(), "a clean flush must not run layout");
        assert_eq!(fixture.layout.layout_passes(), passes);
    }

    #[test]
    fn style_mutation_costs_one_layout_pass_and_removal_costs_one_more() {
        let mut fixture = Fixture::new(WORKBENCH_CSS, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let _titlebar = fixture.element(body, "div", Some("titlebar"));
        let workspace = fixture.element(body, "div", Some("workspace"));
        let sidebar = fixture.element(workspace, "div", Some("sidebar"));
        let content = fixture.element(workspace, "div", Some("content"));
        let status = fixture.element(body, "div", Some("status"));
        assert!(fixture.flush());
        assert_eq!(fixture.layout.layout_passes(), 1);

        if let Err(error) = fixture.dom.set_attribute(sidebar, "style", "width: 240px;") {
            panic!("set style failed: {error}");
        }
        fixture.styles.mark_dirty(sidebar);
        fixture.layout.mark_dirty(sidebar);
        assert!(fixture.flush(), "the width mutation should trigger a pass");
        assert_eq!(fixture.layout.layout_passes(), 2);
        assert_rect(fixture.bounds(sidebar), rect(0.0, 32.0, 240.0, 464.0), "sidebar");
        assert_rect(fixture.bounds(content), rect(240.0, 32.0, 480.0, 464.0), "content");
        assert!(!fixture.flush());
        assert_eq!(fixture.layout.layout_passes(), 2);

        if let Err(error) = fixture.dom.remove_child(body, status) {
            panic!("remove failed: {error}");
        }
        fixture.styles.mark_dirty(body);
        fixture.layout.mark_dirty(body);
        assert!(fixture.flush(), "the removal should trigger a pass");
        assert_eq!(fixture.layout.layout_passes(), 3);
        assert_rect(fixture.bounds(workspace), rect(0.0, 32.0, 720.0, 488.0), "workspace");
        assert_eq!(fixture.bounds(status), None);
        assert!(!fixture.flush());
        assert_eq!(fixture.layout.layout_passes(), 3);
        // A detached subtree has no bounds even if it is still in the arena.
        assert!(fixture.dom.is_connected(content));
        assert!(!fixture.dom.is_connected(status));
    }

    #[test]
    fn layout_mark_dirty_alone_triggers_one_pass() {
        let mut fixture = Fixture::new(WORKBENCH_CSS, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let titlebar = fixture.element(body, "div", Some("titlebar"));
        assert!(fixture.flush());
        let passes = fixture.layout.layout_passes();
        fixture.layout.mark_dirty(titlebar);
        assert!(fixture.flush());
        assert_eq!(fixture.layout.layout_passes(), passes + 1);
        assert!(!fixture.flush());
    }

    #[test]
    fn viewport_change_marks_the_root_dirty_and_relayouts() {
        let mut fixture = Fixture::new(WORKBENCH_CSS, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let _body = fixture.element(html, "body", None);
        assert!(fixture.flush());
        let passes = fixture.layout.layout_passes();
        fixture.layout.set_viewport(800.0, 600.0);
        assert!(fixture.flush(), "a viewport change should trigger a pass");
        assert_eq!(fixture.layout.layout_passes(), passes + 1);
        assert_rect(fixture.bounds(document), rect(0.0, 0.0, 800.0, 600.0), "document");
        // Setting the same size again does not dirty anything.
        fixture.layout.set_viewport(800.0, 600.0);
        assert!(!fixture.flush());
    }

    #[test]
    fn flex_gap_distributes_free_space_and_percent_widths_resolve() {
        let css = "
            #row { width: 500px; height: 100px; display: flex; gap: 10px; }
            .item { flex: 1; }
            #block { width: 500px; height: 100px; }
            #half { width: 50%; height: 50%; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let row = fixture.element(document, "div", Some("row"));
        let first = fixture.element(row, "div", None);
        let second = fixture.element(row, "div", None);
        let third = fixture.element(row, "div", None);
        for item in [first, second, third] {
            if let Err(error) = fixture.dom.set_attribute(item, "class", "item") {
                panic!("set class failed: {error}");
            }
        }
        assert!(fixture.flush());
        assert_rect(fixture.bounds(first), rect(0.0, 0.0, 160.0, 100.0), "first");
        assert_rect(fixture.bounds(second), rect(170.0, 0.0, 160.0, 100.0), "second");
        assert_rect(fixture.bounds(third), rect(340.0, 0.0, 160.0, 100.0), "third");

        // The document accepts one element child, so replace the row with the
        // block subtree and relayout.
        let block = fixture.dom.create_element("div");
        if let Err(error) = fixture.dom.set_attribute(block, "id", "block") {
            panic!("set id failed: {error}");
        }
        let half = fixture.dom.create_element("div");
        if let Err(error) = fixture.dom.set_attribute(half, "id", "half") {
            panic!("set id failed: {error}");
        }
        if let Err(error) = fixture.dom.append_child(block, half) {
            panic!("append failed: {error}");
        }
        if let Err(error) = fixture.dom.replace_child(document, block, row) {
            panic!("replace failed: {error}");
        }
        fixture.styles.mark_dirty(block);
        fixture.layout.mark_dirty(document);
        assert!(fixture.flush());
        assert_rect(fixture.bounds(block), rect(0.0, 0.0, 500.0, 100.0), "block");
        assert_rect(fixture.bounds(half), rect(0.0, 0.0, 250.0, 50.0), "half");
    }

    #[test]
    fn box_sizing_border_box_keeps_the_border_box_size() {
        let css = "
            #outer { width: 200px; height: 100px; padding: 10px; border-width: 5px;
                     border-style: solid; box-sizing: border-box; }
            #inner { width: 100%; height: 100%; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let outer = fixture.element(document, "div", Some("outer"));
        let inner = fixture.element(outer, "div", Some("inner"));
        assert!(fixture.flush());
        assert_rect(fixture.bounds(outer), rect(0.0, 0.0, 200.0, 100.0), "outer");
        assert_rect(fixture.bounds(inner), rect(15.0, 15.0, 170.0, 70.0), "inner");
    }

    #[test]
    fn box_sizing_content_box_adds_padding_and_border_outside_the_size() {
        let css = "
            #outer { width: 200px; height: 100px; padding: 10px; border-width: 5px;
                     border-style: solid; box-sizing: content-box; }
            #inner { width: 100%; height: 100%; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let outer = fixture.element(document, "div", Some("outer"));
        let inner = fixture.element(outer, "div", Some("inner"));
        assert!(fixture.flush());
        assert_rect(fixture.bounds(outer), rect(0.0, 0.0, 230.0, 130.0), "outer");
        assert_rect(fixture.bounds(inner), rect(15.0, 15.0, 200.0, 100.0), "inner");
    }

    #[test]
    fn absolute_position_inside_a_relative_parent_uses_the_parent_border_box() {
        let css = "
            #outer { position: relative; width: 300px; height: 200px;
                     margin-left: 20px; margin-top: 10px; }
            #absolute { position: absolute; top: 10px; left: 20px; width: 50px; height: 30px; }
            #flow { height: 40px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let outer = fixture.element(document, "div", Some("outer"));
        let flow = fixture.element(outer, "div", Some("flow"));
        let absolute = fixture.element(outer, "div", Some("absolute"));
        assert!(fixture.flush());
        assert_rect(fixture.bounds(outer), rect(20.0, 10.0, 300.0, 200.0), "outer");
        assert_rect(fixture.bounds(flow), rect(20.0, 10.0, 300.0, 40.0), "flow");
        // The absolute box does not take flow space and is offset from the
        // parent's border box origin (20, 10).
        assert_rect(fixture.bounds(absolute), rect(40.0, 20.0, 50.0, 30.0), "absolute");
    }

    #[test]
    fn absolute_position_without_a_positioned_ancestor_uses_the_viewport() {
        let css = "
            #wrapper { width: 300px; height: 200px; margin-left: 20px; margin-top: 10px; }
            #absolute { position: absolute; top: 7px; left: 5px; width: 10px; height: 20px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let wrapper = fixture.element(document, "div", Some("wrapper"));
        let absolute = fixture.element(wrapper, "div", Some("absolute"));
        assert!(fixture.flush());
        assert_rect(fixture.bounds(wrapper), rect(20.0, 10.0, 300.0, 200.0), "wrapper");
        // No positioned ancestor: the initial containing block is the viewport.
        assert_rect(fixture.bounds(absolute), rect(5.0, 7.0, 10.0, 20.0), "absolute");
    }

    #[test]
    fn text_leaf_uses_the_measure_function_and_wraps_by_container_width() {
        let css = "
            #block { width: 40px; font-size: 10px; }
            #nowrap { width: 40px; font-size: 10px; white-space: nowrap; }
            #row { width: 200px; height: 100px; display: flex; font-size: 10px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let block = fixture.element(document, "div", Some("block"));
        let wrapping_text = fixture.dom.create_text("hello world");
        if let Err(error) = fixture.dom.append_child(block, wrapping_text) {
            panic!("append failed: {error}");
        }
        assert!(fixture.flush());
        // char width 5px, line height 12px; "hello" (25) + space (5) + "world" (25)
        // does not fit in 40px, so two lines (24px high) and the block width.
        assert_rect(
            fixture.bounds(wrapping_text),
            rect(0.0, 0.0, 40.0, 24.0),
            "wrapping text",
        );

        let nowrap = fixture.dom.create_element("div");
        if let Err(error) = fixture.dom.set_attribute(nowrap, "id", "nowrap") {
            panic!("set id failed: {error}");
        }
        let nowrap_text = fixture.dom.create_text("hello world");
        if let Err(error) = fixture.dom.append_child(nowrap, nowrap_text) {
            panic!("append failed: {error}");
        }
        if let Err(error) = fixture.dom.append_child(block, nowrap) {
            panic!("append failed: {error}");
        }
        fixture.styles.mark_dirty(nowrap);
        fixture.layout.mark_dirty(block);
        assert!(fixture.flush());
        // nowrap keeps one line (12px high) even though the text overflows 40px.
        assert_rect(fixture.bounds(nowrap_text), rect(0.0, 24.0, 40.0, 12.0), "nowrap text");
    }

    #[test]
    fn text_leaf_as_a_flex_item_uses_its_measured_intrinsic_width() {
        let css = "
            #row { width: 200px; height: 100px; display: flex; align-items: flex-start; font-size: 10px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let row = fixture.element(document, "div", Some("row"));
        let text = fixture.dom.create_text("hello world");
        if let Err(error) = fixture.dom.append_child(row, text) {
            panic!("append failed: {error}");
        }
        assert!(fixture.flush());
        // Intrinsic max-content width: 11 characters * 5px = 55px, one 12px line.
        assert_rect(fixture.bounds(text), rect(0.0, 0.0, 55.0, 12.0), "text leaf");
    }

    #[test]
    fn display_none_subtrees_have_no_bounds_until_shown() {
        let css = "
            #hidden { display: none; width: 50px; height: 50px; }
            #child { width: 10px; height: 10px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let hidden = fixture.element(document, "div", Some("hidden"));
        let child = fixture.element(hidden, "div", Some("child"));
        assert!(fixture.flush());
        assert_eq!(fixture.bounds(hidden), None);
        assert_eq!(fixture.bounds(child), None);

        if let Err(error) = fixture.dom.set_attribute(hidden, "style", "display: block;") {
            panic!("set style failed: {error}");
        }
        fixture.styles.mark_dirty(hidden);
        fixture.layout.mark_dirty(hidden);
        assert!(fixture.flush());
        assert_rect(fixture.bounds(hidden), rect(0.0, 0.0, 50.0, 50.0), "hidden");
        assert_rect(fixture.bounds(child), rect(0.0, 0.0, 10.0, 10.0), "child");

        if let Err(error) = fixture.dom.set_attribute(hidden, "style", "display: none;") {
            panic!("set style failed: {error}");
        }
        fixture.styles.mark_dirty(hidden);
        fixture.layout.mark_dirty(hidden);
        assert!(fixture.flush());
        assert_eq!(fixture.bounds(hidden), None);
        assert_eq!(fixture.bounds(child), None);
    }

    #[test]
    fn comments_and_unknown_handles_have_no_bounds() {
        let mut fixture = Fixture::new("", 720.0, 520.0);
        let document = fixture.dom.document();
        let root = fixture.element(document, "div", None);
        let comment = fixture.dom.create_comment("note");
        if let Err(error) = fixture.dom.append_child(root, comment) {
            panic!("append failed: {error}");
        }
        assert!(fixture.flush());
        assert!(fixture.bounds(root).is_some());
        assert_eq!(fixture.bounds(comment), None);
        let mut other = Dom::new();
        let foreign = other.create_element("div");
        assert_eq!(fixture.bounds(foreign), None);
    }

    #[test]
    fn percentage_padding_resolves_against_the_containing_block_width() {
        let css = "
            #parent { width: 200px; }
            #child { padding: 10%; height: 50px; }
            #inner { width: 100%; height: 100%; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let parent = fixture.element(document, "div", Some("parent"));
        let child = fixture.element(parent, "div", Some("child"));
        let inner = fixture.element(child, "div", Some("inner"));
        assert!(fixture.flush());
        // 10% of the 200px containing block width is 20px on all four sides,
        // including the vertical padding (CSS resolves percentage padding
        // against the containing block's inline size).
        assert_rect(fixture.bounds(parent), rect(0.0, 0.0, 200.0, 90.0), "parent");
        assert_rect(fixture.bounds(child), rect(0.0, 0.0, 200.0, 90.0), "child");
        assert_rect(fixture.bounds(inner), rect(20.0, 20.0, 160.0, 50.0), "inner");
    }

    #[test]
    fn sync_before_flush_still_runs_the_pending_layout_pass() {
        let mut fixture = Fixture::new("", 400.0, 300.0);
        let document = fixture.dom.document();
        let node = fixture.element(document, "div", None);
        let changed = fixture
            .layout
            .sync(&fixture.dom, &mut fixture.styles, &mut fixture.measure);
        assert!(changed);
        assert!(fixture.flush(), "the pending pass must still run after sync");
        assert!(fixture.bounds(node).is_some());
        assert_eq!(fixture.layout.layout_passes(), 1);
        assert!(!fixture.flush());
    }

    #[test]
    fn inline_and_block_displays_both_map_to_block_boxes() {
        let css = "
            #block-parent { width: 100px; }
            #span { width: 40px; height: 10px; }
            #div { width: 40px; height: 10px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let parent = fixture.element(document, "div", Some("block-parent"));
        let span = fixture.element(parent, "span", Some("span"));
        let div = fixture.element(parent, "div", Some("div"));
        assert!(fixture.flush());
        // Inline formatting is not implemented in phase 1: the span stacks like
        // a block box.
        assert_rect(fixture.bounds(span), rect(0.0, 0.0, 40.0, 10.0), "span");
        assert_rect(fixture.bounds(div), rect(0.0, 10.0, 40.0, 10.0), "div");
    }

    #[test]
    fn dom_structure_change_is_detected_without_a_layout_mark() {
        let mut fixture = Fixture::new("", 720.0, 520.0);
        let document = fixture.dom.document();
        let root = fixture.element(document, "div", None);
        assert!(fixture.flush());
        let child = fixture.dom.create_element("div");
        if let Err(error) = fixture.dom.set_attribute(child, "style", "width: 30px; height: 20px;") {
            panic!("set style failed: {error}");
        }
        if let Err(error) = fixture.dom.append_child(root, child) {
            panic!("append failed: {error}");
        }
        fixture.styles.mark_dirty(child);
        // No layout.mark_dirty: reconciliation sees the new child.
        assert!(fixture.flush());
        assert_rect(fixture.bounds(child), rect(0.0, 0.0, 30.0, 20.0), "child");
    }

    #[test]
    fn canvas_defaults_to_300x150_and_attributes_override_the_intrinsic_size() {
        let css = "html, body { margin: 0; }";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let canvas = fixture.element(body, "canvas", None);
        assert!(fixture.flush());
        assert_rect(fixture.bounds(canvas), rect(0.0, 0.0, 300.0, 150.0), "default canvas");

        for (name, value) in [("width", "640"), ("height", "480")] {
            if let Err(error) = fixture.dom.set_attribute(canvas, name, value) {
                panic!("set {name} failed: {error}");
            }
        }
        fixture.styles.mark_dirty(canvas);
        fixture.layout.mark_dirty(canvas);
        assert!(fixture.flush());
        assert_rect(fixture.bounds(canvas), rect(0.0, 0.0, 640.0, 480.0), "attribute canvas");

        // An invalid attribute falls back to the HTML default.
        if let Err(error) = fixture.dom.set_attribute(canvas, "width", "wide") {
            panic!("set width failed: {error}");
        }
        fixture.styles.mark_dirty(canvas);
        fixture.layout.mark_dirty(canvas);
        assert!(fixture.flush());
        assert_rect(fixture.bounds(canvas), rect(0.0, 0.0, 300.0, 480.0), "invalid width");
    }

    #[test]
    fn canvas_css_size_wins_per_axis_without_aspect_ratio_scaling() {
        let css = "
            html, body { margin: 0; }
            #sized { width: 100px; }
            #both { width: 80px; height: 40px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let sized = fixture.element(body, "canvas", Some("sized"));
        let both = fixture.element(body, "canvas", Some("both"));
        if let Err(error) = fixture.dom.set_attribute(sized, "width", "200") {
            panic!("set width failed: {error}");
        }
        if let Err(error) = fixture.dom.set_attribute(sized, "height", "100") {
            panic!("set height failed: {error}");
        }
        if let Err(error) = fixture.dom.set_attribute(both, "width", "200") {
            panic!("set width failed: {error}");
        }
        if let Err(error) = fixture.dom.set_attribute(both, "height", "100") {
            panic!("set height failed: {error}");
        }
        assert!(fixture.flush());
        // CSS width only: the height keeps the attribute value (100), with no
        // aspect-ratio scaling.
        assert_rect(fixture.bounds(sized), rect(0.0, 0.0, 100.0, 100.0), "css width only");
        assert_rect(
            fixture.bounds(both),
            rect(0.0, 100.0, 80.0, 40.0),
            "css width and height",
        );
    }

    #[test]
    fn canvas_in_a_flex_row_takes_its_intrinsic_size_and_percent_width_fills() {
        let css = "
            html, body { margin: 0; }
            #row { width: 500px; height: 200px; display: flex; align-items: flex-start; }
            #fill { width: 100%; }
            #spacer { flex: 1; height: 20px; }
        ";
        let mut fixture = Fixture::new(css, 720.0, 520.0);
        let document = fixture.dom.document();
        let html = fixture.element(document, "html", None);
        let body = fixture.element(html, "body", None);
        let row = fixture.element(body, "div", Some("row"));
        let canvas = fixture.element(row, "canvas", None);
        let spacer = fixture.element(row, "div", Some("spacer"));
        if let Err(error) = fixture.dom.set_attribute(canvas, "width", "120") {
            panic!("set width failed: {error}");
        }
        assert!(fixture.flush());
        // The flex item takes the intrinsic bitmap size (attribute width 120,
        // default height 150); the spacer fills the remaining width.
        assert_rect(fixture.bounds(canvas), rect(0.0, 0.0, 120.0, 150.0), "flex canvas");
        assert_rect(fixture.bounds(spacer), rect(120.0, 0.0, 380.0, 20.0), "spacer");

        // CSS `width: 100%` fills the row and keeps the attribute height.
        let fill = fixture.element(body, "canvas", Some("fill"));
        if let Err(error) = fixture.dom.set_attribute(fill, "height", "60") {
            panic!("set height failed: {error}");
        }
        assert!(fixture.flush());
        assert_rect(
            fixture.bounds(fill),
            rect(0.0, 200.0, 720.0, 60.0),
            "percent width canvas",
        );
    }
}
