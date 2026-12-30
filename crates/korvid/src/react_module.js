// The built-in "korvid/react" adapter: a react-reconciler host config and a
// per-window React root bridge. It carries no React dependency; the app passes
// its own bundled react-reconciler factory to createReactRenderer().

const CONCURRENT_ROOT = 1;
// react-reconciler/constants event priorities in the 0.34 host-config ABI.
const DISCRETE_EVENT_PRIORITY = 2;
const CONTINUOUS_EVENT_PRIORITY = 8;
const DEFAULT_EVENT_PRIORITY = 32;

const COMMON_PROPS = new Set([
  "id",
  "style",
  "hoverStyle",
  "activeStyle",
  "focusStyle",
  "focusVisibleStyle",
  "group",
  "groupHover",
  "focusable",
  "tabIndex",
]);

const LEAF_PROPS = {
  img: new Set(["src", "objectFit"]),
  svg: new Set(["path", "externalPath", "data"]),
  input: new Set(["value", "defaultValue", "placeholder", "disabled"]),
  uniformList: new Set(["count", "renderItem"]),
};

// Kit components that can be named directly as a React host type (or through
// <kit component=...>) and the props each accepts. Mirrors the Rust component
// registry's check_props calls in crates/korvid/src/kit/components.rs.
const KIT_COMPONENT_PROPS = {
  Button: new Set(["label", "icon", "variant", "outline", "disabled", "loading", "compact", "size"]),
  Label: new Set(["text", "secondary", "masked", "selectable"]),
  Icon: new Set(["path", "data", "size", "color"]),
  Checkbox: new Set(["label", "checked", "indeterminate", "disabled", "size"]),
  Switch: new Set(["label", "checked", "disabled", "size"]),
  Input: new Set([
    "value",
    "defaultValue",
    "placeholder",
    "disabled",
    "masked",
    "readonly",
    "cleanable",
    "size",
  ]),
  Textarea: new Set(["value", "defaultValue", "placeholder", "disabled", "readonly", "size"]),
  Select: new Set([
    "options",
    "value",
    "placeholder",
    "disabled",
    "searchable",
    "cleanable",
    "size",
  ]),
  Combobox: new Set([
    "options",
    "value",
    "placeholder",
    "disabled",
    "searchable",
    "cleanable",
    "size",
  ]),
  Tooltip: new Set([
    "text",
    "label",
    "icon",
    "variant",
    "outline",
    "disabled",
    "loading",
    "compact",
    "size",
  ]),
  Popover: new Set([
    "label",
    "icon",
    "variant",
    "outline",
    "disabled",
    "loading",
    "compact",
    "size",
    "text",
    "anchor",
    "arrow",
  ]),
  Dialog: new Set([
    "label",
    "icon",
    "variant",
    "outline",
    "disabled",
    "loading",
    "compact",
    "size",
    "title",
    "text",
    "confirm",
    "okText",
    "cancelText",
  ]),
  Notification: new Set([
    "label",
    "icon",
    "variant",
    "outline",
    "disabled",
    "loading",
    "compact",
    "size",
    "message",
    "title",
    "kind",
    "placement",
    "autohide",
  ]),
  Markdown: new Set(["text", "selectable", "scrollable"]),
  Resizable: new Set(["orientation", "sizes"]),
  Grid: new Set(["columns", "draggable", "resizable", "rowHeight", "areas"]),
  Chart: new Set(["kind", "data", "xAxis", "yAxis", "grid", "interactive", "appear"]),
  Table: new Set(["columns", "rows", "caption", "size"]),
  Tree: new Set(["items", "selected", "defaultSelected", "multiple"]),
  CodeEditor: new Set([
    "value",
    "defaultValue",
    "placeholder",
    "language",
    "readonly",
    "disabled",
    "lineNumbers",
    "size",
  ]),
  Dock: new Set(["panels", "layout"]),
};

const KIT_CHILD_COMPONENTS = new Set(["Popover", "Resizable", "Grid", "Dock"]);
const KIT_CHANGE_COMPONENTS = new Set([
  "Checkbox",
  "Switch",
  "Select",
  "Combobox",
  "Popover",
  "Grid",
]);
const KIT_GENERIC_EVENT_KINDS = new Set([
  "click",
  "auxClick",
  "mouseDown",
  "mouseUp",
  "mouseMove",
  "hover",
  "scroll",
  "keyDown",
  "keyUp",
  "focus",
  "blur",
]);
const KIT_EVENT_KINDS = {
  Checkbox: new Set(["change"]),
  Switch: new Set(["change"]),
  Select: new Set(["change"]),
  Combobox: new Set(["change"]),
  Popover: new Set(["change"]),
  Grid: new Set(["change"]),
  Input: new Set(["input", "submit"]),
  Textarea: new Set(["input", "submit"]),
  Dialog: new Set(["confirm", "cancel", "close"]),
  Notification: new Set(["close"]),
  Resizable: new Set(["resize"]),
  Tree: new Set(["select", "toggle"]),
  CodeEditor: new Set(["input"]),
  Dock: new Set(["layout"]),
};
const KIT_EXTRA_EVENT_PROPS = {
  onConfirm: "confirm",
  onCancel: "cancel",
  onClose: "close",
  onResize: "resize",
  onSelect: "select",
  onToggle: "toggle",
  onLayout: "layout",
};

const EVENT_KIND_BY_PROP = new Map([
  ["onClick", "click"],
  ["onClickCapture", "click"],
  ["onAuxClick", "auxClick"],
  ["onAuxClickCapture", "auxClick"],
  ["onMouseDown", "mouseDown"],
  ["onMouseDownCapture", "mouseDown"],
  ["onMouseUp", "mouseUp"],
  ["onMouseUpCapture", "mouseUp"],
  ["onMouseMove", "mouseMove"],
  ["onMouseMoveCapture", "mouseMove"],
  ["onMouseEnter", "hover"],
  ["onMouseEnterCapture", "hover"],
  ["onMouseLeave", "hover"],
  ["onMouseLeaveCapture", "hover"],
  ["onScroll", "scroll"],
  ["onScrollCapture", "scroll"],
  ["onKeyDown", "keyDown"],
  ["onKeyDownCapture", "keyDown"],
  ["onKeyUp", "keyUp"],
  ["onKeyUpCapture", "keyUp"],
  ["onFocus", "focus"],
  ["onFocusCapture", "focus"],
  ["onBlur", "blur"],
  ["onBlurCapture", "blur"],
  ["onInput", "input"],
  ["onInputCapture", "input"],
  ["onChange", "input"],
  ["onChangeCapture", "input"],
  ["onSubmit", "submit"],
  ["onSubmitCapture", "submit"],
]);

