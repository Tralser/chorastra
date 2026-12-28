//! The settings of a project, and the models chosen for it, as the window shows them and changes them.

use crate::chats;
use crate::db::Cell;
use crate::engine;
use crate::json::is_set;
use crate::permissions;
use crate::plan::roles::Roles;
use crate::plans::{self, Provider};
use crate::send::project::NOTES_BUDGET;
use crate::server::http::Response;
use crate::session::Session;
use crate::text::is_space;
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::path::Path;

const LATEST_TESTS_SQL: &str = "SELECT json_extract(meta, '$.pruebas') FROM tasks WHERE kind='agent' \
    AND COALESCE(json_extract(meta, '$.project'), json_extract(meta, '$.proyecto'), 'general')=? \
    AND json_type(meta, '$.pruebas')='object' ORDER BY updated_at DESC LIMIT 1";
const PREFERENCES_SQL: &str = "SELECT mode, selection FROM project_model_preferences WHERE project = ?";
const DELETE_PREFERENCE_SQL: &str = "DELETE FROM project_model_preferences WHERE project = ? AND mode = ?";
const SAVE_PREFERENCE_SQL: &str = "INSERT INTO project_model_preferences VALUES (?, ?, ?) \
    ON CONFLICT(project, mode) DO UPDATE SET selection = excluded.selection";

pub fn read(session: &Session, home: &Path, project: &str) -> super::ApiAnswer<Value> {
    if project.is_empty() {
        return Err(super::ApiErr::bad(session.texts, "err_project_needed", &[]));
    }
    if permissions::is_invalid_name(project) {
        let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(session.texts, "err_project", &[("name", &shown)]));
    }
    if permissions::name(project).is_none() {
        return Err(super::ApiErr::Defer);
    }
    let test_results = latest_tests(session, project).ok_or(super::ApiErr::Defer)?;
    let rules = permissions::of(&permissions::read_checked(home).map_err(super::ApiErr::from_stop)?, project);
    let modes: Vec<&str> = permissions::MODES.iter().map(|(_, stored)| *stored).collect();
    let roles = Roles::of_checked(home, project).map_err(super::ApiErr::from_stop)?;
    let providers = plans::providers_checked(session, home).map_err(super::ApiErr::from_stop)?;
    let mut provider_names: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
    provider_names.sort_unstable();
    let mut local_providers: Vec<&str> =
        providers.iter().filter(|provider| !provider.commercial).map(|provider| provider.name.as_str()).collect();
    local_providers.sort_unstable();
    let auxiliary = ["session_summarizer", "ficha_resumidor"]
        .into_iter()
        .find_map(|key| session.settings.get(key).filter(|value| is_set(Some(value))))
        .cloned()
        .unwrap_or_else(|| Value::String(String::new()));
    let budget = session.settings.get("session_budget").cloned().unwrap_or_else(|| Value::String("normal".to_owned()));
    let version = engine::version().ok_or(super::ApiErr::Defer)?;
    let preferences = model_preferences(session, project).ok_or(super::ApiErr::Defer)?;
    Ok(json!({
        "project": project,
        "test_results": test_results,
        "permisos": rules,
        "modos": modes,
        "orquestacion": {"cadena": roles.chain, "ejecutores": roles.executors},
        "proveedores": provider_names,
        "local_providers": local_providers,
        "auxiliary_model": auxiliary,
        "presupuesto": budget,
        "version": version,
        "model_preferences": preferences,
    }))
}

