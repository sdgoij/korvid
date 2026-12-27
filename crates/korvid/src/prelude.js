// The built-in "korvid" ES module: element builders, component rendering,
// hooks and the JS side of the host bridge. The Rust host installs
// globalThis.__korvid before this module is evaluated and drives it through
// the globalThis.__korvid_* entry points defined at the bottom of this file.
//
// The exported names are the API contract in types/korvid.d.ts. Anything else
// in this file is internal and may change between releases.

const native = globalThis.__korvid;
if (!native) {
  throw new Error("korvid: the native host bridge is not installed");
}

// ---------------------------------------------------------------------------
// Units, geometry and colour
// ---------------------------------------------------------------------------

export function px(value) {
  return value;
}

export function rem(value) {
  return { unit: "rem", value: value };
}

export function relative(fraction) {
  return { unit: "relative", value: fraction };
}

export function percent(value) {
  return { unit: "relative", value: value / 100 };
}

export const auto = Object.freeze({ unit: "auto" });

export function point(x, y) {
  return { x: x, y: y };
}

export function size(width, height) {
  return { width: width, height: height };
}

export function bounds(x, y, width, height) {
  return { origin: point(x, y), size: size(width, height) };
}

class HslaValue {
  constructor(h, s, l, a) {
    this.h = h;
    this.s = s;
    this.l = l;
    this.a = a;
  }

  withAlpha(alpha) {
    return new HslaValue(this.h, this.s, this.l, alpha);
  }

  withOpacity(factor) {
    return new HslaValue(this.h, this.s, this.l, this.a * factor);
  }
}

export function hsla(h, s, l, a) {
  return new HslaValue(h, s, l, a);
}

export function rgb(hex) {
  return {
    r: ((hex >>> 16) & 0xff) / 255,
    g: ((hex >>> 8) & 0xff) / 255,
    b: (hex & 0xff) / 255,
    a: 1,
  };
}

export function rgba(hex) {
  return {
    r: ((hex >>> 24) & 0xff) / 255,
    g: ((hex >>> 16) & 0xff) / 255,
    b: ((hex >>> 8) & 0xff) / 255,
    a: (hex & 0xff) / 255,
  };
}

export function black() {
  return hsla(0, 0, 0, 1);
}

export function white() {
  return hsla(0, 0, 1, 1);
}

export function red() {
  return hsla(0, 1, 0.5, 1);
}

export function green() {
  return hsla(0.3333333333, 1, 0.25, 1);
}

export function blue() {
  return hsla(0.6666666667, 1, 0.5, 1);
}

export function yellow() {
  return hsla(0.1666666667, 1, 0.5, 1);
}

export function transparentBlack() {
  return hsla(0, 0, 0, 0);
}

export function transparentWhite() {
  return hsla(0, 0, 1, 0);
}

// ---------------------------------------------------------------------------
// Style recording
// ---------------------------------------------------------------------------

