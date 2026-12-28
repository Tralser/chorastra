//! `chorastra template`: the prompts that a project keeps to use again.

use super::given::Given;
use super::said;
use crate::chats::is_name;
use crate::session::Session;
use crate::templates::{BODY_MAX, fields, key};
use crate::term::{Icon, Theme, Tone};
use crate::text::{is_blank, is_space, length};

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

fn list(project: &str, session: &Session, theme: &Theme) -> Option<String> {
    let sql = "SELECT name, body FROM project_templates WHERE project = ? ORDER BY name_key";
    let (rows, texts) = (session.db.query(sql, &[project.into()]).ok()?, session.texts);
    let about = format!("{project} {} {}", theme.separator(), texts.count("cli_template_count", rows.len() as i64));
    let mut out = vec![theme.header(texts.get("cli_template_title"), &about), String::new()];
    if rows.is_empty() {
        out.push(theme.nothing(texts.get("template_empty")));
    }
    for row in &rows {
        let names = fields(row[1].text());
        let suffix = if names.is_empty() { String::new() } else { format!("  ({})", names.join(", ")) };
        let line = format!("  {} {}{}", theme.icon(Icon::Local), theme.style(row[0].text(), Tone::Cyan), theme.style(&suffix, Tone::Muted));
        out.push(theme.fit(&line));
    }
    Some(out.join("\n"))
}
