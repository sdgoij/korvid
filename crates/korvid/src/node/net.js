// node:net — TCP sockets over the native socket bridge: the Duplex-shaped
// `Socket` that `node:http`/`node:https` and `ws` build on, plus the listening
// `Server` used for inbound connections. Accepted sockets become ordinary
// `Socket` instances driven by the same event pump.

import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import { Duplex } from "node:stream";
import { _currentContextId, _runWithContext } from "node:async_hooks";

const socketListeners = new Map();
const serverListeners = new Map();

function isServerEvent(type) {
  return type === "listening" || type === "accepted" || type === "serverError" || type === "serverClose";
}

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
    if (isServerEvent(event.type)) {
      const serverListener = serverListeners.get(event.id);
      if (serverListener !== undefined) {
        serverListener(event);
      }
      continue;
    }
    const listener = socketListeners.get(event.id);
    if (listener !== undefined) {
      listener(event);
    }
  }
};

function bridge() {
  const native = globalThis.__korvid;
  if (
    native === undefined ||
    native === null ||
    (typeof native.netConnect !== "function" && typeof native.netListen !== "function")
  ) {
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

function pemText(value, name) {
  if (typeof value === "string") {
    return value;
  }
  if (value instanceof Uint8Array) {
    return Buffer.from(value).toString("latin1");
  }
  if (Array.isArray(value)) {
    return value.map((item) => pemText(item, name)).join("\n");
  }
  throw new TypeError("net: option `" + name + "` must be a PEM string, Buffer or array");
}

function bridgeConnectOptions(options) {
  const payload = {
    tls: options.tls === true,
    rejectUnauthorized: options.rejectUnauthorized !== false,
  };
  if (typeof options.servername === "string") {
    payload.servername = options.servername;
  }
  const hasCert = options.cert !== undefined && options.cert !== null;
  const hasKey = options.key !== undefined && options.key !== null;
  if (hasCert !== hasKey) {
    throw new TypeError("net: client `cert` and `key` must be provided together");
  }
  if (hasCert) {
    payload.certPem = pemText(options.cert, "cert");
    payload.keyPem = pemText(options.key, "key");
  }
  if (typeof options.caPem === "string") {
    payload.caPem = options.caPem;
  }
  if (typeof options.pfxBase64 === "string") {
    payload.pfxBase64 = options.pfxBase64;
  }
  if (typeof options.passphrase === "string") {
    payload.passphrase = options.passphrase;
  }
  return JSON.stringify(payload);
}

// Internal seam for node:tls: the connect-options JSON the bridge expects.
export function _connectOptionsJson(options) {
  return bridgeConnectOptions(options);
}

// Internal seam for node:tls: hand an established plain socket's transport to
// the TLS wrapper created by `tls.connect({ socket })`.
export function _takeOverTransport(source, target) {
  const id = source._socketId;
  if (typeof id !== "number") {
    return null;
  }
  source._socketId = null;
  source._closed = true;
  target._socketId = id;
  target._connected = true;
  target._connecting = false;
  target._host = source._host;
  target._port = source._port;
  socketListeners.set(id, (event) => target._onEvent(event));
  return id;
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
    this._secureConnected = false;
    this._closed = false;
    this._readEnded = false;
    this._hadError = false;
    this._host = null;
    this._port = null;
    this._timeoutMs = 0;
    this._timer = null;
    this._pendingWrite = null;
    this._asyncContext = _currentContextId();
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
    this._asyncContext = _currentContextId();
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

  _attachAccepted(id, remoteAddress, remotePort, asyncContext = undefined) {
    this._socketId = id;
    this._connecting = false;
    this._connected = true;
    if (typeof asyncContext === "number") {
      this._asyncContext = asyncContext;
    }
    if (typeof remoteAddress === "string" && remoteAddress.length > 0) {
      this._host = remoteAddress;
    }
    if (typeof remotePort === "number") {
      this._port = remotePort;
    }
    socketListeners.set(id, (event) => this._onEvent(event));
  }

  _onEvent(event) {
    if (this._closed) {
      return;
    }
    _runWithContext(this._asyncContext, () => this._handleEvent(event));
  }

  _handleEvent(event) {
    switch (event.type) {
      case "connect":
        this._connecting = false;
        this._connected = true;
        this._refreshTimeout();
        this.emit("connect");
        this.emit("ready");
        break;
      case "secureConnect":
        this._secureConnected = true;
        this.emit("secureConnect");
        break;
      case "secure":
        this.authorized = Boolean(event.authorized);
        this.emit("secure");
        break;
      case "data":
        this._refreshTimeout();
        this.push(Buffer.from(event.data === undefined ? "" : event.data, "base64"));
        break;
      case "written":
        this._refreshTimeout();
        this._settlePendingWrite(null);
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

  _settlePendingWrite(error) {
    const callback = this._pendingWrite;
    this._pendingWrite = null;
    if (typeof callback === "function") {
      callback(error);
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
    this._settlePendingWrite(null);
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
    const result = super.destroy(error);
    this._settlePendingWrite(null);
    return result;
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
    this._pendingWrite = callback;
    let accepted;
    try {
      accepted = bridge().netWrite(this._socketId, bytes.toString("base64"));
    } catch (error) {
      this._pendingWrite = null;
      callback(error);
      return;
    }
    if (accepted === false) {
      this._pendingWrite = null;
      callback(new Error("net: socket is not connected"));
      return;
    }
    this._refreshTimeout();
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

function parseListenArgs(args) {
  let port = null;
  let host = null;
  let backlog = 511;
  let callback = null;
  let sawHost = false;
  for (const arg of args) {
    if (typeof arg === "function") {
      callback = arg;
      continue;
    }
    if (arg === undefined || arg === null) {
      continue;
    }
    if (typeof arg === "object") {
      if (arg.path !== undefined && arg.path !== null) {
        throw new Error("net: Unix domain sockets are not supported");
      }
      if (arg.port !== undefined) {
        port = Number(arg.port);
      }
      if (typeof arg.host === "string" && arg.host.length > 0) {
        host = arg.host;
        sawHost = true;
      }
      if (typeof arg.backlog === "number") {
        backlog = arg.backlog;
      }
      continue;
    }
    if (port === null) {
      port = Number(arg);
      continue;
    }
    if (!sawHost && typeof arg === "string") {
      host = arg;
      sawHost = true;
      continue;
    }
    if (typeof arg === "number") {
      backlog = arg;
    }
  }
  return { port, host: host === null || host === "" ? "0.0.0.0" : host, backlog, callback };
}

export class Server extends EventEmitter {
  constructor(options = undefined, connectionListener = undefined) {
    super();
    if (typeof options === "function") {
      connectionListener = options;
      options = undefined;
    }
    this._options = options !== null && typeof options === "object" ? options : {};
    this._serverId = null;
    this._listening = false;
    this._closing = false;
    this._address = null;
    this._connections = new Set();
    this._asyncContext = _currentContextId();
    this._connectionListener = typeof connectionListener === "function" ? connectionListener : null;
    if (this._connectionListener !== null) {
      this.on("connection", this._connectionListener);
    }
  }

  get listening() {
    return this._listening;
  }

  listen(...args) {
    if (this._serverId !== null || this._closing) {
      const error = new Error("net.Server is already listening");
      error.code = "ERR_SERVER_ALREADY_LISTEN";
      throw error;
    }
    const { port, host, backlog, callback } = parseListenArgs(args);
    if (!Number.isInteger(port) || port < 0 || port > 65535) {
      throw new RangeError("net: port must be an integer between 0 and 65535");
    }
    if (typeof callback === "function") {
      this.once("listening", callback);
    }
    this._asyncContext = _currentContextId();
    let id;
    try {
      const tlsPayload =
        this._listenTls === undefined || this._listenTls === null ? "" : JSON.stringify(this._listenTls);
      id = bridge().netListen(host, port, backlog, tlsPayload);
    } catch (error) {
      const failure = asError(error);
      defer(() => this._emitServerError(failure));
      return this;
    }
    this._serverId = id;
    serverListeners.set(id, (event) => this._onServerEvent(event));
    return this;
  }

  address() {
    return this._address === null ? null : { ...this._address };
  }

  close(callback = undefined) {
    if (this._closing) {
      if (typeof callback === "function") {
        this.once("close", callback);
      }
      return this;
    }
    if (this._serverId === null) {
      if (typeof callback === "function") {
        const error = new Error("Server is not running");
        error.code = "ERR_SERVER_NOT_RUNNING";
        defer(() => callback(error));
      }
      return this;
    }
    if (typeof callback === "function") {
      this.once("close", callback);
    }
    this._closing = true;
    this._closePending = true;
    const id = this._serverId;
    try {
      bridge().netServerClose(id);
    } catch (error) {
      serverListeners.delete(id);
      this._serverId = null;
      this._closing = false;
      this._closePending = false;
      this._listening = false;
      this._emitServerError(asError(error));
      this.emit("close", false);
    }
    return this;
  }

  _maybeEmitClose() {
    if (!this._closePending || this._connections.size > 0) {
      return;
    }
    this._closePending = false;
    this._closing = false;
    this.emit("close");
  }

  getConnections(callback = undefined) {
    const count = this._connections.size;
    if (typeof callback === "function") {
      defer(() => callback(null, count));
    }
    return this;
  }

  ref() {
    return this;
  }

  unref() {
    return this;
  }

  _emitServerError(error) {
    if (this.listenerCount("error") === 0) {
      return;
    }
    this.emit("error", error);
  }

  _newAcceptedSocket() {
    return new Socket();
  }

  _onServerEvent(event) {
    _runWithContext(this._asyncContext, () => this._handleServerEvent(event));
  }

  _handleServerEvent(event) {
    switch (event.type) {
      case "listening": {
        this._listening = true;
        this._closing = false;
        this._address = {
          address: typeof event.address === "string" ? event.address : "0.0.0.0",
          family: isIP(event.address) === 6 ? "IPv6" : "IPv4",
          port: Number(event.port),
        };
        this.emit("listening");
        break;
      }
      case "accepted": {
        const socket = this._newAcceptedSocket();
        socket._attachAccepted(event.socketId, event.remoteAddress, event.remotePort, this._asyncContext);
        this._connections.add(socket);
        socket.once("close", () => {
          this._connections.delete(socket);
          this._maybeEmitClose();
        });
        this.emit("connection", socket);
        break;
      }
      case "serverError": {
        const error = new Error(
          typeof event.message === "string" ? event.message : "server error",
        );
        if (typeof event.code === "string") {
          error.code = event.code;
        }
        this._emitServerError(error);
        break;
      }
      case "serverClose": {
        const id = this._serverId;
        if (id !== null) {
          serverListeners.delete(id);
        }
        this._serverId = null;
        this._listening = false;
        this._address = null;
        this._closePending = true;
        this._maybeEmitClose();
        break;
      }
      default:
        break;
    }
  }
}

export function createServer(options = undefined, connectionListener = undefined) {
  return new Server(options, connectionListener);
}

export default {
  Socket,
  Server,
  connect,
  createConnection,
  createServer,
  isIP,
  isIPv4,
  isIPv6,
};