pub fn write(home: &Path, body: &[u8]) -> Option<Response> {
    let body: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let project = permissions::name(body.get("project")?.as_str()?)?;
    let has_permissions = ["modo", "umbral_tokens", "pruebas", "pruebas_timeout_s"].iter().any(|key| body.contains_key(*key));
    let has_orchestration = body.contains_key("cadena") || body.contains_key("ejecutores");
    let has_auxiliary = body.contains_key("auxiliary_model");
    if !has_permissions && !has_orchestration && !has_auxiliary {
        return None;
    }
    let session = Session::open(home)?;
    let providers = plans::providers(&session, home)?;
    engine::version()?;
    let permissions_update = if has_permissions { Some(prepare_permissions(home, project, &body)?) } else { None };
    let auxiliary_update =
        if let Some(value) = body.get("auxiliary_model") { Some(prepare_auxiliary(&session, home, &providers, value)?) } else { None };
    let chain = optional_names(body.get("cadena"))?;
    let executors = optional_names(body.get("ejecutores"))?;
    if !has_permissions {
        permissions::read(home)?;
    }
    if has_orchestration {
        let known: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
        Roles::change(home, project, chain.as_deref(), executors.as_deref(), &known)?.ok()?;
    } else {
        Roles::of(home, project)?;
    }
    if let Some((all, rules)) = permissions_update {
        permissions::save(home, all, project, &rules).ok()?;
    }
    if let Some(stored) = auxiliary_update {
        crate::commands::settings::save(&home.join("config.json"), stored)?;
        let refreshed = Session::open(home)?;
        return Some(Response::json(200, &read(&refreshed, home, project).ok()?));
    }
    Some(Response::json(200, &read(&session, home, project).ok()?))
}

/// How many characters the notes of a project may take in a question. None is the usual amount.
pub fn change_notes_budget(home: &Path, asked: &Map<String, Value>) -> Option<Response> {
    let project = asked.get("project").filter(|name| is_set(Some(name))).map_or(Some("general"), Value::as_str)?;
    let project = permissions::name(project.trim_matches(is_space))?;
    let budget = match asked.get("memory_budget") {
        None | Some(Value::Null) => None,
        Some(value) => Some(value.as_i64().filter(|budget| (300..=12_000).contains(budget))?),
    };
    let all = permissions::read(home)?;
    let mut rules = permissions::of(&all, project);
    match budget {
        Some(budget) => rules.insert("memory_budget".to_owned(), budget.into()),
        None => rules.shift_remove("memory_budget"),
    };
    permissions::save(home, all, project, &rules).ok()?;
    Some(Response::json(200, &json!({"ok": true, "project": project, "memory_budget": budget.unwrap_or(NOTES_BUDGET)})))
}

/// Any non-empty model name is left to the engine to verify against its live catalog.
pub fn prefer(home: &Path, body: &[u8]) -> Option<Response> {
    let body: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let selection = body.get("selection")?;
    let project = body.get("project")?.as_str()?;
    if !chats::is_name(project) {
        return None;
    }
    let mode = body.get("mode")?.as_str()?;
    if !matches!(mode, "chat" | "council" | "audit" | "plan" | "agente") {
        return None;
    }
    let session = Session::open(home)?;
    if selection.is_null() {
        session.db.query(DELETE_PREFERENCE_SQL, &[Cell::from(project), Cell::from(mode)]).ok()?;
        return Some(Response::json(200, &json!({"saved": true})));
    }
    let chosen = selection.as_object()?;
    if chosen.keys().any(|key| !matches!(key.as_str(), "providers" | "model" | "auditor" | "auditor_model")) {
        return None;
    }
    let registry = plans::providers(&session, home)?;
    let selected: Vec<&str> = chosen.get("providers")?.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?;
    let (minimum, maximum) = match mode {
        "council" => (2, 6),
        "plan" => (1, 6),
        "agente" => (1, 3),
        _ => (1, 1),
    };
    if !(minimum..=maximum).contains(&selected.len()) {
        return None;
    }
    let mut seen = HashSet::new();
    for name in &selected {
        let provider = registry.iter().find(|provider| provider.name == *name)?;
        if !seen.insert(*name) {
            return None;
        }
        if mode == "agente" && !matches!(*name, "agy" | "claude" | "codex") && provider.commercial {
            return None;
        }
    }
    let optional_text = |field: &str| match chosen.get(field) {
        None => Some(""),
        Some(value) => value.as_str(),
    };
    let model = optional_text("model")?;
    let auditor = optional_text("auditor")?;
    let auditor_model = optional_text("auditor_model")?;
    if !model.is_empty() || !auditor_model.is_empty() {
        return None;
    }
    if mode == "audit" {
        if !registry.iter().any(|provider| provider.name == auditor) || auditor == *selected.first()? {
            return None;
        }
    } else if !auditor.is_empty() {
        return None;
    }
    let encoded = crate::json::ascii_line(selection);
    session.db.query(SAVE_PREFERENCE_SQL, &[Cell::from(project), Cell::from(mode), Cell::Text(encoded)]).ok()?;
    Some(Response::json(200, &json!({"saved": true})))
}

