// node:assert — the core assertion helpers, with Node-compatible
// AssertionError fields and loose/strict equality variants.

import { inspect, isDeepStrictEqual } from "node:util";

export class AssertionError extends Error {
  constructor(options = {}) {
    const message = options.message !== undefined ? String(options.message) : "Assertion failed";
    super(message);
    this.name = "AssertionError";
    this.code = "ERR_ASSERTION";
    this.actual = options.actual;
    this.expected = options.expected;
    this.operator = options.operator === undefined ? "strictEqual" : options.operator;
    this.generatedMessage = options.generatedMessage === true;
  }
}

function formatValue(value) {
  return inspect(value);
}

function fail(message = "Failed") {
  throw new AssertionError({ message: message, generatedMessage: false });
}

function assert(value, message = undefined) {
  if (!value) {
    if (message instanceof Error) {
      throw message;
    }
    throw new AssertionError({
      message: message === undefined ? "The expression evaluated to a falsy value: " + formatValue(value) : String(message),
      actual: value,
      expected: true,
      operator: "==",
      generatedMessage: message === undefined,
    });
  }
}

assert.ok = assert;

assert.equal = function equal(actual, expected, message = undefined) {
  // eslint-disable-next-line eqeqeq
  if (!(actual == expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be loosely equal: actual " + formatValue(actual) + " == expected " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "==",
      generatedMessage: message === undefined,
    });
  }
};

assert.notEqual = function notEqual(actual, expected, message = undefined) {
  // eslint-disable-next-line eqeqeq
  if (actual == expected) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be loosely not equal: actual " + formatValue(actual) + " != expected " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "!=",
      generatedMessage: message === undefined,
    });
  }
};

assert.strictEqual = function strictEqual(actual, expected, message = undefined) {
  if (!Object.is(actual, expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be strictly equal: actual " + formatValue(actual) + " === expected " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "strictEqual",
      generatedMessage: message === undefined,
    });
  }
};

assert.notStrictEqual = function notStrictEqual(actual, expected, message = undefined) {
  if (Object.is(actual, expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be strictly not equal: actual " + formatValue(actual) + " !== expected " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "notStrictEqual",
      generatedMessage: message === undefined,
    });
  }
};

assert.deepEqual = function deepEqual(actual, expected, message = undefined) {
  if (!isDeepStrictEqual(actual, expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be deeply equal: actual " + formatValue(actual) + " deepEqual expected " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "deepEqual",
      generatedMessage: message === undefined,
    });
  }
};

assert.notDeepEqual = function notDeepEqual(actual, expected, message = undefined) {
  if (isDeepStrictEqual(actual, expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be deeply not equal: actual " + formatValue(actual) + " notDeepEqual " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "notDeepEqual",
      generatedMessage: message === undefined,
    });
  }
};

assert.deepStrictEqual = function deepStrictEqual(actual, expected, message = undefined) {
  if (!isDeepStrictEqual(actual, expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be deeply strictly equal: actual " + formatValue(actual) + " deepStrictEqual expected " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "deepStrictEqual",
      generatedMessage: message === undefined,
    });
  }
};

assert.notDeepStrictEqual = function notDeepStrictEqual(actual, expected, message = undefined) {
  if (isDeepStrictEqual(actual, expected)) {
    throw new AssertionError({
      message:
        message === undefined
          ? "Expected values to be deeply strictly not equal: actual " + formatValue(actual) + " notDeepStrictEqual " + formatValue(expected)
          : String(message),
      actual: actual,
      expected: expected,
      operator: "notDeepStrictEqual",
      generatedMessage: message === undefined,
    });
  }
};

function matchesError(error, expected) {
  if (expected === undefined) {
    return true;
  }
  if (expected instanceof RegExp) {
    return expected.test(error.message);
  }
  if (typeof expected === "function") {
    return error instanceof expected;
  }
  if (expected !== null && typeof expected === "object") {
    if (expected.name !== undefined && error.name !== expected.name) {
      return false;
    }
    if (expected.message instanceof RegExp) {
      if (!expected.message.test(error.message)) {
        return false;
      }
    } else if (expected.message !== undefined && error.message !== expected.message) {
      return false;
    }
    return true;
  }
  return false;
}

function normalizeThrowsArgs(error, message) {
  let expected = error;
  let text = message;
  if (typeof expected === "string" || typeof expected === "number") {
    text = expected;
    expected = undefined;
  }
  return { expected: expected, message: text };
}

