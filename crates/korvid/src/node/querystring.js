// node:querystring — legacy query string parsing and serialization
// (`parse`, `stringify`, `escape`, `unescape`). Pure JS, no host calls.

const HEX = "0123456789ABCDEF";

function charCodeHex(code) {
  return HEX[(code >> 4) & 0x0f] + HEX[code & 0x0f];
}

export function escape(value) {
  const text = String(value);
  let out = "";
  const bytes = new TextEncoder().encode(text);
  for (let index = 0; index < bytes.length; index++) {
    const byte = bytes[index];
    const unescaped =
      (byte >= 0x41 && byte <= 0x5a) ||
      (byte >= 0x61 && byte <= 0x7a) ||
      (byte >= 0x30 && byte <= 0x39) ||
      byte === 0x2d ||
      byte === 0x5f ||
      byte === 0x2e ||
      byte === 0x21 ||
      byte === 0x7e ||
      byte === 0x2a ||
      byte === 0x27 ||
      byte === 0x28 ||
      byte === 0x29;
    if (unescaped) {
      out += String.fromCharCode(byte);
    } else {
      out += "%" + charCodeHex(byte);
    }
  }
  return out;
}

export function unescape(text) {
  const value = String(text);
  const bytes = [];
  for (let index = 0; index < value.length; index++) {
    const character = value[index];
    if (character === "%" && index + 2 < value.length) {
      const high = parseInt(value[index + 1] + value[index + 2], 16);
      if (!Number.isNaN(high)) {
        bytes.push(high);
        index += 2;
        continue;
      }
    }
    const encoded = new TextEncoder().encode(character);
    for (let offset = 0; offset < encoded.length; offset++) {
      bytes.push(encoded[offset]);
    }
  }
  return new TextDecoder("utf-8").decode(new Uint8Array(bytes));
}

function decodeQueryPart(value, decode) {
  return decode(String(value).replace(/\+/g, " "));
}

export function parse(text, separator = "&", equals = "=", options = undefined) {
  const result = Object.create(null);
  if (text === undefined || text === null || text === "") {
    return result;
  }
  const normalized = options !== undefined && options !== null && typeof options === "object" ? options : {};
  const sep = normalized.sep === undefined ? separator : normalized.sep;
  const eq = normalized.eq === undefined ? equals : normalized.eq;
  const maxKeys = normalized.maxKeys === undefined ? 1000 : Number(normalized.maxKeys);
  const decode =
    typeof normalized.decodeURIComponent === "function" ? normalized.decodeURIComponent : unescape;
  const source = String(text);
  let count = 0;
  let start = 0;
  while (start <= source.length) {
    if (maxKeys > 0 && count >= maxKeys) {
      break;
    }
    let end = source.indexOf(sep, start);
    if (end === -1) {
      end = source.length;
    }
    const pair = source.slice(start, end);
    if (pair.length > 0) {
      const eqIndex = pair.indexOf(eq);
      const rawKey = eqIndex === -1 ? pair : pair.slice(0, eqIndex);
      const rawValue = eqIndex === -1 ? "" : pair.slice(eqIndex + eq.length);
      const key = decodeQueryPart(rawKey, decode);
      const value = decodeQueryPart(rawValue, decode);
      if (Object.prototype.hasOwnProperty.call(result, key)) {
        if (Array.isArray(result[key])) {
          result[key].push(value);
        } else {
          result[key] = [result[key], value];
        }
      } else {
        result[key] = value;
      }
      count += 1;
    }
    start = end + sep.length;
  }
  return result;
}

export function stringify(value, separator = "&", equals = "=", options = undefined) {
  if (value === undefined || value === null || typeof value !== "object") {
    return "";
  }
  const normalized = options !== undefined && options !== null && typeof options === "object" ? options : {};
  const sep = normalized.sep === undefined ? separator : normalized.sep;
  const eq = normalized.eq === undefined ? equals : normalized.eq;
  const encode = typeof normalized.encodeURIComponent === "function" ? normalized.encodeURIComponent : escape;
  const keys = Object.keys(value);
  const parts = [];
  for (const key of keys) {
    const entry = value[key];
    const encodedKey = encode(key);
    if (Array.isArray(entry)) {
      for (const item of entry) {
        if (item === undefined) {
          continue;
        }
        parts.push(encodedKey + eq + encode(item === null ? "" : String(item)));
      }
    } else if (entry !== undefined) {
      parts.push(encodedKey + eq + encode(entry === null ? "" : String(entry)));
    }
  }
  return parts.join(sep);
}

export const encode = escape;
export const decode = unescape;

export default {
  escape,
  unescape,
  encode,
  decode,
  parse,
  stringify,
};
