// The built-in "korvid/dom" module: the browser-facing DOM/CSS compatibility
// layer (ADR 030, docs/dom-layer.md). Importing it is the opt-in boundary:
// evaluating the module installs document, window and the Node/Element/Text/
// Comment/Document/DOMException constructors on globalThis.
//
// Module evaluation stays host-free (ADR 017): the bridge is only touched by
// the exported API and by the lazily built document tree, so a compiled build
// can evaluate this module and carry it in the snapshot.
//
// The host owns the node tree and its identity (crates/korvid/src/dom_host.rs
// over crates/web); wrappers hold the opaque string id and never mirror the
// tree. Every bridge call returns a JSON envelope {"ok": true, ...} or
// {"ok": false, "error": {"name": "...", "message": "..."}}; a failed call
// throws a DOMException(message, name).
//
// Events reuse the prelude's Event/CustomEvent/EventTarget globals: Node
// inherits the prelude's listener storage and implements DOM capture/target/
// bubble dispatch (`dispatchEvent`) over the host-backed parent chain.

import { domView } from "korvid";

export { domView };

const PRELUDE_EVENT = globalThis.Event;
const PRELUDE_CUSTOM_EVENT = globalThis.CustomEvent;
const PRELUDE_EVENT_TARGET = globalThis.EventTarget;
if (
  typeof PRELUDE_EVENT !== "function" ||
  typeof PRELUDE_CUSTOM_EVENT !== "function" ||
  typeof PRELUDE_EVENT_TARGET !== "function"
) {
  throw new Error("korvid/dom requires the prelude's Event, CustomEvent and EventTarget globals");
}

class DOMException extends Error {
  constructor(message = "", name = "Error") {
    super(String(message));
    this.name = String(name);
  }
}

function api() {
  const native = globalThis.__korvid;
  if (!native || typeof native.domDocument !== "function") {
    throw new Error("korvid: the DOM host bridge is not installed");
  }
  return native;
}

function parseEnvelope(json) {
  const result = JSON.parse(json);
  if (result === null || typeof result !== "object" || result.ok !== true) {
    const error =
      result !== null && typeof result === "object" && result.error
        ? result.error
        : { name: "Error", message: "malformed DOM bridge reply" };
    throw new DOMException(error.message, error.name);
  }
  return result;
}

function call(name, ...args) {
  const native = api();
  return parseEnvelope(native[name](...args));
}

const wrappers = new Map();
let documentWrapper = null;

function wrap(id) {
  if (id === null || id === undefined) {
    return null;
  }
  const existing = wrappers.get(id);
  if (existing !== undefined) {
    return existing;
  }
  const info = call("domKind", id);
  if (info.kind === "document") {
    if (documentWrapper === null) {
      return null;
    }
    if (documentWrapper._id === null) {
      documentWrapper._id = id;
    }
    wrappers.set(id, documentWrapper);
    return documentWrapper;
  }
  let wrapper;
  if (info.kind === "element") {
    wrapper = new Element(id, info.tag === null ? "" : info.tag, info.namespace ?? null);
  } else if (info.kind === "text") {
    wrapper = new Text(id);
  } else if (info.kind === "fragment") {
    wrapper = new DocumentFragment(id);
  } else {
    wrapper = new Comment(id);
  }
  wrappers.set(id, wrapper);
  return wrapper;
}

// `NodeList` and `HTMLCollection` are `Array` subclasses: numeric indices,
// `length`, iteration and `Array.isArray` work, and `item(i)` returns `null`
// out of range. They are snapshots, not live collections.
class NodeList extends Array {
  item(index) {
    const value = this[Number(index)];
    return value === undefined ? null : value;
  }
}

class HTMLCollection extends NodeList {}

function wrapList(ids, Collection) {
  const list = new Collection();
  for (const id of ids) {
    list.push(wrap(id));
  }
  return list;
}

// The nodes one wrapper insertion adds to the parent: a fragment contributes
// its children (the host moves them and empties the fragment); any other node
// is itself. Called before the host mutation so the children are still in the
// fragment.
function insertedNodesFor(node) {
  if (node instanceof DocumentFragment) {
    return Array.from(node.childNodes);
  }
  return [node];
}

function reportListenerError(error) {
  if (typeof console !== "undefined" && console !== null && typeof console.error === "function") {
    console.error(error);
  }
}

// `capture` is true for the capture phase, false for the bubble phase and
// null for the target phase (where both kinds run in registration order).
function invokeListeners(target, event, capture) {
  const listeners = target._listeners;
  if (!Array.isArray(listeners) || listeners.length === 0) {
    return;
  }
  const snapshot = listeners.slice();
  for (const record of snapshot) {
    if (record.removed || record.type !== event.type) {
      continue;
    }
    if (capture === true && record.capture !== true) {
      continue;
    }
    if (capture === false && record.capture === true) {
      continue;
    }
    if (record.once) {
      record.removed = true;
      const index = listeners.indexOf(record);
      if (index !== -1) {
        listeners.splice(index, 1);
      }
    }
    try {
      if (typeof record.callback === "function") {
        record.callback.call(target, event);
      } else {
        record.callback.handleEvent(event);
      }
    } catch (error) {
      reportListenerError(error);
    }
    if (event._stopImmediatePropagation) {
      break;
    }
  }
}

class Node extends PRELUDE_EVENT_TARGET {
  constructor(id) {
    super();
    this._id = id;
  }

  _handle() {
    if (this._id === null) {
      throw new Error("korvid/dom: wrapper has no host node");
    }
    return this._id;
  }

  get nodeType() {
    return 0;
  }

  get nodeName() {
    return "";
  }

  // Every node except the document itself reports the realm's document
  // wrapper; there is one document per realm in this layer.
  get ownerDocument() {
    return this.nodeType === 9 ? null : document;
  }

  get parentNode() {
    return wrap(call("domParent", this._handle()).id);
  }

  get parentElement() {
    const parent = this.parentNode;
    return parent !== null && parent.nodeType === 1 ? parent : null;
  }

  get childNodes() {
    return wrapList(call("domChildNodes", this._handle()).ids, NodeList);
  }

  get children() {
    return wrapList(call("domChildren", this._handle()).ids, HTMLCollection);
  }

  get childElementCount() {
    return call("domChildren", this._handle()).ids.length;
  }

  get firstChild() {
    const nodes = this.childNodes;
    return nodes.length > 0 ? nodes[0] : null;
  }

  get lastChild() {
    const nodes = this.childNodes;
    return nodes.length > 0 ? nodes[nodes.length - 1] : null;
  }

  get firstElementChild() {
    const nodes = this.children;
    return nodes.length > 0 ? nodes[0] : null;
  }

  get lastElementChild() {
    const nodes = this.children;
    return nodes.length > 0 ? nodes[nodes.length - 1] : null;
  }

  get nextSibling() {
    const parent = this.parentNode;
    if (parent === null) {
      return null;
    }
    const siblings = parent.childNodes;
    const index = siblings.indexOf(this);
    return index !== -1 && index + 1 < siblings.length ? siblings[index + 1] : null;
  }

  get previousSibling() {
    const parent = this.parentNode;
    if (parent === null) {
      return null;
    }
    const siblings = parent.childNodes;
    const index = siblings.indexOf(this);
    return index > 0 ? siblings[index - 1] : null;
  }

  get nextElementSibling() {
    const parent = this.parentNode;
    if (parent === null) {
      return null;
    }
    const siblings = parent.children;
    const index = siblings.indexOf(this);
    return index !== -1 && index + 1 < siblings.length ? siblings[index + 1] : null;
  }

  get previousElementSibling() {
    const parent = this.parentNode;
    if (parent === null) {
      return null;
    }
    const siblings = parent.children;
    const index = siblings.indexOf(this);
    return index > 0 ? siblings[index - 1] : null;
  }

  get isConnected() {
    return call("domIsConnected", this._handle()).connected === true;
  }

  // The host returns null for the document node (DOM `Document.textContent`
  // is null) and the concatenated text otherwise.
  get textContent() {
    return call("domGetTextContent", this._handle()).value;
  }

  set textContent(value) {
    const text = value === null || value === undefined ? "" : String(value);
    const kind = this.nodeType;
    if (kind === 3 || kind === 8) {
      this._setCharacterData(text);
      return;
    }
    if (kind === 9) {
      // The host rejects textContent on the document node (NotSupportedError);
      // the failed call records no mutation.
      call("domSetTextContent", this._handle(), text);
      return;
    }
    const matches = mutationMatches(this, "childList", null);
    let removedNodes = [];
    if (matches !== null) {
      removedNodes = Array.from(this.childNodes);
    }
    const result = call("domSetTextContent", this._handle(), text);
    scheduleResizeDrainIfObserved();
    if (matches !== null) {
      const addedNodes = result.textId === null || result.textId === undefined ? [] : [wrap(result.textId)];
      queueMutationRecords(
        matches,
        {
          type: "childList",
          target: this,
          addedNodes: addedNodes,
          removedNodes: removedNodes,
          previousSibling: null,
          nextSibling: null,
          attributeName: null,
          oldValueOption: null,
        },
        null,
      );
    }
  }

