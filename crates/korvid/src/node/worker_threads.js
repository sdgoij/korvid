// node:worker_threads — Worker, MessageChannel/MessagePort, parentPort and
// workerData over the host's worker-thread bridge (ADR 032). Messages cross
// realms as the JSON structured-clone subset: primitives, arrays, plain
// objects, Date/RegExp/Error, Map/Set and binary views as base64. MessagePorts
// and ArrayBuffers can be transferred: ports move their endpoint id, and
// ArrayBuffers detach the sender's buffer after the bytes are copied into the
// message.

import { EventEmitter } from "node:events";
import { Buffer } from "node:buffer";
import { _currentContextId, _runWithContext } from "node:async_hooks";

const portWrappers = new Map();
const workerHandles = new Map();

function bridge() {
  const native = globalThis.__korvid;
  if (
    native === undefined ||
    native === null ||
    typeof native.portCreate !== "function" ||
    typeof native.workerSpawn !== "function"
  ) {
    throw new Error("korvid: node:worker_threads is not available in this host");
  }
  return native;
}

function dataCloneError(message) {
  const error = new Error(message);
  error.name = "DataCloneError";
  return error;
}

function isPort(value) {
  return value !== null && typeof value === "object" && value.__korvidPort === true;
}

function isSharedArrayBufferValue(value) {
  return typeof SharedArrayBuffer === "function" && value instanceof SharedArrayBuffer;
}

function decodeDataUrl(href) {
  const comma = href.indexOf(",");
  if (comma === -1) {
    throw new TypeError("Worker: invalid data URL");
  }
  const header = href.slice(5, comma);
  const payload = href.slice(comma + 1);
  const parts = header.split(";");
  const mediaType = (parts[0] || "").toLowerCase();
  if (mediaType !== "" && mediaType !== "text/javascript" && mediaType !== "application/javascript") {
    throw new TypeError("Worker: data URL must use a JavaScript media type");
  }
  if (parts.slice(1).some((part) => part.toLowerCase() === "base64")) {
    return Buffer.from(payload, "base64").toString("utf8");
  }
  try {
    return decodeURIComponent(payload);
  } catch (error) {
    void error;
    throw new TypeError("Worker: invalid percent-encoding in data URL");
  }
}

function encodeBytes(bytes) {
  return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64");
}

function decodeBytes(text) {
  const buffer = Buffer.from(text, "base64");
  const out = new Uint8Array(buffer.length);
  out.set(buffer);
  return out;
}

const TYPED_ARRAYS = {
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

function encodeClone(value, transfers, seen, shared) {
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
    throw dataCloneError(type + " values cannot be cloned");
  }
  if (isPort(value)) {
    if (value._detached || value._closed) {
      throw dataCloneError("MessagePort is detached or closed");
    }
    if (!transfers.includes(value)) {
      throw dataCloneError("MessagePort could not be cloned; pass it in the transfer list");
    }
    return ["p", value._portId];
  }
  const existing = seen.get(value);
  if (existing !== undefined) {
    return ["x", existing];
  }
  const id = seen.size;
  seen.set(value, id);
  if (isSharedArrayBufferValue(value)) {
    let index = shared.indexOf(value);
    if (index === -1) {
      index = shared.length;
      shared.push(value);
    }
    return ["S", index];
  }
  if (value instanceof ArrayBuffer) {
    if (value.detached === true) {
      throw dataCloneError("ArrayBuffer is detached and could not be cloned");
    }
    return ["y", encodeBytes(new Uint8Array(value))];
  }
  if (ArrayBuffer.isView(value)) {
    if (isSharedArrayBufferValue(value.buffer)) {
      const name =
        value.constructor !== undefined && typeof value.constructor.name === "string"
          ? value.constructor.name
          : "Uint8Array";
      return ["W", name, encodeClone(value.buffer, transfers, seen, shared), value.byteOffset, value.byteLength];
    }
    if (value.buffer !== null && value.buffer !== undefined && value.buffer.detached === true) {
      throw dataCloneError("ArrayBuffer is detached and could not be cloned");
    }
    if (Buffer.isBuffer(value) || value instanceof Uint8Array) {
      return ["b", encodeBytes(value)];
    }
    const name = value.constructor !== undefined && typeof value.constructor.name === "string"
      ? value.constructor.name
      : "Uint8Array";
    return ["v", name, encodeBytes(new Uint8Array(value.buffer, value.byteOffset, value.byteLength))];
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
      encoded.push(encodeClone(value.cause, transfers, seen, shared));
    }
    return encoded;
  }
  if (Array.isArray(value)) {
    const items = [];
    for (const item of value) {
      items.push(encodeClone(item, transfers, seen, shared));
    }
    return ["a", items];
  }
  if (value instanceof Map) {
    const entries = [];
    for (const [key, item] of value) {
      entries.push([encodeClone(key, transfers, seen, shared), encodeClone(item, transfers, seen, shared)]);
    }
    return ["m", entries];
  }
  if (value instanceof Set) {
    const items = [];
    for (const item of value) {
      items.push(encodeClone(item, transfers, seen, shared));
    }
    return ["s", items];
  }
  const entries = [];
  for (const key of Object.keys(value)) {
    entries.push([key, encodeClone(value[key], transfers, seen, shared)]);
  }
  return ["o", entries];
}

