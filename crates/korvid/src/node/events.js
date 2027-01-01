// node:events — EventEmitter and the one-shot helpers commonly used by
// libraries built against Node.

export class EventEmitter {
  constructor() {
    this._events = new Map();
    this._maxListeners = 10;
  }

  setMaxListeners(count) {
    const value = Number(count);
    if (!Number.isFinite(value) || value < 0) {
      throw new RangeError("setMaxListeners: count must be a non-negative number");
    }
    this._maxListeners = value;
    return this;
  }

  getMaxListeners() {
    return this._maxListeners;
  }

  _add(event, listener, prepend, once) {
    if (typeof listener !== "function") {
      throw new TypeError("EventEmitter: listener must be a function");
    }
    const name = String(event);
    let entries = this._events.get(name);
    if (entries === undefined) {
      entries = [];
      this._events.set(name, entries);
    }
    const entry = { listener: listener, once: once };
    if (prepend) {
      entries.unshift(entry);
    } else {
      entries.push(entry);
    }
    return this;
  }

  on(event, listener) {
    return this._add(event, listener, false, false);
  }

  addListener(event, listener) {
    return this._add(event, listener, false, false);
  }

  prependListener(event, listener) {
    return this._add(event, listener, true, false);
  }

  once(event, listener) {
    return this._add(event, listener, false, true);
  }

  prependOnceListener(event, listener) {
    return this._add(event, listener, true, true);
  }

  off(event, listener) {
    return this.removeListener(event, listener);
  }

  removeListener(event, listener) {
    const name = String(event);
    const entries = this._events.get(name);
    if (entries === undefined) {
      return this;
    }
    for (let index = entries.length - 1; index >= 0; index--) {
      if (entries[index].listener === listener) {
        entries.splice(index, 1);
        break;
      }
    }
    if (entries.length === 0) {
      this._events.delete(name);
    }
    return this;
  }

  removeAllListeners(event = undefined) {
    if (event === undefined) {
      this._events.clear();
    } else {
      this._events.delete(String(event));
    }
    return this;
  }

  emit(event, ...args) {
    const name = String(event);
    const entries = this._events.get(name);
    if (entries === undefined || entries.length === 0) {
      if (name === "error") {
        const error = args.length > 0 && args[0] instanceof Error ? args[0] : new Error("Unhandled error");
        throw error;
      }
      return false;
    }
    const snapshot = entries.slice();
    for (let index = 0; index < snapshot.length; index++) {
      const entry = snapshot[index];
      if (entry.once) {
        this.removeListener(name, entry.listener);
      }
      entry.listener.apply(this, args);
    }
    return true;
  }

  listeners(event) {
    const entries = this._events.get(String(event));
    if (entries === undefined) {
      return [];
    }
    return entries.map(function (entry) {
      return entry.listener;
    });
  }

  rawListeners(event) {
    return this.listeners(event);
  }

  listenerCount(event) {
    const entries = this._events.get(String(event));
    return entries === undefined ? 0 : entries.length;
  }

  eventNames() {
    const names = [];
    for (const name of this._events.keys()) {
      const entries = this._events.get(name);
      if (entries !== undefined && entries.length > 0) {
        names.push(name);
      }
    }
    return names;
  }
}

export function once(emitter, name, options = undefined) {
  if (emitter === null || emitter === undefined || typeof emitter.once !== "function") {
    throw new TypeError("events.once: emitter must be an EventEmitter");
  }
  const event = String(name);
  const signal = options !== undefined && options !== null ? options.signal : undefined;
  return new Promise(function (resolve, reject) {
    if (signal !== undefined && signal !== null && signal.aborted) {
      reject(signal.reason === undefined ? new Error("The operation was aborted") : signal.reason);
      return;
    }
    function cleanup() {
      if (typeof emitter.removeListener === "function") {
        emitter.removeListener(event, onEvent);
        emitter.removeListener("error", onError);
      }
      if (signal !== undefined && signal !== null && typeof signal.removeEventListener === "function") {
        signal.removeEventListener("abort", onAbort);
      }
    }
    function onEvent(...args) {
      cleanup();
      resolve(args);
    }
    function onError(error) {
      cleanup();
      reject(error);
    }
    function onAbort() {
      cleanup();
      reject(signal.reason === undefined ? new Error("The operation was aborted") : signal.reason);
    }
    emitter.once(event, onEvent);
    if (event !== "error") {
      emitter.once("error", onError);
    }
    if (signal !== undefined && signal !== null && typeof signal.addEventListener === "function") {
      signal.addEventListener("abort", onAbort, { once: true });
    }
  });
}

// Node's `require("events")` is the EventEmitter constructor itself, with the
// module functions attached as properties; CommonJS consumers extend it and
// call `events.once(...)` through the default import.
EventEmitter.EventEmitter = EventEmitter;
EventEmitter.once = once;

export { EventEmitter as default };
