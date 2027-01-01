//! `/api/provider-setup` (GET and POST): provider readiness and explicit local setup changes.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats;
use crate::commands::setup::{inspect, save_language, save_links, save_local, save_paid};
use crate::config;
use crate::outcome::OrUnexpected;
use crate::plan::roles::Roles;
use crate::plans;
use crate::server::access::AccessCache;
use crate::session::Session;
use crate::setup::{OLLAMA, PATIENCE, served_result};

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

/// POST `/api/provider-setup`: apply one explicit setup action (`local`, `orchestrator`, `paid`, `links`, `language`).
pub fn act(home: &Path, asked: &Map<String, Value>, on_language: impl FnOnce()) -> super::ApiAnswer<Value> {
    let texts = crate::messages::Texts::of(config::language(home));
    match asked.get("action").and_then(Value::as_str) {
        Some("local") => {
            let model = asked.get("model").and_then(Value::as_str).unwrap_or("");
            if model.trim().is_empty() {
                return Err(super::ApiErr::bad(texts, "err_setup_model", &[]));
            }
            let Some(provider) = save_local(home, model) else {
                return Err(match served_result(OLLAMA.url, OLLAMA.style, PATIENCE, &|_| false) {
                    Ok(_) => super::ApiErr::bad(texts, "err_setup_model", &[]),
                    Err(detail) => super::ApiErr::bad(texts, "err_ollama_list", &[("detail", &detail)]),
                });
            };
            Ok(json!({"provider": provider}))
        }
        Some("orchestrator") => {
            let project = asked.get("project").and_then(Value::as_str).unwrap_or("");
            let name = asked.get("name").and_then(Value::as_str).unwrap_or("");
            let session = super::open_session(home)?;
            let status = inspect(&session, home, true).or_unexpected()?;
            let ready = status["ready"].as_array().or_unexpected()?;
            if !ready.iter().any(|item| item.as_str() == Some(name)) {
                return Err(super::ApiErr::bad(texts, "err_setup_orchestrator", &[]));
            }
            chats::check_name(home, project, "err_project")?;
            let providers = plans::providers_checked(&session, home)?;
            let known: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
            Roles::change_checked(home, project, Some(&[name]), None, &known)?.map_err(|e| super::ApiErr::unexpected(texts, e))?;
            let roles = Roles::of_checked(home, project)?;
            Ok(json!({"cadena": roles.chain, "ejecutores": roles.executors}))
        }
        Some("paid") => {
            let Some(Value::Bool(enabled)) = asked.get("enabled") else {
                return Err(super::ApiErr::bad(texts, "err_setup_paid", &[]));
            };
            config::checked(home)?;
            save_paid(home, *enabled).or_unexpected()?;
            Ok(json!({"ok": true}))
        }
        Some("links") => {
            let enabled = asked.get("enabled").and_then(Value::as_bool);
            let enabled = enabled.ok_or_else(|| super::ApiErr::bad(texts, "err_setup_action", &[]))?;
            config::checked(home)?;
            save_links(home, enabled).or_unexpected()?;
            Ok(json!({"ok": true}))
        }
        Some("language") => {
            let Some(lang) = asked.get("language").and_then(Value::as_str).filter(|l| matches!(*l, "en" | "es")) else {
                return Err(super::ApiErr::bad(texts, "err_setup_language", &[]));
            };
            config::checked(home)?;
            save_language(home, lang).or_unexpected()?;
            on_language();
            Ok(json!({"ok": true}))
        }
        _ => Err(super::ApiErr::bad(texts, "err_setup_action", &[])),
    }
}