  // Replaces a text/comment node's data and records a characterData mutation;
  // the old value is only read when a matching observer asked for it.
  _setCharacterData(data) {
    const matches = mutationMatches(this, "characterData", null);
    let oldValue = null;
    if (matches !== null && mutationOldValueRequested(matches, "characterDataOldValue")) {
      oldValue = call("domGetTextContent", this._handle()).value ?? "";
    }
    call("domSetTextData", this._handle(), data);
    scheduleResizeDrainIfObserved();
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "characterData",
          target: this,
          addedNodes: [],
          removedNodes: [],
          previousSibling: null,
          nextSibling: null,
          attributeName: null,
          oldValueOption: "characterDataOldValue",
        },
        oldValue,
      );
    }
  }

  contains(other) {
    if (!(other instanceof Node)) {
      return false;
    }
    let current = other;
    while (current !== null) {
      if (current === this) {
        return true;
      }
      current = current.parentNode;
    }
    return false;
  }

  remove() {
    if (mutationObservationCount === 0) {
      call("domRemove", this._handle());
      scheduleResizeDrainIfObserved();
      return;
    }
    const parent = this.parentNode;
    if (parent === null) {
      call("domRemove", this._handle());
      return;
    }
    const matches = mutationMatches(parent, "childList", null);
    let previousSibling = null;
    let nextSibling = null;
    if (matches !== null) {
      const siblings = parent.childNodes;
      const index = siblings.indexOf(this);
      if (index > 0) {
        previousSibling = siblings[index - 1];
      }
      if (index !== -1 && index + 1 < siblings.length) {
        nextSibling = siblings[index + 1];
      }
    }
    call("domRemove", this._handle());
    scheduleResizeDrainIfObserved();
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "childList",
          target: parent,
          addedNodes: [],
          removedNodes: [this],
          previousSibling: previousSibling,
          nextSibling: nextSibling,
          attributeName: null,
          oldValueOption: null,
        },
        null,
      );
    }
  }

  appendChild(child) {
    if (!(child instanceof Node)) {
      throw new TypeError("Node.appendChild: argument is not a Node");
    }
    const matches = mutationMatches(this, "childList", null);
    let previousSibling = null;
    let addedNodes = null;
    if (matches !== null) {
      const siblings = this.childNodes;
      for (let index = siblings.length - 1; index >= 0; index--) {
        if (siblings[index] !== child) {
          previousSibling = siblings[index];
          break;
        }
      }
      addedNodes = insertedNodesFor(child);
    }
    const result = call("domAppendChild", this._handle(), child._handle());
    scheduleResizeDrainIfObserved();
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "childList",
          target: this,
          addedNodes: addedNodes,
          removedNodes: [],
          previousSibling: previousSibling,
          nextSibling: null,
          attributeName: null,
          oldValueOption: null,
        },
        null,
      );
    }
    return wrap(result.id);
  }

  insertBefore(node, reference) {
    if (!(node instanceof Node)) {
      throw new TypeError("Node.insertBefore: argument is not a Node");
    }
    let referenceNode = null;
    if (reference !== null && reference !== undefined) {
      if (!(reference instanceof Node)) {
        throw new TypeError("Node.insertBefore: reference is not a Node");
      }
      referenceNode = reference;
    }
    const referenceId = referenceNode === null ? null : referenceNode._handle();
    const noop = referenceNode === node;
    const matches = noop ? null : mutationMatches(this, "childList", null);
    let previousSibling = null;
    let nextSibling = null;
    let addedNodes = null;
    if (matches !== null) {
      addedNodes = insertedNodesFor(node);
      const siblings = this.childNodes;
      if (referenceNode === null) {
        for (let index = siblings.length - 1; index >= 0; index--) {
          if (siblings[index] !== node) {
            previousSibling = siblings[index];
            break;
          }
        }
      } else {
        const index = siblings.indexOf(referenceNode);
        if (index !== -1) {
          for (let back = index - 1; back >= 0; back--) {
            if (siblings[back] !== node) {
              previousSibling = siblings[back];
              break;
            }
          }
          nextSibling = referenceNode;
        }
      }
    }
    const result = call("domInsertBefore", this._handle(), node._handle(), referenceId);
    if (!noop) {
      scheduleResizeDrainIfObserved();
    }
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "childList",
          target: this,
          addedNodes: addedNodes,
          removedNodes: [],
          previousSibling: previousSibling,
          nextSibling: nextSibling,
          attributeName: null,
          oldValueOption: null,
        },
        null,
      );
    }
    return wrap(result.id);
  }

  removeChild(child) {
    if (!(child instanceof Node)) {
      throw new TypeError("Node.removeChild: argument is not a Node");
    }
    const matches = mutationMatches(this, "childList", null);
    let previousSibling = null;
    let nextSibling = null;
    if (matches !== null) {
      const siblings = this.childNodes;
      const index = siblings.indexOf(child);
      if (index > 0) {
        previousSibling = siblings[index - 1];
      }
      if (index !== -1 && index + 1 < siblings.length) {
        nextSibling = siblings[index + 1];
      }
    }
    const result = call("domRemoveChild", this._handle(), child._handle());
    scheduleResizeDrainIfObserved();
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "childList",
          target: this,
          addedNodes: [],
          removedNodes: [child],
          previousSibling: previousSibling,
          nextSibling: nextSibling,
          attributeName: null,
          oldValueOption: null,
        },
        null,
      );
    }
    return wrap(result.id);
  }

  replaceChild(newChild, oldChild) {
    if (!(newChild instanceof Node) || !(oldChild instanceof Node)) {
      throw new TypeError("Node.replaceChild: argument is not a Node");
    }
    const noop = newChild === oldChild;
    const matches = noop ? null : mutationMatches(this, "childList", null);
    let previousSibling = null;
    let nextSibling = null;
    let addedNodes = null;
    if (matches !== null) {
      const siblings = this.childNodes;
      const index = siblings.indexOf(oldChild);
      if (index > 0) {
        previousSibling = siblings[index - 1];
      }
      if (index !== -1 && index + 1 < siblings.length) {
        nextSibling = siblings[index + 1];
      }
      addedNodes = insertedNodesFor(newChild);
    }
    const result = call("domReplaceChild", this._handle(), newChild._handle(), oldChild._handle());
    if (!noop) {
      scheduleResizeDrainIfObserved();
    }
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "childList",
          target: this,
          addedNodes: addedNodes,
          removedNodes: [oldChild],
          previousSibling: previousSibling,
          nextSibling: nextSibling,
          attributeName: null,
          oldValueOption: null,
        },
        null,
      );
    }
    return wrap(result.id);
  }

  dispatchEvent(event) {
    if (!(event instanceof PRELUDE_EVENT)) {
      throw new TypeError("Node.dispatchEvent: argument is not an Event");
    }
    if (event._dispatching) {
      throw new DOMException("Node.dispatchEvent: event is already being dispatched", "InvalidStateError");
    }
    event._dispatching = true;
    event._target = this;
    event._currentTarget = null;
    event._stopPropagation = false;
    event._stopImmediatePropagation = false;
    const path = [];
    let current = this.parentNode;
    while (current !== null) {
      path.push(current);
      current = current.parentNode;
    }
    for (let index = path.length - 1; index >= 0; index--) {
      if (event._stopPropagation) {
        break;
      }
      event._eventPhase = PRELUDE_EVENT.CAPTURING_PHASE;
      event._currentTarget = path[index];
      invokeListeners(path[index], event, true);
    }
    if (!event._stopPropagation) {
      event._eventPhase = PRELUDE_EVENT.AT_TARGET;
      event._currentTarget = this;
      invokeListeners(this, event, null);
    }
    if (event._bubbles && !event._stopPropagation) {
      for (const node of path) {
        if (event._stopPropagation) {
          break;
        }
        event._eventPhase = PRELUDE_EVENT.BUBBLING_PHASE;
        event._currentTarget = node;
        invokeListeners(node, event, false);
      }
    }
    event._eventPhase = PRELUDE_EVENT.NONE;
    event._currentTarget = null;
    event._dispatching = false;
    return !event.defaultPrevented;
  }
}

class Element extends Node {
  constructor(id, tag, namespace = null) {
    super(id);
    this._tag = tag;
    this._namespaceURI = namespace;
    this._classList = null;
    this._style = null;
    this._context2d = null;
  }

  get nodeType() {
    return 1;
  }

  // The namespace recorded at creation: the HTML namespace for
  // `document.createElement`, the caller's namespace for `createElementNS`
  // (including `null`). SVG/MathML elements are plain boxes in this layer.
  get namespaceURI() {
    return this._namespaceURI;
  }

  get localName() {
    return this._tag;
  }

  get tagName() {
    return this._tag.toUpperCase();
  }

  get nodeName() {
    return this._tag;
  }

  get id() {
    return this.getAttribute("id") ?? "";
  }

  set id(value) {
    this.setAttribute("id", String(value));
  }

  get className() {
    return this.getAttribute("class") ?? "";
  }

  set className(value) {
    this.setAttribute("class", String(value));
  }

  get classList() {
    if (this._classList === null) {
      this._classList = new ClassList(this);
    }
    return this._classList;
  }

  getAttribute(name) {
    return call("domGetAttribute", this._handle(), String(name)).value;
  }

  setAttribute(name, value) {
    const attributeName = String(name).toLowerCase();
    const matches = mutationMatches(this, "attributes", attributeName);
    let oldValue = null;
    if (matches !== null && mutationOldValueRequested(matches, "attributeOldValue")) {
      oldValue = this.getAttribute(String(name));
    }
    call("domSetAttribute", this._handle(), String(name), String(value));
    scheduleResizeDrainIfObserved();
    if (matches !== null) {
      queueMutationRecords(
        matches,
        {
          type: "attributes",
          target: this,
          addedNodes: [],
          removedNodes: [],
          previousSibling: null,
          nextSibling: null,
          attributeName: attributeName,
          oldValueOption: "attributeOldValue",
        },
        oldValue,
      );
    }
  }

  removeAttribute(name) {
    const attributeName = String(name).toLowerCase();
    const matches = mutationMatches(this, "attributes", attributeName);
    let oldValue = null;
    let absent = false;
    if (matches !== null && mutationOldValueRequested(matches, "attributeOldValue")) {
      oldValue = this.getAttribute(String(name));
      absent = oldValue === null;
    }
    call("domRemoveAttribute", this._handle(), String(name));
    scheduleResizeDrainIfObserved();
    if (matches !== null && !absent) {
      queueMutationRecords(
        matches,
        {
          type: "attributes",
          target: this,
          addedNodes: [],
          removedNodes: [],
          previousSibling: null,
          nextSibling: null,
          attributeName: attributeName,
          oldValueOption: "attributeOldValue",
        },
        oldValue,
      );
    }
  }

  hasAttribute(name) {
    return call("domGetAttribute", this._handle(), String(name)).value !== null;
  }

  getAttributeNames() {
    return call("domAttributeNames", this._handle()).names.slice();
  }

  get style() {
    if (this._style === null) {
      this._style = createStyleDeclaration(this);
    }
    return this._style;
  }

  focus() {
    moveFocus(this);
  }

  blur() {
    document._ensureInitialized();
    const previous = wrap(call("domActiveElement").id);
    if (previous !== this) {
      return;
    }
    const result = call("domSetFocus", null);
    dispatchFocusChange(previous, wrap(result.id), false, result.previousFocused === true);
  }

  // --- Text editing (phase 3 slice 2) --------------------------------------
  // Plain-text editing model for <textarea> and contenteditable hosts: the
  // host owns the caret/selection/IME state and JS owns the DOM text and the
  // beforeinput/input events (`__korvid_dom_editor_apply`).

  get contentEditable() {
    const attribute = this.getAttribute("contenteditable");
    if (attribute === null) {
      return "inherit";
    }
    const lower = String(attribute).trim().toLowerCase();
    if (lower === "" || lower === "true") {
      return "true";
    }
    if (lower === "false") {
      return "false";
    }
    if (lower === "plaintext-only") {
      return "plaintext-only";
    }
    return "inherit";
  }

  set contentEditable(value) {
    const lower = String(value).trim().toLowerCase();
    if (lower === "" || lower === "true") {
      this.setAttribute("contenteditable", "true");
    } else if (lower === "false") {
      this.setAttribute("contenteditable", "false");
    } else if (lower === "plaintext-only") {
      this.setAttribute("contenteditable", "plaintext-only");
    } else if (lower === "inherit") {
      this.removeAttribute("contenteditable");
    }
  }

  get isContentEditable() {
    let current = this;
    while (current !== null && current.nodeType === 1) {
      const attribute = current.getAttribute("contenteditable");
      if (attribute !== null) {
        const lower = String(attribute).trim().toLowerCase();
        if (lower === "false") {
          return false;
        }
        if (lower === "" || lower === "true" || lower === "plaintext-only") {
          return true;
        }
      }
      current = current.parentElement;
    }
    return false;
  }

  // The prototype stores a <textarea>'s live value in its DOM text (one text
  // node) like a contenteditable host instead of a separate dirty-value flag,
  // so `value` and `defaultValue` are both the element's text content and
  // `value === defaultValue` always holds.
  get value() {
    return this.textContent ?? "";
  }

  set value(text) {
    this.textContent = text === null || text === undefined ? "" : String(text);
    call("domEditorTextChanged", this._handle());
  }

  get defaultValue() {
    return this.textContent ?? "";
  }

  set defaultValue(text) {
    this.textContent = text === null || text === undefined ? "" : String(text);
    call("domEditorTextChanged", this._handle());
  }

  get selectionStart() {
    const state = call("domEditorSelection", this._handle());
    return state.active === true ? state.start : 0;
  }

  set selectionStart(value) {
    const state = call("domEditorSelection", this._handle());
    if (state.active !== true) {
      return;
    }
    const start = clampUtf16Offset(value, state.length);
    const end = Math.max(start, state.end);
    call("domEditorSetSelection", this._handle(), start, end, false);
  }

  get selectionEnd() {
    const state = call("domEditorSelection", this._handle());
    return state.active === true ? state.end : 0;
  }

  set selectionEnd(value) {
    const state = call("domEditorSelection", this._handle());
    if (state.active !== true) {
      return;
    }
    const end = clampUtf16Offset(value, state.length);
    const start = Math.min(end, state.start);
    call("domEditorSetSelection", this._handle(), start, end, end < state.start);
  }

  get selectionDirection() {
    const state = call("domEditorSelection", this._handle());
    if (state.active !== true) {
      return "none";
    }
    return state.backward === true ? "backward" : "forward";
  }

  set selectionDirection(value) {
    const direction = String(value).toLowerCase();
    if (direction !== "forward" && direction !== "backward") {
      return;
    }
    const state = call("domEditorSelection", this._handle());
    if (state.active !== true) {
      return;
    }
    call("domEditorSetSelection", this._handle(), state.start, state.end, direction === "backward");
  }

  getBoundingClientRect() {
    const bounds = call("domBounds", this._handle()).bounds;
    scheduleResizeDrainIfObserved();
    if (bounds === null || bounds === undefined) {
      return domRect(0, 0, 0, 0);
    }
    return domRect(bounds.x, bounds.y, bounds.width, bounds.height);
  }

  // `offsetWidth`/`offsetHeight` are layout metrics: transforms of the
  // element and its ancestors do not change them, unlike `getBoundingClientRect`.
  get offsetWidth() {
    const bounds = call("domLayoutBounds", this._handle()).bounds;
    scheduleResizeDrainIfObserved();
    return bounds === null || bounds === undefined ? 0 : bounds.width;
  }

  get offsetHeight() {
    const bounds = call("domLayoutBounds", this._handle()).bounds;
    scheduleResizeDrainIfObserved();
    return bounds === null || bounds === undefined ? 0 : bounds.height;
  }

  get offsetLeft() {
    const bounds = call("domLayoutBounds", this._handle()).bounds;
    scheduleResizeDrainIfObserved();
    return bounds === null || bounds === undefined ? 0 : bounds.x;
  }

