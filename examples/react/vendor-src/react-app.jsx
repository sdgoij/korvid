import React from "react";
import Reconciler from "react-reconciler";
import { createReactRenderer } from "korvid/react";

export const react = createReactRenderer(Reconciler);

export function Title() {
  return (
    <div id="title" style={{ flex: true, flexCol: true, p: 16, gap: 8 }}>
      <text style={{ textSize: 20, bold: true }}>React on Korvid</text>
      <text>Rendered through the built-in korvid/react adapter</text>
    </div>
  );
}

let bumpCounter = null;

export function Counter() {
  const [count, setCount] = React.useState(0);
  bumpCounter = () => setCount((value) => value + 1);
  return (
    <div id="counter" style={{ flex: true, flexCol: true, p: 16, gap: 4 }}>
      <text>Count: {count}</text>
    </div>
  );
}

export function bump() {
  if (bumpCounter !== null) {
    bumpCounter();
  }
}

let reorderList = null;

export function KeyedList() {
  const [items, setItems] = React.useState(["alpha", "beta", "gamma"]);
  reorderList = () => setItems((current) => [current[2], current[0], current[1]]);
  return (
    <div id="list" style={{ flex: true, flexCol: true, p: 8, gap: 4 }}>
      {items.map((item) => (
        <div key={item} id={"item-" + item} style={{ p: 4 }}>
          {item}
        </div>
      ))}
    </div>
  );
}

export function reorder() {
  if (reorderList !== null) {
    reorderList();
  }
}

export const effectLog = [];

export function EffectPanel() {
  React.useEffect(() => {
    effectLog.push("mounted");
    return () => {
      effectLog.push("cleanup");
    };
  }, []);
  return (
    <div id="effect" style={{ flex: true, flexCol: true, p: 8 }}>
      <text>effects</text>
    </div>
  );
}

export const titleElement = <Title />;
export const counterElement = <Counter />;
export const listElement = <KeyedList />;
export const effectElement = <EffectPanel />;
