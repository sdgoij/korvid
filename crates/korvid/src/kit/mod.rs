//! gpui-kit integration (ADR 029): one-time initialization of `gpui-base` and
//! `gpui-component` for a GPUI application, the `korvid/kit` theme state and
//! the normalization of the JS theme input.

pub(crate) mod chart;
pub(crate) mod components;
pub(crate) mod dock;
pub(crate) mod fields;
pub(crate) mod grid;
pub(crate) mod select;
pub(crate) mod table;
pub(crate) mod tree;

use gpui::{App, Hsla, Rgba, WindowAppearance, px};
use gpui_base::ScrollbarMode;
use gpui_component::theme::{Theme as ComponentTheme, ThemeMode};
use serde::Deserialize;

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

/// Whether a platform appearance is a dark one.
pub(crate) fn appearance_is_dark(appearance: WindowAppearance) -> bool {
    matches!(appearance, WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum RequestedMode {
    #[default]
    Light,
    Dark,
    System,
}

#[derive(Clone, Debug, Default)]
struct ColorOverrides {
    background: Option<Hsla>,
    foreground: Option<Hsla>,
    border: Option<Hsla>,
    surface: Option<Hsla>,
}

/// The validated theme configuration requested by JS. Unset fields keep their
/// previous value across `setTheme` calls; the effective palette is resolved
/// separately.
#[derive(Clone, Debug, Default)]
pub(crate) struct KitThemeSpec {
    requested_mode: RequestedMode,
    accent: Option<Hsla>,
    radius: Option<f32>,
    colors: ColorOverrides,
    scrollbar: Option<ScrollbarMode>,
}

/// A validated partial theme update parsed from the JS `setTheme` argument.
#[derive(Clone, Debug, Default)]
pub(crate) struct ThemeInput {
    requested_mode: Option<RequestedMode>,
    accent: Option<Hsla>,
    radius: Option<f32>,
    colors: ColorOverrides,
    scrollbar: Option<ScrollbarMode>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawThemeInput {
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    accent: Option<String>,
    #[serde(default)]
    radius: Option<f64>,
    #[serde(default)]
    colors: Option<RawThemeColors>,
    #[serde(default)]
    scrollbar: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawThemeColors {
    #[serde(default)]
    background: Option<String>,
    #[serde(default)]
    foreground: Option<String>,
    #[serde(default)]
    border: Option<String>,
    #[serde(default)]
    surface: Option<String>,
}

/// Parse and validate a `setTheme(...)` JSON payload.
pub(crate) fn parse_theme_input(json: &str) -> Result<ThemeInput, String> {
    let raw: RawThemeInput = serde_json::from_str(json).map_err(|error| format!("invalid theme: {error}"))?;
    let requested_mode = match raw.mode.as_deref() {
        None => None,
        Some("light") => Some(RequestedMode::Light),
        Some("dark") => Some(RequestedMode::Dark),
        Some("system") => Some(RequestedMode::System),
        Some(other) => {
            return Err(format!(
                "theme.mode: expected \"light\", \"dark\" or \"system\", got \"{other}\""
            ));
        }
    };
    let accent = raw
        .accent
        .as_deref()
        .map(|value| parse_hex_color("accent", value))
        .transpose()?;
    let radius = match raw.radius {
        None => None,
        Some(value) if value.is_finite() && value >= 0.0 && value <= f64::from(u32::MAX) => Some(value as f32),
        Some(_) => return Err("theme.radius: expected a finite non-negative number".to_owned()),
    };
    let colors = match raw.colors {
        None => ColorOverrides::default(),
        Some(colors) => ColorOverrides {
            background: colors
                .background
                .as_deref()
                .map(|value| parse_hex_color("colors.background", value))
                .transpose()?,
            foreground: colors
                .foreground
                .as_deref()
                .map(|value| parse_hex_color("colors.foreground", value))
                .transpose()?,
            border: colors
                .border
                .as_deref()
                .map(|value| parse_hex_color("colors.border", value))
                .transpose()?,
            surface: colors
                .surface
                .as_deref()
                .map(|value| parse_hex_color("colors.surface", value))
                .transpose()?,
        },
    };
    let scrollbar = raw
        .scrollbar
        .as_deref()
        .map(|mode| match mode {
            "scrolling" => Ok(ScrollbarMode::Scrolling),
            "hover" => Ok(ScrollbarMode::Hover),
            "always" => Ok(ScrollbarMode::Always),
            other => Err(format!(
                "theme.scrollbar: expected \"scrolling\", \"hover\" or \"always\", got \"{other}\""
            )),
        })
        .transpose()?;
    Ok(ThemeInput {
        requested_mode,
        accent,
        radius,
        colors,
        scrollbar,
    })
}

fn parse_hex_color(property: &str, value: &str) -> Result<Hsla, String> {
    let invalid = || format!("theme.{property}: expected a #rgb, #rrggbb or #rrggbbaa colour, got \"{value}\"");
    let hex = value.strip_prefix('#').ok_or_else(invalid)?;
    if !hex.is_ascii() || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid());
    }
    let (r, g, b, a) = match hex.len() {
        3 => {
            let nibble = |index: usize| -> u8 {
                let text = &hex[index..index + 1];
                u8::from_str_radix(text, 16).map(|value| value * 17).unwrap_or(0)
            };
            (nibble(0), nibble(1), nibble(2), 255)
        }
        6 => {
            let value = u32::from_str_radix(hex, 16).map_err(|_| invalid())?;
            (
                ((value >> 16) & 0xff) as u8,
                ((value >> 8) & 0xff) as u8,
                (value & 0xff) as u8,
                255,
            )
        }
        8 => {
            let value = u32::from_str_radix(hex, 16).map_err(|_| invalid())?;
            (
                ((value >> 24) & 0xff) as u8,
                ((value >> 16) & 0xff) as u8,
                ((value >> 8) & 0xff) as u8,
                (value & 0xff) as u8,
            )
        }
        _ => return Err(invalid()),
    };
    Ok(Hsla::from(Rgba {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a: f32::from(a) / 255.0,
    }))
}

fn hsla_to_hex(color: Hsla) -> String {
    let rgba: Rgba = color.into();
    let channel = |value: f32| -> u8 { (value.clamp(0.0, 1.0) * 255.0).round() as u8 };
    let (r, g, b, a) = (channel(rgba.r), channel(rgba.g), channel(rgba.b), channel(rgba.a));
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

fn scrollbar_name(mode: ScrollbarMode) -> &'static str {
    match mode {
        ScrollbarMode::Scrolling => "scrolling",
        ScrollbarMode::Hover => "hover",
        ScrollbarMode::Always => "always",
    }
}

fn default_scrollbar_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "scrolling"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "hover"
    }
}

