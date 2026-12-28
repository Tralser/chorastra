//! What an agent did in its copy, and what becomes of it, as the window shows it and asks for it.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::commands::review::{carry_out, scope_checked, take_back, throw_away};
use crate::engine;
use crate::json::{is_set, object};
use crate::outcome::{Stop, py_repr_str};
use crate::review::apply::{Selection, is_safe, plan_checked};
use crate::review::copy::{Work, project_of};
use crate::review::diff::File;
use crate::review::scope::{Blocked, blocked};
use crate::review::undo::Undo;
use crate::send::files::{Rules, real};
use crate::server::http::Response;
use crate::session::Session;
use crate::text::is_blank;

const PLACE: &str = "ui";

/// What a decision left, or why it could not be finished. Things were written, so the engine cannot start again.
fn finished<E: std::fmt::Display>(session: &Session, result: Result<Value, E>) -> Response {
    match result {
        Ok(value) => Response::json(200, &value),
        Err(error) => Response::error(500, &session.texts.with("err_unexpected", &[("detail", &error.to_string())])),
    }
}

fn asked(body: &[u8]) -> Option<Map<String, Value>> {
    serde_json::from_slice(body).ok()
}

pub fn changes(home: &Path, task: &str) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let rows = session
        .db
        .query("SELECT kind, objective, meta FROM tasks WHERE id=?", &[task.into()])
        .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    let Some(row) = rows.first() else {
        return Err(super::ApiErr::not_found(texts, "cli_err_task_not_found", &[("task", task)]));
    };
    let (objective, meta) = (row[1].text(), object(&row[2]).ok_or(super::ApiErr::Defer)?);
    let copy = meta.get("workcopy").and_then(Value::as_object);
    let shown = copy.and_then(|w| w.get("work")).and_then(Value::as_str).filter(|s| !s.is_empty());
    let Some(shown) = shown.filter(|_| row[0].text() == "agent") else {
        return Err(super::ApiErr::not_found(texts, "agent_err_not_workcopy", &[("task", task)]));
    };
    let root = real(home).ok_or(super::ApiErr::Defer)?.join("work");
    let work_path = Path::new(shown);
    let work_res = real(work_path).or_else(|| std::path::absolute(work_path).ok()).ok_or(super::ApiErr::Defer)?;
    if !work_res.starts_with(&root) || work_res == root {
        return Err(super::ApiErr::not_found(texts, "sec_workcopy_outside_home", &[("path", shown)]));
    }
    let copy = copy.ok_or(super::ApiErr::Defer)?;
    let folder = copy.get("folder").and_then(Value::as_str).unwrap_or("");
    let is_discarded = is_set(meta.get("discarded"));
    let files = if is_discarded || !work_path.exists() {
        Vec::new()
    } else {
        Work::of(&session.db, home, &rules, task).and_then(|w| w.changes()).ok_or(super::ApiErr::Defer)?
    };
    let (allowed, denied) = scope_checked(home, project_of(&meta).ok_or(super::ApiErr::Defer)?, meta.get("scope"), (&[], &[]))
        .map_err(super::ApiErr::from_stop)?;
    let out_of_reach = blocked(files.iter().map(|file| file.path.as_str()), &allowed, &denied);
    let of = |name: &str| meta.get(name).cloned().unwrap_or_default();
    let (applied, undone) = (of("applied"), Some(of("undone")).filter(Value::is_object));
    let can_undo = is_set(applied.get("checkpoint")) && !undone.as_ref().is_some_and(|undone| is_set(undone.get("undone")));
    let own_python = !folder.is_empty()
        && engine::package_root().is_some_and(|pkg| real(&pkg).is_some() && real(&pkg) == real(Path::new(folder)))
        && applied
            .get("applied")
            .and_then(Value::as_array)
            .is_some_and(|list| list.iter().filter_map(Value::as_str).any(|name| name.starts_with("chorastra/") && name.ends_with(".py")));
    Ok(json!({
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
        "reiniciar": own_python,
    }))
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
                    let shown = py_repr_str(path).ok_or(super::ApiErr::Defer)?;
                    return Err(super::ApiErr::bad(texts, "err_selection_hunks", &[("path", &shown)]));
                };
                Some(nums)
            }
            _ => {
                let shown = py_repr_str(path).ok_or(super::ApiErr::Defer)?;
                return Err(super::ApiErr::bad(texts, "err_selection_hunks", &[("path", &shown)]));
            }
        };
        out.push((path.clone(), blocks));
    }
    Ok(out)
}

