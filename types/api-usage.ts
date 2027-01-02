// Type-check fixture for types/korvid.d.ts. Compiled by `just types`; never run.
import {
  App,
  Child,
  Color,
  Component,
  Context,
  Entity,
  EventContext,
  Input,
  InputEvent,
  Role,
  UniformList,
  Window,
  assets,
  auto,
  black,
  blue,
  canvas,
  createContext,
  createEntity,
  div,
  domView,
  h,
  hFlex,
  hsla,
  img,
  input,
  path,
  percent,
  px,
  relative,
  rem,
  rgb,
  rgba,
  svg,
  text,
  uniformList,
  useContext,
  useEffect,
  useMemo,
  useState,
  vFlex,
  white,
} from "korvid";
import { dispatch, expect, render, test } from "korvid/test";
import { getTheme, kit, onThemeChange, setTheme } from "korvid/kit";
import { Comment, Document, Element, Node, Text, document, domView as domRoot, setViewport, window } from "korvid/dom";
import type {
  CanvasRenderingContext2D,
  CanvasTextMetrics,
  ComputedStyle,
  DocumentFragment,
  DOMRect,
  DomEvent,
  HTMLCollection,
  MediaQueryList,
  MutationObserver,
  MutationObserverInit,
  MutationRecord,
  NodeList,
  ResizeObserver,
  ResizeObserverBoxOptions,
  ResizeObserverEntry,
  ResizeObserverOptions,
  ResizeObserverSize,
} from "korvid/dom";

interface LabelProps {
  textContent: string;
  color?: Color;
}

const Label: Component<LabelProps> = ({ textContent, color, children }) =>
  div().textColor(color ?? white()).child(textContent, children);

const Theme: Context<string> = createContext("dark");
const Count: Entity<number> = createEntity(0, { key: "count" });

function Counter() {
  const [count, setCount] = useState(0);
  const doubled = useMemo(() => count * 2, [count]);
  const theme = useContext(Theme);

  useEffect(() => {
    const id = setInterval(() => setCount((n) => n + 1), 1000);
    return () => clearInterval(id);
  }, []);

  const shared = Count.get();

  return vFlex()
    .gap(rem(1))
    .p(px(16))
    .bg(rgb(0x1e1e1e))
    .rounded(8)
    .shadow({ color: black().withAlpha(0.2), offsetY: 4, blurRadius: 12 })
    .hover((s) => s.bg(hsla(0, 0, 0.2, 1)))
    .focusable(0)
    .onKeyDown((event, ctx) => {
      if (event.key === "enter") {
        ctx.window.setTitle(`theme ${theme}`);
      }
    })
    .child(
      h(Theme.Provider, { value: "light" }, [
        h(Label, { textContent: `count ${count} / ${shared} / ${doubled}`, key: "label" }),
      ]),
    )
    .child(text("plain"))
    .child(
      div()
        .id("inc")
        .cursorPointer()
        .child(img("assets/logo.png").objectFit("contain"))
        .child(svg("icons/check.svg").size(16))
        .onClick((event, ctx) => {
          setCount((n) => n + 1);
          Count.set((n) => n + 1);
          const bounds = ctx.window.bounds;
          if (event.modifiers.shift && bounds.size.width > 0) ctx.window.refresh();
          const box = ctx.window.elementBounds("inc");
          ctx.window.measure("inc", (measured) => {
            if (box !== null && measured !== null) {
              ctx.window.setTitle(`${box.size.width}/${measured.size.height}`);
            }
          });
        }),
    )
    .child(
      hFlex()
        .absolute()
        .inset(auto)
        .size(px(100), percent(50))
        .w(relative(0.5))
        .left(100)
        .border(1)
        .borderColor(blue())
        .child(
          canvas({
            paint(bounds, painter) {
              painter.paintRect(bounds, { background: rgba(0x11223344), cornerRadii: 4 });
              const p = path().moveTo(0, 0).lineTo(10, 10).close().build();
              painter.paintPath(bounds, p, black());
            },
          }),
        ),
    );
}

