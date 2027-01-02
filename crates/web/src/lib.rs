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
//! - [`css`]: selector, stylesheet and declaration parsing into typed values.
//! - [`style`]: colours, computed styles, UA defaults and the cascade engine.
//! - [`layout`]: DOM-to-Taffy mapping, dirty tracking and viewport bounds.
//! - [`paint`]: the paint display list built from a flushed layout.

pub mod css;
pub mod dom;
pub mod layout;
pub mod paint;
pub mod style;

pub use crate::css::{
    Combinator, CompoundSelector, Declaration, ParsedDeclarations, ParsedStylesheet, Property, Selector, SelectorError,
    SelectorList, Specificity, StyleParseWarning, StyleRule, Value, parse_declarations, parse_selector_list,
    parse_stylesheet,
};
pub use crate::dom::{Dom, DomError, DomId, Node, NodeKind};
pub use crate::layout::{FixedWidthMeasure, LayoutEngine, Rect, TextMeasure, TextStyle};
pub use crate::paint::{PaintItem, PaintList, build as build_paint_list, hit_test};
pub use crate::style::{
    AddedRule, AlignItems, AlignSelf, BorderStyle, BoxSizing, ComputedStyle, Display, Edges, FlexDirection, FlexWrap,
    FontSizeValue, JustifyContent, LengthValue, LineHeight, Overflow, Position, ROOT_FONT_SIZE_PX, Rgba, RuleId,
    SizeValue, StyleEngine, TextAlign, Visibility, WhiteSpace, user_agent_style,
};
