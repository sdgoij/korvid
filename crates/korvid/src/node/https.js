// node:https — the node:http client with TLS connections by default.
// TLS sockets come through node:tls (rustls) via the shared http client.

import {
  ClientRequest,
  IncomingMessage,
  METHODS,
  STATUS_CODES,
  _requestWithSecure,
} from "node:http";

export function createServer() {
  throw new Error("node:https: TLS servers are not supported yet");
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
  METHODS,
  STATUS_CODES,
  ClientRequest,
  IncomingMessage,
  request,
  get,
  createServer,
};