// Every style method records its GPUI-facing method name and arguments in the
// order it was called. The Rust converter walks the record in that order and
// calls the matching StyleRefinement method, so `.p(8).px(4)` means what the
// chain says it means. The keys are camelCase names from the d.ts Style
// interface; values are plain JSON data.
const styleMethods = {
  // display and flex layout
  flex(style) {
    style.flex = true;
  },
  block(style) {
    style.block = true;
  },
  hidden(style) {
    style.hidden = true;
  },
  flexRow(style) {
    style.flexRow = true;
  },
  flexCol(style) {
    style.flexCol = true;
  },
  flexRowReverse(style) {
    style.flexRowReverse = true;
  },
  flexColReverse(style) {
    style.flexColReverse = true;
  },
  flexWrap(style) {
    style.flexWrap = true;
  },
  flexWrapReverse(style) {
    style.flexWrapReverse = true;
  },
  flexNoWrap(style) {
    style.flexNoWrap = true;
  },
  justifyStart(style) {
    style.justifyStart = true;
  },
  justifyEnd(style) {
    style.justifyEnd = true;
  },
  justifyCenter(style) {
    style.justifyCenter = true;
  },
  justifyBetween(style) {
    style.justifyBetween = true;
  },
  justifyAround(style) {
    style.justifyAround = true;
  },
  justifyEvenly(style) {
    style.justifyEvenly = true;
  },
  itemsStart(style) {
    style.itemsStart = true;
  },
  itemsEnd(style) {
    style.itemsEnd = true;
  },
  itemsCenter(style) {
    style.itemsCenter = true;
  },
  itemsStretch(style) {
    style.itemsStretch = true;
  },
  itemsBaseline(style) {
    style.itemsBaseline = true;
  },
  selfStart(style) {
    style.selfStart = true;
  },
  selfEnd(style) {
    style.selfEnd = true;
  },
  selfCenter(style) {
    style.selfCenter = true;
  },
  selfStretch(style) {
    style.selfStretch = true;
  },
  selfBaseline(style) {
    style.selfBaseline = true;
  },
  contentStart(style) {
    style.contentStart = true;
  },
  contentCenter(style) {
    style.contentCenter = true;
  },
  contentEnd(style) {
    style.contentEnd = true;
  },
  contentBetween(style) {
    style.contentBetween = true;
  },
  contentAround(style) {
    style.contentAround = true;
  },
  contentEvenly(style) {
    style.contentEvenly = true;
  },
  contentStretch(style) {
    style.contentStretch = true;
  },
  contentNormal(style) {
    style.contentNormal = true;
  },
  flex1(style) {
    style.flex1 = true;
  },
  flexAuto(style) {
    style.flexAuto = true;
  },
  flexInitial(style) {
    style.flexInitial = true;
  },
  flexNone(style) {
    style.flexNone = true;
  },
  flexGrow(style, grow) {
    style.flexGrow = grow;
  },
  flexShrink(style, shrink) {
    style.flexShrink = shrink;
  },
  flexBasis(style, basis) {
    style.flexBasis = basis;
  },
  gap(style, gap) {
    style.gap = gap;
  },
  gapX(style, gap) {
    style.gapX = gap;
  },
  gapY(style, gap) {
    style.gapY = gap;
  },
  aspectRatio(style, ratio) {
    style.aspectRatio = ratio;
  },
  aspectSquare(style) {
    style.aspectSquare = true;
  },

  // dimensions
  w(style, width) {
    style.w = width;
  },
  h(style, height) {
    style.h = height;
  },
  size(style, width, height) {
    style.size = height === undefined ? [width, width] : [width, height];
  },
  minW(style, width) {
    style.minW = width;
  },
  maxW(style, width) {
    style.maxW = width;
  },
  minH(style, height) {
    style.minH = height;
  },
  maxH(style, height) {
    style.maxH = height;
  },
  minSize(style, width, height) {
    style.minSize = height === undefined ? [width, width] : [width, height];
  },
  maxSize(style, width, height) {
    style.maxSize = height === undefined ? [width, width] : [width, height];
  },

  // spacing
  p(style, padding) {
    style.p = padding;
  },
  px(style, x) {
    style.px = x;
  },
  py(style, y) {
    style.py = y;
  },
  pt(style, top) {
    style.pt = top;
  },
  pr(style, right) {
    style.pr = right;
  },
  pb(style, bottom) {
    style.pb = bottom;
  },
  pl(style, left) {
    style.pl = left;
  },
  m(style, margin) {
    style.m = margin;
  },
  mx(style, x) {
    style.mx = x;
  },
  my(style, y) {
    style.my = y;
  },
  mt(style, top) {
    style.mt = top;
  },
  mr(style, right) {
    style.mr = right;
  },
  mb(style, bottom) {
    style.mb = bottom;
  },
  ml(style, left) {
    style.ml = left;
  },

  // positioning
  relative(style) {
    style.relative = true;
  },
  absolute(style) {
    style.absolute = true;
  },
  inset(style, inset) {
    style.inset = inset;
  },
  top(style, top) {
    style.top = top;
  },
  right(style, right) {
    style.right = right;
  },
  bottom(style, bottom) {
    style.bottom = bottom;
  },
  left(style, left) {
    style.left = left;
  },

  // overflow, visibility and opacity
  overflowHidden(style) {
    style.overflowHidden = true;
  },
  overflowXHidden(style) {
    style.overflowXHidden = true;
  },
  overflowYHidden(style) {
    style.overflowYHidden = true;
  },
  overflowYScroll(style) {
    style.overflowYScroll = true;
  },
  overflowXScroll(style) {
    style.overflowXScroll = true;
  },
  visible(style) {
    style.visible = true;
  },
  invisible(style) {
    style.invisible = true;
  },
  opacity(style, opacity) {
    style.opacity = opacity;
  },

  // background, border and shadow
  bg(style, color) {
    style.bg = color;
  },
  border(style, width) {
    style.border = width;
  },
  borderT(style, width) {
    style.borderT = width;
  },
  borderR(style, width) {
    style.borderR = width;
  },
  borderB(style, width) {
    style.borderB = width;
  },
  borderL(style, width) {
    style.borderL = width;
  },
  borderColor(style, color) {
    style.borderColor = color;
  },
  borderDashed(style) {
    style.borderDashed = true;
  },
  rounded(style, radius) {
    style.rounded = radius;
  },
  roundedTop(style, radius) {
    style.roundedTop = radius;
  },
  roundedRight(style, radius) {
    style.roundedRight = radius;
  },
  roundedBottom(style, radius) {
    style.roundedBottom = radius;
  },
  roundedLeft(style, radius) {
    style.roundedLeft = radius;
  },
  roundedTopLeft(style, radius) {
    style.roundedTopLeft = radius;
  },
  roundedTopRight(style, radius) {
    style.roundedTopRight = radius;
  },
  roundedBottomLeft(style, radius) {
    style.roundedBottomLeft = radius;
  },
  roundedBottomRight(style, radius) {
    style.roundedBottomRight = radius;
  },
  roundedNone(style) {
    style.roundedNone = true;
  },
  roundedSm(style) {
    style.roundedSm = true;
  },
  roundedMd(style) {
    style.roundedMd = true;
  },
  roundedLg(style) {
    style.roundedLg = true;
  },
  roundedXl(style) {
    style.roundedXl = true;
  },
  roundedFull(style) {
    style.roundedFull = true;
  },
  shadow(style, shadow) {
    style.shadow = shadow;
  },
  shadowNone(style) {
    style.shadowNone = true;
  },
  shadowSm(style) {
    style.shadowSm = true;
  },
  shadowMd(style) {
    style.shadowMd = true;
  },
  shadowLg(style) {
    style.shadowLg = true;
  },
  shadowXl(style) {
    style.shadowXl = true;
  },

  // text
  textColor(style, color) {
    style.textColor = color;
  },
  textBg(style, color) {
    style.textBg = color;
  },
  textSize(style, value) {
    style.textSize = value;
  },
  textXs(style) {
    style.textXs = true;
  },
  textSm(style) {
    style.textSm = true;
  },
  textBase(style) {
    style.textBase = true;
  },
  textLg(style) {
    style.textLg = true;
  },
  textXl(style) {
    style.textXl = true;
  },
  text2xl(style) {
    style.text2xl = true;
  },
  text3xl(style) {
    style.text3xl = true;
  },
  fontWeight(style, weight) {
    style.fontWeight = weight;
  },
  bold(style) {
    style.bold = true;
  },
  semibold(style) {
    style.semibold = true;
  },
  medium(style) {
    style.medium = true;
  },
  normal(style) {
    style.normal = true;
  },
  italic(style) {
    style.italic = true;
  },
  notItalic(style) {
    style.notItalic = true;
  },
  fontFamily(style, family) {
    style.fontFamily = family;
  },
  lineHeight(style, height) {
    style.lineHeight = height;
  },
  textAlign(style, align) {
    style.textAlign = align;
  },
  textLeft(style) {
    style.textLeft = true;
  },
  textCenter(style) {
    style.textCenter = true;
  },
  textRight(style) {
    style.textRight = true;
  },
  truncate(style) {
    style.truncate = true;
  },
  truncateStart(style) {
    style.truncateStart = true;
  },
  truncateMiddle(style) {
    style.truncateMiddle = true;
  },
  lineClamp(style, lines) {
    style.lineClamp = lines;
  },
  whitespaceNormal(style) {
    style.whitespaceNormal = true;
  },
  whitespaceNowrap(style) {
    style.whitespaceNowrap = true;
  },
  underline(style) {
    style.underline = true;
  },
  lineThrough(style) {
    style.lineThrough = true;
  },
  textDecorationNone(style) {
    style.textDecorationNone = true;
  },

  // pointer and misc
  cursor(style, cursor) {
    style.cursor = cursor;
  },
  cursorDefault(style) {
    style.cursorDefault = true;
  },
  cursorPointer(style) {
    style.cursorPointer = true;
  },
  cursorText(style) {
    style.cursorText = true;
  },
  cursorMove(style) {
    style.cursorMove = true;
  },
  cursorGrab(style) {
    style.cursorGrab = true;
  },
  cursorGrabbing(style) {
    style.cursorGrabbing = true;
  },
  cursorNotAllowed(style) {
    style.cursorNotAllowed = true;
  },
  cursorCrosshair(style) {
    style.cursorCrosshair = true;
  },
  occlude(style) {
    style.occlude = true;
  },
  blockMouseExceptScroll(style) {
    style.blockMouseExceptScroll = true;
  },
};

