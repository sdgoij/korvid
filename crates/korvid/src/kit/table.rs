//! The stateless kit `Table` component: declarative columns and rows rendered
//! with the composable `gpui-component` table primitives.

use gpui::prelude::*;
use gpui::{AnyElement, App, SharedString, Window, px};
use gpui_component::Sizable as _;
use gpui_component::table::{Table, TableBody, TableCaption, TableCell, TableHead, TableHeader, TableRow};
use serde_json::Value;

use crate::convert::{ConvertError, NodeDesc, StyleFlags};
use crate::host::Shared;
use crate::kit::components::{check_props, size_prop, string_prop, wrap_with_interactivity};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum CellAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug)]
struct KitTableColumn {
    key: Option<String>,
    label: String,
    width: Option<f32>,
    align: CellAlign,
}

fn parse_columns(node: &NodeDesc) -> Result<Vec<KitTableColumn>, ConvertError> {
    let value = match node.props.get("columns") {
        Some(value) => value,
        None => {
            return Err(ConvertError::new(
                &node.path,
                "columns",
                "Table requires a `columns` array",
            ));
        }
    };
    let Some(items) = value.as_array() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "columns",
            "an array of column objects",
            value,
        ));
    };
    let mut columns = Vec::with_capacity(items.len());
    for item in items {
        let Some(object) = item.as_object() else {
            return Err(ConvertError::wrong_type(&node.path, "columns", "a column object", item));
        };
        let key = match object.get("key") {
            None | Some(Value::Null) => None,
            Some(Value::String(key)) if !key.is_empty() => Some(key.clone()),
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "columns",
                    "a non-empty key string",
                    other,
                ));
            }
        };
        let label = match object.get("label") {
            None | Some(Value::Null) => None,
            Some(Value::String(label)) => Some(label.clone()),
            Some(other) => {
                return Err(ConvertError::wrong_type(&node.path, "columns", "a label string", other));
            }
        };
        let label = match (label, &key) {
            (Some(label), _) => label,
            (None, Some(key)) => key.clone(),
            (None, None) => {
                return Err(ConvertError::new(
                    &node.path,
                    "columns",
                    "a Table column requires `key` or `label`",
                ));
            }
        };
        let width = match object.get("width") {
            None | Some(Value::Null) => None,
            Some(value) => {
                let Some(width) = value.as_f64() else {
                    return Err(ConvertError::wrong_type(
                        &node.path,
                        "columns",
                        "a positive width number",
                        value,
                    ));
                };
                if !width.is_finite() || width <= 0.0 {
                    return Err(ConvertError::new(
                        &node.path,
                        "columns",
                        "column width must be a positive finite number",
                    ));
                }
                Some(width as f32)
            }
        };
        let align = match object.get("align") {
            None | Some(Value::Null) => CellAlign::Left,
            Some(Value::String(align)) => match align.as_str() {
                "left" => CellAlign::Left,
                "center" => CellAlign::Center,
                "right" => CellAlign::Right,
                other => {
                    return Err(ConvertError::new(
                        &node.path,
                        "columns",
                        format!("unknown column align `{other}`; expected left, center or right"),
                    ));
                }
            },
            Some(other) => {
                return Err(ConvertError::wrong_type(
                    &node.path,
                    "columns",
                    "an alignment string",
                    other,
                ));
            }
        };
        columns.push(KitTableColumn {
            key,
            label,
            width,
            align,
        });
    }
    Ok(columns)
}

fn cell_text(node: &NodeDesc, value: Option<&Value>) -> Result<String, ConvertError> {
    match value {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Bool(flag)) => Ok(flag.to_string()),
        Some(Value::Number(number)) => Ok(number.to_string()),
        Some(other) => Err(ConvertError::wrong_type(
            &node.path,
            "rows",
            "a string, number, boolean or null cell",
            other,
        )),
    }
}

fn parse_rows(node: &NodeDesc, columns: &[KitTableColumn]) -> Result<Vec<Vec<String>>, ConvertError> {
    let value = match node.props.get("rows") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(value) => value,
    };
    let Some(items) = value.as_array() else {
        return Err(ConvertError::wrong_type(
            &node.path,
            "rows",
            "an array of row arrays or row objects",
            value,
        ));
    };
    let mut rows = Vec::with_capacity(items.len());
    for item in items {
        let mut cells = Vec::with_capacity(columns.len());
        if let Some(array) = item.as_array() {
            for index in 0..columns.len() {
                cells.push(cell_text(node, array.get(index))?);
            }
        } else if let Some(object) = item.as_object() {
            for column in columns {
                let key = column.key.as_deref().unwrap_or(&column.label);
                cells.push(cell_text(node, object.get(key))?);
            }
        } else {
            return Err(ConvertError::wrong_type(
                &node.path,
                "rows",
                "a row array or row object",
                item,
            ));
        }
        rows.push(cells);
    }
    Ok(rows)
}

