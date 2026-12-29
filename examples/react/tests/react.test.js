import { dispatch, expect, render, test } from "korvid/test";
import {
  a11yElement,
  a11yRangeElement,
  bubbleElement,
  bump,
  classNameElement,
  clearEventLog,
  clearPortalLog,
  clearFocusLog,
  clearHoverLog,
  clearKeyLog,
  counterElement,
  disabledDivElement,
  effectElement,
  effectLog,
  eventLog,
  focusElement,
  focusLog,
  hoverElement,
  hoverLog,
  inputElement,
  inputLog,
  keyElement,
  keyLog,
  listElement,
  measureElement,
  measured,
  bumpPersistent,
  persistentElement,
  resetPersistent,
  nonFunctionEventElement,
  portalElement,
  portalLog,
  react,
  reactListElement,
  reorder,
  showPortal,
  resetInputLog,
  resetStopState,
  stopElement,
  resolveSuspense,
  retrySuspendedSuspense,
  stopState,
  suspenseElement,
  suspendEverything,
  titleElement,
  unknownAriaElement,
  unknownEventElement,
} from "../src/app.jsx";

test("react refresh runtime is wired", () => {
  expect(typeof globalThis.__korvid_fast_refresh).toBe("object");
  expect(typeof globalThis.__korvid_fast_refresh.performReactRefresh).toBe("function");
  expect(typeof globalThis.$RefreshSig$).toBe("function");
});

test("react mounts a component tree through the adapter", () => {
  const view = render(react.component(titleElement));
  expect(view.text()).toContain("React on Korvid");
  const title = view.find("title");
  expect(title).not.toBeNull();
  if (title !== null) {
    expect(title.text).toContain("Rendered through the built-in korvid/react adapter");
  }
});

test("react flushes sync state updates through the reconciler", () => {
  const view = render(react.component(counterElement));
  expect(view.text()).toContain("Count: 0");
  react.flushSync(() => {
    bump();
  });
  expect(view.text()).toContain("Count: 1");
  react.flushSync(() => {
    bump();
  });
  expect(view.text()).toContain("Count: 2");
});

test("react keeps keyed children in order across reorders", () => {
  const view = render(react.component(listElement));
  const order = () =>
    view
      .root()
      .children.map((child) => child.id)
      .join(",");
  expect(order()).toBe("item-alpha,item-beta,item-gamma");
  react.flushSync(() => {
    reorder();
  });
  expect(order()).toBe("item-gamma,item-alpha,item-beta");
});

test("react runs effects after commit", () => {
  effectLog.length = 0;
  const view = render(react.component(effectElement));
  expect(effectLog).toEqual(["mounted"]);
  expect(view.text()).toBe("effects");
});

test("react dispatches click capture and bubble in order", () => {
  clearEventLog();
  const view = render(react.component(bubbleElement));
  const child = view.find("bubble-child");
  expect(child).not.toBeNull();
  dispatch(child, "click");
  expect(eventLog).toEqual([
    "parent-capture:bubble-parent",
    "child-capture:bubble-child",
    "child-bubble:bubble-child",
    "parent-bubble:bubble-parent",
  ]);
});

test("react stops propagation and tracks preventDefault", () => {
  resetStopState();
  const view = render(react.component(stopElement));
  dispatch(view.find("stop-child"), "click");
  expect(stopState.prevented).toBe(true);
  expect(stopState.parentCalled).toBe(false);
});

test("react maps mouse enter and leave to hover events", () => {
  clearHoverLog();
  const view = render(react.component(hoverElement));
  const target = view.find("hover-target");
  dispatch(target, "hover", true);
  dispatch(target, "hover", false);
  expect(hoverLog).toEqual(["enter", "leave"]);
});

test("react forwards keyboard events with modifier flags", () => {
  clearKeyLog();
  const view = render(react.component(keyElement));
  const target = view.find("key-target");
  dispatch(target, "keyDown", {
    key: "A",
    modifiers: { alt: false, control: true, shift: true, platform: false, function: false },
    isHeld: false,
    character: "A",
  });
  dispatch(target, "keyUp", {
    key: "A",
    modifiers: { alt: false, control: false, shift: false, platform: false, function: false },
  });
  expect(keyLog).toEqual(["down:A:true:true", "up:A"]);
});

test("react focus and blur events bubble to ancestors", () => {
  clearFocusLog();
  const view = render(react.component(focusElement));
  const child = view.find("focus-child");
  expect(child.focusable).toBeDefined();
  dispatch(child, "focus");
  dispatch(child, "blur");
  expect(focusLog).toEqual(["child-focus", "parent-focus", "child-blur", "parent-blur"]);
});

test("react wires input value, change and submit events", () => {
  resetInputLog();
  const view = render(react.component(inputElement));
  const input = view.find("name-input");
  expect(input.props.value).toBe("hello");
  dispatch(input, "input", { value: "typed", selection: { start: 5, end: 5 } });
  expect(inputLog.changes).toBe(1);
  expect(inputLog.lastType).toBe("change");
  expect(view.find("input-echo").text).toBe("value:typed");
  expect(view.find("name-input").props.value).toBe("typed");
  dispatch(view.find("name-input"), "submit", { value: "typed", selection: { start: 5, end: 5 } });
  expect(inputLog.submits).toBe(1);
  expect(view.find("submit-echo").text).toBe("submits:1");
  const disabled = view.find("disabled-input");
  expect(Object.keys(disabled.events)).toEqual([]);
  expect(disabled.props.disabled).toBe(true);
  expect(disabled.focusable).toBeUndefined();
});

