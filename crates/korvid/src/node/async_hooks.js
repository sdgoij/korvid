// node:async_hooks — AsyncLocalStorage/AsyncResource over the host's
// async-context id. Slag captures the current id when jobs (promises, timers,
// microtasks) are scheduled and restores it while they run, so a context set
// through the bridge follows those async operations without engine callbacks
// in JS.

const rootContextId = 0;
const contextParents = new Map([[rootContextId, rootContextId]]);
let nextContextId = 1;

function bridge() {
  const native = globalThis.__korvid;
  if (
    native === undefined ||
    native === null ||
    typeof native.asyncContextCurrent !== "function" ||
    typeof native.asyncContextSet !== "function"
  ) {
    throw new Error("korvid: node:async_hooks is not available in this host");
  }
  return native;
}

function currentContextId() {
  return bridge().asyncContextCurrent();
}

function setContextId(id) {
  return bridge().asyncContextSet(id);
}

function allocateContext(parent) {
  const id = nextContextId;
  nextContextId += 1;
  contextParents.set(id, parent);
  return id;
}

function parentOf(id) {
  const parent = contextParents.get(id);
  if (parent !== undefined) {
    return parent;
  }
  return rootContextId;
}

function withContextId(id, fn, thisArg, args) {
  const previous = setContextId(id);
  try {
    return fn.apply(thisArg, args);
  } finally {
    setContextId(previous);
  }
}

// Internal seam for node:async_hooks consumers in this tree (not public Node API).
export function _currentContextId() {
  return currentContextId();
}

export function _setContextId(id) {
  return setContextId(id);
}

export function _allocateContext(parent) {
  return allocateContext(parent);
}

export function _withContextId(id, fn, thisArg, args) {
  return withContextId(id, fn, thisArg, args);
}

// Run a synchronous callback with `id` current, restoring the previous context
// afterwards. Used by host-event dispatch in other built-in modules.
export function _runWithContext(id, fn) {
  const previous = setContextId(id);
  try {
    return fn();
  } finally {
    setContextId(previous);
  }
}

export function executionAsyncId() {
  return currentContextId();
}

export function triggerAsyncId() {
  return parentOf(currentContextId());
}

export class AsyncResource {
  constructor(type, options = undefined) {
    this.type = String(type);
    const trigger =
      options !== null && typeof options === "object" && options.triggerAsyncId !== undefined
        ? Number(options.triggerAsyncId) || 0
        : currentContextId();
    this._triggerAsyncId = trigger;
    this._asyncId = allocateContext(trigger);
  }

  asyncId() {
    return this._asyncId;
  }

  triggerAsyncId() {
    return this._triggerAsyncId;
  }

  runInAsyncScope(fn, thisArg = undefined, ...args) {
    if (typeof fn !== "function") {
      throw new TypeError("AsyncResource.runInAsyncScope requires a function");
    }
    return withContextId(this._asyncId, fn, thisArg, args);
  }

  emitDestroy() {
    return this;
  }

  bind(fn, thisArg = undefined) {
    if (typeof fn !== "function") {
      throw new TypeError("AsyncResource.bind requires a function");
    }
    const resource = this;
    return function (...args) {
      return resource.runInAsyncScope(fn, thisArg, ...args);
    };
  }

  static bind(fn, type = "bound", thisArg = undefined) {
    void type;
    if (typeof fn !== "function") {
      throw new TypeError("AsyncResource.bind requires a function");
    }
    const captured = currentContextId();
    return function (...args) {
      return withContextId(captured, fn, thisArg, args);
    };
  }
}

export class AsyncLocalStorage {
  constructor() {
    this._stores = new Map();
    this._disabled = false;
  }

  getStore() {
    if (this._disabled) {
      return undefined;
    }
    let id = currentContextId();
    while (true) {
      if (this._stores.has(id)) {
        return this._stores.get(id);
      }
      if (id === rootContextId) {
        return undefined;
      }
      const parent = parentOf(id);
      if (parent === id) {
        return undefined;
      }
      id = parent;
    }
  }

  run(store, callback, ...args) {
    if (typeof callback !== "function") {
      throw new TypeError("AsyncLocalStorage.run requires a callback");
    }
    const parent = currentContextId();
    const id = allocateContext(parent);
    if (!this._disabled) {
      this._stores.set(id, store);
    }
    return withContextId(id, callback, undefined, args);
  }

  enterWith(store) {
    if (this._disabled) {
      return;
    }
    this._stores.set(currentContextId(), store);
  }

  exit(callback, ...args) {
    if (typeof callback !== "function") {
      throw new TypeError("AsyncLocalStorage.exit requires a callback");
    }
    const parent = currentContextId();
    const id = allocateContext(parent);
    if (!this._disabled) {
      this._stores.set(id, undefined);
    }
    return withContextId(id, callback, undefined, args);
  }

  disable() {
    this._disabled = true;
    this._stores.clear();
  }

  bind(fn) {
    if (typeof fn !== "function") {
      throw new TypeError("AsyncLocalStorage.bind requires a function");
    }
    const captured = currentContextId();
    return function (...args) {
      return withContextId(captured, fn, this, args);
    };
  }

  snapshot() {
    const captured = currentContextId();
    return (fn, ...args) => {
      if (typeof fn !== "function") {
        throw new TypeError("AsyncLocalStorage snapshot requires a function");
      }
      return withContextId(captured, fn, undefined, args);
    };
  }

  static bind(fn) {
    return new AsyncLocalStorage().bind(fn);
  }
}

export function createHook() {
  throw new Error(
    "korvid: async_hooks.createHook is not supported; AsyncLocalStorage and AsyncResource are",
  );
}

export const constants = {
  NODE_ASYNC_HOOKS_INIT: 0,
};

export default {
  AsyncLocalStorage,
  AsyncResource,
  executionAsyncId,
  triggerAsyncId,
  createHook,
  constants,
};
