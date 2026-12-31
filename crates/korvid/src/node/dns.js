// node:dns — hostname lookup over the host's system resolver (getaddrinfo).
// Lookup is gated by the net capability, returns IPv4 and IPv6 addresses, and
// does not implement DNS wire-record queries: resolve4/resolve6 filter the
// host resolver results, and the other record types report a named error.

import { isIP } from "node:net";

export const ADDRCONFIG = 32;
export const V4MAPPED = 8;
export const ALL = 16;

const KNOWN_RRTYPES = new Set(["A", "AAAA", "ANY", "CNAME", "MX", "NAPTR", "NS", "PTR", "SOA", "SRV", "TXT"]);

let defaultResultOrder = "verbatim";

function bridge() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.dnsLookup !== "function") {
    throw new Error("korvid: node:dns is not available in this host");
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

function namedError(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

function describeValue(value) {
  if (value === null) {
    return "null";
  }
  if (typeof value === "string") {
    return JSON.stringify(value);
  }
  if (typeof value === "object") {
    return "an instance of " + ((value.constructor && value.constructor.name) || "Object");
  }
  return "type " + typeof value;
}

function invalidArgType(name, expected, actual) {
  const error = new TypeError(
    'The "' + name + '" argument must be of type ' + expected + ". Received " + describeValue(actual),
  );
  error.code = "ERR_INVALID_ARG_TYPE";
  return error;
}

function invalidArgValue(name, value, reason) {
  const error = new TypeError(
    'The argument "' + name + '" ' + reason + ". Received " + describeValue(value),
  );
  error.code = "ERR_INVALID_ARG_VALUE";
  return error;
}

function validateHostname(hostname) {
  if (typeof hostname !== "string") {
    throw invalidArgType("hostname", "string", hostname);
  }
}

function validateCallback(callback) {
  if (typeof callback !== "function") {
    throw invalidArgType("callback", "function", callback);
  }
}

function normalizeFamily(family) {
  if (family === undefined || family === null || family === 0) {
    return 0;
  }
  if (family === 4 || family === "IPv4") {
    return 4;
  }
  if (family === 6 || family === "IPv6") {
    return 6;
  }
  throw invalidArgValue("family", family, "must be one of: 0, 4, 6, 'IPv4', 'IPv6'");
}

function validateOrder(order) {
  if (order === "verbatim" || order === "ipv4first" || order === "ipv6first") {
    return order;
  }
  throw invalidArgValue("order", order, "must be one of: 'verbatim', 'ipv4first', 'ipv6first'");
}

export function getDefaultResultOrder() {
  return defaultResultOrder;
}

export function setDefaultResultOrder(order) {
  defaultResultOrder = validateOrder(order);
}

function dnsNotFound(hostname, detail = undefined) {
  let message = "getaddrinfo ENOTFOUND " + hostname;
  if (typeof detail === "string" && detail.length > 0) {
    message += ": " + detail;
  }
  const error = new Error(message);
  error.code = "ENOTFOUND";
  error.syscall = "getaddrinfo";
  error.hostname = hostname;
  return error;
}

function literalEntries(hostname) {
  const family = isIP(hostname);
  if (family === 4 || family === 6) {
    return [{ address: hostname, family }];
  }
  return null;
}

function orderEntries(entries, order) {
  if (order === "verbatim") {
    return entries;
  }
  const first = order === "ipv4first" ? 4 : 6;
  const preferred = entries.filter((entry) => entry.family === first);
  const rest = entries.filter((entry) => entry.family !== first);
  return preferred.concat(rest);
}

function finishLookup(list, hostname, family, all, order, callback) {
  let entries = list === null || list === undefined ? [] : list;
  if (family !== 0) {
    entries = entries.filter((entry) => entry.family === family);
  }
  entries = orderEntries(entries, order);
  if (entries.length === 0) {
    callback(dnsNotFound(hostname));
    return;
  }
  if (all) {
    callback(null, entries);
    return;
  }
  callback(null, entries[0].address, entries[0].family);
}

function parseLookupArgs(hostname, options, callback) {
  let opts = options;
  let done = callback;
  if (typeof opts === "function") {
    done = opts;
    opts = undefined;
  }
  if (typeof opts === "number") {
    opts = { family: opts };
  }
  if (opts === undefined || opts === null) {
    opts = {};
  }
  if (typeof opts !== "object") {
    throw invalidArgType("options", "object", opts);
  }
  validateHostname(hostname);
  validateCallback(done);
  const family = normalizeFamily(opts.family);
  const all = opts.all === true;
  const order = opts.order === undefined ? defaultResultOrder : validateOrder(opts.order);
  return { done, family, all, order };
}

export function lookup(hostname, options = undefined, callback = undefined) {
  const { done, family, all, order } = parseLookupArgs(hostname, options, callback);
  defer(() => {
    const literal = literalEntries(hostname);
    if (literal !== null) {
      finishLookup(literal, hostname, family, all, order, done);
      return;
    }
    if (hostname.length === 0) {
      finishLookup([], hostname, family, all, order, done);
      return;
    }
    let response;
    try {
      response = JSON.parse(String(bridge().dnsLookup(hostname)));
    } catch (error) {
      done(error instanceof Error ? error : new Error(String(error)));
      return;
    }
    const addresses =
      response !== null && typeof response === "object" && Array.isArray(response.addresses)
        ? response.addresses.filter(
            (entry) =>
              entry !== null &&
              typeof entry === "object" &&
              typeof entry.address === "string" &&
              (entry.family === 4 || entry.family === 6),
          )
        : [];
    const detail =
      response !== null && typeof response === "object" && typeof response.error === "string"
        ? response.error
        : undefined;
    if (addresses.length === 0) {
      done(dnsNotFound(hostname, detail));
      return;
    }
    finishLookup(addresses, hostname, family, all, order, done);
  });
}

function parseResolveFamilyArgs(hostname, options, callback) {
  let opts = options;
  let done = callback;
  if (typeof opts === "function") {
    done = opts;
    opts = undefined;
  }
  if (opts === undefined || opts === null) {
    opts = {};
  }
  if (typeof opts !== "object") {
    throw invalidArgType("options", "object", opts);
  }
  validateHostname(hostname);
  validateCallback(done);
  return { done, opts };
}

function resolveFamily(hostname, family, options, callback) {
  const { done, opts } = parseResolveFamilyArgs(hostname, options, callback);
  if (opts.ttl === true) {
    defer(() =>
      done(
        namedError(
          "ERR_KORVID_UNSUPPORTED_DNS_OPTION",
          "korvid: node:dns cannot report record TTLs; remove the `ttl` option",
        ),
      ),
    );
    return;
  }
  lookup(hostname, { family, all: true }, (error, entries) => {
    if (error !== null && error !== undefined) {
      done(error);
      return;
    }
    const addresses = entries.map((entry) => entry.address);
    if (addresses.length === 0) {
      done(dnsNotFound(hostname));
      return;
    }
    done(null, addresses);
  });
}

export function resolve4(hostname, options = undefined, callback = undefined) {
  resolveFamily(hostname, 4, options, callback);
}

export function resolve6(hostname, options = undefined, callback = undefined) {
  resolveFamily(hostname, 6, options, callback);
}

function unsupportedRecord(hostname, rrtype, callback) {
  validateHostname(hostname);
  validateCallback(callback);
  defer(() =>
    callback(
      namedError(
        "ERR_KORVID_UNSUPPORTED_DNS_RRTYPE",
        "korvid: node:dns cannot query " + rrtype + " records; only A and AAAA resolve through the host resolver",
      ),
    ),
  );
}

export function resolve(hostname, rrtype = undefined, callback = undefined) {
  let recordType = rrtype;
  let done = callback;
  if (typeof recordType === "function") {
    done = recordType;
    recordType = undefined;
  }
  if (recordType === undefined || recordType === null) {
    recordType = "A";
  }
  if (typeof recordType !== "string") {
    throw invalidArgType("rrtype", "string", recordType);
  }
  const upper = recordType.toUpperCase();
  if (!KNOWN_RRTYPES.has(upper)) {
    throw invalidArgValue("rrtype", recordType, "is invalid");
  }
  if (upper === "A") {
    resolve4(hostname, done);
    return;
  }
  if (upper === "AAAA") {
    resolve6(hostname, done);
    return;
  }
  unsupportedRecord(hostname, upper, done);
}

export function resolveCname(hostname, callback) {
  unsupportedRecord(hostname, "CNAME", callback);
}

export function resolveMx(hostname, callback) {
  unsupportedRecord(hostname, "MX", callback);
}

export function resolveTxt(hostname, callback) {
  unsupportedRecord(hostname, "TXT", callback);
}

export function resolveSrv(hostname, callback) {
  unsupportedRecord(hostname, "SRV", callback);
}

export function resolveNs(hostname, callback) {
  unsupportedRecord(hostname, "NS", callback);
}

export function resolvePtr(hostname, callback) {
  unsupportedRecord(hostname, "PTR", callback);
}

export function resolveNaptr(hostname, callback) {
  unsupportedRecord(hostname, "NAPTR", callback);
}

export function resolveSoa(hostname, callback) {
  unsupportedRecord(hostname, "SOA", callback);
}

export function resolveAny(hostname, callback) {
  unsupportedRecord(hostname, "ANY", callback);
}

export function lookupService(address, port, callback) {
  validateHostname(address);
  validateCallback(callback);
  const portValue = typeof port === "number" ? port : Number(port);
  if (!Number.isInteger(portValue) || portValue < 0 || portValue > 65535) {
    throw invalidArgValue("port", port, "must be between 0 and 65535");
  }
  defer(() =>
    callback(
      namedError(
        "ERR_KORVID_UNSUPPORTED_DNS",
        "korvid: dns.lookupService is not supported; node:dns resolves hostnames only",
      ),
    ),
  );
}

export function getServers() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.dnsGetServers !== "function") {
    return [];
  }
  try {
    const servers = JSON.parse(String(native.dnsGetServers()));
    return Array.isArray(servers) ? servers.filter((server) => typeof server === "string") : [];
  } catch (error) {
    void error;
    return [];
  }
}

