// node:util — the small subset libraries commonly use: format, inspect,
// types, promisify/callbackify, inherits and deep strict equality.

const hasOwn = Object.prototype.hasOwnProperty;

function isObjectLike(value) {
  return value !== null && (typeof value === "object" || typeof value === "function");
}

function inspectString(value) {
  let out = '"';
  for (let index = 0; index < value.length; index++) {
    const code = value.charCodeAt(index);
    if (code === 0x22) {
      out += '\\"';
    } else if (code === 0x5c) {
      out += "\\\\";
    } else if (code === 0x0a) {
      out += "\\n";
    } else if (code === 0x0d) {
      out += "\\r";
    } else if (code === 0x09) {
      out += "\\t";
    } else if (code < 0x20) {
      const hex = code.toString(16);
      out += "\\x" + (hex.length === 1 ? "0" : "") + hex;
    } else {
      out += value[index];
    }
  }
  return out + '"';
}

function inspectValue(value, depth, seen) {
  if (value === null) {
    return "null";
  }
  if (value === undefined) {
    return "undefined";
  }
  const kind = typeof value;
  if (kind === "string") {
    return inspectString(value);
  }
  if (kind === "number") {
    if (Object.is(value, -0)) {
      return "-0";
    }
    return String(value);
  }
  if (kind === "boolean" || kind === "bigint") {
    return String(value);
  }
  if (kind === "symbol") {
    return value.toString();
  }
  if (kind === "function") {
    return "[Function: " + (value.name || "anonymous") + "]";
  }
  if (seen.indexOf(value) !== -1) {
    return "[Circular]";
  }
  if (depth > 4) {
    return "[Object]";
  }
  if (value instanceof Date) {
    return Number.isNaN(value.getTime()) ? "Invalid Date" : value.toISOString();
  }
  if (value instanceof RegExp) {
    return value.toString();
  }
  if (value instanceof Error) {
    return value.name + ": " + value.message;
  }
  if (ArrayBuffer.isView(value)) {
    const name = value.constructor && value.constructor.name ? value.constructor.name : "TypedArray";
    const parts = [];
    for (let index = 0; index < Math.min(value.length, 100); index++) {
      parts.push(String(value[index]));
    }
    if (value.length > 100) {
      parts.push("... " + (value.length - 100) + " more items");
    }
    return name + " [ " + parts.join(", ") + " ]";
  }
  if (value instanceof ArrayBuffer) {
    return "ArrayBuffer { byteLength: " + value.byteLength + " }";
  }
  seen.push(value);
  let out;
  if (Array.isArray(value)) {
    const parts = [];
    for (let index = 0; index < Math.min(value.length, 100); index++) {
      parts.push(inspectValue(value[index], depth + 1, seen));
    }
    if (value.length > 100) {
      parts.push("... " + (value.length - 100) + " more items");
    }
    out = "[ " + parts.join(", ") + " ]";
  } else if (value instanceof Map) {
    const parts = [];
    let count = 0;
    for (const [key, entry] of value) {
      if (count >= 100) {
        parts.push("... more items");
        break;
      }
      parts.push(inspectValue(key, depth + 1, seen) + " => " + inspectValue(entry, depth + 1, seen));
      count++;
    }
    out = "Map(" + value.size + ") { " + parts.join(", ") + " }";
  } else if (value instanceof Set) {
    const parts = [];
    let count = 0;
    for (const entry of value) {
      if (count >= 100) {
        parts.push("... more items");
        break;
      }
      parts.push(inspectValue(entry, depth + 1, seen));
      count++;
    }
    out = "Set(" + value.size + ") { " + parts.join(", ") + " }";
  } else {
    const keys = Object.keys(value);
    const parts = [];
    for (let index = 0; index < keys.length; index++) {
      const key = keys[index];
      const label = /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(key) ? key : inspectString(key);
      parts.push(label + ": " + inspectValue(value[key], depth + 1, seen));
    }
    const prefix = value.constructor && value.constructor !== Object && value.constructor.name
      ? value.constructor.name + " "
      : "";
    out = prefix + "{ " + parts.join(", ") + " }";
  }
  seen.pop();
  return out;
}

