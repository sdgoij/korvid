//! Stateful kit text fields (Input, Textarea): GPUI entities created through
//! `gpui-component`, retained in `HostState` keyed by element id and carried
//! across development realm reloads so text, selection and focus survive
//! re-renders.

use gpui::{App, AppContext as _, Entity, EventEmitter, Subscription, Window};
use gpui_base::input::{InputBaseState, InputEvent, InputModeKind};
use gpui_component::input::{EditorState, InputState, TextareaState};

use crate::host::Shared;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KitFieldKind {
    Input,
    Textarea,
    Editor,
}

pub(crate) struct KitFieldSpec {
    pub(crate) kind: KitFieldKind,
    pub(crate) value: Option<String>,
    pub(crate) default_value: Option<String>,
    pub(crate) placeholder: String,
    pub(crate) masked: bool,
    pub(crate) language: Option<String>,
    pub(crate) line_numbers: Option<bool>,
    pub(crate) input_handler: Option<u64>,
    pub(crate) submit_handler: Option<u64>,
}

/// A handle to the concrete field state, cloned out of `HostState` so the
/// element can be built outside the state borrow.
#[derive(Clone)]
pub(crate) enum KitFieldHandle {
    Input(Entity<InputState>),
    Textarea(Entity<TextareaState>),
    Editor(Entity<EditorState>),
}

impl KitFieldHandle {
    pub(crate) fn kind(&self) -> KitFieldKind {
        match self {
            Self::Input(_) => KitFieldKind::Input,
            Self::Textarea(_) => KitFieldKind::Textarea,
            Self::Editor(_) => KitFieldKind::Editor,
        }
    }
}

/// The entity that owns the input-event subscriptions and dispatches JS
/// handlers. It lives as long as the field slot.
pub(crate) struct KitInputEvents {
    shared: Shared,
    window_id: u64,
    multiline: bool,
    input_handler: Option<u64>,
    submit_handler: Option<u64>,
}

impl KitInputEvents {
    pub(crate) fn set_handlers(&mut self, input: Option<u64>, submit: Option<u64>) {
        self.input_handler = input;
        self.submit_handler = submit;
    }
}

pub(crate) struct KitFieldSlot {
    handle: KitFieldHandle,
    events: Entity<KitInputEvents>,
    language: Option<String>,
    _subscription: Subscription,
}

impl KitFieldSlot {
    pub(crate) fn handle(&self) -> KitFieldHandle {
        self.handle.clone()
    }

    pub(crate) fn events(&self) -> Entity<KitInputEvents> {
        self.events.clone()
    }

    pub(crate) fn kind(&self) -> KitFieldKind {
        self.handle.kind()
    }

    pub(crate) fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }
}

/// Create the field state, its event entity and the subscription from the
/// field's `InputEvent`s to the JS handlers.
pub(crate) fn create_slot(
    shared: Shared,
    window_id: u64,
    spec: &KitFieldSpec,
    window: &mut Window,
    cx: &mut App,
) -> KitFieldSlot {
    let events = cx.new(|_| KitInputEvents {
        shared,
        window_id,
        multiline: spec.kind == KitFieldKind::Textarea,
        input_handler: spec.input_handler,
        submit_handler: spec.submit_handler,
    });
    let (handle, subscription) = match spec.kind {
        KitFieldKind::Input => {
            let placeholder = spec.placeholder.clone();
            let masked = spec.masked;
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder).masked(masked));
            let subscription = subscribe(&events, &state, window, cx);
            let handle = KitFieldHandle::Input(state);
            set_initial_value(&handle, spec, window, cx);
            (handle, subscription)
        }
        KitFieldKind::Textarea => {
            let placeholder = spec.placeholder.clone();
            let state = cx.new(|cx| TextareaState::new(window, cx).placeholder(placeholder));
            let subscription = subscribe(&events, &state, window, cx);
            let handle = KitFieldHandle::Textarea(state);
            set_initial_value(&handle, spec, window, cx);
            (handle, subscription)
        }
        KitFieldKind::Editor => {
            let placeholder = spec.placeholder.clone();
            let language = spec.language.clone();
            let line_numbers = spec.line_numbers;
            let state = cx.new(|cx| {
                let mut state = EditorState::new(window, cx).placeholder(placeholder);
                if let Some(language) = language {
                    state = state.language(language);
                }
                if let Some(line_numbers) = line_numbers {
                    state = state.line_number(line_numbers);
                }
                state
            });
            let subscription = subscribe(&events, &state, window, cx);
            let handle = KitFieldHandle::Editor(state);
            set_initial_value(&handle, spec, window, cx);
            (handle, subscription)
        }
    };
    KitFieldSlot {
        handle,
        events,
        language: spec.language.clone(),
        _subscription: subscription,
    }
}

