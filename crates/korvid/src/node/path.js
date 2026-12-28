// node:path — POSIX and Win32 path helpers. The default export selects the
// host platform at call time (through process.platform), so a compiled
// snapshot built on one host stays correct when restored on another.

function assertPath(path) {
  if (typeof path !== "string") {
    throw new TypeError("Path must be a string. Received " + typeof path);
  }
}

function currentDirectory() {
  const proc = globalThis.process;
  if (proc !== undefined && proc !== null && typeof proc.cwd === "function") {
    return proc.cwd();
  }
  return "/";
}

function posixNormalize(path) {
  assertPath(path);
  if (path.length === 0) {
    return ".";
  }
  const absolute = path.startsWith("/");
  const trailing = path.endsWith("/");
  const segments = path.split("/");
  const out = [];
  for (let index = 0; index < segments.length; index++) {
    const segment = segments[index];
    if (segment === "" || segment === ".") {
      continue;
    }
    if (segment === "..") {
      if (out.length > 0 && out[out.length - 1] !== "..") {
        out.pop();
      } else if (!absolute) {
        out.push("..");
      }
      continue;
    }
    out.push(segment);
  }
  let result = out.join("/");
  if (absolute) {
    result = "/" + result;
  }
  if (result === "") {
    result = absolute ? "/" : ".";
  }
  if (trailing && !result.endsWith("/")) {
    result += "/";
  }
  return result;
}

function posixJoin(...paths) {
  const parts = [];
  for (let index = 0; index < paths.length; index++) {
    const path = paths[index];
    assertPath(path);
    if (path.length > 0) {
      parts.push(path);
    }
  }
  if (parts.length === 0) {
    return ".";
  }
  return posixNormalize(parts.join("/"));
}

function posixResolve(...paths) {
  let resolved = "";
  let absolute = false;
  for (let index = paths.length - 1; index >= -1 && !absolute; index--) {
    const path = index >= 0 ? paths[index] : currentDirectory();
    assertPath(path);
    if (path.length === 0) {
      continue;
    }
    resolved = path + (resolved.length > 0 ? "/" + resolved : "");
    absolute = path.charCodeAt(0) === 47;
  }
  resolved = posixNormalize(resolved);
  if (resolved.length > 1 && resolved.endsWith("/")) {
    resolved = resolved.slice(0, -1);
  }
  return resolved;
}

function posixDirname(path) {
  assertPath(path);
  if (path.length === 0) {
    return ".";
  }
  let end = path.length;
  while (end > 1 && path.charCodeAt(end - 1) === 47) {
    end--;
  }
  let start = path.lastIndexOf("/", end - 1);
  if (start === -1) {
    return ".";
  }
  while (start > 0 && path.charCodeAt(start - 1) === 47) {
    start--;
  }
  if (start === 0) {
    return "/";
  }
  return path.slice(0, start);
}

function posixBasename(path, suffix) {
  assertPath(path);
  if (suffix !== undefined) {
    assertPath(suffix);
  }
  let end = path.length;
  while (end > 0 && path.charCodeAt(end - 1) === 47) {
    end--;
  }
  let start = path.lastIndexOf("/", end - 1);
  start = start === -1 ? 0 : start + 1;
  let base = path.slice(start, end);
  if (suffix !== undefined && suffix.length > 0 && base.endsWith(suffix)) {
    base = base.slice(0, base.length - suffix.length);
  }
  return base;
}

function posixExtname(path) {
  const base = posixBasename(path);
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || base === "..") {
    return "";
  }
  return base.slice(dot);
}

function posixParse(path) {
  assertPath(path);
  const root = path.startsWith("/") ? "/" : "";
  const base = posixBasename(path);
  const ext = posixExtname(path);
  const name = ext.length > 0 ? base.slice(0, base.length - ext.length) : base;
  let dir = "";
  if (path.indexOf("/") !== -1) {
    dir = posixDirname(path);
    if (dir === "." && !path.startsWith("./")) {
      dir = "";
    }
  }
  return { root: root, dir: dir, base: base, ext: ext, name: name };
}

function posixFormat(pathObject) {
  if (pathObject === null || typeof pathObject !== "object") {
    throw new TypeError("The path argument must be of type object");
  }
  const dir = pathObject.dir || pathObject.root || "";
  const base =
    pathObject.base ||
    (pathObject.name || "") + (pathObject.ext || "");
  if (dir.length === 0) {
    return base;
  }
  if (dir === pathObject.root) {
    return dir + base;
  }
  return dir + (dir.endsWith("/") ? "" : "/") + base;
}

