//! Project-local prompt templates: normalization, field extraction, and deterministic expansion.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::chats::{is_invalid_name, is_name};
use crate::db::Db;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::text::{is_blank, is_printable, is_space, length};

pub const NAME_MAX: usize = 80;
pub const BODY_MAX: usize = 20_000;
pub const PROMPT_MAX: usize = 80_000;

/// A placeholder `{{ field }}` inside a template body.
pub fn field() -> &'static Regex {
    static FIELD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{\{[ \t]*([A-Za-z_][A-Za-z0-9_]{0,63})[ \t]*\}\}").expect("the pattern is checked by the tests"));
    &FIELD
}

/// Unique placeholder names in order of first appearance.
pub fn fields(body: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for name in field().captures_iter(body).filter_map(|capture| capture.get(1)) {
        if !found.contains(&name.as_str()) {
            found.push(name.as_str());
        }
    }
    found
}

/// The name without its case, to tell it from the others. Nothing for a name that is not valid, or in an alphabet whose
/// case only the engine knows.
pub fn key(name: &str) -> Option<String> {
    let known = |ch: char| {
        let lower = ch.to_lowercase();
        ch.to_uppercase().flat_map(char::to_lowercase).eq(lower.clone()) && (ch < '\u{250}' || lower.eq([ch]) && ch.to_uppercase().eq([ch]))
    };
    let trimmed = name.trim_matches(is_space);
    ((1..=NAME_MAX).contains(&length(trimmed)) && name.chars().all(|ch| is_printable(ch) && known(ch))).then(|| trimmed.to_lowercase())
}

/// Parse `--var FIELD=VALUE` entries into a map, refusing missing `=` or duplicates with `template_invalid_fields`.
pub fn cli_values_checked<'a>(vars: &[&'a str], texts: &'static Texts) -> Answer<HashMap<&'a str, &'a str>> {
    let mut values = HashMap::with_capacity(vars.len());
    for &entry in vars {
        let Some((name, value)) = entry.split_once('=') else {
            return Err(Stop::refuse(texts, "template_invalid_fields", &[]));
        };
        if values.insert(name, value).is_some() {
            return Err(Stop::refuse(texts, "template_invalid_fields", &[]));
        }
    }
    Ok(values)
}

/// Checked template expansion matching `templates.expand` exact refusal order and `cfg` language.
pub fn expand_checked(db: &Db, project: &str, name: &str, values: &HashMap<&str, &str>, texts: &'static Texts) -> Answer<String> {
    if is_invalid_name(project) {
        return Err(Stop::refuse(texts, "template_invalid_project", &[]));
    }
    if !is_name(project) {
        return Err(Stop::Defer);
    }
    let trimmed = name.trim_matches(is_space);
    if trimmed.is_empty() || length(trimmed) > NAME_MAX || !name.chars().all(is_printable) {
        return Err(Stop::refuse(texts, "template_invalid_name", &[("limit", &NAME_MAX.to_string())]));
    }
    let name_key = key(name).defer()?;
    let sql = "SELECT body FROM project_templates WHERE project = ? AND name_key = ?";
    let rows = db.query(sql, &[project.into(), name_key.as_str().into()]).defer()?;
    let Some(row) = rows.first() else {
        return Err(Stop::refuse(texts, "template_not_found", &[("name", trimmed)]));
    };
    let body = row[0].text();
    let required = fields(body);
    let mut unknown: Vec<&str> = values.keys().copied().filter(|k| !required.contains(k)).collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(Stop::refuse(texts, "template_unknown_fields", &[("fields", &unknown.join(", "))]));
    }
    let missing: Vec<&str> = required.iter().copied().filter(|&f| values.get(f).is_none_or(|v| is_blank(v) || v.contains('\0'))).collect();
    if !missing.is_empty() {
        return Err(Stop::refuse(texts, "template_missing_fields", &[("fields", &missing.join(", "))]));
    }
    let mut size = length(body);
    for found in field().captures_iter(body) {
        let (whole, field_name) = (found.get(0).defer()?.as_str(), found.get(1).defer()?.as_str());
        let replacement = *values.get(field_name).defer()?;
        size = size.checked_sub(length(whole)).defer()?.checked_add(length(replacement)).defer()?;
    }
    if size > PROMPT_MAX {
        return Err(Stop::refuse(texts, "template_invalid_prompt", &[("limit", &PROMPT_MAX.to_string())]));
    }
    let mut prompt = String::with_capacity(body.len());
    let mut cursor = 0;
    for found in field().captures_iter(body) {
        let (whole, field_name) = (found.get(0).defer()?, found.get(1).defer()?);
        prompt.push_str(&body[cursor..whole.start()]);
        prompt.push_str(values.get(field_name.as_str()).defer()?);
        cursor = whole.end();
    }
    prompt.push_str(&body[cursor..]);
    Ok(prompt)
}