const EVENT_SPECS = {
  click: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "click", bubble: "onClick", capture: "onClickCapture" }],
  },
  auxClick: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "auxclick", bubble: "onAuxClick", capture: "onAuxClickCapture" }],
  },
  mouseDown: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "mousedown", bubble: "onMouseDown", capture: "onMouseDownCapture" }],
  },
  mouseUp: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "mouseup", bubble: "onMouseUp", capture: "onMouseUpCapture" }],
  },
  mouseMove: {
    priority: CONTINUOUS_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "mousemove", bubble: "onMouseMove", capture: "onMouseMoveCapture" }],
  },
  scroll: {
    priority: CONTINUOUS_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "scroll", bubble: "onScroll", capture: "onScrollCapture" }],
  },
  keyDown: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "keydown", bubble: "onKeyDown", capture: "onKeyDownCapture" }],
  },
  keyUp: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: true,
    variants: [{ type: "keyup", bubble: "onKeyUp", capture: "onKeyUpCapture" }],
  },
  focus: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "focus", bubble: "onFocus", capture: "onFocusCapture" }],
  },
  blur: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "blur", bubble: "onBlur", capture: "onBlurCapture" }],
  },
  input: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [
      { type: "input", bubble: "onInput", capture: "onInputCapture" },
      { type: "change", bubble: "onChange", capture: "onChangeCapture" },
    ],
  },
  submit: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "submit", bubble: "onSubmit", capture: "onSubmitCapture" }],
  },
  hover: {
    priority: CONTINUOUS_EVENT_PRIORITY,
    nativeBubble: false,
    hover: true,
    variants: [],
  },
  change: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "change", bubble: "onChange", capture: "onChangeCapture" }],
  },
  confirm: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "confirm", bubble: "onConfirm" }],
  },
  cancel: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "cancel", bubble: "onCancel" }],
  },
  close: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "close", bubble: "onClose" }],
  },
  resize: {
    priority: CONTINUOUS_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "resize", bubble: "onResize" }],
  },
  select: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "select", bubble: "onSelect" }],
  },
  toggle: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "toggle", bubble: "onToggle" }],
  },
  layout: {
    priority: DISCRETE_EVENT_PRIORITY,
    nativeBubble: false,
    variants: [{ type: "layout", bubble: "onLayout" }],
  },
};

const ACCESSIBILITY_PROP_MAP = {
  role: "role",
  accessibilityId: "accessibilityId",
  "aria-label": "label",
  ariaLabel: "label",
  accessibilityLabel: "label",
  "aria-description": "description",
  ariaDescription: "description",
  accessibilityHint: "description",
  "aria-keyshortcuts": "keyshortcuts",
  ariaKeyshortcuts: "keyshortcuts",
  "aria-activedescendant": "activeDescendant",
  ariaActiveDescendant: "activeDescendant",
  "aria-selected": "selected",
  ariaSelected: "selected",
  "aria-expanded": "expanded",
  ariaExpanded: "expanded",
  "aria-checked": "toggled",
  ariaChecked: "toggled",
  "aria-pressed": "toggled",
  ariaPressed: "toggled",
  "aria-valuetext": "value",
  ariaValueText: "value",
  ariaValue: "value",
  "aria-placeholder": "placeholder",
  ariaPlaceholder: "placeholder",
  "aria-valuenow": "numericValue",
  ariaValueNow: "numericValue",
  "aria-valuemin": "minNumericValue",
  ariaValueMin: "minNumericValue",
  "aria-valuemax": "maxNumericValue",
  ariaValueMax: "maxNumericValue",
  "aria-orientation": "orientation",
  ariaOrientation: "orientation",
  "aria-level": "level",
  ariaLevel: "level",
  "aria-posinset": "positionInSet",
  ariaPosInSet: "positionInSet",
  ariaPositionInSet: "positionInSet",
  "aria-setsize": "sizeOfSet",
  ariaSetSize: "sizeOfSet",
  ariaSizeOfSet: "sizeOfSet",
  "aria-rowindex": "rowIndex",
  ariaRowIndex: "rowIndex",
  "aria-colindex": "columnIndex",
  ariaColumnIndex: "columnIndex",
  "aria-rowcount": "rowCount",
  ariaRowCount: "rowCount",
  "aria-colcount": "columnCount",
  ariaColumnCount: "columnCount",
};

let nextNodeUid = 1;

function describeError(error) {
  if (error !== null && typeof error === "object" && typeof error.stack === "string") {
    return error.stack;
  }
  return String(error);
}

function hostNodeId(props) {
  return props.id === undefined || props.id === null ? "" : String(props.id);
}

function kitComponentFor(node) {
  if (Object.prototype.hasOwnProperty.call(KIT_COMPONENT_PROPS, node.type)) {
    return node.type;
  }
  if (node.type === "kit") {
    const component = node.props.component;
    if (
      typeof component === "string" &&
      Object.prototype.hasOwnProperty.call(KIT_COMPONENT_PROPS, component)
    ) {
      return component;
    }
  }
  return null;
}

function kitEventKind(component, key) {
  if (key === "onChange") {
    if (component === "Input" || component === "Textarea") {
      return "input";
    }
    if (KIT_CHANGE_COMPONENTS.has(component)) {
      return "change";
    }
    return undefined;
  }
  const extra = KIT_EXTRA_EVENT_PROPS[key];
  if (extra !== undefined) {
    return extra;
  }
  return EVENT_KIND_BY_PROP.get(key);
}

function kitAllowsEventKind(component, kind) {
  if (KIT_GENERIC_EVENT_KINDS.has(kind)) {
    return true;
  }
  const extra = KIT_EVENT_KINDS[component];
  return extra !== undefined && extra.has(kind);
}

function descriptorIdFor(node) {
  if (node.props.id !== undefined && node.props.id !== null) {
    return String(node.props.id);
  }
  return "r" + node.uid;
}

function isPortalHostNode(value) {
  return (
    value !== null &&
    typeof value === "object" &&
    typeof value.type === "string" &&
    value.type !== "#root" &&
    value.type !== "#text" &&
    Array.isArray(value.children) &&
    typeof value.windowId === "number"
  );
}

function zeroBounds() {
  return { origin: { x: 0, y: 0 }, size: { width: 0, height: 0 } };
}

function nodeBounds(node) {
  const lookup = globalThis.__korvid_element_bounds;
  if (typeof lookup !== "function" || typeof node.windowId !== "number") {
    return null;
  }
  const bounds = lookup(node.windowId, descriptorIdFor(node));
  if (bounds === null || bounds === undefined || typeof bounds !== "object") {
    return null;
  }
  return bounds;
}

