//! The stateless kit `Chart` component: declarative JSON data mapped onto the
//! `gpui-component` chart widgets (`bar`, `line`, `area`, `pie`, `scatter`,
//! `radar`, `radialBar`, `candlestick`).

use gpui::prelude::*;
use gpui::{AnyElement, App, SharedString, Window, px};
use gpui_component::chart::{
    AreaChart, BarChart, CandlestickChart, LineChart, PieChart, RadarChart, RadialBarChart, ScatterChart,
};
use serde_json::Value;

use crate::convert::{ConvertError, NodeDesc, StyleFlags};
use crate::host::Shared;
use crate::kit::components::{bool_prop, check_props, string_prop, wrap_with_interactivity};

#[derive(Clone, Debug)]
struct CategoryDatum {
    label: SharedString,
    value: f64,
}

#[derive(Clone, Debug)]
struct PointDatum {
    x: f64,
    y: f64,
}

#[derive(Clone, Debug)]
struct CandleDatum {
    label: SharedString,
    open: f64,
    high: f64,
    low: f64,
    close: f64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ChartKind {
    Bar,
    Line,
    Area,
    Pie,
    Scatter,
    Radar,
    RadialBar,
    Candlestick,
}

fn chart_kind(node: &NodeDesc) -> Result<ChartKind, ConvertError> {
    let name = string_prop(node, "kind")?.unwrap_or_else(|| "bar".to_owned());
    let kind = match name.as_str() {
        "bar" => ChartKind::Bar,
        "line" => ChartKind::Line,
        "area" => ChartKind::Area,
        "pie" => ChartKind::Pie,
        "scatter" => ChartKind::Scatter,
        "radar" => ChartKind::Radar,
        "radialBar" => ChartKind::RadialBar,
        "candlestick" => ChartKind::Candlestick,
        other => {
            return Err(ConvertError::new(
                &node.path,
                "kind",
                format!(
                    "unknown chart kind `{other}`; expected bar, line, area, pie, scatter, radar, radialBar or candlestick"
                ),
            ));
        }
    };
    Ok(kind)
}

fn number_field(node: &NodeDesc, object: &serde_json::Map<String, Value>, key: &str) -> Result<f64, ConvertError> {
    let Some(value) = object.get(key) else {
        return Err(ConvertError::new(
            &node.path,
            "data",
            format!("chart datum is missing `{key}`"),
        ));
    };
    let Some(number) = value.as_f64() else {
        return Err(ConvertError::wrong_type(&node.path, "data", "a finite number", value));
    };
    if !number.is_finite() {
        return Err(ConvertError::new(
            &node.path,
            "data",
            format!("chart datum `{key}` must be finite"),
        ));
    }
    Ok(number)
}

fn label_field(
    node: &NodeDesc,
    object: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<SharedString, ConvertError> {
    let Some(value) = object.get(key) else {
        return Err(ConvertError::new(
            &node.path,
            "data",
            format!("chart datum is missing `{key}`"),
        ));
    };
    let Some(text) = value.as_str() else {
        return Err(ConvertError::wrong_type(&node.path, "data", "a string", value));
    };
    Ok(SharedString::from(text.to_owned()))
}

fn data_array(node: &NodeDesc) -> Result<&Vec<Value>, ConvertError> {
    match node.props.get("data") {
        Some(Value::Array(items)) => Ok(items),
        Some(other) => Err(ConvertError::wrong_type(
            &node.path,
            "data",
            "an array of chart data objects",
            other,
        )),
        None => Err(ConvertError::new(&node.path, "data", "Chart requires a `data` array")),
    }
}

fn parse_category_data(node: &NodeDesc) -> Result<Vec<CategoryDatum>, ConvertError> {
    let items = data_array(node)?;
    let mut data = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "data",
                "a chart datum object",
                item,
            ));
        };
        data.push(CategoryDatum {
            label: label_field(node, object, "label")?,
            value: number_field(node, object, "value")?,
        });
    }
    Ok(data)
}

fn parse_point_data(node: &NodeDesc) -> Result<Vec<PointDatum>, ConvertError> {
    let items = data_array(node)?;
    let mut data = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "data",
                "a chart datum object",
                item,
            ));
        };
        data.push(PointDatum {
            x: number_field(node, object, "x")?,
            y: number_field(node, object, "y")?,
        });
    }
    Ok(data)
}

fn parse_candle_data(node: &NodeDesc) -> Result<Vec<CandleDatum>, ConvertError> {
    let items = data_array(node)?;
    let mut data = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "data",
                "a chart datum object",
                item,
            ));
        };
        data.push(CandleDatum {
            label: label_field(node, object, "label")?,
            open: number_field(node, object, "open")?,
            high: number_field(node, object, "high")?,
            low: number_field(node, object, "low")?,
            close: number_field(node, object, "close")?,
        });
    }
    Ok(data)
}

