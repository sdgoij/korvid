// node:v8 — structured-clone serialization and host heap statistics.
// serialize/deserialize use the runtime's own structured-clone encoding as
// UTF-8 JSON inside a Buffer, so data round-trips within Korvid but is not
// V8's binary format. Heap statistics come from the engine's accounting.

import { Buffer } from "node:buffer";

function toBytes(input, label) {
  if (input instanceof ArrayBuffer) {
    return new Uint8Array(input);
  }
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
  }
  throw new TypeError("v8." + label + ": expected a Buffer, TypedArray, or ArrayBuffer");
}

export function serialize(value) {
  const encoded = globalThis.__korvid_clone_encode(value, []);
  return Buffer.from(JSON.stringify(encoded), "utf8");
}

export function deserialize(buffer) {
  const bytes = toBytes(buffer, "deserialize");
  let parsed;
  try {
    parsed = JSON.parse(Buffer.from(bytes).toString("utf8"));
  } catch (error) {
    const failure = new Error("v8.deserialize: invalid serialized data: " + error.message);
    failure.code = "ERR_INVALID_ARG_VALUE";
    throw failure;
  }
  return globalThis.__korvid_clone_decode(parsed);
}

export function getHeapStatistics() {
  const native = globalThis.__korvid;
  if (native === undefined || native === null || typeof native.v8HeapStatistics !== "function") {
    throw new Error("korvid: node:v8 heap statistics are not available in this host");
  }
  return JSON.parse(String(native.v8HeapStatistics()));
}

export function getHeapSpaceStatistics() {
  return [];
}

export function getHeapCodeStatistics() {
  return {
    code_and_metadata_size: 0,
    bytecode_and_metadata_size: 0,
    external_code_size: 0,
    external_bytecode_size: 0,
  };
}

export function cachedDataVersionTag() {
  return 0;
}

export function setFlagsFromString(flags) {
  void flags;
}

export default {
  cachedDataVersionTag,
  deserialize,
  getHeapCodeStatistics,
  getHeapSpaceStatistics,
  getHeapStatistics,
  serialize,
  setFlagsFromString,
};
