//! The three outcomes of a command or guarded helper: done, refused with a reason, or unknown to Rust.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use crate::config;
use crate::messages::Texts;
use crate::text::is_printable;

/// Why a command or helper stopped without a value.
#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    /// A known policy refusal, with the exact localized reason for the user (exit code 2).
    Refuse(String),
    /// Outside what Rust handles cleanly; hand off untouched to the Python engine.
    Defer,
}

/// Done (`Ok`), refused with a reason (`Err(Stop::Refuse)`), or unknown (`Err(Stop::Defer)`).
pub type Answer<T = String> = Result<T, Stop>;

impl Stop {
    /// Refuse with a catalog message in the given language.
    pub fn refuse(texts: &Texts, key: &str, fields: &[(&str, &str)]) -> Self {
        Self::Refuse(if fields.is_empty() { texts.get(key).to_owned() } else { texts.with(key, fields) })
    }

    /// Refuse using the installation language (matching Python's `messages.text(key, **kw)` without `cfg`).
    pub fn install(home: &Path, key: &str, fields: &[(&str, &str)]) -> Self {
        Self::refuse(Texts::of(config::language(home)), key, fields)
    }
}

/// Turn an `Option` or `Result` into `Answer`, deferring to Python on absence or error.
pub trait Defer<T> {
    fn defer(self) -> Answer<T>;
}

impl<T> Defer<T> for Option<T> {
    fn defer(self) -> Answer<T> {
        self.ok_or(Stop::Defer)
    }
}

impl<T, E> Defer<T> for Result<T, E> {
    fn defer(self) -> Answer<T> {
        self.map_err(|_| Stop::Defer)
    }
}

/// Convert a command's `Answer<ExitCode>` into `Option<ExitCode>` for `commands::run`.
pub fn finish(answer: Answer<ExitCode>, home: &Path, plain: bool) -> Option<ExitCode> {
    match answer {
        Ok(code) => Some(code),
        Err(Stop::Refuse(why)) => Some(crate::commands::refuse(&why, Texts::of(config::language(home)), plain)),
        Err(Stop::Defer) => None,
    }
}

/// Convert a command's `Answer<String>` into `Option<ExitCode>`, printing stdout on success.
pub fn finish_text(answer: Answer<String>, home: &Path, plain: bool) -> Option<ExitCode> {
    finish(answer.map(|text| crate::commands::print(&text)), home, plain)
}

/// Format a string as Python's `repr()` does. Returns `None` on control characters where Python's escaping differs.
pub fn py_repr_str(text: &str) -> Option<String> {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '\t' => out.push_str(r"\t"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if is_printable(c) => out.push(c),
            _ => return None,
        }
    }
    out.push(quote);
    Some(out)
}

/// A JSON value as the `repr()` of Python shows it.
pub fn py_repr_value(value: &Value) -> Option<String> {
    let all = |shown: Option<Vec<String>>| shown.map(|shown| shown.join(", "));
    match value {
        Value::Null => Some("None".into()),
        Value::Bool(true) => Some("True".into()),
        Value::Bool(false) => Some("False".into()),
        Value::Number(number) if number.is_f64() => number.as_f64().map(crate::json::float),
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) => py_repr_str(text),
        Value::Array(items) => all(items.iter().map(py_repr_value).collect()).map(|items| format!("[{items}]")),
        Value::Object(map) => {
            let pair = |(key, value): (&String, &Value)| Some(format!("{}: {}", py_repr_str(key)?, py_repr_value(value)?));
            all(map.iter().map(pair).collect()).map(|pairs| format!("{{{pairs}}}"))
        }
    }
}

/// A JSON value as the `str()` of Python writes it. Nothing for an empty one, as in `str(value or "")`.
pub fn py_text(value: Option<&Value>) -> Option<String> {
    match value.filter(|value| crate::json::is_set(Some(value))) {
        None => Some(String::new()),
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => py_repr_value(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn python_repr_matches_quotes_escapes_and_scalars() {
        assert_eq!(py_repr_str("abc").as_deref(), Some("'abc'"));
        assert_eq!(py_repr_str("a'b").as_deref(), Some("\"a'b\""));
        assert_eq!(py_repr_str("a'b\"c").as_deref(), Some("'a\\'b\"c'"));
        assert_eq!(py_repr_str("x\\y\nz").as_deref(), Some(r"'x\\y\nz'"));
        assert_eq!(py_repr_str("café 🚀").as_deref(), Some("'café 🚀'"));
        assert_eq!(py_repr_str("a\x00b"), None);

        assert_eq!(py_repr_value(&json!(null)).as_deref(), Some("None"));
        assert_eq!(py_repr_value(&json!(1)).as_deref(), Some("1"));
        assert_eq!(py_repr_value(&json!("yes")).as_deref(), Some("'yes'"));
        assert_eq!(py_repr_value(&json!([])).as_deref(), Some("[]"));
        assert_eq!(py_repr_value(&json!({})).as_deref(), Some("{}"));
        assert_eq!(py_repr_value(&json!({"a": [1.5, true]})).as_deref(), Some("{'a': [1.5, True]}"));

        let said: Vec<_> = [json!(null), json!(0), json!("a'b"), json!(-1)].iter().map(|value| py_text(Some(value)).unwrap()).collect();
        assert_eq!((py_text(None).as_deref(), said), (Some(""), vec![String::new(), String::new(), "a'b".into(), "-1".into()]));
    }
}