function measureNode(node, callback, includePage) {
  if (typeof callback !== "function") {
    throw new TypeError("korvid/react: measure expects a callback function");
  }
  const measure = globalThis.__korvid_measure;
  if (typeof measure !== "function" || typeof node.windowId !== "number") {
    if (includePage) {
      callback(0, 0, 0, 0, 0, 0);
    } else {
      callback(0, 0, 0, 0);
    }
    return;
  }
  measure(node.windowId, descriptorIdFor(node), (raw) => {
    const bounds =
      raw !== null && raw !== undefined && typeof raw === "object" ? raw : zeroBounds();
    const x = bounds.origin.x;
    const y = bounds.origin.y;
    const width = bounds.size.width;
    const height = bounds.size.height;
    if (includePage) {
      callback(x, y, width, height, x, y);
    } else {
      callback(x, y, width, height);
    }
  });
}

function addRefMethods(node) {
  node.getBoundingClientRect = function () {
    const bounds = nodeBounds(node);
    const point = bounds === null ? zeroBounds() : bounds;
    const x = point.origin.x;
    const y = point.origin.y;
    const width = point.size.width;
    const height = point.size.height;
    return {
      x: x,
      y: y,
      left: x,
      top: y,
      width: width,
      height: height,
      right: x + width,
      bottom: y + height,
    };
  };
  node.measure = function (callback) {
    measureNode(node, callback, true);
  };
  node.measureInWindow = function (callback) {
    measureNode(node, callback, false);
  };
  return node;
}

function normalizeProps(props) {
  const out = {};
  if (props === null || props === undefined) {
    return out;
  }
  for (const key of Object.keys(props)) {
    if (
      key === "children" ||
      key === "key" ||
      key === "ref" ||
      key === "__self" ||
      key === "__source"
    ) {
      continue;
    }
    out[key] = props[key];
  }
  return out;
}

function detach(node) {
  if (node.parent !== null) {
    const index = node.parent.children.indexOf(node);
    if (index !== -1) {
      node.parent.children.splice(index, 1);
    }
    node.parent = null;
  }
}

function appendNode(parent, child) {
  detach(child);
  child.parent = parent;
  parent.children.push(child);
}

function insertNode(parent, child, before) {
  detach(child);
  child.parent = parent;
  if (before === null || before === undefined) {
    parent.children.push(child);
    return;
  }
  const index = parent.children.indexOf(before);
  if (index === -1) {
    parent.children.push(child);
  } else {
    parent.children.splice(index, 0, child);
  }
}

function removeNode(parent, child) {
  if (child.parent === parent) {
    detach(child);
  }
}

function clearNodeChildren(node) {
  for (const child of node.children.slice()) {
    detach(child);
  }
}

function notifyHostWindow(windowId) {
  if (typeof globalThis.__korvid_notify_window === "function") {
    globalThis.__korvid_notify_window(windowId);
    return;
  }
  const native = globalThis.__korvid;
  if (native !== undefined && native !== null && typeof native.notify === "function") {
    native.notify(windowId);
  }
}

function stopNativePropagation() {
  const native = globalThis.__korvid;
  if (native !== undefined && native !== null && typeof native.stopPropagation === "function") {
    native.stopPropagation();
  }
}

function currentNodeTimestamp() {
  if (
    typeof performance !== "undefined" &&
    performance !== null &&
    typeof performance.now === "function"
  ) {
    return performance.now();
  }
  return Date.now();
}

/**
 * Create the react-reconciler mutation-mode host config for Korvid's
 * descriptor tree. The object is stateless across windows apart from the
 * update priority the reconciler stores through setCurrentUpdatePriority().
 */
export function createHostConfig() {
  let currentUpdatePriority = DEFAULT_EVENT_PRIORITY;

  return {
    rendererVersion: "0.0.0",
    rendererPackageName: "korvid/react",
    isPrimaryRenderer: true,
    supportsMutation: true,
    supportsPersistence: false,
    supportsHydration: false,
    supportsResources: false,
    supportsSingletons: false,
    supportsTestSelectors: false,

    createInstance(type, props, rootContainer) {
      if (typeof type !== "string" || type.length === 0) {
        throw new TypeError("korvid/react: host element type must be a non-empty string");
      }
      const normalized = normalizeProps(props);
      let value = undefined;
      if (type === "input") {
        if (normalized.value !== undefined && normalized.value !== null) {
          value = String(normalized.value);
        } else if (normalized.defaultValue !== undefined && normalized.defaultValue !== null) {
          value = String(normalized.defaultValue);
        } else {
          value = "";
        }
      }
      const windowId =
        rootContainer !== null &&
        rootContainer !== undefined &&
        typeof rootContainer === "object" &&
        typeof rootContainer.windowId === "number"
          ? rootContainer.windowId
          : null;
      return addRefMethods({
        uid: nextNodeUid++,
        type: type,
        props: normalized,
        children: [],
        parent: null,
        text: null,
        hidden: false,
        value: value,
        id: hostNodeId(normalized),
        windowId: windowId,
      });
    },
    createTextInstance(text) {
      return {
        uid: 0,
        type: "#text",
        props: {},
        children: [],
        parent: null,
        text: String(text),
        hidden: false,
      };
    },
    appendInitialChild(parent, child) {
      appendNode(parent, child);
    },
    finalizeInitialChildren() {
      return false;
    },
    shouldSetTextContent() {
      return false;
    },

    prepareForCommit() {
      return null;
    },
    resetAfterCommit(container) {
      if (!container.suppressNotify && typeof container.windowId === "number") {
        notifyHostWindow(container.windowId);
      }
    },
    commitUpdate(instance, type, oldProps, newProps) {
      const normalized = normalizeProps(newProps);
      instance.props = normalized;
      instance.id = hostNodeId(normalized);
      if (instance.type === "input") {
        if (normalized.value !== undefined && normalized.value !== null) {
          instance.value = String(normalized.value);
        }
      }
    },
    commitTextUpdate(textInstance, oldText, newText) {
      textInstance.text = String(newText);
    },
    commitMount() {},
    appendChild(parent, child) {
      appendNode(parent, child);
    },
    appendChildToContainer(container, child) {
      appendNode(container, child);
    },
    insertBefore(parent, child, before) {
      insertNode(parent, child, before);
    },
    insertInContainerBefore(container, child, before) {
      insertNode(container, child, before);
    },
    removeChild(parent, child) {
      removeNode(parent, child);
    },
    removeChildFromContainer(container, child) {
      removeNode(container, child);
    },
    clearContainer(container) {
      clearNodeChildren(container);
    },
    resetTextContent(instance) {
      clearNodeChildren(instance);
    },
    detachDeletedInstance() {},

    getRootHostContext() {
      return {};
    },
    getChildHostContext(parentContext) {
      return parentContext;
    },
    getPublicInstance(instance) {
      return instance;
    },
    preparePortalMount(containerInfo) {
      if (!isPortalHostNode(containerInfo)) {
        throw new TypeError(
          "korvid/react: a portal container must be a Korvid host element ref (not a DOM node)",
        );
      }
    },

    scheduleTimeout(fn, delay) {
      return setTimeout(fn, delay);
    },
    cancelTimeout(timerId) {
      clearTimeout(timerId);
    },
    noTimeout: -1,
    supportsMicrotasks: true,
    scheduleMicrotask(fn) {
      queueMicrotask(fn);
    },

    getCurrentUpdatePriority() {
      return currentUpdatePriority;
    },
    setCurrentUpdatePriority(priority) {
      currentUpdatePriority = priority;
    },
    resolveUpdatePriority() {
      return currentUpdatePriority;
    },
    trackSchedulerEvent() {},
    resolveEventType() {
      return null;
    },
    resolveEventTimeStamp() {
      return -1.1;
    },
    shouldAttemptEagerTransition() {
      return false;
    },

    maySuspendCommit() {
      return false;
    },
    maySuspendCommitOnUpdate() {
      return false;
    },
    maySuspendCommitInSyncRender() {
      return false;
    },
    preloadInstance() {
      return false;
    },
    startSuspendingCommit() {},
    suspendInstance() {},
    waitForCommitToBeReady() {
      return null;
    },

    hideInstance(instance) {
      instance.hidden = true;
    },
    hideTextInstance(instance) {
      instance.hidden = true;
    },
    unhideInstance(instance) {
      instance.hidden = false;
    },
    unhideTextInstance(instance) {
      instance.hidden = false;
    },
  };
}

