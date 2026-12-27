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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shared = self.shared.clone();
        let window_id = self.window_id;
        // This render consumes the notification that scheduled it; a state
        // update made by a job drained during the render sets it again.
        shared.clear_dirty(window_id);
        let element = match shared.render_json(window_id) {
            Ok(json) => match convert::build(&json, &shared, window_id) {
                Ok(element) => element,
                Err(error) => {
                    eprintln!("korvid: render error: {error}");
                    error_element(&error.to_string())
                }
            },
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
}
