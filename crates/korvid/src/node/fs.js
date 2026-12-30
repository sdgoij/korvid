// node:fs — the subset backed by Slag's manifest-gated `fs` global. The host
// exposes synchronous text reads/writes, directory listing and stat; the
// callback and promise APIs wrap those operations and report failures through
// the usual Node forms.

import { Buffer } from "node:buffer";

function hostFs() {
  const fs = globalThis.fs;
  if (fs === undefined || fs === null || typeof fs.readFileSync !== "function") {
    throw new Error("korvid: fs is not available (capabilities.fs is disabled)");
  }
  return fs;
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

export function writeFileSync(path, data, options = undefined) {
  const target = String(path);
  let text;
  if (typeof data === "string") {
    text = data;
  } else if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
    const buffer = data instanceof ArrayBuffer ? Buffer.from(data) : Buffer.from(data);
    try {
      text = new TextDecoder("utf-8", { fatal: true }).decode(buffer);
    } catch (error) {
      throw new Error("korvid: binary file writes are not supported by the host fs");
    }
  } else {
    text = String(data);
  }
  hostFs().writeFileSync(target, text);
}

function dirent(name, path) {
  let file = false;
  let directory = false;
  try {
    const stats = hostFs().statSync(String(path) + "/" + name);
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

export function statSync(path) {
  const stats = hostFs().statSync(String(path));
  return {
    size: stats.size,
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

export function lstatSync(path) {
  return statSync(path);
}

export function existsSync(path) {
  try {
    hostFs().statSync(String(path));
    return true;
  } catch (error) {
    return false;
  }
}

export function accessSync(path, mode = undefined) {
  hostFs().statSync(String(path));
}

export function access(path, mode = undefined, callback = undefined) {
  let realMode = mode;
  let realCallback = callback;
  if (typeof realMode === "function") {
    realCallback = realMode;
    realMode = undefined;
  }
  if (typeof realCallback !== "function") {
    throw new TypeError("fs.access: callback must be a function");
  }
  Promise.resolve().then(function () {
    try {
      accessSync(path, realMode);
    } catch (error) {
      realCallback(error);
      return;
    }
    realCallback(null);
  });
}

export function readFile(path, options = undefined, callback = undefined) {
  let realOptions = options;
  let realCallback = callback;
  if (typeof realOptions === "function") {
    realCallback = realOptions;
    realOptions = undefined;
  }
  if (typeof realCallback !== "function") {
    throw new TypeError("fs.readFile: callback must be a function");
  }
  Promise.resolve().then(
    function () {
      let value;
      try {
        value = readFileSync(path, realOptions);
      } catch (error) {
        realCallback(error);
        return;
      }
      realCallback(null, value);
    },
  );
}

export function writeFile(path, data, options = undefined, callback = undefined) {
  let realOptions = options;
  let realCallback = callback;
  if (typeof realOptions === "function") {
    realCallback = realOptions;
    realOptions = undefined;
  }
  if (typeof realCallback !== "function") {
    throw new TypeError("fs.writeFile: callback must be a function");
  }
  Promise.resolve().then(function () {
    try {
      writeFileSync(path, data, realOptions);
    } catch (error) {
      realCallback(error);
      return;
    }
    realCallback(null);
  });
}

function promiseReadFile(path, options = undefined) {
  return Promise.resolve().then(function () {
    return readFileSync(path, options);
  });
}

function promiseWriteFile(path, data, options = undefined) {
  return Promise.resolve().then(function () {
    writeFileSync(path, data, options);
  });
}

function promiseReaddir(path, options = undefined) {
  return Promise.resolve().then(function () {
    return readdirSync(path, options);
  });
}

function promiseStat(path) {
  return Promise.resolve().then(function () {
    return statSync(path);
  });
}

function promiseAccess(path) {
  return Promise.resolve().then(function () {
    statSync(path);
  });
}

export const promises = {
  readFile: promiseReadFile,
  writeFile: promiseWriteFile,
  readdir: promiseReaddir,
  stat: promiseStat,
  lstat: promiseStat,
  access: promiseAccess,
};

export default {
  readFileSync: readFileSync,
  writeFileSync: writeFileSync,
  readdirSync: readdirSync,
  statSync: statSync,
  lstatSync: lstatSync,
  existsSync: existsSync,
  accessSync: accessSync,
  access: access,
  readFile: readFile,
  writeFile: writeFile,
  promises: promises,
};
