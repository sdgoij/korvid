//! `app.openWindow` options: the JSON payload the prelude sends to the host
//! and its conversion to a GPUI `WindowOptions` (types/korvid.d.ts).

use gpui::{
    App, Bounds, TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, point, px, size,
};
use serde::Deserialize;

pub(crate) const DEFAULT_WIDTH: f64 = 800.0;
pub(crate) const DEFAULT_HEIGHT: f64 = 600.0;

/// A queued command for an existing window; applied once JS returns to the
/// host with a live `&mut App`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowAction {
    SetTitle(String),
    Close,
    Refresh,
    Activate,
    Focus(String),
    ScrollListToItem(ListScrollSpec),
}

/// Payload for `window.scrollListToItem`: a `uniformList` element id, the item
/// index to bring into view, and GPUI's `UniformListScrollHandle` options.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ListScrollSpec {
    pub(crate) element_id: String,
    pub(crate) index: usize,
    #[serde(default)]
    pub(crate) strategy: ListScrollStrategy,
    #[serde(default)]
    pub(crate) offset: usize,
    #[serde(default)]
    pub(crate) strict: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ListScrollStrategy {
    Top,
    Center,
    Bottom,
    #[default]
    Nearest,
}

/// A queued application-level command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppAction {
    Quit,
    Activate(bool),
    ClipboardWrite(String),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WindowOptionsSpec {
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) width: Option<f64>,
    #[serde(default)]
    pub(crate) height: Option<f64>,
    #[serde(default)]
    pub(crate) x: Option<f64>,
    #[serde(default)]
    pub(crate) y: Option<f64>,
    #[serde(default)]
    pub(crate) centered: Option<bool>,
    #[serde(default)]
    pub(crate) maximized: Option<bool>,
    #[serde(default)]
    pub(crate) fullscreen: Option<bool>,
    #[serde(default)]
    pub(crate) resizable: Option<bool>,
    #[serde(default)]
    pub(crate) movable: Option<bool>,
    #[serde(default)]
    pub(crate) minimizable: Option<bool>,
    #[serde(default)]
    pub(crate) focus: Option<bool>,
    #[serde(default)]
    pub(crate) show: Option<bool>,
    #[serde(default)]
    pub(crate) kind: Option<WindowKindSpec>,
    #[serde(default)]
    pub(crate) background: Option<BackgroundSpec>,
    #[serde(default)]
    pub(crate) titlebar: Option<TitlebarSpec>,
    #[serde(default)]
    pub(crate) min_size: Option<SizeSpec>,
    #[serde(default)]
    pub(crate) app_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum WindowKindSpec {
    Normal,
    Popup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BackgroundSpec {
    #[default]
    Opaque,
    Transparent,
    Blurred,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TitlebarSpec {
    #[serde(default)]
    pub(crate) transparent: Option<bool>,
    #[serde(default)]
    pub(crate) traffic_light_position: Option<PointSpec>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PointSpec {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SizeSpec {
    pub(crate) width: f64,
    pub(crate) height: f64,
}

impl WindowOptionsSpec {
    /// Reject values that cannot become a window before GPUI is involved.
    pub(crate) fn validate(&self) -> Result<(), String> {
        validate_positive("width", self.width)?;
        validate_positive("height", self.height)?;
        validate_finite("x", self.x)?;
        validate_finite("y", self.y)?;
        if let Some(min_size) = &self.min_size {
            validate_positive("minSize.width", Some(min_size.width))?;
            validate_positive("minSize.height", Some(min_size.height))?;
        }
        if let Some(position) = self
            .titlebar
            .as_ref()
            .and_then(|titlebar| titlebar.traffic_light_position.as_ref())
        {
            validate_finite("titlebar.trafficLightPosition.x", Some(position.x))?;
            validate_finite("titlebar.trafficLightPosition.y", Some(position.y))?;
        }
        Ok(())
    }

    pub(crate) fn to_gpui(&self, cx: &App) -> WindowOptions {
        let width = px(self.width.unwrap_or(DEFAULT_WIDTH) as f32);
        let height = px(self.height.unwrap_or(DEFAULT_HEIGHT) as f32);
        let window_size = size(width, height);
        let centered = match self.centered {
            Some(centered) => centered,
            None => self.x.is_none() && self.y.is_none(),
        };
        let bounds = if centered {
            Bounds::centered(None, window_size, cx)
        } else {
            Bounds {
                origin: point(px(self.x.unwrap_or(0.0) as f32), px(self.y.unwrap_or(0.0) as f32)),
                size: window_size,
            }
        };
        let window_bounds = if self.maximized == Some(true) {
            WindowBounds::Maximized(bounds)
        } else if self.fullscreen == Some(true) {
            WindowBounds::Fullscreen(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        let titlebar = Some(TitlebarOptions {
            title: self.title.as_ref().map(|title| title.clone().into()),
            appears_transparent: self
                .titlebar
                .as_ref()
                .and_then(|titlebar| titlebar.transparent)
                .unwrap_or(false),
            traffic_light_position: self
                .titlebar
                .as_ref()
                .and_then(|titlebar| titlebar.traffic_light_position.as_ref())
                .map(|position| point(px(position.x as f32), px(position.y as f32))),
        });

        WindowOptions {
            window_bounds: Some(window_bounds),
            titlebar,
            focus: self.focus.unwrap_or(true),
            show: self.show.unwrap_or(true),
            kind: match self.kind.unwrap_or(WindowKindSpec::Normal) {
                WindowKindSpec::Normal => WindowKind::Normal,
                WindowKindSpec::Popup => WindowKind::PopUp,
            },
            is_resizable: self.resizable.unwrap_or(true),
            is_minimizable: self.minimizable.unwrap_or(true),
            is_movable: self.movable.unwrap_or(true),
            window_background: match self.background.unwrap_or_default() {
                BackgroundSpec::Opaque => WindowBackgroundAppearance::Opaque,
                BackgroundSpec::Transparent => WindowBackgroundAppearance::Transparent,
                BackgroundSpec::Blurred => WindowBackgroundAppearance::Blurred,
            },
            window_min_size: self
                .min_size
                .as_ref()
                .map(|min_size| size(px(min_size.width as f32), px(min_size.height as f32))),
            app_id: self.app_id.clone(),
            ..WindowOptions::default()
        }
    }
}

fn validate_finite(name: &str, value: Option<f64>) -> Result<(), String> {
    match value {
        Some(number) if number.is_finite() => Ok(()),
        Some(_) => Err(format!("{name} must be a finite number")),
        None => Ok(()),
    }
}

fn validate_positive(name: &str, value: Option<f64>) -> Result<(), String> {
    match value {
        Some(number) if number.is_finite() && number > 0.0 => Ok(()),
        Some(_) => Err(format!("{name} must be a positive number")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<WindowOptionsSpec, serde_json::Error> {
        serde_json::from_str(json)
    }

    fn parse_ok(json: &str) -> WindowOptionsSpec {
        match parse(json) {
            Ok(spec) => spec,
            Err(error) => panic!("options did not parse: {error}"),
        }
    }

    #[test]
    fn parses_the_contract_fields() {
        let spec = parse_ok(
            r#"{
                "title": "Counter",
                "width": 400,
                "height": 300,
                "x": 10,
                "y": 20,
                "resizable": false,
                "minimizable": false,
                "movable": false,
                "focus": false,
                "show": false,
                "kind": "popup",
                "background": "transparent",
                "titlebar": { "transparent": true, "trafficLightPosition": { "x": 10, "y": 12 } },
                "minSize": { "width": 100, "height": 50 },
                "appId": "dev.korvid.counter"
            }"#,
        );
        assert_eq!(spec.title.as_deref(), Some("Counter"));
        assert_eq!(spec.width, Some(400.0));
        assert_eq!(spec.height, Some(300.0));
        assert_eq!(spec.kind, Some(WindowKindSpec::Popup));
        assert_eq!(spec.background, Some(BackgroundSpec::Transparent));
        assert_eq!(spec.app_id.as_deref(), Some("dev.korvid.counter"));
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn defaults_apply_when_fields_are_omitted() {
        let spec = parse_ok("{}");
        assert_eq!(spec.title, None);
        assert_eq!(spec.width, None);
        assert_eq!(spec.centered, None);
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn rejects_unknown_and_miscased_keys() {
        assert!(parse(r#"{"bogus": true}"#).is_err());
        assert!(parse(r#"{"widthPx": 400}"#).is_err());
        assert!(parse(r#"{"minSize": {"width": 1}}"#).is_err());
        assert!(parse(r#"{"kind": "dialog"}"#).is_err());
        assert!(parse(r#"{"background": "frosted"}"#).is_err());
    }

    #[test]
    fn validates_dimensions_and_min_size() {
        assert!(parse(r#"{"width": 1e400}"#).is_err());
        for json in [
            r#"{"width": 0}"#,
            r#"{"height": -1}"#,
            r#"{"minSize": {"width": 0, "height": 10}}"#,
            r#"{"minSize": {"width": 10, "height": -5}}"#,
        ] {
            let spec = parse_ok(json);
            assert!(spec.validate().is_err(), "{json} should be rejected");
        }
        let spec = parse_ok(r#"{"width": 400.5, "height": 300.25}"#);
        assert!(spec.validate().is_ok());
    }
}
