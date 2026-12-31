//! What an agent did in its copy, and what becomes of it, as the window shows it and asks for it.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::commands::review::{carry_out, scope_checked, take_back, throw_away};
use crate::json::{is_set, object};
use crate::outcome::{OrUnexpected, py_repr_str, py_text};
use crate::review::apply::{Selection, is_safe, plan_checked};
use crate::review::clash::{self, Clash};
use crate::review::copy::{Work, project_of};
use crate::review::diff::File;
use crate::review::scope::{Blocked, blocked};
use crate::review::undo::Undo;
use crate::send::files::{Rules, real};
use crate::session::Session;
use crate::text::is_blank;

const PLACE: &str = "ui";

/// What a decision left, or why it could not be finished.
fn finished<E: std::fmt::Display>(session: &Session, result: Result<Value, E>) -> super::ApiAnswer<Value> {
    result.map_err(|error| super::ApiErr::unexpected(session.texts, error))
}

pub fn changes(home: &Path, task: &str) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home)?;
    let rows = session
        .db
        .query("SELECT kind, objective, meta FROM tasks WHERE id=?", &[task.into()])
        .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    let Some(row) = rows.first() else {
        return Err(super::ApiErr::not_found(texts, "cli_err_task_not_found", &[("task", task)]));
    };
    let (objective, meta) = (row[1].text(), object(&row[2]).or_unexpected()?);
    let copy = meta.get("workcopy").and_then(Value::as_object);
    let shown = copy.and_then(|w| w.get("work")).and_then(Value::as_str).filter(|s| !s.is_empty());
    let Some(shown) = shown.filter(|_| row[0].text() == "agent") else {
        return Err(super::ApiErr::not_found(texts, "agent_err_not_workcopy", &[("task", task)]));
    };
    let root = real(home).or_unexpected()?.join("work");
    let work_path = Path::new(shown);
    let work_res = real(work_path).or_else(|| std::path::absolute(work_path).ok()).or_unexpected()?;
    if !work_res.starts_with(&root) || work_res == root {
        return Err(super::ApiErr::not_found(texts, "sec_workcopy_outside_home", &[("path", shown)]));
    }
    let copy = copy.or_unexpected()?;
    let folder = copy.get("folder").and_then(Value::as_str).unwrap_or("");
    let is_discarded = is_set(meta.get("discarded"));
    let (mut files, mut around) = (Vec::new(), Map::new());
    if !is_discarded && work_path.exists() {
        let work = Work::of(&session.db, home, &rules, task).or_unexpected()?;
        files = work.changes().or_unexpected()?;
        around = surroundings(&session, home, &rules, &work, &files);
    }
    let (allowed, denied) = scope_checked(home, project_of(&meta).or_unexpected()?, meta.get("scope"), (&[], &[]))?;
    let out_of_reach = blocked(files.iter().map(|file| file.path.as_str()), &allowed, &denied);
    let of = |name: &str| meta.get(name).cloned().unwrap_or_default();
    let (applied, undone) = (of("applied"), Some(of("undone")).filter(Value::is_object));
    let can_undo = is_set(applied.get("checkpoint")) && !undone.as_ref().is_some_and(|undone| is_set(undone.get("undone")));
    let mut out = json!({
        "task": task,
        "mode": copy.get("mode").cloned().unwrap_or_else(|| Value::String(String::new())),
        "folder": folder,
        "dirty": copy.get("dirty").filter(|dirty| is_set(Some(dirty))).unwrap_or(&json!([])),
        "applied": applied,
        "undone": undone,
        "undo_available": can_undo,
        "discarded": is_discarded,
        "pruebas": of("pruebas"),
        "scope": {"allow": allowed, "deny": denied},
        "scope_violations": out_of_reach.iter().map(Blocked::json).collect::<Vec<_>>(),
        "objective": objective,
        "commit": of("commit"),
        "files": files.iter().map(File::json).collect::<Vec<_>>(),
        "reiniciar": false,
    });
    out.as_object_mut().or_unexpected()?.extend(around);
    Ok(out)
}

/// What other works do with the same files, and what changed in the folder since this one began. Only what there is to tell.
fn surroundings(session: &Session, home: &Path, rules: &Rules, work: &Work, files: &[File]) -> Map<String, Value> {
    let mut out = Map::new();
    let is_undone = is_set(work.meta.get("undone").and_then(|undone| undone.get("undone")));
    if is_set(work.meta.get("applied")) && !is_undone {
        return out;
    }
    let clashes: Vec<Value> = clash::find(&session.db, home, rules, work, files).iter().map(Clash::json).collect();
    let moved = clash::moved(rules, work, files);
    let moved: Vec<Value> = moved.iter().map(|one| json!({"path": one.path, "joins": one.joins})).collect();
    for (name, found) in [("clashes", clashes), ("moved", moved)] {
        if !found.is_empty() {
            out.insert(name.into(), found.into());
        }
    }
    out
}

