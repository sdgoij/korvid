//! `JsView`: the root view of a Korvid window. Each render asks the JS
//! prelude for the current element description and converts it to GPUI.

use gpui::prelude::*;
use gpui::{AnyElement, Context, IntoElement, Render, Window, div};

use crate::convert;
use crate::host::Shared;

pub(crate) struct JsView {
    shared: Shared,
    window_id: u64,
    opaque_background: bool,
}

impl JsView {
    pub(crate) fn new(shared: Shared, window_id: u64, opaque_background: bool) -> Self {
        Self {
            shared,
            window_id,
            opaque_background,
        }
    }

    /// Rebind a reused window to the window id allocated by a reloaded realm.
    pub(crate) fn set_window_id(&mut self, window_id: u64) {
        self.window_id = window_id;
    }

    pub(crate) fn set_opaque_background(&mut self, opaque_background: bool) {
        self.opaque_background = opaque_background;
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
        let opaque_background = self.opaque_background;
        let built = shared.render_json(window_id).and_then(|json| {
            convert::build(&json, &shared, window_id, window, cx, opaque_background).map_err(|error| error.to_string())
        });
        shared.end_frame(window_id);
        let (element, rendered) = match built {
            Ok(element) => {
                if let Err(error) = shared.flush_effects(window_id) {
                    eprintln!("korvid: effect error: {error}");
                }
                (element, true)
            }
            Err(error) => {
                eprintln!("korvid: render error: {error}");
                (error_element(&error), false)
            }
        };
        let element = match (rendered, shared.reload_error()) {
            (true, Some(message)) => dev_error_overlay(element, &message),
            _ => element,
        };
        if shared.take_dirty(window_id) {
            cx.notify();
        }
        shared.after_render(window_id, cx);
        element
    }
}

pub(crate) fn error_element(message: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .p(gpui::px(16.0))
        .bg(gpui::hsla(0.0, 0.7, 0.3, 1.0))
        .text_color(gpui::white())
        .child(format!("Korvid render error:\n{message}"))
        .into_any_element()
}

/// Overlay a failed development reload on top of the still-running app. The
/// panel sits at the bottom of the window and is cleared when a reload
/// succeeds.
fn dev_error_overlay(content: AnyElement, message: &str) -> AnyElement {
    div()
        .relative()
        .size_full()
        .child(content)
        .child(
            div()
                .absolute()
                .bottom(gpui::px(0.0))
                .left(gpui::px(0.0))
                .right(gpui::px(0.0))
                .max_h(gpui::px(240.0))
                .overflow_hidden()
                .flex()
                .flex_col()
                .p(gpui::px(16.0))
                .bg(gpui::hsla(0.0, 0.7, 0.3, 1.0))
                .text_color(gpui::white())
                .child("Korvid dev reload error")
                .child(message.to_owned()),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, VisualTestContext, point, px};

    use std::rc::Rc;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use crate::disk::{DiskConfig, DiskFs, DiskNet, DiskNodeEnv, DiskPackageRoot, DiskStorage};
    use crate::host::{ChangeOutcome, Shared};
    use crate::host_builder::{HostBuilder, HostFactory};
    use crate::net::{NetError, NetRequest, NetResponse, NetTransport};
    use crate::resolved::{ResolvedImports, ResolvedPackageImports};
    use crate::runner::{Bundle, FileKind, NetCapability};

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

    fn painted_backgrounds(cx: &mut gpui::TestAppContext, options: &str) -> Vec<gpui::Background> {
        let source = format!(
            r#"
import {{ div }} from "korvid";

function App() {{
  return div().flex().flexCol();
}}

export default async function main(app) {{
  await app.openWindow({{ {options} }}, App);
}}
"#
        );
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", &source);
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
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        let backgrounds =
            visual.update(|window, _cx| window.painted_quads().into_iter().map(|quad| quad.background).collect());
        drop(visual);
        cx.run_until_parked();
        backgrounds
    }

    #[gpui::test]
    fn opaque_window_roots_paint_a_white_default_background(cx: &mut gpui::TestAppContext) {
        let backgrounds = painted_backgrounds(cx, r#"title: "Opaque", width: 400, height: 300"#);
        assert!(
            backgrounds.contains(&gpui::Background::from(gpui::white())),
            "expected the default white root background, got {backgrounds:?}"
        );
    }

    #[gpui::test]
    fn transparent_window_roots_keep_their_background_clear(cx: &mut gpui::TestAppContext) {
        let backgrounds = painted_backgrounds(
            cx,
            r#"title: "Clear", width: 400, height: 300, background: "transparent""#,
        );
        assert!(
            !backgrounds.contains(&gpui::Background::from(gpui::white())),
            "a transparent window must not paint the opaque default: {backgrounds:?}"
        );
    }

    const KIT_THEME_APP: &str = r##"
import { div } from "korvid";
import { getTheme, onThemeChange, setTheme } from "korvid/kit";

export default async function main(app) {
  globalThis.__themeEvents = [];
  onThemeChange((theme) => globalThis.__themeEvents.push(theme.mode + ":" + theme.accent));
  setTheme({
    mode: "dark",
    accent: "#4f8cff",
    radius: 8,
    scrollbar: "always",
    colors: { background: "#101010", foreground: "#f0f0f0", border: "#303030", surface: "#181818" },
  });
  await app.openWindow({ title: "Kit theme", width: 400, height: 300 }, () => {
    const theme = getTheme();
    return div()
      .size(400, 300)
      .child(
        "theme=" + theme.mode + ":" + theme.accent + ":" + theme.colors.background + " events=" + globalThis.__themeEvents.length,
      );
  });
}
"##;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn theme_module_updates_the_component_theme_and_notifies_listeners(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_THEME_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        cx.update(|cx| {
            let theme = gpui_component::Theme::global(cx);
            assert_eq!(theme.mode, gpui_component::theme::ThemeMode::Dark);
            assert_eq!(f32::from(theme.radius), 8.0);
            assert_eq!(theme.scrollbar_mode, gpui_base::ScrollbarMode::Always);
        });
        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            json.contains("theme=dark:#4f8cff:#101010 events=1"),
            "unexpected theme render: {json}"
        );
    }

    #[cfg(feature = "kit")]
    const KIT_ICON_APP: &str = r#"
import { div, svg } from "korvid";

function App() {
  return div().size(400, 300).child(svg("icons/search.svg").size(24, 24));
}

