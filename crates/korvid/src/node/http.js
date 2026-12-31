// node:http — HTTP/1.1 client over node:net/node:tls. The request side buffers
// the outgoing body until end() (enough for handshake requests and ordinary
// JSON/form bodies), while responses stream through IncomingMessage. A `101`
// response with an `upgrade` header emits the standard `upgrade` event and
// hands the still-open socket plus any trailing bytes to the caller (the path
// `ws` uses for its handshake). Servers/listen are a later slice.

import { Buffer } from "node:buffer";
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

function normalizeRequestArgs(args) {
  let first = args[0];
  let callback = typeof args[1] === "function" ? args[1] : undefined;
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
  } else if (first !== null && typeof first === "object") {
    options = { ...first };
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

function findHeader(entries, name) {
  const lower = name.toLowerCase();
  for (let index = 0; index < entries.length; index++) {
    if (entries[index][0].toLowerCase() === lower) {
      return entries[index];
    }
  }
  return undefined;
}

class IncomingMessage extends Readable {
  constructor(socket, method) {
    super();
    this.socket = socket;
    this.httpVersion = "1.1";
    this.statusCode = 0;
    this.statusMessage = "";
    this.headers = {};
    this.rawHeaders = [];
    this.complete = false;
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

  const finishResponse = () => {
    if (finished || response === null) {
      return;
    }
    finished = true;
    state = "done";
    cleanup();
    response.complete = true;
    response.push(null);
    if (!socket.destroyed) {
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
      const noBody =
        method === "HEAD" ||
        info.statusCode === 204 ||
        info.statusCode === 304 ||
        (info.headers["content-length"] !== undefined &&
          Number(info.headers["content-length"]) === 0);
      if (noBody) {
        finishResponse();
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
          finishResponse();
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
          finishResponse();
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
          finishResponse();
          return;
        }
        const end = buffer.indexOf("\r\n\r\n");
        if (end === -1) {
          return;
        }
        buffer = buffer.subarray(end + 4);
        finishResponse();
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

class ClientRequest extends Writable {
  constructor(options, callback, secure) {
    super();
    this.method = (options.method === undefined ? "GET" : String(options.method)).toUpperCase();
    this.path = options.path;
    this.host = options.host;
    this.protocol = options.protocol;
    this.secure = secure === true;
    this._headers = new Map();
    for (const [name, value] of headerEntries(options.headers)) {
      this._headers.set(name.toLowerCase(), [name, value]);
    }
    this._body = [];
    this._socket = null;
    this._parser = null;
    this._pendingWrite = null;
    this._sent = false;
    this._closed = false;
    this._aborted = false;
    this._hadError = false;
    this._timeoutMs = typeof options.timeout === "number" && options.timeout > 0 ? options.timeout : 0;
    this._defaultPort = this.secure ? 443 : 80;
    this._port = options.port === undefined || options.port === null ? this._defaultPort : Number(options.port);
    this._connectOptions = options;
    if (typeof callback === "function") {
      this.once("response", callback);
    }
    this._openSocket();
  }

  _openSocket() {
    const options = this._connectOptions;
    const connectOptions = { ...options, host: this.host, port: this._port };
    delete connectOptions.path;
    delete connectOptions.headers;
    delete connectOptions.method;
    delete connectOptions.createConnection;
    delete connectOptions.agent;
    delete connectOptions.auth;
    let socket;
    try {
      if (typeof options.createConnection === "function") {
        socket = options.createConnection(connectOptions);
      } else if (this.secure) {
        socket = tls.connect(connectOptions);
      } else {
        socket = net.connect(connectOptions);
      }
    } catch (error) {
      this._deferredError(asError(error));
      return;
    }
    if (socket === null || socket === undefined || typeof socket.on !== "function") {
      this._deferredError(new TypeError("http.request: createConnection did not return a socket"));
      return;
    }
    this._socket = socket;
    if (this._timeoutMs > 0 && typeof socket.setTimeout === "function") {
      socket.setTimeout(this._timeoutMs);
    }
    socket.on("timeout", () => {
      if (!this._closed) {
        this.emit("timeout");
      }
    });
    socket.on("error", (error) => {
      if (!this._closed) {
        this._hadError = true;
        this.emit("error", error);
      }
    });
    socket.on("close", () => {
      this._closed = true;
    });
    if (socket.encrypted === true) {
      socket.once("secureConnect", () => this._onSocketReady(socket));
    } else {
      socket.once("connect", () => this._onSocketReady(socket));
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
    if (this._pendingWrite !== null) {
      const pending = this._pendingWrite;
      this._pendingWrite = null;
      this._sendNow(pending, socket);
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
    // Headers are written with the body at end().
  }

  abort() {
    if (this._aborted) {
      return;
    }
    this._aborted = true;
    this._closed = true;
    if (this._parser !== null) {
      this._parser.cleanup();
    }
    if (this._socket !== null && !this._socket.destroyed) {
      this._socket.destroy();
    }
    this.emit("abort");
  }

  destroy(error = null) {
    if (this._destroyed) {
      return this;
    }
    this.abort();
    return super.destroy(error);
  }

  _buildHeaders(bodyLength) {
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
      entries.push(["Connection", "close"]);
    }
    if (
      bodyLength > 0 &&
      findHeader(entries, "content-length") === undefined &&
      findHeader(entries, "transfer-encoding") === undefined
    ) {
      entries.push(["Content-Length", String(bodyLength)]);
    }
    return entries;
  }

  _serialize() {
    const body = this._body.length === 0 ? Buffer.alloc(0) : Buffer.concat(this._body);
    this._body = [];
    const entries = this._buildHeaders(body.length);
    const lines = [String(this.method) + " " + String(this.path) + " HTTP/1.1"];
    for (const [name, value] of entries) {
      lines.push(name + ": " + value);
    }
    const head = Buffer.from(lines.join("\r\n") + "\r\n\r\n", "latin1");
    return body.length === 0 ? head : Buffer.concat([head, body]);
  }

  _sendNow(payload, socket) {
    if (this._sent || this._closed || this._aborted) {
      return;
    }
    this._sent = true;
    this._parser = attachResponseParser(this, socket, this.method);
    try {
      socket.write(payload);
    } catch (error) {
      this.emit("error", asError(error));
    }
  }

  _sendRequest() {
    if (this._sent || this._closed || this._aborted) {
      return;
    }
    const payload = this._serialize();
    if (this._socket === null) {
      this._pendingWrite = payload;
      return;
    }
    if (this._socket._connected === true || this._socket._connecting !== true) {
      this._sendNow(payload, this._socket);
    } else {
      this._pendingWrite = payload;
    }
  }

  _write(chunk, encoding, callback) {
    try {
      const bytes =
        typeof chunk === "string" ? Buffer.from(chunk, encoding || "utf8") : Buffer.from(chunk);
      this._body.push(bytes);
      callback();
    } catch (error) {
      callback(error);
    }
  }

  _final(callback) {
    try {
      this._sendRequest();
      callback();
    } catch (error) {
      callback(error);
    }
  }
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

export { ClientRequest, IncomingMessage };

export default {
  METHODS,
  STATUS_CODES,
  ClientRequest,
  IncomingMessage,
  request,
  get,
  _requestWithSecure,
};
