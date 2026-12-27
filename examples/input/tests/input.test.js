import { dispatch, expect, render, test } from "korvid/test";
import { NameForm } from "../src/main.js";

test("renders the initial greeting and field props", () => {
  const view = render(NameForm);
  expect(view.text()).toContain("Hello stranger");
  expect(view.text()).toContain("submitted=(nothing)");
  const field = view.find("name");
  expect(field).not.toBeNull();
  expect(field.type).toBe("input");
  expect(field.props.placeholder).toBe("Your name");
  expect(field.props.value).toBe("");
});

test("input and submit events update the form", () => {
  const view = render(NameForm);
  const field = view.find("name");
  dispatch(field, "input", { value: "Ada", selection: { start: 3, end: 3 } });
  expect(view.text()).toContain("Hello Ada");
  dispatch(view.find("name"), "submit", { value: "Ada", selection: { start: 3, end: 3 } });
  expect(view.text()).toContain("submitted=Ada");
});