/// Look up a template by project and case-insensitive name, validate values, and substitute every placeholder once.
pub fn expand(db: &Db, project: &str, name: &str, values: &HashMap<&str, &str>) -> Option<String> {
    if !is_name(project) {
        return None;
    }
    let name_key = key(name)?;
    let sql = "SELECT body FROM project_templates WHERE project = ? AND name_key = ?";
    let rows = db.query(sql, &[project.into(), name_key.as_str().into()]).ok()?;
    let body = rows.first()?.first()?.text();
    let required = fields(body);
    if values.len() != required.len() {
        return None;
    }
    for &field_name in &required {
        let value = *values.get(field_name)?;
        if is_blank(value) || value.contains('\0') {
            return None;
        }
    }
    let mut size = length(body);
    for found in field().captures_iter(body) {
        let (whole, field_name) = (found.get(0)?.as_str(), found.get(1)?.as_str());
        let replacement = *values.get(field_name)?;
        size = size.checked_sub(length(whole))?.checked_add(length(replacement))?;
    }
    if size > PROMPT_MAX {
        return None;
    }
    let mut prompt = String::with_capacity(body.len());
    let mut cursor = 0;
    for found in field().captures_iter(body) {
        let (whole, field_name) = (found.get(0)?, found.get(1)?);
        prompt.push_str(&body[cursor..whole.start()]);
        prompt.push_str(values.get(field_name.as_str())?);
        cursor = whole.end();
    }
    prompt.push_str(&body[cursor..]);
    Some(prompt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn test_db() -> Db {
        let db = Db::open_or_create(Path::new(":memory:"), 0).unwrap();
        db.query("CREATE TABLE project_templates(project TEXT, name_key TEXT, name TEXT, body TEXT)", &[]).unwrap();
        db
    }

    #[test]
    fn names_are_the_same_in_any_case() {
        assert_eq!(key(" Niño ÁRBOL "), Some("niño árbol".into()));
        assert_eq!(key("計画 ☂"), Some("計画 ☂".into()));
        for unknown in ["", " ", "a\nb", "Straße", "ſ", "Σ", "Ꭰ", &"x".repeat(81)] {
            assert_eq!(key(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn cli_values_splits_on_first_equals_and_rejects_duplicates() {
        let texts = Texts::of("en");
        let parsed = cli_values_checked(&["a=1=2", "b=hola ñ"], texts).unwrap();
        assert_eq!(parsed.get("a"), Some(&"1=2"));
        assert_eq!(parsed.get("b"), Some(&"hola ñ"));
        assert!(matches!(cli_values_checked(&["missing_eq"], texts), Err(Stop::Refuse(_))));
        assert!(matches!(cli_values_checked(&["a=1", "a=2"], texts), Err(Stop::Refuse(_))));
    }

    #[test]
    fn expand_substitutes_once_and_rejects_missing_unknown_or_oversized() {
        let texts = Texts::of("en");
        let db = test_db();
        db.query(
            "INSERT INTO project_templates VALUES (?, ?, ?, ?)",
            &["demo".into(), "review".into(), "Review".into(), "Check {{diff}} and {{ diff }}".into()],
        )
        .unwrap();
        let vals = cli_values_checked(&["diff=+a\n-{{literal}}"], texts).unwrap();
        assert_eq!(expand(&db, "demo", "REVIEW", &vals).as_deref(), Some("Check +a\n-{{literal}} and +a\n-{{literal}}"));
        assert_eq!(expand(&db, "demo", "Review", &HashMap::new()), None);
        assert_eq!(expand(&db, "demo", "Review", &cli_values_checked(&["diff=   "], texts).unwrap()), None);
        assert_eq!(expand(&db, "demo", "Review", &cli_values_checked(&["diff=ok", "extra=1"], texts).unwrap()), None);
        assert_eq!(expand(&db, "other", "Review", &vals), None);
        let huge = format!("diff={}", "x".repeat(40_000));
        assert_eq!(expand(&db, "demo", "Review", &cli_values_checked(&[&huge], texts).unwrap()), None);
    }
}
