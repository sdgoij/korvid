//! Host-owned DOM arena and tree.
//!
//! The tree is stored in a generational arena: every node gets a [`DomId`] that
//! carries its slot index and a generation number. Nodes live until the [`Dom`]
//! is dropped, so a detached subtree stays valid and can be re-attached; slots
//! are never reused in this slice. The generation is allocated from a
//! process-wide counter, which means an id from one `Dom` can never alias a
//! node at the same index in another `Dom` (the only way an id fails to
//! resolve today is a foreign document, reported as
//! [`DomError::WrongDocument`]). When a release path is added later, bumping
//! the slot's generation keeps stale handles from aliasing new nodes.
//!
//! Tags and attribute names are stored ASCII-lowercased (HTML semantics); class
//! and id attribute values stay case-sensitive. Attribute order is preserved.

use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};

static NEXT_GENERATION: AtomicU32 = AtomicU32::new(1);

fn next_generation() -> u32 {
    NEXT_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// Handle to a node in a [`Dom`].
///
/// The fields are private so callers cannot fabricate a handle: every `DomId`
/// comes from creating or inserting a node in some `Dom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DomId {
    index: u32,
    generation: u32,
}

/// The HTML namespace `document.createElement` records on its elements and
/// `Element.namespaceURI` reports.
pub const HTML_NAMESPACE: &str = "http://www.w3.org/1999/xhtml";

/// What a node is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Document,
    Element {
        tag: String,
    },
    Text {
        data: String,
    },
    Comment {
        data: String,
    },
    /// A detached container whose children are moved into a parent when the
    /// fragment is inserted. A fragment is never a child of another node.
    DocumentFragment,
}

/// A node in the arena. Fields are private; read them through [`Dom`] methods
/// or the read-only accessors on `Node`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    kind: NodeKind,
    /// The namespace URI recorded when the node was created
    /// (`Element.namespaceURI`): `Some("http://www.w3.org/1999/xhtml")` for
    /// `createElement`, the caller's namespace for `createElementNS`, `None`
    /// for `createElementNS(null, ...)` and for non-element nodes.
    namespace_uri: Option<String>,
    parent: Option<DomId>,
    children: Vec<DomId>,
    attributes: Vec<(String, String)>,
}

impl Node {
    pub fn kind(&self) -> &NodeKind {
        &self.kind
    }

    /// The element's namespace URI, or `None` when it was created without one
    /// (and for non-element nodes).
    pub fn namespace_uri(&self) -> Option<&str> {
        self.namespace_uri.as_deref()
    }

    pub fn parent(&self) -> Option<DomId> {
        self.parent
    }

    pub fn children(&self) -> &[DomId] {
        &self.children
    }

    /// Attributes in insertion order (`(name, value)`, name lowercased).
    pub fn attributes(&self) -> &[(String, String)] {
        &self.attributes
    }

    /// Attribute value by ASCII case-insensitive name.
    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The DOM exception names a JS wrapper maps onto `DOMException`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomError {
    /// `NotFoundError`: a node is not a child of the given parent, or the id
    /// does not resolve in this document.
    NotFound,
    /// `HierarchyRequestError`: the requested tree mutation violates the DOM
    /// tree rules (cycles, childless parents, document child constraints).
    HierarchyRequest,
    /// `WrongDocumentError`: the node belongs to a different [`Dom`].
    WrongDocument,
    /// `NotSupportedError`: the operation is not supported on this node kind.
    NotSupported,
}

impl fmt::Display for DomError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NotFound => "NotFoundError: the node is not present where the operation requires it",
            Self::HierarchyRequest => "HierarchyRequestError: the requested tree mutation is not allowed",
            Self::WrongDocument => "WrongDocumentError: the node belongs to a different document",
            Self::NotSupported => "NotSupportedError: the operation is not supported on this node kind",
        })
    }
}

impl std::error::Error for DomError {}

struct Slot {
    generation: u32,
    node: Node,
}

/// A retained DOM tree.
pub struct Dom {
    slots: Vec<Slot>,
    document: DomId,
}

impl Dom {
    /// Creates a document with its single [`NodeKind::Document`] node.
    pub fn new() -> Self {
        let generation = next_generation();
        let document = DomId { index: 0, generation };
        Self {
            slots: vec![Slot {
                generation,
                node: Node {
                    kind: NodeKind::Document,
                    namespace_uri: None,
                    parent: None,
                    children: Vec::new(),
                    attributes: Vec::new(),
                },
            }],
            document,
        }
    }

    pub fn document(&self) -> DomId {
        self.document
    }

    /// Resolves a handle, checking the slot's generation.
    pub fn node(&self, node: DomId) -> Option<&Node> {
        let slot = self.slots.get(node.index as usize)?;
        (slot.generation == node.generation).then_some(&slot.node)
    }

    fn resolve_mut(&mut self, node: DomId) -> Option<&mut Node> {
        let slot = self.slots.get_mut(node.index as usize)?;
        (slot.generation == node.generation).then_some(&mut slot.node)
    }

    fn push_node(&mut self, node: Node) -> DomId {
        let Ok(index) = u32::try_from(self.slots.len()) else {
            panic!("DOM arena exceeded {} nodes", u32::MAX);
        };
        let generation = next_generation();
        self.slots.push(Slot { generation, node });
        DomId { index, generation }
    }

    /// Creates an element in the HTML namespace (`document.createElement`).
    pub fn create_element(&mut self, tag: &str) -> DomId {
        self.create_element_ns(tag, Some(HTML_NAMESPACE))
    }

    /// Creates an element with an explicit namespace URI
    /// (`document.createElementNS`). The tag is ASCII-lowercased and stored as
    /// a plain element tag for every namespace: SVG/MathML elements are
    /// ordinary boxes, not a separate renderer.
    pub fn create_element_ns(&mut self, tag: &str, namespace: Option<&str>) -> DomId {
        self.push_node(Node {
            kind: NodeKind::Element {
                tag: tag.to_ascii_lowercase(),
            },
            namespace_uri: namespace.map(str::to_owned),
            parent: None,
            children: Vec::new(),
            attributes: Vec::new(),
        })
    }

