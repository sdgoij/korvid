// Built-in shim for the `node-gyp-build` loader (ADR 027). It resolves the
// package's admitted, target-matching `.node` addon through the host and loads
// it with the Node-API bridge.
//
// During a compiled build the model is evaluated at build time, where native
// code cannot run: the shim returns a placeholder object recorded under the
// addon path, and the host hydrates that same object after restoring the
// snapshot (see `addon_module_source` in `host.rs`).
export default function nodeGypBuild(directory) {
  const dir = String(directory);
  if (globalThis.__korvid_build_stubs_active === true) {
    const buildAddons = globalThis.__korvid_build_addons;
    const path = buildAddons !== null && buildAddons !== undefined ? buildAddons[dir] : undefined;
    if (typeof path !== "string") {
      throw new Error("korvid: no admitted .node addon exists for package directory `" + dir + "`");
    }
    const holder = {};
    const holders = (globalThis.__korvid_addon_holders ??= Object.create(null));
    holders[path] = holder;
    return holder;
  }
  const loader = globalThis.__korvid?.napiLoadAddon;
  if (typeof loader !== "function") {
    throw new Error("korvid: Node-API addon loading is not available in this runner");
  }
  return loader(dir);
}

// Load an admitted addon by package name. This is for packages whose loader
// selects an optional platform package at runtime (for example `@img/sharp-*`
// or `@napi-rs/*`), so the adapter does not need a versioned virtual path.
export function loadPackageAddon(packageName) {
  const name = String(packageName);
  if (globalThis.__korvid_build_stubs_active === true) {
    const buildAddons = globalThis.__korvid_build_addons;
    const key = "package:" + name;
    const path = buildAddons !== null && buildAddons !== undefined ? buildAddons[key] : undefined;
    if (typeof path !== "string") {
      throw new Error("korvid: no admitted .node addon exists for package `" + name + "`");
    }
    const holder = {};
    const holders = (globalThis.__korvid_addon_holders ??= Object.create(null));
    holders[path] = holder;
    return holder;
  }
  const loader = globalThis.__korvid?.napiLoadPackage;
  if (typeof loader !== "function") {
    throw new Error("korvid: Node-API addon loading is not available in this runner");
  }
  return loader(name);
}
