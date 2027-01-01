// node:http — HTTP/1.1 client and server over node:net/node:tls. The request
// side streams the outgoing body as it is written: the head is sent on the
// first write, flushHeaders() or end(), bodies without an explicit
// Content-Length/Transfer-Encoding use HTTP/1.1 chunked framing, and writes
// acknowledge when the socket flushes. Responses stream through
// IncomingMessage. A `101` response with an `upgrade` header emits the standard
// `upgrade` event and hands the still-open socket plus any trailing bytes to
// the caller (the path `ws` uses for its handshake). The server side accepts
// connections through node:net's `Server`, parses request heads/bodies and
// emits `request`, or `upgrade` with the trailing bytes for a client handshake.

import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import { Readable, Writable } from "node:stream";
import net from "node:net";
import tls from "node:tls";

export const METHODS = [
  "GET",
  "POST",
  "PUT",
  "DELETE",
  "PATCH",
  "HEAD",
  "OPTIONS",
  "TRACE",
  "CONNECT",
];

export const STATUS_CODES = {
  100: "Continue",
  101: "Switching Protocols",
  102: "Processing",
  103: "Early Hints",
  200: "OK",
  201: "Created",
  202: "Accepted",
  203: "Non-Authoritative Information",
  204: "No Content",
  205: "Reset Content",
  206: "Partial Content",
  300: "Multiple Choices",
  301: "Moved Permanently",
  302: "Found",
  303: "See Other",
  304: "Not Modified",
  307: "Temporary Redirect",
  308: "Permanent Redirect",
  400: "Bad Request",
  401: "Unauthorized",
  402: "Payment Required",
  403: "Forbidden",
  404: "Not Found",
  405: "Method Not Allowed",
  406: "Not Acceptable",
  407: "Proxy Authentication Required",
  408: "Request Timeout",
  409: "Conflict",
  410: "Gone",
  411: "Length Required",
  412: "Precondition Failed",
  413: "Payload Too Large",
  414: "URI Too Long",
  415: "Unsupported Media Type",
  416: "Range Not Satisfiable",
  417: "Expectation Failed",
  418: "I'm a Teapot",
  422: "Unprocessable Entity",
  426: "Upgrade Required",
  428: "Precondition Required",
  429: "Too Many Requests",
  431: "Request Header Fields Too Large",
  451: "Unavailable For Legal Reasons",
  500: "Internal Server Error",
  501: "Not Implemented",
  502: "Bad Gateway",
  503: "Service Unavailable",
  504: "Gateway Timeout",
  505: "HTTP Version Not Supported",
};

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

function defer(task) {
  if (typeof globalThis.queueMicrotask === "function") {
    globalThis.queueMicrotask(task);
  } else {
    Promise.resolve().then(task);
  }
}

function isSecureOptions(options) {
  if (options === null || typeof options !== "object") {
    return false;
  }
  if (typeof options.secureEndpoint === "boolean") {
    return options.secureEndpoint;
  }
  return options.protocol === "https:";
}

// Whether an agent-provided socket can start sending. Foreign sockets (a
// subclass's `createConnection`, a fake replay socket) report `connecting` or
// `_connected` rather than going through this module's own socket code.
function socketIsReady(socket) {
  if (socket.encrypted === true) {
    return socket._secureConnected === true;
  }
  if (socket._connected === true) {
    return true;
  }
  if (socket.connecting === false) {
    return true;
  }
  return socket.connecting === undefined && socket._connected === undefined;
}

function normalizeRequestArgs(args) {
  let first = args[0];
  let callback;
  let extra;
  for (const arg of args.slice(1)) {
    if (typeof arg === "function") {
      if (callback === undefined) {
        callback = arg;
      }
    } else if (arg !== null && typeof arg === "object") {
      extra = arg;
    }
  }
  let options = {};
  if (typeof first === "string" || first instanceof URL) {
    const url = first instanceof URL ? first : new URL(String(first));
    options = {
      protocol: url.protocol,
      hostname: url.hostname,
      port: url.port === "" ? undefined : Number(url.port),
      path: url.pathname + url.search,
      auth: url.username ? decodeURIComponent(url.username) + (url.password ? ":" + decodeURIComponent(url.password) : "") : undefined,
    };
    if (extra !== undefined) {
      Object.assign(options, extra);
    }
  } else if (first !== null && typeof first === "object") {
    options = { ...first };
    if (extra !== undefined) {
      Object.assign(options, extra);
    }
  } else {
    throw new TypeError("http.request: expected a URL, hostname or options object");
  }
  if (options.host === undefined && options.hostname !== undefined) {
    options.host = options.hostname;
  }
  if (options.host === undefined) {
    options.host = "localhost";
  }
  if (options.path === undefined || options.path === null || options.path === "") {
    options.path = "/";
  }
  return { options, callback };
}

function normalizeHeaderValue(value) {
  if (Array.isArray(value)) {
    return value.map((item) => String(item)).join(", ");
  }
  return String(value);
}

function headerEntries(headers) {
  const out = [];
  if (headers === undefined || headers === null || typeof headers !== "object") {
    return out;
  }
  for (const [name, value] of Object.entries(headers)) {
    if (value === undefined || value === null) {
      continue;
    }
    out.push([name, normalizeHeaderValue(value)]);
  }
  return out;
}

function connectionCloses(info) {
  const connection = typeof info.headers.connection === "string" ? info.headers.connection.toLowerCase() : "";
  return connection.includes("close");
}

function findHeader(entries, name) {
  const lower = name.toLowerCase();
  for (let index = 0; index < entries.length; index++) {
    if (entries[index][0].toLowerCase() === lower) {
      return entries[index];
    }
  }
  return undefined;
}

function chunkFrame(bytes) {
  return Buffer.concat([
    Buffer.from(bytes.length.toString(16) + "\r\n", "latin1"),
    bytes,
    Buffer.from("\r\n", "latin1"),
  ]);
}

class IncomingMessage extends Readable {
  constructor(socket, method) {
    super();
    this.socket = socket;
    this.httpVersion = "1.1";
    this.httpVersionMajor = 1;
    this.httpVersionMinor = 1;
    this.statusCode = 0;
    this.statusMessage = "";
    this.headers = {};
    this.rawHeaders = [];
    this.complete = false;
    this.aborted = false;
    this.url = "";
    this.method = method;
  }
}