test("react maps aria props to Korvid accessibility descriptors", () => {
  const view = render(react.component(a11yElement));
  const tab = view.find("a11y-tab");
  expect(tab.accessibility).toEqual({
    role: "tab",
    label: "Details",
    selected: true,
    expanded: false,
    description: "Opens details",
    level: 2,
    positionInSet: 1,
    sizeOfSet: 3,
    rowCount: 4,
    columnCount: 5,
    orientation: "horizontal",
  });
  const rangeView = render(react.component(a11yRangeElement));
  const range = rangeView.find("a11y-range");
  expect(range.accessibility).toEqual({
    role: "slider",
    toggled: "mixed",
    value: "seven",
    numericValue: 7,
    minNumericValue: 0,
    maxNumericValue: 10,
  });
});

test("react suspense hides and restores the content tree", async () => {
  const view = render(react.component(suspenseElement));
  expect(view.find("suspense-content")).not.toBeNull();
  expect(view.find("suspense-shell").style.hidden).toBeUndefined();
  react.flushSync(() => {
    suspendEverything();
  });
  expect(view.text()).toContain("Loading...");
  const hiddenShell = view.find("suspense-shell");
  expect(hiddenShell).not.toBeNull();
  expect(hiddenShell.style.hidden).toBe(true);
  resolveSuspense();
  await Promise.resolve();
  await Promise.resolve();
  react.flushSync(() => {
    retrySuspendedSuspense();
  });
  expect(view.text()).toContain("Loaded content");
  expect(view.text()).not.toContain("Loading...");
  expect(view.find("suspense-content")).not.toBeNull();
  expect(view.find("suspense-shell").style.hidden).toBeUndefined();
});

test("react refs expose measurement methods", () => {
  measured.rect = null;
  measured.measureArgs = null;
  measured.inWindowArgs = null;
  const view = render(react.component(measureElement));
  expect(view.text()).toContain("measure");
  expect(measured.rect).toEqual({ x: 0, y: 0, left: 0, top: 0, width: 0, height: 0, right: 0, bottom: 0 });
  expect(measured.measureArgs).toEqual([0, 0, 0, 0, 0, 0]);
  expect(measured.inWindowArgs).toEqual([0, 0, 0, 0]);
});

test("react portals render into host element containers", () => {
  clearPortalLog();
  const view = render(react.component(portalElement));
  expect(view.find("portal-target")).not.toBeNull();
  expect(view.find("portal-content")).toBeNull();
  react.flushSync(() => {
    showPortal();
  });
  expect(view.find("portal-content")).not.toBeNull();
  expect(view.text()).toContain("Inside portal");
  dispatch(view.find("portal-button"), "click");
  expect(portalLog).toEqual(["clicked"]);
  let message = null;
  try {
    react.createPortal(null, {});
  } catch (error) {
    message = error instanceof Error ? error.message : String(error);
  }
  expect(message).not.toBeNull();
  expect(message).toContain("Korvid host element");
});

test("react injects into an installed DevTools hook once", () => {
  const calls = [];
  globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__ = {
    supportsFiber: true,
    isDisabled: false,
    checkDCE: true,
    inject(internals) {
      calls.push({
        version: internals.version,
        rendererPackageName: internals.rendererPackageName,
        reconcilerVersion: internals.reconcilerVersion,
        hasDispatcher: internals.currentDispatcherRef !== null && typeof internals.currentDispatcherRef === "object",
      });
      return 1;
    },
  };
  expect(react.injectIntoDevTools()).toBe(true);
  expect(calls.length).toBe(1);
  expect(calls[0].rendererPackageName).toBe("korvid/react");
  expect(calls[0].reconcilerVersion).toBe("19.3.0");
  expect(calls[0].hasDispatcher).toBe(true);
  expect(react.injectIntoDevTools()).toBe(true);
  expect(calls.length).toBe(1);
  delete globalThis.__REACT_DEVTOOLS_GLOBAL_HOOK__;
});

test("react app state lives in a keyed entity with useSyncExternalStore", () => {
  resetPersistent();
  const first = render(react.component(persistentElement));
  expect(first.text()).toContain("persistent:0");
  react.flushSync(() => {
    bumpPersistent();
  });
  expect(first.text()).toContain("persistent:1");
  const second = render(react.component(persistentElement));
  expect(second.text()).toContain("persistent:1");
  const snapshot = JSON.parse(globalThis.__korvid_hot_export());
  expect(Object.prototype.hasOwnProperty.call(snapshot.entities, "react-example-counter")).toBe(true);
});

test("react exposes uniformList descriptors", () => {
  const view = render(react.component(reactListElement));
  const list = view.find("react-rows");
  expect(list).not.toBeNull();
  expect(list.type).toBe("uniformList");
  expect(list.props.count).toBe(1000);
  expect(typeof list.props.renderItem).toBe("number");
  expect(list.style.h).toBe(100);
});

test("react rejects unsupported props with explicit errors", () => {
  const cases = [
    [classNameElement, "className is not supported"],
    [unknownEventElement, "React event prop `onFoo` is not supported"],
    [unknownAriaElement, "accessibility prop `aria-wat` is not supported"],
    [nonFunctionEventElement, "onClick at"],
    [disabledDivElement, "only supported on <input>"],
  ];
  for (const [element, expected] of cases) {
    let message = null;
    try {
      render(react.component(element));
    } catch (error) {
      message = error instanceof Error ? error.message : String(error);
    }
    expect(message).not.toBeNull();
    expect(message).toContain(expected);
  }
});