export function setServers(servers) {
  if (!Array.isArray(servers)) {
    throw invalidArgType("servers", "Array", servers);
  }
  throw namedError(
    "ERR_KORVID_UNSUPPORTED_DNS",
    "korvid: dns.setServers is not supported; node:dns uses the host system resolver",
  );
}

export class Resolver {
  constructor(options = undefined) {
    if (options !== undefined && (options === null || typeof options !== "object")) {
      throw invalidArgType("options", "object", options);
    }
    this._options = options;
  }

  cancel() {}

  getServers() {
    return getServers();
  }

  setServers(servers) {
    return setServers(servers);
  }

  resolve(hostname, rrtype, callback) {
    return resolve(hostname, rrtype, callback);
  }

  resolve4(hostname, options, callback) {
    return resolve4(hostname, options, callback);
  }

  resolve6(hostname, options, callback) {
    return resolve6(hostname, options, callback);
  }

  resolveCname(hostname, callback) {
    return resolveCname(hostname, callback);
  }

  resolveMx(hostname, callback) {
    return resolveMx(hostname, callback);
  }

  resolveTxt(hostname, callback) {
    return resolveTxt(hostname, callback);
  }

  resolveSrv(hostname, callback) {
    return resolveSrv(hostname, callback);
  }

  resolveNs(hostname, callback) {
    return resolveNs(hostname, callback);
  }

