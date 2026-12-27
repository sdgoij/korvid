import { div, h, rgb, uniformList, useState } from "korvid";

const ROWS = 5000;

export function Row(props) {
  const [clicks, setClicks] = useState(0);
  return div()
    .id("row-" + props.index)
    .h(24)
    .px(8)
    .flexRow()
    .itemsCenter()
    .role("listitem")
    .ariaLabel("Row " + props.index)
    .ariaSelected(props.selected)
    .child("Row " + props.index + " quality " + props.quality + " clicks " + clicks)
    .onClick(() => {
      if (props.onSelect) {
        props.onSelect(props.index);
      }
      setClicks((n) => n + 1);
    });
}

export function RowList() {
  const [selected, setSelected] = useState(-1);
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .p(12)
    .size(420, 300)
    .bg(rgb(0x111827))
    .textColor(rgb(0xf9fafb))
    .child("Selected: " + (selected === -1 ? "none" : selected))
    .child(
      uniformList()
        .id("rows")
        .h(220)
        .w(396)
        .bg(rgb(0x1f2937))
        .rounded(6)
        .role("list")
        .ariaLabel("Quality rows")
        .count(ROWS)
        .renderItem((index) =>
          h(Row, {
            index,
            quality: (index * 37) % 100,
            selected: index === selected,
            onSelect: setSelected,
          }),
        ),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Korvid list", width: 420, height: 300 }, RowList);
}
