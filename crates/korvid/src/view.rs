//! `JsView`: the root view of a Korvid window. Each render asks the JS
//! prelude for the current element description and converts it to GPUI.

use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Window, div};

use crate::convert;
use crate::host::Shared;

pub(crate) struct JsView {
    shared: Shared,
    window_id: u64,
}

impl JsView {
    pub(crate) fn new(shared: Shared, window_id: u64) -> Self {
        Self { shared, window_id }
    }
}

impl Render for JsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shared = self.shared.clone();
        let window_id = self.window_id;
        shared.sync_app_state(cx);
        shared.update_window_info(window_id, window);
        // This render consumes the notification that scheduled it; a state
        // update made by a job drained during the render sets it again.
        shared.clear_dirty(window_id);
        shared.begin_frame(window_id);
        let built = shared
            .render_json(window_id)
            .and_then(|json| convert::build(&json, &shared, window_id, window, cx).map_err(|error| error.to_string()));
        shared.end_frame(window_id);
        let element = match built {
            Ok(element) => {
                if let Err(error) = shared.flush_effects(window_id) {
                    eprintln!("korvid: effect error: {error}");
                }
                element
            }
            Err(error) => {
                eprintln!("korvid: render error: {error}");
                error_element(&error)
            }
        };
        if shared.take_dirty(window_id) {
            cx.notify();
        }
        shared.after_render(cx);
        element
    }
}

fn error_element(message: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .p(gpui::px(16.0))
        .bg(gpui::hsla(0.0, 0.7, 0.3, 1.0))
        .text_color(gpui::white())
        .child(format!("Korvid render error:\n{message}"))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, VisualTestContext, point, px};

    use crate::host::Shared;
    use crate::host_builder::HostBuilder;
    use crate::runner::{Bundle, FileKind};

    const CLICK_APP: &str = r#"
import { div, useState } from "korvid";

function Counter() {
  const [count, setCount] = useState(0);
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child("Count: " + count)
    .child(div().id("inc").size(400, 200).onClick(() => setCount((n) => n + 1)));
}

export default async function main(app) {
  await app.openWindow({ title: "Counter", width: 400, height: 300 }, Counter);
}
"#;

    #[gpui::test]
    fn clicking_reaches_js_state_and_the_next_render_sees_it(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", CLICK_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();

        let before = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(before.contains("Count: 0"), "unexpected first render: {before}");

        visual.simulate_click(point(px(100.0), px(150.0)), Modifiers::none());
        visual.run_until_parked();

        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after click: {error}"),
        };
        assert!(after.contains("Count: 1"), "click did not reach JS: {after}");
        drop(visual);
        cx.run_until_parked();
    }

    const EFFECTS_APP: &str = r#"
import { div, useState, useEffect, createEntity } from "korvid";

const store = createEntity(0);

function App() {
  const [ready, setReady] = useState(false);
  useEffect(() => {
    setReady(true);
  }, []);
  const value = store.get();
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child("ready=" + ready + ":store=" + value)
    .child(div().id("bump").size(400, 200).onClick(() => store.set((n) => n + 1)));
}