/// Refresh placeholder, masked state and the controlled value on an existing
/// field entity. Uncontrolled fields keep what the user typed.
pub(crate) fn sync_field(handle: &KitFieldHandle, spec: &KitFieldSpec, window: &mut Window, cx: &mut App) {
    match handle {
        KitFieldHandle::Input(state) => {
            sync_state(state, spec, window, cx);
            let masked = spec.masked;
            state.update(cx, |state, cx| {
                if state.presentation().is_masked() != masked {
                    state.set_masked(masked, window, cx);
                }
            });
        }
        KitFieldHandle::Textarea(state) => sync_state(state, spec, window, cx),
        KitFieldHandle::Editor(state) => {
            sync_state(state, spec, window, cx);
            if let Some(line_numbers) = spec.line_numbers {
                state.update(cx, |state, cx| state.set_line_number(line_numbers, window, cx));
            }
        }
    }
}

fn set_initial_value(handle: &KitFieldHandle, spec: &KitFieldSpec, window: &mut Window, cx: &mut App) {
    let initial = spec.value.clone().or_else(|| spec.default_value.clone());
    let Some(initial) = initial else {
        return;
    };
    match handle {
        KitFieldHandle::Input(state) => {
            state.update(cx, |state, cx| state.set_value(initial, window, cx));
        }
        KitFieldHandle::Textarea(state) => {
            state.update(cx, |state, cx| state.set_value(initial, window, cx));
        }
        KitFieldHandle::Editor(state) => {
            state.update(cx, |state, cx| state.set_value(initial, window, cx));
        }
    }
}

fn sync_state<M>(state: &Entity<InputBaseState<M>>, spec: &KitFieldSpec, window: &mut Window, cx: &mut App)
where
    M: InputModeKind + 'static,
{
    let placeholder = spec.placeholder.clone();
    let value = spec.value.clone();
    state.update(cx, |state, cx| {
        let placeholder_matches = {
            let presentation = state.presentation();
            let current: &str = presentation.placeholder().as_ref();
            current == placeholder.as_str()
        };
        if !placeholder_matches {
            state.set_placeholder(placeholder, window, cx);
        }
        if let Some(value) = value {
            let current = state.value();
            let current: &str = current.as_ref();
            if current != value.as_str() {
                state.set_value(value, window, cx);
            }
        }
    });
}

fn subscribe<M>(
    events: &Entity<KitInputEvents>,
    state: &Entity<InputBaseState<M>>,
    window: &mut Window,
    cx: &mut App,
) -> Subscription
where
    M: InputModeKind + 'static,
    InputBaseState<M>: EventEmitter<InputEvent> + 'static,
{
    events.update(cx, |_this, cx| {
        cx.subscribe_in(
            state,
            window,
            |this: &mut KitInputEvents, state, event, _window, cx| match event {
                InputEvent::Change => {
                    if let Some(handler_id) = this.input_handler {
                        let payload = field_payload(state.read(cx));
                        this.shared.dispatch(this.window_id, handler_id, &payload, cx);
                    }
                }
                InputEvent::PressEnter { secondary, .. } => {
                    if (!this.multiline || *secondary)
                        && let Some(handler_id) = this.submit_handler
                    {
                        let payload = field_payload(state.read(cx));
                        this.shared.dispatch(this.window_id, handler_id, &payload, cx);
                    }
                }
                InputEvent::Focus | InputEvent::Blur => {}
            },
        )
    })
}

fn field_payload<M: InputModeKind>(state: &InputBaseState<M>) -> String {
    let value = state.value();
    let text: &str = value.as_ref();
    let selection = state.selected_range();
    serde_json::json!({
        "value": text,
        "selection": {
            "start": utf16_offset(text, selection.start),
            "end": utf16_offset(text, selection.end),
        },
    })
    .to_string()
}

/// Convert a UTF-8 byte offset in `text` to a UTF-16 code unit offset, the
/// unit used by the `InputEvent` contract.
fn utf16_offset(text: &str, byte_offset: usize) -> usize {
    let clamped = byte_offset.min(text.len());
    let mut offset = 0;
    for (index, ch) in text.char_indices() {
        if index >= clamped {
            break;
        }
        offset += ch.len_utf16();
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::utf16_offset;

    #[test]
    fn converts_byte_offsets_to_utf16_code_units() {
        let text = "a😀b";
        assert_eq!(utf16_offset(text, 0), 0);
        assert_eq!(utf16_offset(text, 1), 1);
        assert_eq!(utf16_offset(text, 5), 3);
        assert_eq!(utf16_offset(text, text.len()), 4);
        assert_eq!(utf16_offset(text, 99), 4);
    }
}
