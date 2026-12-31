// node:dgram — UDP sockets over the host dgram bridge. Each socket is an
// EventEmitter driven by queued events from its native worker, with bind,
// connect, send, message and close; multicast and socket-option calls report a
// named unsupported error.

import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";

const listeners = new Map();

globalThis.__korvid_dgram_event = function (eventsJson) {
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
    const socket = listeners.get(event.id);
    if (socket !== undefined) {
      socket._onEvent(event);
    }
  }
};

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.dgramCreate !== "function") {
    throw new Error("korvid: node:dgram is not available in this host");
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

function dgramError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function asError(event) {
  const error = new Error(typeof event.message === "string" ? event.message : "dgram error");
  if (typeof event.code === "string") {
    error.code = event.code;
  }
  return error;
}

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

function invalidPort(port) {
  const value = Number(port);
  const error = new RangeError(
    'The value of "port" is out of range. It must be >= 0 and <= 65535. Received ' + port,
  );
  error.code = "ERR_SOCKET_BAD_PORT";
  return error;
}

function normalizeType(options) {
  if (options === undefined || options === null) {
    return "udp4";
  }
  if (typeof options === "string") {
    if (options !== "udp4" && options !== "udp6") {
      throw dgramError("ERR_INVALID_ARG_VALUE", "dgram: type must be 'udp4' or 'udp6'");
    }
    return options;
  }
  if (typeof options === "object") {
    if (options.type === undefined) {
      return "udp4";
    }
    return normalizeType(options.type);
  }
  throw invalidArgType("options", "object", options);
}

function unsupported(method) {
  throw dgramError(
    "ERR_KORVID_UNSUPPORTED_DGRAM",
    "korvid: dgram." + method + " is not supported",
  );
}

export class Socket extends EventEmitter {
  constructor(type) {
    super();
    this.type = type;
    this._id = bridge().dgramCreate();
    this._closed = false;
    this._bound = false;
    this._connected = false;
    this._address = null;
    this._remote = null;
    this._pendingSends = [];
    this._closeCallback = null;
    listeners.set(this._id, this);
  }

  bind(port = undefined, address = undefined, callback = undefined) {
    let portValue = port;
    let addressValue = address;
    let done = callback;
    if (typeof portValue === "function") {
      done = portValue;
      portValue = undefined;
      addressValue = undefined;
    } else if (portValue !== null && typeof portValue === "object") {
      const options = portValue;
      portValue = options.port;
      addressValue = options.address;
      if (typeof address === "function") {
        done = address;
      }
    } else if (typeof addressValue === "function") {
      done = addressValue;
      addressValue = undefined;
    }
    if (this._closed) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_RUNNING", "dgram socket is closed");
    }
    const bindPort = portValue === undefined || portValue === null ? 0 : Number(portValue);
    if (!Number.isInteger(bindPort) || bindPort < 0 || bindPort > 65535) {
      throw invalidPort(portValue);
    }
    const bindAddress =
      addressValue === undefined || addressValue === null
        ? this.type === "udp6"
          ? "::"
          : "0.0.0.0"
        : String(addressValue);
    if (typeof done === "function") {
      this.once("listening", done);
    }
    try {
      bridge().dgramBind(this._id, bindAddress, bindPort);
    } catch (error) {
      defer(() => this._emitError(error instanceof Error ? error : new Error(String(error))));
    }
    return this;
  }

  connect(port, address = undefined, callback = undefined) {
    let addressValue = address;
    let done = callback;
    if (typeof addressValue === "function") {
      done = addressValue;
      addressValue = undefined;
    }
    if (this._closed) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_RUNNING", "dgram socket is closed");
    }
    const remotePort = Number(port);
    if (!Number.isInteger(remotePort) || remotePort < 1 || remotePort > 65535) {
      throw invalidPort(port);
    }
    const remoteAddress =
      addressValue === undefined || addressValue === null
        ? this.type === "udp6"
          ? "::1"
          : "127.0.0.1"
        : String(addressValue);
    if (typeof done === "function") {
      this.once("connect", done);
    }
    try {
      bridge().dgramConnect(this._id, remoteAddress, remotePort);
    } catch (error) {
      defer(() => this._emitError(error instanceof Error ? error : new Error(String(error))));
    }
    return this;
  }

  disconnect() {
    if (!this._connected) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_CONNECTED", "dgram socket is not connected");
    }
    unsupported("Socket.disconnect");
  }

  send(message, ...rest) {
    if (this._closed) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_RUNNING", "dgram socket is closed");
    }
    const args = rest.slice();
    let callback = null;
    if (args.length > 0 && typeof args[args.length - 1] === "function") {
      callback = args.pop();
    }
    let bytes;
    if (typeof message === "string") {
      bytes = Buffer.from(message);
    } else if (message instanceof ArrayBuffer) {
      bytes = Buffer.from(new Uint8Array(message));
    } else if (ArrayBuffer.isView(message)) {
      bytes = Buffer.from(message);
    } else {
      throw invalidArgType("msg", "string, Buffer, TypedArray, or DataView", message);
    }
    let offset = 0;
    let length = bytes.length;
    let port;
    let address;
    if (args.length === 1) {
      port = args[0];
    } else if (args.length === 2) {
      port = args[0];
      address = args[1];
    } else if (args.length === 3) {
      offset = Number(args[0]);
      length = Number(args[1]);
      port = args[2];
    } else if (args.length === 4) {
      offset = Number(args[0]);
      length = Number(args[1]);
      port = args[2];
      address = args[3];
    } else if (args.length > 4) {
      throw invalidArgType("args", "at most 5 arguments", args);
    }
    if (!Number.isInteger(offset) || offset < 0 || offset > bytes.length) {
      throw invalidArgType("offset", "a valid offset", offset);
    }
    if (!Number.isInteger(length) || length < 0 || offset + length > bytes.length) {
      throw invalidArgType("length", "a valid length", length);
    }
    const slice = bytes.subarray(offset, offset + length);
    let targetHost = "";
    let targetPort = 0;
    if (port === undefined || port === null) {
      if (!this._connected) {
        throw dgramError("ERR_SOCKET_DGRAM_NOT_CONNECTED", "dgram socket is not connected");
      }
    } else {
      targetPort = Number(port);
      if (!Number.isInteger(targetPort) || targetPort < 1 || targetPort > 65535) {
        throw invalidPort(port);
      }
      targetHost =
        address === undefined || address === null
          ? this.type === "udp6"
            ? "::1"
            : "127.0.0.1"
          : String(address);
    }
    if (typeof callback === "function") {
      this._pendingSends.push(callback);
    }
    try {
      const accepted = bridge().dgramSend(
        this._id,
        Buffer.from(slice).toString("base64"),
        targetHost,
        targetPort,
      );
      if (!accepted) {
        throw dgramError("ERR_SOCKET_DGRAM_NOT_RUNNING", "dgram socket is closed");
      }
    } catch (error) {
      if (typeof callback === "function" && this._pendingSends[this._pendingSends.length - 1] === callback) {
        this._pendingSends.pop();
      }
      const failure = error instanceof Error ? error : new Error(String(error));
      defer(() => {
        if (typeof callback === "function") {
          callback(failure);
        } else {
          this._emitError(failure);
        }
      });
    }
  }

  close(callback = undefined) {
    if (callback !== undefined && typeof callback !== "function") {
      throw invalidArgType("callback", "function", callback);
    }
    if (this._closed) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_RUNNING", "dgram socket is closed");
    }
    this._closed = true;
    if (typeof callback === "function") {
      this._closeCallback = callback;
    }
    try {
      bridge().dgramClose(this._id);
    } catch (error) {
      const failure = error instanceof Error ? error : new Error(String(error));
      defer(() => this._emitError(failure));
    }
    return this;
  }

  address() {
    if (this._address === null) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_RUNNING", "dgram socket is not bound");
    }
    return {
      address: this._address.address,
      family: this._address.family,
      port: this._address.port,
    };
  }

  remoteAddress() {
    if (this._remote === null) {
      throw dgramError("ERR_SOCKET_DGRAM_NOT_CONNECTED", "dgram socket is not connected");
    }
    return {
      address: this._remote.address,
      family: this._remote.family,
      port: this._remote.port,
    };
  }

  ref() {
    return this;
  }

  unref() {
    return this;
  }

  setBroadcast() {
    unsupported("Socket.setBroadcast");
  }

  setTTL() {
    unsupported("Socket.setTTL");
  }

  setMulticastTTL() {
    unsupported("Socket.setMulticastTTL");
  }

  setMulticastLoopback() {
    unsupported("Socket.setMulticastLoopback");
  }

  setMulticastInterface() {
    unsupported("Socket.setMulticastInterface");
  }

  addMembership() {
    unsupported("Socket.addMembership");
  }

  dropMembership() {
    unsupported("Socket.dropMembership");
  }

  addSourceSpecificMembership() {
    unsupported("Socket.addSourceSpecificMembership");
  }

  dropSourceSpecificMembership() {
    unsupported("Socket.dropSourceSpecificMembership");
  }

  _emitError(error) {
    if (this.listenerCount("error") > 0) {
      this.emit("error", error);
    }
  }

  _onEvent(event) {
    switch (event.type) {
      case "bound": {
        this._bound = true;
        this._address = {
          address: event.address,
          family: event.family,
          port: event.port,
        };
        this.emit("listening");
        break;
      }
      case "connect": {
        this._connected = true;
        this._remote = {
          address: event.address,
          family: event.family,
          port: event.port,
        };
        this.emit("connect");
        break;
      }
      case "message": {
        const data = Buffer.from(String(event.data || ""), "base64");
        this.emit("message", data, {
          address: event.address,
          family: event.family,
          port: event.port,
          size: data.length,
        });
        break;
      }
      case "sent": {
        const callback = this._pendingSends.shift();
        if (callback !== undefined) {
          callback(null, event.bytes);
        }
        break;
      }
      case "sendError": {
        const error = asError(event);
        const callback = this._pendingSends.shift();
        if (callback !== undefined) {
          callback(error);
        } else {
          this._emitError(error);
        }
        break;
      }
      case "error": {
        this._emitError(asError(event));
        break;
      }
      case "close": {
        listeners.delete(this._id);
        this.emit("close");
        const callback = this._closeCallback;
        this._closeCallback = null;
        if (typeof callback === "function") {
          callback();
        }
        break;
      }
      default:
        break;
    }
  }
}

export function createSocket(typeOrOptions = undefined, callback = undefined) {
  let options = typeOrOptions;
  let done = callback;
  if (typeof options === "function") {
    done = options;
    options = undefined;
  }
  const type = normalizeType(options);
  const socket = new Socket(type);
  if (typeof done === "function") {
    socket.on("message", done);
  }
  return socket;
}

export default {
  Socket,
  createSocket,
};
