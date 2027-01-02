//! Host side of the DOM/CSS compatibility layer (`"korvid/dom"`, ADR 030).
//!
//! One [`DomHost`] lives in `HostState` for each realm that opts in; the first
//! `dom*` bridge call creates it, so an app that never imports `"korvid/dom"`
//! pays nothing. It owns the `web::Dom` tree, the stylesheet cascade, the Taffy
//! layout engine and the text measure: a deterministic `web::FixedWidthMeasure`
//! headlessly, swapped for GPUI's text system by the `DomView` element when a
//! window renders (`crate::dom_view`). It also tracks the GPUI windows painting
//! the document and the focused node behind `document.activeElement`.
//!
//! **Repaint scheduling.** Successful mutations of the connected tree or its
//! styles bump `dirty_generation`; the bridge compares it around each call and
//! marks every registered window dirty in `HostState.dirty` (drained by
//! `process_effects_app`), while reads never bump it.
//!
//! Nodes cross the bridge as opaque string ids allocated by [`DomHost`]; the
//! id table is what turns a JS handle back into a `DomId`, so a fabricated or
//! stale handle is a named `NotFoundError` naming the handle, never a panic.
//! `web::DomId` fields stay private, so `korvid` cannot construct one.
//!
//! **Bridge envelope.** Every `dom*` bridge function returns a JSON string:
//! `{"ok": true, ...}` on success and
//! `{"ok": false, "error": {"name": "...", "message": "..."}}` on failure.
//! `name` is a DOM exception name (`HierarchyRequestError`, `NotFoundError`,
//! `WrongDocumentError`, `NotSupportedError`, `SyntaxError`, `RangeError`); the
//! `"korvid/dom"` module turns a `ok: false` reply into a thrown
//! `DOMException(message, name)`.
//!
//! **Stylesheets.** `<style>` elements drive the cascade like a browser: when
//! `stylesheet_dirty` is set, every connected `style` element's `text_content`
//! is concatenated in document order, parsed with `web::css::parse_stylesheet`
//! and installed with `StyleEngine::set_stylesheet`. Parse warnings are
//! dropped in phase 1 (no per-frame console noise).
//!
//! **Batching.** Every mutation applies to the `web::Dom` synchronously, so a
//! tree-rule violation (`HierarchyRequestError`) raises at the call. Style and
//! layout work is deferred: the next read (`bounds`, `computed_style`,
//! `paint_list`) refreshes the stylesheet and runs one layout pass for any
//! number of pending mutations; a second read with no mutation in between runs
//! none (`LayoutEngine::layout_passes()` counts them).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use serde_json::{Map, Value as Json, json};
use web::{
    AlignItems, AlignSelf, BorderStyle, BoxSizing, CanvasOp, CanvasState, CanvasTextBaseline, ComputedStyle, Display,
    Dom, DomError, DomId, Edges, FlexDirection, FlexWrap, JustifyContent, LayoutEngine, LengthValue, LineHeight,
    NodeKind, Overflow, PaintItem, PathOp, Position, Rgba, ScrollMetrics, ScrollState, SizeValue, StyleEngine,
    TextAlign, TextEditModel, TextLayout, TextMeasure, TextMovement, TextStyle, Visibility, WhiteSpace,
    build_paint_list, content_box, hit_test, parse_selector_list, parse_stylesheet,
};

/// Viewport used until `domSetViewport` is called (headless and pre-window).
const DEFAULT_VIEWPORT: (f32, f32) = (800.0, 600.0);

/// Maximum `ResizeObserver` delivery rounds a single GPUI frame runs before
/// logging a warning and leaving the remaining entries for the next frame. It
/// bounds a callback that keeps resizing an observed box every round.
pub(crate) const MAX_RESIZE_DELIVERY_ROUNDS: usize = 8;

/// Which box a `ResizeObserver` watches (`observe(target, { box })`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResizeBoxKind {
    ContentBox,
    BorderBox,
}

impl ResizeBoxKind {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "content-box" => Some(Self::ContentBox),
            "border-box" => Some(Self::BorderBox),
            _ => None,
        }
    }
}

/// The measured boxes of one observed node in CSS px.
///
/// `content_x`/`content_y` are the content box's offset from the node's border
/// box origin (the computed border widths plus paddings on the top/left edges);
/// `content_width`/`content_height` exclude borders and paddings;
/// `border_width`/`border_height` are the laid-out border box. A node without a
/// layout box (detached or `display: none`) measures as all zeros.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ResizeMetrics {
    content_x: f32,
    content_y: f32,
    content_width: f32,
    content_height: f32,
    border_width: f32,
    border_height: f32,
}

impl ResizeMetrics {
    const ZERO: Self = Self {
        content_x: 0.0,
        content_y: 0.0,
        content_width: 0.0,
        content_height: 0.0,
        border_width: 0.0,
        border_height: 0.0,
    };

    /// The `(width, height)` of the box the watch observes; change detection
    /// compares only this pair, so a content-box watch does not fire when only
    /// a border width changes and a border-box watch does not fire when only
    /// padding changes.
    fn observed_size(&self, kind: ResizeBoxKind) -> (f32, f32) {
        match kind {
            ResizeBoxKind::ContentBox => (self.content_width, self.content_height),
            ResizeBoxKind::BorderBox => (self.border_width, self.border_height),
        }
    }
}

/// One JS observer's registration on a node: the watched box and the selected
/// box size at its last reported entry (`None` until the first observation is
/// delivered).
#[derive(Debug, Clone, Copy, PartialEq)]
struct ResizeWatch {
    box_kind: ResizeBoxKind,
    last: Option<(f32, f32)>,
}

/// Every JS observer watching one node.
#[derive(Debug, Default)]
struct ResizeObservation {
    watchers: BTreeMap<u64, ResizeWatch>,
}

/// A queued `ResizeObserver` entry. At most one entry per `(observer, target)`
/// is kept, holding the latest sizes measured by the most recent flush.
#[derive(Debug, Clone, Copy)]
struct PendingResize {
    observer: u64,
    target: DomId,
    metrics: ResizeMetrics,
}

/// A failed bridge operation: the DOM exception name plus a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DomHostError {
    pub(crate) name: &'static str,
    pub(crate) message: String,
}

impl DomHostError {
    fn new(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            name,
            message: message.into(),
        }
    }

    fn dom(error: DomError) -> Self {
        let name = match error {
            DomError::NotFound => "NotFoundError",
            DomError::HierarchyRequest => "HierarchyRequestError",
            DomError::WrongDocument => "WrongDocumentError",
            DomError::NotSupported => "NotSupportedError",
        };
        Self::new(name, error.to_string())
    }

    fn unknown_handle(handle: &str) -> Self {
        Self::new("NotFoundError", format!("unknown node handle `{handle}`"))
    }

    fn selector(error: web::SelectorError) -> Self {
        Self::new("SyntaxError", error.to_string())
    }
}

pub(crate) type DomHostResult = Result<Json, DomHostError>;

/// The editing state of one focused editable element (`<textarea>` or a
/// `contenteditable` editing host): the element and the model that owns its
/// text, selection and IME composition range. The host owns the model; JS owns
/// the DOM mutation and the `beforeinput`/`input` events (ADR 030 phase 3
/// slice 2).
struct DomEditor {
    node: DomId,
    model: TextEditModel,
}

/// A snapshot of the attached editor for the GPUI input entity.
pub(crate) struct DomEditorState {
    pub(crate) text: String,
    pub(crate) selection: Range<usize>,
    pub(crate) reversed: bool,
    pub(crate) marked: Option<Range<usize>>,
    pub(crate) length: usize,
}

/// The attached editor's model laid out against its element's content box,
/// with coordinates relative to the DOM viewport.
pub(crate) struct DomEditorGeometry {
    pub(crate) text: String,
    pub(crate) content: web::Rect,
    pub(crate) layout: TextLayout,
    pub(crate) color: Rgba,
}

/// The painting data for the attached editor's selection, IME composition and
/// caret, in DOM viewport coordinates. The prototype assumes the editing
/// element and its ancestors are untransformed: the content box is the
/// laid-out box shifted by ancestor scroll offsets only.
pub(crate) struct EditorOverlay {
    pub(crate) content: web::Rect,
    pub(crate) selection: Vec<web::Rect>,
    pub(crate) marked: Vec<web::Rect>,
    /// `(x, y, height)` of the caret.
    pub(crate) caret: (f32, f32, f32),
    pub(crate) color: Rgba,
}

/// One painted DOM frame: the display list plus the editor overlay.
#[derive(Default)]
pub(crate) struct DomFrame {
    pub(crate) paint: web::PaintList,
    pub(crate) editor: Option<EditorOverlay>,
}

/// What the host applied to the model before the JS `beforeinput`/`input`
/// round trip, and what to restore when `beforeinput` prevented the edit.
pub(crate) struct EditorEditSnapshot {
    pub(crate) handle: String,
    pub(crate) text: String,
    pub(crate) input_type: String,
    pub(crate) data: Option<String>,
    pub(crate) selection: (usize, usize),
    pub(crate) previous: TextEditModel,
}

/// Per-realm DOM host state (ADR 030, `docs/dom-layer.md` task 2).
pub(crate) struct DomHost {
    dom: Dom,
    styles: StyleEngine,
    layout: LayoutEngine,
    scroll: ScrollState,
    canvas: CanvasState,
    measure: Box<dyn TextMeasure>,
    gpui_measure: bool,
    viewport: (f32, f32),
    stylesheet_dirty: bool,
    next_js_id: u64,
    js_ids: HashMap<DomId, String>,
    dom_ids: HashMap<String, DomId>,
    /// GPUI windows that have rendered this document's root element; a
    /// connected-tree mutation marks each of them dirty for repaint.
    windows: BTreeSet<u64>,
    /// The DOM node receiving key events (`document.activeElement`); `None`
    /// falls back to the document's `<body>`.
    focused: Option<DomId>,
    /// Bumped on every successful mutation of the connected tree or its
    /// styles so the bridge can tell mutations from reads and schedule a
    /// repaint.
    dirty_generation: u64,
    /// Number of [`DomHost::prepare_paint`] calls (one per GPUI `DomView`
    /// prepaint); tests assert that a DOM window repainted after an event.
    paint_count: u64,
    /// `ResizeObserver` watches per observed node (BTreeMap so entries are
    /// collected and reported in a deterministic order).
    resize_observations: BTreeMap<DomId, ResizeObservation>,
    /// Queued resize entries, one per `(observer, target)` with the latest size.
    pending_resizes: Vec<PendingResize>,
    /// The viewport the JS `MediaQueryList`s were last evaluated against; `None`
    /// until the first `window.matchMedia` call raises `domMediaQueryWatch`.
    /// The prepaint path calls back into JS only while this stamp differs from
    /// the window viewport, so a window that never uses `matchMedia` calls into
    /// JS for media queries never.
    media_query_viewport: Option<(f32, f32)>,
    /// The editing model attached to the focused editable element.
    editor: Option<DomEditor>,
}

