//! gpui-kit integration (ADR 029): one-time initialization of `gpui-base` and
//! `gpui-component` for a GPUI application. Window roots are wrapped in
//! `gpui_base::Root` by the host, and `Assets` composes the bundled icons.

use gpui::App;

/// Marks a GPUI `App` whose gpui-kit layers have been initialized. A global is
/// tied to the application, so it survives dev realm reloads and covers both
/// the runner launch callback and tests that drive `Shared::launch` directly.
struct Initialized;

impl gpui::Global for Initialized {}

/// Initialize the gpui-kit layers once per application, before any window is
/// opened. Headless paths never reach this: they have no GPUI `App`.
pub(crate) fn ensure_init(cx: &mut App) {
    if cx.has_global::<Initialized>() {
        return;
    }
    gpui_component::init(cx);
    cx.set_global(Initialized);
}
