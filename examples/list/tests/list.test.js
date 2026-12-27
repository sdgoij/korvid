import { dispatch, expect, render, test } from "korvid/test";
import { Row, RowList } from "../src/main.js";

test("the list descriptor carries count, renderItem and accessibility", () => {
  const view = render(RowList);
  expect(view.text()).toContain("Selected: none");
  const list = view.find("rows");
  expect(list).not.toBeNull();
  expect(list.type).toBe("uniformList");
  expect(list.props.count).toBe(5000);
  expect(typeof list.props.renderItem).toBe("number");
  expect(list.accessibility.role).toBe("list");
  expect(list.accessibility.label).toBe("Quality rows");
});

test("a row renders its label, accessibility and click state", () => {
  const picked = [];
  const view = render(Row, {
    index: 3,
    quality: 11,
    selected: true,
    onSelect: (index) => picked.push(index),
  });
  expect(view.text()).toBe("Row 3 quality 11 clicks 0");
  const row = view.find("row-3");
  expect(row).not.toBeNull();
  expect(row.accessibility.role).toBe("listitem");
  expect(row.accessibility.selected).toBe(true);
  dispatch(row, "click");
  expect(view.text()).toBe("Row 3 quality 11 clicks 1");
  expect(picked).toEqual([3]);
});