function decodeClone(encoded, nodes = [], shared = []) {
  if (encoded === null) {
    return null;
  }
  if (!Array.isArray(encoded)) {
    return encoded;
  }
  const tag = encoded[0];
  switch (tag) {
    case "u":
      return undefined;
    case "n":
      return encoded[1] === "NaN" ? NaN : encoded[1] === "Infinity" ? Infinity : -Infinity;
    case "i":
      return BigInt(encoded[1]);
    case "x":
      return nodes[encoded[1]];
    case "p":
      return ensurePort(encoded[1]);
    case "S": {
      const buffer = shared[encoded[1]];
      nodes.push(buffer);
      return buffer;
    }
    case "W": {
      // The encoder registered the view before encoding its buffer, so reserve
      // the view's node slot before decoding the buffer to keep ids aligned.
      const slot = nodes.length;
      nodes.push(null);
      const buffer = decodeClone(encoded[2], nodes, shared);
      const name = encoded[1];
      const offset = encoded[3];
      const byteLength = encoded[4];
      const Constructor = TYPED_ARRAYS[name];
      let view;
      if (name === "DataView" && typeof DataView === "function") {
        view = new DataView(buffer, offset, byteLength);
      } else if (typeof Constructor === "function" && Constructor !== DataView) {
        view = new Constructor(buffer, offset, byteLength / Constructor.BYTES_PER_ELEMENT);
      } else {
        view = new Uint8Array(buffer, offset, byteLength);
      }
      nodes[slot] = view;
      return view;
    }
    case "b": {
      const bytes = decodeBytes(encoded[1]);
      nodes.push(bytes);
      return bytes;
    }
    case "y": {
      const bytes = decodeBytes(encoded[1]);
      const buffer = new ArrayBuffer(bytes.length);
      new Uint8Array(buffer).set(bytes);
      nodes.push(buffer);
      return buffer;
    }
    case "v": {
      const bytes = decodeBytes(encoded[2]);
      const Constructor = TYPED_ARRAYS[encoded[1]];
      let view = bytes;
      if (typeof Constructor === "function") {
        const buffer = new ArrayBuffer(bytes.length);
        new Uint8Array(buffer).set(bytes);
        view = new Constructor(buffer);
      }
      nodes.push(view);
      return view;
    }
    case "d": {
      const date = new Date(encoded[1]);
      nodes.push(date);
      return date;
    }
    case "r": {
      const regexp = new RegExp(encoded[1], encoded[2]);
      nodes.push(regexp);
      return regexp;
    }
    case "e": {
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
        error.cause = decodeClone(encoded[4], nodes, shared);
      }
      return error;
    }
    case "a": {
      const items = [];
      nodes.push(items);
      for (const item of encoded[1]) {
        items.push(decodeClone(item, nodes, shared));
      }
      return items;
    }
    case "m": {
      const map = new Map();
      nodes.push(map);
      for (const [key, item] of encoded[1]) {
        map.set(decodeClone(key, nodes, shared), decodeClone(item, nodes, shared));
      }
      return map;
    }
    case "s": {
      const set = new Set();
      nodes.push(set);
      for (const item of encoded[1]) {
        set.add(decodeClone(item, nodes, shared));
      }
      return set;
    }
    case "o": {
      const object = {};
      nodes.push(object);
      for (const [key, item] of encoded[1]) {
        object[key] = decodeClone(item, nodes, shared);
      }
      return object;
    }
    default:
      throw dataCloneError("unsupported clone tag `" + String(tag) + "`");
  }
}

