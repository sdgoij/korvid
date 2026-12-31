// node:readline — line-oriented reading over input/output streams with line
// events, question callbacks/promises, an async line iterator and cursor
// helpers. Terminal raw-mode editing, keypress handling and completion are not
// implemented.

import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";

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

function closedError() {
  const error = new Error("readline interface is closed");
  error.code = "ERR_USE_AFTER_CLOSE";
  return error;
}

function abortError(signal) {
  const error = new Error("The operation was aborted");
  error.name = "AbortError";
  error.code = "ABORT_ERR";
  if (signal !== undefined && signal !== null && signal.reason !== undefined) {
    error.cause = signal.reason;
  }
  return error;
}

function decodeChunk(chunk) {
  if (typeof chunk === "string") {
    return chunk;
  }
  if (chunk instanceof ArrayBuffer) {
    return Buffer.from(new Uint8Array(chunk)).toString("utf8");
  }
  if (ArrayBuffer.isView(chunk)) {
    return Buffer.from(chunk).toString("utf8");
  }
  return String(chunk);
}

export class Interface extends EventEmitter {
  constructor(options) {
    super();
    if (options === null || typeof options !== "object") {
      throw invalidArgType("options", "object", options);
    }
    if (options.input === undefined || options.input === null || typeof options.input.on !== "function") {
      throw invalidArgType("options.input", "stream.Readable", options.input);
    }
    this.input = options.input;
    this.output = options.output === undefined ? null : options.output;
    this.terminal = options.terminal === true;
    this._prompt = typeof options.prompt === "string" ? options.prompt : "> ";
    this._buffer = "";
    this._skipLineFeed = false;
    this._closed = false;
    this._paused = false;
    this._question = null;
    this._lineQueue = [];
    this._waiters = [];
    this._iteratorActive = false;
    this._onData = (chunk) => this._handleData(decodeChunk(chunk));
    this._onEnd = () => this._handleEnd();
    this._onError = (error) => this.emit("error", error);
    this.input.on("data", this._onData);
    this.input.on("end", this._onEnd);
    this.input.on("error", this._onError);
    if (typeof this.input.resume === "function") {
      this.input.resume();
    }
  }

  _handleData(text) {
    if (this._closed) {
      return;
    }
    let line = this._buffer;
    this._buffer = "";
    for (let index = 0; index < text.length; index += 1) {
      const character = text[index];
      if (this._skipLineFeed) {
        this._skipLineFeed = false;
        if (character === "\n") {
          continue;
        }
      }
      if (character === "\r") {
        this._skipLineFeed = true;
        this._emitLine(line);
        line = "";
      } else if (character === "\n") {
        this._emitLine(line);
        line = "";
      } else {
        line += character;
      }
    }
    this._buffer = line;
  }

  _handleEnd() {
    if (this._closed) {
      return;
    }
    if (this._buffer.length > 0) {
      const remainder = this._buffer;
      this._buffer = "";
      this._emitLine(remainder);
    }
    this.close();
  }

  _emitLine(line) {
    if (this._closed && this._question === null) {
      return;
    }
    if (this._question !== null) {
      const pending = this._question;
      this._question = null;
      pending.resolve(line);
      return;
    }
    this.emit("line", line);
    if (this._waiters.length > 0) {
      this._waiters.shift().resolve({ value: line, done: false });
    } else if (this._iteratorActive) {
      this._lineQueue.push(line);
    }
  }

  question(query, options = undefined, callback = undefined) {
    let opts = options;
    let done = callback;
    if (typeof opts === "function") {
      done = opts;
      opts = undefined;
    }
    if (this._closed) {
      const error = closedError();
      if (typeof done === "function") {
        Promise.resolve().then(() => done(error));
        return;
      }
      return Promise.reject(error);
    }
    if (this.output !== null && typeof this.output.write === "function") {
      this.output.write(String(query));
    }
    const signal =
      opts !== null && typeof opts === "object" && opts.signal !== undefined ? opts.signal : undefined;
    const ask = (resolve, reject) => {
      if (typeof done === "function") {
        const pending = {
          resolve: (line) => {
            this._question = null;
            done(line);
          },
          reject: (error) => {
            this._question = null;
            done(error);
          },
        };
        this._question = pending;
        void resolve;
        void reject;
        return;
      }
      this._question = {
        resolve: (line) => {
          this._question = null;
          resolve(line);
        },
        reject: (error) => {
          this._question = null;
          reject(error);
        },
      };
    };
    if (signal !== undefined && signal !== null) {
      if (signal.aborted) {
        const error = abortError(signal);
        if (typeof done === "function") {
          Promise.resolve().then(() => done(error));
          return;
        }
        return Promise.reject(error);
      }
      if (typeof signal.addEventListener === "function") {
        const onAbort = () => {
          if (this._question !== null) {
            const pending = this._question;
            this._question = null;
            pending.reject(abortError(signal));
          }
        };
        signal.addEventListener("abort", onAbort, { once: true });
      }
    }
    if (typeof done === "function") {
      ask(undefined, undefined);
      return;
    }
    return new Promise(ask);
  }

