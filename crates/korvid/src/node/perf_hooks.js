// node:perf_hooks — Performance API facade over the prelude's monotonic
// performance clock. Host calls happen lazily through the base clock.

const base = globalThis.performance;
const entries = [];

function requireName(name) {
  if (typeof name !== "string" || name.length === 0) {
    throw new TypeError("performance: name must be a non-empty string");
  }
  return name;
}

function findMark(name) {
  for (let index = entries.length - 1; index >= 0; index--) {
    if (entries[index].entryType === "mark" && entries[index].name === name) {
      return entries[index];
    }
  }
  return undefined;
}

export class PerformanceEntry {
  constructor(name, entryType, startTime, duration, detail) {
    this.name = name;
    this.entryType = entryType;
    this.startTime = startTime;
    this.duration = duration;
    this.detail = detail === undefined ? null : detail;
  }

  toJSON() {
    return {
      name: this.name,
      entryType: this.entryType,
      startTime: this.startTime,
      duration: this.duration,
      detail: this.detail,
    };
  }
}

export class PerformanceObserver {
  constructor(callback) {
    if (typeof callback !== "function") {
      throw new TypeError("PerformanceObserver: callback must be a function");
    }
    this._callback = callback;
    this._observing = false;
  }

  observe(options = undefined) {
    void options;
    this._observing = true;
  }

  disconnect() {
    this._observing = false;
  }

  takeRecords() {
    return [];
  }
}

function mark(name, options = undefined) {
  const label = requireName(name);
  let startTime = base.now();
  let detail = null;
  if (options !== null && typeof options === "object") {
    if (typeof options.startTime === "number") {
      startTime = options.startTime;
    }
    if ("detail" in options) {
      detail = options.detail;
    }
  }
  const entry = new PerformanceEntry(label, "mark", startTime, 0, detail);
  entries.push(entry);
  return entry;
}

function measure(name, startOrOptions = undefined, endMark = undefined) {
  const label = requireName(name);
  let start = 0;
  let end;
  let detail = null;
  if (startOrOptions !== null && typeof startOrOptions === "object") {
    if (typeof startOrOptions.start === "number") {
      start = startOrOptions.start;
    } else if (typeof startOrOptions.start === "string") {
      const entry = findMark(startOrOptions.start);
      if (entry !== undefined) {
        start = entry.startTime;
      }
    }
    if (typeof startOrOptions.end === "number") {
      end = startOrOptions.end;
    } else if (typeof startOrOptions.end === "string") {
      const entry = findMark(startOrOptions.end);
      end = entry === undefined ? base.now() : entry.startTime;
    } else if (typeof startOrOptions.duration === "number") {
      end = start + startOrOptions.duration;
    }
    if ("detail" in startOrOptions) {
      detail = startOrOptions.detail;
    }
  } else {
    if (typeof startOrOptions === "string") {
      const entry = findMark(startOrOptions);
      if (entry !== undefined) {
        start = entry.startTime;
      }
    }
    if (typeof endMark === "string") {
      const entry = findMark(endMark);
      end = entry === undefined ? base.now() : entry.startTime;
    }
  }
  if (end === undefined) {
    end = base.now();
  }
  if (end < start) {
    throw new TypeError("performance.measure: end time must not be before start time");
  }
  const entry = new PerformanceEntry(label, "measure", start, end - start, detail);
  entries.push(entry);
  return entry;
}

function clear(kind, name = undefined) {
  for (let index = entries.length - 1; index >= 0; index--) {
    const entry = entries[index];
    if (entry.entryType !== kind) {
      continue;
    }
    if (name === undefined || name === null || entry.name === name) {
      entries.splice(index, 1);
    }
  }
}

export const performance = {
  get timeOrigin() {
    return base.timeOrigin;
  },
  now() {
    return base.now();
  },
  mark,
  measure,
  getEntries() {
    return entries.slice();
  },
  getEntriesByName(name, type = undefined) {
    return entries.filter(
      (entry) => entry.name === name && (type === undefined || entry.entryType === type),
    );
  },
  getEntriesByType(type) {
    return entries.filter((entry) => entry.entryType === type);
  },
  clearMarks(name = undefined) {
    clear("mark", name);
  },
  clearMeasures(name = undefined) {
    clear("measure", name);
  },
  clearResourceTimings() {},
  toJSON() {
    return { timeOrigin: base.timeOrigin, entries: entries.slice() };
  },
};

export default { performance, PerformanceObserver, PerformanceEntry };