    pub fn create_text(&mut self, data: &str) -> DomId {
        self.push_node(Node {
            kind: NodeKind::Text { data: data.to_owned() },
            namespace_uri: None,
            parent: None,
            children: Vec::new(),
            attributes: Vec::new(),
        })
    }

    pub fn create_comment(&mut self, data: &str) -> DomId {
        self.push_node(Node {
            kind: NodeKind::Comment { data: data.to_owned() },
            namespace_uri: None,
            parent: None,
            children: Vec::new(),
            attributes: Vec::new(),
        })
    }

    /// Creates an empty document fragment (`document.createDocumentFragment`).
    pub fn create_document_fragment(&mut self) -> DomId {
        self.push_node(Node {
            kind: NodeKind::DocumentFragment,
            namespace_uri: None,
            parent: None,
            children: Vec::new(),
            attributes: Vec::new(),
        })
    }

    /// Whether `node` is a [`NodeKind::DocumentFragment`].
    pub fn is_fragment(&self, node: DomId) -> bool {
        matches!(self.kind(node), Some(NodeKind::DocumentFragment))
    }

    pub fn kind(&self, node: DomId) -> Option<&NodeKind> {
        self.node(node).map(|node| &node.kind)
    }

    pub fn parent(&self, node: DomId) -> Option<DomId> {
        self.node(node).and_then(|node| node.parent)
    }

    /// Children in tree order; an unknown handle returns an empty slice.
    pub fn children(&self, node: DomId) -> &[DomId] {
        match self.node(node) {
            Some(node) => &node.children,
            None => &[],
        }
    }

    /// The lowercased tag of an element node.
    pub fn tag_name(&self, node: DomId) -> Option<&str> {
        match self.node(node)?.kind() {
            NodeKind::Element { tag } => Some(tag.as_str()),
            _ => None,
        }
    }

    /// Descendants of `root` in document (pre-)order, excluding `root` itself.
    /// An unknown handle returns an empty list.
    pub fn descendants(&self, root: DomId) -> Vec<DomId> {
        let mut out = Vec::new();
        if self.node(root).is_none() {
            return out;
        }
        self.collect_descendants(root, &mut out);
        out
    }

    fn collect_descendants(&self, node: DomId, out: &mut Vec<DomId>) {
        let Some(node) = self.node(node) else {
            return;
        };
        for &child in &node.children {
            out.push(child);
            self.collect_descendants(child, out);
        }
    }

    fn is_inclusive_ancestor(&self, ancestor: DomId, node: DomId) -> bool {
        let mut current = Some(node);
        while let Some(id) = current {
            if id == ancestor {
                return true;
            }
            current = self.node(id).and_then(|node| node.parent);
        }
        false
    }

    /// Whether `node` is attached to the document root.
    pub fn is_connected(&self, node: DomId) -> bool {
        let mut current = Some(node);
        while let Some(id) = current {
            if id == self.document {
                return true;
            }
            current = self.node(id).and_then(|node| node.parent);
        }
        false
    }

    /// Detaches `node` from its parent. A parentless node is a no-op (browser
    /// `ChildNode.remove()`), so `Ok(())` is returned when it is detached.
    pub fn remove(&mut self, node: DomId) -> Result<(), DomError> {
        if self.node(node).is_none() {
            return Err(DomError::NotFound);
        }
        self.detach_from_parent(node);
        Ok(())
    }

    fn detach_from_parent(&mut self, node: DomId) {
        let Some(parent) = self.node(node).and_then(|node| node.parent) else {
            return;
        };
        if let Some(parent_node) = self.resolve_mut(parent) {
            parent_node.children.retain(|&child| child != node);
        }
        if let Some(node_ref) = self.resolve_mut(node) {
            node_ref.parent = None;
        }
    }

    /// Validates that `new_child` may be inserted below `parent`, ignoring the
    /// effect on `parent`'s current children (the document element-count check
    /// is applied by the caller once it knows whether a child is replaced).
    fn check_insert(&self, parent: DomId, new_child: DomId) -> Result<(), DomError> {
        let Some(parent_node) = self.node(parent) else {
            return Err(DomError::NotFound);
        };
        let Some(child_node) = self.node(new_child) else {
            // Ids are only produced by a `Dom`; an unresolvable id came from
            // another document.
            return Err(DomError::WrongDocument);
        };
        if matches!(child_node.kind, NodeKind::Document) {
            return Err(DomError::HierarchyRequest);
        }
        match parent_node.kind {
            NodeKind::Element { .. } | NodeKind::Document | NodeKind::DocumentFragment => {}
            NodeKind::Text { .. } | NodeKind::Comment { .. } => return Err(DomError::HierarchyRequest),
        }
        if self.is_inclusive_ancestor(new_child, parent) {
            // A fragment inserted into itself or one of its own descendants
            // would move its children into the descendant; same rule as a
            // node inserted into itself/its descendants.
            return Err(DomError::HierarchyRequest);
        }
        if matches!(parent_node.kind, NodeKind::Document)
            && !matches!(
                child_node.kind,
                NodeKind::Element { .. } | NodeKind::Comment { .. } | NodeKind::DocumentFragment
            )
        {
            // A document accepts elements and comments only: no text
            // nodes, and at most one element child (checked by the caller).
            // A fragment's children are checked individually when it is
            // expanded.
            return Err(DomError::HierarchyRequest);
        }
        Ok(())
    }

