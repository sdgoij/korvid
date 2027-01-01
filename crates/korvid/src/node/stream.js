// node:stream — core stream classes and helpers for libraries that build on
// Node's stream interfaces. This is a small subset: Readable/Writable/Duplex/
// Transform/PassThrough, pipeline and finished. Backpressure is modeled with
// the standard highWaterMark/needDrain fields.

import { EventEmitter } from "node:events";

const DEFAULT_HIGH_WATER_MARK = 16 * 1024;

function normalizeOptions(options) {
  if (options === undefined || options === null) {
    return {};
  }
  if (typeof options !== "object" && typeof options !== "function") {
    throw new TypeError("stream options must be an object");
  }
  return options;
}

function chunkSize(chunk, objectMode) {
  if (chunk === null || chunk === undefined) {
    return 0;
  }
  if (objectMode) {
    return 1;
  }
  if (typeof chunk === "string") {
    return chunk.length;
  }
  if (typeof chunk.byteLength === "number") {
    return chunk.byteLength;
  }
  return 0;
}

function concatChunks(chunks, objectMode) {
  if (objectMode || chunks.length === 0) {
    return chunks[0];
  }
  const first = chunks[0];
  if (typeof first === "string") {
    let out = "";
    for (const chunk of chunks) {
      out += typeof chunk === "string" ? chunk : decodeChunk(chunk, "utf8");
    }
    return out;
  }
  let total = 0;
  for (const chunk of chunks) {
    total += chunkSize(chunk, false);
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    const bytes = chunk instanceof Uint8Array
      ? chunk
      : new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength);
    out.set(bytes, offset);
    offset += bytes.byteLength;
  }
  return out;
}

function decodeChunk(chunk, encoding) {
  if (typeof chunk === "string") {
    return chunk;
  }
  if (chunk instanceof ArrayBuffer || ArrayBuffer.isView(chunk)) {
    try {
      return new TextDecoder(encoding || "utf8").decode(chunk);
    } catch (error) {
      throw new TypeError("stream: unsupported encoding `" + String(encoding) + "`");
    }
  }
  return String(chunk);
}

class Stream extends EventEmitter {
  constructor(options = undefined) {
    super();
    const normalized = normalizeOptions(options);
    this._destroyed = false;
    this._destroyedReason = null;
    this._autoDestroy = normalized.autoDestroy !== false;
  }

  get destroyed() {
    return this._destroyed;
  }

  pipe(destination, options = undefined) {
    if (destination === null || destination === undefined || typeof destination.write !== "function") {
      throw new TypeError("stream.pipe: destination must be writable");
    }
    const endDestination = !options || options.end !== false;
    const source = this;
    const onData = (chunk) => {
      if (destination.write(chunk) === false && typeof source.pause === "function") {
        source.pause();
      }
    };
    const onDrain = () => {
      if (typeof source.resume === "function") {
        source.resume();
      }
    };
    const onEnd = () => {
      if (endDestination && typeof destination.end === "function") {
        destination.end();
      }
    };
    const onError = (error) => {
      if (typeof destination.destroy === "function") {
        destination.destroy(error);
      } else if (typeof destination.emit === "function") {
        destination.emit("error", error);
      }
    };
    this.on("data", onData);
    this.on("end", onEnd);
    this.on("error", onError);
    if (typeof destination.on === "function") {
      destination.on("drain", onDrain);
    }
    return destination;
  }

  destroy(error = null) {
    if (this._destroyed) {
      return this;
    }
    this._destroyed = true;
    this._destroyedReason = error;
    if (this._readableState !== undefined) {
      this._readableState.destroyed = true;
      this._readableState.reading = false;
    }
    if (this._writableState !== undefined) {
      this._writableState.destroyed = true;
      this._writableState.buffer.length = 0;
      this._writableState.writing = false;
    }
    if (error !== null && error !== undefined) {
      this.emit("error", error);
    }
    this.emit("close");
    return this;
  }
}

