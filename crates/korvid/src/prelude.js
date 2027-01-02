// The built-in "korvid" ES module: element builders, component rendering,
// hooks and the JS side of the host bridge. The Rust host installs
// globalThis.__korvid before this module is evaluated and drives it through
// the globalThis.__korvid_* entry points defined at the bottom of this file.
//
// The exported names are the API contract in types/korvid.d.ts. Anything else
// in this file is internal and may change between releases.

import http from "node:http";
import https from "node:https";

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

function textDecoderEncodingLabel(label) {
  const normalized = String(label).replace(ASCII_WHITESPACE_TRIM, "").toLowerCase();
  switch (normalized) {
    case "unicode-1-1-utf-8":
    case "unicode11utf8":
    case "unicode20utf8":
    case "utf-8":
    case "utf8":
    case "x-unicode20utf8":
      return "utf-8";
    case "csunicode":
    case "iso-10646-ucs-2":
    case "ucs-2":
    case "unicode":
    case "unicodefeff":
    case "utf-16":
    case "utf-16le":
      return "utf-16le";
    default:
      return null;
  }
}

function newTextDecoderState(encoding = "utf-8") {
  if (encoding === "utf-16le") {
    return {
      encoding,
      bomChecked: false,
      pendingByte: -1,
    };
  }
  return {
    encoding,
    needed: 0,
    codePoint: 0,
    lower: 0x80,
    upper: 0xbf,
    bomChecked: false,
    bomPending: [],
  };
}

function decodeUtf16le(bytes, state, fatal, ignoreBOM, stream) {
  let data = bytes;
  if (state.pendingByte >= 0) {
    data = new Uint8Array(bytes.length + 1);
    data[0] = state.pendingByte;
    data.set(bytes, 1);
    state.pendingByte = -1;
  }
  let start = 0;
  if (!state.bomChecked) {
    if (data.length < 2 && stream) {
      if (data.length === 1) {
        state.pendingByte = data[0];
      }
      return "";
    }
    state.bomChecked = true;
    if (data.length >= 2 && !ignoreBOM && data[0] === 0xff && data[1] === 0xfe) {
      start = 2;
    }
  }
  let out = "";
  let index = start;
  while (index + 1 < data.length) {
    const unit = data[index] | (data[index + 1] << 8);
    out += String.fromCharCode(unit);
    index += 2;
  }
  if (index < data.length) {
    if (stream) {
      state.pendingByte = data[index];
    } else if (fatal) {
      throw new TypeError("TextDecoder: invalid UTF-16LE sequence");
    } else {
      out += "\ufffd";
    }
  }
  return out;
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
    const encoding = textDecoderEncodingLabel(label);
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
    this._state = newTextDecoderState(encoding);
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
    const result = this._encoding === "utf-16le"
      ? decodeUtf16le(bytes, this._state, this._fatal, this._ignoreBOM, stream)
      : decodeUtf8(bytes, this._state, this._fatal, this._ignoreBOM, stream);
    if (!stream) {
      this._state = newTextDecoderState(this._encoding);
    }
    return result;
  }
}

// WHATWG URL and URLSearchParams (basic hierarchical URLs and form-encoded
// query strings; IDN hosts and opaque-path schemes keep their input).

function hexValue(code) {
  if (code >= 48 && code <= 57) {
    return code - 48;
  }
  if (code >= 65 && code <= 70) {
    return code - 55;
  }
  if (code >= 97 && code <= 102) {
    return code - 87;
  }
  return -1;
}

function percentEncodeByte(byte) {
  const digits = "0123456789ABCDEF";
  return "%" + digits[(byte >> 4) & 15] + digits[byte & 15];
}

function percentEncodeWith(text, safe) {
  const source = String(text);
  let out = "";
  for (let index = 0; index < source.length; ) {
    const decoded = utf8CodePoint(source, index);
    const code = decoded[0];
    if (code < 0x80 && safe(code)) {
      out += String.fromCharCode(code);
    } else {
      const width = utf8Width(code);
      const buffer = new Uint8Array(width);
      utf8Write(buffer, 0, code);
      for (let byte = 0; byte < width; byte++) {
        out += percentEncodeByte(buffer[byte]);
      }
    }
    index += decoded[1];
  }
  return out;
}

function percentDecode(text, plusAsSpace) {
  const source = String(text);
  const bytes = [];
  for (let index = 0; index < source.length; ) {
    const code = source.charCodeAt(index);
    if (code === 0x25 && index + 2 < source.length) {
      const high = hexValue(source.charCodeAt(index + 1));
      const low = hexValue(source.charCodeAt(index + 2));
      if (high >= 0 && low >= 0) {
        bytes.push((high << 4) | low);
        index += 3;
        continue;
      }
    }
    if (plusAsSpace && code === 0x2b) {
      bytes.push(0x20);
      index += 1;
      continue;
    }
    const decoded = utf8CodePoint(source, index);
    const width = utf8Width(decoded[0]);
    const buffer = new Uint8Array(width);
    utf8Write(buffer, 0, decoded[0]);
    for (let byte = 0; byte < width; byte++) {
      bytes.push(buffer[byte]);
    }
    index += decoded[1];
  }
  return decodeUtf8(new Uint8Array(bytes), newTextDecoderState(), false, true, false);
}

function formEncodeComponent(text) {
  const source = String(text);
  let out = "";
  for (let index = 0; index < source.length; ) {
    const decoded = utf8CodePoint(source, index);
    const code = decoded[0];
    if (code === 0x20) {
      out += "+";
    } else if (
      code < 0x80 &&
      ((code >= 0x30 && code <= 0x39) ||
        (code >= 0x41 && code <= 0x5a) ||
        (code >= 0x61 && code <= 0x7a) ||
        code === 0x2a ||
        code === 0x2d ||
        code === 0x2e ||
        code === 0x5f)
    ) {
      out += String.fromCharCode(code);
    } else {
      const width = utf8Width(code);
      const buffer = new Uint8Array(width);
      utf8Write(buffer, 0, code);
      for (let byte = 0; byte < width; byte++) {
        out += percentEncodeByte(buffer[byte]);
      }
    }
    index += decoded[1];
  }
  return out;
}

function isPathChar(code) {
  if (code <= 0x20 || code >= 0x7f) {
    return false;
  }
  return "\"#<>?`{}".indexOf(String.fromCharCode(code)) === -1;
}

function isQueryChar(code) {
  if (code <= 0x20 || code >= 0x7f) {
    return false;
  }
  return "\"#<>'".indexOf(String.fromCharCode(code)) === -1;
}

function isFragmentChar(code) {
  if (code <= 0x20 || code >= 0x7f) {
    return false;
  }
  return "\"<>`".indexOf(String.fromCharCode(code)) === -1;
}

function isUserinfoChar(code) {
  if (code <= 0x20 || code >= 0x7f) {
    return false;
  }
  return "\"#<>?`{}/:;=@[\\]^|".indexOf(String.fromCharCode(code)) === -1;
}

function parseSearchParamsString(text) {
  let source = String(text);
  if (source.startsWith("?")) {
    source = source.slice(1);
  }
  const list = [];
  if (source === "") {
    return list;
  }
  const sequences = source.split("&");
  for (let index = 0; index < sequences.length; index++) {
    const sequence = sequences[index];
    if (sequence === "") {
      continue;
    }
    const equals = sequence.indexOf("=");
    let name = sequence;
    let value = "";
    if (equals !== -1) {
      name = sequence.slice(0, equals);
      value = sequence.slice(equals + 1);
    }
    list.push([percentDecode(name, true), percentDecode(value, true)]);
  }
  return list;
}

function makeSearchParamsIterator(list, kind) {
  let index = 0;
  const iterator = {
    next() {
      if (index >= list.length) {
        return { value: undefined, done: true };
      }
      const pair = list[index++];
      if (kind === "keys") {
        return { value: pair[0], done: false };
      }
      if (kind === "values") {
        return { value: pair[1], done: false };
      }
      return { value: [pair[0], pair[1]], done: false };
    },
  };
  iterator[Symbol.iterator] = function () {
    return this;
  };
  return iterator;
}

class URLSearchParams {
  constructor(init = undefined) {
    this._list = [];
    this._onChange = null;
    if (init === undefined || init === null) {
      return;
    }
    if (init instanceof URLSearchParams) {
      for (let index = 0; index < init._list.length; index++) {
        const pair = init._list[index];
        this._list.push([pair[0], pair[1]]);
      }
      return;
    }
    if (typeof init === "string") {
      this._list = parseSearchParamsString(init);
      return;
    }
    if (typeof init === "object" || typeof init === "function") {
      if (typeof init[Symbol.iterator] === "function") {
        for (const entry of init) {
          if (entry === null || (typeof entry !== "object" && typeof entry !== "function")) {
            throw new TypeError("URLSearchParams: each entry must be a pair");
          }
          const values = [];
          for (const value of entry) {
            values.push(String(value));
          }
          if (values.length !== 2) {
            throw new TypeError("URLSearchParams: each entry must be a pair");
          }
          this._list.push([values[0], values[1]]);
        }
        return;
      }
      const keys = Object.keys(init);
      for (let index = 0; index < keys.length; index++) {
        const key = keys[index];
        this._list.push([String(key), String(init[key])]);
      }
      return;
    }
    throw new TypeError("URLSearchParams: invalid initializer");
  }

  get size() {
    return this._list.length;
  }

  _setChangeHandler(handler) {
    this._onChange = handler;
  }

  _replaceFromString(text) {
    this._list = parseSearchParamsString(text);
  }

  _notify() {
    if (typeof this._onChange === "function") {
      this._onChange(this.toString());
    }
  }

  append(name, value) {
    this._list.push([String(name), String(value)]);
    this._notify();
  }

  delete(name, value) {
    const targetName = String(name);
    const hasValue = arguments.length > 1;
    const targetValue = hasValue ? String(value) : null;
    const kept = [];
    for (let index = 0; index < this._list.length; index++) {
      const pair = this._list[index];
      if (pair[0] === targetName && (!hasValue || pair[1] === targetValue)) {
        continue;
      }
      kept.push(pair);
    }
    if (kept.length !== this._list.length) {
      this._list = kept;
      this._notify();
    }
  }

  get(name) {
    const targetName = String(name);
    for (let index = 0; index < this._list.length; index++) {
      if (this._list[index][0] === targetName) {
        return this._list[index][1];
      }
    }
    return null;
  }

  getAll(name) {
    const targetName = String(name);
    const values = [];
    for (let index = 0; index < this._list.length; index++) {
      if (this._list[index][0] === targetName) {
        values.push(this._list[index][1]);
      }
    }
    return values;
  }

  has(name, value) {
    const targetName = String(name);
    const hasValue = arguments.length > 1;
    const targetValue = hasValue ? String(value) : null;
    for (let index = 0; index < this._list.length; index++) {
      const pair = this._list[index];
      if (pair[0] === targetName && (!hasValue || pair[1] === targetValue)) {
        return true;
      }
    }
    return false;
  }

  set(name, value) {
    const targetName = String(name);
    const targetValue = String(value);
    let replaced = false;
    const kept = [];
    for (let index = 0; index < this._list.length; index++) {
      const pair = this._list[index];
      if (pair[0] === targetName) {
        if (!replaced) {
          kept.push([targetName, targetValue]);
          replaced = true;
        }
      } else {
        kept.push(pair);
      }
    }
    if (!replaced) {
      kept.push([targetName, targetValue]);
    }
    this._list = kept;
    this._notify();
  }

  sort() {
    this._list.sort(function (left, right) {
      if (left[0] < right[0]) {
        return -1;
      }
      if (left[0] > right[0]) {
        return 1;
      }
      return 0;
    });
    this._notify();
  }

  forEach(callback, thisArg) {
    if (typeof callback !== "function") {
      throw new TypeError("URLSearchParams.forEach: callback is not a function");
    }
    for (let index = 0; index < this._list.length; index++) {
      const pair = this._list[index];
      callback.call(thisArg, pair[1], pair[0], this);
    }
  }

  keys() {
    return makeSearchParamsIterator(this._list.slice(), "keys");
  }

  values() {
    return makeSearchParamsIterator(this._list.slice(), "values");
  }

  entries() {
    return makeSearchParamsIterator(this._list.slice(), "entries");
  }

  toString() {
    let out = "";
    for (let index = 0; index < this._list.length; index++) {
      const pair = this._list[index];
      if (index > 0) {
        out += "&";
      }
      out += formEncodeComponent(pair[0]) + "=" + formEncodeComponent(pair[1]);
    }
    return out;
  }
}

Object.defineProperty(URLSearchParams.prototype, Symbol.iterator, {
  value: URLSearchParams.prototype.entries,
  writable: true,
  enumerable: false,
  configurable: true,
});

function stripURLInput(input) {
  let text = String(input);
  text = text.replace(/^[\u0000-\u0020]+|[\u0000-\u0020]+$/g, "");
  return text.replace(/[\t\n\r]/g, "");
}

function defaultPortForScheme(scheme) {
  switch (scheme) {
    case "http":
    case "ws":
      return "80";
    case "https":
    case "wss":
      return "443";
    case "ftp":
      return "21";
    default:
      return null;
  }
}

function isSpecialScheme(scheme) {
  return (
    scheme === "http" ||
    scheme === "https" ||
    scheme === "ws" ||
    scheme === "wss" ||
    scheme === "ftp" ||
    scheme === "file"
  );
}

function normalizeURLPath(rawPath) {
  if (rawPath === "") {
    return "";
  }
  const leading = rawPath.startsWith("/");
  const pieces = rawPath.split("/");
  const out = [];
  for (let index = leading ? 1 : 0; index < pieces.length; index++) {
    const piece = pieces[index];
    if (piece === ".") {
      if (index === pieces.length - 1) {
        out.push("");
      }
      continue;
    }
    if (piece === "..") {
      if (out.length > 0) {
        out.pop();
      }
      if (index === pieces.length - 1) {
        out.push("");
      }
      continue;
    }
    out.push(piece);
  }
  return (leading ? "/" : "") + out.join("/");
}

function splitQueryFragment(text) {
  let rest = text;
  let fragment = null;
  let query = null;
  const hashAt = rest.indexOf("#");
  if (hashAt !== -1) {
    fragment = rest.slice(hashAt + 1);
    rest = rest.slice(0, hashAt);
  }
  const queryAt = rest.indexOf("?");
  if (queryAt !== -1) {
    query = rest.slice(queryAt + 1);
    rest = rest.slice(0, queryAt);
  }
  return { path: rest, query: query, fragment: fragment };
}

function authorityEnd(text) {
  for (let index = 0; index < text.length; index++) {
    const character = text[index];
    if (character === "/" || character === "?" || character === "#") {
      return index;
    }
  }
  return text.length;
}

function parseURLHost(host, allowEmpty) {
  const value = String(host).toLowerCase();
  if (value === "") {
    if (allowEmpty) {
      return "";
    }
    throw new TypeError("Invalid URL");
  }
  if (value.startsWith("[") && value.endsWith("]") && value.length > 2) {
    return value;
  }
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index);
    if (code <= 0x20 || code >= 0x7f || "\"#/:<>?@[\\]^| ".indexOf(value[index]) !== -1) {
      throw new TypeError("Invalid URL");
    }
  }
  return value;
}

function normalizeURLPort(port, scheme) {
  if (port === "") {
    return "";
  }
  if (!/^[0-9]+$/.test(port)) {
    throw new TypeError("Invalid URL");
  }
  const number = Number(port);
  if (number > 65535) {
    throw new TypeError("Invalid URL");
  }
  const text = String(number);
  return defaultPortForScheme(scheme) === text ? "" : text;
}

function parseHostAndPort(text, scheme) {
  let hostText = text;
  let portText = "";
  if (hostText.startsWith("[")) {
    const close = hostText.indexOf("]");
    if (close === -1) {
      throw new TypeError("Invalid URL");
    }
    const after = hostText.slice(close + 1);
    hostText = hostText.slice(0, close + 1);
    if (after !== "") {
      if (after[0] !== ":") {
        throw new TypeError("Invalid URL");
      }
      portText = after.slice(1);
    }
  } else {
    const firstColon = hostText.indexOf(":");
    if (firstColon !== -1) {
      if (hostText.indexOf(":", firstColon + 1) !== -1) {
        throw new TypeError("Invalid URL");
      }
      portText = hostText.slice(firstColon + 1);
      hostText = hostText.slice(0, firstColon);
    }
  }
  return {
    host: parseURLHost(hostText, scheme === "file"),
    port: normalizeURLPort(portText, scheme),
  };
}

function parseAuthorityInto(authorityText, parts) {
  let hostPort = authorityText;
  const at = hostPort.lastIndexOf("@");
  if (at !== -1) {
    const userInfo = hostPort.slice(0, at);
    hostPort = hostPort.slice(at + 1);
    const colon = userInfo.indexOf(":");
    let username = userInfo;
    let password = "";
    if (colon !== -1) {
      username = userInfo.slice(0, colon);
      password = userInfo.slice(colon + 1);
    }
    parts.username = percentEncodeWith(username, isUserinfoChar);
    parts.password = percentEncodeWith(password, isUserinfoChar);
  }
  const parsed = parseHostAndPort(hostPort, parts.scheme);
  parts.host = parsed.host;
  parts.port = parsed.port;
}

function describePaths(rest, parts) {
  const split = splitQueryFragment(rest);
  parts.query = split.query === null ? null : percentEncodeWith(split.query, isQueryChar);
  parts.fragment = split.fragment === null ? null : percentEncodeWith(split.fragment, isFragmentChar);
  if (!parts.hasAuthority) {
    parts.path = percentEncodeWith(split.path, isPathChar);
    return;
  }
  let rawPath = split.path;
  if (isSpecialScheme(parts.scheme)) {
    rawPath = rawPath.replace(/\\/g, "/");
  }
  parts.path = percentEncodeWith(normalizeURLPath(rawPath), isPathChar);
}

function emptyURLParts() {
  return {
    scheme: "",
    username: "",
    password: "",
    host: "",
    port: "",
    hasAuthority: false,
    path: "",
    query: null,
    fragment: null,
  };
}

function cloneURLParts(parts) {
  return {
    scheme: parts.scheme,
    username: parts.username,
    password: parts.password,
    host: parts.host,
    port: parts.port,
    hasAuthority: parts.hasAuthority,
    path: parts.path,
    query: parts.query,
    fragment: parts.fragment,
  };
}

function parseAbsoluteURL(input) {
  const text = stripURLInput(input);
  const match = /^([A-Za-z][A-Za-z0-9+.\-]*):(.*)$/.exec(text);
  if (match === null) {
    throw new TypeError("Invalid URL");
  }
  const scheme = match[1].toLowerCase();
  let rest = match[2];
  const parts = emptyURLParts();
  parts.scheme = scheme;
  if (scheme === "file") {
    parts.hasAuthority = true;
    if (rest.startsWith("//")) {
      rest = rest.slice(2);
      const end = authorityEnd(rest);
      parseAuthorityInto(rest.slice(0, end), parts);
      rest = rest.slice(end);
    } else if (!rest.startsWith("/")) {
      rest = "/" + rest;
    }
    describePaths(rest, parts);
    if (parts.path === "") {
      parts.path = "/";
    }
    return parts;
  }
  if (rest.startsWith("//")) {
    parts.hasAuthority = true;
    rest = rest.slice(2);
    const end = authorityEnd(rest);
    parseAuthorityInto(rest.slice(0, end), parts);
    rest = rest.slice(end);
    describePaths(rest, parts);
    if (parts.path === "" && isSpecialScheme(scheme)) {
      parts.path = "/";
    }
    return parts;
  }
  if (isSpecialScheme(scheme)) {
    parts.hasAuthority = true;
    rest = rest.replace(/^\/+/, "");
    const end = authorityEnd(rest);
    parseAuthorityInto(rest.slice(0, end), parts);
    rest = rest.slice(end);
    describePaths(rest, parts);
    if (parts.path === "") {
      parts.path = "/";
    }
    return parts;
  }
  parts.hasAuthority = false;
  describePaths(rest, parts);
  return parts;
}

function resolveRelativeURL(text, base) {
  const parts = cloneURLParts(base);
  parts.fragment = null;
  if (text === "") {
    return parts;
  }
  if (text.startsWith("//")) {
    return parseAbsoluteURL(parts.scheme + ":" + text);
  }
  if (text.startsWith("#")) {
    parts.fragment = percentEncodeWith(text.slice(1), isFragmentChar);
    return parts;
  }
  if (text.startsWith("?")) {
    const split = splitQueryFragment(text);
    parts.query = split.query === null ? null : percentEncodeWith(split.query, isQueryChar);
    parts.fragment = split.fragment === null ? null : percentEncodeWith(split.fragment, isFragmentChar);
    return parts;
  }
  if (!parts.hasAuthority) {
    throw new TypeError("Invalid URL");
  }
  const split = splitQueryFragment(text);
  let path = split.path;
  if (isSpecialScheme(parts.scheme)) {
    path = path.replace(/\\/g, "/");
  }
  let combined;
  if (path.startsWith("/")) {
    combined = path;
  } else {
    const slash = parts.path.lastIndexOf("/");
    const directory = slash === -1 ? "/" : parts.path.slice(0, slash + 1);
    combined = directory + path;
  }
  parts.path = percentEncodeWith(normalizeURLPath(combined), isPathChar);
  parts.query = split.query === null ? null : percentEncodeWith(split.query, isQueryChar);
  parts.fragment = split.fragment === null ? null : percentEncodeWith(split.fragment, isFragmentChar);
  return parts;
}

