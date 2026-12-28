// node:url — re-exports the web URL classes and provides the legacy
// parse/format/resolve helpers plus file URL conversion.

const GlobalURL = globalThis.URL;
const GlobalURLSearchParams = globalThis.URLSearchParams;

export const URL = GlobalURL;
export const URLSearchParams = GlobalURLSearchParams;

function parseQuery(search) {
  const params = new GlobalURLSearchParams(search);
  const query = {};
  for (const [name, value] of params) {
    if (Object.prototype.hasOwnProperty.call(query, name)) {
      if (Array.isArray(query[name])) {
        query[name].push(value);
      } else {
        query[name] = [query[name], value];
      }
    } else {
      query[name] = value;
    }
  }
  return query;
}

export function parse(urlString, parseQueryString = false) {
  const parsed = new GlobalURL(String(urlString));
  const protocol = parsed.protocol;
  const slashes = parsed.href.slice(protocol.length).startsWith("//");
  const auth =
    parsed.username.length > 0 || parsed.password.length > 0
      ? parsed.username + (parsed.password.length > 0 ? ":" + parsed.password : "")
      : null;
  const search = parsed.search.length > 0 ? parsed.search : null;
  const query = parseQueryString
    ? parseQuery(parsed.search)
    : search === null
      ? null
      : search.slice(1);
  return {
    protocol: protocol,
    slashes: slashes,
    auth: auth,
    host: parsed.host.length > 0 ? parsed.host : null,
    port: parsed.port.length > 0 ? parsed.port : null,
    hostname: parsed.hostname.length > 0 ? parsed.hostname : null,
    hash: parsed.hash.length > 0 ? parsed.hash : null,
    search: search,
    query: query,
    pathname: parsed.pathname,
    path: parsed.pathname + (search === null ? "" : search),
    href: parsed.href,
  };
}

export function format(urlObject) {
  if (typeof urlObject === "string") {
    return urlObject;
  }
  if (urlObject === null || typeof urlObject !== "object") {
    throw new TypeError("url.format expects an object or string");
  }
  let protocol = urlObject.protocol === undefined ? "" : String(urlObject.protocol);
  if (protocol.length > 0 && !protocol.endsWith(":")) {
    protocol += ":";
  }
  const slashes =
    urlObject.slashes === true ||
    protocol === "http:" ||
    protocol === "https:" ||
    protocol === "ftp:" ||
    protocol === "file:";
  const auth =
    urlObject.auth !== undefined && urlObject.auth !== null && urlObject.auth !== ""
      ? String(urlObject.auth) + "@"
      : "";
  let host = "";
  if (urlObject.host !== undefined && urlObject.host !== null) {
    host = String(urlObject.host);
  } else if (urlObject.hostname !== undefined && urlObject.hostname !== null) {
    host = String(urlObject.hostname);
    if (urlObject.port !== undefined && urlObject.port !== null && urlObject.port !== "") {
      host += ":" + String(urlObject.port);
    }
  }
  let search = "";
  if (urlObject.search !== undefined && urlObject.search !== null && urlObject.search !== "") {
    search = String(urlObject.search);
    if (!search.startsWith("?")) {
      search = "?" + search;
    }
  } else if (urlObject.query !== undefined && urlObject.query !== null) {
    if (typeof urlObject.query === "string") {
      search = "?" + urlObject.query;
    } else {
      search = "?" + new GlobalURLSearchParams(urlObject.query).toString();
    }
  }
  let hash = "";
  if (urlObject.hash !== undefined && urlObject.hash !== null && urlObject.hash !== "") {
    hash = String(urlObject.hash);
    if (!hash.startsWith("#")) {
      hash = "#" + hash;
    }
  }
  return (
    protocol +
    (slashes ? "//" : "") +
    auth +
    host +
    (urlObject.pathname === undefined || urlObject.pathname === null ? "" : String(urlObject.pathname)) +
    search +
    hash
  );
}

export function resolve(from, to) {
  return new GlobalURL(String(to), new GlobalURL(String(from))).href;
}

export function fileURLToPath(url, options = undefined) {
  const parsed = url instanceof GlobalURL ? url : new GlobalURL(String(url));
  if (parsed.protocol !== "file:") {
    throw new TypeError("The URL must be of scheme file");
  }
  if (parsed.hostname.length > 0 && parsed.hostname !== "localhost") {
    throw new TypeError("File URL host must be localhost or empty");
  }
  let pathname;
  try {
    pathname = decodeURIComponent(parsed.pathname);
  } catch (error) {
    throw new TypeError("Invalid file URL pathname");
  }
  const windows = options !== undefined && options !== null && options.windows === true;
  if (windows) {
    if (/^\/[A-Za-z]:/.test(pathname)) {
      pathname = pathname.slice(1);
    }
    return pathname.replace(/\//g, "\\");
  }
  if (globalThis.process !== undefined && globalThis.process !== null && globalThis.process.platform === "win32") {
    if (/^\/[A-Za-z]:/.test(pathname)) {
      pathname = pathname.slice(1);
    }
    return pathname.replace(/\//g, "\\");
  }
  return pathname;
}

export function pathToFileURL(filepath, options = undefined) {
  let path = String(filepath);
  const windows =
    (options !== undefined && options !== null && options.windows === true) ||
    (globalThis.process !== undefined && globalThis.process !== null && globalThis.process.platform === "win32");
  if (windows) {
    path = path.replace(/\\/g, "/");
    if (!path.startsWith("/")) {
      path = "/" + path;
    }
  } else if (!path.startsWith("/")) {
    path = "/" + path;
  }
  const encoded = path
    .split("/")
    .map(function (segment, index) {
      if (index === 1 && /^[A-Za-z]:$/.test(segment)) {
        return segment;
      }
      return encodeURIComponent(segment);
    })
    .join("/");
  return new GlobalURL("file://" + encoded);
}

export default {
  URL: GlobalURL,
  URLSearchParams: GlobalURLSearchParams,
  parse: parse,
  format: format,
  resolve: resolve,
  fileURLToPath: fileURLToPath,
  pathToFileURL: pathToFileURL,
};
