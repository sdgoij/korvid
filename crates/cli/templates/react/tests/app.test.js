import { dispatch, expect, render, test } from "korvid/test";
import { appElement, react } from "../src/vendor/app.js";

test("react app renders and updates on click", () => {
  const view = render(react.component(appElement));
  expect(view.text()).toContain("Count: 0");
  dispatch(view.find("increment"), "click");
  expect(view.find("count").text).toBe("Count: 1");
});