function parseURLLike(input, base) {
  const text = stripURLInput(input);
  if (base !== undefined) {
    let baseParts;
    if (base instanceof URL) {
      baseParts = cloneURLParts(base._parts);
    } else {
      baseParts = parseAbsoluteURL(String(base));
    }
    if (/^[A-Za-z][A-Za-z0-9+.\-]*:/.test(text)) {
      return parseAbsoluteURL(text);
    }
    return resolveRelativeURL(text, baseParts);
  }
  return parseAbsoluteURL(text);
}

function serializeURLParts(parts) {
  let out = parts.scheme + ":";
  if (parts.hasAuthority) {
    out += "//";
    if (parts.username !== "" || parts.password !== "") {
      out += parts.username;
      if (parts.password !== "") {
        out += ":" + parts.password;
      }
      out += "@";
    }
    out += parts.host;
    if (parts.port !== "") {
      out += ":" + parts.port;
    }
  }
  out += parts.path;
  if (parts.query !== null) {
    out += "?" + parts.query;
  }
  if (parts.fragment !== null) {
    out += "#" + parts.fragment;
  }
  return out;
}

class URL {
  constructor(url, base = undefined) {
    this._parts = parseURLLike(url, base);
    this._searchParams = null;
  }

  get href() {
    return serializeURLParts(this._parts);
  }

  set href(value) {
    this._parts = parseAbsoluteURL(String(value));
    this._refreshSearchParams();
  }

  get origin() {
    const scheme = this._parts.scheme;
    if (scheme === "file") {
      return "null";
    }
    if (!isSpecialScheme(scheme)) {
      return "null";
    }
    return scheme + "://" + this._parts.host + (this._parts.port === "" ? "" : ":" + this._parts.port);
  }

  get protocol() {
    return this._parts.scheme + ":";
  }

  set protocol(value) {
    let text = String(value);
    if (text.endsWith(":")) {
      text = text.slice(0, -1);
    }
    if (!/^[A-Za-z][A-Za-z0-9+.\-]*$/.test(text)) {
      return;
    }
    this._parts.scheme = text.toLowerCase();
  }

  get username() {
    return this._parts.username;
  }

  set username(value) {
    if (this._parts.hasAuthority) {
      this._parts.username = percentEncodeWith(String(value), isUserinfoChar);
    }
  }

  get password() {
    return this._parts.password;
  }

  set password(value) {
    if (this._parts.hasAuthority) {
      this._parts.password = percentEncodeWith(String(value), isUserinfoChar);
    }
  }

  get host() {
    return this._parts.port === "" ? this._parts.host : this._parts.host + ":" + this._parts.port;
  }

  set host(value) {
    if (!this._parts.hasAuthority) {
      return;
    }
    try {
      const parsed = parseHostAndPort(String(value), this._parts.scheme);
      this._parts.host = parsed.host;
      this._parts.port = parsed.port;
    } catch (error) {
      // URL setters ignore invalid values.
    }
  }

  get hostname() {
    return this._parts.host;
  }

  set hostname(value) {
    if (!this._parts.hasAuthority) {
      return;
    }
    try {
      this._parts.host = parseURLHost(String(value), this._parts.scheme === "file");
    } catch (error) {
      // URL setters ignore invalid values.
    }
  }

  get port() {
    return this._parts.port;
  }

  set port(value) {
    const text = String(value);
    if (text === "") {
      this._parts.port = "";
      return;
    }
    try {
      this._parts.port = normalizeURLPort(text, this._parts.scheme);
    } catch (error) {
      // URL setters ignore invalid values.
    }
  }

  get pathname() {
    return this._parts.path;
  }

  set pathname(value) {
    if (!this._parts.hasAuthority) {
      this._parts.path = percentEncodeWith(String(value), isPathChar);
      return;
    }
    let text = String(value);
    if (isSpecialScheme(this._parts.scheme)) {
      text = text.replace(/\\/g, "/");
    }
    if (!text.startsWith("/")) {
      text = "/" + text;
    }
    this._parts.path = percentEncodeWith(normalizeURLPath(text), isPathChar);
  }

  get search() {
    return this._parts.query === null || this._parts.query === "" ? "" : "?" + this._parts.query;
  }

  set search(value) {
    const text = String(value);
    if (text === "") {
      this._parts.query = null;
    } else {
      const stripped = text.startsWith("?") ? text.slice(1) : text;
      this._parts.query = stripped === "" ? null : percentEncodeWith(stripped, isQueryChar);
    }
    this._refreshSearchParams();
  }

  get hash() {
    return this._parts.fragment === null || this._parts.fragment === "" ? "" : "#" + this._parts.fragment;
  }

  set hash(value) {
    const text = String(value);
    if (text === "") {
      this._parts.fragment = null;
      return;
    }
    const stripped = text.startsWith("#") ? text.slice(1) : text;
    this._parts.fragment = percentEncodeWith(stripped, isFragmentChar);
  }

  get searchParams() {
    if (this._searchParams === null) {
      const params = new URLSearchParams(this._parts.query === null ? "" : this._parts.query);
      params._setChangeHandler((query) => {
        this._parts.query = query === "" ? null : query;
      });
      this._searchParams = params;
    }
    return this._searchParams;
  }

  _refreshSearchParams() {
    if (this._searchParams !== null) {
      this._searchParams._replaceFromString(this._parts.query === null ? "" : this._parts.query);
    }
  }

  toString() {
    return this.href;
  }

  toJSON() {
    return this.href;
  }

  static canParse(url, base = undefined) {
    try {
      parseURLLike(url, base);
      return true;
    } catch (error) {
      return false;
    }
  }

  static parse(url, base = undefined) {
    try {
      return new URL(url, base);
    } catch (error) {
      return null;
    }
  }
}

// ---------------------------------------------------------------------------
// structuredClone (structured data subset; ArrayBuffer transfer lists detach
// the source buffer and copy its bytes into the clone)
// ---------------------------------------------------------------------------

function isSharedArrayBufferValue(value) {
  return typeof SharedArrayBuffer === "function" && value instanceof SharedArrayBuffer;
}

function cloneStructuredValue(value, seen) {
  const kind = typeof value;
  if (
    value === null ||
    kind === "undefined" ||
    kind === "boolean" ||
    kind === "number" ||
    kind === "string" ||
    kind === "bigint"
  ) {
    return value;
  }
  if (kind === "symbol" || kind === "function") {
    throw webApiError("DataCloneError", "structuredClone: value cannot be cloned");
  }
  if (seen.has(value)) {
    return seen.get(value);
  }
  if (isSharedArrayBufferValue(value)) {
    if (globalThis.__korvid && typeof globalThis.__korvid.sharedBufferRewrap === "function") {
      const out = globalThis.__korvid.sharedBufferRewrap(value);
      seen.set(value, out);
      return out;
    }
    seen.set(value, value);
    return value;
  }
  if (value instanceof Date) {
    const out = new Date(value.getTime());
    seen.set(value, out);
    return out;
  }
  if (value instanceof RegExp) {
    const out = new RegExp(value.source, value.flags);
    out.lastIndex = value.lastIndex;
    seen.set(value, out);
    return out;
  }
  if (value instanceof ArrayBuffer) {
    if (value.detached === true) {
      throw webApiError("DataCloneError", "structuredClone: ArrayBuffer is detached and could not be cloned");
    }
    const out = new ArrayBuffer(value.byteLength);
    new Uint8Array(out).set(new Uint8Array(value));
    seen.set(value, out);
    return out;
  }
  if (ArrayBuffer.isView(value)) {
    if (value.buffer !== null && value.buffer !== undefined && value.buffer.detached === true) {
      throw webApiError("DataCloneError", "structuredClone: ArrayBuffer is detached and could not be cloned");
    }
    const buffer = cloneStructuredValue(value.buffer, seen);
    let out;
    if (value instanceof DataView) {
      out = new DataView(buffer, value.byteOffset, value.byteLength);
    } else {
      const constructor = value.constructor;
      out = new constructor(buffer, value.byteOffset, value.length);
    }
    seen.set(value, out);
    return out;
  }
  if (value instanceof Map) {
    const out = new Map();
    seen.set(value, out);
    value.forEach((entryValue, entryKey) => {
      out.set(cloneStructuredValue(entryKey, seen), cloneStructuredValue(entryValue, seen));
    });
    return out;
  }
  if (value instanceof Set) {
    const out = new Set();
    seen.set(value, out);
    value.forEach((entry) => {
      out.add(cloneStructuredValue(entry, seen));
    });
    return out;
  }
  if (value instanceof Error) {
    const out = new Error(value.message);
    out.name = value.name;
    out.stack = value.stack;
    seen.set(value, out);
    if ("cause" in value) {
      out.cause = cloneStructuredValue(value.cause, seen);
    }
    return out;
  }
  if (Array.isArray(value)) {
    const out = new Array(value.length);
    seen.set(value, out);
    for (let index = 0; index < value.length; index++) {
      if (index in value) {
        out[index] = cloneStructuredValue(value[index], seen);
      }
    }
    return out;
  }
  const out = {};
  seen.set(value, out);
  const keys = Object.keys(value);
  for (let index = 0; index < keys.length; index++) {
    const key = keys[index];
    out[key] = cloneStructuredValue(value[key], seen);
  }
  return out;
}

function structuredClone(value, options = undefined) {
  let transferred = null;
  if (options !== undefined && options !== null) {
    if (typeof options !== "object" && typeof options !== "function") {
      throw new TypeError("structuredClone: options must be an object");
    }
    const transfer = options.transfer;
    if (transfer !== undefined) {
      if (transfer === null || typeof transfer[Symbol.iterator] !== "function") {
        throw new TypeError("structuredClone: transfer must be iterable");
      }
      transferred = [];
      for (const item of transfer) {
        if (item instanceof ArrayBuffer) {
          if (item.detached === true) {
            throw webApiError("DataCloneError", "structuredClone: ArrayBuffer is detached and could not be transferred");
          }
          if (transferred.includes(item)) {
            throw webApiError("DataCloneError", "structuredClone: duplicate ArrayBuffer in transfer list");
          }
          transferred.push(item);
          continue;
        }
        throw webApiError("DataCloneError", "structuredClone: value is not transferable");
      }
    }
  }
  const result = cloneStructuredValue(value, new Map());
  if (transferred !== null) {
    for (const buffer of transferred) {
      buffer.transfer();
    }
  }
  return result;
}

// Structured-clone subset for process/worker IPC frames (tagged JSON).
// Buffers/typed arrays cross as base64; functions and symbols fail with
// DataCloneError. Repeated objects (including cycles) cross as reference
// tags, so shared identity survives the round trip. Kept in the prelude so
// `process.send` works in fork children without importing a Node module.
function encodeIpcClone(value, seen) {
  if (value === undefined) {
    return ["u"];
  }
  if (value === null) {
    return null;
  }
  const type = typeof value;
  if (type === "boolean" || type === "string") {
    return value;
  }
  if (type === "number") {
    if (Number.isFinite(value)) {
      return value;
    }
    if (Number.isNaN(value)) {
      return ["n", "NaN"];
    }
    return ["n", value > 0 ? "Infinity" : "-Infinity"];
  }
  if (type === "bigint") {
    return ["i", value.toString()];
  }
  if (type === "function" || type === "symbol") {
    throw webApiError("DataCloneError", type + " values cannot be cloned");
  }
  if (isSharedArrayBufferValue(value)) {
    throw webApiError("DataCloneError", "SharedArrayBuffer is not supported");
  }
  const existing = seen.get(value);
  if (existing !== undefined) {
    return ["x", existing];
  }
  const id = seen.size;
  seen.set(value, id);
  if (value instanceof Uint8Array) {
    return ["b", encodeBase64(value)];
  }
  if (value instanceof ArrayBuffer) {
    if (value.detached === true) {
      throw webApiError("DataCloneError", "ArrayBuffer is detached and could not be cloned");
    }
    return ["y", encodeBase64(new Uint8Array(value))];
  }
  if (ArrayBuffer.isView(value)) {
    if (isSharedArrayBufferValue(value.buffer)) {
      throw webApiError("DataCloneError", "SharedArrayBuffer is not supported");
    }
    if (value.buffer !== null && value.buffer !== undefined && value.buffer.detached === true) {
      throw webApiError("DataCloneError", "ArrayBuffer is detached and could not be cloned");
    }
    const name =
      value.constructor !== undefined && typeof value.constructor.name === "string"
        ? value.constructor.name
        : "Uint8Array";
    return ["v", name, encodeBase64(new Uint8Array(value.buffer, value.byteOffset, value.byteLength))];
  }
  if (value instanceof Date) {
    return ["d", value.getTime()];
  }
  if (value instanceof RegExp) {
    return ["r", value.source, value.flags];
  }
  if (value instanceof Error) {
    const encoded = ["e", value.name, value.message, typeof value.stack === "string" ? value.stack : ""];
    if ("cause" in value) {
      encoded.push(encodeIpcClone(value.cause, seen));
    }
    return encoded;
  }
  if (Array.isArray(value)) {
    const items = [];
    for (const item of value) {
      items.push(encodeIpcClone(item, seen));
    }
    return ["a", items];
  }
  if (value instanceof Map) {
    const entries = [];
    for (const [key, item] of value) {
      entries.push([encodeIpcClone(key, seen), encodeIpcClone(item, seen)]);
    }
    return ["m", entries];
  }
  if (value instanceof Set) {
    const items = [];
    for (const item of value) {
      items.push(encodeIpcClone(item, seen));
    }
    return ["s", items];
  }
  const entries = [];
  for (const key of Object.keys(value)) {
    entries.push([key, encodeIpcClone(value[key], seen)]);
  }
  return ["o", entries];
}

const IPC_TYPED_ARRAYS = {
  Int8Array: typeof Int8Array === "function" ? Int8Array : undefined,
  Uint8Array: typeof Uint8Array === "function" ? Uint8Array : undefined,
  Uint8ClampedArray: typeof Uint8ClampedArray === "function" ? Uint8ClampedArray : undefined,
  Int16Array: typeof Int16Array === "function" ? Int16Array : undefined,
  Uint16Array: typeof Uint16Array === "function" ? Uint16Array : undefined,
  Int32Array: typeof Int32Array === "function" ? Int32Array : undefined,
  Uint32Array: typeof Uint32Array === "function" ? Uint32Array : undefined,
  Float32Array: typeof Float32Array === "function" ? Float32Array : undefined,
  Float64Array: typeof Float64Array === "function" ? Float64Array : undefined,
  BigInt64Array: typeof BigInt64Array === "function" ? BigInt64Array : undefined,
  BigUint64Array: typeof BigUint64Array === "function" ? BigUint64Array : undefined,
  DataView: typeof DataView === "function" ? DataView : undefined,
};

function decodeIpcClone(encoded, nodes = []) {
  if (encoded === null) {
    return null;
  }
  if (!Array.isArray(encoded)) {
    return encoded;
  }
  const tag = encoded[0];
  if (tag === "u") {
    return undefined;
  }
  if (tag === "n") {
    return encoded[1] === "NaN" ? NaN : encoded[1] === "Infinity" ? Infinity : -Infinity;
  }
  if (tag === "i") {
    return BigInt(encoded[1]);
  }
  if (tag === "x") {
    return nodes[encoded[1]];
  }
  if (tag === "b") {
    const bytes = decodeBase64(encoded[1]);
    nodes.push(bytes);
    return bytes;
  }
  if (tag === "y") {
    const bytes = decodeBase64(encoded[1]);
    const buffer = new ArrayBuffer(bytes.length);
    new Uint8Array(buffer).set(bytes);
    nodes.push(buffer);
    return buffer;
  }
  if (tag === "v") {
    const bytes = decodeBase64(encoded[2]);
    const Constructor = IPC_TYPED_ARRAYS[encoded[1]];
    let view = bytes;
    if (typeof Constructor === "function") {
      const buffer = new ArrayBuffer(bytes.length);
      new Uint8Array(buffer).set(bytes);
      view = new Constructor(buffer);
    }
    nodes.push(view);
    return view;
  }
  if (tag === "d") {
    const date = new Date(encoded[1]);
    nodes.push(date);
    return date;
  }
  if (tag === "r") {
    const regexp = new RegExp(encoded[1], encoded[2]);
    nodes.push(regexp);
    return regexp;
  }
  if (tag === "e") {
    const error = new Error(encoded[2]);
    error.name = encoded[1] || "Error";
    nodes.push(error);
    if (typeof encoded[3] === "string" && encoded[3].length > 0) {
      try {
        error.stack = encoded[3];
      } catch (ignored) {
        void ignored;
      }
    }
    if (encoded.length > 4) {
      error.cause = decodeIpcClone(encoded[4], nodes);
    }
    return error;
  }
  if (tag === "a") {
    const items = [];
    nodes.push(items);
    for (const item of encoded[1]) {
      items.push(decodeIpcClone(item, nodes));
    }
    return items;
  }
  if (tag === "m") {
    const map = new Map();
    nodes.push(map);
    for (const entry of encoded[1]) {
      map.set(decodeIpcClone(entry[0], nodes), decodeIpcClone(entry[1], nodes));
    }
    return map;
  }
  if (tag === "s") {
    const set = new Set();
    nodes.push(set);
    for (const item of encoded[1]) {
      set.add(decodeIpcClone(item, nodes));
    }
    return set;
  }
  if (tag === "o") {
    const object = {};
    nodes.push(object);
    for (const entry of encoded[1]) {
      object[entry[0]] = decodeIpcClone(entry[1], nodes);
    }
    return object;
  }
  throw webApiError("DataCloneError", "unsupported clone tag `" + String(tag) + "`");
}

globalThis.__korvid_clone_encode = function (value, transfers = undefined) {
  if (transfers !== undefined && transfers !== null && transfers.length > 0) {
    throw webApiError("DataCloneError", "IPC transfer lists are not supported");
  }
  return encodeIpcClone(value, new Map());
};
globalThis.__korvid_clone_decode = function (encoded) {
  return decodeIpcClone(encoded, []);
};

// ---------------------------------------------------------------------------
// DOM events and AbortController (EventTarget/Event/CustomEvent)
// ---------------------------------------------------------------------------

class Event {
  constructor(type, eventInit = undefined) {
    if (arguments.length < 1) {
      throw new TypeError("Event: 1 argument required, but only 0 present");
    }
    let bubbles = false;
    let cancelable = false;
    let composed = false;
    if (eventInit !== undefined && eventInit !== null) {
      if (typeof eventInit !== "object" && typeof eventInit !== "function") {
        throw new TypeError("Event: eventInit must be an object");
      }
      bubbles = Boolean(eventInit.bubbles);
      cancelable = Boolean(eventInit.cancelable);
      composed = Boolean(eventInit.composed);
    }
    this._type = String(type);
    this._bubbles = bubbles;
    this._cancelable = cancelable;
    this._composed = composed;
    this._target = null;
    this._currentTarget = null;
    this._eventPhase = 0;
    this._defaultPrevented = false;
    this._stopPropagation = false;
    this._stopImmediatePropagation = false;
    this._dispatching = false;
    this._timeStamp = Date.now();
  }

  get type() {
    return this._type;
  }

  get bubbles() {
    return this._bubbles;
  }

  get cancelable() {
    return this._cancelable;
  }

  get composed() {
    return this._composed;
  }

  get target() {
    return this._target;
  }

  get currentTarget() {
    return this._currentTarget;
  }

  get eventPhase() {
    return this._eventPhase;
  }

  get defaultPrevented() {
    return this._defaultPrevented;
  }

  get isTrusted() {
    return false;
  }

  get timeStamp() {
    return this._timeStamp;
  }

  get cancelBubble() {
    return this._stopPropagation;
  }

  set cancelBubble(value) {
    if (value) {
      this._stopPropagation = true;
    }
  }

  get returnValue() {
    return !this._defaultPrevented;
  }

  set returnValue(value) {
    if (!value) {
      this.preventDefault();
    }
  }

  preventDefault() {
    if (this._cancelable) {
      this._defaultPrevented = true;
    }
  }

  stopPropagation() {
    this._stopPropagation = true;
  }

  stopImmediatePropagation() {
    this._stopPropagation = true;
    this._stopImmediatePropagation = true;
  }

  composedPath() {
    return this._target === null ? [] : [this._target];
  }

  initEvent(type, bubbles = false, cancelable = false) {
    if (this._dispatching) {
      return;
    }
    this._type = String(type);
    this._bubbles = Boolean(bubbles);
    this._cancelable = Boolean(cancelable);
    this._defaultPrevented = false;
  }
}

Event.NONE = 0;
Event.CAPTURING_PHASE = 1;
Event.AT_TARGET = 2;
Event.BUBBLING_PHASE = 3;
Event.prototype.NONE = 0;
Event.prototype.CAPTURING_PHASE = 1;
Event.prototype.AT_TARGET = 2;
Event.prototype.BUBBLING_PHASE = 3;

class CustomEvent extends Event {
  constructor(type, eventInit = undefined) {
    if (arguments.length < 1) {
      throw new TypeError("CustomEvent: 1 argument required, but only 0 present");
    }
    let detail = null;
    if (eventInit !== undefined && eventInit !== null) {
      if (typeof eventInit !== "object" && typeof eventInit !== "function") {
        throw new TypeError("CustomEvent: eventInit must be an object");
      }
      if ("detail" in eventInit) {
        detail = eventInit.detail;
      }
    }
    super(type, eventInit);
    this._detail = detail;
  }

  get detail() {
    return this._detail;
  }

  initCustomEvent(type, bubbles = false, cancelable = false, detail = null) {
    if (this._dispatching) {
      return;
    }
    this.initEvent(type, bubbles, cancelable);
    this._detail = detail;
  }
}

