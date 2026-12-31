// node:net — outbound TCP sockets over the native socket bridge. This first
// slice implements the Duplex-shaped `Socket` that `node:http`/`node:https`
// and `ws` build on: connect/write/end/destroy and connect/data/end/error/close
// events, plus the IP helpers. Listening servers are a later phase.

import { Buffer } from "node:buffer";
import { Duplex } from "node:stream";

const socketListeners = new Map();

globalThis.__korvid_socket_event = function (eventsJson) {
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
    const listener = socketListeners.get(event.id);
    if (listener !== undefined) {
      listener(event);
    }
  }
};

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.netConnect !== "function") {
    throw new Error("korvid: node:net sockets are not available in this host");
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

function asError(value) {
  if (value instanceof Error) {
    return value;
  }
  if (value !== null && typeof value === "object" && typeof value.message === "string") {
    const error = new Error(value.message);
    if (typeof value.code === "string") {
      error.code = value.code;
    }
    return error;
  }
  return new Error(String(value));
}

export function isIPv4(host) {
  const parts = String(host).split(".");
  if (parts.length !== 4) {
    return false;
  }
  for (const part of parts) {
    if (part.length === 0 || part.length > 3 || !/^[0-9]+$/.test(part)) {
      return false;
    }
    if (Number(part) > 255) {
      return false;
    }
  }
  return true;
}

export function isIPv6(host) {
  let value = String(host);
  if (!value.includes(":")) {
    return false;
  }
  const zone = value.indexOf("%");
  if (zone !== -1) {
    value = value.slice(0, zone);
  }
  if (!/^[0-9a-fA-F:.]+$/.test(value) || value.includes(":::")) {
    return false;
  }
  const halves = value.split("::");
  if (halves.length > 2) {
    return false;
  }
  let groups = [];
  let ipv4Tail = false;
  for (const half of halves) {
    if (half.length === 0) {
      continue;
    }
    const parts = half.split(":");
    for (const part of parts) {
      if (part === "") {
        return false;
      }
      if (part.includes(".")) {
        if (!isIPv4(part)) {
          return false;
        }
        ipv4Tail = true;
      } else if (part.length > 4) {
        return false;
      }
    }
    groups = groups.concat(parts);
  }
  const count = groups.length - (ipv4Tail ? 1 : 0) + (ipv4Tail ? 2 : 0);
  return halves.length === 2 ? count < 8 : count === 8;
}

export function isIP(host) {
  if (isIPv4(host)) {
    return 4;
  }
  if (isIPv6(host)) {
    return 6;
  }
  return 0;
}

function bridgeConnectOptions(options) {
  const payload = {
    tls: options.tls === true,
    rejectUnauthorized: options.rejectUnauthorized !== false,
  };
  if (typeof options.servername === "string") {
    payload.servername = options.servername;
  }
  return JSON.stringify(payload);
}

function parseConnectArgs(args) {
  let portOrOptions = args[0];
  let hostOrCallback = args[1];
  let callback = args[2];
  if (portOrOptions !== null && typeof portOrOptions === "object") {
    const options = { ...portOrOptions };
    const done = typeof hostOrCallback === "function" ? hostOrCallback : callback;
    return { options, callback: typeof done === "function" ? done : undefined };
  }
  let host = "localhost";
  let done = callback;
  if (typeof hostOrCallback === "string") {
    host = hostOrCallback;
    done = callback;
  } else if (typeof hostOrCallback === "function") {
    host = "localhost";
    done = hostOrCallback;
  }
  return {
    options: { port: portOrOptions, host },
    callback: typeof done === "function" ? done : undefined,
  };
}

export class Socket extends Duplex {
  constructor(options = undefined) {
    const normalized = options !== undefined && options !== null && typeof options === "object" ? options : {};
    super({ ...normalized, allowHalfOpen: true });
    this._socketId = null;
    this._connecting = false;
    this._connected = false;
    this._closed = false;
    this._readEnded = false;
    this._hadError = false;
    this._host = null;
    this._port = null;
    this._timeoutMs = 0;
    this._timer = null;
  }

  get connecting() {
    return this._connecting;
  }

  get remoteAddress() {
    return this._host;
  }

  get remotePort() {
    return this._port;
  }

  connect(...args) {
    if (this._socketId !== null || this._connecting) {
      throw new Error("net.Socket is already connecting or connected");
    }
    const { options, callback } = parseConnectArgs(args);
    if (typeof callback === "function") {
      this.once("connect", callback);
    }
    if (options.path !== undefined && options.path !== null) {
      throw new Error("net: Unix domain sockets are not supported");
    }
    const host = typeof options.host === "string" && options.host.length > 0 ? options.host : "localhost";
    const port = Number(options.port);
    if (!Number.isInteger(port) || port <= 0 || port > 65535) {
      throw new RangeError("net: port must be an integer between 1 and 65535");
    }
    this._host = host;
    this._port = port;
    this._connecting = true;
    let id;
    try {
      id = bridge().netConnect(host, port, bridgeConnectOptions(options));
    } catch (error) {
      this._connecting = false;
      const failure = asError(error);
      defer(() => {
        if (this._closed) {
          return;
        }
        this._hadError = true;
        this.emit("error", failure);
        this._finishClose(true);
      });
      return this;
    }
    this._socketId = id;
    socketListeners.set(id, (event) => this._onEvent(event));
    if (typeof options.timeout === "number" && options.timeout > 0) {
      this.setTimeout(options.timeout);
    }
    return this;
  }

  _onEvent(event) {
    if (this._closed) {
      return;
    }
    switch (event.type) {
      case "connect":
        this._connecting = false;
        this._connected = true;
        this._refreshTimeout();
        this.emit("connect");
        this.emit("ready");
        break;
      case "secureConnect":
        this.emit("secureConnect");
        break;
      case "data":
        this._refreshTimeout();
        this.push(Buffer.from(event.data === undefined ? "" : event.data, "base64"));
        break;
      case "end":
        if (!this._readEnded) {
          this._readEnded = true;
          this.push(null);
        }
        break;
      case "error": {
        const error = new Error(typeof event.message === "string" ? event.message : "socket error");
        if (typeof event.code === "string") {
          error.code = event.code;
        }
        this._hadError = true;
        this.emit("error", error);
        break;
      }
      case "close":
        this._finishClose(Boolean(event.hadError) || this._hadError);
        break;
      default:
        break;
    }
  }

  _finishClose(hadError) {
    if (this._closed) {
      return;
    }
    this._closed = true;
    this._connecting = false;
    this._connected = false;
    const id = this._socketId;
    this._socketId = null;
    if (this._timer !== null) {
      globalThis.clearTimeout(this._timer);
      this._timer = null;
    }
    if (id !== null) {
      socketListeners.delete(id);
    }
    if (this._readableState !== undefined && !this._readableState.ended) {
      this.push(null);
    }
    if (this._readableState !== undefined) {
      this._readableState.destroyed = true;
    }
    if (this._writableState !== undefined) {
      this._writableState.destroyed = true;
    }
    this._destroyed = true;
    this.emit("close", Boolean(hadError));
  }

  destroy(error = null) {
    if (this._closed) {
      return this;
    }
    this._closed = true;
    const id = this._socketId;
    this._socketId = null;
    if (this._timer !== null) {
      globalThis.clearTimeout(this._timer);
      this._timer = null;
    }
    if (id !== null) {
      socketListeners.delete(id);
      try {
        bridge().netDestroy(id);
      } catch (ignored) {
        void ignored;
      }
    }
    return super.destroy(error);
  }

  _write(chunk, encoding, callback) {
    if (this._closed || this._socketId === null) {
      callback(new Error("net: socket is not connected"));
      return;
    }
    let bytes;
    try {
      bytes = typeof chunk === "string" ? Buffer.from(chunk, encoding || "utf8") : Buffer.from(chunk);
    } catch (error) {
      callback(error);
      return;
    }
    try {
      bridge().netWrite(this._socketId, bytes.toString("base64"));
    } catch (error) {
      callback(error);
      return;
    }
    this._refreshTimeout();
    callback();
  }

  _final(callback) {
    if (!this._closed && this._socketId !== null) {
      try {
        bridge().netEnd(this._socketId);
      } catch (error) {
        callback(error);
        return;
      }
    }
    callback();
  }

  setTimeout(milliseconds, callback = undefined) {
    if (typeof callback === "function") {
      this.once("timeout", callback);
    }
    const value = Number(milliseconds);
    this._timeoutMs = Number.isFinite(value) && value > 0 ? value : 0;
    this._refreshTimeout();
    return this;
  }

  _refreshTimeout() {
    if (this._timer !== null) {
      globalThis.clearTimeout(this._timer);
      this._timer = null;
    }
    if (this._timeoutMs > 0 && !this._closed) {
      this._timer = globalThis.setTimeout(() => {
        this._timer = null;
        if (!this._closed) {
          this.emit("timeout");
        }
      }, this._timeoutMs);
    }
  }

  setNoDelay() {
    return this;
  }

  setKeepAlive() {
    return this;
  }

  ref() {
    return this;
  }

  unref() {
    return this;
  }

  address() {
    return { address: this._host, family: isIP(this._host) === 6 ? "IPv6" : "IPv4", port: this._port };
  }
}

export function connect(...args) {
  const socket = new Socket();
  return socket.connect(...args);
}

export function createConnection(...args) {
  return connect(...args);
}

export default {
  Socket,
  connect,
  createConnection,
  isIP,
  isIPv4,
  isIPv6,
};
