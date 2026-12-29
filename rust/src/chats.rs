//! The turns of a chat, with the ones a branch received from the chat it comes from.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::clean::Cleaner;
use crate::clock::{local_minute, now};
use crate::db::{Cell, Db, Error, Row};
use crate::outcome::{Answer, Defer, Stop, py_repr_str};
use crate::session::Session;

pub const PROJECT: &str = "json_extract(meta,'$.project')";
pub const SESSION: &str = "json_extract(meta,'$.session')";
/// Branches of branches are followed this far, in case a damaged database makes a circle.
const MAX_DEPTH: usize = 20;

/// A name that a project or a chat can have.
pub fn is_name(name: &str) -> bool {
    name.starts_with(is_letter) && name.chars().count() <= 60 && name.chars().all(|ch| is_letter(ch) || matches!(ch, ' ' | '.' | ':' | '-'))
}

/// Refuse a name that a project or a chat cannot have. `key` is the reason to give.
pub fn check_name(home: &Path, name: &str, key: &str) -> Answer<()> {
    if is_name(name) {
        return Ok(());
    }
    let shown = py_repr_str(name).defer()?;
    Err(Stop::install(home, key, &[("name", &shown)]))
}

/// A letter or a digit of any script, or `_`. The marks that go with a letter are not one, as in the engine.
pub fn is_letter(ch: char) -> bool {
    static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]$").expect("a fixed pattern"));
    if ch.is_ascii() { ch == '_' || ch.is_ascii_alphanumeric() } else { LETTER.is_match(ch.encode_utf8(&mut [0; 4])) }
}

/// A turn as it is stored: id, kind, status, objective, meta and the moment it was created.
pub struct Turn {
    pub row: Row,
    /// The chat it was inherited from.
    pub from: Option<String>,
}

fn own_turns(db: &Db, project: &str, session: &str) -> Option<Vec<Turn>> {
    let sql =
        format!("SELECT id, kind, status, objective, meta, created_at FROM tasks WHERE {PROJECT}=? AND {SESSION}=? ORDER BY created_at");
    let rows = db.query(&sql, &[project.into(), session.into()]).ok()?;
    Some(rows.into_iter().map(|row| Turn { row, from: None }).collect())
}

/// The turns a branch received from the chat it comes from.
fn inherited(db: &Db, project: &str, session: &str, depth: usize) -> Option<Vec<Turn>> {
    let rows = db.query("SELECT parent, upto FROM session_fork WHERE project=? AND session=?", &[project.into(), session.into()]).ok()?;
    let Some(origin) = rows.first().filter(|_| depth < MAX_DEPTH) else { return Some(Vec::new()) };
    let (parent, until) = (origin[0].text(), origin[1].number()?);
    let mut turns = inherited(db, project, parent, depth + 1)?;
    turns.extend(own_turns(db, project, parent)?);
    let mut out = Vec::new();
    for turn in turns {
        if turn.row[5].number()? <= until {
            out.push(Turn { from: turn.from.or_else(|| Some(parent.to_owned())), ..turn });
        }
    }
    Some(out)
}

/// The whole conversation, the oldest turn first.
pub fn turns(db: &Db, project: &str, session: &str) -> Option<Vec<Turn>> {
    let mut turns = inherited(db, project, session, 0)?;
    turns.extend(own_turns(db, project, session)?);
    Some(turns)
}

/// The title that a chat was given, and whether it is pinned.
pub fn about(db: &Db, project: &str, chat: &str) -> Result<(Option<String>, bool), Error> {
    let rows = db.query("SELECT title, pinned FROM session_meta WHERE project=? AND session=?", &[project.into(), chat.into()])?;
    let title = rows.first().map(|row| row[0].text().to_owned()).filter(|title| !title.is_empty());
    Ok((title, rows.first().is_some_and(|row| row[1].int() != 0)))
}

pub fn rename(db: &Db, project: &str, chat: &str, title: &str) -> Result<(), Error> {
    let sql = "INSERT INTO session_meta (project, session, title, pinned, updated_at) VALUES (?, ?, ?, 0, ?) \
               ON CONFLICT(project, session) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at";
    db.query(sql, &[project.into(), chat.into(), title.into(), Cell::Real(now())]).map(drop)
}

pub fn pin(db: &Db, project: &str, chat: &str, is_pinned: bool) -> Result<(), Error> {
    let sql = "INSERT INTO session_meta (project, session, title, pinned, updated_at) VALUES (?, ?, NULL, ?, ?) \
               ON CONFLICT(project, session) DO UPDATE SET pinned = excluded.pinned, updated_at = excluded.updated_at";
    db.query(sql, &[project.into(), chat.into(), Cell::Int(is_pinned.into()), Cell::Real(now())]).map(drop)
}

/// Archive a chat, move it to the trash, or bring it back without a state. Its turns stay.
pub fn put_away(db: &Db, project: &str, chat: &str, state: Option<&str>) -> Result<(), Error> {
    let sql = "INSERT INTO session_meta (project, session, title, pinned, updated_at, estado) VALUES (?, ?, NULL, 0, ?, ?) \
               ON CONFLICT(project, session) DO UPDATE SET estado = excluded.estado, updated_at = excluded.updated_at, \
               pinned = CASE WHEN excluded.estado IS NULL THEN session_meta.pinned ELSE 0 END";
    db.query(sql, &[project.into(), chat.into(), Cell::Real(now()), state.map_or(Cell::Null, Cell::from)]).map(drop)
}

/// A whole chat to read elsewhere, without secrets or personal folders.
pub fn text(session: &Session, home: &Path, project: &str, chat: &str) -> Option<String> {
    if !is_name(project) || !is_name(chat) {
        return None;
    }
    let (db, texts, mut cleaner) = (&session.db, session.texts, Cleaner::new(home)?);
    let title = about(db, project, chat).ok()?.0.unwrap_or_else(|| chat.to_owned());
    let mut out = vec![
        format!("# {}", cleaner.clean(&title)),
        String::new(),
        texts.with("export_header", &[("project", project), ("session", chat)]),
    ];
    let sql = "SELECT provider, output FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL ORDER BY ended_at";
    for (turn, number) in turns(db, project, chat)?.into_iter().zip(1..) {
        let date = local_minute(turn.row[5].number()?)?;
        let head = texts.with("export_turn", &[("number", &number.to_string()), ("date", &date)]);
        let asked = cleaner.clean(turn.row[3].text());
        out.extend(["", &head, "", texts.get("export_user"), "", &asked, ""].map(str::to_owned));
        if let Some(answer) = db.query(sql, &turn.row[..1]).ok()?.first() {
            let name = texts.with("export_answer", &[("provider", answer[0].text())]);
            out.extend([name, String::new(), cleaner.clean(answer[1].text())]);
        } else {
            let state = Some(turn.row[2].text()).filter(|state| !state.is_empty()).unwrap_or(texts.get("state_unknown"));
            out.push(texts.with("export_no_answer", &[("state", state)]));
        }
    }
    Some(out.join("\n"))
}