fn axis_options(node: &NodeDesc) -> Result<(bool, bool, bool, bool, bool), ConvertError> {
    let x_axis = bool_prop(node, "xAxis")?.unwrap_or(true);
    let y_axis = bool_prop(node, "yAxis")?.unwrap_or(false);
    let grid = bool_prop(node, "grid")?.unwrap_or(true);
    let interactive = bool_prop(node, "interactive")?.unwrap_or(true);
    let appear = bool_prop(node, "appear")?.unwrap_or(true);
    Ok((x_axis, y_axis, grid, interactive, appear))
}

pub(crate) fn build_chart(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(
        node,
        "Chart",
        &["kind", "data", "xAxis", "yAxis", "grid", "interactive", "appear"],
    )?;
    let kind = chart_kind(node)?;
    let (x_axis, y_axis, grid, interactive, appear) = axis_options(node)?;
    let id = SharedString::from(node.id.clone());

    let chart: AnyElement = match kind {
        ChartKind::Bar => {
            let data = parse_category_data(node)?;
            BarChart::new(data)
                .id(id)
                .band(|datum| datum.label.clone())
                .value(|datum| datum.value)
                .label(|datum| datum.label.clone())
                .label_axis(x_axis)
                .value_axis(y_axis)
                .grid(grid)
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::Line => {
            let data = parse_category_data(node)?;
            LineChart::new(data)
                .id(id)
                .x(|datum| datum.label.clone())
                .y(|datum| datum.value)
                .x_axis(x_axis)
                .y_axis(y_axis)
                .grid(grid)
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::Area => {
            let data = parse_category_data(node)?;
            AreaChart::new(data)
                .id(id)
                .x(|datum| datum.label.clone())
                .y(|datum| datum.value)
                .x_axis(x_axis)
                .y_axis(y_axis)
                .grid(grid)
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::Pie => {
            let data = parse_category_data(node)?;
            PieChart::new(data)
                .id(id)
                .value(|datum| datum.value as f32)
                .label(|datum| datum.label.clone())
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::Scatter => {
            let data = parse_point_data(node)?;
            ScatterChart::new(data)
                .id(id)
                .x(|datum| datum.x)
                .y(|datum| datum.y)
                .y_axis(y_axis)
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::Radar => {
            let data = parse_category_data(node)?;
            RadarChart::new(data)
                .id(id)
                .value(|datum| datum.value)
                .label(|datum| datum.label.clone())
                .grid(grid)
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::RadialBar => {
            let data = parse_category_data(node)?;
            RadialBarChart::new(data)
                .id(id)
                .value(|datum| datum.value)
                .tooltip_name(|datum| datum.label.clone())
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
        ChartKind::Candlestick => {
            let data = parse_candle_data(node)?;
            CandlestickChart::new(data)
                .id(id)
                .x(|datum| datum.label.clone())
                .open(|datum| datum.open)
                .high(|datum| datum.high)
                .low(|datum| datum.low)
                .close(|datum| datum.close)
                .x_axis(x_axis)
                .y_axis(y_axis)
                .grid(grid)
                .interactive(interactive)
                .appear(appear)
                .into_any_element()
        }
    };

    let mut container = gpui::div().w_full().h(px(200.0)).child(chart);
    container.style().refine(&style);
    wrap_with_interactivity(container.into_any_element(), node, flags, shared, window_id, window, cx)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn node(props: Value) -> NodeDesc {
        match serde_json::from_value(serde_json::json!({
            "type": "kit",
            "path": "root.0",
            "id": "chart",
            "props": props,
        })) {
            Ok(node) => node,
            Err(error) => panic!("fixture: {error}"),
        }
    }

    #[test]
    fn parses_valid_kinds_and_rejects_bad_data() {
        let line = node(serde_json::json!({
            "component": "Chart",
            "kind": "line",
            "data": [{ "label": "A", "value": 1.5 }],
        }));
        assert!(chart_kind(&line).is_ok());
        let data = parse_category_data(&line).expect("parse category data");
        assert_eq!(data[0].label.as_ref(), "A");
        assert_eq!(data[0].value, 1.5);

        let candle = node(serde_json::json!({
            "component": "Chart",
            "kind": "candlestick",
            "data": [{ "label": "Mon", "open": 1, "high": 3, "low": 0.5, "close": 2 }],
        }));
        assert!(parse_candle_data(&candle).is_ok());

        let unknown = node(serde_json::json!({ "component": "Chart", "kind": "donut", "data": [] }));
        assert!(
            chart_kind(&unknown)
                .expect_err("unknown kind")
                .message
                .contains("unknown chart kind")
        );

        let missing = node(serde_json::json!({ "component": "Chart", "kind": "pie" }));
        assert!(
            parse_category_data(&missing)
                .expect_err("missing data")
                .message
                .contains("`data`")
        );

        let bad_datum = node(serde_json::json!({
            "component": "Chart",
            "kind": "bar",
            "data": [{ "label": "A" }],
        }));
        assert!(
            parse_category_data(&bad_datum)
                .expect_err("missing value")
                .message
                .contains("`value`")
        );
    }
}