impl DomHost {
    pub(crate) fn new() -> Self {
        let dom = Dom::new();
        let mut layout = LayoutEngine::new();
        layout.set_viewport(DEFAULT_VIEWPORT.0, DEFAULT_VIEWPORT.1);
        let mut host = Self {
            dom,
            styles: StyleEngine::new(),
            layout,
            scroll: ScrollState::new(),
            canvas: CanvasState::new(),
            measure: Box::new(web::FixedWidthMeasure::default()),
            gpui_measure: false,
            viewport: DEFAULT_VIEWPORT,
            stylesheet_dirty: false,
            next_js_id: 1,
            js_ids: HashMap::new(),
            dom_ids: HashMap::new(),
            windows: BTreeSet::new(),
            focused: None,
            dirty_generation: 0,
            paint_count: 0,
            resize_observations: BTreeMap::new(),
            pending_resizes: Vec::new(),
            media_query_viewport: None,
            editor: None,
        };
        let document = host.dom.document();
        host.register(document);
        host
    }

    /// Counter bumped by every mutation that changes the connected tree or its
    /// styles (reads never bump it).
    pub(crate) fn dirty_generation(&self) -> u64 {
        self.dirty_generation
    }

    /// Number of display lists built for painting so far.
    #[cfg(test)]
    pub(crate) fn paint_count(&self) -> u64 {
        self.paint_count
    }

    fn mark_changed(&mut self) {
        self.dirty_generation = self.dirty_generation.saturating_add(1);
    }

    /// The GPUI windows that rendered this document's root element.
    pub(crate) fn window_ids(&self) -> Vec<u64> {
        self.windows.iter().copied().collect()
    }

    pub(crate) fn register_window(&mut self, window_id: u64) {
        self.windows.insert(window_id);
    }

    pub(crate) fn unregister_window(&mut self, window_id: u64) {
        self.windows.remove(&window_id);
    }

    pub(crate) fn has_gpui_measure(&self) -> bool {
        self.gpui_measure
    }

    /// Replaces the fixed-width measure with the GPUI text system's metrics
    /// and marks the layout stale. Headless hosts never call this, so their
    /// metrics stay deterministic.
    pub(crate) fn use_gpui_text_system(&mut self, text_system: Arc<gpui::TextSystem>) {
        if self.gpui_measure {
            return;
        }
        self.measure = Box::new(crate::dom_view::GpuiTextMeasure::new(text_system));
        self.gpui_measure = true;
        self.layout.mark_dirty(self.dom.document());
    }

    /// Sets the viewport from the GPUI element's bounds. A change marks the
    /// layout stale (the element flushes right after); it is not a JS
    /// mutation, so it does not bump the dirty generation.
    pub(crate) fn set_window_viewport(&mut self, width: f32, height: f32) {
        if self.viewport != (width, height) {
            self.viewport = (width, height);
            self.layout.set_viewport(width, height);
        }
    }

    /// Flushes styles and layout and returns the display list for painting
    /// plus the attached editor's caret/selection overlay.
    pub(crate) fn prepare_paint(&mut self) -> DomFrame {
        self.paint_count = self.paint_count.saturating_add(1);
        let _ = self.flush_style_and_layout();
        self.prune_editor();
        let document = self.dom.document();
        let paint = build_paint_list(
            &self.dom,
            &mut self.styles,
            &self.layout,
            &self.scroll,
            &self.canvas,
            document,
        );
        let editor = self.editor_overlay();
        DomFrame { paint, editor }
    }

    /// Flushes styles and layout and returns the topmost element at `(x, y)`.
    pub(crate) fn hit_element(&mut self, x: f32, y: f32) -> Option<DomId> {
        let _ = self.flush_style_and_layout();
        let document = self.dom.document();
        hit_test(&self.dom, &mut self.styles, &self.layout, &self.scroll, document, x, y)
    }

    /// The one place styles and layout are flushed: refreshes `<style>` sheets,
    /// runs a layout pass when anything is dirty and collects `ResizeObserver`
    /// size changes from the resulting layout. Returns whether a layout pass
    /// ran. Nothing is collected when no node is observed.
    fn flush_style_and_layout(&mut self) -> bool {
        self.refresh_stylesheets();
        let ran = self.layout.flush(&self.dom, &mut self.styles, self.measure.as_mut());
        self.collect_resize_entries();
        ran
    }

    /// Measures the border and content boxes of an observed node. A node
    /// without a layout box (`display: none`, detached) measures as zero-size.
    fn resize_metrics(&mut self, node: DomId) -> ResizeMetrics {
        let Some(border) = self.layout.bounds(&self.dom, node) else {
            return ResizeMetrics::ZERO;
        };
        let Some(style) = self.styles.computed(&self.dom, node) else {
            return ResizeMetrics::ZERO;
        };
        let content = content_box(border, style);
        ResizeMetrics {
            content_x: content.x - border.x,
            content_y: content.y - border.y,
            content_width: content.width,
            content_height: content.height,
            border_width: border.width.max(0.0),
            border_height: border.height.max(0.0),
        }
    }

    /// Compares each observed node's current box sizes with every watcher's
    /// last reported size. A changed size (or a watcher's first observation)
    /// queues one pending entry per `(observer, target)` holding the latest
    /// measured sizes; a later flush before delivery replaces that entry rather
    /// than appending a second one.
    fn collect_resize_entries(&mut self) {
        if self.resize_observations.is_empty() {
            return;
        }
        let nodes: Vec<DomId> = self.resize_observations.keys().copied().collect();
        let mut measured = Vec::with_capacity(nodes.len());
        for node in nodes {
            let metrics = self.resize_metrics(node);
            measured.push((node, metrics));
        }
        let mut changed: Vec<(u64, DomId, ResizeMetrics)> = Vec::new();
        for (node, metrics) in measured {
            let Some(observation) = self.resize_observations.get_mut(&node) else {
                continue;
            };
            for (&observer, watch) in observation.watchers.iter_mut() {
                let current = metrics.observed_size(watch.box_kind);
                if watch.last == Some(current) {
                    continue;
                }
                watch.last = Some(current);
                changed.push((observer, node, metrics));
            }
        }
        for (observer, target, metrics) in changed {
            if let Some(entry) = self
                .pending_resizes
                .iter_mut()
                .find(|entry| entry.observer == observer && entry.target == target)
            {
                entry.metrics = metrics;
            } else {
                self.pending_resizes.push(PendingResize {
                    observer,
                    target,
                    metrics,
                });
            }
        }
    }

    /// `domResizeObserve(node, observerId, box)`: registers `observerId` watching
    /// the element's content box (`"content-box"`, default) or border box.
    /// Re-observing the same target replaces the watch and resets its last
    /// reported size, so the next flush queues an initial entry.
    pub(crate) fn resize_observe(&mut self, node: &str, observer: u64, box_kind: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        if !matches!(self.dom.kind(id), Some(NodeKind::Element { .. })) {
            return Err(DomHostError::new(
                "NotSupportedError",
                "ResizeObserver can only observe elements",
            ));
        }
        let Some(kind) = ResizeBoxKind::parse(box_kind) else {
            return Err(DomHostError::new(
                "TypeError",
                format!("unsupported ResizeObserver box `{box_kind}`"),
            ));
        };
        self.resize_observations.entry(id).or_default().watchers.insert(
            observer,
            ResizeWatch {
                box_kind: kind,
                last: None,
            },
        );
        self.pending_resizes
            .retain(|entry| !(entry.observer == observer && entry.target == id));
        // A GPUI window drives delivery from prepaint (`__korvid_dom_deliver_resize`),
        // so the module suppresses its microtask drain once it learns the host
        // is window-backed; headless stays microtask-driven.
        let host_driven = self.gpui_measure || !self.windows.is_empty();
        Ok(json!({ "hostDriven": host_driven }))
    }

