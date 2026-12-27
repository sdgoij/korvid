import { div, useEffect, useState } from "korvid";
import { dispatch, expect, render, test } from "korvid/test";
import { Counter } from "../src/main.js";

test("counter renders its initial state and label", () => {
  const view = render(Counter);
  expect(view.text()).toContain("Count: 0");
  const increment = view.find("increment");
  expect(increment).not.toBeNull();
  if (increment !== null) {
    expect(increment.text).toBe("Increment");
  }
});

test("clicking increment updates the count", () => {
  const view = render(Counter);
  const increment = view.find("increment");
  if (increment === null) {
    throw new Error("the Counter component has no increment button");
  }
  dispatch(increment, "click");
  expect(view.text()).toContain("Count: 1");
  dispatch(view.find("increment"), "click");
  expect(view.text()).toContain("Count: 2");
});

function Ready() {
  const [ready, setReady] = useState(false);
  useEffect(() => {
    setReady(true);
  }, []);
  return div()
    .id("ready")
    .child(ready ? "ready" : "loading");
}

test("render settles effects before assertions", () => {
  const view = render(Ready);
  const ready = view.find("ready");
  expect(ready).not.toBeNull();
  if (ready !== null) {
    expect(ready.text).toBe("ready");
  }
});
