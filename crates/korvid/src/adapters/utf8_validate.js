// The built-in "builtin:utf8-validate" adapter for the `utf-8-validate`
// package: package-specific UTF-8 buffer validation backed by the host.
// The bridge is looked up when the function runs, never captured at module
// evaluation, so a compiled snapshot does not retain the build-time stub.
export default function isValidUTF8(buffer) {
  if (buffer === null || buffer === undefined) {
    throw new TypeError("builtin:utf8-validate: isValidUTF8 expects a Uint8Array or Buffer");
  }
  return globalThis.__korvid.utf8IsValid(buffer);
}

export { isValidUTF8 };