    /// `domResizeUnobserve(node, observerId)`: drops one observer's watch on a
    /// node and any pending entry for that pair.
    pub(crate) fn resize_unobserve(&mut self, node: &str, observer: u64) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        self.drop_resize_watch(id, observer);
        Ok(json!({}))
    }

    fn drop_resize_watch(&mut self, node: DomId, observer: u64) {
        let empty = match self.resize_observations.get_mut(&node) {
            Some(observation) => {
                observation.watchers.remove(&observer);
                observation.watchers.is_empty()
            }
            None => false,
        };
        if empty {
            self.resize_observations.remove(&node);
        }
        self.pending_resizes
            .retain(|entry| !(entry.observer == observer && entry.target == node));
    }

    /// `domResizeClear(observerId)`: `disconnect()` drops every watch of one
    /// observer and its pending entries.
    pub(crate) fn resize_clear(&mut self, observer: u64) -> DomHostResult {
        self.resize_observations.retain(|_, observation| {
            observation.watchers.remove(&observer);
            !observation.watchers.is_empty()
        });
        self.pending_resizes.retain(|entry| entry.observer != observer);
        Ok(json!({}))
    }

    /// `domResizeTake()`: flushes styles/layout (so a plain microtask after a
    /// mutation sees current sizes), collects size changes and returns and
    /// clears the pending entries: one per `(observer, target)` with the latest
    /// sizes. `contentRect.x`/`y` are the content box's offset from the
    /// element's border box origin; `width`/`height` and the `contentBoxSize`
    /// entry exclude borders and paddings; `borderBoxSize` is the laid-out
    /// border box.
    pub(crate) fn resize_take(&mut self) -> DomHostResult {
        if self.resize_observations.is_empty() && self.pending_resizes.is_empty() {
            return Ok(json!({ "entries": [] }));
        }
        let _ = self.flush_style_and_layout();
        // A clean flush still reports watches that have not had a first entry
        // (a just-registered observation has no last size to compare).
        self.collect_resize_entries();
        let pending = std::mem::take(&mut self.pending_resizes);
        let mut entries = Vec::with_capacity(pending.len());
        for entry in pending {
            let target = self.require_js_id(entry.target)?;
            let metrics = entry.metrics;
            entries.push(json!({
                "observer": entry.observer,
                "target": target,
                "contentRect": {
                    "x": metrics.content_x,
                    "y": metrics.content_y,
                    "width": metrics.content_width,
                    "height": metrics.content_height,
                },
                "borderBoxSize": {
                    "inlineSize": metrics.border_width,
                    "blockSize": metrics.border_height,
                },
                "contentBoxSize": {
                    "inlineSize": metrics.content_width,
                    "blockSize": metrics.content_height,
                },
            }));
        }
        Ok(json!({ "entries": entries }))
    }

    /// Whether a resize entry is waiting for delivery (checked by the GPUI
    /// prepaint loop).
    pub(crate) fn has_pending_resize_entries(&self) -> bool {
        !self.pending_resizes.is_empty()
    }

    /// The focused element, falling back to `<body>` when the focused node was
    /// removed or the document has no focus yet.
    pub(crate) fn active_element_id(&mut self) -> Option<DomId> {
        if let Some(id) = self.focused {
            if self.dom.node(id).is_some() && self.dom.is_connected(id) {
                return Some(id);
            }
            self.focused = None;
        }
        self.dom
            .elements_by_tag("body")
            .into_iter()
            .find(|&node| self.dom.is_connected(node))
    }

    /// Allocates (or returns) the opaque JS id for a node in this host.
    fn register(&mut self, id: DomId) -> String {
        if let Some(existing) = self.js_ids.get(&id) {
            return existing.clone();
        }
        let handle = format!("n{}", self.next_js_id);
        self.next_js_id = self.next_js_id.saturating_add(1);
        self.js_ids.insert(id, handle.clone());
        self.dom_ids.insert(handle.clone(), id);
        handle
    }

    fn id_to_js(&self, id: DomId) -> Option<String> {
        self.js_ids.get(&id).cloned()
    }

    /// The JS handle for a host node, when it has one in this realm.
    pub(crate) fn handle_for(&self, id: DomId) -> Option<String> {
        self.id_to_js(id)
    }

    fn require_js_id(&self, id: DomId) -> Result<String, DomHostError> {
        self.id_to_js(id)
            .ok_or_else(|| DomHostError::new("NotFoundError", "node has no handle in this realm"))
    }

    fn js_to_id(&self, handle: &str) -> Result<DomId, DomHostError> {
        self.dom_ids
            .get(handle)
            .copied()
            .ok_or_else(|| DomHostError::unknown_handle(handle))
    }

    fn ids_json(&self, ids: &[DomId]) -> Result<Json, DomHostError> {
        let mut out = Vec::with_capacity(ids.len());
        for &id in ids {
            out.push(Json::String(self.require_js_id(id)?));
        }
        Ok(Json::Array(out))
    }

    fn is_style_element(&self, node: DomId) -> bool {
        self.dom.tag_name(node) == Some("style")
    }

    fn subtree_has_style(&self, node: DomId) -> bool {
        self.is_style_element(node)
            || self
                .dom
                .descendants(node)
                .into_iter()
                .any(|child| self.is_style_element(child))
    }

    fn has_style_ancestor(&self, node: DomId) -> bool {
        let mut current = self.dom.parent(node);
        while let Some(id) = current {
            if self.is_style_element(id) {
                return true;
            }
            current = self.dom.parent(id);
        }
        false
    }

    /// Whether a mutation of `node` (itself, its subtree or inside it) can
    /// change the concatenated `<style>` text.
    fn involves_style(&self, node: DomId) -> bool {
        self.subtree_has_style(node) || self.has_style_ancestor(node)
    }

    fn mark_style_and_layout_dirty(&mut self, node: DomId) {
        self.styles.mark_dirty(node);
        self.layout.mark_dirty(node);
    }

    /// Rebuilds the author stylesheet when a `<style>` element was connected,
    /// removed or changed. Parse warnings are dropped in phase 1.
    fn refresh_stylesheets(&mut self) {
        if !self.stylesheet_dirty {
            return;
        }
        let mut css = String::new();
        for style in self.dom.elements_by_tag("style") {
            if let Some(text) = self.dom.text_content(style) {
                css.push_str(&text);
                css.push('\n');
            }
        }
        let sheet = parse_stylesheet(&css);
        self.styles.set_stylesheet(sheet);
        self.stylesheet_dirty = false;
    }

    pub(crate) fn document(&self) -> DomHostResult {
        let id = self.dom.document();
        Ok(json!({ "id": self.require_js_id(id)? }))
    }

    pub(crate) fn create_element(&mut self, tag: &str) -> DomHostResult {
        let id = self.dom.create_element(tag);
        let handle = self.register(id);
        self.layout.mark_dirty(self.dom.document());
        Ok(json!({ "id": handle }))
    }

    /// `domCreateElementNS(tag, namespace | null)`: creates an element with an
    /// explicit namespace recorded for `Element.namespaceURI` (the tag is
    /// lowercased like `createElement`; SVG/MathML names are plain boxes).
    pub(crate) fn create_element_ns(&mut self, tag: &str, namespace: Option<&str>) -> DomHostResult {
        let id = self.dom.create_element_ns(tag, namespace);
        let handle = self.register(id);
        self.layout.mark_dirty(self.dom.document());
        Ok(json!({ "id": handle }))
    }

    /// `domCreateDocumentFragment()`: creates an empty detached fragment.
    /// Fragments never enter layout, so no layout dirtiness is marked.
    pub(crate) fn create_document_fragment(&mut self) -> DomHostResult {
        let id = self.dom.create_document_fragment();
        let handle = self.register(id);
        Ok(json!({ "id": handle }))
    }

    pub(crate) fn create_text(&mut self, data: &str) -> DomHostResult {
        let id = self.dom.create_text(data);
        let handle = self.register(id);
        self.layout.mark_dirty(self.dom.document());
        Ok(json!({ "id": handle }))
    }

    pub(crate) fn create_comment(&mut self, data: &str) -> DomHostResult {
        let id = self.dom.create_comment(data);
        let handle = self.register(id);
        self.layout.mark_dirty(self.dom.document());
        Ok(json!({ "id": handle }))
    }

    pub(crate) fn append_child(&mut self, parent: &str, child: &str) -> DomHostResult {
        let parent_id = self.js_to_id(parent)?;
        let child_id = self.js_to_id(child)?;
        let style_dirty = self.involves_style(parent_id) || self.involves_style(child_id);
        let result = self.dom.append_child(parent_id, child_id).map_err(DomHostError::dom)?;
        self.styles.mark_dirty(child_id);
        self.layout.mark_dirty(child_id);
        self.layout.mark_dirty(parent_id);
        if style_dirty {
            self.stylesheet_dirty = true;
        }
        self.mark_changed();
        Ok(json!({ "id": self.require_js_id(result)? }))
    }

    pub(crate) fn insert_before(&mut self, parent: &str, node: &str, reference: Option<&str>) -> DomHostResult {
        let parent_id = self.js_to_id(parent)?;
        let node_id = self.js_to_id(node)?;
        let reference_id = match reference {
            Some(handle) => Some(self.js_to_id(handle)?),
            None => None,
        };
        let style_dirty = self.involves_style(parent_id)
            || self.involves_style(node_id)
            || reference_id.is_some_and(|reference| self.involves_style(reference));
        let result = self
            .dom
            .insert_before(parent_id, node_id, reference_id)
            .map_err(DomHostError::dom)?;
        self.styles.mark_dirty(node_id);
        self.layout.mark_dirty(node_id);
        self.layout.mark_dirty(parent_id);
        if style_dirty {
            self.stylesheet_dirty = true;
        }
        self.mark_changed();
        Ok(json!({ "id": self.require_js_id(result)? }))
    }

    pub(crate) fn remove_child(&mut self, parent: &str, child: &str) -> DomHostResult {
        let parent_id = self.js_to_id(parent)?;
        let child_id = self.js_to_id(child)?;
        let style_dirty = self.involves_style(parent_id) || self.involves_style(child_id);
        let result = self.dom.remove_child(parent_id, child_id).map_err(DomHostError::dom)?;
        self.forget_disconnected_canvas(child_id);
        self.styles.mark_dirty(child_id);
        self.layout.mark_dirty(child_id);
        self.layout.mark_dirty(parent_id);
        if style_dirty {
            self.stylesheet_dirty = true;
        }
        self.mark_changed();
        Ok(json!({ "id": self.require_js_id(result)? }))
    }

    pub(crate) fn replace_child(&mut self, parent: &str, new_child: &str, old_child: &str) -> DomHostResult {
        let parent_id = self.js_to_id(parent)?;
        let new_id = self.js_to_id(new_child)?;
        let old_id = self.js_to_id(old_child)?;
        let style_dirty = self.involves_style(parent_id) || self.involves_style(new_id) || self.involves_style(old_id);
        let result = self
            .dom
            .replace_child(parent_id, new_id, old_id)
            .map_err(DomHostError::dom)?;
        self.forget_disconnected_canvas(old_id);
        self.styles.mark_dirty(new_id);
        self.styles.mark_dirty(old_id);
        self.layout.mark_dirty(new_id);
        self.layout.mark_dirty(old_id);
        self.layout.mark_dirty(parent_id);
        if style_dirty {
            self.stylesheet_dirty = true;
        }
        self.mark_changed();
        Ok(json!({ "id": self.require_js_id(result)? }))
    }

    pub(crate) fn remove(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let parent = self.dom.parent(id);
        let style_dirty = self.involves_style(id);
        self.dom.remove(id).map_err(DomHostError::dom)?;
        self.forget_disconnected_canvas(id);
        self.styles.mark_dirty(id);
        self.layout.mark_dirty(id);
        if let Some(parent) = parent {
            self.layout.mark_dirty(parent);
        }
        if style_dirty {
            self.stylesheet_dirty = true;
        }
        self.mark_changed();
        Ok(json!({}))
    }

    pub(crate) fn set_attribute(&mut self, node: &str, name: &str, value: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        self.dom.set_attribute(id, name, value).map_err(DomHostError::dom)?;
        self.forget_canvas_bitmap(id, name);
        if self.involves_style(id) {
            self.stylesheet_dirty = true;
        }
        self.mark_style_and_layout_dirty(id);
        self.mark_changed();
        Ok(json!({}))
    }

    pub(crate) fn remove_attribute(&mut self, node: &str, name: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        self.dom.remove_attribute(id, name).map_err(DomHostError::dom)?;
        self.forget_canvas_bitmap(id, name);
        if self.involves_style(id) {
            self.stylesheet_dirty = true;
        }
        self.mark_style_and_layout_dirty(id);
        self.mark_changed();
        Ok(json!({}))
    }

    pub(crate) fn get_attribute(&self, node: &str, name: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let value = match self.dom.get_attribute(id, name) {
            Some(value) => Json::String(value.to_owned()),
            None => Json::Null,
        };
        Ok(json!({ "value": value }))
    }

    pub(crate) fn attribute_names(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let node_ref = self
            .dom
            .node(id)
            .ok_or_else(|| DomHostError::new("NotFoundError", "node has no handle in this realm"))?;
        let names: Vec<Json> = node_ref
            .attributes()
            .iter()
            .map(|(name, _)| Json::String(name.clone()))
            .collect();
        Ok(json!({ "names": names }))
    }

    pub(crate) fn set_text_data(&mut self, node: &str, data: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        self.dom.set_text_data(id, data).map_err(DomHostError::dom)?;
        if self.involves_style(id) {
            self.stylesheet_dirty = true;
        }
        self.mark_style_and_layout_dirty(id);
        self.mark_changed();
        Ok(json!({}))
    }

    pub(crate) fn get_text_content(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let text = match self.dom.text_content(id) {
            Some(text) => Json::String(text),
            None => Json::Null,
        };
        Ok(json!({ "value": text }))
    }

    /// `Node.textContent` setter: an element's children are replaced by one
    /// text node (or removed when `text` is empty) and the created text node's
    /// handle is returned as `textId` (null when none was created or the node
    /// is not an element); text and comment nodes get their data replaced; the
    /// document node rejects the assignment.
    pub(crate) fn set_text_content(&mut self, node: &str, text: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let kind = self
            .dom
            .kind(id)
            .cloned()
            .ok_or_else(|| DomHostError::unknown_handle(node))?;
        let style_dirty = self.involves_style(id);
        let mut created_text: Option<DomId> = None;
        match kind {
            NodeKind::Text { .. } | NodeKind::Comment { .. } => {
                self.dom.set_text_data(id, text).map_err(DomHostError::dom)?;
            }
            NodeKind::Element { .. } | NodeKind::DocumentFragment => {
                let children: Vec<DomId> = self.dom.children(id).to_vec();
                for child in children {
                    self.dom.remove_child(id, child).map_err(DomHostError::dom)?;
                    self.forget_disconnected_canvas(child);
                    self.styles.mark_dirty(child);
                    self.layout.mark_dirty(child);
                }
                if !text.is_empty() {
                    let text_id = self.dom.create_text(text);
                    self.register(text_id);
                    self.dom.append_child(id, text_id).map_err(DomHostError::dom)?;
                    self.styles.mark_dirty(text_id);
                    self.layout.mark_dirty(text_id);
                    self.layout.mark_dirty(id);
                    created_text = Some(text_id);
                }
            }
            NodeKind::Document => {
                return Err(DomHostError::new(
                    "NotSupportedError",
                    "the document node does not accept textContent",
                ));
            }
        }
        if style_dirty {
            self.stylesheet_dirty = true;
        }
        self.mark_style_and_layout_dirty(id);
        self.mark_changed();
        let text_id = match created_text {
            Some(text_id) => Json::String(self.require_js_id(text_id)?),
            None => Json::Null,
        };
        Ok(json!({ "textId": text_id }))
    }

    pub(crate) fn parent(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let parent = match self.dom.parent(id) {
            Some(parent) => Json::String(self.require_js_id(parent)?),
            None => Json::Null,
        };
        Ok(json!({ "id": parent }))
    }

    pub(crate) fn child_nodes(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let children: Vec<DomId> = self.dom.children(id).to_vec();
        Ok(json!({ "ids": self.ids_json(&children)? }))
    }

    pub(crate) fn children(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let children: Vec<DomId> = self
            .dom
            .children(id)
            .iter()
            .copied()
            .filter(|&child| matches!(self.dom.kind(child), Some(NodeKind::Element { .. })))
            .collect();
        Ok(json!({ "ids": self.ids_json(&children)? }))
    }

    pub(crate) fn kind(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let node_ref = self.dom.node(id).ok_or_else(|| DomHostError::unknown_handle(node))?;
        let (kind, tag) = match node_ref.kind() {
            NodeKind::Document => ("document", Json::Null),
            NodeKind::Element { tag } => ("element", Json::String(tag.clone())),
            NodeKind::Text { .. } => ("text", Json::Null),
            NodeKind::Comment { .. } => ("comment", Json::Null),
            NodeKind::DocumentFragment => ("fragment", Json::Null),
        };
        let namespace = match node_ref.namespace_uri() {
            Some(uri) => Json::String(uri.to_owned()),
            None => Json::Null,
        };
        Ok(json!({ "kind": kind, "tag": tag, "namespace": namespace }))
    }

    pub(crate) fn is_connected(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        Ok(json!({ "connected": self.dom.is_connected(id) }))
    }

    pub(crate) fn find_by_id(&self, id: &str) -> DomHostResult {
        let found = match self.dom.find_by_id(id) {
            Some(node) => Json::String(self.require_js_id(node)?),
            None => Json::Null,
        };
        Ok(json!({ "id": found }))
    }

    /// `domFindByIdIn(root, id)`: first matching descendant element of `root`
    /// (used by `DocumentFragment.getElementById`).
    pub(crate) fn find_by_id_in(&self, root: &str, id: &str) -> DomHostResult {
        let root_id = self.js_to_id(root)?;
        let found = match self.dom.find_by_id_in(root_id, id) {
            Some(node) => Json::String(self.require_js_id(node)?),
            None => Json::Null,
        };
        Ok(json!({ "id": found }))
    }

    pub(crate) fn query_selector(&self, root: &str, selector: &str) -> DomHostResult {
        let root_id = self.js_to_id(root)?;
        let list = parse_selector_list(selector).map_err(DomHostError::selector)?;
        let found = self
            .dom
            .descendants(root_id)
            .into_iter()
            .find(|&node| list.matches(&self.dom, node));
        let id = match found {
            Some(node) => Json::String(self.require_js_id(node)?),
            None => Json::Null,
        };
        Ok(json!({ "id": id }))
    }

    pub(crate) fn query_selector_all(&self, root: &str, selector: &str) -> DomHostResult {
        let root_id = self.js_to_id(root)?;
        let list = parse_selector_list(selector).map_err(DomHostError::selector)?;
        let matches: Vec<DomId> = self
            .dom
            .descendants(root_id)
            .into_iter()
            .filter(|&node| list.matches(&self.dom, node))
            .collect();
        Ok(json!({ "ids": self.ids_json(&matches)? }))
    }

    pub(crate) fn matches(&self, node: &str, selector: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        let list = parse_selector_list(selector).map_err(DomHostError::selector)?;
        Ok(json!({ "matches": list.matches(&self.dom, id) }))
    }

    pub(crate) fn elements_by_tag(&self, root: &str, tag: &str) -> DomHostResult {
        let root_id = self.js_to_id(root)?;
        let wanted = tag.to_ascii_lowercase();
        let matches: Vec<DomId> = self
            .dom
            .descendants(root_id)
            .into_iter()
            .filter(|&node| match self.dom.kind(node) {
                Some(NodeKind::Element { tag: node_tag }) => wanted == "*" || *node_tag == wanted,
                _ => false,
            })
            .collect();
        Ok(json!({ "ids": self.ids_json(&matches)? }))
    }

    pub(crate) fn set_viewport(&mut self, width: f32, height: f32) -> DomHostResult {
        if !width.is_finite() || !height.is_finite() || width < 0.0 || height < 0.0 {
            return Err(DomHostError::new(
                "RangeError",
                "viewport width and height must be non-negative finite numbers",
            ));
        }
        self.viewport = (width, height);
        self.layout.set_viewport(width, height);
        self.mark_changed();
        Ok(json!({}))
    }

    pub(crate) fn viewport(&self) -> DomHostResult {
        Ok(json!({ "width": self.viewport.0, "height": self.viewport.1 }))
    }

    /// `domMediaQueryWatch()`: JS created its first `MediaQueryList` and now
    /// expects `__korvid_dom_sync_media_queries` when the viewport changes.
    /// Stamps the viewport that list was evaluated against at creation.
    pub(crate) fn watch_media_queries(&mut self) -> DomHostResult {
        self.media_query_viewport = Some(self.viewport);
        Ok(json!({}))
    }

    /// The viewport JS media query lists must be re-evaluated against, once
    /// per change: `None` while no `MediaQueryList` exists or the viewport is
    /// the one JS last evaluated against. Consuming the change keeps a repaint
    /// with an unchanged viewport from calling into JS.
    pub(crate) fn take_media_query_change(&mut self) -> Option<(f32, f32)> {
        let evaluated = self.media_query_viewport?;
        if evaluated == self.viewport {
            return None;
        }
        self.media_query_viewport = Some(self.viewport);
        Some(self.viewport)
    }

    pub(crate) fn flush_layout(&mut self) -> DomHostResult {
        let ran = self.flush_style_and_layout();
        Ok(json!({ "ran": ran }))
    }

    pub(crate) fn bounds(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        let _ = self.flush_style_and_layout();
        // `getBoundingClientRect` reflects ancestor scroll offsets, matching
        // what paint draws; `layoutBounds` keeps the un-scrolled layout box
        // behind `offsetLeft`/`offsetTop`.
        let bounds = match web::translated_bounds(&self.dom, &mut self.styles, &self.layout, &self.scroll, id) {
            Some(rect) => json!({
                "x": rect.x,
                "y": rect.y,
                "width": rect.width,
                "height": rect.height,
            }),
            None => Json::Null,
        };
        Ok(json!({ "bounds": bounds }))
    }

    /// `domLayoutBounds(node)`: the un-scrolled layout border box (the box
    /// `offsetLeft`/`offsetTop` read; they are viewport-relative in phase 2,
    /// with no `offsetParent`).
    pub(crate) fn layout_bounds(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        let _ = self.flush_style_and_layout();
        let bounds = match self.layout.bounds(&self.dom, id) {
            Some(rect) => json!({
                "x": rect.x,
                "y": rect.y,
                "width": rect.width,
                "height": rect.height,
            }),
            None => Json::Null,
        };
        Ok(json!({ "bounds": bounds }))
    }

    /// `domScrollTo(node, left, top)`: clamps `(left, top)` to the node's
    /// scrollable range (per axis, with `overflow: visible` axes pinned at 0)
    /// and stores the result. A change bumps the dirty generation so DOM
    /// windows repaint.
    pub(crate) fn scroll_to(&mut self, node: &str, left: f32, top: f32) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        let _ = self.flush_style_and_layout();
        let result = web::scroll_to(
            &self.dom,
            &mut self.styles,
            &self.layout,
            &mut self.scroll,
            id,
            left,
            top,
        );
        let Some(result) = result else {
            return Ok(json!({ "changed": false, "scrollLeft": 0.0, "scrollTop": 0.0 }));
        };
        if result.changed {
            self.mark_changed();
        }
        Ok(json!({
            "changed": result.changed,
            "scrollLeft": result.metrics.scroll_left,
            "scrollTop": result.metrics.scroll_top,
        }))
    }

    /// `domScrollMetrics(node)`: the node's scroll and client metrics, flushing
    /// styles and layout first. A node without a layout box reports zeros.
    pub(crate) fn scroll_metrics(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        let _ = self.flush_style_and_layout();
        let metrics =
            web::scroll_metrics(&self.dom, &mut self.styles, &self.layout, &self.scroll, id).unwrap_or(ScrollMetrics {
                scroll_width: 0.0,
                scroll_height: 0.0,
                client_width: 0.0,
                client_height: 0.0,
                scroll_left: 0.0,
                scroll_top: 0.0,
            });
        Ok(json!({
            "scrollWidth": metrics.scroll_width,
            "scrollHeight": metrics.scroll_height,
            "clientWidth": metrics.client_width,
            "clientHeight": metrics.client_height,
            "scrollLeft": metrics.scroll_left,
            "scrollTop": metrics.scroll_top,
        }))
    }

    /// `domScrollIntoView(node)`: minimal scroll-into-view (see
    /// [`web::scroll_into_view`]); returns the scrolled ancestor handles so JS
    /// can dispatch `scroll` on each.
    pub(crate) fn scroll_into_view(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        let _ = self.flush_style_and_layout();
        let scrolled = web::scroll_into_view(&self.dom, &mut self.styles, &self.layout, &mut self.scroll, id);
        if !scrolled.is_empty() {
            self.mark_changed();
        }
        let handles = self.ids_json(&scrolled)?;
        Ok(json!({ "scrolled": handles }))
    }

    /// Wheel default action: scrolls the nearest wheel-scrollable ancestor-or-
    /// self of `target` by `(delta_x, delta_y)`; returns the scrolled node when
    /// its offset changed (bumping the dirty generation).
    pub(crate) fn wheel_scroll_at(&mut self, target: DomId, delta_x: f32, delta_y: f32) -> Option<DomId> {
        let _ = self.flush_style_and_layout();
        let (node, result) = web::wheel_scroll(
            &self.dom,
            &mut self.styles,
            &self.layout,
            &mut self.scroll,
            target,
            delta_x,
            delta_y,
        )?;
        if result.changed {
            self.mark_changed();
            Some(node)
        } else {
            None
        }
    }

    pub(crate) fn computed_style(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(node));
        }
        self.refresh_stylesheets();
        let style = self
            .styles
            .computed(&self.dom, id)
            .ok_or_else(|| DomHostError::unknown_handle(node))?
            .clone();
        Ok(json!({ "style": computed_style_json(&style) }))
    }

    pub(crate) fn layout_passes(&self) -> DomHostResult {
        Ok(json!({ "passes": self.layout.layout_passes() }))
    }

    pub(crate) fn paint_list(&mut self) -> DomHostResult {
        let _ = self.flush_style_and_layout();
        let document = self.dom.document();
        let list = build_paint_list(
            &self.dom,
            &mut self.styles,
            &self.layout,
            &self.scroll,
            &self.canvas,
            document,
        );
        let items: Vec<Json> = list.items.iter().map(paint_item_json).collect();
        Ok(json!({ "items": items }))
    }

    pub(crate) fn element_from_point(&mut self, x: f32, y: f32) -> DomHostResult {
        if !x.is_finite() || !y.is_finite() {
            return Err(DomHostError::new(
                "RangeError",
                "elementFromPoint coordinates must be finite numbers",
            ));
        }
        let id = match self.hit_element(x, y) {
            Some(node) => Json::String(self.require_js_id(node)?),
            None => Json::Null,
        };
        Ok(json!({ "id": id }))
    }

    pub(crate) fn active_element(&mut self) -> DomHostResult {
        let id = match self.active_element_id() {
            Some(node) => Json::String(self.require_js_id(node)?),
            None => Json::Null,
        };
        Ok(json!({ "id": id }))
    }

    /// `domSetFocus(node | null)`: focuses an element, or `null` to return
    /// focus to `<body>`. Focusing a detached element is a no-op (browser
    /// `focus()` on a disconnected node). Returns the handle focused before
    /// (`previous`) and after (`id`), whether the previous focus was explicit
    /// (`previousFocused`: `<body>` by default is not, so moving off it fires no
    /// `blur` on the body), so JS can dispatch blur/focus.
    pub(crate) fn set_focus(&mut self, node: Option<&str>) -> DomHostResult {
        let previous = self.active_element_id();
        let previous_focused = self.focused.is_some();
        match node {
            Some(handle) => {
                let id = self.js_to_id(handle)?;
                match self.dom.kind(id) {
                    Some(NodeKind::Element { .. }) => {
                        if self.dom.is_connected(id) {
                            self.focused = Some(id);
                        }
                    }
                    Some(_) => {
                        return Err(DomHostError::new("NotSupportedError", "only elements can be focused"));
                    }
                    None => return Err(DomHostError::unknown_handle(handle)),
                }
            }
            None => self.focused = None,
        }
        if self.sync_editor_to_focus() {
            self.mark_changed();
        }
        let current = self.active_element_id();
        let previous = match previous {
            Some(id) => Json::String(self.require_js_id(id)?),
            None => Json::Null,
        };
        let current = match current {
            Some(id) => Json::String(self.require_js_id(id)?),
            None => Json::Null,
        };
        Ok(json!({ "previous": previous, "id": current, "previousFocused": previous_focused }))
    }

    /// The editing element for `node`: `<textarea>` or the nearest
    /// ancestor-or-self carrying a `contenteditable` attribute with an editable
    /// value (`""`, `"true"` or `"plaintext-only"`, ASCII case-insensitive).
    /// The nearest `contenteditable` attribute decides: `"false"` returns
    /// `None` even inside an editing host (a non-editable island), and
    /// `"inherit"` or an unknown value keeps walking ancestors.
    pub(crate) fn is_editable(&self, node: DomId) -> Option<DomId> {
        let mut current = Some(node);
        while let Some(id) = current {
            match self.dom.kind(id) {
                Some(NodeKind::Element { tag }) => {
                    if tag == "textarea" {
                        return Some(id);
                    }
                    if let Some(value) = self.dom.get_attribute(id, "contenteditable") {
                        let lower = value.trim().to_ascii_lowercase();
                        match lower.as_str() {
                            "false" => return None,
                            "" | "true" | "plaintext-only" => return Some(id),
                            _ => {}
                        }
                    }
                }
                Some(NodeKind::Document) => return None,
                Some(NodeKind::Text { .. } | NodeKind::Comment { .. } | NodeKind::DocumentFragment) => {}
                None => return None,
            }
            current = self.dom.parent(id);
        }
        None
    }

    /// Attaches or drops the editing model for the focused node. A focus move
    /// to an editable element (or inside one) attaches a model over its DOM
    /// text with the caret at the end; leaving drops the model. Returns whether
    /// the editor changed.
    fn sync_editor_to_focus(&mut self) -> bool {
        let target = self.active_element_id();
        let editable = target.and_then(|id| self.is_editable(id));
        match editable {
            Some(node) => {
                if self.editor.as_ref().is_some_and(|editor| editor.node == node) {
                    return false;
                }
                let text = self.dom.text_content(node).unwrap_or_default();
                self.editor = Some(DomEditor {
                    node,
                    model: TextEditModel::new(&text),
                });
                true
            }
            None => self.editor.take().is_some(),
        }
    }

    /// Drops the editor when its element was detached or stopped being an
    /// editable host.
    fn prune_editor(&mut self) {
        let keep = self.editor.as_ref().is_some_and(|editor| {
            self.dom.is_connected(editor.node) && self.is_editable(editor.node) == Some(editor.node)
        });
        if !keep {
            self.editor = None;
        }
    }

    /// A snapshot of the attached editor for the GPUI `EntityInputHandler`.
    pub(crate) fn editor_state(&self) -> Option<DomEditorState> {
        let editor = self.editor.as_ref()?;
        if !self.dom.is_connected(editor.node) {
            return None;
        }
        let (selection, reversed) = editor.model.selection_utf16();
        Some(DomEditorState {
            text: editor.model.text().to_owned(),
            selection,
            reversed,
            marked: editor.model.marked_utf16(),
            length: editor.model.length_utf16(),
        })
    }

    /// Lays the attached editor's model out against the editing element's
    /// content box: `(content box, layout, text colour, text)`. Coordinates
    /// are relative to the DOM viewport (ancestor scroll offsets applied,
    /// transforms ignored).
    fn editor_layout(&mut self) -> Option<(web::Rect, TextLayout, Rgba, String)> {
        self.prune_editor();
        let node = self.editor.as_ref()?.node;
        let _ = self.flush_style_and_layout();
        let layout_rect = self.layout.bounds(&self.dom, node)?;
        let (dx, dy) = web::ancestor_scroll_translation(&self.dom, &mut self.styles, &self.layout, &self.scroll, node);
        let style = self.styles.computed(&self.dom, node)?.clone();
        let border = web::Rect {
            x: layout_rect.x + dx,
            y: layout_rect.y + dy,
            ..layout_rect
        };
        let content = content_box(border, &style);
        let text_style = TextStyle::from_computed(&style);
        let measure = self.measure.as_mut();
        let editor = self.editor.as_ref()?;
        let mut measure_fn = |text: &str, _width: Option<f32>| measure.measure_preformatted(text, &text_style, None);
        let layout = editor.model.lay_out(Some(content.width), &mut measure_fn);
        Some((content, layout, style.color, editor.model.text().to_owned()))
    }

    /// `domEditorGeometry` for the GPUI entity: the model, its layout and the
    /// element's content box.
    pub(crate) fn editor_geometry(&mut self) -> Option<DomEditorGeometry> {
        let (content, layout, color, text) = self.editor_layout()?;
        Some(DomEditorGeometry {
            text,
            content,
            layout,
            color,
        })
    }

    fn editor_overlay(&mut self) -> Option<EditorOverlay> {
        let geometry = self.editor_geometry()?;
        let origin_x = geometry.content.x;
        let origin_y = geometry.content.y;
        let shift = |rect: web::Rect| web::Rect {
            x: rect.x + origin_x,
            y: rect.y + origin_y,
            ..rect
        };
        let editor = self.editor.as_ref()?;
        let selection = editor
            .model
            .selection_rects(&geometry.layout)
            .into_iter()
            .map(shift)
            .collect();
        let marked = editor
            .model
            .marked_rects(&geometry.layout)
            .into_iter()
            .map(shift)
            .collect();
        let (x, y, height) = editor.model.caret_rect(&geometry.layout);
        Some(EditorOverlay {
            content: geometry.content,
            selection,
            marked,
            caret: (origin_x + x, origin_y + y, height),
            color: geometry.color,
        })
    }

    /// Applies `edit` to the attached model and returns the payload for the JS
    /// apply when it changed something, marking the host dirty. `None` means
    /// no editor is attached or the edit was a no-op.
    pub(crate) fn editor_apply<F>(
        &mut self,
        input_type: &str,
        data: Option<&str>,
        edit: F,
    ) -> Option<EditorEditSnapshot>
    where
        F: FnOnce(&mut TextEditModel) -> bool,
    {
        self.prune_editor();
        let node = self.editor.as_ref()?.node;
        let handle = self.id_to_js(node)?;
        let editor = self.editor.as_mut()?;
        let previous = editor.model.clone();
        if !edit(&mut editor.model) {
            return None;
        }
        let text = editor.model.text().to_owned();
        let selection = editor.model.selection_utf16().0;
        let snapshot = EditorEditSnapshot {
            handle,
            text,
            input_type: input_type.to_owned(),
            data: data.map(str::to_owned),
            selection: (selection.start, selection.end),
            previous,
        };
        self.mark_changed();
        Some(snapshot)
    }

    /// Restores the model to `previous` after a failed JS apply.
    pub(crate) fn editor_revert(&mut self, previous: &TextEditModel) {
        let changed = match self.editor.as_mut() {
            Some(editor) if editor.model != *previous => {
                editor.model = previous.clone();
                true
            }
            _ => false,
        };
        if changed {
            self.mark_changed();
        }
    }

    /// Resyncs the model after the JS apply: `dom_text` and `selection` are
    /// what the DOM holds after `beforeinput`/`input` ran (an `input` listener
    /// may have rewritten the text). When `applied` is false, `beforeinput`
    /// cancelled the edit: the model is restored from `previous` (or from the
    /// DOM text when it changed) with the pre-edit selection.
    pub(crate) fn editor_finish_apply(
        &mut self,
        applied: bool,
        dom_text: &str,
        selection: (usize, usize),
        previous: &TextEditModel,
    ) -> bool {
        let Some(editor) = self.editor.as_mut() else {
            return false;
        };
        let mut changed = false;
        if !applied {
            if dom_text == previous.text() {
                if editor.model != *previous {
                    editor.model = previous.clone();
                    changed = true;
                }
            } else if editor.model.set_text(dom_text) {
                changed = true;
            } else {
                let (range, reversed) = previous.selection_utf16();
                changed |= editor.model.set_selection_utf16_directed(range, reversed);
            }
        } else {
            if editor.model.text() != dom_text && editor.model.set_text(dom_text) {
                changed = true;
            }
            if editor.model.selection_utf16().0 != (selection.0..selection.1)
                && editor.model.set_selection_utf16(selection.0..selection.1)
            {
                changed = true;
            }
        }
        if changed {
            self.mark_changed();
        }
        changed
    }

    /// Moves the attached editor's caret; `layout` comes from the element's
    /// content width so Up/Down/Home/End follow visual lines.
    pub(crate) fn editor_move(&mut self, movement: TextMovement, extend: bool) -> bool {
        let Some((_, layout, _, _)) = self.editor_layout() else {
            return false;
        };
        let changed = match self.editor.as_mut() {
            Some(editor) => editor.model.move_caret(movement, extend, &layout),
            None => return false,
        };
        if changed {
            self.mark_changed();
        }
        changed
    }

    pub(crate) fn editor_select_all(&mut self) -> bool {
        let changed = match self.editor.as_mut() {
            Some(editor) => editor.model.select_all(),
            None => return false,
        };
        if changed {
            self.mark_changed();
        }
        changed
    }

    pub(crate) fn editor_set_selection_utf16(&mut self, range: Range<usize>, backward: bool) -> bool {
        let changed = match self.editor.as_mut() {
            Some(editor) => editor.model.set_selection_utf16_directed(range, backward),
            None => return false,
        };
        if changed {
            self.mark_changed();
        }
        changed
    }

    pub(crate) fn editor_unmark(&mut self) -> bool {
        let changed = match self.editor.as_mut() {
            Some(editor) => editor.model.unmark(),
            None => return false,
        };
        if changed {
            self.mark_changed();
        }
        changed
    }

    /// The selected text, if a selection exists in the attached editor.
    pub(crate) fn editor_selection_text(&self) -> Option<String> {
        let editor = self.editor.as_ref()?;
        let range = editor.model.selection();
        if range.is_empty() {
            return None;
        }
        Some(editor.model.text()[range].to_owned())
    }

    fn text_length_utf16_of(&self, id: DomId) -> usize {
        self.dom
            .text_content(id)
            .map(|text| text.encode_utf16().count())
            .unwrap_or(0)
    }

    /// `domEditorSelection(node)`: the host editor's selection in UTF-16 code
    /// units when `node` is the editing element (`active: true`); any other
    /// node reports `active: false`, `0..0` and its own text length.
    pub(crate) fn editor_selection(&self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if let Some(editor) = self
            .editor
            .as_ref()
            .filter(|editor| editor.node == id && self.dom.is_connected(id))
        {
            let (range, backward) = editor.model.selection_utf16();
            return Ok(json!({
                "active": true,
                "start": range.start,
                "end": range.end,
                "backward": backward,
                "length": editor.model.length_utf16(),
            }));
        }
        Ok(json!({
            "active": false,
            "start": 0,
            "end": 0,
            "backward": false,
            "length": self.text_length_utf16_of(id),
        }))
    }

    /// `domEditorSetSelection(node, start, end, backward)`: moves the attached
    /// editor's selection (UTF-16 offsets, clamped) when `node` is the editing
    /// element; any other node is a no-op reporting `active: false`.
    pub(crate) fn editor_set_selection(&mut self, node: &str, start: u64, end: u64, backward: bool) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if !self.editor.as_ref().is_some_and(|editor| editor.node == id) {
            return Ok(json!({ "changed": false, "active": false }));
        }
        let start = usize::try_from(start).unwrap_or(usize::MAX);
        let end = usize::try_from(end).unwrap_or(usize::MAX).max(start);
        let changed = self.editor_set_selection_utf16(start..end, backward);
        Ok(json!({ "changed": changed, "active": true }))
    }

    /// `domEditorTextChanged(node)`: JS replaced the element's text (the
    /// `value`/`defaultValue` setter). When `node` is the focused editor the
    /// model takes the DOM text, the caret moves to the end and the marked
    /// range clears.
    pub(crate) fn editor_text_changed(&mut self, node: &str) -> DomHostResult {
        let id = self.js_to_id(node)?;
        if !self.editor.as_ref().is_some_and(|editor| editor.node == id) {
            return Ok(json!({ "active": false }));
        }
        let text = self.dom.text_content(id).unwrap_or_default();
        let changed = match self.editor.as_mut() {
            Some(editor) => {
                let mut changed = editor.model.set_text(&text);
                let end = editor.model.text().len();
                changed |= editor.model.set_selection(end, end);
                changed
            }
            None => return Ok(json!({ "active": false })),
        };
        if changed {
            self.mark_changed();
        }
        Ok(json!({ "active": true }))
    }

    fn is_canvas(&self, node: DomId) -> bool {
        self.dom.tag_name(node) == Some("canvas")
    }

    /// Resolves a canvas handle for the 2D bridge calls: the node must exist and
    /// be an element named `canvas`.
    fn canvas_handle(&self, handle: &str) -> Result<DomId, DomHostError> {
        let id = self.js_to_id(handle)?;
        if self.dom.node(id).is_none() {
            return Err(DomHostError::unknown_handle(handle));
        }
        if !self.is_canvas(id) {
            return Err(DomHostError::new(
                "NotSupportedError",
                "only canvas elements have a 2D drawing surface",
            ));
        }
        Ok(id)
    }

    /// Drops the display lists of a removed subtree: a disconnected canvas
    /// forgets what it drew in this prototype.
    fn forget_disconnected_canvas(&mut self, node: DomId) {
        if !self.dom.is_connected(node) {
            self.canvas.remove_subtree(&self.dom, node);
        }
    }

    /// A canvas bitmap resize clears the canvas: setting or removing the
    /// `width`/`height` attribute of a `<canvas>` drops its recorded ops.
    fn forget_canvas_bitmap(&mut self, node: DomId, name: &str) {
        if self.is_canvas(node) && (name.eq_ignore_ascii_case("width") || name.eq_ignore_ascii_case("height")) {
            self.canvas.reset(node);
        }
    }

    /// `domCanvasOp(canvasHandle, opJson)`: validates one 2D drawing operation
    /// and records it on the canvas display list (or applies the `clearRect`
    /// rule, which filters earlier ops instead of storing a clear operation).
    /// A recorded operation bumps the dirty generation so DOM windows repaint.
    pub(crate) fn canvas_op(&mut self, canvas: &str, op_json: &str) -> DomHostResult {
        let id = self.canvas_handle(canvas)?;
        let value: Json = serde_json::from_str(op_json).map_err(|error| {
            DomHostError::new("SyntaxError", format!("canvas operation is not valid JSON: {error}"))
        })?;
        match decode_canvas_command(&value)? {
            CanvasCommand::Draw(op) => self.canvas.push(id, op),
            CanvasCommand::Clear(rect) => self.canvas.clear_rect(id, rect),
        }
        self.mark_changed();
        Ok(json!({}))
    }

    /// `domCanvasReset(canvasHandle)`: clears a canvas display list (the
    /// `width`/`height` property setters call this on a bitmap resize).
    pub(crate) fn canvas_reset(&mut self, canvas: &str) -> DomHostResult {
        let id = self.canvas_handle(canvas)?;
        self.canvas.reset(id);
        self.mark_changed();
        Ok(json!({}))
    }

    /// `domCanvasMeasureText(canvasHandle, text, fontJson)`: measures `text`
    /// with the host's text measure (the GPUI measure in a window, the fixed
    /// width measure headless) at the context's current font. The reply is the
    /// advance width in bitmap-space px, unaffected by the context transform.
    pub(crate) fn canvas_measure_text(&mut self, canvas: &str, text: &str, font_json: &str) -> DomHostResult {
        let _ = self.canvas_handle(canvas)?;
        let value: Json = serde_json::from_str(font_json)
            .map_err(|error| DomHostError::new("SyntaxError", format!("canvas font is not valid JSON: {error}")))?;
        let style = decode_canvas_font(&value)
            .map_err(|detail| DomHostError::new("TypeError", format!("canvas font: {detail}")))?;
        let (width, _) = self.measure.measure(text, &style, None);
        Ok(json!({ "width": width }))
    }

    /// `domCanvasColor(canvasHandle, text)`: validates a canvas colour string
    /// with the host's parser (`web::Rgba::parse`) and returns its 8-bit
    /// channels plus the alpha, so the JS context can reject invalid
    /// assignments and bake `globalAlpha` into the colour it sends.
    pub(crate) fn canvas_color(&self, canvas: &str, text: &str) -> DomHostResult {
        let _ = self.canvas_handle(canvas)?;
        let color = Rgba::parse(text)
            .ok_or_else(|| DomHostError::new("TypeError", format!("`{text}` is not a colour this canvas supports")))?;
        Ok(json!({ "color": [rgb8(color.r), rgb8(color.g), rgb8(color.b), color.a] }))
    }
}

