//! `POST /api/compaction`: user-approved chat compaction (`preview`, `generate`, `apply`, `restore`).

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_name;
use crate::compaction;
use crate::server::http::Response;
use crate::session::Session;

/// Handle `/api/compaction` requests natively where supported, returning `None` for the engine otherwise.
pub fn act(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let project = asked.get("project").and_then(Value::as_str).filter(|name| is_name(name))?;
    let chat = asked.get("session").and_then(Value::as_str).filter(|name| is_name(name))?;
    let session = Session::open(home)?;
    let action = asked.get("action").and_then(Value::as_str)?;
    match action {
        "apply" => {
            if asked.get("confirm") != Some(&Value::Bool(true)) {
                return Some(Response::error(400, session.texts.get("compact_confirm")));
            }
            match compaction::apply(&session, project, chat, asked.get("task").and_then(Value::as_str))? {
                Ok(()) => Some(Response::json(200, &json!({"applied": true}))),
                Err(why) => Some(Response::error(400, &why)),
            }
        }
        "restore" => {
            if asked.get("confirm") != Some(&Value::Bool(true)) {
                return Some(Response::error(400, session.texts.get("compact_confirm")));
            }
            compaction::restore(&session, project, chat)?;
            Some(Response::json(200, &json!({"restored": true})))
        }
        _ => None,
    }
}
