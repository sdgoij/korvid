import { dispatch, expect, render, test } from "korvid/test";
import { KitGallery } from "../src/main.js";

test("the gallery renders chart, table, tree and editor descriptors", () => {
  const view = render(KitGallery);
  expect(view.text()).toContain("selected=main;toggled=none;editor=");

  const chart = view.find("chart");
  expect(chart).not.toBeNull();
  expect(chart.type).toBe("kit");
  expect(chart.props.component).toBe("Chart");
  expect(chart.props.kind).toBe("bar");
  expect(chart.props.data.length).toBe(7);
  expect(chart.props.yAxis).toBe(true);

  const table = view.find("table");
  expect(table.props.component).toBe("Table");
  expect(table.props.columns.length).toBe(3);
  expect(table.props.rows.length).toBe(4);
  expect(table.props.caption).toBe("Tracked packages");

  const tree = view.find("tree");
  expect(tree.props.component).toBe("Tree");
  expect(tree.props.items.length).toBe(3);
  expect(tree.props.items[0].children.length).toBe(2);
  expect(tree.props.selected).toBe("main");

  const editor = view.find("editor");
  expect(editor.props.component).toBe("CodeEditor");
  expect(editor.props.language).toBe("javascript");
  expect(editor.props.lineNumbers).toBe(true);
  expect(editor.props.value).toContain("function greet");
});

test("tree selection, folder toggles and editor input update the status", () => {
  const view = render(KitGallery);
  dispatch(view.find("tree"), "select", { id: "app", ids: ["app"] });
  expect(view.text()).toContain("selected=app");
  expect(view.find("tree").props.selected).toBe("app");

  dispatch(view.find("tree"), "toggle", { id: "src", expanded: false });
  expect(view.text()).toContain("toggled=src:false");

  dispatch(view.find("editor"), "input", {
    value: "let x = 1;",
    selection: { start: 10, end: 10 },
  });
  expect(view.text()).toContain("editor=let x = 1;");
  expect(view.find("editor").props.value).toBe("let x = 1;");
});
