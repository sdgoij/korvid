// node:zlib — synchronous compression helpers and the stream factories used
// by websocket, HTTP and archive packages. Native work is done by the host
// bridge (flate2); this module maps Node's options, constants and stream
// lifecycle onto it. Deflate/inflate streams keep native state across writes
// and support Z_SYNC_FLUSH context takeover; gzip/gunzip streams buffer until
// end because the host gzip path is one-shot.

import { Buffer } from "node:buffer";
import { Transform } from "node:stream";

export const Z_NO_FLUSH = 0;
export const Z_PARTIAL_FLUSH = 1;
export const Z_SYNC_FLUSH = 2;
export const Z_FULL_FLUSH = 3;
export const Z_FINISH = 4;
export const Z_BLOCK = 5;
export const Z_TREES = 6;

export const Z_OK = 0;
export const Z_STREAM_END = 1;
export const Z_NEED_DICT = 2;
export const Z_ERRNO = -1;
export const Z_STREAM_ERROR = -2;
export const Z_DATA_ERROR = -3;
export const Z_MEM_ERROR = -4;
export const Z_BUF_ERROR = -5;
export const Z_VERSION_ERROR = -6;

export const Z_NO_COMPRESSION = 0;
export const Z_BEST_SPEED = 1;
export const Z_BEST_COMPRESSION = 9;
export const Z_DEFAULT_COMPRESSION = -1;

export const Z_FILTERED = 1;
export const Z_HUFFMAN_ONLY = 2;
export const Z_RLE = 3;
export const Z_FIXED = 4;
export const Z_DEFAULT_STRATEGY = 0;

export const Z_DEFAULT_WINDOWBITS = 15;
export const Z_MIN_WINDOWBITS = 8;
export const Z_MAX_WINDOWBITS = 15;

export const constants = {
  Z_NO_FLUSH,
  Z_PARTIAL_FLUSH,
  Z_SYNC_FLUSH,
  Z_FULL_FLUSH,
  Z_FINISH,
  Z_BLOCK,
  Z_TREES,
  Z_OK,
  Z_STREAM_END,
  Z_NEED_DICT,
  Z_ERRNO,
  Z_STREAM_ERROR,
  Z_DATA_ERROR,
  Z_MEM_ERROR,
  Z_BUF_ERROR,
  Z_VERSION_ERROR,
  Z_NO_COMPRESSION,
  Z_BEST_SPEED,
  Z_BEST_COMPRESSION,
  Z_DEFAULT_COMPRESSION,
  Z_FILTERED,
  Z_HUFFMAN_ONLY,
  Z_RLE,
  Z_FIXED,
  Z_DEFAULT_STRATEGY,
  Z_DEFAULT_WINDOWBITS,
  Z_MIN_WINDOWBITS,
  Z_MAX_WINDOWBITS,
};

const KIND_DEFLATE = 0;
const KIND_INFLATE = 1;
const KIND_DEFLATE_RAW = 2;
const KIND_INFLATE_RAW = 3;
const KIND_GZIP = 4;
const KIND_GUNZIP = 5;

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.zlibSync !== "function") {
    throw new Error("korvid: zlib is not available in this host");
  }
  return native;
}

function normalizeOptions(options) {
  if (typeof options === "number") {
    return { level: options };
  }
  if (options === undefined || options === null || typeof options !== "object") {
    return {};
  }
  return options;
}

function levelOf(options) {
  const level = options.level;
  if (typeof level !== "number" || !Number.isFinite(level) || level < 0) {
    return 6;
  }
  return Math.trunc(level);
}

function inputBytes(data, encoding = undefined) {
  if (typeof data === "string") {
    return Buffer.from(data, encoding || "utf8");
  }
  if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
    return Buffer.from(data);
  }
  throw new TypeError("zlib: input must be a string or buffer");
}

function outputFromBase64(encoded, options) {
  const buffer = Buffer.from(encoded, "base64");
  if (options !== undefined && options !== null && typeof options.encoding === "string") {
    return buffer.toString(options.encoding);
  }
  return buffer;
}

