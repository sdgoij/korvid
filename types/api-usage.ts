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