function requireStyleObject(value, path, label) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) {
    throw new TypeError("korvid/react: " + label + " at " + path + " must be an object");
  }
  return Object.assign({}, value);
}

function unsupportedProp(key, type, path) {
  if (key === "className") {
    throw new TypeError("korvid/react: className is not supported; use the style prop at " + path);
  }
  if (EVENT_KIND_BY_PROP.has(key) || key.startsWith("on")) {
    throw new Error("korvid/react: React event prop `" + key + "` is not supported at " + path);
  }
  if (key.startsWith("aria")) {
    throw new Error(
      "korvid/react: accessibility prop `" + key + "` is not supported at " + path,
    );
  }
  throw new Error("korvid/react: unsupported prop `" + key + "` on <" + type + "> at " + path);
}

function validateNodeProps(node, path) {
  if (node.type === "uniformList" && node.children.length > 0) {
    throw new Error("korvid/react: uniformList cannot have children at " + path);
  }
  if (
    node.type === "kit" &&
    (typeof node.props.component !== "string" ||
      !Object.prototype.hasOwnProperty.call(KIT_COMPONENT_PROPS, node.props.component))
  ) {
    throw new Error("korvid/react: unknown kit component at " + path + ": " + String(node.props.component));
  }
  const kitComponent = kitComponentFor(node);
  if (kitComponent !== null && !KIT_CHILD_COMPONENTS.has(kitComponent) && node.children.length > 0) {
    throw new Error("korvid/react: kit component <" + kitComponent + "> cannot have children at " + path);
  }
  const allowedLeaf = LEAF_PROPS[node.type];
  for (const key of Object.keys(node.props)) {
    if (COMMON_PROPS.has(key)) {
      continue;
    }
    if (kitComponent !== null) {
      if (key === "component" && node.type === "kit") {
        continue;
      }
      const kind = kitEventKind(kitComponent, key);
      if (kind !== undefined) {
        const handler = node.props[key];
        if (handler !== undefined && handler !== null && typeof handler !== "function") {
          throw new TypeError("korvid/react: " + key + " at " + path + " must be a function");
        }
        if (typeof handler === "function" && !kitAllowsEventKind(kitComponent, kind)) {
          throw new Error(
            "korvid/react: event prop `" +
              key +
              "` is not supported on kit component <" +
              kitComponent +
              "> at " +
              path,
          );
        }
        continue;
      }
      if (KIT_COMPONENT_PROPS[kitComponent].has(key)) {
        continue;
      }
      if (Object.prototype.hasOwnProperty.call(ACCESSIBILITY_PROP_MAP, key)) {
        continue;
      }
      unsupportedProp(key, node.type, path);
      continue;
    }
    if (allowedLeaf !== undefined && allowedLeaf.has(key)) {
      continue;
    }
    if (EVENT_KIND_BY_PROP.has(key)) {
      const handler = node.props[key];
      if (handler !== undefined && handler !== null && typeof handler !== "function") {
        throw new TypeError("korvid/react: " + key + " at " + path + " must be a function");
      }
      continue;
    }
    if (Object.prototype.hasOwnProperty.call(ACCESSIBILITY_PROP_MAP, key)) {
      continue;
    }
    if (key === "disabled" && node.type !== "input") {
      throw new Error(
        "korvid/react: prop `disabled` is only supported on <input> at " + path,
      );
    }
    unsupportedProp(key, node.type, path);
  }
}

function collectOwnEventKinds(node) {
  const kinds = new Set();
  const kitComponent = kitComponentFor(node);
  for (const key of Object.keys(node.props)) {
    const kind = kitComponent !== null ? kitEventKind(kitComponent, key) : EVENT_KIND_BY_PROP.get(key);
    if (kind === undefined) {
      continue;
    }
    const handler = node.props[key];
    if (typeof handler === "function") {
      if (kitComponent !== null && !kitAllowsEventKind(kitComponent, kind)) {
        continue;
      }
      kinds.add(kind);
    }
  }
  return kinds;
}

function eventKindsFromNode(node) {
  const kinds = new Set();
  let current = node;
  while (current !== null && current !== undefined) {
    if (current.type !== "#root" && current.type !== "#text") {
      for (const kind of collectOwnEventKinds(current)) {
        if (kind !== "hover") {
          kinds.add(kind);
        }
      }
    }
    current = current.parent;
  }
  return kinds;
}

function hasFocusEventProps(props) {
  for (const key of ["onFocus", "onFocusCapture", "onBlur", "onBlurCapture"]) {
    if (typeof props[key] === "function") {
      return true;
    }
  }
  return false;
}

function resolveFocusable(props, path) {
  const tabIndex = props.tabIndex;
  const focusable = props.focusable;
  if (focusable === false) {
    return null;
  }
  if (focusable === undefined && (tabIndex === undefined || tabIndex === null)) {
    return null;
  }
  let index = null;
  if (tabIndex !== undefined && tabIndex !== null) {
    if (!Number.isInteger(tabIndex)) {
      throw new TypeError("korvid/react: tabIndex at " + path + " must be an integer");
    }
    index = tabIndex;
  } else if (typeof focusable === "number") {
    if (!Number.isInteger(focusable)) {
      throw new TypeError("korvid/react: focusable at " + path + " must be a boolean or integer");
    }
    index = focusable;
  } else if (typeof focusable !== "boolean" && focusable !== undefined) {
    throw new TypeError("korvid/react: focusable at " + path + " must be a boolean or integer");
  }
  return { tabIndex: index };
}