function transformSync(kind, data, options = undefined) {
  const normalized = normalizeOptions(options);
  const bytes = typeof data === "string" ? Buffer.from(data, "utf8") : inputBytes(data);
  const encoded = bridge().zlibSync(kind, levelOf(normalized), bytes.toString("base64"));
  return outputFromBase64(encoded, normalized);
}

function transformAsync(kind, data, options, callback) {
  let optionsValue = options;
  let done = callback;
  if (typeof optionsValue === "function") {
    done = optionsValue;
    optionsValue = undefined;
  }
  let result;
  let failure;
  try {
    result = transformSync(kind, data, optionsValue);
  } catch (error) {
    failure = error;
  }
  if (typeof done === "function") {
    if (typeof globalThis.queueMicrotask === "function") {
      globalThis.queueMicrotask(() => {
        if (failure !== undefined) {
          done(failure);
        } else {
          done(null, result);
        }
      });
    } else if (failure !== undefined) {
      done(failure);
    } else {
      done(null, result);
    }
  }
  return undefined;
}

export function deflateSync(data, options = undefined) {
  return transformSync(KIND_DEFLATE, data, options);
}

export function inflateSync(data, options = undefined) {
  return transformSync(KIND_INFLATE, data, options);
}

export function deflateRawSync(data, options = undefined) {
  return transformSync(KIND_DEFLATE_RAW, data, options);
}

export function inflateRawSync(data, options = undefined) {
  return transformSync(KIND_INFLATE_RAW, data, options);
}

export function gzipSync(data, options = undefined) {
  return transformSync(KIND_GZIP, data, options);
}

export function gunzipSync(data, options = undefined) {
  return transformSync(KIND_GUNZIP, data, options);
}

export function unzipSync(data, options = undefined) {
  return transformSync(KIND_GUNZIP, data, options);
}

export function deflate(data, options, callback = undefined) {
  return transformAsync(KIND_DEFLATE, data, options, callback);
}

export function inflate(data, options, callback = undefined) {
  return transformAsync(KIND_INFLATE, data, options, callback);
}

export function deflateRaw(data, options, callback = undefined) {
  return transformAsync(KIND_DEFLATE_RAW, data, options, callback);
}

export function inflateRaw(data, options, callback = undefined) {
  return transformAsync(KIND_INFLATE_RAW, data, options, callback);
}

export function gzip(data, options, callback = undefined) {
  return transformAsync(KIND_GZIP, data, options, callback);
}

export function gunzip(data, options, callback = undefined) {
  return transformAsync(KIND_GUNZIP, data, options, callback);
}

export function unzip(data, options, callback = undefined) {
  return transformAsync(KIND_GUNZIP, data, options, callback);
}

class ZlibTransform extends Transform {
  constructor(options, kind) {
    const normalized = normalizeOptions(options);
    super(normalized);
    this._zlibKind = kind;
    this._zlibLevel = levelOf(normalized);
    this._zlibHandle = bridge().zlibCreate(kind, this._zlibLevel);
  }

  _transform(chunk, encoding, callback) {
    try {
      const bytes = inputBytes(chunk, encoding);
      if (bytes.length > 0) {
        const encoded = bridge().zlibProcess(this._zlibHandle, bytes.toString("base64"), Z_NO_FLUSH);
        if (encoded.length > 0) {
          this.push(Buffer.from(encoded, "base64"));
        }
      }
      callback();
    } catch (error) {
      callback(error);
    }
  }

  _flush(callback) {
    const handle = this._zlibHandle;
    if (handle === null) {
      callback();
      return;
    }
    try {
      const encoded = bridge().zlibProcess(handle, "", Z_FINISH);
      if (encoded.length > 0) {
        this.push(Buffer.from(encoded, "base64"));
      }
      this._releaseZlib();
      callback();
    } catch (error) {
      this._releaseZlib();
      callback(error);
    }
  }

