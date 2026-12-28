//! What a project keeps, its chats, and what was already seen, as the window asks for them.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use crate::commands::projects::split;
use crate::db::Cell;
use crate::send::{hash, project, store};
use crate::server::http::Response;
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
    super::to_response(instruct_inner(home, body))
}

fn instruct_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let (Some(project), Some(instructions)) =
        (asked.get("project").and_then(Value::as_str), asked.get("instrucciones").and_then(Value::as_str))
    else {
        return Err(super::ApiErr::bad(texts, "err_instructions_request", &[]));
    };
    let length = text::length(instructions);
    if length > INSTRUCTIONS_MAX {
        return Err(super::ApiErr::bad(texts, "err_instructions_size", &[("limit", &INSTRUCTIONS_MAX.to_string())]));
    }
    if chats::is_invalid_name(project) {
        let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    if !chats::is_name(project) {
        return Err(super::ApiErr::Defer);
    }
    let path = project::folder(home, project).join("instrucciones.md");
    if instructions.is_empty() {
        if path.is_file() {
            disk::patiently(|| fs::remove_file(&path)).map_err(|e| super::ApiErr::unexpected(texts, e))?;
        }
    } else {
        disk::replace(&path, instructions.as_bytes()).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    Ok(json!({"ok": true, "chars": length}))
}

pub fn change_chat(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(change_chat_inner(home, body))
}

fn change_chat_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let fields = asked.as_object().ok_or(super::ApiErr::Defer)?;
    let (Some(project), Some(chat)) = (fields.get("project").and_then(Value::as_str), fields.get("session").and_then(Value::as_str)) else {
        return Err(super::ApiErr::bad(texts, "err_chat_request", &[]));
    };
    if !fields.contains_key("title") && !fields.contains_key("pinned") && !fields.contains_key("estado") {
        return Err(super::ApiErr::bad(texts, "err_chat_fields", &[]));
    }
    if chats::is_invalid_name(project) {
        let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    if chats::is_invalid_name(chat) {
        let shown = crate::outcome::py_repr_str(chat).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_chat", &[("name", &shown)]));
    }
    if !chats::is_name(project) || !chats::is_name(chat) {
        return Err(super::ApiErr::Defer);
    }
    let session = super::open_session(home)?;
    // Apply fields sequentially to match Python side effects if a later field is invalid.
    if let Some(value) = fields.get("title").filter(|v| !v.is_null()) {
        let Some(raw) = value.as_str() else {
            return Err(super::ApiErr::bad(texts, "err_title_text", &[]));
        };
        let clean = raw.trim_matches(text::is_space);
        if !(1..=80).contains(&text::length(clean)) {
            return Err(super::ApiErr::bad(texts, "err_title_size", &[]));
        }
        chats::rename(&session.db, project, chat, clean).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    if let Some(value) = fields.get("pinned").filter(|v| !v.is_null()) {
        let Some(is_pinned) = value.as_bool() else {
            return Err(super::ApiErr::bad(texts, "err_pinned", &[]));
        };
        chats::pin(&session.db, project, chat, is_pinned).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    if let Some(value) = fields.get("estado") {
        let state = match value {
            Value::Null => None,
            Value::String(s) if s == "archivado" || s == "eliminado" => Some(s.as_str()),
            other => {
                let shown = crate::outcome::py_repr_value(other).ok_or(super::ApiErr::Defer)?;
                return Err(super::ApiErr::bad(texts, "err_chat_state", &[("state", &shown)]));
            }
        };
        chats::put_away(&session.db, project, chat, state).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    let rows = session
        .db
        .query("SELECT title, pinned, estado FROM session_meta WHERE project = ? AND session = ?", &[Cell::from(project), Cell::from(chat)])
        .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    let (current_title, current_pinned, current_state) = match rows.first() {
        Some(row) => (
            json::from_cell(row.first().ok_or(super::ApiErr::Defer)?).ok_or(super::ApiErr::Defer)?,
            row.get(1).ok_or(super::ApiErr::Defer)?.int() != 0,
            json::from_cell(row.get(2).ok_or(super::ApiErr::Defer)?).ok_or(super::ApiErr::Defer)?,
        ),
        None => (Value::Null, false, Value::Null),
    };
    Ok(json!({
        "project": project,
        "session": chat,
        "title": current_title,
        "pinned": current_pinned,
        "estado": current_state,
    }))
}

/// Go on from a turn in another chat.
pub fn fork(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(fork_inner(home, body))
}

fn fork_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let (Some(project), Some(chat), Some(task), Some(with_it)) = (
        asked.get("project").and_then(Value::as_str),
        asked.get("session").and_then(Value::as_str),
        asked.get("task").and_then(Value::as_str),
        asked.get("include").and_then(Value::as_bool),
    ) else {
        return Err(super::ApiErr::bad(texts, "err_fork_request", &[]));
    };
    if chats::is_invalid_name(project) || chats::is_invalid_name(chat) {
        return Err(super::ApiErr::bad(texts, "err_project_session", &[]));
    }
    if !chats::is_name(project) || !chats::is_name(chat) {
        return Err(super::ApiErr::Defer);
    }
    if !task.starts_with("T-") || text::length(task) > 40 {
        return Err(super::ApiErr::bad(texts, "err_task", &[]));
    }
    let session = super::open_session(home)?;
    let turns = chats::turns(&session.db, project, chat).ok_or(super::ApiErr::Defer)?;
    if !turns.iter().any(|turn| turn.row[0].text() == task) {
        return Err(super::ApiErr::bad(texts, "err_not_a_turn", &[("task", task), ("project", project), ("session", chat)]));
    }
    let made =
        store::change(&session.db, || split(&session.db, project, chat, task, with_it)).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    Ok(json!({"project": project, "session": made.name, "parent": chat, "title": made.title, "heredados": made.turns}))
}

/// Take finished work off the list of today. The chats, copies and changes stay as they are.
pub fn dismiss(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(dismiss_inner(home, body))
}

fn dismiss_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let Some(items) = asked.get("dismiss").and_then(Value::as_array).filter(|items| !items.is_empty()) else {
        return Err(super::ApiErr::bad(texts, "err_task", &[]));
    };
    let Some(tasks) = items.iter().map(Value::as_str).collect::<Option<Vec<&str>>>() else {
        return Err(super::ApiErr::bad(texts, "err_task", &[]));
    };
    let session = super::open_session(home)?;
    let mut targets = Vec::new();
    let mut done = 0usize;
    for task in tasks {
        let rows = session
            .db
            .query("SELECT meta FROM tasks WHERE id = ?", &[Cell::from(task)])
            .map_err(|e| super::ApiErr::unexpected(texts, e))?;
        let Some(row) = rows.first() else {
            continue;
        };
        let meta = json::object(row.first().ok_or(super::ApiErr::Defer)?).ok_or(super::ApiErr::Defer)?;
        if json::is_set(meta.get("duel")) {
            let duel = duel_cell(meta.get("duel").ok_or(super::ApiErr::Defer)?).ok_or(super::ApiErr::Defer)?;
            let matches = session
                .db
                .query("SELECT id FROM tasks WHERE json_extract(meta,'$.duel')=?", &[duel])
                .map_err(|e| super::ApiErr::unexpected(texts, e))?;
            for matched in matches {
                targets.push(matched.first().ok_or(super::ApiErr::Defer)?.text().to_owned());
            }
        } else {
            targets.push(task.to_owned());
        }
        done += 1;
    }
    let mark = Value::String("today".into());
    for target in &targets {
        store::add_to_meta(&session.db, target, "task.dismissed", "dismissed", &mark).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    Ok(json!({"dismissed": done}))
}

fn duel_cell(value: &Value) -> Option<Cell> {
    match value {
        Value::String(text) => Some(Cell::Text(text.clone())),
        Value::Number(number) => number.as_i64().map(Cell::Int).or_else(|| number.as_f64().map(Cell::Real)),
        Value::Bool(flag) => Some(Cell::Int(i64::from(*flag))),
        _ => None,
    }
}
