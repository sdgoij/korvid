// node:string_decoder — incremental decoding for UTF-8, UTF-16LE and base64.
// UTF-8 and UTF-16LE keep incomplete trailing sequences across writes through
// a streaming TextDecoder; base64 holds back bytes until a 3-byte group is
// complete. Other Buffer encodings decode each write independently.

import { Buffer } from "node:buffer";

function decoderError(code, message) {
  const error = new TypeError(message);
  error.code = code;
  return error;
}

function normalizeEncoding(encoding) {
  if (encoding === undefined || encoding === null) {
    return "utf8";
  }
  if (typeof encoding !== "string") {
    throw decoderError(
      "ERR_INVALID_ARG_TYPE",
      'The "encoding" argument must be of type string. Received ' + typeof encoding,
    );
  }
  const value = encoding.toLowerCase();
  if (value === "utf-8" || value === "utf8") {
    return "utf8";
  }
  if (value === "utf16le" || value === "utf-16le" || value === "ucs2" || value === "ucs-2") {
    return "utf16le";
  }
  if (value === "base64" || value === "base64url") {
    return value;
  }
  if (value === "latin1" || value === "binary") {
    return "latin1";
  }
  if (value === "ascii") {
    return "ascii";
  }
  if (value === "hex") {
    return "hex";
  }
  if (!Buffer.isEncoding(value)) {
    throw decoderError("ERR_UNKNOWN_ENCODING", "Unknown encoding: " + encoding);
  }
  return value;
}

function toBytes(input) {
  if (typeof input === "string") {
    return Buffer.from(input);
  }
  if (input instanceof ArrayBuffer) {
    return new Uint8Array(input);
  }
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  }
  throw decoderError(
    "ERR_INVALID_ARG_TYPE",
    'The "buf" argument must be an instance of Buffer, TypedArray, or DataView. Received ' +
      (input === null ? "null" : typeof input),
  );
}

function newDecoder(encoding) {
  return new TextDecoder(encoding === "utf16le" ? "utf-16le" : "utf-8", { ignoreBOM: true });
}

export class StringDecoder {
  constructor(encoding = undefined) {
    const normalized = normalizeEncoding(encoding);
    this.encoding = normalized;
    this._decoder = null;
    this._pending = [];
    if (normalized === "utf8" || normalized === "utf16le") {
      this._decoder = newDecoder(normalized);
    }
  }

  write(input) {
    const bytes = toBytes(input);
    if (this.encoding === "base64" || this.encoding === "base64url") {
      return this._writeBase64(bytes);
    }
    if (this._decoder === null) {
      return Buffer.from(bytes).toString(this.encoding);
    }
    return this._decoder.decode(bytes, { stream: true });
  }

  end(input = undefined) {
    let text = "";
    if (input !== undefined && input !== null) {
      text += this.write(input);
    }
    if (this.encoding === "base64" || this.encoding === "base64url") {
      text += this._flushBase64();
    } else if (this._decoder !== null) {
      text += this._decoder.decode(undefined, { stream: false });
      this._decoder = newDecoder(this.encoding);
    }
    return text;
  }

  _writeBase64(bytes) {
    const combined = new Uint8Array(this._pending.length + bytes.length);
    combined.set(this._pending, 0);
    combined.set(bytes, this._pending.length);
    const complete = combined.length - (combined.length % 3);
    this._pending = [];
    for (let index = complete; index < combined.length; index++) {
      this._pending.push(combined[index]);
    }
    if (complete === 0) {
      return "";
    }
    return Buffer.from(combined.slice(0, complete)).toString(this.encoding);
  }

  _flushBase64() {
    if (this._pending.length === 0) {
      return "";
    }
    const pending = this._pending;
    this._pending = [];
    return Buffer.from(pending).toString(this.encoding);
  }
}

export default { StringDecoder };
