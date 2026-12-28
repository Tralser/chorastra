//! Plan step edits, before a plan starts running.

use std::path::Path;

use serde_json::{Value, json};

use crate::json;
use crate::send;
use crate::server::http::Response;
use crate::text::{is_blank, is_space, length, lines};

const TASK_MAX: usize = 40;
const STEP_TEXT_MAX: usize = 1_000;

pub fn edit(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(edit_inner(home, body))
}

fn edit_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let Value::Object(asked) = serde_json::from_slice::<Value>(body).ok().ok_or(super::ApiErr::Defer)? else {
        return Err(super::ApiErr::Defer);
    };
    let task_owned = match asked.get("task") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.trim_matches(is_space).to_owned(),
        _ => return Err(super::ApiErr::Defer),
    };
    let task = task_owned.as_str();
    if !task.starts_with("T-") || length(task) > TASK_MAX {
        return Err(super::ApiErr::bad(texts, "err_task", &[]));
    }
    let Some(step) = asked.get("step").and_then(Value::as_i64).filter(|&s| s >= 1) else {
        return Err(super::ApiErr::bad(texts, "err_step", &[]));
    };
    let raw_text = asked.get("text").filter(|v| !v.is_null());
    let raw_type = asked.get("type").or_else(|| asked.get("tipo")).filter(|v| !v.is_null());
    if raw_text.is_none() && raw_type.is_none() {
        return Err(super::ApiErr::bad(texts, "err_step_nothing", &[]));
    }
    let new_text = match raw_text {
        None => None,
        Some(Value::String(value)) if !is_blank(value) && length(value) <= STEP_TEXT_MAX => {
            Some(lines(value.trim_matches(is_space)).join(" "))
        }
        Some(_) => return Err(super::ApiErr::bad(texts, "err_step_size", &[])),
    };
    let new_type = match raw_type {
        None => None,
        Some(Value::String(value)) => match value.trim_matches(is_space).to_ascii_lowercase().as_str() {
            "edit" => Some("edit"),
            "text" => Some("text"),
            _ => return Err(super::ApiErr::bad(texts, "err_step_type", &[])),
        },
        Some(_) => return Err(super::ApiErr::bad(texts, "err_step_type", &[])),
    };
    let session = super::open_session(home)?;
    let rows =
        session.db.query("SELECT kind, meta FROM tasks WHERE id = ?", &[task.into()]).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    let Some(row) = rows.first().filter(|r| r.first().is_some_and(|c| c.text() == "plan")) else {
        return Err(super::ApiErr::not_found(texts, "err_plan_missing", &[]));
    };
    let mut meta = json::object(row.get(1).ok_or(super::ApiErr::Defer)?).ok_or(super::ApiErr::Defer)?;
    if json::is_set(meta.get("ejecutado")) || json::is_set(meta.get("step_results")) {
        return Err(super::ApiErr::Http(409, texts.get("err_plan_started").to_owned()));
    }
    let mut plan = meta.remove("plan").ok_or_else(|| super::ApiErr::not_found(texts, "err_step_missing", &[]))?;
    let Some(plan_object) = plan.as_object_mut() else {
        return Err(super::ApiErr::not_found(texts, "err_step_missing", &[]));
    };
    let Some(pasos) = plan_object.get_mut("pasos").and_then(Value::as_array_mut) else {
        return Err(super::ApiErr::not_found(texts, "err_step_missing", &[]));
    };
    let mut found = None;
    for item in pasos {
        let Some(entry) = item.as_object_mut() else { continue };
        if same_step(entry.get("n"), step).ok_or(super::ApiErr::Defer)? && json::is_set(entry.get("valido")) {
            found = Some(entry);
            break;
        }
    }
    let Some(target) = found else {
        return Err(super::ApiErr::not_found(texts, "err_step_missing", &[]));
    };
    if let Some(text) = new_text.as_ref() {
        target.insert("tarea".into(), Value::String(text.clone()));
    }
    if let Some(kind) = new_type {
        target.insert("tipo".into(), Value::String(kind.into()));
    }
    let step_text = target.get("tarea").cloned().unwrap_or(Value::Null);
    let step_type = target.get("tipo").cloned().unwrap_or(Value::Null);
    if let Some(steps) = plan_object.get_mut("steps").and_then(Value::as_array_mut) {
        for item in steps {
            let Some(entry) = item.as_object_mut() else {
                continue;
            };
            if same_step(entry.get("number"), step).ok_or(super::ApiErr::Defer)? {
                if let Some(text) = new_text.as_ref() {
                    entry.insert("task".into(), Value::String(text.clone()));
                }
                if let Some(kind) = new_type {
                    entry.insert("type".into(), Value::String(kind.into()));
                }
            }
        }
    }
    send::store::add_to_meta(&session.db, task, "plan.edit", "plan", &plan).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    Ok(json!({"ok": true, "task": task, "step": step, "text": step_text, "type": step_type}))
}

fn same_step(value: Option<&Value>, step: i64) -> Option<bool> {
    let Some(value) = value else {
        return Some(false);
    };
    if value.is_boolean() || value.is_f64() {
        return None;
    }
    Some(value.as_i64() == Some(step))
}
