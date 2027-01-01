//! The models that the user chose for each project and way of working.

use std::collections::HashSet;

use serde_json::Value;

use crate::chats::is_name;
use crate::db::{Cell, Db, Error};
use crate::json::ascii_line;
use crate::plans::Provider;

const FIELDS: [&str; 4] = ["providers", "model", "auditor", "auditor_model"];

/// Whether a choice can be kept: every provider and model exists, and there are as many as its mode needs.
pub fn is_valid(known: &[Provider], project: &str, mode: &str, choice: &Value) -> bool {
    check(known, project, mode, choice).is_some()
}

fn check(known: &[Provider], project: &str, mode: &str, choice: &Value) -> Option<()> {
    let holds = |sound: bool| sound.then_some(());
    let named = |name: &str| known.iter().find(|provider| provider.name == name);
    let count = match mode {
        "council" => 2..=6,
        "plan" => 1..=6,
        "agente" => 1..=3,
        "chat" | "audit" => 1..=1,
        _ => return None,
    };
    holds(is_name(project))?;
    if choice.is_null() {
        return Some(());
    }
    let choice = choice.as_object()?;
    holds(choice.keys().all(|field| FIELDS.contains(&field.as_str())))?;
    let names: Vec<&str> = choice.get("providers")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    holds(count.contains(&names.len()) && names.iter().collect::<HashSet<_>>().len() == names.len())?;
    let providers: Vec<&Provider> = names.iter().map(|name| named(name)).collect::<Option<_>>()?;
    holds(mode != "agente" || providers.iter().all(|one| !one.commercial || ["agy", "claude", "codex"].contains(&one.name.as_str())))?;
    let text = |field: &str| choice.get(field).map_or(Some(""), Value::as_str);
    let (model, auditor, auditor_model) = (text("model")?, text("auditor")?, text("auditor_model")?);
    let has = |provider: &Provider, model: &str| model.is_empty() || provider.models.iter().any(|one| one == model);
    holds(model.is_empty() || matches!(mode, "chat" | "audit" | "agente") && providers.len() == 1 && has(providers[0], model))?;
    if mode != "audit" {
        return holds(auditor.is_empty() && auditor_model.is_empty());
    }
    // The same provider may review its own answer only with another model.
    let is_other = auditor != names[0] || !model.is_empty() && !auditor_model.is_empty() && model != auditor_model;
    holds(has(named(auditor)?, auditor_model) && is_other)
}

/// Keep a choice that is valid, or forget the one there was.
pub fn save(db: &Db, project: &str, mode: &str, choice: &Value) -> Result<(), Error> {
    if choice.is_null() {
        db.query("DELETE FROM project_model_preferences WHERE project = ? AND mode = ?", &[project.into(), mode.into()])?;
        return Ok(());
    }
    let sql =
        "INSERT INTO project_model_preferences VALUES (?, ?, ?) ON CONFLICT(project, mode) DO UPDATE SET selection = excluded.selection";
    db.query(sql, &[project.into(), mode.into(), Cell::Text(ascii_line(choice))])?;
    Ok(())
}
