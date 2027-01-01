//! `chorastra connections`: the programs of this computer that the models of a project can use.

use std::path::Path;

use super::Session;
use super::given::Given;
use crate::connections::{self, Change, Connection, KNOWN};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{line_of, words_of};

const OPTIONS: [super::given::Known; 9] = [
    ("--project", "project", true),
    ("--add", "add", false),
    ("--command", "command", true),
    ("--changes", "changes", false),
    ("--looks", "looks", false),
    ("--give", "give", true),
    ("--keep", "keep", true),
    ("--renew", "renew", false),
    ("--remove", "remove", false),
];

pub fn run(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 0..=1, &OPTIONS).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let project = given.one("project").unwrap_or("general");
    let name = given.places.first().map(|name| (*name).to_owned());
    let mut changes = Vec::new();
    if let Some(command) = given.one("command") {
        changes.push(Change::Command(words_of(command)));
    }
    for (option, value) in given.options().filter(|(option, _)| !matches!(*option, "project" | "command")) {
        let Some(name) = name.clone() else { return Err(Stop::refuse(texts, "connection_err_which", &[])) };
        changes.push(match option {
            "add" => Change::Known(name),
            "changes" => Change::Changes(name, true),
            "looks" => Change::Changes(name, false),
            "give" => Change::Tool(name, value.to_owned(), true),
            "keep" => Change::Tool(name, value.to_owned(), false),
            "renew" => Change::Renew(name),
            _ => Change::Remove(name),
        });
    }
    let is_removed = given.has("remove");
    let mut own = connections::list(home, project).map_err(Stop::Refuse)?;
    for change in changes {
        own = connections::change(home, project, change).map_err(Stop::Refuse)?;
    }

    let mut out = vec![theme.header(texts.get("connections"), project), String::new()];
    let look = Row { name_width: 24, name_tone: Tone::Brass, detail_tone: Tone::Muted };
    if let Some(name) = name.filter(|_| !is_removed) {
        let Some(one) = own.iter().find(|one| one.name == name) else {
            return Err(Stop::refuse(texts, "connection_err_unknown", &[("name", &name), ("project", project)]));
        };
        out.extend(theme.row(&theme.icon(Icon::Local), &one.name, &about(one, texts), &look));
        out.extend(theme.wrap(&line_of(&one.command), 4, Tone::Muted));
        out.push(String::new());
        for tool in &one.tools {
            let is_given = one.offered().any(|offered| offered.name == tool.name);
            let key = if tool.reads { "connection_tool_looks" } else { "connection_tool_changes" };
            let look = Row { name_width: 32, name_tone: if is_given { Tone::Cyan } else { Tone::Muted }, detail_tone: Tone::Muted };
            let state = texts.get(if is_given { "connection_tool_given" } else { "connection_tool_kept" });
            out.extend(theme.row("", &tool.name, &format!("{}, {state}", texts.get(key)), &look));
        }
        return Ok(out.join("\n"));
    }
    for one in &own {
        out.extend(theme.row(&theme.icon(Icon::Local), &one.name, &about(one, texts), &look));
    }
    let ready: Vec<_> = KNOWN.iter().filter(|known| !own.iter().any(|one| one.name == known.name) && known.command().is_some()).collect();
    if own.is_empty() {
        out.push(theme.nothing(texts.get("connections_none")));
    }
    out.push(String::new());
    for known in ready {
        let project = if project.contains(' ') { format!("\"{project}\"") } else { project.to_owned() };
        let fields = [("label", known.label), ("name", known.name), ("project", project.as_str())];
        out.extend(theme.summary(&texts.with("connection_ready", &fields), Tone::Cream));
        out.extend(theme.wrap(texts.get(known.help), 4, Tone::Muted));
    }
    let hint = if own.is_empty() { "connections_hint_add" } else { "connections_hint_use" };
    out.extend(theme.summary(texts.get(hint), Tone::Cream));
    Ok(out.join("\n"))
}

fn about(one: &Connection, texts: &crate::messages::Texts) -> String {
    let (given, all) = (one.offered().count().to_string(), one.tools.len().to_string());
    let level = texts.get(if one.changes { "connection_changes" } else { "connection_looks" });
    let tokens = texts.number(one.tokens() as i64);
    texts.with("connection_about", &[("label", &one.label), ("level", level), ("given", &given), ("all", &all), ("tokens:,", &tokens)])
}
