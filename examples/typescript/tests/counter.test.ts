import { dispatch, expect, render, test } from "korvid/test";
import { Counter } from "../src/counter";

test("typed counter renders its initial state and label", () => {
  const view = render(Counter, { label: "Clicks" });
  expect(view.text()).toContain("Clicks: 0");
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
  const next = view.find("increment");
  if (next === null) {
    throw new Error("the Counter component lost its increment button");
  }
  dispatch(next, "click");
  expect(view.text()).toContain("Count: 2");
});