const ACCESSIBILITY_BOOLEAN_KEYS = new Set(["selected", "expanded", "toggled"]);
const ACCESSIBILITY_NUMBER_KEYS = new Set([
  "numericValue",
  "numericValueStep",
  "minNumericValue",
  "maxNumericValue",
]);
const ACCESSIBILITY_COUNT_KEYS = new Set([
  "level",
  "positionInSet",
  "sizeOfSet",
  "rowIndex",
  "columnIndex",
  "rowCount",
  "columnCount",
]);

function accessibilityBoolean(prop, value, path) {
  if (typeof value === "boolean") {
    return value;
  }
  if (value === "true") {
    return true;
  }
  if (value === "false") {
    return false;
  }
  throw new TypeError("korvid/react: " + prop + " at " + path + " must be a boolean");
}

function accessibilityNumber(prop, value, path) {
  const number = typeof value === "number" ? value : Number(value);
  if (!Number.isFinite(number) || (typeof value === "string" && value.trim() === "")) {
    throw new TypeError("korvid/react: " + prop + " at " + path + " must be a finite number");
  }
  return number;
}

function accessibilityCount(prop, value, path) {
  const number = accessibilityNumber(prop, value, path);
  if (!Number.isInteger(number) || number < 0) {
    throw new TypeError("korvid/react: " + prop + " at " + path + " must be a non-negative integer");
  }
  return number;
}

function buildAccessibility(props, path) {
  const out = {};
  for (const prop of Object.keys(props)) {
    const key = ACCESSIBILITY_PROP_MAP[prop];
    if (key === undefined) {
      continue;
    }
    const value = props[prop];
    if (value === undefined || value === null) {
      continue;
    }
    if (key === "activeDescendant") {
      if (value !== false && value !== "") {
        out.activeDescendant = true;
      }
      continue;
    }
    if (ACCESSIBILITY_BOOLEAN_KEYS.has(key)) {
      if (key === "toggled" && value === "mixed") {
        out.toggled = "mixed";
        continue;
      }
      out[key] = accessibilityBoolean(prop, value, path);
      continue;
    }
    if (ACCESSIBILITY_NUMBER_KEYS.has(key)) {
      out[key] = accessibilityNumber(prop, value, path);
      continue;
    }
    if (ACCESSIBILITY_COUNT_KEYS.has(key)) {
      out[key] = accessibilityCount(prop, value, path);
      continue;
    }
    out[key] = String(value);
  }
  return out;
}

function descriptorPropsFor(node, path, environment) {
  const kitComponent = kitComponentFor(node);
  if (kitComponent !== null) {
    const props = { component: kitComponent };
    for (const key of Object.keys(node.props)) {
      if (key === "component" || COMMON_PROPS.has(key)) {
        continue;
      }
      if (Object.prototype.hasOwnProperty.call(ACCESSIBILITY_PROP_MAP, key)) {
        continue;
      }
      if (kitEventKind(kitComponent, key) !== undefined) {
        continue;
      }
      if (node.props[key] === undefined) {
        continue;
      }
      props[key] = node.props[key];
    }
    return props;
  }
  switch (node.type) {
    case "img": {
      const props = {};
      if (node.props.src !== undefined) {
        props.src = node.props.src;
      }
      if (node.props.objectFit !== undefined) {
        props.objectFit = node.props.objectFit;
      }
      return props;
    }
    case "svg": {
      const props = {};
      for (const key of ["path", "externalPath", "data"]) {
        if (node.props[key] !== undefined) {
          props[key] = node.props[key];
        }
      }
      return props;
    }
    case "input": {
      const props = {};
      for (const key of ["value", "defaultValue", "placeholder"]) {
        if (node.props[key] !== undefined && node.props[key] !== null) {
          props[key] = String(node.props[key]);
        }
      }
      if (node.props.disabled !== undefined && node.props.disabled !== null) {
        if (typeof node.props.disabled !== "boolean") {
          throw new TypeError("korvid/react: disabled at " + path + " must be a boolean");
        }
        props.disabled = node.props.disabled;
      }
      return props;
    }
    case "uniformList": {
      const count = node.props.count;
      if (!Number.isInteger(count) || count < 0) {
        throw new TypeError("korvid/react: count at " + path + " must be a non-negative integer");
      }
      if (typeof node.props.renderItem !== "function") {
        throw new TypeError("korvid/react: renderItem at " + path + " must be a function");
      }
      return { count: count, renderItem: environment.bindUniformList(node, path) };
    }
    case "canvas":
      throw new Error("korvid/react: host type <" + node.type + "> is not supported yet at " + path);
    case "div":
    case "text":
      return undefined;
    default:
      return undefined;
  }
}

function buildSyntheticEvent(type, target, payload, kind) {
  const event = {
    type: type,
    target: target,
    currentTarget: target,
    nativeEvent: payload === undefined ? {} : payload,
    bubbles: kind !== "hover",
    cancelable: true,
    defaultPrevented: false,
    returnValue: true,
    cancelBubble: false,
    timeStamp: currentNodeTimestamp(),
    __stopped: false,
  };
  if (payload !== null && typeof payload === "object") {
    for (const key of Object.keys(payload)) {
      event[key] = payload[key];
    }
    const modifiers = payload.modifiers;
    if (modifiers !== null && typeof modifiers === "object") {
      event.altKey = Boolean(modifiers.alt);
      event.ctrlKey = Boolean(modifiers.control);
      event.metaKey = Boolean(modifiers.platform);
      event.shiftKey = Boolean(modifiers.shift);
      event.fnKey = Boolean(modifiers.function);
      event.getModifierState = function (state) {
        if (state === "Alt") {
          return event.altKey;
        }
        if (state === "Control") {
          return event.ctrlKey;
        }
        if (state === "Meta") {
          return event.metaKey;
        }
        if (state === "Shift") {
          return event.shiftKey;
        }
        return false;
      };
    }
    const position = payload.position;
    if (position !== null && typeof position === "object") {
      event.clientX = position.x;
      event.clientY = position.y;
      event.pageX = position.x;
      event.pageY = position.y;
      event.screenX = position.x;
      event.screenY = position.y;
    }
    if (payload.clickCount !== undefined) {
      event.detail = payload.clickCount;
    }
    const selection = payload.selection;
    if (selection !== null && typeof selection === "object") {
      event.selectionStart = selection.start;
      event.selectionEnd = selection.end;
    }
  }
  event.preventDefault = function () {
    this.defaultPrevented = true;
    this.returnValue = false;
  };
  event.stopPropagation = function () {
    this.__stopped = true;
    this.cancelBubble = true;
  };
  event.persist = function () {};
  event.isDefaultPrevented = function () {
    return this.defaultPrevented;
  };
  event.isPropagationStopped = function () {
    return this.__stopped === true;
  };
  return event;
}