function ensurePort(portId) {
  let port = portWrappers.get(portId);
  if (port !== undefined && (port._closed || port._detached)) {
    port = undefined;
  }
  if (port === undefined) {
    port = new MessagePort(portId, true);
    portWrappers.set(portId, port);
  }
  return port;
}

export class MessagePort extends EventEmitter {
  constructor(portId, internal = false) {
    super();
    if (internal !== true) {
      throw new TypeError("MessagePort cannot be constructed directly; use MessageChannel");
    }
    this.__korvidPort = true;
    this._portId = portId;
    this._started = false;
    this._closed = false;
    this._detached = false;
    this._manualUnref = false;
    this._onmessage = null;
    this._onmessageWrapper = null;
    this._eventListeners = new Map();
    this._messages = [];
    this._asyncContext = _currentContextId();
    portWrappers.set(portId, this);
  }

  _start() {
    if (this._closed || this._detached) {
      return;
    }
    this._started = true;
    if (!this._manualUnref) {
      bridge().portRef(this._portId, true);
    }
    this._flushMessages();
  }

  _deliver(value) {
    if (this._closed || this._detached) {
      return;
    }
    _runWithContext(this._asyncContext, () => {
      this._messages.push(value);
      this._flushMessages();
    });
  }

  _flushMessages() {
    if (!this._started || this._closed || this._detached) {
      return;
    }
    while (this._messages.length > 0 && this.listenerCount("message") > 0) {
      this.emit("message", this._messages.shift());
    }
  }

  _takeMessage() {
    if (this._closed || this._detached) {
      return undefined;
    }
    if (this._messages.length === 0) {
      return undefined;
    }
    return { message: this._messages.shift() };
  }

  ref() {
    this._manualUnref = false;
    if (!this._closed && !this._detached) {
      bridge().portRef(this._portId, true);
    }
    return this;
  }

  unref() {
    this._manualUnref = true;
    if (!this._closed && !this._detached) {
      bridge().portRef(this._portId, false);
    }
    return this;
  }

  on(event, listener) {
    super.on(event, listener);
    if (String(event) === "message") {
      this._start();
    }
    return this;
  }

  addListener(event, listener) {
    return this.on(event, listener);
  }

  once(event, listener) {
    super.once(event, listener);
    if (String(event) === "message") {
      this._start();
    }
    return this;
  }

  prependListener(event, listener) {
    super.prependListener(event, listener);
    if (String(event) === "message") {
      this._start();
    }
    return this;
  }

  prependOnceListener(event, listener) {
    super.prependOnceListener(event, listener);
    if (String(event) === "message") {
      this._start();
    }
    return this;
  }

  start() {
    this._start();
  }

