//! What the user decides about a task: `chorastra cancel`, `dismiss`, `verdict` and `reconcile`.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::given::Given;
use super::said;
use crate::brief::update_later;
use crate::chats::is_name;
use crate::db::Db;
use crate::json::{is_set, object};
use crate::send::process;
use crate::send::store::{self, Outcome, add_all_to_meta};
use crate::session::Session;
use crate::term::{Theme, Tone};
use crate::text::is_blank;

/// A task as it is recorded.
struct Task {
    id: String,
    kind: String,
    status: String,
    meta: Map<String, Value>,
}

impl Task {
    fn of(db: &Db, id: &str) -> Option<Self> {
        let row = db.query("SELECT kind, status, meta FROM tasks WHERE id=?", &[id.into()]).ok()?.pop()?;
        Some(Task { id: id.to_owned(), kind: row[0].text().to_owned(), status: row[1].text().to_owned(), meta: object(&row[2])? })
    }
}

pub fn cancel(words: &[&str], session: &Session, theme: &Theme) -> Option<String> {
    let task = Task::of(&session.db, Given::parse(words, 1..=1, &[])?.places[0])?;
    store::request_cancel(&session.db, &task.id).ok()?;
    let texts = session.texts;
    Some(said(theme, texts.get("cli_cancel_title"), &task.id, texts.get("cli_cancel_requested"), Tone::Cyan))
}

pub fn dismiss(words: &[&str], session: &Session, theme: &Theme) -> Option<String> {
    let given = Given::parse(words, 1..=1, &[("--reason", "reason", true)])?;
    let (task, reason) = (Task::of(&session.db, given.places[0])?, given.one("reason")?);
    if !matches!(task.status.as_str(), "failed" | "partial" | "waiting_quota") {
        return None;
    }
    add_all_to_meta(&session.db, &task.id, "task.dismissed", json!({"dismissed": reason})).ok()?;
    let text = session.texts.with("cli_task_dismissed", &[("task", &task.id), ("reason", reason)]);
    Some(said(theme, session.texts.get("cli_dismiss_title"), &task.id, &text, Tone::Cyan))
}

/// What somebody thinks of an answer. The one of a person counts more than the one of Claude.
pub fn verdict(words: &[&str], session: &Session, home: &Path, theme: &Theme) -> Option<String> {
    let known = [
        ("--note", "note", true),
        ("--attempt", "attempt", true),
        ("--intento", "attempt", true),
        ("--by", "by", true),
        ("--por", "by", true),
    ];
    let given = Given::parse(words, 2..=2, &known)?;
    let value = match given.places[1] {
        "accepted" | "aceptada" => "aceptada",
        "rejected" | "rechazada" => "rechazada",
        _ => return None,
    };
    let by = match given.one("by") {
        None | Some("human" | "humano") => "humano",
        Some("claude") => "claude",
        Some(_) => return None,
    };
    let note = given.one("note");
    if by == "claude" && note.is_none_or(is_blank) {
        return None;
    }
    let (db, texts) = (&session.db, session.texts);
    let Task { id, kind, meta, .. } = Task::of(db, given.places[0])?;
    let (id, title) = (id.as_str(), texts.get("cli_verdict_title"));
    if let Some(attempt) = given.one("attempt") {
        if db.query("SELECT 1 FROM attempts WHERE id=? AND task_id=?", &[attempt.into(), id.into()]).ok()?.is_empty() {
            return None;
        }
        let mut verdicts = match meta.get("attempt_verdicts").filter(|verdicts| is_set(Some(verdicts))) {
            Some(verdicts) => verdicts.as_object()?.clone(),
            None => Map::new(),
        };
        if by == "claude" && verdicts.get(attempt).is_some_and(|known| known["by"] == "humano") {
            let text = texts.with("cli_human_verdict_kept", &[("attempt", attempt), ("value", verdicts[attempt]["value"].as_str()?)]);
            return Some(said(theme, title, id, &text, Tone::Warn));
        }
        verdicts.insert(attempt.to_owned(), json!({"value": value, "by": by, "note": note}));
        add_all_to_meta(db, id, "attempt.verdict", json!({"attempt_verdicts": verdicts})).ok()?;
        return Some(said(theme, title, id, &format!("{id}/{attempt}: {value} ({by})"), Tone::Cyan));
    }
    let human = match by {
        "humano" => Some(value),
        _ => meta.get("verdict_humano").filter(|human| is_set(Some(human))).map_or(Some(None), |human| human.as_str().map(Some))?,
    };
    let (effective, decided) = human.map_or((value, "claude"), |human| (human, "humano"));
    let is_accepted = effective == "aceptada";
    // The engine keeps the accounts of plans and of their agents.
    if is_accepted && (kind == "plan" || kind == "agent" && is_of_a_plan(db, id)?) {
        return None;
    }
    let record =
        json!({(format!("verdict_{by}")): value, (format!("verdict_{by}_note")): note, "verdict": effective, "verdict_by": decided});
    add_all_to_meta(db, id, "task.verdict", record).ok()?;
    if let Some(project) = told_in_the_brief(db, id).filter(|_| is_accepted) {
        update_later(home, &project);
    }
    let fields = [("task", id), ("value", value), ("by", by), ("effective", effective)];
    Some(if decided == by {
        said(theme, title, id, &texts.with("cli_verdict_saved", &fields), Tone::Cyan)
    } else {
        said(theme, title, id, &texts.with("cli_verdict_human_kept", &fields), Tone::Warn)
    })
}

