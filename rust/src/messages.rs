//! The English and Spanish texts.

use std::sync::OnceLock;

use serde_json::{Map, Value};

use crate::assets;

pub struct Texts {
    entries: Map<String, Value>,
    spanish: bool,
}

impl Texts {
    /// The texts of a language, read once.
    pub fn of(language: &str) -> &'static Self {
        static READ: [OnceLock<Texts>; 2] = [OnceLock::new(), OnceLock::new()];
        READ[usize::from(language == "es")].get_or_init(|| Texts::new(language))
    }

    fn new(language: &str) -> Self {
        let spanish = language == "es";
        let file = if spanish { "messages_es.json" } else { "messages_en.json" };
        let raw = assets::text(file).expect("the message catalog is bundled at compile time");
        let entries = serde_json::from_str(&raw);
        Texts { entries: entries.expect("the texts are checked when the program is built"), spanish }
    }

    /// The text for `key`, or nothing noticeable when it does not exist.
    pub fn get(&self, key: &str) -> &str {
        self.entries.get(key).and_then(Value::as_str).unwrap_or_default()
    }

    pub fn is_spanish(&self) -> bool {
        self.spanish
    }

    /// The singular or plural text for a number, which is also its `count` field.
    pub fn count(&self, key: &str, count: i64) -> String {
        self.count_with(key, count, &[])
    }

    /// The same with more fields.
    pub fn count_with(&self, key: &str, count: i64, fields: &[(&str, &str)]) -> String {
        let variant = format!("{key}_{}", if count == 1 { "one" } else { "other" });
        let key = if self.entries.contains_key(&variant) { &variant } else { key };
        self.with(key, &[&[("count", count.to_string().as_str())], fields].concat())
    }

    /// A whole number with its thousands apart.
    pub fn number(&self, value: i64) -> String {
        let text = crate::text::thousands(value);
        if self.spanish { text.replace(',', ".") } else { text }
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
        let found = fields
            .iter()
            .find(|(field, _)| *field == name)
            .or_else(|| name.strip_suffix("!r").and_then(|key| fields.iter().find(|(field, _)| *field == key)));
        match found {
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
        assert_eq!(english.entries.len(), spanish.entries.len());
        assert!(english.entries.keys().all(|key| !spanish.get(key).is_empty()));
    }

    #[test]
    fn fields_are_filled_once_and_braces_can_be_written() {
        assert_eq!(fill("{a} and {b}: {{x}}", &[("a", "{b}"), ("b", "2")]), "{b} and 2: {x}");
        assert_eq!(fill("Invalid: {name!r}", &[("name", "'bad/p'")]), "Invalid: 'bad/p'");
        assert_eq!(fill("{path} vs {path!r}", &[("path", "../x"), ("path!r", "'../x'")]), "../x vs '../x'");
    }
}