class StyleRecorder {
  constructor() {
    this._style = {};
  }
}

for (const name of Object.keys(styleMethods)) {
  StyleRecorder.prototype[name] = function (...args) {
    styleMethods[name](this._style, ...args);
    return this;
  };
}

// ---------------------------------------------------------------------------
// Handlers and element builders
// ---------------------------------------------------------------------------

let nextHandlerId = 1;
const handlers = new Map();

function registerHandler(fn) {
  const id = nextHandlerId++;
  const windowId = renderState === null ? null : renderState.windowId;
  handlers.set(id, { fn: fn, windowId: windowId });
  if (renderState !== null) {
    renderState.usedHandlers.add(id);
  }
  return id;
}

class ElementBase extends StyleRecorder {
  constructor(type) {
    super();
    this._type = type;
    this._id = null;
    this._key = null;
    this._children = [];
    this._events = {};
    Object.defineProperty(this, "__korvidElement", { value: true });
  }

  id(id) {
    this._id = String(id);
    return this;
  }

  key(key) {
    this._key = key;
    return this;
  }

  onClick(handler) {
    if (typeof handler !== "function") {
      throw new TypeError("korvid: onClick expects a function");
    }
    this._events.click = registerHandler(handler);
    return this;
  }
}

class DivElement extends ElementBase {
  constructor() {
    super("div");
    // The d.ts contract makes div() a flex container by default; block() and
    // hidden() override it and later calls win.
    this._style.flex = true;
  }

