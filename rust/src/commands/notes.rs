//! The shared memory: notes, proposals and the brief that fits a budget.

use std::path::Path;

use super::given::Given;
use super::{Session, said, shown};
use crate::clock::now;
use crate::db::Cell;
use crate::memory::{self, ACTIVE, Bundle, KINDS, body, note};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{length, parse_py_amount, parse_py_int};

pub fn cmd_note(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 1..=3, &[("--ref", "ref", true), ("--project", "project", true)]).or_unexpected()?;
    let action = given.places[0];
    if !matches!(action, "add" | "close" | "list" | "show") {
        return Err(Stop::unexpected());
    }
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(plain);
    match action {
        "add" => {
            let kind = given.places.get(1).copied();
            let text = given.places.get(2).copied();
            if !kind.is_some_and(|k| KINDS.contains(&k)) || text.is_none_or(str::is_empty) {
                return Err(Stop::refuse(session.texts, "cli_err_note_usage", &[("kinds", &KINDS.join("|"))]));
            }
            let (kind, text) = (kind.or_unexpected()?, text.or_unexpected()?);
            let project = given.one("project").unwrap_or("chorastra");
            let sql = "INSERT INTO notes(kind,text,ref,created_at,project,state,source) VALUES(?,?,?,?,?,'active',NULL)";
            let reference = given.one("ref").map_or(Cell::Null, Cell::from);
            session.db.query(sql, &[kind.into(), text.into(), reference, Cell::Real(now()), project.into()]).or_unexpected()?;
            let id = session.db.query("SELECT last_insert_rowid()", &[]).or_unexpected()?.first().or_unexpected()?[0].int().to_string();
            let texts = session.texts;
            Ok(said(&theme, texts.get("cli_note_title"), project, &texts.with("cli_note_added", &[("id", &id)]), Tone::Cyan))
        }
        "list" => list(given.one("project").unwrap_or("chorastra"), &session, &theme).or_unexpected(),
        "close" => {
            let raw = given.places.get(1).copied().ok_or_else(|| Stop::refuse(session.texts, "err_note_id", &[]))?;
            let id = parse_py_int(raw).ok_or_else(|| Stop::refuse(session.texts, "err_note_id", &[]))?;
            close(raw, id, &session, &theme).or_unexpected()
        }
        "show" => {
            let raw = given.places.get(1).copied().ok_or_else(|| Stop::refuse(session.texts, "err_note_id", &[]))?;
            let id = parse_py_int(raw).ok_or_else(|| Stop::refuse(session.texts, "err_note_id", &[]))?;
            show(raw, id, &session, &theme).or_unexpected()
        }
        _ => Err(Stop::unexpected()),
    }
}

pub fn cmd_memory(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 1..=2, &[("--project", "project", true), ("--budget", "budget", true)]).or_unexpected()?;
    let action = given.places[0];
    if !matches!(action, "brief" | "pending" | "accept" | "reject") {
        return Err(Stop::unexpected());
    }
    let budget = match given.one("budget") {
        Some(raw) => parse_py_amount(raw).or_unexpected()?,
        None => 3000,
    };
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(plain);
    match action {
        "pending" => pending(&session, &theme).or_unexpected(),
        "accept" | "reject" => {
            let task = given.places.get(1).copied().unwrap_or("");
            if task.is_empty() {
                return Err(Stop::refuse(session.texts, "cli_err_memory_usage", &[("action", action)]));
            }
            let id = parse_py_int(task).ok_or_else(|| Stop::refuse(session.texts, "err_note_id", &[]))?;
            decide(action, id, &session, &theme).or_unexpected()
        }
        "brief" => {
            let project = given.one("project").unwrap_or("chorastra").to_owned();
            let task = given.places.get(1).copied().map(str::to_owned);
            brief(&BriefArgs { project, task, budget }, &session, &theme).or_unexpected()
        }
        _ => Err(Stop::unexpected()),
    }
}

impl Session {
    fn kind(&self, kind: &str) -> String {
        if KINDS.contains(&kind) { self.texts.get(&format!("cli_memory_kind_{kind}")).to_lowercase() } else { kind.to_owned() }
    }
}

fn list(project: &str, session: &Session, theme: &Theme) -> Option<String> {
    let rows = session.db.query(&format!("SELECT id, kind, text, ref {ACTIVE} ORDER BY kind, id"), &[project.into()]).ok()?;
    let mut out = vec![theme.header(session.texts.get("cli_note_title"), project), String::new()];
    if rows.is_empty() {
        out.push(theme.nothing(session.texts.get("cli_note_empty")));
    }
    for note in rows.iter().map(|row| note(row)) {
        let name = format!("[{}] {}", note.id, session.kind(&note.kind));
        let look = Row { name_width: 15, name_tone: Tone::Brass, detail_tone: Tone::Cream };
        out.extend(theme.row(&theme.icon(Icon::Local), &name, &note.text, &look));
    }
    Some(out.join("\n"))
}

fn close(raw: &str, id: i64, session: &Session, theme: &Theme) -> Option<String> {
    let cells = [Cell::Real(now()), Cell::Int(id)];
    session.db.query("UPDATE notes SET closed_at=? WHERE id=? AND closed_at IS NULL", &cells).ok()?;
    let texts = session.texts;
    let (text, tone) = match session.db.changed().ok()? {
        0 => (texts.get("cli_none_paren").to_owned(), Tone::Muted),
        _ => (texts.with("cli_note_closed", &[("id", raw)]), Tone::Cyan),
    };
    Some(said(theme, texts.get("cli_note_title"), &format!("#{raw}"), &text, tone))
}

