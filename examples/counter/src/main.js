import { div, rgb, useState } from "korvid";

export function Counter() {
  const [count, setCount] = useState(0);
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .p(16)
    .child(`Count: ${count}`)
    .child(
      div()
        .id("increment")
        .bg(rgb(0x4f46e5))
        .rounded(6)
        .px(12)
        .py(6)
        .cursorPointer()
        .child("Increment")
        .onClick(() => setCount((n) => n + 1)),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
}