  get offsetTop() {
    const bounds = call("domLayoutBounds", this._handle()).bounds;
    scheduleResizeDrainIfObserved();
    return bounds === null || bounds === undefined ? 0 : bounds.y;
  }

  // Phase 1 defines the client box as the padding box: the border box minus
  // the computed border widths. There is no scrollbar gutter yet.
  get clientWidth() {
    return this._clientSize("width", "border-left-width", "border-right-width");
  }

  get clientHeight() {
    return this._clientSize("height", "border-top-width", "border-bottom-width");
  }

  _clientSize(axis, borderStart, borderEnd) {
    // The client box is a layout metric (unaffected by transforms).
    const bounds = call("domLayoutBounds", this._handle()).bounds;
    scheduleResizeDrainIfObserved();
    const size = bounds === null || bounds === undefined ? 0 : bounds[axis];
    const style = getComputedStyle(this);
    return Math.max(
      0,
      size - pxValue(style.getPropertyValue(borderStart)) - pxValue(style.getPropertyValue(borderEnd)),
    );
  }

  get scrollTop() {
    const metrics = call("domScrollMetrics", this._handle());
    scheduleResizeDrainIfObserved();
    return metrics.scrollTop;
  }

  set scrollTop(value) {
    const top = scrollNumber(value, "Element.scrollTop");
    const metrics = call("domScrollMetrics", this._handle());
    this._applyScroll(metrics.scrollLeft, top);
  }

  get scrollLeft() {
    const metrics = call("domScrollMetrics", this._handle());
    scheduleResizeDrainIfObserved();
    return metrics.scrollLeft;
  }

  set scrollLeft(value) {
    const left = scrollNumber(value, "Element.scrollLeft");
    const metrics = call("domScrollMetrics", this._handle());
    this._applyScroll(left, metrics.scrollTop);
  }

  get scrollWidth() {
    const metrics = call("domScrollMetrics", this._handle());
    scheduleResizeDrainIfObserved();
    return metrics.scrollWidth;
  }

  get scrollHeight() {
    const metrics = call("domScrollMetrics", this._handle());
    scheduleResizeDrainIfObserved();
    return metrics.scrollHeight;
  }

  // A changed offset dispatches `scroll` synchronously here; browsers queue it
  // to the next frame (documented phase-2 simplification).
  _applyScroll(left, top) {
    const result = call("domScrollTo", this._handle(), left, top);
    if (result.changed === true) {
      this.dispatchEvent(makeDomEvent("scroll", false, false));
    }
    return result;
  }

  scrollTo(first, second) {
    const target = parseScrollArguments(first, second, "Element.scrollTo");
    const metrics = call("domScrollMetrics", this._handle());
    const left = target.left === undefined ? metrics.scrollLeft : target.left;
    const top = target.top === undefined ? metrics.scrollTop : target.top;
    this._applyScroll(left, top);
  }

  scrollBy(first, second) {
    const delta = parseScrollArguments(first, second, "Element.scrollBy");
    const metrics = call("domScrollMetrics", this._handle());
    const left = metrics.scrollLeft + (delta.left === undefined ? 0 : delta.left);
    const top = metrics.scrollTop + (delta.top === undefined ? 0 : delta.top);
    this._applyScroll(left, top);
  }

  scrollIntoView(options) {
    // Minimal phase-2 behaviour: `block`/`inline`/`behavior` are ignored and
    // an element outside a scroller's padding box is aligned to its top/left
    // origin; already visible elements do not scroll.
    void options;
    const result = call("domScrollIntoView", this._handle());
    for (const id of result.scrolled) {
      const node = wrap(id);
      if (node !== null) {
        node.dispatchEvent(makeDomEvent("scroll", false, false));
      }
    }
  }

  querySelector(selector) {
    return wrap(call("domQuerySelector", this._handle(), String(selector)).id);
  }

  querySelectorAll(selector) {
    return wrapList(call("domQuerySelectorAll", this._handle(), String(selector)).ids, NodeList);
  }

  matches(selector) {
    return call("domMatches", this._handle(), String(selector)).matches === true;
  }

  getElementsByTagName(tag) {
    return wrapList(call("domElementsByTag", this._handle(), String(tag)).ids, HTMLCollection);
  }

  // `<canvas>` is the shared `Element` class: there is no separate
  // `HTMLCanvasElement` (`instanceof HTMLCanvasElement` is not provided). On a
  // non-canvas element `getContext` returns null where a browser throws
  // TypeError, and an unsupported context id ("webgl", ...) returns null too.
  getContext(contextId) {
    if (this._tag !== "canvas" || String(contextId) !== "2d") {
      return null;
    }
    if (this._context2d === null) {
      this._context2d = new CanvasRenderingContext2D(this);
    }
    return this._context2d;
  }

  // `width`/`height` are the canvas bitmap size attributes. On any element the
  // getter reflects the attribute (HTML defaults 300/150, invalid values fall
  // back to the default); setting them converts per WebIDL `unsigned long` with
  // the documented rule (negative and non-finite become 0) and, on a canvas,
  // clears the recorded bitmap.
  get width() {
    return canvasDimension(this.getAttribute("width"), CANVAS_DEFAULT_WIDTH);
  }

  set width(value) {
    this.setAttribute("width", String(toCanvasDimension(value)));
    if (this._tag === "canvas") {
      call("domCanvasReset", this._handle());
    }
  }

  get height() {
    return canvasDimension(this.getAttribute("height"), CANVAS_DEFAULT_HEIGHT);
  }

  set height(value) {
    this.setAttribute("height", String(toCanvasDimension(value)));
    if (this._tag === "canvas") {
      call("domCanvasReset", this._handle());
    }
  }
}

const CANVAS_DEFAULT_WIDTH = 300;
const CANVAS_DEFAULT_HEIGHT = 150;
const CANVAS_MAX_DIMENSION = 4294967295;

// Clamps a selection offset (UTF-16 code units) to `0..length`; non-finite or
// negative values become 0.
function clampUtf16Offset(value, length) {
  const number = Number(value);
  if (!Number.isFinite(number) || number <= 0) {
    return 0;
  }
  const limit = Number.isFinite(length) && length > 0 ? Math.trunc(length) : 0;
  return Math.min(Math.trunc(number), limit);
}

function canvasDimension(value, fallback) {
  if (value === null || value === undefined) {
    return fallback;
  }
  const text = String(value).trim();
  if (text.length === 0 || !/^[0-9]+$/.test(text)) {
    return fallback;
  }
  const number = Number(text);
  if (!Number.isSafeInteger(number) || number > CANVAS_MAX_DIMENSION) {
    return fallback;
  }
  return number;
}

// WebIDL `unsigned long` conversion with the documented prototype rule:
// truncate toward zero, negative and non-finite values become 0.
function toCanvasDimension(value) {
  const number = Number(value);
  if (!Number.isFinite(number) || number <= 0) {
    return 0;
  }
  return Math.min(Math.trunc(number), CANVAS_MAX_DIMENSION);
}

// The 2D context prototype (ADR 030 phase 3): it records a display list through
// the host bridge instead of rasterizing. Every coordinate is transformed by
// the context's own translate/scale before it is recorded, so the host stores
// absolute bitmap-space coordinates and the painter only applies the
// bitmap-to-content-box scale. `rotate`, arcs, curves, images, gradients,
// `strokeText` and `globalCompositeOperation` are omitted, not stubbed: GPUI's
// paint layer is axis-aligned (the same reason CSS `transform: rotate()` is
// rejected). The class is not exported or installed as a global; it is reached
// through `canvas.getContext("2d")`.
class CanvasRenderingContext2D {
  constructor(canvas) {
    this._canvas = canvas;
    this._stack = [];
    this._path = [];
    this._state = createCanvasState();
  }

  _handle() {
    return this._canvas._handle();
  }

  _record(op) {
    call("domCanvasOp", this._handle(), JSON.stringify(op));
  }

  _mapX(x) {
    return x * this._state.scaleX + this._state.translateX;
  }

  _mapY(y) {
    return y * this._state.scaleY + this._state.translateY;
  }

  // The transform paints the stroke in user space; a non-uniform scale is a
  // recorded approximation (the smaller axis factor, like border radii).
  _scaledLineWidth() {
    const scale = Math.min(Math.abs(this._state.scaleX), Math.abs(this._state.scaleY));
    return this._state.lineWidth * scale;
  }

  // `globalAlpha` is baked into the recorded colour so the host display list
  // carries the final alpha (the host parses the sender's `rgba()`).
  _colour(style) {
    const alpha = style.a * this._state.globalAlpha;
    return "rgba(" + style.r + ", " + style.g + ", " + style.b + ", " + alpha + ")";
  }

  _font() {
    return {
      fontSize: this._state.fontSize * Math.abs(this._state.scaleY),
      fontWeight: this._state.fontWeight,
      fontFamily: this._state.fontFamily,
    };
  }

  _rect(x, y, width, height) {
    const values = [Number(x), Number(y), Number(width), Number(height)];
    for (const value of values) {
      if (!Number.isFinite(value)) {
        return null;
      }
    }
    const [rx, ry, rw, rh] = values;
    const x0 = this._mapX(Math.min(rx, rx + rw));
    const x1 = this._mapX(Math.max(rx, rx + rw));
    const y0 = this._mapY(Math.min(ry, ry + rh));
    const y1 = this._mapY(Math.max(ry, ry + rh));
    return [Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0)];
  }

  get fillStyle() {
    return this._state.fillStyle.css;
  }

  set fillStyle(value) {
    const colour = parseCanvasColor(this._canvas, value);
    if (colour !== null) {
      this._state.fillStyle = colour;
    }
  }

  get strokeStyle() {
    return this._state.strokeStyle.css;
  }

  set strokeStyle(value) {
    const colour = parseCanvasColor(this._canvas, value);
    if (colour !== null) {
      this._state.strokeStyle = colour;
    }
  }

  get lineWidth() {
    return this._state.lineWidth;
  }

  set lineWidth(value) {
    const number = Number(value);
    if (Number.isFinite(number) && number > 0) {
      this._state.lineWidth = number;
    }
  }

  get font() {
    const weight = this._state.fontWeight >= 700 ? "bold " : "";
    const family = this._state.fontFamily === null ? "sans-serif" : this._state.fontFamily;
    return weight + this._state.fontSize + "px " + family;
  }

  set font(value) {
    const parsed = parseCanvasFont(value);
    if (parsed !== null) {
      this._state.fontSize = parsed.fontSize;
      this._state.fontWeight = parsed.fontWeight;
      this._state.fontFamily = parsed.fontFamily;
    }
  }

  get textAlign() {
    return this._state.textAlign;
  }

  set textAlign(value) {
    const text = String(value);
    if (text === "left" || text === "center" || text === "right") {
      this._state.textAlign = text;
    }
  }

  get textBaseline() {
    return this._state.textBaseline;
  }

  set textBaseline(value) {
    const text = String(value);
    if (text === "alphabetic" || text === "top" || text === "middle") {
      this._state.textBaseline = text;
    }
  }

  get globalAlpha() {
    return this._state.globalAlpha;
  }

  set globalAlpha(value) {
    const number = Number(value);
    if (Number.isFinite(number)) {
      this._state.globalAlpha = Math.min(1, Math.max(0, number));
    }
  }

  save() {
    const state = this._state;
    this._stack.push({
      fillStyle: state.fillStyle,
      strokeStyle: state.strokeStyle,
      lineWidth: state.lineWidth,
      fontSize: state.fontSize,
      fontWeight: state.fontWeight,
      fontFamily: state.fontFamily,
      textAlign: state.textAlign,
      textBaseline: state.textBaseline,
      globalAlpha: state.globalAlpha,
      translateX: state.translateX,
      translateY: state.translateY,
      scaleX: state.scaleX,
      scaleY: state.scaleY,
    });
  }

  restore() {
    const saved = this._stack.pop();
    if (saved !== undefined) {
      this._state = saved;
    }
  }

  translate(dx, dy) {
    const x = Number(dx);
    const y = Number(dy);
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
      return;
    }
    const state = this._state;
    state.translateX += state.scaleX * x;
    state.translateY += state.scaleY * y;
  }

  scale(sx, sy) {
    const x = Number(sx);
    const y = Number(sy);
    if (!Number.isFinite(x) || !Number.isFinite(y)) {
      return;
    }
    this._state.scaleX *= x;
    this._state.scaleY *= y;
  }

  fillRect(x, y, width, height) {
    const rect = this._rect(x, y, width, height);
    if (rect === null) {
      return;
    }
    this._record({ op: "fillRect", rect, color: this._colour(this._state.fillStyle) });
  }

  strokeRect(x, y, width, height) {
    const rect = this._rect(x, y, width, height);
    if (rect === null) {
      return;
    }
    this._record({
      op: "strokeRect",
      rect,
      color: this._colour(this._state.strokeStyle),
      lineWidth: this._scaledLineWidth(),
    });
  }

  clearRect(x, y, width, height) {
    const rect = this._rect(x, y, width, height);
    if (rect === null) {
      return;
    }
    this._record({ op: "clearRect", rect });
  }

  beginPath() {
    this._path = [];
  }

  moveTo(x, y) {
    this._pushPathPoint("M", x, y);
  }

  lineTo(x, y) {
    this._pushPathPoint("L", x, y);
  }

  closePath() {
    if (this._path.length > 0 && this._path[this._path.length - 1][0] !== "Z") {
      this._path.push(["Z"]);
    }
  }

  rect(x, y, width, height) {
    const rect = this._rect(x, y, width, height);
    if (rect === null) {
      return;
    }
    const [left, top, widthPx, heightPx] = rect;
    this._pushTransformed("M", left, top);
    this._pushTransformed("L", left + widthPx, top);
    this._pushTransformed("L", left + widthPx, top + heightPx);
    this._pushTransformed("L", left, top + heightPx);
    this.closePath();
  }

  _pushPathPoint(tag, x, y) {
    const px = Number(x);
    const py = Number(y);
    if (!Number.isFinite(px) || !Number.isFinite(py)) {
      return;
    }
    this._pushTransformed(tag, this._mapX(px), this._mapY(py));
  }

  // Path points are stored in bitmap space already transformed: a canvas path
  // is transformed when its points are added, not when it is painted.
  _pushTransformed(tag, x, y) {
    this._path.push([tag, x, y]);
  }

  fill() {
    if (this._path.length === 0) {
      return;
    }
    this._record({ op: "fillPath", path: this._path.slice(), color: this._colour(this._state.fillStyle) });
  }

  stroke() {
    if (this._path.length === 0) {
      return;
    }
    this._record({
      op: "strokePath",
      path: this._path.slice(),
      color: this._colour(this._state.strokeStyle),
      lineWidth: this._scaledLineWidth(),
    });
  }

  fillText(text, x, y, maxWidth) {
    // `maxWidth` is ignored in the prototype.
    void maxWidth;
    const px = Number(x);
    const py = Number(y);
    if (!Number.isFinite(px) || !Number.isFinite(py)) {
      return;
    }
    const content = String(text);
    if (content.length === 0) {
      return;
    }
    this._record({
      op: "fillText",
      x: this._mapX(px),
      y: this._mapY(py),
      text: content,
      color: this._colour(this._state.fillStyle),
      style: this._font(),
      align: this._state.textAlign,
      baseline: this._state.textBaseline,
    });
  }

  // The width is measured by the host's text system at the context's current
  // font size, in bitmap-space px: neither the context transform nor the
  // bitmap-to-box scale is applied (as in a browser).
  measureText(text) {
    const reply = call("domCanvasMeasureText", this._handle(), String(text), JSON.stringify(this._font()));
    return { width: reply.width };
  }
}

