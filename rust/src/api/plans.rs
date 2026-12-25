//! Plan step edits, before a plan starts running.

use std::path::Path;

use serde_json::{Value, json};

use crate::json;
use crate::send;
use crate::server::http::Response;
use crate::session::Session;
use crate::text::{is_blank, is_space, length, lines};

const TASK_MAX: usize = 40;
const STEP_TEXT_MAX: usize = 1_000;

pub fn edit(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let asked = asked.as_object()?;
    let task = asked.get("task")?.as_str()?.trim_matches(is_space);
    if !task.starts_with("T-") || length(task) > TASK_MAX {
        return None;
    }
    let step = asked.get("step")?.as_i64()?;
    if step < 1 {
        return None;
    }
    let new_text = match asked.get("text") {
        None | Some(Value::Null) => None,
        Some(value) => {
            let text = value.as_str()?;
            if is_blank(text) || length(text) > STEP_TEXT_MAX {
                return None;
            }
            Some(lines(text.trim_matches(is_space)).join(" "))
        }
    };
    let new_type = match asked.get("type").or_else(|| asked.get("tipo")) {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_str()?.trim_matches(is_space).to_ascii_lowercase().as_str() {
            "edit" => Some("edit"),
            "text" => Some("text"),
            _ => return None,
        },
    };
    if new_text.is_none() && new_type.is_none() {
        return None;
    }
    let session = Session::open(home)?;
    let rows = session.db.query("SELECT kind, meta FROM tasks WHERE id = ?", &[task.into()]).ok()?;
    let row = rows.first()?;
    if row.first()?.text() != "plan" {
        return None;
    }
    let mut meta = json::object(row.get(1)?)?;
    if json::is_set(meta.get("ejecutado")) || json::is_set(meta.get("step_results")) {
        return None;
    }
    let mut plan = meta.remove("plan")?;
    let plan_object = plan.as_object_mut()?;
    let mut found = None;
    for item in plan_object.get_mut("pasos")?.as_array_mut()? {
        let entry = item.as_object_mut()?;
        if same_step(entry.get("n"), step)? && json::is_set(entry.get("valido")) {
            found = Some(entry);
            break;
        }
    }
    let target = found?;
    if let Some(text) = new_text.as_ref() {
        target.insert("tarea".into(), Value::String(text.clone()));
    }
    if let Some(kind) = new_type {
        target.insert("tipo".into(), Value::String(kind.into()));
    }
    let step_text = target.get("tarea")?.clone();
    let step_type = target.get("tipo").cloned().unwrap_or(Value::Null);
    if let Some(steps) = plan_object.get_mut("steps").and_then(Value::as_array_mut) {
        for item in steps {
            let Some(entry) = item.as_object_mut() else {
                continue;
            };
            if same_step(entry.get("number"), step)? {
                if let Some(text) = new_text.as_ref() {
                    entry.insert("task".into(), Value::String(text.clone()));
                }
                if let Some(kind) = new_type {
                    entry.insert("type".into(), Value::String(kind.into()));
                }
            }
        }
    }
    send::store::add_to_meta(&session.db, task, "plan.edit", "plan", &plan).ok()?;
    Some(Response::json(200, &json!({"ok": true, "task": task, "step": step, "text": step_text, "type": step_type})))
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
