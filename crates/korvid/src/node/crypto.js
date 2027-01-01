// node:crypto — the subset libraries commonly need before a full crypto
// stack lands: OS randomness (randomBytes/randomFill/randomUUID), one-shot
// hash objects (createHash for sha1/sha224/sha256/sha384/sha512), HMAC
// (createHmac) and timingSafeEqual. Native work is done by the host bridge.

import { Buffer } from "node:buffer";

const HASH_ALGORITHMS = new Set(["sha1", "sha224", "sha256", "sha384", "sha512"]);

// HMAC key-padding block size in bytes for each hash above (FIPS 180-4).
const HASH_BLOCK_SIZES = {
  sha1: 64,
  sha224: 64,
  sha256: 64,
  sha384: 128,
  sha512: 128,
};

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.cryptoRandomBytes !== "function") {
    throw new Error("korvid: crypto is not available in this host");
  }
  return native;
}

function defer(task) {
  if (typeof globalThis.queueMicrotask === "function") {
    globalThis.queueMicrotask(task);
  } else {
    Promise.resolve().then(task);
  }
}

function normalizeAlgorithm(algorithm) {
  const name = String(algorithm)
    .toLowerCase()
    .replace(/[-_]/g, "");
  if (!HASH_ALGORITHMS.has(name)) {
    throw new Error("crypto: unsupported hash algorithm `" + String(algorithm) + "`");
  }
  return name;
}

function inputBytes(data, encoding = undefined) {
  if (typeof data === "string") {
    return Buffer.from(data, encoding || "utf8");
  }
  if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
    return Buffer.from(data);
  }
  throw new TypeError("crypto: input must be a string or buffer");
}

function validateSize(size, what) {
  const value = Number(size);
  if (!Number.isInteger(value) || value < 0) {
    throw new RangeError(what + ": size must be a non-negative integer");
  }
  return value;
}

function randomBytesInto(length) {
  return Buffer.from(bridge().cryptoRandomBytes(length), "base64");
}

export function randomBytes(size, callback = undefined) {
  const length = validateSize(size, "randomBytes");
  let result;
  let failure;
  try {
    result = randomBytesInto(length);
  } catch (error) {
    failure = error;
  }
  if (typeof callback === "function") {
    defer(() => {
      if (failure !== undefined) {
        callback(failure);
      } else {
        callback(null, result);
      }
    });
    return undefined;
  }
  if (failure !== undefined) {
    throw failure;
  }
  return result;
}

function fillView(buffer, offset, size) {
  if (!ArrayBuffer.isView(buffer)) {
    throw new TypeError("crypto: buffer must be an ArrayBufferView");
  }
  const bytes = new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength);
  const start = offset === undefined || offset === null ? 0 : Number(offset);
  if (!Number.isInteger(start) || start < 0 || start > bytes.length) {
    throw new RangeError("crypto: offset is out of range");
  }
  const length = size === undefined || size === null ? bytes.length - start : Number(size);
  if (!Number.isInteger(length) || length < 0 || start + length > bytes.length) {
    throw new RangeError("crypto: size is out of range");
  }
  if (length > 0) {
    bytes.set(randomBytesInto(length), start);
  }
  return buffer;
}

export function randomFillSync(buffer, offset = undefined, size = undefined) {
  return fillView(buffer, offset, size);
}

export function randomFill(buffer, offset = undefined, size = undefined, callback = undefined) {
  let offsetValue = offset;
  let sizeValue = size;
  let done = callback;
  if (typeof offsetValue === "function") {
    done = offsetValue;
    offsetValue = undefined;
    sizeValue = undefined;
  } else if (typeof sizeValue === "function") {
    done = sizeValue;
    sizeValue = undefined;
  }
  if (typeof done !== "function") {
    throw new TypeError("crypto.randomFill: callback must be a function");
  }
  let failure;
  try {
    fillView(buffer, offsetValue, sizeValue);
  } catch (error) {
    failure = error;
  }
  defer(() => {
    if (failure !== undefined) {
      done(failure);
    } else {
      done(null, buffer);
    }
  });
  return undefined;
}