export function inspect(value, options = undefined) {
  const seen = [];
  return inspectValue(value, 0, seen);
}

function formatPrimitive(value) {
  if (typeof value === "symbol") {
    return value.toString();
  }
  return String(value);
}

export function format(first, ...rest) {
  if (typeof first !== "string") {
    const values = [first].concat(rest);
    return values.map((value) => inspect(value)).join(" ");
  }
  let index = 0;
  let out = "";
  for (let position = 0; position < first.length; position++) {
    if (first[position] !== "%" || position + 1 >= first.length) {
      out += first[position];
      continue;
    }
    const specifier = first[position + 1];
    if (specifier === "%") {
      out += "%";
      position++;
      continue;
    }
    if (index >= rest.length) {
      out += "%" + specifier;
      position++;
      continue;
    }
    const value = rest[index];
    if (specifier === "s") {
      out += formatPrimitive(value);
      index++;
      position++;
    } else if (specifier === "d" || specifier === "i") {
      out += String(typeof value === "bigint" ? value : Number(value));
      index++;
      position++;
    } else if (specifier === "f") {
      out += String(Number(value));
      index++;
      position++;
    } else if (specifier === "j") {
      try {
        out += JSON.stringify(value);
      } catch (error) {
        out += "[Circular]";
      }
      index++;
      position++;
    } else if (specifier === "o" || specifier === "O") {
      out += inspect(value);
      index++;
      position++;
    } else if (specifier === "c") {
      index++;
      position++;
    } else {
      out += "%" + specifier;
      position++;
    }
  }
  while (index < rest.length) {
    out += " " + inspect(rest[index]);
    index++;
  }
  return out;
}

const types = {
  isAnyArrayBuffer(value) {
    return value instanceof ArrayBuffer || (typeof SharedArrayBuffer !== "undefined" && value instanceof SharedArrayBuffer);
  },
  isArrayBuffer(value) {
    return value instanceof ArrayBuffer;
  },
  isArrayBufferView(value) {
    return ArrayBuffer.isView(value);
  },
  isDate(value) {
    return value instanceof Date;
  },
  isMap(value) {
    return value instanceof Map;
  },
  isPromise(value) {
    return isObjectLike(value) && typeof value.then === "function";
  },
  isRegExp(value) {
    return value instanceof RegExp;
  },
  isSet(value) {
    return value instanceof Set;
  },
  isTypedArray(value) {
    return ArrayBuffer.isView(value) && !(value instanceof DataView);
  },
  isUint8Array(value) {
    return value instanceof Uint8Array;
  },
};

const customPromisify = Symbol.for("nodejs.util.promisify.custom");

export function promisify(original) {
  if (typeof original !== "function") {
    throw new TypeError("util.promisify expects a function");
  }
  if (original[customPromisify] !== undefined) {
    return original[customPromisify];
  }
  function fn(...args) {
    const self = this;
    return new Promise(function (resolve, reject) {
      args.push(function (error, value) {
        if (error) {
          reject(error);
        } else {
          resolve(value);
        }
      });
      original.apply(self, args);
    });
  }
  Object.defineProperty(fn, customPromisify, { value: original[customPromisify], enumerable: false });
  return fn;
}

promisify.custom = customPromisify;

export function callbackify(original) {
  if (typeof original !== "function") {
    throw new TypeError("util.callbackify expects a function");
  }
  return function (...args) {
    const callback = args.pop();
    if (typeof callback !== "function") {
      throw new TypeError("The last argument must be a function");
    }
    const self = this;
    let result;
    try {
      result = original.apply(self, args);
    } catch (error) {
      callback(error);
      return;
    }
    Promise.resolve(result).then(
      function (value) {
        callback(null, value);
      },
      function (error) {
        callback(error);
      },
    );
  };
}

export function inherits(constructor, superConstructor) {
  if (constructor === null || typeof constructor !== "function") {
    throw new TypeError("The constructor must be a function");
  }
  if (superConstructor === null || superConstructor === undefined) {
    throw new TypeError("The super constructor must not be null or undefined");
  }
  constructor.super_ = superConstructor;
  if (superConstructor.prototype !== undefined) {
    Object.setPrototypeOf(constructor.prototype, superConstructor.prototype);
  }
}

