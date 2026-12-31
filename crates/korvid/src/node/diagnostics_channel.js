// node:diagnostics_channel — named publish/subscribe channels and a basic
// tracing channel. Channels are process-local JS state; there is no async
// context or store snapshot propagation between callbacks.

const channels = new Map();

function invalidArgType(name, expected, actual) {
  const error = new TypeError(
    'The "' +
      name +
      '" argument must be of type ' +
      expected +
      ". Received " +
      (actual === null ? "null" : typeof actual),
  );
  error.code = "ERR_INVALID_ARG_TYPE";
  return error;
}

function validateName(name) {
  if (typeof name !== "string") {
    throw invalidArgType("name", "string", name);
  }
}

function validateListener(listener, label = "listener") {
  if (typeof listener !== "function") {
    throw invalidArgType(label, "function", listener);
  }
}

function reportSubscriberError(channelName, error) {
  const message =
    'diagnostics_channel subscriber for "' +
    channelName +
    '" threw: ' +
    (error !== null && typeof error === "object" && typeof error.message === "string"
      ? error.message
      : String(error));
  const consoleObject = globalThis.console;
  if (
    consoleObject !== undefined &&
    consoleObject !== null &&
    typeof consoleObject.error === "function"
  ) {
    consoleObject.error(message);
  }
}

export class Channel {
  constructor(name) {
    validateName(name);
    this._name = name;
    this._subscribers = new Set();
  }

  get name() {
    return this._name;
  }

  get hasSubscribers() {
    return this._subscribers.size > 0;
  }

  subscribe(listener) {
    validateListener(listener);
    if (this._subscribers.has(listener)) {
      return false;
    }
    this._subscribers.add(listener);
    return true;
  }

  unsubscribe(listener) {
    validateListener(listener);
    return this._subscribers.delete(listener);
  }

  publish(message, name = this._name) {
    if (this._subscribers.size === 0) {
      return;
    }
    for (const listener of Array.from(this._subscribers)) {
      try {
        listener(message, name);
      } catch (error) {
        reportSubscriberError(this._name, error);
      }
    }
  }
}

const CHANNEL_KEYS = ["start", "end", "asyncStart", "asyncEnd", "error"];

function normalizeTraceContext(context) {
  if (context === undefined) {
    return {};
  }
  if (context === null || (typeof context !== "object" && typeof context !== "function")) {
    throw invalidArgType("context", "object", context);
  }
  return context;
}

class TracingChannel {
  constructor(name) {
    validateName(name);
    this.name = name;
    this.start = channel(name + ":start");
    this.end = channel(name + ":end");
    this.asyncStart = channel(name + ":asyncStart");
    this.asyncEnd = channel(name + ":asyncEnd");
    this.error = channel(name + ":error");
  }

  get hasSubscribers() {
    for (const key of CHANNEL_KEYS) {
      if (this[key].hasSubscribers) {
        return true;
      }
    }
    return false;
  }

  _forEachSubscriber(subscribers, action) {
    if (subscribers === null || typeof subscribers !== "object") {
      throw invalidArgType("subscribers", "object", subscribers);
    }
    let changed = false;
    for (const key of CHANNEL_KEYS) {
      const listener = subscribers[key];
      if (listener === undefined) {
        continue;
      }
      validateListener(listener, "subscribers." + key);
      if (action(this[key], listener)) {
        changed = true;
      }
    }
    return changed;
  }

  subscribe(subscribers) {
    this._forEachSubscriber(subscribers, (channelObject, listener) => channelObject.subscribe(listener));
    return true;
  }

  unsubscribe(subscribers) {
    return this._forEachSubscriber(subscribers, (channelObject, listener) =>
      channelObject.unsubscribe(listener),
    );
  }

  traceSync(fn, context = undefined, thisArg = undefined, ...args) {
    validateListener(fn, "fn");
    const trace = normalizeTraceContext(context);
    this.start.publish(trace);
    let result;
    try {
      result = fn.apply(thisArg, args);
    } catch (error) {
      trace.error = error;
      this.error.publish(trace);
      throw error;
    }
    trace.result = result;
    this.end.publish(trace);
    return result;
  }

  tracePromise(fn, context = undefined, thisArg = undefined, ...args) {
    validateListener(fn, "fn");
    const trace = normalizeTraceContext(context);
    this.start.publish(trace);
    let promise;
    try {
      promise = fn.apply(thisArg, args);
    } catch (error) {
      trace.error = error;
      this.error.publish(trace);
      throw error;
    }
    this.asyncStart.publish(trace);
    return Promise.resolve(promise).then(
      (value) => {
        trace.result = value;
        this.end.publish(trace);
        this.asyncEnd.publish(trace);
        return value;
      },
      (error) => {
        trace.error = error;
        this.error.publish(trace);
        this.asyncEnd.publish(trace);
        throw error;
      },
    );
  }

  traceCallback(fn, position, context = undefined, thisArg = undefined, ...args) {
    validateListener(fn, "fn");
    if (!Number.isInteger(position) || position < 0) {
      const error = new RangeError(
        'The value of "position" is out of range. It must be a non-negative integer. Received ' + position,
      );
      error.code = "ERR_OUT_OF_RANGE";
      throw error;
    }
    const trace = normalizeTraceContext(context);
    const original = args[position];
    validateListener(original, "callback");
    args[position] = (...callbackArgs) => {
      this.asyncStart.publish(trace);
      const first = callbackArgs[0];
      if (first instanceof Error) {
        trace.error = first;
        this.error.publish(trace);
      } else {
        trace.result = first;
        this.end.publish(trace);
      }
      const value = original.apply(thisArg, callbackArgs);
      this.asyncEnd.publish(trace);
      return value;
    };
    this.start.publish(trace);
    return fn.apply(thisArg, args);
  }
}

export function channel(name) {
  validateName(name);
  let existing = channels.get(name);
  if (existing === undefined) {
    existing = new Channel(name);
    channels.set(name, existing);
  }
  return existing;
}

export function hasSubscribers(name) {
  validateName(name);
  const existing = channels.get(name);
  return existing !== undefined && existing.hasSubscribers;
}

export function subscribe(name, listener) {
  validateName(name);
  validateListener(listener);
  return channel(name).subscribe(listener);
}

export function unsubscribe(name, listener) {
  validateName(name);
  validateListener(listener);
  const existing = channels.get(name);
  return existing === undefined ? false : existing.unsubscribe(listener);
}

export function tracingChannel(name) {
  validateName(name);
  return new TracingChannel(name);
}

export default {
  Channel,
  channel,
  hasSubscribers,
  subscribe,
  unsubscribe,
  tracingChannel,
};