function initReadableState(options) {
  const objectMode = Boolean(options.objectMode);
  const highWaterMark = typeof options.highWaterMark === "number"
    ? options.highWaterMark
    : (objectMode ? 16 : DEFAULT_HIGH_WATER_MARK);
  return {
    objectMode,
    highWaterMark,
    buffer: [],
    length: 0,
    ended: false,
    endEmitted: false,
    flowing: false,
    paused: false,
    reading: false,
    encoding: null,
    destroyed: false,
  };
}

function initWritableState(options) {
  const objectMode = Boolean(options.objectMode || options.writableObjectMode);
  const highWaterMark = typeof options.highWaterMark === "number"
    ? options.highWaterMark
    : (objectMode ? 16 : DEFAULT_HIGH_WATER_MARK);
  return {
    objectMode,
    highWaterMark,
    buffer: [],
    length: 0,
    writing: false,
    ended: false,
    writable: options.writable !== false,
    finished: false,
    finishing: false,
    needDrain: false,
    destroyed: false,
    errorEmitted: false,
    autoDestroy: options.autoDestroy !== false,
  };
}

class Readable extends Stream {
  constructor(options = undefined) {
    const normalized = normalizeOptions(options);
    super(normalized);
    this._readableState = initReadableState(normalized);
    if (typeof normalized.read === "function") {
      this._read = normalized.read;
    }
  }

  get readable() {
    if (this._readableOverride !== undefined) {
      return this._readableOverride && !this._readableState.destroyed;
    }
    return !this._readableState.destroyed;
  }

  // Node allows `stream.readable = true` (net.Socket's replay sockets set it).
  set readable(value) {
    this._readableOverride = Boolean(value);
  }

  get readableEnded() {
    return this._readableState.endEmitted;
  }

  get readableLength() {
    return this._readableState.length;
  }

  get readableObjectMode() {
    return this._readableState.objectMode;
  }

  get readableHighWaterMark() {
    return this._readableState.highWaterMark;
  }

  _read(size) {
    void size;
  }

  _destroy(error, callback) {
    callback(error);
  }

  push(chunk, encoding = undefined) {
    const state = this._readableState;
    if (state.destroyed) {
      return false;
    }
    if (chunk === null) {
      if (state.ended) {
        return false;
      }
      state.ended = true;
      if (state.flowing && !state.paused && state.buffer.length === 0 && !state.endEmitted) {
        state.endEmitted = true;
        this.emit("end");
      } else {
        scheduleReadable(this);
      }
      return false;
    }
    let value = chunk;
    if (state.encoding !== null && typeof value !== "string") {
      value = decodeChunk(value, state.encoding);
    } else if (encoding !== undefined && encoding !== null && typeof value === "string" && state.encoding === null) {
      // Strings are already JS text; keep them as-is.
      value = String(value);
    }
    if (!state.objectMode && chunkSize(value, false) === 0) {
      return state.length < state.highWaterMark;
    }
    if (state.flowing && !state.paused) {
      this.emit("data", value);
    } else {
      state.buffer.push(value);
      state.length += chunkSize(value, state.objectMode);
      scheduleReadable(this);
    }
    return state.length < state.highWaterMark;
  }

  unshift(chunk, encoding = undefined) {
    const state = this._readableState;
    if (chunk !== null && chunk !== undefined) {
      state.buffer.unshift(state.encoding !== null ? decodeChunk(chunk, state.encoding) : chunk);
      state.length += chunkSize(chunk, state.objectMode);
    }
    return this;
  }

  read(size = undefined) {
    const state = this._readableState;
    if (state.buffer.length === 0 && !state.ended && !state.reading) {
      state.reading = true;
      this._read(state.highWaterMark);
      state.reading = false;
    }
    if (state.buffer.length === 0) {
      if (state.ended && !state.endEmitted) {
        state.endEmitted = true;
        this.emit("end");
      }
      return null;
    }
    let chunk;
    if (state.objectMode) {
      chunk = state.buffer.shift();
    } else if (size === undefined || size === null || size >= state.length) {
      chunk = concatChunks(state.buffer, false);
      state.buffer.length = 0;
    } else if (typeof state.buffer[0] === "string") {
      let out = "";
      let remaining = size;
      while (state.buffer.length > 0 && remaining > 0) {
        const head = state.buffer[0];
        if (head.length <= remaining) {
          out += state.buffer.shift();
          remaining -= head.length;
        } else {
          out += head.slice(0, remaining);
          state.buffer[0] = head.slice(remaining);
          remaining = 0;
        }
      }
      chunk = out;
    } else {
      const all = concatChunks(state.buffer, false);
      state.buffer.length = 0;
      if (size >= all.byteLength) {
        chunk = all;
      } else {
        chunk = all.slice(0, size);
        state.buffer.push(all.slice(size));
      }
    }
    state.length -= chunkSize(chunk, state.objectMode);
    if (state.length < 0) {
      state.length = 0;
    }
    if (state.ended && state.buffer.length === 0 && !state.endEmitted) {
      state.endEmitted = true;
      this.emit("end");
    }
    return chunk;
  }

