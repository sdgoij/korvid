import { dispatch, expect, render, test } from "korvid/test";
import { DockDemo } from "../src/main.js";

test("the dock renders panels and their bodies in order", () => {
  const view = render(DockDemo);
  expect(view.text()).toContain("current=main.js;layout=initial");
  const dock = view.find("dock");
  expect(dock).not.toBeNull();
  expect(dock.type).toBe("kit");
  expect(dock.props.component).toBe("Dock");
  expect(dock.props.panels.length).toBe(3);
  expect(dock.props.panels[1].closable).toBe(false);
  expect(dock.props.layout.center.split).toBe("horizontal");
  expect(dock.props.layout.bottom.open).toBe(true);
  expect(dock.children.length).toBe(3);
});

test("panel content and layout events update app state", () => {
  const view = render(DockDemo);
  dispatch(view.find("file-app.js"), "click");
  expect(view.text()).toContain("current=app.js");

  dispatch(view.find("dock"), "layout", {
    layout: { center: { tabs: ["files", "editor"], active: 1 } },
  });
  expect(view.text()).toContain("layout=terminal-closed");

  dispatch(view.find("dock"), "layout", {
    layout: {
      center: { tabs: ["files", "editor"], active: 0 },
      bottom: { layout: { tabs: ["terminal"] }, size: 120, open: false },
    },
  });
  expect(view.text()).toContain("layout=terminal-hidden");
});
