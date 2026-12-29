//! `/api/provider-setup` (GET and POST): provider readiness and explicit local setup changes.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats;
use crate::commands::setup::{inspect, save_language, save_local, save_paid};
use crate::config;
use crate::plan::roles::Roles;
use crate::plans;
use crate::server::access::AccessCache;
use crate::server::http::Response;
use crate::session::Session;

/// GET `/api/provider-setup`: live readiness of clients and local servers, plus active language.
pub fn read(session: &Session, home: &Path, access: &AccessCache) -> Option<Value> {
    let mut data = inspect(session, home, true)?;
    if let Some(clients) = data.get("clients").and_then(Value::as_array) {
        for entry in clients {
            if let (Some(name), Some(status)) = (entry.get("name").and_then(Value::as_str), entry.get("status").and_then(Value::as_str)) {
                access.remember_status(name, status);
            }
        }
    }
    data.as_object_mut()?.insert("language".into(), config::language(home).into());
    Some(data)
}

/// POST `/api/provider-setup`: apply one explicit setup action (`local`, `orchestrator`, `paid`, `language`).
pub fn act(home: &Path, body: &[u8], on_language: impl FnOnce()) -> Option<Response> {
    super::to_response(act_inner(home, body, on_language))
}

fn act_inner(home: &Path, body: &[u8], on_language: impl FnOnce()) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(config::language(home));
    let asked: Map<String, Value> = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    match asked.get("action").and_then(Value::as_str) {
        Some("local") => {
            let model = asked.get("model").and_then(Value::as_str).unwrap_or("");
            if model.trim().is_empty() {
                return Err(super::ApiErr::bad(texts, "err_setup_model", &[]));
            }
            let Some(provider) = save_local(home, model) else {
                // Distinguish unreachable Ollama from model-not-listed: defer when Ollama cannot be reached so Python formats `err_ollama_list`.
                let ollama = &crate::setup::ENGINES[0];
                if crate::setup::served(ollama.url, ollama.style, std::time::Duration::from_secs(1), &|_| false).is_none() {
                    return Err(super::ApiErr::Defer);
                }
                return Err(super::ApiErr::bad(texts, "err_setup_model", &[]));
            };
            Ok(json!({"provider": provider}))
        }
        Some("orchestrator") => {
            let project = asked.get("project").and_then(Value::as_str).unwrap_or("");
            let name = asked.get("name").and_then(Value::as_str).unwrap_or("");
            let session = super::open_session(home)?;
            let status = inspect(&session, home, true).ok_or(super::ApiErr::Defer)?;
            let ready = status["ready"].as_array().ok_or(super::ApiErr::Defer)?;
            if !ready.iter().any(|item| item.as_str() == Some(name)) {
                return Err(super::ApiErr::bad(texts, "err_setup_orchestrator", &[]));
            }
            if chats::is_invalid_name(project) {
                let shown = crate::outcome::py_repr_str(project).ok_or(super::ApiErr::Defer)?;
                return Err(super::ApiErr::bad(texts, "err_project", &[("name", &shown)]));
            }
            if !chats::is_name(project) {
                return Err(super::ApiErr::Defer);
            }
            let providers = plans::providers_checked(&session, home).map_err(super::ApiErr::from_stop)?;
            let known: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
            Roles::change_checked(home, project, Some(&[name]), None, &known)
                .map_err(super::ApiErr::from_stop)?
                .map_err(|e| super::ApiErr::unexpected(texts, e))?;
            let roles = Roles::of_checked(home, project).map_err(super::ApiErr::from_stop)?;
            Ok(json!({"cadena": roles.chain, "ejecutores": roles.executors}))
        }
        Some("paid") => {
            let Some(Value::Bool(enabled)) = asked.get("enabled") else {
                return Err(super::ApiErr::bad(texts, "err_setup_paid", &[]));
            };
            config::checked(home).map_err(super::ApiErr::from_stop)?;
            save_paid(home, *enabled).ok_or(super::ApiErr::Defer)?;
            Ok(json!({"ok": true}))
        }
        Some("language") => {
            let Some(lang) = asked.get("language").and_then(Value::as_str).filter(|l| matches!(*l, "en" | "es")) else {
                return Err(super::ApiErr::bad(texts, "err_setup_language", &[]));
            };
            config::checked(home).map_err(super::ApiErr::from_stop)?;
            save_language(home, lang).ok_or(super::ApiErr::Defer)?;
            on_language();
            Ok(json!({"ok": true}))
        }
        _ => Err(super::ApiErr::bad(texts, "err_setup_action", &[])),
    }
}