/// One decoded canvas bridge operation: a drawing op to append, or a cleared
/// rectangle the host applies to the recorded ops.
enum CanvasCommand {
    Draw(CanvasOp),
    Clear(web::Rect),
}

fn decode_canvas_command(value: &Json) -> Result<CanvasCommand, DomHostError> {
    let object = value
        .as_object()
        .ok_or_else(|| DomHostError::new("TypeError", "a canvas operation must be a JSON object"))?;
    let kind = object
        .get("op")
        .and_then(Json::as_str)
        .ok_or_else(|| DomHostError::new("TypeError", "a canvas operation is missing `op`"))?;
    let invalid = |detail: String| DomHostError::new("TypeError", format!("canvas operation `{kind}`: {detail}"));
    match kind {
        "fillRect" => Ok(CanvasCommand::Draw(CanvasOp::FillRect {
            rect: decode_canvas_rect(object).map_err(invalid)?,
            color: decode_canvas_color(object).map_err(invalid)?,
        })),
        "strokeRect" => Ok(CanvasCommand::Draw(CanvasOp::StrokeRect {
            rect: decode_canvas_rect(object).map_err(invalid)?,
            color: decode_canvas_color(object).map_err(invalid)?,
            line_width: decode_canvas_line_width(object).map_err(invalid)?,
        })),
        "clearRect" => Ok(CanvasCommand::Clear(decode_canvas_rect(object).map_err(invalid)?)),
        "fillPath" => Ok(CanvasCommand::Draw(CanvasOp::FillPath {
            ops: decode_canvas_path(object).map_err(invalid)?,
            color: decode_canvas_color(object).map_err(invalid)?,
        })),
        "strokePath" => Ok(CanvasCommand::Draw(CanvasOp::StrokePath {
            ops: decode_canvas_path(object).map_err(invalid)?,
            color: decode_canvas_color(object).map_err(invalid)?,
            line_width: decode_canvas_line_width(object).map_err(invalid)?,
        })),
        "fillText" => Ok(CanvasCommand::Draw(decode_canvas_text(object).map_err(invalid)?)),
        other => Err(DomHostError::new(
            "NotSupportedError",
            format!("unsupported canvas operation `{other}`"),
        )),
    }
}