pub(crate) fn build_table(
    node: &NodeDesc,
    style: gpui::StyleRefinement,
    flags: &StyleFlags,
    shared: &Shared,
    window_id: u64,
    window: &mut Window,
    cx: &mut App,
) -> Result<AnyElement, ConvertError> {
    check_props(node, "Table", &["columns", "rows", "caption", "size"])?;
    let columns = parse_columns(node)?;
    let rows = parse_rows(node, &columns)?;
    let mut table = Table::new().id(node.id.clone());
    if let Some(size) = size_prop(node)? {
        table = table.with_size(size);
    }

    let mut header_row = TableRow::new();
    for column in &columns {
        let mut head = TableHead::new();
        head = match column.align {
            CellAlign::Left => head,
            CellAlign::Center => head.text_center(),
            CellAlign::Right => head.text_right(),
        };
        if let Some(width) = column.width {
            head = head.w(px(width));
        }
        head = head.child(SharedString::from(column.label.clone()));
        header_row = header_row.child(head);
    }
    table = table.child(TableHeader::new().child(header_row));

    let mut body = TableBody::new();
    for (row_index, cells) in rows.into_iter().enumerate() {
        let mut row = TableRow::new().id(SharedString::from(format!("{}-row-{}", node.id, row_index)));
        for (column, text) in columns.iter().zip(cells) {
            let mut cell = TableCell::new();
            cell = match column.align {
                CellAlign::Left => cell,
                CellAlign::Center => cell.text_center(),
                CellAlign::Right => cell.text_right(),
            };
            if let Some(width) = column.width {
                cell = cell.w(px(width));
            }
            cell = cell.child(SharedString::from(text));
            row = row.child(cell);
        }
        body = body.child(row);
    }
    table = table.child(body);

    if let Some(caption) = string_prop(node, "caption")? {
        table = table.child(TableCaption::new().child(SharedString::from(caption)));
    }
    table.style().refine(&style);
    wrap_with_interactivity(table.into_any_element(), node, flags, shared, window_id, window, cx)
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn node(props: Value) -> NodeDesc {
        match serde_json::from_value(serde_json::json!({
            "type": "kit",
            "path": "root.0",
            "id": "table",
            "props": props,
        })) {
            Ok(node) => node,
            Err(error) => panic!("fixture: {error}"),
        }
    }

    #[test]
    fn parses_columns_and_rows_and_rejects_bad_values() {
        let table = node(serde_json::json!({
            "component": "Table",
            "columns": [
                { "key": "name", "label": "Name" },
                { "key": "age", "align": "right", "width": 80 },
            ],
            "rows": [
                { "name": "Ada", "age": 36 },
                ["Grace", 85],
                { "name": "Null", "age": null },
            ],
        }));
        let columns = parse_columns(&table).expect("columns");
        assert_eq!(columns[1].label, "age");
        assert!(matches!(columns[1].align, CellAlign::Right));
        let rows = parse_rows(&table, &columns).expect("rows");
        assert_eq!(
            rows,
            vec![
                vec!["Ada".to_owned(), "36".to_owned()],
                vec!["Grace".to_owned(), "85".to_owned()],
                vec!["Null".to_owned(), String::new()],
            ]
        );

        let missing = node(serde_json::json!({ "component": "Table" }));
        assert!(
            parse_columns(&missing)
                .expect_err("missing columns")
                .message
                .contains("`columns`")
        );

        let nameless = node(serde_json::json!({ "component": "Table", "columns": [{ "width": 10 }] }));
        assert!(
            parse_columns(&nameless)
                .expect_err("nameless column")
                .message
                .contains("`key` or `label`")
        );

        let bad_align = node(serde_json::json!({
            "component": "Table",
            "columns": [{ "key": "a", "align": "justify" }],
        }));
        assert!(
            parse_columns(&bad_align)
                .expect_err("bad align")
                .message
                .contains("unknown column align")
        );

        let columns = parse_columns(&node(serde_json::json!({
            "component": "Table",
            "columns": [{ "key": "a" }],
        })))
        .expect("one column");
        let bad_cell = node(serde_json::json!({
            "component": "Table",
            "columns": [{ "key": "a" }],
            "rows": [[{ "nested": true }]],
        }));
        assert!(
            parse_rows(&bad_cell, &columns)
                .expect_err("bad cell")
                .message
                .contains("expected")
        );
    }
}