  postMessage(value, transferList = undefined) {
    if (this._closed || this._detached) {
      throw new Error("MessagePort is closed");
    }
    const transfers = [];
    const buffers = [];
    if (transferList !== undefined && transferList !== null) {
      if (!Array.isArray(transferList)) {
        throw new TypeError("MessagePort.postMessage: transferList must be an array");
      }
      for (const item of transferList) {
        if (isPort(item)) {
          if (item._detached || item._closed) {
            throw dataCloneError("MessagePort is detached or closed");
          }
          if (transfers.includes(item)) {
            throw dataCloneError("duplicate MessagePort in transfer list");
          }
          if (item === this) {
            throw dataCloneError("cannot transfer the MessagePort being posted to");
          }
          transfers.push(item);
        } else if (item instanceof ArrayBuffer) {
          if (item.detached === true) {
            throw dataCloneError("ArrayBuffer is detached and could not be transferred");
          }
          if (buffers.includes(item)) {
            throw dataCloneError("duplicate ArrayBuffer in transfer list");
          }
          buffers.push(item);
        } else {
          throw new TypeError("MessagePort.postMessage: transferList entries must be ArrayBuffer or MessagePort values");
        }
      }
    }
    const shared = [];
    const data = JSON.stringify(encodeClone(value, transfers, new Map(), shared));
    const transferIds = transfers.map((port) => port._portId);
    bridge().portPost(this._portId, data, JSON.stringify(transferIds), ...shared);
    for (const buffer of buffers) {
      buffer.transfer();
    }
    for (const port of transfers) {
      port._detached = true;
      port._started = false;
      port._onmessage = null;
    }
  }

  close() {
    if (this._closed) {
      return;
    }
    this._closed = true;
    if (!this._detached) {
      bridge().portClose(this._portId);
    }
    this.emit("close");
  }

  get onmessage() {
    return this._onmessage;
  }

  set onmessage(handler) {
    if (this._onmessageWrapper !== null) {
      super.removeListener("message", this._onmessageWrapper);
      this._onmessageWrapper = null;
    }
    this._onmessage = typeof handler === "function" ? handler : null;
    if (this._onmessage !== null) {
      const self = this;
      this._onmessageWrapper = function (value) {
        self._onmessage.call(self, { type: "message", data: value, target: self, currentTarget: self });
      };
      super.on("message", this._onmessageWrapper);
      this._start();
    }
  }

  addEventListener(type, listener, options = undefined) {
    void options;
    if (String(type) !== "message" || listener === null || listener === undefined) {
      return;
    }
    const existing = this._eventListeners.get(listener);
    if (existing !== undefined) {
      return;
    }
    const self = this;
    const wrapper = function (value) {
      const event = { type: "message", data: value, target: self, currentTarget: self };
      if (typeof listener === "function") {
        listener.call(self, event);
      } else if (typeof listener.handleEvent === "function") {
        listener.handleEvent(event);
      }
    };
    this._eventListeners.set(listener, wrapper);
    super.on("message", wrapper);
    this._start();
  }

  removeEventListener(type, listener, options = undefined) {
    void options;
    if (String(type) !== "message") {
      return;
    }
    const wrapper = this._eventListeners.get(listener);
    if (wrapper !== undefined) {
      this._eventListeners.delete(listener);
      super.removeListener("message", wrapper);
    }
  }
}

export class MessageChannel {
  constructor() {
    const ids = JSON.parse(bridge().portCreate());
    this.port1 = new MessagePort(ids[0], true);
    this.port2 = new MessagePort(ids[1], true);
  }
}

export function receiveMessageOnPort(port) {
  if (!isPort(port)) {
    throw new TypeError("receiveMessageOnPort: port must be a MessagePort");
  }
  return port._takeMessage();
}

