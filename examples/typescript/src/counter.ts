import type { Props } from "korvid";
import { div, rgb, useState } from "korvid";

export interface CounterProps extends Props {
  readonly label?: string;
}

export function Counter(props: CounterProps) {
  const [count, setCount] = useState(0);
  const label: string = props.label ?? "Count";
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .p(16)
    .child(`${label}: ${count}`)
    .child(
      div()
        .id("increment")
        .bg(rgb(0x4f46e5))
        .rounded(6)
        .px(12)
        .py(6)
        .cursorPointer()
        .child("Increment")
        .onClick(() => setCount((value: number): number => value + 1)),
    );
}
