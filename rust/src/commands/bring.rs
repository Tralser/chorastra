//! `chorastra bring`: the conversations of Codex and Claude Code in this computer, and one of them as a chat of a project.

use std::path::Path;

use super::given::Given;
use super::{Session, said};
use crate::bring;
use crate::clock::plain_minute;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::term::{Icon, Row, Theme, Tone};

pub fn run(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 0..=1, &[("--project", "project", true)]).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let all = bring::list(&session.db);
    let title = texts.get("bring_chat");
    if let Some(id) = given.places.first() {
        // The start of the name is enough while it is only of one.
        let named: Vec<_> = all.iter().filter(|found| found.id.starts_with(id)).collect();
        let [found] = named[..] else { return Err(Stop::refuse(texts, "bring_err_unknown", &[("id", id)])) };
        let project = given.one("project").unwrap_or("general");
        let (chat, count) = bring::add(&session, home, found, project)?;
        let done = texts.count_with("cli_bring_done", count as i64, &[("project", project), ("session", &chat)]);
        return Ok(said(&theme, title, project, &done, Tone::Cream));
    }
    let mut out = vec![theme.header(title, ""), String::new()];
    if all.is_empty() {
        out.push(theme.nothing(texts.get("bring_nothing")));
        return Ok(out.join("\n"));
    }
    for found in &all {
        let look = Row { name_width: 38, name_tone: Tone::Brass, detail_tone: Tone::Muted };
        let about = format!("{}  {}", plain_minute(found.at).unwrap_or_default(), found.program());
        out.extend(theme.row(&theme.icon(Icon::Local), &found.id, about.trim_start(), &look));
        out.extend(theme.wrap(&found.title, 4, Tone::Cream));
        out.extend(theme.wrap(&found.folder, 4, Tone::Muted));
    }
    out.push(String::new());
    out.extend(theme.summary(texts.get("cli_bring_hint"), Tone::Cream));
    Ok(out.join("\n"))
}
