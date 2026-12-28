// The built-in "korvid" ES module: element builders, component rendering,
// hooks and the JS side of the host bridge. The Rust host installs
// globalThis.__korvid before this module is evaluated and drives it through
// the globalThis.__korvid_* entry points defined at the bottom of this file.
//
// The exported names are the API contract in types/korvid.d.ts. Anything else
// in this file is internal and may change between releases.

// The bridge is looked up at call time rather than captured here: a compiled
// build evaluates this module once at build time, snapshots its environment and
// restores it beside a fresh bridge in the running realm.
function bridge() {
  const native = globalThis.__korvid;
  if (!native) {
    throw new Error("korvid: the native host bridge is not installed");
  }
  return native;
}

function requireString(value, label) {
  if (typeof value !== "string") {
    throw new TypeError("korvid: " + label + " expects a string");
  }
  return value;
}

function requireBoolean(value, label) {
  if (typeof value !== "boolean") {
    throw new TypeError("korvid: " + label + " expects a boolean");
  }
  return value;
}

function requireFiniteNumber(value, label) {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new TypeError("korvid: " + label + " expects a finite number");
  }
  return value;
}

function requireNonNegativeInteger(value, label) {
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw new TypeError("korvid: " + label + " expects a non-negative integer");
  }
  return value;
}

// ---------------------------------------------------------------------------
// Base64 (binary assets cross the JSON descriptor boundary as base64 text)
// ---------------------------------------------------------------------------

const BASE64_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

function encodeBase64(bytes) {
  let out = "";
  for (let index = 0; index < bytes.length; index += 3) {
    const b0 = bytes[index];
    const has1 = index + 1 < bytes.length;
    const has2 = index + 2 < bytes.length;
    const b1 = has1 ? bytes[index + 1] : 0;
    const b2 = has2 ? bytes[index + 2] : 0;
    const n = (b0 << 16) | (b1 << 8) | b2;
    out += BASE64_ALPHABET[(n >> 18) & 63];
    out += BASE64_ALPHABET[(n >> 12) & 63];
    out += has1 ? BASE64_ALPHABET[(n >> 6) & 63] : "=";
    out += has2 ? BASE64_ALPHABET[n & 63] : "=";
  }
  return out;
}

function base64Value(character) {
  const value = BASE64_ALPHABET.indexOf(character);
  if (value < 0) {
    throw new Error("korvid: invalid base64 data");
  }
  return value;
}

function decodeBase64(text) {
  if (typeof text !== "string" || text.length % 4 !== 0) {
    throw new Error("korvid: invalid base64 data");
  }
  const padding = text.endsWith("==") ? 2 : text.endsWith("=") ? 1 : 0;
  const length = (text.length / 4) * 3 - padding;
  const bytes = new Uint8Array(length);
  let offset = 0;
  for (let index = 0; index < text.length; index += 4) {
    const last = index + 4 === text.length;
    const a = base64Value(text[index]);
    const b = base64Value(text[index + 1]);
    const cChar = text[index + 2];
    const dChar = text[index + 3];
    const padC = cChar === "=";
    const padD = dChar === "=";
    if (padC && !padD) {
      throw new Error("korvid: invalid base64 data");
    }
    if ((padC || padD) && !last) {
      throw new Error("korvid: invalid base64 data");
    }
    const c = padC ? 0 : base64Value(cChar);
    const d = padD ? 0 : base64Value(dChar);
    const n = (a << 18) | (b << 12) | (c << 6) | d;
    if (offset < length) {
      bytes[offset++] = (n >> 16) & 255;
    }
    if (!padC && offset < length) {
      bytes[offset++] = (n >> 8) & 255;
    }
    if (!padD && offset < length) {
      bytes[offset++] = n & 255;
    }
  }
  return bytes;
}

function missingAsset(path) {
  return new Error('korvid: asset "' + path + '" is not in the snapshot');
}

// ---------------------------------------------------------------------------
// Web-standard basics (browser-neutral)
// ---------------------------------------------------------------------------

// These globals are installed only when absent, so a future Slag or host
// built-in wins. They are pure JS: installing them during module evaluation
// must stay safe for compiled snapshots (ADR 017).

const ASCII_WHITESPACE_TRIM = /^[\t\n\f\r ]+|[\t\n\f\r ]+$/g;
const ASCII_WHITESPACE_ALL = /[\t\n\f\r ]/g;

function webApiError(name, message) {
  const error = new Error(message);
  error.name = name;
  return error;
}

function codeUnitsToString(units) {
  let out = "";
  for (let index = 0; index < units.length; index += 0x8000) {
    out += String.fromCharCode.apply(null, units.slice(index, index + 0x8000));
  }
  return out;
}

// HTML forgiving-base64 (atob/btoa).
function base64Index(character) {
  const value = BASE64_ALPHABET.indexOf(character);
  if (value < 0) {
    throw webApiError("InvalidCharacterError", "atob: the string to be decoded is not correctly encoded");
  }
  return value;
}

function atob(data) {
  if (arguments.length === 0) {
    throw new TypeError("atob: 1 argument required, but only 0 present");
  }
  let text = String(data).replace(ASCII_WHITESPACE_ALL, "");
  if (text.length === 0) {
    return "";
  }
  if (text.length % 4 === 0) {
    if (text.endsWith("==")) {
      text = text.slice(0, -2);
    } else if (text.endsWith("=")) {
      text = text.slice(0, -1);
    }
  }
  if (text.length % 4 === 1) {
    throw webApiError("InvalidCharacterError", "atob: the string to be decoded is not correctly encoded");
  }
  if (text.indexOf("=") !== -1) {
    throw webApiError("InvalidCharacterError", "atob: the string to be decoded is not correctly encoded");
  }
  const units = [];
  for (let index = 0; index < text.length; index += 4) {
    const remaining = text.length - index;
    const c0 = base64Index(text[index]);
    const c1 = base64Index(text[index + 1]);
    const c2 = remaining > 2 ? base64Index(text[index + 2]) : 0;
    const c3 = remaining > 3 ? base64Index(text[index + 3]) : 0;
    const n = (c0 << 18) | (c1 << 12) | (c2 << 6) | c3;
    units.push((n >> 16) & 255);
    if (remaining > 2) {
      units.push((n >> 8) & 255);
    }
    if (remaining > 3) {
      units.push(n & 255);
    }
  }
  return codeUnitsToString(units);
}

function btoa(data) {
  if (arguments.length === 0) {
    throw new TypeError("btoa: 1 argument required, but only 0 present");
  }
  const text = String(data);
  const bytes = new Uint8Array(text.length);
  for (let index = 0; index < text.length; index++) {
    const code = text.charCodeAt(index);
    if (code > 0xff) {
      throw webApiError(
        "InvalidCharacterError",
        "btoa: the string to be encoded contains characters outside of the Latin1 range",
      );
    }
    bytes[index] = code;
  }
  return encodeBase64(bytes);
}

// WHATWG UTF-8 encoding: lone surrogates become U+FFFD.
function utf8CodePoint(text, index) {
  let code = text.charCodeAt(index);
  let units = 1;
  if (code >= 0xd800 && code <= 0xdbff) {
    if (index + 1 < text.length) {
      const next = text.charCodeAt(index + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        units = 2;
      } else {
        code = 0xfffd;
      }
    } else {
      code = 0xfffd;
    }
  } else if (code >= 0xdc00 && code <= 0xdfff) {
    code = 0xfffd;
  }
  return [code, units];
}

function utf8Width(code) {
  if (code < 0x80) {
    return 1;
  }
  if (code < 0x800) {
    return 2;
  }
  if (code < 0x10000) {
    return 3;
  }
  return 4;
}