function NameField() {
  const [name, setName] = useState("");
  const [submitted, setSubmitted] = useState("");
  const field: Input = input()
    .id("name")
    .placeholder("Your name")
    .disabled(false)
    .value(name)
    .onInput((event: InputEvent) => setName(event.value))
    .onSubmit((event: InputEvent, ctx: EventContext) => {
      setSubmitted(`${event.value}:${event.selection.start}-${event.selection.end}`);
      ctx.window.setTitle(event.value);
    });
  return vFlex().child(field).child(`submitted=${submitted}`);
}

void NameField;

const rowRole: Role = "listitem";

function Rows() {
  const [picked, setPicked] = useState("none");
  const rows: UniformList = uniformList()
    .id("rows")
    .h(200)
    .role("list")
    .ariaLabel("Rows")
    .accessibilityId("rows-list")
    .count(1000)
    .renderItem((index, ctx) =>
      div()
        .id(`row-${index}`)
        .h(20)
        .role(rowRole)
        .ariaSelected(picked === `row-${index}`)
        .ariaLabel(`Row ${index}`)
        .onClick((_event, eventCtx) => {
          setPicked(`row-${index}`);
          void ctx.app;
          void eventCtx.window;
        }),
    )
    .decorate((info, ctx) => {
      void info.visibleStart;
      void info.visibleEnd;
      void info.bounds;
      void info.scrollOffset;
      void info.itemHeight;
      void info.itemCount;
      void ctx;
      return div();
    });
  return vFlex().child(rows).child(`picked=${picked}`);
}

void Rows;

function Accessible() {
  return div()
    .id("card")
    .role("group")
    .accessibilityId("card-1")
    .ariaLabel("Card")
    .ariaDescription("A card")
    .ariaKeyshortcuts("Ctrl+K")
    .ariaActiveDescendant()
    .ariaSelected(true)
    .ariaExpanded(false)
    .ariaToggled("mixed")
    .ariaValue("v")
    .ariaPlaceholder("p")
    .ariaNumericValue(1.5)
    .ariaNumericValueStep(0.5)
    .ariaMinNumericValue(0)
    .ariaMaxNumericValue(10)
    .ariaOrientation("vertical")
    .ariaLevel(2)
    .ariaPositionInSet(1)
    .ariaSizeOfSet(3)
    .ariaRowIndex(0)
    .ariaColumnIndex(1)
    .ariaRowCount(2)
    .ariaColumnCount(2)
    .onA11yAction("expand", (event, ctx) => {
      void event.action;
      void event.data;
      void ctx;
    });
}

void Accessible;

