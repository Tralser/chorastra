//! `chorastra template`: the prompts that a project keeps to use again.

use std::path::Path;

use super::given::Given;
use super::said;
use crate::chats::{is_invalid_name, is_name};
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::session::Session;
use crate::templates::{BODY_MAX, NAME_MAX, fields, key};
use crate::term::{Icon, Theme, Tone};
use crate::text::{is_blank, is_printable, is_space, length};

pub fn template(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let (action, rest) = words.split_first().defer()?;
    let places = match *action {
        "list" => 0..=0,
        "add" => 2..=2,
        "remove" => 1..=1,
        _ => return Err(Stop::Defer),
    };
    let given = Given::parse_raw(rest, places, &[("--project", "project", true)]).defer()?;
    // `body == "-"` reads stdin before validation in Python; defer before touching anything.
    if *action == "add" && given.places[1] == "-" {
        return Err(Stop::Defer);
    }
    let session = Session::open_checked(home)?;
    let (db, texts) = (&session.db, session.texts);
    let theme = Theme::for_stdout(plain);
    let project = given.one("project").unwrap_or("general");
    if is_invalid_name(project) {
        return Err(Stop::refuse(texts, "template_invalid_project", &[]));
    }
    if !is_name(project) {
        return Err(Stop::Defer);
    }
    let done = |key, name| Ok(said(&theme, texts.get("cli_template_title"), project, &texts.with(key, &[("name", name)]), Tone::Cyan));
    match (*action, given.places.as_slice()) {
        ("list", []) => list(project, &session, &theme).defer(),
        ("add", &[raw_name, body]) => {
            let (name, name_key) = check_name(raw_name, texts)?;
            if is_blank(body) || length(body) > BODY_MAX || body.contains('\0') {
                return Err(Stop::refuse(texts, "template_invalid_body", &[("limit", &BODY_MAX.to_string())]));
            }
            let existing = db
                .query("SELECT name FROM project_templates WHERE project = ? AND name_key = ?", &[project.into(), name_key.as_str().into()])
                .defer()?;
            if let Some(row) = existing.first() {
                return Err(Stop::refuse(texts, "template_duplicate", &[("name", row[0].text())]));
            }
            let cells = [project.into(), name_key.as_str().into(), name.into(), body.into()];
            db.query("INSERT INTO project_templates VALUES (?, ?, ?, ?)", &cells).defer()?;
            done("template_saved", name)
        }
        ("remove", &[raw_name]) => {
            let (name, name_key) = check_name(raw_name, texts)?;
            let cells = [project.into(), name_key.as_str().into()];
            db.query("DELETE FROM project_templates WHERE project = ? AND name_key = ?", &cells).defer()?;
            if db.changed().defer()? == 0 {
                return Err(Stop::refuse(texts, "template_not_found", &[("name", name)]));
            }
            done("template_removed", raw_name)
        }
        _ => Err(Stop::Defer),
    }
}

fn check_name<'a>(raw: &'a str, texts: &Texts) -> Answer<(&'a str, String)> {
    let trimmed = raw.trim_matches(is_space);
    if !(1..=NAME_MAX).contains(&length(trimmed)) || !raw.chars().all(is_printable) {
        return Err(Stop::refuse(texts, "template_invalid_name", &[("limit", &NAME_MAX.to_string())]));
    }
    let name_key = key(raw).defer()?;
    Ok((trimmed, name_key))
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