struct Palette {
    background: &'static str,
    foreground: &'static str,
    border: &'static str,
    surface: &'static str,
    accent: &'static str,
}

const LIGHT_PALETTE: Palette = Palette {
    background: "#ffffff",
    foreground: "#0a0a0a",
    border: "#e5e5e5",
    surface: "#f5f5f5",
    accent: "#171717",
};

const DARK_PALETTE: Palette = Palette {
    background: "#0a0a0a",
    foreground: "#fafafa",
    border: "#262626",
    surface: "#171717",
    accent: "#fafafa",
};

const DEFAULT_RADIUS: f32 = 6.0;

#[derive(Clone, Debug)]
struct KitThemeColorsSnapshot {
    background: String,
    foreground: String,
    border: String,
    surface: String,
}

/// The effective theme returned to JS by `getTheme()` and passed to
/// `onThemeChange` listeners.
#[derive(Clone, Debug)]
pub(crate) struct KitThemeSnapshot {
    mode: &'static str,
    accent: String,
    radius: f32,
    colors: KitThemeColorsSnapshot,
    scrollbar: &'static str,
}

impl KitThemeSnapshot {
    /// Resolve a preview before the GPUI theme is applied (headless mode, or
    /// the synchronous return value of `setTheme`).
    fn preview(spec: &KitThemeSpec, system_dark: bool) -> Self {
        let dark = match spec.requested_mode {
            RequestedMode::Light => false,
            RequestedMode::Dark => true,
            RequestedMode::System => system_dark,
        };
        let palette = if dark { &DARK_PALETTE } else { &LIGHT_PALETTE };
        Self {
            mode: if dark { "dark" } else { "light" },
            accent: spec
                .accent
                .map(hsla_to_hex)
                .unwrap_or_else(|| palette.accent.to_owned()),
            radius: spec.radius.unwrap_or(DEFAULT_RADIUS),
            colors: KitThemeColorsSnapshot {
                background: spec
                    .colors
                    .background
                    .map(hsla_to_hex)
                    .unwrap_or_else(|| palette.background.to_owned()),
                foreground: spec
                    .colors
                    .foreground
                    .map(hsla_to_hex)
                    .unwrap_or_else(|| palette.foreground.to_owned()),
                border: spec
                    .colors
                    .border
                    .map(hsla_to_hex)
                    .unwrap_or_else(|| palette.border.to_owned()),
                surface: spec
                    .colors
                    .surface
                    .map(hsla_to_hex)
                    .unwrap_or_else(|| palette.surface.to_owned()),
            },
            scrollbar: spec
                .scrollbar
                .map(scrollbar_name)
                .unwrap_or_else(default_scrollbar_name),
        }
    }