    /// Validates inserting `new_child` (or, for a fragment, each of its
    /// children) below `parent` and that the document's single-element rule
    /// would hold once `replacing` is removed first. Returns the nodes to
    /// insert in order (the node itself, or the fragment's children).
    fn insert_plan(&self, parent: DomId, new_child: DomId, replacing: Option<DomId>) -> Result<Vec<DomId>, DomError> {
        self.check_insert(parent, new_child)?;
        if !self.is_fragment(new_child) {
            if self.document_element_conflict(parent, new_child, replacing) {
                return Err(DomError::HierarchyRequest);
            }
            return Ok(vec![new_child]);
        }
        let nodes = self.children(new_child).to_vec();
        for &node in &nodes {
            self.check_insert(parent, node)?;
        }
        if matches!(self.kind(parent), Some(NodeKind::Document)) {
            let mut element_seen = false;
            for &node in &nodes {
                if matches!(self.kind(node), Some(NodeKind::Element { .. })) {
                    if element_seen || self.document_element_conflict(parent, node, replacing) {
                        return Err(DomError::HierarchyRequest);
                    }
                    element_seen = true;
                }
            }
        }
        Ok(nodes)
    }

    /// Moves `nodes` (detached from a fragment) into `parent` at `at` (before
    /// that child) or at the end when `None`.
    fn insert_nodes_at(&mut self, parent: DomId, nodes: &[DomId], at: Option<DomId>) -> Result<(), DomError> {
        for &node in nodes {
            self.detach_from_parent(node);
            let Some(parent_node) = self.resolve_mut(parent) else {
                return Err(DomError::NotFound);
            };
            match at {
                Some(reference) => {
                    let Some(position) = parent_node.children.iter().position(|&child| child == reference) else {
                        return Err(DomError::NotFound);
                    };
                    parent_node.children.insert(position, node);
                }
                None => parent_node.children.push(node),
            }
            if let Some(node_ref) = self.resolve_mut(node) {
                node_ref.parent = Some(parent);
            }
        }
        Ok(())
    }

    /// Whether inserting the element `new_child` into a document `parent`
    /// would produce a second element child, given `replacing` is removed first.
    fn document_element_conflict(&self, parent: DomId, new_child: DomId, replacing: Option<DomId>) -> bool {
        let Some(parent_node) = self.node(parent) else {
            return false;
        };
        if !matches!(parent_node.kind, NodeKind::Document) {
            return false;
        }
        if !matches!(self.kind(new_child), Some(NodeKind::Element { .. })) {
            return false;
        }
        parent_node.children.iter().any(|&child| {
            child != new_child && Some(child) != replacing && matches!(self.kind(child), Some(NodeKind::Element { .. }))
        })
    }

    /// Appends `child` as the last child of `parent`. An already-attached child
    /// is detached from its old parent first. A `DocumentFragment` inserts its
    /// children in order and is left empty; the fragment itself is returned.
    pub fn append_child(&mut self, parent: DomId, child: DomId) -> Result<DomId, DomError> {
        let nodes = self.insert_plan(parent, child, None)?;
        if self.is_fragment(child) {
            self.insert_nodes_at(parent, &nodes, None)?;
            return Ok(child);
        }
        self.detach_from_parent(child);
        let Some(parent_node) = self.resolve_mut(parent) else {
            return Err(DomError::NotFound);
        };
        parent_node.children.push(child);
        if let Some(child_node) = self.resolve_mut(child) {
            child_node.parent = Some(parent);
        }
        Ok(child)
    }

    /// Inserts `new_child` before `reference` (a child of `parent`), or appends
    /// it when `reference` is `None`. A `DocumentFragment` inserts its
    /// children in order before `reference` and is left empty.
    pub fn insert_before(
        &mut self,
        parent: DomId,
        new_child: DomId,
        reference: Option<DomId>,
    ) -> Result<DomId, DomError> {
        let Some(reference) = reference else {
            return self.append_child(parent, new_child);
        };
        self.check_insert(parent, new_child)?;
        let Some(parent_node) = self.node(parent) else {
            return Err(DomError::NotFound);
        };
        if !parent_node.children.contains(&reference) {
            return Err(DomError::NotFound);
        }
        let nodes = self.insert_plan(parent, new_child, None)?;
        if self.is_fragment(new_child) {
            self.insert_nodes_at(parent, &nodes, Some(reference))?;
            return Ok(new_child);
        }
        if reference == new_child {
            return Ok(new_child);
        }
        self.detach_from_parent(new_child);
        let Some(parent_node) = self.resolve_mut(parent) else {
            return Err(DomError::NotFound);
        };
        let Some(position) = parent_node.children.iter().position(|&child| child == reference) else {
            return Err(DomError::NotFound);
        };
        parent_node.children.insert(position, new_child);
        if let Some(child_node) = self.resolve_mut(new_child) {
            child_node.parent = Some(parent);
        }
        Ok(new_child)
    }

    /// Removes `child` from `parent`'s children; the subtree stays alive in the
    /// arena so it can be re-attached.
    pub fn remove_child(&mut self, parent: DomId, child: DomId) -> Result<DomId, DomError> {
        let Some(parent_node) = self.resolve_mut(parent) else {
            return Err(DomError::NotFound);
        };
        let Some(position) = parent_node.children.iter().position(|&existing| existing == child) else {
            return Err(DomError::NotFound);
        };
        parent_node.children.remove(position);
        if let Some(child_node) = self.resolve_mut(child) {
            child_node.parent = None;
        }
        Ok(child)
    }