export function randomUUID() {
  const bytes = randomBytesInto(16);
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = bytes.toString("hex");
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

export function randomInt(min, max = undefined, callback = undefined) {
  let low = min;
  let high = max;
  let done = callback;
  if (typeof max === "function") {
    done = max;
    high = undefined;
  }
  if (high === undefined) {
    high = low;
    low = 0;
  }
  low = Number(low);
  high = Number(high);
  if (!Number.isSafeInteger(low) || !Number.isSafeInteger(high) || high <= low) {
    throw new RangeError("crypto.randomInt: min and max must be safe integers with min < max");
  }
  const range = high - low;
  const limit = Math.floor(0x1000000000000 / range) * range;
  let value = 0;
  do {
    const bytes = randomBytesInto(6);
    value =
      bytes[0] * 0x10000000000 +
      bytes[1] * 0x100000000 +
      bytes[2] * 0x1000000 +
      bytes[3] * 0x10000 +
      bytes[4] * 0x100 +
      bytes[5];
  } while (value >= limit);
  const result = low + (value % range);
  if (typeof done === "function") {
    defer(() => done(null, result));
    return undefined;
  }
  return result;
}

function hashBytes(algorithm, bytes) {
  const encoded = bridge().cryptoHash(algorithm, Buffer.from(bytes).toString("base64"));
  return Buffer.from(encoded, "base64");
}

export function createHash(algorithm) {
  return new Hash(algorithm);
}

class Hash {
  constructor(algorithm) {
    this._algorithm = normalizeAlgorithm(algorithm);
    this._chunks = [];
    this._digested = false;
  }

  update(data, encoding = undefined) {
    if (this._digested) {
      throw new Error("crypto: digest already called");
    }
    this._chunks.push(inputBytes(data, encoding));
    return this;
  }

  digest(encoding = undefined) {
    if (this._digested) {
      throw new Error("crypto: digest already called");
    }
    this._digested = true;
    const raw = hashBytes(this._algorithm, Buffer.concat(this._chunks));
    if (typeof encoding === "string") {
      return raw.toString(encoding);
    }
    return raw;
  }

  copy() {
    const copy = new Hash(this._algorithm);
    copy._chunks = this._chunks.map((chunk) => Buffer.from(chunk));
    copy._digested = this._digested;
    return copy;
  }
}

export function createHmac(algorithm, key) {
  return new Hmac(algorithm, key);
}

// HMAC (RFC 2104): H((K' xor opad) || H((K' xor ipad) || m)), with a key longer
// than the hash's block size hashed down first and a shorter key zero-padded.
// The message is buffered like `Hash` so `update` can be chained freely.
class Hmac {
  constructor(algorithm, key) {
    this._algorithm = normalizeAlgorithm(algorithm);
    if (key === undefined || key === null) {
      throw new TypeError("crypto.createHmac: key is required");
    }
    this._key = Buffer.from(inputBytes(key, undefined));
    this._chunks = [];
    this._digested = false;
  }

  update(data, encoding = undefined) {
    if (this._digested) {
      throw new Error("crypto: digest already called");
    }
    this._chunks.push(inputBytes(data, encoding));
    return this;
  }

  digest(encoding = undefined) {
    if (this._digested) {
      throw new Error("crypto: digest already called");
    }
    this._digested = true;
    const message = Buffer.concat(this._chunks);
    const blockSize = HASH_BLOCK_SIZES[this._algorithm];
    let key = this._key;
    if (key.length > blockSize) {
      key = hashBytes(this._algorithm, key);
    }
    const padded = Buffer.alloc(blockSize);
    padded.set(key);
    const inner = Buffer.alloc(blockSize + message.length);
    for (let index = 0; index < blockSize; index++) {
      inner[index] = padded[index] ^ 0x36;
    }
    message.copy(inner, blockSize);
    const innerDigest = hashBytes(this._algorithm, inner);
    const outer = Buffer.alloc(blockSize + innerDigest.length);
    for (let index = 0; index < blockSize; index++) {
      outer[index] = padded[index] ^ 0x5c;
    }
    innerDigest.copy(outer, blockSize);
    const raw = hashBytes(this._algorithm, outer);
    if (typeof encoding === "string") {
      return raw.toString(encoding);
    }
    return raw;
  }

  copy() {
    const copy = new Hmac(this._algorithm, Buffer.from(this._key));
    copy._chunks = this._chunks.map((chunk) => Buffer.from(chunk));
    copy._digested = this._digested;
    return copy;
  }
}

export function getHashes() {
  return Array.from(HASH_ALGORITHMS);
}

export function timingSafeEqual(left, right) {
  if (!ArrayBuffer.isView(left) || !ArrayBuffer.isView(right)) {
    throw new TypeError("crypto.timingSafeEqual: arguments must be buffers");
  }
  const a = new Uint8Array(left.buffer, left.byteOffset, left.byteLength);
  const b = new Uint8Array(right.buffer, right.byteOffset, right.byteLength);
  if (a.length !== b.length) {
    throw new RangeError("crypto.timingSafeEqual: input buffers must have the same byte length");
  }
  let diff = 0;
  for (let index = 0; index < a.length; index++) {
    diff |= a[index] ^ b[index];
  }
  return diff === 0;
}

export default {
  randomBytes,
  randomFillSync,
  randomFill,
  randomUUID,
  randomInt,
  createHash,
  createHmac,
  getHashes,
  timingSafeEqual,
};
