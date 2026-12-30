//! JSON and decimal numbers written the way Python writes them, as in the files that are already stored: two spaces per level.

use serde_json::{Map, Value};

use crate::db::Cell;
use crate::text::is_printable;

/// The shortest decimal that reads back as the same number.
pub fn float(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value.is_sign_negative() { "-inf" } else { "inf" }.into();
    }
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
            if let Some(name) = nonfinite_name(value) {
                return out.push_str(name);
            }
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
        _ => write_simple(value, out),
    }
}

/// A number, or something that is the same in both programs.
fn write_simple(value: &Value, out: &mut String) {
    match value {
        Value::Number(n) if n.is_f64() => out.push_str(&float(n.as_f64().unwrap_or_default())),
        _ => out.push_str(&value.to_string()),
    }
}

/// In a single line.
pub fn line(value: &Value) -> String {
    let mut out = String::new();
    write_line(value, &|text, out| out.push_str(&Value::from(text).to_string()), &mut out);
    out
}

/// In a single line with every other alphabet escaped.
pub fn ascii_line(value: &Value) -> String {
    let mut out = String::new();
    let quoted = |text: &str, out: &mut String| {
        for ch in Value::from(text).to_string().chars() {
            if ch.is_ascii() && ch != '\u{7f}' {
                out.push(ch);
            } else {
                out.extend(ch.encode_utf16(&mut [0; 2]).iter().map(|unit| format!("\\u{unit:04x}")));
            }
        }
    };
    write_line(value, &quoted, &mut out);
    out
}

fn write_line(value: &Value, quoted: &dyn Fn(&str, &mut String), out: &mut String) {
    match value {
        Value::String(text) => quoted(text, out),
        Value::Array(items) => {
            out.push('[');
            for (n, item) in items.iter().enumerate() {
                out.push_str(if n > 0 { ", " } else { "" });
                write_line(item, quoted, out);
            }
            out.push(']');
        }
        Value::Object(fields) => {
            if let Some(name) = nonfinite_name(value) {
                return out.push_str(name);
            }
            out.push('{');
            for (n, (name, item)) in fields.iter().enumerate() {
                out.push_str(if n > 0 { ", " } else { "" });
                quoted(name, out);
                out.push_str(": ");
                write_line(item, quoted, out);
            }
            out.push('}');
        }
        _ => write_simple(value, out),
    }
}

/// A row with the names of its columns.
pub fn record(names: &[&str], row: &[Cell]) -> Option<Map<String, Value>> {
    names.iter().zip(row).map(|(name, cell)| Some(((*name).to_owned(), from_cell(cell)?))).collect()
}

/// The object kept in a text column. Empty when there is nothing in it, and nothing when it is something else.
pub fn object(cell: &Cell) -> Option<Map<String, Value>> {
    if cell.text().is_empty() { Some(Map::new()) } else { serde_json::from_str(cell.text()).ok() }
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

/// Whether a value counts as a yes: not missing, empty, zero or false.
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

/// A text between quotes, as Python writes it.
pub fn quoted(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::from(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ if ch == quote => out.extend(['\\', ch]),
            _ if is_printable(ch) => out.push(ch),
            _ => out.push_str(&match ch as u32 {
                code @ ..0x100 => format!("\\x{code:02x}"),
                code @ ..0x10000 => format!("\\u{code:04x}"),
                code => format!("\\U{code:08x}"),
            }),
        }
    }
    out.push(quote);
    out
}

const NONFINITE_KEY: &str = "__chorastra_nonfinite__";

/// If `value` is the sentinel produced by `parse_python_json` for `NaN`/`Infinity`/`-Infinity`, return Python's repr.
pub fn nonfinite_repr(value: &Value) -> Option<&'static str> {
    let map = value.as_object()?;
    if map.len() != 1 {
        return None;
    }
    match map.get(NONFINITE_KEY)?.as_str()? {
        "nan" => Some("nan"),
        "inf" => Some("inf"),
        "-inf" => Some("-inf"),
        _ => None,
    }
}

/// The same inside a file.
fn nonfinite_name(value: &Value) -> Option<&'static str> {
    Some(match nonfinite_repr(value)? {
        "nan" => "NaN",
        "inf" => "Infinity",
        _ => "-Infinity",
    })
}

/// A number, which may be one of those that JSON cannot hold.
pub fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| nonfinite_repr(value)?.parse().ok())
}