function eventChain(node) {
  const chain = [];
  let current = node;
  while (current !== null && current !== undefined) {
    if (current.type !== "#root") {
      chain.push(current);
    }
    current = current.parent;
  }
  return chain;
}

function dispatchVariant(node, variant, payload, kind) {
  const chain = eventChain(node);
  const event = buildSyntheticEvent(variant.type, node, payload, kind);
  const captureProp = variant.capture;
  const bubbleProp = variant.bubble;

  if (captureProp !== undefined) {
    for (let index = chain.length - 1; index >= 0; index--) {
      if (event.__stopped) {
        break;
      }
      const current = chain[index];
      const handler = current.props[captureProp];
      if (typeof handler === "function") {
        event.currentTarget = current;
        handler(event);
      }
    }
  }
  if (!event.__stopped && bubbleProp !== undefined) {
    for (let index = 0; index < chain.length; index++) {
      if (event.__stopped) {
        break;
      }
      const current = chain[index];
      const handler = current.props[bubbleProp];
      if (typeof handler === "function") {
        event.currentTarget = current;
        handler(event);
      }
    }
  }
}

function dispatchHoverEvent(node, payload) {
  const entered = payload === true;
  const type = entered ? "mouseenter" : "mouseleave";
  const bubbleProp = entered ? "onMouseEnter" : "onMouseLeave";
  const captureProp = entered ? "onMouseEnterCapture" : "onMouseLeaveCapture";
  const event = buildSyntheticEvent(type, node, payload, "hover");
  const capture = node.props[captureProp];
  if (typeof capture === "function") {
    event.currentTarget = node;
    capture(event);
  }
  if (!event.__stopped) {
    const bubble = node.props[bubbleProp];
    if (typeof bubble === "function") {
      event.currentTarget = node;
      bubble(event);
    }
  }
}

function runEventDispatch(spec, environment, callback) {
  const previous = environment.hostConfig.getCurrentUpdatePriority();
  environment.hostConfig.setCurrentUpdatePriority(spec.priority);
  try {
    if (spec.priority === DISCRETE_EVENT_PRIORITY) {
      return environment.reconciler.flushSyncFromReconciler(callback);
    }
    return callback();
  } finally {
    environment.hostConfig.setCurrentUpdatePriority(previous);
  }
}

function dispatchReactEvent(node, kind, payload, environment) {
  if (node.type === "input" && node.props.disabled === true) {
    return;
  }
  const spec = EVENT_SPECS[kind];
  if (spec === undefined) {
    return;
  }
  try {
    if (spec.hover === true) {
      runEventDispatch(spec, environment, () => dispatchHoverEvent(node, payload));
      return;
    }
    if (
      node.type === "input" &&
      payload !== null &&
      typeof payload === "object" &&
      typeof payload.value === "string"
    ) {
      node.value = payload.value;
    }
    runEventDispatch(spec, environment, () => {
      for (const variant of spec.variants) {
        dispatchVariant(node, variant, payload, kind);
      }
    });
  } finally {
    if (spec.nativeBubble) {
      stopNativePropagation();
    }
  }
}

function serializeNode(node, path, environment, inheritedKinds) {
  if (node === null || typeof node !== "object") {
    throw new Error("korvid/react: invalid host node at " + path);
  }
  if (node.type === "#text") {
    return node.hidden ? "" : node.text;
  }
  if (typeof node.type !== "string") {
    throw new TypeError("korvid/react: host node type at " + path + " must be a string");
  }
  validateNodeProps(node, path);
  const kitComponent = kitComponentFor(node);

  const ownKinds = collectOwnEventKinds(node);
  const childInheritedKinds = new Set(inheritedKinds);
  for (const kind of ownKinds) {
    if (kind !== "hover") {
      childInheritedKinds.add(kind);
    }
  }
  const disabledInput = node.type === "input" && node.props.disabled === true;

  let id;
  if (node.props.id !== undefined && node.props.id !== null) {
    id = descriptorIdFor(node);
    const previous = environment.explicitIds.get(id);
    if (previous !== undefined) {
      throw new Error(
        'korvid: duplicate element id "' + id + '" at ' + path + " (already used at " + previous + ")",
      );
    }
    environment.explicitIds.set(id, path);
  } else {
    id = "r" + node.uid;
  }
  // node.uid is stable across renders; descriptorIdFor() mirrors this id for
  // ref measurement.

  const style = {};
  if (node.props.style !== undefined && node.props.style !== null) {
    Object.assign(style, requireStyleObject(node.props.style, path, "style"));
  }
  if (node.hidden) {
    style.hidden = true;
  }

  const descriptor = {
    type: kitComponent !== null ? "kit" : node.type,
    path: path,
    id: id,
    style: style,
    events: {},
    children: [],
  };

  const states = {};
  if (node.props.hoverStyle !== undefined) {
    states.hover = requireStyleObject(node.props.hoverStyle, path, "hoverStyle");
  }
  if (node.props.activeStyle !== undefined) {
    states.active = requireStyleObject(node.props.activeStyle, path, "activeStyle");
  }
  if (node.props.focusStyle !== undefined) {
    states.focus = requireStyleObject(node.props.focusStyle, path, "focusStyle");
  }
  if (node.props.focusVisibleStyle !== undefined) {
    states.focusVisible = requireStyleObject(
      node.props.focusVisibleStyle,
      path,
      "focusVisibleStyle",
    );
  }
  if (node.props.groupHover !== undefined) {
    const groups = requireStyleObject(node.props.groupHover, path, "groupHover");
    states.groupHover = {};
    for (const name of Object.keys(groups)) {
      states.groupHover[String(name)] = requireStyleObject(
        groups[name],
        path,
        "groupHover." + name,
      );
    }
  }
  if (Object.keys(states).length > 0) {
    descriptor.states = states;
  }
  if (node.props.group !== undefined) {
    descriptor.group = String(node.props.group);
  }

  const hasFocusProps = hasFocusEventProps(node.props);
  let focusable = resolveFocusable(node.props, path);
  if (
    focusable === null &&
    node.props.focusable !== false &&
    !disabledInput &&
    (node.type === "input" || hasFocusProps)
  ) {
    focusable = { tabIndex: null };
  }
  if (disabledInput) {
    focusable = null;
  }
  if (focusable !== null) {
    descriptor.focusable = focusable;
  }

  const accessibility = buildAccessibility(node.props, path);
  if (Object.keys(accessibility).length > 0) {
    descriptor.accessibility = accessibility;
  }

  const props = descriptorPropsFor(node, path, environment);
  if (props !== undefined) {
    descriptor.props = props;
  }

  const activeKinds = new Set(inheritedKinds);
  for (const kind of ownKinds) {
    activeKinds.add(kind);
  }
  const events = {};
  for (const kind of activeKinds) {
    if (disabledInput) {
      continue;
    }
    const spec = EVENT_SPECS[kind];
    if (spec === undefined) {
      continue;
    }
    if (
      (kind === "input" || kind === "submit") &&
      node.type !== "input" &&
      kitComponent !== "Input" &&
      kitComponent !== "Textarea" &&
      kitComponent !== "CodeEditor"
    ) {
      continue;
    }
    if ((kind === "focus" || kind === "blur") && focusable === null) {
      continue;
    }
    events[kind] = environment.bindEvent(node, kind);
  }
  descriptor.events = events;

  for (let index = 0; index < node.children.length; index++) {
    descriptor.children.push(
      serializeNode(node.children[index], path + "." + index, environment, childInheritedKinds),
    );
  }
  return descriptor;
}

