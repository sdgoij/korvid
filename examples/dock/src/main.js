import { div, kit, rgb, useState } from "korvid";

const INITIAL_LAYOUT = {
  center: {
    split: "horizontal",
    sizes: [200, null],
    children: [{ tabs: ["files"] }, { tabs: ["editor"] }],
  },
  bottom: { layout: { tabs: ["terminal"] }, size: 120, open: true },
};

export function DockDemo() {
  const [current, setCurrent] = useState("main.js");
  const [layoutNote, setLayoutNote] = useState("initial");
  const fileRow = (name) =>
    div()
      .id("file-" + name)
      .px(6)
      .py(2)
      .child((current === name ? "* " : "  ") + name)
      .onClick(() => setCurrent(name));
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .p(12)
    .size(720, 520)
    .bg(rgb(0x0f172a))
    .textColor(rgb(0xe2e8f0))
    .child("Korvid dock demo")
    .child(
      kit("Dock", {
        panels: [
          { id: "files", title: "Files" },
          { id: "editor", title: "Editor", closable: false },
          { id: "terminal", title: "Terminal" },
        ],
        layout: INITIAL_LAYOUT,
      })
        .id("dock")
        .size(696, 400)
        .child(
          div()
            .flex()
            .flexCol()
            .gap(4)
            .p(6)
            .child("Files")
            .child(fileRow("main.js"))
            .child(fileRow("app.js"))
            .child(fileRow("README.md")),
        )
        .child(div().p(6).child("Editing " + current))
        .child(div().p(6).child("No terminal output"))
        .onLayout((event) => {
          const bottom = event.layout.bottom;
          setLayoutNote(bottom === undefined ? "terminal-closed" : bottom.open ? "terminal-open" : "terminal-hidden");
        }),
    )
    .child("current=" + current + ";layout=" + layoutNote);
}

export default async function main(app) {
  await app.openWindow({ title: "Korvid dock demo", width: 720, height: 520 }, DockDemo);
}
