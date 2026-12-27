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
    use crate::runner::Bundle;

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
        let (shared, entry) = match Shared::prepare(&bundle) {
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
        let (shared, entry) = match Shared::prepare(&bundle) {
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
        let (shared, entry) = match Shared::prepare(&bundle) {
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
}
