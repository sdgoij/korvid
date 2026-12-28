// node:buffer — Buffer as a Uint8Array subclass with the common Node
// constructors, encodings, conversion methods and integer accessors.

const ENCODINGS = new Set([
  "utf8",
  "utf-8",
  "ascii",
  "latin1",
  "binary",
  "base64",
  "base64url",
  "hex",
  "ucs2",
  "ucs-2",
  "utf16le",
  "utf-16le",
]);

function normalizeEncoding(encoding) {
  if (encoding === undefined || encoding === null) {
    return "utf8";
  }
  const value = String(encoding).toLowerCase();
  if (!ENCODINGS.has(value)) {
    throw new TypeError("Unknown encoding: " + String(encoding));
  }
  if (value === "utf-8") {
    return "utf8";
  }
  if (value === "binary") {
    return "latin1";
  }
  if (value === "ucs2" || value === "ucs-2" || value === "utf-16le") {
    return "utf16le";
  }
  return value;
}

function encodeString(text, encoding) {
  const value = String(text);
  const kind = normalizeEncoding(encoding);
  if (kind === "utf8") {
    return new TextEncoder().encode(value);
  }
  if (kind === "utf16le") {
    const bytes = new Uint8Array(value.length * 2);
    for (let index = 0; index < value.length; index++) {
      const code = value.charCodeAt(index);
      bytes[index * 2] = code & 0xff;
      bytes[index * 2 + 1] = (code >> 8) & 0xff;
    }
    return bytes;
  }
  if (kind === "latin1" || kind === "ascii") {
    const bytes = new Uint8Array(value.length);
    for (let index = 0; index < value.length; index++) {
      bytes[index] = value.charCodeAt(index) & 0xff;
    }
    return bytes;
  }
  if (kind === "hex") {
    const length = Math.floor(value.length / 2);
    const bytes = new Uint8Array(length);
    for (let index = 0; index < length; index++) {
      const high = parseInt(value[index * 2], 16);
      const low = parseInt(value[index * 2 + 1], 16);
      if (Number.isNaN(high) || Number.isNaN(low)) {
        throw new TypeError("Invalid hex string");
      }
      bytes[index] = (high << 4) | low;
    }
    return bytes;
  }
  if (kind === "base64" || kind === "base64url") {
    let text = value.replace(/-/g, "+").replace(/_/g, "/");
    const decoded = globalThis.atob(text);
    const bytes = new Uint8Array(decoded.length);
    for (let index = 0; index < decoded.length; index++) {
      bytes[index] = decoded.charCodeAt(index) & 0xff;
    }
    return bytes;
  }
  return new Uint8Array(0);
}

function decodeBytes(bytes, encoding, start, end) {
  const kind = normalizeEncoding(encoding);
  const slice = new Uint8Array(bytes.buffer, bytes.byteOffset + start, end - start);
  if (kind === "utf8") {
    return new TextDecoder("utf-8").decode(slice);
  }
  if (kind === "utf16le") {
    let out = "";
    for (let index = 0; index + 1 < slice.length; index += 2) {
      out += String.fromCharCode(slice[index] | (slice[index + 1] << 8));
    }
    return out;
  }
  if (kind === "latin1" || kind === "ascii") {
    const mask = kind === "ascii" ? 0x7f : 0xff;
    let out = "";
    for (let index = 0; index < slice.length; index++) {
      out += String.fromCharCode(slice[index] & mask);
    }
    return out;
  }
  if (kind === "hex") {
    const digits = "0123456789abcdef";
    let out = "";
    for (let index = 0; index < slice.length; index++) {
      out += digits[(slice[index] >> 4) & 15] + digits[slice[index] & 15];
    }
    return out;
  }
  if (kind === "base64" || kind === "base64url") {
    let binary = "";
    for (let index = 0; index < slice.length; index++) {
      binary += String.fromCharCode(slice[index]);
    }
    let encoded = globalThis.btoa(binary);
    if (kind === "base64url") {
      encoded = encoded.replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
    }
    return encoded;
  }
  return "";
}