  resolvePtr(hostname, callback) {
    return resolvePtr(hostname, callback);
  }

  resolveNaptr(hostname, callback) {
    return resolveNaptr(hostname, callback);
  }

  resolveSoa(hostname, callback) {
    return resolveSoa(hostname, callback);
  }

  resolveAny(hostname, callback) {
    return resolveAny(hostname, callback);
  }

  reverse(ip, callback) {
    validateHostname(ip);
    validateCallback(callback);
    defer(() =>
      callback(
        namedError(
          "ERR_KORVID_UNSUPPORTED_DNS",
          "korvid: dns.reverse is not supported; node:dns resolves hostnames only",
        ),
      ),
    );
  }
}

function unsupportedPromise(rrtype) {
  return new Promise((resolvePromise, rejectPromise) => {
    void resolvePromise;
    rejectPromise(
      namedError(
        "ERR_KORVID_UNSUPPORTED_DNS_RRTYPE",
        "korvid: node:dns cannot query " + rrtype + " records; only A and AAAA resolve through the host resolver",
      ),
    );
  });
}

function promiseLookup(hostname, options = undefined) {
  return new Promise((resolvePromise, rejectPromise) => {
    lookup(hostname, options, (error, address, family) => {
      if (error !== null && error !== undefined) {
        rejectPromise(error);
        return;
      }
      if (Array.isArray(address)) {
        resolvePromise(address);
        return;
      }
      resolvePromise({ address, family });
    });
  });
}