function createCanvasState() {
  const black = { css: "#000000", r: 0, g: 0, b: 0, a: 1 };
  return {
    fillStyle: black,
    strokeStyle: black,
    lineWidth: 1,
    fontSize: 10,
    fontWeight: 400,
    fontFamily: null,
    textAlign: "left",
    textBaseline: "alphabetic",
    globalAlpha: 1,
    translateX: 0,
    translateY: 0,
    scaleX: 1,
    scaleY: 1,
  };
}

// Colour assignments are validated by the host parser (`web::Rgba::parse`);
// an invalid value is ignored and keeps the previous colour.
function parseCanvasColor(canvas, value) {
  if (typeof value !== "string") {
    return null;
  }
  const text = value.trim();
  if (text.length === 0) {
    return null;
  }
  let reply;
  try {
    reply = call("domCanvasColor", canvas._handle(), text);
  } catch (error) {
    return null;
  }
  const channels = reply.color;
  if (!Array.isArray(channels) || channels.length !== 4) {
    return null;
  }
  return { css: text, r: channels[0], g: channels[1], b: channels[2], a: channels[3] };
}

// The CSS font shorthand subset: `[normal|bold] <size>px <family...>`.
function parseCanvasFont(value) {
  if (typeof value !== "string") {
    return null;
  }
  const tokens = value.trim().split(/\s+/).filter((token) => token.length > 0);
  if (tokens.length < 3) {
    return null;
  }
  let index = 0;
  let fontWeight = 400;
  const first = tokens[0].toLowerCase();
  if (first === "normal") {
    index = 1;
  } else if (first === "bold") {
    fontWeight = 700;
    index = 1;
  }
  const match = /^([0-9]+(?:\.[0-9]+)?)px$/i.exec(tokens[index]);
  if (match === null) {
    return null;
  }
  const fontSize = Number(match[1]);
  if (!Number.isFinite(fontSize) || fontSize <= 0) {
    return null;
  }
  const fontFamily = tokens.slice(index + 1).join(" ").trim();
  if (fontFamily.length === 0) {
    return null;
  }
  return { fontSize, fontWeight, fontFamily };
}

class Text extends Node {
  constructor(id) {
    super(id);
  }

  get nodeType() {
    return 3;
  }

  get nodeName() {
    return "#text";
  }

  get data() {
    return call("domGetTextContent", this._handle()).value ?? "";
  }

  set data(value) {
    this._setCharacterData(value === null || value === undefined ? "" : String(value));
  }

  get nodeValue() {
    return this.data;
  }

  set nodeValue(value) {
    this.data = value;
  }

  get length() {
    return this.data.length;
  }
}

class Comment extends Node {
  constructor(id) {
    super(id);
  }

  get nodeType() {
    return 8;
  }

  get nodeName() {
    return "#comment";
  }

  get data() {
    return call("domGetTextContent", this._handle()).value ?? "";
  }

  set data(value) {
    this._setCharacterData(value === null || value === undefined ? "" : String(value));
  }

  get nodeValue() {
    return this.data;
  }

  set nodeValue(value) {
    this.data = value;
  }
}

class Document extends Node {
  constructor() {
    super(null);
    this._treeReady = false;
    this._documentElement = null;
    this._head = null;
    this._body = null;
  }

  // The host document node id is resolved on first use so the module can be
  // evaluated without touching the bridge (compiled build-time evaluation).
  // The initial tree mirrors a browser's: <html> under the document, <head>
  // then <body> under <html>.
  _ensureInitialized() {
    if (this._treeReady) {
      return;
    }
    if (this._id === null) {
      this._id = call("domDocument").id;
      wrappers.set(this._id, this);
    }
    this._treeReady = true;
    const html = this.createElement("html");
    this.appendChild(html);
    const head = this.createElement("head");
    html.appendChild(head);
    const body = this.createElement("body");
    html.appendChild(body);
    this._documentElement = html;
    this._head = head;
    this._body = body;
  }

  _handle() {
    this._ensureInitialized();
    return super._handle();
  }

  get nodeType() {
    return 9;
  }

  get nodeName() {
    return "#document";
  }

  get documentElement() {
    this._ensureInitialized();
    return this._documentElement;
  }

  get head() {
    this._ensureInitialized();
    return this._head;
  }

  get body() {
    this._ensureInitialized();
    return this._body;
  }

  get defaultView() {
    return windowObject;
  }

  // The document is evaluated after load in this layer, so the readiness and
  // visibility milestones are constants; there is no script loader, so no
  // current script element.
  get readyState() {
    return "complete";
  }

  get visibilityState() {
    return "visible";
  }

  get hidden() {
    return false;
  }

  get currentScript() {
    return null;
  }

  // Host-backed: true when a GPUI window painting this document is the app's
  // active window. A headless host registers no DOM window and reports false.
  hasFocus() {
    return call("domHasFocus").focused === true;
  }

  get activeElement() {
    this._ensureInitialized();
    return wrap(call("domActiveElement").id);
  }

  // Returns the topmost element at the viewport point `(x, y)`, or null. The
  // host forces pending style/layout work before hit-testing.
  elementFromPoint(x, y) {
    const id = call("domElementFromPoint", Number(x), Number(y)).id;
    scheduleResizeDrainIfObserved();
    return wrap(id);
  }

  createElement(tag) {
    this._ensureInitialized();
    return wrap(call("domCreateElement", String(tag)).id);
  }

  // `namespace` is a string or `null`/`undefined` (WebIDL `DOMString?`); the
  // qualified name is lowercased by the host and the recorded namespace is
  // reported by `Element.namespaceURI`. SVG/MathML elements are plain boxes:
  // there is no SVG renderer in this layer.
  createElementNS(namespace, qualifiedName) {
    if (namespace !== null && namespace !== undefined && typeof namespace !== "string") {
      throw new TypeError("Document.createElementNS: namespace must be a string or null");
    }
    if (typeof qualifiedName !== "string") {
      throw new TypeError("Document.createElementNS: qualifiedName must be a string");
    }
    this._ensureInitialized();
    const uri = namespace === undefined ? null : namespace;
    return wrap(call("domCreateElementNS", qualifiedName, uri).id);
  }

  // `Document.createEvent(interfaceName)` returns an uninitialized event that
  // is initialized with `initEvent`/`initCustomEvent`. Only "Event" and
  // "CustomEvent" exist in this layer; any other interface name throws
  // `NotSupportedError`.
  createEvent(interfaceName) {
    const name = String(interfaceName);
    if (name === "Event") {
      return new PRELUDE_EVENT("");
    }
    if (name === "CustomEvent") {
      return new PRELUDE_CUSTOM_EVENT("");
    }
    throw new DOMException(
      `Document.createEvent: unsupported event interface \`${name}\``,
      "NotSupportedError",
    );
  }

  createDocumentFragment() {
    this._ensureInitialized();
    return wrap(call("domCreateDocumentFragment").id);
  }

  createTextNode(text) {
    return wrap(call("domCreateText", text === null || text === undefined ? "" : String(text)).id);
  }

  createComment(text) {
    return wrap(call("domCreateComment", text === null || text === undefined ? "" : String(text)).id);
  }

  getElementById(id) {
    return wrap(call("domFindById", String(id)).id);
  }

  querySelector(selector) {
    return wrap(call("domQuerySelector", this._handle(), String(selector)).id);
  }

  querySelectorAll(selector) {
    return wrapList(call("domQuerySelectorAll", this._handle(), String(selector)).ids, NodeList);
  }

  getElementsByTagName(tag) {
    return wrapList(call("domElementsByTag", this._handle(), String(tag)).ids, HTMLCollection);
  }

  get title() {
    const titles = this.getElementsByTagName("title");
    return titles.length > 0 ? (titles[0].textContent ?? "") : "";
  }

  set title(value) {
    this._ensureInitialized();
    const titles = this.getElementsByTagName("title");
    let title = titles.length > 0 ? titles[0] : null;
    if (title === null) {
      title = this.createElement("title");
      this._head.appendChild(title);
    }
    title.textContent = String(value);
  }
}

// A detached container of nodes. The host inserts its children in order when
// the fragment is appended/inserted/replaced and leaves the fragment empty; a
// fragment is never a child of another node, so `parentNode` is always null for
// the fragment itself and `isConnected` is always false for it (its children
// become connected when they move into the parent). Its own children report
// the fragment as `parentNode` while detached.
class DocumentFragment extends Node {
  constructor(id) {
    super(id);
  }

  get nodeType() {
    return 11;
  }

  get nodeName() {
    return "#document-fragment";
  }

  querySelector(selector) {
    return wrap(call("domQuerySelector", this._handle(), String(selector)).id);
  }

  querySelectorAll(selector) {
    return wrapList(call("domQuerySelectorAll", this._handle(), String(selector)).ids, NodeList);
  }

  getElementById(id) {
    return wrap(call("domFindByIdIn", this._handle(), String(id)).id);
  }
}

function validToken(token, method) {
  const text = String(token);
  if (text.length === 0 || /\s/.test(text)) {
    throw new DOMException(`${method}: \`${text}\` is not a valid token`, "InvalidCharacterError");
  }
  return text;
}

class ClassList {
  constructor(element) {
    this._element = element;
  }

  _tokens() {
    const attribute = this._element.getAttribute("class");
    if (attribute === null) {
      return [];
    }
    return attribute.split(/\s+/).filter((token) => token.length > 0);
  }

