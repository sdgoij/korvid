//! The host: one Slag context, the native bridge installed on
//! `globalThis.__korvid`, module resolution, event dispatch, the job pump and
//! the GPUI window registry. Everything runs on GPUI's UI thread.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Duration;

use gpui::{AnyWindowHandle, App, AppContext, AsyncApp, Context, WindowHandle, WindowOptions};
use slag::api::ModuleStatus;
use slag::{
    Context as JsContext, ErrorKind, FunctionCall, HostCallbacks, HostHooks, JsError, JsModule, JsString, JsValue,
    ModuleNamespacePhase, ModuleSourceKind,
};

use crate::options::{AppAction, WindowAction, WindowOptionsSpec};
use crate::paths;
use crate::runner::{Bundle, FileKind, RunnerError};
use crate::view::JsView;

const PRELUDE_SOURCE: &str = include_str!("prelude.js");

#[derive(Clone)]
pub(crate) struct Shared {
    engine: Rc<RefCell<JsContext>>,
    state: Rc<RefCell<HostState>>,
}

#[derive(Default)]
struct HostState {
    windows: HashMap<u64, WindowSlot>,
    pending_opens: Vec<PendingOpen>,
    actions: Vec<Action>,
    dirty: HashSet<u64>,
    next_ticket: u64,
    fatal: Option<String>,
    quitting: bool,
    entry_path: String,
}

struct WindowSlot {
    handle: Option<AnyWindowHandle>,
    title: String,
}

struct PendingOpen {
    window_id: u64,
    options: WindowOptionsSpec,
}

enum Action {
    Window { window_id: u64, action: WindowAction },
    App(AppAction),
}

#[derive(Debug)]
struct ModuleResolver;

impl HostHooks for ModuleResolver {
    fn resolve_imported_specifier(&self, specifier: &JsString, referrer: Option<&JsString>) -> Option<JsString> {
        let referrer = referrer.map(JsString::to_string_lossy);
        let resolved = paths::resolve_specifier(&specifier.to_string_lossy(), referrer.as_deref())?;
        Some(JsString::from_utf8(&resolved))
    }
}

impl Shared {
    /// Create the engine, install the bridge and the prelude, register the
    /// bundle's files and compile/link the entry module. Evaluation and
    /// `main(app)` happen inside GPUI's launch callback (`launch`).
    pub(crate) fn prepare(bundle: &Bundle) -> Result<(Self, JsModule), RunnerError> {
        let mut context = JsContext::new()
            .map_err(|error| RunnerError::Engine(format!("Slag context creation failed: {}", error.message)))?;
        context.set_host_callbacks(host_callbacks());
        context.set_host_hooks(Box::new(ModuleResolver));

        let engine = Rc::new(RefCell::new(context));
        let state = Rc::new(RefCell::new(HostState {
            entry_path: bundle.entry().to_owned(),
            ..HostState::default()
        }));
        let shared = Self {
            engine: engine.clone(),
            state,
        };

        {
            let mut context = engine.borrow_mut();
            if let Err(error) = install_bridge(&mut context, &shared) {
                return Err(RunnerError::Engine(format!(
                    "native bridge installation failed: {}",
                    error.message
                )));
            }
            for file in bundle.files() {
                context.add_module_source(&file.path, &file.bytes, module_kind(file.kind));
            }
            let compiled = context.compile_module("korvid", Some("korvid"), PRELUDE_SOURCE);
            let prelude = match compiled {
                Ok(module) => module,
                Err(error) => {
                    return Err(RunnerError::Engine(format!(
                        "prelude compile failed: {}",
                        describe_js_error(&mut context, &error)
                    )));
                }
            };
            if let Err(error) = context.register_module("korvid", &prelude) {
                return Err(RunnerError::Engine(format!(
                    "prelude registration failed: {}",
                    describe_js_error(&mut context, &error)
                )));
            }
            if let Err(error) = context.instantiate_module(&prelude) {
                return Err(RunnerError::Engine(format!(
                    "prelude linking failed: {}",
                    describe_js_error(&mut context, &error)
                )));
            }
            if let Err(error) = context.evaluate_module(&prelude) {
                return Err(RunnerError::Engine(format!(
                    "prelude evaluation failed: {}",
                    describe_js_error(&mut context, &error)
                )));
            }
        }

        let entry = bundle
            .files()
            .iter()
            .find(|file| file.path == bundle.entry())
            .ok_or_else(|| RunnerError::InvalidBundle(format!("entry `{}` is not in the bundle", bundle.entry())))?;
        let entry_source = std::str::from_utf8(&entry.bytes)
            .map_err(|error| RunnerError::Entry(format!("entry module `{}` is not UTF-8: {error}", bundle.entry())))?;

        let mut context = engine.borrow_mut();
        let compiled = context.compile_module(bundle.entry(), Some(bundle.entry()), entry_source);
        let module = match compiled {
            Ok(module) => module,
            Err(error) => {
                return Err(RunnerError::Entry(format!(
                    "entry module `{}`: {}",
                    bundle.entry(),
                    describe_js_error(&mut context, &error)
                )));
            }
        };
        if let Err(error) = context.register_module(bundle.entry(), &module) {
            return Err(RunnerError::Entry(format!(
                "entry module `{}`: {}",
                bundle.entry(),
                describe_js_error(&mut context, &error)
            )));
        }
        if let Err(error) = context.instantiate_module(&module) {
            return Err(RunnerError::Entry(format!(
                "entry module `{}` failed to link: {}",
                bundle.entry(),
                describe_js_error(&mut context, &error)
            )));
        }
        Ok((shared, module))
    }