function promiseResolveFamily(family) {
  return (hostname, options = undefined) =>
    new Promise((resolvePromise, rejectPromise) => {
      const finish = (error, addresses) => {
        if (error !== null && error !== undefined) {
          rejectPromise(error);
          return;
        }
        resolvePromise(addresses);
      };
      if (family === 4) {
        resolve4(hostname, options, finish);
      } else {
        resolve6(hostname, options, finish);
      }
    });
}

function promiseResolve(hostname, rrtype = undefined) {
  return new Promise((resolvePromise, rejectPromise) => {
    const finish = (error, addresses) => {
      if (error !== null && error !== undefined) {
        rejectPromise(error);
        return;
      }
      resolvePromise(addresses);
    };
    if (rrtype === undefined) {
      resolve(hostname, finish);
    } else {
      resolve(hostname, rrtype, finish);
    }
  });
}

class PromiseResolver {
  constructor(options = undefined) {
    if (options !== undefined && (options === null || typeof options !== "object")) {
      throw invalidArgType("options", "object", options);
    }
    this._options = options;
  }

  cancel() {}

  getServers() {
    return getServers();
  }

  setServers(servers) {
    return setServers(servers);
  }

  resolve(hostname, rrtype = undefined) {
    return promiseResolve(hostname, rrtype);
  }

  resolve4(hostname, options = undefined) {
    return promiseResolveFamily(4)(hostname, options);
  }

  resolve6(hostname, options = undefined) {
    return promiseResolveFamily(6)(hostname, options);
  }

  resolveCname() {
    return unsupportedPromise("CNAME");
  }

  resolveMx() {
    return unsupportedPromise("MX");
  }

  resolveTxt() {
    return unsupportedPromise("TXT");
  }

  resolveSrv() {
    return unsupportedPromise("SRV");
  }

  resolveNs() {
    return unsupportedPromise("NS");
  }

  resolvePtr() {
    return unsupportedPromise("PTR");
  }

  resolveNaptr() {
    return unsupportedPromise("NAPTR");
  }

  resolveSoa() {
    return unsupportedPromise("SOA");
  }

  resolveAny() {
    return unsupportedPromise("ANY");
  }

  reverse(ip) {
    return new Promise((resolvePromise, rejectPromise) => {
      void resolvePromise;
      validateHostname(ip);
      rejectPromise(
        namedError(
          "ERR_KORVID_UNSUPPORTED_DNS",
          "korvid: dns.reverse is not supported; node:dns resolves hostnames only",
        ),
      );
    });
  }
}

export const promises = {
  lookup: promiseLookup,
  resolve: promiseResolve,
  resolve4: promiseResolveFamily(4),
  resolve6: promiseResolveFamily(6),
  resolveCname() {
    return unsupportedPromise("CNAME");
  },
  resolveMx() {
    return unsupportedPromise("MX");
  },
  resolveTxt() {
    return unsupportedPromise("TXT");
  },
  resolveSrv() {
    return unsupportedPromise("SRV");
  },
  resolveNs() {
    return unsupportedPromise("NS");
  },
  resolvePtr() {
    return unsupportedPromise("PTR");
  },
  resolveNaptr() {
    return unsupportedPromise("NAPTR");
  },
  resolveSoa() {
    return unsupportedPromise("SOA");
  },
  resolveAny() {
    return unsupportedPromise("ANY");
  },
  getServers,
  setServers,
  getDefaultResultOrder,
  setDefaultResultOrder,
  Resolver: PromiseResolver,
};

export default {
  ADDRCONFIG,
  ALL,
  V4MAPPED,
  Resolver,
  getDefaultResultOrder,
  getServers,
  lookup,
  lookupService,
  promises,
  resolve,
  resolve4,
  resolve6,
  resolveAny,
  resolveCname,
  resolveMx,
  resolveNaptr,
  resolveNs,
  resolvePtr,
  resolveSoa,
  resolveSrv,
  resolveTxt,
  setDefaultResultOrder,
  setServers,
};