  child(...children) {
    for (const child of children) {
      this._children.push(child);
    }
    return this;
  }

  children(children) {
    this._children.push(children);
    return this;
  }
}

class TextElement extends ElementBase {
  constructor(content) {
    super("text");
    this._children.push(String(content));
  }
}

export function div() {
  return new DivElement();
}

export function hFlex() {
  return div().flexRow();
}

export function vFlex() {
  return div().flexCol();
}

export function text(content) {
  return new TextElement(content);
}

export function h(component, props, ...children) {
  if (typeof component !== "function") {
    throw new TypeError("korvid: h expects a component function");
  }
  if (props !== undefined && props !== null && typeof props !== "object") {
    throw new TypeError("korvid: h expects props to be an object or null");
  }
  const node = {
    __korvidComponent: true,
    component: component,
    props: props === undefined || props === null ? {} : Object.assign({}, props),
    children: children,
    key: undefined,
  };
  if (node.props.key !== undefined) {
    node.key = node.props.key;
    delete node.props.key;
  }
  return node;
}

// ---------------------------------------------------------------------------
// Hooks and rendering
// ---------------------------------------------------------------------------

// Keys of the components rendered in the current window render. Frames that
// are not touched by a render belong to components that left the tree and are
// dropped afterwards.
const frames = new Map();
let renderState = null;