    /// Evaluate the entry module, fetch its default export and call
    /// `main(app)` inside GPUI's launch callback. Startup failures are logged,
    /// stored and quit the application; `runner::run` returns them afterwards.
    pub(crate) fn launch(&self, cx: &mut App, entry: JsModule) {
        let main = match self.evaluate_entry(entry) {
            Ok(main) => main,
            Err(message) => {
                self.fail_startup(cx, message);
                return;
            }
        };
        if let Err(error) = self.call_global("__korvid_run_main", &[main]) {
            self.fail_startup(cx, format!("main(app) failed: {error}"));
            return;
        }
        self.process_effects_app(cx);
    }

    fn fail_startup(&self, cx: &mut App, message: String) {
        eprintln!("korvid: {message}");
        {
            let mut state = self.state.borrow_mut();
            state.quitting = true;
            if state.fatal.is_none() {
                state.fatal = Some(message);
            }
        }
        cx.quit();
    }

    fn evaluate_entry(&self, entry: JsModule) -> Result<JsValue, String> {
        let entry_path = self.state.borrow().entry_path.clone();
        let mut engine = self.engine.borrow_mut();
        if let Err(error) = engine.evaluate_module(&entry) {
            return Err(format!(
                "entry module `{entry_path}` failed to evaluate: {}",
                describe_js_error(&mut engine, &error)
            ));
        }
        match entry.status() {
            ModuleStatus::Evaluated => {}
            ModuleStatus::Errored => {
                let message = match entry.exception() {
                    Some(value) => engine.describe_thrown(&JsValue::from(value)),
                    None => "module evaluation failed".to_owned(),
                };
                return Err(format!("entry module `{entry_path}` failed to evaluate: {message}"));
            }
            status => {
                return Err(format!(
                    "entry module `{entry_path}` did not finish evaluating ({status:?})"
                ));
            }
        }
        let namespace = match engine.module_namespace(&entry, ModuleNamespacePhase::Evaluation) {
            Ok(namespace) => namespace,
            Err(error) => {
                return Err(format!(
                    "entry module `{entry_path}`: {}",
                    describe_js_error(&mut engine, &error)
                ));
            }
        };
        let default = match engine.get_property(namespace, JsValue::string("default")) {
            Ok(value) => value,
            Err(error) => {
                return Err(format!(
                    "entry module `{entry_path}`: {}",
                    describe_js_error(&mut engine, &error)
                ));
            }
        };
        if !default.is_callable() {
            return Err(format!(
                "entry module `{entry_path}` must default-export a function like `export default function main(app)`, got {}",
                default.type_name()
            ));
        }
        Ok(default)
    }