export class Worker extends EventEmitter {
  constructor(filename, options = undefined) {
    super();
    let source = filename;
    if (source !== null && typeof source === "object" && typeof source.href === "string") {
      source = source.href;
    }
    if (typeof source !== "string" || source.length === 0) {
      throw new TypeError("Worker: filename must be a non-empty string or URL");
    }
    if (
      options !== undefined &&
      options !== null &&
      (typeof options !== "object" || Array.isArray(options))
    ) {
      throw new TypeError("Worker: options must be an object");
    }
    const normalized = options === undefined || options === null ? {} : options;
    const evalSource = normalized.eval === true;
    let code = null;
    if (evalSource) {
      code = source;
    } else if (source.slice(0, 5).toLowerCase() === "data:") {
      code = decodeDataUrl(source);
    }
    let stackSizeMb;
    let maxOldGenerationSizeMb;
    let maxYoungGenerationSizeMb;
    if (normalized.resourceLimits !== undefined && normalized.resourceLimits !== null) {
      if (typeof normalized.resourceLimits !== "object" || Array.isArray(normalized.resourceLimits)) {
        throw new TypeError("Worker: resourceLimits must be an object");
      }
      if (normalized.resourceLimits.stackSizeMb !== undefined) {
        const value = normalized.resourceLimits.stackSizeMb;
        if (typeof value !== "number" || !Number.isFinite(value)) {
          throw new TypeError("Worker: resourceLimits.stackSizeMb must be a finite number");
        }
        if (value <= 0) {
          throw new RangeError("Worker: resourceLimits.stackSizeMb must be positive");
        }
        stackSizeMb = value;
      }
      if (normalized.resourceLimits.maxOldGenerationSizeMb !== undefined) {
        const value = normalized.resourceLimits.maxOldGenerationSizeMb;
        if (typeof value !== "number" || !Number.isFinite(value)) {
          throw new TypeError("Worker: resourceLimits.maxOldGenerationSizeMb must be a finite number");
        }
        if (value <= 0) {
          throw new RangeError("Worker: resourceLimits.maxOldGenerationSizeMb must be positive");
        }
        maxOldGenerationSizeMb = value;
      }
      if (normalized.resourceLimits.maxYoungGenerationSizeMb !== undefined) {
        const value = normalized.resourceLimits.maxYoungGenerationSizeMb;
        if (typeof value !== "number" || !Number.isFinite(value)) {
          throw new TypeError("Worker: resourceLimits.maxYoungGenerationSizeMb must be a finite number");
        }
        if (value <= 0) {
          throw new RangeError("Worker: resourceLimits.maxYoungGenerationSizeMb must be positive");
        }
        maxYoungGenerationSizeMb = value;
      }
    }
    const shared = [];
    const encodedData = encodeClone(normalized.workerData, [], new Map(), shared);
    const payload = JSON.stringify({
      workerData: JSON.stringify(encodedData),
      name: typeof normalized.name === "string" ? normalized.name : undefined,
      code: code === null ? undefined : code,
      stackSizeMb: stackSizeMb,
      maxOldGenerationSizeMb: maxOldGenerationSizeMb,
      maxYoungGenerationSizeMb: maxYoungGenerationSizeMb,
    });
    const info = JSON.parse(bridge().workerSpawn(source, payload, ...shared));
    this._id = info.id;
    this.threadId = info.threadId;
    this._asyncContext = _currentContextId();
    this._port = new MessagePort(info.portId, true);
    this._port.on("message", (value) => {
      this.emit("message", value);
    });
    // The Worker handle itself is the reference; its internal port must not
    // hold the host pump open after `worker.unref()`.
    this._port.unref();
    this._exited = false;
    this._exitCode = null;
    this._onlineEmitted = false;
    this._terminateResolve = null;
    this._terminatePromise = null;
    workerHandles.set(this._id, this);
    if (typeof queueMicrotask === "function") {
      const self = this;
      queueMicrotask(function () {
        if (!self._exited && !self._onlineEmitted) {
          self._onlineEmitted = true;
          self.emit("online");
        }
      });
    }
  }

  postMessage(value, transferList = undefined) {
    this._port.postMessage(value, transferList);
  }