fn latest_tests(session: &Session, project: &str) -> Option<Map<String, Value>> {
    let mut results = Map::new();
    let rows = session.db.query(LATEST_TESTS_SQL, &[Cell::from(project)]).ok()?;
    let Some(row) = rows.first() else { return Some(results) };
    for (scope, entry) in crate::json::object(row.first()?)? {
        if entry.is_object() && matches!(scope.as_str(), "copia" | "real") {
            results.insert(scope, json!({"rc": entry["rc"], "duration": entry["duracion"]}));
        }
    }
    Some(results)
}

fn model_preferences(session: &Session, project: &str) -> Option<Map<String, Value>> {
    let mut preferences = Map::new();
    for row in session.db.query(PREFERENCES_SQL, &[Cell::from(project)]).ok()? {
        let Cell::Text(mode) = row.first()? else { return None };
        let Cell::Text(selection) = row.get(1)? else { return None };
        preferences.insert(mode.clone(), serde_json::from_str(selection).ok()?);
    }
    Some(preferences)
}

/// Test commands are left to the engine, which holds their validation rules.
fn prepare_permissions(home: &Path, project: &str, body: &Map<String, Value>) -> Option<(Map<String, Value>, Map<String, Value>)> {
    if body.contains_key("pruebas") || body.contains_key("pruebas_timeout_s") {
        return None;
    }
    let all = permissions::read(home)?;
    let mut rules = permissions::of(&all, project);
    if let Some(value) = body.get("modo") {
        let mode = value.as_str()?;
        if !permissions::MODES.iter().any(|(_, stored)| *stored == mode) {
            return None;
        }
        rules.insert("modo".to_owned(), Value::String(mode.to_owned()));
    }
    if let Some(value) = body.get("umbral_tokens") {
        match value {
            Value::Null => {}
            Value::Number(number) if number.as_u64().is_some() => {}
            _ => return None,
        }
        rules.insert("umbral_tokens".to_owned(), value.clone());
    }
    Some((all, rules))
}

fn prepare_auxiliary(session: &Session, home: &Path, providers: &[Provider], raw: &Value) -> Option<Map<String, Value>> {
    let chosen = match raw {
        Value::Null => "",
        Value::String(text) => {
            let trimmed = text.trim_matches(is_space);
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
                ""
            } else {
                let provider = providers.iter().find(|provider| provider.name == trimmed)?;
                if provider.commercial {
                    return None;
                }
                trimmed
            }
        }
        _ => return None,
    };
    let path = home.join("config.json");
    let mut stored = if path.is_file() {
        serde_json::from_slice::<Map<String, Value>>(&std::fs::read(&path).ok()?).ok()?
    } else {
        session.settings.clone()
    };
    if chosen.is_empty() {
        stored.shift_remove("session_summarizer");
        stored.shift_remove("ficha_resumidor");
    } else {
        stored.insert("session_summarizer".to_owned(), Value::String(chosen.to_owned()));
        stored.shift_remove("ficha_resumidor");
    }
    Some(stored)
}

fn optional_names(value: Option<&Value>) -> Option<Option<Vec<&str>>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::Array(items)) => items.iter().map(Value::as_str).collect::<Option<Vec<_>>>().map(Some),
        _ => None,
    }
}
