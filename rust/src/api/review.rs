//! What an agent did in its copy, and what becomes of it, as the window shows it and asks for it.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::commands::review::{carry_out, scope, take_back, throw_away};
use crate::engine;
use crate::json::{is_set, object};
use crate::review::apply::{Selection, is_safe, plan};
use crate::review::copy::{Work, project_of};
use crate::review::diff::File;
use crate::review::scope::{Blocked, blocked};
use crate::review::undo::Undo;
use crate::send::files::{Rules, real};
use crate::server::http::Response;
use crate::session::Session;

const PLACE: &str = "ui";

fn work(home: &Path, task: &str) -> Option<(Session, Rules, Work)> {
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let work = Work::of(&session.db, home, &rules, task)?;
    Some((session, rules, work))
}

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

pub fn changes(home: &Path, task: &str) -> Option<Value> {
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let rows = session.db.query("SELECT objective, meta FROM tasks WHERE id=? AND kind='agent'", &[task.into()]).ok()?;
    let (objective, meta) = (rows.first()?[0].text(), object(&rows.first()?[1])?);
    let copy = meta.get("workcopy")?;
    let folder = copy.get("folder")?.as_str()?;
    // Only the engine knows whether it has to start again after a change to its own code.
    if engine::package_root().is_none_or(|root| real(&root) == real(Path::new(folder))) {
        return None;
    }
    let is_discarded = is_set(meta.get("discarded"));
    let files = if is_discarded {
        Path::new(copy.get("work")?.as_str()?).starts_with(real(home)?.join("work")).then(Vec::new)?
    } else {
        Work::of(&session.db, home, &rules, task)?.changes()?
    };
    let (allowed, denied) = scope(home, project_of(&meta)?, meta.get("scope"), (&[], &[]))?;
    let out_of_reach = blocked(files.iter().map(|file| file.path.as_str()), &allowed, &denied);
    let of = |name: &str| meta.get(name).cloned().unwrap_or_default();
    let (applied, undone) = (of("applied"), Some(of("undone")).filter(Value::is_object));
    let can_undo = is_set(applied.get("checkpoint")) && !undone.as_ref().is_some_and(|undone| is_set(undone.get("undone")));
    Some(json!({
        "task": task,
        "mode": copy.get("mode")?,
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
    }))
}

/// The files chosen in the window: whole, or only some of their blocks.
fn selection(chosen: &Map<String, Value>) -> Option<Selection> {
    let blocks = |value: &Value| match value {
        Value::Null => Some(None),
        Value::Array(ids) => ids.iter().map(|id| i64::try_from(id.as_u64()?).ok()).collect::<Option<Vec<_>>>().map(Some),
        _ => None,
    };
    chosen.iter().map(|(path, value)| Some((Some(path.clone()).filter(|path| !path.is_empty())?, blocks(value)?))).collect()
}

pub fn apply(home: &Path, body: &[u8]) -> Option<Response> {
    let asked = asked(body)?;
    let (session, rules, work) = work(home, asked.get("task")?.as_str()?)?;
    let selection = selection(asked.get("selection")?.as_object()?)?;
    let (allowed, denied) = scope(home, work.project()?, work.meta.get("scope"), (&[], &[]))?;
    let out_of_reach = blocked(selection.iter().map(|(path, _)| path.as_str()), &allowed, &denied);
    let within: Selection = selection.into_iter().filter(|(path, _)| !out_of_reach.iter().any(|one| one.path == *path)).collect();
    // Without anything to write, the engine explains why.
    if within.is_empty() || !is_safe(&work.task) {
        return None;
    }
    let files = work.changes()?;
    let plan = plan(&work, &rules, &files, &within)?;
    let applied = carry_out(&session.db, &real(home)?, &work, plan, &out_of_reach, (session.texts, PLACE));
    Some(finished(&session, applied.map(|applied| applied.json())))
}

pub fn undo_preview(home: &Path, task: &str) -> Option<Value> {
    let (_, rules, work) = work(home, task)?;
    let mut preview = Undo::read(&work, home, &rules)?.json(&work);
    preview["task"] = work.task.into();
    Some(preview)
}

pub fn undo(home: &Path, body: &[u8]) -> Option<Response> {
    let asked = asked(body)?;
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return None;
    }
    let (session, rules, work) = work(home, asked.get("task")?.as_str()?)?;
    let undone = take_back(&session.db, home, &work, Undo::read(&work, home, &rules)?, PLACE)?;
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
    let (session, _, work) = work(home, asked(body)?.get("task")?.as_str()?)?;
    let done = throw_away(&session.db, &work, PLACE).map(|()| json!({"discarded": true, "task": work.task}));
    Some(finished(&session, done))
}