function toBuffer(bytes) {
  const buffer = new Buffer(bytes.length);
  buffer.set(bytes);
  return buffer;
}

function clampRange(start, end, length) {
  let from = start === undefined ? 0 : Number(start);
  let to = end === undefined ? length : Number(end);
  if (!Number.isFinite(from)) {
    from = 0;
  }
  if (!Number.isFinite(to)) {
    to = length;
  }
  from = Math.trunc(from);
  to = Math.trunc(to);
  if (from < 0) {
    from = Math.max(length + from, 0);
  } else {
    from = Math.min(from, length);
  }
  if (to < 0) {
    to = Math.max(length + to, 0);
  } else {
    to = Math.min(to, length);
  }
  if (to < from) {
    to = from;
  }
  return [from, to];
}

class Buffer extends Uint8Array {
  constructor(...args) {
    if (args.length === 0) {
      super(0);
    } else if (typeof args[0] === "number") {
      super(args[0]);
    } else if (args.length === 1) {
      super(args[0]);
    } else if (args.length === 2) {
      super(args[0], args[1]);
    } else {
      super(args[0], args[1], args[2]);
    }
  }

  static from(value, encodingOrOffset = undefined, length = undefined) {
    if (typeof value === "string") {
      return toBuffer(encodeString(value, encodingOrOffset));
    }
    if (value instanceof ArrayBuffer || (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer)) {
      const offset = encodingOrOffset === undefined ? 0 : Number(encodingOrOffset);
      const size = length === undefined ? value.byteLength - offset : Number(length);
      return new Buffer(value, offset, size);
    }
    if (ArrayBuffer.isView(value)) {
      const source = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      const copy = new Uint8Array(source.length);
      copy.set(source);
      return toBuffer(copy);
    }
    if (value !== null && typeof value === "object" && typeof value.length === "number") {
      const bytes = new Uint8Array(Number(value.length) >>> 0);
      for (let index = 0; index < bytes.length; index++) {
        bytes[index] = Number(value[index]) & 0xff;
      }
      return toBuffer(bytes);
    }
    throw new TypeError("Buffer.from: unsupported input");
  }

  static alloc(size, fill = undefined, encoding = "utf8") {
    const length = Number(size);
    if (!Number.isFinite(length) || length < 0) {
      throw new RangeError("Buffer.alloc: size must be a non-negative number");
    }
    const buffer = new Buffer(Math.trunc(length));
    if (fill !== undefined) {
      buffer.fill(fill, 0, buffer.length, encoding);
    }
    return buffer;
  }

  static allocUnsafe(size) {
    return Buffer.alloc(size);
  }

  static isBuffer(value) {
    return value instanceof Buffer;
  }

  static isEncoding(encoding) {
    try {
      normalizeEncoding(encoding);
      return true;
    } catch (error) {
      return false;
    }
  }

  static byteLength(value, encoding = "utf8") {
    if (typeof value === "string") {
      return encodeString(value, encoding).length;
    }
    if (value instanceof ArrayBuffer || (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer)) {
      return value.byteLength;
    }
    if (ArrayBuffer.isView(value)) {
      return value.byteLength;
    }
    throw new TypeError("Buffer.byteLength: unsupported input");
  }

  static compare(left, right) {
    const a = left instanceof Uint8Array ? left : new Uint8Array(left);
    const b = right instanceof Uint8Array ? right : new Uint8Array(right);
    const length = Math.min(a.length, b.length);
    for (let index = 0; index < length; index++) {
      if (a[index] !== b[index]) {
        return a[index] < b[index] ? -1 : 1;
      }
    }
    if (a.length === b.length) {
      return 0;
    }
    return a.length < b.length ? -1 : 1;
  }