    fn from_theme(theme: &ComponentTheme) -> Self {
        Self {
            mode: theme.mode.name(),
            accent: hsla_to_hex(theme.colors.accent),
            radius: f32::from(theme.radius),
            colors: KitThemeColorsSnapshot {
                background: hsla_to_hex(theme.colors.background),
                foreground: hsla_to_hex(theme.colors.foreground),
                border: hsla_to_hex(theme.colors.border),
                surface: hsla_to_hex(theme.colors.muted),
            },
            scrollbar: scrollbar_name(theme.scrollbar_mode),
        }
    }

    pub(crate) fn to_json(&self) -> String {
        serde_json::json!({
            "mode": self.mode,
            "accent": self.accent,
            "radius": self.radius,
            "colors": {
                "background": self.colors.background,
                "foreground": self.colors.foreground,
                "border": self.colors.border,
                "surface": self.colors.surface,
            },
            "scrollbar": self.scrollbar,
        })
        .to_string()
    }
}

/// Theme state carried across dev realm reloads.
#[derive(Clone, Debug)]
pub(crate) struct KitThemeState {
    spec: KitThemeSpec,
    effective: KitThemeSnapshot,
    system_dark: bool,
}

impl Default for KitThemeState {
    fn default() -> Self {
        let spec = KitThemeSpec::default();
        let effective = KitThemeSnapshot::preview(&spec, false);
        Self {
            spec,
            effective,
            system_dark: false,
        }
    }
}

impl KitThemeState {
    pub(crate) fn spec(&self) -> KitThemeSpec {
        self.spec.clone()
    }

    pub(crate) fn system_requested(&self) -> bool {
        self.spec.requested_mode == RequestedMode::System
    }

    pub(crate) fn system_dark(&self) -> bool {
        self.system_dark
    }

    pub(crate) fn apply_input(&mut self, input: ThemeInput) {
        if let Some(mode) = input.requested_mode {
            self.spec.requested_mode = mode;
        }
        if let Some(accent) = input.accent {
            self.spec.accent = Some(accent);
        }
        if let Some(radius) = input.radius {
            self.spec.radius = Some(radius);
        }
        if let Some(background) = input.colors.background {
            self.spec.colors.background = Some(background);
        }
        if let Some(foreground) = input.colors.foreground {
            self.spec.colors.foreground = Some(foreground);
        }
        if let Some(border) = input.colors.border {
            self.spec.colors.border = Some(border);
        }
        if let Some(surface) = input.colors.surface {
            self.spec.colors.surface = Some(surface);
        }
        if let Some(scrollbar) = input.scrollbar {
            self.spec.scrollbar = Some(scrollbar);
        }
        self.effective = KitThemeSnapshot::preview(&self.spec, self.system_dark);
    }

    pub(crate) fn set_system_dark(&mut self, dark: bool) {
        self.system_dark = dark;
        if self.system_requested() {
            self.effective = KitThemeSnapshot::preview(&self.spec, dark);
        }
    }

    pub(crate) fn set_applied(&mut self, snapshot: KitThemeSnapshot, system_dark: bool) {
        self.system_dark = system_dark;
        self.effective = snapshot;
    }

    pub(crate) fn effective_json(&self) -> String {
        self.effective.to_json()
    }
}

/// Apply the requested theme to the GPUI component and base globals. Returns
/// the effective snapshot and the platform's dark-appearance state.
pub(crate) fn apply_theme(cx: &mut App, spec: &KitThemeSpec) -> (KitThemeSnapshot, bool) {
    apply_theme_with_appearance(cx, spec, cx.window_appearance())
}

