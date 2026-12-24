//! The turns of a chat, with the ones a branch received from the chat it comes from.

use crate::db::{Db, Row};

pub const PROJECT: &str = "json_extract(meta,'$.project')";
pub const SESSION: &str = "json_extract(meta,'$.session')";
/// Branches of branches are followed this far, in case a damaged database makes a circle.
const MAX_DEPTH: usize = 20;

/// Names in the usual letters. The engine decides about the others.
pub fn is_name(name: &str) -> bool {
    name.starts_with(is_letter) && name.chars().count() <= 60 && name.chars().all(|ch| is_letter(ch) || matches!(ch, ' ' | '.' | ':' | '-'))
}

pub fn is_letter(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric() || ('\u{c0}'..='\u{24f}').contains(&ch) && ch.is_alphabetic()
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
