import { div, input, rgb, useState } from "korvid";

export function NameForm() {
  const [name, setName] = useState("");
  const [submitted, setSubmitted] = useState("");
  return div()
    .flex()
    .flexCol()
    .gap(12)
    .p(16)
    .size(420, 280)
    .bg(rgb(0x111827))
    .textColor(rgb(0xf9fafb))
    .child(
      input()
        .id("name")
        .w(320)
        .px(10)
        .py(8)
        .rounded(6)
        .bg(rgb(0x1f2937))
        .border(1)
        .borderColor(rgb(0x374151))
        .placeholder("Your name")
        .value(name)
        .onInput((event) => setName(event.value))
        .onSubmit(() => setSubmitted(name)),
    )
    .child("Hello " + (name === "" ? "stranger" : name))
    .child("submitted=" + (submitted === "" ? "(nothing)" : submitted));
}

export default async function main(app) {
  await app.openWindow({ title: "Korvid input", width: 420, height: 280 }, NameForm);
}
