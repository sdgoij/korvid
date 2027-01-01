// node:fs — synchronous text/binary reads, binary writes, directory and file
// mutations, symlinks and stat over the host bridge; Slag's manifest-gated
// `fs` global remains the fallback for reads when only the legacy bridge is
// present. Callback and promise APIs wrap the synchronous operations.

import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import { Readable, Writable } from "node:stream";

const watchers = new Map();

globalThis.__korvid_fs_watch_event = function (eventsJson) {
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
    const watcher = watchers.get(event.id);
    if (watcher !== undefined) {
      watcher._onEvent(event);
    }
  }
};

function hostFs() {
  const fs = globalThis.fs;
  if (fs === undefined || fs === null || typeof fs.readFileSync !== "function") {
    throw new Error("korvid: fs is not available (capabilities.fs is disabled)");
  }
  return fs;
}

function fsBridge() {
  const native = globalThis.__korvid;
  if (
    native === undefined ||
    native === null ||
    typeof native.fsWriteFile !== "function" ||
    typeof native.fsStat !== "function"
  ) {
    return null;
  }
  return native;
}

function parseResult(raw, path, syscall) {
  let parsed;
  try {
    parsed = JSON.parse(String(raw));
  } catch (error) {
    const failure = new Error("fs: invalid host response: " + error.message);
    failure.code = "EIO";
    throw failure;
  }
  if (parsed !== null && typeof parsed === "object" && parsed.ok === true) {
    return parsed;
  }
  const error = new Error(
    (parsed && typeof parsed.message === "string" ? parsed.message : "fs operation failed") +
      ", " +
      syscall +
      " '" +
      path +
      "'",
  );
  error.code = parsed && typeof parsed.code === "string" ? parsed.code : "EIO";
  error.path = path;
  error.syscall = syscall;
  throw error;
}

function fsCall(name, path, syscall, ...args) {
  const native = fsBridge();
  if (native === null) {
    throw new Error("korvid: fs is not available (capabilities.fs is disabled)");
  }
  return parseResult(native[name](...args), path, syscall);
}

function encodeData(data) {
  if (typeof data === "string") {
    return Buffer.from(data);
  }
  if (data instanceof ArrayBuffer) {
    return Buffer.from(new Uint8Array(data));
  }
  if (ArrayBuffer.isView(data)) {
    return Buffer.from(data);
  }
  return Buffer.from(String(data));
}

function readOptions(options) {
  if (typeof options === "string") {
    return { encoding: options };
  }
  if (options !== undefined && options !== null && typeof options === "object") {
    if (options.encoding === undefined || options.encoding === null) {
      return { encoding: null };
    }
    return { encoding: String(options.encoding) };
  }
  return { encoding: null };
}

function writeEncoding(options) {
  if (typeof options === "string") {
    return options;
  }
  if (options !== undefined && options !== null && typeof options === "object" && typeof options.encoding === "string") {
    return options.encoding;
  }
  return "utf8";
}

function writeFlagAppends(options) {
  if (options !== undefined && options !== null && typeof options === "object" && typeof options.flag === "string") {
    return options.flag.startsWith("a");
  }
  return false;
}

export function readFileSync(path, options = undefined) {
  const target = String(path);
  const parsed = readOptions(options);
  const fs = hostFs();
  if (parsed.encoding === null) {
    return Buffer.from(fs.readFileSync(target));
  }
  const encoding = parsed.encoding.toLowerCase();
  if (encoding === "utf8" || encoding === "utf-8") {
    return fs.readFileSync(target, "utf8");
  }
  return Buffer.from(fs.readFileSync(target)).toString(encoding);
}