  _write(tokens) {
    this._element.setAttribute("class", tokens.join(" "));
  }

  get length() {
    return this._tokens().length;
  }

  item(index) {
    const tokens = this._tokens();
    const position = Number(index);
    return position >= 0 && position < tokens.length ? tokens[position] : null;
  }

  contains(token) {
    return this._tokens().includes(String(token));
  }

  add(...tokens) {
    const current = this._tokens();
    for (const token of tokens) {
      const text = validToken(token, "DOMTokenList.add");
      if (!current.includes(text)) {
        current.push(text);
      }
    }
    this._write(current);
  }

  remove(...tokens) {
    const removed = [];
    for (const token of tokens) {
      removed.push(validToken(token, "DOMTokenList.remove"));
    }
    this._write(this._tokens().filter((token) => !removed.includes(token)));
  }

  toggle(token, force = undefined) {
    const text = validToken(token, "DOMTokenList.toggle");
    const current = this._tokens();
    const present = current.includes(text);
    if (force === undefined) {
      if (present) {
        this._write(current.filter((entry) => entry !== text));
        return false;
      }
      current.push(text);
      this._write(current);
      return true;
    }
    if (force) {
      if (!present) {
        current.push(text);
        this._write(current);
      }
      return true;
    }
    if (present) {
      this._write(current.filter((entry) => entry !== text));
    }
    return false;
  }

  replace(oldToken, newToken) {
    const oldText = validToken(oldToken, "DOMTokenList.replace");
    const newText = validToken(newToken, "DOMTokenList.replace");
    const current = this._tokens();
    const index = current.indexOf(oldText);
    if (index === -1) {
      return false;
    }
    current[index] = newText;
    const deduped = [];
    for (const token of current) {
      if (!deduped.includes(token)) {
        deduped.push(token);
      }
    }
    this._write(deduped);
    return true;
  }

  toString() {
    return this._tokens().join(" ");
  }
}

Object.defineProperty(ClassList.prototype, Symbol.iterator, {
  value: function () {
    return this._tokens()[Symbol.iterator]();
  },
  writable: true,
  configurable: true,
});

function parseDeclarations(text) {
  const declarations = [];
  if (typeof text !== "string" || text.length === 0) {
    return declarations;
  }
  for (const part of text.split(";")) {
    const colon = part.indexOf(":");
    if (colon === -1) {
      continue;
    }
    const name = normalizePropertyName(part.slice(0, colon));
    if (name.length === 0) {
      continue;
    }
    let value = part.slice(colon + 1).trim();
    let important = false;
    if (/!important\s*$/i.test(value)) {
      important = true;
      value = value.replace(/!important\s*$/i, "").trim();
    }
    if (value.length === 0 && !name.startsWith("--")) {
      continue;
    }
    const declaration = { name: name, value: value, important: important };
    const existing = declarations.findIndex((entry) => entry.name === name);
    if (existing === -1) {
      declarations.push(declaration);
    } else {
      declarations[existing] = declaration;
    }
  }
  return declarations;
}

// CSS property names are ASCII case-insensitive, except custom properties
// (`--name`), which keep their exact case.
function normalizePropertyName(name) {
  const text = String(name).trim();
  return text.startsWith("--") ? text : text.toLowerCase();
}

function serializeDeclarations(declarations) {
  return declarations
    .map((declaration) => `${declaration.name}: ${declaration.value}${declaration.important ? " !important" : ""};`)
    .join(" ");
}

function camelToKebab(name) {
  return name.replace(/[A-Z]/g, (letter) => "-" + letter.toLowerCase());
}

function writeStyleAttribute(element, declarations) {
  const text = serializeDeclarations(declarations);
  if (text.length === 0) {
    element.removeAttribute("style");
  } else {
    element.setAttribute("style", text);
  }
}

// Inline style: a CSSStyleDeclaration-like proxy over the element's `style`
// attribute. Declarations round-trip through the attribute; the cascade
// decides which ones apply (unknown properties warn and drop on the host).
function createStyleDeclaration(element) {
  const target = {
    get cssText() {
      return serializeDeclarations(parseDeclarations(element.getAttribute("style") ?? ""));
    },

    set cssText(value) {
      writeStyleAttribute(element, parseDeclarations(value === null || value === undefined ? "" : String(value)));
    },

    setProperty(name, value, priority = "") {
      const property = normalizePropertyName(name);
      if (property.length === 0) {
        return;
      }
      const declarations = parseDeclarations(element.getAttribute("style") ?? "");
      const index = declarations.findIndex((declaration) => declaration.name === property);
      const text = value === null || value === undefined ? "" : String(value).trim();
      if (text.length === 0) {
        if (index !== -1) {
          declarations.splice(index, 1);
        }
      } else {
        const declaration = {
          name: property,
          value: text,
          important: String(priority).trim().toLowerCase() === "important",
        };
        if (index === -1) {
          declarations.push(declaration);
        } else {
          declarations[index] = declaration;
        }
      }
      writeStyleAttribute(element, declarations);
    },

    getPropertyValue(name) {
      const property = normalizePropertyName(name);
      const declaration = parseDeclarations(element.getAttribute("style") ?? "").find(
        (entry) => entry.name === property,
      );
      return declaration === undefined ? "" : declaration.value;
    },

    removeProperty(name) {
      const property = normalizePropertyName(name);
      const declarations = parseDeclarations(element.getAttribute("style") ?? "");
      const index = declarations.findIndex((declaration) => declaration.name === property);
      if (index === -1) {
        return "";
      }
      const previous = declarations[index].value;
      declarations.splice(index, 1);
      writeStyleAttribute(element, declarations);
      return previous;
    },
  };
  return new Proxy(target, {
    get(object, key) {
      if (typeof key !== "string") {
        return object[key];
      }
      if (key in object) {
        return object[key];
      }
      return object.getPropertyValue(key.startsWith("--") ? key : camelToKebab(key));
    },
    set(object, key, value) {
      if (key === "cssText") {
        object.cssText = value;
        return true;
      }
      if (typeof key === "string" && key in object) {
        object[key] = value;
        return true;
      }
      if (typeof key !== "string") {
        return false;
      }
      const property = key.startsWith("--") ? key : camelToKebab(key);
      object.setProperty(property, value === null || value === undefined ? "" : String(value));
      return true;
    },
  });
}

// Read-only computed style view over the host's serialized property map,
// which includes the element's resolved custom properties under their exact
// `--name` keys.
function createComputedStyle(styleMap) {
  const target = {
    getPropertyValue(name) {
      const property = normalizePropertyName(name);
      return Object.prototype.hasOwnProperty.call(styleMap, property) ? styleMap[property] : "";
    },
  };
  return new Proxy(target, {
    get(object, key) {
      if (typeof key !== "string") {
        return object[key];
      }
      if (key in object) {
        return object[key];
      }
      const property = key.startsWith("--") ? key : camelToKebab(key);
      return Object.prototype.hasOwnProperty.call(styleMap, property) ? styleMap[property] : "";
    },
  });
}

function getComputedStyle(element) {
  if (!(element instanceof Element)) {
    throw new TypeError("getComputedStyle: argument is not an Element");
  }
  const result = call("domComputedStyle", element._handle());
  return createComputedStyle(result.style);
}

const BUTTON_INDEX = { left: 0, middle: 1, right: 2, back: 3, forward: 4 };

function makeDomEvent(type, bubbles, cancelable) {
  return new PRELUDE_EVENT(type, { bubbles: bubbles, cancelable: cancelable });
}

function applyModifiers(event, modifiers) {
  event.shiftKey = Boolean(modifiers !== null && modifiers !== undefined && modifiers.shift);
  event.ctrlKey = Boolean(modifiers !== null && modifiers !== undefined && modifiers.control);
  event.altKey = Boolean(modifiers !== null && modifiers !== undefined && modifiers.alt);
  event.metaKey = Boolean(modifiers !== null && modifiers !== undefined && modifiers.platform);
}

function applyPointerFields(event, payload, target) {
  event.clientX = payload.x;
  event.clientY = payload.y;
  event.button = Object.prototype.hasOwnProperty.call(BUTTON_INDEX, payload.button) ? BUTTON_INDEX[payload.button] : 0;
  event.detail = Number.isFinite(payload.clickCount) ? payload.clickCount : 0;
  applyModifiers(event, payload.modifiers);
  const rect = target.getBoundingClientRect();
  event.offsetX = payload.x - rect.x;
  event.offsetY = payload.y - rect.y;
}

function dispatchFocusChange(previous, current, focusEvent, blurEvent) {
  if (blurEvent && previous !== null && previous !== current) {
    previous.dispatchEvent(makeDomEvent("blur", false, false));
  }
  // Moving focus back to <body> (blur(), or a click on a non-focusable
  // target) does not fire `focus` on the body.
  if (focusEvent && current !== null && current !== previous) {
    current.dispatchEvent(makeDomEvent("focus", false, false));
  }
}

// Moves DOM focus to `candidate` (an Element) or back to <body> (null) and
// dispatches blur/focus on the elements that changed.
function moveFocus(candidate) {
  document._ensureInitialized();
  const previous = wrap(call("domActiveElement").id);
  const target = candidate instanceof Element ? candidate : null;
  const result = call("domSetFocus", target === null ? null : target._handle());
  const current = wrap(result.id);
  dispatchFocusChange(previous, current, target !== null, result.previousFocused === true);
  return current;
}

// The focus target of a mousedown: the nearest self-or-ancestor that has a
// `tabindex` attribute, is a <textarea> or is a contenteditable editing host;
// none returns null (<body>).
function focusableAncestor(node) {
  let current = node;
  while (current !== null && current.nodeType === 1) {
    if (current.hasAttribute("tabindex") || current.localName === "textarea" || current.isContentEditable) {
      return current;
    }
    current = current.parentElement;
  }
  return null;
}

// Installed as `__korvid_dom_editor_apply`: the host applied an edit to its
// model and asks JS to mutate the DOM and run the events. A cancelable
// bubbling `beforeinput` fires first; when it is not prevented the element's
// text is set through the wrapper (one text node, or none when empty), a
// bubbling `input` fires, and the reply reports the text and selection the DOM
// holds afterwards (an `input` listener may have rewritten it).
function domEditorApply(json) {
  const payload = JSON.parse(String(json));
  const element = wrap(payload.handle);
  if (element === null || element === undefined) {
    return JSON.stringify({ applied: false, text: "", selectionStart: 0, selectionEnd: 0 });
  }
  const inputType = payload.inputType === undefined || payload.inputType === null ? "" : String(payload.inputType);
  const data = payload.data === undefined ? null : payload.data;
  const before = makeDomEvent("beforeinput", true, true);
  before.inputType = inputType;
  before.data = data;
  element.dispatchEvent(before);
  if (before.defaultPrevented) {
    return JSON.stringify({
      applied: false,
      text: element.textContent ?? "",
      selectionStart: 0,
      selectionEnd: 0,
    });
  }
  const text = payload.text === undefined || payload.text === null ? "" : String(payload.text);
  if ((element.textContent ?? "") !== text) {
    element.textContent = text;
  }
  const input = makeDomEvent("input", true, false);
  input.inputType = inputType;
  input.data = data;
  input.isComposing = inputType === "insertCompositionText";
  element.dispatchEvent(input);
  const currentText = element.textContent ?? "";
  return JSON.stringify({
    applied: true,
    text: currentText,
    selectionStart: clampUtf16Offset(payload.selectionStart, currentText.length),
    selectionEnd: clampUtf16Offset(payload.selectionEnd, currentText.length),
  });
}

