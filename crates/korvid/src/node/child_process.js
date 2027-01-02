// node:child_process — spawn/execFile/exec over the native process bridge
// (ADR 032). Children get pipe-backed stdin/stdout/stderr streams with
// Writable backpressure acknowledgements and exit/close/error events.

import { EventEmitter } from "node:events";
import { Readable, Writable } from "node:stream";
import { Buffer } from "node:buffer";
import { _currentContextId, _runWithContext } from "node:async_hooks";

const children = new Map();

function bridge() {
  const native = globalThis.__korvid;
  if (
    native === undefined ||
    native === null ||
    typeof native.processSpawn !== "function" ||
    typeof native.processWrite !== "function"
  ) {
    throw new Error("korvid: node:child_process is not available in this host");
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

function toBuffer(chunk, encoding) {
  if (Buffer.isBuffer(chunk)) {
    return chunk;
  }
  if (chunk instanceof Uint8Array) {
    return Buffer.from(chunk);
  }
  if (typeof chunk === "string") {
    return Buffer.from(chunk, encoding === undefined || encoding === null ? "utf8" : encoding);
  }
  throw new TypeError("child_process: stdin chunk must be a string, Buffer or Uint8Array");
}

function normalizeStdio(stdio) {
  if (stdio === undefined || stdio === null) {
    return ["pipe", "pipe", "pipe"];
  }
  let entries;
  if (typeof stdio === "string") {
    entries = [stdio, stdio, stdio];
  } else if (Array.isArray(stdio)) {
    entries = stdio.slice();
  } else {
    throw new TypeError("child_process: stdio must be a string or an array");
  }
  if (entries.length > 3) {
    throw new Error("child_process: stdio supports at most 3 entries");
  }
  while (entries.length < 3) {
    entries.push("pipe");
  }
  return entries.map(function (entry) {
    if (entry === undefined || entry === null) {
      return "pipe";
    }
    if (entry === "pipe" || entry === "inherit" || entry === "ignore") {
      return entry;
    }
    if (typeof entry === "number") {
      throw new Error("child_process: numeric stdio descriptors are not supported");
    }
    throw new TypeError("child_process: unsupported stdio entry `" + String(entry) + "`");
  });
}

function isWindows() {
  return typeof process !== "undefined" && process !== null && process.platform === "win32";
}

function shellSpec(shell) {
  const windows = isWindows();
  let program;
  if (windows) {
    program = typeof shell === "string" && shell.length > 0 ? shell : "cmd.exe";
    return {
      program: program,
      args: function (line) {
        return ["/d", "/s", "/c", line];
      },
    };
  }
  program = typeof shell === "string" && shell.length > 0 ? shell : "/bin/sh";
  return {
    program: program,
    args: function (line) {
      return ["-c", line];
    },
  };
}

function shellLine(command, args) {
  return [command].concat(args).join(" ");
}

function nativeOptions(options) {
  const result = { stdio: normalizeStdio(options.stdio) };
  if (typeof options.cwd === "string" && options.cwd.length > 0) {
    result.cwd = options.cwd;
  }
  if (options.env !== undefined && options.env !== null) {
    if (typeof options.env !== "object" || Array.isArray(options.env)) {
      throw new TypeError("child_process: options.env must be an object");
    }
    const env = {};
    for (const key of Object.keys(options.env)) {
      const value = options.env[key];
      if (value === undefined || value === null) {
        continue;
      }
      env[key] = String(value);
    }
    result.env = env;
  }
  if (options.detached === true) {
    result.detached = true;
  }
  return result;
}

function encodeIpcMessage(message) {
  return JSON.stringify(globalThis.__korvid_clone_encode(message, []));
}

function decodeIpcMessage(data) {
  return globalThis.__korvid_clone_decode(JSON.parse(data));
}

function startProcess(program, args, options, spawnfile, spawnargs) {
  const modes = normalizeStdio(options.stdio);
  const payload = nativeOptions(options);
  payload.stdio = modes;
  const info = JSON.parse(bridge().processSpawn(program, JSON.stringify(args), JSON.stringify(payload)));
  if (info.error !== undefined) {
    const child = new ChildProcess(0, undefined, modes, spawnfile, spawnargs);
    child._exited = true;
    const error = new Error(String(info.error));
    defer(function () {
      child.emit("error", error);
      child._onEvent({ type: "close", code: null, signal: null });
    });
    return child;
  }
  return new ChildProcess(info.id, info.pid, modes, spawnfile, spawnargs);
}

function scheduleSpawn(child) {
  defer(function () {
    if (!child._exited && !child._closed) {
      child.emit("spawn");
    }
  });
}

export class ChildProcess extends EventEmitter {
  constructor(id, pid, modes, spawnfile, spawnargs) {
    super();
    this._id = id;
    this.pid = pid;
    this.spawnfile = spawnfile;
    this.spawnargs = spawnargs;
    this.killed = false;
    this.exitCode = null;
    this.signalCode = null;
    this.connected = false;
    this.channel = null;
    this._disconnectEmitted = false;
    this._exited = false;
    this._closed = false;
    this._pendingWrite = null;
    this._asyncContext = _currentContextId();
    this.stdin = null;
    this.stdout = null;
    this.stderr = null;
    if (id > 0) {
      children.set(id, this);
    }

    if (modes[0] === "pipe") {
      const self = this;
      this.stdin = new Writable({
        write: function (chunk, encoding, callback) {
          self._writeStdin(chunk, encoding, callback);
        },
        final: function (callback) {
          if (self._exited || self._closed) {
            callback(new Error("child process stdin is closed"));
            return;
          }
          try {
            bridge().processEnd(self._id);
          } catch (error) {
            callback(error);
            return;
          }
          callback();
        },
      });
    }
    if (modes[1] === "pipe") {
      this.stdout = new Readable({ read: function () {} });
    }
    if (modes[2] === "pipe") {
      this.stderr = new Readable({ read: function () {} });
    }
  }

  _writeStdin(chunk, encoding, callback) {
    if (this._exited || this._closed) {
      callback(new Error("child process stdin is closed"));
      return;
    }
    let encoded;
    try {
      encoded = toBuffer(chunk, encoding).toString("base64");
    } catch (error) {
      callback(error);
      return;
    }
    this._pendingWrite = callback;
    let accepted;
    try {
      accepted = bridge().processWrite(this._id, encoded);
    } catch (error) {
      this._pendingWrite = null;
      callback(error);
      return;
    }
    if (!accepted) {
      this._pendingWrite = null;
      callback(new Error("child process stdin is closed"));
    }
  }

  _onEvent(event) {
    _runWithContext(this._asyncContext, () => this._handleEvent(event));
  }

  _handleEvent(event) {
    if (event.type === "data") {
      const stream = event.stream === 0 ? this.stdout : this.stderr;
      if (stream !== null) {
        stream.push(Buffer.from(event.data, "base64"));
      }
      return;
    }
    if (event.type === "end") {
      const stream = event.stream === 0 ? this.stdout : this.stderr;
      if (stream !== null) {
        stream.push(null);
      }
      return;
    }
    if (event.type === "written") {
      const callback = this._pendingWrite;
      this._pendingWrite = null;
      if (callback !== null) {
        if (event.error !== null && event.error !== undefined) {
          callback(new Error(String(event.error)));
        } else {
          callback();
        }
      }
      return;
    }
    if (event.type === "message") {
      let value;
      try {
        value = decodeIpcMessage(event.data);
      } catch (error) {
        this.emit("error", error);
        return;
      }
      this.emit("message", value);
      return;
    }
    if (event.type === "disconnect") {
      this.connected = false;
      if (!this._disconnectEmitted) {
        this._disconnectEmitted = true;
        this.emit("disconnect");
      }
      return;
    }
    if (event.type === "error") {
      this.emit("error", new Error(String(event.message)));
      return;
    }
    if (event.type === "exit") {
      if (this._exited) {
        return;
      }
      this._exited = true;
      this.exitCode = event.code === undefined ? null : event.code;
      this.signalCode = event.signal === undefined ? null : event.signal;
      if (this._pendingWrite !== null) {
        const callback = this._pendingWrite;
        this._pendingWrite = null;
        callback(new Error("child process exited"));
      }
      this.emit("exit", this.exitCode, this.signalCode);
      return;
    }
    if (event.type === "close") {
      if (this._closed) {
        return;
      }
      this._closed = true;
      if (!this._exited) {
        this._exited = true;
        this.exitCode = event.code === undefined ? null : event.code;
        this.signalCode = event.signal === undefined ? null : event.signal;
      }
      if (this.channel !== null && !this._disconnectEmitted) {
        this._disconnectEmitted = true;
        this.connected = false;
        this.emit("disconnect");
      }
      if (this._id > 0) {
        children.delete(this._id);
      }
      this.emit("close", this.exitCode, this.signalCode);
    }
  }

  send(message, sendHandle = undefined, options = undefined, callback = undefined) {
    let cb = callback;
    if (typeof sendHandle === "function") {
      cb = sendHandle;
    } else if (typeof options === "function") {
      cb = options;
    }
    if (typeof cb !== "function") {
      cb = undefined;
    }
    if (sendHandle !== undefined && sendHandle !== null) {
      const error = new Error("Sending handles (net.Socket/net.Server) over fork IPC is not supported");
      error.code = "ERR_INVALID_HANDLE_TYPE";
      if (cb !== undefined) {
        defer(function () {
          cb(error);
        });
        return false;
      }
      throw error;
    }
    if (!this.connected) {
      const error = new Error("channel closed");
      if (cb !== undefined) {
        defer(function () {
          cb(error);
        });
        return false;
      }
      throw error;
    }
    let encoded;
    try {
      encoded = encodeIpcMessage(message);
    } catch (error) {
      if (cb !== undefined) {
        defer(function () {
          cb(error);
        });
        return false;
      }
      throw error;
    }
    let accepted = false;
    try {
      accepted = bridge().processSend(this._id, encoded) === true;
    } catch (error) {
      if (cb !== undefined) {
        defer(function () {
          cb(error);
        });
        return false;
      }
      throw error;
    }
    if (!accepted) {
      this.connected = false;
    }
    if (cb !== undefined) {
      const error = accepted ? null : new Error("channel closed");
      defer(function () {
        cb(error);
      });
    }
    return accepted;
  }

  disconnect() {
    if (!this.connected) {
      return;
    }
    this.connected = false;
    try {
      bridge().processDisconnect(this._id);
    } catch (error) {
      void error;
    }
  }

  kill(signal = undefined) {
    return this._signal(signal, false);
  }

  // Signal the child's whole process group so a command the shell forked
  // instead of exec'ing dies too and closes its stdio pipes.
  _killTree(signal = undefined) {
    return this._signal(signal, true);
  }

  _signal(signal, tree) {
    if (this._exited || this._closed) {
      return false;
    }
    const killed = bridge().processKill(
      this._id,
      signal === undefined ? "SIGTERM" : String(signal),
      tree,
    );
    if (killed) {
      this.killed = true;
    }
    return killed;
  }

  ref() {
    try {
      bridge().processRef(this._id, true);
    } catch (error) {
      void error;
    }
    return this;
  }

  unref() {
    try {
      bridge().processRef(this._id, false);
    } catch (error) {
      void error;
    }
    return this;
  }
}

function parseCommandArgs(command, args, options) {
  if (typeof command !== "string" || command.length === 0) {
    throw new TypeError("child_process: command must be a non-empty string");
  }
  let normalizedArgs = args;
  let normalizedOptions = options;
  if (normalizedArgs === undefined || normalizedArgs === null) {
    normalizedArgs = [];
    normalizedOptions = normalizedOptions === undefined || normalizedOptions === null ? {} : normalizedOptions;
  } else if (!Array.isArray(normalizedArgs)) {
    if (typeof normalizedArgs === "object") {
      normalizedOptions = normalizedArgs;
      normalizedArgs = [];
    } else {
      throw new TypeError("child_process: args must be an array");
    }
  } else if (normalizedOptions === undefined || normalizedOptions === null) {
    normalizedOptions = {};
  }
  if (
    normalizedOptions === null ||
    typeof normalizedOptions !== "object" ||
    Array.isArray(normalizedOptions)
  ) {
    throw new TypeError("child_process: options must be an object");
  }
  return {
    args: normalizedArgs.map(String),
    options: normalizedOptions,
  };
}

export function spawn(command, args = undefined, options = undefined) {
  const normalized = parseCommandArgs(command, args, options);
  const callOptions = normalized.options;
  let program = command;
  let commandArgs = normalized.args;
  let spawnfile = command;
  let spawnargs = normalized.args;
  if (callOptions.shell !== undefined && callOptions.shell !== false) {
    const shell = shellSpec(callOptions.shell);
    const line = shellLine(command, normalized.args);
    program = shell.program;
    commandArgs = shell.args(line);
    spawnfile = shell.program;
    spawnargs = commandArgs;
  }
  const child = startProcess(program, commandArgs, callOptions, spawnfile, spawnargs);
  scheduleSpawn(child);
  return child;
}

function parseExecArgs(args, options, callback) {
  let normalizedArgs = args;
  let normalizedOptions = options;
  let normalizedCallback = callback;
  if (typeof normalizedArgs === "function") {
    normalizedCallback = normalizedArgs;
    normalizedArgs = [];
    normalizedOptions = undefined;
  } else if (typeof normalizedOptions === "function") {
    normalizedCallback = normalizedOptions;
    normalizedOptions = undefined;
  }
  if (normalizedArgs === undefined || normalizedArgs === null) {
    normalizedArgs = [];
  }
  if (!Array.isArray(normalizedArgs)) {
    throw new TypeError("child_process: args must be an array");
  }
  if (normalizedOptions === undefined || normalizedOptions === null) {
    normalizedOptions = {};
  }
  if (typeof normalizedOptions !== "object" || Array.isArray(normalizedOptions)) {
    throw new TypeError("child_process: options must be an object");
  }
  return {
    args: normalizedArgs.map(String),
    options: normalizedOptions,
    callback: typeof normalizedCallback === "function" ? normalizedCallback : null,
  };
}

function validateExecOptions(options) {
  if (options.timeout !== undefined && options.timeout !== null) {
    if (typeof options.timeout !== "number" || !Number.isFinite(options.timeout)) {
      throw new TypeError("child_process: timeout must be a number");
    }
    if (options.timeout < 0) {
      throw new RangeError("child_process: timeout must be non-negative");
    }
  }
  if (options.killSignal !== undefined && options.killSignal !== null) {
    if (typeof options.killSignal !== "string" && typeof options.killSignal !== "number") {
      throw new TypeError("child_process: killSignal must be a string or number");
    }
  }
  if (options.maxBuffer !== undefined && options.maxBuffer !== null) {
    if (typeof options.maxBuffer !== "number" || !Number.isFinite(options.maxBuffer)) {
      throw new TypeError("child_process: maxBuffer must be a number");
    }
    if (options.maxBuffer < 0) {
      throw new RangeError("child_process: maxBuffer must be non-negative");
    }
  }
  if (options.signal !== undefined && options.signal !== null) {
    if (
      typeof options.signal !== "object" ||
      typeof options.signal.aborted !== "boolean" ||
      typeof options.signal.addEventListener !== "function" ||
      typeof options.signal.removeEventListener !== "function"
    ) {
      throw new TypeError("child_process: signal must be an AbortSignal");
    }
  }
}

function makeAbortError(signal) {
  const error = new Error("The operation was aborted");
  error.name = "AbortError";
  error.code = "ABORT_ERR";
  if (signal !== null && signal !== undefined && signal.reason !== undefined) {
    error.cause = signal.reason;
  }
  return error;
}

function collectOutput(child, options, callback, commandLine) {
  if (callback === null || callback === undefined) {
    return;
  }
  const maxBuffer =
    typeof options.maxBuffer === "number" && options.maxBuffer > 0 ? options.maxBuffer : 1024 * 1024;
  const killSignal = options.killSignal === undefined || options.killSignal === null ? "SIGTERM" : options.killSignal;
  const encoding = options.encoding === undefined || options.encoding === null ? "utf8" : options.encoding;
  const stdoutChunks = [];
  const stderrChunks = [];
  let total = 0;
  let finished = false;
  let timer = null;
  let abortListener = null;
  let aborted = null;
  const cleanup = function () {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    if (abortListener !== null && options.signal !== undefined && options.signal !== null) {
      options.signal.removeEventListener("abort", abortListener);
    }
    abortListener = null;
  };
  const decode = function (chunks) {
    const bytes = Buffer.concat(chunks);
    if (encoding === "buffer") {
      return bytes;
    }
    return bytes.toString(encoding);
  };
  const finish = function (error) {
    if (finished) {
      return;
    }
    finished = true;
    cleanup();
    const stdout = decode(stdoutChunks);
    const stderr = decode(stderrChunks);
    if (error !== null && error !== undefined) {
      error.stdout = stdout;
      error.stderr = stderr;
    }
    callback(error, stdout, stderr);
  };
  const onChunk = function (bucket) {
    return function (chunk) {
      if (finished) {
        return;
      }
      const bytes = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
      total += bytes.length;
      if (total > maxBuffer) {
        const error = new Error("maxBuffer length exceeded");
        error.code = "ERR_CHILD_PROCESS_STDIO_MAXBUFFER";
        finish(error);
        child._killTree(killSignal);
        return;
      }
      bucket.push(bytes);
    };
  };
  if (child.stdout !== null) {
    child.stdout.on("data", onChunk(stdoutChunks));
  }
  if (child.stderr !== null) {
    child.stderr.on("data", onChunk(stderrChunks));
  }
  child.on("error", function (error) {
    finish(error);
  });
  child.on("close", function (code, signal) {
    if (finished) {
      return;
    }
    if (aborted !== null) {
      aborted.killed = child.killed;
      aborted.signal = signal === undefined ? null : signal;
      finish(aborted);
      return;
    }
    if (code !== 0) {
      const error = new Error("Command failed: " + commandLine);
      error.code = code;
      error.signal = signal;
      error.killed = child.killed;
      finish(error);
      return;
    }
    finish(null);
  });
  if (typeof options.timeout === "number" && options.timeout > 0) {
    timer = setTimeout(function () {
      timer = null;
      if (!finished) {
        child._killTree(killSignal);
      }
    }, options.timeout);
  }
  if (options.signal !== undefined && options.signal !== null) {
    abortListener = function () {
      if (finished || aborted !== null) {
        return;
      }
      aborted = makeAbortError(options.signal);
      child._killTree(killSignal);
    };
    options.signal.addEventListener("abort", abortListener, { once: true });
    if (options.signal.aborted) {
      abortListener();
    }
  }
}

export function execFile(file, args = undefined, options = undefined, callback = undefined) {
  if (typeof file !== "string" || file.length === 0) {
    throw new TypeError("child_process.execFile: file must be a non-empty string");
  }
  const parsed = parseExecArgs(args, options, callback);
  validateExecOptions(parsed.options);
  const child = spawn(file, parsed.args, parsed.options);
  const commandLine = [file].concat(parsed.args).join(" ");
  collectOutput(child, parsed.options, parsed.callback, commandLine);
  return child;
}

function parseForkArgs(modulePath, args, options) {
  if (typeof modulePath !== "string" || modulePath.length === 0) {
    throw new TypeError("child_process.fork: modulePath must be a non-empty string");
  }
  let normalizedArgs = args;
  let normalizedOptions = options;
  if (normalizedArgs === undefined || normalizedArgs === null) {
    normalizedArgs = [];
    normalizedOptions = normalizedOptions === undefined || normalizedOptions === null ? {} : normalizedOptions;
  } else if (!Array.isArray(normalizedArgs)) {
    if (typeof normalizedArgs === "object") {
      normalizedOptions = normalizedArgs;
      normalizedArgs = [];
    } else {
      throw new TypeError("child_process.fork: args must be an array");
    }
  } else if (normalizedOptions === undefined || normalizedOptions === null) {
    normalizedOptions = {};
  }
  if (
    normalizedOptions === null ||
    typeof normalizedOptions !== "object" ||
    Array.isArray(normalizedOptions)
  ) {
    throw new TypeError("child_process.fork: options must be an object");
  }
  return {
    args: normalizedArgs.map(String),
    options: normalizedOptions,
  };
}

export function fork(modulePath, args = undefined, options = undefined) {
  const normalized = parseForkArgs(modulePath, args, options);
  const callOptions = normalized.options;
  const forkOptions = {};
  for (const key of Object.keys(callOptions)) {
    if (key === "execPath" || key === "silent" || key === "serialization") {
      continue;
    }
    forkOptions[key] = callOptions[key];
  }
  if (forkOptions.stdio === undefined || forkOptions.stdio === null) {
    const mode = callOptions.silent === true ? "pipe" : "inherit";
    forkOptions.stdio = [mode, mode, mode];
  }
  const payload = nativeOptions(forkOptions);
  const modes = normalizeStdio(forkOptions.stdio);
  payload.stdio = modes;
  let execPath;
  if (typeof callOptions.execPath === "string" && callOptions.execPath.length > 0) {
    execPath = callOptions.execPath;
    payload.execPath = execPath;
  } else {
    execPath = process.execPath;
  }
  const spawnargs = [execPath, modulePath].concat(normalized.args);
  const info = JSON.parse(
    bridge().processFork(modulePath, JSON.stringify(normalized.args), JSON.stringify(payload)),
  );
  if (info.error !== undefined) {
    const child = new ChildProcess(0, undefined, modes, execPath, spawnargs);
    child._exited = true;
    const error = new Error(String(info.error));
    defer(function () {
      child.emit("error", error);
      child._onEvent({ type: "close", code: null, signal: null });
    });
    return child;
  }
  const child = new ChildProcess(info.id, info.pid, modes, execPath, spawnargs);
  child.connected = true;
  child.channel = {
    ref: function () {
      try {
        bridge().processRef(child._id, true);
      } catch (error) {
        void error;
      }
      return this;
    },
    unref: function () {
      try {
        bridge().processRef(child._id, false);
      } catch (error) {
        void error;
      }
      return this;
    },
  };
  scheduleSpawn(child);
  return child;
}

export function exec(command, options = undefined, callback = undefined) {
  if (typeof command !== "string" || command.length === 0) {
    throw new TypeError("child_process.exec: command must be a non-empty string");
  }
  let normalizedOptions = options;
  let normalizedCallback = callback;
  if (typeof normalizedOptions === "function") {
    normalizedCallback = normalizedOptions;
    normalizedOptions = undefined;
  }
  if (normalizedOptions === undefined || normalizedOptions === null) {
    normalizedOptions = {};
  }
  if (typeof normalizedOptions !== "object" || Array.isArray(normalizedOptions)) {
    throw new TypeError("child_process.exec: options must be an object");
  }
  validateExecOptions(normalizedOptions);
  const shellOption =
    normalizedOptions.shell === true ||
    (typeof normalizedOptions.shell === "string" && normalizedOptions.shell.length > 0)
      ? normalizedOptions.shell
      : true;
  const shell = shellSpec(shellOption);
  const shellArgs = shell.args(command);
  const child = startProcess(shell.program, shellArgs, normalizedOptions, shell.program, shellArgs);
  scheduleSpawn(child);
  collectOutput(
    child,
    normalizedOptions,
    typeof normalizedCallback === "function" ? normalizedCallback : null,
    command,
  );
  return child;
}

function syncBridge() {
  const native = bridge();
  if (typeof native.processSpawnSync !== "function") {
    throw new Error("korvid: child_process sync APIs are not available in this host");
  }
  return native;
}

function syncDecodeOutput(bytes, encoding) {
  if (encoding === undefined || encoding === null || encoding === "buffer") {
    return bytes;
  }
  return bytes.toString(encoding);
}

function syncPayload(options) {
  const payload = nativeOptions(options);
  if (options.input !== undefined && options.input !== null) {
    payload.input = toBuffer(options.input, "utf8").toString("base64");
  }
  if (typeof options.timeout === "number" && options.timeout > 0) {
    payload.timeout = Math.trunc(options.timeout);
  }
  return payload;
}

function buildSyncResult(info, options) {
  const modes = normalizeStdio(options.stdio);
  const maxBuffer =
    typeof options.maxBuffer === "number" && options.maxBuffer > 0 ? options.maxBuffer : undefined;
  let stdoutBytes = Buffer.from(info.stdout, "base64");
  let stderrBytes = Buffer.from(info.stderr, "base64");
  let maxBufferError = null;
  if (maxBuffer !== undefined && (stdoutBytes.length > maxBuffer || stderrBytes.length > maxBuffer)) {
    maxBufferError = new Error("maxBuffer length exceeded");
    maxBufferError.code = "ERR_CHILD_PROCESS_STDIO_MAXBUFFER";
    if (stdoutBytes.length > maxBuffer) {
      stdoutBytes = stdoutBytes.subarray(0, maxBuffer);
    }
    if (stderrBytes.length > maxBuffer) {
      stderrBytes = stderrBytes.subarray(0, maxBuffer);
    }
  }
  const encoding = options.encoding;
  const stdout = modes[1] === "pipe" ? syncDecodeOutput(stdoutBytes, encoding) : null;
  const stderr = modes[2] === "pipe" ? syncDecodeOutput(stderrBytes, encoding) : null;
  const result = {
    pid: info.pid,
    output: [null, stdout, stderr],
    stdout: stdout,
    stderr: stderr,
    status: info.status === undefined ? null : info.status,
    signal: info.signal === undefined ? null : info.signal,
    error: undefined,
  };
  if (info.error !== undefined && info.error !== null) {
    result.error = new Error(String(info.error));
  } else if (info.timedOut === true) {
    const error = new Error("child_process: spawnSync timed out");
    error.code = "ETIMEDOUT";
    result.error = error;
  } else if (maxBufferError !== null) {
    result.error = maxBufferError;
  }
  return result;
}

function syncFailure(result, commandLine) {
  if (result.error !== undefined) {
    const error = result.error;
    error.status = result.status;
    error.signal = result.signal;
    error.output = result.output;
    error.pid = result.pid;
    error.stdout = result.stdout;
    error.stderr = result.stderr;
    return error;
  }
  if (result.status !== 0 || result.signal !== null) {
    let stderrText = "";
    if (Buffer.isBuffer(result.stderr)) {
      stderrText = result.stderr.toString("utf8");
    } else if (typeof result.stderr === "string") {
      stderrText = result.stderr;
    }
    const error = new Error("Command failed: " + commandLine + (stderrText.length > 0 ? "\n" + stderrText : ""));
    error.status = result.status;
    error.signal = result.signal;
    error.output = result.output;
    error.pid = result.pid;
    error.stdout = result.stdout;
    error.stderr = result.stderr;
    return error;
  }
  return null;
}

export function spawnSync(command, args = undefined, options = undefined) {
  const normalized = parseCommandArgs(command, args, options);
  const callOptions = normalized.options;
  let program = command;
  let commandArgs = normalized.args;
  if (callOptions.shell !== undefined && callOptions.shell !== false) {
    const shell = shellSpec(callOptions.shell);
    const line = shellLine(command, normalized.args);
    program = shell.program;
    commandArgs = shell.args(line);
  }
  const payload = syncPayload(callOptions);
  const info = JSON.parse(
    syncBridge().processSpawnSync(program, JSON.stringify(commandArgs), JSON.stringify(payload)),
  );
  return buildSyncResult(info, callOptions);
}

export function execFileSync(file, args = undefined, options = undefined) {
  if (typeof file !== "string" || file.length === 0) {
    throw new TypeError("child_process.execFileSync: file must be a non-empty string");
  }
  const normalized = parseCommandArgs(file, args, options);
  const result = spawnSync(file, normalized.args, normalized.options);
  const commandLine = [file].concat(normalized.args).join(" ");
  const error = syncFailure(result, commandLine);
  if (error !== null) {
    throw error;
  }
  return result.stdout;
}

export function execSync(command, options = undefined) {
  if (typeof command !== "string" || command.length === 0) {
    throw new TypeError("child_process.execSync: command must be a non-empty string");
  }
  let callOptions = options;
  if (callOptions === undefined || callOptions === null) {
    callOptions = {};
  }
  if (typeof callOptions !== "object" || Array.isArray(callOptions)) {
    throw new TypeError("child_process.execSync: options must be an object");
  }
  const shellOption =
    callOptions.shell === true ||
    (typeof callOptions.shell === "string" && callOptions.shell.length > 0)
      ? callOptions.shell
      : true;
  const shell = shellSpec(shellOption);
  const shellArgs = shell.args(command);
  const syncOptions = {};
  for (const key of Object.keys(callOptions)) {
    if (key !== "shell") {
      syncOptions[key] = callOptions[key];
    }
  }
  if (syncOptions.encoding === undefined || syncOptions.encoding === null) {
    syncOptions.encoding = "utf8";
  }
  const result = spawnSync(shell.program, shellArgs, syncOptions);
  const error = syncFailure(result, command);
  if (error !== null) {
    throw error;
  }
  return result.stdout;
}

globalThis.__korvid_process_event = function (eventsJson) {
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
    if (event === null || typeof event !== "object") {
      continue;
    }
    const child = children.get(event.id);
    if (child !== undefined) {
      child._onEvent(event);
    }
  }
};

export default {
  ChildProcess,
  spawn,
  spawnSync,
  fork,
  execFile,
  execFileSync,
  exec,
  execSync,
};