  flush(kind = undefined, callback = undefined) {
    let flushKind = kind;
    let done = callback;
    if (typeof flushKind === "function") {
      done = flushKind;
      flushKind = Z_SYNC_FLUSH;
    } else if (typeof flushKind !== "number" || !Number.isFinite(flushKind)) {
      flushKind = Z_SYNC_FLUSH;
    }
    const handle = this._zlibHandle;
    if (handle === null) {
      if (typeof done === "function") {
        done();
      }
      return this;
    }
    try {
      const encoded = bridge().zlibProcess(handle, "", Math.trunc(flushKind));
      if (encoded.length > 0) {
        this.push(Buffer.from(encoded, "base64"));
      }
      if (Math.trunc(flushKind) === Z_FINISH) {
        this._releaseZlib();
      }
      if (typeof done === "function") {
        done();
      }
    } catch (error) {
      this.emit("error", error);
      if (typeof done === "function") {
        done();
      }
    }
    return this;
  }

  reset() {
    if (this._zlibHandle !== null) {
      bridge().zlibReset(this._zlibHandle);
    }
    return this;
  }

  close(callback = undefined) {
    this._releaseZlib();
    if (typeof callback === "function") {
      callback();
    }
    return this;
  }

  _releaseZlib() {
    const handle = this._zlibHandle;
    if (handle === null) {
      return;
    }
    this._zlibHandle = null;
    try {
      bridge().zlibClose(handle);
    } catch (error) {
      void error;
    }
  }

  _destroy(error, callback) {
    this._releaseZlib();
    callback(error);
  }
}

// Gzip/gunzip streams buffer input and compress on end; the host's gzip path
// is one-shot. The sync functions above are full implementations.
class BufferedZlibTransform extends Transform {
  constructor(options, kind) {
    const normalized = normalizeOptions(options);
    super(normalized);
    this._bufferedKind = kind;
    this._bufferedOptions = normalized;
    this._bufferedChunks = [];
  }

  _transform(chunk, encoding, callback) {
    try {
      this._bufferedChunks.push(inputBytes(chunk, encoding));
      callback();
    } catch (error) {
      callback(error);
    }
  }

  _flush(callback) {
    try {
      const input = Buffer.concat(this._bufferedChunks);
      this._bufferedChunks = [];
      const output = transformSync(this._bufferedKind, input, this._bufferedOptions);
      if (output.length > 0) {
        this.push(output);
      }
      callback();
    } catch (error) {
      callback(error);
    }
  }

  flush(kind = undefined, callback = undefined) {
    const done = typeof kind === "function" ? kind : callback;
    if (typeof done === "function") {
      done();
    }
    return this;
  }

  reset() {
    this._bufferedChunks = [];
    return this;
  }

  close(callback = undefined) {
    this._bufferedChunks = [];
    if (typeof callback === "function") {
      callback();
    }
    return this;
  }
}

export function createDeflate(options = undefined) {
  return new ZlibTransform(options, KIND_DEFLATE);
}

export function createInflate(options = undefined) {
  return new ZlibTransform(options, KIND_INFLATE);
}

export function createDeflateRaw(options = undefined) {
  return new ZlibTransform(options, KIND_DEFLATE_RAW);
}

export function createInflateRaw(options = undefined) {
  return new ZlibTransform(options, KIND_INFLATE_RAW);
}

export function createGzip(options = undefined) {
  return new BufferedZlibTransform(options, KIND_GZIP);
}

export function createGunzip(options = undefined) {
  return new BufferedZlibTransform(options, KIND_GUNZIP);
}

export function createUnzip(options = undefined) {
  return new BufferedZlibTransform(options, KIND_GUNZIP);
}

export default {
  constants,
  deflateSync,
  inflateSync,
  deflateRawSync,
  inflateRawSync,
  gzipSync,
  gunzipSync,
  unzipSync,
  deflate,
  inflate,
  deflateRaw,
  inflateRaw,
  gzip,
  gunzip,
  unzip,
  createDeflate,
  createInflate,
  createDeflateRaw,
  createInflateRaw,
  createGzip,
  createGunzip,
  createUnzip,
  Z_NO_FLUSH,
  Z_PARTIAL_FLUSH,
  Z_SYNC_FLUSH,
  Z_FULL_FLUSH,
  Z_FINISH,
  Z_BLOCK,
  Z_TREES,
  Z_NO_COMPRESSION,
  Z_BEST_SPEED,
  Z_BEST_COMPRESSION,
  Z_DEFAULT_COMPRESSION,
  Z_DEFAULT_WINDOWBITS,
};