// Host-dispatched input event (installed on globalThis by the module). The
// payload carries the hit-tested target handle, DOM-local coordinates,
// button/clickCount/modifiers for pointer events, key/modifiers for key
// events and deltaX/deltaY for wheel events. Returns a JSON string
// `{"prevented": boolean}` so the host can run the wheel default scroll only
// when `preventDefault()` was not called.
function dispatchHostDomEvent(json) {
  const payload = JSON.parse(String(json));
  const kind = String(payload.kind);
  const target = wrap(payload.target);
  if (target === null || target === undefined) {
    return JSON.stringify({ prevented: false });
  }
  if (kind === "scroll") {
    // `scroll` does not bubble and is not cancelable; capture listeners on
    // ancestors still run through the DOM dispatcher.
    target.dispatchEvent(makeDomEvent("scroll", false, false));
    return JSON.stringify({ prevented: false });
  }
  if (kind === "keydown" || kind === "keyup") {
    const event = makeDomEvent(kind, true, true);
    event.key = payload.key === undefined || payload.key === null ? "" : String(payload.key);
    applyModifiers(event, payload.modifiers);
    target.dispatchEvent(event);
    return JSON.stringify({ prevented: event.defaultPrevented === true });
  }
  if (kind === "wheel") {
    const event = makeDomEvent("wheel", true, true);
    event.deltaX = Number.isFinite(payload.deltaX) ? payload.deltaX : 0;
    event.deltaY = Number.isFinite(payload.deltaY) ? payload.deltaY : 0;
    applyPointerFields(event, payload, target);
    target.dispatchEvent(event);
    return JSON.stringify({ prevented: event.defaultPrevented === true });
  }
  const event = makeDomEvent(kind, true, true);
  applyPointerFields(event, payload, target);
  target.dispatchEvent(event);
  if (kind === "mousedown" && !event.defaultPrevented) {
    moveFocus(focusableAncestor(target));
  }
  if (kind === "mouseup") {
    // Phase 1 click rule: `click` fires on the mouseup hit target; the
    // nearest common ancestor of the down/up targets is not synthesised.
    const click = makeDomEvent("click", true, true);
    applyPointerFields(click, payload, target);
    target.dispatchEvent(click);
  }
  return JSON.stringify({ prevented: event.defaultPrevented === true });
}

// CSSOM View `double` coercion: `Number(value)`, then non-finite values are a
// `TypeError` (documented phase-2 rule; browsers normalise some non-finite
// coordinates instead). A missing second coordinate of the two-argument form is
// 0; absent `left`/`top` in the options form leave the current offset.
function scrollNumber(value, method) {
  const number = Number(value);
  if (!Number.isFinite(number)) {
    throw new TypeError(`${method}: expected a finite number`);
  }
  return number;
}

function parseScrollArguments(first, second, method) {
  if (first !== null && typeof first === "object") {
    const options = first;
    return {
      left: options.left === undefined ? undefined : scrollNumber(options.left, method),
      top: options.top === undefined ? undefined : scrollNumber(options.top, method),
    };
  }
  return {
    left: scrollNumber(first, method),
    top: second === undefined ? 0 : scrollNumber(second, method),
  };
}

function domRect(x, y, width, height) {
  return {
    x: x,
    y: y,
    width: width,
    height: height,
    top: y,
    right: x + width,
    bottom: y + height,
    left: x,
  };
}

function pxValue(text) {
  const value = parseFloat(text);
  return Number.isFinite(value) ? value : 0;
}

// ---------------------------------------------------------------------------
// Observers (phase 2 slice 2): MutationObserver and ResizeObserver
// ---------------------------------------------------------------------------

function queueMicrotaskCompat(callback) {
  if (typeof globalThis.queueMicrotask === "function") {
    globalThis.queueMicrotask(callback);
  } else {
    Promise.resolve().then(callback);
  }
}

function reportObserverWarning(message) {
  if (typeof console !== "undefined" && console !== null) {
    if (typeof console.warn === "function") {
      console.warn(message);
      return;
    }
    if (typeof console.error === "function") {
      console.error(message);
    }
  }
}

// --- MutationObserver -------------------------------------------------------
//
// Every mutation of the host tree originates in the JS wrappers below, so the
// module records a record right after the host bridge call succeeded (a failed
// call records nothing). Choices recorded in the ADR 030 amendment:
// - Consecutive mutations the DOM spec would coalesce (two setAttribute calls,
//   etc.) are delivered as separate records, one per wrapper call.
// - Moving an attached node detaches it silently on the host and records one
//   childList record on the new parent (the old parent's removal is not
//   recorded); replaceChild records a single childList record with added
//   [newChild] and removed [oldChild].
// - attributeNamespace is always null (no namespaced attributes here).
// - The previous attribute/text value is only read when at least one matching
//   observer asked for the old value; without attributeOldValue a
//   removeAttribute of an absent attribute still records.

const mutationObservers = new Set();
const pendingMutationObservers = new Set();
let mutationObservationCount = 0;
let mutationFlushScheduled = false;
let nextMutationObserverOrder = 1;

function mutationTypeEnabled(options, type, attributeName) {
  if (type === "childList") {
    return options.childList;
  }
  if (type === "characterData") {
    return options.characterData;
  }
  if (type === "attributes") {
    if (!options.attributes) {
      return false;
    }
    if (options.attributeFilter !== null && !options.attributeFilter.includes(attributeName)) {
      return false;
    }
    return true;
  }
  return false;
}

// The observers matching a mutation on `target`, or null when nobody watches
// (the fast path: apps with no observers pay one integer check and no bridge
// call). The ancestor chain is walked at most once per mutation.
function mutationMatches(target, type, attributeName) {
  if (mutationObservationCount === 0) {
    return null;
  }
  const chain = [];
  let current = target;
  while (current !== null && current !== undefined) {
    chain.push(current);
    current = current.parentNode;
  }
  let matches = null;
  for (const observer of mutationObservers) {
    for (const [watched, options] of observer._observations) {
      const distance = chain.indexOf(watched);
      if (distance === -1) {
        continue;
      }
      if (distance > 0 && !options.subtree) {
        continue;
      }
      if (!mutationTypeEnabled(options, type, attributeName)) {
        continue;
      }
      if (matches === null) {
        matches = [];
      }
      matches.push({ observer: observer, options: options });
    }
  }
  return matches;
}

function mutationOldValueRequested(matches, optionName) {
  for (const match of matches) {
    if (match.options[optionName]) {
      return true;
    }
  }
  return false;
}

function nodeListFromWrappers(wrappers) {
  const list = new NodeList();
  for (const wrapper of wrappers) {
    if (wrapper !== null && wrapper !== undefined) {
      list.push(wrapper);
    }
  }
  return list;
}

function scheduleMutationFlush() {
  if (mutationFlushScheduled) {
    return;
  }
  mutationFlushScheduled = true;
  queueMicrotaskCompat(flushMutationObservers);
}

function queueMutationRecords(matches, fields, oldValue) {
  for (const match of matches) {
    const record = {
      type: fields.type,
      target: fields.target,
      addedNodes: nodeListFromWrappers(fields.addedNodes ?? []),
      removedNodes: nodeListFromWrappers(fields.removedNodes ?? []),
      previousSibling: fields.previousSibling ?? null,
      nextSibling: fields.nextSibling ?? null,
      attributeName: fields.attributeName ?? null,
      attributeNamespace: null,
      oldValue: fields.oldValueOption !== null && match.options[fields.oldValueOption] ? oldValue : null,
    };
    const observer = match.observer;
    if (observer._records.length === 0) {
      pendingMutationObservers.add(observer);
    }
    observer._records.push(record);
  }
  scheduleMutationFlush();
}

function flushMutationObservers() {
  mutationFlushScheduled = false;
  const batch = Array.from(pendingMutationObservers);
  pendingMutationObservers.clear();
  batch.sort((a, b) => a._order - b._order);
  const deliveries = [];
  for (const observer of batch) {
    if (observer._records.length === 0) {
      continue;
    }
    deliveries.push([observer, observer._records]);
    observer._records = [];
  }
  for (const [observer, records] of deliveries) {
    try {
      observer._callback.call(observer, records, observer);
    } catch (error) {
      reportListenerError(error);
    }
  }
}

class MutationObserver {
  constructor(callback) {
    if (typeof callback !== "function") {
      throw new TypeError("MutationObserver: callback is not a function");
    }
    this._callback = callback;
    this._order = nextMutationObserverOrder++;
    this._observations = new Map();
    this._records = [];
  }

  observe(target, options) {
    if (!(target instanceof Node)) {
      throw new TypeError("MutationObserver.observe: target is not a Node");
    }
    if (options === undefined || options === null) {
      options = {};
    } else if (typeof options !== "object") {
      throw new TypeError("MutationObserver.observe: options must be an object");
    }
    const childList = Boolean(options.childList);
    const attributes = Boolean(options.attributes);
    const characterData = Boolean(options.characterData);
    const subtree = Boolean(options.subtree);
    const attributeOldValue = Boolean(options.attributeOldValue);
    const characterDataOldValue = Boolean(options.characterDataOldValue);
    let attributeFilter = null;
    if (options.attributeFilter !== undefined) {
      const filter = options.attributeFilter;
      if (filter === null || typeof filter !== "object") {
        throw new TypeError("MutationObserver.observe: attributeFilter must be an array-like of strings");
      }
      let length;
      if (Array.isArray(filter)) {
        length = filter.length;
      } else if (typeof filter.length === "number" && Number.isFinite(filter.length) && filter.length >= 0) {
        length = Math.floor(filter.length);
      } else {
        throw new TypeError("MutationObserver.observe: attributeFilter must be an array-like of strings");
      }
      attributeFilter = [];
      for (let index = 0; index < length; index++) {
        attributeFilter.push(String(filter[index]).toLowerCase());
      }
    }
    if (!childList && !attributes && !characterData) {
      throw new TypeError(
        "MutationObserver.observe: at least one of childList, attributes or characterData must be true",
      );
    }
    if (attributeOldValue && !attributes) {
      throw new TypeError("MutationObserver.observe: attributeOldValue requires attributes to be true");
    }
    if (attributeFilter !== null && !attributes) {
      throw new TypeError("MutationObserver.observe: attributeFilter requires attributes to be true");
    }
    if (characterDataOldValue && !characterData) {
      throw new TypeError("MutationObserver.observe: characterDataOldValue requires characterData to be true");
    }
    const had = this._observations.has(target);
    this._observations.set(target, {
      childList: childList,
      attributes: attributes,
      characterData: characterData,
      subtree: subtree,
      attributeOldValue: attributeOldValue,
      characterDataOldValue: characterDataOldValue,
      attributeFilter: attributeFilter,
    });
    mutationObservers.add(this);
    if (!had) {
      mutationObservationCount += 1;
    }
  }

  disconnect() {
    if (this._observations.size > 0) {
      mutationObservationCount -= this._observations.size;
      this._observations.clear();
    }
    this._records = [];
    pendingMutationObservers.delete(this);
    mutationObservers.delete(this);
  }

  takeRecords() {
    const records = this._records;
    this._records = [];
    pendingMutationObservers.delete(this);
    return records;
  }
}

// --- ResizeObserver ---------------------------------------------------------
//
// The host computes size changes during layout flushes and queues at most one
// pending entry per (observer, target) with the latest sizes. Delivery differs
// by host:
// - Headless: a coalesced microtask drain runs after DOM mutations and layout
//   reads while at least one target is observed (`domResizeTake` flushes
//   styles/layout first, so a plain microtask after a mutation is enough).
// - GPUI: `__korvid_dom_deliver_resize()` is called from `DomView`'s prepaint
//   after the layout flush; callbacks run before painting and mutations they
//   make schedule the next frame. Microtask drains are suppressed while the
//   host drives delivery.
// A callback that resizes an observed target again is chained through more
// microtask rounds headless (capped at MAX_RESIZE_DRAIN_ROUNDS per chain) and
// through further prepaint frames in GPUI (capped at MAX_RESIZE_DELIVERY_ROUNDS
// rounds per frame on the host).

let nextResizeObserverId = 1;
let resizeObservationCount = 0;
const resizeObserversById = new Map();
let resizeDrainScheduled = false;
let resizeHostDriven = false;
let resizeHostDelivering = false;
let resizeDelivering = false;
let resizeDrainChainRounds = 0;
let resizeDrainChainWarned = false;

const MAX_RESIZE_DRAIN_ROUNDS = 64;

function scheduleResizeDrain() {
  if (resizeHostDriven || resizeHostDelivering) {
    return;
  }
  if (resizeObservationCount === 0) {
    return;
  }
  if (!resizeDelivering) {
    resizeDrainChainRounds = 0;
    resizeDrainChainWarned = false;
  }
  if (resizeDrainScheduled) {
    return;
  }
  if (resizeDelivering) {
    if (resizeDrainChainRounds >= MAX_RESIZE_DRAIN_ROUNDS) {
      if (!resizeDrainChainWarned) {
        resizeDrainChainWarned = true;
        reportObserverWarning(
          `korvid: ResizeObserver delivery stopped after ${MAX_RESIZE_DRAIN_ROUNDS} microtask rounds; a callback keeps resizing an observed target`,
        );
      }
      return;
    }
    resizeDrainChainRounds += 1;
  }
  resizeDrainScheduled = true;
  queueMicrotaskCompat(() => {
    resizeDrainScheduled = false;
    drainResizeEntries();
  });
}