export function useState(initial) {
  if (renderState === null || renderState.frame === null) {
    throw new Error("korvid: useState can only be called while a component is rendering");
  }
  const frame = renderState.frame;
  const index = frame.index++;
  let slot = frame.hooks[index];
  if (slot === undefined) {
    const value = typeof initial === "function" ? initial() : initial;
    slot = { kind: "state", value: value, setter: null };
    frame.hooks[index] = slot;
  } else if (slot.kind !== "state") {
    throw new Error("korvid: hook order changed between renders (useState)");
  }
  if (slot.setter === null) {
    slot.setter = (next) => {
      const previous = slot.value;
      const value = typeof next === "function" ? next(previous) : next;
      if (Object.is(value, previous)) {
        return;
      }
      slot.value = value;
      native.notify(frame.windowId);
    };
  }
  return [slot.value, slot.setter];
}

function renderComponent(component, props, frameKey, windowId) {
  let frame = frames.get(frameKey);
  if (frame === undefined) {
    frame = { hooks: [], index: 0, windowId: windowId };
    frames.set(frameKey, frame);
  }
  frame.windowId = windowId;
  renderState.usedFrames.add(frameKey);
  const previousFrame = renderState.frame;
  renderState.frame = frame;
  frame.index = 0;
  try {
    return component(props);
  } finally {
    renderState.frame = previousFrame;
  }
}

function itemKey(item) {
  if (item === null || typeof item !== "object") {
    return undefined;
  }
  if (item.__korvidComponent) {
    return item.key;
  }
  if (item.__korvidElement) {
    return item._key;
  }
  return undefined;
}

function pathSegment(key, index) {
  if (key === null || key === undefined) {
    return String(index);
  }
  if (typeof key === "number") {
    return "kn" + encodeURIComponent(String(key));
  }
  return "ks" + encodeURIComponent(String(key));
}

function slotsOf(children) {
  const slots = [];
  const visit = (value) => {
    if (Array.isArray(value)) {
      for (const item of value) {
        visit(item);
      }
      return;
    }
    if (value === null || value === undefined || typeof value === "boolean") {
      return;
    }
    slots.push(value);
  };
  for (const child of children) {
    visit(child);
  }
  return slots;
}

function componentProps(node) {
  const props = node.props;
  if (node.children.length > 0) {
    props.children = node.children.length === 1 ? node.children[0] : node.children;
  }
  return props;
}

function renderElement(element, path) {
  const children = [];
  renderChildList(element._children, path, children);
  return {
    type: element._type,
    path: path,
    id: element._id === null ? path : element._id,
    style: element._style,
    events: element._events,
    children: children,
  };
}

function renderChildList(children, parentPath, out) {
  const slots = slotsOf(children);
  for (let index = 0; index < slots.length; index++) {
    const item = slots[index];
    if (typeof item === "string" || typeof item === "number") {
      out.push(String(item));
      continue;
    }
    const key = itemKey(item);
    const path = parentPath + "." + pathSegment(key, index);
    if (item !== null && typeof item === "object" && item.__korvidComponent) {
      const result = renderComponent(
        item.component,
        componentProps(item),
        path + "$",
        renderState.windowId,
      );
      renderChildList([result], path + ".r", out);
    } else if (item !== null && typeof item === "object" && item.__korvidElement) {
      out.push(renderElement(item, path));
    } else {
      throw new TypeError(
        "korvid: invalid child at " + path + ": expected an element, component, string, number or array",
      );
    }
  }
}

function renderWindow(windowId) {
  const record = windows.get(windowId);
  if (record === undefined) {
    throw new Error("korvid: render requested for unknown window " + windowId);
  }
  renderState = {
    windowId: windowId,
    usedFrames: new Set(),
    usedHandlers: new Set(),
    frame: null,
  };
  try {
    const rootPath = "w" + windowId + ".0";
    const result = renderComponent(
      record.component,
      { children: undefined },
      rootPath + "$",
      windowId,
    );
    const output = [];
    renderChildList([result], rootPath + ".r", output);
    let root;
    if (output.length === 1 && typeof output[0] === "object") {
      root = output[0];
    } else {
      root = {
        type: "div",
        path: rootPath + ".root",
        id: rootPath + ".root",
        style: { flex: true, flexCol: true },
        events: {},
        children: output,
      };
    }
    for (const [frameKey, frame] of Array.from(frames)) {
      if (frame.windowId === windowId && !renderState.usedFrames.has(frameKey)) {
        frames.delete(frameKey);
      }
    }
    for (const [handlerId, entry] of Array.from(handlers)) {
      if (entry.windowId === windowId && !renderState.usedHandlers.has(handlerId)) {
        handlers.delete(handlerId);
      }
    }
    return JSON.stringify(root);
  } finally {
    renderState = null;
  }
}