assert.throws = function throws(fn, error = undefined, message = undefined) {
  if (typeof fn !== "function") {
    throw new TypeError("assert.throws expects a function");
  }
  const args = normalizeThrowsArgs(error, message);
  let threw = false;
  let caught;
  try {
    fn();
  } catch (exception) {
    threw = true;
    caught = exception;
  }
  if (!threw) {
    throw new AssertionError({
      message: args.message === undefined ? "Missing expected exception" : String(args.message),
      operator: "throws",
      expected: args.expected,
      generatedMessage: args.message === undefined,
    });
  }
  if (!(caught instanceof Error)) {
    const wrapped = new Error(String(caught));
    caught = wrapped;
  }
  if (!matchesError(caught, args.expected)) {
    throw new AssertionError({
      message:
        args.message === undefined
          ? "Expected exception did not match: " + caught.name + ": " + caught.message
          : String(args.message),
      actual: caught,
      expected: args.expected,
      operator: "throws",
      generatedMessage: args.message === undefined,
    });
  }
};

assert.doesNotThrow = function doesNotThrow(fn, error = undefined, message = undefined) {
  if (typeof fn !== "function") {
    throw new TypeError("assert.doesNotThrow expects a function");
  }
  const args = normalizeThrowsArgs(error, message);
  try {
    fn();
  } catch (caught) {
    throw new AssertionError({
      message:
        args.message === undefined
          ? "Got unwanted exception: " + (caught instanceof Error ? caught.name + ": " + caught.message : String(caught))
          : String(args.message),
      actual: caught,
      expected: args.expected,
      operator: "doesNotThrow",
      generatedMessage: args.message === undefined,
    });
  }
};

assert.rejects = function rejects(asyncFn, error = undefined, message = undefined) {
  let promise;
  if (typeof asyncFn === "function") {
    promise = Promise.resolve().then(function () {
      return asyncFn();
    });
  } else {
    promise = Promise.resolve(asyncFn);
  }
  const args = normalizeThrowsArgs(error, message);
  return promise.then(
    function () {
      throw new AssertionError({
        message: args.message === undefined ? "Missing expected rejection" : String(args.message),
        operator: "rejects",
        expected: args.expected,
        generatedMessage: args.message === undefined,
      });
    },
    function (caught) {
      if (!matchesError(caught, args.expected)) {
        throw new AssertionError({
          message:
            args.message === undefined
              ? "Expected rejection did not match: " + (caught && caught.message ? caught.message : String(caught))
              : String(args.message),
          actual: caught,
          expected: args.expected,
          operator: "rejects",
          generatedMessage: args.message === undefined,
        });
      }
    },
  );
};

assert.match = function match(value, regexp, message = undefined) {
  if (!(regexp instanceof RegExp)) {
    throw new TypeError("assert.match expects a RegExp");
  }
  if (!regexp.test(String(value))) {
    throw new AssertionError({
      message: message === undefined ? "The input did not match the regular expression " + String(regexp) : String(message),
      actual: value,
      expected: regexp,
      operator: "match",
      generatedMessage: message === undefined,
    });
  }
};

assert.doesNotMatch = function doesNotMatch(value, regexp, message = undefined) {
  if (!(regexp instanceof RegExp)) {
    throw new TypeError("assert.doesNotMatch expects a RegExp");
  }
  if (regexp.test(String(value))) {
    throw new AssertionError({
      message: message === undefined ? "The input matched the regular expression " + String(regexp) : String(message),
      actual: value,
      expected: regexp,
      operator: "doesNotMatch",
      generatedMessage: message === undefined,
    });
  }
};

assert.fail = fail;

export const ok = assert;
export const equal = assert.equal;
export const notEqual = assert.notEqual;
export const strictEqual = assert.strictEqual;
export const notStrictEqual = assert.notStrictEqual;
export const deepEqual = assert.deepEqual;
export const notDeepEqual = assert.notDeepEqual;
export const deepStrictEqual = assert.deepStrictEqual;
export const notDeepStrictEqual = assert.notDeepStrictEqual;
export const throws = assert.throws;
export const doesNotThrow = assert.doesNotThrow;
export const rejects = assert.rejects;
export const match = assert.match;
export const doesNotMatch = assert.doesNotMatch;
export { fail, assert as default };