  pause() {
    const state = this._readableState;
    state.flowing = false;
    state.paused = true;
    return this;
  }

  resume() {
    const state = this._readableState;
    if (state.destroyed) {
      return this;
    }
    state.paused = false;
    if (state.flowing && state.buffer.length === 0) {
      return this;
    }
    state.flowing = true;
    while (state.flowing && state.buffer.length > 0) {
      const chunk = state.buffer.shift();
      state.length -= chunkSize(chunk, state.objectMode);
      this.emit("data", chunk);
    }
    if (state.flowing && !state.ended && !state.reading) {
      state.reading = true;
      this._read(state.highWaterMark);
      state.reading = false;
    }
    if (state.ended && !state.endEmitted && state.buffer.length === 0) {
      state.endEmitted = true;
      this.emit("end");
    }
    return this;
  }

  isPaused() {
    return this._readableState.paused || !this._readableState.flowing;
  }

  setEncoding(encoding) {
    this._readableState.encoding = String(encoding);
    if (this._readableState.buffer.length > 0) {
      this._readableState.buffer = this._readableState.buffer.map((chunk) =>
        typeof chunk === "string" ? chunk : decodeChunk(chunk, this._readableState.encoding));
    }
    return this;
  }

  on(event, listener) {
    super.on(event, listener);
    if (event === "data") {
      this.resume();
    } else if (event === "readable") {
      scheduleReadable(this);
    }
    return this;
  }

  addListener(event, listener) {
    return this.on(event, listener);
  }

  once(event, listener) {
    super.once(event, listener);
    if (event === "data") {
      this.resume();
    } else if (event === "readable") {
      scheduleReadable(this);
    }
    return this;
  }
}

// Node's paused-mode notification: emit `readable` once buffered data (or the
// end of the stream) is available to `read()`. Emitted on a microtask so a
// push never re-enters the code that produced the chunk.
function scheduleReadable(stream) {
  const state = stream._readableState;
  if (state === undefined || state.destroyed || state.readableScheduled) {
    return;
  }
  if (state.flowing && !state.paused) {
    return;
  }
  if (state.buffer.length === 0 && !state.ended) {
    return;
  }
  if (stream.listenerCount("readable") === 0) {
    return;
  }
  state.readableScheduled = true;
  const notify = () => {
    state.readableScheduled = false;
    if (state.destroyed || (state.flowing && !state.paused)) {
      return;
    }
    if (state.buffer.length === 0 && !state.ended) {
      return;
    }
    if (stream.listenerCount("readable") > 0) {
      stream.emit("readable");
    }
  };
  if (typeof globalThis.queueMicrotask === "function") {
    globalThis.queueMicrotask(notify);
  } else {
    Promise.resolve().then(notify);
  }
}

class Writable extends Stream {
  constructor(options = undefined) {
    const normalized = normalizeOptions(options);
    super(normalized);
    this._writableState = initWritableState(normalized);
    if (typeof normalized.write === "function") {
      this._write = normalized.write;
    }
    if (typeof normalized.final === "function") {
      this._final = normalized.final;
    }
  }

  get writable() {
    return this._writableState.writable !== false && !this._writableState.destroyed && !this._writableState.ended;
  }

  get writableEnded() {
    return this._writableState.ended;
  }

  get writableFinished() {
    return this._writableState.finished;
  }

  get writableNeedDrain() {
    return this._writableState.needDrain;
  }

