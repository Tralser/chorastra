//! `POST /api/compaction`: user-approved chat compaction (`preview`, `generate`, `apply`, `restore`).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_name;
use crate::compaction::{self, CompactionState};
use crate::compaction_run;
use crate::send::history::Budget;
use crate::server::http::Response;
use crate::session::Session;

/// Handle `/api/compaction` requests natively where supported, returning `None` for the engine otherwise.
pub fn act(home: &Path, body: &[u8], state: &CompactionState) -> Option<Response> {
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let session = match super::open_session(home) {
        Ok(session) => session,
        Err(err) => return err.into_response(),
    };
    let texts = session.texts;
    let project = asked.get("project").and_then(Value::as_str).unwrap_or("");
    let chat = asked.get("session").and_then(Value::as_str).unwrap_or("");
    if crate::chats::is_invalid_name(project) || crate::chats::is_invalid_name(chat) {
        return Some(Response::error(400, texts.get("cli_err_invalid_project_or_session")));
    }
    if !is_name(project) || !is_name(chat) {
        return None;
    }
    let action = asked.get("action").and_then(Value::as_str).unwrap_or("");
    if action == "preview" {
        let Some(budget) = resolve_budget(&asked, &session) else {
            return Some(Response::error(400, texts.get("compact_stale")));
        };
        let result = compaction::preview(state, &session, home, project, chat, budget)?;
        return Some(Response::json(200, &result));
    }
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return Some(Response::error(400, texts.get("compact_confirm")));
    }
    match action {
        "generate" => compaction_run::generate(state, &session, home, project, chat, asked.get("ticket").and_then(Value::as_str)),
        "apply" => match compaction::apply(&session, project, chat, asked.get("task").and_then(Value::as_str))? {
            Ok(()) => Some(Response::json(200, &json!({"applied": true}))),
            Err(why) => Some(Response::error(400, &why)),
        },
        "restore" => {
            compaction::restore(&session, project, chat)?;
            Some(Response::json(200, &json!({"restored": true})))
        }
        _ => Some(Response::error(400, texts.get("compact_stale"))),
    }
}

/// Match Python's `budget = body.get("budget") or cfg.get("session_budget", "normal")` against `layers.PRESUPUESTOS`.
fn resolve_budget(asked: &Map<String, Value>, session: &Session) -> Option<Budget> {
    let from_body = match asked.get("budget") {
        None | Some(Value::Null | Value::Bool(false)) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::Number(n)) if n.as_f64() == Some(0.0) => None,
        Some(Value::Array(a)) if a.is_empty() => None,
        Some(Value::Object(m)) if m.is_empty() => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => return None,
    };
    let name = match from_body {
        Some(name) => name,
        None => match session.settings.get("session_budget") {
            None => "normal",
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return None,
        },
    };
    Budget::exact(name)
}