/// Parse JSON bytes with Python `json.loads` semantics: rejects UTF-8 BOM and invalid UTF-8 cleanly, and tolerates
/// non-finite tokens (`NaN`, `Infinity`, `-Infinity`) as sentinel objects so unused keys succeed while numeric checks refuse.
pub fn parse_python_json(raw: &[u8]) -> Result<Value, String> {
    if raw.starts_with(b"\xef\xbb\xbf") {
        return Err("Unexpected UTF-8 BOM (decode using utf-8-sig): line 1 column 1 (char 0)".to_owned());
    }
    match serde_json::from_slice(raw) {
        Ok(value) => Ok(value),
        Err(first_err) => {
            let text = std::str::from_utf8(raw).map_err(|err| err.to_string())?;
            if let Some(sanitized) = replace_nonfinite_tokens(text)
                && let Ok(value) = serde_json::from_str(&sanitized)
            {
                return Ok(value);
            }
            Err(first_err.to_string())
        }
    }
}

fn replace_nonfinite_tokens(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    let mut changed = false;
    let is_delim = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b',' | b']' | b'}' | b':');
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            let ch = text[i..].chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
            continue;
        }
        if b == b'"' {
            in_string = true;
            out.push('"');
            i += 1;
            continue;
        }
        let prev_ok = i == 0 || is_delim(bytes[i - 1]) || bytes[i - 1] == b'[';
        let rest = &text[i..];
        let size = rest.find(|ch: char| !matches!(ch, '0'..='9' | '+' | '-' | '.' | 'e' | 'E')).unwrap_or(rest.len());
        let is_huge = rest[..size].parse::<f64>().is_ok_and(f64::is_infinite);
        let matched = if !prev_ok {
            None
        } else if is_huge {
            Some((size, if b == b'-' { "-inf" } else { "inf" }))
        } else if rest.starts_with("-Infinity") {
            Some(("-Infinity".len(), "-inf"))
        } else if rest.starts_with("Infinity") {
            Some(("Infinity".len(), "inf"))
        } else if rest.starts_with("NaN") {
            Some(("NaN".len(), "nan"))
        } else {
            None
        };
        if let Some((len, kind)) = matched {
            let next_ok = i + len == bytes.len() || is_delim(bytes[i + len]);
            if next_ok {
                out.push_str(&format!(r#"{{"{NONFINITE_KEY}":"{kind}"}}"#));
                i += len;
                changed = true;
                continue;
            }
        }
        let ch = text[i..].chars().next()?;
        out.push(ch);
        i += ch.len_utf8();
    }
    changed.then_some(out)
}

/// A value inside a text, as Python writes it: plain at first, and quoted inside a list.
pub fn python(value: &Value) -> String {
    fn inside(value: &Value) -> String {
        match value {
            Value::String(text) => quoted(text),
            Value::Null => "None".to_owned(),
            Value::Bool(is_true) => if *is_true { "True" } else { "False" }.to_owned(),
            Value::Array(items) => format!("[{}]", items.iter().map(inside).collect::<Vec<_>>().join(", ")),
            Value::Object(fields) => {
                let fields: Vec<String> =
                    fields.iter().map(|(name, value)| format!("{}: {}", inside(&name.as_str().into()), inside(value))).collect();
                format!("{{{}}}", fields.join(", "))
            }
            Value::Number(_) => line(value),
        }
    }
    value.as_str().map_or_else(|| inside(value), str::to_owned)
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

    #[test]
    fn numbers_that_are_not_finite_are_kept() {
        let value = parse_python_json(br#"{"a": NaN, "b": [Infinity, -Infinity, 1e999, -2E+400, 1.5e3], "NaN": "1e999 NaN"}"#).unwrap();
        assert_eq!(line(&value), r#"{"a": NaN, "b": [Infinity, -Infinity, Infinity, -Infinity, 1500.0], "NaN": "1e999 NaN"}"#);
        assert_eq!(pretty(&value["b"][0]), "Infinity");
        assert!(number(&value["a"]).unwrap().is_nan());
        assert_eq!((number(&value["b"][1]), number(&value["b"][4]), number(&value["NaN"])), (Some(f64::NEG_INFINITY), Some(1500.0), None));
        assert!(parse_python_json(b"{\"a\": NaNo}").is_err());
    }

    #[test]
    fn values_can_go_inside_a_text() {
        let value = json!(["a", "it's", "\"'", "\n\u{7f}\u{200b}\\ñ", null, true, 1.0, {"k": []}]);
        assert_eq!(python(&value), r#"['a', "it's", '"\'', '\n\x7f\u200b\\ñ', None, True, 1.0, {'k': []}]"#);
        assert_eq!(python(&"it's".into()), "it's");
    }

    #[test]
    fn single_lines_can_keep_or_escape_other_alphabets() {
        let value = json!({"ñ": ["a\"\n", 1.0, null], "🎵": {}, "x": []});
        assert_eq!(line(&value), "{\"ñ\": [\"a\\\"\\n\", 1.0, null], \"🎵\": {}, \"x\": []}");
        assert_eq!(ascii_line(&value), "{\"\\u00f1\": [\"a\\\"\\n\", 1.0, null], \"\\ud83c\\udfb5\": {}, \"x\": []}");
    }
}
