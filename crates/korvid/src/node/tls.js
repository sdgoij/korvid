// node:tls — TLS client sockets over the native socket worker + rustls.
// The TCP connect and TLS handshake happen in the worker; `secureConnect`
// fires once the handshake completes. Verification uses the bundled root
// store and can be disabled per connection with `rejectUnauthorized: false`.

import { Socket } from "node:net";

function normalizeArgs(args) {
  const first = args[0];
  let options;
  let callback;
  if (first !== null && typeof first === "object") {
    options = { ...first };
    callback = typeof args[1] === "function" ? args[1] : undefined;
  } else {
    options = { port: first };
    let index = 1;
    if (typeof args[index] === "string") {
      options.host = args[index];
      index += 1;
    }
    if (args[index] !== null && typeof args[index] === "object") {
      Object.assign(options, args[index]);
      index += 1;
    }
    if (typeof args[index] === "function") {
      callback = args[index];
    }
  }
  if (options.port === undefined || options.port === null) {
    options.port = 443;
  }
  if (typeof options.host !== "string" || options.host.length === 0) {
    options.host = "localhost";
  }
  if (typeof options.servername !== "string" || options.servername.length === 0) {
    options.servername = options.host;
  }
  if (options.rejectUnauthorized === undefined) {
    options.rejectUnauthorized = true;
  }
  if (options.pfx !== undefined && options.pfx !== null) {
    throw new Error("tls: pfx client certificates are not supported; provide PEM cert/key");
  }
  options.tls = true;
  return { options, callback };
}

export class TLSSocket extends Socket {
  constructor(options = undefined) {
    super(options);
    this.encrypted = true;
    this.authorized = false;
    this.authorizationError = null;
  }

  connect(...args) {
    const { options, callback } = normalizeArgs(args);
    if (typeof callback === "function") {
      this.once("secureConnect", callback);
    }
    return super.connect(options);
  }

  getProtocol() {
    return "TLSv1.3";
  }
}

export function connect(...args) {
  const socket = new TLSSocket();
  return socket.connect(...args);
}

export function createSecureContext() {
  throw new Error("tls.createSecureContext is not supported yet");
}

export default {
  TLSSocket,
  connect,
  createSecureContext,
};