function renderTree(container, windowId, environment) {
  const rootPath = "w" + windowId + ".0";
  environment.explicitIds = new Map();
  environment.renderEpoch += 1;
  const children = [];
  for (let index = 0; index < container.children.length; index++) {
    children.push(
      serializeNode(
        container.children[index],
        rootPath + ".r." + index,
        environment,
        new Set(),
      ),
    );
  }
  environment.pruneLists(windowId, environment.renderEpoch);
  if (container.children.length === 1 && container.children[0].type !== "#text") {
    return children[0];
  }
  return {
    type: "div",
    path: rootPath + ".root",
    id: rootPath + ".root",
    style: { flex: true, flexCol: true },
    events: {},
    children: children,
  };
}

/**
 * Build a React window bridge around a react-reconciler factory. Each
 * component(element) result registers one React root per Korvid window and
 * serializes its host tree to the element descriptor JSON the converter reads.
 * Passing `{ fastRefresh }` with the app's `react-refresh/runtime` object
 * installs the DevTools hook before renderer injection and registers a prelude
 * hot-apply handler that runs `performReactRefresh()`.
 */
function normalizeFastRefresh(options) {
  if (options === undefined || options === null) {
    return null;
  }
  if (typeof options !== "object" || Array.isArray(options)) {
    throw new TypeError("korvid/react: createReactRenderer options must be an object");
  }
  const fastRefresh = options.fastRefresh;
  if (fastRefresh === undefined || fastRefresh === null) {
    return null;
  }
  if (typeof fastRefresh !== "object" && typeof fastRefresh !== "function") {
    throw new TypeError("korvid/react: options.fastRefresh must be a refresh runtime object");
  }
  if (typeof fastRefresh.injectIntoGlobalHook !== "function") {
    throw new TypeError("korvid/react: options.fastRefresh.injectIntoGlobalHook must be a function");
  }
  if (typeof fastRefresh.performReactRefresh !== "function") {
    throw new TypeError("korvid/react: options.fastRefresh.performReactRefresh must be a function");
  }
  return fastRefresh;
}

