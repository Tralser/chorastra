//! The three outcomes of a command or guarded helper: done, refused with a reason, or unknown to Rust.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use crate::config;
use crate::messages::Texts;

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

/// Format a string identically to Python's `repr(str)`.
pub fn py_repr_str(text: &str) -> String {
    crate::json::quoted(text)
}

/// A JSON value as the `repr()` of Python shows it.
pub fn py_repr_value(value: &Value) -> String {
    if let Some(nonfinite) = crate::json::nonfinite_repr(value) {
        return nonfinite.to_owned();
    }
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) if number.is_f64() => number.as_f64().map(crate::json::float).unwrap_or_else(|| number.to_string()),
        Value::Number(number) => number.to_string(),
        Value::String(text) => py_repr_str(text),
        Value::Array(items) => format!("[{}]", items.iter().map(py_repr_value).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => {
            let pairs: Vec<String> = map.iter().map(|(key, value)| format!("{}: {}", py_repr_str(key), py_repr_value(value))).collect();
            format!("{{{}}}", pairs.join(", "))
        }
    }
}

/// A JSON value as the `str()` of Python writes it. Empty string for a falsy value, as in `str(value or "")`.
pub fn py_text(value: Option<&Value>) -> String {
    match value.filter(|value| crate::json::is_set(Some(value))) {
        None => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => py_repr_value(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn python_repr_matches_quotes_escapes_and_scalars() {
        assert_eq!(py_repr_str("abc"), "'abc'");
        assert_eq!(py_repr_str("a'b"), "\"a'b\"");
        assert_eq!(py_repr_str("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(py_repr_str("x\\y\nz"), r"'x\\y\nz'");
        assert_eq!(py_repr_str("café 🚀"), "'café 🚀'");
        assert_eq!(py_repr_str("a\x00b"), r"'a\x00b'");

        assert_eq!(py_repr_value(&json!(null)), "None");
        assert_eq!(py_repr_value(&json!(1)), "1");
        assert_eq!(py_repr_value(&json!("yes")), "'yes'");
        assert_eq!(py_repr_value(&json!([])), "[]");
        assert_eq!(py_repr_value(&json!({})), "{}");
        assert_eq!(py_repr_value(&json!({"a": [1.5, true]})), "{'a': [1.5, True]}");

        let said: Vec<_> = [json!(null), json!(0), json!("a'b"), json!(-1)].iter().map(|value| py_text(Some(value))).collect();
        assert_eq!((py_text(None), said), (String::new(), vec![String::new(), String::new(), "a'b".into(), "-1".into()]));
    }
}