function KitDemo() {
  const [checked, setChecked] = useState(false);
  const [clicked, setClicked] = useState(false);
  const [name, setName] = useState("");
  const [submitted, setSubmitted] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  const options = [
    { value: "one", label: "One" },
    { value: "two", label: "Two", disabled: true },
  ];
  return vFlex()
    .gap(8)
    .child(kit("Label", { text: "Save changes", secondary: "optional" }))
    .child(kit("Icon", { path: "icons/check.svg", size: "sm", color: white() }))
    .child(
      kit("Button", { label: "Save", variant: "primary", icon: "icons/check.svg", size: "md" })
        .id("save")
        .onClick(() => setClicked(true)),
    )
    .child(
      kit("Input", { value: name, placeholder: "Name", cleanable: true })
        .id("name")
        .onInput((event: InputEvent) => setName(event.value))
        .onSubmit((event: InputEvent) => setSubmitted(event.value)),
    )
    .child(
      kit("Textarea", { defaultValue: "notes", placeholder: "Notes", readonly: false })
        .id("notes")
        .onInput((event: InputEvent) => setSubmitted(event.value)),
    )
    .child(
      kit("Switch", { label: "Enabled", checked })
        .onChange((event) => setChecked(event.checked === true)),
    )
    .child(
      kit("Checkbox", { label: "Remember me", checked, onChange: (event) => setChecked(event.checked === true) })
        .prop("indeterminate", false),
    )
    .child(
      kit("Select", { options, value: selected, placeholder: "Pick one", searchable: true })
        .id("pick")
        .onChange((event) => setSelected(event.value ?? null)),
    )
    .child(
      kit("Combobox", { options, value: selected, cleanable: true })
        .id("combo")
        .onChange((event) => setSelected(event.value ?? null)),
    )
    .child(kit("Tooltip", { label: "Help", text: "Shows help" }).onClick(() => setClicked(true)))
    .child(
      kit("Popover", { label: "Details", anchor: "bottomCenter", arrow: true })
        .child("Popup body")
        .onChange((event) => setClicked(event.open === true)),
    )
    .child(
      kit("Dialog", { label: "Delete", title: "Confirm", text: "Really?", confirm: true, okText: "Delete" })
        .onConfirm(() => setSubmitted("confirmed"))
        .onCancel(() => setSubmitted("canceled"))
        .onClose(() => setSubmitted("closed")),
    )
    .child(
      kit("Notification", {
        label: "Notify",
        message: "Saved",
        title: "Done",
        kind: "success",
        placement: "bottomRight",
      })
        .onClick(() => setClicked(true))
        .onClose(() => setClicked(false)),
    )
    .child(
      kit("Markdown", { text: "# Title\n\nSee [docs](https://example.com)", selectable: true, scrollable: false })
        .id("md"),
    )
    .child(
      kit("Resizable", { orientation: "horizontal", sizes: [120, 80] })
        .id("split")
        .child(div().child("Left"))
        .child(div().child("Right"))
        .onResize((event) => setClicked(event.sizes.length > 1)),
    )
    .child(
      kit("Grid", {
        columns: 4,
        areas: [
          { id: "a", col: 0, row: 0, colSpan: 2 },
          { id: "b", col: 2, row: 0 },
        ],
      })
        .id("grid")
        .child(div().child("A"))
        .child(div().child("B"))
        .onChange((event) => setClicked((event.areas?.length ?? 0) > 0)),
    )
    .child(
      kit("Chart", {
        kind: "bar",
        data: [
          { label: "Mon", value: 12 },
          { label: "Tue", value: 18 },
        ],
        yAxis: true,
      }).id("chart"),
    )
    .child(
      kit("Table", {
        columns: [{ key: "name", label: "Name" }, { key: "age", label: "Age", align: "right" }],
        rows: [{ name: "Ada", age: 36 }, ["Grace", 85]],
        caption: "People",
      }).id("table"),
    )
    .child(
      kit("Tree", {
        items: [
          { id: "src", label: "src", expanded: true, children: [{ id: "main", label: "main.js" }] },
          { id: "readme", label: "README.md" },
        ],
        defaultSelected: "main",
      })
        .id("tree")
        .onSelect((event) => setSelected(event.id ?? ""))
        .onToggle((event) => setClicked(event.expanded)),
    )
    .child(
      kit("CodeEditor", {
        value: submitted,
        language: "javascript",
        lineNumbers: true,
        placeholder: "Type source",
      })
        .id("editor")
        .onInput((event) => setSubmitted(event.value)),
    )
    .child(
      kit("Dock", {
        panels: [
          { id: "files", title: "Files" },
          { id: "editor", title: "Editor", closable: true },
        ],
        layout: {
          center: {
            split: "horizontal",
            sizes: [160, null],
            children: [{ tabs: ["files"] }, { tabs: ["editor"], active: 0 }],
          },
        },
      })
        .id("dock")
        .child(div().child("Files"))
        .child(div().child("Editor"))
        .onLayout((event) => setClicked(event.layout.center !== undefined)),
    )
    .child(`checked=${checked} clicked=${clicked} name=${name} submitted=${submitted} selected=${selected}`);
}

void KitDemo;

const data: Child = null;
void data;
void assets.has("x");
void assets.read("x");
void assets.readText("x");
void assets.list();
void svg().data(assets.read("icons/check.svg"));
void svg().externalPath("icons/check.svg");
void img().data(assets.read("assets/logo.png"), "image/png");
void img().externalPath("assets/logo.png");

export default async function main(app: App): Promise<void> {
  const theme = setTheme({
    mode: "system",
    accent: "#4f8cff",
    radius: 8,
    colors: { background: "#111", foreground: "#eeeeee", border: "#33333380", surface: "#1a1a1a" },
    scrollbar: "hover",
  });
  void theme.colors.background;
  void getTheme().mode;
  void onThemeChange((next) => {
    void next.accent;
  });
  const win: Window = await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
  win.focus("inc");
  win.scrollListToItem("rows", 10, { strategy: "top", offset: 1, strict: true });
  app.clipboard.writeText("hi");
  void app.clipboard.readText();
}

