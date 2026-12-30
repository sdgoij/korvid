import { assets, canvas, div, hFlex, img, path, rgb, svg, text, useState } from "korvid";

function AssetBoard() {
  const [clicks, setClicks] = useState(0);
  const message = assets.readText("assets/message.txt");
  return div()
    .flex()
    .flexCol()
    .gap(12)
    .p(16)
    .size(480, 360)
    .bg(rgb(0x111827))
    .textColor(rgb(0xf9fafb))
    .child(text("Korvid assets example"))
    .child(
      hFlex()
        .gap(12)
        .itemsCenter()
        .child(img("assets/logo.png").size(64, 64).rounded(8).objectFit("contain"))
        .child(svg("assets/icon.svg").size(48, 48).textColor(rgb(0x60a5fa)))
        .child(svg("icons/search.svg").size(24, 24).textColor(rgb(0xf9fafb)))
        .child(text(message)),
    )
    .child(
      canvas({
        paint(bounds, painter) {
          const bar = 40 + (clicks % 5) * 60;
          painter.paintRect(
            { origin: { x: bounds.origin.x, y: bounds.origin.y }, size: { width: bar, height: 16 } },
            { background: rgb(0x4f46e5), cornerRadii: 8 },
          );
          painter.paintPath(
            bounds,
            path()
              .moveTo(8, 40)
              .lineTo(40, 22)
              .lineTo(72, 40)
              .close()
              .build(),
            rgb(0x34d399),
          );
        },
      }).size(400, 56),
    )
    .child(
      div()
        .id("toggle")
        .px(12)
        .py(6)
        .rounded(6)
        .bg(rgb(0x4f46e5))
        .cursorPointer()
        .child("Clicks: " + clicks)
        .onClick(() => setClicks((n) => n + 1)),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Korvid assets", width: 480, height: 360 }, AssetBoard);
}
