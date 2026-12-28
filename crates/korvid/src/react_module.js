// The built-in "korvid/react" adapter: a react-reconciler host config and a
// per-window React root bridge. It carries no React dependency; the app passes
// its own bundled react-reconciler factory to createReactRenderer().

const CONCURRENT_ROOT = 1;
// react-reconciler/constants DefaultEventPriority in the 0.34 host-config ABI.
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
};

let nextNodeUid = 1;

function describeError(error) {
  if (error !== null && typeof error === "object" && typeof error.stack === "string") {
    return error.stack;
  }
  return String(error);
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

    createInstance(type, props) {
      if (typeof type !== "string" || type.length === 0) {
        throw new TypeError("korvid/react: host element type must be a non-empty string");
      }
      return {
        uid: nextNodeUid++,
        type: type,
        props: normalizeProps(props),
        children: [],
        parent: null,
        text: null,
        hidden: false,
      };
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
      instance.props = normalizeProps(newProps);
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
      return null;
    },
    getChildHostContext(parentContext) {
      return parentContext;
    },
    getPublicInstance(instance) {
      return instance;
    },
    preparePortalMount() {
      throw new Error("korvid/react: React portals are not supported");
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
  if (key.startsWith("on")) {
    throw new Error(
      "korvid/react: React event prop `" + key + "` is not supported yet at " + path,
    );
  }
  throw new Error("korvid/react: unsupported prop `" + key + "` on <" + type + "> at " + path);
}

function validateNodeProps(node, path) {
  const allowedLeaf = LEAF_PROPS[node.type];
  for (const key of Object.keys(node.props)) {
    if (COMMON_PROPS.has(key)) {
      continue;
    }
    if (allowedLeaf !== undefined && allowedLeaf.has(key)) {
      continue;
    }
    unsupportedProp(key, node.type, path);
  }
}

function resolveFocusable(props, path) {
  const tabIndex = props.tabIndex;
  const focusable = props.focusable;
  if (focusable === false && (tabIndex === undefined || tabIndex === null)) {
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

function descriptorPropsFor(node, path) {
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
    case "canvas":
    case "input":
    case "uniformList":
      throw new Error("korvid/react: host type <" + node.type + "> is not supported yet at " + path);
    case "div":
    case "text":
      return undefined;
    default:
      return undefined;
  }
}

function serializeNode(node, path, explicitIds) {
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

  let id;
  if (node.props.id !== undefined && node.props.id !== null) {
    id = String(node.props.id);
    const previous = explicitIds.get(id);
    if (previous !== undefined) {
      throw new Error(
        'korvid: duplicate element id "' + id + '" at ' + path + " (already used at " + previous + ")",
      );
    }
    explicitIds.set(id, path);
  } else {
    id = "r" + node.uid;
  }

  const style = {};
  if (node.props.style !== undefined && node.props.style !== null) {
    Object.assign(style, requireStyleObject(node.props.style, path, "style"));
  }
  if (node.hidden) {
    style.hidden = true;
  }

  const descriptor = {
    type: node.type,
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
  const focusable = resolveFocusable(node.props, path);
  if (focusable !== null) {
    descriptor.focusable = focusable;
  }
  const props = descriptorPropsFor(node, path);
  if (props !== undefined) {
    descriptor.props = props;
  }

  for (let index = 0; index < node.children.length; index++) {
    descriptor.children.push(serializeNode(node.children[index], path + "." + index, explicitIds));
  }
  return descriptor;
}

function renderTree(container, windowId) {
  const rootPath = "w" + windowId + ".0";
  const explicitIds = new Map();
  const children = [];
  for (let index = 0; index < container.children.length; index++) {
    children.push(serializeNode(container.children[index], rootPath + ".r." + index, explicitIds));
  }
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
 */
export function createReactRenderer(reconcilerFactory) {
  if (typeof reconcilerFactory !== "function") {
    throw new TypeError("korvid/react: createReactRenderer expects a reconciler factory function");
  }
  const reconciler = reconcilerFactory(createHostConfig());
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

  function reportError(label) {
    return (error) => {
      console.error("korvid: " + label + ": " + describeError(error));
    };
  }

  const onUncaughtError = reportError("uncaught React error");
  const onCaughtError = reportError("caught React error");
  const onRecoverableError = reportError("recoverable React error");

  function createWindowRenderer(element) {
    const roots = new Map();

    return {
      render(windowId) {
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
        return renderTree(entry.container, windowId);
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
  };
  return renderer;
}