  get writableLength() {
    return this._writableState.length;
  }

  get writableObjectMode() {
    return this._writableState.objectMode;
  }

  get writableHighWaterMark() {
    return this._writableState.highWaterMark;
  }

  _write(chunk, encoding, callback) {
    void chunk;
    void encoding;
    callback(new Error("Writable._write() must be implemented"));
  }

  _final(callback) {
    callback();
  }

  write(chunk, encoding = undefined, callback = undefined) {
    let options = encoding;
    let done = callback;
    if (typeof options === "function") {
      done = options;
      options = undefined;
    }
    const state = this._writableState;
    if (state.ended) {
      const error = new Error("write after end");
      if (done) {
        done(error);
      }
      this.destroy(error);
      return false;
    }
    if (chunk === null || chunk === undefined) {
      throw new TypeError("stream.write: chunk must not be null or undefined");
    }
    state.buffer.push({ chunk, encoding: options, callback: done });
    state.length += chunkSize(chunk, state.objectMode);
    const ok = state.length < state.highWaterMark && !state.needDrain;
    if (state.length >= state.highWaterMark) {
      state.needDrain = true;
    }
    processWritable(this);
    return ok;
  }

  cork() {
    return this;
  }

  uncork() {
    return this;
  }

  end(chunk = undefined, encoding = undefined, callback = undefined) {
    let value = chunk;
    let options = encoding;
    let done = callback;
    if (typeof value === "function") {
      done = value;
      value = undefined;
      options = undefined;
    } else if (typeof options === "function") {
      done = options;
      options = undefined;
    }
    if (value !== undefined && value !== null) {
      this.write(value, options);
    }
    if (done) {
      this.once("finish", done);
    }
    const state = this._writableState;
    if (state.ended) {
      return this;
    }
    state.ended = true;
    processWritable(this);
    if (!state.writing && state.buffer.length === 0) {
      finishWritable(this);
    }
    return this;
  }
}

function processWritable(stream) {
  const state = stream._writableState;
  if (state.writing || state.buffer.length === 0 || state.destroyed) {
    return;
  }
  const entry = state.buffer.shift();
  state.writing = true;
  let called = false;
  const done = (error = null) => {
    if (called) {
      return;
    }
    called = true;
    state.writing = false;
    state.length -= chunkSize(entry.chunk, state.objectMode);
    if (state.length < 0) {
      state.length = 0;
    }
    if (entry.callback) {
      entry.callback(error || null);
    }
    if (error !== null && error !== undefined) {
      state.errorEmitted = true;
      stream.destroy(error);
      return;
    }
    if (state.needDrain && state.length < state.highWaterMark) {
      state.needDrain = false;
      stream.emit("drain");
    }
    if (state.buffer.length > 0) {
      processWritable(stream);
    } else if (state.ended) {
      finishWritable(stream);
    }
  };
  try {
    stream._write(entry.chunk, entry.encoding || "utf8", done);
  } catch (error) {
    done(error);
  }
}

function finishWritable(stream) {
  const state = stream._writableState;
  if (state.finished || state.finishing || state.destroyed) {
    return;
  }
  state.finishing = true;
  let called = false;
  const done = (error = null) => {
    if (called) {
      return;
    }
    called = true;
    state.finishing = false;
    if (error !== null && error !== undefined) {
      state.errorEmitted = true;
      stream.destroy(error);
      return;
    }
    state.finished = true;
    if (stream._readableState !== undefined && !stream._allowHalfOpen && !stream._readableState.ended) {
      stream.push(null);
    }
    stream.emit("finish");
    if (state.autoDestroy && stream._autoDestroy) {
      stream._destroyed = true;
      state.destroyed = true;
      stream.emit("close");
    }
  };
  try {
    stream._final(done);
  } catch (error) {
    done(error);
  }
}

class Duplex extends Readable {
  constructor(options = undefined) {
    const normalized = normalizeOptions(options);
    super(normalized);
    this._allowHalfOpen = normalized.allowHalfOpen === true;
    this._writableState = initWritableState(normalized);
    if (typeof normalized.write === "function") {
      this._write = normalized.write;
    }
    if (typeof normalized.final === "function") {
      this._final = normalized.final;
    }
  }

