// node:tls — TLS client sockets over the native socket worker + rustls.
// The TCP connect and TLS handshake happen in the worker; `secureConnect`
// fires once the handshake completes. Verification uses the bundled root
// store by default, can trust a custom `ca` chain (PEM or "system") and can be
// disabled per connection with `rejectUnauthorized: false`.

import { Buffer } from "node:buffer";
import { Socket } from "node:net";

function bridge() {
  const native = globalThis.__korvid;
  if (!native) {
    throw new Error("korvid: the native host bridge is not installed");
  }
  return native;
}

let systemCACertificates = null;

export function getCACertificates(type = "default") {
  const kind = String(type === undefined || type === null ? "default" : type);
  if (kind === "system") {
    if (systemCACertificates === null) {
      const parsed = JSON.parse(bridge().tlsSystemRoots());
      systemCACertificates = Array.isArray(parsed) ? parsed : [];
    }
    return systemCACertificates.slice();
  }
  throw new Error(
    'tls.getCACertificates: only the "system" store is available; the default store uses bundled trust anchors',
  );
}

function caPemText(ca) {
  if (ca === undefined || ca === null) {
    return undefined;
  }
  if (ca === "system") {
    const certificates = getCACertificates("system");
    if (certificates.length === 0) {
      throw new Error("tls: the system certificate store returned no certificates");
    }
    return certificates.join("");
  }
  if (ca === "default" || ca === "bundled") {
    return undefined;
  }
  if (typeof ca === "string") {
    return ca;
  }
  if (ca instanceof Uint8Array) {
    return new TextDecoder().decode(ca);
  }
  if (Array.isArray(ca)) {
    let text = "";
    for (const entry of ca) {
      const pem = caPemText(entry);
      if (pem !== undefined) {
        text += pem;
      }
    }
    return text;
  }
  throw new TypeError('tls: option `ca` must be a PEM string, Buffer, array or "system"');
}

function pfxBase64(pfx) {
  if (pfx === undefined || pfx === null) {
    return undefined;
  }
  if (pfx instanceof Uint8Array) {
    return Buffer.from(pfx).toString("base64");
  }
  if (typeof pfx === "string") {
    return Buffer.from(pfx, "latin1").toString("base64");
  }
  throw new TypeError("tls: option `pfx` must be a PKCS#12 Buffer or string");
}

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
  const caPem = caPemText(options.ca);
  if (caPem !== undefined) {
    options.caPem = caPem;
  }
  const pfx = pfxBase64(options.pfx);
  if (pfx !== undefined) {
    options.pfxBase64 = pfx;
  }
  if (options.passphrase !== undefined && options.passphrase !== null) {
    options.passphrase = String(options.passphrase);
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
  getCACertificates,
};
