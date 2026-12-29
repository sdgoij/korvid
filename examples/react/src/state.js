import { createEntity } from "korvid";

export const counterActions = { bump: null };

export function bump() {
  if (counterActions.bump !== null) {
    counterActions.bump();
  }
}

export const listActions = { reorder: null };

export function reorder() {
  if (listActions.reorder !== null) {
    listActions.reorder();
  }
}

export const effectLog = [];

export const eventLog = [];

export function clearEventLog() {
  eventLog.length = 0;
}

export const stopState = { prevented: false, parentCalled: false };

export function resetStopState() {
  stopState.prevented = false;
  stopState.parentCalled = false;
}

export const hoverLog = [];

export function clearHoverLog() {
  hoverLog.length = 0;
}

export const keyLog = [];

export function clearKeyLog() {
  keyLog.length = 0;
}

export const focusLog = [];

export function clearFocusLog() {
  focusLog.length = 0;
}

export const inputLog = { changes: 0, submits: 0, lastType: null };

export function resetInputLog() {
  inputLog.changes = 0;
  inputLog.submits = 0;
  inputLog.lastType = null;
}

let suspensePromise = null;
let resolveSuspensePromise = null;

export const suspenseState = {
  blocked: false,
  suspend: null,
  retry: null,
};

export function currentSuspensePromise() {
  if (suspensePromise === null) {
    suspensePromise = new Promise((resolve) => {
      resolveSuspensePromise = resolve;
    });
  }
  return suspensePromise;
}

export function suspendEverything() {
  if (suspenseState.suspend !== null) {
    suspenseState.suspend();
  }
}

export function resolveSuspense() {
  if (resolveSuspensePromise !== null) {
    const resolve = resolveSuspensePromise;
    resolveSuspensePromise = null;
    resolve("ready");
  }
}

export function retrySuspendedSuspense() {
  if (suspenseState.retry !== null) {
    suspenseState.retry();
  }
}

export const measured = {
  rect: null,
  measureArgs: null,
  inWindowArgs: null,
};

export const portalLog = [];

export function clearPortalLog() {
  portalLog.length = 0;
}

export const portalActions = { open: null };

export function showPortal() {
  if (portalActions.open !== null) {
    portalActions.open();
  }
}

export const reactListLog = [];

export function clearReactListLog() {
  reactListLog.length = 0;
}

export const persistentStore = createEntity({ count: 0 }, { key: "react-example-counter" });

export function resetPersistent() {
  persistentStore.set({ count: 0 });
}

export function bumpPersistent() {
  persistentStore.set((current) => ({ count: current.count + 1 }));
}
