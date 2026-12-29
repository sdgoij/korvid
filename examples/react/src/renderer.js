import { Reconciler } from "react-reconciler";
import { createReactRenderer } from "korvid/react";

// The dev vendor module installs the Fast Refresh runtime on globalThis before
// this module evaluates; the production vendor leaves it absent.
export const react = createReactRenderer(Reconciler, {
  fastRefresh: globalThis.__korvid_fast_refresh,
});