function utf8Write(destination, offset, code) {
  if (code < 0x80) {
    destination[offset] = code;
    return 1;
  }
  if (code < 0x800) {
    destination[offset] = 0xc0 | (code >> 6);
    destination[offset + 1] = 0x80 | (code & 0x3f);
    return 2;
  }
  if (code < 0x10000) {
    destination[offset] = 0xe0 | (code >> 12);
    destination[offset + 1] = 0x80 | ((code >> 6) & 0x3f);
    destination[offset + 2] = 0x80 | (code & 0x3f);
    return 3;
  }
  destination[offset] = 0xf0 | (code >> 18);
  destination[offset + 1] = 0x80 | ((code >> 12) & 0x3f);
  destination[offset + 2] = 0x80 | ((code >> 6) & 0x3f);
  destination[offset + 3] = 0x80 | (code & 0x3f);
  return 4;
}

class TextEncoder {
  get encoding() {
    return "utf-8";
  }

  encode(input = "") {
    const text = input === undefined ? "" : String(input);
    const buffer = new Uint8Array(text.length * 3);
    let written = 0;
    for (let index = 0; index < text.length; ) {
      const decoded = utf8CodePoint(text, index);
      written += utf8Write(buffer, written, decoded[0]);
      index += decoded[1];
    }
    const out = new Uint8Array(written);
    for (let index = 0; index < written; index++) {
      out[index] = buffer[index];
    }
    return out;
  }

  encodeInto(input = "", destination) {
    if (arguments.length < 2) {
      throw new TypeError("TextEncoder.encodeInto: 2 arguments required");
    }
    if (!(destination instanceof Uint8Array)) {
      throw new TypeError("TextEncoder.encodeInto: destination must be a Uint8Array");
    }
    const text = input === undefined ? "" : String(input);
    const length = destination.length;
    let read = 0;
    let written = 0;
    while (read < text.length) {
      const decoded = utf8CodePoint(text, read);
      const width = utf8Width(decoded[0]);
      if (written + width > length) {
        break;
      }
      written += utf8Write(destination, written, decoded[0]);
      read += decoded[1];
    }
    return { read: read, written: written };
  }
}

function utf8EncodingLabel(label) {
  const normalized = String(label).replace(ASCII_WHITESPACE_TRIM, "").toLowerCase();
  switch (normalized) {
    case "unicode-1-1-utf-8":
    case "unicode11utf8":
    case "unicode20utf8":
    case "utf-8":
    case "utf8":
    case "x-unicode20utf8":
      return "utf-8";
    default:
      return null;
  }
}

function newTextDecoderState() {
  return {
    needed: 0,
    codePoint: 0,
    lower: 0x80,
    upper: 0xbf,
    bomChecked: false,
    bomPending: [],
  };
}

function decodeUtf8(bytes, state, fatal, ignoreBOM, stream) {
  const units = [];
  function replacement() {
    if (fatal) {
      throw new TypeError("TextDecoder: invalid UTF-8 sequence");
    }
    units.push(0xfffd);
  }
  function emitCodePoint(code) {
    if (code <= 0xffff) {
      units.push(code);
    } else {
      const offset = code - 0x10000;
      units.push(0xd800 + (offset >> 10));
      units.push(0xdc00 + (offset & 0x3ff));
    }
  }
  function processByte(byte) {
    for (;;) {
      if (state.needed === 0) {
        if (byte <= 0x7f) {
          units.push(byte);
        } else if (byte >= 0xc2 && byte <= 0xdf) {
          state.needed = 1;
          state.codePoint = byte & 0x1f;
          state.lower = 0x80;
          state.upper = 0xbf;
        } else if (byte === 0xe0) {
          state.needed = 2;
          state.codePoint = byte & 0x0f;
          state.lower = 0xa0;
          state.upper = 0xbf;
        } else if (byte >= 0xe1 && byte <= 0xec) {
          state.needed = 2;
          state.codePoint = byte & 0x0f;
          state.lower = 0x80;
          state.upper = 0xbf;
        } else if (byte === 0xed) {
          state.needed = 2;
          state.codePoint = byte & 0x0f;
          state.lower = 0x80;
          state.upper = 0x9f;
        } else if (byte >= 0xee && byte <= 0xef) {
          state.needed = 2;
          state.codePoint = byte & 0x0f;
          state.lower = 0x80;
          state.upper = 0xbf;
        } else if (byte === 0xf0) {
          state.needed = 3;
          state.codePoint = byte & 0x07;
          state.lower = 0x90;
          state.upper = 0xbf;
        } else if (byte >= 0xf1 && byte <= 0xf3) {
          state.needed = 3;
          state.codePoint = byte & 0x07;
          state.lower = 0x80;
          state.upper = 0xbf;
        } else if (byte === 0xf4) {
          state.needed = 3;
          state.codePoint = byte & 0x07;
          state.lower = 0x80;
          state.upper = 0x8f;
        } else {
          replacement();
        }
        return;
      }
      if (byte < state.lower || byte > state.upper) {
        state.needed = 0;
        state.codePoint = 0;
        state.lower = 0x80;
        state.upper = 0xbf;
        replacement();
        continue;
      }
      state.codePoint = (state.codePoint << 6) | (byte & 0x3f);
      state.needed -= 1;
      state.lower = 0x80;
      state.upper = 0xbf;
      if (state.needed === 0) {
        emitCodePoint(state.codePoint);
        state.codePoint = 0;
      }
      return;
    }
  }

  let index = 0;
  let pending = state.bomPending;
  if (!state.bomChecked) {
    while (pending.length < 3 && index < bytes.length) {
      pending.push(bytes[index++]);
    }
    let decided = false;
    if (pending.length >= 3) {
      decided = true;
    } else if (pending.length > 0 && pending[0] !== 0xef) {
      decided = true;
    } else if (pending.length >= 2 && pending[1] !== 0xbb) {
      decided = true;
    } else if (!stream) {
      decided = true;
    }
    if (!decided) {
      state.bomPending = pending;
      return "";
    }
    state.bomChecked = true;
    state.bomPending = [];
    if (!ignoreBOM && pending.length >= 3 && pending[0] === 0xef && pending[1] === 0xbb && pending[2] === 0xbf) {
      pending = [];
    }
    for (let position = 0; position < pending.length; position++) {
      processByte(pending[position]);
    }
  }
  for (; index < bytes.length; index++) {
    processByte(bytes[index]);
  }
  if (!stream && state.needed > 0) {
    state.needed = 0;
    state.codePoint = 0;
    state.lower = 0x80;
    state.upper = 0xbf;
    replacement();
  }
  return codeUnitsToString(units);
}

class TextDecoder {
  constructor(label = "utf-8", options = undefined) {
    const encoding = utf8EncodingLabel(label);
    if (encoding === null) {
      throw new RangeError("TextDecoder: unsupported encoding label `" + String(label) + "`");
    }
    let fatal = false;
    let ignoreBOM = false;
    if (options !== undefined && options !== null) {
      if (typeof options !== "object" && typeof options !== "function") {
        throw new TypeError("TextDecoder: options must be an object");
      }
      fatal = Boolean(options.fatal);
      ignoreBOM = Boolean(options.ignoreBOM);
    }
    this._encoding = encoding;
    this._fatal = fatal;
    this._ignoreBOM = ignoreBOM;
    this._state = newTextDecoderState();
  }

  get encoding() {
    return this._encoding;
  }

  get fatal() {
    return this._fatal;
  }

  get ignoreBOM() {
    return this._ignoreBOM;
  }

  decode(input = undefined, options = undefined) {
    let bytes;
    if (input === undefined) {
      bytes = new Uint8Array(0);
    } else if (input instanceof ArrayBuffer) {
      bytes = new Uint8Array(input);
    } else if (ArrayBuffer.isView(input)) {
      bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
    } else {
      throw new TypeError("TextDecoder.decode: input must be an ArrayBuffer or ArrayBufferView");
    }
    let stream = false;
    if (options !== undefined && options !== null) {
      if (typeof options !== "object" && typeof options !== "function") {
        throw new TypeError("TextDecoder.decode: options must be an object");
      }
      stream = Boolean(options.stream);
    }
    const result = decodeUtf8(bytes, this._state, this._fatal, this._ignoreBOM, stream);
    if (!stream) {
      this._state = newTextDecoderState();
    }
    return result;
  }
}

