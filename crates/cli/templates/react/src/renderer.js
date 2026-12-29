import RefreshRuntime from "korvid-refresh";
import Reconciler from "react-reconciler";
import { createReactRenderer } from "korvid/react";

let fastRefresh = null;
if (RefreshRuntime !== null && RefreshRuntime !== undefined) {
  if (typeof globalThis.__korvid_hot_stable === "function") {
    globalThis.__korvid_hot_stable("src/renderer.js");
  }
  if (typeof RefreshRuntime.injectIntoGlobalHook === "function") {
    RefreshRuntime.injectIntoGlobalHook(globalThis);
    globalThis.__korvid_fast_refresh_injected = RefreshRuntime;
  }
  globalThis.__korvid_fast_refresh = RefreshRuntime;
  if (typeof RefreshRuntime.createSignatureFunctionForTransform === "function") {
    globalThis.$RefreshSig$ = RefreshRuntime.createSignatureFunctionForTransform;
  }
  fastRefresh = RefreshRuntime;
}

export const react = createReactRenderer(Reconciler, { fastRefresh });
