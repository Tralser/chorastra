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
    super::to_response(write_inner(home, body))
}

fn write_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let body: Map<String, Value> = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let session = super::open_session(home)?;
    let texts = session.texts;
    let project = match body.get("project").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => s,
        _ => return Err(super::ApiErr::bad(texts, "err_project_needed", &[])),
    };
    let has_permissions = ["modo", "umbral_tokens", "pruebas", "pruebas_timeout_s"].iter().any(|key| body.contains_key(*key));
    let has_orchestration = body.contains_key("cadena") || body.contains_key("ejecutores");
    let has_auxiliary = body.contains_key("auxiliary_model");
    let providers = plans::providers_checked(&session, home).map_err(super::ApiErr::from_stop)?;
    if has_permissions {
        if permissions::is_invalid_name(project) {
            let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
            return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
        }
        let valid = permissions::name(project).ok_or(super::ApiErr::Defer)?;
        let (all, rules) = prepare_permissions(home, valid, &body, texts)?;
        permissions::save(home, all, valid, &rules).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    if has_orchestration {
        let chain = optional_names(body.get("cadena"), "cadena", texts)?;
        let executors = optional_names(body.get("ejecutores"), "ejecutores", texts)?;
        let known: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
        Roles::change_checked(home, project, chain.as_deref(), executors.as_deref(), &known)
            .map_err(super::ApiErr::from_stop)?
            .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    if has_auxiliary {
        let stored = prepare_auxiliary(&session, home, &providers, &body["auxiliary_model"], texts)?;
        crate::commands::settings::save(&home.join("config.json"), stored).ok_or(super::ApiErr::Defer)?;
    }
    if !has_permissions && !has_orchestration && !has_auxiliary {
        return Err(super::ApiErr::bad(texts, "err_nothing", &[]));
    }
    if has_auxiliary {
        let refreshed = super::open_session(home)?;
        return read(&refreshed, home, project);
    }
    read(&session, home, project)
}

/// How many characters the notes of a project may take in a question. None is the usual amount.
pub fn change_notes_budget(home: &Path, asked: &Map<String, Value>) -> Option<Response> {
    super::to_response(change_notes_budget_inner(home, asked))
}

fn change_notes_budget_inner(home: &Path, asked: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(crate::config::language(home));
    let raw_proj = match asked.get("project") {
        None | Some(Value::Null) => "general",
        Some(Value::String(s)) if s.is_empty() => "general",
        Some(Value::String(s)) => s.trim_matches(is_space),
        Some(_) => return Err(super::ApiErr::Defer),
    };
    let budget = match asked.get("memory_budget") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_i64().filter(|budget| (300..=12_000).contains(budget)) {
            Some(budget) => Some(budget),
            None => return Err(super::ApiErr::bad(texts, "err_memory_budget_range", &[])),
        },
    };
    if permissions::is_invalid_name(raw_proj) {
        let shown = crate::outcome::py_repr_str(raw_proj).ok_or(super::ApiErr::Defer)?;
        return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    let project = permissions::name(raw_proj).ok_or(super::ApiErr::Defer)?;
    let all = permissions::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let mut rules = permissions::of(&all, project);
    match budget {
        Some(budget) => rules.insert("memory_budget".to_owned(), budget.into()),
        None => rules.shift_remove("memory_budget"),
    };
    permissions::save(home, all, project, &rules).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    Ok(json!({"ok": true, "project": project, "memory_budget": budget.unwrap_or(NOTES_BUDGET)}))
}

/// Any non-empty model name is left to the engine to verify against its live catalog.
pub fn prefer(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(prefer_inner(home, body))
}

fn prefer_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let body: Map<String, Value> = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let session = super::open_session(home)?;
    let texts = session.texts;
    let invalid = || super::ApiErr::bad(texts, "model_pref_invalid", &[]);
    let Some(selection) = body.get("selection") else {
        return Err(invalid());
    };
    let project = body.get("project").and_then(Value::as_str).unwrap_or("");
    if chats::is_invalid_name(project) {
        return Err(invalid());
    }
    if !chats::is_name(project) {
        return Err(super::ApiErr::Defer);
    }
    let Some(mode) = body.get("mode").and_then(Value::as_str).filter(|m| matches!(*m, "chat" | "council" | "audit" | "plan" | "agente"))
    else {
        return Err(invalid());
    };
    if selection.is_null() {
        session
            .db
            .query(DELETE_PREFERENCE_SQL, &[Cell::from(project), Cell::from(mode)])
            .map_err(|e| super::ApiErr::unexpected(texts, e))?;
        return Ok(json!({"saved": true}));
    }
    let Some(chosen) = selection.as_object() else {
        return Err(invalid());
    };
    if chosen.keys().any(|key| !matches!(key.as_str(), "providers" | "model" | "auditor" | "auditor_model")) {
        return Err(invalid());
    }
    let registry = plans::providers_checked(&session, home).map_err(super::ApiErr::from_stop)?;
    let Some(selected) =
        chosen.get("providers").and_then(Value::as_array).and_then(|arr| arr.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
    else {
        return Err(invalid());
    };
    let (minimum, maximum) = match mode {
        "council" => (2, 6),
        "plan" => (1, 6),
        "agente" => (1, 3),
        _ => (1, 1),
    };
    if !(minimum..=maximum).contains(&selected.len()) {
        return Err(invalid());
    }
    let mut seen = HashSet::new();
    for name in &selected {
        let Some(provider) = registry.iter().find(|provider| provider.name == *name) else {
            return Err(invalid());
        };
        if !seen.insert(*name) {
            return Err(invalid());
        }
        if mode == "agente" && !matches!(*name, "agy" | "claude" | "codex") && provider.commercial {
            return Err(invalid());
        }
    }
    let optional_text = |field: &str| match chosen.get(field) {
        None => Ok(""),
        Some(Value::String(s)) => Ok(s.as_str()),
        Some(_) => Err(invalid()),
    };
    let model = optional_text("model")?;
    let auditor = optional_text("auditor")?;
    let auditor_model = optional_text("auditor_model")?;
    if !model.is_empty() || !auditor_model.is_empty() {
        return Err(super::ApiErr::Defer);
    }
    if mode == "audit" {
        if !registry.iter().any(|provider| provider.name == auditor) || auditor == *selected.first().ok_or_else(invalid)? {
            return Err(invalid());
        }
    } else if !auditor.is_empty() {
        return Err(invalid());
    }
    let encoded = crate::json::ascii_line(selection);
    session
        .db
        .query(SAVE_PREFERENCE_SQL, &[Cell::from(project), Cell::from(mode), Cell::Text(encoded)])
        .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    Ok(json!({"saved": true}))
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

fn prepare_permissions(
    home: &Path,
    project: &str,
    body: &Map<String, Value>,
    texts: &crate::messages::Texts,
) -> super::ApiAnswer<(Map<String, Value>, Map<String, Value>)> {
    let all = permissions::read_checked(home).map_err(super::ApiErr::from_stop)?;
    let mut rules = permissions::of(&all, project);
    if let Some(value) = body.get("modo") {
        let Some(mode) = value.as_str().filter(|m| permissions::MODES.iter().any(|(_, stored)| stored == m)) else {
            let shown = super::py_repr_value(value).ok_or(super::ApiErr::Defer)?;
            return Err(super::ApiErr::bad(texts, "err_mode", &[("mode", &shown)]));
        };
        rules.insert("modo".to_owned(), Value::String(mode.to_owned()));
    }
    if let Some(value) = body.get("umbral_tokens") {
        match value {
            Value::Null => {}
            Value::Number(number) if number.as_u64().is_some() => {}
            _ => {
                let shown = super::py_repr_value(value).ok_or(super::ApiErr::Defer)?;
                return Err(super::ApiErr::bad(texts, "err_threshold", &[("value", &shown)]));
            }
        }
        rules.insert("umbral_tokens".to_owned(), value.clone());
    }
    if body.contains_key("pruebas") || body.contains_key("pruebas_timeout_s") {
        let argv = body.get("pruebas").or_else(|| rules.get("pruebas")).cloned().unwrap_or(Value::Null);
        let timeout = body.get("pruebas_timeout_s").or_else(|| rules.get("pruebas_timeout_s")).cloned().unwrap_or_else(|| json!(600));
        validate_tests(&argv, &timeout, texts)?;
        rules.insert("pruebas".to_owned(), argv);
        rules.insert("pruebas_timeout_s".to_owned(), timeout);
    }
    Ok((all, rules))
}

fn validate_tests(argv: &Value, timeout: &Value, texts: &crate::messages::Texts) -> super::ApiAnswer<()> {
    match argv {
        Value::Null => {}
        Value::Array(items)
            if (1..=64).contains(&items.len())
                && items.iter().all(|x| x.as_str().is_some_and(|s| !s.contains('\0') && crate::text::length(s) <= 2_000))
                && items.first().and_then(Value::as_str).is_some_and(|s| !s.trim_matches(is_space).is_empty()) => {}
        _ => return Err(super::ApiErr::bad(texts, "err_tests_argv", &[])),
    }
    if timeout.as_i64().is_none_or(|n| !(1..=3600).contains(&n)) {
        return Err(super::ApiErr::bad(texts, "err_tests_timeout", &[]));
    }
    Ok(())
}

fn prepare_auxiliary(
    session: &Session,
    home: &Path,
    providers: &[Provider],
    raw: &Value,
    texts: &crate::messages::Texts,
) -> super::ApiAnswer<Map<String, Value>> {
    let owned = match raw {
        Value::Null => String::new(),
        Value::String(text) => text.trim_matches(is_space).to_owned(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Number(n) => n.as_i64().map(|v| v.to_string()).or_else(|| n.as_u64().map(|v| v.to_string())).ok_or(super::ApiErr::Defer)?,
        _ => return Err(super::ApiErr::Defer),
    };
    let chosen = if owned.is_empty() || owned.eq_ignore_ascii_case("none") {
        ""
    } else {
        let Some(provider) = providers.iter().find(|provider| provider.name == owned) else {
            return Err(super::ApiErr::bad(texts, "aux_err_unknown", &[("name", &owned)]));
        };
        if provider.commercial {
            return Err(super::ApiErr::bad(texts, "aux_err_commercial", &[("name", &owned)]));
        }
        owned.as_str()
    };
    let path = home.join("config.json");
    let mut stored = if path.is_file() {
        let raw_cfg = std::fs::read(&path).map_err(|e| super::ApiErr::unexpected(texts, e))?;
        serde_json::from_slice::<Map<String, Value>>(&raw_cfg).ok().ok_or(super::ApiErr::Defer)?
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
    Ok(stored)
}

fn optional_names<'a>(value: Option<&'a Value>, field: &str, texts: &crate::messages::Texts) -> super::ApiAnswer<Option<Vec<&'a str>>> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(name) = item.as_str() else {
                    let shown = super::py_repr_value(item).ok_or(super::ApiErr::Defer)?;
                    return Err(super::ApiErr::bad(texts, "err_names_invalid", &[("field", field), ("name", &shown)]));
                };
                out.push(name);
            }
            Ok(Some(out))
        }
        _ => Err(super::ApiErr::bad(texts, "err_names_list", &[("field", field)])),
    }
}