fn decode_canvas_number(value: Option<&Json>, name: &str) -> Result<f32, String> {
    let number = value
        .and_then(Json::as_f64)
        .ok_or_else(|| format!("`{name}` must be a number"))?;
    if !number.is_finite() {
        return Err(format!("`{name}` must be finite"));
    }
    Ok(number as f32)
}

fn decode_canvas_rect(object: &Map<String, Json>) -> Result<web::Rect, String> {
    let values = object
        .get("rect")
        .and_then(Json::as_array)
        .ok_or_else(|| "`rect` must be an array of four numbers".to_owned())?;
    if values.len() != 4 {
        return Err("`rect` must be an array of four numbers".to_owned());
    }
    let x = decode_canvas_number(values.first(), "rect[0]")?;
    let y = decode_canvas_number(values.get(1), "rect[1]")?;
    let width = decode_canvas_number(values.get(2), "rect[2]")?;
    let height = decode_canvas_number(values.get(3), "rect[3]")?;
    if width < 0.0 || height < 0.0 {
        return Err("`rect` width and height must be non-negative".to_owned());
    }
    Ok(web::Rect { x, y, width, height })
}

fn decode_canvas_color(object: &Map<String, Json>) -> Result<Rgba, String> {
    let text = object
        .get("color")
        .and_then(Json::as_str)
        .ok_or_else(|| "`color` must be a string".to_owned())?;
    Rgba::parse(text).ok_or_else(|| format!("`{text}` is not a supported colour"))
}