    /// Replaces `old_child` (which must be a child of `parent`) with
    /// `new_child` in place, returning `old_child`. A `DocumentFragment`
    /// replaces the child with its children in order and is left empty (an
    /// empty fragment just removes the old child).
    pub fn replace_child(&mut self, parent: DomId, new_child: DomId, old_child: DomId) -> Result<DomId, DomError> {
        let Some(parent_node) = self.node(parent) else {
            return Err(DomError::NotFound);
        };
        if !parent_node.children.contains(&old_child) {
            return Err(DomError::NotFound);
        }
        let nodes = self.insert_plan(parent, new_child, Some(old_child))?;
        if self.is_fragment(new_child) {
            self.insert_nodes_at(parent, &nodes, Some(old_child))?;
            let Some(parent_node) = self.resolve_mut(parent) else {
                return Err(DomError::NotFound);
            };
            parent_node.children.retain(|&child| child != old_child);
            if let Some(old_node) = self.resolve_mut(old_child) {
                old_node.parent = None;
            }
            return Ok(old_child);
        }
        if new_child == old_child {
            return Ok(old_child);
        }
        self.detach_from_parent(new_child);
        let Some(parent_node) = self.resolve_mut(parent) else {
            return Err(DomError::NotFound);
        };
        let Some(position) = parent_node.children.iter().position(|&child| child == old_child) else {
            return Err(DomError::NotFound);
        };
        parent_node.children[position] = new_child;
        if let Some(new_node) = self.resolve_mut(new_child) {
            new_node.parent = Some(parent);
        }
        if let Some(old_node) = self.resolve_mut(old_child) {
            old_node.parent = None;
        }
        Ok(old_child)
    }

    /// Sets an attribute on an element. Names are ASCII-lowercased; an existing
    /// attribute keeps its position and gets the new value.
    pub fn set_attribute(&mut self, node: DomId, name: &str, value: &str) -> Result<(), DomError> {
        let name = name.to_ascii_lowercase();
        let Some(node_ref) = self.resolve_mut(node) else {
            return Err(DomError::NotFound);
        };
        if !matches!(node_ref.kind, NodeKind::Element { .. }) {
            return Err(DomError::NotSupported);
        }
        match node_ref.attributes.iter_mut().find(|(key, _)| *key == name) {
            Some((_, existing)) => *existing = value.to_owned(),
            None => node_ref.attributes.push((name, value.to_owned())),
        }
        Ok(())
    }

    /// Removes an attribute; removing an absent attribute succeeds.
    pub fn remove_attribute(&mut self, node: DomId, name: &str) -> Result<(), DomError> {
        let name = name.to_ascii_lowercase();
        let Some(node_ref) = self.resolve_mut(node) else {
            return Err(DomError::NotFound);
        };
        if !matches!(node_ref.kind, NodeKind::Element { .. }) {
            return Err(DomError::NotSupported);
        }
        node_ref.attributes.retain(|(key, _)| *key != name);
        Ok(())
    }

    pub fn get_attribute(&self, node: DomId, name: &str) -> Option<&str> {
        self.node(node)?.attribute(name)
    }

    /// Replaces the character data of a text or comment node.
    pub fn set_text_data(&mut self, node: DomId, data: &str) -> Result<(), DomError> {
        let Some(node_ref) = self.resolve_mut(node) else {
            return Err(DomError::NotFound);
        };
        match &mut node_ref.kind {
            NodeKind::Text { data: existing } | NodeKind::Comment { data: existing } => {
                *existing = data.to_owned();
                Ok(())
            }
            _ => Err(DomError::NotSupported),
        }
    }

    /// `textContent` semantics: an element or fragment returns the
    /// concatenation of its descendant text nodes (comments excluded), a text
    /// or comment node its own data, and the document node `None` (null in the
    /// DOM).
    pub fn text_content(&self, node: DomId) -> Option<String> {
        let node_ref = self.node(node)?;
        match &node_ref.kind {
            NodeKind::Document => None,
            NodeKind::Text { data } | NodeKind::Comment { data } => Some(data.clone()),
            NodeKind::Element { .. } | NodeKind::DocumentFragment => {
                let mut out = String::new();
                self.collect_text(node, &mut out);
                Some(out)
            }
        }
    }

    fn collect_text(&self, node: DomId, out: &mut String) {
        let Some(node_ref) = self.node(node) else {
            return;
        };
        match &node_ref.kind {
            NodeKind::Text { data } => out.push_str(data),
            NodeKind::Document | NodeKind::Element { .. } | NodeKind::DocumentFragment => {
                for &child in &node_ref.children {
                    self.collect_text(child, out);
                }
            }
            NodeKind::Comment { .. } => {}
        }
    }

    /// First connected element, in document order, whose `id` attribute equals
    /// `id`. Detached subtrees are not searched (`document.getElementById`).
    pub fn find_by_id(&self, id: &str) -> Option<DomId> {
        self.find_by_id_in(self.document, id)
    }

    /// First descendant element of `root`, in tree order, whose `id`
    /// attribute equals `id` (`DocumentFragment.getElementById` walks the
    /// fragment's subtree).
    pub fn find_by_id_in(&self, root: DomId, id: &str) -> Option<DomId> {
        self.descendants(root).into_iter().find(|&node| {
            matches!(self.kind(node), Some(NodeKind::Element { .. })) && self.get_attribute(node, "id") == Some(id)
        })
    }

    /// All connected elements with the given tag, in document order.
    pub fn elements_by_tag(&self, tag: &str) -> Vec<DomId> {
        let tag = tag.to_ascii_lowercase();
        self.descendants(self.document)
            .into_iter()
            .filter(|&node| self.tag_name(node) == Some(tag.as_str()))
            .collect()
    }
}

impl Default for Dom {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attach_element(dom: &mut Dom, parent: DomId, tag: &str) -> DomId {
        let node = dom.create_element(tag);
        match dom.append_child(parent, node) {
            Ok(id) => id,
            Err(error) => panic!("appending `{tag}` should succeed: {error}"),
        }
    }

    #[test]
    fn new_dom_exposes_an_empty_document_node() {
        let dom = Dom::new();
        let document = dom.document();
        assert_eq!(dom.kind(document), Some(&NodeKind::Document));
        assert_eq!(dom.parent(document), None);
        assert!(dom.children(document).is_empty());
        assert!(dom.is_connected(document));
        assert_eq!(dom.tag_name(document), None);
    }

