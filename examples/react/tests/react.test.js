import { expect, render, test } from "korvid/test";
import {
  bump,
  counterElement,
  effectElement,
  effectLog,
  listElement,
  react,
  reorder,
  titleElement,
} from "../src/vendor/react-app.js";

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
