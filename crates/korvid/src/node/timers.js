// node:timers — Node-style timer objects over Slag's timer globals. Slag's
// setTimeout/setInterval return numeric ids and ignore extra callback
// arguments; these wrappers pass arguments through and expose ref/unref/
// refresh/destroy, while still clearing by numeric id.

function delayMs(delay) {
  const value = Number(delay);
  if (!Number.isFinite(value) || value < 0) {
    return 0;
  }
  return value;
}

function rawClear(id) {
  if (typeof id !== "number") {
    return;
  }
  if (typeof globalThis.clearTimeout === "function") {
    globalThis.clearTimeout(id);
  }
  if (typeof globalThis.clearInterval === "function") {
    globalThis.clearInterval(id);
  }
}

export class Timeout {
  constructor(callback, delay, args, repeat) {
    this._id = 0;
    this._callback = callback;
    this._args = args;
    this._delay = delay;
    this._repeat = repeat;
    this._refed = true;
    this._destroyed = false;
    this._schedule();
  }

  _schedule() {
    const self = this;
    const run = function () {
      self._callback.apply(self, self._args);
    };
    this._id = this._repeat
      ? globalThis.setInterval(run, this._delay)
      : globalThis.setTimeout(run, this._delay);
  }

  ref() {
    this._refed = true;
    return this;
  }

  unref() {
    this._refed = false;
    return this;
  }

  hasRef() {
    return this._refed;
  }

  refresh() {
    if (!this._destroyed) {
      rawClear(this._id);
      this._schedule();
    }
    return this;
  }

  close() {
    return this.destroy();
  }

  destroy() {
    if (!this._destroyed) {
      this._destroyed = true;
      rawClear(this._id);
    }
    return this;
  }

  [Symbol.toPrimitive]() {
    return this._id;
  }
}

export class Immediate extends Timeout {
  constructor(callback, args) {
    super(callback, 0, args, false);
  }
}

export function setTimeout(callback, delay = 0, ...args) {
  if (typeof callback !== "function") {
    throw new TypeError("setTimeout: callback must be a function");
  }
  return new Timeout(callback, delayMs(delay), args, false);
}

export function clearTimeout(timer) {
  if (timer instanceof Timeout) {
    timer.destroy();
    return;
  }
  if (typeof timer === "number") {
    rawClear(timer);
  } else if (timer !== null && timer !== undefined && typeof timer.destroy === "function") {
    timer.destroy();
  }
}

export function setInterval(callback, delay = 0, ...args) {
  if (typeof callback !== "function") {
    throw new TypeError("setInterval: callback must be a function");
  }
  return new Timeout(callback, delayMs(delay), args, true);
}

export function clearInterval(timer) {
  clearTimeout(timer);
}

export function setImmediate(callback, ...args) {
  if (typeof callback !== "function") {
    throw new TypeError("setImmediate: callback must be a function");
  }
  return new Immediate(callback, args);
}

export function clearImmediate(immediate) {
  clearTimeout(immediate);
}

export function queueMicrotask(callback) {
  if (typeof callback !== "function") {
    throw new TypeError("queueMicrotask: callback must be a function");
  }
  if (typeof globalThis.queueMicrotask === "function") {
    return globalThis.queueMicrotask(callback);
  }
  Promise.resolve().then(callback);
}

export default {
  Timeout,
  Immediate,
  setTimeout,
  clearTimeout,
  setInterval,
  clearInterval,
  setImmediate,
  clearImmediate,
  queueMicrotask,
};
