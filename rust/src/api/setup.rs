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
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    match asked.get("action")?.as_str()? {
        "local" => {
            let model = asked.get("model")?.as_str()?;
            let provider = save_local(home, model)?;
            Some(Response::json(200, &json!({"provider": provider})))
        }
        "orchestrator" => {
            let project = asked.get("project")?.as_str().filter(|name| chats::is_name(name))?;
            let name = asked.get("name")?.as_str()?;
            let session = Session::open(home)?;
            let status = inspect(&session, home, true)?;
            if !status["ready"].as_array()?.iter().any(|item| item.as_str() == Some(name)) {
                return None;
            }
            let providers = plans::providers(&session, home)?;
            let known: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
            Roles::change(home, project, Some(&[name]), None, &known)?.ok()?;
            let roles = Roles::of(home, project)?;
            Some(Response::json(200, &json!({"cadena": roles.chain, "ejecutores": roles.executors})))
        }
        "paid" => {
            let Value::Bool(enabled) = asked.get("enabled")? else { return None };
            save_paid(home, *enabled)?;
            Some(Response::json(200, &json!({"ok": true})))
        }
        "language" => {
            let lang = asked.get("language")?.as_str()?;
            save_language(home, lang)?;
            on_language();
            Some(Response::json(200, &json!({"ok": true})))
        }
        _ => None,
    }
}