function writeFileWithMode(path, data, options, append) {
  const target = String(path);
  const bytes = typeof data === "string" ? Buffer.from(data, writeEncoding(options)) : encodeData(data);
  const native = fsBridge();
  if (native !== null) {
    const useAppend = append || writeFlagAppends(options);
    fsCall("fsWriteFile", target, "open", target, bytes.toString("base64"), useAppend);
    return;
  }
  let text;
  try {
    text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch (error) {
    void error;
    throw new Error("korvid: binary file writes are not supported by the host fs");
  }
  hostFs().writeFileSync(target, text);
}

export function writeFileSync(path, data, options = undefined) {
  writeFileWithMode(path, data, options, false);
}

export function appendFileSync(path, data, options = undefined) {
  writeFileWithMode(path, data, options, true);
}

export function mkdirSync(path, options = undefined) {
  const target = String(path);
  let recursive = false;
  if (options !== undefined && options !== null && typeof options === "object") {
    recursive = options.recursive === true;
  }
  fsCall("fsMkdir", target, "mkdir", target, recursive);
}

export function rmSync(path, options = undefined) {
  const target = String(path);
  let recursive = false;
  let force = false;
  if (options !== undefined && options !== null && typeof options === "object") {
    recursive = options.recursive === true;
    force = options.force === true;
  }
  fsCall("fsRemove", target, "rm", target, recursive, force);
}

export function rmdirSync(path, options = undefined) {
  const target = String(path);
  const recursive =
    options !== undefined && options !== null && typeof options === "object" && options.recursive === true;
  fsCall("fsRemove", target, "rmdir", target, recursive, false);
}

export function unlinkSync(path) {
  const target = String(path);
  fsCall("fsRemove", target, "unlink", target, false, false);
}

export function renameSync(oldPath, newPath) {
  const from = String(oldPath);
  const to = String(newPath);
  fsCall("fsRename", from, "rename", from, to);
}

export function copyFileSync(source, destination) {
  const from = String(source);
  const to = String(destination);
  fsCall("fsCopyFile", from, "copyfile", from, to);
}

export function realpathSync(path) {
  const target = String(path);
  const result = fsCall("fsRealpath", target, "realpath", target);
  return typeof result.path === "string" ? result.path : target;
}

export function readlinkSync(path) {
  const target = String(path);
  const result = fsCall("fsReadlink", target, "readlink", target);
  return typeof result.path === "string" ? result.path : "";
}

export function symlinkSync(target, path) {
  const link = String(path);
  fsCall("fsSymlink", link, "symlink", String(target), link);
}

export function linkSync(existingPath, newPath) {
  const existing = String(existingPath);
  const link = String(newPath);
  fsCall("fsLink", link, "link", existing, link);
}

export function chmodSync(path, mode) {
  const target = String(path);
  let value = mode;
  if (typeof mode === "string") {
    value = Number.parseInt(mode, 8);
  }
  if (typeof value !== "number" || !Number.isInteger(value) || value < 0) {
    throw new TypeError("fs.chmodSync: mode must be a number or octal string");
  }
  fsCall("fsChmod", target, "chmod", target, value);
}

export class FSWatcher extends EventEmitter {
  constructor(target) {
    super();
    this._id = -1;
    this._closed = false;
    this._target = target;
  }

  _onEvent(event) {
    if (this._closed) {
      return;
    }
    this.emit(
      "change",
      typeof event.eventType === "string" ? event.eventType : "change",
      typeof event.filename === "string" ? event.filename : null,
    );
  }

  close() {
    if (this._closed) {
      return;
    }
    this._closed = true;
    if (this._id >= 0) {
      watchers.delete(this._id);
      try {
        fsCall("fsWatchClose", this._target, "close", this._id);
      } catch (error) {
        void error;
      }
    }
    this.emit("close");
  }
}

export function watch(filename, options = undefined, listener = undefined) {
  let opts = options;
  let done = listener;
  if (typeof opts === "function") {
    done = opts;
    opts = undefined;
  }
  const recursive =
    opts !== undefined && opts !== null && typeof opts === "object" && opts.recursive === true;
  const target = String(filename);
  const result = fsCall("fsWatchStart", target, "watch", target, recursive);
  const watcher = new FSWatcher(target);
  watcher._id = Number(result.id);
  watchers.set(watcher._id, watcher);
  if (typeof done === "function") {
    watcher.on("change", done);
  }
  return watcher;
}

function dirent(name, path) {
  let file = false;
  let directory = false;
  try {
    const stats = statSync(String(path) + "/" + name);
    file = stats.isFile();
    directory = stats.isDirectory();
  } catch (error) {
    file = false;
    directory = false;
  }
  return {
    name: name,
    isFile() {
      return file;
    },
    isDirectory() {
      return directory;
    },
    isSymbolicLink() {
      return false;
    },
    isFIFO() {
      return false;
    },
    isSocket() {
      return false;
    },
    isCharacterDevice() {
      return false;
    },
    isBlockDevice() {
      return false;
    },
  };
}

export function readdirSync(path, options = undefined) {
  const target = String(path);
  const names = hostFs().readdirSync(target);
  if (options !== undefined && options !== null && typeof options === "object" && options.withFileTypes === true) {
    return names.map(function (name) {
      return dirent(name, target);
    });
  }
  return names;
}

function convertStats(meta) {
  return {
    size: meta.size,
    mode: meta.mode,
    ino: meta.ino,
    dev: meta.dev,
    nlink: meta.nlink,
    uid: meta.uid,
    gid: meta.gid,
    atimeMs: meta.atimeMs,
    mtimeMs: meta.mtimeMs,
    ctimeMs: meta.ctimeMs,
    birthtimeMs: meta.birthtimeMs,
    atime: new Date(meta.atimeMs),
    mtime: new Date(meta.mtimeMs),
    ctime: new Date(meta.ctimeMs),
    birthtime: new Date(meta.birthtimeMs),
    isFile() {
      return meta.isFile === true;
    },
    isDirectory() {
      return meta.isDirectory === true;
    },
    isSymbolicLink() {
      return meta.isSymbolicLink === true;
    },
    isFIFO() {
      return false;
    },
    isSocket() {
      return false;
    },
    isCharacterDevice() {
      return false;
    },
    isBlockDevice() {
      return false;
    },
  };
}

function legacyStats(stats) {
  return {
    size: stats.size,
    mode: 0,
    ino: 0,
    dev: 0,
    nlink: 1,
    uid: 0,
    gid: 0,
    atimeMs: 0,
    mtimeMs: 0,
    ctimeMs: 0,
    birthtimeMs: 0,
    atime: new Date(0),
    mtime: new Date(0),
    ctime: new Date(0),
    birthtime: new Date(0),
    isFile() {
      return stats.isFile();
    },
    isDirectory() {
      return stats.isDirectory();
    },
    isSymbolicLink() {
      return false;
    },
    isFIFO() {
      return false;
    },
    isSocket() {
      return false;
    },
    isCharacterDevice() {
      return false;
    },
    isBlockDevice() {
      return false;
    },
  };
}

export function statSync(path) {
  const target = String(path);
  const native = fsBridge();
  if (native !== null) {
    const result = fsCall("fsStat", target, "stat", target, true);
    return convertStats(result);
  }
  return legacyStats(hostFs().statSync(target));
}

export function lstatSync(path) {
  const target = String(path);
  const native = fsBridge();
  if (native !== null) {
    const result = fsCall("fsStat", target, "lstat", target, false);
    return convertStats(result);
  }
  return legacyStats(hostFs().statSync(target));
}

export function existsSync(path) {
  try {
    statSync(String(path));
    return true;
  } catch (error) {
    void error;
    return false;
  }
}

export function accessSync(path, mode = undefined) {
  const target = String(path);
  const native = fsBridge();
  if (native !== null) {
    const result = fsCall("fsStat", target, "access", target, true);
    const modeValue = mode === undefined || mode === null ? 0 : Number(mode);
    const checks = [
      [4, 0o400],
      [2, 0o200],
      [1, 0o100],
    ];
    for (const entry of checks) {
      if ((modeValue & entry[0]) !== 0 && (result.mode & entry[1]) === 0) {
        const error = new Error("EACCES: permission denied, access '" + target + "'");
        error.code = "EACCES";
        error.path = target;
        error.syscall = "access";
        throw error;
      }
    }
    return;
  }
  hostFs().statSync(target);
}

function callbackOp(name, invoke) {
  return function (...args) {
    let callback = null;
    if (args.length > 0 && typeof args[args.length - 1] === "function") {
      callback = args.pop();
    }
    if (typeof callback !== "function") {
      throw new TypeError("fs." + name + ": callback must be a function");
    }
    Promise.resolve().then(function () {
      let value;
      try {
        value = invoke(...args);
      } catch (error) {
        callback(error);
        return;
      }
      callback(null, value);
    });
  };
}

export const access = callbackOp("access", accessSync);
export const readFile = callbackOp("readFile", readFileSync);
export const writeFile = callbackOp("writeFile", writeFileSync);
export const appendFile = callbackOp("appendFile", appendFileSync);
export const mkdir = callbackOp("mkdir", mkdirSync);
export const rm = callbackOp("rm", rmSync);
export const rmdir = callbackOp("rmdir", rmdirSync);
export const unlink = callbackOp("unlink", unlinkSync);
export const rename = callbackOp("rename", renameSync);
export const copyFile = callbackOp("copyFile", copyFileSync);
export const realpath = callbackOp("realpath", realpathSync);
export const readlink = callbackOp("readlink", readlinkSync);
export const symlink = callbackOp("symlink", symlinkSync);
export const link = callbackOp("link", linkSync);
export const chmod = callbackOp("chmod", chmodSync);
export const stat = callbackOp("stat", statSync);
export const lstat = callbackOp("lstat", lstatSync);

function promiseOp(invoke) {
  return function (...args) {
    return Promise.resolve().then(function () {
      return invoke(...args);
    });
  };
}

export function openSync(path, flags = "r", mode = 0o666) {
  const target = String(path);
  const flagText = flags === undefined || flags === null ? "r" : String(flags);
  const result = fsCall("fsOpen", target, "open", target, flagText, Number(mode) || 0);
  return Number(result.fd);
}

export function closeSync(fd) {
  const handle = Number(fd);
  fsCall("fsCloseFd", "#" + handle, "close", handle);
}

export function fstatSync(fd) {
  const handle = Number(fd);
  return convertStats(fsCall("fsStatFd", "#" + handle, "fstat", handle));
}

export function ftruncateSync(fd, length = 0) {
  const handle = Number(fd);
  const target = length === undefined || length === null ? 0 : Number(length);
  if (!Number.isInteger(target) || target < 0) {
    throw new TypeError("fs.ftruncateSync: length must be a non-negative integer");
  }
  fsCall("fsFtruncate", "#" + handle, "ftruncate", handle, target);
}

function viewOf(buffer, label) {
  if (buffer instanceof ArrayBuffer) {
    return new Uint8Array(buffer);
  }
  if (ArrayBuffer.isView(buffer)) {
    return new Uint8Array(buffer.buffer, buffer.byteOffset, buffer.byteLength);
  }
  throw new TypeError("fs." + label + ": buffer must be a Buffer, TypedArray, or DataView");
}

export function readSync(fd, buffer, offset = 0, length = undefined, position = null) {
  const view = viewOf(buffer, "readSync");
  const handle = Number(fd);
  const start = offset === undefined || offset === null ? 0 : Number(offset);
  const count = length === undefined || length === null ? view.length - start : Number(length);
  if (!Number.isInteger(start) || start < 0 || start > view.length) {
    throw new TypeError("fs.readSync: offset is out of range");
  }
  if (!Number.isInteger(count) || count < 0 || start + count > view.length) {
    throw new TypeError("fs.readSync: length is out of range");
  }
  let target = -1;
  if (position !== undefined && position !== null) {
    target = Number(position);
    if (!Number.isInteger(target) || target < -1) {
      throw new TypeError("fs.readSync: position must be a non-negative integer or -1");
    }
  }
  const result = fsCall("fsReadFd", "#" + handle, "read", handle, count, target);
  const data = Buffer.from(typeof result.data === "string" ? result.data : "", "base64");
  for (let index = 0; index < data.length && index < count; index += 1) {
    view[start + index] = data[index];
  }
  const bytesRead = Number(result.bytesRead);
  return Number.isFinite(bytesRead) ? bytesRead : data.length;
}

export function writeSync(fd, data, ...args) {
  const handle = Number(fd);
  let bytes;
  let position = -1;
  if (typeof data === "string") {
    let positionArg = args[0];
    let encoding = args[1];
    if (typeof positionArg === "string") {
      encoding = positionArg;
      positionArg = undefined;
    }
    bytes = Buffer.from(
      data,
      encoding === undefined || encoding === null ? "utf8" : String(encoding),
    );
    if (positionArg !== undefined && positionArg !== null) {
      position = Number(positionArg);
    }
  } else {
    const source = encodeData(data);
    const offset = args[0] === undefined || args[0] === null ? 0 : Number(args[0]);
    const length = args[1] === undefined || args[1] === null ? source.length - offset : Number(args[1]);
    position = args[2] === undefined || args[2] === null ? -1 : Number(args[2]);
    if (!Number.isInteger(offset) || offset < 0 || offset > source.length) {
      throw new TypeError("fs.writeSync: offset is out of range");
    }
    if (!Number.isInteger(length) || length < 0 || offset + length > source.length) {
      throw new TypeError("fs.writeSync: length is out of range");
    }
    bytes = source.subarray(offset, offset + length);
  }
  if (!Number.isInteger(position) || position < -1) {
    throw new TypeError("fs.writeSync: position must be a non-negative integer or -1");
  }
  const result = fsCall(
    "fsWriteFd",
    "#" + handle,
    "write",
    handle,
    Buffer.from(bytes).toString("base64"),
    position,
  );
  const bytesWritten = Number(result.bytesWritten);
  return Number.isFinite(bytesWritten) ? bytesWritten : 0;
}

class FileHandle {
  constructor(fd, path) {
    this.fd = fd;
    this._path = path;
    this._closed = false;
  }

  _check() {
    if (this._closed) {
      const error = new Error("file handle is closed");
      error.code = "EBADF";
      throw error;
    }
  }

  async read(buffer, offset = 0, length = undefined, position = null) {
    this._check();
    const bytesRead = readSync(this.fd, buffer, offset, length, position);
    return { bytesRead, buffer };
  }

  async write(data, ...args) {
    this._check();
    const bytesWritten = writeSync(this.fd, data, ...args);
    return { bytesWritten, buffer: data };
  }

  async readFile(options = undefined) {
    this._check();
    const chunks = [];
    const chunk = Buffer.alloc(65536);
    for (;;) {
      const bytesRead = readSync(this.fd, chunk, 0, chunk.length, null);
      if (bytesRead <= 0) {
        break;
      }
      chunks.push(Buffer.from(chunk.subarray(0, bytesRead)));
    }
    const all = Buffer.concat(chunks);
    const parsed = readOptions(options);
    if (parsed.encoding === null) {
      return all;
    }
    return all.toString(parsed.encoding);
  }

  async writeFile(data, options = undefined) {
    this._check();
    const bytes =
      typeof data === "string"
        ? Buffer.from(data, writeEncoding(options))
        : encodeData(data);
    writeSync(this.fd, bytes, 0, bytes.length, null);
  }

  async stat() {
    this._check();
    return fstatSync(this.fd);
  }

  async truncate(length = 0) {
    this._check();
    ftruncateSync(this.fd, length);
  }

  async close() {
    if (this._closed) {
      const error = new Error("file handle is closed");
      error.code = "EBADF";
      throw error;
    }
    this._closed = true;
    closeSync(this.fd);
  }
}

class ReadStream extends Readable {
  constructor(path, options = undefined) {
    const opts = options !== null && typeof options === "object" ? options : {};
    super({ highWaterMark: opts.highWaterMark });
    this.path = String(path);
    this._fd = null;
    this._pos = opts.start === undefined || opts.start === null ? 0 : Number(opts.start);
    this._end = opts.end === undefined || opts.end === null ? null : Number(opts.end);
    this._encoding = typeof opts.encoding === "string" ? opts.encoding : null;
    this._autoClose = opts.autoClose !== false;
    this._emitClose = opts.emitClose !== false;
    this._eof = false;
    this._scheduled = false;
    this._closedEmitted = false;
    this.bytesRead = 0;
    try {
      this._fd = openSync(this.path, typeof opts.flags === "string" ? opts.flags : "r");
      const fd = this._fd;
      Promise.resolve().then(() => {
        if (!this.destroyed) {
          this.emit("open", fd);
          this.emit("ready");
        }
      });
    } catch (error) {
      Promise.resolve().then(() => this.destroy(error));
    }
  }

  _closeFd() {
    if (this._fd !== null) {
      const fd = this._fd;
      this._fd = null;
      if (this._autoClose) {
        try {
          closeSync(fd);
        } catch (error) {
          void error;
        }
      }
    }
  }

  _finishRead() {
    if (this._eof) {
      return;
    }
    this._eof = true;
    this._closeFd();
    this.push(null);
    if (this._emitClose) {
      Promise.resolve().then(() => {
        if (!this._closedEmitted) {
          this._closedEmitted = true;
          this.emit("close");
        }
      });
    }
  }

  _read(size) {
    if (this._fd === null || this._eof || this.destroyed || this._scheduled) {
      return;
    }
    this._scheduled = true;
    Promise.resolve().then(() => {
      this._scheduled = false;
      this._pump(size);
    });
  }

  _pump(size) {
    if (this._fd === null || this._eof || this.destroyed) {
      return;
    }
    try {
      const chunkSize = this.readableHighWaterMark || size || 65536;
      for (;;) {
        let count = chunkSize;
        if (this._end !== null) {
          const remaining = this._end - this._pos + 1;
          if (remaining <= 0) {
            this._finishRead();
            return;
          }
          count = Math.min(count, remaining);
        }
        const buffer = Buffer.alloc(count);
        const bytesRead = readSync(this._fd, buffer, 0, count, this._pos);
        if (bytesRead <= 0) {
          this._finishRead();
          return;
        }
        this._pos += bytesRead;
        this.bytesRead += bytesRead;
        const slice = buffer.subarray(0, bytesRead);
        const accepted = this.push(this._encoding === null ? slice : slice.toString(this._encoding));
        if (this._end !== null && this._pos > this._end) {
          this._finishRead();
          return;
        }
        if (!accepted) {
          return;
        }
      }
    } catch (error) {
      this.destroy(error);
    }
  }

  destroy(error = null) {
    this._closeFd();
    return super.destroy(error);
  }
}

class WriteStream extends Writable {
  constructor(path, options = undefined) {
    const opts = options !== null && typeof options === "object" ? options : {};
    super({ highWaterMark: opts.highWaterMark });
    this.path = String(path);
    this._flags = typeof opts.flags === "string" ? opts.flags : "w";
    this._autoClose = opts.autoClose !== false;
    this._emitClose = opts.emitClose !== false;
    this._fd = null;
    this._pos = opts.start === undefined || opts.start === null ? null : Number(opts.start);
    this._closedEmitted = false;
    this.bytesWritten = 0;
  }

  _ensureOpen() {
    if (this._fd !== null) {
      return;
    }
    const fd = openSync(this.path, this._flags);
    this._fd = fd;
    this.emit("open", fd);
    this.emit("ready");
  }

  _write(chunk, encoding, callback) {
    try {
      this._ensureOpen();
      const bytes =
        typeof chunk === "string"
          ? Buffer.from(chunk, typeof encoding === "string" ? encoding : "utf8")
          : encodeData(chunk);
      let position = -1;
      if (this._pos !== null) {
        position = this._pos;
        this._pos += bytes.length;
      }
      const written = writeSync(this._fd, bytes, 0, bytes.length, position < 0 ? null : position);
      this.bytesWritten += written;
      callback();
    } catch (error) {
      callback(error);
    }
  }

  _final(callback) {
    try {
      this._ensureOpen();
      const fd = this._fd;
      if (this._autoClose && fd !== null) {
        this._fd = null;
        closeSync(fd);
        if (this._emitClose) {
          Promise.resolve().then(() => {
            if (!this._closedEmitted) {
              this._closedEmitted = true;
              this.emit("close");
            }
          });
        }
      }
      callback();
    } catch (error) {
      callback(error);
    }
  }

  destroy(error = null) {
    if (this._fd !== null) {
      const fd = this._fd;
      this._fd = null;
      try {
        closeSync(fd);
      } catch (closeError) {
        void closeError;
      }
    }
    return super.destroy(error);
  }
}

export function createReadStream(path, options = undefined) {
  return new ReadStream(path, options);
}

export function createWriteStream(path, options = undefined) {
  return new WriteStream(path, options);
}

export const promises = {
  access: promiseOp(accessSync),
  readFile: promiseOp(readFileSync),
  writeFile: promiseOp(writeFileSync),
  appendFile: promiseOp(appendFileSync),
  readdir: promiseOp(readdirSync),
  mkdir: promiseOp(mkdirSync),
  rm: promiseOp(rmSync),
  rmdir: promiseOp(rmdirSync),
  unlink: promiseOp(unlinkSync),
  rename: promiseOp(renameSync),
  copyFile: promiseOp(copyFileSync),
  realpath: promiseOp(realpathSync),
  readlink: promiseOp(readlinkSync),
  symlink: promiseOp(symlinkSync),
  link: promiseOp(linkSync),
  chmod: promiseOp(chmodSync),
  stat: promiseOp(statSync),
  lstat: promiseOp(lstatSync),
  open(path, flags = "r", mode = 0o666) {
    return Promise.resolve().then(() => new FileHandle(openSync(path, flags, mode), String(path)));
  },
};

export default {
  readFileSync: readFileSync,
  writeFileSync: writeFileSync,
  appendFileSync: appendFileSync,
  mkdirSync: mkdirSync,
  rmSync: rmSync,
  rmdirSync: rmdirSync,
  unlinkSync: unlinkSync,
  renameSync: renameSync,
  copyFileSync: copyFileSync,
  realpathSync: realpathSync,
  readlinkSync: readlinkSync,
  symlinkSync: symlinkSync,
  linkSync: linkSync,
  chmodSync: chmodSync,
  openSync: openSync,
  closeSync: closeSync,
  readSync: readSync,
  writeSync: writeSync,
  fstatSync: fstatSync,
  ftruncateSync: ftruncateSync,
  createReadStream: createReadStream,
  createWriteStream: createWriteStream,
  watch: watch,
  FSWatcher: FSWatcher,
  readdirSync: readdirSync,
  statSync: statSync,
  lstatSync: lstatSync,
  existsSync: existsSync,
  accessSync: accessSync,
  access: access,
  readFile: readFile,
  writeFile: writeFile,
  appendFile: appendFile,
  mkdir: mkdir,
  rm: rm,
  rmdir: rmdir,
  unlink: unlink,
  rename: rename,
  copyFile: copyFile,
  realpath: realpath,
  readlink: readlink,
  symlink: symlink,
  link: link,
  chmod: chmod,
  stat: stat,
  lstat: lstat,
  promises: promises,
};