fn decode_canvas_line_width(object: &Map<String, Json>) -> Result<f32, String> {
    let width = decode_canvas_number(object.get("lineWidth"), "lineWidth")?;
    if width <= 0.0 {
        return Err("`lineWidth` must be positive".to_owned());
    }
    Ok(width)
}

fn decode_canvas_path(object: &Map<String, Json>) -> Result<Vec<PathOp>, String> {
    let commands = object
        .get("path")
        .and_then(Json::as_array)
        .ok_or_else(|| "`path` must be an array of commands".to_owned())?;
    let mut ops = Vec::with_capacity(commands.len());
    let mut points = 0usize;
    for command in commands {
        let parts = command
            .as_array()
            .ok_or_else(|| "a path command must be an array".to_owned())?;
        let Some(Json::String(tag)) = parts.first() else {
            return Err("a path command is missing its tag".to_owned());
        };
        match tag.as_str() {
            "M" | "L" => {
                let x = decode_canvas_number(parts.get(1), "path point x")?;
                let y = decode_canvas_number(parts.get(2), "path point y")?;
                if tag == "M" {
                    ops.push(PathOp::MoveTo { x, y });
                } else {
                    ops.push(PathOp::LineTo { x, y });
                }
                points += 1;
            }
            "Z" => ops.push(PathOp::Close),
            other => return Err(format!("unknown path command `{other}`")),
        }
    }
    if points == 0 {
        return Err("the path has no points".to_owned());
    }
    Ok(ops)
}