const deprecations = new Set();

export function deprecate(fn, message, code = undefined) {
  if (typeof fn !== "function") {
    throw new TypeError("util.deprecate expects a function");
  }
  return function (...args) {
    if (!deprecations.has(fn)) {
      deprecations.add(fn);
      if (typeof console !== "undefined" && typeof console.warn === "function") {
        console.warn("DeprecationWarning: " + message);
      }
    }
    return fn.apply(this, args);
  };
}

function deepEqual(left, right, seenLeft, seenRight, strict) {
  if (strict) {
    if (Object.is(left, right)) {
      return true;
    }
  } else if (left === right || (left !== left && right !== right)) {
    return true;
  }
  if (!isObjectLike(left) || !isObjectLike(right)) {
    if (strict) {
      return false;
    }
    return left == right;
  }
  if (typeof left !== typeof right) {
    return false;
  }
  const leftIndex = seenLeft.indexOf(left);
  if (leftIndex !== -1) {
    return seenRight[leftIndex] === right;
  }
  const rightIndex = seenRight.indexOf(right);
  if (rightIndex !== -1) {
    return seenLeft[rightIndex] === left;
  }
  seenLeft.push(left);
  seenRight.push(right);
  let equal = true;
  if (left instanceof Date && right instanceof Date) {
    equal = strict ? Object.is(left.getTime(), right.getTime()) : left.getTime() === right.getTime();
  } else if (left instanceof RegExp && right instanceof RegExp) {
    equal = left.source === right.source && left.flags === right.flags;
  } else if (Array.isArray(left) && Array.isArray(right)) {
    if (left.length !== right.length) {
      equal = false;
    } else {
      for (let index = 0; index < left.length; index++) {
        if (!deepEqual(left[index], right[index], seenLeft, seenRight, strict)) {
          equal = false;
          break;
        }
      }
    }
  } else if (left instanceof Map && right instanceof Map) {
    if (left.size !== right.size) {
      equal = false;
    } else {
      for (const [key, value] of left) {
        if (!right.has(key) || !deepEqual(value, right.get(key), seenLeft, seenRight, strict)) {
          equal = false;
          break;
        }
      }
    }
  } else if (left instanceof Set && right instanceof Set) {
    if (left.size !== right.size) {
      equal = false;
    } else {
      for (const value of left) {
        if (!right.has(value)) {
          equal = false;
          break;
        }
      }
    }
  } else if (ArrayBuffer.isView(left) && ArrayBuffer.isView(right)) {
    if (left.byteLength !== right.byteLength || left.constructor !== right.constructor) {
      equal = false;
    } else {
      const a = new Uint8Array(left.buffer, left.byteOffset, left.byteLength);
      const b = new Uint8Array(right.buffer, right.byteOffset, right.byteLength);
      for (let index = 0; index < a.length; index++) {
        if (a[index] !== b[index]) {
          equal = false;
          break;
        }
      }
    }
  } else {
    const leftKeys = Object.keys(left);
    const rightKeys = Object.keys(right);
    if (leftKeys.length !== rightKeys.length) {
      equal = false;
    } else {
      for (let index = 0; index < leftKeys.length; index++) {
        const key = leftKeys[index];
        if (!hasOwn.call(right, key) || !deepEqual(left[key], right[key], seenLeft, seenRight, strict)) {
          equal = false;
          break;
        }
      }
    }
  }
  seenLeft.pop();
  seenRight.pop();
  return equal;
}

export function isDeepStrictEqual(left, right) {
  return deepEqual(left, right, [], [], true);
}

export function formatWithOptions(options, first, ...rest) {
  return format(first, ...rest);
}

export const TextEncoder = globalThis.TextEncoder;
export const TextDecoder = globalThis.TextDecoder;

export default {
  format: format,
  formatWithOptions: formatWithOptions,
  inspect: inspect,
  types: types,
  promisify: promisify,
  callbackify: callbackify,
  inherits: inherits,
  deprecate: deprecate,
  isDeepStrictEqual: isDeepStrictEqual,
  TextEncoder: TextEncoder,
  TextDecoder: TextDecoder,
};