function parseHead(text, method) {
  const lines = text.split("\r\n");
  const statusLine = lines.shift() || "";
  const parts = statusLine.split(" ");
  const response = {
    httpVersion: (parts[0] || "HTTP/1.1").replace(/^HTTP\//, ""),
    statusCode: Number(parts[1]),
    statusMessage: parts.slice(2).join(" "),
    headers: {},
    rawHeaders: [],
    method,
  };
  if (!Number.isInteger(response.statusCode)) {
    throw new Error("http: invalid response status line");
  }
  for (const line of lines) {
    if (line.length === 0) {
      continue;
    }
    const colon = line.indexOf(":");
    if (colon <= 0) {
      continue;
    }
    const name = line.slice(0, colon).trim();
    const value = line.slice(colon + 1).trim();
    response.rawHeaders.push(name, value);
    const key = name.toLowerCase();
    if (key === "set-cookie") {
      if (Array.isArray(response.headers[key])) {
        response.headers[key].push(value);
      } else {
        response.headers[key] = [value];
      }
    } else if (Object.prototype.hasOwnProperty.call(response.headers, key)) {
      response.headers[key] += ", " + value;
    } else {
      response.headers[key] = value;
    }
  }
  return response;
}

function attachResponseParser(request, socket, method) {
  let buffer = Buffer.alloc(0);
  let state = "headers";
  let response = null;
  let responseInfo = null;
  let remaining = 0;
  let upgraded = false;
  let finished = false;
  let hadError = false;
  const maxHeadBytes = 1024 * 1024;

  const cleanup = () => {
    socket.removeListener("data", onData);
    socket.removeListener("end", onEnd);
    socket.removeListener("close", onClose);
  };

  const fail = (message, code) => {
    if (finished || hadError || request._hadError === true) {
      return;
    }
    hadError = true;
    state = "done";
    cleanup();
    const error = new Error(message);
    if (code !== undefined) {
      error.code = code;
    }
    request.emit("error", error);
  };

  const finishResponse = (reusableHint = false) => {
    if (finished || response === null) {
      return;
    }
    finished = true;
    state = "done";
    cleanup();
    const reusable =
      reusableHint &&
      responseInfo !== null &&
      responseInfo.httpVersion === "1.1" &&
      !connectionCloses(responseInfo) &&
      buffer.length === 0 &&
      !socket.destroyed &&
      request._canReuseSocket();
    response.complete = true;
    if (reusable) {
      request._releaseSocket(socket);
    }
    response.push(null);
    if (!reusable && !socket.destroyed) {
      socket.destroy();
    }
  };

  const deliverResponse = (info) => {
    response = new IncomingMessage(socket, method);
    response.httpVersion = info.httpVersion;
    response.statusCode = info.statusCode;
    response.statusMessage = info.statusMessage;
    response.headers = info.headers;
    response.rawHeaders = info.rawHeaders;
    request.res = response;
    request.emit("response", response);
    return response;
  };

  const handleUpgrade = (info) => {
    upgraded = true;
    finished = true;
    state = "done";
    cleanup();
    const head = buffer.length > 0 ? buffer : Buffer.alloc(0);
    buffer = Buffer.alloc(0);
    response = new IncomingMessage(socket, method);
    response.httpVersion = info.httpVersion;
    response.statusCode = info.statusCode;
    response.statusMessage = info.statusMessage;
    response.headers = info.headers;
    response.rawHeaders = info.rawHeaders;
    response.complete = true;
    request.res = response;
    request.emit("upgrade", response, socket, head);
  };

  const parseHeaders = () => {
    while (state === "headers") {
      const marker = buffer.indexOf("\r\n\r\n");
      if (marker === -1) {
        if (buffer.length > maxHeadBytes) {
          fail("http: response headers are too large", "HPE_HEADER_OVERFLOW");
        }
        return;
      }
      const headText = buffer.subarray(0, marker).toString("latin1");
      buffer = buffer.subarray(marker + 4);
      let info;
      try {
        info = parseHead(headText, method);
      } catch (error) {
        fail(asError(error).message, "HPE_INVALID_CONSTANT");
        return;
      }
      if (info.statusCode >= 100 && info.statusCode < 200 && info.statusCode !== 101) {
        // Informational response: discard and wait for the real one.
        continue;
      }
      if (info.statusCode === 101) {
        handleUpgrade(info);
        return;
      }
      deliverResponse(info);
      responseInfo = info;
      const noBody =
        method === "HEAD" ||
        info.statusCode === 204 ||
        info.statusCode === 304 ||
        (info.headers["content-length"] !== undefined &&
          Number(info.headers["content-length"]) === 0);
      if (noBody) {
        finishResponse(true);
        return;
      }
      const encoding = info.headers["transfer-encoding"];
      if (typeof encoding === "string" && encoding.toLowerCase().includes("chunked")) {
        state = "chunked-size";
      } else if (info.headers["content-length"] !== undefined) {
        remaining = Number(info.headers["content-length"]);
        if (!Number.isFinite(remaining) || remaining < 0) {
          fail("http: invalid Content-Length", "HPE_INVALID_CONTENT_LENGTH");
          return;
        }
        state = remaining === 0 ? "done" : "length";
        if (remaining === 0) {
          finishResponse(true);
          return;
        }
      } else {
        state = "until-close";
      }
    }
  };

  const process = () => {
    while (state !== "done") {
      if (state === "headers") {
        parseHeaders();
        if (state === "headers" || state === "done") {
          if (state === "headers") {
            return;
          }
          if (state === "done") {
            return;
          }
        }
      } else if (state === "length") {
        if (buffer.length === 0) {
          return;
        }
        const take = Math.min(remaining, buffer.length);
        const chunk = buffer.subarray(0, take);
        buffer = buffer.subarray(take);
        remaining -= take;
        if (response !== null) {
          response.push(chunk);
        }
        if (remaining === 0) {
          finishResponse(true);
          return;
        }
      } else if (state === "until-close") {
        if (buffer.length > 0) {
          const chunk = buffer;
          buffer = Buffer.alloc(0);
          if (response !== null) {
            response.push(chunk);
          }
        }
        return;
      } else if (state === "chunked-size") {
        const lineEnd = buffer.indexOf("\r\n");
        if (lineEnd === -1) {
          return;
        }
        const line = buffer.subarray(0, lineEnd).toString("latin1");
        const sizeText = line.split(";")[0].trim();
        const size = Number.parseInt(sizeText, 16);
        if (!Number.isFinite(size) || size < 0) {
          fail("http: invalid chunk size", "HPE_INVALID_CHUNK_SIZE");
          return;
        }
        buffer = buffer.subarray(lineEnd + 2);
        if (size === 0) {
          state = "chunked-trailer";
        } else {
          remaining = size;
          state = "chunked-data";
        }
      } else if (state === "chunked-data") {
        if (buffer.length === 0) {
          return;
        }
        const take = Math.min(remaining, buffer.length);
        const chunk = buffer.subarray(0, take);
        buffer = buffer.subarray(take);
        remaining -= take;
        if (response !== null) {
          response.push(chunk);
        }
        if (remaining === 0) {
          state = "chunked-crlf";
        }
      } else if (state === "chunked-crlf") {
        if (buffer.length < 2) {
          return;
        }
        buffer = buffer.subarray(2);
        state = "chunked-size";
      } else if (state === "chunked-trailer") {
        if (buffer.length >= 2 && buffer[0] === 13 && buffer[1] === 10) {
          buffer = buffer.subarray(2);
          finishResponse(true);
          return;
        }
        const end = buffer.indexOf("\r\n\r\n");
        if (end === -1) {
          return;
        }
        buffer = buffer.subarray(end + 4);
        finishResponse(true);
        return;
      } else {
        return;
      }
    }
  };

  function onData(chunk) {
    if (state === "done") {
      return;
    }
    const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    buffer = buffer.length === 0 ? bytes : Buffer.concat([buffer, bytes]);
    process();
  }

  function onEnd() {
    if (state === "done" || upgraded) {
      return;
    }
    if (state === "until-close") {
      if (buffer.length > 0 && response !== null) {
        response.push(buffer);
        buffer = Buffer.alloc(0);
      }
      finishResponse();
      return;
    }
    if (state === "headers" && response === null && !hadError) {
      fail("socket hang up", "ECONNRESET");
    }
  }

  function onClose() {
    if (state === "done" || upgraded) {
      return;
    }
    if (state === "until-close") {
      onEnd();
      return;
    }
    if (response === null && !hadError) {
      fail("socket hang up", "ECONNRESET");
    } else if (response !== null && !finished) {
      finishResponse();
    }
  }

  socket.on("data", onData);
  socket.on("end", onEnd);
  socket.on("close", onClose);
  return { cleanup };
}

class Agent extends EventEmitter {
  constructor(options = undefined) {
    super();
    const normalized = options !== null && typeof options === "object" ? options : {};
    this.keepAlive = normalized.keepAlive === true;
    this.keepAliveMsecs =
      typeof normalized.keepAliveMsecs === "number" && normalized.keepAliveMsecs > 0
        ? normalized.keepAliveMsecs
        : 1000;
    this.maxSockets =
      typeof normalized.maxSockets === "number" && normalized.maxSockets > 0
        ? Math.floor(normalized.maxSockets)
        : Infinity;
    this.maxFreeSockets =
      typeof normalized.maxFreeSockets === "number" && normalized.maxFreeSockets > 0
        ? Math.floor(normalized.maxFreeSockets)
        : 256;
    this.timeout = typeof normalized.timeout === "number" && normalized.timeout > 0 ? normalized.timeout : 0;
    this.maxTotalSockets =
      typeof normalized.maxTotalSockets === "number" && normalized.maxTotalSockets > 0
        ? Math.floor(normalized.maxTotalSockets)
        : Infinity;
    // Node exposes these per-agent pools; third-party agents (agent-base and
    // friends) read and update them while reserving proxy connections.
    this.sockets = {};
    this.totalSocketCount = 0;
    this._free = new Map();
    this._active = new Map();
    this._queue = new Map();
  }

  getName(options = undefined) {
    const normalized = options !== null && typeof options === "object" ? options : {};
    const secure = isSecureOptions(normalized);
    const host = normalized.host ?? normalized.hostname ?? "localhost";
    const port = normalized.port === undefined || normalized.port === null
      ? (secure ? 443 : 80)
      : Number(normalized.port);
    return this._key(secure, host, port);
  }

  createConnection(options = undefined, callback = undefined) {
    const normalized = options !== null && typeof options === "object" ? { ...options } : {};
    let socket;
    try {
      socket = isSecureOptions(normalized) ? tls.connect(normalized) : net.connect(normalized);
    } catch (error) {
      if (typeof callback === "function") {
        callback(asError(error));
        return undefined;
      }
      throw error;
    }
    return socket;
  }

  createSocket(req, options = undefined, callback = undefined) {
    const normalized = options !== null && typeof options === "object" ? { ...options } : {};
    const done = typeof callback === "function" ? callback : () => {};
    const socketOptions = { ...normalized, agent: this, _agentKey: this.getName(normalized) };
    let handled = false;
    const oncreate = (error, socket) => {
      if (handled) {
        return;
      }
      handled = true;
      if (error !== null && error !== undefined) {
        done(asError(error));
        return;
      }
      if (socket === null || socket === undefined || typeof socket.on !== "function") {
        done(new TypeError("http.Agent.createSocket: connection did not return a socket"));
        return;
      }
      req.onSocket(socket);
      done(null, socket);
    };
    let socket;
    try {
      socket = this.createConnection(socketOptions, oncreate);
    } catch (error) {
      oncreate(asError(error));
      return;
    }
    if (!handled && socket !== null && socket !== undefined && typeof socket === "object") {
      oncreate(null, socket);
    }
  }

  addRequest(req, options = undefined) {
    const normalized = options !== null && typeof options === "object" ? options : {};
    const secure = isSecureOptions(normalized);
    const host = normalized.host ?? normalized.hostname ?? req.host;
    const port = normalized.port === undefined || normalized.port === null
      ? (secure ? 443 : 80)
      : Number(normalized.port);
    const key = this._key(secure, host, port);
    req._agent = this;
    req._agentKey = key;
    req._agentReserved = false;
    const pooled = this._takeFree(key, req);
    if (pooled !== null) {
      req.onSocket(pooled);
      return;
    }
    if (!this._reserve(key, req)) {
      return;
    }
    const socketOptions = { ...normalized, host, port, agent: this };
    this.createSocket(req, socketOptions, (error) => {
      if (error !== null && error !== undefined) {
        req._releaseAgentSlot();
        req._deferredError(asError(error));
      }
    });
  }

  destroy() {
    for (const [key, entries] of this._free) {
      for (const entry of entries.slice()) {
        entry.cleanup();
        if (!entry.socket.destroyed) {
          entry.socket.destroy();
        }
      }
      this._free.delete(key);
    }
  }

  _key(secure, host, port) {
    return (secure ? "https://" : "http://") + String(host) + ":" + String(port);
  }

  _takeFree(key, request) {
    const entries = this._free.get(key);
    if (entries === undefined) {
      return null;
    }
    while (entries.length > 0) {
      const entry = entries.shift();
      entry.cleanup();
      const socket = entry.socket;
      if (socket.destroyed || socket._closed === true) {
        continue;
      }
      this._active.set(key, (this._active.get(key) || 0) + 1);
      request._agentReserved = true;
      return socket;
    }
    this._free.delete(key);
    return null;
  }

  _reserve(key, request) {
    const active = this._active.get(key) || 0;
    if (active >= this.maxSockets) {
      let queue = this._queue.get(key);
      if (queue === undefined) {
        queue = [];
        this._queue.set(key, queue);
      }
      queue.push(request);
      request._queuedForAgent = true;
      return false;
    }
    this._active.set(key, active + 1);
    request._agentReserved = true;
    return true;
  }

  _unreserve(key) {
    const active = this._active.get(key) || 0;
    if (active > 0) {
      this._active.set(key, active - 1);
    }
    this._pump(key);
  }

  _removeQueued(key, request) {
    const queue = this._queue.get(key);
    if (queue === undefined) {
      return;
    }
    const index = queue.indexOf(request);
    if (index !== -1) {
      queue.splice(index, 1);
    }
    if (queue.length === 0) {
      this._queue.delete(key);
    }
  }

  _pump(key) {
    const queue = this._queue.get(key);
    if (queue === undefined) {
      return;
    }
    while (queue.length > 0) {
      const request = queue[0];
      if (request._closed || request._aborted || request._destroyed) {
        queue.shift();
        continue;
      }
      const entries = this._free.get(key);
      const hasFree = entries !== undefined && entries.length > 0;
      if (!hasFree && (this._active.get(key) || 0) >= this.maxSockets) {
        break;
      }
      queue.shift();
      if (queue.length === 0) {
        this._queue.delete(key);
      }
      request._resumeForAgent();
    }
  }

  _release(key, socket, request) {
    if (!this.keepAlive || socket.destroyed || socket._closed === true) {
      request._releaseAgentSlot();
      return false;
    }
    let entries = this._free.get(key);
    if (entries === undefined) {
      entries = [];
      this._free.set(key, entries);
    }
    const entry = { socket: socket, cleanup: () => {}, timer: null };
    const remove = () => {
      if (entry.timer !== null) {
        globalThis.clearTimeout(entry.timer);
        entry.timer = null;
      }
      socket.removeListener("data", onIdleData);
      socket.removeListener("end", onIdleEnd);
      socket.removeListener("close", onIdleEnd);
      socket.removeListener("error", onIdleEnd);
      const live = this._free.get(key);
      if (live !== undefined) {
        const index = live.indexOf(entry);
        if (index !== -1) {
          live.splice(index, 1);
        }
        if (live.length === 0) {
          this._free.delete(key);
        }
      }
    };
    const onIdleData = () => {
      remove();
      if (!socket.destroyed) {
        socket.destroy();
      }
    };
    const onIdleEnd = () => {
      remove();
      if (!socket.destroyed) {
        socket.destroy();
      }
    };
    entry.cleanup = remove;
    socket.on("data", onIdleData);
    socket.on("end", onIdleEnd);
    socket.on("close", onIdleEnd);
    socket.on("error", onIdleEnd);
    if (this.timeout > 0) {
      entry.timer = globalThis.setTimeout(() => {
        remove();
        if (!socket.destroyed) {
          socket.destroy();
        }
      }, this.timeout);
    }
    entries.push(entry);
    while (entries.length > this.maxFreeSockets) {
      const oldest = entries.shift();
      oldest.cleanup();
      if (!oldest.socket.destroyed) {
        oldest.socket.destroy();
      }
    }
    request._releaseAgentSlot();
    return true;
  }
}

const globalAgent = new Agent({ keepAlive: false });

class ClientRequest extends Writable {
  constructor(options, callback, secure) {
    super();
    this.method = (options.method === undefined ? "GET" : String(options.method)).toUpperCase();
    this.path = options.path;
    this.host = options.host;
    this.protocol = options.protocol === undefined || options.protocol === null
      ? (secure === true ? "https:" : "http:")
      : String(options.protocol);
    this.secure = secure === true;
    this._headers = new Map();
    for (const [name, value] of headerEntries(options.headers)) {
      this._headers.set(name.toLowerCase(), [name, value]);
    }
    this._header = null;
    this.outputData = [];
    this._socketEmitted = false;
    this._body = [];
    this._socket = null;
    this._parser = null;
    this._headSent = false;
    this._chunked = false;
    this._finishing = false;
    this._endSent = false;
    this._flushOnly = false;
    this._pendingCallback = null;
    this._closed = false;
    this._aborted = false;
    this._hadError = false;
    this._agent = null;
    this._agentKey = null;
    this._agentReserved = false;
    this._queuedForAgent = false;
    this._socketListeners = null;
    this._timeoutMs = typeof options.timeout === "number" && options.timeout > 0 ? options.timeout : 0;
    this._defaultPort = this.secure ? 443 : 80;
    this._port = options.port === undefined || options.port === null ? this._defaultPort : Number(options.port);
    this._connectOptions = options;
    if (options.setHost !== false && !this._headers.has("host")) {
      const hostValue =
        this._port === this._defaultPort ? String(this.host) : String(this.host) + ":" + String(this._port);
      this._headers.set("host", ["Host", hostValue]);
    }
    if (typeof callback === "function") {
      this.once("response", callback);
    }
    this._openSocket();
  }

  _resolveAgent() {
    const option = this._connectOptions.agent;
    if (option === false) {
      return null;
    }
    if (option instanceof Agent) {
      return option;
    }
    if (option !== undefined && option !== null && typeof option.addRequest === "function") {
      return option;
    }
    if (option !== undefined && option !== null) {
      throw new TypeError("http.request: options.agent must be an http.Agent or false");
    }
    return globalAgent;
  }

  _openSocket() {
    if (this._closed || this._aborted) {
      return;
    }
    const options = this._connectOptions;
    const connectOptions = { ...options, host: this.host, port: this._port };
    delete connectOptions.path;
    delete connectOptions.headers;
    delete connectOptions.method;
    delete connectOptions.createConnection;
    delete connectOptions.agent;
    delete connectOptions.auth;
    if (typeof options.createConnection === "function") {
      let socket;
      try {
        socket = options.createConnection(connectOptions);
      } catch (error) {
        this._deferredError(asError(error));
        return;
      }
      if (socket === null || socket === undefined || typeof socket.on !== "function") {
        this._deferredError(new TypeError("http.request: createConnection did not return a socket"));
        return;
      }
      this._attachSocket(socket, false);
      return;
    }
    let agent = null;
    try {
      agent = this._resolveAgent();
    } catch (error) {
      this._deferredError(asError(error));
      return;
    }
    this._agent = agent;
    if (agent !== null) {
      agent.addRequest(this, {
        ...connectOptions,
        protocol: this.protocol,
        secureEndpoint: this.secure,
      });
      return;
    }
    let socket;
    try {
      socket = this.secure ? tls.connect(connectOptions) : net.connect(connectOptions);
    } catch (error) {
      this._deferredError(asError(error));
      return;
    }
    this._attachSocket(socket, false);
  }

  // Node's agent contract: an agent hands the request its socket here, whether
  // freshly created, reused from a pool, or synthesized by a proxy agent.
  onSocket(socket) {
    if (this._closed || this._aborted || this._destroyed) {
      if (socket !== null && socket !== undefined && typeof socket.destroy === "function" && !socket.destroyed) {
        socket.destroy();
      }
      return;
    }
    if (socket === null || socket === undefined || typeof socket.on !== "function") {
      this._deferredError(new TypeError("http.request: onSocket expects a socket"));
      return;
    }
    this._attachSocket(socket, false);
  }

  _emitSocketEvent(socket) {
    if (this._socketEmitted) {
      return;
    }
    this._socketEmitted = true;
    this.emit("socket", socket);
  }

  // Serialize the request head into `_header`, as Node does. Proxy agents call
  // this after rewriting `path` (absolute-URI proxy requests) to regenerate
  // the header before the socket is attached.
  _implicitHeader() {
    const hasBody = this._body.length > 0 || this._flushOnly;
    this._header = this._buildRequestHead(hasBody).toString("latin1");
  }

  _attachSocket(socket, reused) {
    this._socket = socket;
    if (this._timeoutMs > 0 && typeof socket.setTimeout === "function") {
      socket.setTimeout(this._timeoutMs);
    }
    const onTimeout = () => {
      if (!this._closed) {
        this.emit("timeout");
      }
    };
    const onError = (error) => {
      if (!this._closed) {
        this._hadError = true;
        this.emit("error", error);
      }
    };
    const onClose = () => {
      this._closed = true;
      this._releaseAgentSlot();
      this._settlePendingCallback(null);
    };
    this._socketListeners = { timeout: onTimeout, error: onError, close: onClose };
    socket.on("timeout", onTimeout);
    socket.on("error", onError);
    socket.on("close", onClose);
    if (reused) {
      defer(() => {
        if (!this._closed && !this._aborted) {
          this._emitSocketEvent(socket);
        }
      });
      return;
    }
    if (socketIsReady(socket)) {
      defer(() => this._onSocketReady(socket));
      return;
    }
    if (socket.encrypted === true) {
      socket.once("secureConnect", () => this._onSocketReady(socket));
    } else {
      socket.once("connect", () => this._onSocketReady(socket));
    }
  }

  _detachSocket(socket) {
    const listeners = this._socketListeners;
    if (listeners === null) {
      return;
    }
    this._socketListeners = null;
    socket.removeListener("timeout", listeners.timeout);
    socket.removeListener("error", listeners.error);
    socket.removeListener("close", listeners.close);
    if (typeof socket.setTimeout === "function") {
      socket.setTimeout(0);
    }
  }

  _releaseSocket(socket) {
    this._detachSocket(socket);
    const agent = this._agent;
    if (
      agent !== null &&
      this._agentKey !== null &&
      typeof agent._release === "function" &&
      agent._release(this._agentKey, socket, this)
    ) {
      this._socket = null;
      return;
    }
    if (!socket.destroyed) {
      socket.destroy();
    }
  }

  _canReuseSocket() {
    const agent = this._agent;
    if (agent === null || !agent.keepAlive) {
      return false;
    }
    if (this._aborted || !this._endSent) {
      return false;
    }
    return true;
  }

  _releaseAgentSlot() {
    if (!this._agentReserved) {
      return;
    }
    this._agentReserved = false;
    if (this._agent !== null && this._agentKey !== null && typeof this._agent._unreserve === "function") {
      this._agent._unreserve(this._agentKey);
    }
  }

  _resumeForAgent() {
    this._queuedForAgent = false;
    if (this._closed || this._aborted || this._destroyed || this._socket !== null) {
      return;
    }
    this._openSocket();
    if (this._pendingCallback !== null) {
      this._flush();
    }
  }

  _deferredError(error) {
    defer(() => {
      if (!this._closed) {
        this.emit("error", error);
      }
    });
  }

  _onSocketReady(socket) {
    if (this._closed || this._aborted) {
      return;
    }
    this._implicitHeader();
    if (this._parser === null) {
      this._parser = attachResponseParser(this, socket, this.method);
    }
    this._emitSocketEvent(socket);
    if (this._closed || this._aborted) {
      return;
    }
    this._flush();
  }

  _socketReady() {
    if (this._socket === null) {
      return false;
    }
    return socketIsReady(this._socket) || this._socket._connected === undefined;
  }

  _settlePendingCallback(error) {
    const callback = this._pendingCallback;
    this._pendingCallback = null;
    if (typeof callback === "function") {
      callback(error);
    } else if (error !== null && error !== undefined) {
      this.emit("error", error);
    }
  }

  setHeader(name, value) {
    this._headers.set(String(name).toLowerCase(), [String(name), normalizeHeaderValue(value)]);
    return this;
  }

  getHeader(name) {
    const entry = this._headers.get(String(name).toLowerCase());
    return entry === undefined ? undefined : entry[1];
  }

  removeHeader(name) {
    this._headers.delete(String(name).toLowerCase());
  }

  hasHeader(name) {
    return this._headers.has(String(name).toLowerCase());
  }

  setTimeout(milliseconds, callback = undefined) {
    const value = Number(milliseconds);
    this._timeoutMs = Number.isFinite(value) && value > 0 ? value : 0;
    if (typeof callback === "function") {
      this.once("timeout", callback);
    }
    if (this._socket !== null && typeof this._socket.setTimeout === "function") {
      this._socket.setTimeout(this._timeoutMs);
    }
    return this;
  }

  flushHeaders() {
    if (this._headSent || this._closed || this._aborted) {
      return;
    }
    this._flushOnly = true;
    this._flush();
  }

  _teardown() {
    if (this._aborted) {
      return;
    }
    this._aborted = true;
    this._closed = true;
    if (
      this._queuedForAgent &&
      this._agent !== null &&
      this._agentKey !== null &&
      typeof this._agent._removeQueued === "function"
    ) {
      this._queuedForAgent = false;
      this._agent._removeQueued(this._agentKey, this);
    }
    this._releaseAgentSlot();
    if (this._parser !== null) {
      this._parser.cleanup();
      this._parser = null;
    }
    if (this._socket !== null) {
      this._detachSocket(this._socket);
      if (!this._socket.destroyed) {
        this._socket.destroy();
      }
    }
  }

  abort() {
    if (this._aborted) {
      return;
    }
    this._teardown();
    this.emit("abort");
  }

  destroy(error = null) {
    this._teardown();
    return super.destroy(error);
  }

  _buildHeaders() {
    const entries = Array.from(this._headers.values()).map(([name, value]) => [name, value]);
    const hostValue =
      this._port === this._defaultPort ? String(this.host) : String(this.host) + ":" + String(this._port);
    if (findHeader(entries, "host") === undefined) {
      entries.unshift(["Host", hostValue]);
    }
    if (this._connectOptions.setHost === false) {
      const index = entries.findIndex(([name]) => name.toLowerCase() === "host");
      if (index !== -1) {
        entries.splice(index, 1);
      }
    }
    if (this._connectOptions.auth !== undefined && this._connectOptions.auth !== null) {
      if (findHeader(entries, "authorization") === undefined) {
        entries.push([
          "Authorization",
          "Basic " + Buffer.from(String(this._connectOptions.auth)).toString("base64"),
        ]);
      }
    }
    if (findHeader(entries, "connection") === undefined) {
      const keepAlive = this._agent !== null && this._agent.keepAlive === true;
      entries.push(["Connection", keepAlive ? "keep-alive" : "close"]);
    }
    return entries;
  }

  _buildRequestHead(hasBody) {
    const entries = this._buildHeaders();
    const encodingHeader = findHeader(entries, "transfer-encoding");
    const lengthHeader = findHeader(entries, "content-length");
    if (encodingHeader !== undefined) {
      this._chunked = String(encodingHeader[1]).toLowerCase().includes("chunked");
    } else if (lengthHeader !== undefined) {
      this._chunked = false;
    } else if (hasBody) {
      this._chunked = true;
      entries.push(["Transfer-Encoding", "chunked"]);
    } else {
      this._chunked = false;
    }
    const lines = [String(this.method) + " " + String(this.path) + " HTTP/1.1"];
    for (const [name, value] of entries) {
      lines.push(name + ": " + value);
    }
    return Buffer.from(lines.join("\r\n") + "\r\n\r\n", "latin1");
  }

  _flush(callback = null) {
    if (callback !== null) {
      this._pendingCallback = callback;
    }
    if (this._closed || this._aborted) {
      this._settlePendingCallback(null);
      return;
    }
    if (!this._socketReady()) {
      return;
    }
    const socket = this._socket;
    const parts = [];
    try {
      const body = this._body.length === 0 ? Buffer.alloc(0) : Buffer.concat(this._body);
      this._body = [];
      if (!this._headSent) {
        const hasBody = body.length > 0 || this._flushOnly;
        const head = this._header !== null && this._header !== undefined
          ? Buffer.from(this._header, "latin1")
          : this._buildRequestHead(hasBody);
        parts.push(head);
        this._headSent = true;
        this._flushOnly = false;
        if (this._parser === null) {
          this._parser = attachResponseParser(this, socket, this.method);
        }
      }
      if (body.length > 0) {
        parts.push(this._chunked ? chunkFrame(body) : body);
      }
      if (this._finishing && !this._endSent) {
        this._endSent = true;
        if (this._chunked) {
          parts.push(Buffer.from("0\r\n\r\n", "latin1"));
        }
      }
    } catch (error) {
      this._settlePendingCallback(asError(error));
      return;
    }
    if (parts.length === 0) {
      this._settlePendingCallback(null);
      return;
    }
    const payload = parts.length === 1 ? parts[0] : Buffer.concat(parts);
    if (socket.writable === false) {
      // A proxy that rejected CONNECT hands back a read-only replay socket:
      // the request bytes must not reach the proxy, but the replayed response
      // still flows through the parser above.
      this._settlePendingCallback(null);
      return;
    }
    try {
      socket.write(payload, (error) => {
        this._settlePendingCallback(error === null || error === undefined ? null : asError(error));
      });
    } catch (error) {
      this._settlePendingCallback(asError(error));
    }
  }

  _write(chunk, encoding, callback) {
    let bytes;
    try {
      bytes = typeof chunk === "string" ? Buffer.from(chunk, encoding || "utf8") : Buffer.from(chunk);
    } catch (error) {
      callback(asError(error));
      return;
    }
    if (bytes.length === 0) {
      callback();
      return;
    }
    this._body.push(bytes);
    this._flush(callback);
  }

  _final(callback) {
    this._finishing = true;
    this._flush(callback);
  }
}

function parseRequestHead(text) {
  const lines = text.split("\r\n");
  const requestLine = lines.shift() || "";
  const parts = requestLine.split(" ");
  if (parts.length < 3 || parts[0].length === 0) {
    const error = new Error("http: invalid request line");
    error.code = "HPE_INVALID_CONSTANT";
    throw error;
  }
  const request = {
    method: parts[0],
    url: parts[1],
    httpVersion: parts[2].replace(/^HTTP\//, ""),
    headers: {},
    rawHeaders: [],
  };
  for (const line of lines) {
    if (line.length === 0) {
      continue;
    }
    const colon = line.indexOf(":");
    if (colon <= 0) {
      continue;
    }
    const name = line.slice(0, colon).trim();
    const value = line.slice(colon + 1).trim();
    request.rawHeaders.push(name, value);
    const key = name.toLowerCase();
    if (Object.prototype.hasOwnProperty.call(request.headers, key)) {
      request.headers[key] += ", " + value;
    } else {
      request.headers[key] = value;
    }
  }
  return request;
}

function requestKeepAlive(info) {
  const connection = typeof info.headers.connection === "string" ? info.headers.connection.toLowerCase() : "";
  if (info.httpVersion === "1.1") {
    return !connection.includes("close");
  }
  return connection.includes("keep-alive");
}

function headerValues(value) {
  if (Array.isArray(value)) {
    return value.map((item) => String(item));
  }
  return [String(value)];
}

class ServerResponse extends Writable {
  constructor(req, socket, keepAlive) {
    super();
    this.req = req;
    this.socket = socket;
    this.connection = socket;
    this.statusCode = 200;
    this.statusMessage = undefined;
    this.headersSent = false;
    this.finished = false;
    this._headers = new Map();
    this._keepAlive = keepAlive;
    this._headWritten = false;
    this._chunked = false;
    this._isHead = req !== null && req.method === "HEAD";
    this.once("finish", () => {
      this.finished = true;
    });
  }

  setHeader(name, value) {
    if (this.headersSent) {
      const error = new Error("Cannot set headers after they are sent to the client");
      error.code = "ERR_HTTP_HEADERS_SENT";
      throw error;
    }
    const key = String(name).toLowerCase();
    this._headers.set(key, [String(name), headerValues(value)]);
    return this;
  }

  appendHeader(name, value) {
    const key = String(name).toLowerCase();
    const existing = this._headers.get(key);
    if (existing === undefined) {
      return this.setHeader(name, value);
    }
    existing[1] = existing[1].concat(headerValues(value));
    return this;
  }

  getHeader(name) {
    const entry = this._headers.get(String(name).toLowerCase());
    if (entry === undefined) {
      return undefined;
    }
    return entry[1].length === 1 ? entry[1][0] : entry[1].slice();
  }

  getHeaders() {
    const out = {};
    for (const [key, entry] of this._headers) {
      out[key] = entry[1].length === 1 ? entry[1][0] : entry[1].slice();
    }
    return out;
  }

  hasHeader(name) {
    return this._headers.has(String(name).toLowerCase());
  }

  removeHeader(name) {
    if (this.headersSent) {
      const error = new Error("Cannot remove headers after they are sent to the client");
      error.code = "ERR_HTTP_HEADERS_SENT";
      throw error;
    }
    this._headers.delete(String(name).toLowerCase());
  }

  writeHead(statusCode, statusMessage = undefined, headers = undefined) {
    if (this.headersSent) {
      const error = new Error("Cannot write headers after they are sent to the client");
      error.code = "ERR_HTTP_HEADERS_SENT";
      throw error;
    }
    let message = statusMessage;
    let bag = headers;
    if (message !== null && typeof message === "object") {
      bag = message;
      message = undefined;
    }
    this.statusCode = Number(statusCode);
    if (typeof message === "string") {
      this.statusMessage = message;
    }
    if (Array.isArray(bag)) {
      for (let index = 0; index + 1 < bag.length; index += 2) {
        this.setHeader(bag[index], bag[index + 1]);
      }
    } else if (bag !== null && typeof bag === "object") {
      for (const [name, value] of Object.entries(bag)) {
        if (value !== undefined && value !== null) {
          this.setHeader(name, value);
        }
      }
    }
    return this;
  }

  flushHeaders() {
    if (!this._headWritten) {
      this._flushHead();
    }
  }

  setTimeout(milliseconds, callback = undefined) {
    if (typeof callback === "function") {
      this.once("timeout", callback);
    }
    void milliseconds;
    return this;
  }

  writeContinue() {
    this.socket.write("HTTP/1.1 100 Continue\r\n\r\n");
  }

  _serializeHead() {
    const code = Number.isInteger(this.statusCode) ? this.statusCode : 200;
    const message =
      typeof this.statusMessage === "string" && this.statusMessage.length > 0
        ? this.statusMessage
        : STATUS_CODES[code] || "Unknown";
    const lines = [`HTTP/1.1 ${code} ${message}`];
    const headers = new Map(this._headers);
    if (!headers.has("connection")) {
      headers.set("connection", ["Connection", [this._keepAlive ? "keep-alive" : "close"]]);
    }
    const bodyAllowed = code !== 204 && code !== 304 && !(code >= 100 && code < 200);
    const encoding = headers.get("transfer-encoding");
    const chunkedHeader =
      encoding !== undefined &&
      encoding[1].some((value) =>
        String(value)
          .toLowerCase()
          .split(",")
          .some((part) => part.trim() === "chunked"));
    const framed = headers.has("content-length") || encoding !== undefined;
    if (chunkedHeader) {
      // A caller-provided `Transfer-Encoding: chunked` still expects `write()`
      // to frame the body (as Node does).
      this._chunked = true;
    } else if (!framed && bodyAllowed && !this._isHead && this.req.httpVersion === "1.1") {
      headers.set("transfer-encoding", ["Transfer-Encoding", ["chunked"]]);
      this._chunked = true;
    }
    for (const entry of headers.values()) {
      const [name, values] = entry;
      for (const value of values) {
        lines.push(`${name}: ${value}`);
      }
    }
    return lines.join("\r\n") + "\r\n\r\n";
  }

  _flushHead() {
    if (this._headWritten) {
      return;
    }
    this._headWritten = true;
    this.headersSent = true;
    const head = this._serializeHead();
    this.socket.write(head);
  }

  _write(chunk, encoding, callback) {
    try {
      this._flushHead();
      const bytes = typeof chunk === "string" ? Buffer.from(chunk, encoding || "utf8") : Buffer.from(chunk);
      if (!this._isHead && bytes.length > 0) {
        if (this._chunked) {
          this.socket.write(Buffer.from(bytes.length.toString(16) + "\r\n"));
          this.socket.write(bytes);
          this.socket.write(Buffer.from("\r\n"));
        } else {
          this.socket.write(bytes);
        }
      }
    } catch (error) {
      callback(asError(error));
      return;
    }
    callback();
  }

  _final(callback) {
    try {
      this._flushHead();
      if (this._chunked && !this._isHead) {
        this.socket.write(Buffer.from("0\r\n\r\n"));
      }
    } catch (error) {
      callback(asError(error));
      return;
    }
    callback();
  }

  destroy(error = null) {
    if (!this.socket.destroyed) {
      this.socket.destroy(error === null ? undefined : error);
    }
    return super.destroy(error);
  }
}

function setupConnection(server, socket) {
  let buffer = Buffer.alloc(0);
  let state = "head";
  let current = null;
  let processing = false;
  let headerTimer = null;
  let requestTimer = null;
  let keepAliveTimer = null;
  const maxHeadBytes = 1024 * 1024;

  const clearTimer = (handle) => {
    if (handle !== null) {
      globalThis.clearTimeout(handle);
    }
    return null;
  };
  const clearTimers = () => {
    headerTimer = clearTimer(headerTimer);
    requestTimer = clearTimer(requestTimer);
    keepAliveTimer = clearTimer(keepAliveTimer);
  };
  const armTimer = (milliseconds, task) => {
    if (typeof milliseconds !== "number" || milliseconds <= 0) {
      return null;
    }
    return globalThis.setTimeout(task, milliseconds);
  };

  const detach = () => {
    clearTimers();
    socket.removeListener("data", onData);
    socket.removeListener("end", onEnd);
    socket.removeListener("close", onClose);
    socket.removeListener("timeout", onTimeout);
  };

  const closeSocket = () => {
    if (state === "closed") {
      return;
    }
    state = "closed";
    detach();
    try {
      socket.end();
    } catch (ignored) {
      void ignored;
    }
  };

  const armHeaderTimer = () => {
    headerTimer = clearTimer(headerTimer);
    if (state !== "head") {
      return;
    }
    headerTimer = armTimer(server.headersTimeout, () => {
      headerTimer = null;
      closeSocket();
    });
  };

  const armKeepAliveTimer = () => {
    keepAliveTimer = clearTimer(keepAliveTimer);
    keepAliveTimer = armTimer(server.keepAliveTimeout, () => {
      keepAliveTimer = null;
      if (state === "head" && current === null) {
        closeSocket();
      }
    });
  };

  const armRequestTimer = () => {
    requestTimer = clearTimer(requestTimer);
    requestTimer = armTimer(server.requestTimeout, () => {
      requestTimer = null;
      if (state !== "closed" && state !== "upgrade") {
        closeSocket();
      }
    });
  };

  const fail = (message, code) => {
    if (state === "closed") {
      return;
    }
    state = "closed";
    detach();
    try {
      socket.write("HTTP/1.1 400 Bad Request\r\nConnection: close\r\nContent-Length: 0\r\n\r\n");
    } catch (ignored) {
      void ignored;
    }
    try {
      socket.end();
    } catch (ignored) {
      void ignored;
    }
    void message;
    void code;
  };

  const maybeFinish = (cur) => {
    if (cur !== current) {
      return;
    }
    if (!cur.responseDone) {
      return;
    }
    if (!cur.keepAlive) {
      closeSocket();
      return;
    }
    if (!cur.bodyDone || state !== "body") {
      return;
    }
    requestTimer = clearTimer(requestTimer);
    state = "head";
    current = null;
    if (buffer.length > 0) {
      armHeaderTimer();
    } else {
      armKeepAliveTimer();
    }
    process();
  };

  const completeBody = (cur) => {
    if (cur.bodyDone) {
      return;
    }
    cur.bodyDone = true;
    cur.req.complete = true;
    cur.req.push(null);
    maybeFinish(cur);
  };

  const pushBody = (cur, chunk) => {
    if (chunk.length > 0) {
      cur.req.push(chunk);
    }
  };

  const process = () => {
    if (processing) {
      return;
    }
    processing = true;
    try {
      while (state === "head" || state === "body") {
        if (state === "head") {
          const marker = buffer.indexOf("\r\n\r\n");
          if (marker === -1) {
            if (buffer.length > maxHeadBytes) {
              fail("http: request headers are too large", "HPE_HEADER_OVERFLOW");
            }
            return;
          }
          headerTimer = clearTimer(headerTimer);
          keepAliveTimer = clearTimer(keepAliveTimer);
          const headText = buffer.subarray(0, marker).toString("latin1");
          buffer = buffer.subarray(marker + 4);
          let info;
          try {
            info = parseRequestHead(headText);
          } catch (error) {
            fail(asError(error).message, error.code || "HPE_INVALID_CONSTANT");
            return;
          }
          if (info.method === "CONNECT") {
            // Node's proxy-server seam: hand the raw tunnel socket to the
            // `connect` listener instead of producing a request/response.
            state = "upgrade";
            const head = buffer.length > 0 ? buffer : Buffer.alloc(0);
            buffer = Buffer.alloc(0);
            detach();
            const req = new IncomingMessage(socket, info.method);
            req.url = info.url;
            req.httpVersion = info.httpVersion;
            const parts = info.httpVersion.split(".");
            req.httpVersionMajor = Number(parts[0]) || 1;
            req.httpVersionMinor = Number(parts[1]) || 0;
            req.headers = info.headers;
            req.rawHeaders = info.rawHeaders;
            req.complete = true;
            server.emit("connect", req, socket, head);
            return;
          }
          if (info.headers.upgrade !== undefined) {
            state = "upgrade";
            const head = buffer.length > 0 ? buffer : Buffer.alloc(0);
            buffer = Buffer.alloc(0);
            detach();
            const req = new IncomingMessage(socket, info.method);
            req.url = info.url;
            req.httpVersion = info.httpVersion;
            const versionParts = info.httpVersion.split(".");
            req.httpVersionMajor = Number(versionParts[0]) || 1;
            req.httpVersionMinor = Number(versionParts[1]) || 0;
            req.headers = info.headers;
            req.rawHeaders = info.rawHeaders;
            req.complete = true;
            server.emit("upgrade", req, socket, head);
            return;
          }
          const keepAlive = requestKeepAlive(info);
          const req = new IncomingMessage(socket, info.method);
          req.url = info.url;
          req.httpVersion = info.httpVersion;
          const versionParts = info.httpVersion.split(".");
          req.httpVersionMajor = Number(versionParts[0]) || 1;
          req.httpVersionMinor = Number(versionParts[1]) || 0;
          req.headers = info.headers;
          req.rawHeaders = info.rawHeaders;
          const res = new ServerResponse(req, socket, keepAlive);
          req.res = res;
          const cur = {
            req,
            res,
            keepAlive,
            bodyDone: false,
            responseDone: false,
            bodyKind: "none",
            remaining: 0,
            chunkState: "size",
          };
          const encoding = info.headers["transfer-encoding"];
          if (typeof encoding === "string" && encoding.toLowerCase().includes("chunked")) {
            cur.bodyKind = "chunked";
          } else if (info.headers["content-length"] !== undefined) {
            const length = Number(info.headers["content-length"]);
            if (!Number.isFinite(length) || length < 0) {
              fail("http: invalid Content-Length", "HPE_INVALID_CONTENT_LENGTH");
              return;
            }
            cur.bodyKind = length === 0 ? "none" : "length";
            cur.remaining = length;
          }
          current = cur;
          state = "body";
          armRequestTimer();
          res.once("finish", () => {
            cur.responseDone = true;
            maybeFinish(cur);
          });
          server.emit("request", req, res);
          continue;
        }
        const cur = current;
        if (cur === null) {
          state = "head";
          continue;
        }
        if (cur.bodyDone) {
          return;
        }
        if (cur.bodyKind === "none") {
          completeBody(cur);
          continue;
        }
        if (cur.bodyKind === "length") {
          if (buffer.length === 0) {
            return;
          }
          const take = Math.min(cur.remaining, buffer.length);
          const chunk = buffer.subarray(0, take);
          buffer = buffer.subarray(take);
          cur.remaining -= take;
          pushBody(cur, chunk);
          if (cur.remaining === 0) {
            completeBody(cur);
            continue;
          }
          return;
        }
        if (cur.chunkState === "size") {
          const lineEnd = buffer.indexOf("\r\n");
          if (lineEnd === -1) {
            return;
          }
          const line = buffer.subarray(0, lineEnd).toString("latin1");
          const sizeText = line.split(";")[0].trim();
          const size = Number.parseInt(sizeText, 16);
          if (!Number.isFinite(size) || size < 0) {
            fail("http: invalid chunk size", "HPE_INVALID_CHUNK_SIZE");
            return;
          }
          buffer = buffer.subarray(lineEnd + 2);
          if (size === 0) {
            cur.chunkState = "trailer";
          } else {
            cur.remaining = size;
            cur.chunkState = "data";
          }
          continue;
        }
        if (cur.chunkState === "data") {
          if (buffer.length === 0) {
            return;
          }
          const take = Math.min(cur.remaining, buffer.length);
          const chunk = buffer.subarray(0, take);
          buffer = buffer.subarray(take);
          cur.remaining -= take;
          pushBody(cur, chunk);
          if (cur.remaining === 0) {
            cur.chunkState = "crlf";
          }
          continue;
        }
        if (cur.chunkState === "crlf") {
          if (buffer.length < 2) {
            return;
          }
          buffer = buffer.subarray(2);
          cur.chunkState = "size";
          continue;
        }
        if (cur.chunkState === "trailer") {
          if (buffer.length >= 2 && buffer[0] === 13 && buffer[1] === 10) {
            buffer = buffer.subarray(2);
            completeBody(cur);
            continue;
          }
          const end = buffer.indexOf("\r\n\r\n");
          if (end === -1) {
            return;
          }
          buffer = buffer.subarray(end + 4);
          completeBody(cur);
          continue;
        }
        return;
      }
    } finally {
      processing = false;
    }
  };

  function onData(chunk) {
    if (state === "closed" || state === "upgrade") {
      return;
    }
    if (state === "head" && keepAliveTimer !== null) {
      keepAliveTimer = clearTimer(keepAliveTimer);
      armHeaderTimer();
    }
    const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
    buffer = buffer.length === 0 ? bytes : Buffer.concat([buffer, bytes]);
    process();
  }

  function onEnd() {
    if (state === "closed" || state === "upgrade") {
      return;
    }
    if (state === "body" && current !== null && !current.bodyDone) {
      current.req.aborted = true;
      current.bodyDone = true;
      current.req.push(null);
    }
    state = "closed";
    detach();
  }

  function onClose() {
    if (state === "closed") {
      return;
    }
    if (state === "body" && current !== null && !current.bodyDone) {
      current.req.aborted = true;
    }
    state = "closed";
    detach();
  }

  function onError() {
    if (state === "closed") {
      return;
    }
    state = "closed";
    detach();
  }

  function onTimeout() {
    if (state === "closed" || state === "upgrade") {
      return;
    }
    server.emit("timeout", socket);
  }

  socket.on("data", onData);
  socket.on("end", onEnd);
  socket.on("close", onClose);
  socket.on("error", onError);
  socket.on("timeout", onTimeout);
  if (typeof server.timeout === "number" && server.timeout > 0) {
    socket.setTimeout(server.timeout);
  }
  armHeaderTimer();
}

class Server extends net.Server {
  constructor(options = undefined, requestListener = undefined) {
    if (typeof options === "function") {
      requestListener = options;
      options = undefined;
    }
    super();
    this._httpOptions = options !== null && typeof options === "object" ? options : {};
    this.headersTimeout = typeof this._httpOptions.headersTimeout === "number" ? this._httpOptions.headersTimeout : 60000;
    this.requestTimeout = typeof this._httpOptions.requestTimeout === "number" ? this._httpOptions.requestTimeout : 300000;
    this.keepAliveTimeout =
      typeof this._httpOptions.keepAliveTimeout === "number" ? this._httpOptions.keepAliveTimeout : 5000;
    this.timeout = typeof this._httpOptions.timeout === "number" ? this._httpOptions.timeout : 0;
    if (typeof requestListener === "function") {
      this.on("request", requestListener);
    }
    this.on("connection", (socket) => {
      setupConnection(this, socket);
    });
  }

  setTimeout(milliseconds, callback = undefined) {
    this.timeout = Number(milliseconds) || 0;
    if (typeof callback === "function") {
      this.once("timeout", callback);
    }
    return this;
  }

  closeAllConnections() {}

  closeIdleConnections() {}
}

function createServer(options = undefined, requestListener = undefined) {
  if (typeof options === "function") {
    return new Server(options);
  }
  return new Server(options, requestListener);
}

function requestWithSecure(secure, args) {
  const { options, callback } = normalizeRequestArgs(args);
  return new ClientRequest(options, callback, secure);
}

export function request(...args) {
  return requestWithSecure(false, args);
}

export function get(...args) {
  const req = request(...args);
  req.end();
  return req;
}

// Internal seam for node:https (not part of Node's public http API).
export function _requestWithSecure(secure, ...args) {
  return requestWithSecure(secure, args);
}

export { Agent, ClientRequest, IncomingMessage, Server, ServerResponse, globalAgent };

export default {
  Agent,
  METHODS,
  STATUS_CODES,
  ClientRequest,
  IncomingMessage,
  Server,
  ServerResponse,
  createServer,
  globalAgent,
  request,
  get,
  _requestWithSecure,
};
