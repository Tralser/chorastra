//! The English and Spanish texts, shared with the Python engine.

use std::sync::OnceLock;

use serde_json::{Map, Value};

const ENGLISH: &str = include_str!("../../chorastra/messages_en.json");
const SPANISH: &str = include_str!("../../chorastra/messages_es.json");

pub struct Texts(Map<String, Value>);

impl Texts {
    /// The texts of a language, read once.
    pub fn of(language: &str) -> &'static Self {
        static READ: [OnceLock<Texts>; 2] = [OnceLock::new(), OnceLock::new()];
        READ[usize::from(language == "es")].get_or_init(|| Texts::new(language))
    }

    fn new(language: &str) -> Self {
        let source = if language == "es" { SPANISH } else { ENGLISH };
        Texts(serde_json::from_str(source).expect("the texts are checked when the program is built"))
    }

    /// The text for `key`, or nothing noticeable when it does not exist.
    pub fn get(&self, key: &str) -> &str {
        self.0.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    /// The singular or plural text for a number, which is also its `count` field.
    pub fn count(&self, key: &str, count: i64) -> String {
        self.count_with(key, count, &[])
    }

    /// The same with more fields.
    pub fn count_with(&self, key: &str, count: i64, fields: &[(&str, &str)]) -> String {
        let variant = format!("{key}_{}", if count == 1 { "one" } else { "other" });
        let key = if self.0.contains_key(&variant) { &variant } else { key };
        self.with(key, &[&[("count", count.to_string().as_str())], fields].concat())
    }

    pub fn with(&self, key: &str, fields: &[(&str, &str)]) -> String {
        fill(self.get(key), fields)
    }
}

fn fill(template: &str, fields: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(at) = rest.find(['{', '}']) {
        out.push_str(&rest[..at]);
        let mark = &rest[at..];
        if mark.starts_with("{{") || mark.starts_with("}}") {
            out.push_str(&mark[..1]);
            rest = &mark[2..];
            continue;
        }
        let end = mark.find('}').map_or(mark.len(), |end| end + 1);
        let name = mark[..end].trim_matches(['{', '}']);
        match fields.iter().find(|(field, _)| *field == name) {
            Some((_, value)) => out.push_str(value),
            None => out.push_str(&mark[..end]),
        }
        rest = &mark[end..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_languages_have_the_same_texts() {
        let (english, spanish) = (Texts::new("en"), Texts::new("es"));
        assert_eq!(english.0.len(), spanish.0.len());
        assert!(english.0.keys().all(|key| !spanish.get(key).is_empty()));
    }

    #[test]
    fn fields_are_filled_once_and_braces_can_be_written() {
        assert_eq!(fill("{a} and {b}: {{x}}", &[("a", "{b}"), ("b", "2")]), "{b} and 2: {x}");
    }
}