export default async function main(app) {
  await app.openWindow({ title: "Effects", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn effects_run_after_render_and_entity_updates_rerender(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", EFFECTS_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            initial.contains("ready=true"),
            "the effect did not schedule a follow-up render: {initial}"
        );
        assert!(initial.contains("store=0"), "unexpected tree: {initial}");

        visual.simulate_click(point(px(100.0), px(150.0)), Modifiers::none());
        visual.run_until_parked();

        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after click: {error}"),
        };
        assert!(
            after.contains("store=1"),
            "entity update did not reach the tree: {after}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const FOCUS_APP: &str = r#"
import { div, useState, useEffect, useWindow } from "korvid";

function App() {
  const window = useWindow();
  const [log, setLog] = useState("none");
  useEffect(() => {
    window.activate();
    window.focus("box");
  }, []);
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      div()
        .id("box")
        .size(200, 100)
        .focusable(0)
        .hover((s) => s.opacity(0.5))
        .active((s) => s.opacity(0.25))
        .focus((s) => s.opacity(0.75))
        .focusVisible((s) => s.opacity(0.5))
        .onFocus(() => setLog("focused"))
        .onBlur(() => setLog("blurred"))
        .onKeyDown((event) => setLog("key:" + event.key)),
    )
    .child("log:" + log);
}

export default async function main(app) {
  await app.openWindow({ title: "Focus", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn focused_elements_dispatch_focus_and_key_events(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", FOCUS_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();
        cx.run_until_parked();

        // Focus changes are dispatched to listeners by the next GPUI frame.
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();

        let focused = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            focused.contains("log:focused"),
            "window.focus did not reach the focused element: {focused}"
        );

        // Rebuild the element tree from the current JS render so its handler
        // ids match the handler table, then type into the focused element.
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.simulate_keystrokes("a");
        visual.run_until_parked();
        cx.run_until_parked();

        let after_key = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after key: {error}"),
        };
        assert!(
            after_key.contains("log:key:a"),
            "keyDown on the focused element did not reach JS: {after_key}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const INPUT_APP: &str = r#"
import { div, input, useState } from "korvid";

function App() {
  const [value, setValue] = useState("");
  const [selection, setSelection] = useState("none");
  const [submitted, setSubmitted] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      input()
        .id("field")
        .w(300)
        .h(30)
        .value(value)
        .onInput((event) => {
          setValue(event.value);
          setSelection(event.selection.start + "-" + event.selection.end);
        })
        .onSubmit((event) => setSubmitted(event.value)),
    )
    .child("value=" + value)
    .child("selection=" + selection)
    .child("submitted=" + submitted);
}

export default async function main(app) {
  await app.openWindow({ title: "Input", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn text_input_focuses_edits_and_submits(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", INPUT_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(initial.contains("value=\""), "unexpected initial tree: {initial}");
        assert!(initial.contains("\"type\":\"input\""), "{initial}");

        // Click the field to focus it, then draw so the focused input handler
        // is registered with the platform window.
        visual.simulate_click(point(px(20.0), px(10.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_input("hi");
        cx.run_until_parked();
        let typed = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after typing: {error}"),
        };
        assert!(typed.contains("value=hi"), "typing did not reach JS: {typed}");
        assert!(typed.contains("selection=2-2"), "unexpected selection: {typed}");
        // Rebuild the GPUI tree after the inspection render so the input entity
        // syncs to the current JS handler ids before the next keystrokes.
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_keystrokes("backspace left");
        cx.run_until_parked();
        visual.simulate_input("X");
        cx.run_until_parked();
        visual.simulate_keystrokes("enter");
        cx.run_until_parked();
        let edited = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after editing: {error}"),
        };
        assert!(edited.contains("value=Xh"), "editing keys did not reach JS: {edited}");
        assert!(edited.contains("selection=1-1"), "unexpected selection: {edited}");
        assert!(edited.contains("submitted=Xh"), "enter did not submit: {edited}");
        drop(visual);
        cx.run_until_parked();
    }

    const INPUT_KEYS_APP: &str = r#"
import { div, input, useState } from "korvid";

function App() {
  const [log, setLog] = useState("none");
  const Record = (name) => (event) =>
    setLog(name + ":" + event.value + ":" + event.selection.start + "-" + event.selection.end);
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(input().id("free").w(300).h(30).defaultValue("a😀b").onInput(Record("free")))
    .child(input().id("locked").w(300).h(30).value("fixed").disabled(true).onInput(Record("locked")))
    .child("log=" + log);
}

export default async function main(app) {
  await app.openWindow({ title: "Input keys", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn text_input_handles_uncontrolled_selection_and_disabled_fields(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", INPUT_KEYS_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();

        // Click past the end of the text so the caret lands at the end.
        visual.simulate_click(point(px(250.0), px(10.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_input("Z");
        cx.run_until_parked();
        let typed = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after typing: {error}"),
        };
        assert!(
            typed.contains("log=free:a😀bZ:5-5"),
            "defaultValue plus typing did not reach JS: {typed}"
        );
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_keystrokes("shift-left backspace");
        cx.run_until_parked();
        let back = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after backspace: {error}"),
        };
        assert!(back.contains("log=free:a😀b:4-4"), "{back}");
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_keystrokes("ctrl-a ctrl-c");
        cx.run_until_parked();
        let clipboard = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(clipboard.as_deref(), Some("a😀b"), "ctrl-c copied the selection");
        visual.simulate_keystrokes("backspace");
        cx.run_until_parked();
        let cleared = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after select all: {error}"),
        };
        assert!(cleared.contains("log=free::0-0"), "{cleared}");
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_keystrokes("ctrl-v");
        cx.run_until_parked();
        let pasted = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after paste: {error}"),
        };
        assert!(
            pasted.contains("log=free:a😀b:4-4"),
            "ctrl-v pasted the clipboard: {pasted}"
        );
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        visual.simulate_keystrokes("ctrl-a backspace");
        cx.run_until_parked();
        let cleared = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after clearing: {error}"),
        };
        assert!(cleared.contains("log=free::0-0"), "{cleared}");
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        // The disabled field does not accept text and does not notify JS.
        visual.simulate_click(point(px(20.0), px(45.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        visual.simulate_input("x");
        cx.run_until_parked();
        let disabled = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after disabled input: {error}"),
        };
        assert!(disabled.contains("log=free::0-0"), "{disabled}");
        assert!(!disabled.contains("log=locked:"), "{disabled}");
        drop(visual);
        cx.run_until_parked();
    }

    const MEDIA_APP: &str = r#"
import { canvas, div, img, path, rgb, svg } from "korvid";

function App() {
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(img("assets/pixel.png").size(10, 10).objectFit("cover"))
    .child(svg("icons/check.svg").size(10, 10))
    .child(
      canvas({
        paint(bounds, painter) {
          painter.paintRect(
            { origin: { x: 0, y: 0 }, size: { width: 20, height: 10 } },
            {
              background: rgb(0xff0000),
              borderColor: rgb(0x00ff00),
              borderWidths: { top: 1, left: 2 },
              cornerRadii: 4,
            },
          );
          painter.paintPath(
            bounds,
            path()
              .moveTo(0, 0)
              .lineTo(10, 0)
              .curveTo(10, 10, 5, 0)
              .cubicBezierTo(0, 10, 2, 4, 3, 5)
              .close()
              .build(),
            rgb(0x0000ff),
          );
        },
      }).size(100, 50),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Media", width: 400, height: 300 }, App);
}
"#;

    const PIXEL_PNG: &str =
        "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    const CHECK_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="#ff0000"/></svg>"##;

    #[gpui::test]
    fn assets_images_svgs_and_canvas_render(cx: &mut gpui::TestAppContext) {
        let png = match crate::base64::decode(PIXEL_PNG) {
            Ok(bytes) => bytes,
            Err(error) => panic!("bad PNG fixture: {error}"),
        };
        let bundle = Bundle::new("src/main.js")
            .add_source("src/main.js", MEDIA_APP)
            .add_file("assets/pixel.png", FileKind::Bytes, png)
            .add_file("icons/check.svg", FileKind::Bytes, CHECK_SVG.as_bytes().to_vec());
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();

        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        let tree: serde_json::Value = match serde_json::from_str(&json) {
            Ok(tree) => tree,
            Err(error) => panic!("render json is not valid: {error}: {json}"),
        };
        let children = match tree["children"].as_array() {
            Some(children) => children,
            None => panic!("root has no children: {json}"),
        };
        assert_eq!(children.len(), 3, "unexpected tree: {json}");
        assert_eq!(children[0]["type"], "img");
        assert_eq!(children[0]["props"]["src"], "assets/pixel.png");
        assert_eq!(children[0]["props"]["objectFit"], "cover");
        assert_eq!(children[1]["type"], "svg");
        assert_eq!(children[1]["props"]["path"], "icons/check.svg");
        assert_eq!(children[2]["type"], "canvas");
        let paint_id = match children[2]["props"]["paint"].as_u64() {
            Some(id) => id,
            None => panic!("canvas has no paint handler id: {json}"),
        };

        let ops = match shared.paint_canvas(
            paint_id,
            r#"{"origin":{"x":0.0,"y":0.0},"size":{"width":100.0,"height":50.0}}"#,
        ) {
            Ok(ops) => ops,
            Err(error) => panic!("canvas paint failed: {error}"),
        };
        assert!(ops.contains("\"op\":\"rect\""), "missing rect op: {ops}");
        assert!(ops.contains("\"op\":\"path\""), "missing path op: {ops}");

        // Draw the frame so GPUI actually loads the image and SVG and runs
        // the canvas paint pass against the returned operations.
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        cx.run_until_parked();
        drop(visual);
        cx.run_until_parked();
    }
}