    /// Call a global prelude entry point on the UI thread. The engine is
    /// borrowed only for the call, never across a callback into GPUI.
    fn call_global(&self, name: &str, args: &[JsValue]) -> Result<JsValue, String> {
        let function = {
            let mut engine = self.engine.borrow_mut();
            let global = match engine.global() {
                Ok(global) => global,
                Err(error) => {
                    return Err(format!(
                        "{name}: global object unavailable: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
            };
            let global_value = global.as_value();
            match engine.get_property(global_value, JsValue::string(name)) {
                Ok(function) => function,
                Err(error) => {
                    return Err(format!(
                        "{name}: not installed: {}",
                        describe_js_error(&mut engine, &error)
                    ));
                }
            }
        };
        let mut engine = self.engine.borrow_mut();
        match engine.call(&function, &JsValue::undefined(), args) {
            Ok(value) => Ok(value),
            Err(error) => Err(describe_js_error(&mut engine, &error)),
        }
    }

    pub(crate) fn render_json(&self, window_id: u64) -> Result<String, String> {
        let value = self.call_global("__korvid_render", &[JsValue::number(window_id as f64)])?;
        value
            .as_string()
            .ok_or_else(|| "prelude render returned a non-string".to_owned())
    }

    pub(crate) fn clear_dirty(&self, window_id: u64) {
        self.state.borrow_mut().dirty.remove(&window_id);
    }

    pub(crate) fn take_dirty(&self, window_id: u64) -> bool {
        self.state.borrow_mut().dirty.remove(&window_id)
    }

    /// Enter JS from a GPUI event handler, then apply whatever the handler
    /// changed (opens, window actions, re-render requests).
    pub(crate) fn dispatch(&self, window_id: u64, handler_id: u64, event_json: &str, cx: &mut App) {
        let result = self.call_global(
            "__korvid_dispatch",
            &[
                JsValue::number(window_id as f64),
                JsValue::number(handler_id as f64),
                JsValue::string(event_json),
            ],
        );
        if let Err(error) = result {
            eprintln!("korvid: error in event handler: {error}");
        }
        self.process_effects_app(cx);
    }

    /// Called at the end of `JsView::render`, where only `Context<JsView>` is
    /// available. Anything needing `&mut App` is deferred to a foreground task.
    pub(crate) fn after_render<T: 'static>(&self, cx: &mut Context<T>) {
        if self.has_pending_effects() {
            let shared = self.clone();
            cx.spawn(async move |_weak, cx: &mut AsyncApp| {
                cx.update(|cx| shared.process_effects_app(cx));
            })
            .detach();
        }
        if let Some(delay) = self.next_pump_delay() {
            let ticket = self.next_ticket();
            let shared = self.clone();
            cx.spawn(async move |_weak, cx: &mut AsyncApp| {
                cx.background_executor().timer(delay).await;
                if !shared.ticket_is_current(ticket) {
                    return;
                }
                cx.update(|cx| shared.timer_tick(cx));
            })
            .detach();
        }
    }

    pub(crate) fn take_fatal(&self) -> Option<String> {
        self.state.borrow_mut().fatal.take()
    }

    fn has_pending_effects(&self) -> bool {
        let state = self.state.borrow();
        !state.pending_opens.is_empty() || !state.actions.is_empty() || !state.dirty.is_empty()
    }

    fn process_effects_app(&self, cx: &mut App) {
        let (actions, opens, dirty) = {
            let mut state = self.state.borrow_mut();
            (
                std::mem::take(&mut state.actions),
                std::mem::take(&mut state.pending_opens),
                std::mem::take(&mut state.dirty),
            )
        };
        for open in opens {
            self.begin_open(cx, open);
        }
        for action in actions {
            match action {
                Action::Window { window_id, action } => {
                    self.apply_window_action(cx, window_id, action);
                }
                Action::App(AppAction::Activate(flag)) => cx.activate(flag),
                Action::App(AppAction::Quit) => {
                    self.state.borrow_mut().quitting = true;
                    cx.quit();
                }
            }
        }
        for window_id in dirty {
            self.notify_window(cx, window_id);
        }
        let quitting = self.state.borrow().quitting;
        if !quitting {
            self.schedule_pump_app(cx);
        }
    }

    fn begin_open(&self, cx: &mut App, open: PendingOpen) {
        let PendingOpen { window_id, options } = open;
        {
            let mut state = self.state.borrow_mut();
            state.windows.insert(
                window_id,
                WindowSlot {
                    handle: None,
                    title: options.title.clone().unwrap_or_default(),
                },
            );
        }
        let window_options: WindowOptions = options.to_gpui(cx);
        let view_shared = self.clone();
        let task = cx.open_window(window_options, move |_window, cx| {
            cx.new(|_cx| JsView::new(view_shared.clone(), window_id))
        });
        let shared = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            let outcome = task.await;
            cx.update(|cx| match outcome {
                Ok(handle) => shared.finish_open(cx, window_id, handle),
                Err(error) => shared.fail_open(cx, window_id, &format!("{error:#}")),
            });
        })
        .detach();
    }