  static concat(list, totalLength = undefined) {
    if (!Array.isArray(list)) {
      throw new TypeError("Buffer.concat: list must be an array");
    }
    let length = 0;
    for (let index = 0; index < list.length; index++) {
      if (!ArrayBuffer.isView(list[index])) {
        throw new TypeError("Buffer.concat: list entries must be Uint8Arrays");
      }
      length += list[index].byteLength;
    }
    if (totalLength !== undefined) {
      length = Number(totalLength);
    }
    const out = Buffer.alloc(length);
    let offset = 0;
    for (let index = 0; index < list.length && offset < length; index++) {
      const source = list[index];
      const view = new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
      const take = Math.min(view.length, length - offset);
      out.set(view.subarray(0, take), offset);
      offset += take;
    }
    return out;
  }

  toString(encoding = "utf8", start = 0, end = undefined) {
    const range = clampRange(start, end, this.length);
    return decodeBytes(this, encoding, range[0], range[1]);
  }

  toJSON() {
    const data = [];
    for (let index = 0; index < this.length; index++) {
      data.push(this[index]);
    }
    return { type: "Buffer", data: data };
  }

  equals(other) {
    if (!ArrayBuffer.isView(other)) {
      return false;
    }
    return Buffer.compare(this, other) === 0;
  }

  compare(target) {
    return Buffer.compare(this, target);
  }

  write(string, offset = 0, length = undefined, encoding = "utf8") {
    let realOffset = offset;
    let realLength = length;
    let realEncoding = encoding;
    if (typeof realOffset === "string") {
      realEncoding = realOffset;
      realOffset = 0;
      realLength = undefined;
    } else if (typeof realLength === "string") {
      realEncoding = realLength;
      realLength = undefined;
    }
    const start = Number(realOffset) | 0;
    const bytes = encodeString(string, realEncoding);
    const available = Math.min(bytes.length, this.length - start, realLength === undefined ? bytes.length : Number(realLength));
    if (available <= 0) {
      return 0;
    }
    for (let index = 0; index < available; index++) {
      this[start + index] = bytes[index];
    }
    return available;
  }

  copy(target, targetStart = 0, sourceStart = 0, sourceEnd = undefined) {
    if (!ArrayBuffer.isView(target)) {
      throw new TypeError("Buffer.copy: target must be a Uint8Array");
    }
    const destination = new Uint8Array(target.buffer, target.byteOffset, target.byteLength);
    const start = Math.max(0, Number(sourceStart) | 0);
    const end = Math.min(this.length, sourceEnd === undefined ? this.length : Number(sourceEnd) | 0);
    const targetOffset = Math.max(0, Number(targetStart) | 0);
    const count = Math.min(end - start, destination.length - targetOffset);
    if (count <= 0) {
      return 0;
    }
    for (let index = 0; index < count; index++) {
      destination[targetOffset + index] = this[start + index];
    }
    return count;
  }

  fill(value, offset = 0, end = undefined, encoding = "utf8") {
    const range = clampRange(offset, end, this.length);
    if (typeof value === "number") {
      const byte = value & 0xff;
      for (let index = range[0]; index < range[1]; index++) {
        this[index] = byte;
      }
      return this;
    }
    if (typeof value === "string") {
      const bytes = encodeString(value, encoding);
      if (bytes.length === 0) {
        return this;
      }
      for (let index = range[0]; index < range[1]; index++) {
        this[index] = bytes[(index - range[0]) % bytes.length];
      }
      return this;
    }
    if (ArrayBuffer.isView(value)) {
      const source = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
      for (let index = range[0]; index < range[1]; index++) {
        this[index] = source[(index - range[0]) % source.length];
      }
      return this;
    }
    return this;
  }

  subarray(start = 0, end = undefined) {
    const range = clampRange(start, end, this.length);
    return new Buffer(this.buffer, this.byteOffset + range[0], range[1] - range[0]);
  }

  slice(start = 0, end = undefined) {
    return this.subarray(start, end);
  }