export default async function main(app) {
  await app.openWindow({ title: "Icon", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn bundled_kit_icons_render_through_svg_path(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_ICON_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(json.contains("icons/search.svg"), "unexpected render: {json}");
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();
        redraw(&mut visual);
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_COMPONENTS_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [count, setCount] = useState(0);
  const [enabled, setEnabled] = useState(false);
  const [state, setState] = useState("idle");
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .size(400, 300)
    .child(kit("Label", { text: "Kit components" }).id("title"))
    .child(kit("Icon", { path: "icons/search.svg", size: "sm" }).id("icon"))
    .child(
      kit("Button", { label: "Click", variant: "primary" })
        .id("save")
        .onClick(() => setCount((n) => n + 1)),
    )
    .child(
      kit("Checkbox", { label: "Enable", checked: enabled })
        .id("check")
        .onChange((event) => {
          setEnabled(event.checked);
          setState(event.checked ? "on" : "off");
        }),
    )
    .child(
      kit("Switch", { label: "Mode", checked: enabled })
        .id("switch")
        .onChange((event) => setState(event.checked ? "on" : "off")),
    )
    .child("clicks=" + count + ";state=" + state);
}

export default async function main(app) {
  await app.openWindow({ title: "Kit components", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    fn element_center(shared: &Shared, element_id: &str) -> gpui::Point<gpui::Pixels> {
        let json = match shared.element_bounds_json(1, element_id) {
            Some(json) => json,
            None => panic!("element `{element_id}` was not measured"),
        };
        let bounds: serde_json::Value = match serde_json::from_str(&json) {
            Ok(value) => value,
            Err(error) => panic!("invalid bounds JSON: {error}: {json}"),
        };
        let x = bounds["origin"]["x"].as_f64().unwrap_or(0.0) as f32
            + bounds["size"]["width"].as_f64().unwrap_or(0.0) as f32 / 2.0;
        let y = bounds["origin"]["y"].as_f64().unwrap_or(0.0) as f32
            + bounds["size"]["height"].as_f64().unwrap_or(0.0) as f32 / 2.0;
        point(px(x), px(y))
    }

    #[cfg(feature = "kit")]
    fn element_origin(shared: &Shared, element_id: &str) -> gpui::Point<gpui::Pixels> {
        let json = match shared.element_bounds_json(1, element_id) {
            Some(json) => json,
            None => panic!("element `{element_id}` was not measured"),
        };
        let bounds: serde_json::Value = match serde_json::from_str(&json) {
            Ok(value) => value,
            Err(error) => panic!("invalid bounds JSON: {error}: {json}"),
        };
        let x = bounds["origin"]["x"].as_f64().unwrap_or(0.0) as f32;
        let y = bounds["origin"]["y"].as_f64().unwrap_or(0.0) as f32;
        point(px(x), px(y))
    }

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_components_render_and_route_clicks_and_changes(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_COMPONENTS_APP);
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
        redraw(&mut visual);

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            initial.contains("\"type\":\"kit\""),
            "unexpected initial tree: {initial}"
        );
        assert!(initial.contains("\"component\":\"Button\""), "{initial}");
        assert!(initial.contains("clicks=0;state=idle"), "{initial}");
        assert!(
            shared.element_bounds_json(1, "save").is_some(),
            "the button was not laid out"
        );

        let button = element_center(&shared, "save");
        visual.simulate_click(button, Modifiers::none());
        visual.run_until_parked();
        let after_click = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after click: {error}"),
        };
        assert!(
            after_click.contains("clicks=1"),
            "click did not reach JS: {after_click}"
        );

        redraw(&mut visual);
        let check = element_center(&shared, "check");
        visual.simulate_click(check, Modifiers::none());
        visual.run_until_parked();
        let after_toggle = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after checkbox click: {error}"),
        };
        assert!(
            after_toggle.contains("state=on"),
            "checkbox change did not reach JS: {after_toggle}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_FIELDS_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [name, setName] = useState("");
  const [submitted, setSubmitted] = useState("none");
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .size(400, 300)
    .child(
      kit("Input", { value: name, placeholder: "Name" })
        .id("name")
        .onInput((event) => setName(event.value))
        .onSubmit((event) => setSubmitted(event.value)),
    )
    .child(kit("Textarea", { defaultValue: "draft" }).id("notes"))
    .child("name=" + name + ";submitted=" + submitted);
}

export default async function main(app) {
  await app.openWindow({ title: "Kit fields", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_input_edits_and_submits_through_js(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_FIELDS_APP);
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
        redraw(&mut visual);

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(initial.contains("\"component\":\"Input\""), "{initial}");
        assert!(initial.contains("name=;submitted=none"), "{initial}");

        let input = element_center(&shared, "name");
        visual.simulate_click(input, Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        visual.simulate_input("Ada");
        cx.run_until_parked();
        let typed = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after typing: {error}"),
        };
        assert!(typed.contains("name=Ada"), "typing did not reach JS: {typed}");

        redraw(&mut visual);
        visual.simulate_keystrokes("enter");
        cx.run_until_parked();
        let submitted = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after submit: {error}"),
        };
        assert!(
            submitted.contains("submitted=Ada"),
            "submit did not reach JS: {submitted}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_RELOAD_INPUT_V1: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [typed, setTyped] = useState("none");
  const [selection, setSelection] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      kit("Input", { defaultValue: "" })
        .id("field")
        .w(300)
        .onInput((event) => {
          setTyped(event.value);
          setSelection(event.selection.start + "-" + event.selection.end);
        }),
    )
    .child("version=one")
    .child("typed=" + typed)
    .child("selection=" + selection);
}

export default function main(app) {
  app.openWindow({ title: "Reload kit input", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    const KIT_RELOAD_INPUT_V2: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [typed, setTyped] = useState("none");
  const [selection, setSelection] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      kit("Input", { defaultValue: "other" })
        .id("field")
        .w(300)
        .onInput((event) => {
          setTyped(event.value);
          setSelection(event.selection.start + "-" + event.selection.end);
        }),
    )
    .child("version=two")
    .child("typed=" + typed)
    .child("selection=" + selection);
}

export default function main(app) {
  app.openWindow({ title: "Reload kit input", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn reload_preserves_kit_input_text_caret_and_focus(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(KIT_RELOAD_INPUT_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let window_handle = windows[0];
        let mut visual = VisualTestContext::from_window(window_handle, cx);
        visual.run_until_parked();
        redraw(&mut visual);

        let field = element_center(&shared, "field");
        visual.simulate_click(field, Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        visual.simulate_input("hi");
        cx.run_until_parked();
        let typed = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after typing: {error}"),
        };
        assert!(typed.contains("typed=hi"), "{typed}");
        assert!(typed.contains("selection=2-2"), "{typed}");
        redraw(&mut visual);
        visual.simulate_keystrokes("left");
        cx.run_until_parked();

        write(KIT_RELOAD_INPUT_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        visual.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "the window is reused, not reopened");
        assert_eq!(windows[0], window_handle, "same GPUI window survives reload");
        let reloaded = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(reloaded.contains("version=two"), "{reloaded}");
        assert!(reloaded.contains("typed=hi"), "hook state must survive: {reloaded}");
        assert!(reloaded.contains("\"component\":\"Input\""), "{reloaded}");

        redraw(&mut visual);
        cx.run_until_parked();
        visual.simulate_input("!");
        cx.run_until_parked();
        let edited = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload edit: {error}"),
        };
        assert!(
            edited.contains("typed=h!i"),
            "kit input text and caret must survive reload: {edited}"
        );
        assert!(edited.contains("selection=2-2"), "{edited}");
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_SELECT_VIEW_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [value, setValue] = useState(null);
  const options = [
    { value: "one", label: "One" },
    { value: "two", label: "Two" },
  ];
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .size(400, 300)
    .child(
      kit("Select", { options, value, placeholder: "Pick", searchable: true })
        .id("pick")
        .onChange((event) => setValue(event.value)),
    )
    .child(
      kit("Combobox", { options, value })
        .id("combo")
        .onChange((event) => setValue(event.value)),
    )
    .child("value=" + value);
}

export default async function main(app) {
  await app.openWindow({ title: "Kit selects", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_selectors_render_open_and_sync_controlled_values(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_SELECT_VIEW_APP);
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
        redraw(&mut visual);

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(initial.contains("\"component\":\"Select\""), "{initial}");
        assert!(initial.contains("\"component\":\"Combobox\""), "{initial}");
        assert!(initial.contains("value=null"), "{initial}");

        let select_trigger = element_center(&shared, "pick");
        visual.simulate_click(select_trigger, Modifiers::none());
        visual.run_until_parked();
        redraw(&mut visual);
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();

        // Every JS render allocates fresh handler ids, so read the handler
        // from a render made immediately before the dispatch.
        let current = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed before change: {error}"),
        };
        let tree: serde_json::Value = match serde_json::from_str(&current) {
            Ok(value) => value,
            Err(error) => panic!("render JSON invalid: {error}: {current}"),
        };
        let change = match find_handler(&tree, "pick", "change") {
            Some(handler) => handler,
            None => panic!("select has no change handler: {current}"),
        };

        cx.update(|cx| shared.dispatch(1, change, r#"{"value":"two"}"#, cx));
        cx.run_until_parked();
        redraw(&mut visual);
        let updated = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after change: {error}"),
        };
        assert!(updated.contains("value=two"), "{updated}");
        assert!(!updated.contains("korvid:"), "unexpected error render: {updated}");

        let combo_trigger = element_center(&shared, "combo");
        visual.simulate_click(combo_trigger, Modifiers::none());
        visual.run_until_parked();
        redraw(&mut visual);
        visual.simulate_keystrokes("escape");
        visual.run_until_parked();
        let after_combo = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after combobox: {error}"),
        };
        assert!(
            !after_combo.contains("korvid:"),
            "unexpected error render: {after_combo}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_OVERLAY_VIEW_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [log, setLog] = useState("none");
  return div()
    .flex()
    .flexCol()
    .gap(8)
    .size(400, 300)
    .child(
      kit("Tooltip", { label: "Help", text: "Shows help" })
        .id("tip")
        .onClick(() => setLog("tip")),
    )
    .child(
      kit("Popover", { label: "More", anchor: "bottomCenter" })
        .id("pop")
        .child(div().id("popup-body").child("Popup body")),
    )
    .child(
      kit("Dialog", { label: "Delete", title: "Confirm", text: "Really?", confirm: true })
        .id("dlg")
        .onConfirm(() => setLog("ok"))
        .onCancel(() => setLog("cancel")),
    )
    .child(
      kit("Notification", { label: "Notify", message: "Saved", kind: "success" })
        .id("note")
        .onClose(() => setLog("closed")),
    )
    .child("log=" + log);
}

export default async function main(app) {
  await app.openWindow({ title: "Kit overlays", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_overlays_render_and_open_their_surfaces(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_OVERLAY_VIEW_APP);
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
        redraw(&mut visual);

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        for component in ["Tooltip", "Popover", "Dialog", "Notification"] {
            assert!(
                initial.contains(&format!("\"component\":\"{component}\"")),
                "missing {component}: {initial}"
            );
        }
        assert!(!initial.contains("korvid:"), "{initial}");

        let tip = element_center(&shared, "tip");
        visual.simulate_click(tip, Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let after_tip = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after tooltip click: {error}"),
        };
        assert!(after_tip.contains("log=tip"), "{after_tip}");

        redraw(&mut visual);
        let note = element_center(&shared, "note");
        visual.simulate_click(note, Modifiers::none());
        visual.run_until_parked();
        redraw(&mut visual);

        redraw(&mut visual);
        let pop = element_center(&shared, "pop");
        visual.simulate_click(pop, Modifiers::none());
        visual.run_until_parked();
        redraw(&mut visual);
        visual.simulate_click(point(px(380.0), px(285.0)), Modifiers::none());
        visual.run_until_parked();
        redraw(&mut visual);

        let dlg = element_center(&shared, "dlg");
        visual.simulate_click(dlg, Modifiers::none());
        visual.run_until_parked();
        redraw(&mut visual);
        let after_dialog = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after dialog click: {error}"),
        };
        assert!(!after_dialog.contains("korvid:"), "{after_dialog}");
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_MARKDOWN_VIEW_APP: &str = r##"
import { div, kit } from "korvid";

function App() {
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      kit("Markdown", {
        text: "# Heading\n\nSome **bold** and [a link](https://example.com).\n\n- one\n- two",
        selectable: true,
      })
        .id("md"),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Kit markdown", width: 400, height: 300 }, App);
}
"##;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_markdown_renders_rich_text(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_MARKDOWN_VIEW_APP);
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
        redraw(&mut visual);

        let rendered = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            rendered.contains("\"component\":\"Markdown\""),
            "unexpected render: {rendered}"
        );
        assert!(!rendered.contains("korvid:"), "unexpected error render: {rendered}");
        assert!(
            shared.element_bounds_json(1, "md").is_some(),
            "the markdown view was not measured"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_LAYOUT_VIEW_APP: &str = r#"
import { div, kit } from "korvid";

function App() {
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      kit("Resizable", { orientation: "horizontal", sizes: [150, 100] })
        .id("split")
        .child(div().id("left").child("Left"))
        .child(div().id("right").child("Right")),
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
        .child(div().id("a").child("A"))
        .child(div().id("b").child("B")),
    )
    .child(div().size(400, 120));
}

export default async function main(app) {
  await app.openWindow({ title: "Kit layout", width: 400, height: 300 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_resizable_and_grid_render(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_LAYOUT_VIEW_APP);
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
        redraw(&mut visual);

        let rendered = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            rendered.contains("\"component\":\"Resizable\""),
            "unexpected render: {rendered}"
        );
        assert!(
            rendered.contains("\"component\":\"Grid\""),
            "unexpected render: {rendered}"
        );
        assert!(!rendered.contains("korvid:"), "unexpected error render: {rendered}");
        assert!(
            shared.element_bounds_json(1, "grid").is_some(),
            "the grid was not measured"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_COMPOSITE_VIEW_APP: &str = r#"
import { div, kit, useState } from "korvid";

function App() {
  const [selected, setSelected] = useState("none");
  const [toggled, setToggled] = useState("none");
  const [source, setSource] = useState("let x = 1;");
  const [typed, setTyped] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 700)
    .child(
      kit("Chart", {
        kind: "bar",
        data: [
          { label: "A", value: 1 },
          { label: "B", value: 2 },
        ],
        yAxis: true,
      })
        .id("chart")
        .h(120),
    )
    .child(
      kit("Table", {
        columns: [
          { key: "name", label: "Name" },
          { key: "age", label: "Age", align: "right" },
        ],
        rows: [{ name: "Ada", age: 36 }, ["Grace", 85]],
        caption: "People",
      }).id("table"),
    )
    .child(
      kit("Tree", {
        items: [
          { id: "src", label: "src", children: [{ id: "main", label: "main.js" }] },
          { id: "readme", label: "README.md" },
        ],
        defaultSelected: "readme",
      })
        .id("tree")
        .h(120)
        .onSelect((event) => setSelected(event.id === null ? "null" : event.id))
        .onToggle((event) => setToggled(event.id + ":" + event.expanded)),
    )
    .child(
      kit("CodeEditor", { value: source, language: "javascript", lineNumbers: true })
        .id("editor")
        .h(120)
        .onInput((event) => {
          setSource(event.value);
          setTyped(event.value.length);
        }),
    )
    .child(
      "selected=" + selected + ";toggled=" + toggled + ";source=" + source + ";typed=" + typed,
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Kit composite", width: 400, height: 700 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_composite_components_render(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_COMPOSITE_VIEW_APP);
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
        redraw(&mut visual);

        let rendered = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        for component in ["Chart", "Table", "Tree", "CodeEditor"] {
            assert!(
                rendered.contains(&format!("\"component\":\"{component}\"")),
                "missing {component} in render: {rendered}"
            );
        }
        assert!(!rendered.contains("korvid:"), "unexpected error render: {rendered}");
        for id in ["chart", "table", "tree", "editor"] {
            assert!(
                shared.element_bounds_json(1, id).is_some(),
                "element `{id}` was not measured"
            );
        }

        // Row 0 (src) is a folder: a click toggles expansion and selects it.
        let tree_origin = element_origin(&shared, "tree");
        visual.simulate_click(
            point(tree_origin.x + px(40.0), tree_origin.y + px(12.0)),
            Modifiers::none(),
        );
        visual.run_until_parked();
        cx.run_until_parked();
        let toggled = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after tree toggle: {error}"),
        };
        assert!(
            toggled.contains("toggled=src:true"),
            "tree toggle did not reach JS: {toggled}"
        );
        assert!(
            toggled.contains("selected=src"),
            "tree folder click did not select: {toggled}"
        );

        // Row 1 (main) is now visible after the folder expanded.
        redraw(&mut visual);
        visual.simulate_click(
            point(tree_origin.x + px(40.0), tree_origin.y + px(36.0)),
            Modifiers::none(),
        );
        visual.run_until_parked();
        cx.run_until_parked();
        let selected = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after tree select: {error}"),
        };
        assert!(
            selected.contains("selected=main"),
            "tree selection did not reach JS: {selected}"
        );

        // The code editor routes edits through `input` with the full value.
        redraw(&mut visual);
        let editor = element_center(&shared, "editor");
        visual.simulate_click(editor, Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        visual.simulate_input("z");
        cx.run_until_parked();
        let edited = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after editor input: {error}"),
        };
        assert!(edited.contains("typed=11"), "editor input did not reach JS: {edited}");
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    const KIT_DOCK_VIEW_APP: &str = r#"
import { div, h, kit, useState } from "korvid";

function Files() {
  const [count, setCount] = useState(0);
  return div()
    .flex()
    .flexCol()
    .gap(4)
    .child("Files panel")
    .child(
      div()
        .id("bump")
        .child("bump=" + count)
        .onClick(() => setCount((n) => n + 1)),
    );
}

function Editor() {
  return div().child("Editor panel");
}

function Terminal() {
  return div().child("Terminal panel");
}

function App() {
  const [layout, setLayout] = useState("none");
  const [layoutState, setLayoutState] = useState(null);
  const [events, setEvents] = useState(0);
  const initialLayout = {
    center: {
      split: "horizontal",
      sizes: [220, null],
      children: [{ tabs: ["files"] }, { tabs: ["editor"] }],
    },
    bottom: { layout: { tabs: ["terminal"] }, size: 140, open: true },
  };
  return div()
    .flex()
    .flexCol()
    .size(600, 480)
    .child(
      kit("Dock", {
        panels: [
          { id: "files", title: "Files" },
          { id: "editor", title: "Editor", closable: false },
          { id: "terminal", title: "Terminal" },
        ],
        layout: layoutState === null ? initialLayout : layoutState,
      })
        .id("dock")
        .size(600, 440)
        .child(h(Files))
        .child(h(Editor))
        .child(h(Terminal))
        .onLayout((event) => {
          setLayout(JSON.stringify(event.layout));
          setLayoutState(event.layout);
          setEvents((n) => n + 1);
        }),
    )
    .child("layout=" + layout + ";events=" + events);
}

export default async function main(app) {
  await app.openWindow({ title: "Kit dock", width: 600, height: 480 }, App);
}
"#;

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn kit_dock_renders_panels_and_reports_user_layout_changes(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", KIT_DOCK_VIEW_APP);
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
        redraw(&mut visual);

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(initial.contains("\"component\":\"Dock\""), "{initial}");
        assert!(!initial.contains("korvid:"), "unexpected error render: {initial}");
        assert!(
            initial.contains("layout=none;events=0"),
            "programmatic layout apply must not echo onLayout: {initial}"
        );
        assert!(
            shared.element_bounds_json(1, "dock").is_some(),
            "the dock was not measured"
        );
        assert!(
            shared.element_bounds_json(1, "bump").is_some(),
            "the active panel body was not rendered"
        );

        // Panel content runs the normal event/state path.
        let bump = element_center(&shared, "bump");
        visual.simulate_click(bump, Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let clicked = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after panel click: {error}"),
        };
        assert!(clicked.contains("bump=1"), "panel click did not reach JS: {clicked}");

        // A user toggling a dock reports the live layout through `onLayout`.
        redraw(&mut visual);
        let area = match shared.test_dock_area(1, "dock") {
            Some(area) => area,
            None => panic!("dock area was not registered"),
        };
        visual.update(|window, cx| {
            area.update(cx, |area, cx| {
                area.toggle_dock(gpui_component::dock::DockPlacement::Bottom, window, cx);
            });
        });
        visual.run_until_parked();
        cx.run_until_parked();
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after dock toggle: {error}"),
        };
        assert!(
            after.contains("\\\"open\\\":false"),
            "dock toggle did not report layout: {after}"
        );
        assert!(
            after.contains("events=1"),
            "the controlled layout round trip echoed: {after}"
        );
        assert!(
            after.contains("bump=1"),
            "panel content state lost after layout event: {after}"
        );
        // Feeding the reported layout back must settle without another event.
        redraw(&mut visual);
        visual.run_until_parked();
        cx.run_until_parked();
        let settled = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after controlled apply: {error}"),
        };
        assert!(
            settled.contains("events=1"),
            "controlled layout replay must not emit again: {settled}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn reload_preserves_kit_dock_layout_and_panels(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        if let Err(error) = std::fs::write(&main_path, KIT_DOCK_VIEW_APP) {
            panic!("write main.js: {error}");
        }
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "dock-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();
        redraw(&mut visual);

        let area = match shared.test_dock_area(1, "dock") {
            Some(area) => area,
            None => panic!("dock area was not registered"),
        };
        visual.update(|window, cx| {
            area.update(cx, |area, cx| {
                area.toggle_dock(gpui_component::dock::DockPlacement::Bottom, window, cx);
            });
        });
        visual.run_until_parked();
        cx.run_until_parked();
        redraw(&mut visual);
        assert!(
            !shared
                .test_dock_area(1, "dock")
                .map(|area| visual
                    .update(|_window, cx| area.read(cx).is_dock_open(gpui_component::dock::DockPlacement::Bottom)))
                .unwrap_or(true),
            "bottom dock should be closed before reload"
        );

        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        visual.run_until_parked();
        redraw(&mut visual);

        let reloaded = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(reloaded.contains("\"component\":\"Dock\""), "{reloaded}");
        assert!(
            shared.element_bounds_json(1, "dock").is_some(),
            "dock not measured after reload"
        );
        let still_closed = shared
            .test_dock_area(1, "dock")
            .map(|area| {
                visual.update(|_window, cx| area.read(cx).is_dock_open(gpui_component::dock::DockPlacement::Bottom))
            })
            .unwrap_or(false);
        assert!(!still_closed, "the live dock layout must survive a realm reload");
        drop(visual);
        cx.run_until_parked();
    }

    const OVERFLOW_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  await app.openWindow({ title: "Scroll", width: 400, height: 300 }, () =>
    div()
      .size(400, 300)
      .child(div().id("scroller").size(200, 100).overflowYScroll().child(div().size(200, 400).child("tall"))),
  );
}
"#;

    #[gpui::test]
    fn overflow_containers_track_a_persistent_scroll_handle(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", OVERFLOW_APP);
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
        redraw(&mut visual);
        let handle = shared.scroll_handle_for(1, "scroller");
        handle.set_offset(point(px(0.0), px(-40.0)));
        redraw(&mut visual);
        assert_eq!(
            handle.offset().y,
            px(-40.0),
            "the overflow scroll handle keeps its offset"
        );
        drop(visual);
        cx.run_until_parked();
    }

    #[cfg(feature = "kit")]
    #[gpui::test]
    fn window_roots_are_wrapped_in_the_kit_root(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", CLICK_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        assert!(
            cx.update(|cx| cx.try_global::<gpui_component::Theme>().is_some()),
            "launch must initialize gpui-component"
        );
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let root = match windows[0].downcast::<gpui_base::Root>() {
            Some(root) => root,
            None => panic!("window root is not wrapped in gpui_base::Root"),
        };
        cx.update(|cx| {
            let root = match root.read(cx) {
                Ok(root) => root,
                Err(error) => panic!("root read failed: {error:#}"),
            };
            assert!(
                root.view().clone().downcast::<super::JsView>().is_ok(),
                "the kit root must wrap the window's JsView"
            );
        });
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

    const FRAME_APP: &str = r#"
import { div, useEffect, useState } from "korvid";

function App() {
  const [frame, setFrame] = useState("waiting");
  useEffect(() => {
    requestAnimationFrame((timestamp) => {
      setFrame(typeof timestamp === "number" && timestamp >= 0 ? "frame-ok" : "frame-bad");
    });
  }, []);
  return div().flex().flexCol().size(400, 300).child(frame);
}

export default async function main(app) {
  await app.openWindow({ title: "Frames", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn animation_frames_reach_the_gpui_frame_loop(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", FRAME_APP);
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
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();

        let initial = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(initial.contains("waiting"), "unexpected first tree: {initial}");

        visual.update(|window, cx| {
            window.simulate_next_frame(cx);
        });
        visual.run_until_parked();

        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(json.contains("frame-ok"), "animation frame did not run: {json}");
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

        visual.simulate_keystrokes("secondary-a secondary-c");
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

        visual.simulate_keystrokes("secondary-v");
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

        visual.simulate_keystrokes("secondary-a backspace");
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
import { assets, canvas, div, img, path, rgb, svg } from "korvid";

function App() {
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(img("assets/pixel.png").size(10, 10).objectFit("cover"))
    .child(img().data(assets.read("assets/pixel.png"), "image/png").size(10, 10))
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
        assert_eq!(children.len(), 4, "unexpected tree: {json}");
        assert_eq!(children[0]["type"], "img");
        assert_eq!(children[0]["props"]["src"], "assets/pixel.png");
        assert_eq!(children[0]["props"]["objectFit"], "cover");
        assert_eq!(children[1]["type"], "img");
        assert_eq!(children[1]["props"]["mimeType"], "image/png");
        assert!(children[1]["props"]["data"].is_string(), "{json}");
        assert_eq!(children[2]["type"], "svg");
        assert_eq!(children[2]["props"]["path"], "icons/check.svg");
        assert_eq!(children[3]["type"], "canvas");
        let paint_id = match children[3]["props"]["paint"].as_u64() {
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

    const A11Y_APP: &str = r#"
import { div } from "korvid";

function App() {
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      div()
        .id("save")
        .role("button")
        .accessibilityId("save-button")
        .ariaLabel("Save document")
        .ariaDescription("Saves the file")
        .ariaKeyshortcuts("Ctrl+S")
        .ariaSelected(true)
        .ariaExpanded(false)
        .ariaToggled("mixed")
        .ariaValue("draft")
        .ariaPlaceholder("hint")
        .ariaNumericValue(1.5)
        .ariaNumericValueStep(0.5)
        .ariaMinNumericValue(0)
        .ariaMaxNumericValue(10)
        .ariaOrientation("vertical")
        .ariaLevel(2)
        .ariaPositionInSet(1)
        .ariaSizeOfSet(2)
        .ariaRowIndex(0)
        .ariaColumnIndex(1)
        .ariaRowCount(2)
        .ariaColumnCount(3)
        .onA11yAction("increment", () => {})
        .onA11yAction("expand", () => {})
        .size(200, 40)
        .child("Save"),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Accessibility", width: 400, height: 300 }, App);
}
"#;

    fn a11y_tree(cx: &mut gpui::VisualTestContext) -> serde_json::Value {
        let json = match cx.update(|window, _cx| window.debug_a11y_tree_json()) {
            Some(json) => json,
            None => panic!("accessibility tree was not captured"),
        };
        match serde_json::from_str(&json) {
            Ok(value) => value,
            Err(error) => panic!("accessibility tree is not JSON: {error}: {json}"),
        }
    }

    fn launch_with_accessibility(cx: &mut gpui::TestAppContext, source: &str) -> (Shared, gpui::VisualTestContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", source);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.simulate_accessibility_activation();
        visual.run_until_parked();
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        (shared, visual)
    }

    #[gpui::test]
    fn accessibility_properties_reach_the_accesskit_tree(cx: &mut gpui::TestAppContext) {
        let (_shared, mut visual) = launch_with_accessibility(cx, A11Y_APP);
        let tree = a11y_tree(&mut visual);
        let nodes = match tree["nodes"].as_object() {
            Some(nodes) => nodes,
            None => panic!("a11y tree has no nodes: {tree}"),
        };
        let save = match nodes.values().find(|node| node["aria"]["label"] == "Save document") {
            Some(node) => node,
            None => panic!("labeled node not in a11y tree: {tree}"),
        };
        assert_eq!(save["aria"]["role"], "Button");
        assert_eq!(save["aria"]["description"], "Saves the file");
        assert_eq!(save["aria"]["keyboard_shortcut"], "Ctrl+S");
        assert_eq!(save["aria"]["selected"], true);
        assert_eq!(save["aria"]["expanded"], false);
        assert_eq!(save["aria"]["toggled"], "Mixed");
        assert_eq!(save["aria"]["value"], "draft");
        assert_eq!(save["aria"]["placeholder"], "hint");
        assert_eq!(save["aria"]["numeric_value"], 1.5);
        assert_eq!(save["aria"]["numeric_value_step"], 0.5);
        assert_eq!(save["aria"]["min_numeric_value"], 0.0);
        assert_eq!(save["aria"]["max_numeric_value"], 10.0);
        assert_eq!(save["aria"]["orientation"], "Vertical");
        assert_eq!(save["aria"]["level"], 2);
        assert_eq!(save["aria"]["position_in_set"], 1);
        assert_eq!(save["aria"]["size_of_set"], 2);
        assert_eq!(save["aria"]["row_index"], 0);
        assert_eq!(save["aria"]["column_index"], 1);
        assert_eq!(save["aria"]["row_count"], 2);
        assert_eq!(save["aria"]["column_count"], 3);
        let actions = match save["aria"]["on_action"].as_array() {
            Some(actions) => actions,
            None => panic!("node has no a11y actions: {save}"),
        };
        assert!(actions.contains(&serde_json::json!("Increment")), "{actions:?}");
        assert!(actions.contains(&serde_json::json!("Expand")), "{actions:?}");
        drop(visual);
        cx.run_until_parked();
    }

    const INPUT_A11Y_APP: &str = r#"
import { div, input } from "korvid";

function App() {
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      input()
        .id("name")
        .w(300)
        .h(30)
        .ariaLabel("Your name field")
        .defaultValue("Ada")
        .placeholder("Type a name"),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Input a11y", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn text_input_exposes_its_role_value_and_placeholder(cx: &mut gpui::TestAppContext) {
        let (_shared, mut visual) = launch_with_accessibility(cx, INPUT_A11Y_APP);
        let tree = a11y_tree(&mut visual);
        let nodes = match tree["nodes"].as_object() {
            Some(nodes) => nodes,
            None => panic!("a11y tree has no nodes: {tree}"),
        };
        let field = match nodes.values().find(|node| node["aria"]["label"] == "Your name field") {
            Some(node) => node,
            None => panic!("input node not in a11y tree: {tree}"),
        };
        assert_eq!(field["aria"]["role"], "TextInput");
        assert_eq!(field["aria"]["value"], "Ada");
        assert_eq!(field["aria"]["placeholder"], "Type a name");
        drop(visual);
        cx.run_until_parked();
    }

    const LIST_APP: &str = r#"
import { div, h, uniformList, useState } from "korvid";

let renderCount = 0;
const rowTexts = {};

function Row(props) {
  const [clicks, setClicks] = useState(0);
  renderCount += 1;
  const label = "row " + props.index + " clicks " + clicks;
  rowTexts[props.index] = label;
  return div()
    .id("row-" + props.index)
    .h(20)
    .w(200)
    .child(label)
    .onClick(() => {
      props.onPick(props.index);
      setClicks((n) => n + 1);
    });
}

function App() {
  const [reported, setReported] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      uniformList()
        .id("rows")
        .w(200)
        .h(100)
        .count(1000)
        .renderItem((index) =>
          h(Row, { index, onPick: (picked) => setReported("picked " + picked) }),
        ),
    )
    .child(
      div()
        .id("report")
        .h(30)
        .w(200)
        .onClick(() => setReported("renders=" + renderCount + " row0=" + rowTexts[0]))
        .child("reported=" + reported),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "List", width: 400, height: 300 }, App);
}
"#;

    fn rendered_report(shared: &Shared) -> String {
        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        let tree: serde_json::Value = match serde_json::from_str(&json) {
            Ok(tree) => tree,
            Err(error) => panic!("render json is not valid: {error}: {json}"),
        };
        match tree["children"][1]["children"][0].as_str() {
            Some(text) => text.to_owned(),
            None => panic!("report element has no text: {json}"),
        }
    }

    fn redraw(cx: &mut gpui::VisualTestContext) {
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn uniform_list_virtualizes_rows_and_keeps_item_state(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", LIST_APP);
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

        visual.simulate_click(point(px(50.0), px(115.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let report = rendered_report(&shared);
        let rest = match report.strip_prefix("reported=renders=") {
            Some(rest) => rest,
            None => panic!("unexpected report text: {report}"),
        };
        let (rendered, row0) = match rest.split_once(" row0=") {
            Some(parts) => parts,
            None => panic!("unexpected report text: {report}"),
        };
        let rendered: usize = match rendered.parse() {
            Ok(count) => count,
            Err(_) => panic!("unexpected render count: {report}"),
        };
        assert!(
            rendered > 0 && rendered < 100,
            "1000 rows must not all render: {report}"
        );
        assert_eq!(row0, "row 0 clicks 0", "unexpected row zero: {report}");

        redraw(&mut visual);
        visual.simulate_click(point(px(50.0), px(10.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let picked = rendered_report(&shared);
        assert_eq!(picked, "reported=picked 0", "row click did not reach JS: {picked}");

        redraw(&mut visual);
        visual.simulate_click(point(px(50.0), px(115.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let report = rendered_report(&shared);
        assert!(
            report.ends_with(" row0=row 0 clicks 1"),
            "item hook state did not survive the parent re-render: {report}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const SCROLL_LIST_APP: &str = r#"
import { div, h, uniformList, useWindow } from "korvid";

function Row(props) {
  return div().id("row-" + props.index).h(20).w(200).child("row " + props.index);
}

function App() {
  const win = useWindow();
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      uniformList()
        .id("rows")
        .w(200)
        .h(100)
        .count(1000)
        .renderItem((index) => h(Row, { index }))
        .decorate((info) =>
          div()
            .id("deco-" + info.itemCount + "-" + Math.round(info.itemHeight) + "-" + info.visibleStart)
            .child("deco"),
        ),
    )
    .child(
      div()
        .id("top")
        .w(200)
        .h(30)
        .onClick(() => win.scrollListToItem("rows", 500, { strategy: "top" }))
        .child("top"),
    )
    .child(
      div()
        .id("bottom")
        .w(200)
        .h(30)
        .onClick(() => win.scrollListToItem("rows", 999, { strategy: "bottom", offset: 1, strict: true }))
        .child("bottom"),
    );
}

export default async function main(app) {
  await app.openWindow({ title: "Scroll list", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn programmatic_list_scroll_changes_the_visible_rows(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", SCROLL_LIST_APP);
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

        for _ in 0..3 {
            redraw(&mut visual);
            visual.run_until_parked();
            cx.run_until_parked();
        }
        assert!(
            shared.element_bounds_json(1, "row-0").is_some(),
            "initial layout must render the first row"
        );
        assert!(
            shared.element_bounds_json(1, "row-500").is_none(),
            "the list must not render row 500 initially"
        );
        assert!(
            shared.element_bounds_json(1, "deco-1000-20-0").is_some(),
            "the decoration should render with the initial visible range"
        );

        visual.simulate_click(point(px(50.0), px(115.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        for _ in 0..4 {
            redraw(&mut visual);
            visual.run_until_parked();
            cx.run_until_parked();
        }
        assert!(
            shared.element_bounds_json(1, "row-500").is_some(),
            "scrollListToItem should bring row 500 into view"
        );
        assert!(
            shared.element_bounds_json(1, "row-0").is_none(),
            "row 0 should unmount after scrolling away"
        );
        assert!(
            shared.element_bounds_json(1, "deco-1000-20-500").is_some(),
            "the decoration should follow the scrolled visible range"
        );

        visual.simulate_click(point(px(50.0), px(145.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        for _ in 0..4 {
            redraw(&mut visual);
            visual.run_until_parked();
            cx.run_until_parked();
        }
        assert!(
            shared.element_bounds_json(1, "row-999").is_some(),
            "a bottom strategy should bring the last row into view"
        );
        assert!(
            shared.element_bounds_json(1, "row-500").is_none(),
            "row 500 should unmount after scrolling to the bottom"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const MEASURE_APP: &str = r#"
import { div, useEffect, useState, useWindow } from "korvid";

function App() {
  const win = useWindow();
  const [text, setText] = useState("waiting");
  useEffect(() => {
    win.measure("box", (bounds) => {
      if (bounds === null) {
        setText("no-bounds");
      } else {
        setText(
          "measured " + bounds.origin.x + "," + bounds.origin.y + " " + bounds.size.width + "x" + bounds.size.height,
        );
      }
    });
  }, []);
  return div()
    .flex()
    .flexCol()
    .p(10)
    .size(400, 300)
    .child(div().id("box").w(100).h(50))
    .child(div().id("label").child(text));
}

export default async function main(app) {
  await app.openWindow({ title: "Measure", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn element_bounds_and_measure_callbacks_follow_layout(cx: &mut gpui::TestAppContext) {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", MEASURE_APP);
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("host preparation failed: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();

        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();

        let box_json = match shared.element_bounds_json(1, "box") {
            Some(json) => json,
            None => panic!("the fixed-size box was not measured"),
        };
        let bounds: serde_json::Value = match serde_json::from_str(&box_json) {
            Ok(value) => value,
            Err(error) => panic!("invalid bounds JSON: {error}: {box_json}"),
        };
        assert_eq!(bounds["origin"]["x"], 10.0);
        assert_eq!(bounds["origin"]["y"], 10.0);
        assert_eq!(bounds["size"]["width"], 100.0);
        assert_eq!(bounds["size"]["height"], 50.0);
        assert!(
            shared.element_bounds_json(1, "label").is_some(),
            "auto-sized labels are measured too"
        );

        for _ in 0..4 {
            visual.run_until_parked();
            cx.run_until_parked();
        }
        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed: {error}"),
        };
        assert!(
            json.contains("measured 10,10 100x50"),
            "the measure callback did not receive the layout bounds: {json}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    fn descriptor_text(value: &serde_json::Value) -> String {
        if let Some(text) = value.as_str() {
            return text.to_owned();
        }
        if let Some(array) = value.as_array() {
            return array.iter().map(descriptor_text).collect();
        }
        if let Some(object) = value.as_object()
            && let Some(children) = object.get("children")
        {
            return descriptor_text(children);
        }
        String::new()
    }

    fn find_handler(value: &serde_json::Value, id: &str, event: &str) -> Option<u64> {
        if value["id"].as_str() == Some(id) {
            return value["events"][event].as_u64();
        }
        let children = value["children"].as_array()?;
        children.iter().find_map(|child| find_handler(child, id, event))
    }

    #[gpui::test]
    fn react_uniform_list_virtualizes_and_keeps_item_state(cx: &mut gpui::TestAppContext) {
        let repository = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let example_src = repository.join("examples").join("react").join("src");
        let fixture_dir = repository.join("crates").join("cli").join("fixtures").join("react-npm");

        let cache = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("cache temp dir: {error}"),
        };
        let store = deps::Store::open(cache.path());
        let extract = |name: &str, version: &str| -> std::path::PathBuf {
            let key = format!("{name}@{version}");
            let tarball = fixture_dir.join(format!("{name}-{version}.tgz"));
            let bytes = match std::fs::read(&tarball) {
                Ok(bytes) => bytes,
                Err(error) => panic!("read {}: {error}", tarball.display()),
            };
            let integrity = deps::sri_sha512(&bytes);
            match store.extract_package(&key, &integrity, &bytes) {
                Ok(dir) => dir,
                Err(error) => panic!("extract {key}: {error}"),
            }
        };
        let react_dir = extract("react", "19.3.1");
        let reconciler_dir = extract("react-reconciler", "0.34.0");
        let refresh_dir = extract("react-refresh", "0.17.0");
        let scheduler_dir = extract("scheduler", "0.28.0");

        let project = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("project temp dir: {error}"),
        };
        let root = project.path();
        let src_dir = root.join("src");
        if let Err(error) = std::fs::create_dir_all(&src_dir) {
            panic!("create src: {error}");
        }
        for relative in [
            "app.jsx",
            "components.jsx",
            "elements.jsx",
            "refresh.js",
            "refresh.prod.js",
            "renderer.js",
            "state.js",
        ] {
            let bytes = match std::fs::read(example_src.join(relative)) {
                Ok(bytes) => bytes,
                Err(error) => panic!("read examples/react/src/{relative}: {error}"),
            };
            if let Err(error) = std::fs::write(src_dir.join(relative), bytes) {
                panic!("write src/{relative}: {error}");
            }
        }
        let main = r#"
import { react, reactListElement } from "./app.jsx";

export default async function main(app) {
  await app.openWindow({ title: "React list", width: 400, height: 300 }, react.component(reactListElement));
}
"#;
        if let Err(error) = std::fs::write(src_dir.join("main.js"), main) {
            panic!("write src/main.js: {error}");
        }

        let react_prefix = "node_modules/.korvid/react@19.3.1/node_modules/react/".to_owned();
        let reconciler_prefix =
            "node_modules/.korvid/react-reconciler@0.34.0/node_modules/react-reconciler/".to_owned();
        let refresh_prefix = "node_modules/.korvid/react-refresh@0.17.0/node_modules/react-refresh/".to_owned();
        let scheduler_prefix = "node_modules/.korvid/scheduler@0.28.0/node_modules/scheduler/".to_owned();
        let react_index = format!("{react_prefix}index.js");
        let reconciler_index = format!("{reconciler_prefix}index.js");
        let refresh_runtime = format!("{refresh_prefix}runtime.js");
        let scheduler_index = format!("{scheduler_prefix}index.js");

        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "react-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: Some(DiskFs::Toggle(false)),
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: std::collections::BTreeMap::from([("korvid-refresh".to_owned(), "src/refresh.js".to_owned())]),
            resolved_imports: ResolvedImports {
                root: std::collections::BTreeMap::from([
                    ("react".to_owned(), react_index.clone()),
                    ("react-reconciler".to_owned(), reconciler_index.clone()),
                    ("scheduler".to_owned(), scheduler_index.clone()),
                    ("react-refresh/runtime".to_owned(), refresh_runtime),
                ]),
                packages: vec![ResolvedPackageImports {
                    prefix: reconciler_prefix.clone(),
                    imports: std::collections::BTreeMap::from([
                        ("react".to_owned(), react_index),
                        ("scheduler".to_owned(), scheduler_index),
                    ]),
                }],
            },
            package_roots: vec![
                DiskPackageRoot {
                    prefix: react_prefix,
                    dir: react_dir,
                    files: vec!["cjs/react.development.js".to_owned(), "index.js".to_owned()],
                    package_type: None,
                    esm_files: Vec::new(),
                },
                DiskPackageRoot {
                    prefix: reconciler_prefix,
                    dir: reconciler_dir,
                    files: vec!["cjs/react-reconciler.development.js".to_owned(), "index.js".to_owned()],
                    package_type: None,
                    esm_files: Vec::new(),
                },
                DiskPackageRoot {
                    prefix: refresh_prefix,
                    dir: refresh_dir,
                    files: vec![
                        "cjs/react-refresh-runtime.development.js".to_owned(),
                        "runtime.js".to_owned(),
                    ],
                    package_type: None,
                    esm_files: Vec::new(),
                },
                DiskPackageRoot {
                    prefix: scheduler_prefix,
                    dir: scheduler_dir,
                    files: vec!["cjs/scheduler.development.js".to_owned(), "index.js".to_owned()],
                    package_type: None,
                    esm_files: Vec::new(),
                },
            ],
            node_env: DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load react project bundle: {error}"),
        };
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
        let list = &tree["children"][0];
        assert_eq!(list["type"], "uniformList");
        assert_eq!(list["id"], "react-rows");
        assert_eq!(list["props"]["count"], 1000);
        let handler_id = match list["props"]["renderItem"].as_u64() {
            Some(handler_id) => handler_id,
            None => panic!("uniformList has no renderItem handler: {json}"),
        };

        let items = match shared.render_items(1, handler_id, 0, 2) {
            Ok(items) => items,
            Err(error) => panic!("rendering react list items failed: {error}"),
        };
        let items: serde_json::Value = match serde_json::from_str(&items) {
            Ok(items) => items,
            Err(error) => panic!("item json is not valid: {error}: {items}"),
        };
        assert_eq!(items[0]["id"], "react-row-0", "unexpected items: {items}");
        assert_eq!(items[1]["id"], "react-row-1", "unexpected items: {items}");
        assert_eq!(descriptor_text(&items[0]), "row 0 clicks 0");
        assert_eq!(descriptor_text(&items[1]), "row 1 clicks 0");

        visual.simulate_click(point(px(50.0), px(10.0)), Modifiers::none());
        visual.run_until_parked();
        cx.run_until_parked();
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render failed after click: {error}"),
        };
        assert!(after.contains("picked 0"), "row click did not reach the panel: {after}");
        let after_tree: serde_json::Value = match serde_json::from_str(&after) {
            Ok(tree) => tree,
            Err(error) => panic!("render json after click is not valid: {error}: {after}"),
        };
        let handler_id = match after_tree["children"][0]["props"]["renderItem"].as_u64() {
            Some(handler_id) => handler_id,
            None => panic!("uniformList lost its renderItem handler after click: {after}"),
        };

        let items = match shared.render_items(1, handler_id, 0, 1) {
            Ok(items) => items,
            Err(error) => panic!("re-rendering item 0 failed: {error}"),
        };
        let items: serde_json::Value = match serde_json::from_str(&items) {
            Ok(items) => items,
            Err(error) => panic!("item json after click is not valid: {error}: {items}"),
        };
        assert_eq!(
            descriptor_text(&items[0]),
            "row 0 clicks 1",
            "item state did not survive the click: {items}"
        );
        drop(visual);
        cx.run_until_parked();
    }

    const RELOAD_APP_V1: &str = r##"
import { div } from "korvid";
import { setTheme } from "korvid/kit";

function App() {
  return div().size(400, 300).child("version one");
}

export default function main(app) {
  setTheme({ mode: "dark", accent: "#123456" });
  app.openWindow({ title: "Reload", width: 400, height: 300 }, App);
}
"##;

    const RELOAD_APP_V2: &str = r#"
import { div } from "korvid";
import { getTheme } from "korvid/kit";

function App() {
  const theme = getTheme();
  return div().size(400, 300).child("version two theme=" + theme.mode + ":" + theme.accent);
}

export default function main(app) {
  app.openWindow({ title: "Reload", width: 400, height: 300 }, App);
}
"#;

    const RELOAD_APP_NO_WINDOW: &str = r#"
export default function main() {}
"#;

    #[gpui::test]
    fn reload_reuses_the_window_and_keeps_the_previous_realm_on_failure(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(RELOAD_APP_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let window_id = windows[0].window_id();
        let first = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render v1: {error}"),
        };
        assert!(first.contains("version one"), "{first}");

        // A valid edit swaps the realm into the same GPUI window.
        write(RELOAD_APP_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload v2 failed: {error}");
        }
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "the window is reused, not reopened");
        assert_eq!(windows[0].window_id(), window_id, "same GPUI window survives reload");
        let second = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render v2: {error}"),
        };
        assert!(second.contains("version two"), "{second}");
        assert!(
            second.contains("theme=dark:#123456"),
            "the kit theme must survive a realm reload: {second}"
        );

        // A failed reload keeps the previous realm live.
        write("export default function main( {");
        let error = match cx.update(|cx| shared.reload(cx, &config, &factory)) {
            Ok(()) => panic!("a syntax error must fail the reload"),
            Err(error) => error,
        };
        assert!(error.contains("src/main.js"), "{error}");
        let kept = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after failed reload: {error}"),
        };
        assert!(kept.contains("version two"), "{kept}");

        // A reload whose main opens no window closes the old window.
        write(RELOAD_APP_NO_WINDOW);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload without windows failed: {error}");
        }
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.windows()).is_empty(), "unclaimed windows are closed");
    }

    const RELOAD_SOCKET_V1: &str = r#"
import { div } from "korvid";
import net from "node:net";

export default function main(app) {
  let port = 0;
  const server = net.createServer((socket) => {
    socket.on("data", (chunk) => socket.write(chunk));
  });
  server.on("listening", () => {
    port = server.address().port;
  });
  server.listen(0, "127.0.0.1");
  app.openWindow({ title: "Reload sockets", width: 300, height: 200 }, () =>
    div().size(300, 200).child("version=one").child("port=" + port),
  );
}
"#;

    const RELOAD_SOCKET_V2: &str = r#"
import { div } from "korvid";

export default function main(app) {
  app.openWindow({ title: "Reload sockets", width: 300, height: 200 }, () =>
    div().size(300, 200).child("version=two"),
  );
}
"#;

    fn rendered_port(json: &str) -> Option<u16> {
        let rest = json.split("port=").nth(1)?;
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u16>().ok().filter(|port| *port > 0)
    }

    /// Wall-clock ceiling for a GPUI test waiting on a real socket or worker
    /// thread: the mock clock only advances what the test drives, but the
    /// threads themselves need real time to start, bind and reply, and a debug
    /// build on a loaded CI runner can be slow. The deadline is a hang guard,
    /// not a performance assertion.
    const WAIT_TIMEOUT: Duration = Duration::from_secs(20);

    /// Poll the app's rendered tree until it reports a bound port. Advancing
    /// the mock clock fires the host's pump timer that delivers socket and
    /// worker events; each pass also yields real time for the thread.
    fn wait_for_port(cx: &mut gpui::TestAppContext, shared: &Shared, message: &str) -> u16 {
        let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
        loop {
            cx.background_executor.advance_clock(Duration::from_millis(50));
            cx.run_until_parked();
            if let Ok(json) = shared.render_json(1)
                && let Some(found) = rendered_port(&json)
            {
                return found;
            }
            if std::time::Instant::now() > deadline {
                panic!("{message}: {}", shared.render_json(1).unwrap_or_else(|error| error));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[gpui::test]
    fn reload_closes_sockets_and_listeners(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(RELOAD_SOCKET_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "reload-sockets".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: Some(DiskNet::Toggle(true)),
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let port = wait_for_port(cx, &shared, "the app server should report a bound port");
        let mut client = match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => stream,
            Err(error) => panic!("connect to the app server on port {port}: {error}"),
        };
        if let Err(error) = client.set_read_timeout(Some(Duration::from_millis(500))) {
            panic!("set read timeout: {error}");
        }
        if let Err(error) = std::io::Write::write_all(&mut client, b"ping") {
            panic!("write to the app server: {error}");
        }
        // Pump the host so the server accepts the connection and attaches its
        // handlers before the realm is swapped.
        for _ in 0..10 {
            cx.background_executor.advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            let _ = shared.render_json(1);
        }

        write(RELOAD_SOCKET_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(after.contains("version=two"), "{after}");

        let mut closed = false;
        let mut buffer = [0u8; 16];
        let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
        loop {
            match std::io::Read::read(&mut client, &mut buffer) {
                Ok(0) => {
                    closed = true;
                    break;
                }
                Ok(_) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => {
                    closed = true;
                    break;
                }
            }
            if std::time::Instant::now() > deadline {
                break;
            }
            cx.background_executor.advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(closed, "reload must close accepted sockets from the old realm");

        let mut listener_closed = false;
        let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
        loop {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Err(_) => {
                    listener_closed = true;
                    break;
                }
                Ok(_) => {
                    cx.background_executor.advance_clock(Duration::from_millis(20));
                    cx.run_until_parked();
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            if std::time::Instant::now() > deadline {
                break;
            }
        }
        assert!(listener_closed, "reload must close the old realm's listener");
    }

    const RELOAD_WORKER_MAIN_V1: &str = r#"
import { div } from "korvid";
import { Worker } from "node:worker_threads";

export default function main(app) {
  let port = 0;
  const worker = new Worker("src/worker.js");
  worker.on("message", (message) => {
    port = message;
  });
  worker.on("error", (error) => {
    console.error("worker error: " + error.message);
  });
  app.openWindow({ title: "Reload worker", width: 300, height: 200 }, () =>
    div().size(300, 200).child("version=one").child("port=" + port),
  );
}
"#;

    const RELOAD_WORKER_SCRIPT: &str = r#"
import net from "node:net";
import { parentPort } from "node:worker_threads";

const server = net.createServer((socket) => {
  socket.on("data", (chunk) => socket.write(chunk));
});
server.on("listening", () => {
  parentPort.postMessage(server.address().port);
});
server.listen(0, "127.0.0.1");
parentPort.on("message", () => {});
"#;

    const RELOAD_WORKER_MAIN_V2: &str = r#"
import { div } from "korvid";

export default function main(app) {
  app.openWindow({ title: "Reload worker", width: 300, height: 200 }, () =>
    div().size(300, 200).child("version=two"),
  );
}
"#;

    #[gpui::test]
    fn reload_terminates_workers(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        let worker_path = root.join("src").join("worker.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        if let Err(error) = std::fs::write(&worker_path, RELOAD_WORKER_SCRIPT) {
            panic!("write worker.js: {error}");
        }
        if let Err(error) = std::fs::write(&main_path, RELOAD_WORKER_MAIN_V1) {
            panic!("write main.js: {error}");
        }
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "reload-workers".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: Some(DiskNet::Toggle(true)),
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let port = wait_for_port(cx, &shared, "the worker server should report a bound port");
        let client = match std::net::TcpStream::connect(("127.0.0.1", port)) {
            Ok(stream) => stream,
            Err(error) => panic!("connect to the worker server on port {port}: {error}"),
        };
        drop(client);

        if let Err(error) = std::fs::write(&main_path, RELOAD_WORKER_MAIN_V2) {
            panic!("write main.js: {error}");
        }
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(after.contains("version=two"), "{after}");

        let mut listener_closed = false;
        let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
        loop {
            match std::net::TcpStream::connect(("127.0.0.1", port)) {
                Err(_) => {
                    listener_closed = true;
                    break;
                }
                Ok(_) => {
                    cx.background_executor.advance_clock(Duration::from_millis(20));
                    cx.run_until_parked();
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            if std::time::Instant::now() > deadline {
                break;
            }
        }
        assert!(listener_closed, "reload must terminate the old realm's workers");
    }

    const RELOAD_STATE_V1: &str = r#"
import { div, createEntity, useState } from "korvid";

const store = createEntity({ count: 0 }, { key: "store" });
const scratch = createEntity(0);

function App() {
  const [count, setCount] = useState(0);
  const tick = () => {
    setCount((value) => value + 1);
    store.set({ count: store.get().count + 1 });
    scratch.set(scratch.get() + 1);
  };
  return div()
    .size(400, 300)
    .flex()
    .flexCol()
    .child("version=one")
    .child("count=" + count)
    .child("store=" + store.get().count)
    .child("scratch=" + scratch.get())
    .child(div().id("inc").size(100, 30).onClick(tick));
}

export default function main(app) {
  app.openWindow({ title: "Reload", width: 400, height: 300 }, App);
}
"#;

    const RELOAD_STATE_V2: &str = r#"
import { div, createEntity, useState } from "korvid";

const store = createEntity({ count: 100 }, { key: "store" });
const scratch = createEntity(50);

function App() {
  const [count, setCount] = useState(100);
  const tick = () => {
    setCount((value) => value + 1);
    store.set({ count: store.get().count + 1 });
    scratch.set(scratch.get() + 1);
  };
  return div()
    .size(400, 300)
    .flex()
    .flexCol()
    .child("version=two")
    .child("count=" + count)
    .child("store=" + store.get().count)
    .child("scratch=" + scratch.get())
    .child(div().id("inc").size(100, 30).onClick(tick));
}

export default function main(app) {
  app.openWindow({ title: "Reload", width: 400, height: 300 }, App);
}
"#;

    fn click_id(shared: &Shared, cx: &mut gpui::TestAppContext, window_id: u64, id: &str) {
        let json = match shared.render_json(window_id) {
            Ok(json) => json,
            Err(error) => panic!("render before click: {error}"),
        };
        let tree: serde_json::Value = match serde_json::from_str(&json) {
            Ok(tree) => tree,
            Err(error) => panic!("tree json is not valid: {error}: {json}"),
        };
        let handler = match find_handler(&tree, id, "click") {
            Some(handler) => handler,
            None => panic!("no click handler on #{id}: {json}"),
        };
        cx.update(|cx| shared.dispatch(window_id, handler, "{}", cx));
        cx.run_until_parked();
    }

    #[gpui::test]
    fn reload_preserves_hook_and_entity_state(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(RELOAD_STATE_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let window_handle = windows[0];

        click_id(&shared, cx, 1, "inc");
        click_id(&shared, cx, 1, "inc");
        let before = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render before reload: {error}"),
        };
        assert!(before.contains("version=one"), "{before}");
        assert!(before.contains("count=2"), "{before}");
        assert!(before.contains("store=2"), "{before}");
        assert!(before.contains("scratch=2"), "{before}");

        write(RELOAD_STATE_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "the window is reused, not reopened");
        assert_eq!(windows[0], window_handle, "same GPUI window survives reload");
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(after.contains("version=two"), "{after}");
        assert!(after.contains("count=2"), "hook state must survive: {after}");
        assert!(after.contains("store=2"), "keyed entity must survive: {after}");
        assert!(after.contains("scratch=50"), "unkeyed entity must reset: {after}");

        click_id(&shared, cx, 1, "inc");
        let clicked = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after click: {error}"),
        };
        assert!(clicked.contains("count=3"), "{clicked}");
        assert!(clicked.contains("store=3"), "{clicked}");
        assert!(clicked.contains("scratch=51"), "{clicked}");

        write("export default function main( {");
        let error = match cx.update(|cx| shared.reload(cx, &config, &factory)) {
            Ok(()) => panic!("a syntax error must fail the reload"),
            Err(error) => error,
        };
        assert!(error.contains("src/main.js"), "{error}");
        let overlay = match shared.reload_error() {
            Some(message) => message,
            None => panic!("a failed reload must set the dev error overlay"),
        };
        assert!(overlay.contains("src/main.js"), "{overlay}");
        let kept = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after failed reload: {error}"),
        };
        assert!(kept.contains("version=two"), "{kept}");
        assert!(kept.contains("count=3"), "failed reload must keep state: {kept}");
        assert!(kept.contains("store=3"), "failed reload must keep entities: {kept}");

        write(RELOAD_STATE_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("recovery reload failed: {error}");
        }
        cx.run_until_parked();
        assert!(
            shared.reload_error().is_none(),
            "a successful reload clears the overlay"
        );
        let recovered = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after recovery reload: {error}"),
        };
        assert!(recovered.contains("version=two"), "{recovered}");
        assert!(
            recovered.contains("count=3"),
            "state survives a failed reload then success: {recovered}"
        );
    }

    const STORAGE_RELOAD_V1: &str = r#"
import { div } from "korvid";

export default function main(app) {
  app.openWindow({ title: "Storage", width: 400, height: 300 }, () => {
    localStorage.setItem("local", "saved");
    sessionStorage.setItem("session", "alive");
    return div()
      .size(400, 300)
      .child("version=one")
      .child("local=" + localStorage.getItem("local"))
      .child("session=" + sessionStorage.getItem("session"));
  });
}
"#;

    const STORAGE_RELOAD_V2: &str = r#"
import { div } from "korvid";

export default function main(app) {
  app.openWindow({ title: "Storage", width: 400, height: 300 }, () =>
    div()
      .size(400, 300)
      .child("version=two")
      .child("local=" + localStorage.getItem("local"))
      .child("session=" + sessionStorage.getItem("session")),
  );
}
"#;

    #[gpui::test]
    fn reload_preserves_web_storage_areas(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(STORAGE_RELOAD_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: Some(DiskStorage::Rooted("data".to_owned())),
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let before = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render before reload: {error}"),
        };
        assert!(before.contains("version=one"), "{before}");
        assert!(before.contains("local=saved"), "{before}");
        assert!(before.contains("session=alive"), "{before}");

        write(STORAGE_RELOAD_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(after.contains("version=two"), "{after}");
        assert!(
            after.contains("local=saved"),
            "localStorage must survive reload: {after}"
        );
        assert!(
            after.contains("session=alive"),
            "sessionStorage must survive reload: {after}"
        );
        assert!(
            root.join("data").join("storage.json").is_file(),
            "localStorage was not persisted under the configured directory"
        );
    }

    struct ViewFakeNet {
        requests: Mutex<Vec<NetRequest>>,
    }

    impl NetTransport for ViewFakeNet {
        fn send(&self, request: NetRequest) -> Result<NetResponse, NetError> {
            match self.requests.lock() {
                Ok(mut guard) => guard.push(request),
                Err(poisoned) => poisoned.into_inner().push(request),
            }
            Ok(NetResponse {
                status: 200,
                status_text: "OK".to_owned(),
                headers: vec![("x-answer".to_owned(), "42".to_owned())],
                body: b"hello".to_vec(),
            })
        }
    }

    #[gpui::test]
    fn fetch_resolves_through_the_gpui_background_path(cx: &mut gpui::TestAppContext) {
        const FETCH_APP: &str = r#"
import { div } from "korvid";

export default async function main(app) {
  const response = await fetch("https://api.example.com/data");
  const text = await response.text();
  await app.openWindow({}, () => div().child("got=" + text + "|answer=" + response.headers.get("x-answer")));
}
"#;
        let net = Arc::new(ViewFakeNet {
            requests: Mutex::new(Vec::new()),
        });
        let mut host = HostBuilder::new();
        if let Err(error) = host.net_transport(net.clone()) {
            panic!("transport: {error}");
        }
        let bundle = Bundle::new("src/main.js")
            .add_source("src/main.js", FETCH_APP)
            .with_net(NetCapability::AllowList(vec!["api.example.com".to_owned()]));
        let (shared, entry) = match Shared::prepare(&bundle, host) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows().len()), 1, "main opened one window");
        let json = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render: {error}"),
        };
        assert!(json.contains("got=hello|answer=42"), "unexpected render: {json}");
        let recorded = match net.requests.lock() {
            Ok(guard) => guard.len(),
            Err(poisoned) => poisoned.into_inner().len(),
        };
        assert_eq!(recorded, 1);
    }

    #[gpui::test]
    fn dev_error_overlay_draws_over_the_app_and_clears(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(RELOAD_STATE_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let mut visual = VisualTestContext::from_window(windows[0], cx);
        visual.run_until_parked();
        redraw(&mut visual);

        write("export default function main( {");
        let error = match cx.update(|cx| shared.reload(cx, &config, &factory)) {
            Ok(()) => panic!("a syntax error must fail the reload"),
            Err(error) => error,
        };
        assert!(error.contains("src/main.js"), "{error}");
        assert!(shared.reload_error().is_some(), "the overlay message must be recorded");
        visual.run_until_parked();
        redraw(&mut visual);
        let kept = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render with overlay: {error}"),
        };
        assert!(kept.contains("version=one"), "{kept}");

        write(RELOAD_STATE_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("recovery reload failed: {error}");
        }
        assert!(
            shared.reload_error().is_none(),
            "a successful reload clears the overlay"
        );
        visual.run_until_parked();
        redraw(&mut visual);
        let recovered = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after recovery: {error}"),
        };
        assert!(recovered.contains("version=two"), "{recovered}");
        drop(visual);
        cx.run_until_parked();
    }

    const RELOAD_WINDOWS_V1: &str = r#"
import { div, useApp, useState } from "korvid";

function App() {
  const app = useApp();
  const [count, setCount] = useState(0);
  return div()
    .size(300, 200)
    .child("count=" + count)
    .child(div().id("inc").onClick(() => setCount((n) => n + 1)))
    .child(div().id("late").onClick(() => {
      app.openWindow({ title: "Late" }, App);
    }));
}

export default function main(app) {
  app.openWindow({ title: "One" }, App);
  app.openWindow({ title: "Two" }, App);
}
"#;

    const RELOAD_WINDOWS_V2: &str = r#"
import { div, useApp, useState } from "korvid";

function App() {
  const app = useApp();
  const [count, setCount] = useState(100);
  return div()
    .size(300, 200)
    .child("count=" + count)
    .child(div().id("inc").onClick(() => setCount((n) => n + 1)))
    .child(div().id("late").onClick(() => {
      app.openWindow({ title: "Late" }, App);
    }));
}

export default function main(app) {
  app.openWindow({ title: "One" }, App);
}
"#;

    #[gpui::test]
    fn reload_prunes_state_for_windows_the_new_main_does_not_open(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(RELOAD_WINDOWS_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows()).len(), 2, "v1 opened two windows");

        click_id(&shared, cx, 1, "inc");
        click_id(&shared, cx, 2, "inc");
        click_id(&shared, cx, 2, "inc");
        let first = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render window 1: {error}"),
        };
        let second = match shared.render_json(2) {
            Ok(json) => json,
            Err(error) => panic!("render window 2: {error}"),
        };
        assert!(first.contains("count=1"), "{first}");
        assert!(second.contains("count=2"), "{second}");

        write(RELOAD_WINDOWS_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        assert_eq!(
            cx.update(|cx| cx.windows()).len(),
            1,
            "the window the new main did not reopen is closed"
        );
        let first = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render reloaded window 1: {error}"),
        };
        assert!(first.contains("count=1"), "window 1 state must survive: {first}");

        click_id(&shared, cx, 1, "late");
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows()).len(), 2, "the late window opened");
        let late = match shared.render_json(2) {
            Ok(json) => json,
            Err(error) => panic!("render late window 2: {error}"),
        };
        assert!(
            late.contains("count=100"),
            "state for a window the new main did not open must not resurrect: {late}"
        );
    }

    const RELOAD_INPUT_V1: &str = r#"
import { div, input, useState } from "korvid";

function App() {
  const [typed, setTyped] = useState("none");
  const [selection, setSelection] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      input()
        .id("field")
        .w(300)
        .h(30)
        .defaultValue("")
        .onInput((event) => {
          setTyped(event.value);
          setSelection(event.selection.start + "-" + event.selection.end);
        }),
    )
    .child("version=one")
    .child("typed=" + typed)
    .child("selection=" + selection);
}

export default function main(app) {
  app.openWindow({ title: "Reload input", width: 400, height: 300 }, App);
}
"#;

    const RELOAD_INPUT_V2: &str = r#"
import { div, input, useState } from "korvid";

function App() {
  const [typed, setTyped] = useState("none");
  const [selection, setSelection] = useState("none");
  return div()
    .flex()
    .flexCol()
    .size(400, 300)
    .child(
      input()
        .id("field")
        .w(300)
        .h(30)
        .defaultValue("other")
        .onInput((event) => {
          setTyped(event.value);
          setSelection(event.selection.start + "-" + event.selection.end);
        }),
    )
    .child("version=two")
    .child("typed=" + typed)
    .child("selection=" + selection);
}

export default function main(app) {
  app.openWindow({ title: "Reload input", width: 400, height: 300 }, App);
}
"#;

    #[gpui::test]
    fn reload_preserves_input_text_caret_and_focus(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(main_path.parent().unwrap_or(root)) {
            panic!("create src: {error}");
        }
        let write = |source: &str| {
            if let Err(error) = std::fs::write(&main_path, source) {
                panic!("write main.js: {error}");
            }
        };
        write(RELOAD_INPUT_V1);
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let window_handle = windows[0];
        let mut visual = VisualTestContext::from_window(window_handle, cx);
        visual.run_until_parked();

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
            Err(error) => panic!("render after typing: {error}"),
        };
        assert!(typed.contains("typed=hi"), "{typed}");
        assert!(typed.contains("selection=2-2"), "{typed}");
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        visual.simulate_keystrokes("left");
        cx.run_until_parked();

        write(RELOAD_INPUT_V2);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("reload failed: {error}");
        }
        cx.run_until_parked();
        visual.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "the window is reused, not reopened");
        assert_eq!(windows[0], window_handle, "same GPUI window survives reload");
        let reloaded = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload: {error}"),
        };
        assert!(reloaded.contains("version=two"), "{reloaded}");
        assert!(reloaded.contains("typed=hi"), "hook state must survive: {reloaded}");
        assert!(reloaded.contains("\"type\":\"input\""), "{reloaded}");

        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        visual.run_until_parked();
        cx.run_until_parked();
        visual.simulate_input("!");
        cx.run_until_parked();
        let edited = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after reload edit: {error}"),
        };
        assert!(
            edited.contains("typed=h!i"),
            "input text and caret must survive reload: {edited}"
        );
        assert!(edited.contains("selection=2-2"), "{edited}");
        drop(visual);
        cx.run_until_parked();
    }

    const HOT_VIEW_MAIN: &str = r#"
import { div } from "korvid";
import { label } from "./app.js";

function App() {
  return div().size(300, 200).child("label=" + label);
}

export default function main(app) {
  globalThis.__korvid_hot_register_handler(() => {
    globalThis.__hotApplied = (globalThis.__hotApplied || 0) + 1;
  });
  app.openWindow({ title: "Hot", width: 300, height: 200 }, App);
}
"#;

    #[gpui::test]
    fn hot_update_shows_errors_and_recovers_without_swapping_the_realm(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        let app_path = root.join("src").join("app.js");
        if let Err(error) = std::fs::create_dir_all(root.join("src")) {
            panic!("create src: {error}");
        }
        let write = |path: &std::path::Path, source: &str| {
            if let Err(error) = std::fs::write(path, source) {
                panic!("write {}: {error}", path.display());
            }
        };
        write(&main_path, HOT_VIEW_MAIN);
        write(
            &app_path,
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = 'one';",
        );
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "hot-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        assert!(shared.render_json(1).is_ok_and(|json| json.contains("label=one")));

        write(
            &app_path,
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = ;",
        );
        let outcome = cx.update(|cx| shared.apply_changes(cx, &config, &factory, &["src/app.js".to_owned()]));
        let error = match outcome {
            Ok(_) => panic!("a syntax error must be reported"),
            Err(error) => error,
        };
        assert!(error.contains("src/app.js"), "{error}");
        assert!(
            shared.reload_error().is_some(),
            "the dev overlay must show the hot error"
        );
        assert!(shared.render_json(1).is_ok_and(|json| json.contains("label=one")));

        write(
            &app_path,
            "globalThis.__korvid_hot_boundary('src/app.js');\nexport const label = 'two';",
        );
        let outcome = cx.update(|cx| shared.apply_changes(cx, &config, &factory, &["src/app.js".to_owned()]));
        match outcome {
            Ok(ChangeOutcome::Hot) => {}
            Ok(ChangeOutcome::Reload) => panic!("a boundary edit must hot update"),
            Err(error) => panic!("hot update failed: {error}"),
        }
        assert!(
            shared.reload_error().is_none(),
            "a successful hot update clears the overlay"
        );
        assert!(shared.render_json(1).is_ok_and(|json| json.contains("label=two")));
        assert_eq!(cx.update(|cx| cx.windows()).len(), 1, "the realm was not swapped");
    }

    #[gpui::test]
    fn config_reload_restarts_the_watcher_with_new_includes(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let write = |relative: &str, source: &str| {
            let path = root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
            if let Some(parent) = path.parent()
                && let Err(error) = std::fs::create_dir_all(parent)
            {
                panic!("create {}: {error}", parent.display());
            }
            if let Err(error) = std::fs::write(&path, source) {
                panic!("write {}: {error}", path.display());
            }
        };
        write(
            "src/main.js",
            r#"
import { div } from "korvid";

export default function main(app) {
  app.openWindow({ title: "Config", width: 300, height: 200 }, () => div().size(300, 200).child("version=one"));
}
"#,
        );
        let initial = DiskConfig {
            root: root.to_path_buf(),
            name: "config-reload-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: true,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match initial.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let before = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render before config reload: {error}"),
        };
        assert!(before.contains("version=one"), "{before}");

        // Prepare the next realm; the new main imports from a directory that is
        // only in the updated config's includes.
        write(
            "src/main.js",
            r#"
import { div } from "korvid";
import { label } from "../extra/label.js";

export default function main(app) {
  app.openWindow({ title: "Config", width: 300, height: 200 }, () => div().size(300, 200).child("version=two").child("label=" + label));
}
"#,
        );
        write("extra/label.js", "export const label = 'alpha';");

        let (sender, receiver) = crate::dev::control_channel();
        cx.update(|cx| shared.spawn_watcher(cx, initial.clone(), factory.clone(), Some(receiver)));
        let mut next = initial.clone();
        next.includes.push("extra/**".to_owned());
        assert!(sender.reload(next.clone()), "the control channel accepts the reload");
        cx.background_executor.advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
        let after = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render after config reload: {error}"),
        };
        assert!(after.contains("version=two"), "{after}");
        assert!(after.contains("label=alpha"), "{after}");

        // Only the restarted watcher (with `extra/**`) can report this change.
        write("extra/label.js", "export const label = 'beta';");
        let mut updated = false;
        let deadline = std::time::Instant::now() + WAIT_TIMEOUT;
        while std::time::Instant::now() <= deadline {
            std::thread::sleep(Duration::from_millis(50));
            cx.background_executor.advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            if let Ok(json) = shared.render_json(1)
                && json.contains("label=beta")
            {
                updated = true;
                break;
            }
        }
        assert!(
            updated,
            "the restarted watcher should report extra/label.js: {}",
            shared.render_json(1).unwrap_or_default()
        );
    }

    #[gpui::test]
    fn hot_update_falls_back_to_realm_reload_without_a_handler(cx: &mut gpui::TestAppContext) {
        let dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let root = dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(root.join("src")) {
            panic!("create src: {error}");
        }
        let plain = |text: &str| {
            format!(
                "import {{ div }} from 'korvid';\n\
                 function App() {{ return div().size(200, 100).child('{text}'); }}\n\
                 export default function main(app) {{ app.openWindow({{ title: 'Plain', width: 200, height: 100 }}, App); }}"
            )
        };
        if let Err(error) = std::fs::write(&main_path, plain("plain one")) {
            panic!("write main.js: {error}");
        }
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "plain-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let factory: HostFactory = Rc::new(|| Ok(HostBuilder::new()));
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, HostBuilder::new()) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        assert!(shared.render_json(1).is_ok_and(|json| json.contains("plain one")));

        if let Err(error) = std::fs::write(&main_path, plain("plain two")) {
            panic!("write main.js: {error}");
        }
        let outcome = cx.update(|cx| shared.apply_changes(cx, &config, &factory, &["src/main.js".to_owned()]));
        match outcome {
            Ok(ChangeOutcome::Reload) => {}
            Ok(ChangeOutcome::Hot) => panic!("a realm without a hot handler must reload"),
            Err(error) => panic!("fallback reload failed: {error}"),
        }
        cx.run_until_parked();
        assert!(shared.render_json(1).is_ok_and(|json| json.contains("plain two")));
    }

    #[cfg(feature = "dynamic-plugin")]
    #[gpui::test]
    fn dynamic_plugin_reload_keeps_the_gpui_window_and_state(cx: &mut gpui::TestAppContext) {
        let project_dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("temp dir: {error}"),
        };
        let plugin_dir = match tempfile::tempdir() {
            Ok(dir) => dir,
            Err(error) => panic!("plugin temp dir: {error}"),
        };
        let root = project_dir.path();
        let main_path = root.join("src").join("main.js");
        if let Err(error) = std::fs::create_dir_all(root.join("src")) {
            panic!("create src: {error}");
        }
        if let Err(error) = std::fs::write(
            &main_path,
            r#"
import { div, useState } from "korvid";

function App() {
  const [count, setCount] = useState(0);
  return div()
    .size(300, 200)
    .flex()
    .flexCol()
    .child("plugin=" + dyn_value())
    .child("count=" + count)
    .child(div().id("inc").size(100, 30).onClick(() => setCount((n) => n + 1)));
}

export default function main(app) {
  app.openWindow({ title: "Dynamic", width: 300, height: 200 }, App);
}
"#,
        ) {
            panic!("write main.js: {error}");
        }
        let config = DiskConfig {
            root: root.to_path_buf(),
            name: "dynamic-reload-demo".to_owned(),
            entry: "src/main.js".to_owned(),
            includes: vec!["src/**".to_owned()],
            fs: None,
            storage: None,
            net: None,
            net_listen: None,
            process: None,
            modules: Default::default(),
            resolved_imports: Default::default(),
            package_roots: Vec::new(),
            node_env: crate::disk::DiskNodeEnv::Development,
            watch: false,
            native_assets: Vec::new(),
        };
        let first = match crate::dynamic::test_support::build_test_plugin(plugin_dir.path(), "one", "one") {
            Ok(path) => path,
            Err(error) => panic!("build plugin one: {error}"),
        };
        let dynamic = crate::dynamic::DynamicPlugin::new(first);
        let factory = dynamic.factory();
        let host = match factory() {
            Ok(host) => host,
            Err(error) => panic!("first host: {error}"),
        };
        let bundle = match config.load_bundle(Vec::new()) {
            Ok(bundle) => bundle,
            Err(error) => panic!("load bundle: {error}"),
        };
        let (shared, entry) = match Shared::prepare(&bundle, host) {
            Ok(prepared) => prepared,
            Err(error) => panic!("prepare: {error}"),
        };
        cx.update(|cx| shared.launch(cx, entry));
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "main opened one window");
        let window_id = windows[0].window_id();
        let first_render = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render one: {error}"),
        };
        assert!(first_render.contains("plugin=one"), "{first_render}");
        assert!(first_render.contains("count=0"), "{first_render}");
        click_id(&shared, cx, 1, "inc");
        assert!(
            shared.render_json(1).is_ok_and(|json| json.contains("count=1")),
            "click did not update state"
        );

        let second = match crate::dynamic::test_support::build_test_plugin(plugin_dir.path(), "two", "two") {
            Ok(path) => path,
            Err(error) => panic!("build plugin two: {error}"),
        };
        dynamic.set_path(&second);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("dynamic reload failed: {error}");
        }
        cx.run_until_parked();
        let windows = cx.update(|cx| cx.windows());
        assert_eq!(windows.len(), 1, "the window is reused, not reopened");
        assert_eq!(windows[0].window_id(), window_id, "same GPUI window survives reload");
        let second_render = match shared.render_json(1) {
            Ok(json) => json,
            Err(error) => panic!("render two: {error}"),
        };
        assert!(second_render.contains("plugin=two"), "{second_render}");
        assert!(
            second_render.contains("count=1"),
            "state carried across dynamic reload: {second_render}"
        );

        // A failed load keeps the old realm and its state, and records the
        // dev overlay error for the next frame.
        dynamic.set_path(plugin_dir.path().join("missing-library"));
        let error = match cx.update(|cx| shared.reload(cx, &config, &factory)) {
            Ok(()) => panic!("a missing dynamic library must fail the reload"),
            Err(error) => error,
        };
        assert!(error.contains("cannot load plugin library"), "{error}");
        assert!(
            shared
                .render_json(1)
                .is_ok_and(|json| json.contains("plugin=two") && json.contains("count=1")),
            "the old realm stays live after a failed dynamic reload"
        );
        assert!(
            shared
                .reload_error()
                .is_some_and(|message| message.contains("cannot load plugin library")),
            "a failed dynamic load records the reload error overlay"
        );
        dynamic.set_path(&second);
        if let Err(error) = cx.update(|cx| shared.reload(cx, &config, &factory)) {
            panic!("recovering reload failed: {error}");
        }
        cx.run_until_parked();
        assert!(
            shared.reload_error().is_none(),
            "a successful reload clears the overlay"
        );
    }
}