    fn finish_open(&self, cx: &mut App, window_id: u64, handle: WindowHandle<JsView>) {
        {
            let mut state = self.state.borrow_mut();
            if let Some(slot) = state.windows.get_mut(&window_id) {
                slot.handle = Some(handle.into());
            } else {
                state.windows.insert(
                    window_id,
                    WindowSlot {
                        handle: Some(handle.into()),
                        title: String::new(),
                    },
                );
            }
        }
        if let Err(error) = self.call_global("__korvid_resolve_open", &[JsValue::number(window_id as f64)]) {
            eprintln!("korvid: openWindow resolution failed: {error}");
        }
        self.process_effects_app(cx);
    }

    fn fail_open(&self, cx: &mut App, window_id: u64, message: &str) {
        self.state.borrow_mut().windows.remove(&window_id);
        if let Err(error) = self.call_global(
            "__korvid_reject_open",
            &[JsValue::number(window_id as f64), JsValue::string(message)],
        ) {
            eprintln!("korvid: openWindow rejection failed: {error}");
        }
        self.process_effects_app(cx);
    }

    fn apply_window_action(&self, cx: &mut App, window_id: u64, action: WindowAction) {
        let handle = self.state.borrow().windows.get(&window_id).and_then(|slot| slot.handle);
        let Some(any_handle) = handle else {
            return;
        };
        let Some(view) = any_handle.downcast::<JsView>() else {
            return;
        };
        match action {
            WindowAction::SetTitle(title) => {
                {
                    let mut state = self.state.borrow_mut();
                    if let Some(slot) = state.windows.get_mut(&window_id) {
                        slot.title = title.clone();
                    }
                }
                let updated = view
                    .update(cx, |_view, window, _cx| {
                        window.set_window_title(&title);
                    })
                    .is_ok();
                if !updated {
                    self.state.borrow_mut().windows.remove(&window_id);
                }
            }
            WindowAction::Close => {
                // Closing a window GPUI has already dropped is not an error.
                let _ = view.update(cx, |_view, window, _cx| window.remove_window());
                self.state.borrow_mut().windows.remove(&window_id);
            }
            WindowAction::Refresh => {
                let updated = view.update(cx, |_view, _window, cx| cx.notify()).is_ok();
                if !updated {
                    self.state.borrow_mut().windows.remove(&window_id);
                }
            }
        }
    }

    fn notify_window(&self, cx: &mut App, window_id: u64) {
        let handle = self.state.borrow().windows.get(&window_id).and_then(|slot| slot.handle);
        let Some(any_handle) = handle else {
            return;
        };
        let Some(view) = any_handle.downcast::<JsView>() else {
            return;
        };
        if view.update(cx, |_view, _window, cx| cx.notify()).is_err() {
            self.state.borrow_mut().windows.remove(&window_id);
        }
    }

    fn next_pump_delay(&self) -> Option<Duration> {
        let engine = self.engine.borrow();
        let milliseconds = engine.next_timeout_ms()?;
        let milliseconds = if milliseconds.is_finite() {
            milliseconds.clamp(0.0, 86_400_000.0)
        } else {
            0.0
        };
        Some(Duration::from_secs_f64(milliseconds / 1000.0))
    }

    fn next_ticket(&self) -> u64 {
        let mut state = self.state.borrow_mut();
        state.next_ticket += 1;
        state.next_ticket
    }

    fn ticket_is_current(&self, ticket: u64) -> bool {
        self.state.borrow().next_ticket == ticket
    }

    fn timer_tick(&self, cx: &mut App) {
        self.run_jobs_logged();
        self.process_effects_app(cx);
    }

    fn run_jobs_logged(&self) {
        let error = {
            let mut engine = self.engine.borrow_mut();
            match engine.run_jobs() {
                Ok(()) => None,
                Err(error) => Some(describe_js_error(&mut engine, &error)),
            }
        };
        if let Some(error) = error {
            eprintln!("korvid: unhandled error in a job: {error}");
        }
    }

    fn schedule_pump_app(&self, cx: &mut App) {
        let Some(delay) = self.next_pump_delay() else {
            return;
        };
        let ticket = self.next_ticket();
        let shared = self.clone();
        cx.spawn(async move |cx: &mut AsyncApp| {
            cx.background_executor().timer(delay).await;
            if !shared.ticket_is_current(ticket) {
                return;
            }
            cx.update(|cx| shared.timer_tick(cx));
        })
        .detach();
    }
}

