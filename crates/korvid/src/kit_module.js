// The built-in "korvid/kit" module: theme configuration and component
// builders for the gpui-kit layers (ADR 029). State is owned by the host (it
// survives dev realm reloads); this module caches the effective theme and
// notifies local listeners.
//
// Module evaluation stays host-free (ADR 017): the bridge is only touched by
// the exported functions and the host notification callback.

import { kit } from "korvid";

export { kit };

const listeners = new Set();
let current = null;

function bridge() {
  const api = globalThis.__korvid;
  if (!api || typeof api.kitGetTheme !== "function" || typeof api.kitSetTheme !== "function") {
    throw new Error("korvid: the kit runtime is not installed");
  }
  return api;
}

function load() {
  if (current === null) {
    current = JSON.parse(bridge().kitGetTheme());
  }
  return current;
}

function clone(theme) {
  return JSON.parse(JSON.stringify(theme));
}

function notify() {
  for (const listener of Array.from(listeners)) {
    try {
      listener(clone(current));
    } catch (error) {
      console.error("korvid/kit onThemeChange listener failed:", error);
    }
  }
}

export function setTheme(input) {
  if (input === null || typeof input !== "object" || Array.isArray(input)) {
    throw new TypeError("korvid/kit setTheme expects an object");
  }
  const json = bridge().kitSetTheme(JSON.stringify(input));
  current = JSON.parse(json);
  notify();
  return clone(current);
}

export function getTheme() {
  return clone(load());
}

export function onThemeChange(listener) {
  if (typeof listener !== "function") {
    throw new TypeError("korvid/kit onThemeChange expects a function");
  }
  load();
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

// Called by the host when the platform appearance changes while the theme
// mode is "system".
globalThis.__korvid_kit_notify = (json) => {
  current = JSON.parse(json);
  notify();
};
