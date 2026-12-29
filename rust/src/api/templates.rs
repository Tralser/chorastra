//! Project prompt templates, as the window lists and manages them.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_name;
use crate::server::http::Response;
use crate::session::Session;
use crate::templates::{self, BODY_MAX, fields, key};
use crate::text::{is_blank, is_space, length};

pub fn list(session: &Session, project: &str) -> super::ApiAnswer<Value> {
    if crate::chats::is_invalid_name(project) {
        return Err(super::ApiErr::bad(session.texts, "template_invalid_project", &[]));
    }
    if !is_name(project) {
        return Err(super::ApiErr::Defer);
    }
    let sql = "SELECT name, body FROM project_templates WHERE project = ? ORDER BY name_key";
    let rows = session.db.query(sql, &[project.into()]).map_err(|e| super::ApiErr::unexpected(session.texts, e))?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        let (name, body) = (row.first().ok_or(super::ApiErr::Defer)?.text(), row.get(1).ok_or(super::ApiErr::Defer)?.text());
        entries.push(json!({"fields": fields(body), "name": name, "body": body}));
    }
    Ok(Value::Array(entries))
}

/// Save, remove or expand one template of a project.
pub fn act(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(act_inner(home, body))
}

fn act_inner(home: &Path, body: &[u8]) -> super::ApiAnswer<Value> {
    let asked: Value = serde_json::from_slice(body).ok().ok_or(super::ApiErr::Defer)?;
    let session = super::open_session(home)?;
    let texts = session.texts;
    let action = asked.get("action").and_then(Value::as_str).unwrap_or("");
    if !matches!(action, "save" | "remove" | "expand") {
        return Err(super::ApiErr::bad(texts, "template_invalid_action", &[]));
    }
    let project = asked.get("project").and_then(Value::as_str).unwrap_or("");
    if crate::chats::is_invalid_name(project) {
        return Err(super::ApiErr::bad(texts, "template_invalid_project", &[]));
    }
    if !is_name(project) {
        return Err(super::ApiErr::Defer);
    }
    let raw_name = asked.get("name").and_then(Value::as_str).unwrap_or("");
    let Some(name_key) = key_checked(raw_name, texts)? else {
        return Err(super::ApiErr::Defer);
    };
    let name = raw_name.trim_matches(is_space);
    match action {
        "save" => save(&session, &asked, project, name, &name_key),
        "remove" => remove(&session, project, name, &name_key),
        "expand" => expand(&session, &asked, project, raw_name),
        _ => Err(super::ApiErr::bad(texts, "template_invalid_action", &[])),
    }
}

fn key_checked(raw: &str, texts: &crate::messages::Texts) -> super::ApiAnswer<Option<String>> {
    let clean = raw.trim_matches(is_space);
    if clean.is_empty() || length(clean) > 80 || raw.chars().any(char::is_control) {
        return Err(super::ApiErr::bad(texts, "template_invalid_name", &[("limit", "80")]));
    }
    Ok(key(raw))
}

fn save(session: &Session, asked: &Value, project: &str, name: &str, name_key: &str) -> super::ApiAnswer<Value> {
    let (db, texts) = (&session.db, session.texts);
    let Some(body) = asked.get("body").and_then(Value::as_str) else {
        return Err(super::ApiErr::bad(texts, "template_invalid_body", &[("limit", &BODY_MAX.to_string())]));
    };
    if is_blank(body) || length(body) > BODY_MAX || body.contains('\0') {
        return Err(super::ApiErr::bad(texts, "template_invalid_body", &[("limit", &BODY_MAX.to_string())]));
    }
    let old_key = match asked.get("original") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(key_checked(s, texts)?.ok_or(super::ApiErr::Defer)?),
        Some(_) => return Err(super::ApiErr::bad(texts, "template_invalid_name", &[("limit", "80")])),
    };
    if let Some(old_key) = old_key {
        let orig_name = asked.get("original").and_then(Value::as_str).unwrap_or("").trim_matches(is_space);
        if old_key != name_key {
            let clash = db
                .query("SELECT name FROM project_templates WHERE project = ? AND name_key = ?", &[project.into(), name_key.into()])
                .map_err(|e| super::ApiErr::unexpected(texts, e))?;
            if let Some(existing) = clash.first() {
                return Err(super::ApiErr::bad(texts, "template_duplicate", &[("name", existing[0].text())]));
            }
        }
        let sql = "UPDATE project_templates SET name_key = ?, name = ?, body = ? WHERE project = ? AND name_key = ?";
        let cells = [name_key.into(), name.into(), body.into(), project.into(), old_key.as_str().into()];
        db.query(sql, &cells).map_err(|e| super::ApiErr::unexpected(texts, e))?;
        if db.changed().map_err(|e| super::ApiErr::unexpected(texts, e))? == 0 {
            return Err(super::ApiErr::bad(texts, "template_not_found", &[("name", orig_name)]));
        }
    } else {
        let clash = db
            .query("SELECT name FROM project_templates WHERE project = ? AND name_key = ?", &[project.into(), name_key.into()])
            .map_err(|e| super::ApiErr::unexpected(texts, e))?;
        if let Some(existing) = clash.first() {
            return Err(super::ApiErr::bad(texts, "template_duplicate", &[("name", existing[0].text())]));
        }
        let cells = [project.into(), name_key.into(), name.into(), body.into()];
        db.query("INSERT INTO project_templates VALUES (?, ?, ?, ?)", &cells).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    }
    Ok(json!({"name": name, "body": body}))
}

fn remove(session: &Session, project: &str, name: &str, name_key: &str) -> super::ApiAnswer<Value> {
    let (db, texts) = (&session.db, session.texts);
    let sql = "DELETE FROM project_templates WHERE project = ? AND name_key = ?";
    db.query(sql, &[project.into(), name_key.into()]).map_err(|e| super::ApiErr::unexpected(texts, e))?;
    if db.changed().map_err(|e| super::ApiErr::unexpected(texts, e))? == 0 {
        return Err(super::ApiErr::bad(texts, "template_not_found", &[("name", name)]));
    }
    Ok(json!({"removed": true}))
}

fn expand(session: &Session, asked: &Value, project: &str, raw_name: &str) -> super::ApiAnswer<Value> {
    let (db, texts) = (&session.db, session.texts);
    let empty = Map::new();
    let raw_values = match asked.get("values") {
        None => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err(super::ApiErr::bad(texts, "template_invalid_fields", &[])),
    };
    let mut values = HashMap::with_capacity(raw_values.len());
    for (k, v) in raw_values {
        let Some(s) = v.as_str() else {
            return Err(super::ApiErr::bad(texts, "template_invalid_fields", &[]));
        };
        values.insert(k.as_str(), s);
    }
    let prompt = templates::expand_checked(db, project, raw_name, &values, texts).map_err(super::ApiErr::from_stop)?;
    Ok(json!({"prompt": prompt}))
}