fn host_callbacks() -> HostCallbacks {
    HostCallbacks {
        console_log: Some(Box::new(|text| println!("{text}"))),
        console_info: Some(Box::new(|text| println!("{text}"))),
        console_debug: Some(Box::new(|text| println!("{text}"))),
        console_warn: Some(Box::new(|text| eprintln!("{text}"))),
        console_error: Some(Box::new(|text| eprintln!("{text}"))),
        // Slag calls this for a rejection and for the first handler attached
        // to a promise; a handler attached to a pending promise has no reason
        // text and is not a rejection to report.
        promise_rejection: Some(Box::new(|text| {
            if !text.is_empty() {
                eprintln!("korvid: unhandled promise rejection: {text}");
            }
        })),
        ..HostCallbacks::default()
    }
}

fn module_kind(kind: FileKind) -> ModuleSourceKind {
    match kind {
        FileKind::Js => ModuleSourceKind::Js,
        FileKind::Json => ModuleSourceKind::Json,
        FileKind::Text => ModuleSourceKind::Text,
        FileKind::Bytes => ModuleSourceKind::Bytes,
    }
}

fn describe_js_error(context: &mut JsContext, error: &JsError) -> String {
    if let Some(value) = error.value {
        let rendered = context.describe_thrown(&JsValue::from(value));
        if !rendered.is_empty() {
            return rendered;
        }
    }
    error.message.clone()
}

fn install_bridge(context: &mut JsContext, shared: &Shared) -> Result<(), JsError> {
    let bridge = context.create_object()?;

    let open_shared = shared.clone();
    let open = context.create_function(
        "openWindow",
        2,
        Box::new(move |call| native_open_window(call, &open_shared)),
    )?;
    bridge.set("openWindow", open)?;

    let notify_shared = shared.clone();
    let notify = context.create_function("notify", 1, Box::new(move |call| native_notify(call, &notify_shared)))?;
    bridge.set("notify", notify)?;

    let window_shared = shared.clone();
    let window_action = context.create_function(
        "windowAction",
        3,
        Box::new(move |call| native_window_action(call, &window_shared)),
    )?;
    bridge.set("windowAction", window_action)?;

    let app_shared = shared.clone();
    let app_action = context.create_function(
        "appAction",
        2,
        Box::new(move |call| native_app_action(call, &app_shared)),
    )?;
    bridge.set("appAction", app_action)?;

    context.set_global("__korvid", bridge.as_value())?;
    Ok(())
}

fn type_error(message: impl Into<String>) -> JsError {
    JsError::new(ErrorKind::TypeError, message.into())
}

fn arg_u64(call: &FunctionCall<'_>, index: usize, what: &str) -> Result<u64, JsError> {
    let number = call
        .arg(index)
        .and_then(|value| value.as_number())
        .ok_or_else(|| type_error(format!("{what}: expected a number")))?;
    if !number.is_finite() || number < 0.0 || number.fract() != 0.0 || number > u64::MAX as f64 {
        return Err(type_error(format!("{what}: expected a non-negative integer")));
    }
    Ok(number as u64)
}

fn native_open_window(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "openWindow window id")?;
    let options_json = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("openWindow: expected options JSON"))?;
    let options: WindowOptionsSpec = serde_json::from_str(&options_json)
        .map_err(|error| type_error(format!("openWindow: invalid options: {error}")))?;
    options
        .validate()
        .map_err(|message| type_error(format!("openWindow: {message}")))?;
    let mut state = shared.state.borrow_mut();
    if state.windows.contains_key(&window_id)
        || state.pending_opens.iter().any(|pending| pending.window_id == window_id)
    {
        return Err(type_error(format!("openWindow: window {window_id} already exists")));
    }
    state.pending_opens.push(PendingOpen { window_id, options });
    Ok(JsValue::undefined())
}

fn native_notify(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "notify window id")?;
    let mut state = shared.state.borrow_mut();
    if state.windows.contains_key(&window_id) {
        state.dirty.insert(window_id);
    }
    Ok(JsValue::undefined())
}

fn native_window_action(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let window_id = arg_u64(call, 0, "windowAction window id")?;
    let action = call
        .arg(1)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("windowAction: expected an action name"))?;
    let value = call.arg(2).and_then(|value| value.as_string()).unwrap_or_default();
    let action = match action.as_str() {
        "setTitle" => WindowAction::SetTitle(value),
        "close" => WindowAction::Close,
        "refresh" => WindowAction::Refresh,
        other => {
            return Err(type_error(format!("windowAction: unknown action `{other}`")));
        }
    };
    let mut state = shared.state.borrow_mut();
    if !state.windows.contains_key(&window_id) {
        return Err(type_error(format!("windowAction: unknown window {window_id}")));
    }
    state.actions.push(Action::Window { window_id, action });
    Ok(JsValue::undefined())
}

