//! `POST /api/compaction`: user-approved chat compaction (`preview`, `generate`, `apply`, `restore`).

use std::path::Path;

use serde_json::{Map, Value, json};

use super::{ApiAnswer, ApiErr};
use crate::chats::is_name;
use crate::compaction::{self, CompactionState};
use crate::compaction_run;
use crate::outcome::OrUnexpected;
use crate::send::history::Budget;
use crate::session::Session;

pub fn act(home: &Path, asked: &Map<String, Value>, state: &CompactionState) -> ApiAnswer<Value> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    let project = asked.get("project").and_then(Value::as_str).unwrap_or("");
    let chat = asked.get("session").and_then(Value::as_str).unwrap_or("");
    if !is_name(project) || !is_name(chat) {
        return Err(ApiErr::bad(texts, "cli_err_invalid_project_or_session", &[]));
    }
    let action = asked.get("action").and_then(Value::as_str).unwrap_or("");
    if action == "preview" {
        let Some(budget) = resolve_budget(asked, &session) else {
            return Err(ApiErr::bad(texts, "compact_stale", &[]));
        };
        let result = compaction::preview(state, &session, home, project, chat, budget).or_unexpected()?;
        return Ok(result);
    }
    if asked.get("confirm") != Some(&Value::Bool(true)) {
        return Err(ApiErr::bad(texts, "compact_confirm", &[]));
    }
    match action {
        "generate" => compaction_run::generate(state, &session, home, project, chat, asked.get("ticket").and_then(Value::as_str)),
        "apply" => match compaction::apply(&session, project, chat, asked.get("task").and_then(Value::as_str)).or_unexpected()? {
            Ok(()) => Ok(json!({"applied": true})),
            Err(why) => Err(ApiErr::Http(400, why)),
        },
        "restore" => {
            compaction::restore(&session, project, chat).or_unexpected()?;
            Ok(json!({"restored": true}))
        }
        _ => Err(ApiErr::bad(texts, "compact_stale", &[])),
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
