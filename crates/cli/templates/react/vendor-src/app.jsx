import React from "react";
import Reconciler from "react-reconciler";
import { createReactRenderer } from "korvid/react";

export const react = createReactRenderer(Reconciler);

export function App() {
  const [count, setCount] = React.useState(0);
  return (
    <div id="app" style={{ flex: true, flexCol: true, p: 16, gap: 8 }}>
      <text id="count" style={{ textSize: 20, bold: true }}>
        Count: {count}
      </text>
      <div
        id="increment"
        style={{ bg: { r: 0.31, g: 0.27, b: 0.9, a: 1 }, rounded: 6, px: 12, py: 6 }}
        onClick={() => setCount((n) => n + 1)}
      >
        <text>Increment</text>
      </div>
    </div>
  );
}

export const appElement = <App />;