// Scheduled after any wrapper mutation or layout read while a ResizeObserver
// is active; the check is a single integer comparison when none is.
function scheduleResizeDrainIfObserved() {
  if (resizeObservationCount > 0) {
    scheduleResizeDrain();
  }
}

function makeResizeObserverEntry(item) {
  const rect = item.contentRect ?? { x: 0, y: 0, width: 0, height: 0 };
  const border = item.borderBoxSize ?? { inlineSize: 0, blockSize: 0 };
  const content = item.contentBoxSize ?? { inlineSize: 0, blockSize: 0 };
  return {
    target: wrap(item.target),
    contentRect: domRect(rect.x, rect.y, rect.width, rect.height),
    borderBoxSize: [{ inlineSize: border.inlineSize, blockSize: border.blockSize }],
    contentBoxSize: [{ inlineSize: content.inlineSize, blockSize: content.blockSize }],
  };
}

function deliverResizeEntries() {
  const result = call("domResizeTake");
  const items = Array.isArray(result.entries) ? result.entries : [];
  if (items.length === 0) {
    resizeDrainChainRounds = 0;
    return 0;
  }
  const groups = new Map();
  for (const item of items) {
    let group = groups.get(item.observer);
    if (group === undefined) {
      group = [];
      groups.set(item.observer, group);
    }
    group.push(item);
  }
  const ids = Array.from(groups.keys()).sort((a, b) => a - b);
  const wasDelivering = resizeDelivering;
  resizeDelivering = true;
  let delivered = 0;
  try {
    for (const id of ids) {
      const observer = resizeObserversById.get(id);
      if (observer === undefined) {
        continue;
      }
      const entries = groups.get(id).map(makeResizeObserverEntry);
      try {
        observer._callback.call(observer, entries, observer);
      } catch (error) {
        reportListenerError(error);
      }
      delivered += entries.length;
    }
  } finally {
    resizeDelivering = wasDelivering;
  }
  return delivered;
}

// Deliver the host's pending resize entries now (the headless microtask drain).
function drainResizeEntries() {
  if (resizeHostDriven || resizeObservationCount === 0) {
    return;
  }
  deliverResizeEntries();
}

// Installed as `__korvid_dom_deliver_resize`: GPUI's prepaint path calls this
// when the host has pending entries. Once the host drives delivery the module
// stops scheduling microtask drains, and scheduling is suppressed while host
// delivery runs so callbacks cannot start a parallel microtask drain.
function deliverResizeEntriesFromHost() {
  resizeHostDriven = true;
  resizeHostDelivering = true;
  try {
    return deliverResizeEntries();
  } finally {
    resizeHostDelivering = false;
  }
}

function normalizeResizeBox(options, method) {
  if (options === undefined || options === null) {
    return "content-box";
  }
  if (typeof options !== "object") {
    throw new TypeError(`${method}: options must be an object`);
  }
  const box = options.box === undefined ? "content-box" : String(options.box);
  if (box !== "content-box" && box !== "border-box") {
    throw new TypeError(`${method}: unsupported box option \`${box}\``);
  }
  return box;
}

// The prelude's descriptor ResizeObserver, captured by installGlobals before the
// DOM observer replaces the global. A realm that imports "korvid/dom" also keeps
// observing descriptor host nodes/refs and `{ windowId, elementId }` targets
// (the React adapter's getBoundingClientRect refs included) through it, so the
// shared global does not silently stop serving non-DOM targets.
let descriptorResizeObserverClass = null;

function isDescriptorResizeTarget(target) {
  if (descriptorResizeObserverClass === null) {
    return false;
  }
  if (target === null || typeof target !== "object" || target instanceof Node) {
    return false;
  }
  return (
    typeof target.getBoundingClientRect === "function" ||
    (typeof target.windowId === "number" && typeof target.elementId === "string")
  );
}

class ResizeObserver {
  constructor(callback) {
    if (typeof callback !== "function") {
      throw new TypeError("ResizeObserver: callback is not a function");
    }
    this._callback = callback;
    this._id = nextResizeObserverId++;
    this._targets = new Map();
    this._descriptorObserver = null;
    this._descriptorTargets = new Set();
  }

  _descriptorObserverInstance() {
    if (this._descriptorObserver === null) {
      this._descriptorObserver = new descriptorResizeObserverClass((entries) => {
        this._callback.call(this, entries, this);
      });
    }
    return this._descriptorObserver;
  }

  observe(target, options) {
    if (isDescriptorResizeTarget(target)) {
      // The descriptor observer reports through the prelude's frame loop and
      // has no box option; options are accepted and ignored on this path.
      this._descriptorTargets.add(target);
      this._descriptorObserverInstance().observe(target);
      return;
    }
    if (!(target instanceof Element)) {
      throw new TypeError("ResizeObserver.observe: target is not an Element");
    }
    const box = normalizeResizeBox(options, "ResizeObserver.observe");
    const handle = target._handle();
    // Observing the same target again replaces the options: unobserve then
    // observe, which resets the host's last reported size so the next flush
    // reports an initial entry for the new box.
    if (this._targets.has(target)) {
      call("domResizeUnobserve", handle, this._id);
      this._targets.delete(target);
      resizeObservationCount -= 1;
    }
    const result = call("domResizeObserve", handle, this._id, box);
    if (result.hostDriven === true) {
      resizeHostDriven = true;
    }
    this._targets.set(target, box);
    resizeObservationCount += 1;
    resizeObserversById.set(this._id, this);
    scheduleResizeDrain();
  }

  unobserve(target) {
    if (this._descriptorTargets.has(target)) {
      this._descriptorTargets.delete(target);
      if (this._descriptorObserver !== null) {
        this._descriptorObserver.unobserve(target);
      }
      return;
    }
    if (!(target instanceof Element)) {
      throw new TypeError("ResizeObserver.unobserve: target is not an Element");
    }
    const handle = target._handle();
    call("domResizeUnobserve", handle, this._id);
    if (this._targets.delete(target)) {
      resizeObservationCount -= 1;
      if (this._targets.size === 0) {
        resizeObserversById.delete(this._id);
      }
    }
  }

  disconnect() {
    const count = this._targets.size;
    this._targets.clear();
    resizeObservationCount -= count;
    resizeObserversById.delete(this._id);
    call("domResizeClear", this._id);
    this._descriptorTargets.clear();
    if (this._descriptorObserver !== null) {
      this._descriptorObserver.disconnect();
    }
  }
}

// --- matchMedia / MediaQueryList -------------------------------------------
//
// `window.matchMedia(query)` returns a MediaQueryList whose `matches` is the
// query evaluated against the host viewport (`domViewport`, 1:1 CSS px with
// devicePixelRatio 1, ADR 030). Only the media query subset browser-oriented
// packages use is parsed:
// - a comma-separated list of queries (true when any query matches);
// - an optional `not` (negates the query) or `only` prefix and a media type
//   (`all` and `screen` match; `print` and unknown types do not);
// - parenthesised `<feature>: <value>` conditions joined by `and`: `width`,
//   `min-width`, `max-width`, `height`, `min-height`, `max-height` (px
//   lengths, or unitless `0`), `orientation` (`portrait`/`landscape`),
//   `resolution`/`min-resolution`/`max-resolution` (`dppx`/`x`/`dpi`/`dpcm`),
//   the legacy `-webkit-*-device-pixel-ratio` number form and
//   `prefers-color-scheme` (`light` matches, `dark` does not).
// An unknown feature, a malformed condition or an unparsable query matches
// nothing instead of throwing (CSS's "unknown feature is false" rule). There
// are no boolean features (`(color)`), no range syntax and no `@media` in the
// CSS cascade.
//
// Change delivery: a list's `matches` is updated when the viewport changes and
// a flip dispatches a `change` event on the list (`onchange`,
// `addEventListener("change", ...)` and the legacy `addListener`/
// `removeListener` share one listener list). Headless, `setViewport` syncs
// synchronously; in a GPUI window the host calls `__korvid_dom_sync_media_queries`
// from prepaint after the window bounds changed, and only once
// `domMediaQueryWatch` was raised (the first `matchMedia` call), so a window
// with no media query lists never calls into JS for this.

const DEVICE_PIXEL_RATIO = 1;
const DPI_PER_DPPX = 96;
const CM_PER_INCH = 2.54;
// Equality of a computed `resolution` with the fixed 1 dppx device ratio
// allows for the dpi/dpcm conversions' rounding (e.g. `37.795dpcm`).
const RESOLUTION_TOLERANCE = 1e-6;
const CSS_NUMBER_BODY = "[+-]?(?:[0-9]+(?:\\.[0-9]+)?|\\.[0-9]+)";
const CSS_LENGTH_PATTERN = new RegExp(`^(${CSS_NUMBER_BODY})(px)?$`);
const CSS_RESOLUTION_PATTERN = new RegExp(`^(${CSS_NUMBER_BODY})(dppx|x|dpi|dpcm)$`);
const CSS_NUMBER_PATTERN = new RegExp(`^${CSS_NUMBER_BODY}$`);
const MEDIA_WORD_CHARACTER = /[A-Za-z0-9_-]/;

const mediaQueryLists = new Set();
let mediaQueryWatchRegistered = false;
// The viewport `matchMedia` evaluates against while modules evaluate at build
// time: the host bridge is not installed then (ADR 017), so a list created at
// top level uses the host's own default viewport (`DEFAULT_VIEWPORT` in
// dom_host.rs, 800×600). The watch is registered on the first runtime use
// (`ensureDocument` or a later `matchMedia` call), and the list is re-evaluated
// against the real window viewport when the first window renders.
const BUILD_TIME_VIEWPORT = { width: 800, height: 600 };

// Splits on `separator` outside parentheses; unbalanced parentheses are a
// parse error (`null`).
function splitTopLevel(text, separator) {
  const parts = [];
  let depth = 0;
  let start = 0;
  for (let index = 0; index < text.length; index++) {
    const ch = text[index];
    if (ch === "(") {
      depth += 1;
    } else if (ch === ")") {
      depth -= 1;
      if (depth < 0) {
        return null;
      }
    } else if (ch === separator && depth === 0) {
      parts.push(text.slice(start, index));
      start = index + 1;
    }
  }
  if (depth !== 0) {
    return null;
  }
  parts.push(text.slice(start));
  return parts;
}

// One media query as a flat token list: `word` (a bare identifier such as
// `screen` or `and`) and `feature` (the text inside one parenthesised group).
// A stray character or an unterminated or nested parenthesis is a parse error
// (`null`) and the query matches nothing.
function tokenizeMediaQuery(text) {
  const tokens = [];
  let index = 0;
  while (index < text.length) {
    const ch = text[index];
    if (ch === " " || ch === "\t" || ch === "\n" || ch === "\r" || ch === "\f") {
      index += 1;
      continue;
    }
    if (ch === "(") {
      const close = text.indexOf(")", index + 1);
      const nested = text.indexOf("(", index + 1);
      if (close === -1 || (nested !== -1 && nested < close)) {
        return null;
      }
      tokens.push({ kind: "feature", body: text.slice(index + 1, close) });
      index = close + 1;
      continue;
    }
    if (MEDIA_WORD_CHARACTER.test(ch)) {
      let end = index;
      while (end < text.length && MEDIA_WORD_CHARACTER.test(text[end])) {
        end += 1;
      }
      tokens.push({ kind: "word", value: text.slice(index, end).toLowerCase() });
      index = end;
      continue;
    }
    return null;
  }
  return tokens;
}

function parsePxLength(text) {
  const match = CSS_LENGTH_PATTERN.exec(text);
  if (match === null) {
    return null;
  }
  const value = Number(match[1]);
  // A length needs a `px` unit; the only unitless length CSS accepts is `0`.
  if (!Number.isFinite(value) || value < 0 || (match[2] === undefined && value !== 0)) {
    return null;
  }
  return value;
}

function parseResolutionDppx(text) {
  const match = CSS_RESOLUTION_PATTERN.exec(text);
  if (match === null) {
    return null;
  }
  const value = Number(match[1]);
  if (!Number.isFinite(value) || value <= 0) {
    return null;
  }
  if (match[2] === "dpi") {
    return value / DPI_PER_DPPX;
  }
  if (match[2] === "dpcm") {
    return (value * CM_PER_INCH) / DPI_PER_DPPX;
  }
  return value;
}

function parsePositiveNumber(text) {
  if (!CSS_NUMBER_PATTERN.test(text)) {
    return null;
  }
  const value = Number(text);
  return Number.isFinite(value) && value > 0 ? value : null;
}