  _write(chunk, encoding, callback) {
    void chunk;
    void encoding;
    callback(new Error("Duplex._write() must be implemented"));
  }
}

const writableDescriptors = Object.getOwnPropertyDescriptors(Writable.prototype);
for (const name of Object.getOwnPropertyNames(writableDescriptors)) {
  if (name === "constructor") {
    continue;
  }
  Object.defineProperty(Duplex.prototype, name, writableDescriptors[name]);
}

class Transform extends Duplex {
  constructor(options = undefined) {
    const normalized = normalizeOptions(options);
    super(normalized);
    this._transform = typeof normalized.transform === "function"
      ? normalized.transform
      : this._transform;
    this._flush = typeof normalized.flush === "function"
      ? normalized.flush
      : this._flush;
  }

  _transform(chunk, encoding, callback) {
    void encoding;
    callback(null, chunk);
  }

  _flush(callback) {
    callback();
  }

  _write(chunk, encoding, callback) {
    let called = false;
    const done = (error = null, data = undefined) => {
      if (called) {
        return;
      }
      called = true;
      if (error === null || error === undefined) {
        if (data !== undefined && data !== null) {
          this.push(data);
        }
        callback();
      } else {
        callback(error);
      }
    };
    try {
      this._transform(chunk, encoding, done);
    } catch (error) {
      done(error);
    }
  }

  _final(callback) {
    let called = false;
    const done = (error = null, data = undefined) => {
      if (called) {
        return;
      }
      called = true;
      if (data !== undefined && data !== null) {
        this.push(data);
      }
      if (error !== null && error !== undefined) {
        callback(error);
        return;
      }
      this.push(null);
      callback();
    };
    try {
      this._flush(done);
    } catch (error) {
      done(error);
    }
  }
}

class PassThrough extends Transform {
  _transform(chunk, encoding, callback) {
    void encoding;
    callback(null, chunk);
  }
}

export function pipeline(...argumentsList) {
  let callback = null;
  const streams = argumentsList.slice();
  if (streams.length > 1 && typeof streams[streams.length - 1] === "function") {
    callback = streams.pop();
  }
  if (streams.length === 0) {
    throw new TypeError("stream.pipeline: expected at least one stream");
  }
  let failed = false;
  const fail = (error) => {
    if (failed) {
      return;
    }
    failed = true;
    for (const stream of streams) {
      if (stream && typeof stream.destroy === "function") {
        stream.destroy(error);
      }
    }
    if (callback) {
      callback(error);
    }
  };
  for (let index = 0; index < streams.length; index++) {
    const stream = streams[index];
    if (!stream || typeof stream.on !== "function") {
      fail(new TypeError("stream.pipeline: every argument must be a stream"));
      return streams[streams.length - 1];
    }
    stream.on("error", fail);
    if (index + 1 < streams.length) {
      stream.pipe(streams[index + 1]);
    }
  }
  const destination = streams[streams.length - 1];
  if (callback) {
    if (destination.writableFinished) {
      callback(null);
    } else {
      destination.once("finish", () => {
        if (!failed) {
          callback(null);
        }
      });
      destination.once("end", () => {
        if (!failed) {
          callback(null);
        }
      });
    }
  }
  return destination;
}

export function finished(stream, callback = undefined) {
  let called = false;
  const done = (error = null) => {
    if (called) {
      return;
    }
    called = true;
    stream.removeListener("end", onEnd);
    stream.removeListener("finish", onFinish);
    stream.removeListener("close", onClose);
    stream.removeListener("error", onError);
    if (callback) {
      callback(error);
    }
  };
  const onEnd = () => done();
  const onFinish = () => done();
  const onClose = () => done();
  const onError = (error) => done(error);
  stream.once("end", onEnd);
  stream.once("finish", onFinish);
  stream.once("close", onClose);
  stream.once("error", onError);
  return () => done();
}

export { Stream, Readable, Writable, Duplex, Transform, PassThrough };

export default {
  Stream,
  Readable,
  Writable,
  Duplex,
  Transform,
  PassThrough,
  pipeline,
  finished,
};
