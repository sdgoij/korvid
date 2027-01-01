// node:https — the node:http client with TLS connections by default, plus a
// TLS `createServer` that decodes accepted sockets in the native worker and
// hands the decrypted stream to the node:http server parser.

import { Buffer } from "node:buffer";
import {
  Agent as HttpAgent,
  ClientRequest,
  IncomingMessage,
  METHODS,
  STATUS_CODES,
  Server as HttpServer,
  _requestWithSecure,
  globalAgent as httpGlobalAgent,
} from "node:http";
import tls from "node:tls";

export class Agent extends HttpAgent {}

export const globalAgent = httpGlobalAgent;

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
  throw new TypeError("node:https: server option `" + name + "` must be a PEM string, Buffer or array");
}

function pfxBase64(value) {
  if (value === undefined || value === null) {
    return undefined;
  }
  if (value instanceof Uint8Array) {
    return Buffer.from(value).toString("base64");
  }
  if (typeof value === "string") {
    return Buffer.from(value, "latin1").toString("base64");
  }
  throw new TypeError("node:https: server option `pfx` must be a PKCS#12 Buffer or string");
}

export class Server extends HttpServer {
  constructor(options = undefined, requestListener = undefined) {
    if (typeof options === "function") {
      requestListener = options;
      options = undefined;
    }
    super();
    const tlsOptions = options !== null && typeof options === "object" ? options : {};
    const pfx = pfxBase64(tlsOptions.pfx);
    const requestCert = tlsOptions.requestCert === true;
    const hasCa = tlsOptions.ca !== undefined && tlsOptions.ca !== null;
    if (requestCert && !hasCa) {
      throw new TypeError("node:https: requestCert requires a `ca` certificate");
    }
    if (pfx !== undefined) {
      this._listenTls = { pfxBase64: pfx, requestCert };
      if (tlsOptions.passphrase !== undefined && tlsOptions.passphrase !== null) {
        this._listenTls.passphrase = String(tlsOptions.passphrase);
      }
    } else {
      if (tlsOptions.key === undefined || tlsOptions.key === null) {
        throw new TypeError("node:https: server options must include `key` or `pfx`");
      }
      if (tlsOptions.cert === undefined || tlsOptions.cert === null) {
        throw new TypeError("node:https: server options must include `cert` or `pfx`");
      }
      this._listenTls = {
        certPem: pemText(tlsOptions.cert, "cert"),
        keyPem: pemText(tlsOptions.key, "key"),
        requestCert,
      };
    }
    if (hasCa) {
      this._listenTls.caPem = pemText(tlsOptions.ca, "ca");
    }
    if (typeof requestListener === "function") {
      this.on("request", requestListener);
    }
  }

  _newAcceptedSocket() {
    const socket = new tls.TLSSocket();
    socket.encrypted = true;
    return socket;
  }
}

export function createServer(options = undefined, requestListener = undefined) {
  return new Server(options, requestListener);
}

export function request(...args) {
  return _requestWithSecure(true, ...args);
}

export function get(...args) {
  const req = request(...args);
  req.end();
  return req;
}

export { ClientRequest, IncomingMessage, METHODS, STATUS_CODES };

export default {
  Agent,
  METHODS,
  STATUS_CODES,
  ClientRequest,
  IncomingMessage,
  Server,
  createServer,
  globalAgent,
  request,
  get,
};
