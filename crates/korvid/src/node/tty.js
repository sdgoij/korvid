// node:tty — terminal detection and minimal ReadStream/WriteStream wrappers.
// isatty checks the host's standard descriptors; raw-mode state is tracked on
// the stream without switching terminal modes.

import { Readable, Writable } from "node:stream";

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.ttyIsatty !== "function") {
    throw new Error("korvid: node:tty is not available in this host");
  }
  return native;
}

export function isatty(fd) {
  const value = typeof fd === "number" ? fd : Number(fd);
  if (!Number.isInteger(value) || value < 0) {
    return false;
  }
  try {
    return bridge().ttyIsatty(value) === true;
  } catch (error) {
    void error;
    return false;
  }
}

export class ReadStream extends Readable {
  constructor(fd = 0) {
    super();
    this.fd = fd;
    this.isTTY = isatty(fd);
    this._rawMode = false;
  }

  get isRaw() {
    return this._rawMode;
  }

  setRawMode(mode) {
    this._rawMode = Boolean(mode);
    return this;
  }

  _read() {}
}

export class WriteStream extends Writable {
  constructor(fd = 1) {
    super();
    this.fd = fd;
    this.isTTY = isatty(fd);
    this.columns = 80;
    this.rows = 24;
  }

  getWindowSize() {
    return [this.columns, this.rows];
  }

  _write(chunk, encoding, callback) {
    const processObject = globalThis.process;
    const target =
      this.fd === 2
        ? processObject !== undefined && processObject !== null
          ? processObject.stderr
          : null
        : this.fd === 1
          ? processObject !== undefined && processObject !== null
            ? processObject.stdout
            : null
          : null;
    if (target === null || typeof target.write !== "function") {
      callback(new Error("tty.WriteStream: only stdout and stderr writes are supported"));
      return;
    }
    try {
      target.write(chunk, encoding);
      callback();
    } catch (error) {
      callback(error);
    }
  }
}

export default { isatty, ReadStream, WriteStream };