fn decode_canvas_font(value: &Json) -> Result<TextStyle, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "the font must be a JSON object".to_owned())?;
    let font_size = decode_canvas_number(object.get("fontSize"), "fontSize")?;
    if font_size <= 0.0 {
        return Err("`fontSize` must be positive".to_owned());
    }
    let font_weight = match object.get("fontWeight") {
        None | Some(Json::Null) => 400,
        Some(value) => {
            let weight = decode_canvas_number(Some(value), "fontWeight")?;
            if !(1.0..=1000.0).contains(&weight) {
                return Err("`fontWeight` must be in 1..1000".to_owned());
            }
            weight.round() as u16
        }
    };
    let font_family = match object.get("fontFamily") {
        None | Some(Json::Null) => None,
        Some(Json::String(family)) => Some(family.clone()),
        Some(_) => return Err("`fontFamily` must be a string or null".to_owned()),
    };
    Ok(TextStyle {
        font_size,
        font_weight,
        font_family,
        line_height: None,
    })
}

fn decode_canvas_text(object: &Map<String, Json>) -> Result<CanvasOp, String> {
    let text = object
        .get("text")
        .and_then(Json::as_str)
        .ok_or_else(|| "`text` must be a string".to_owned())?;
    if text.is_empty() {
        return Err("`text` must not be empty".to_owned());
    }
    let x = decode_canvas_number(object.get("x"), "x")?;
    let y = decode_canvas_number(object.get("y"), "y")?;
    let style = decode_canvas_font(object.get("style").unwrap_or(&Json::Null))
        .map_err(|detail| format!("`style`: {detail}"))?;
    let align = match object.get("align").and_then(Json::as_str) {
        Some("left") => TextAlign::Left,
        Some("center") => TextAlign::Center,
        Some("right") => TextAlign::Right,
        Some(other) => return Err(format!("unsupported text alignment `{other}`")),
        None => TextAlign::Left,
    };
    let baseline = match object.get("baseline").and_then(Json::as_str) {
        Some("alphabetic") => CanvasTextBaseline::Alphabetic,
        Some("top") => CanvasTextBaseline::Top,
        Some("middle") => CanvasTextBaseline::Middle,
        Some(other) => return Err(format!("unsupported text baseline `{other}`")),
        None => CanvasTextBaseline::Alphabetic,
    };
    let color = decode_canvas_color(object)?;
    Ok(CanvasOp::FillText {
        x,
        y,
        text: text.to_owned(),
        style,
        color,
        align,
        baseline,
    })
}

/// Serializes a computed style as a CSS property map. The phase-1 property
/// set is every property the `web` cascade computes, plus the element's
/// resolved custom properties keyed by their exact `--name`:
///
/// `display`, `position`, `top`, `right`, `bottom`, `left`, `width`, `height`,
/// `min-width`, `min-height`, `max-width`, `max-height`, `margin-top`,
/// `margin-right`, `margin-bottom`, `margin-left`, `padding-top`,
/// `padding-right`, `padding-bottom`, `padding-left`, `border-top-width`,
/// `border-right-width`, `border-bottom-width`, `border-left-width`,
/// `border-top-style`, `border-right-style`, `border-bottom-style`,
/// `border-left-style`, `border-top-color`, `border-right-color`,
/// `border-bottom-color`, `border-left-color`, `border-radius`, `box-sizing`,
/// `overflow-x`, `overflow-y`, `flex-direction`, `flex-wrap`, `flex-grow`,
/// `flex-shrink`, `flex-basis`, `justify-content`, `align-items`, `align-self`,
/// `row-gap`, `column-gap`, `z-index`, `opacity`, `transform`,
/// `transform-origin`, `color`, `background-color`, `font-size`, `font-weight`,
/// `font-family`, `line-height`, `text-align`, `white-space`, `visibility`.
///
/// Colours are `rgb(r, g, b)` / `rgba(r, g, b, a)` with 8-bit rounded channels
/// and an alpha rounded to three decimals; lengths are `<n>px` / `<n>%` /
/// `auto`; enums are lowercase CSS keywords; `font-weight` is numeric;
/// `line-height` is `normal`, a unitless number or `<n>px`; an unset
/// `font-family` is the empty string; `transform` is `none` or the supported
/// `translate()`/`scale()` functions and `transform-origin` is `<x> <y>`.
fn computed_style_json(style: &ComputedStyle) -> Json {
    let mut map = Map::new();
    let mut put = |name: &str, value: String| {
        map.insert(name.to_owned(), Json::String(value));
    };
    put(
        "display",
        match style.display {
            Display::Block => "block",
            Display::Inline => "inline",
            Display::InlineBlock => "inline-block",
            Display::Flex => "flex",
            Display::None => "none",
        }
        .to_owned(),
    );
    put(
        "position",
        match style.position {
            Position::Static => "static",
            Position::Relative => "relative",
            Position::Absolute => "absolute",
        }
        .to_owned(),
    );
    put("top", size_css(style.top));
    put("right", size_css(style.right));
    put("bottom", size_css(style.bottom));
    put("left", size_css(style.left));
    put("width", size_css(style.width));
    put("height", size_css(style.height));
    put("min-width", size_css(style.min_width));
    put("min-height", size_css(style.min_height));
    put("max-width", size_css(style.max_width));
    put("max-height", size_css(style.max_height));
    put("margin-top", size_css(style.margin.top));
    put("margin-right", size_css(style.margin.right));
    put("margin-bottom", size_css(style.margin.bottom));
    put("margin-left", size_css(style.margin.left));
    put("padding-top", length_css(style.padding.top));
    put("padding-right", length_css(style.padding.right));
    put("padding-bottom", length_css(style.padding.bottom));
    put("padding-left", length_css(style.padding.left));
    put("border-top-width", px_css(style.border_width.top));
    put("border-right-width", px_css(style.border_width.right));
    put("border-bottom-width", px_css(style.border_width.bottom));
    put("border-left-width", px_css(style.border_width.left));
    put("border-top-style", border_style_css(style.border_style.top).to_owned());
    put(
        "border-right-style",
        border_style_css(style.border_style.right).to_owned(),
    );
    put(
        "border-bottom-style",
        border_style_css(style.border_style.bottom).to_owned(),
    );
    put(
        "border-left-style",
        border_style_css(style.border_style.left).to_owned(),
    );
    put("border-top-color", color_css(style.border_color.top));
    put("border-right-color", color_css(style.border_color.right));
    put("border-bottom-color", color_css(style.border_color.bottom));
    put("border-left-color", color_css(style.border_color.left));
    put("border-radius", px_css(style.border_radius));
    put(
        "box-sizing",
        match style.box_sizing {
            BoxSizing::ContentBox => "content-box",
            BoxSizing::BorderBox => "border-box",
        }
        .to_owned(),
    );
    put("overflow-x", overflow_css(style.overflow_x).to_owned());
    put("overflow-y", overflow_css(style.overflow_y).to_owned());
    put(
        "flex-direction",
        match style.flex_direction {
            FlexDirection::Row => "row",
            FlexDirection::RowReverse => "row-reverse",
            FlexDirection::Column => "column",
            FlexDirection::ColumnReverse => "column-reverse",
        }
        .to_owned(),
    );
    put(
        "flex-wrap",
        match style.flex_wrap {
            FlexWrap::NoWrap => "nowrap",
            FlexWrap::Wrap => "wrap",
            FlexWrap::WrapReverse => "wrap-reverse",
        }
        .to_owned(),
    );
    put("flex-grow", number_css(style.flex_grow));
    put("flex-shrink", number_css(style.flex_shrink));
    put("flex-basis", size_css(style.flex_basis));
    put(
        "justify-content",
        match style.justify_content {
            JustifyContent::FlexStart => "flex-start",
            JustifyContent::FlexEnd => "flex-end",
            JustifyContent::Center => "center",
            JustifyContent::SpaceBetween => "space-between",
            JustifyContent::SpaceAround => "space-around",
            JustifyContent::SpaceEvenly => "space-evenly",
        }
        .to_owned(),
    );
    put(
        "align-items",
        match style.align_items {
            AlignItems::Normal => "normal",
            AlignItems::Start => "start",
            AlignItems::End => "end",
            AlignItems::FlexStart => "flex-start",
            AlignItems::FlexEnd => "flex-end",
            AlignItems::Center => "center",
            AlignItems::Stretch => "stretch",
        }
        .to_owned(),
    );
    put(
        "align-self",
        match style.align_self {
            AlignSelf::Auto => "auto",
            AlignSelf::Normal => "normal",
            AlignSelf::Start => "start",
            AlignSelf::End => "end",
            AlignSelf::FlexStart => "flex-start",
            AlignSelf::FlexEnd => "flex-end",
            AlignSelf::Center => "center",
            AlignSelf::Stretch => "stretch",
        }
        .to_owned(),
    );
    put("row-gap", length_css(style.row_gap));
    put("column-gap", length_css(style.column_gap));
    put(
        "z-index",
        match style.z_index {
            Some(index) => index.to_string(),
            None => "auto".to_owned(),
        },
    );
    put("opacity", number_css(style.opacity));
    put("transform", style.transform.css_string());
    put("transform-origin", style.transform_origin.css_string());
    put("color", color_css(style.color));
    put("background-color", color_css(style.background_color));
    put("font-size", px_css(style.font_size));
    put("font-weight", style.font_weight.to_string());
    put("font-family", style.font_family.clone().unwrap_or_default());
    put(
        "line-height",
        match style.line_height {
            LineHeight::Normal => "normal".to_owned(),
            LineHeight::Number(factor) => number_css(factor),
            LineHeight::Px(px) => px_css(px),
        },
    );
    put(
        "text-align",
        match style.text_align {
            TextAlign::Left => "left",
            TextAlign::Right => "right",
            TextAlign::Center => "center",
            TextAlign::Justify => "justify",
        }
        .to_owned(),
    );
    put(
        "white-space",
        match style.white_space {
            WhiteSpace::Normal => "normal",
            WhiteSpace::NoWrap => "nowrap",
            WhiteSpace::Pre => "pre",
            WhiteSpace::PreWrap => "pre-wrap",
        }
        .to_owned(),
    );
    put(
        "visibility",
        match style.visibility {
            Visibility::Visible => "visible",
            Visibility::Hidden => "hidden",
        }
        .to_owned(),
    );
    // Resolved custom properties are exposed under their exact case-sensitive
    // `--name` keys; a guaranteed-invalid property is absent (so
    // `getPropertyValue` returns `""`).
    for (name, value) in &style.custom_properties {
        map.insert(name.clone(), Json::String(value.clone()));
    }
    Json::Object(map)
}