// One `(feature: value)` condition. Every supported feature compares against
// the viewport (or the fixed 1 device pixel ratio); an unknown name or a value
// that does not parse matches nothing.
function mediaFeatureMatches(body, viewport) {
  const colon = body.indexOf(":");
  if (colon === -1) {
    return false;
  }
  const name = body.slice(0, colon).trim().toLowerCase();
  const value = body.slice(colon + 1).trim().toLowerCase();
  switch (name) {
    case "width":
    case "min-width":
    case "max-width": {
      const length = parsePxLength(value);
      if (length === null) {
        return false;
      }
      if (name === "width") {
        return viewport.width === length;
      }
      return name === "min-width" ? viewport.width >= length : viewport.width <= length;
    }
    case "height":
    case "min-height":
    case "max-height": {
      const length = parsePxLength(value);
      if (length === null) {
        return false;
      }
      if (name === "height") {
        return viewport.height === length;
      }
      return name === "min-height" ? viewport.height >= length : viewport.height <= length;
    }
    case "orientation":
      // CSS: portrait when height >= width, landscape when width > height.
      if (value === "portrait") {
        return viewport.height >= viewport.width;
      }
      if (value === "landscape") {
        return viewport.width > viewport.height;
      }
      return false;
    case "resolution":
    case "min-resolution":
    case "max-resolution": {
      const resolution = parseResolutionDppx(value);
      if (resolution === null) {
        return false;
      }
      if (name === "resolution") {
        return Math.abs(resolution - DEVICE_PIXEL_RATIO) < RESOLUTION_TOLERANCE;
      }
      return name === "min-resolution" ? DEVICE_PIXEL_RATIO >= resolution : DEVICE_PIXEL_RATIO <= resolution;
    }
    case "-webkit-device-pixel-ratio":
    case "-webkit-min-device-pixel-ratio":
    case "-webkit-max-device-pixel-ratio": {
      const ratio = parsePositiveNumber(value);
      if (ratio === null) {
        return false;
      }
      if (name === "-webkit-device-pixel-ratio") {
        return Math.abs(ratio - DEVICE_PIXEL_RATIO) < RESOLUTION_TOLERANCE;
      }
      return name === "-webkit-min-device-pixel-ratio"
        ? DEVICE_PIXEL_RATIO >= ratio
        : DEVICE_PIXEL_RATIO <= ratio;
    }
    case "prefers-color-scheme":
      return value === "light";
    default:
      return false;
  }
}

function evaluateMediaQuery(text, viewport) {
  const tokens = tokenizeMediaQuery(text);
  if (tokens === null || tokens.length === 0) {
    return false;
  }
  let index = 0;
  let negate = false;
  let mediaType = null;
  const first = tokens[index];
  if (first.kind === "word" && (first.value === "not" || first.value === "only")) {
    negate = first.value === "not";
    index += 1;
    const next = tokens[index];
    if (next !== undefined && next.kind === "word" && next.value !== "and") {
      mediaType = next.value;
      index += 1;
    } else if (!(negate && next !== undefined && next.kind === "feature")) {
      // `only` before a condition and a dangling prefix are malformed.
      return false;
    }
  } else if (first.kind === "word" && first.value !== "and") {
    mediaType = first.value;
    index += 1;
  }
  // `not screen and (...)` negates media type and conditions together and
  // `not (feature)` has no media type to conjoin, so one flag covers both: the
  // value is `!(media type && every condition)`.
  let value = mediaType === null ? true : mediaType === "all" || mediaType === "screen";
  let conditions = 0;
  let expectAnd = mediaType !== null;
  while (index < tokens.length) {
    const token = tokens[index];
    if (expectAnd) {
      if (token.kind !== "word" || token.value !== "and") {
        return false;
      }
      index += 1;
    }
    const condition = tokens[index];
    if (condition === undefined || condition.kind !== "feature") {
      return false;
    }
    index += 1;
    conditions += 1;
    value = value && mediaFeatureMatches(condition.body, viewport);
    expectAnd = true;
  }
  if (mediaType === null && conditions === 0) {
    return false;
  }
  return negate ? !value : value;
}

function evaluateMediaQueryList(text, viewport) {
  const queries = splitTopLevel(text, ",");
  if (queries === null) {
    return false;
  }
  for (const query of queries) {
    if (evaluateMediaQuery(query, viewport)) {
      return true;
    }
  }
  return false;
}

// The `change` event a MediaQueryList dispatches: the prelude's Event (type
// `"change"`, neither bubbling nor cancelable) carrying the list's new
// `matches` and its original `media` query string.
class MediaQueryListEvent extends PRELUDE_EVENT {
  constructor(media, matches) {
    super("change");
    this._media = media;
    this._matches = matches;
  }

  get media() {
    return this._media;
  }

  get matches() {
    return this._matches;
  }
}

class MediaQueryList extends PRELUDE_EVENT_TARGET {
  constructor(media, viewport) {
    super();
    this._media = media;
    this._matches = evaluateMediaQueryList(media, viewport);
    this._onchange = null;
  }

  get media() {
    return this._media;
  }

  get matches() {
    return this._matches;
  }

  get onchange() {
    return this._onchange;
  }

  set onchange(callback) {
    if (this._onchange !== null) {
      this.removeEventListener("change", this._onchange);
    }
    this._onchange = typeof callback === "function" ? callback : null;
    if (this._onchange !== null) {
      this.addEventListener("change", this._onchange);
    }
  }

  // Legacy listener API over the same listener list as EventTarget: one
  // function registered through either API is deduplicated, reached by
  // `dispatchEvent(new Event("change"))` and removed by either remover. A
  // null/undefined listener is ignored, as `addEventListener` does.
  addListener(callback) {
    this.addEventListener("change", callback);
  }

  removeListener(callback) {
    this.removeEventListener("change", callback);
  }

  // Re-evaluates against `viewport` and dispatches `change` only when
  // `matches` flipped.
  _update(viewport) {
    const matches = evaluateMediaQueryList(this._media, viewport);
    if (matches === this._matches) {
      return;
    }
    this._matches = matches;
    this.dispatchEvent(new MediaQueryListEvent(this._media, matches));
  }
}

function readDomViewport() {
  const viewport = call("domViewport");
  return { width: Number(viewport.width), height: Number(viewport.height) };
}

function registerMediaQueryWatch() {
  if (mediaQueryWatchRegistered) {
    return;
  }
  mediaQueryWatchRegistered = true;
  call("domMediaQueryWatch");
}

// Installed as `globalThis.matchMedia` and delegated by `window`. The first
// runtime call raises `domMediaQueryWatch` so a GPUI window's prepaint knows
// to call back when its bounds change; a call while modules evaluate at build
// time (the build stubs are active) neither touches the bridge nor registers
// the watch, so top-level browser detection works host-free and the list is
// synced on the first window render. A list is retained for the realm's
// lifetime (MediaQueryList has no remove/dispose API); realm teardown
// releases it.
function matchMedia(query) {
  if (arguments.length < 1) {
    throw new TypeError("matchMedia: 1 argument required, but only 0 present");
  }
  const media = String(query);
  let viewport;
  if (globalThis.__korvid_build_stubs_active === true) {
    viewport = BUILD_TIME_VIEWPORT;
  } else {
    registerMediaQueryWatch();
    viewport = readDomViewport();
  }
  const list = new MediaQueryList(media, viewport);
  mediaQueryLists.add(list);
  return list;
}

// Re-evaluates every live list against `(width, height)` and dispatches
// `change` for the ones whose `matches` flipped. A list created by a listener
// is evaluated against the new viewport at creation and is not part of this
// round (the set is snapshotted).
function syncMediaQueries(width, height) {
  if (mediaQueryLists.size === 0) {
    return;
  }
  const viewport = { width: width, height: height };
  for (const list of Array.from(mediaQueryLists)) {
    list._update(viewport);
  }
}

// Installed as `__korvid_dom_sync_media_queries`: GPUI's prepaint path calls
// this with the new window viewport once `domMediaQueryWatch` was raised.
function syncMediaQueriesFromHost(width, height) {
  syncMediaQueries(Number(width), Number(height));
}

class DomWindow extends PRELUDE_EVENT_TARGET {
  constructor() {
    super();
  }

  get document() {
    return documentWrapper;
  }

  get innerWidth() {
    return call("domViewport").width;
  }

  get innerHeight() {
    return call("domViewport").height;
  }

  // The layer's viewport is 1:1 CSS px (no DPI conversion in ADR 030), so the
  // device pixel ratio is always 1.
  get devicePixelRatio() {
    return 1;
  }

  // A top-level browsing context: the realm has one window and no frames.
  get window() {
    return windowObject;
  }

  get self() {
    return windowObject;
  }

  get parent() {
    return windowObject;
  }

  get top() {
    return windowObject;
  }

  get frames() {
    return windowObject;
  }

  getComputedStyle(element) {
    return getComputedStyle(element);
  }
}

// Web APIs the realm provides globally (the prelude and this module install
// them) are exposed on `window` by resolving `globalThis[name]` on read, so a
// late-installed global and hot reload keep working. Only names the global
// actually defines have a value: `IntersectionObserver`, `getSelection`,
// `localStorage` and `DOMRect` are not provided by this layer and read
// `undefined` rather than a stub.
const WINDOW_GLOBAL_DELEGATES = [
  "requestAnimationFrame",
  "cancelAnimationFrame",
  "setTimeout",
  "clearTimeout",
  "setInterval",
  "clearInterval",
  "queueMicrotask",
  "matchMedia",
  "navigator",
  "performance",
  "crypto",
  "ResizeObserver",
  "MutationObserver",
  "Node",
  "Element",
  "HTMLElement",
  "Text",
  "Comment",
  "Document",
  "DocumentFragment",
  "DOMException",
  "DOMRect",
  "NodeList",
  "HTMLCollection",
  "Event",
  "CustomEvent",
  "EventTarget",
];

for (const name of WINDOW_GLOBAL_DELEGATES) {
  Object.defineProperty(DomWindow.prototype, name, {
    get() {
      return globalThis[name];
    },
    enumerable: true,
    configurable: true,
  });
}

const document = new Document();
documentWrapper = document;
const windowObject = new DomWindow();

export function setViewport(width, height) {
  const w = Number(width);
  const h = Number(height);
  if (!Number.isFinite(w) || !Number.isFinite(h)) {
    throw new TypeError("korvid/dom setViewport: width and height must be finite numbers");
  }
  call("domSetViewport", w, h);
  syncMediaQueries(w, h);
  scheduleResizeDrainIfObserved();
}

function defineGlobal(name, value) {
  Object.defineProperty(globalThis, name, {
    value: value,
    writable: true,
    enumerable: false,
    configurable: true,
  });
}

function ensureDocument() {
  document._ensureInitialized();
  // A list created while modules evaluated at build time has no watch yet;
  // the first window render is when the host can track viewport changes.
  if (mediaQueryLists.size > 0) {
    registerMediaQueryWatch();
  }
}

function installGlobals() {
  if (!(globalThis.document instanceof Document)) {
    defineGlobal("document", document);
  }
  if (!(globalThis.window instanceof DomWindow)) {
    defineGlobal("window", windowObject);
  }
  defineGlobal("Node", Node);
  defineGlobal("Element", Element);
  defineGlobal("HTMLElement", Element);
  defineGlobal("Text", Text);
  defineGlobal("Comment", Comment);
  defineGlobal("Document", Document);
  defineGlobal("DocumentFragment", DocumentFragment);
  defineGlobal("DOMException", DOMException);
  defineGlobal("NodeList", NodeList);
  defineGlobal("HTMLCollection", HTMLCollection);
  defineGlobal("MutationObserver", MutationObserver);
  if (
    descriptorResizeObserverClass === null &&
    typeof globalThis.ResizeObserver === "function" &&
    globalThis.ResizeObserver !== ResizeObserver
  ) {
    descriptorResizeObserverClass = globalThis.ResizeObserver;
  }
  defineGlobal("ResizeObserver", ResizeObserver);
  if (globalThis.getComputedStyle !== getComputedStyle) {
    defineGlobal("getComputedStyle", getComputedStyle);
  }
  defineGlobal("matchMedia", matchMedia);
  defineGlobal("__korvid_dom_dispatch", dispatchHostDomEvent);
  defineGlobal("__korvid_dom_ensure_document", ensureDocument);
  defineGlobal("__korvid_dom_deliver_resize", deliverResizeEntriesFromHost);
  defineGlobal("__korvid_dom_sync_media_queries", syncMediaQueriesFromHost);
  defineGlobal("__korvid_dom_editor_apply", domEditorApply);
}

installGlobals();

export { document, windowObject as window, Node, Element, Text, Comment, Document };
