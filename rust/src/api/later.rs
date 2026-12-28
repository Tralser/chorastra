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
    let Value::Object(payload) = serde_json::from_slice(body).ok()? else {
        return None;
    };
    let action = payload.get("action")?.as_str()?;
    match action {
        "add" => add(&Session::open(home)?, home, &payload),
        "cancel" => cancel(&Session::open(home)?, &payload),
        "now" => send_now(&Session::open(home)?, home, &payload, sender),
        _ => None,
    }
}

fn add(session: &Session, home: &Path, payload: &Map<String, Value>) -> Option<Response> {
    let now = clock::now();
    let project = payload.get("project")?.as_str()?;
    let chat = payload.get("session")?.as_str()?;
    if !chats::is_name(project) || !chats::is_name(chat) {
        return None;
    }
    let body_value = payload.get("body")?;
    let message = body_value.as_object()?;
    let when = payload.get("when")?.as_object()?;
    let kind = payload.get("kind")?.as_str()?;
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
        _ => return None,
    };
    let seconds = due.as_f64()?;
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
    .ok()??;
    Some(Response::json(200, &json!({"id": identifier, "due_at": due})))
}

fn cancel(session: &Session, payload: &Map<String, Value>) -> Option<Response> {
    let identifier = payload.get("id")?.as_i64()?;
    let sql = "UPDATE scheduled SET state='cancelled', error=NULL WHERE id=? AND state IN ('waiting','failed')";
    let updated = send::store::change(&session.db, || {
        session.db.query(sql, &[Cell::Int(identifier)])?;
        session.db.changed()
    });
    (updated.ok()? == 1).then(|| Response::json(200, &json!({"ok": true})))
}

fn send_now(session: &Session, home: &Path, payload: &Map<String, Value>, sender: &LaterSender) -> Option<Response> {
    let identifier = payload.get("id")?.as_i64()?;
    let now = clock::now();
    let sql = "UPDATE scheduled SET state='waiting', error=NULL, provider=NULL, due_at=?, first_due_at=? \
               WHERE id=? AND state IN ('waiting','failed')";
    let updated = send::store::change(&session.db, || {
        session.db.query(sql, &[Cell::Real(now), Cell::Real(now), Cell::Int(identifier)])?;
        session.db.changed()
    });
    if updated.ok()? != 1 {
        return None;
    }
    sender.tick_now(home);
    Some(Response::json(200, &json!({"ok": true})))
}

fn validate_command(session: &Session, home: &Path, kind: &str, message: &Map<String, Value>) -> Option<()> {
    if kind == "ask" {
        requests::ask(home, message)?;
        return Some(());
    }
    if !matches!(kind, "plan" | "agent" | "duel") {
        return None;
    }
    let providers = plans::providers(session, home)?;
    let names: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
    commands::build(kind, message, &names, true, None)?;
    Some(())
}

/// When it goes out: at a time, or a little after the plan of a provider renews.
fn resolve_due<'a>(session: &Session, home: &Path, when: &'a Map<String, Value>, now: f64) -> Option<(Option<&'a str>, Value)> {
    if let Some(provider) = when.get("provider").filter(|value| !value.is_null()) {
        let provider = provider.as_str()?;
        let moment = renewal(session, home, provider, now)?;
        return Some((Some(provider), json!(moment + MARGIN_SECONDS)));
    }
    let at = when.get("at").filter(|at| at.is_number())?;
    let seconds = at.as_f64()?;
    (now - 60.0 <= seconds && seconds <= now + MAX_AHEAD_SECONDS).then(|| (None, at.clone()))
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