export function createReactRenderer(reconcilerFactory, options) {
  if (typeof reconcilerFactory !== "function") {
    throw new TypeError("korvid/react: createReactRenderer expects a reconciler factory function");
  }
  const hostConfig = createHostConfig();
  const reconciler = reconcilerFactory(hostConfig);
  if (
    reconciler === null ||
    typeof reconciler !== "object" ||
    typeof reconciler.createContainer !== "function" ||
    typeof reconciler.updateContainerSync !== "function" ||
    typeof reconciler.flushSyncFromReconciler !== "function" ||
    typeof reconciler.flushPassiveEffects !== "function"
  ) {
    throw new TypeError("korvid/react: the reconciler factory did not return a react-reconciler instance");
  }
  const fastRefresh = normalizeFastRefresh(options);
  let refreshHookInjected = false;
  let devtoolsAttempted = false;
  let devtoolsInjected = false;

  function ensureRefreshHook() {
    if (fastRefresh === null || refreshHookInjected) {
      return;
    }
    if (globalThis.__korvid_fast_refresh_injected !== fastRefresh) {
      fastRefresh.injectIntoGlobalHook(globalThis);
    }
    refreshHookInjected = true;
  }

  if (fastRefresh !== null) {
    const register = globalThis.__korvid_hot_register_handler;
    if (typeof register !== "function") {
      throw new Error("korvid/react: the host hot handler table is not installed");
    }
    register(function () {
      fastRefresh.performReactRefresh();
    });
  }

  function injectDevTools() {
    if (devtoolsInjected) {
      return true;
    }
    if (typeof reconciler.injectIntoDevTools !== "function") {
      return false;
    }
    ensureRefreshHook();
    if (typeof globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__ === "undefined") {
      return false;
    }
    devtoolsAttempted = true;
    devtoolsInjected = reconciler.injectIntoDevTools() === true;
    return devtoolsInjected;
  }

  function reportError(label) {
    return (error) => {
      console.error("korvid: " + label + ": " + describeError(error));
    };
  }

  const onUncaughtError = reportError("uncaught React error");
  const onCaughtError = reportError("caught React error");
  const onRecoverableError = reportError("recoverable React error");

  const environment = {
    hostConfig: hostConfig,
    reconciler: reconciler,
    explicitIds: new Map(),
    listStates: new Map(),
    renderEpoch: 0,
    dispatchEvent(node, kind, payload) {
      dispatchReactEvent(node, kind, payload, environment);
    },
    bindEvent(node, kind) {
      const register = globalThis.__korvid_register_handler;
      if (typeof register !== "function") {
        throw new Error("korvid/react: the host handler table is not installed");
      }
      return register(function (payload) {
        environment.dispatchEvent(node, kind, payload);
      });
    },
  };

  function disposeListState(state) {
    for (const entry of state.roots.values()) {
      entry.container.suppressNotify = true;
      try {
        reconciler.flushSyncFromReconciler(() => {
          reconciler.updateContainerSync(null, entry.root, null, null);
        });
      } catch (error) {
        console.error("korvid/react: list item unmount failed: " + describeError(error));
      }
    }
    state.roots.clear();
  }

  environment.bindUniformList = function (node, path) {
    let state = environment.listStates.get(node.uid);
    if (state === undefined) {
      state = {
        uid: node.uid,
        node: node,
        windowId: node.windowId,
        roots: new Map(),
        lastEpoch: environment.renderEpoch,
      };
      environment.listStates.set(node.uid, state);
    } else {
      state.node = node;
      state.windowId = node.windowId;
      state.lastEpoch = environment.renderEpoch;
    }
    const register = globalThis.__korvid_register_handler;
    if (typeof register !== "function") {
      throw new Error("korvid/react: the host handler table is not installed");
    }
    return register(function (index, context) {
      return renderReactListItem(state, index, context);
    }, path);
  };

  environment.pruneLists = function (windowId, epoch) {
    for (const [uid, state] of Array.from(environment.listStates)) {
      if (state.windowId === windowId && state.lastEpoch !== epoch) {
        disposeListState(state);
        environment.listStates.delete(uid);
      }
    }
  };

  environment.disposeWindowLists = function (windowId) {
    for (const [uid, state] of Array.from(environment.listStates)) {
      if (state.windowId === windowId) {
        disposeListState(state);
        environment.listStates.delete(uid);
      }
    }
  };

  function renderReactListItem(state, index, context) {
    if (!Number.isInteger(index) || index < 0) {
      throw new TypeError("korvid/react: uniformList item index must be a non-negative integer");
    }
    const renderItem = state.node.props.renderItem;
    if (typeof renderItem !== "function") {
      throw new TypeError("korvid/react: uniformList renderItem must be a function");
    }
    const element = renderItem(index);
    let entry = state.roots.get(index);
    if (entry === undefined) {
      const container = {
        uid: 0,
        type: "#root",
        windowId: state.windowId,
        props: {},
        children: [],
        parent: state.node,
        text: null,
        hidden: false,
        suppressNotify: true,
      };
      const root = reconciler.createContainer(
        container,
        CONCURRENT_ROOT,
        null,
        false,
        null,
        "",
        onUncaughtError,
        onCaughtError,
        onRecoverableError,
        null,
      );
      entry = { container: container, root: root };
      state.roots.set(index, entry);
      try {
        reconciler.flushSyncFromReconciler(() => {
          reconciler.updateContainerSync(element, root, null, null);
        });
      } catch (error) {
        state.roots.delete(index);
        throw error;
      } finally {
        container.suppressNotify = false;
      }
    } else {
      entry.container.suppressNotify = true;
      try {
        reconciler.flushSyncFromReconciler(() => {
          reconciler.updateContainerSync(element, entry.root, null, null);
        });
      } finally {
        entry.container.suppressNotify = false;
      }
    }
    const basePath =
      context !== null && typeof context === "object" && typeof context.path === "string"
        ? context.path
        : "w" + state.windowId + ".list" + state.uid + ".i" + index;
    const explicitIds =
      context !== null && typeof context === "object" && context.explicitIds instanceof Map
        ? context.explicitIds
        : new Map();
    const itemEnvironment = Object.assign({}, environment, { explicitIds: explicitIds });
    const inheritedKinds = eventKindsFromNode(state.node);
    const children = [];
    for (let childIndex = 0; childIndex < entry.container.children.length; childIndex++) {
      children.push(
        serializeNode(
          entry.container.children[childIndex],
          basePath + ".r." + childIndex,
          itemEnvironment,
          inheritedKinds,
        ),
      );
    }
    if (children.length === 1 && children[0] !== null && typeof children[0] === "object") {
      return { __korvidDescriptor: true, descriptor: children[0] };
    }
    return {
      __korvidDescriptor: true,
      descriptor: {
        type: "div",
        path: basePath + ".root",
        id: basePath + ".root",
        style: { flex: true, flexCol: true },
        events: {},
        children: children,
      },
    };
  }

  function createWindowRenderer(element) {
    const roots = new Map();

    return {
      render(windowId) {
        if (!devtoolsAttempted) {
          injectDevTools();
        }
        let entry = roots.get(windowId);
        if (entry === undefined) {
          const container = {
            uid: 0,
            type: "#root",
            windowId: windowId,
            props: {},
            children: [],
            parent: null,
            text: null,
            hidden: false,
            suppressNotify: false,
          };
          const root = reconciler.createContainer(
            container,
            CONCURRENT_ROOT,
            null,
            false,
            null,
            "",
            onUncaughtError,
            onCaughtError,
            onRecoverableError,
            null,
          );
          entry = { container: container, root: root };
          roots.set(windowId, entry);
          container.suppressNotify = true;
          try {
            reconciler.flushSyncFromReconciler(() => {
              reconciler.updateContainerSync(element, root, null, null);
            });
          } catch (error) {
            roots.delete(windowId);
            throw error;
          } finally {
            container.suppressNotify = false;
          }
        }
        return renderTree(entry.container, windowId, environment);
      },

      flush(windowId) {
        if (!roots.has(windowId)) {
          return;
        }
        reconciler.flushPassiveEffects();
      },

      dispose(windowId) {
        const entry = roots.get(windowId);
        if (entry === undefined) {
          return;
        }
        roots.delete(windowId);
        entry.container.suppressNotify = true;
        try {
          reconciler.flushSyncFromReconciler(() => {
            reconciler.updateContainerSync(null, entry.root, null, null);
          });
        } catch (error) {
          console.error("korvid/react: unmount failed: " + describeError(error));
        }
        environment.disposeWindowLists(windowId);
        try {
          reconciler.flushPassiveEffects();
        } catch (error) {
          console.error("korvid/react: cleanup failed: " + describeError(error));
        }
      },
    };
  }

  const renderer = {
    get reconciler() {
      return reconciler;
    },

    component(element) {
      const windowRenderer = createWindowRenderer(element);
      const component = function ReactKorvidWindow() {
        throw new Error("korvid/react: a React window component is rendered by the adapter");
      };
      Object.defineProperty(component, "__korvidWindowRenderer", { value: windowRenderer });
      return component;
    },

    openWindow(app, options, element) {
      if (app === null || typeof app !== "object" || typeof app.openWindow !== "function") {
        throw new TypeError("korvid/react: openWindow expects the app context passed to main(app)");
      }
      return app.openWindow(options, renderer.component(element));
    },

    flushSync(callback) {
      if (typeof callback !== "function") {
        throw new TypeError("korvid/react: flushSync expects a function");
      }
      return reconciler.flushSyncFromReconciler(callback);
    },

    createPortal(children, container, key) {
      if (typeof reconciler.createPortal !== "function") {
        throw new Error("korvid/react: this react-reconciler version does not expose createPortal");
      }
      if (!isPortalHostNode(container)) {
        throw new TypeError("korvid/react: createPortal expects a Korvid host element as its container");
      }
      if (key === undefined) {
        return reconciler.createPortal(children, container, null);
      }
      return reconciler.createPortal(children, container, null, key);
    },

    injectIntoDevTools() {
      return injectDevTools();
    },
  };
  return renderer;
}