fn is_of_a_plan(db: &Db, task: &str) -> Option<bool> {
    let sql = "SELECT 1 FROM tasks WHERE kind='plan' AND instr(meta, ?) LIMIT 1";
    Some(!db.query(sql, &[format!("\"{task}\"").as_str().into()]).ok()?.is_empty())
}

/// The project whose brief tells what a task did, if it does.
fn told_in_the_brief(db: &Db, task: &str) -> Option<String> {
    let sql = "SELECT COALESCE(json_extract(meta,'$.project'), CASE WHEN kind='agent' THEN json_extract(meta,'$.proyecto') END) \
               FROM tasks WHERE id=? AND kind<>'plan' AND json_extract(meta,'$.ficha') IS NULL \
               AND COALESCE(json_extract(meta,'$.automatic_audit'),0)=0 \
               AND EXISTS (SELECT 1 FROM attempts a WHERE a.task_id=tasks.id AND a.simulated=0) \
               AND (kind<>'agent' OR status='completed' AND json_type(meta,'$.applied.applied')='array' \
                    AND json_array_length(meta,'$.applied.applied')>0 AND COALESCE(json_extract(meta,'$.undone.undone'),0)=0)";
    let row = db.query(sql, &[task.into()]).ok()?.pop()?;
    Some(row[0].text().to_owned()).filter(|project| is_name(project))
}

/// Close the attempts whose programs are gone, for example after a power cut. None is sent again by itself.
pub fn reconcile(session: &Session, theme: &Theme) -> Option<String> {
    let (db, texts) = (&session.db, session.texts);
    let sql = "SELECT id, task_id, status, pid, owner_pid, started_at, (SELECT max(ts) FROM events e WHERE e.attempt_id=attempts.id \
               AND e.type='attempt.running') FROM attempts WHERE status IN ('running','starting')";
    let mut closed = Vec::new();
    for row in db.query(sql, &[]).ok()? {
        let is_running = row[2].text() == "running";
        let lives = |id: usize, seen: usize| is_ours(row[id].number(), row[seen].number(), process::started);
        // While it runs, one of the two is enough: this program still has to save what the client answers.
        if lives(4, 5) || is_running && lives(3, 6) {
            continue;
        }
        let (attempt, task) = (row[0].text(), row[1].text());
        if store::take_from(db, attempt, row[2].text(), &row[3]).ok()? {
            let lost = texts.get("err_process_lost").to_owned();
            let ended = Outcome { status: "interrupted", ..Outcome::failed("interrupted", lost) };
            store::finish(db, task, attempt, &ended).ok()?;
            closed.push(attempt.to_owned());
        }
    }
    let (items, tone) = if closed.is_empty() { ("-".to_owned(), Tone::Cyan) } else { (closed.join(", "), Tone::Warn) };
    let text = texts.count_with("cli_reconciled", closed.len() as i64, &[("items", &items)]);
    Some(said(theme, texts.get("cli_reconcile_title"), texts.get("cli_zero_tokens"), &text, tone))
}

/// Whether a process is still the one that was seen. A younger one only has the same number.
fn is_ours(id: Option<f64>, seen: Option<f64>, started: impl Fn(u32) -> Option<Option<f64>>) -> bool {
    let Some(start) = id.and_then(|id| started(id as u32)) else { return false };
    start.zip(seen).is_none_or(|(start, seen)| start <= seen + 5.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_that_is_used_again_is_another_process() {
        let started = |id| match id {
            1 => Some(Some(100.0)),
            2 => Some(None),
            _ => None,
        };
        for (id, seen, expected) in [
            (Some(1.0), Some(100.0), true),
            (Some(1.0), Some(96.0), true),
            (Some(1.0), Some(94.0), false),
            (Some(1.0), None, true),
            (Some(2.0), Some(1.0), true),
            (Some(3.0), Some(100.0), false),
            (None, Some(100.0), false),
        ] {
            assert_eq!(is_ours(id, seen, started), expected, "{id:?} {seen:?}");
        }
    }

    #[test]
    fn the_brief_tells_what_is_real() {
        let db = Db::open_or_create(Path::new(":memory:"), 0).unwrap();
        db.query("CREATE TABLE tasks(id, kind, status, meta)", &[]).unwrap();
        db.query("CREATE TABLE attempts(task_id, simulated)", &[]).unwrap();
        for (id, kind, meta, simulated, expected) in [
            ("a", "ask", r#"{"project":"web"}"#, 0, Some("web")),
            ("b", "ask", r#"{"project":"web"}"#, 1, None),
            ("c", "ask", r#"{"project":"web","automatic_audit":true}"#, 0, None),
            ("d", "ask", "{}", 0, None),
            ("e", "agent", r#"{"proyecto":"web"}"#, 0, None),
            ("f", "agent", r#"{"proyecto":"web","applied":{"applied":["a.py"]}}"#, 0, Some("web")),
            ("g", "agent", r#"{"proyecto":"web","applied":{"applied":["a.py"]},"undone":{"undone":true}}"#, 0, None),
            ("h", "plan", r#"{"project":"web"}"#, 0, None),
        ] {
            db.query("INSERT INTO tasks VALUES(?,?,'completed',?)", &[id.into(), kind.into(), meta.into()]).unwrap();
            db.query("INSERT INTO attempts VALUES(?,?)", &[id.into(), crate::db::Cell::Int(simulated)]).unwrap();
            assert_eq!(told_in_the_brief(&db, id).as_deref(), expected, "{id}");
        }
    }
}