/// Accept or reject a note that a model proposed.
fn decide(action: &str, id: i64, session: &Session, theme: &Theme) -> Option<String> {
    let state = if action == "accept" { "active" } else { "rejected" };
    session.db.query("UPDATE notes SET state=? WHERE id=? AND state='proposed'", &[state.into(), Cell::Int(id)]).ok()?;
    let (texts, changed) = (session.texts, session.db.changed().ok()?);
    let tone = if changed > 0 { Tone::Cyan } else { Tone::Muted };
    Some(said(
        theme,
        texts.get("cli_memory_action_title"),
        action,
        &texts.count_with("cli_memory_updated", changed, &[("state", state)]),
        tone,
    ))
}

fn show(raw: &str, id: i64, session: &Session, theme: &Theme) -> Option<String> {
    let texts = &session.texts;
    let row = session.db.query("SELECT id, kind, text, ref, project, state, closed_at FROM notes WHERE id=?", &[Cell::Int(id)]).ok()?;
    let mut out = vec![theme.header(texts.get("cli_note_title"), &format!("#{raw}")), String::new()];
    let Some(row) = row.first() else {
        out.push(theme.nothing(texts.get("cli_none_paren")));
        return Some(out.join("\n"));
    };
    let (note, state) = (note(row), row[5].text());
    let label = match state {
        "active" | "proposed" | "rejected" => texts.get(&format!("cli_note_state_{state}")),
        _ => state,
    };
    let closed = if row[6].number().is_some_and(|at| at != 0.0) { texts.get("cli_closed_suffix") } else { "" };
    let dot = theme.separator();
    let about = format!("{} {dot} {} {dot} {label}{closed}", session.kind(&note.kind), row[4].text());
    let look = Row { name_width: 6, name_tone: Tone::Brass, detail_tone: Tone::Muted };
    out.extend(theme.row(&theme.status(state).0, &format!("[{}]", note.id), &about, &look));
    out.extend(theme.wrap(&note.text, 4, Tone::Cream));
    if !note.reference.is_empty() {
        out.extend(theme.wrap(&format!("ref: {}", note.reference), 4, Tone::Muted));
    }
    Some(out.join("\n"))
}

fn pending(session: &Session, theme: &Theme) -> Option<String> {
    let rows = session.db.query("SELECT id, kind, text, project, source FROM notes WHERE state='proposed' ORDER BY id", &[]).ok()?;
    let mut out = vec![theme.header(session.texts.get("cli_memory_pending_title"), &rows.len().to_string()), String::new()];
    for row in &rows {
        let name = format!("[{}] {}", row[0].int(), row[1].text());
        let detail = format!("({}, {}) {}", row[3].text(), shown(&row[4]), row[2].text());
        let look = Row { name_width: 14, name_tone: Tone::Brass, detail_tone: Tone::Cream };
        out.extend(theme.row(&theme.icon(Icon::Warn), &name, &detail, &look));
    }
    if rows.is_empty() {
        out.push(theme.nothing(session.texts.get("cli_memory_no_proposals")));
    }
    Some(out.join("\n"))
}

struct BriefArgs {
    project: String,
    task: Option<String>,
    budget: i64,
}

fn brief(args: &BriefArgs, session: &Session, theme: &Theme) -> Option<String> {
    let (texts, project) = (session.texts, args.project.as_str());
    let Bundle { text, included, left_out, groups, waiting } = memory::bundle(session, project, args.task.as_deref(), args.budget)?;
    let chars = length(&text);
    let tokens = (chars / 4).to_string();
    let mut out =
        vec![theme.header(&texts.with("cli_memory_brief_title", &[("project", project)]), &format!("~{tokens} tok")), String::new()];
    let mut empty = true;
    for kind in KINDS {
        let notes: Vec<_> = included.iter().filter(|note| note.kind == kind).collect();
        if notes.is_empty() {
            continue;
        }
        empty = false;
        out.push(theme.section(texts.get(&format!("cli_memory_kind_{kind}"))));
        let icon = theme.icon(if kind == "blocker" { Icon::Warn } else { Icon::Local });
        for note in notes {
            let look = Row { name_width: 6, name_tone: Tone::Brass, detail_tone: Tone::Cream };
            out.extend(theme.row(&icon, &format!("[{}]", note.id), &body(note, "…"), &look));
        }
        out.push(String::new());
    }
    if empty {
        out.extend([theme.nothing(texts.get("cli_none_paren")), String::new()]);
    }
    if left_out > 0 {
        out.extend(theme.wrap(&texts.count_with("cli_memory_omitted", left_out, &[("groups", &groups)]), 2, Tone::Muted));
    }
    if waiting > 0 {
        out.extend(theme.wrap(&texts.count("cli_memory_pending_notice", waiting), 2, Tone::Warn));
    }
    if left_out > 0 || waiting > 0 {
        out.push(String::new());
    }
    let total = (included.len() as i64 + left_out).to_string();
    let (inside, chars) = (included.len().to_string(), chars.to_string());
    let fields = [("included", inside.as_str()), ("total", &total), ("chars", &chars), ("tokens", &tokens)];
    out.extend(theme.summary(&texts.with("cli_memory_brief_footer", &fields), Tone::Cream));
    Some(out.join("\n"))
}