  indexOf(value, byteOffset = 0, encoding = "utf8") {
    let needle;
    if (typeof value === "number") {
      if (value < 0 || value > 255) {
        return -1;
      }
      needle = new Uint8Array([value]);
    } else if (typeof value === "string") {
      needle = encodeString(value, encoding);
    } else if (ArrayBuffer.isView(value)) {
      needle = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    } else {
      throw new TypeError("Buffer.indexOf: invalid search value");
    }
    const start = Math.max(0, Number(byteOffset) | 0);
    if (needle.length === 0) {
      return Math.min(start, this.length);
    }
    for (let index = start; index + needle.length <= this.length; index++) {
      let match = true;
      for (let part = 0; part < needle.length; part++) {
        if (this[index + part] !== needle[part]) {
          match = false;
          break;
        }
      }
      if (match) {
        return index;
      }
    }
    return -1;
  }

  includes(value, byteOffset = 0, encoding = "utf8") {
    return this.indexOf(value, byteOffset, encoding) !== -1;
  }

  readUInt8(offset = 0) {
    return this[offset];
  }

  readInt8(offset = 0) {
    const value = this[offset];
    return value > 127 ? value - 256 : value;
  }

  writeUInt8(value, offset = 0) {
    this[offset] = value & 0xff;
    return offset + 1;
  }

  writeInt8(value, offset = 0) {
    this[offset] = value & 0xff;
    return offset + 1;
  }

  readUInt16LE(offset = 0) {
    return this[offset] | (this[offset + 1] << 8);
  }

  readUInt16BE(offset = 0) {
    return (this[offset] << 8) | this[offset + 1];
  }

  readInt16LE(offset = 0) {
    const value = this.readUInt16LE(offset);
    return value > 0x7fff ? value - 0x10000 : value;
  }

  readInt16BE(offset = 0) {
    const value = this.readUInt16BE(offset);
    return value > 0x7fff ? value - 0x10000 : value;
  }

  writeUInt16LE(value, offset = 0) {
    this[offset] = value & 0xff;
    this[offset + 1] = (value >> 8) & 0xff;
    return offset + 2;
  }

  writeUInt16BE(value, offset = 0) {
    this[offset] = (value >> 8) & 0xff;
    this[offset + 1] = value & 0xff;
    return offset + 2;
  }

  writeInt16LE(value, offset = 0) {
    return this.writeUInt16LE(value, offset);
  }

  writeInt16BE(value, offset = 0) {
    return this.writeUInt16BE(value, offset);
  }

  readUInt32LE(offset = 0) {
    return (
      (this[offset] |
        (this[offset + 1] << 8) |
        (this[offset + 2] << 16) |
        (this[offset + 3] << 24)) >>>
      0
    );
  }

  readUInt32BE(offset = 0) {
    return (
      ((this[offset] << 24) |
        (this[offset + 1] << 16) |
        (this[offset + 2] << 8) |
        this[offset + 3]) >>>
      0
    );
  }

  readInt32LE(offset = 0) {
    return this.readUInt32LE(offset) | 0;
  }

  readInt32BE(offset = 0) {
    return this.readUInt32BE(offset) | 0;
  }

  writeUInt32LE(value, offset = 0) {
    this[offset] = value & 0xff;
    this[offset + 1] = (value >>> 8) & 0xff;
    this[offset + 2] = (value >>> 16) & 0xff;
    this[offset + 3] = (value >>> 24) & 0xff;
    return offset + 4;
  }

  writeUInt32BE(value, offset = 0) {
    this[offset] = (value >>> 24) & 0xff;
    this[offset + 1] = (value >>> 16) & 0xff;
    this[offset + 2] = (value >>> 8) & 0xff;
    this[offset + 3] = value & 0xff;
    return offset + 4;
  }

  writeInt32LE(value, offset = 0) {
    return this.writeUInt32LE(value, offset);
  }

  writeInt32BE(value, offset = 0) {
    return this.writeUInt32BE(value, offset);
  }
}

if (typeof globalThis.Buffer === "undefined") {
  Object.defineProperty(globalThis, "Buffer", {
    value: Buffer,
    writable: true,
    enumerable: false,
    configurable: true,
  });
}

export { Buffer };
export default Buffer;
