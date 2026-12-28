//! What a project keeps, its chats, and what was already seen, as the window asks for them.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::commands::projects::split;
use crate::db::Cell;
use crate::send::{hash, project, store};
use crate::server::http::Response;
use crate::session::Session;
use crate::{brief, chats, disk, json, knowledge, text};

const INSTRUCTIONS_MAX: usize = 20_000;

pub fn about(home: &Path, project: &str) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    if chats::is_invalid_name(project) {
        let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    if !chats::is_name(project) {
        return Err(super::ApiErr::Defer);
    }
    let instructions =
        project::read(&project::folder(home, project).join("instrucciones.md")).ok_or(super::ApiErr::Defer)?.unwrap_or_default();
    let folder = project::knowledge_folder_checked(home, project).map_err(super::ApiErr::from_stop)?;
    let files = if folder.is_dir() { knowledge::list(&folder).map_err(|e| super::ApiErr::unexpected(texts, e))? } else { Vec::new() };
    let knowledge: Vec<Value> =
        files.into_iter().map(|(name, bytes)| json!({"nombre": name, "bytes": bytes.len(), "sha256_16": hash::short(&bytes)})).collect();
    let brief_text = brief::text(home, project).ok_or(super::ApiErr::Defer)?;
    let history: Vec<Value> = brief::versions(home, project)
        .ok_or(super::ApiErr::Defer)?
        .into_iter()
        .map(|(version, length)| json!({"version": version, "chars": length}))
        .collect();
    Ok(json!({
        "project": project,
        "instrucciones": instructions,
        "conocimiento": knowledge,
        "ficha": brief_text,
        "ficha_historial": history,
    }))
}

pub fn instruct(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let project = asked.get("project")?.as_str()?;
    let instructions = asked.get("instrucciones")?.as_str()?;
    if !chats::is_name(project) {
        return None;
    }
    let length = text::length(instructions);
    if length > INSTRUCTIONS_MAX {
        return None;
    }
    let path = project::folder(home, project).join("instrucciones.md");
    if instructions.is_empty() {
        if path.is_file() {
            disk::patiently(|| fs::remove_file(&path)).ok()?;
        }
    } else {
        disk::replace(&path, instructions.as_bytes()).ok()?;
    }
    Some(Response::json(200, &json!({"ok": true, "chars": length})))
}

pub fn change_chat(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let fields = asked.as_object()?;
    let project = fields.get("project")?.as_str()?;
    let chat = fields.get("session")?.as_str()?;
    if !chats::is_name(project) || !chats::is_name(chat) {
        return None;
    }
    if !fields.contains_key("title") && !fields.contains_key("pinned") && !fields.contains_key("estado") {
        return None;
    }
    let title = match fields.get("title") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => {
            let clean = value.trim_matches(text::is_space);
            if !(1..=80).contains(&text::length(clean)) {
                return None;
            }
            Some(clean)
        }
        Some(_) => return None,
    };
    let pinned = match fields.get("pinned") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(value)) => Some(*value),
        Some(_) => return None,
    };
    let state = match fields.get("estado") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(value)) if value == "archivado" || value == "eliminado" => Some(Some(value.as_str())),
        Some(_) => return None,
    };
    let session = Session::open(home)?;
    if let Some(clean) = title {
        chats::rename(&session.db, project, chat, clean).ok()?;
    }
    if let Some(is_pinned) = pinned {
        chats::pin(&session.db, project, chat, is_pinned).ok()?;
    }
    if let Some(state) = state {
        chats::put_away(&session.db, project, chat, state).ok()?;
    }
    let rows = session
        .db
        .query("SELECT title, pinned, estado FROM session_meta WHERE project = ? AND session = ?", &[Cell::from(project), Cell::from(chat)])
        .ok()?;
    let (current_title, current_pinned, current_state) = match rows.first() {
        Some(row) => (json::from_cell(row.first()?)?, row.get(1)?.int() != 0, json::from_cell(row.get(2)?)?),
        None => (Value::Null, false, Value::Null),
    };
    Some(Response::json(
        200,
        &json!({
            "project": project,
            "session": chat,
            "title": current_title,
            "pinned": current_pinned,
            "estado": current_state,
        }),
    ))
}

/// Go on from a turn in another chat.
pub fn fork(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let text = |name: &str| asked.get(name)?.as_str();
    let (project, chat, task) = (text("project")?, text("session")?, text("task")?);
    if !chats::is_name(project) || !chats::is_name(chat) {
        return None;
    }
    let (session, with_it) = (Session::open(home)?, asked.get("include")?.as_bool()?);
    let made = store::change(&session.db, || split(&session.db, project, chat, task, with_it)).ok()?;
    let made = json!({"project": project, "session": made.name, "parent": chat, "title": made.title, "heredados": made.turns});
    Some(Response::json(200, &made))
}

/// Take finished work off the list of today. The chats, copies and changes stay as they are.
pub fn dismiss(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let items = asked.get("dismiss")?.as_array()?;
    if items.is_empty() {
        return None;
    }
    let tasks: Vec<&str> = items.iter().map(Value::as_str).collect::<Option<_>>()?;
    let session = Session::open(home)?;
    let mut targets = Vec::new();
    let mut done = 0usize;
    for task in tasks {
        let rows = session.db.query("SELECT meta FROM tasks WHERE id = ?", &[Cell::from(task)]).ok()?;
        let Some(row) = rows.first() else {
            continue;
        };
        let meta = json::object(row.first()?)?;
        if json::is_set(meta.get("duel")) {
            let duel = duel_cell(meta.get("duel")?)?;
            let matches = session.db.query("SELECT id FROM tasks WHERE json_extract(meta,'$.duel')=?", &[duel]).ok()?;
            for matched in matches {
                targets.push(matched.first()?.text().to_owned());
            }
        } else {
            targets.push(task.to_owned());
        }
        done += 1;
    }
    let mark = Value::String("today".into());
    for target in &targets {
        store::add_to_meta(&session.db, target, "task.dismissed", "dismissed", &mark).ok()?;
    }
    Some(Response::json(200, &json!({"dismissed": done})))
}

fn duel_cell(value: &Value) -> Option<Cell> {
    match value {
        Value::String(text) => Some(Cell::Text(text.clone())),
        Value::Number(number) => number.as_i64().map(Cell::Int).or_else(|| number.as_f64().map(Cell::Real)),
        Value::Bool(flag) => Some(Cell::Int(i64::from(*flag))),
        _ => None,
    }
}