/// The files chosen in the window: whole, or only some of their blocks.
fn selection_checked(value: Option<&Value>, texts: &crate::messages::Texts) -> super::ApiAnswer<Selection> {
    let Some(chosen) = value.and_then(Value::as_object) else {
        return Err(super::ApiErr::bad(texts, "err_selection", &[]));
    };
    let mut out = Vec::with_capacity(chosen.len());
    for (path, entry) in chosen {
        if path.is_empty() {
            return Err(super::ApiErr::bad(texts, "err_selection_entry", &[]));
        }
        let blocks = match entry {
            Value::Null => None,
            Value::Array(ids) => {
                let Some(nums) = ids.iter().map(|id| i64::try_from(id.as_u64()?).ok()).collect::<Option<Vec<_>>>() else {
                    let shown = py_repr_str(path);
                    return Err(super::ApiErr::bad(texts, "err_selection_hunks", &[("path", &shown)]));
                };
                Some(nums)
            }
            _ => {
                let shown = py_repr_str(path);
                return Err(super::ApiErr::bad(texts, "err_selection_hunks", &[("path", &shown)]));
            }
        };
        out.push((path.clone(), blocks));
    }
    Ok(out)
}

pub fn apply(home: &Path, asked: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    let task = &py_text(asked.get("task"));
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, false).map_err(|stop| super::ApiErr::of(404, stop))?;
    let selection = selection_checked(asked.get("selection"), texts)?;
    let (allowed, denied) = scope_checked(home, work.project().or_unexpected()?, work.meta.get("scope"), (&[], &[]))?;
    let out_of_reach = blocked(selection.iter().map(|(path, _)| path.as_str()), &allowed, &denied);
    let within: Selection = selection.into_iter().filter(|(path, _)| !out_of_reach.iter().any(|one| one.path == *path)).collect();
    if within.is_empty() {
        let conflicts: Vec<Value> = out_of_reach
            .iter()
            .map(|one| {
                let key = if one.is_denied { "scope_blocked_denied" } else { "scope_blocked_outside" };
                json!({"path": one.path, "reason": texts.with(key, &[("path", &one.path), ("pattern", &one.pattern)])})
            })
            .collect();
        let mut payload = json!({"applied": [], "conflicts": conflicts, "plus": 0, "minus": 0});
        if !out_of_reach.is_empty() {
            payload["partial"] = Value::Bool(true);
        }
        return Ok(payload);
    }
    if !is_safe(&work.task) {
        return Err(super::ApiErr::bad(texts, "undo_err_bad_checkpoint", &[]));
    }
    let files = work.changes_checked(texts)?;
    let plan = plan_checked(home, &work, &rules, &files, &within, asked.get("join") == Some(&Value::Bool(true)))?;
    let applied = carry_out(&session.db, &real(home).or_unexpected()?, &work, plan, &out_of_reach, (texts, PLACE));
    finished(&session, applied.map(|applied| applied.json()))
}

pub fn undo_preview(home: &Path, task: &str) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, true).map_err(|stop| super::ApiErr::of(404, stop))?;
    let has_cp = work.meta.get("applied").and_then(Value::as_object).and_then(|a| a.get("checkpoint")).is_some_and(|v| is_set(Some(v)));
    let undo = match Undo::read_checked(&work, home, &rules, texts) {
        Ok(undo) => undo,
        Err(stop) => return Err(super::ApiErr::of(if has_cp { 400 } else { 404 }, stop)),
    };
    let mut preview = undo.json(&work);
    preview["task"] = work.task.into();
    Ok(preview)
}

pub fn undo(home: &Path, asked: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return Err(super::ApiErr::bad(texts, "err_undo_confirm", &[]));
    }
    let session = super::open_session(home)?;
    let task = &py_text(asked.get("task"));
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, true).map_err(|stop| super::ApiErr::of(404, stop))?;
    let has_cp = work.meta.get("applied").and_then(Value::as_object).and_then(|a| a.get("checkpoint")).is_some_and(|v| is_set(Some(v)));
    let loaded = match Undo::read_checked(&work, home, &rules, texts) {
        Ok(loaded) => loaded,
        Err(stop) => return Err(super::ApiErr::of(if has_cp { 400 } else { 404 }, stop)),
    };
    let undone = take_back(&session.db, home, &work, loaded, PLACE).or_unexpected()?;
    let answer = undone.map(|undone| {
        let mut answer = json!({"task": work.task});
        if let (Some(answer), Value::Object(undone)) = (answer.as_object_mut(), undone.json()) {
            answer.extend(undone);
        }
        answer
    });
    finished(&session, answer)
}

pub fn discard(home: &Path, asked: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    let task = &py_text(asked.get("task"));
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, true).map_err(|stop| super::ApiErr::of(404, stop))?;
    let done = throw_away(&session.db, &work, PLACE).map(|()| json!({"discarded": true, "task": work.task}));
    finished(&session, done)
}
