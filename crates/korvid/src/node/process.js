// node:process — the process object installed by the prelude. Named exports
// that would call a host operation are functions rather than snapshots so
// module evaluation stays pure for compiled snapshots.

const processObject = globalThis.process;

export const env = processObject.env;

export function cwd() {
  return processObject.cwd();
}

export function nextTick(...args) {
  return processObject.nextTick(...args);
}

export default processObject;
