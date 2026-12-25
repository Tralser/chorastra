//! `chorastra template`: the prompts that a project keeps to use again.

use std::sync::LazyLock;

use regex::Regex;

use super::given::Given;
use super::said;
use crate::chats::is_name;
use crate::session::Session;
use crate::term::{Icon, Theme, Tone};
use crate::text::{is_blank, is_printable, is_space, length};

const NAME_MAX: usize = 80;
pub const BODY_MAX: usize = 20_000;

pub fn template(words: &[&str], session: &Session, theme: &Theme) -> Option<String> {
    let (action, words) = words.split_first()?;
    let given = Given::parse(words, 0..=2, &[("--project", "project", true)])?;
    let project = given.one("project").or(Some("general")).filter(|project| is_name(project))?;
    let (db, texts) = (&session.db, session.texts);
    let done = |key, name| Some(said(theme, texts.get("cli_template_title"), project, &texts.with(key, &[("name", name)]), Tone::Cyan));
    match (*action, given.places.as_slice()) {
        ("list", []) => list(project, session, theme),
        ("add", &[name, body]) => {
            let key = key(name)?;
            if body == "-" || is_blank(body) || length(body) > BODY_MAX {
                return None;
            }
            let name = name.trim_matches(is_space);
            // The table refuses a name that is already there, and the engine says which one.
            let cells = [project.into(), key.as_str().into(), name.into(), body.into()];
            db.query("INSERT INTO project_templates VALUES (?, ?, ?, ?)", &cells).ok()?;
            done("template_saved", name)
        }
        ("remove", &[name]) => {
            let cells = [project.into(), key(name)?.as_str().into()];
            db.query("DELETE FROM project_templates WHERE project = ? AND name_key = ?", &cells).ok()?;
            (db.changed().ok()? > 0).then(|| done("template_removed", name))?
        }
        _ => None,
    }
}

/// A place in a template for something to fill in.
pub fn field() -> &'static Regex {
    static FIELD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"\{\{[ \t]*([A-Za-z_][A-Za-z0-9_]{0,63})[ \t]*\}\}").expect("the pattern is checked by the tests"));
    &FIELD
}

fn list(project: &str, session: &Session, theme: &Theme) -> Option<String> {
    let sql = "SELECT name, body FROM project_templates WHERE project = ? ORDER BY name_key";
    let (rows, texts) = (session.db.query(sql, &[project.into()]).ok()?, session.texts);
    let about = format!("{project} {} {}", theme.separator(), texts.count("cli_template_count", rows.len() as i64));
    let mut out = vec![theme.header(texts.get("cli_template_title"), &about), String::new()];
    if rows.is_empty() {
        out.push(theme.nothing(texts.get("template_empty")));
    }
    for row in &rows {
        let mut fields: Vec<&str> = Vec::new();
        for field in field().captures_iter(row[1].text()).filter_map(|found| found.get(1)) {
            if !fields.contains(&field.as_str()) {
                fields.push(field.as_str());
            }
        }
        let fields = if fields.is_empty() { String::new() } else { format!("  ({})", fields.join(", ")) };
        let line = format!("  {} {}{}", theme.icon(Icon::Local), theme.style(row[0].text(), Tone::Cyan), theme.style(&fields, Tone::Muted));
        out.push(theme.fit(&line));
    }
    Some(out.join("\n"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_the_same_in_any_case() {
        assert_eq!(key(" Niño ÁRBOL "), Some("niño árbol".into()));
        assert_eq!(key("計画 ☂"), Some("計画 ☂".into()));
        for unknown in ["", " ", "a\nb", "Straße", "ſ", "Σ", "Ꭰ", &"x".repeat(81)] {
            assert_eq!(key(unknown), None, "{unknown}");
        }
    }
}
