// node:module — builtin identification and a createRequire subset that loads
// JSON modules synchronously. Synchronous require of JavaScript or built-in
// modules is not available in the ESM-only runtime and throws a clear error.

import path from "node:path";
import { existsSync, readFileSync } from "node:fs";

const BUILTIN_MODULES = [
  "assert",
  "buffer",
  "child_process",
  "crypto",
  "dgram",
  "diagnostics_channel",
  "dns",
  "events",
  "fs",
  "fs/promises",
  "http",
  "https",
  "module",
  "net",
  "os",
  "path",
  "perf_hooks",
  "process",
  "querystring",
  "readline",
  "readline/promises",
  "stream",
  "string_decoder",
  "timers",
  "tls",
  "tty",
  "url",
  "util",
  "v8",
  "vm",
  "worker_threads",
  "zlib",
];

export const builtinModules = BUILTIN_MODULES.slice();

function normalizeBuiltin(specifier) {
  return specifier.startsWith("node:") ? specifier.slice(5) : specifier;
}

export function isBuiltin(specifier) {
  if (typeof specifier !== "string" || specifier.length === 0) {
    return false;
  }
  return BUILTIN_MODULES.includes(normalizeBuiltin(specifier));
}

function filenamePath(filename) {
  let source = filename;
  if (source !== null && typeof source === "object" && typeof source.href === "string") {
    source = source.href;
  }
  if (typeof source !== "string" || source.length === 0) {
    throw new TypeError("createRequire: filename must be a file URL or an absolute path");
  }
  if (source.startsWith("file://")) {
    let rest = source.slice("file://".length);
    if (rest.startsWith("localhost/")) {
      rest = rest.slice("localhost".length);
    }
    try {
      rest = decodeURIComponent(rest);
    } catch (error) {
      void error;
      throw new TypeError("createRequire: invalid percent-encoding in file URL");
    }
    if (/^\/[A-Za-z]:\//.test(rest)) {
      rest = rest.slice(1);
    }
    return rest;
  }
  if (!path.isAbsolute(source)) {
    throw new TypeError("createRequire: filename must be a file URL or an absolute path");
  }
  return source;
}

function moduleNotFound(specifier, baseDir) {
  const error = new Error(
    "Cannot find module '" + specifier + "' from '" + baseDir + "'",
  );
  error.code = "MODULE_NOT_FOUND";
  return error;
}

function syncRequireError(specifier) {
  const error = new Error(
    "korvid: synchronous require of `" + specifier + "` is not supported; use import instead",
  );
  error.code = "ERR_KORVID_SYNC_REQUIRE";
  return error;
}

function resolveFile(baseDir, specifier) {
  if (typeof specifier !== "string" || specifier.length === 0) {
    throw new TypeError("require: specifier must be a non-empty string");
  }
  if (isBuiltin(specifier)) {
    return specifier;
  }
  if (specifier.startsWith(".") || path.isAbsolute(specifier)) {
    const candidate = path.resolve(baseDir, specifier);
    const attempts = [candidate];
    if (path.extname(candidate) === "") {
      attempts.push(candidate + ".json");
      attempts.push(candidate + "/index.json");
    }
    for (const attempt of attempts) {
      if (existsSync(attempt)) {
        return attempt;
      }
    }
  }
  throw moduleNotFound(specifier, baseDir);
}

export function createRequire(filename) {
  const filePath = filenamePath(filename);
  const baseDir = path.dirname(filePath);
  const cache = {};
  function require(specifier) {
    if (isBuiltin(specifier)) {
      throw syncRequireError(specifier);
    }
    const resolved = resolveFile(baseDir, specifier);
    if (path.extname(resolved).toLowerCase() !== ".json") {
      throw syncRequireError(specifier);
    }
    if (Object.prototype.hasOwnProperty.call(cache, resolved)) {
      return cache[resolved];
    }
    const text = readFileSync(resolved, "utf8");
    let value;
    try {
      value = JSON.parse(String(text));
    } catch (error) {
      error.message = "cannot parse " + resolved + ": " + error.message;
      throw error;
    }
    cache[resolved] = value;
    return value;
  }
  require.resolve = function resolve(specifier) {
    return resolveFile(baseDir, specifier);
  };
  require.cache = cache;
  require.main = undefined;
  return require;
}

export class Module {
  constructor(id = "") {
    this.id = id;
    this.path = id;
    this.exports = {};
    this.loaded = false;
  }
}

Module.createRequire = createRequire;
Module.isBuiltin = isBuiltin;
Module.builtinModules = builtinModules;

export function syncBuiltinESMExports() {}

export default Module;