interface ProbeProps {
  start?: number;
}

function Probe({ start }: ProbeProps): Child {
  return div().id("probe").child(`start=${start ?? 0}`);
}

test("the probe renders its props", () => {
  const view = render(Probe, { start: 3 });
  expect(view.text()).toContain("start=3");
  const node = view.find("probe");
  if (node !== null) {
    expect(node.text).toBe("start=3");
    expect(node.id).toMatch(/probe/);
    expect(node.children).toEqual(["start=3"]);
    expect(view.json().type).toBe("div");
    dispatch(node, "click");
  }
  expect(view.root().find("probe")).not.toBeNull();
  const items = view.materializeList("rows", 0, 5);
  void items;
  expect(1).not.toBe(2);
});

function DomLayer(): void {
  setViewport(720, 520);
  const width: number = window.innerWidth;
  const height: number = window.innerHeight;
  const root: Element = document.body;
  const panel = document.createElement("div");
  panel.id = "panel";
  panel.className = "panel";
  panel.classList.add("active");
  const contentEditable: string = panel.contentEditable;
  panel.contentEditable = "true";
  panel.contentEditable = "plaintext-only";
  panel.contentEditable = "inherit";
  const isContentEditable: boolean = panel.isContentEditable;
  panel.value = "hello";
  const elementValue: string = panel.value;
  const elementDefaultValue: string = panel.defaultValue;
  panel.selectionStart = 1;
  panel.selectionEnd = 2;
  const selectionDirection: string = panel.selectionDirection;
  panel.selectionDirection = "backward";
  void [contentEditable, isContentEditable, elementValue, elementDefaultValue, selectionDirection];
  const hasActive: boolean = panel.classList.contains("active");
  const toggled: boolean = panel.classList.toggle("open", true);
  const replaced: boolean = panel.classList.replace("open", "closed");
  panel.classList.remove("closed");
  const second: string | null = panel.classList.item(1);
  const count: number = panel.classList.length;
  panel.style.setProperty("color", "red");
  const inline: string = panel.style.getPropertyValue("color");
  panel.style.setProperty("--accent", "red");
  const customInline: string = panel.style.getPropertyValue("--accent");
  const removedCustom: string = panel.style.removeProperty("--accent");
  panel.style.cssText = "--accent: blue; color: blue;";
  const removedInline: string = panel.style.removeProperty("color");
  panel.setAttribute("data-x", "1");
  const attribute: string | null = panel.getAttribute("data-x");
  const attrNames: string[] = panel.getAttributeNames();
  const hasAttr: boolean = panel.hasAttribute("data-x");
  panel.removeAttribute("data-x");
  const text: Text = document.createTextNode("hello");
  text.data = "hello";
  const textLength: number = text.length;
  const comment: Comment = document.createComment("note");
  const inserted: Node = panel.appendChild(text);
  panel.appendChild(comment);
  panel.insertBefore(text, comment);
  panel.replaceChild(text, comment);
  panel.removeChild(comment);
  root.appendChild(panel);
  const childNodes: NodeList = root.childNodes;
  const firstNode: Node | null = childNodes.item(0);
  const children: HTMLCollection = root.children;
  const firstElement: Element | null = panel.firstElementChild;
  const parent: Node | null = panel.parentNode;
  const parentElement: Element | null = panel.parentElement;
  const connected: boolean = panel.isConnected;
  const content: string | null = panel.textContent;
  panel.textContent = "replaced";
  const rect: DOMRect = panel.getBoundingClientRect();
  const box: number = rect.width + rect.height + panel.offsetWidth + panel.offsetHeight + panel.clientWidth;
  const computed: ComputedStyle = window.getComputedStyle(panel);
  const color: string = computed.getPropertyValue("color");
  const customComputed: string = computed.getPropertyValue("--accent");
  const found: Element | null = document.querySelector("#panel");
  const all: NodeList = document.querySelectorAll(".panel");
  const allFirst: Node | null = all.item(0);
  const matches: boolean = panel.matches(".panel");
  const byId: Element | null = document.getElementById("panel");
  const child: Element | null = panel.querySelector(".child");
  const byTag: HTMLCollection = document.getElementsByTagName("div");
  panel.scrollTop = 12;
  panel.scrollLeft = 4;
  const scrollTop: number = panel.scrollTop;
  const scrollLeft: number = panel.scrollLeft;
  const scrollWidth: number = panel.scrollWidth;
  const scrollHeight: number = panel.scrollHeight;
  panel.scrollTo(0, 24);
  panel.scrollTo(0);
  panel.scrollTo({ top: 10, left: 0, behavior: "instant" });
  panel.scrollTo({ top: 5 });
  panel.scrollBy(0, -4);
  panel.scrollBy({ top: 8, left: 2 });
  panel.scrollIntoView();
  panel.scrollIntoView({ block: "nearest", behavior: "auto" });
  const title: string = document.title;
  const htmlElement: Element = document.documentElement;
  const active: Element = document.activeElement;
  const topmost: Element | null = document.elementFromPoint(10, 10);
  panel.focus();
  const focused: boolean = document.activeElement === panel;
  panel.blur();
  const canvasElement = document.createElement("canvas");
  const canvasContext: CanvasRenderingContext2D | null = canvasElement.getContext("2d");
  const unsupportedContext: CanvasRenderingContext2D | null = canvasElement.getContext("webgl");
  const bitmapWidth: number = canvasElement.width;
  const bitmapHeight: number = canvasElement.height;
  canvasElement.width = 320;
  canvasElement.height = 240;
  if (canvasContext !== null) {
    canvasContext.fillStyle = "#ff0000";
    canvasContext.strokeStyle = "rgba(0, 0, 0, 0.5)";
    canvasContext.lineWidth = 2;
    canvasContext.font = "bold 16px monospace";
    const canvasAlign: "left" | "center" | "right" = canvasContext.textAlign;
    canvasContext.textAlign = canvasAlign;
    const canvasBaseline: "alphabetic" | "top" | "middle" = canvasContext.textBaseline;
    canvasContext.textBaseline = canvasBaseline;
    canvasContext.globalAlpha = 0.5;
    canvasContext.save();
    canvasContext.translate(10, 20);
    canvasContext.scale(2, 2);
    canvasContext.fillRect(0, 0, 10, 10);
    canvasContext.strokeRect(0, 0, 10, 10);
    canvasContext.clearRect(0, 0, 5, 5);
    canvasContext.beginPath();
    canvasContext.moveTo(0, 0);
    canvasContext.lineTo(10, 10);
    canvasContext.rect(1, 1, 2, 2);
    canvasContext.closePath();
    canvasContext.fill();
    canvasContext.stroke();
    canvasContext.fillText("hi", 1, 2);
    canvasContext.fillText("hi", 1, 2, 10);
    const metrics: CanvasTextMetrics = canvasContext.measureText("hi");
    const measured: number = metrics.width;
    void measured;
    canvasContext.restore();
  }
  void [canvasElement, canvasContext, unsupportedContext, bitmapWidth, bitmapHeight];
  const rootView = domRoot();
  void rootView;
  domView();
  const docType: Node = document;
  const documentProto: { prototype: Document } = Document;
  const elementProto: { prototype: Element } = Element;
  const nodeProto: { prototype: Node } = Node;
  const ownerDocument: Document | null = panel.ownerDocument;
  const documentOwner: Document | null = document.ownerDocument;
  const namespaceURI: string | null = panel.namespaceURI;
  const namespaced: Element = document.createElementNS("http://www.w3.org/2000/svg", "circle");
  const namespacedURI: string | null = namespaced.namespaceURI;
  const nullNamespace: Element = document.createElementNS(null, "x-foo");
  const fragment: DocumentFragment = document.createDocumentFragment();
  const fragmentInserted: Node = fragment.appendChild(text);
  const fragmentFound: Element | null = fragment.getElementById("panel");
  const fragmentQuery: Element | null = fragment.querySelector("div");
  const fragmentAll: NodeList = fragment.querySelectorAll("div");
  const fragmentType: number = fragment.nodeType;
  const createdEvent = document.createEvent("Event");
  createdEvent.initEvent("probe", true, true);
  createdEvent.preventDefault();
  const customEvent = document.createEvent("CustomEvent");
  customEvent.initCustomEvent?.("probe", true, true, { ok: true });
  const readyState: string = document.readyState;
  const visibilityState: string = document.visibilityState;
  const hidden: boolean = document.hidden;
  const currentScript: null = document.currentScript;
  const documentHasFocus: boolean = document.hasFocus();
  const devicePixelRatio: number = window.devicePixelRatio;
  const windowSelf: boolean = window.window === window && window.self === window;
  const windowParent: boolean = window.parent === window && window.top === window && window.frames === window;
  const navigatorUserAgent: string = window.navigator.userAgent;
  const navigatorPlatform: string = window.navigator.platform;
  const navigatorLanguage: string = window.navigator.language;
  const navigatorLanguages: readonly string[] = window.navigator.languages;
  const navigatorTouch: number = window.navigator.maxTouchPoints;
  const navigatorClipboard: Promise<string> = window.navigator.clipboard.readText();
  const animationFrame: number = window.requestAnimationFrame(() => {});
  window.cancelAnimationFrame(animationFrame);
  const timeoutHandle: number = window.setTimeout(() => {}, 10);
  window.clearTimeout(timeoutHandle);
  const intervalHandle: number = window.setInterval(() => {}, 100);
  window.clearInterval(intervalHandle);
  window.queueMicrotask(() => {});
  const performanceNow: number = window.performance.now();
  const randomUUID: string = window.crypto.randomUUID();
  const windowMutationObserver = new window.MutationObserver((records) => {
    void records;
  });
  windowMutationObserver.disconnect();
  const windowResizeObserver = new window.ResizeObserver((entries) => {
    void entries;
  });
  windowResizeObserver.disconnect();
  const windowNode: { prototype: Node } = window.Node;
  const windowElement: { prototype: Element } = window.Element;
  const windowHTMLElement: { prototype: Element } = window.HTMLElement;
  const windowText: { prototype: Text } = window.Text;
  const windowComment: { prototype: Comment } = window.Comment;
  const windowDocument: { prototype: Document } = window.Document;
  const windowFragment: { prototype: DocumentFragment } = window.DocumentFragment;
  const windowException = window.DOMException;
  const windowNodeList: { prototype: NodeList } = window.NodeList;
  const windowCollection: { prototype: HTMLCollection } = window.HTMLCollection;
  const windowDOMRect: { prototype: DOMRect } | undefined = window.DOMRect;
  const windowEvent = new window.Event("probe", { bubbles: true });
  windowEvent.initEvent("probe", false, false);
  const windowCustomEvent = new window.CustomEvent("probe", { detail: 1 });
  windowCustomEvent.initCustomEvent?.("probe", true, false, 2);
  const windowEventTarget = new window.EventTarget();
  windowEventTarget.addEventListener("probe", () => {});
  const mediaQuery: MediaQueryList = window.matchMedia("screen and (resolution: 1dppx)");
  const mediaQueryMedia: string = mediaQuery.media;
  const mediaQueryMatches: boolean = mediaQuery.matches;
  const mediaQueryHandler = (event: DomEvent): void => {
    void event.matches;
    void event.media;
    void event.type;
  };
  mediaQuery.addEventListener("change", mediaQueryHandler);
  mediaQuery.removeEventListener("change", mediaQueryHandler);
  mediaQuery.addListener(mediaQueryHandler);
  mediaQuery.removeListener(mediaQueryHandler);
  mediaQuery.onchange = mediaQueryHandler;
  mediaQuery.onchange = null;
  const mediaQueryDispatched: boolean = mediaQuery.dispatchEvent(new Event("change"));
  const globalMatchMedia: (query: string) => MediaQueryList = window.matchMedia;
  void [
    ownerDocument,
    documentOwner,
    namespaceURI,
    namespaced,
    namespacedURI,
    nullNamespace,
    fragment,
    fragmentInserted,
    fragmentFound,
    fragmentQuery,
    fragmentAll,
    fragmentType,
    createdEvent,
    customEvent,
    readyState,
    visibilityState,
    hidden,
    currentScript,
    documentHasFocus,
    devicePixelRatio,
    windowSelf,
    windowParent,
    navigatorUserAgent,
    navigatorPlatform,
    navigatorLanguage,
    navigatorLanguages,
    navigatorTouch,
    navigatorClipboard,
    performanceNow,
    randomUUID,
    windowNode,
    windowElement,
    windowHTMLElement,
    windowText,
    windowComment,
    windowDocument,
    windowFragment,
    windowException,
    windowNodeList,
    windowCollection,
    windowDOMRect,
    windowEvent,
    windowCustomEvent,
    mediaQueryMedia,
    mediaQueryMatches,
    mediaQueryDispatched,
    globalMatchMedia,
  ];
  panel.addEventListener("click", (event) => {
    event.preventDefault();
    event.stopPropagation();
    void event.type;
    void event.currentTarget;
    void event.clientX;
    void event.clientY;
    void event.offsetX;
    void event.offsetY;
    void event.button;
    void event.detail;
    void event.deltaX;
    void event.deltaY;
    void event.key;
    void event.inputType;
    void event.data;
    void event.isComposing;
    void event.shiftKey;
    void event.ctrlKey;
    void event.altKey;
    void event.metaKey;
  });
  panel.addEventListener("wheel", (event) => {
    void event.deltaX;
    void event.deltaY;
    event.preventDefault();
  });
  panel.addEventListener("scroll", () => {
    void panel.scrollTop;
  });
  panel.dispatchEvent(new Event("click", { bubbles: true, cancelable: true }));
  const mutationInit: MutationObserverInit = {
    childList: true,
    attributes: true,
    attributeOldValue: true,
    attributeFilter: ["class"],
    subtree: true,
  };
  const mutationObserver = null as unknown as MutationObserver;
  mutationObserver.observe(panel, mutationInit);
  const mutationRecords: MutationRecord[] = mutationObserver.takeRecords();
  const firstMutation: MutationRecord | null = mutationRecords.length > 0 ? mutationRecords[0] : null;
  if (firstMutation !== null) {
    const mutatedTarget: Node = firstMutation.target;
    const mutationType: string = firstMutation.type;
    const addedNodes: NodeList = firstMutation.addedNodes;
    const removedNodes: NodeList = firstMutation.removedNodes;
    const previousSibling: Node | null = firstMutation.previousSibling;
    const nextSibling: Node | null = firstMutation.nextSibling;
    const attributeName: string | null = firstMutation.attributeName;
    const attributeNamespace: string | null = firstMutation.attributeNamespace;
    const oldValue: string | null = firstMutation.oldValue;
    void [
      mutatedTarget,
      mutationType,
      addedNodes,
      removedNodes,
      previousSibling,
      nextSibling,
      attributeName,
      attributeNamespace,
      oldValue,
    ];
  }
  mutationObserver.disconnect();
  const resizeBox: ResizeObserverBoxOptions = "border-box";
  const resizeOptions: ResizeObserverOptions = { box: resizeBox };
  const resizeObserver = null as unknown as ResizeObserver;
  resizeObserver.observe(panel, resizeOptions);
  const describeSize = (entry: ResizeObserverEntry): ResizeObserverSize => entry.borderBoxSize[0];
  const describeContent = (entry: ResizeObserverEntry): ResizeObserverSize[] => entry.contentBoxSize;
  const describeRect = (entry: ResizeObserverEntry): DOMRect => entry.contentRect;
  void [describeSize, describeContent, describeRect];
  resizeObserver.unobserve(panel);
  resizeObserver.disconnect();
  void [
    width,
    height,
    hasActive,
    toggled,
    replaced,
    second,
    count,
    inline,
    removedInline,
    attribute,
    attrNames,
    hasAttr,
    textLength,
    inserted,
    childNodes,
    firstNode,
    children,
    firstElement,
    parent,
    parentElement,
    connected,
    content,
    box,
    color,
    customInline,
    removedCustom,
    customComputed,
    found,
    all,
    allFirst,
    matches,
    byId,
    child,
    byTag,
    scrollTop,
    scrollLeft,
    scrollWidth,
    scrollHeight,
    title,
    htmlElement,
    active,
    topmost,
    focused,
    docType,
    documentProto,
    elementProto,
    nodeProto,
    text,
    comment,
    document,
  ];
}

void DomLayer;

test("async tests type-check", async () => {
  await Promise.resolve();
  expect([1, 2]).toContain(2);
  expect(true).toBeTruthy();
  expect(false).toBeFalsy();
  expect(null).toBeNull();
  expect(undefined).toBeUndefined();
  expect("x").toBeDefined();
  expect({ a: 1 }).not.toEqual({ a: 2 });
});