  write(data = "", key = undefined) {
    if (key !== undefined && key !== null && typeof key === "object") {
      if (key.name === "return" || key.name === "enter") {
        this._handleData("\r");
        return;
      }
      if (key.name === "backspace") {
        this._buffer = this._buffer.slice(0, -1);
        return;
      }
    }
    const text = String(data);
    this._handleData(text);
    if (this.output !== null && typeof this.output.write === "function") {
      this.output.write(text);
    }
  }

  setPrompt(prompt) {
    this._prompt = String(prompt);
  }

  getPrompt() {
    return this._prompt;
  }

  prompt(preserveCursor = undefined) {
    void preserveCursor;
    if (this.output !== null && typeof this.output.write === "function") {
      this.output.write(this._prompt);
    }
  }

  pause() {
    if (this._closed) {
      return this;
    }
    this._paused = true;
    if (typeof this.input.pause === "function") {
      this.input.pause();
    }
    this.emit("pause");
    return this;
  }

  resume() {
    if (this._closed) {
      return this;
    }
    this._paused = false;
    if (typeof this.input.resume === "function") {
      this.input.resume();
    }
    this.emit("resume");
    return this;
  }

  close() {
    if (this._closed) {
      return;
    }
    this._closed = true;
    if (typeof this.input.removeListener === "function") {
      this.input.removeListener("data", this._onData);
      this.input.removeListener("end", this._onEnd);
      this.input.removeListener("error", this._onError);
    }
    if (this._question !== null) {
      const pending = this._question;
      this._question = null;
      pending.reject(closedError());
    }
    while (this._waiters.length > 0) {
      this._waiters.shift().resolve({ value: undefined, done: true });
    }
    this.emit("close");
  }

  [Symbol.asyncIterator]() {
    this._iteratorActive = true;
    const self = this;
    return {
      next() {
        if (self._lineQueue.length > 0) {
          return Promise.resolve({ value: self._lineQueue.shift(), done: false });
        }
        if (self._closed) {
          return Promise.resolve({ value: undefined, done: true });
        }
        return new Promise((resolve) => {
          self._waiters.push({ resolve });
        });
      },
      return() {
        self.close();
        return Promise.resolve({ value: undefined, done: true });
      },
      [Symbol.asyncIterator]() {
        return this;
      },
    };
  }
}

export function createInterface(options, output = undefined, completer = undefined) {
  void completer;
  if (options !== null && typeof options === "object" && typeof options.on !== "function") {
    return new Interface(options);
  }
  return new Interface({ input: options, output });
}

function writeControl(stream, text, callback) {
  if (stream === undefined || stream === null || typeof stream.write !== "function") {
    throw invalidArgType("stream", "stream.Writable", stream);
  }
  stream.write(text);
  if (typeof callback === "function") {
    Promise.resolve().then(callback);
  }
}

export function clearLine(stream, dir = 0, callback = undefined) {
  let direction = dir;
  let done = callback;
  if (typeof direction === "function") {
    done = direction;
    direction = 0;
  }
  const code = direction < 0 ? 1 : direction > 0 ? 0 : 2;
  writeControl(stream, "\x1b[" + code + "K", done);
}

export function clearScreenDown(stream, callback = undefined) {
  writeControl(stream, "\x1b[0J", callback);
}

export function cursorTo(stream, x, y = undefined, callback = undefined) {
  let row = y;
  let done = callback;
  if (typeof row === "function") {
    done = row;
    row = undefined;
  }
  if (row === undefined || row === null) {
    writeControl(stream, "\x1b[" + Number(x) + "G", done);
  } else {
    writeControl(stream, "\x1b[" + (Number(row) + 1) + ";" + (Number(x) + 1) + "H", done);
  }
}

export function moveCursor(stream, dx, dy, callback = undefined) {
  let sequence = "";
  const horizontal = Number(dx);
  const vertical = Number(dy);
  if (horizontal < 0) {
    sequence += "\x1b[" + -horizontal + "D";
  } else if (horizontal > 0) {
    sequence += "\x1b[" + horizontal + "C";
  }
  if (vertical < 0) {
    sequence += "\x1b[" + -vertical + "A";
  } else if (vertical > 0) {
    sequence += "\x1b[" + vertical + "B";
  }
  writeControl(stream, sequence, callback);
}

export function emitKeypressEvents(stream, iface = undefined) {
  void stream;
  void iface;
}

export default {
  Interface,
  clearLine,
  clearScreenDown,
  createInterface,
  cursorTo,
  emitKeypressEvents,
  moveCursor,
};