function defineGlobal(name, value) {
  Object.defineProperty(globalThis, name, {
    value: value,
    writable: true,
    enumerable: false,
    configurable: true,
  });
}

function installWebBasics() {
  if (typeof globalThis.TextEncoder === "undefined") {
    defineGlobal("TextEncoder", TextEncoder);
  }
  if (typeof globalThis.TextDecoder === "undefined") {
    defineGlobal("TextDecoder", TextDecoder);
  }
  if (typeof globalThis.atob === "undefined") {
    defineGlobal("atob", atob);
  }
  if (typeof globalThis.btoa === "undefined") {
    defineGlobal("btoa", btoa);
  }
  if (typeof globalThis.performance === "undefined") {
    const performanceObject = {
      now() {
        return bridge().monotonicNow();
      },
    };
    Object.defineProperty(performanceObject, "timeOrigin", {
      get() {
        return Date.now() - bridge().monotonicNow();
      },
      enumerable: true,
      configurable: true,
    });
    defineGlobal("performance", performanceObject);
  }
}

// ---------------------------------------------------------------------------
// Snapshot assets
// ---------------------------------------------------------------------------

export const assets = {
  read(path) {
    requireString(path, "assets.read");
    const encoded = bridge().assetReadBase64(path);
    if (typeof encoded !== "string") {
      throw missingAsset(path);
    }
    return decodeBase64(encoded);
  },

  readText(path) {
    requireString(path, "assets.readText");
    const text = bridge().assetReadText(path);
    if (typeof text !== "string") {
      throw missingAsset(path);
    }
    return text;
  },

  has(path) {
    requireString(path, "assets.has");
    return bridge().assetHas(path) === true;
  },

  list() {
    return JSON.parse(bridge().assetList());
  },
};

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

function registerHandler(fn, itemPath) {
  const id = nextHandlerId++;
  const windowId = renderState === null ? null : renderState.windowId;
  handlers.set(id, {
    fn: fn,
    windowId: windowId,
    itemPath: itemPath === undefined ? null : itemPath,
  });
  if (renderState !== null) {
    renderState.usedHandlers.add(id);
  }
  return id;
}

function captureRefinement(refinement) {
  if (typeof refinement !== "function") {
    throw new TypeError("korvid: a style refinement must be a function");
  }
  const recorder = new StyleRecorder();
  const returned = refinement(recorder);
  if (
    returned !== undefined &&
    returned !== null &&
    typeof returned === "object" &&
    returned._style !== undefined
  ) {
    return returned._style;
  }
  return recorder._style;
}

class ElementBase extends StyleRecorder {
  constructor(type) {
    super();
    this._type = type;
    this._id = null;
    this._key = null;
    this._children = [];
    this._events = {};
    this._states = {};
    this._group = null;
    this._focusable = null;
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
}

class InteractiveBase extends ElementBase {
  constructor(type) {
    super(type);
    this._accessibility = {};
  }

  _accessible(key, value) {
    this._accessibility[key] = value;
    return this;
  }

  role(role) {
    requireString(role, "role");
    return this._accessible("role", role);
  }

  accessibilityId(id) {
    requireString(id, "accessibilityId");
    return this._accessible("accessibilityId", id);
  }

  ariaLabel(label) {
    requireString(label, "ariaLabel");
    return this._accessible("label", label);
  }

  ariaDescription(description) {
    requireString(description, "ariaDescription");
    return this._accessible("description", description);
  }

  ariaKeyshortcuts(keyshortcuts) {
    requireString(keyshortcuts, "ariaKeyshortcuts");
    return this._accessible("keyshortcuts", keyshortcuts);
  }

  ariaActiveDescendant() {
    return this._accessible("activeDescendant", true);
  }

  ariaSelected(selected) {
    requireBoolean(selected, "ariaSelected");
    return this._accessible("selected", selected);
  }

  ariaExpanded(expanded) {
    requireBoolean(expanded, "ariaExpanded");
    return this._accessible("expanded", expanded);
  }

  ariaToggled(toggled) {
    if (toggled !== "mixed" && typeof toggled !== "boolean") {
      throw new TypeError('korvid: ariaToggled expects a boolean or "mixed"');
    }
    return this._accessible("toggled", toggled);
  }

  ariaValue(value) {
    requireString(value, "ariaValue");
    return this._accessible("value", value);
  }

  ariaPlaceholder(placeholder) {
    requireString(placeholder, "ariaPlaceholder");
    return this._accessible("placeholder", placeholder);
  }

  ariaNumericValue(value) {
    requireFiniteNumber(value, "ariaNumericValue");
    return this._accessible("numericValue", value);
  }

  ariaNumericValueStep(step) {
    requireFiniteNumber(step, "ariaNumericValueStep");
    return this._accessible("numericValueStep", step);
  }

  ariaMinNumericValue(value) {
    requireFiniteNumber(value, "ariaMinNumericValue");
    return this._accessible("minNumericValue", value);
  }

  ariaMaxNumericValue(value) {
    requireFiniteNumber(value, "ariaMaxNumericValue");
    return this._accessible("maxNumericValue", value);
  }

  ariaOrientation(orientation) {
    if (orientation !== "horizontal" && orientation !== "vertical") {
      throw new TypeError('korvid: ariaOrientation expects "horizontal" or "vertical"');
    }
    return this._accessible("orientation", orientation);
  }

  ariaLevel(level) {
    requireNonNegativeInteger(level, "ariaLevel");
    return this._accessible("level", level);
  }

  ariaPositionInSet(position) {
    requireNonNegativeInteger(position, "ariaPositionInSet");
    return this._accessible("positionInSet", position);
  }

  ariaSizeOfSet(size) {
    requireNonNegativeInteger(size, "ariaSizeOfSet");
    return this._accessible("sizeOfSet", size);
  }

  ariaRowIndex(index) {
    requireNonNegativeInteger(index, "ariaRowIndex");
    return this._accessible("rowIndex", index);
  }

  ariaColumnIndex(index) {
    requireNonNegativeInteger(index, "ariaColumnIndex");
    return this._accessible("columnIndex", index);
  }

  ariaRowCount(count) {
    requireNonNegativeInteger(count, "ariaRowCount");
    return this._accessible("rowCount", count);
  }

  ariaColumnCount(count) {
    requireNonNegativeInteger(count, "ariaColumnCount");
    return this._accessible("columnCount", count);
  }

  _onEvent(name, handler, label) {
    if (typeof handler !== "function") {
      throw new TypeError("korvid: " + label + " expects a function");
    }
    this._events[name] = registerHandler(handler);
    return this;
  }

  _onContextEvent(name, handler, label) {
    if (typeof handler !== "function") {
      throw new TypeError("korvid: " + label + " expects a function");
    }
    this._events[name] = registerHandler((_event, ctx) => handler(ctx));
    return this;
  }

  focusable(tabIndex) {
    if (tabIndex !== undefined) {
      if (
        typeof tabIndex !== "number" ||
        !Number.isFinite(tabIndex) ||
        Math.floor(tabIndex) !== tabIndex
      ) {
        throw new TypeError("korvid: focusable tabIndex must be an integer");
      }
    }
    this._focusable = { tabIndex: tabIndex === undefined ? null : tabIndex };
    return this;
  }

  hover(refinement) {
    this._states.hover = captureRefinement(refinement);
    return this;
  }

  active(refinement) {
    this._states.active = captureRefinement(refinement);
    return this;
  }

  focus(refinement) {
    this._states.focus = captureRefinement(refinement);
    return this;
  }

  focusVisible(refinement) {
    this._states.focusVisible = captureRefinement(refinement);
    return this;
  }

  group(name) {
    this._group = String(name);
    return this;
  }

