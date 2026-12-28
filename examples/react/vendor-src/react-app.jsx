import React from "react";
import Reconciler from "react-reconciler";
import { createEntity, uniformList } from "korvid";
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

export const eventLog = [];

export function clearEventLog() {
  eventLog.length = 0;
}

export function BubblePanel() {
  return (
    <div
      id="bubble-parent"
      onClickCapture={(event) => eventLog.push("parent-capture:" + event.currentTarget.id)}
      onClick={(event) => eventLog.push("parent-bubble:" + event.currentTarget.id)}
      style={{ flex: true, flexCol: true, p: 8 }}
    >
      <div
        id="bubble-child"
        onClickCapture={(event) => eventLog.push("child-capture:" + event.currentTarget.id)}
        onClick={(event) => eventLog.push("child-bubble:" + event.currentTarget.id)}
        style={{ p: 4 }}
      >
        <text>bubble</text>
      </div>
    </div>
  );
}

export const stopState = { prevented: false, parentCalled: false };

export function resetStopState() {
  stopState.prevented = false;
  stopState.parentCalled = false;
}

export function StopPanel() {
  return (
    <div
      id="stop-parent"
      onClick={() => {
        stopState.parentCalled = true;
      }}
      style={{ flex: true }}
    >
      <div
        id="stop-child"
        onClick={(event) => {
          event.preventDefault();
          event.stopPropagation();
          stopState.prevented = event.defaultPrevented;
        }}
        style={{ p: 4 }}
      >
        <text>stop</text>
      </div>
    </div>
  );
}

export const hoverLog = [];

export function clearHoverLog() {
  hoverLog.length = 0;
}

export function HoverPanel() {
  return (
    <div
      id="hover-target"
      onMouseEnter={() => hoverLog.push("enter")}
      onMouseLeave={() => hoverLog.push("leave")}
      style={{ w: 20, h: 20, flex: true }}
    >
      <text>hover</text>
    </div>
  );
}

export const keyLog = [];

export function clearKeyLog() {
  keyLog.length = 0;
}

export function KeyPanel() {
  return (
    <div
      id="key-target"
      focusable={true}
      onKeyDown={(event) =>
        keyLog.push("down:" + event.key + ":" + event.shiftKey + ":" + event.ctrlKey)
      }
      onKeyUp={(event) => keyLog.push("up:" + event.key)}
      style={{ flex: true }}
    >
      <text>keys</text>
    </div>
  );
}

export const focusLog = [];

export function clearFocusLog() {
  focusLog.length = 0;
}

export function FocusPanel() {
  return (
    <div
      id="focus-parent"
      onFocus={() => focusLog.push("parent-focus")}
      onBlur={() => focusLog.push("parent-blur")}
      style={{ flex: true }}
    >
      <div
        id="focus-child"
        onFocus={() => focusLog.push("child-focus")}
        onBlur={() => focusLog.push("child-blur")}
        style={{ p: 4 }}
      >
        <text>focus</text>
      </div>
    </div>
  );
}

export const inputLog = { changes: 0, submits: 0, lastType: null };

export function resetInputLog() {
  inputLog.changes = 0;
  inputLog.submits = 0;
  inputLog.lastType = null;
}

export function InputPanel() {
  const [value, setValue] = React.useState("hello");
  const [submitted, setSubmitted] = React.useState(0);
  return (
    <div id="input-panel" style={{ flex: true, flexCol: true }}>
      <input
        id="name-input"
        value={value}
        placeholder="name"
        onChange={(event) => {
          inputLog.changes += 1;
          inputLog.lastType = event.type;
          setValue(event.value);
        }}
        onSubmit={() => {
          inputLog.submits += 1;
          setSubmitted((count) => count + 1);
        }}
      />
      <input
        id="disabled-input"
        disabled={true}
        value="locked"
        onChange={() => {
          inputLog.changes += 100;
        }}
      />
      <text id="input-echo">value:{value}</text>
      <text id="submit-echo">submits:{submitted}</text>
    </div>
  );
}

export function A11yPanel() {
  return (
    <div
      id="a11y-tab"
      role="tab"
      aria-label="Details"
      aria-selected={true}
      aria-expanded="false"
      aria-description="Opens details"
      aria-level={2}
      aria-posinset={1}
      aria-setsize={3}
      aria-rowcount={4}
      aria-colcount={5}
      aria-orientation="horizontal"
      style={{ flex: true }}
    >
      <text>a11y</text>
    </div>
  );
}

export function A11yRange() {
  return (
    <div
      id="a11y-range"
      role="slider"
      aria-valuenow={7}
      aria-valuemin="0"
      aria-valuemax={10}
      aria-valuetext="seven"
      aria-checked="mixed"
      style={{ flex: true }}
    >
      <text>range</text>
    </div>
  );
}

let suspensePromise = null;
let resolveSuspensePromise = null;
let suspenseBlocked = false;
let suspendSuspense = null;
let retrySuspense = null;

function currentSuspensePromise() {
  if (suspensePromise === null) {
    suspensePromise = new Promise((resolve) => {
      resolveSuspensePromise = resolve;
    });
  }
  return suspensePromise;
}

function SuspenseContent() {
  if (suspenseBlocked) {
    React.use(currentSuspensePromise());
  }
  return (
    <div id="suspense-content" style={{ flex: true, flexCol: true, p: 8 }}>
      <text>Loaded content</text>
    </div>
  );
}

