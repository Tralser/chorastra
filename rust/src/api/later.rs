//! Messages scheduled for later: add, cancel, and send immediately.

use std::path::Path;

use serde_json::{Map, Value, json};

use super::{commands, requests};
use crate::db::Cell;
use crate::json::{is_set, line};
use crate::server::http::Response;
use crate::server::later::LaterSender;
use crate::session::Session;
use crate::{chats, clock, plans, send};

const MAX_WAITING: i64 = 20;
const MAX_AHEAD_SECONDS: f64 = 14.0 * 86_400.0;
const MARGIN_SECONDS: f64 = 60.0;

pub fn act(home: &Path, body: &[u8], sender: &LaterSender) -> Option<Response> {
    super::to_response(act_inner(home, body, sender))
}

fn act_inner(home: &Path, body: &[u8], sender: &LaterSender) -> super::ApiAnswer<Value> {
    let Value::Object(payload) = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)? else {
        return Err(super::ApiErr::Defer);
    };
    let session = super::open_session(home)?;
    match payload.get("action").and_then(Value::as_str) {
        Some("add") => add(&session, home, &payload),
        Some("cancel") => cancel(&session, &payload),
        Some("now") => send_now(&session, home, &payload, sender),
        _ => Err(super::ApiErr::bad(session.texts, "later_err_action", &[])),
    }
}

fn add(session: &Session, home: &Path, payload: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let texts = session.texts;
    let now = clock::now();
    let project = payload.get("project").and_then(Value::as_str);
    let chat = payload.get("session").and_then(Value::as_str);
    match (project, chat) {
        (Some(p), Some(c)) if chats::is_name(p) && chats::is_name(c) => {}
        (Some(p), Some(c)) if !chats::is_invalid_name(p) && !chats::is_invalid_name(c) => return Err(super::ApiErr::Defer),
        _ => return Err(super::ApiErr::bad(texts, "cli_err_invalid_project_or_session", &[])),
    }
    let (project, chat) = (project.unwrap_or_default(), chat.unwrap_or_default());
    let Some(body_value) = payload.get("body") else {
        return Err(super::ApiErr::bad(texts, "err_expect_object", &[]));
    };
    let (Some(message), Some(when)) = (body_value.as_object(), payload.get("when").and_then(Value::as_object)) else {
        return Err(super::ApiErr::bad(texts, "err_expect_object", &[]));
    };
    let kind = payload.get("kind").and_then(Value::as_str).unwrap_or("");
    validate_command(session, home, kind, message)?;
    let (provider, due) = resolve_due(session, home, when, now)?;
    let field = match kind {
        "ask" => "prompt",
        "plan" => "objetivo",
        "duel" => "task",
        _ => "tarea_txt",
    };
    let objective = match message.get(field) {
        Some(Value::String(text)) => text.as_str(),
        other if !is_set(other) => "",
        _ => return Err(super::ApiErr::Defer),
    };
    let seconds = due.as_f64().ok_or(super::ApiErr::Defer)?;
    let due_cell = || due.as_i64().map_or(Cell::Real(seconds), Cell::Int);
    let identifier = send::store::change(&session.db, || {
        let rows = session.db.query("SELECT count(*) FROM scheduled WHERE state='waiting'", &[])?;
        if rows.first().is_none_or(|row| row[0].int() >= MAX_WAITING) {
            return Ok(None);
        }
        session.db.query(
            "INSERT INTO scheduled(project, session, kind, body, objective, provider, due_at, first_due_at, created_at) \
             VALUES(?,?,?,?,?,?,?,?,?)",
            &[
                Cell::from(project),
                Cell::from(chat),
                Cell::from(kind),
                Cell::Text(line(body_value)),
                Cell::from(objective),
                provider.map_or(Cell::Null, Cell::from),
                due_cell(),
                due_cell(),
                Cell::Real(now),
            ],
        )?;
        let rows = session.db.query("SELECT last_insert_rowid()", &[])?;
        Ok(rows.first().map(|row| row[0].int()))
    })
    .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    let Some(identifier) = identifier else {
        return Err(super::ApiErr::bad(texts, "later_err_full", &[("limit", &MAX_WAITING.to_string())]));
    };
    Ok(json!({"id": identifier, "due_at": due}))
}

