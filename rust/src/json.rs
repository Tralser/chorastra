//! JSON and decimal numbers written the way the Python engine writes them, two spaces per level.

use serde_json::Value;

use crate::db::Cell;

/// The shortest decimal that reads back as the same number.
pub fn float(value: f64) -> String {
    let text = format!("{value:?}");
    match text.split_once('e') {
        Some((digits, power)) => {
            let (sign, power) = power.strip_prefix('-').map_or(('+', power), |power| ('-', power));
            format!("{digits}e{sign}{power:0>2}")
        }
        None => text,
    }
}

pub fn pretty(value: &Value) -> String {
    let mut out = String::new();
    write(value, 0, &mut out);
    out
}

fn write(value: &Value, level: usize, out: &mut String) {
    let line = |out: &mut String, level: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", level));
    };
    match value {
        Value::Array(items) if !items.is_empty() => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                out.push_str(if n > 0 { "," } else { "" });
                line(out, level + 1);
                write(item, level + 1, out);
            }
            line(out, level);
            out.push(']');
        }
        Value::Object(fields) if !fields.is_empty() => {
            out.push('{');
            for (n, (name, item)) in fields.iter().enumerate() {
                out.push_str(if n > 0 { "," } else { "" });
                line(out, level + 1);
                out.push_str(&Value::from(name.as_str()).to_string());
                out.push_str(": ");
                write(item, level + 1, out);
            }
            line(out, level);
            out.push('}');
        }
        Value::Number(n) if n.is_f64() => out.push_str(&float(n.as_f64().unwrap_or_default())),
        _ => out.push_str(&value.to_string()),
    }
}

/// Nothing for an infinite number, which JSON cannot hold.
pub fn from_cell(cell: &Cell) -> Option<Value> {
    Some(match cell {
        Cell::Null => Value::Null,
        Cell::Int(n) => Value::from(*n),
        Cell::Real(n) => Value::Number(serde_json::Number::from_f64(*n)?),
        Cell::Text(text) => Value::from(text.as_str()),
    })
}

/// Whether the engine takes the value as a yes: not missing, empty, zero or false.
pub fn is_set(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(items)) => !items.is_empty(),
        Some(Value::Object(fields)) => !fields.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn numbers_and_nesting_are_written_as_python_does() {
        assert_eq!([1e16, 1e-5, 0.0001, 100.0, 1.5e300].map(float), ["1e+16", "1e-05", "0.0001", "100.0", "1.5e+300"]);
        assert_eq!(
            pretty(&json!({"a": [], "b": [1, {"ñ": 2.0}], "c": {}})),
            "{\n  \"a\": [],\n  \"b\": [\n    1,\n    {\n      \"ñ\": 2.0\n    }\n  ],\n  \"c\": {}\n}"
        );
    }
}