fn number_css(value: f32) -> String {
    // Rust's shortest float formatting prints whole numbers without a decimal
    // point (`12` not `12.0`), which is what CSSOM serialization expects.
    format!("{value}")
}

fn px_css(value: f32) -> String {
    format!("{}px", number_css(value))
}

fn size_css(value: SizeValue) -> String {
    match value {
        SizeValue::Auto => "auto".to_owned(),
        SizeValue::Px(px) => px_css(px),
        SizeValue::Percent(percent) => format!("{}%", number_css(percent)),
    }
}

fn length_css(value: LengthValue) -> String {
    match value {
        LengthValue::Px(px) => px_css(px),
        LengthValue::Percent(percent) => format!("{}%", number_css(percent)),
    }
}

fn border_style_css(style: BorderStyle) -> &'static str {
    match style {
        BorderStyle::None => "none",
        BorderStyle::Solid => "solid",
    }
}

fn overflow_css(overflow: Overflow) -> &'static str {
    match overflow {
        Overflow::Visible => "visible",
        Overflow::Hidden => "hidden",
        Overflow::Scroll => "scroll",
        Overflow::Auto => "auto",
    }
}

fn rgb8(value: f32) -> i64 {
    let scaled = value * 255.0;
    if scaled.is_finite() {
        scaled.round().clamp(0.0, 255.0) as i64
    } else {
        0
    }
}

fn color_css(color: Rgba) -> String {
    let (r, g, b) = (rgb8(color.r), rgb8(color.g), rgb8(color.b));
    if color.a >= 1.0 {
        format!("rgb({r}, {g}, {b})")
    } else {
        let alpha = (color.a.clamp(0.0, 1.0) * 1000.0).round() / 1000.0;
        format!("rgba({r}, {g}, {b}, {})", number_css(alpha))
    }
}

fn rect_array(rect: web::Rect) -> Json {
    json!([rect.x, rect.y, rect.width, rect.height])
}

fn clip_json(clip: Option<web::Rect>) -> Json {
    match clip {
        Some(rect) => rect_array(rect),
        None => Json::Null,
    }
}

fn color_array(color: Rgba) -> Json {
    json!([rgb8(color.r), rgb8(color.g), rgb8(color.b), rgb8(color.a)])
}

fn paint_item_json(item: &PaintItem) -> Json {
    match item {
        PaintItem::Fill {
            rect,
            color,
            radius,
            clip,
        } => json!({
            "kind": "fill",
            "rect": rect_array(*rect),
            "color": color_array(*color),
            "radius": radius,
            "clip": clip_json(*clip),
        }),
        PaintItem::Border {
            rect,
            color,
            widths,
            radius,
            clip,
        } => json!({
            "kind": "border",
            "rect": rect_array(*rect),
            "color": color_array(*color),
            "widths": edge_array(*widths),
            "radius": radius,
            "clip": clip_json(*clip),
        }),
        PaintItem::Text {
            rect,
            text,
            style,
            color,
            preserve_whitespace,
            clip,
        } => json!({
            "kind": "text",
            "rect": rect_array(*rect),
            "text": text,
            "color": color_array(*color),
            "style": text_style_json(style),
            "preserveWhitespace": preserve_whitespace,
            "clip": clip_json(*clip),
        }),
        PaintItem::Canvas {
            rect,
            clip,
            bitmap_width,
            bitmap_height,
            ops,
        } => json!({
            "kind": "canvas",
            "rect": rect_array(*rect),
            "clip": clip_json(*clip),
            "bitmap": [bitmap_width, bitmap_height],
            "ops": ops.iter().map(canvas_op_json).collect::<Vec<Json>>(),
        }),
    }
}

fn text_style_json(style: &TextStyle) -> Json {
    json!({
        "fontSize": style.font_size,
        "fontWeight": style.font_weight,
        "fontFamily": style.font_family,
        "lineHeight": style.line_height,
    })
}

fn canvas_op_json(op: &CanvasOp) -> Json {
    match op {
        CanvasOp::FillRect { rect, color } => json!({
            "op": "fillRect",
            "rect": rect_array(*rect),
            "color": color_array(*color),
        }),
        CanvasOp::StrokeRect {
            rect,
            color,
            line_width,
        } => json!({
            "op": "strokeRect",
            "rect": rect_array(*rect),
            "color": color_array(*color),
            "lineWidth": line_width,
        }),
        CanvasOp::FillPath { ops, color } => json!({
            "op": "fillPath",
            "path": path_json(ops),
            "color": color_array(*color),
        }),
        CanvasOp::StrokePath { ops, color, line_width } => json!({
            "op": "strokePath",
            "path": path_json(ops),
            "color": color_array(*color),
            "lineWidth": line_width,
        }),
        CanvasOp::FillText {
            x,
            y,
            text,
            style,
            color,
            align,
            baseline,
        } => json!({
            "op": "fillText",
            "x": x,
            "y": y,
            "text": text,
            "color": color_array(*color),
            "style": text_style_json(style),
            "align": match align {
                TextAlign::Left => "left",
                TextAlign::Center => "center",
                TextAlign::Right => "right",
                TextAlign::Justify => "justify",
            },
            "baseline": match baseline {
                CanvasTextBaseline::Alphabetic => "alphabetic",
                CanvasTextBaseline::Top => "top",
                CanvasTextBaseline::Middle => "middle",
            },
        }),
    }
}

fn path_json(ops: &[PathOp]) -> Json {
    let commands: Vec<Json> = ops
        .iter()
        .map(|op| match op {
            PathOp::MoveTo { x, y } => json!(["M", x, y]),
            PathOp::LineTo { x, y } => json!(["L", x, y]),
            PathOp::Close => json!(["Z"]),
        })
        .collect();
    Json::Array(commands)
}

fn edge_array(edges: Edges<f32>) -> Json {
    json!([edges.top, edges.right, edges.bottom, edges.left])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_unknown_handles_are_named_errors() {
        let mut host = DomHost::new();
        let created = host.create_element("div").unwrap_or_else(|error| panic!("{error:?}"));
        let handle = created["id"].as_str().unwrap_or_default().to_owned();
        let id = match host.js_to_id(&handle) {
            Ok(id) => id,
            Err(error) => panic!("expected the created handle to resolve: {error:?}"),
        };
        assert_eq!(host.id_to_js(id).as_deref(), Some(handle.as_str()));
        let error = match host.js_to_id("bogus") {
            Ok(_) => panic!("a bogus handle must not resolve"),
            Err(error) => error,
        };
        assert_eq!(error.name, "NotFoundError");
        assert!(error.message.contains("bogus"), "{}", error.message);
        let missing = match host.bounds("bogus") {
            Ok(_) => panic!("bounds on a bogus handle must fail"),
            Err(error) => error,
        };
        assert_eq!(missing.name, "NotFoundError");
    }

    #[test]
    fn css_helpers_format_lengths_colors_and_numbers() {
        assert_eq!(number_css(12.0), "12");
        assert_eq!(number_css(0.5), "0.5");
        assert_eq!(px_css(4.0), "4px");
        assert_eq!(size_css(SizeValue::Auto), "auto");
        assert_eq!(size_css(SizeValue::Px(12.0)), "12px");
        assert_eq!(size_css(SizeValue::Percent(50.0)), "50%");
        assert_eq!(length_css(LengthValue::Percent(25.0)), "25%");
        assert_eq!(color_css(Rgba::from_rgba8([255, 0, 0, 255])), "rgb(255, 0, 0)");
        assert_eq!(color_css(Rgba::from_rgba8([0, 0, 0, 128])), "rgba(0, 0, 0, 0.502)");
        assert_eq!(color_css(Rgba::TRANSPARENT), "rgba(0, 0, 0, 0)");
    }

    #[test]
    fn stylesheet_rebuild_uses_connected_style_elements_in_document_order() {
        let mut host = DomHost::new();
        let id = |value: &Json| value["id"].as_str().unwrap_or_default().to_owned();
        let document_id = id(&host.document().unwrap_or_else(|error| panic!("{error:?}")));
        let html_id = id(&host.create_element("html").unwrap_or_else(|error| panic!("{error:?}")));
        let head_id = id(&host.create_element("head").unwrap_or_else(|error| panic!("{error:?}")));
        let body_id = id(&host.create_element("body").unwrap_or_else(|error| panic!("{error:?}")));
        let style_id = id(&host.create_element("style").unwrap_or_else(|error| panic!("{error:?}")));
        let css_id = id(&host
            .create_text("#app { color: red; }")
            .unwrap_or_else(|error| panic!("{error:?}")));
        for (parent, child) in [
            (&document_id, &html_id),
            (&html_id, &head_id),
            (&html_id, &body_id),
            (&head_id, &style_id),
            (&style_id, &css_id),
        ] {
            host.append_child(parent, child)
                .unwrap_or_else(|error| panic!("{error:?}"));
        }
        assert!(
            host.stylesheet_dirty,
            "connecting a style element must schedule a rebuild"
        );
        host.refresh_stylesheets();
        assert!(!host.stylesheet_dirty);
        assert_eq!(host.styles.rules().len(), 1, "the style text must become one rule");
        host.set_text_data(&css_id, "body { color: blue; }")
            .unwrap_or_else(|error| panic!("{error:?}"));
        assert!(host.stylesheet_dirty);
        host.refresh_stylesheets();
        assert_eq!(host.styles.rules().len(), 1);
        let app_id = id(&host.create_element("div").unwrap_or_else(|error| panic!("{error:?}")));
        host.set_attribute(&app_id, "id", "app")
            .unwrap_or_else(|error| panic!("{error:?}"));
        host.append_child(&body_id, &app_id)
            .unwrap_or_else(|error| panic!("{error:?}"));
        let style_json = host.computed_style(&app_id).unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(style_json["style"]["color"], "rgb(0, 0, 255)");
    }

    #[test]
    fn media_query_watch_stamps_the_viewport_and_reports_each_change_once() {
        let mut host = DomHost::new();
        assert_eq!(
            host.take_media_query_change(),
            None,
            "no MediaQueryList exists, so nothing is pushed to JS"
        );
        host.watch_media_queries().unwrap_or_else(|error| panic!("{error:?}"));
        assert_eq!(
            host.take_media_query_change(),
            None,
            "the viewport the first list was evaluated against is not a change"
        );
        host.set_window_viewport(640.0, 480.0);
        assert_eq!(
            host.take_media_query_change(),
            Some((640.0, 480.0)),
            "a resized window reports the new viewport"
        );
        assert_eq!(
            host.take_media_query_change(),
            None,
            "the same viewport is reported once"
        );
    }
}
