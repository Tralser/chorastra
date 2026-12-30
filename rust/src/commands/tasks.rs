//! What the user decides about a task: `chorastra cancel`, `dismiss`, `verdict` and `reconcile`.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Map, Value, json};

use super::given::Given;
use super::{print, said};
use crate::brief;
use crate::json::{is_set, object};
use crate::keeper::close_abandoned;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::store::{self, add_all_to_meta};
use crate::session::Session;
use crate::term::{Theme, Tone};
use crate::text::{is_blank, is_space};

/// A task as it is recorded.
struct Task {
    id: String,
    status: String,
    meta: Map<String, Value>,
}

impl Task {
    fn of(session: &Session, id: &str) -> Answer<Self> {
        let mut rows = session.db.query("SELECT status, meta FROM tasks WHERE id=?", &[id.into()]).or_unexpected()?;
        let row = rows.pop().ok_or_else(|| Stop::refuse(session.texts, "cli_err_task_not_found", &[("task", id)]))?;
        Ok(Task { id: id.to_owned(), status: row[0].text().to_owned(), meta: object(&row[1]).or_unexpected()? })
    }
}

pub fn cancel(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let given = Given::parse(words, 1..=1, &[]).or_unexpected()?;
    let (task, session, theme) = (given.places[0], Session::open_checked(home)?, Theme::for_stdout(plain));
    let is_known = store::request_cancel(&session.db, task).or_unexpected()?;
    let (key, tone) = if is_known { ("cli_cancel_requested", Tone::Cyan) } else { ("cli_task_missing", Tone::Warn) };
    let shown = print(&said(&theme, session.texts.get("cli_cancel_title"), task, session.texts.get(key), tone));
    Ok(if is_known { shown } else { ExitCode::from(2) })
}

pub fn dismiss(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 1..=1, &[("--reason", "reason", true)]).or_unexpected()?;
    let reason = given.one("reason").or_unexpected()?;
    let (session, theme) = (Session::open_checked(home)?, Theme::for_stdout(plain));
    let task = Task::of(&session, given.places[0])?;
    if !matches!(task.status.as_str(), "failed" | "partial" | "waiting_quota") {
        return Err(Stop::refuse(session.texts, "cli_err_dismiss_status", &[]));
    }
    add_all_to_meta(&session.db, &task.id, "task.dismissed", json!({"dismissed": reason})).or_unexpected()?;
    let text = session.texts.with("cli_task_dismissed", &[("task", &task.id), ("reason", reason)]);
    Ok(said(&theme, session.texts.get("cli_dismiss_title"), &task.id, &text, Tone::Cyan))
}

/// What somebody thinks of an answer. The one of a person counts more than the one of Claude.
pub fn verdict(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let known = [
        ("--note", "note", true),
        ("--attempt", "attempt", true),
        ("--intento", "attempt", true),
        ("--by", "by", true),
        ("--por", "by", true),
    ];
    let given = Given::parse(words, 2..=2, &known).or_unexpected()?;
    let value = match given.places[1].trim_matches(is_space) {
        "accepted" | "aceptada" => "aceptada",
        "rejected" | "rechazada" => "rechazada",
        _ => return Err(Stop::unexpected()),
    };
    let by = match given.one("by").map(|s| s.trim_matches(is_space)) {
        None | Some("human" | "humano") => "humano",
        Some("claude") => "claude",
        Some(_) => return Err(Stop::unexpected()),
    };
    let note = given.one("note");
    let (session, theme) = (&Session::open_checked(home)?, &Theme::for_stdout(plain));
    let (db, texts) = (&session.db, session.texts);
    let Task { id, meta, .. } = Task::of(session, given.places[0])?;
    if by == "claude" && note.is_none_or(is_blank) {
        return Err(Stop::refuse(texts, "cli_err_claude_verdict_note", &[]));
    }
    let (id, title) = (id.as_str(), texts.get("cli_verdict_title"));
    if let Some(attempt) = given.one("attempt") {
        if db.query("SELECT 1 FROM attempts WHERE id=? AND task_id=?", &[attempt.into(), id.into()]).or_unexpected()?.is_empty() {
            return Err(Stop::refuse(texts, "cli_err_attempt_not_in_task", &[("attempt", attempt), ("task", id)]));
        }
        let mut verdicts = match meta.get("attempt_verdicts").filter(|verdicts| is_set(Some(verdicts))) {
            Some(verdicts) => verdicts.as_object().or_unexpected()?.clone(),
            None => Map::new(),
        };
        if by == "claude" && verdicts.get(attempt).is_some_and(|known| known["by"] == "humano") {
            let text = texts
                .with("cli_human_verdict_kept", &[("attempt", attempt), ("value", verdicts[attempt]["value"].as_str().or_unexpected()?)]);
            return Ok(said(theme, title, id, &text, Tone::Warn));
        }
        verdicts.insert(attempt.to_owned(), json!({"value": value, "by": by, "note": note}));
        add_all_to_meta(db, id, "attempt.verdict", json!({"attempt_verdicts": verdicts})).or_unexpected()?;
        return Ok(said(theme, title, id, &format!("{id}/{attempt}: {value} ({by})"), Tone::Cyan));
    }
    let human = match by {
        "humano" => Some(value),
        _ => meta
            .get("verdict_humano")
            .filter(|human| is_set(Some(human)))
            .map_or(Some(None), |human| human.as_str().map(Some))
            .or_unexpected()?,
    };
    let (effective, decided) = human.map_or((value, "claude"), |human| (human, "humano"));
    let record =
        json!({(format!("verdict_{by}")): value, (format!("verdict_{by}_note")): note, "verdict": effective, "verdict_by": decided});
    add_all_to_meta(db, id, "task.verdict", record).or_unexpected()?;
    if effective == "aceptada" {
        brief::tell(db, home, id);
    }
    let fields = [("task", id), ("value", value), ("by", by), ("effective", effective)];
    Ok(if decided == by {
        said(theme, title, id, &texts.with("cli_verdict_saved", &fields), Tone::Cyan)
    } else {
        said(theme, title, id, &texts.with("cli_verdict_human_kept", &fields), Tone::Warn)
    })
}

/// Close the attempts whose programs are gone. None is sent again by itself.
pub fn reconcile_cmd(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    if !words.is_empty() {
        return Err(Stop::unexpected());
    }
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let theme = Theme::for_stdout(plain);
    let closed = close_abandoned(&session.db, texts).or_unexpected()?;
    let (items, tone) = if closed.is_empty() { ("-".to_owned(), Tone::Cyan) } else { (closed.join(", "), Tone::Warn) };
    let text = texts.count_with("cli_reconciled", closed.len() as i64, &[("items", &items)]);
    Ok(said(&theme, texts.get("cli_reconcile_title"), texts.get("cli_zero_tokens"), &text, tone))
}