function listenerRecord(type, callback, options) {
  let capture = false;
  let once = false;
  let signal = null;
  if (typeof options === "boolean") {
    capture = options;
  } else if (options !== undefined && options !== null) {
    if (typeof options !== "object" && typeof options !== "function") {
      throw new TypeError("EventTarget: listener options must be an object or boolean");
    }
    capture = Boolean(options.capture);
    once = Boolean(options.once);
    signal = options.signal === undefined ? null : options.signal;
  }
  return { type: String(type), callback: callback, capture: capture, once: once, signal: signal, removed: false };
}

function normalizeListenerCallback(callback) {
  if (callback === null || callback === undefined) {
    return null;
  }
  if (typeof callback === "function") {
    return callback;
  }
  if (typeof callback === "object" && typeof callback.handleEvent === "function") {
    return callback;
  }
  return null;
}

class EventTarget {
  constructor() {
    this._listeners = [];
  }

  addEventListener(type, callback, options = undefined) {
    const normalized = normalizeListenerCallback(callback);
    if (normalized === null) {
      return;
    }
    const record = listenerRecord(type, normalized, options);
    if (record.signal !== null && record.signal !== undefined && record.signal.aborted) {
      return;
    }
    for (let index = 0; index < this._listeners.length; index++) {
      const existing = this._listeners[index];
      if (existing.type === record.type && existing.callback === record.callback && existing.capture === record.capture) {
        return;
      }
    }
    this._listeners.push(record);
    if (record.signal !== null && record.signal !== undefined && typeof record.signal.addEventListener === "function") {
      const listeners = this._listeners;
      record.signal.addEventListener(
        "abort",
        function () {
          record.removed = true;
          const index = listeners.indexOf(record);
          if (index !== -1) {
            listeners.splice(index, 1);
          }
        },
        { once: true },
      );
    }
  }

  removeEventListener(type, callback, options = undefined) {
    const normalized = normalizeListenerCallback(callback);
    if (normalized === null) {
      return;
    }
    const record = listenerRecord(type, normalized, options);
    for (let index = 0; index < this._listeners.length; index++) {
      const existing = this._listeners[index];
      if (existing.type === record.type && existing.callback === record.callback && existing.capture === record.capture) {
        existing.removed = true;
        this._listeners.splice(index, 1);
        return;
      }
    }
  }

  dispatchEvent(event) {
    if (!(event instanceof Event)) {
      throw new TypeError("EventTarget.dispatchEvent: argument is not an Event");
    }
    if (event._dispatching) {
      throw webApiError("InvalidStateError", "EventTarget.dispatchEvent: event is already being dispatched");
    }
    event._dispatching = true;
    event._target = this;
    event._currentTarget = this;
    event._eventPhase = Event.AT_TARGET;
    event._stopPropagation = false;
    event._stopImmediatePropagation = false;
    const snapshot = this._listeners.slice();
    for (let index = 0; index < snapshot.length; index++) {
      const record = snapshot[index];
      if (record.removed || record.type !== event.type) {
        continue;
      }
      if (record.once) {
        record.removed = true;
        const live = this._listeners.indexOf(record);
        if (live !== -1) {
          this._listeners.splice(live, 1);
        }
      }
      try {
        if (typeof record.callback === "function") {
          record.callback.call(this, event);
        } else {
          record.callback.handleEvent(event);
        }
      } catch (error) {
        if (typeof console !== "undefined" && console !== null && typeof console.error === "function") {
          console.error(error);
        }
      }
      if (event._stopImmediatePropagation) {
        break;
      }
    }
    event._eventPhase = 0;
    event._currentTarget = null;
    event._dispatching = false;
    return !event.defaultPrevented;
  }
}

const ABORT_SIGNAL_TOKEN = {};

function abortError(name, message) {
  return webApiError(name, message);
}

class AbortSignal extends EventTarget {
  constructor(token) {
    super();
    if (token !== ABORT_SIGNAL_TOKEN) {
      throw new TypeError("Illegal constructor");
    }
    this._aborted = false;
    this._reason = undefined;
    this._onabort = null;
  }

  get aborted() {
    return this._aborted;
  }

  get reason() {
    return this._reason;
  }

  get onabort() {
    return this._onabort;
  }

  set onabort(callback) {
    if (this._onabort !== null) {
      this.removeEventListener("abort", this._onabort);
    }
    this._onabort = typeof callback === "function" ? callback : null;
    if (this._onabort !== null) {
      this.addEventListener("abort", this._onabort);
    }
  }

  throwIfAborted() {
    if (this._aborted) {
      throw this._reason;
    }
  }

  _abort(reason) {
    if (this._aborted) {
      return;
    }
    this._aborted = true;
    this._reason = reason;
    this.dispatchEvent(new Event("abort"));
  }

  static abort(reason = undefined) {
    const signal = new AbortSignal(ABORT_SIGNAL_TOKEN);
    signal._aborted = true;
    signal._reason =
      reason === undefined ? abortError("AbortError", "signal is aborted without reason") : reason;
    return signal;
  }

  static timeout(milliseconds) {
    const controller = new AbortController();
    const delay = Number(milliseconds);
    setTimeout(function () {
      controller.abort(abortError("TimeoutError", "signal timed out"));
    }, delay >= 0 ? delay : 0);
    return controller.signal;
  }
}

class AbortController {
  constructor() {
    this._signal = new AbortSignal(ABORT_SIGNAL_TOKEN);
  }

  get signal() {
    return this._signal;
  }

