//! How a command or one of its steps ends: done, or stopped with a reason.

use std::panic::Location;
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
    /// Something that this program does not expect, and where it met it.
    Unexpected(&'static Location<'static>),
}

/// Done, or why not.
pub type Answer<T = String> = Result<T, Stop>;

impl Stop {
    #[track_caller]
    pub fn unexpected() -> Self {
        Self::Unexpected(Location::caller())
    }

    /// The reason in words. For something unexpected, the place in this program that a report should name.
    pub fn why(self, texts: &Texts) -> String {
        match self {
            Self::Refuse(why) => why,
            Self::Unexpected(at) => texts.with("err_unexpected", &[("detail", &at.to_string())]),
        }
    }

    /// Refuse with a catalog message in the given language.
    pub fn refuse(texts: &Texts, key: &str, fields: &[(&str, &str)]) -> Self {
        Self::Refuse(if fields.is_empty() { texts.get(key).to_owned() } else { texts.with(key, fields) })
    }

    /// The computer did not do what this program needs.
    pub fn failed(texts: &Texts, error: impl std::fmt::Display) -> Self {
        Self::refuse(texts, "err_unexpected", &[("detail", &error.to_string())])
    }

    /// Refuse using the installation language (matching Python's `messages.text(key, **kw)` without `cfg`).
    pub fn install(home: &Path, key: &str, fields: &[(&str, &str)]) -> Self {
        Self::refuse(Texts::of(config::language(home)), key, fields)
    }
}

/// Turn what should be there into an `Answer`, which remembers the place of the program that missed it.
pub trait OrUnexpected<T> {
    #[track_caller]
    fn or_unexpected(self) -> Answer<T>;
}

impl<T> OrUnexpected<T> for Option<T> {
    #[track_caller]
    fn or_unexpected(self) -> Answer<T> {
        match self {
            Some(value) => Ok(value),
            None => Err(Stop::unexpected()),
        }
    }
}

impl<T, E> OrUnexpected<T> for Result<T, E> {
    #[track_caller]
    fn or_unexpected(self) -> Answer<T> {
        self.ok().or_unexpected()
    }
}

/// The code that a command ends with, after saying why if it could not be done.
pub fn finish(answer: Answer<ExitCode>, home: &Path, plain: bool) -> ExitCode {
    answer.unwrap_or_else(|stop| {
        let texts = Texts::of(config::language(home));
        crate::commands::refuse(&stop.why(texts), texts, plain)
    })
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
