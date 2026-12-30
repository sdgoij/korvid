import { div, kit, rgb, useState } from "korvid";

const DOWNLOADS = [
  { label: "Mon", value: 12 },
  { label: "Tue", value: 18 },
  { label: "Wed", value: 15 },
  { label: "Thu", value: 24 },
  { label: "Fri", value: 21 },
  { label: "Sat", value: 9 },
  { label: "Sun", value: 11 },
];

const PACKAGES = [
  { name: "korvid", version: "0.1.0", stars: 1280 },
  { name: "slug", version: "0.9.3", stars: 940 },
  { name: "gpui-kit", version: "1.2.0", stars: 2130 },
  { name: "react", version: "19.3.1", stars: 238000 },
];

const PROJECT_TREE = [
  {
    id: "src",
    label: "src",
    expanded: true,
    children: [
      { id: "main", label: "main.js" },
      { id: "app", label: "app.js" },
    ],
  },
  { id: "tests", label: "tests", children: [{ id: "kit-test", label: "kit.test.js" }] },
  { id: "readme", label: "README.md" },
];

const INITIAL_SOURCE = 'function greet(name) {\n  return "Hello, " + name + "!";\n}';

export function KitGallery() {
  const [selected, setSelected] = useState("main");
  const [toggled, setToggled] = useState("none");
  const [source, setSource] = useState(INITIAL_SOURCE);
  return div()
    .flex()
    .flexCol()
    .gap(12)
    .p(16)
    .size(900, 640)
    .bg(rgb(0x0f172a))
    .textColor(rgb(0xe2e8f0))
    .child("Korvid kit gallery")
    .child(
      div()
        .flex()
        .flexRow()
        .gap(16)
        .child(
          div()
            .flex()
            .flexCol()
            .gap(12)
            .w(520)
            .child(
              kit("Chart", { kind: "bar", data: DOWNLOADS, yAxis: true })
                .id("chart")
                .h(180),
            )
            .child(
              kit("Table", {
                columns: [
                  { key: "name", label: "Package" },
                  { key: "version", label: "Version" },
                  { key: "stars", label: "Stars", align: "right" },
                ],
                rows: PACKAGES,
                caption: "Tracked packages",
              }).id("table"),
            ),
        )
        .child(
          div()
            .flex()
            .flexCol()
            .gap(12)
            .w(320)
            .child(
              kit("Tree", {
                items: PROJECT_TREE,
                selected,
              })
                .id("tree")
                .h(180)
                .onSelect((event) => setSelected(event.id === null ? "none" : event.id))
                .onToggle((event) => setToggled(event.id + ":" + event.expanded)),
            )
            .child(
              kit("CodeEditor", {
                value: source,
                language: "javascript",
                lineNumbers: true,
                placeholder: "Type code",
              })
                .id("editor")
                .w(320)
                .h(180)
                .onInput((event) => setSource(event.value)),
            ),
        ),
    )
    .child("selected=" + selected + ";toggled=" + toggled + ";editor=" + source);
}

export default async function main(app) {
  await app.openWindow({ title: "Korvid kit gallery", width: 900, height: 640 }, KitGallery);
}