  abort(reason = undefined) {
    if (this._signal.aborted) {
      return;
    }
    this._signal._abort(
      reason === undefined ? abortError("AbortError", "signal is aborted without reason") : reason,
    );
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

// ---------------------------------------------------------------------------
// Host-backed web APIs (animation frames and clipboard)
// ---------------------------------------------------------------------------

let nextAnimationFrameId = 1;
const animationFrameCallbacks = new Map();
let animationFramePending = false;

function requestAnimationFrame(callback) {
  if (typeof callback !== "function") {
    throw new TypeError("korvid: requestAnimationFrame expects a function");
  }
  const id = nextAnimationFrameId++;
  animationFrameCallbacks.set(id, callback);
  if (!animationFramePending) {
    animationFramePending = true;
    try {
      bridge().requestFrame();
    } catch (error) {
      animationFramePending = false;
      animationFrameCallbacks.delete(id);
      throw error;
    }
  }
  return id;
}

function cancelAnimationFrame(id) {
  animationFrameCallbacks.delete(id);
}

function runAnimationFrame(timestamp) {
  animationFramePending = false;
  // Snapshot the ids so callbacks registered during this frame run next frame,
  // and look each callback up at invocation time so a cancel takes effect.
  const ids = Array.from(animationFrameCallbacks.keys());
  for (const id of ids) {
    const callback = animationFrameCallbacks.get(id);
    if (callback === undefined) {
      continue;
    }
    animationFrameCallbacks.delete(id);
    try {
      callback(timestamp);
    } catch (error) {
      console.error("korvid: error in requestAnimationFrame callback: " + errorText(error));
    }
  }
}

// ---------------------------------------------------------------------------
// ResizeObserver (layout sizes of Korvid host nodes/refs)
// ---------------------------------------------------------------------------

const resizeObservers = new Set();
let resizeFrame = null;

function isResizeTarget(target) {
  return (
    target !== null &&
    typeof target === "object" &&
    (typeof target.getBoundingClientRect === "function" ||
      (typeof target.windowId === "number" && typeof target.elementId === "string"))
  );
}

function resizeRect(target) {
  let x = 0;
  let y = 0;
  let width = 0;
  let height = 0;
  if (typeof target.getBoundingClientRect === "function") {
    const rect = target.getBoundingClientRect();
    if (rect !== null && typeof rect === "object") {
      x = typeof rect.x === "number" ? rect.x : typeof rect.left === "number" ? rect.left : 0;
      y = typeof rect.y === "number" ? rect.y : typeof rect.top === "number" ? rect.top : 0;
      width = typeof rect.width === "number" ? rect.width : 0;
      height = typeof rect.height === "number" ? rect.height : 0;
    }
  } else {
    const bounds = elementBoundsFor(target.windowId, target.elementId);
    if (bounds !== null && bounds !== undefined && typeof bounds === "object") {
      x = bounds.origin.x;
      y = bounds.origin.y;
      width = bounds.size.width;
      height = bounds.size.height;
    }
  }
  return { x: x, y: y, width: width, height: height };
}

function resizeObserverEntry(target, rect) {
  const right = rect.x + rect.width;
  const bottom = rect.y + rect.height;
  const size = { inlineSize: rect.width, blockSize: rect.height };
  return {
    target: target,
    contentRect: {
      x: rect.x,
      y: rect.y,
      width: rect.width,
      height: rect.height,
      top: rect.y,
      right: right,
      bottom: bottom,
      left: rect.x,
    },
    borderBoxSize: [{ inlineSize: rect.width, blockSize: rect.height }],
    contentBoxSize: [{ inlineSize: rect.width, blockSize: rect.height }],
    devicePixelContentBoxSize: [{ inlineSize: size.inlineSize, blockSize: size.blockSize }],
  };
}

function scheduleResizeFrame() {
  if (resizeFrame !== null || resizeObservers.size === 0) {
    return;
  }
  resizeFrame = requestAnimationFrame(() => {
    resizeFrame = null;
    for (const observer of Array.from(resizeObservers)) {
      observer.__deliver();
    }
    if (resizeObservers.size > 0) {
      scheduleResizeFrame();
    }
  });
}

class ResizeObserver {
  constructor(callback) {
    if (typeof callback !== "function") {
      throw new TypeError("korvid: ResizeObserver expects a callback function");
    }
    this.__callback = callback;
    this.__targets = new Map();
  }

  observe(target) {
    if (!isResizeTarget(target)) {
      throw new TypeError("korvid: ResizeObserver.observe expects a Korvid host node or ref");
    }
    this.__targets.set(target, null);
    resizeObservers.add(this);
    scheduleResizeFrame();
  }

  unobserve(target) {
    this.__targets.delete(target);
    if (this.__targets.size === 0) {
      resizeObservers.delete(this);
    }
  }

  disconnect() {
    this.__targets.clear();
    resizeObservers.delete(this);
  }

  __deliver() {
    const entries = [];
    for (const [target, previous] of Array.from(this.__targets)) {
      if (!this.__targets.has(target)) {
        continue;
      }
      const rect = resizeRect(target);
      if (previous === null || previous.width !== rect.width || previous.height !== rect.height) {
        this.__targets.set(target, { width: rect.width, height: rect.height });
        entries.push(resizeObserverEntry(target, rect));
      }
    }
    if (entries.length === 0) {
      return;
    }
    try {
      this.__callback(entries, this);
    } catch (error) {
      console.error("korvid: ResizeObserver callback failed: " + errorText(error));
    }
  }
}

// ---------------------------------------------------------------------------
// Web Storage (capability-gated host store, ADR 020)
// ---------------------------------------------------------------------------

const storageToken = {};

function storageString(value, label) {
  if (typeof value === "symbol") {
    throw new TypeError("korvid: " + label + " expects a string, got a symbol");
  }
  return String(value);
}

class Storage {
  constructor(token, area) {
    if (token !== storageToken) {
      throw new TypeError("korvid: Storage is not constructable");
    }
    Object.defineProperty(this, "__area", { value: area, enumerable: false });
  }

  get length() {
    return JSON.parse(bridge().storageKeys(this.__area)).length;
  }

  key(index) {
    const keys = JSON.parse(bridge().storageKeys(this.__area));
    const position = Math.trunc(Number(index));
    if (!Number.isFinite(position) || position < 0 || position >= keys.length) {
      return null;
    }
    return keys[position];
  }

  getItem(key) {
    return bridge().storageGet(this.__area, storageString(key, "Storage.getItem"));
  }

  setItem(key, value) {
    bridge().storageSet(
      this.__area,
      storageString(key, "Storage.setItem key"),
      storageString(value, "Storage.setItem value"),
    );
  }

  removeItem(key) {
    bridge().storageRemove(this.__area, storageString(key, "Storage.removeItem"));
  }

  clear() {
    bridge().storageClear(this.__area);
  }
}

const localStorageObject = new Storage(storageToken, "local");
const sessionStorageObject = new Storage(storageToken, "session");

// ---------------------------------------------------------------------------
// fetch / Headers / Request / Response (ADR 021)
// ---------------------------------------------------------------------------

const pendingFetches = new Map();
const REDIRECT_MODES = ["follow", "error", "manual"];
const FORBIDDEN_FETCH_METHODS = ["CONNECT", "TRACE", "TRACK"];
const STANDARD_FETCH_METHODS = ["GET", "HEAD", "POST", "PUT", "DELETE", "PATCH", "OPTIONS"];
const HEADER_NAME_PATTERN = /^[!#$%&'*+\-.^_`|~0-9a-zA-Z]+$/;

function headerString(value, label) {
  if (typeof value === "symbol") {
    throw new TypeError("korvid: " + label + " expects a string, got a symbol");
  }
  return String(value);
}

function headerNameText(name) {
  const text = headerString(name, "Headers name").toLowerCase();
  if (!HEADER_NAME_PATTERN.test(text)) {
    throw new TypeError("korvid: invalid header name `" + text + "`");
  }
  return text;
}

function headerValueText(value) {
  const text = headerString(value, "Headers value").replace(/^[ \t]+|[ \t]+$/g, "");
  if (text.indexOf("\r") >= 0 || text.indexOf("\n") >= 0 || text.indexOf("\0") >= 0) {
    throw new TypeError("korvid: invalid header value");
  }
  return text;
}

class Headers {
  constructor(init = undefined) {
    this.__values = new Map();
    if (init === undefined || init === null) {
      return;
    }
    if (init instanceof Headers) {
      for (const [name, list] of init.__values) {
        this.__values.set(name, list.slice());
      }
      return;
    }
    if (typeof init === "object" && typeof init[Symbol.iterator] === "function") {
      for (const pair of init) {
        if (pair === null || typeof pair !== "object" || pair.length !== 2) {
          throw new TypeError("korvid: Headers pairs must have two entries");
        }
        this.append(pair[0], pair[1]);
      }
      return;
    }
    if (typeof init === "object") {
      for (const name of Object.keys(init)) {
        this.append(name, init[name]);
      }
      return;
    }
    throw new TypeError("korvid: Headers init must be an object, Headers or pairs");
  }

  append(name, value) {
    const key = headerNameText(name);
    const text = headerValueText(value);
    const list = this.__values.get(key);
    if (list === undefined) {
      this.__values.set(key, [text]);
    } else {
      list.push(text);
    }
  }

  delete(name) {
    this.__values.delete(headerNameText(name));
  }

  get(name) {
    const list = this.__values.get(headerNameText(name));
    return list === undefined ? null : list.join(", ");
  }

  getSetCookie() {
    const list = this.__values.get("set-cookie");
    return list === undefined ? [] : list.slice();
  }

  has(name) {
    return this.__values.has(headerNameText(name));
  }

  set(name, value) {
    this.__values.set(headerNameText(name), [headerValueText(value)]);
  }

  forEach(callback, thisArg = undefined) {
    if (typeof callback !== "function") {
      throw new TypeError("korvid: Headers.forEach expects a function");
    }
    for (const [name, value] of this.entries()) {
      callback.call(thisArg, value, name, this);
    }
  }

  entries() {
    const output = [];
    for (const [name, list] of this.__values) {
      output.push([name, list.join(", ")]);
    }
    return output[Symbol.iterator]();
  }

  keys() {
    const output = [];
    for (const name of this.__values.keys()) {
      output.push(name);
    }
    return output[Symbol.iterator]();
  }

  values() {
    const output = [];
    for (const list of this.__values.values()) {
      output.push(list.join(", "));
    }
    return output[Symbol.iterator]();
  }
}

Object.defineProperty(Headers.prototype, Symbol.iterator, {
  value: Headers.prototype.entries,
  writable: true,
  configurable: true,
});

function serializeHeaders(headers) {
  const pairs = [];
  for (const [name, list] of headers.__values) {
    for (const value of list) {
      pairs.push([name, value]);
    }
  }
  return pairs;
}

function fetchUrl(input, label) {
  if (input instanceof URL) {
    return input.href;
  }
  if (typeof input === "string") {
    return new URL(input).href;
  }
  throw new TypeError("korvid: " + label + " URL must be a string or URL");
}

function fetchBodyBytes(body, label) {
  if (body === null || body === undefined) {
    return { present: false, bytes: null, contentType: null };
  }
  if (typeof body === "string") {
    return {
      present: true,
      bytes: new TextEncoder().encode(body),
      contentType: "text/plain;charset=UTF-8",
    };
  }
  if (body instanceof URLSearchParams) {
    return {
      present: true,
      bytes: new TextEncoder().encode(body.toString()),
      contentType: "application/x-www-form-urlencoded;charset=UTF-8",
    };
  }
  if (body instanceof ArrayBuffer) {
    return { present: true, bytes: new Uint8Array(body), contentType: null };
  }
  if (ArrayBuffer.isView(body)) {
    return {
      present: true,
      bytes: new Uint8Array(new Uint8Array(body.buffer, body.byteOffset, body.byteLength)),
      contentType: null,
    };
  }
  throw new TypeError(
    "korvid: " + label + " body must be a string, URLSearchParams, ArrayBuffer or ArrayBufferView",
  );
}

class Request {
  constructor(input, init = undefined) {
    let base = null;
    let url;
    if (input instanceof Request) {
      base = input;
      url = input.__url;
    } else {
      url = fetchUrl(input, "Request");
    }
    const options = init === undefined || init === null ? {} : init;
    if (typeof options !== "object") {
      throw new TypeError("korvid: Request init must be an object");
    }
    let method = options.method !== undefined ? options.method : base !== null ? base.__method : "GET";
    if (typeof method !== "string") {
      throw new TypeError("korvid: Request method must be a string");
    }
    const upper = method.toUpperCase();
    method = STANDARD_FETCH_METHODS.includes(upper) ? upper : method;
    if (!HEADER_NAME_PATTERN.test(method)) {
      throw new TypeError("korvid: invalid HTTP method `" + method + "`");
    }
    if (FORBIDDEN_FETCH_METHODS.includes(method.toUpperCase())) {
      throw new TypeError("korvid: HTTP method `" + method + "` is not allowed");
    }
    let headers = new Headers(base !== null ? base.__headers : undefined);
    if (options.headers !== undefined) {
      headers = new Headers(options.headers);
    }
    let bodyState = {
      present: base !== null && base.__body !== null,
      bytes: base !== null && base.__body !== null ? new Uint8Array(base.__body) : null,
      contentType: null,
    };
    if (options.body !== undefined) {
      bodyState = fetchBodyBytes(options.body, "Request");
      if (bodyState.present && bodyState.contentType !== null && !headers.has("content-type")) {
        headers.set("content-type", bodyState.contentType);
      }
    }
    if ((method === "GET" || method === "HEAD") && bodyState.present) {
      throw new TypeError("korvid: a GET or HEAD request must not have a body");
    }
    let signal = base !== null ? base.__signal : null;
    if (options.signal !== undefined) {
      if (options.signal !== null && !(options.signal instanceof AbortSignal)) {
        throw new TypeError("korvid: Request signal must be an AbortSignal");
      }
      signal = options.signal;
    }
    let redirect = base !== null ? base.__redirect : "follow";
    if (options.redirect !== undefined) {
      if (!REDIRECT_MODES.includes(options.redirect)) {
        throw new TypeError("korvid: unsupported redirect mode `" + options.redirect + "`");
      }
      redirect = options.redirect;
    }
    this.__url = url;
    this.__method = method;
    this.__headers = headers;
    this.__body = bodyState.present ? bodyState.bytes : null;
    this.__signal = signal;
    this.__redirect = redirect;
    this.__bodyUsed = false;
  }

  get url() {
    return this.__url;
  }

  get method() {
    return this.__method;
  }

  get headers() {
    return this.__headers;
  }

  get body() {
    return this.__body === null ? null : new Uint8Array(this.__body);
  }

  get signal() {
    return this.__signal;
  }

  get redirect() {
    return this.__redirect;
  }

  get bodyUsed() {
    return this.__bodyUsed;
  }

  clone() {
    if (this.__bodyUsed) {
      throw new TypeError("korvid: Request body already used");
    }
    const copy = new Request(this.__url, {
      method: this.__method,
      headers: this.__headers,
      signal: this.__signal,
      redirect: this.__redirect,
    });
    copy.__body = this.__body === null ? null : new Uint8Array(this.__body);
    return copy;
  }
}

function createResponse(status, statusText, headerPairs, bodyBytes, url, redirected) {
  const response = Object.create(Response.prototype);
  response.__status = status;
  response.__statusText = statusText;
  response.__headers = new Headers(headerPairs);
  response.__body = bodyBytes === null ? null : new Uint8Array(bodyBytes);
  response.__url = url;
  response.__redirected = redirected;
  response.__type = "basic";
  response.__bodyUsed = false;
  return response;
}

class Response {
  constructor(body = null, init = undefined) {
    const options = init === undefined || init === null ? {} : init;
    if (typeof options !== "object") {
      throw new TypeError("korvid: Response init must be an object");
    }
    let status = options.status === undefined ? 200 : Number(options.status);
    if (!Number.isInteger(status) || status < 200 || status > 599) {
      throw new RangeError("korvid: Response status must be an integer between 200 and 599");
    }
    const statusText = options.statusText === undefined ? "" : headerString(options.statusText, "Response statusText");
    if (statusText.indexOf("\r") >= 0 || statusText.indexOf("\n") >= 0) {
      throw new TypeError("korvid: invalid Response statusText");
    }
    let bodyBytes = null;
    if (body !== null && body !== undefined) {
      bodyBytes = fetchBodyBytes(body, "Response").bytes;
    }
    const response = createResponse(status, statusText, options.headers, bodyBytes, "", false);
    this.__status = response.__status;
    this.__statusText = response.__statusText;
    this.__headers = response.__headers;
    this.__body = response.__body;
    this.__url = response.__url;
    this.__redirected = response.__redirected;
    this.__type = response.__type;
    this.__bodyUsed = response.__bodyUsed;
  }

  get status() {
    return this.__status;
  }

  get statusText() {
    return this.__statusText;
  }

  get ok() {
    return this.__status >= 200 && this.__status < 300;
  }

  get url() {
    return this.__url;
  }

  get redirected() {
    return this.__redirected;
  }

  get type() {
    return this.__type;
  }

  get headers() {
    return this.__headers;
  }

  get body() {
    return null;
  }

  get bodyUsed() {
    return this.__bodyUsed;
  }

  __consume() {
    if (this.__bodyUsed) {
      throw new TypeError("korvid: Response body already used");
    }
    this.__bodyUsed = true;
    return this.__body === null ? new Uint8Array(0) : this.__body;
  }

  text() {
    try {
      return Promise.resolve(new TextDecoder().decode(this.__consume()));
    } catch (error) {
      return Promise.reject(error);
    }
  }

  json() {
    try {
      return Promise.resolve(JSON.parse(new TextDecoder().decode(this.__consume())));
    } catch (error) {
      return Promise.reject(error);
    }
  }

  arrayBuffer() {
    try {
      const bytes = this.__consume();
      return Promise.resolve(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
    } catch (error) {
      return Promise.reject(error);
    }
  }

  bytes() {
    try {
      return Promise.resolve(new Uint8Array(this.__consume()));
    } catch (error) {
      return Promise.reject(error);
    }
  }

  clone() {
    if (this.__bodyUsed) {
      throw new TypeError("korvid: Response body already used");
    }
    return createResponse(
      this.__status,
      this.__statusText,
      serializeHeaders(this.__headers),
      this.__body === null ? null : new Uint8Array(this.__body),
      this.__url,
      this.__redirected,
    );
  }
}

function abortReason(signal) {
  if (signal !== null && signal.reason !== undefined) {
    return signal.reason;
  }
  return abortError("AbortError", "fetch aborted");
}

function fetch(input, init = undefined) {
  let request;
  try {
    request = new Request(input, init);
  } catch (error) {
    return Promise.reject(error);
  }
  const signal = request.__signal;
  if (signal !== null && signal.aborted) {
    return Promise.reject(abortReason(signal));
  }
  let payload;
  try {
    payload = JSON.stringify({
      method: request.__method,
      url: request.__url,
      headers: serializeHeaders(request.__headers),
      body: request.__body === null ? "" : encodeBase64(request.__body),
      redirect: request.__redirect,
    });
  } catch (error) {
    return Promise.reject(error);
  }
  let id;
  try {
    id = bridge().fetchStart(payload);
  } catch (error) {
    if (error !== null && typeof error === "object" && error.korvidBuildTime === true) {
      throw error;
    }
    return Promise.reject(error);
  }
  if (request.__body !== null) {
    request.__bodyUsed = true;
  }
  return new Promise((resolve, reject) => {
    const entry = { resolve: resolve, reject: reject, signal: signal, abortListener: null };
    pendingFetches.set(id, entry);
    if (signal !== null) {
      entry.abortListener = function () {
        if (!pendingFetches.has(id)) {
          return;
        }
        pendingFetches.delete(id);
        try {
          bridge().fetchAbort(id);
        } catch (error) {
          // The host may already have settled or forgotten the request.
        }
        reject(abortReason(signal));
      };
      signal.addEventListener("abort", entry.abortListener, { once: true });
    }
  });
}

// The version and platform tokens are substituted by `prelude_source()` from
// the korvid crate (`HOST_VERSION`/`NAVIGATOR_PLATFORM`) so the prelude is
// host-free during build-time module evaluation (ADR 017) and the values are
// identical at build time and at runtime.
const navigatorObject = {
  userAgent: "Korvid/__KORVID_PRELUDE_VERSION__",
  platform: "__KORVID_PRELUDE_PLATFORM__",
  language: "en-US",
  languages: ["en-US"],
  maxTouchPoints: 0,
  clipboard: {
    readText() {
      try {
        const text = app.clipboard.readText();
        return Promise.resolve(text === null ? "" : text);
      } catch (error) {
        return Promise.reject(error);
      }
    },
    writeText(text) {
      try {
        if (typeof text === "symbol") {
          throw new TypeError("korvid: navigator.clipboard.writeText expects a string");
        }
        app.clipboard.writeText(String(text));
        return Promise.resolve();
      } catch (error) {
        return Promise.reject(error);
      }
    },
  },
};

// ---------------------------------------------------------------------------
// WebSocket (WHATWG client over node:http's upgrade socket)
// ---------------------------------------------------------------------------

const WEBSOCKET_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const WEBSOCKET_MAX_FRAME = 64 * 1024 * 1024;

function utf8EncodeBytes(text) {
  return new TextEncoder().encode(String(text));
}

function utf8DecodeBytes(bytes) {
  return new TextDecoder().decode(bytes);
}

function asciiEncodeBytes(text) {
  const bytes = new Uint8Array(text.length);
  for (let index = 0; index < text.length; index++) {
    bytes[index] = text.charCodeAt(index) & 0xff;
  }
  return bytes;
}

function randomBytes(count) {
  return decodeBase64(bridge().cryptoRandomBytes(count));
}

function concatByteArrays(first, second) {
  if (first.length === 0) {
    return second;
  }
  if (second.length === 0) {
    return first;
  }
  const out = new Uint8Array(first.length + second.length);
  out.set(first, 0);
  out.set(second, first.length);
  return out;
}

function concatByteList(parts, total) {
  if (parts.length === 1) {
    return parts[0];
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (let index = 0; index < parts.length; index++) {
    out.set(parts[index], offset);
    offset += parts[index].length;
  }
  return out;
}

function applyMask(payload, mask) {
  const out = new Uint8Array(payload.length);
  for (let index = 0; index < payload.length; index++) {
    out[index] = payload[index] ^ mask[index & 3];
  }
  return out;
}

function sha1Bytes(input) {
  const bytes = input instanceof Uint8Array ? input : new Uint8Array(input);
  const bitLength = bytes.length * 8;
  const paddedLength = (((bytes.length + 8) >> 6) + 1) << 6;
  const data = new Uint8Array(paddedLength);
  data.set(bytes, 0);
  data[bytes.length] = 0x80;
  const highBits = Math.floor(bitLength / 0x100000000);
  const lowBits = bitLength >>> 0;
  data[paddedLength - 8] = (highBits >>> 24) & 0xff;
  data[paddedLength - 7] = (highBits >>> 16) & 0xff;
  data[paddedLength - 6] = (highBits >>> 8) & 0xff;
  data[paddedLength - 5] = highBits & 0xff;
  data[paddedLength - 4] = (lowBits >>> 24) & 0xff;
  data[paddedLength - 3] = (lowBits >>> 16) & 0xff;
  data[paddedLength - 2] = (lowBits >>> 8) & 0xff;
  data[paddedLength - 1] = lowBits & 0xff;
  let h0 = 0x67452301;
  let h1 = 0xefcdab89;
  let h2 = 0x98badcfe;
  let h3 = 0x10325476;
  let h4 = 0xc3d2e1f0;
  const words = new Uint32Array(80);
  for (let offset = 0; offset < paddedLength; offset += 64) {
    for (let index = 0; index < 16; index++) {
      const at = offset + index * 4;
      words[index] = ((data[at] << 24) | (data[at + 1] << 16) | (data[at + 2] << 8) | data[at + 3]) >>> 0;
    }
    for (let index = 16; index < 80; index++) {
      const value = words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16];
      words[index] = ((value << 1) | (value >>> 31)) >>> 0;
    }
    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    for (let index = 0; index < 80; index++) {
      let mix;
      let constant;
      if (index < 20) {
        mix = (b & c) | (~b & d);
        constant = 0x5a827999;
      } else if (index < 40) {
        mix = b ^ c ^ d;
        constant = 0x6ed9eba1;
      } else if (index < 60) {
        mix = (b & c) | (b & d) | (c & d);
        constant = 0x8f1bbcdc;
      } else {
        mix = b ^ c ^ d;
        constant = 0xca62c1d6;
      }
      const temp = ((((a << 5) | (a >>> 27)) >>> 0) + mix + e + constant + words[index]) >>> 0;
      e = d;
      d = c;
      c = ((b << 30) | (b >>> 2)) >>> 0;
      b = a;
      a = temp;
    }
    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
  }
  const digest = new Uint8Array(20);
  const values = [h0, h1, h2, h3, h4];
  for (let index = 0; index < 5; index++) {
    digest[index * 4] = (values[index] >>> 24) & 0xff;
    digest[index * 4 + 1] = (values[index] >>> 16) & 0xff;
    digest[index * 4 + 2] = (values[index] >>> 8) & 0xff;
    digest[index * 4 + 3] = values[index] & 0xff;
  }
  return digest;
}

function encodeWebSocketFrame(opcode, payload) {
  const length = payload.length;
  const mask = randomBytes(4);
  let header;
  if (length < 126) {
    header = new Uint8Array([0x80 | opcode, 0x80 | length]);
  } else if (length <= 0xffff) {
    header = new Uint8Array([0x80 | opcode, 0x80 | 126, (length >> 8) & 0xff, length & 0xff]);
  } else {
    const high = Math.floor(length / 0x100000000);
    const low = length >>> 0;
    header = new Uint8Array([
      0x80 | opcode,
      0x80 | 127,
      (high >>> 24) & 0xff,
      (high >>> 16) & 0xff,
      (high >>> 8) & 0xff,
      high & 0xff,
      (low >>> 24) & 0xff,
      (low >>> 16) & 0xff,
      (low >>> 8) & 0xff,
      low & 0xff,
    ]);
  }
  const frame = new Uint8Array(header.length + 4 + length);
  frame.set(header, 0);
  frame.set(mask, header.length);
  for (let index = 0; index < length; index++) {
    frame[header.length + 4 + index] = payload[index] ^ mask[index & 3];
  }
  return frame;
}

function webSocketClosePayload(code, reason) {
  const reasonBytes = reason === "" ? new Uint8Array(0) : utf8EncodeBytes(reason);
  if (code === undefined || code === null || code === 0) {
    return new Uint8Array(0);
  }
  const payload = new Uint8Array(2 + reasonBytes.length);
  payload[0] = (code >> 8) & 0xff;
  payload[1] = code & 0xff;
  payload.set(reasonBytes, 2);
  return payload;
}

class MessageEvent extends Event {
  constructor(type, eventInit = undefined) {
    if (arguments.length < 1) {
      throw new TypeError("MessageEvent: 1 argument required, but only 0 present");
    }
    super(type, eventInit);
    let data = null;
    let origin = "";
    let lastEventId = "";
    if (eventInit !== undefined && eventInit !== null) {
      if ("data" in eventInit) {
        data = eventInit.data;
      }
      if (typeof eventInit.origin === "string") {
        origin = eventInit.origin;
      }
      if (typeof eventInit.lastEventId === "string") {
        lastEventId = eventInit.lastEventId;
      }
    }
    this._data = data;
    this._origin = origin;
    this._lastEventId = lastEventId;
    this._ports = [];
  }

  get data() {
    return this._data;
  }

  get origin() {
    return this._origin;
  }

  get lastEventId() {
    return this._lastEventId;
  }

  get ports() {
    return this._ports;
  }
}

class CloseEvent extends Event {
  constructor(type, eventInit = undefined) {
    if (arguments.length < 1) {
      throw new TypeError("CloseEvent: 1 argument required, but only 0 present");
    }
    super(type, eventInit);
    let wasClean = false;
    let code = 0;
    let reason = "";
    if (eventInit !== undefined && eventInit !== null) {
      wasClean = Boolean(eventInit.wasClean);
      if (eventInit.code !== undefined && eventInit.code !== null) {
        code = Number(eventInit.code) || 0;
      }
      if (eventInit.reason !== undefined && eventInit.reason !== null) {
        reason = String(eventInit.reason);
      }
    }
    this._wasClean = wasClean;
    this._code = code;
    this._reason = reason;
  }

  get wasClean() {
    return this._wasClean;
  }

  get code() {
    return this._code;
  }

  get reason() {
    return this._reason;
  }
}

class WebSocket extends EventTarget {
  constructor(url, protocols = undefined) {
    super();
    if (arguments.length < 1) {
      throw new TypeError("WebSocket: 1 argument required, but only 0 present");
    }
    const parsed = new URL(String(url));
    const scheme = parsed.protocol.toLowerCase();
    let secure;
    if (scheme === "ws:" || scheme === "http:") {
      secure = false;
    } else if (scheme === "wss:" || scheme === "https:") {
      secure = true;
    } else {
      throw webApiError("SyntaxError", "WebSocket: unsupported URL scheme `" + scheme + "`");
    }
    let requested = [];
    if (protocols !== undefined && protocols !== null) {
      if (typeof protocols === "string") {
        requested = [protocols];
      } else if (typeof protocols === "object" && typeof protocols.length === "number") {
        requested = [];
        for (let index = 0; index < protocols.length; index++) {
          requested.push(String(protocols[index]));
        }
      } else {
        throw new TypeError("WebSocket: protocols must be a string or a sequence of strings");
      }
      const seen = new Set();
      for (let index = 0; index < requested.length; index++) {
        const protocol = requested[index];
        if (protocol.length === 0 || !/^[!#$%&'*+\-.^_`|~0-9A-Za-z]+$/.test(protocol)) {
          throw webApiError("SyntaxError", "WebSocket: invalid subprotocol `" + protocol + "`");
        }
        if (seen.has(protocol)) {
          throw webApiError("SyntaxError", "WebSocket: duplicate subprotocol `" + protocol + "`");
        }
        seen.add(protocol);
      }
    }
    this._url = parsed.href;
    this._protocols = requested;
    this._origin = scheme === "ws:" || scheme === "wss:"
      ? (secure ? "https:" : "http:") + "//" + parsed.host
      : parsed.origin;
    this._readyState = WebSocket.CONNECTING;
    this._protocol = "";
    this._extensions = "";
    this._binaryType = "blob";
    this._bufferedAmount = 0;
    this._buffer = new Uint8Array(0);
    this._fragmentOpcode = 0;
    this._fragments = [];
    this._fragmentLength = 0;
    this._socket = null;
    this._request = null;
    this._receivedClose = false;
    this._sentClose = false;
    this._closeEmitted = false;
    this._closeCode = 1006;
    this._closeReason = "";
    this._wasClean = false;
    this._onopen = null;
    this._onerror = null;
    this._onmessage = null;
    this._onclose = null;
    this._connect(parsed, secure);
  }

  get url() {
    return this._url;
  }

  get readyState() {
    return this._readyState;
  }

  get protocol() {
    return this._protocol;
  }

  get extensions() {
    return this._extensions;
  }

  get bufferedAmount() {
    return this._bufferedAmount;
  }

  get binaryType() {
    return this._binaryType;
  }

  set binaryType(value) {
    const text = String(value);
    if (text === "blob" || text === "arraybuffer") {
      this._binaryType = text;
    }
  }

  get onopen() {
    return this._onopen;
  }

  set onopen(value) {
    this._onopen = typeof value === "function" ? value : null;
  }

  get onerror() {
    return this._onerror;
  }

  set onerror(value) {
    this._onerror = typeof value === "function" ? value : null;
  }

  get onmessage() {
    return this._onmessage;
  }

  set onmessage(value) {
    this._onmessage = typeof value === "function" ? value : null;
  }

  get onclose() {
    return this._onclose;
  }

  set onclose(value) {
    this._onclose = typeof value === "function" ? value : null;
  }

  send(data) {
    if (arguments.length < 1) {
      throw new TypeError("WebSocket.send: 1 argument required, but only 0 present");
    }
    if (this._readyState === WebSocket.CONNECTING) {
      throw webApiError("InvalidStateError", "WebSocket.send: still connecting");
    }
    if (this._readyState !== WebSocket.OPEN) {
      return;
    }
    if (typeof data === "string") {
      this._sendFrame(1, utf8EncodeBytes(data));
      return;
    }
    if (data instanceof ArrayBuffer) {
      this._sendFrame(2, new Uint8Array(data.slice(0)));
      return;
    }
    if (ArrayBuffer.isView(data)) {
      this._sendFrame(2, new Uint8Array(data.buffer, data.byteOffset, data.byteLength).slice());
      return;
    }
    if (data !== null && typeof data === "object" && typeof data.arrayBuffer === "function") {
      data.arrayBuffer().then((buffer) => {
        if (this._readyState === WebSocket.OPEN) {
          this._sendFrame(2, new Uint8Array(buffer));
        }
      });
      return;
    }
    throw new TypeError("WebSocket.send: unsupported data type");
  }

  close(code = undefined, reason = undefined) {
    if (this._readyState === WebSocket.CLOSING || this._readyState === WebSocket.CLOSED) {
      return;
    }
    let closeCode = 1000;
    if (code !== undefined) {
      const value = Number(code);
      if (value !== 1000 && !(value >= 3000 && value <= 4999)) {
        throw webApiError("InvalidAccessError", "WebSocket.close: invalid close code " + String(code));
      }
      closeCode = value;
    }
    let closeReason = "";
    if (reason !== undefined) {
      closeReason = String(reason);
      if (utf8EncodeBytes(closeReason).length > 123) {
        throw webApiError("SyntaxError", "WebSocket.close: reason is longer than 123 bytes");
      }
    }
    if (this._readyState === WebSocket.CONNECTING) {
      if (this._request !== null) {
        try {
          this._request.destroy();
        } catch (ignored) {
          void ignored;
        }
      }
      this._failConnect(new Error("WebSocket is closed before the connection is established"));
      return;
    }
    this._sentClose = true;
    this._closeCode = closeCode;
    this._closeReason = closeReason;
    this._writeFrame(8, webSocketClosePayload(closeCode, closeReason));
    this._readyState = WebSocket.CLOSING;
  }

  _connect(parsed, secure) {
    const key = bridge().cryptoRandomBytes(16);
    const headers = {
      Connection: "Upgrade",
      Upgrade: "websocket",
      "Sec-WebSocket-Key": key,
      "Sec-WebSocket-Version": "13",
    };
    if (this._protocols.length > 0) {
      headers["Sec-WebSocket-Protocol"] = this._protocols.join(", ");
    }
    const options = {
      host: parsed.hostname,
      port: parsed.port === "" ? (secure ? 443 : 80) : Number(parsed.port),
      path: (parsed.pathname || "/") + parsed.search,
      headers: headers,
      method: "GET",
    };
    let request;
    try {
      request = secure ? https.request(options) : http.request(options);
    } catch (error) {
      this._failConnect(error instanceof Error ? error : new Error(String(error)));
      return;
    }
    this._request = request;
    request.on("upgrade", (response, socket, head) => {
      this._onUpgrade(response, socket, head, key);
    });
    request.on("response", (response) => {
      const status = response.statusCode;
      this._failConnect(new Error("WebSocket: server responded with HTTP " + status));
      try {
        request.destroy();
      } catch (ignored) {
        void ignored;
      }
    });
    request.on("error", (error) => {
      this._failConnect(error instanceof Error ? error : new Error(String(error)));
    });
    request.end();
  }

  _onUpgrade(response, socket, head, key) {
    if (this._readyState !== WebSocket.CONNECTING) {
      if (!socket.destroyed) {
        socket.destroy();
      }
      return;
    }
    const accept = String(response.headers["sec-websocket-accept"] || "").trim();
    const upgrade = String(response.headers["upgrade"] || "").toLowerCase();
    const expected = encodeBase64(sha1Bytes(asciiEncodeBytes(key + WEBSOCKET_GUID)));
    if (response.statusCode !== 101 || upgrade !== "websocket" || accept !== expected) {
      if (!socket.destroyed) {
        socket.destroy();
      }
      this._failConnect(new Error("WebSocket: invalid upgrade response"));
      return;
    }
    const selected = response.headers["sec-websocket-protocol"];
    if (selected !== undefined) {
      const chosen = String(selected).trim();
      if (!this._protocols.includes(chosen)) {
        if (!socket.destroyed) {
          socket.destroy();
        }
        this._failConnect(new Error("WebSocket: server selected an unrequested subprotocol"));
        return;
      }
      this._protocol = chosen;
    }
    this._extensions = String(response.headers["sec-websocket-extensions"] || "");
    this._socket = socket;
    this._readyState = WebSocket.OPEN;
    this._emit("open", new Event("open"));
    if (this._readyState === WebSocket.CLOSED) {
      if (!socket.destroyed) {
        socket.destroy();
      }
      return;
    }
    socket.on("data", (chunk) => this._onData(chunk));
    socket.on("end", () => this._onSocketEnd());
    socket.on("close", () => this._onSocketClose());
    socket.on("error", (error) => this._onSocketError(error));
    if (head !== undefined && head !== null && head.length > 0) {
      this._onData(head);
    }
  }

  _failConnect(error) {
    if (this._closeEmitted || this._readyState === WebSocket.CLOSED) {
      return;
    }
    this._socket = null;
    if (this._request !== null) {
      try {
        this._request.destroy();
      } catch (ignored) {
        void ignored;
      }
      this._request = null;
    }
    this._emitError(error);
    this._emitClose(false, 1006, "");
  }

  _emitError(error) {
    if (this._closeEmitted) {
      return;
    }
    const event = new Event("error");
    event.error = error;
    this._emit("error", event);
  }

  _emitClose(wasClean, code, reason) {
    if (this._closeEmitted) {
      return;
    }
    this._closeEmitted = true;
    this._readyState = WebSocket.CLOSED;
    this._emit("close", new CloseEvent("close", { wasClean: wasClean, code: code, reason: reason }));
  }

  _emit(type, event) {
    const handler = this["_on" + type];
    if (typeof handler === "function") {
      try {
        handler.call(this, event);
      } catch (error) {
        if (typeof console !== "undefined" && console !== null && typeof console.error === "function") {
          console.error(error);
        }
      }
    }
    this.dispatchEvent(event);
  }

  _sendFrame(opcode, payload) {
    if (opcode === 1 || opcode === 2) {
      this._bufferedAmount += payload.length;
      const bytes = payload.length;
      this._writeFrame(opcode, payload, () => {
        this._bufferedAmount -= bytes;
        if (this._bufferedAmount < 0) {
          this._bufferedAmount = 0;
        }
      });
      return;
    }
    this._writeFrame(opcode, payload);
  }

  _writeFrame(opcode, payload, callback = undefined) {
    const socket = this._socket;
    if (socket === null || socket.destroyed) {
      if (typeof callback === "function") {
        callback();
      }
      return;
    }
    const frame = encodeWebSocketFrame(opcode, payload);
    try {
      socket.write(frame, (error) => {
        void error;
        if (typeof callback === "function") {
          callback();
        }
      });
    } catch (error) {
      if (typeof callback === "function") {
        callback();
      }
      this._emitError(error instanceof Error ? error : new Error(String(error)));
    }
  }

  _onData(chunk) {
    if (this._readyState === WebSocket.CLOSED) {
      return;
    }
    const bytes = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
    this._buffer = concatByteArrays(this._buffer, bytes);
    this._drainFrames();
  }

  _drainFrames() {
    while (this._readyState !== WebSocket.CLOSED) {
      const buffer = this._buffer;
      if (buffer.length < 2) {
        return;
      }
      const first = buffer[0];
      const second = buffer[1];
      const fin = (first & 0x80) !== 0;
      if ((first & 0x70) !== 0) {
        this._protocolError("reserved frame bits are set");
        return;
      }
      const opcode = first & 0x0f;
      const masked = (second & 0x80) !== 0;
      let length = second & 0x7f;
      let offset = 2;
      if (length === 126) {
        if (buffer.length < 4) {
          return;
        }
        length = (buffer[2] << 8) | buffer[3];
        offset = 4;
      } else if (length === 127) {
        if (buffer.length < 10) {
          return;
        }
        const high =
          ((buffer[2] << 24) | (buffer[3] << 16) | (buffer[4] << 8) | buffer[5]) >>> 0;
        const low =
          ((buffer[6] << 24) | (buffer[7] << 16) | (buffer[8] << 8) | buffer[9]) >>> 0;
        if (high !== 0 || low > 0x7fffffff || low > WEBSOCKET_MAX_FRAME) {
          this._protocolError("frame is too large");
          return;
        }
        length = low;
        offset = 10;
      }
      if (length > WEBSOCKET_MAX_FRAME) {
        this._protocolError("frame is too large");
        return;
      }
      let mask = null;
      if (masked) {
        if (buffer.length < offset + 4) {
          return;
        }
        mask = buffer.subarray(offset, offset + 4);
        offset += 4;
      }
      if (buffer.length < offset + length) {
        return;
      }
      let payload = buffer.subarray(offset, offset + length);
      if (mask !== null) {
        payload = applyMask(payload, mask);
      }
      this._buffer = buffer.subarray(offset + length);
      this._handleFrame(fin, opcode, payload);
    }
  }

  _handleFrame(fin, opcode, payload) {
    if (opcode >= 8) {
      if (!fin || payload.length > 125) {
        this._protocolError("invalid control frame");
        return;
      }
      if (opcode === 9) {
        this._writeFrame(10, payload);
        return;
      }
      if (opcode === 10) {
        return;
      }
      if (opcode === 8) {
        this._handleCloseFrame(payload);
        return;
      }
      this._protocolError("unknown control frame");
      return;
    }
    if (opcode === 0) {
      if (this._fragmentOpcode === 0) {
        this._protocolError("unexpected continuation frame");
        return;
      }
      this._fragments.push(payload);
      this._fragmentLength += payload.length;
      if (!fin) {
        return;
      }
      if (this._fragmentLength > WEBSOCKET_MAX_FRAME) {
        this._protocolError("message is too large");
        return;
      }
      const assembled = concatByteList(this._fragments, this._fragmentLength);
      const messageOpcode = this._fragmentOpcode;
      this._fragments = [];
      this._fragmentLength = 0;
      this._fragmentOpcode = 0;
      this._deliverMessage(messageOpcode, assembled);
      return;
    }
    if (opcode === 1 || opcode === 2) {
      if (this._fragmentOpcode !== 0) {
        this._protocolError("unexpected data frame while a message is fragmented");
        return;
      }
      if (fin) {
        this._deliverMessage(opcode, payload);
        return;
      }
      this._fragmentOpcode = opcode;
      this._fragments = [payload];
      this._fragmentLength = payload.length;
      return;
    }
    this._protocolError("unknown opcode");
  }

  _handleCloseFrame(payload) {
    if (payload.length === 1) {
      this._protocolError("invalid close payload");
      return;
    }
    let code = 1005;
    let reason = "";
    if (payload.length >= 2) {
      code = (payload[0] << 8) | payload[1];
      reason = utf8DecodeBytes(payload.subarray(2));
    }
    this._receivedClose = true;
    this._wasClean = true;
    this._closeCode = code;
    this._closeReason = reason;
    if (!this._sentClose) {
      this._sentClose = true;
      this._writeFrame(8, code === 1005 ? new Uint8Array(0) : webSocketClosePayload(code, ""));
    }
    this._readyState = WebSocket.CLOSING;
    if (this._socket !== null && !this._socket.destroyed) {
      this._socket.end();
    }
  }

  _deliverMessage(opcode, payload) {
    if (this._readyState === WebSocket.CLOSED) {
      return;
    }
    let data;
    if (opcode === 1) {
      data = utf8DecodeBytes(payload);
    } else if (this._binaryType === "blob" && typeof globalThis.Blob === "function") {
      data = new globalThis.Blob([payload]);
    } else {
      data = payload.buffer.slice(payload.byteOffset, payload.byteOffset + payload.byteLength);
    }
    this._emit(
      "message",
      new MessageEvent("message", { data: data, origin: this._origin }),
    );
  }

  _protocolError(message) {
    this._emitError(new Error("WebSocket: " + message));
    if (!this._sentClose) {
      this._sentClose = true;
      this._writeFrame(8, webSocketClosePayload(1002, ""));
    }
    this._readyState = WebSocket.CLOSING;
    if (this._socket !== null && !this._socket.destroyed) {
      this._socket.destroy();
    }
  }

  _onSocketEnd() {
    // The peer half-closed; wait for the socket close event to finish.
  }

  _onSocketClose() {
    if (this._closeEmitted) {
      return;
    }
    if (!this._receivedClose) {
      this._emitError(new Error("WebSocket: connection closed abnormally"));
    }
    const wasClean = this._wasClean;
    this._emitClose(wasClean, wasClean ? this._closeCode : 1006, wasClean ? this._closeReason : "");
  }

  _onSocketError(error) {
    if (this._closeEmitted) {
      return;
    }
    this._emitError(error instanceof Error ? error : new Error(String(error)));
  }
}

WebSocket.CONNECTING = 0;
WebSocket.OPEN = 1;
WebSocket.CLOSING = 2;
WebSocket.CLOSED = 3;
WebSocket.prototype.CONNECTING = 0;
WebSocket.prototype.OPEN = 1;
WebSocket.prototype.CLOSING = 2;
WebSocket.prototype.CLOSED = 3;

// ---------------------------------------------------------------------------
// EventSource (text/event-stream client over node:http)
// ---------------------------------------------------------------------------

const EVENTSOURCE_DEFAULT_RETRY_MS = 3000;

function clearEventSourceTimer(handle) {
  if (handle !== null && handle !== undefined && typeof globalThis.clearTimeout === "function") {
    globalThis.clearTimeout(handle);
  }
  return null;
}

class EventSource extends EventTarget {
  constructor(url, options = undefined) {
    super();
    if (arguments.length < 1) {
      throw new TypeError("EventSource: 1 argument required, but only 0 present");
    }
    const parsed = new URL(String(url));
    const scheme = parsed.protocol.toLowerCase();
    if (scheme !== "http:" && scheme !== "https:") {
      throw webApiError("SyntaxError", "EventSource: unsupported URL scheme `" + scheme + "`");
    }
    this._url = parsed.href;
    this._secure = scheme === "https:";
    this._host = parsed.hostname;
    this._port = parsed.port === "" ? (this._secure ? 443 : 80) : Number(parsed.port);
    this._path = (parsed.pathname || "/") + parsed.search;
    this._origin = parsed.origin;
    this._withCredentials =
      options !== undefined && options !== null && Boolean(options.withCredentials);
    this._readyState = EventSource.CONNECTING;
    this._request = null;
    this._timer = null;
    this._retry = EVENTSOURCE_DEFAULT_RETRY_MS;
    this._lastEventId = "";
    this._onopen = null;
    this._onmessage = null;
    this._onerror = null;
    this._connect();
  }

  get url() {
    return this._url;
  }

  get readyState() {
    return this._readyState;
  }

  get withCredentials() {
    return this._withCredentials;
  }

  get onopen() {
    return this._onopen;
  }

  set onopen(value) {
    this._onopen = typeof value === "function" ? value : null;
  }

  get onmessage() {
    return this._onmessage;
  }

  set onmessage(value) {
    this._onmessage = typeof value === "function" ? value : null;
  }

  get onerror() {
    return this._onerror;
  }

  set onerror(value) {
    this._onerror = typeof value === "function" ? value : null;
  }

  close() {
    if (this._readyState === EventSource.CLOSED) {
      return;
    }
    this._readyState = EventSource.CLOSED;
    this._timer = clearEventSourceTimer(this._timer);
    const request = this._request;
    this._request = null;
    if (request !== null) {
      try {
        request.destroy();
      } catch (ignored) {
        void ignored;
      }
    }
  }

  _connect() {
    if (this._readyState === EventSource.CLOSED) {
      return;
    }
    const headers = {
      Accept: "text/event-stream",
      "Cache-Control": "no-cache",
    };
    if (this._lastEventId !== "") {
      headers["Last-Event-ID"] = this._lastEventId;
    }
    const options = {
      host: this._host,
      port: this._port,
      path: this._path,
      method: "GET",
      headers: headers,
    };
    let request;
    try {
      request = this._secure ? https.request(options) : http.request(options);
    } catch (error) {
      this._fail();
      return;
    }
    this._request = request;
    request.on("response", (response) => {
      if (this._request !== request) {
        return;
      }
      const contentType = String(response.headers["content-type"] || "").toLowerCase();
      if (response.statusCode !== 200 || !contentType.startsWith("text/event-stream")) {
        this._fail();
        return;
      }
      this._readyState = EventSource.OPEN;
      this._emit("open", new Event("open"));
      if (this._request !== request) {
        return;
      }
      this._consume(response, request);
    });
    request.on("error", () => {
      if (this._request !== request) {
        return;
      }
      this._handleDisconnect();
    });
    request.end();
  }

  _consume(response, request) {
    const decoder = new TextDecoder();
    let lineBuffer = "";
    let dataLines = [];
    let eventType = "";
    const dispatch = () => {
      if (dataLines.length === 0) {
        eventType = "";
        return;
      }
      const data = dataLines.join("\n");
      const type = eventType === "" ? "message" : eventType;
      const lastEventId = this._lastEventId;
      dataLines = [];
      eventType = "";
      if (this._readyState === EventSource.CLOSED) {
        return;
      }
      this._emit(
        type,
        new MessageEvent(type, { data: data, origin: this._origin, lastEventId: lastEventId }),
      );
    };
    const processLine = (line) => {
      if (line === "") {
        dispatch();
        return;
      }
      if (line.startsWith(":")) {
        return;
      }
      const colon = line.indexOf(":");
      let field = line;
      let value = "";
      if (colon !== -1) {
        field = line.slice(0, colon);
        value = line.slice(colon + 1);
        if (value.startsWith(" ")) {
          value = value.slice(1);
        }
      }
      if (field === "event") {
        eventType = value;
      } else if (field === "data") {
        dataLines.push(value);
      } else if (field === "id") {
        if (!value.includes("\u0000")) {
          this._lastEventId = value;
        }
      } else if (field === "retry") {
        if (/^[0-9]+$/.test(value)) {
          this._retry = Number.parseInt(value, 10);
        }
      }
    };
    const feed = (text) => {
      lineBuffer += text;
      while (this._readyState !== EventSource.CLOSED) {
        let index = -1;
        let skip = 1;
        for (let position = 0; position < lineBuffer.length; position++) {
          const character = lineBuffer[position];
          if (character === "\n") {
            index = position;
            break;
          }
          if (character === "\r") {
            if (position + 1 >= lineBuffer.length) {
              return;
            }
            index = position;
            skip = lineBuffer[position + 1] === "\n" ? 2 : 1;
            break;
          }
        }
        if (index === -1) {
          return;
        }
        const line = lineBuffer.slice(0, index);
        lineBuffer = lineBuffer.slice(index + skip);
        processLine(line);
      }
    };
    response.on("data", (chunk) => {
      if (this._request !== request) {
        return;
      }
      feed(decoder.decode(chunk, { stream: true }));
    });
    response.on("end", () => {
      if (this._request !== request) {
        return;
      }
      feed(decoder.decode());
      this._handleDisconnect();
    });
    response.on("error", () => {
      if (this._request !== request) {
        return;
      }
      this._handleDisconnect();
    });
  }

  _handleDisconnect() {
    if (this._readyState === EventSource.CLOSED) {
      return;
    }
    this._request = null;
    this._timer = clearEventSourceTimer(this._timer);
    this._readyState = EventSource.CONNECTING;
    this._emit("error", new Event("error"));
    if (this._readyState === EventSource.CLOSED) {
      return;
    }
    this._timer = globalThis.setTimeout(() => {
      this._timer = null;
      if (this._readyState === EventSource.CONNECTING) {
        this._connect();
      }
    }, this._retry);
  }

  _fail() {
    if (this._readyState === EventSource.CLOSED) {
      return;
    }
    this._timer = clearEventSourceTimer(this._timer);
    const request = this._request;
    this._request = null;
    if (request !== null) {
      try {
        request.destroy();
      } catch (ignored) {
        void ignored;
      }
    }
    this._readyState = EventSource.CLOSED;
    this._emit("error", new Event("error"));
  }

  _emit(type, event) {
    let handler = null;
    if (type === "open") {
      handler = this._onopen;
    } else if (type === "message") {
      handler = this._onmessage;
    } else if (type === "error") {
      handler = this._onerror;
    }
    if (typeof handler === "function") {
      try {
        handler.call(this, event);
      } catch (error) {
        if (typeof console !== "undefined" && console !== null && typeof console.error === "function") {
          console.error(error);
        }
      }
    }
    this.dispatchEvent(event);
  }
}

EventSource.CONNECTING = 0;
EventSource.OPEN = 1;
EventSource.CLOSED = 2;
EventSource.prototype.CONNECTING = 0;
EventSource.prototype.OPEN = 1;
EventSource.prototype.CLOSED = 2;

// ---------------------------------------------------------------------------
// Web Crypto (getRandomValues, randomUUID, and the subtle subset packages use:
// digest plus HMAC generate/import/export/sign/verify)
// ---------------------------------------------------------------------------

const CRYPTO_RANDOM_MAX_BYTES = 65536;

// The Web Crypto hashes this host can compute, with their HMAC block size in
// bytes (the bridge's `cryptoHash` serves the same four).
const SUBTLE_HASH_BLOCKS = {
  "SHA-1": 64,
  "SHA-256": 64,
  "SHA-384": 128,
  "SHA-512": 128,
};

const SUBTLE_KEY_USAGES = [
  "encrypt",
  "decrypt",
  "sign",
  "verify",
  "deriveKey",
  "deriveBits",
  "wrapKey",
  "unwrapKey",
];
const SUBTLE_HMAC_USAGES = ["sign", "verify"];

function cryptoIsIntegerTypedArray(value) {
  if (!ArrayBuffer.isView(value) || value instanceof DataView) {
    return false;
  }
  if (
    value instanceof Int8Array ||
    value instanceof Uint8Array ||
    value instanceof Uint8ClampedArray ||
    value instanceof Int16Array ||
    value instanceof Uint16Array ||
    value instanceof Int32Array ||
    value instanceof Uint32Array
  ) {
    return true;
  }
  return (
    (typeof BigInt64Array === "function" && value instanceof BigInt64Array) ||
    (typeof BigUint64Array === "function" && value instanceof BigUint64Array)
  );
}

function cryptoGetRandomValues(array) {
  if (!cryptoIsIntegerTypedArray(array)) {
    throw new TypeError("crypto.getRandomValues: argument must be an integer TypedArray");
  }
  const byteLength = array.byteLength;
  if (byteLength > CRYPTO_RANDOM_MAX_BYTES) {
    throw webApiError(
      "QuotaExceededError",
      "crypto.getRandomValues: the array exceeds 65536 bytes",
    );
  }
  if (byteLength > 0) {
    new Uint8Array(array.buffer, array.byteOffset, byteLength).set(randomBytes(byteLength));
  }
  return array;
}

function cryptoRandomUUID() {
  const bytes = randomBytes(16);
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  let hex = "";
  for (let index = 0; index < 16; index++) {
    hex += (bytes[index] + 0x100).toString(16).slice(1);
  }
  return (
    hex.slice(0, 8) +
    "-" +
    hex.slice(8, 12) +
    "-" +
    hex.slice(12, 16) +
    "-" +
    hex.slice(16, 20) +
    "-" +
    hex.slice(20)
  );
}

function subtleAlgorithmName(algorithm, what) {
  if (typeof algorithm === "string") {
    return algorithm.toUpperCase();
  }
  if (
    algorithm !== null &&
    typeof algorithm === "object" &&
    typeof algorithm.name === "string"
  ) {
    return algorithm.name.toUpperCase();
  }
  throw new TypeError(what + ": algorithm must be a string or an object with a name");
}

function subtleHashName(algorithm, what) {
  const name = subtleAlgorithmName(algorithm, what);
  if (!Object.prototype.hasOwnProperty.call(SUBTLE_HASH_BLOCKS, name)) {
    throw webApiError("NotSupportedError", what + ": unsupported hash `" + name + "`");
  }
  return name;
}

// Normalize an HMAC algorithm `{ name: "HMAC", hash }`. `requireHash` is false
// for sign/verify (the hash comes from the key), true for key generation and
// import. Returns the normalized hash name, or null when not required.
function subtleHmacHash(algorithm, what, requireHash) {
  let hashAlgorithm = null;
  if (typeof algorithm === "string") {
    if (algorithm.toUpperCase() !== "HMAC") {
      throw webApiError("NotSupportedError", what + ": unsupported algorithm `" + algorithm + "`");
    }
  } else if (
    algorithm !== null &&
    typeof algorithm === "object" &&
    typeof algorithm.name === "string"
  ) {
    const name = algorithm.name.toUpperCase();
    if (name !== "HMAC") {
      throw webApiError("NotSupportedError", what + ": unsupported algorithm `" + name + "`");
    }
    if (algorithm.hash !== undefined && algorithm.hash !== null) {
      hashAlgorithm = algorithm.hash;
    }
  } else {
    throw new TypeError(what + ": algorithm must be a string or an object with a name");
  }
  if (hashAlgorithm !== null) {
    return subtleHashName(hashAlgorithm, what);
  }
  if (requireHash) {
    throw new TypeError(what + ": HMAC requires a hash algorithm");
  }
  return null;
}

function subtleUsages(usages, allowed, what) {
  if (!Array.isArray(usages)) {
    throw new TypeError(what + ": keyUsages must be an array");
  }
  const out = [];
  for (const usage of usages) {
    if (typeof usage !== "string" || SUBTLE_KEY_USAGES.indexOf(usage) < 0) {
      throw new TypeError(what + ": `" + String(usage) + "` is not a key usage");
    }
    if (allowed.indexOf(usage) < 0) {
      throw webApiError("SyntaxError", what + ": the key does not support the `" + usage + "` usage");
    }
    if (out.indexOf(usage) >= 0) {
      throw webApiError("SyntaxError", what + ": duplicate key usage `" + usage + "`");
    }
    out.push(usage);
  }
  if (out.length === 0) {
    throw webApiError("SyntaxError", what + ": usages cannot be empty");
  }
  return out;
}

function subtleHashBytes(hashName, bytes) {
  return decodeBase64(bridge().cryptoHash(hashName, encodeBase64(bytes)));
}

function subtleArrayBuffer(bytes) {
  const copy = new Uint8Array(bytes.length);
  copy.set(bytes);
  return copy.buffer;
}

// A BufferSource argument as a byte view (the caller must not mutate it
// through this view; the copying entry points use `subtleCopyBytes`).
function subtleInputBytes(value, what) {
  if (value instanceof ArrayBuffer) {
    return new Uint8Array(value);
  }
  if (ArrayBuffer.isView(value)) {
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
  }
  throw new TypeError(what + ": data must be an ArrayBuffer or an ArrayBufferView");
}

function subtleCopyBytes(value, what) {
  const bytes = subtleInputBytes(value, what);
  const copy = new Uint8Array(bytes.length);
  copy.set(bytes);
  return copy;
}

function subtleEncodeBase64Url(bytes) {
  return encodeBase64(bytes).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function subtleDecodeBase64Url(text, what) {
  if (typeof text !== "string" || !/^[A-Za-z0-9\-_]*$/.test(text)) {
    throw webApiError("DataError", what + ": invalid base64url data");
  }
  let base64 = text.replace(/-/g, "+").replace(/_/g, "/");
  while (base64.length % 4 !== 0) {
    base64 += "=";
  }
  try {
    return decodeBase64(base64);
  } catch (error) {
    throw webApiError("DataError", what + ": invalid base64url data");
  }
}

const CRYPTO_KEY_SLOTS = new WeakMap();

class CryptoKey {
  constructor() {
    throw new TypeError("CryptoKey cannot be constructed directly");
  }

  get type() {
    return cryptoKeySlots(this).type;
  }

  get extractable() {
    return cryptoKeySlots(this).extractable;
  }

  get algorithm() {
    return cryptoKeySlots(this).algorithm;
  }

  get usages() {
    return cryptoKeySlots(this).usages;
  }
}

function cryptoKeySlots(key) {
  const slots = CRYPTO_KEY_SLOTS.get(key);
  if (slots === undefined) {
    throw new TypeError("Illegal invocation");
  }
  return slots;
}

function subtleSecretKey(bytes, hashName, extractable, usages) {
  const key = Object.create(CryptoKey.prototype);
  CRYPTO_KEY_SLOTS.set(key, {
    type: "secret",
    extractable: extractable === true,
    algorithm: Object.freeze({
      name: "HMAC",
      length: bytes.length * 8,
      hash: Object.freeze({ name: hashName }),
    }),
    usages: Object.freeze(usages.slice()),
    bytes,
  });
  return key;
}

// HMAC as RFC 2104: H((K' xor opad) || H((K' xor ipad) || m)), with the key
// hashed down when it exceeds the hash's block size and zero-padded otherwise.
function subtleHmacBytes(hashName, keyBytes, dataBytes) {
  const blockSize = SUBTLE_HASH_BLOCKS[hashName];
  let key = keyBytes;
  if (key.length > blockSize) {
    key = subtleHashBytes(hashName, key);
  }
  const padded = new Uint8Array(blockSize);
  padded.set(key);
  const inner = new Uint8Array(blockSize + dataBytes.length);
  for (let index = 0; index < blockSize; index++) {
    inner[index] = padded[index] ^ 0x36;
  }
  inner.set(dataBytes, blockSize);
  const innerDigest = subtleHashBytes(hashName, inner);
  const outer = new Uint8Array(blockSize + innerDigest.length);
  for (let index = 0; index < blockSize; index++) {
    outer[index] = padded[index] ^ 0x5c;
  }
  outer.set(innerDigest, blockSize);
  return subtleHashBytes(hashName, outer);
}

async function subtleDigest(algorithm, data) {
  const what = "crypto.subtle.digest";
  const hashName = subtleHashName(algorithm, what);
  const bytes = subtleInputBytes(data, what);
  return subtleArrayBuffer(subtleHashBytes(hashName, bytes));
}

async function subtleGenerateKey(algorithm, extractable, usages) {
  const what = "crypto.subtle.generateKey";
  const hashName = subtleHmacHash(algorithm, what, true);
  const allowed = subtleUsages(usages, SUBTLE_HMAC_USAGES, what);
  let lengthBits = SUBTLE_HASH_BLOCKS[hashName] * 8;
  if (typeof algorithm === "object" && algorithm.length !== undefined) {
    lengthBits = Number(algorithm.length);
    if (!Number.isInteger(lengthBits) || lengthBits <= 0 || lengthBits % 8 !== 0) {
      throw webApiError(
        "NotSupportedError",
        what + ": the HMAC key length must be a positive multiple of 8 bits",
      );
    }
  }
  return subtleSecretKey(randomBytes(lengthBits / 8), hashName, extractable, allowed);
}

async function subtleImportKey(format, keyData, algorithm, extractable, usages) {
  const what = "crypto.subtle.importKey";
  const hashName = subtleHmacHash(algorithm, what, true);
  const allowed = subtleUsages(usages, SUBTLE_HMAC_USAGES, what);
  const normalizedFormat = typeof format === "string" ? format.toLowerCase() : "";
  let bytes;
  if (normalizedFormat === "raw") {
    bytes = subtleCopyBytes(keyData, what);
  } else if (normalizedFormat === "jwk") {
    if (keyData === null || typeof keyData !== "object") {
      throw new TypeError(what + ": a jwk key must be an object");
    }
    if (keyData.kty !== "oct") {
      throw webApiError("DataError", what + ": the jwk key type must be oct");
    }
    if (typeof keyData.k !== "string") {
      throw webApiError("DataError", what + ": the jwk key is missing k");
    }
    bytes = subtleDecodeBase64Url(keyData.k, what);
  } else {
    throw webApiError(
      "NotSupportedError",
      what + ": unsupported key format `" + String(format) + "`",
    );
  }
  if (bytes.length === 0) {
    throw webApiError("DataError", what + ": a zero-length key is not supported");
  }
  return subtleSecretKey(bytes, hashName, extractable, allowed);
}

async function subtleExportKey(format, key) {
  const what = "crypto.subtle.exportKey";
  const slots = cryptoKeySlots(key);
  const normalizedFormat = typeof format === "string" ? format.toLowerCase() : "";
  if (normalizedFormat === "raw" || normalizedFormat === "jwk") {
    if (!slots.extractable) {
      throw webApiError("InvalidAccessError", what + ": the key is not extractable");
    }
    if (normalizedFormat === "raw") {
      return subtleArrayBuffer(slots.bytes);
    }
    const jwk = {
      key_ops: Array.from(slots.usages),
      ext: true,
      alg: "HS" + slots.algorithm.hash.name.slice(4),
      kty: "oct",
      k: subtleEncodeBase64Url(slots.bytes),
    };
    return jwk;
  }
  throw webApiError(
    "NotSupportedError",
    what + ": unsupported key format `" + String(format) + "`",
  );
}

async function subtleSign(algorithm, key, data) {
  const what = "crypto.subtle.sign";
  subtleHmacHash(algorithm, what, false);
  const slots = cryptoKeySlots(key);
  if (slots.usages.indexOf("sign") < 0) {
    throw webApiError("InvalidAccessError", what + ": the key cannot sign");
  }
  const bytes = subtleInputBytes(data, what);
  return subtleArrayBuffer(subtleHmacBytes(slots.algorithm.hash.name, slots.bytes, bytes));
}

async function subtleVerify(algorithm, key, signature, data) {
  const what = "crypto.subtle.verify";
  subtleHmacHash(algorithm, what, false);
  const slots = cryptoKeySlots(key);
  if (slots.usages.indexOf("verify") < 0) {
    throw webApiError("InvalidAccessError", what + ": the key cannot verify");
  }
  const expected = subtleHmacBytes(
    slots.algorithm.hash.name,
    slots.bytes,
    subtleInputBytes(data, what),
  );
  const actual = subtleInputBytes(signature, what);
  if (actual.length !== expected.length) {
    return false;
  }
  // Constant-time comparison of the MACs.
  let mismatch = 0;
  for (let index = 0; index < expected.length; index++) {
    mismatch |= expected[index] ^ actual[index];
  }
  return mismatch === 0;
}

const subtleObject = {
  digest: subtleDigest,
  generateKey: subtleGenerateKey,
  importKey: subtleImportKey,
  exportKey: subtleExportKey,
  sign: subtleSign,
  verify: subtleVerify,
};

const cryptoObject = {
  getRandomValues: cryptoGetRandomValues,
  randomUUID: cryptoRandomUUID,
  get subtle() {
    return subtleObject;
  },
};

function installConsoleBasics() {
  if (typeof console === "undefined" || console === null) {
    return;
  }
  for (const name of ["log", "info", "debug", "warn", "error"]) {
    const original = console[name];
    if (typeof original !== "function" || typeof original.bind === "function") {
      continue;
    }
    const wrapper = (...args) => original(...args);
    console[name] = wrapper;
  }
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
  if (typeof globalThis.crypto === "undefined") {
    defineGlobal("crypto", cryptoObject);
  }
  if (typeof globalThis.CryptoKey === "undefined") {
    defineGlobal("CryptoKey", CryptoKey);
  }
  if (typeof globalThis.URL === "undefined") {
    defineGlobal("URL", URL);
  }
  if (typeof globalThis.URLSearchParams === "undefined") {
    defineGlobal("URLSearchParams", URLSearchParams);
  }
  if (typeof globalThis.structuredClone === "undefined") {
    defineGlobal("structuredClone", structuredClone);
  }
  if (typeof globalThis.Event === "undefined") {
    defineGlobal("Event", Event);
  }
  if (typeof globalThis.CustomEvent === "undefined") {
    defineGlobal("CustomEvent", CustomEvent);
  }
  if (typeof globalThis.EventTarget === "undefined") {
    defineGlobal("EventTarget", EventTarget);
  }
  if (typeof globalThis.AbortController === "undefined") {
    defineGlobal("AbortController", AbortController);
  }
  if (typeof globalThis.AbortSignal === "undefined") {
    defineGlobal("AbortSignal", AbortSignal);
  }
  if (typeof globalThis.requestAnimationFrame === "undefined") {
    defineGlobal("requestAnimationFrame", requestAnimationFrame);
  }
  if (typeof globalThis.cancelAnimationFrame === "undefined") {
    defineGlobal("cancelAnimationFrame", cancelAnimationFrame);
  }
  if (typeof globalThis.navigator === "undefined") {
    defineGlobal("navigator", navigatorObject);
  }
  if (typeof globalThis.ResizeObserver === "undefined") {
    defineGlobal("ResizeObserver", ResizeObserver);
  }
  if (typeof globalThis.Storage === "undefined") {
    defineGlobal("Storage", Storage);
  }
  if (typeof globalThis.localStorage === "undefined") {
    defineGlobal("localStorage", localStorageObject);
  }
  if (typeof globalThis.sessionStorage === "undefined") {
    defineGlobal("sessionStorage", sessionStorageObject);
  }
  if (typeof globalThis.Headers === "undefined") {
    defineGlobal("Headers", Headers);
  }
  if (typeof globalThis.Request === "undefined") {
    defineGlobal("Request", Request);
  }
  if (typeof globalThis.Response === "undefined") {
    defineGlobal("Response", Response);
  }
  if (typeof globalThis.fetch === "undefined") {
    defineGlobal("fetch", fetch);
  }
  if (typeof globalThis.MessageEvent === "undefined") {
    defineGlobal("MessageEvent", MessageEvent);
  }
  if (typeof globalThis.CloseEvent === "undefined") {
    defineGlobal("CloseEvent", CloseEvent);
  }
  if (typeof globalThis.WebSocket === "undefined") {
    defineGlobal("WebSocket", WebSocket);
  }
  if (typeof globalThis.EventSource === "undefined") {
    defineGlobal("EventSource", EventSource);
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
    this._a11yActions = {};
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

  onA11yAction(action, handler) {
    requireString(action, "onA11yAction");
    if (typeof handler !== "function") {
      throw new TypeError("korvid: onA11yAction expects a function");
    }
    this._a11yActions[action] = registerHandler(handler);
    return this;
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

// The DOM/CSS compatibility layer's root element (ADR 030). The document is
// owned by `"korvid/dom"`; `domView()` is a leaf that paints it.
class DomElement extends ElementBase {
  constructor() {
    super("dom");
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

export function domView() {
  return new DomElement();
}

const OBJECT_FITS = ["cover", "contain", "fill", "none", "scale-down"];

class ImgElement extends InteractiveBase {
  constructor(src) {
    super("img");
    this._props = {};
    if (src !== undefined) {
      requireString(src, "img");
      this._props.src = src;
    }
  }

  _setSource(key, value) {
    delete this._props.src;
    delete this._props.externalPath;
    delete this._props.data;
    delete this._props.mimeType;
    this._props[key] = value;
  }

  externalPath(path) {
    requireString(path, "img.externalPath");
    this._setSource("externalPath", path);
    return this;
  }

  data(data, mimeType = undefined) {
    if (!(data instanceof Uint8Array)) {
      throw new TypeError("korvid: img.data expects a Uint8Array");
    }
    this._setSource("data", encodeBase64(data));
    if (mimeType !== undefined) {
      requireString(mimeType, "img.data mimeType");
      this._props.mimeType = mimeType;
    }
    return this;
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
  if (path === undefined) {
    return new ImgElement();
  }
  requireString(path, "img");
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
    this._decorate = null;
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

  decorate(render) {
    if (typeof render !== "function") {
      throw new TypeError("korvid: uniformList.decorate expects a function");
    }
    this._decorate = render;
    return this;
  }
}

export function uniformList() {
  return new UniformListElement();
}

// ---------------------------------------------------------------------------
// gpui-kit components (ADR 029)
// ---------------------------------------------------------------------------

// Event props accepted by kit(component, props). The label is the element
// method of the same name; the second entry selects the context-only
// handler shape (focus/blur receive `ctx` rather than an event).
const KIT_EVENT_PROPS = {
  onClick: ["click", "event"],
  onChange: ["change", "event"],
  onConfirm: ["confirm", "event"],
  onCancel: ["cancel", "event"],
  onClose: ["close", "event"],
  onResize: ["resize", "event"],
  onSelect: ["select", "event"],
  onToggle: ["toggle", "event"],
  onLayout: ["layout", "event"],
  onInput: ["input", "event"],
  onSubmit: ["submit", "event"],
  onHover: ["hover", "event"],
  onKeyDown: ["keyDown", "event"],
  onKeyUp: ["keyUp", "event"],
  onFocus: ["focus", "context"],
  onBlur: ["blur", "context"],
};

class KitElement extends InteractiveBase {
  constructor(component) {
    super("kit");
    requireString(component, "kit component");
    if (component.length === 0) {
      throw new TypeError("korvid: kit component must be a non-empty string");
    }
    this._props = { component: component };
  }

  prop(name, value) {
    requireString(name, "kit.prop name");
    if (name === "component") {
      throw new Error("korvid: kit component cannot be changed after construction");
    }
    if (value === undefined) {
      delete this._props[name];
      return this;
    }
    this._props[name] = value;
    return this;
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

  onChange(handler) {
    return this._onEvent("change", handler, "onChange");
  }

  onConfirm(handler) {
    return this._onEvent("confirm", handler, "onConfirm");
  }

  onCancel(handler) {
    return this._onEvent("cancel", handler, "onCancel");
  }

  onClose(handler) {
    return this._onEvent("close", handler, "onClose");
  }

  onResize(handler) {
    return this._onEvent("resize", handler, "onResize");
  }

  onSelect(handler) {
    return this._onEvent("select", handler, "onSelect");
  }

  onToggle(handler) {
    return this._onEvent("toggle", handler, "onToggle");
  }

  onLayout(handler) {
    return this._onEvent("layout", handler, "onLayout");
  }

  onInput(handler) {
    return this._onEvent("input", handler, "onInput");
  }

  onSubmit(handler) {
    return this._onEvent("submit", handler, "onSubmit");
  }
}

export function kit(component, props) {
  const element = new KitElement(component);
  if (props === undefined || props === null) {
    return element;
  }
  if (typeof props !== "object" || Array.isArray(props)) {
    throw new TypeError("korvid: kit expects props to be an object or null");
  }
  for (const key of Object.keys(props)) {
    const value = props[key];
    if (value === undefined) {
      continue;
    }
    if (key === "component") {
      throw new Error("korvid: kit takes the component as its first argument, not as a prop");
    }
    const event = KIT_EVENT_PROPS[key];
    if (event !== undefined) {
      if (typeof value !== "function") {
        throw new TypeError("korvid: kit " + key + " expects a function");
      }
      if (event[1] === "context") {
        element._onContextEvent(event[0], value, key);
      } else {
        element._onEvent(event[0], value, key);
      }
    } else if (key === "children") {
      element.children(value);
    } else {
      element._props[key] = value;
    }
  }
  return element;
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
const keyedEntities = new Map();
let pendingFrames = new Map();
let pendingEntities = new Map();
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
    if (frame.hot === true) {
      // A restored frame whose hook kinds changed across reload starts fresh
      // from the first mismatch instead of failing the render.
      frame.hot = false;
      frame.hooks.length = index;
      slot = { kind: kind };
      frame.hooks[index] = slot;
    } else {
      throw new Error("korvid: hook order changed between renders (" + name + ")");
    }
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

export function createEntity(initial, options) {
  let key = null;
  if (options !== undefined && options !== null) {
    if (typeof options !== "object" || Array.isArray(options)) {
      throw new TypeError("korvid: createEntity expects an options object");
    }
    if (options.key !== undefined) {
      if (typeof options.key !== "string" || options.key.length === 0) {
        throw new TypeError("korvid: createEntity key must be a non-empty string");
      }
      key = options.key;
    }
  }
  let value = initial;
  if (key !== null) {
    if (keyedEntities.has(key)) {
      throw new Error('korvid: duplicate entity key "' + key + '"');
    }
    if (pendingEntities.has(key)) {
      value = pendingEntities.get(key);
      pendingEntities.delete(key);
    }
  }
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
  if (key !== null) {
    keyedEntities.set(key, { value: () => value });
  }
  return entity;
}

function restoredHookSlots(hooks) {
  const slots = [];
  for (let index = 0; index < hooks.length; index++) {
    const entry = hooks[index];
    if (entry === null || entry === undefined) {
      slots[index] = undefined;
      continue;
    }
    if (entry.kind === "state" || entry.kind === "reducer") {
      slots[index] = { kind: entry.kind, value: entry.value, ready: true };
    } else if (entry.kind === "ref") {
      slots[index] = { kind: "ref", value: { current: entry.value }, ready: true };
    } else {
      slots[index] = undefined;
    }
  }
  return slots;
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
    const restored = pendingFrames.get(frameKey);
    if (restored !== undefined) {
      pendingFrames.delete(frameKey);
      frame.hooks = restoredHookSlots(restored.hooks);
      if (frame.hooks.length > 0) {
        frame.hot = true;
      }
    }
    frames.set(frameKey, frame);
  }
  frame.windowId = windowId;
  frame.nextDependencies = new Set();
  renderState.usedFrames.add(frameKey);
  const previousFrame = renderState.frame;
  renderState.frame = frame;
  frame.index = 0;
  try {
    const result = component(props);
    if (frame.hot === true) {
      frame.hooks.length = frame.index;
      frame.hot = false;
    }
    return result;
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
    if (element._decorate !== null) {
      descriptor.props.decorate = registerHandler(element._decorate, path);
    }
    renderState.uniformLists.add(path);
  } else if (element._props !== undefined) {
    descriptor.props = element._props;
  }
  if (element._accessibility !== undefined && Object.keys(element._accessibility).length > 0) {
    descriptor.accessibility = element._accessibility;
  }
  if (element._a11yActions !== undefined && Object.keys(element._a11yActions).length > 0) {
    descriptor.a11yActions = element._a11yActions;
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
const itemRoundSeen = new Set();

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
    const windowRenderer = record.component.__korvidWindowRenderer;
    if (windowRenderer !== undefined) {
      root = windowRenderer.render(windowId);
      if (root === null || typeof root !== "object" || Array.isArray(root)) {
        throw new Error(
          "korvid: the window renderer for window " + windowId + " did not return an element descriptor",
        );
      }
    } else {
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
  // Item frames render during layout after this root render. Once an item round
  // has been seen, the next root render drops any restored item frames it did
  // not claim; without a list in the new tree they cannot be claimed at all.
  const hadItemRound = itemRoundSeen.delete(windowId);
  prunePendingWindowFrames(windowId, state.uniformLists.size === 0 || hadItemRound);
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
  const record = windows.get(windowId);
  if (record !== undefined) {
    const windowRenderer = record.component.__korvidWindowRenderer;
    if (windowRenderer !== undefined && typeof windowRenderer.flush === "function") {
      windowRenderer.flush(windowId);
    }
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

function descriptorFromItemResult(result, itemPath) {
  if (result !== null && typeof result === "object" && result.__korvidDescriptor === true) {
    if (result.descriptor === null || typeof result.descriptor !== "object" || Array.isArray(result.descriptor)) {
      throw new Error("korvid: uniformList item descriptor is malformed at " + itemPath);
    }
    return result.descriptor;
  }
  const output = [];
  renderChildList([result], itemPath, output);
  if (output.length === 1 && typeof output[0] === "object") {
    return output[0];
  }
  const rootPath = itemPath + ".root";
  return {
    type: "div",
    path: rootPath,
    id: rootPath,
    style: { flex: true, flexCol: true },
    events: {},
    children: output,
  };
}

function withListRenderState(windowId, handlerId, render) {
  const entry = handlers.get(handlerId);
  const record = windows.get(windowId);
  if (entry === undefined || entry.itemPath === null || record === undefined) {
    return null;
  }
  itemRoundSeen.add(windowId);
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
  let result;
  try {
    result = render(state, entry, record);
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
  return result;
}

function renderItemDescriptors(windowId, handlerId, start, end) {
  const items = withListRenderState(windowId, handlerId, (state, entry, record) => {
    const items = [];
    for (let index = start; index < end; index++) {
      const itemPath = entry.itemPath + ".i" + index;
      const result = entry.fn(index, {
        app: app,
        window: record.window,
        path: itemPath,
        explicitIds: state.explicitIds,
      });
      items.push(descriptorFromItemResult(result, itemPath));
    }
    return items;
  });
  return items === null || items === undefined ? [] : items;
}

function renderDecorationDescriptor(windowId, handlerId, infoJson) {
  const info = JSON.parse(infoJson);
  const node = withListRenderState(windowId, handlerId, (state, entry, record) => {
    const decorationPath = entry.itemPath + ".decorate";
    const result = entry.fn(info, {
      app: app,
      window: record.window,
      path: decorationPath,
      explicitIds: state.explicitIds,
    });
    if (result === null || result === undefined) {
      const rootPath = decorationPath + ".root";
      return {
        type: "div",
        path: rootPath,
        id: rootPath,
        style: { flex: true, flexCol: true },
        events: {},
        children: [],
      };
    }
    return descriptorFromItemResult(result, decorationPath);
  });
  return node === null || node === undefined ? "null" : JSON.stringify(node);
}

// ---------------------------------------------------------------------------
// The application and window handles
// ---------------------------------------------------------------------------

const windows = new Map();
const pendingMeasurements = new Map();
let nextWindowId = 1;

function forgetWindow(windowId) {
  const record = windows.get(windowId);
  windows.delete(windowId);
  pendingMeasurements.delete(windowId);
  pendingEffectsByWindow.delete(windowId);
  itemSeenByWindow.delete(windowId);
  itemRoundPending.delete(windowId);
  itemRoundSeen.delete(windowId);
  dirtyWindows.delete(windowId);
  prunePendingWindowFrames(windowId, true);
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
  if (record !== undefined) {
    const windowRenderer = record.component.__korvidWindowRenderer;
    if (windowRenderer !== undefined && typeof windowRenderer.dispose === "function") {
      try {
        windowRenderer.dispose(windowId);
      } catch (error) {
        console.error("korvid: window renderer dispose failed: " + errorText(error));
      }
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

function elementBoundsFor(windowId, elementId) {
  const native = bridge();
  if (typeof native.elementBounds !== "function") {
    return null;
  }
  const text = native.elementBounds(windowId, elementId);
  if (text === null || text === undefined) {
    return null;
  }
  return JSON.parse(text);
}

function reportMeasureError(error) {
  console.error("korvid: error in measure callback: " + errorText(error));
}

function requestWindowMeasurement(windowId, elementId, callback) {
  let pending = pendingMeasurements.get(windowId);
  if (pending === undefined) {
    pending = [];
    pendingMeasurements.set(windowId, pending);
  }
  const entry = { elementId: elementId, callback: callback };
  pending.push(entry);
  const native = bridge();
  const scheduled =
    typeof native.requestMeasure === "function" ? native.requestMeasure(windowId) === true : false;
  if (scheduled) {
    return;
  }
  const index = pending.indexOf(entry);
  if (index !== -1) {
    pending.splice(index, 1);
  }
  if (pending.length === 0) {
    pendingMeasurements.delete(windowId);
  }
  try {
    callback(elementBoundsFor(windowId, elementId));
  } catch (error) {
    reportMeasureError(error);
  }
}

function flushWindowMeasurements(windowId) {
  const pending = pendingMeasurements.get(windowId);
  if (pending === undefined) {
    return;
  }
  pendingMeasurements.delete(windowId);
  for (const entry of pending) {
    let bounds = null;
    try {
      bounds = elementBoundsFor(windowId, entry.elementId);
    } catch (error) {
      reportMeasureError(error);
      continue;
    }
    try {
      entry.callback(bounds);
    } catch (error) {
      reportMeasureError(error);
    }
  }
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
    elementBounds(elementId) {
      if (typeof elementId !== "string") {
        throw new TypeError("korvid: window.elementBounds expects an element id string");
      }
      return elementBoundsFor(windowId, elementId);
    },
    measure(elementId, callback) {
      if (typeof elementId !== "string") {
        throw new TypeError("korvid: window.measure expects an element id string");
      }
      if (typeof callback !== "function") {
        throw new TypeError("korvid: window.measure expects a callback function");
      }
      requestWindowMeasurement(windowId, elementId, callback);
    },
    scrollListToItem(elementId, index, options) {
      if (typeof elementId !== "string") {
        throw new TypeError("korvid: window.scrollListToItem expects an element id string");
      }
      requireNonNegativeInteger(index, "window.scrollListToItem index");
      let strategy = "nearest";
      let offset = 0;
      let strict = false;
      if (options !== undefined && options !== null) {
        if (typeof options !== "object" || Array.isArray(options)) {
          throw new TypeError("korvid: window.scrollListToItem options must be an object");
        }
        if (options.strategy !== undefined) {
          if (
            options.strategy !== "top" &&
            options.strategy !== "center" &&
            options.strategy !== "bottom" &&
            options.strategy !== "nearest"
          ) {
            throw new TypeError(
              'korvid: window.scrollListToItem strategy expects "top", "center", "bottom" or "nearest"',
            );
          }
          strategy = options.strategy;
        }
        if (options.offset !== undefined) {
          offset = requireNonNegativeInteger(options.offset, "window.scrollListToItem offset");
        }
        if (options.strict !== undefined) {
          strict = requireBoolean(options.strict, "window.scrollListToItem strict");
        }
      }
      bridge().windowAction(
        windowId,
        "scrollListToItem",
        JSON.stringify({ elementId, index, strategy, offset, strict }),
      );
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

let processArgvCacheKey = null;
let processArgvCacheValue = null;

function processArgvFromBridge() {
  const raw = bridge().processArgv();
  if (raw !== processArgvCacheKey) {
    processArgvCacheKey = raw;
    processArgvCacheValue = JSON.parse(raw);
  }
  return processArgvCacheValue;
}

function installProcessBasics() {
  let processObject = globalThis.process;
  if (
    processObject === undefined ||
    processObject === null ||
    (typeof processObject !== "object" && typeof processObject !== "function")
  ) {
    processObject = {};
    defineGlobal("process", processObject);
  }
  function defineIfAbsent(name, descriptor) {
    if (Object.getOwnPropertyDescriptor(processObject, name) === undefined) {
      Object.defineProperty(processObject, name, descriptor);
    }
  }
  const processListeners = new Map();
  // Built lazily so `process.versions` is host-free during build-time module
  // evaluation (the injected constants carry the same values at build time and
  // at runtime); the N-API field is only reported when the bridge is installed.
  let processVersions = null;
  function addProcessListener(event, listener, once) {
    if (typeof listener !== "function") {
      throw new TypeError("process.on: listener is not a function");
    }
    const name = String(event);
    let entries = processListeners.get(name);
    if (entries === undefined) {
      entries = [];
      processListeners.set(name, entries);
    }
    entries.push({ listener: listener, once: once === true });
    syncProcessSignalSubscriptions();
    return processObject;
  }
  function removeProcessListener(event, listener) {
    const name = String(event);
    const entries = processListeners.get(name);
    if (entries !== undefined) {
      for (let index = entries.length - 1; index >= 0; index--) {
        if (entries[index].listener === listener) {
          entries.splice(index, 1);
          break;
        }
      }
      if (entries.length === 0) {
        processListeners.delete(name);
      }
    }
    syncProcessSignalSubscriptions();
    return processObject;
  }

  // OS signal names the host can subscribe to (mirrors crates/korvid/src/signals.rs).
  const processSignalNames = [
    "SIGHUP",
    "SIGINT",
    "SIGQUIT",
    "SIGTERM",
    "SIGUSR1",
    "SIGUSR2",
    "SIGWINCH",
    "SIGCONT",
    "SIGCHLD",
    "SIGALRM",
  ];
  const processSignalSubscribed = new Set();
  function syncProcessSignalSubscriptions() {
    for (const name of processSignalNames) {
      const entries = processListeners.get(name);
      const wanted = entries !== undefined && entries.length > 0;
      const subscribed = processSignalSubscribed.has(name);
      if (wanted && !subscribed) {
        let accepted = false;
        try {
          accepted = bridge().processSignalSubscribe(name) === true;
        } catch (error) {
          if (error !== null && typeof error === "object" && error.korvidBuildTime === true) {
            // Build-time stub: the compiled snapshot re-syncs on restore.
            return;
          }
          accepted = false;
        }
        if (accepted) {
          processSignalSubscribed.add(name);
        }
      } else if (!wanted && subscribed) {
        processSignalSubscribed.delete(name);
        try {
          bridge().processSignalUnsubscribe(name);
        } catch (error) {
          if (error !== null && typeof error === "object" && error.korvidBuildTime === true) {
            return;
          }
        }
      }
    }
  }
  function emitProcessEvent(event, args) {
    const name = String(event);
    const entries = processListeners.get(name);
    if (entries === undefined || entries.length === 0) {
      return false;
    }
    const snapshot = entries.slice();
    for (const entry of snapshot) {
      if (entry.once) {
        removeProcessListener(name, entry.listener);
      }
      entry.listener.apply(processObject, args);
    }
    return true;
  }
  defineIfAbsent("on", {
    value: function on(event, listener) {
      return addProcessListener(event, listener, false);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("addListener", {
    value: function addListener(event, listener) {
      return addProcessListener(event, listener, false);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("once", {
    value: function once(event, listener) {
      return addProcessListener(event, listener, true);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("off", {
    value: function off(event, listener) {
      return removeProcessListener(event, listener);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("removeListener", {
    value: function removeListener(event, listener) {
      return removeProcessListener(event, listener);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("removeAllListeners", {
    value: function removeAllListeners(event = undefined) {
      if (event === undefined) {
        processListeners.clear();
      } else {
        processListeners.delete(String(event));
      }
      syncProcessSignalSubscriptions();
      return processObject;
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("emit", {
    value: function emit(event, ...args) {
      const entries = processListeners.get(String(event));
      if (String(event) === "error" && (entries === undefined || entries.length === 0)) {
        const error = args.length > 0 && args[0] instanceof Error ? args[0] : new Error("Unhandled error");
        throw error;
      }
      return emitProcessEvent(event, args);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvidDispatchUncaughtException", {
    value: function (error) {
      const entries = processListeners.get("uncaughtException");
      if (entries === undefined || entries.length === 0) {
        return false;
      }
      emitProcessEvent("uncaughtException", [error]);
      return true;
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_message", {
    value: function (dataJson) {
      let value;
      try {
        value = globalThis.__korvid_clone_decode(JSON.parse(dataJson));
      } catch (error) {
        void error;
        return;
      }
      emitProcessEvent("message", [value]);
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_disconnect", {
    value: function () {
      emitProcessEvent("disconnect", []);
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_exit_event", {
    value: function (code) {
      emitProcessEvent("exit", [code]);
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_signal_event", {
    value: function (eventsJson) {
      let events;
      try {
        events = JSON.parse(eventsJson);
      } catch (error) {
        void error;
        return;
      }
      if (!Array.isArray(events)) {
        return;
      }
      for (const event of events) {
        const name = String(event);
        emitProcessEvent(name, [name]);
      }
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_signal_sync", {
    value: function () {
      syncProcessSignalSubscriptions();
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  defineIfAbsent("argv", {
    get() {
      return processArgvFromBridge();
    },
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("env", {
    value: {},
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("cwd", {
    value: function cwd() {
      return bridge().processCwd();
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("chdir", {
    value: function chdir(directory) {
      if (typeof directory !== "string" || directory.length === 0) {
        throw new TypeError("process.chdir: directory must be a non-empty string");
      }
      const result = JSON.parse(bridge().processChdir(directory));
      if (result.error !== undefined) {
        const error = new Error(result.message);
        error.code = result.error;
        throw error;
      }
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("platform", {
    value: "__KORVID_PRELUDE_PROCESS_PLATFORM__",
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("arch", {
    value: "__KORVID_PRELUDE_PROCESS_ARCH__",
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("version", {
    value: "v__KORVID_PRELUDE_VERSION__",
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("versions", {
    get() {
      if (processVersions === null) {
        processVersions = { korvid: "__KORVID_PRELUDE_VERSION__" };
        try {
          const napi = bridge().processNapiVersion();
          if (napi !== null && napi !== undefined) {
            processVersions.napi = napi;
          }
        } catch (error) {
          // Host-free build-time evaluation has no N-API bridge; the runtime
          // adds the field on its first read.
          void error;
        }
      }
      return processVersions;
    },
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("pid", {
    get() {
      return bridge().processPid();
    },
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("ppid", {
    get() {
      return bridge().processPpid();
    },
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("execPath", {
    get() {
      return bridge().processExecPath();
    },
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("argv0", {
    get() {
      return bridge().processExecPath();
    },
    enumerable: true,
    configurable: true,
  });
  let processExitCodeValue = undefined;
  function normalizeExitCode(value, label) {
    if (value === undefined || value === null) {
      return undefined;
    }
    const code = typeof value === "string" ? Number(value) : value;
    if (typeof code !== "number" || !Number.isInteger(code)) {
      throw new TypeError(label + " must be an integer, a numeric string, null or undefined");
    }
    return code;
  }
  defineIfAbsent("exitCode", {
    get() {
      return processExitCodeValue;
    },
    set(value) {
      normalizeExitCode(value, "process.exitCode");
      processExitCodeValue = value;
    },
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("exit", {
    value: function exit(code = undefined) {
      let normalized =
        code === undefined
          ? normalizeExitCode(processExitCodeValue, "process.exitCode")
          : normalizeExitCode(code, "process.exit");
      if (normalized === undefined) {
        normalized = 0;
      }
      bridge().processExit(normalized);
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_exit_code", {
    value: function () {
      const code = normalizeExitCode(processExitCodeValue, "process.exitCode");
      return code === undefined ? null : code;
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  defineIfAbsent("kill", {
    value: function kill(pid, signal = undefined) {
      const target = typeof pid === "string" ? Number(pid) : pid;
      if (typeof target !== "number" || !Number.isInteger(target) || target === 0) {
        throw new TypeError("process.kill: pid must be a non-zero integer");
      }
      const sig = signal === undefined || signal === null ? "SIGTERM" : String(signal);
      const result = JSON.parse(bridge().processKillPid(target, sig));
      if (result.error === "ESRCH") {
        const error = new Error("kill ESRCH: no such process " + target);
        error.code = "ESRCH";
        throw error;
      }
      if (result.error !== undefined) {
        const error = new Error(String(result.error));
        error.code = String(result.error);
        throw error;
      }
      return result.ok === true;
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  function processStreamBytes(chunk) {
    if (typeof chunk === "string") {
      const Encoder = globalThis.TextEncoder;
      if (typeof Encoder !== "function") {
        throw new Error("process streams require TextEncoder for string chunks");
      }
      return new Encoder().encode(chunk);
    }
    if (chunk instanceof Uint8Array) {
      return chunk;
    }
    if (chunk instanceof ArrayBuffer) {
      return new Uint8Array(chunk);
    }
    if (ArrayBuffer.isView(chunk)) {
      return new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    }
    throw new TypeError("process stream write: chunk must be a string, Buffer, TypedArray or ArrayBuffer");
  }
  function processStreamIsTTY(fd) {
    try {
      return bridge().ttyIsatty(fd) === true;
    } catch (error) {
      void error;
      return false;
    }
  }
  function createProcessStream(writer, fd) {
    const stream = {
      get isTTY() {
        return processStreamIsTTY(fd);
      },
      writable: true,
      fd: fd,
      write: function write(chunk, encoding = undefined, callback = undefined) {
        let cb = callback;
        if (typeof encoding === "function") {
          cb = encoding;
        }
        if (typeof cb !== "function") {
          cb = undefined;
        }
        let bytes;
        try {
          bytes = processStreamBytes(chunk);
        } catch (error) {
          if (cb !== undefined) {
            Promise.resolve().then(function () {
              cb(error);
            });
            return false;
          }
          throw error;
        }
        let accepted = false;
        try {
          accepted = bridge()[writer](encodeBase64(bytes)) === true;
        } catch (error) {
          if (cb !== undefined) {
            Promise.resolve().then(function () {
              cb(error);
            });
            return false;
          }
          throw error;
        }
        if (cb !== undefined) {
          Promise.resolve().then(function () {
            cb();
          });
        }
        return accepted;
      },
      end: function end(chunk = undefined, encoding = undefined, callback = undefined) {
        const cb =
          typeof chunk === "function"
            ? chunk
            : typeof encoding === "function"
              ? encoding
              : typeof callback === "function"
                ? callback
                : undefined;
        if (chunk !== undefined && chunk !== null && typeof chunk !== "function") {
          stream.write(chunk, typeof encoding === "function" ? undefined : encoding);
        }
        if (cb !== undefined) {
          Promise.resolve().then(function () {
            cb();
          });
        }
        return stream;
      },
      ref: function () {
        return stream;
      },
      unref: function () {
        return stream;
      },
      on: function () {
        return stream;
      },
      once: function () {
        return stream;
      },
      off: function () {
        return stream;
      },
      addListener: function () {
        return stream;
      },
      removeListener: function () {
        return stream;
      },
      removeAllListeners: function () {
        return stream;
      },
      emit: function () {
        return false;
      },
    };
    return stream;
  }
  defineIfAbsent("stdout", {
    value: createProcessStream("processStdout", 1),
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("stderr", {
    value: createProcessStream("processStderr", 2),
    writable: true,
    enumerable: true,
    configurable: true,
  });
  function decodeStdinBytes(bytes, encoding) {
    if (encoding === undefined || encoding === null || encoding === "buffer") {
      return bytes;
    }
    const normalized = String(encoding).toLowerCase();
    if (normalized === "hex") {
      let out = "";
      for (let index = 0; index < bytes.length; index++) {
        const hex = bytes[index].toString(16);
        out += hex.length === 1 ? "0" + hex : hex;
      }
      return out;
    }
    if (normalized === "base64") {
      return encodeBase64(bytes);
    }
    const Decoder = globalThis.TextDecoder;
    if (typeof Decoder === "function") {
      return new Decoder("utf-8").decode(bytes);
    }
    return bytes;
  }
  let processStdinStarted = false;
  let processStdinFlowing = false;
  let processStdinEnded = false;
  let processStdinEncoding = undefined;
  const processStdinPending = [];
  const processStdinListeners = new Map();
  function removeStdinListener(event, listener) {
    const name = String(event);
    const entries = processStdinListeners.get(name);
    if (entries !== undefined) {
      for (let index = entries.length - 1; index >= 0; index--) {
        if (entries[index].listener === listener) {
          entries.splice(index, 1);
          break;
        }
      }
      if (entries.length === 0) {
        processStdinListeners.delete(name);
      }
    }
  }
  function addStdinListener(event, listener, once) {
    if (typeof listener !== "function") {
      throw new TypeError("process.stdin.on: listener is not a function");
    }
    const name = String(event);
    let entries = processStdinListeners.get(name);
    if (entries === undefined) {
      entries = [];
      processStdinListeners.set(name, entries);
    }
    entries.push({ listener: listener, once: once === true });
  }
  function emitStdinEvent(event, args) {
    const name = String(event);
    const entries = processStdinListeners.get(name);
    if (entries === undefined || entries.length === 0) {
      return false;
    }
    const snapshot = entries.slice();
    for (const entry of snapshot) {
      if (entry.once) {
        removeStdinListener(name, entry.listener);
      }
      entry.listener.apply(processStdin, args);
    }
    return true;
  }
  function startStdin() {
    if (processStdinStarted) {
      return;
    }
    processStdinStarted = true;
    try {
      bridge().processStdinStart();
    } catch (error) {
      emitStdinEvent("error", [error]);
    }
  }
  function pushStdinEvent(event) {
    if (event.type === "end") {
      if (processStdinFlowing) {
        if (!processStdinEnded) {
          processStdinEnded = true;
          emitStdinEvent("end", []);
        }
      } else {
        processStdinPending.push({ type: "end" });
      }
      return;
    }
    if (event.type !== "data") {
      return;
    }
    let bytes;
    try {
      bytes = decodeBase64(String(event.data));
    } catch (error) {
      emitStdinEvent("error", [error]);
      return;
    }
    const chunk = decodeStdinBytes(bytes, processStdinEncoding);
    if (processStdinFlowing) {
      emitStdinEvent("data", [chunk]);
    } else {
      processStdinPending.push({ type: "data", chunk: chunk });
    }
  }
  function flushStdinPending() {
    while (processStdinFlowing && processStdinPending.length > 0) {
      const event = processStdinPending.shift();
      if (event.type === "end") {
        if (!processStdinEnded) {
          processStdinEnded = true;
          emitStdinEvent("end", []);
        }
      } else {
        emitStdinEvent("data", [event.chunk]);
      }
    }
  }
  const processStdin = {
    readable: true,
    writable: false,
    get isTTY() {
      return processStreamIsTTY(0);
    },
    fd: 0,
    setEncoding: function (encoding) {
      processStdinEncoding = encoding === undefined || encoding === null ? undefined : String(encoding);
      return processStdin;
    },
    resume: function () {
      processStdinFlowing = true;
      startStdin();
      flushStdinPending();
      return processStdin;
    },
    pause: function () {
      processStdinFlowing = false;
      return processStdin;
    },
    on: function (event, listener) {
      addStdinListener(event, listener, false);
      if (String(event) === "data" || String(event) === "readable") {
        processStdinFlowing = true;
        startStdin();
        flushStdinPending();
      }
      return processStdin;
    },
    addListener: function (event, listener) {
      return processStdin.on(event, listener);
    },
    once: function (event, listener) {
      addStdinListener(event, listener, true);
      if (String(event) === "data" || String(event) === "readable") {
        processStdinFlowing = true;
        startStdin();
        flushStdinPending();
      }
      return processStdin;
    },
    off: function (event, listener) {
      removeStdinListener(event, listener);
      return processStdin;
    },
    removeListener: function (event, listener) {
      removeStdinListener(event, listener);
      return processStdin;
    },
    removeAllListeners: function (event = undefined) {
      if (event === undefined) {
        processStdinListeners.clear();
      } else {
        processStdinListeners.delete(String(event));
      }
      return processStdin;
    },
    emit: function (event, ...args) {
      return emitStdinEvent(event, args);
    },
    pipe: function (dest) {
      processStdin.on("data", function (chunk) {
        if (dest !== null && dest !== undefined && typeof dest.write === "function") {
          dest.write(chunk);
        }
      });
      processStdin.on("end", function () {
        if (dest !== null && dest !== undefined && typeof dest.end === "function") {
          dest.end();
        }
      });
      return dest;
    },
    destroy: function () {
      processStdinFlowing = false;
      processStdinEnded = true;
      return processStdin;
    },
    ref: function () {
      return processStdin;
    },
    unref: function () {
      return processStdin;
    },
  };
  defineIfAbsent("stdin", {
    value: processStdin,
    writable: true,
    enumerable: true,
    configurable: true,
  });
  Object.defineProperty(globalThis, "__korvid_process_stdin_event", {
    value: function (eventsJson) {
      let events;
      try {
        events = JSON.parse(eventsJson);
      } catch (error) {
        void error;
        return;
      }
      if (!Array.isArray(events)) {
        return;
      }
      for (const event of events) {
        if (event !== null && typeof event === "object") {
          pushStdinEvent(event);
        }
      }
    },
    writable: true,
    enumerable: false,
    configurable: true,
  });
  defineIfAbsent("execArgv", {
    value: [],
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("nextTick", {
    value: function nextTick(callback, ...args) {
      if (typeof callback !== "function") {
        throw new TypeError("process.nextTick: callback is not a function");
      }
      const run = function () {
        callback.apply(undefined, args);
      };
      if (typeof globalThis.queueMicrotask === "function") {
        globalThis.queueMicrotask(run);
      } else {
        Promise.resolve().then(run);
      }
    },
    writable: true,
    enumerable: true,
    configurable: true,
  });
  defineIfAbsent("title", {
    value: "",
    writable: true,
    enumerable: true,
    configurable: true,
  });
}

// Install the browser-neutral basics at module evaluation. Host-backed methods
// look up the bridge at call time, so a compiled snapshot restores beside the
// fresh runtime bridge.
installConsoleBasics();
installWebBasics();
installProcessBasics();

// ---------------------------------------------------------------------------
// Development reload state snapshots
// ---------------------------------------------------------------------------
//
// The dev runner exports data-only hook and keyed-entity values from the old
// realm, imports them into the fresh realm before entry evaluation, and tears
// the old realm down only after the new main succeeds. Values cross realms as
// tagged JSON; functions, closures, host objects and cycles are skipped with
// a warning.

const HOT_SNAPSHOT_VERSION = 1;

function hotErrorMessage(error) {
  if (error !== null && typeof error === "object" && typeof error.message === "string") {
    return error.message;
  }
  return String(error);
}

function hotWarn(message) {
  if (typeof console !== "undefined" && console !== null && typeof console.warn === "function") {
    console.warn("korvid: " + message);
  }
}

function hotHasOwn(object, key) {
  return Object.prototype.hasOwnProperty.call(object, key);
}

function isHotRecord(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function encodeHotNumber(value) {
  if (Number.isNaN(value)) {
    return { $: "n", v: "NaN" };
  }
  if (value === Infinity) {
    return { $: "n", v: "Infinity" };
  }
  if (value === -Infinity) {
    return { $: "n", v: "-Infinity" };
  }
  if (Object.is(value, -0)) {
    return { $: "n", v: "-0" };
  }
  return value;
}

function defineHotKey(object, key, value) {
  Object.defineProperty(object, key, {
    value: value,
    writable: true,
    enumerable: true,
    configurable: true,
  });
}

function encodeHotValue(value, stack) {
  if (value === null) {
    return null;
  }
  const type = typeof value;
  if (type === "boolean" || type === "string") {
    return value;
  }
  if (type === "number") {
    return encodeHotNumber(value);
  }
  if (type === "undefined") {
    return { $: "u" };
  }
  if (type !== "object") {
    throw new Error("cannot serialize " + type);
  }
  if (stack.has(value)) {
    throw new Error("cyclic value");
  }
  stack.add(value);
  try {
    if (Array.isArray(value)) {
      const items = [];
      for (let index = 0; index < value.length; index++) {
        items.push(index in value ? encodeHotValue(value[index], stack) : { $: "u" });
      }
      return { $: "a", v: items };
    }
    if (value instanceof Date) {
      const time = value.getTime();
      if (Number.isNaN(time)) {
        throw new Error("invalid Date");
      }
      return { $: "d", v: time };
    }
    if (value instanceof Map) {
      const entries = [];
      for (const [key, item] of value) {
        entries.push([encodeHotValue(key, stack), encodeHotValue(item, stack)]);
      }
      return { $: "m", v: entries };
    }
    if (value instanceof Set) {
      const items = [];
      for (const item of value) {
        items.push(encodeHotValue(item, stack));
      }
      return { $: "s", v: items };
    }
    const prototype = Object.getPrototypeOf(value);
    if (prototype !== Object.prototype && prototype !== null) {
      throw new Error("unsupported object type");
    }
    const entries = {};
    for (const key of Object.keys(value)) {
      const descriptor = Object.getOwnPropertyDescriptor(value, key);
      if (descriptor !== undefined && (descriptor.get !== undefined || descriptor.set !== undefined)) {
        throw new Error('accessor property "' + key + '"');
      }
      defineHotKey(entries, key, encodeHotValue(value[key], stack));
    }
    return { $: "o", v: entries };
  } finally {
    stack.delete(value);
  }
}

function decodeHotValue(encoded) {
  if (encoded === null) {
    return null;
  }
  const type = typeof encoded;
  if (type === "boolean" || type === "string" || type === "number") {
    return encoded;
  }
  if (type !== "object" || Array.isArray(encoded) || !hotHasOwn(encoded, "$") || typeof encoded.$ !== "string") {
    throw new Error("malformed encoded value");
  }
  for (const key of Object.keys(encoded)) {
    if (key !== "$" && key !== "v") {
      throw new Error("malformed encoded value");
    }
  }
  const tag = encoded.$;
  if (tag === "u") {
    if (hotHasOwn(encoded, "v")) {
      throw new Error("malformed undefined value");
    }
    return undefined;
  }
  if (!hotHasOwn(encoded, "v")) {
    throw new Error("malformed encoded value");
  }
  const data = encoded.v;
  switch (tag) {
    case "n":
      if (data === "NaN") {
        return NaN;
      }
      if (data === "Infinity") {
        return Infinity;
      }
      if (data === "-Infinity") {
        return -Infinity;
      }
      if (data === "-0") {
        return -0;
      }
      throw new Error("malformed encoded number");
    case "a":
      if (!Array.isArray(data)) {
        throw new Error("malformed encoded array");
      }
      return data.map((item) => decodeHotValue(item));
    case "o": {
      if (!isHotRecord(data)) {
        throw new Error("malformed encoded object");
      }
      const object = {};
      for (const key of Object.keys(data)) {
        defineHotKey(object, key, decodeHotValue(data[key]));
      }
      return object;
    }
    case "d":
      if (typeof data !== "number" || !Number.isFinite(data)) {
        throw new Error("malformed encoded date");
      }
      return new Date(data);
    case "m": {
      if (!Array.isArray(data)) {
        throw new Error("malformed encoded map");
      }
      const map = new Map();
      for (const pair of data) {
        if (!Array.isArray(pair) || pair.length !== 2) {
          throw new Error("malformed encoded map entry");
        }
        map.set(decodeHotValue(pair[0]), decodeHotValue(pair[1]));
      }
      return map;
    }
    case "s": {
      if (!Array.isArray(data)) {
        throw new Error("malformed encoded set");
      }
      const set = new Set();
      for (const item of data) {
        set.add(decodeHotValue(item));
      }
      return set;
    }
    default:
      throw new Error('unknown value tag "' + tag + '"');
  }
}

function exportHotFrame(frameKey, frame) {
  const hooks = [];
  let hasState = false;
  for (const slot of frame.hooks) {
    let entry = null;
    if (slot !== undefined) {
      try {
        if ((slot.kind === "state" || slot.kind === "reducer") && slot.ready === true) {
          entry = { kind: slot.kind, value: encodeHotValue(slot.value, new Set()) };
        } else if (slot.kind === "ref" && slot.ready === true) {
          entry = { kind: "ref", value: encodeHotValue(slot.value.current, new Set()) };
        }
      } catch (error) {
        hotWarn("skipped " + slot.kind + " state for " + frameKey + ": " + hotErrorMessage(error));
        entry = null;
      }
    }
    if (entry !== null) {
      hasState = true;
    }
    hooks.push(entry);
  }
  if (!hasState) {
    return null;
  }
  const exported = { hooks: hooks };
  if (frame.item === true) {
    exported.item = true;
  }
  return exported;
}

function hotExport() {
  const exportedFrames = {};
  for (const [frameKey, frame] of frames) {
    const exported = exportHotFrame(frameKey, frame);
    if (exported !== null) {
      defineHotKey(exportedFrames, frameKey, exported);
    }
  }
  const exportedEntities = {};
  for (const [key, entry] of keyedEntities) {
    try {
      defineHotKey(exportedEntities, key, encodeHotValue(entry.value(), new Set()));
    } catch (error) {
      hotWarn('skipped entity "' + key + '": ' + hotErrorMessage(error));
    }
  }
  return JSON.stringify({ version: HOT_SNAPSHOT_VERSION, frames: exportedFrames, entities: exportedEntities });
}

function decodeHotFrame(frameKey, raw) {
  if (!isHotRecord(raw) || !Array.isArray(raw.hooks)) {
    throw new Error('frame "' + frameKey + '" has invalid hooks');
  }
  const hooks = [];
  for (const rawSlot of raw.hooks) {
    if (rawSlot === null || rawSlot === undefined) {
      hooks.push(null);
      continue;
    }
    if (!isHotRecord(rawSlot)) {
      throw new Error('frame "' + frameKey + '" has an invalid hook slot');
    }
    const kind = rawSlot.kind;
    if (kind !== "state" && kind !== "reducer" && kind !== "ref") {
      throw new Error('frame "' + frameKey + '" has an unsupported hook kind');
    }
    if (!hotHasOwn(rawSlot, "value")) {
      throw new Error('frame "' + frameKey + '" has a hook slot without a value');
    }
    hooks.push({ kind: kind, value: decodeHotValue(rawSlot.value) });
  }
  return { item: raw.item === true, hooks: hooks };
}

function decodeHotSnapshot(snapshot) {
  if (!isHotRecord(snapshot)) {
    throw new Error("snapshot is not an object");
  }
  if (snapshot.version !== HOT_SNAPSHOT_VERSION) {
    throw new Error("unsupported snapshot version " + String(snapshot.version));
  }
  if (!isHotRecord(snapshot.frames)) {
    throw new Error("snapshot frames must be an object");
  }
  if (!isHotRecord(snapshot.entities)) {
    throw new Error("snapshot entities must be an object");
  }
  const decodedFrames = new Map();
  for (const frameKey of Object.keys(snapshot.frames)) {
    decodedFrames.set(frameKey, decodeHotFrame(frameKey, snapshot.frames[frameKey]));
  }
  const decodedEntities = new Map();
  for (const key of Object.keys(snapshot.entities)) {
    if (key.length === 0) {
      throw new Error("entity key must be non-empty");
    }
    decodedEntities.set(key, decodeHotValue(snapshot.entities[key]));
  }
  return { frames: decodedFrames, entities: decodedEntities };
}

function hotImport(json) {
  pendingFrames = new Map();
  pendingEntities = new Map();
  if (typeof json !== "string" || json.length === 0) {
    return;
  }
  let snapshot;
  try {
    snapshot = JSON.parse(json);
  } catch (error) {
    hotWarn("ignoring malformed snapshot: " + hotErrorMessage(error));
    return;
  }
  try {
    const decoded = decodeHotSnapshot(snapshot);
    pendingFrames = decoded.frames;
    pendingEntities = decoded.entities;
  } catch (error) {
    hotWarn("ignoring snapshot: " + hotErrorMessage(error));
  }
}

function pendingFrameWindowId(frameKey) {
  if (typeof frameKey !== "string" || frameKey[0] !== "w") {
    return null;
  }
  const dot = frameKey.indexOf(".");
  if (dot <= 1) {
    return null;
  }
  const id = Number(frameKey.slice(1, dot));
  return Number.isInteger(id) ? id : null;
}

function prunePendingWindowFrames(windowId, includeItems) {
  for (const [frameKey, entry] of Array.from(pendingFrames)) {
    if (pendingFrameWindowId(frameKey) !== windowId) {
      continue;
    }
    if (entry.item === true && includeItems !== true) {
      continue;
    }
    pendingFrames.delete(frameKey);
  }
}

function hotPruneWindows(idsJson) {
  let ids;
  try {
    ids = JSON.parse(idsJson);
  } catch (error) {
    hotWarn("ignoring malformed window list for hot pruning: " + hotErrorMessage(error));
    return;
  }
  if (!Array.isArray(ids)) {
    hotWarn("ignoring malformed window list for hot pruning");
    return;
  }
  const keep = new Set();
  for (const id of ids) {
    if (typeof id === "number" && Number.isInteger(id)) {
      keep.add(id);
    }
  }
  for (const [frameKey] of Array.from(pendingFrames)) {
    const windowId = pendingFrameWindowId(frameKey);
    if (windowId === null || keep.has(windowId)) {
      continue;
    }
    pendingFrames.delete(frameKey);
  }
}

function hotTeardown() {
  for (const windowId of Array.from(windows.keys())) {
    try {
      forgetWindow(windowId);
    } catch (error) {
      console.error("korvid: hot teardown failed for window " + windowId + ": " + errorText(error));
    }
  }
  for (const [frameKey, frame] of Array.from(frames)) {
    frames.delete(frameKey);
    try {
      unmountFrame(frame);
    } catch (error) {
      console.error("korvid: hot teardown failed for " + frameKey + ": " + errorText(error));
    }
  }
  for (const handlerId of Array.from(handlers.keys())) {
    handlers.delete(handlerId);
  }
  pendingEffectsByWindow.clear();
  contextStacks.clear();
  pendingFrames = new Map();
  pendingEntities = new Map();
}

// ---------------------------------------------------------------------------
// Development module hot replacement (ADR 022)
// ---------------------------------------------------------------------------
//
// A realm opts into module hot replacement when the app registers a hot-apply
// handler (the React adapter does when configured with Fast Refresh). The app's
// refresh preamble registers the stable vendor module and the refresh boundary
// module ids; the host's dev planner reads both sets before replacing modules.

const hotHandlers = [];
const hotBoundaries = new Set();
const hotStable = new Set();

function hotModuleId(value, label) {
  if (typeof value !== "string" || value.length === 0) {
    throw new TypeError("korvid: " + label + " expects a non-empty module id");
  }
  return value;
}

function hotRegisterHandler(handler) {
  if (typeof handler !== "function") {
    throw new TypeError("korvid: hot apply handler must be a function");
  }
  hotHandlers.push(handler);
}

function hotMarkBoundary(moduleId) {
  hotBoundaries.add(hotModuleId(moduleId, "hot boundary"));
}

function hotMarkStable(moduleId) {
  hotStable.add(hotModuleId(moduleId, "hot stable module"));
}

function hotApply() {
  let failure = null;
  for (const handler of hotHandlers.slice()) {
    try {
      handler();
    } catch (error) {
      if (failure === null) {
        failure = error;
      }
    }
  }
  for (const windowId of Array.from(windows.keys())) {
    try {
      flushWindowEffects(windowId);
    } catch (error) {
      if (failure === null) {
        failure = error;
      }
    }
    notifyWindow(windowId);
  }
  if (failure !== null) {
    throw failure;
  }
}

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

globalThis.__korvid_animation_frame = function (timestamp) {
  runAnimationFrame(timestamp);
};

globalThis.__korvid_fetch_settle = function (id, resultJson) {
  const entry = pendingFetches.get(id);
  if (entry === undefined) {
    return;
  }
  pendingFetches.delete(id);
  if (entry.signal !== null && entry.abortListener !== null) {
    entry.signal.removeEventListener("abort", entry.abortListener);
  }
  let result;
  try {
    result = JSON.parse(resultJson);
  } catch (error) {
    entry.reject(new TypeError("fetch failed: invalid host response"));
    return;
  }
  if (result !== null && typeof result === "object" && result.error !== undefined && result.error !== null) {
    const message = typeof result.error.message === "string" ? result.error.message : "network error";
    if (result.error.kind === "abort") {
      entry.reject(abortError("AbortError", message));
    } else {
      const text =
        message.indexOf("korvid:") === 0 || message.indexOf("fetch failed") === 0
          ? message
          : "fetch failed: " + message;
      entry.reject(new TypeError(text));
    }
    return;
  }
  try {
    const body =
      typeof result.body === "string" && result.body.length > 0 ? decodeBase64(result.body) : new Uint8Array(0);
    const response = createResponse(
      typeof result.status === "number" ? result.status : 200,
      typeof result.statusText === "string" ? result.statusText : "",
      result.headers,
      body,
      typeof result.url === "string" ? result.url : "",
      result.redirected === true,
    );
    entry.resolve(response);
  } catch (error) {
    entry.reject(error);
  }
};

globalThis.__korvid_notify_window = function (windowId) {
  notifyWindow(windowId);
};

globalThis.__korvid_register_handler = function (fn, itemPath) {
  return registerHandler(fn, itemPath);
};

globalThis.__korvid_element_bounds = function (windowId, elementId) {
  return elementBoundsFor(windowId, elementId);
};

globalThis.__korvid_measure = function (windowId, elementId, callback) {
  requestWindowMeasurement(windowId, elementId, callback);
};

globalThis.__korvid_measurements = function (windowId) {
  flushWindowMeasurements(windowId);
};

globalThis.__korvid_render_item = function (windowId, handlerId, start, end) {
  return JSON.stringify(renderItemDescriptors(windowId, handlerId, start, end));
};

globalThis.__korvid_render_decoration = function (windowId, handlerId, infoJson) {
  return renderDecorationDescriptor(windowId, handlerId, infoJson);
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

globalThis.__korvid_hot_export = function () {
  return hotExport();
};

globalThis.__korvid_hot_import = function (json) {
  hotImport(json);
};

globalThis.__korvid_hot_teardown = function () {
  hotTeardown();
};

globalThis.__korvid_hot_prune_windows = function (idsJson) {
  hotPruneWindows(idsJson);
};

globalThis.__korvid_hot_register_handler = function (handler) {
  hotRegisterHandler(handler);
};

globalThis.__korvid_hot_boundary = function (moduleId) {
  hotMarkBoundary(moduleId);
};

globalThis.__korvid_hot_stable = function (moduleId) {
  hotMarkStable(moduleId);
};

globalThis.__korvid_hot_boundaries = function () {
  return JSON.stringify(Array.from(hotBoundaries));
};

globalThis.__korvid_hot_stable_modules = function () {
  return JSON.stringify(Array.from(hotStable));
};

globalThis.__korvid_hot_active = function () {
  return hotHandlers.length > 0;
};

globalThis.__korvid_hot_apply = function () {
  hotApply();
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
  const wrapped = () => component(Object.assign({}, initialProps));
  const windowRenderer = component.__korvidWindowRenderer;
  if (windowRenderer !== undefined) {
    Object.defineProperty(wrapped, "__korvidWindowRenderer", { value: windowRenderer });
  }
  windows.set(windowId, {
    component: wrapped,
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
    materializeList(id, start, end) {
      return materializeTestList(view, windowId, id, start, end);
    },
  };
  Object.defineProperty(view, "__korvidTestWindow", { value: windowId });
  view.refresh();
  return view;
}

function materializeTestList(view, windowId, id, start, end) {
  if (typeof id !== "string") {
    throw new TypeError("korvid: materializeList expects an element id string");
  }
  const root = view.refresh();
  const list = findTestNode(root, id);
  if (list === null) {
    throw new Error('korvid: materializeList: element "' + id + '" is not in the rendered tree');
  }
  if (list.type !== "uniformList") {
    throw new Error('korvid: materializeList: element "' + id + '" is not a uniformList');
  }
  const props = list.props;
  if (props === undefined || typeof props.count !== "number" || typeof props.renderItem !== "number") {
    throw new Error('korvid: materializeList: element "' + id + '" has no uniformList props');
  }
  const from = start === undefined ? 0 : requireNonNegativeInteger(start, "materializeList start");
  const to = end === undefined ? props.count : requireNonNegativeInteger(end, "materializeList end");
  if (from > to) {
    throw new RangeError("korvid: materializeList start must not exceed end");
  }
  if (to > props.count) {
    throw new RangeError("korvid: materializeList end must not exceed count " + props.count);
  }
  const descriptors = renderItemDescriptors(windowId, props.renderItem, from, to);
  return descriptors.map((descriptor) => buildTestNode(view, descriptor));
}

function findMaterializedTestNode(root, view, node) {
  const windowId = view.__korvidTestWindow;
  if (typeof node.path !== "string" || typeof windowId !== "number") {
    return null;
  }
  let list = null;
  const visit = (current) => {
    if (
      current.type === "uniformList" &&
      current.props !== undefined &&
      typeof current.props.renderItem === "number" &&
      node.path.startsWith(current.path + ".i")
    ) {
      if (list === null || current.path.length > list.path.length) {
        list = current;
      }
    }
    for (const child of current.children) {
      if (typeof child !== "string") {
        visit(child);
      }
    }
  };
  visit(root);
  if (list === null) {
    return null;
  }
  const suffix = node.path.slice(list.path.length);
  const indexMatch = /^\.i(\d+)/.exec(suffix);
  if (indexMatch === null) {
    return null;
  }
  const index = Number(indexMatch[1]);
  if (!Number.isInteger(index) || index < 0) {
    return null;
  }
  const descriptors = renderItemDescriptors(windowId, list.props.renderItem, index, index + 1);
  if (descriptors.length !== 1) {
    return null;
  }
  const itemRoot = buildTestNode(view, descriptors[0]);
  const found = findByPath(itemRoot, node.path);
  return found !== null ? found : findTestNode(itemRoot, node.id);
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
  let target = findByPath(root, node.path) || findTestNode(root, node.id);
  if (target === null) {
    target = findMaterializedTestNode(root, view, node);
  }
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

globalThis.__korvid_test_names = function () {
  return JSON.stringify(testRegistry.map((entry) => entry.name));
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