fn native_app_action(call: &FunctionCall<'_>, shared: &Shared) -> Result<JsValue, JsError> {
    let action = call
        .arg(0)
        .and_then(|value| value.as_string())
        .ok_or_else(|| type_error("appAction: expected an action name"))?;
    let flag = call.arg(1).and_then(|value| value.as_boolean()).unwrap_or(false);
    let action = match action.as_str() {
        "quit" => AppAction::Quit,
        "activate" => AppAction::Activate(flag),
        other => {
            return Err(type_error(format!("appAction: unknown action `{other}`")));
        }
    };
    shared.state.borrow_mut().actions.push(Action::App(action));
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared() -> Result<(Shared, JsModule), RunnerError> {
        let bundle = Bundle::new("src/main.js").add_source("src/main.js", "export default function main() {}");
        Shared::prepare(&bundle)
    }

    fn eval_error(shared: &Shared, source: &str) -> String {
        let mut engine = shared.engine.borrow_mut();
        match engine.eval(source) {
            Ok(value) => panic!("expected an error, got {}", value.type_name()),
            Err(error) => describe_js_error(&mut engine, &error),
        }
    }

    #[test]
    fn native_open_window_validates_and_queues() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let message = eval_error(&shared, r#"__korvid.openWindow(1, '{"bogus":true}')"#);
        assert!(message.contains("invalid options"), "{message}");
        let message = eval_error(&shared, r#"__korvid.openWindow(1, '{"width":0}')"#);
        assert!(message.contains("width must be a positive number"), "{message}");
        let message = eval_error(&shared, r#"__korvid.openWindow(1, 'nope')"#);
        assert!(message.contains("invalid options"), "{message}");

        {
            let mut engine = shared.engine.borrow_mut();
            engine
                .eval(r#"__korvid.openWindow(1, '{"title":"One"}')"#)
                .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        }
        let message = eval_error(&shared, r#"__korvid.openWindow(1, '{}')"#);
        assert!(message.contains("window 1 already exists"), "{message}");

        let state = shared.state.borrow();
        assert_eq!(state.pending_opens.len(), 1);
        assert_eq!(state.pending_opens[0].window_id, 1);
        assert_eq!(state.pending_opens[0].options.title.as_deref(), Some("One"));
        Ok(())
    }

    #[test]
    fn native_window_and_app_actions_validate_names_and_ids() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let message = eval_error(&shared, r#"__korvid.windowAction(7, "bounce", "")"#);
        assert!(message.contains("unknown action `bounce`"), "{message}");
        let message = eval_error(&shared, r#"__korvid.windowAction(7, "close", "")"#);
        assert!(message.contains("unknown window 7"), "{message}");
        let message = eval_error(&shared, r#"__korvid.windowAction("x", "close", "")"#);
        assert!(message.contains("expected a number"), "{message}");
        let message = eval_error(&shared, r#"__korvid.windowAction(-1, "close", "")"#);
        assert!(message.contains("non-negative integer"), "{message}");
        let message = eval_error(&shared, r#"__korvid.appAction("explode", false)"#);
        assert!(message.contains("unknown action `explode`"), "{message}");

        {
            let mut engine = shared.engine.borrow_mut();
            engine
                .eval(r#"__korvid.appAction("activate", true)"#)
                .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        }
        let state = shared.state.borrow();
        assert_eq!(state.actions.len(), 1);
        assert!(matches!(state.actions[0], Action::App(AppAction::Activate(true))));
        Ok(())
    }

    #[test]
    fn native_notify_ignores_unknown_windows() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        {
            let mut engine = shared.engine.borrow_mut();
            engine
                .eval("__korvid.notify(99)")
                .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        }
        assert!(shared.state.borrow().dirty.is_empty());
        Ok(())
    }

    #[test]
    fn prelude_is_a_module_with_the_expected_helpers() -> Result<(), RunnerError> {
        let (shared, _entry) = prepared()?;
        let mut engine = shared.engine.borrow_mut();
        let value = engine
            .eval("typeof __korvid_render === 'function' && typeof __korvid_dispatch === 'function'")
            .map_err(|error| RunnerError::Engine(describe_js_error(&mut engine, &error)))?;
        assert_eq!(value.as_boolean(), Some(true));
        Ok(())
    }
}