pub fn apply(home: &Path, body: &[u8]) -> Option<Response> {
    let asked = asked(body)?;
    let session = match super::open_session(home) {
        Ok(session) => session,
        Err(err) => return err.into_response(),
    };
    let texts = session.texts;
    let task = asked.get("task").and_then(Value::as_str).unwrap_or("");
    if is_blank(task) {
        return Some(Response::error(404, texts.get("err_task_missing")));
    }
    let rules = match Rules::read_checked(home) {
        Ok(rules) => rules,
        Err(stop) => return super::ApiErr::from_stop(stop).into_response(),
    };
    let work = match Work::of_checked(&session.db, home, &rules, texts, task, false) {
        Ok(work) => work,
        Err(stop) => return super::ApiErr::from_stop_404(stop).into_response(),
    };
    let selection = match selection_checked(asked.get("selection"), texts) {
        Ok(selection) => selection,
        Err(err) => return err.into_response(),
    };
    let (allowed, denied) = match scope_checked(home, work.project()?, work.meta.get("scope"), (&[], &[])) {
        Ok(scope) => scope,
        Err(stop) => return super::ApiErr::from_stop(stop).into_response(),
    };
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
        return Some(Response::json(200, &payload));
    }
    if !is_safe(&work.task) {
        return Some(Response::error(400, texts.get("undo_err_bad_checkpoint")));
    }
    let files = work.changes()?;
    let plan = match plan_checked(home, &work, &rules, &files, &within) {
        Ok(plan) => plan,
        Err(stop) => return super::ApiErr::from_stop(stop).into_response(),
    };
    let applied = carry_out(&session.db, &real(home)?, &work, plan, &out_of_reach, (texts, PLACE));
    Some(finished(&session, applied.map(|applied| applied.json())))
}

pub fn undo_preview(home: &Path, task: &str) -> super::ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    if is_blank(task) {
        return Err(super::ApiErr::not_found(texts, "err_task_missing", &[]));
    }
    let rules = Rules::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let work = Work::of_checked(&session.db, home, &rules, texts, task, true).map_err(super::ApiErr::from_stop_404)?;
    let has_cp = work.meta.get("applied").and_then(Value::as_object).and_then(|a| a.get("checkpoint")).is_some_and(|v| is_set(Some(v)));
    let undo = match Undo::read_checked(&work, home, &rules, texts) {
        Ok(undo) => undo,
        Err(Stop::Refuse(why)) => return Err(super::ApiErr::Http(if !has_cp { 404 } else { 400 }, why)),
        Err(Stop::Defer) => return Err(super::ApiErr::Defer),
    };
    let mut preview = undo.json(&work);
    preview["task"] = work.task.into();
    Ok(preview)
}

pub fn undo(home: &Path, body: &[u8]) -> Option<Response> {
    let asked = asked(body)?;
    let texts = crate::messages::Texts::of(crate::config::language(home));
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return Some(Response::error(400, texts.get("err_undo_confirm")));
    }
    let session = match super::open_session(home) {
        Ok(session) => session,
        Err(err) => return err.into_response(),
    };
    let task = asked.get("task").and_then(Value::as_str).unwrap_or("");
    if is_blank(task) {
        return Some(Response::error(404, texts.get("err_task_missing")));
    }
    let rules = match Rules::read_checked(home) {
        Ok(rules) => rules,
        Err(stop) => return super::ApiErr::from_stop(stop).into_response(),
    };
    let work = match Work::of_checked(&session.db, home, &rules, texts, task, true) {
        Ok(work) => work,
        Err(stop) => return super::ApiErr::from_stop_404(stop).into_response(),
    };
    let has_cp = work.meta.get("applied").and_then(Value::as_object).and_then(|a| a.get("checkpoint")).is_some_and(|v| is_set(Some(v)));
    let loaded = match Undo::read_checked(&work, home, &rules, texts) {
        Ok(loaded) => loaded,
        Err(Stop::Refuse(why)) => return Some(Response::error(if !has_cp { 404 } else { 400 }, &why)),
        Err(Stop::Defer) => return None,
    };
    let undone = take_back(&session.db, home, &work, loaded, PLACE)?;
    let answer = undone.map(|undone| {
        let mut answer = json!({"task": work.task});
        if let (Some(answer), Value::Object(undone)) = (answer.as_object_mut(), undone.json()) {
            answer.extend(undone);
        }
        answer
    });
    Some(finished(&session, answer))
}

pub fn discard(home: &Path, body: &[u8]) -> Option<Response> {
    let asked = asked(body)?;
    let session = match super::open_session(home) {
        Ok(session) => session,
        Err(err) => return err.into_response(),
    };
    let texts = session.texts;
    let task = asked.get("task").and_then(Value::as_str).unwrap_or("");
    if is_blank(task) {
        return Some(Response::error(404, texts.get("err_task_missing")));
    }
    let rules = match Rules::read_checked(home) {
        Ok(rules) => rules,
        Err(stop) => return super::ApiErr::from_stop(stop).into_response(),
    };
    let work = match Work::of_checked(&session.db, home, &rules, texts, task, true) {
        Ok(work) => work,
        Err(stop) => return super::ApiErr::from_stop_404(stop).into_response(),
    };
    let done = throw_away(&session.db, &work, PLACE).map(|()| json!({"discarded": true, "task": work.task}));
    Some(finished(&session, done))
}
