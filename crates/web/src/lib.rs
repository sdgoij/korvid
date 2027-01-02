//! Host-side DOM/CSS/layout model for Korvid's compatibility layer.
//!
//! ADR 030 and `docs/dom-layer.md` place the retained DOM tree, selector
//! matching and the cascade, computed styles, Taffy layout and the paint
//! display list in this crate. It is pure Rust over its own types: no GPUI,
//! Slag, serde or JSON dependency. The bridge (`crates/korvid`) owns the JS
//! wrappers and typed mutation calls, and the renderer owns fonts and drawing;
//! both only read the types exported here. Modules:
//!
//! - [`dom`]: generational node arena, tree mutation rules and DOM errors.
//! - [`canvas`]: the per-canvas 2D display list and its intrinsic bitmap size.
//! - [`css`]: selector, stylesheet and declaration parsing into typed values.
//! - [`style`]: colours, computed styles, UA defaults and the cascade engine.
//! - [`layout`]: DOM-to-Taffy mapping, dirty tracking and viewport bounds.
//! - [`scroll`]: per-node scroll offsets, content extent and scroll classification.
//! - [`transform`]: axis-aligned 2D transform resolution for paint/bounds.
//! - [`text_edit`]: the multi-line plain-text edit model (selection, IME
//!   composition, visual line layout and caret/selection geometry).
//! - [`paint`]: the paint display list built from a flushed layout.

pub mod canvas;
pub mod css;
pub mod dom;
pub mod layout;
pub mod paint;
pub mod scroll;
pub mod style;
pub mod text_edit;
pub mod transform;

pub use crate::canvas::{CanvasOp, CanvasState, CanvasTextBaseline, PathOp};
pub use crate::css::{
    Combinator, CompoundSelector, Declaration, DeclarationValue, ParsedDeclarations, ParsedStylesheet, Property,
    PropertyName, Selector, SelectorError, SelectorList, Specificity, StyleParseWarning, StyleRule, Value,
    parse_declarations, parse_selector_list, parse_stylesheet,
};
pub use crate::dom::{Dom, DomError, DomId, Node, NodeKind};
pub use crate::layout::{FixedWidthMeasure, LayoutEngine, Rect, TextMeasure, TextStyle};
pub use crate::paint::{PaintItem, PaintList, build as build_paint_list, hit_test};
pub use crate::scroll::{
    ScrollMetrics, ScrollOffset, ScrollResult, ScrollState, ancestor_scroll_translation, content_box, content_size,
    effective_offset, metrics as scroll_metrics, padding_box, scroll_into_view, scroll_to, translated_bounds,
    wheel_scroll,
};
pub use crate::style::{
    AddedRule, AlignItems, AlignSelf, BorderStyle, BoxSizing, ComputedStyle, Display, Edges, FlexDirection, FlexWrap,
    FontSizeValue, JustifyContent, LengthValue, LineHeight, Overflow, Position, ROOT_FONT_SIZE_PX, Rgba, RuleId,
    SizeValue, StyleEngine, TextAlign, Transform, TransformOp, TransformOrigin, Visibility, WhiteSpace,
    user_agent_style,
};
pub use crate::text_edit::{
    TextEditModel, TextLayout, TextMovement, VisualLine, byte_to_utf16, snap_to_boundary, utf16_to_byte,
};
pub use crate::transform::{Affine2D, element_transform};