function posixRelative(from, to) {
  const fromResolved = posixResolve(from);
  const toResolved = posixResolve(to);
  if (fromResolved === toResolved) {
    return "";
  }
  const fromParts = fromResolved.split("/").filter((part) => part.length > 0);
  const toParts = toResolved.split("/").filter((part) => part.length > 0);
  let common = 0;
  while (
    common < fromParts.length &&
    common < toParts.length &&
    fromParts[common] === toParts[common]
  ) {
    common++;
  }
  const out = [];
  for (let index = common; index < fromParts.length; index++) {
    out.push("..");
  }
  for (let index = common; index < toParts.length; index++) {
    out.push(toParts[index]);
  }
  return out.join("/");
}

const posix = {
  sep: "/",
  delimiter: ":",

  normalize(path) {
    return posixNormalize(path);
  },

  join(...paths) {
    return posixJoin(...paths);
  },

  resolve(...paths) {
    return posixResolve(...paths);
  },

  relative(from, to) {
    return posixRelative(from, to);
  },

  dirname(path) {
    return posixDirname(path);
  },

  basename(path, suffix) {
    return posixBasename(path, suffix);
  },

  extname(path) {
    return posixExtname(path);
  },

  parse(path) {
    return posixParse(path);
  },

  format(pathObject) {
    return posixFormat(pathObject);
  },

  isAbsolute(path) {
    assertPath(path);
    return path.length > 0 && path.charCodeAt(0) === 47;
  },

  toNamespacedPath(path) {
    return path;
  },
};

function isWindowsSeparator(character) {
  return character === "/" || character === "\\";
}

function isAbsoluteWin32(path) {
  assertPath(path);
  if (path.length === 0) {
    return false;
  }
  if (isWindowsSeparator(path[0])) {
    return true;
  }
  return path.length > 2 && /^[A-Za-z]:/.test(path) && isWindowsSeparator(path[2]);
}

function win32Root(path) {
  if (/^[A-Za-z]:[\\/]/.test(path)) {
    return path.slice(0, 3);
  }
  if (/^[A-Za-z]:/.test(path)) {
    return path.slice(0, 2);
  }
  if (path.length > 0 && isWindowsSeparator(path[0])) {
    return path[0];
  }
  return "";
}

