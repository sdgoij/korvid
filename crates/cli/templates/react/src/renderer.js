import Reconciler from "react-reconciler";
import { createReactRenderer } from "korvid/react";

// Fast Refresh is used when a runtime installs itself on globalThis; the npm
// React packages do not ship one, so component hot updates fall back to a
// realm reload until a react-refresh runtime is wired.
export const react = createReactRenderer(Reconciler, {
  fastRefresh: globalThis.__korvid_fast_refresh,
});