  terminate() {
    if (this._exited) {
      return Promise.resolve(this._exitCode === null ? 0 : this._exitCode);
    }
    if (this._terminatePromise !== null) {
      return this._terminatePromise;
    }
    const self = this;
    this._terminatePromise = new Promise(function (resolve) {
      self._terminateResolve = resolve;
      try {
        bridge().workerTerminate(self._id);
      } catch (error) {
        void error;
        self._terminateResolve = null;
        self._terminatePromise = null;
        resolve(1);
      }
    });
    return this._terminatePromise;
  }

  ref() {
    try {
      bridge().workerRef(this._id, true);
    } catch (error) {
      void error;
    }
    return this;
  }

  unref() {
    try {
      bridge().workerRef(this._id, false);
    } catch (error) {
      void error;
    }
    return this;
  }

  _onError(message) {
    _runWithContext(this._asyncContext, () => {
      this.emit("error", message instanceof Error ? message : new Error(String(message)));
    });
  }

  _onExit(code) {
    if (this._exited) {
      return;
    }
    _runWithContext(this._asyncContext, () => {
      this._exited = true;
      this._exitCode = code;
      workerHandles.delete(this._id);
      if (!this._onlineEmitted) {
        this._onlineEmitted = true;
        this.emit("online");
      }
      this.emit("exit", code);
      if (this._terminateResolve !== null) {
        const resolve = this._terminateResolve;
        this._terminateResolve = null;
        resolve(code);
      }
    });
  }
}

globalThis.__korvid_worker_event = function (eventsJson, sharedValues) {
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
    if (event === null || typeof event !== "object") {
      continue;
    }
    if (event.type === "portMessage") {
      const port = ensurePort(event.portId);
      if (Array.isArray(event.ports)) {
        for (const portId of event.ports) {
          ensurePort(portId);
        }
      }
      const shared =
        Array.isArray(event.shared) && Array.isArray(sharedValues)
          ? sharedValues.slice(event.shared[0], event.shared[0] + event.shared[1])
          : [];
      let value;
      try {
        value = decodeClone(JSON.parse(event.data), [], shared);
      } catch (error) {
        void error;
        continue;
      }
      port._deliver(value);
    } else if (event.type === "workerError") {
      const worker = workerHandles.get(event.workerId);
      if (worker !== undefined) {
        worker._onError(event.message);
      }
    } else if (event.type === "workerExit") {
      const worker = workerHandles.get(event.workerId);
      if (worker !== undefined) {
        worker._onExit(event.code);
      }
    }
  }
};

let workerId = globalThis.__korvid_worker_id;

export let isMainThread = workerId === undefined || workerId === null;
export let parentPort = isMainThread ? null : ensurePort(globalThis.__korvid_worker_parent_port);
export let workerData = isMainThread
  ? null
  : decodeClone(
      JSON.parse(globalThis.__korvid_worker_data_json),
      [],
      globalThis.__korvid_worker_data_shared || [],
    );
export let threadId = isMainThread ? 0 : workerId;

// A compiled snapshot evaluates this module in the main realm at build time;
// a worker realm restoring it refreshes the live bindings after its worker
// globals are installed.
globalThis.__korvid_worker_threads_refresh = function () {
  workerId = globalThis.__korvid_worker_id;
  isMainThread = workerId === undefined || workerId === null;
  parentPort = isMainThread ? null : ensurePort(globalThis.__korvid_worker_parent_port);
  workerData = isMainThread
    ? null
    : decodeClone(
        JSON.parse(globalThis.__korvid_worker_data_json),
        [],
        globalThis.__korvid_worker_data_shared || [],
      );
  threadId = isMainThread ? 0 : workerId;
};

if (globalThis.MessageChannel === undefined) {
  globalThis.MessageChannel = MessageChannel;
}
if (globalThis.MessagePort === undefined) {
  globalThis.MessagePort = MessagePort;
}

export default {
  Worker,
  MessageChannel,
  MessagePort,
  receiveMessageOnPort,
  isMainThread,
  parentPort,
  workerData,
  threadId,
};
