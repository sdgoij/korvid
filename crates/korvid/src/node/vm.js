// node:vm — script compilation and evaluation over the engine's global eval
// and Function constructor. Contexts are sandbox objects used as the script
// scope; they are not separate realms, so top-level `var` and function
// declarations stay in the evaluation scope instead of becoming sandbox
// properties. Timeouts are not supported.

import { Buffer } from "node:buffer";

const contexts = new WeakSet();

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


function validateCode(code) {
  if (typeof code !== "string") {
    throw invalidArgType("code", "string", code);
  }
}

function validateOptions(options) {
  if (options === undefined || options === null) {
    return {};
  }
  if (typeof options !== "object") {
    throw invalidArgType("options", "object", options);
  }
  return options;
}

function checkRunOptions(options) {
  const opts = validateOptions(options);
  if (opts.filename !== undefined && typeof opts.filename !== "string") {
    throw invalidArgType("options.filename", "string", opts.filename);
  }
  if (opts.timeout !== undefined) {
    throw namedError(
      "ERR_KORVID_UNSUPPORTED_VM_OPTION",
      "korvid: vm timeouts are not supported; scripts run on the host event loop",
    );
  }
  if (opts.breakOnSigint !== undefined && typeof opts.breakOnSigint !== "boolean") {
    throw invalidArgType("options.breakOnSigint", "boolean", opts.breakOnSigint);
  }
  if (opts.importModuleDynamically !== undefined) {
    throw namedError(
      "ERR_KORVID_UNSUPPORTED_VM_OPTION",
      "korvid: dynamic import from vm scripts is not supported",
    );
  }
  return opts;
}

function validateScriptOptions(options) {
  const opts = validateOptions(options);
  if (opts.filename !== undefined && typeof opts.filename !== "string") {
    throw invalidArgType("options.filename", "string", opts.filename);
  }
  for (const name of ["lineOffset", "columnOffset"]) {
    if (opts[name] !== undefined && typeof opts[name] !== "number") {
      throw invalidArgType("options." + name, "number", opts[name]);
    }
  }
  return opts;
}

function withFilename(code, filename) {
  if (typeof filename === "string" && filename.length > 0) {
    return code + "\n//# sourceURL=" + filename;
  }
  return code;
}

function validateContextObject(contextObject) {
  if (!isContext(contextObject)) {
    throw invalidArgType("contextObject", "vm.Context", contextObject);
  }
}

function sandboxProxy(sandbox) {
  return new Proxy(sandbox, {
    has(target, key) {
      void target;
      void key;
      return true;
    },
    get(target, key) {
      if (key === Symbol.unscopables) {
        return undefined;
      }
      if (key in target) {
        return target[key];
      }
      const global = globalThis;
      if (global === undefined || global === null) {
        return undefined;
      }
      return global[key];
    },
    set(target, key, value) {
      target[key] = value;
      return true;
    },
  });
}

function runInSandbox(code, sandbox, filename) {
  const source = withFilename(code, filename);
  const factory = new Function(
    "__korvid_vm_proxy__",
    "return (function () { with (__korvid_vm_proxy__) { return eval(" +
      JSON.stringify(source) +
      "); } }).call(__korvid_vm_proxy__);",
  );
  return factory(sandboxProxy(sandbox));
}

export function createContext(contextObject = undefined, options = undefined) {
  const target = contextObject === undefined ? {} : contextObject;
  if (target === null || typeof target !== "object") {
    throw invalidArgType("contextObject", "object", target);
  }
  validateOptions(options);
  contexts.add(target);
  return target;
}

export function isContext(object) {
  return object !== null && typeof object === "object" && contexts.has(object);
}

export function runInThisContext(code, options = undefined) {
  validateCode(code);
  const opts = checkRunOptions(options);
  return (0, eval)(withFilename(code, opts.filename));
}

export function runInContext(code, contextObject, options = undefined) {
  validateCode(code);
  validateContextObject(contextObject);
  const opts = checkRunOptions(options);
  return runInSandbox(code, contextObject, opts.filename);
}

export function runInNewContext(code, sandbox = undefined, options = undefined) {
  validateCode(code);
  let contextObject = sandbox;
  let runOptions = options;
  if (typeof contextObject === "function") {
    runOptions = contextObject;
    contextObject = undefined;
  }
  checkRunOptions(runOptions);
  const context = createContext(contextObject);
  return runInContext(code, context, runOptions);
}

export class Script {
  constructor(code, options = undefined) {
    validateCode(code);
    const opts = validateScriptOptions(options);
    this._code = code;
    this._filename = opts.filename;
    this._cached = Buffer.alloc(0);
  }

  runInThisContext(options = undefined) {
    const opts = checkRunOptions(options);
    return (0, eval)(withFilename(this._code, opts.filename === undefined ? this._filename : opts.filename));
  }

  runInContext(contextObject, options = undefined) {
    validateContextObject(contextObject);
    const opts = checkRunOptions(options);
    return runInSandbox(
      this._code,
      contextObject,
      opts.filename === undefined ? this._filename : opts.filename,
    );
  }

  runInNewContext(sandbox = undefined, options = undefined) {
    let contextObject = sandbox;
    let runOptions = options;
    if (typeof contextObject === "function") {
      runOptions = contextObject;
      contextObject = undefined;
    }
    checkRunOptions(runOptions);
    const context = createContext(contextObject);
    return this.runInContext(context, runOptions);
  }

  createCachedData() {
    return this._cached;
  }
}

export function compileFunction(code, params = undefined, options = undefined) {
  validateCode(code);
  let parameters = params;
  if (parameters === undefined || parameters === null) {
    parameters = [];
  }
  if (!Array.isArray(parameters)) {
    throw invalidArgType("params", "Array", parameters);
  }
  for (const parameter of parameters) {
    if (typeof parameter !== "string") {
      throw invalidArgType("params", "Array of strings", parameter);
    }
  }
  const opts = validateOptions(options);
  if (opts.filename !== undefined && typeof opts.filename !== "string") {
    throw invalidArgType("options.filename", "string", opts.filename);
  }
  if (opts.importModuleDynamically !== undefined) {
    throw namedError(
      "ERR_KORVID_UNSUPPORTED_VM_OPTION",
      "korvid: dynamic import from vm scripts is not supported",
    );
  }
  if (opts.parsingContext !== undefined && opts.parsingContext !== null) {
    validateContextObject(opts.parsingContext);
    const body =
      "with (__korvid_vm_proxy__) {\n" + withFilename(code, opts.filename) + "\n}";
    const factory = new Function("__korvid_vm_proxy__", ...parameters, body);
    const proxy = sandboxProxy(opts.parsingContext);
    const compiled = function (...args) {
      return factory(proxy, ...args);
    };
    Object.defineProperty(compiled, "length", { value: parameters.length });
    return compiled;
  }
  return new Function(...parameters, withFilename(code, opts.filename));
}

export default {
  Script,
  compileFunction,
  createContext,
  isContext,
  runInContext,
  runInNewContext,
  runInThisContext,
};
