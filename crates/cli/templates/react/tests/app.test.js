import { dispatch, expect, render, test } from "korvid/test";
import { appElement, react } from "../src/app.jsx";

test("react app renders and updates on click", () => {
  const view = render(react.component(appElement));
  expect(view.text()).toContain("Count: 0");
  dispatch(view.find("increment"), "click");
  expect(view.find("count").text).toBe("Count: 1");
});

test("react refresh runtime is wired", () => {
  expect(typeof globalThis.__korvid_fast_refresh).toBe("object");
  expect(typeof globalThis.__korvid_fast_refresh.performReactRefresh).toBe("function");
  expect(typeof globalThis.$RefreshSig$).toBe("function");
});
