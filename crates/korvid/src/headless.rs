//! Display-free execution of a Korvid app: the real Slag host and JS prelude
//! driven without GPUI. This is the bindings' test renderer (the "vnode test
//! renderer" in CONTRIBUTING.md) and the basis for a headless smoke path: it
//! runs `main(app)`, synthesizes a window for every `app.openWindow`, renders
//! element descriptions, dispatches handler events and pumps effects and
//! promise jobs.
//!
//! GPUI conversion and the live focus system are out of scope here: style and
//! element validation live in `convert.rs` and focus/key routing lives in the
//! GPUI integration tests. Handlers that only read the event payload (clicks,
//! mouse, scroll, key payloads) run through the same prelude dispatch path a
//! window would use.

use gpui::{ClickEvent, Modifiers, MouseButton, MouseClickEvent, MouseDownEvent, MouseUpEvent, point, px};

use crate::convert;
use crate::host::Shared;
use crate::host_builder::HostBuilder;
use crate::runner::{Bundle, RunnerError};

/// A Korvid app running on the real host and prelude with no GPUI window.
pub struct Headless {
    shared: Shared,
}

impl Headless {
    /// Validate the bundle, prepare the host and run its `main(app)` without a
    /// display. Startup errors are returned like `runner::run` reports them.
    pub fn launch(bundle: &Bundle) -> Result<Self, RunnerError> {
        Self::launch_with_host(bundle, HostBuilder::new())
    }

    /// Like [`Headless::launch`], applying a host crate's [`HostBuilder`]
    /// (native globals, built-in modules and launch hooks) before `main(app)`.
    pub fn launch_with_host(bundle: &Bundle, host: HostBuilder) -> Result<Self, RunnerError> {
        bundle.validate()?;
        let (shared, entry) = Shared::prepare(bundle, host)?;
        shared.launch_headless(entry).map_err(RunnerError::Startup)?;
        Ok(Self { shared })
    }

    /// The window ids opened by the app so far, in ascending order.
    pub fn window_ids(&self) -> Vec<u64> {
        self.shared.headless_window_ids()
    }

    /// Render the window's current element description (the same JSON the GPUI
    /// converter consumes), then run the effects that render queued and pump
    /// promise jobs, in the order a GPUI frame runs them. The returned tree is
    /// the one rendered before those effects; render again to see their state.
    pub fn render(&self, window_id: u64) -> Result<String, String> {
        self.shared.render_headless(window_id)
    }

    /// Dispatch an event to a handler id from the last rendered tree, using the
    /// event JSON shape in `types/korvid.d.ts`, then process the effects and
    /// jobs it queued. Handler exceptions are returned instead of logged.
    pub fn dispatch(&self, window_id: u64, handler_id: u64, event_json: &str) -> Result<(), String> {
        self.shared.dispatch_headless(window_id, handler_id, event_json)
    }

    /// Dispatch a primary-button click with the contract's `ClickEvent`
    /// payload (no modifiers, click count 1, position 0,0).
    pub fn click(&self, window_id: u64, handler_id: u64) -> Result<(), String> {
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(0.0), px(0.0)),
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        let event = ClickEvent::Mouse(MouseClickEvent {
            down: MouseDownEvent::default(),
            up,
        });
        self.dispatch(window_id, handler_id, &convert::click_event_json(&event))
    }
}

impl Drop for Headless {
    fn drop(&mut self) {
        let code = self.shared.exit_code().unwrap_or(0);
        self.shared.run_exit_hooks(code);
        self.shared.teardown_native();
    }
}