  groupHover(name, refinement) {
    if (this._states.groupHover === undefined) {
      this._states.groupHover = {};
    }
    this._states.groupHover[String(name)] = captureRefinement(refinement);
    return this;
  }

  onClick(handler) {
    return this._onEvent("click", handler, "onClick");
  }

  onAuxClick(handler) {
    return this._onEvent("auxClick", handler, "onAuxClick");
  }

  onMouseDown(handler) {
    return this._onEvent("mouseDown", handler, "onMouseDown");
  }

  onMouseUp(handler) {
    return this._onEvent("mouseUp", handler, "onMouseUp");
  }

  onMouseMove(handler) {
    return this._onEvent("mouseMove", handler, "onMouseMove");
  }

  onMouseExit(handler) {
    return this._onContextEvent("mouseExit", handler, "onMouseExit");
  }

  onHover(handler) {
    return this._onEvent("hover", handler, "onHover");
  }

  onScroll(handler) {
    return this._onEvent("scroll", handler, "onScroll");
  }

  onKeyDown(handler) {
    return this._onEvent("keyDown", handler, "onKeyDown");
  }

  onKeyUp(handler) {
    return this._onEvent("keyUp", handler, "onKeyUp");
  }

  onFocus(handler) {
    return this._onContextEvent("focus", handler, "onFocus");
  }

  onBlur(handler) {
    return this._onContextEvent("blur", handler, "onBlur");
  }
}

class DivElement extends InteractiveBase {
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

const OBJECT_FITS = ["cover", "contain", "fill", "none", "scale-down"];

class ImgElement extends InteractiveBase {
  constructor(src) {
    super("img");
    requireString(src, "img");
    this._props = { src: src };
  }

  objectFit(fit) {
    if (!OBJECT_FITS.includes(fit)) {
      throw new TypeError("korvid: objectFit expects cover, contain, fill, none or scale-down");
    }
    this._props.objectFit = fit;
    return this;
  }
}

class SvgElement extends ElementBase {
  constructor() {
    super("svg");
    this._props = {};
  }

  path(path) {
    requireString(path, "svg.path");
    this._props = { path: path };
    return this;
  }

  externalPath(path) {
    requireString(path, "svg.externalPath");
    this._props = { externalPath: path };
    return this;
  }

  data(data) {
    if (!(data instanceof Uint8Array)) {
      throw new TypeError("korvid: svg.data expects a Uint8Array");
    }
    this._props = { data: encodeBase64(data) };
    return this;
  }
}

class CanvasElement extends ElementBase {
  constructor(options) {
    super("canvas");
    if (options === null || typeof options !== "object" || typeof options.paint !== "function") {
      throw new TypeError("korvid: canvas expects an options object with a paint function");
    }
    this._paint = options.paint;
  }
}

export function img(path) {
  return new ImgElement(path);
}

export function svg(path) {
  if (path === undefined) {
    return new SvgElement();
  }
  requireString(path, "svg");
  return new SvgElement().path(path);
}

export function canvas(options) {
  return new CanvasElement(options);
}

class InputElement extends InteractiveBase {
  constructor() {
    super("input");
    this._props = {};
    // Inputs are focusable by default; focus/blur and tab order use the same
    // focus handle as other focusable elements.
    this._focusable = { tabIndex: null };
    this._style.flex = true;
    this._style.flexRow = true;
    this._style.itemsCenter = true;
    this._style.w = 200;
  }

  value(value) {
    requireString(value, "input.value");
    if (this._props.defaultValue !== undefined) {
      throw new Error("korvid: input cannot set both value and defaultValue");
    }
    this._props.value = value;
    return this;
  }

  defaultValue(value) {
    requireString(value, "input.defaultValue");
    if (this._props.value !== undefined) {
      throw new Error("korvid: input cannot set both value and defaultValue");
    }
    this._props.defaultValue = value;
    return this;
  }

  placeholder(text) {
    requireString(text, "input.placeholder");
    this._props.placeholder = text;
    return this;
  }

  disabled(flag) {
    if (flag !== undefined && typeof flag !== "boolean") {
      throw new TypeError("korvid: input.disabled expects a boolean");
    }
    this._props.disabled = flag === undefined ? true : flag;
    return this;
  }

  onInput(handler) {
    return this._onEvent("input", handler, "onInput");
  }

  onSubmit(handler) {
    return this._onEvent("submit", handler, "onSubmit");
  }
}

export function input() {
  return new InputElement();
}

class UniformListElement extends InteractiveBase {
  constructor() {
    super("uniformList");
    this._count = null;
    this._renderItem = null;
  }

  count(count) {
    requireNonNegativeInteger(count, "uniformList.count");
    this._count = count;
    return this;
  }

  renderItem(render) {
    if (typeof render !== "function") {
      throw new TypeError("korvid: uniformList.renderItem expects a function");
    }
    this._renderItem = render;
    return this;
  }
}

export function uniformList() {
  return new UniformListElement();
}

// ---------------------------------------------------------------------------
// Paths (for canvas painting)
// ---------------------------------------------------------------------------

function requireCoordinate(value, label) {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new TypeError("korvid: " + label + " expects a finite number");
  }
  return value;
}

class PathRecorder {
  constructor() {
    this._ops = [];
  }

  moveTo(x, y) {
    this._ops.push(["M", requireCoordinate(x, "moveTo x"), requireCoordinate(y, "moveTo y")]);
    return this;
  }

  lineTo(x, y) {
    this._ops.push(["L", requireCoordinate(x, "lineTo x"), requireCoordinate(y, "lineTo y")]);
    return this;
  }

  curveTo(toX, toY, ctrlX, ctrlY) {
    this._ops.push([
      "Q",
      requireCoordinate(toX, "curveTo toX"),
      requireCoordinate(toY, "curveTo toY"),
      requireCoordinate(ctrlX, "curveTo ctrlX"),
      requireCoordinate(ctrlY, "curveTo ctrlY"),
    ]);
    return this;
  }

  cubicBezierTo(toX, toY, ctrl1X, ctrl1Y, ctrl2X, ctrl2Y) {
    this._ops.push([
      "C",
      requireCoordinate(toX, "cubicBezierTo toX"),
      requireCoordinate(toY, "cubicBezierTo toY"),
      requireCoordinate(ctrl1X, "cubicBezierTo ctrl1X"),
      requireCoordinate(ctrl1Y, "cubicBezierTo ctrl1Y"),
      requireCoordinate(ctrl2X, "cubicBezierTo ctrl2X"),
      requireCoordinate(ctrl2Y, "cubicBezierTo ctrl2Y"),
    ]);
    return this;
  }

  close() {
    this._ops.push(["Z"]);
    return this;
  }