pub(crate) fn apply_theme_with_appearance(
    cx: &mut App,
    spec: &KitThemeSpec,
    appearance: WindowAppearance,
) -> (KitThemeSnapshot, bool) {
    let system_dark = appearance_is_dark(appearance);
    let dark = match spec.requested_mode {
        RequestedMode::Light => false,
        RequestedMode::Dark => true,
        RequestedMode::System => system_dark,
    };
    let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    // Reloading the mode's registered theme also clears earlier overrides; the
    // update below then applies the current spec, so removing an override in a
    // later setTheme call restores the default.
    ComponentTheme::change(mode, None, cx);
    let accent = spec.accent;
    let colors = spec.colors.clone();
    let radius = spec.radius;
    ComponentTheme::update(cx, |theme| {
        if let Some(radius) = radius {
            theme.radius = px(radius);
        }
        if let Some(tint) = accent {
            theme.colors.accent = tint;
            theme.colors.primary = tint;
        }
        if let Some(color) = colors.background {
            theme.colors.background = color;
        }
        if let Some(color) = colors.foreground {
            theme.colors.foreground = color;
        }
        if let Some(color) = colors.border {
            theme.colors.border = color;
        }
        if let Some(color) = colors.surface {
            theme.colors.muted = color;
        }
    });
    if let Some(mode) = spec.scrollbar {
        ComponentTheme::set_scrollbar_mode(mode, cx);
    } else {
        ComponentTheme::sync_scrollbar_appearance(cx);
    }
    let theme = ComponentTheme::global(cx);
    (KitThemeSnapshot::from_theme(theme), system_dark)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_theme_inputs() -> Result<(), String> {
        let input = parse_theme_input(
            r##"{"mode":"dark","accent":"#4f8cff","radius":8,"colors":{"background":"#111","foreground":"#eeeeee","border":"#33333380","surface":"#1a1a1a"},"scrollbar":"always"}"##,
        )?;
        assert_eq!(input.requested_mode, Some(RequestedMode::Dark));
        assert_eq!(input.radius, Some(8.0));
        assert_eq!(input.scrollbar, Some(ScrollbarMode::Always));
        let state = {
            let mut state = KitThemeState::default();
            state.apply_input(input);
            state
        };
        let json: serde_json::Value = serde_json::from_str(&state.effective_json()).map_err(|e| e.to_string())?;
        assert_eq!(json["mode"], "dark");
        assert_eq!(json["accent"], "#4f8cff");
        assert_eq!(json["radius"], 8.0);
        assert_eq!(json["colors"]["background"], "#111111");
        assert_eq!(json["colors"]["border"], "#33333380");
        assert_eq!(json["scrollbar"], "always");
        Ok(())
    }

    #[test]
    fn rejects_invalid_theme_inputs() {
        let cases = [
            (r#"{"bogus":true}"#, "unknown field"),
            (r#"{"mode":"sepia"}"#, "theme.mode"),
            (r#"{"accent":"blue"}"#, "theme.accent"),
            (r#"{"radius":-1}"#, "theme.radius"),
            (r#"{"scrollbar":"sometimes"}"#, "theme.scrollbar"),
            (r##"{"colors":{"background":"#12"}}"##, "theme.colors.background"),
        ];
        for (input, needle) in cases {
            let error = match parse_theme_input(input) {
                Ok(_) => panic!("expected `{input}` to be rejected"),
                Err(error) => error,
            };
            assert!(error.contains(needle), "{input}: {error}");
        }
    }

    #[test]
    fn partial_inputs_keep_previous_values_and_system_resolves_from_appearance() -> Result<(), String> {
        let mut state = KitThemeState::default();
        state.apply_input(parse_theme_input(r##"{"mode":"system","accent":"#abcdef"}"##)?);
        state.set_system_dark(true);
        let json: serde_json::Value =
            serde_json::from_str(&state.effective_json()).map_err(|error| error.to_string())?;
        assert_eq!(json["mode"], "dark");
        assert_eq!(json["accent"], "#abcdef");
        state.apply_input(parse_theme_input(r#"{"radius":10}"#)?);
        let json: serde_json::Value =
            serde_json::from_str(&state.effective_json()).map_err(|error| error.to_string())?;
        assert_eq!(json["mode"], "dark");
        assert_eq!(json["accent"], "#abcdef");
        assert_eq!(json["radius"], 10.0);
        Ok(())
    }
}