// ---------------------------------------------------------------------------
// The application and window handles
// ---------------------------------------------------------------------------

const windows = new Map();
let nextWindowId = 1;

function forgetWindow(windowId) {
  windows.delete(windowId);
  for (const [frameKey, frame] of Array.from(frames)) {
    if (frame.windowId === windowId) {
      frames.delete(frameKey);
    }
  }
  for (const [handlerId, entry] of Array.from(handlers)) {
    if (entry.windowId === windowId) {
      handlers.delete(handlerId);
    }
  }
}

function createWindowHandle(windowId) {
  return {
    get id() {
      return windowId;
    },
    setTitle(title) {
      native.windowAction(windowId, "setTitle", String(title));
    },
    close() {
      native.windowAction(windowId, "close", "");
      forgetWindow(windowId);
    },
    refresh() {
      native.windowAction(windowId, "refresh", "");
    },
  };
}

const app = {
  openWindow(options, component) {
    return new Promise((resolve, reject) => {
      if (typeof component !== "function") {
        reject(new TypeError("korvid: openWindow expects a component function"));
        return;
      }
      if (
        options !== undefined &&
        options !== null &&
        (typeof options !== "object" || Array.isArray(options))
      ) {
        reject(new TypeError("korvid: openWindow expects an options object"));
        return;
      }
      let optionsJson;
      try {
        optionsJson = JSON.stringify(options === undefined || options === null ? {} : options);
      } catch (error) {
        reject(error);
        return;
      }
      const windowId = nextWindowId++;
      const window = createWindowHandle(windowId);
      windows.set(windowId, {
        component: component,
        window: window,
        pending: { resolve: resolve, reject: reject },
      });
      try {
        native.openWindow(windowId, optionsJson);
      } catch (error) {
        forgetWindow(windowId);
        reject(error);
      }
    });
  },

  quit() {
    native.appAction("quit", false);
  },

  activate(ignoringOtherApps) {
    native.appAction("activate", Boolean(ignoringOtherApps));
  },
};

// ---------------------------------------------------------------------------
// Host entry points (not part of the public module exports)
// ---------------------------------------------------------------------------

function errorText(error) {
  if (error !== null && typeof error === "object" && typeof error.stack === "string") {
    return error.stack;
  }
  return String(error);
}

globalThis.__korvid_run_main = function (mainFn) {
  if (typeof mainFn !== "function") {
    throw new TypeError("korvid: main must be a function");
  }
  const result = mainFn(app);
  if (result !== null && typeof result === "object" && typeof result.then === "function") {
    result.then(undefined, (error) => {
      console.error("korvid: unhandled error from main(): " + errorText(error));
    });
  }
  return result;
};

globalThis.__korvid_render = function (windowId) {
  return renderWindow(windowId);
};

globalThis.__korvid_dispatch = function (windowId, handlerId, eventJson) {
  const entry = handlers.get(handlerId);
  if (entry === undefined) {
    return;
  }
  const record = windows.get(windowId);
  if (record === undefined) {
    return;
  }
  const event = JSON.parse(eventJson);
  entry.fn(event, { app: app, window: record.window });
};

globalThis.__korvid_resolve_open = function (windowId) {
  const record = windows.get(windowId);
  if (record === undefined || record.pending === null) {
    return;
  }
  const pending = record.pending;
  record.pending = null;
  pending.resolve(record.window);
};

globalThis.__korvid_reject_open = function (windowId, message) {
  const record = windows.get(windowId);
  if (record === undefined || record.pending === null) {
    return;
  }
  const pending = record.pending;
  record.pending = null;
  forgetWindow(windowId);
  pending.reject(new Error(message));
};