fn cancel(session: &Session, payload: &Map<String, Value>) -> super::ApiAnswer<Value> {
    let texts = session.texts;
    let Some(identifier) = payload.get("id").and_then(Value::as_i64) else {
        return Err(super::ApiErr::bad(texts, "later_err_action", &[]));
    };
    let sql = "UPDATE scheduled SET state='cancelled', error=NULL WHERE id=? AND state IN ('waiting','failed')";
    let updated = send::store::change(&session.db, || {
        session.db.query(sql, &[Cell::Int(identifier)])?;
        session.db.changed()
    })
    .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    if updated != 1 {
        return Err(super::ApiErr::not_found(texts, "later_err_gone", &[]));
    }
    Ok(json!({"ok": true}))
}

fn send_now(session: &Session, home: &Path, payload: &Map<String, Value>, sender: &LaterSender) -> super::ApiAnswer<Value> {
    let texts = session.texts;
    let Some(identifier) = payload.get("id").and_then(Value::as_i64) else {
        return Err(super::ApiErr::bad(texts, "later_err_action", &[]));
    };
    let now = clock::now();
    let sql = "UPDATE scheduled SET state='waiting', error=NULL, provider=NULL, due_at=?, first_due_at=? \
               WHERE id=? AND state IN ('waiting','failed')";
    let updated = send::store::change(&session.db, || {
        session.db.query(sql, &[Cell::Real(now), Cell::Real(now), Cell::Int(identifier)])?;
        session.db.changed()
    })
    .map_err(|e| super::ApiErr::unexpected(texts, e))?;
    if updated != 1 {
        return Err(super::ApiErr::not_found(texts, "later_err_gone", &[]));
    }
    sender.tick_now(home);
    Ok(json!({"ok": true}))
}

fn validate_command(session: &Session, home: &Path, kind: &str, message: &Map<String, Value>) -> super::ApiAnswer<()> {
    if kind == "ask" {
        requests::ask(home, message)?;
        return Ok(());
    }
    if !matches!(kind, "plan" | "agent" | "duel") {
        return Err(super::ApiErr::bad(session.texts, "later_err_kind", &[]));
    }
    let providers = plans::providers_checked(session, home).map_err(super::ApiErr::from_stop)?;
    let names: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
    commands::build_checked(kind, message, &names, true, None, session.texts)?;
    Ok(())
}

/// When it goes out: at a time, or a little after the plan of a provider renews.
fn resolve_due<'a>(session: &Session, home: &Path, when: &'a Map<String, Value>, now: f64) -> super::ApiAnswer<(Option<&'a str>, Value)> {
    let texts = session.texts;
    if let Some(provider) = when.get("provider").filter(|value| !value.is_null()) {
        let Some(provider) = provider.as_str() else {
            return Err(super::ApiErr::bad(texts, "later_err_no_renewal", &[]));
        };
        let Some(moment) = renewal(session, home, provider, now) else {
            return Err(super::ApiErr::bad(texts, "later_err_no_renewal", &[]));
        };
        return Ok((Some(provider), json!(moment + MARGIN_SECONDS)));
    }
    let Some(at) = when.get("at").filter(|at| at.is_number()) else {
        return Err(super::ApiErr::bad(texts, "later_err_time", &[]));
    };
    let Some(seconds) = at.as_f64().filter(|&s| now - 60.0 <= s && s <= now + MAX_AHEAD_SECONDS) else {
        return Err(super::ApiErr::bad(texts, "later_err_time", &[]));
    };
    let _ = seconds;
    Ok((None, at.clone()))
}

/// When a paid provider can answer again, or its nearest renewal when it already can.
pub(crate) fn renewal(session: &Session, home: &Path, name: &str, now: f64) -> Option<f64> {
    let providers = plans::providers(session, home)?;
    let provider = providers.iter().find(|provider| provider.name == name)?;
    if !provider.commercial {
        return None;
    }
    let reserve = session.reserve()?;
    let since = plans::account(&session.db, &provider.account)?.map_or(0.0, |account| account.2);
    let plan = plans::plan(&session.db, provider, since, now)?;
    let mut latest_spent: Option<f64> = None;
    let mut earliest: Option<f64> = None;
    for window in &plan.windows {
        let object = window.as_object()?;
        let resets_at = match object.get("resets_at")? {
            Value::Null => continue,
            Value::String(text) if text.is_empty() => continue,
            Value::String(text) => text.as_str(),
            _ => return None,
        };
        let moment = clock::moment(resets_at)?;
        if moment == 0.0 {
            continue;
        }
        let remaining = object.get("remaining")?.as_f64()?;
        earliest = Some(earliest.map_or(moment, |current| current.min(moment)));
        if remaining <= reserve {
            latest_spent = Some(latest_spent.map_or(moment, |current| current.max(moment)));
        }
    }
    latest_spent.or(earliest)
}
