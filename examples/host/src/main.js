import { div, rgb, useState } from "korvid";
import { host_pid } from "host_info";

function HostDemo() {
  const [count, setCount] = useState(0);
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .p(16)
    .size(380, 260)
    .bg(rgb(0x111827))
    .textColor(rgb(0xf9fafb))
    .child("platform: " + host_platform())
    .child("arch: " + host_arch())
    .child("pid: " + host_pid())
    .child("hook: " + host_launch_note)
    .child(
      div()
        .id("increment")
        .px(12)
        .py(6)
        .rounded(6)
        .bg(rgb(0x4f46e5))
        .cursorPointer()
        .child("Clicks: " + count)
        .onClick(() => setCount((n) => n + 1)),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Korvid host demo", width: 380, height: 260 }, HostDemo);
}