  build() {
    return { __korvidPath: true, ops: this._ops.slice() };
  }
}

export function path() {
  return new PathRecorder();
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
const contextStacks = new Map();
const pendingEffectsByWindow = new Map();
let renderState = null;

function requireRenderFrame(hook) {
  if (renderState === null || renderState.frame === null) {
    throw new Error("korvid: " + hook + " can only be called while a component is rendering");
  }
  return renderState.frame;
}

// Windows whose JS state changed since the last render. The test renderer uses
// it to know when to render again; GPUI reacts to the bridge's notify instead.
const dirtyWindows = new Set();

function notifyWindow(windowId) {
  dirtyWindows.add(windowId);
  bridge().notify(windowId);
}

function nextHook(frame, kind, name) {
  const index = frame.index++;
  let slot = frame.hooks[index];
  if (slot === undefined) {
    slot = { kind: kind };
    frame.hooks[index] = slot;
  } else if (slot.kind !== kind) {
    throw new Error("korvid: hook order changed between renders (" + name + ")");
  }
  return slot;
}

function depsEqual(previous, next) {
  if (previous.length !== next.length) {
    return false;
  }
  for (let index = 0; index < previous.length; index++) {
    if (!Object.is(previous[index], next[index])) {
      return false;
    }
  }
  return true;
}

function validateDeps(name, deps) {
  if (deps !== undefined && !Array.isArray(deps)) {
    throw new TypeError("korvid: " + name + " expects an array of dependencies");
  }
}

export function useState(initial) {
  const frame = requireRenderFrame("useState");
  const slot = nextHook(frame, "state", "useState");
  if (slot.ready !== true) {
    slot.value = typeof initial === "function" ? initial() : initial;
    slot.ready = true;
  }
  if (slot.setter === undefined) {
    slot.setter = (next) => {
      const previous = slot.value;
      const value = typeof next === "function" ? next(previous) : next;
      if (Object.is(value, previous)) {
        return;
      }
      slot.value = value;
      notifyWindow(frame.windowId);
    };
  }
  return [slot.value, slot.setter];
}

export function useReducer(reducer, initialState) {
  if (typeof reducer !== "function") {
    throw new TypeError("korvid: useReducer expects a reducer function");
  }
  const frame = requireRenderFrame("useReducer");
  const slot = nextHook(frame, "reducer", "useReducer");
  if (slot.ready !== true) {
    slot.value = initialState;
    slot.ready = true;
  }
  if (slot.dispatch === undefined) {
    slot.dispatch = (action) => {
      const previous = slot.value;
      const next = reducer(previous, action);
      if (Object.is(next, previous)) {
        return;
      }
      slot.value = next;
      notifyWindow(frame.windowId);
    };
  }
  return [slot.value, slot.dispatch];
}

export function useRef(initial) {
  const frame = requireRenderFrame("useRef");
  const slot = nextHook(frame, "ref", "useRef");
  if (slot.ready !== true) {
    slot.value = { current: initial };
    slot.ready = true;
  }
  return slot.value;
}

function memoValue(name, factory, deps) {
  if (typeof factory !== "function") {
    throw new TypeError("korvid: " + name + " expects a function");
  }
  if (!Array.isArray(deps)) {
    throw new TypeError("korvid: " + name + " expects an array of dependencies");
  }
  const frame = requireRenderFrame(name);
  const slot = nextHook(frame, "memo", name);
  if (slot.ready === true && depsEqual(slot.deps, deps)) {
    return slot.value;
  }
  const value = factory();
  slot.value = value;
  slot.deps = deps.slice();
  slot.ready = true;
  return value;
}

export function useMemo(factory, deps) {
  return memoValue("useMemo", factory, deps);
}

export function useCallback(callback, deps) {
  if (typeof callback !== "function") {
    throw new TypeError("korvid: useCallback expects a function");
  }
  return memoValue("useCallback", () => callback, deps);
}

export function useEffect(effect, deps) {
  if (typeof effect !== "function") {
    throw new TypeError("korvid: useEffect expects an effect function");
  }
  validateDeps("useEffect", deps);
  const frame = requireRenderFrame("useEffect");
  const slot = nextHook(frame, "effect", "useEffect");
  if (slot.cleanup === undefined) {
    slot.cleanup = null;
    slot.hasDeps = false;
    slot.deps = null;
  }
  const changed = deps === undefined || !slot.hasDeps || !depsEqual(slot.deps, deps);
  if (changed) {
    // A renderItem component can render more than once in one frame (measure
    // and visible range); the effect must still run only once per commit.
    const entry = {
      slot: slot,
      effect: effect,
      deps: deps === undefined ? null : deps.slice(),
      hasDeps: deps !== undefined,
    };
    const pending = renderState.pendingEffects;
    const existing = pending.findIndex((item) => item.slot === slot);
    if (existing === -1) {
      pending.push(entry);
    } else {
      pending[existing] = entry;
    }
  }
}

function flushEffects(pending) {
  for (const item of pending) {
    const slot = item.slot;
    if (typeof slot.cleanup === "function") {
      try {
        slot.cleanup();
      } catch (error) {
        console.error("korvid: useEffect cleanup failed: " + errorText(error));
      }
      slot.cleanup = null;
    }
    slot.deps = item.deps;
    slot.hasDeps = item.hasDeps;
    let cleanup;
    try {
      cleanup = item.effect();
    } catch (error) {
      console.error("korvid: useEffect failed: " + errorText(error));
      cleanup = undefined;
    }
    slot.cleanup = typeof cleanup === "function" ? cleanup : null;
  }
}

export function createContext(defaultValue) {
  const context = { __korvidContext: true, defaultValue: defaultValue, Provider: null };
  context.Provider = function ContextProvider(props) {
    return {
      __korvidProvider: true,
      context: context,
      value: props.value,
      children: props.children === undefined ? [] : [props.children],
    };
  };
  return context;
}

export function useContext(context) {
  if (context === null || typeof context !== "object" || !context.__korvidContext) {
    throw new TypeError("korvid: useContext expects a context created by createContext");
  }
  const frame = requireRenderFrame("useContext");
  const slot = nextHook(frame, "context", "useContext");
  if (slot.ready !== true) {
    slot.context = context;
    slot.ready = true;
  } else if (slot.context !== context) {
    throw new Error("korvid: hook order changed between renders (useContext)");
  }
  const stack = contextStacks.get(context);
  if (stack !== undefined && stack.length > 0) {
    return stack[stack.length - 1];
  }
  return context.defaultValue;
}

export function useApp() {
  requireRenderFrame("useApp");
  return app;
}

export function useWindow() {
  requireRenderFrame("useWindow");
  return renderState.windowHandle;
}

export function createEntity(initial) {
  let value = initial;
  const listeners = new Set();
  const dependents = new Set();
  function notifyDependents() {
    for (const frame of Array.from(dependents)) {
      notifyWindow(frame.windowId);
    }
  }
  function notifyListeners() {
    for (const listener of Array.from(listeners)) {
      listener(value);
    }
  }
  const entity = {
    __korvidEntity: true,
    __korvidDependents: dependents,
    get() {
      if (renderState !== null && renderState.frame !== null) {
        const frame = renderState.frame;
        if (frame.nextDependencies === undefined) {
          frame.nextDependencies = new Set();
        }
        frame.nextDependencies.add(entity);
        dependents.add(frame);
      }
      return value;
    },
    set(next) {
      const previous = value;
      const nextValue = typeof next === "function" ? next(previous) : next;
      if (Object.is(nextValue, previous)) {
        return;
      }
      value = nextValue;
      notifyDependents();
      notifyListeners();
    },
    update(updater) {
      if (typeof updater !== "function") {
        throw new TypeError("korvid: Entity.update expects a function");
      }
      const previous = value;
      const returned = updater(previous);
      value = returned === undefined ? previous : returned;
      notifyDependents();
      notifyListeners();
    },
    subscribe(listener) {
      if (typeof listener !== "function") {
        throw new TypeError("korvid: Entity.subscribe expects a function");
      }
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
  return entity;
}

function renderComponent(component, props, frameKey, windowId) {
  let frame = frames.get(frameKey);
  if (frame === undefined) {
    frame = {
      hooks: [],
      index: 0,
      windowId: windowId,
      dependencies: new Set(),
      nextDependencies: new Set(),
    };
    frames.set(frameKey, frame);
  }
  frame.windowId = windowId;
  frame.nextDependencies = new Set();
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

function unmountFrame(frame) {
  for (const slot of frame.hooks) {
    if (slot !== undefined && slot.kind === "effect" && typeof slot.cleanup === "function") {
      try {
        slot.cleanup();
      } catch (error) {
        console.error("korvid: useEffect cleanup failed: " + errorText(error));
      }
      slot.cleanup = null;
    }
  }
  for (const entity of frame.dependencies) {
    entity.__korvidDependents.delete(frame);
  }
  for (const entity of frame.nextDependencies) {
    entity.__korvidDependents.delete(frame);
  }
  frame.dependencies.clear();
  frame.nextDependencies = new Set();
}

function commitDependencies(frame) {
  for (const entity of frame.dependencies) {
    if (!frame.nextDependencies.has(entity)) {
      entity.__korvidDependents.delete(frame);
    }
  }
  frame.dependencies = frame.nextDependencies;
  frame.nextDependencies = new Set();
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
  if (element._id !== null) {
    const previous = renderState.explicitIds.get(element._id);
    if (previous !== undefined) {
      throw new Error(
        'korvid: duplicate element id "' +
          element._id +
          '" at ' +
          path +
          " (already used at " +
          previous +
          ")",
      );
    }
    renderState.explicitIds.set(element._id, path);
  }
  const children = [];
  renderChildList(element._children, path, children);
  const descriptor = {
    type: element._type,
    path: path,
    id: element._id === null ? path : element._id,
    style: element._style,
    events: element._events,
    children: children,
  };
  if (element._type === "canvas") {
    descriptor.props = { paint: registerHandler(element._paint) };
  } else if (element._type === "uniformList") {
    if (element._count === null) {
      throw new Error("korvid: uniformList at " + path + " requires count(...)");
    }
    if (element._renderItem === null) {
      throw new Error("korvid: uniformList at " + path + " requires renderItem(...)");
    }
    descriptor.props = {
      count: element._count,
      renderItem: registerHandler(element._renderItem, path),
    };
    renderState.uniformLists.add(path);
  } else if (element._props !== undefined) {
    descriptor.props = element._props;
  }
  if (element._accessibility !== undefined && Object.keys(element._accessibility).length > 0) {
    descriptor.accessibility = element._accessibility;
  }
  if (element._focusable !== null) {
    descriptor.focusable = element._focusable;
  }
  if (element._group !== null) {
    descriptor.group = element._group;
  }
  if (Object.keys(element._states).length > 0) {
    descriptor.states = element._states;
  }
  return descriptor;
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
    if (item !== null && typeof item === "object" && item.__korvidProvider) {
      let stack = contextStacks.get(item.context);
      if (stack === undefined) {
        stack = [];
        contextStacks.set(item.context, stack);
      }
      stack.push(item.value);
      try {
        renderChildList(item.children, path + ".p", out);
      } finally {
        stack.pop();
      }
    } else if (item !== null && typeof item === "object" && item.__korvidComponent) {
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

// Frames rendered by uniformList items in the current layout round. A root
// render only opens a new round: the first item render of the frame prunes the
// frames the previous layout did not render, so scrolled-out items unmount.
const itemSeenByWindow = new Map();
const itemRoundPending = new Set();

function pruneStaleItemFrames(windowId) {
  const seen = itemSeenByWindow.get(windowId);
  itemSeenByWindow.delete(windowId);
  for (const [frameKey, frame] of Array.from(frames)) {
    if (frame.windowId === windowId && frame.item === true && (seen === undefined || !seen.has(frameKey))) {
      frames.delete(frameKey);
      unmountFrame(frame);
    }
  }
}

function renderWindow(windowId) {
  const record = windows.get(windowId);
  if (record === undefined) {
    throw new Error("korvid: render requested for unknown window " + windowId);
  }
  itemRoundPending.add(windowId);
  pendingEffectsByWindow.delete(windowId);
  const state = {
    windowId: windowId,
    windowHandle: record.window,
    usedFrames: new Set(),
    usedHandlers: new Set(),
    explicitIds: new Map(),
    pendingEffects: [],
    uniformLists: new Set(),
    frame: null,
  };
  renderState = state;
  let root;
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
  } finally {
    renderState = null;
  }
  for (const [frameKey, frame] of Array.from(frames)) {
    if (frame.windowId === windowId && !state.usedFrames.has(frameKey)) {
      if (frame.item === true) {
        // Item frames are rendered during GPUI's layout pass, after this
        // root render, and are pruned by the next frame's item renders.
        if (frame.listPath !== undefined && listStillPresent(state.uniformLists, frame.listPath)) {
          continue;
        }
      }
      frames.delete(frameKey);
      unmountFrame(frame);
    }
  }
  for (const frame of frames.values()) {
    if (frame.windowId === windowId && frame.item !== true) {
      commitDependencies(frame);
    }
  }
  for (const [handlerId, entry] of Array.from(handlers)) {
    if (entry.windowId === windowId && !state.usedHandlers.has(handlerId)) {
      handlers.delete(handlerId);
    }
  }
  pendingEffectsByWindow.set(windowId, state.pendingEffects);
  return JSON.stringify(root);
}

function listStillPresent(uniformLists, listPath) {
  for (const present of uniformLists) {
    if (listPath === present || listPath.startsWith(present + ".")) {
      return true;
    }
  }
  return false;
}

function flushWindowEffects(windowId) {
  const pending = pendingEffectsByWindow.get(windowId);
  pendingEffectsByWindow.delete(windowId);
  if (pending !== undefined) {
    flushEffects(pending);
  }
}

function appendPendingEffects(windowId, effects) {
  if (effects.length === 0) {
    return;
  }
  let pending = pendingEffectsByWindow.get(windowId);
  if (pending === undefined) {
    pending = [];
    pendingEffectsByWindow.set(windowId, pending);
  }
  for (const effect of effects) {
    const index = pending.findIndex((item) => item.slot === effect.slot);
    if (index === -1) {
      pending.push(effect);
    } else {
      pending[index] = effect;
    }
  }
}

function renderItemDescriptors(windowId, handlerId, start, end) {
  const entry = handlers.get(handlerId);
  const record = windows.get(windowId);
  if (entry === undefined || entry.itemPath === null || record === undefined) {
    return [];
  }
  const state = {
    windowId: windowId,
    windowHandle: record.window,
    usedFrames: new Set(),
    usedHandlers: new Set(),
    explicitIds: new Map(),
    pendingEffects: [],
    uniformLists: new Set(),
    frame: null,
  };
  if (itemRoundPending.has(windowId)) {
    itemRoundPending.delete(windowId);
    pruneStaleItemFrames(windowId);
  }
  const previous = renderState;
  renderState = state;
  const items = [];
  try {
    for (let index = start; index < end; index++) {
      const itemPath = entry.itemPath + ".i" + index;
      const result = entry.fn(index, { app: app, window: record.window });
      const output = [];
      renderChildList([result], itemPath, output);
      if (output.length === 1 && typeof output[0] === "object") {
        items.push(output[0]);
      } else {
        const rootPath = itemPath + ".root";
        items.push({
          type: "div",
          path: rootPath,
          id: rootPath,
          style: { flex: true, flexCol: true },
          events: {},
          children: output,
        });
      }
    }
  } finally {
    renderState = previous;
  }
  let seen = itemSeenByWindow.get(windowId);
  if (seen === undefined) {
    seen = new Set();
    itemSeenByWindow.set(windowId, seen);
  }
  for (const frameKey of state.usedFrames) {
    const frame = frames.get(frameKey);
    if (frame !== undefined && frame.windowId === windowId) {
      frame.item = true;
      frame.listPath = entry.itemPath;
      seen.add(frameKey);
      commitDependencies(frame);
    }
  }
  appendPendingEffects(windowId, state.pendingEffects);
  return items;
}

// ---------------------------------------------------------------------------
// The application and window handles
// ---------------------------------------------------------------------------

const windows = new Map();
let nextWindowId = 1;

function forgetWindow(windowId) {
  windows.delete(windowId);
  pendingEffectsByWindow.delete(windowId);
  itemSeenByWindow.delete(windowId);
  itemRoundPending.delete(windowId);
  dirtyWindows.delete(windowId);
  for (const [frameKey, frame] of Array.from(frames)) {
    if (frame.windowId === windowId) {
      frames.delete(frameKey);
      unmountFrame(frame);
    }
  }
  for (const [handlerId, entry] of Array.from(handlers)) {
    if (entry.windowId === windowId) {
      handlers.delete(handlerId);
    }
  }
}

function parseWindowInfo(windowId) {
  const text = bridge().windowInfo(windowId);
  if (text === null || text === undefined) {
    return null;
  }
  return JSON.parse(text);
}

function createWindowHandle(windowId) {
  let lastInfo = null;
  function currentInfo() {
    const info = parseWindowInfo(windowId);
    if (info !== null) {
      lastInfo = info;
    }
    return lastInfo;
  }
  return {
    get id() {
      return windowId;
    },
    get title() {
      const info = currentInfo();
      return info === null ? "" : info.title;
    },
    get bounds() {
      const info = currentInfo();
      if (info === null) {
        return { origin: { x: 0, y: 0 }, size: { width: 0, height: 0 } };
      }
      return info.bounds;
    },
    get viewportSize() {
      const info = currentInfo();
      if (info === null) {
        return { width: 0, height: 0 };
      }
      return info.viewportSize;
    },
    get isActive() {
      const info = currentInfo();
      return info !== null && info.isActive;
    },
    setTitle(title) {
      bridge().windowAction(windowId, "setTitle", String(title));
    },
    close() {
      bridge().windowAction(windowId, "close", "");
      forgetWindow(windowId);
    },
    refresh() {
      bridge().windowAction(windowId, "refresh", "");
    },
    activate() {
      bridge().windowAction(windowId, "activate", "");
    },
    focus(elementId) {
      if (typeof elementId !== "string") {
        throw new TypeError("korvid: window.focus expects an element id string");
      }
      bridge().windowAction(windowId, "focus", elementId);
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
        bridge().openWindow(windowId, optionsJson);
      } catch (error) {
        forgetWindow(windowId);
        reject(error);
      }
    });
  },

  quit() {
    bridge().appAction("quit", false);
  },

  activate(ignoringOtherApps) {
    bridge().appAction("activate", Boolean(ignoringOtherApps));
  },

  activeWindow() {
    const windowId = bridge().activeWindow();
    if (typeof windowId !== "number") {
      return null;
    }
    const record = windows.get(windowId);
    return record === undefined ? null : record.window;
  },

  windows() {
    const handles = [];
    for (const record of windows.values()) {
      handles.push(record.window);
    }
    return handles;
  },

  clipboard: {
    readText() {
      const text = bridge().clipboardRead();
      return typeof text === "string" ? text : null;
    },
    writeText(text) {
      if (typeof text !== "string") {
        throw new TypeError("korvid: clipboard.writeText expects a string");
      }
      bridge().clipboardWrite(text);
    },
  },
};

// Install the browser-neutral basics at module evaluation. Host-backed methods
// look up the bridge at call time, so a compiled snapshot restores beside the
// fresh runtime bridge.
installWebBasics();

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

globalThis.__korvid_render_item = function (windowId, handlerId, start, end) {
  return JSON.stringify(renderItemDescriptors(windowId, handlerId, start, end));
};

globalThis.__korvid_paint_canvas = function (handlerId, boundsJson) {
  const entry = handlers.get(handlerId);
  if (entry === undefined) {
    return "[]";
  }
  const record = windows.get(entry.windowId);
  if (record === undefined) {
    return "[]";
  }
  const bounds = JSON.parse(boundsJson);
  const ops = [];
  const painter = {
    paintRect(rectBounds, style) {
      if (rectBounds === null || typeof rectBounds !== "object") {
        throw new TypeError("korvid: painter.paintRect expects a bounds object");
      }
      if (style === undefined || style === null) {
        ops.push({ op: "rect", bounds: rectBounds, style: {} });
        return;
      }
      if (typeof style !== "object") {
        throw new TypeError("korvid: painter.paintRect expects a style object");
      }
      ops.push({ op: "rect", bounds: rectBounds, style: style });
    },
    paintPath(pathBounds, builtPath, color) {
      if (
        builtPath === null ||
        typeof builtPath !== "object" ||
        builtPath.__korvidPath !== true
      ) {
        throw new TypeError("korvid: painter.paintPath expects a path from path().build()");
      }
      ops.push({ op: "path", bounds: pathBounds, path: builtPath.ops, color: color });
    },
  };
  entry.fn(bounds, painter, { app: app, window: record.window });
  return JSON.stringify(ops);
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

globalThis.__korvid_flush_effects = function (windowId) {
  flushWindowEffects(windowId);
};

globalThis.__korvid_window_gone = function (windowId) {
  forgetWindow(windowId);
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

// ---------------------------------------------------------------------------
// Test runtime (the built-in "korvid/test" module)
// ---------------------------------------------------------------------------
//
// Component tests render into isolated headless windows without GPUI: a test
// calls render(Component), inspects the element tree, and dispatches events
// with dispatch(element, "click"). The Rust test runner evaluates each
// *.test.js module, then calls __korvid_test_run for every test `test()`
// registered and pumps microtasks between runs.

const testRegistry = [];
let testWindows = [];
let currentTestRun = null;
const TEST_RENDER_SETTLE_ROUNDS = 50;

function testModifiers() {
  return { alt: false, control: false, shift: false, platform: false, function: false };
}

function defaultTestPayload(eventName) {
  switch (eventName) {
    case "click":
    case "auxClick":
      return { button: "left", position: { x: 0, y: 0 }, modifiers: testModifiers(), clickCount: 1 };
    case "mouseDown":
    case "mouseUp":
      return { button: "left", position: { x: 0, y: 0 }, modifiers: testModifiers() };
    case "mouseMove":
      return { position: { x: 0, y: 0 }, pressedButton: null, modifiers: testModifiers() };
    case "scroll":
      return { position: { x: 0, y: 0 }, deltaX: 0, deltaY: 0, modifiers: testModifiers() };
    case "keyDown":
      return { key: "", modifiers: testModifiers(), isHeld: false, character: null };
    case "keyUp":
      return { key: "", modifiers: testModifiers() };
    case "hover":
      return true;
    case "mouseExit":
    case "focus":
    case "blur":
      return {};
    default:
      return {};
  }
}

function formatTestValue(value) {
  if (typeof value === "string") {
    return JSON.stringify(value);
  }
  if (value === undefined) {
    return "undefined";
  }
  if (typeof value === "function") {
    return "[function]";
  }
  try {
    const text = JSON.stringify(value);
    return text === undefined ? String(value) : text;
  } catch (error) {
    return String(value);
  }
}

function testDeepEqual(left, right) {
  if (Object.is(left, right)) {
    return true;
  }
  if (left === null || right === null || typeof left !== "object" || typeof right !== "object") {
    return false;
  }
  if (Array.isArray(left) !== Array.isArray(right)) {
    return false;
  }
  const leftKeys = Object.keys(left);
  const rightKeys = Object.keys(right);
  if (leftKeys.length !== rightKeys.length) {
    return false;
  }
  for (const key of leftKeys) {
    if (!Object.prototype.hasOwnProperty.call(right, key)) {
      return false;
    }
    if (!testDeepEqual(left[key], right[key])) {
      return false;
    }
  }
  return true;
}

function makeExpectation(actual, negated) {
  function assertThat(pass, description) {
    if (negated ? pass : !pass) {
      throw new Error(
        "korvid: expected " + formatTestValue(actual) + (negated ? " not " : " ") + description,
      );
    }
  }
  const matchers = {
    toBe(expected) {
      assertThat(Object.is(actual, expected), "to be " + formatTestValue(expected));
    },
    toEqual(expected) {
      assertThat(testDeepEqual(actual, expected), "to equal " + formatTestValue(expected));
    },
    toContain(expected) {
      let contains = false;
      if (typeof actual === "string") {
        contains = typeof expected === "string" && actual.indexOf(expected) !== -1;
      } else if (Array.isArray(actual)) {
        contains = actual.some((item) => testDeepEqual(item, expected));
      }
      assertThat(contains, "to contain " + formatTestValue(expected));
    },
    toMatch(pattern) {
      const matcher =
        pattern !== null && typeof pattern === "object" && typeof pattern.test === "function"
          ? pattern
          : new RegExp(String(pattern));
      assertThat(matcher.test(String(actual)), "to match " + String(pattern));
    },
    toBeTruthy() {
      assertThat(Boolean(actual), "to be truthy");
    },
    toBeFalsy() {
      assertThat(!actual, "to be falsy");
    },
    toBeNull() {
      assertThat(actual === null, "to be null");
    },
    toBeUndefined() {
      assertThat(actual === undefined, "to be undefined");
    },
    toBeDefined() {
      assertThat(actual !== undefined, "to be defined");
    },
  };
  if (!negated) {
    matchers.not = makeExpectation(actual, true);
  }
  return matchers;
}

function expectTestValue(actual) {
  return makeExpectation(actual, false);
}

function test(name, fn) {
  if (typeof name !== "string" || name.length === 0) {
    throw new TypeError("korvid: test expects a non-empty name");
  }
  if (typeof fn !== "function") {
    throw new TypeError("korvid: test expects a function");
  }
  testRegistry.push({ name: name, fn: fn });
}

function cleanupTestWindows(list) {
  for (const windowId of list.splice(0)) {
    forgetWindow(windowId);
  }
}

function testNodeText(node) {
  let out = "";
  for (const child of node.children) {
    out += typeof child === "string" ? child : testNodeText(child);
  }
  return out;
}

function buildTestNode(view, raw) {
  const node = {
    type: raw.type,
    path: raw.path,
    id: raw.id,
    style: raw.style,
    events: raw.events,
    children: raw.children.map((child) => (typeof child === "string" ? child : buildTestNode(view, child))),
  };
  if (raw.props !== undefined) {
    node.props = raw.props;
  }
  if (raw.focusable !== undefined) {
    node.focusable = raw.focusable;
  }
  if (raw.group !== undefined) {
    node.group = raw.group;
  }
  if (raw.states !== undefined) {
    node.states = raw.states;
  }
  if (raw.accessibility !== undefined) {
    node.accessibility = raw.accessibility;
  }
  Object.defineProperty(node, "text", {
    enumerable: true,
    get() {
      return testNodeText(node);
    },
  });
  Object.defineProperty(node, "find", {
    value(id) {
      return findTestNode(node, id);
    },
  });
  Object.defineProperty(node, "__korvidTestView", { value: view });
  return node;
}

function findTestNode(node, id) {
  if (node.id === id || node.path === id) {
    return node;
  }
  for (const child of node.children) {
    if (typeof child === "string") {
      continue;
    }
    const found = findTestNode(child, id);
    if (found !== null) {
      return found;
    }
  }
  return null;
}

function findByPath(node, path) {
  if (node.path === path) {
    return node;
  }
  for (const child of node.children) {
    if (typeof child === "string") {
      continue;
    }
    const found = findByPath(child, path);
    if (found !== null) {
      return found;
    }
  }
  return null;
}

// Render the window and run its effects until no effect or state change
// requests another render, so a test sees the state effects settled.
function settleTestWindow(windowId) {
  dirtyWindows.delete(windowId);
  let tree = renderWindow(windowId);
  for (let round = 0; round < TEST_RENDER_SETTLE_ROUNDS; round++) {
    flushWindowEffects(windowId);
    if (!dirtyWindows.has(windowId)) {
      return tree;
    }
    dirtyWindows.delete(windowId);
    tree = renderWindow(windowId);
  }
  throw new Error(
    "korvid: test render did not settle after " + TEST_RENDER_SETTLE_ROUNDS + " rounds of effects",
  );
}

function renderTestComponent(component, props) {
  if (typeof component !== "function") {
    throw new TypeError("korvid: render expects a component function");
  }
  if (props !== undefined && props !== null && (typeof props !== "object" || Array.isArray(props))) {
    throw new TypeError("korvid: render expects a props object");
  }
  const initialProps = props === undefined || props === null ? {} : Object.assign({}, props);
  const windowId = nextWindowId++;
  const window = createWindowHandle(windowId);
  windows.set(windowId, {
    component: () => component(Object.assign({}, initialProps)),
    window: window,
    pending: null,
  });
  testWindows.push(windowId);
  let cachedJson = null;
  let cachedRoot = null;
  const view = {
    refresh() {
      cachedJson = settleTestWindow(windowId);
      cachedRoot = buildTestNode(view, JSON.parse(cachedJson));
      return cachedRoot;
    },
    root() {
      return view.refresh();
    },
    find(id) {
      if (typeof id !== "string") {
        throw new TypeError("korvid: view.find expects an element id string");
      }
      return findTestNode(view.refresh(), id);
    },
    text() {
      return view.refresh().text;
    },
    json() {
      view.refresh();
      return JSON.parse(cachedJson);
    },
  };
  Object.defineProperty(view, "__korvidTestWindow", { value: windowId });
  view.refresh();
  return view;
}

function dispatchTestEvent(node, eventName, payload) {
  if (node === null || typeof node !== "object" || node.__korvidTestView === undefined) {
    throw new TypeError("korvid: dispatch expects an element from render() or find()");
  }
  if (typeof eventName !== "string" || eventName.length === 0) {
    throw new TypeError("korvid: dispatch expects an event name");
  }
  const view = node.__korvidTestView;
  const root = view.refresh();
  const target = findByPath(root, node.path) || findTestNode(root, node.id);
  if (target === null) {
    throw new Error('korvid: element "' + node.id + '" is no longer in the rendered tree');
  }
  const handlerId = target.events[eventName];
  if (typeof handlerId !== "number") {
    throw new Error('korvid: element "' + target.id + '" has no "' + eventName + '" handler');
  }
  const eventJson = JSON.stringify(payload === undefined ? defaultTestPayload(eventName) : payload);
  globalThis.__korvid_dispatch(view.__korvidTestWindow, handlerId, eventJson);
  view.refresh();
  return view;
}

function testResultJson(name, passed, message, pending) {
  return JSON.stringify({ name: name, passed: passed, message: message, pending: pending === true });
}

globalThis.__korvid_test_reset = function () {
  testRegistry.length = 0;
  currentTestRun = null;
  cleanupTestWindows(testWindows);
  testWindows = [];
  return testRegistry.length;
};

globalThis.__korvid_test_count = function () {
  return testRegistry.length;
};

globalThis.__korvid_test_run = function (index) {
  const entry = testRegistry[index];
  if (entry === undefined) {
    return testResultJson("<missing>", false, "no test registered at index " + index, false);
  }
  cleanupTestWindows(testWindows);
  testWindows = [];
  const windowsForTest = testWindows;
  currentTestRun = null;
  let returned;
  try {
    returned = entry.fn();
  } catch (error) {
    cleanupTestWindows(windowsForTest);
    return testResultJson(entry.name, false, errorText(error), false);
  }
  if (returned !== null && typeof returned === "object" && typeof returned.then === "function") {
    const state = { name: entry.name, passed: false, message: "", pending: true };
    currentTestRun = state;
    try {
      returned.then(
        () => {
          cleanupTestWindows(windowsForTest);
          state.pending = false;
          state.passed = true;
        },
        (error) => {
          cleanupTestWindows(windowsForTest);
          state.pending = false;
          state.passed = false;
          state.message = errorText(error);
        },
      );
    } catch (error) {
      cleanupTestWindows(windowsForTest);
      state.pending = false;
      state.message = errorText(error);
      return testResultJson(state.name, false, state.message, false);
    }
    return testResultJson(state.name, false, "", true);
  }
  cleanupTestWindows(windowsForTest);
  return testResultJson(entry.name, true, "", false);
};

globalThis.__korvid_test_poll = function () {
  if (currentTestRun === null) {
    return null;
  }
  const state = currentTestRun;
  return testResultJson(state.name, state.passed, state.message, state.pending);
};

globalThis.__korvid_test = {
  test: test,
  expect: expectTestValue,
  render: renderTestComponent,
  dispatch: dispatchTestEvent,
};