function win32Normalize(path) {
  assertPath(path);
  if (path.length === 0) {
    return ".";
  }
  let source = path.replace(/\//g, "\\");
  let device = "";
  const drive = /^[A-Za-z]:/.exec(source);
  if (drive !== null) {
    device = drive[0];
    source = source.slice(2);
  }
  let root = "";
  if (source.startsWith("\\")) {
    root = "\\";
    source = source.replace(/^\\+/, "");
  }
  const trailing = source.endsWith("\\");
  const segments = source.split("\\");
  const out = [];
  for (let index = 0; index < segments.length; index++) {
    const segment = segments[index];
    if (segment === "" || segment === ".") {
      continue;
    }
    if (segment === "..") {
      if (out.length > 0 && out[out.length - 1] !== "..") {
        out.pop();
      } else if (root.length === 0) {
        out.push("..");
      }
      continue;
    }
    out.push(segment);
  }
  let result = device + root + out.join("\\");
  if (result === "") {
    result = ".";
  }
  if (trailing && !result.endsWith("\\")) {
    result += "\\";
  }
  return result;
}

function win32Join(...paths) {
  const parts = [];
  for (let index = 0; index < paths.length; index++) {
    const path = paths[index];
    assertPath(path);
    if (path.length > 0) {
      parts.push(path);
    }
  }
  if (parts.length === 0) {
    return ".";
  }
  return win32Normalize(parts.join("\\"));
}

function win32Resolve(...paths) {
  let resolved = "";
  let absolute = false;
  for (let index = paths.length - 1; index >= -1 && !absolute; index--) {
    const path = index >= 0 ? paths[index] : currentDirectory();
    assertPath(path);
    if (path.length === 0) {
      continue;
    }
    resolved = path + (resolved.length > 0 ? "\\" + resolved : "");
    absolute = isAbsoluteWin32(path);
  }
  resolved = win32Normalize(resolved);
  if (resolved.length > 1 && resolved.endsWith("\\")) {
    resolved = resolved.slice(0, -1);
  }
  return resolved;
}

function win32Dirname(path) {
  assertPath(path);
  if (path.length === 0) {
    return ".";
  }
  const root = win32Root(path);
  let rest = path.slice(root.length).replace(/[\\/]+$/, "");
  if (rest === "") {
    return root === "" ? "." : root;
  }
  const last = Math.max(rest.lastIndexOf("\\"), rest.lastIndexOf("/"));
  if (last === -1) {
    return root === "" ? "." : root;
  }
  if (root === "" && last === 0) {
    return "/";
  }
  return root + rest.slice(0, last);
}

function win32Basename(path, suffix) {
  assertPath(path);
  if (suffix !== undefined) {
    assertPath(suffix);
  }
  const root = win32Root(path);
  if (path.length <= root.length) {
    return "";
  }
  let trimmed = path.replace(/[\\/]+$/, "");
  if (trimmed.length <= root.length) {
    return "";
  }
  const last = Math.max(trimmed.lastIndexOf("\\"), trimmed.lastIndexOf("/"));
  const start = last < root.length ? root.length : last + 1;
  let base = trimmed.slice(start);
  if (suffix !== undefined && suffix.length > 0 && base.endsWith(suffix)) {
    base = base.slice(0, base.length - suffix.length);
  }
  return base;
}

function win32Extname(path) {
  const base = win32Basename(path);
  const dot = base.lastIndexOf(".");
  if (dot <= 0 || base === "..") {
    return "";
  }
  return base.slice(dot);
}

function win32Parse(path) {
  assertPath(path);
  const root = win32Root(path);
  const base = win32Basename(path);
  const ext = win32Extname(path);
  const name = ext.length > 0 ? base.slice(0, base.length - ext.length) : base;
  const body = path.slice(root.length);
  const last = Math.max(body.lastIndexOf("\\"), body.lastIndexOf("/"));
  let dir = "";
  if (last !== -1) {
    dir = root + body.slice(0, last);
  } else if (path !== root) {
    dir = root;
  }
  return { root: root, dir: dir, base: base, ext: ext, name: name };
}

function win32Format(pathObject) {
  if (pathObject === null || typeof pathObject !== "object") {
    throw new TypeError("The path argument must be of type object");
  }
  const dir = pathObject.dir || pathObject.root || "";
  const base =
    pathObject.base ||
    (pathObject.name || "") + (pathObject.ext || "");
  if (dir.length === 0) {
    return base;
  }
  if (dir === pathObject.root) {
    return dir + base;
  }
  return dir + (dir.endsWith("\\") ? "" : "\\") + base;
}

function win32Relative(from, to) {
  const fromResolved = win32Resolve(from);
  const toResolved = win32Resolve(to);
  if (fromResolved.toLowerCase() === toResolved.toLowerCase()) {
    return "";
  }
  const fromParts = fromResolved.split(/[\\/]+/).filter((part) => part.length > 0);
  const toParts = toResolved.split(/[\\/]+/).filter((part) => part.length > 0);
  let common = 0;
  while (
    common < fromParts.length &&
    common < toParts.length &&
    fromParts[common].toLowerCase() === toParts[common].toLowerCase()
  ) {
    common++;
  }
  const out = [];
  for (let index = common; index < fromParts.length; index++) {
    out.push("..");
  }
  for (let index = common; index < toParts.length; index++) {
    out.push(toParts[index]);
  }
  return out.join("\\");
}

const win32 = {
  sep: "\\",
  delimiter: ";",

  normalize(path) {
    return win32Normalize(path);
  },

  join(...paths) {
    return win32Join(...paths);
  },

  resolve(...paths) {
    return win32Resolve(...paths);
  },

  relative(from, to) {
    return win32Relative(from, to);
  },

  dirname(path) {
    return win32Dirname(path);
  },

  basename(path, suffix) {
    return win32Basename(path, suffix);
  },

  extname(path) {
    return win32Extname(path);
  },

  parse(path) {
    return win32Parse(path);
  },

  format(pathObject) {
    return win32Format(pathObject);
  },

  isAbsolute(path) {
    return isAbsoluteWin32(path);
  },

  toNamespacedPath(path) {
    if (typeof path !== "string") {
      return path;
    }
    if (path.startsWith("\\\\?\\")) {
      return path;
    }
    if (isAbsoluteWin32(path)) {
      return "\\\\?\\" + win32Resolve(path);
    }
    return path;
  },
};

function currentPath() {
  const proc = globalThis.process;
  if (proc !== undefined && proc !== null && proc.platform === "win32") {
    return win32;
  }
  return posix;
}

export function normalize(...paths) {
  return currentPath().normalize(...paths);
}

export function join(...paths) {
  return currentPath().join(...paths);
}

export function resolve(...paths) {
  return currentPath().resolve(...paths);
}

export function relative(from, to) {
  return currentPath().relative(from, to);
}

export function dirname(path) {
  return currentPath().dirname(path);
}

export function basename(path, suffix) {
  return currentPath().basename(path, suffix);
}

export function extname(path) {
  return currentPath().extname(path);
}

export function parse(path) {
  return currentPath().parse(path);
}

export function format(pathObject) {
  return currentPath().format(pathObject);
}

export function isAbsolute(path) {
  return currentPath().isAbsolute(path);
}

export function toNamespacedPath(path) {
  return currentPath().toNamespacedPath(path);
}

const path = {
  get sep() {
    return currentPath().sep;
  },
  get delimiter() {
    return currentPath().delimiter;
  },
  get posix() {
    return posix;
  },
  get win32() {
    return win32;
  },
  normalize: normalize,
  join: join,
  resolve: resolve,
  relative: relative,
  dirname: dirname,
  basename: basename,
  extname: extname,
  parse: parse,
  format: format,
  isAbsolute: isAbsolute,
  toNamespacedPath: toNamespacedPath,
};

export { posix, win32 };
export default path;