export function SuspensePanel() {
  const [blocked, setBlocked] = React.useState(false);
  const [, setTick] = React.useState(0);
  suspenseBlocked = blocked;
  suspendSuspense = () => setBlocked(true);
  retrySuspense = () => setTick((tick) => tick + 1);
  return (
    <React.Suspense fallback={<text id="suspense-fallback">Loading...</text>}>
      <div id="suspense-shell" style={{ flex: true, flexCol: true }}>
        <SuspenseContent />
      </div>
    </React.Suspense>
  );
}

export function suspendEverything() {
  if (suspendSuspense !== null) {
    suspendSuspense();
  }
}

export function resolveSuspense() {
  if (resolveSuspensePromise !== null) {
    const resolve = resolveSuspensePromise;
    resolveSuspensePromise = null;
    resolve("ready");
  }
}

export function retrySuspendedSuspense() {
  if (retrySuspense !== null) {
    retrySuspense();
  }
}

export const measured = {
  rect: null,
  measureArgs: null,
  inWindowArgs: null,
};

export function MeasurePanel() {
  const ref = React.useRef(null);
  React.useEffect(() => {
    const node = ref.current;
    if (node === null) {
      return;
    }
    measured.rect = node.getBoundingClientRect();
    node.measure((x, y, width, height, pageX, pageY) => {
      measured.measureArgs = [x, y, width, height, pageX, pageY];
    });
    node.measureInWindow((x, y, width, height) => {
      measured.inWindowArgs = [x, y, width, height];
    });
  }, []);
  return (
    <div id="measure-root" style={{ flex: true, flexCol: true }}>
      <div id="measure-target" ref={ref} style={{ w: 40, h: 20 }} />
      <text>measure</text>
    </div>
  );
}

export const portalLog = [];

export function clearPortalLog() {
  portalLog.length = 0;
}

let setPortalOpen = null;

export function PortalPanel() {
  const hostRef = React.useRef(null);
  const [open, setOpen] = React.useState(false);
  setPortalOpen = () => setOpen(true);
  return (
    <div id="portal-host" style={{ flex: true, flexCol: true, p: 8 }}>
      <text>portal host</text>
      <div id="portal-target" ref={hostRef} style={{ absolute: true, inset: 0 }} />
      {open && hostRef.current !== null
        ? react.createPortal(
            <div id="portal-content" style={{ flex: true, flexCol: true, p: 8 }}>
              <text>Inside portal</text>
              <div id="portal-button" onClick={() => portalLog.push("clicked")}>
                <text>Portal click</text>
              </div>
            </div>,
            hostRef.current,
          )
        : null}
    </div>
  );
}

export function showPortal() {
  if (setPortalOpen !== null) {
    setPortalOpen();
  }
}

export const reactListLog = [];

export function clearReactListLog() {
  reactListLog.length = 0;
}

function ReactListRow({ index, onPick }) {
  const [clicks, setClicks] = React.useState(0);
  return (
    <div
      id={"react-row-" + index}
      style={{ h: 20, w: 200 }}
      onClick={() => {
        setClicks((n) => n + 1);
        reactListLog.push(index + ":" + clicks);
        onPick(index);
      }}
    >
      <text>
        row {index} clicks {clicks}
      </text>
    </div>
  );
}

export function ReactListPanel() {
  const [picked, setPicked] = React.useState("none");
  return (
    <div id="react-list-panel" style={{ flex: true, flexCol: true, w: 400, h: 300 }}>
      <uniformList
        id="react-rows"
        style={{ w: 200, h: 100 }}
        count={1000}
        renderItem={(index) => (
          <ReactListRow index={index} onPick={(p) => setPicked("picked " + p)} />
        )}
      />
      <text id="react-list-pick">picked:{picked}</text>
    </div>
  );
}

export const persistentStore = createEntity({ count: 0 }, { key: "react-example-counter" });

export function resetPersistent() {
  persistentStore.set({ count: 0 });
}

export function bumpPersistent() {
  persistentStore.set((current) => ({ count: current.count + 1 }));
}

export function PersistentPanel() {
  const value = React.useSyncExternalStore(
    (listener) => persistentStore.subscribe(listener),
    () => persistentStore.get(),
  );
  return (
    <div id="persistent-panel" style={{ flex: true, flexCol: true }}>
      <text id="persistent-count">persistent:{value.count}</text>
      <div id="persistent-inc" onClick={() => bumpPersistent()}>
        <text>increment</text>
      </div>
    </div>
  );
}

export const titleElement = <Title />;
export const counterElement = <Counter />;
export const listElement = <KeyedList />;
export const effectElement = <EffectPanel />;
export const bubbleElement = <BubblePanel />;
export const stopElement = <StopPanel />;
export const hoverElement = <HoverPanel />;
export const keyElement = <KeyPanel />;
export const focusElement = <FocusPanel />;
export const inputElement = <InputPanel />;
export const a11yElement = <A11yPanel />;
export const a11yRangeElement = <A11yRange />;
export const suspenseElement = <SuspensePanel />;
export const measureElement = <MeasurePanel />;
export const portalElement = <PortalPanel />;
export const reactListElement = <ReactListPanel />;
export const persistentElement = <PersistentPanel />;

export const classNameElement = <div id="bad-class" className="x" />;
export const unknownEventElement = <div id="bad-event" onFoo={() => {}} />;
export const unknownAriaElement = <div id="bad-aria" aria-wat={true} />;
export const nonFunctionEventElement = <div id="bad-handler" onClick={42} />;
export const disabledDivElement = <div id="bad-disabled" disabled={true} />;