    #[test]
    fn create_element_lowercases_the_tag_and_reports_kind() {
        let mut dom = Dom::new();
        let node = dom.create_element("SECTION");
        assert_eq!(dom.tag_name(node), Some("section"));
        assert_eq!(
            dom.kind(node),
            Some(&NodeKind::Element {
                tag: "section".to_owned()
            })
        );
        assert_eq!(dom.parent(node), None);
    }

    #[test]
    fn append_child_links_parent_and_preserves_order() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let first = attach_element(&mut dom, body, "div");
        let second = attach_element(&mut dom, body, "span");
        assert_eq!(dom.children(document), &[root]);
        assert_eq!(dom.children(root), &[body]);
        assert_eq!(dom.children(body), &[first, second]);
        assert_eq!(dom.parent(first), Some(body));
    }

    #[test]
    fn append_child_moves_an_already_attached_node() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let first_parent = attach_element(&mut dom, root, "div");
        let second_parent = attach_element(&mut dom, root, "div");
        let child = attach_element(&mut dom, first_parent, "span");
        assert_eq!(dom.append_child(second_parent, child), Ok(child));
        assert!(dom.children(first_parent).is_empty());
        assert_eq!(dom.children(second_parent), &[child]);
        assert_eq!(dom.parent(child), Some(second_parent));
    }

    #[test]
    fn insert_before_places_the_child_at_the_reference_position() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let existing = attach_element(&mut dom, body, "div");
        let inserted = attach_element(&mut dom, body, "span");
        let middle = dom.create_element("p");
        assert_eq!(dom.insert_before(body, middle, Some(existing)), Ok(middle));
        assert_eq!(dom.children(body), &[middle, existing, inserted]);
        let appended = dom.create_element("em");
        assert_eq!(dom.insert_before(body, appended, None), Ok(appended));
        assert_eq!(dom.children(body), &[middle, existing, inserted, appended]);
    }

    #[test]
    fn insert_before_unknown_reference_is_not_found() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let stranger = dom.create_element("div");
        let child = dom.create_element("span");
        assert_eq!(dom.insert_before(root, child, Some(stranger)), Err(DomError::NotFound));
        assert!(dom.children(root).is_empty());
        assert_eq!(dom.parent(child), None);
    }

    #[test]
    fn insert_before_self_is_a_noop() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let first = attach_element(&mut dom, body, "div");
        let second = attach_element(&mut dom, body, "div");
        assert_eq!(dom.insert_before(body, first, Some(first)), Ok(first));
        assert_eq!(dom.children(body), &[first, second]);
    }

    #[test]
    fn inserting_a_node_into_itself_is_hierarchy_request() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        assert_eq!(dom.append_child(root, root), Err(DomError::HierarchyRequest));
        assert_eq!(
            dom.insert_before(root, root, Some(root)),
            Err(DomError::HierarchyRequest)
        );
    }

    #[test]
    fn inserting_an_ancestor_into_a_descendant_is_hierarchy_request() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let child = attach_element(&mut dom, body, "div");
        assert_eq!(dom.append_child(child, root), Err(DomError::HierarchyRequest));
        assert_eq!(dom.children(root), &[body]);
        assert_eq!(dom.parent(root), Some(document));
    }

    #[test]
    fn inserting_a_child_into_text_or_comment_is_hierarchy_request() {
        let mut dom = Dom::new();
        let text = dom.create_text("hello");
        let comment = dom.create_comment("note");
        let child = dom.create_element("span");
        assert_eq!(dom.append_child(text, child), Err(DomError::HierarchyRequest));
        assert_eq!(dom.append_child(comment, child), Err(DomError::HierarchyRequest));
    }

    #[test]
    fn appending_a_document_is_hierarchy_request() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        assert_eq!(dom.append_child(root, document), Err(DomError::HierarchyRequest));
        assert_eq!(dom.append_child(document, document), Err(DomError::HierarchyRequest));
    }

    #[test]
    fn document_accepts_only_one_element_child_and_no_text() {
        let mut dom = Dom::new();
        let document = dom.document();
        let html = attach_element(&mut dom, document, "html");
        let second_html = dom.create_element("html");
        assert_eq!(dom.append_child(document, second_html), Err(DomError::HierarchyRequest));
        let text = dom.create_text("stray");
        assert_eq!(dom.append_child(document, text), Err(DomError::HierarchyRequest));
        let comment = dom.create_comment("ok");
        assert_eq!(dom.append_child(document, comment), Ok(comment));
        assert_eq!(dom.children(document), &[html, comment]);
        let replacement = dom.create_element("svg");
        assert_eq!(dom.replace_child(document, replacement, html), Ok(html));
        assert_eq!(dom.children(document), &[replacement, comment]);
    }

    #[test]
    fn replacing_the_document_element_with_a_second_element_is_hierarchy_request() {
        let mut dom = Dom::new();
        let document = dom.document();
        let html = attach_element(&mut dom, document, "html");
        let comment = dom.create_comment("note");
        assert_eq!(dom.append_child(document, comment), Ok(comment));
        let svg = dom.create_element("svg");
        // Replacing a comment with an element while an element already exists.
        assert_eq!(
            dom.replace_child(document, svg, comment),
            Err(DomError::HierarchyRequest)
        );
        assert_eq!(dom.children(document), &[html, comment]);
    }

    #[test]
    fn foreign_dom_node_is_wrong_document() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let mut other = Dom::new();
        let foreign = other.create_element("span");
        assert_eq!(dom.append_child(root, foreign), Err(DomError::WrongDocument));
        assert_eq!(dom.insert_before(root, foreign, None), Err(DomError::WrongDocument));
        let existing = attach_element(&mut dom, root, "div");
        assert_eq!(dom.replace_child(root, foreign, existing), Err(DomError::WrongDocument));
        assert_eq!(dom.node(foreign), None);
    }

    #[test]
    fn remove_child_detaches_the_subtree_and_keeps_it_valid() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let child = attach_element(&mut dom, body, "div");
        let grandchild = attach_element(&mut dom, child, "span");
        assert_eq!(dom.remove_child(body, child), Ok(child));
        assert!(dom.children(body).is_empty());
        assert_eq!(dom.parent(child), None);
        assert!(!dom.is_connected(child));
        assert!(!dom.is_connected(grandchild));
        assert_eq!(dom.parent(grandchild), Some(child));
        assert_eq!(dom.append_child(body, child), Ok(child));
        assert!(dom.is_connected(grandchild));
    }

    #[test]
    fn remove_child_of_a_non_child_is_not_found() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let stranger = dom.create_element("div");
        let child = attach_element(&mut dom, root, "span");
        assert_eq!(dom.remove_child(root, stranger), Err(DomError::NotFound));
        assert_eq!(dom.remove_child(stranger, child), Err(DomError::NotFound));
        assert_eq!(dom.children(root), &[child]);
    }

    #[test]
    fn replace_child_swaps_in_place() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let first = attach_element(&mut dom, body, "div");
        let second = attach_element(&mut dom, body, "span");
        let replacement = dom.create_element("p");
        assert_eq!(dom.replace_child(body, replacement, first), Ok(first));
        assert_eq!(dom.children(body), &[replacement, second]);
        assert_eq!(dom.parent(replacement), Some(body));
        assert_eq!(dom.parent(first), None);
        assert_eq!(dom.replace_child(body, replacement, replacement), Ok(replacement));
        let stranger = dom.create_element("em");
        assert_eq!(dom.replace_child(body, stranger, first), Err(DomError::NotFound));
    }

    #[test]
    fn remove_on_a_parentless_node_is_a_noop() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let child = attach_element(&mut dom, root, "div");
        assert_eq!(dom.remove(child), Ok(()));
        assert!(dom.children(root).is_empty());
        assert_eq!(dom.parent(child), None);
        assert_eq!(dom.remove(child), Ok(()));
        assert_eq!(dom.remove(document), Ok(()));
        assert_eq!(dom.parent(document), None);
    }

    #[test]
    fn attributes_preserve_order_and_update_in_place() {
        let mut dom = Dom::new();
        let node = dom.create_element("div");
        assert_eq!(dom.set_attribute(node, "ID", "main"), Ok(()));
        assert_eq!(dom.set_attribute(node, "class", "panel wide"), Ok(()));
        assert_eq!(dom.set_attribute(node, "id", "updated"), Ok(()));
        let attributes = dom
            .node(node)
            .map(|node| node.attributes().to_vec())
            .unwrap_or_default();
        assert_eq!(
            attributes,
            vec![
                ("id".to_owned(), "updated".to_owned()),
                ("class".to_owned(), "panel wide".to_owned())
            ]
        );
        assert_eq!(dom.get_attribute(node, "ID"), Some("updated"));
        assert_eq!(dom.remove_attribute(node, "class"), Ok(()));
        assert_eq!(dom.get_attribute(node, "class"), None);
        assert_eq!(dom.remove_attribute(node, "missing"), Ok(()));
    }

    #[test]
    fn attributes_on_non_elements_are_not_supported() {
        let mut dom = Dom::new();
        let text = dom.create_text("hi");
        assert_eq!(dom.set_attribute(text, "id", "x"), Err(DomError::NotSupported));
        assert_eq!(dom.remove_attribute(text, "id"), Err(DomError::NotSupported));
        assert_eq!(dom.get_attribute(text, "id"), None);
    }

    #[test]
    fn set_text_data_updates_character_data_only() {
        let mut dom = Dom::new();
        let text = dom.create_text("before");
        let comment = dom.create_comment("note");
        let element = dom.create_element("div");
        assert_eq!(dom.set_text_data(text, "after"), Ok(()));
        assert_eq!(dom.text_content(text), Some("after".to_owned()));
        assert_eq!(dom.set_text_data(comment, "edited"), Ok(()));
        assert_eq!(dom.set_text_data(element, "nope"), Err(DomError::NotSupported));
        let document = dom.document();
        assert_eq!(dom.set_text_data(document, "nope"), Err(DomError::NotSupported));
    }

    #[test]
    fn text_content_concatenates_descendant_text_nodes() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "div");
        let first = dom.create_text("hello");
        let comment = dom.create_comment("ignored");
        let nested = dom.create_element("span");
        let second = dom.create_text(" world");
        assert_eq!(dom.append_child(root, first), Ok(first));
        assert_eq!(dom.append_child(root, comment), Ok(comment));
        assert_eq!(dom.append_child(root, nested), Ok(nested));
        assert_eq!(dom.append_child(nested, second), Ok(second));
        assert_eq!(dom.text_content(root), Some("hello world".to_owned()));
        assert_eq!(dom.text_content(nested), Some(" world".to_owned()));
        assert_eq!(dom.text_content(first), Some("hello".to_owned()));
        assert_eq!(dom.text_content(comment), Some("ignored".to_owned()));
        assert_eq!(dom.text_content(document), None);
    }

    #[test]
    fn descendants_are_in_document_order_and_exclude_the_root() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let head = attach_element(&mut dom, root, "head");
        let body = attach_element(&mut dom, root, "body");
        let title = attach_element(&mut dom, head, "title");
        let text = dom.create_text("x");
        assert_eq!(dom.append_child(title, text), Ok(text));
        let div = attach_element(&mut dom, body, "div");
        assert_eq!(dom.descendants(root), vec![head, title, text, body, div]);
        assert_eq!(dom.descendants(div), Vec::<DomId>::new());
        assert!(dom.descendants(text).is_empty());
    }

    #[test]
    fn find_by_id_returns_the_first_connected_element() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let first = attach_element(&mut dom, root, "div");
        let second = attach_element(&mut dom, root, "div");
        assert_eq!(dom.set_attribute(first, "id", "target"), Ok(()));
        assert_eq!(dom.set_attribute(second, "id", "target"), Ok(()));
        assert_eq!(dom.find_by_id("target"), Some(first));
        let detached = dom.create_element("div");
        assert_eq!(dom.set_attribute(detached, "id", "hidden"), Ok(()));
        assert_eq!(dom.find_by_id("hidden"), None);
        assert_eq!(dom.find_by_id("missing"), None);
    }

    #[test]
    fn elements_by_tag_returns_connected_matches_in_order() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let first = attach_element(&mut dom, root, "section");
        let ignored = attach_element(&mut dom, root, "div");
        let inner = attach_element(&mut dom, ignored, "section");
        assert_eq!(dom.elements_by_tag("SECTION"), vec![first, inner]);
        let detached = dom.create_element("section");
        assert_eq!(dom.elements_by_tag("section"), vec![first, inner]);
        assert!(!dom.is_connected(detached));
    }

    #[test]
    fn is_connected_follows_the_document_root() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let child = attach_element(&mut dom, root, "div");
        assert!(dom.is_connected(root));
        assert!(dom.is_connected(child));
        assert_eq!(dom.remove(child), Ok(()));
        assert!(!dom.is_connected(child));
        let loose = dom.create_element("p");
        assert!(!dom.is_connected(loose));
    }

    #[test]
    fn foreign_handles_do_not_resolve_in_this_dom() {
        let mut first = Dom::new();
        let mut second = Dom::new();
        let a = first.create_element("div");
        let b = second.create_element("div");
        assert!(first.node(a).is_some());
        assert!(first.node(b).is_none());
        assert!(second.node(a).is_none());
        assert_ne!(a, b);
    }

    #[test]
    fn errors_display_the_dom_exception_names() {
        assert!(DomError::NotFound.to_string().starts_with("NotFoundError"));
        assert!(
            DomError::HierarchyRequest
                .to_string()
                .starts_with("HierarchyRequestError")
        );
        assert!(DomError::WrongDocument.to_string().starts_with("WrongDocumentError"));
        assert!(DomError::NotSupported.to_string().starts_with("NotSupportedError"));
        let error: &dyn std::error::Error = &DomError::NotFound;
        assert!(error.to_string().contains("NotFoundError"));
    }

    #[test]
    fn create_element_records_the_namespace_and_create_element_ns_keeps_the_caller_namespace() {
        let mut dom = Dom::new();
        let html = dom.create_element("DIV");
        assert_eq!(dom.node(html).and_then(Node::namespace_uri), Some(HTML_NAMESPACE));
        let plain = dom.create_element_ns("SVG", None);
        assert_eq!(dom.tag_name(plain), Some("svg"));
        assert_eq!(dom.node(plain).and_then(Node::namespace_uri), None);
        let namespaced = dom.create_element_ns("Circle", Some("http://www.w3.org/2000/svg"));
        assert_eq!(dom.tag_name(namespaced), Some("circle"));
        assert_eq!(
            dom.node(namespaced).and_then(Node::namespace_uri),
            Some("http://www.w3.org/2000/svg")
        );
        let text = dom.create_text("x");
        assert_eq!(dom.node(text).and_then(Node::namespace_uri), None);
    }

    #[test]
    fn appending_a_fragment_inserts_its_children_in_order_and_empties_it() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let existing = attach_element(&mut dom, body, "div");
        let fragment = dom.create_document_fragment();
        let first = dom.create_element("span");
        let text = dom.create_text("hi");
        let comment = dom.create_comment("c");
        assert_eq!(dom.append_child(fragment, first), Ok(first));
        assert_eq!(dom.append_child(fragment, text), Ok(text));
        assert_eq!(dom.append_child(fragment, comment), Ok(comment));
        assert!(dom.is_fragment(fragment));
        assert_eq!(dom.append_child(body, fragment), Ok(fragment));
        assert_eq!(dom.children(body), &[existing, first, text, comment]);
        assert!(dom.children(fragment).is_empty());
        assert_eq!(dom.parent(first), Some(body));
        assert_eq!(dom.parent(text), Some(body));
        assert_eq!(dom.parent(comment), Some(body));
        assert_eq!(dom.parent(fragment), None);
        assert_eq!(dom.parent(body), Some(root));
        assert!(!dom.is_connected(fragment));
        assert!(dom.is_connected(first));
    }

    #[test]
    fn inserting_a_fragment_before_a_reference_keeps_the_child_order() {
        let mut dom = Dom::new();
        let document = dom.document();
        let root = attach_element(&mut dom, document, "html");
        let body = attach_element(&mut dom, root, "body");
        let first = attach_element(&mut dom, body, "div");
        let last = attach_element(&mut dom, body, "div");
        let fragment = dom.create_document_fragment();
        let a = dom.create_element("em");
        let b = dom.create_element("strong");
        assert_eq!(dom.append_child(fragment, a), Ok(a));
        assert_eq!(dom.append_child(fragment, b), Ok(b));
        assert_eq!(dom.insert_before(body, fragment, Some(last)), Ok(fragment));
        assert_eq!(dom.children(body), &[first, a, b, last]);
        assert!(dom.children(fragment).is_empty());
        assert_eq!(dom.parent(a), Some(body));
        assert_eq!(dom.parent(b), Some(body));
        // Replacing with a fragment puts its children at the old child's slot.
        let fragment2 = dom.create_document_fragment();
        let c = dom.create_element("i");
        assert_eq!(dom.append_child(fragment2, c), Ok(c));
        assert_eq!(dom.replace_child(body, fragment2, a), Ok(a));
        assert_eq!(dom.children(body), &[first, c, b, last]);
        assert!(dom.children(fragment2).is_empty());
        assert_eq!(dom.parent(a), None);
        assert_eq!(dom.parent(c), Some(body));
        // An empty fragment replacing a child removes it.
        let empty = dom.create_document_fragment();
        assert_eq!(dom.replace_child(body, empty, b), Ok(b));
        assert_eq!(dom.children(body), &[first, c, last]);
        // An empty fragment appended is a no-op that still reports success.
        assert_eq!(dom.append_child(body, empty), Ok(empty));
        assert_eq!(dom.children(body), &[first, c, last]);
    }

    #[test]
    fn a_fragment_inserted_into_a_fragment_moves_its_children() {
        let mut dom = Dom::new();
        let outer = dom.create_document_fragment();
        let inner = dom.create_document_fragment();
        let a = dom.create_element("div");
        let b = dom.create_text("t");
        assert_eq!(dom.append_child(inner, a), Ok(a));
        assert_eq!(dom.append_child(inner, b), Ok(b));
        assert_eq!(dom.append_child(outer, inner), Ok(inner));
        assert_eq!(dom.children(outer), &[a, b]);
        assert!(dom.children(inner).is_empty());
        assert_eq!(dom.parent(a), Some(outer));
        assert_eq!(dom.parent(b), Some(outer));
        let head = dom.create_comment("head");
        assert_eq!(dom.insert_before(outer, inner, Some(a)), Ok(inner));
        assert_eq!(dom.children(outer), &[a, b]);
        let unique = dom.create_element("p");
        assert_eq!(dom.append_child(inner, unique), Ok(unique));
        assert_eq!(dom.append_child(outer, inner), Ok(inner));
        assert_eq!(dom.children(outer), &[a, b, unique]);
        assert_eq!(dom.insert_before(outer, head, Some(a)), Ok(head));
        assert_eq!(dom.children(outer), &[head, a, b, unique]);
    }

    #[test]
    fn inserting_a_fragment_into_itself_or_a_descendant_is_hierarchy_request() {
        let mut dom = Dom::new();
        let fragment = dom.create_document_fragment();
        let child = dom.create_element("div");
        let grandchild = dom.create_element("span");
        let leaf = dom.create_element("b");
        assert_eq!(dom.append_child(fragment, child), Ok(child));
        assert_eq!(dom.append_child(child, grandchild), Ok(grandchild));
        assert_eq!(dom.append_child(grandchild, leaf), Ok(leaf));
        assert_eq!(dom.append_child(fragment, fragment), Err(DomError::HierarchyRequest));
        assert_eq!(dom.append_child(grandchild, fragment), Err(DomError::HierarchyRequest));
        assert_eq!(
            dom.insert_before(grandchild, fragment, Some(leaf)),
            Err(DomError::HierarchyRequest)
        );
        assert_eq!(
            dom.replace_child(grandchild, fragment, leaf),
            Err(DomError::HierarchyRequest)
        );
        assert_eq!(dom.children(fragment), &[child]);
        assert_eq!(dom.children(child), &[grandchild]);
        assert_eq!(dom.parent(fragment), None);
    }

    #[test]
    fn fragment_text_content_and_find_by_id_walk_the_subtree() {
        let mut dom = Dom::new();
        let fragment = dom.create_document_fragment();
        let first = dom.create_element("div");
        let inner = dom.create_element("span");
        assert_eq!(dom.set_attribute(inner, "id", "target"), Ok(()));
        let text = dom.create_text("hello");
        let comment = dom.create_comment("ignored");
        assert_eq!(dom.append_child(fragment, first), Ok(first));
        assert_eq!(dom.append_child(first, inner), Ok(inner));
        assert_eq!(dom.append_child(inner, text), Ok(text));
        assert_eq!(dom.append_child(fragment, comment), Ok(comment));
        assert_eq!(dom.text_content(fragment), Some("hello".to_owned()));
        assert_eq!(dom.find_by_id_in(fragment, "target"), Some(inner));
        assert_eq!(dom.find_by_id("target"), None);
        // A fragment accepts elements, text and comments, never a document.
        let document = dom.document();
        assert_eq!(dom.append_child(fragment, document), Err(DomError::HierarchyRequest));
        assert_eq!(dom.text_content(document), None);
    }

    #[test]
    fn fragment_operations_on_text_comment_and_document_parents_follow_tree_rules() {
        let mut dom = Dom::new();
        let document = dom.document();
        let text = dom.create_text("x");
        let comment = dom.create_comment("y");
        let fragment = dom.create_document_fragment();
        let child = dom.create_element("div");
        assert_eq!(dom.append_child(fragment, child), Ok(child));
        assert_eq!(dom.append_child(text, fragment), Err(DomError::HierarchyRequest));
        assert_eq!(dom.append_child(comment, fragment), Err(DomError::HierarchyRequest));
        // Fragment children follow the document's child rules when inserted.
        let with_text = dom.create_document_fragment();
        let loose = dom.create_text("stray");
        assert_eq!(dom.append_child(with_text, loose), Ok(loose));
        assert_eq!(dom.append_child(document, with_text), Err(DomError::HierarchyRequest));
        let html = dom.create_element("html");
        assert_eq!(dom.append_child(document, html), Ok(html));
        let elements = dom.create_document_fragment();
        let one = dom.create_element("body");
        let two = dom.create_element("body");
        assert_eq!(dom.append_child(elements, one), Ok(one));
        assert_eq!(dom.append_child(elements, two), Ok(two));
        assert_eq!(dom.append_child(document, elements), Err(DomError::HierarchyRequest));
        assert_eq!(dom.children(document), &[html]);
        // Attributes and text data are not supported on a fragment.
        assert_eq!(dom.set_attribute(fragment, "id", "f"), Err(DomError::NotSupported));
        assert_eq!(dom.set_text_data(fragment, "x"), Err(DomError::NotSupported));
    }

    #[test]
    fn foreign_fragments_are_wrong_document() {
        let mut first = Dom::new();
        let mut second = Dom::new();
        let parent = first.create_element("div");
        let foreign = second.create_document_fragment();
        assert_eq!(first.append_child(parent, foreign), Err(DomError::WrongDocument));
        assert_eq!(first.insert_before(parent, foreign, None), Err(DomError::WrongDocument));
        assert_eq!(first.replace_child(parent, foreign, parent), Err(DomError::NotFound));
    }
}
