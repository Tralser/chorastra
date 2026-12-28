//! Project prompt templates, as the window lists and manages them.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_name;
use crate::db::Db;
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
    let asked: Value = serde_json::from_slice(body).ok()?;
    let action = asked.get("action")?.as_str()?;
    let project = asked.get("project")?.as_str()?;
    if !is_name(project) {
        return None;
    }
    let raw_name = asked.get("name")?.as_str()?;
    let name_key = key(raw_name)?;
    let name = raw_name.trim_matches(is_space);
    let session = Session::open(home)?;
    let result = match action {
        "save" => save(&session.db, &asked, project, name, &name_key)?,
        "remove" => remove(&session.db, project, &name_key)?,
        "expand" => expand(&session.db, &asked, project, raw_name)?,
        _ => return None,
    };
    Some(Response::json(200, &result))
}

fn save(db: &Db, asked: &Value, project: &str, name: &str, name_key: &str) -> Option<Value> {
    let body = asked.get("body")?.as_str()?;
    if is_blank(body) || length(body) > BODY_MAX || body.contains('\0') {
        return None;
    }
    let old_key = match asked.get("original") {
        None | Some(Value::Null) => None,
        Some(value) => Some(key(value.as_str()?)?),
    };
    if let Some(old_key) = old_key {
        let sql = "UPDATE project_templates SET name_key = ?, name = ?, body = ? WHERE project = ? AND name_key = ?";
        let cells = [name_key.into(), name.into(), body.into(), project.into(), old_key.as_str().into()];
        db.query(sql, &cells).ok()?;
        if db.changed().ok()? == 0 {
            return None;
        }
    } else {
        let cells = [project.into(), name_key.into(), name.into(), body.into()];
        db.query("INSERT INTO project_templates VALUES (?, ?, ?, ?)", &cells).ok()?;
    }
    Some(json!({"name": name, "body": body}))
}

fn remove(db: &Db, project: &str, name_key: &str) -> Option<Value> {
    let sql = "DELETE FROM project_templates WHERE project = ? AND name_key = ?";
    db.query(sql, &[project.into(), name_key.into()]).ok()?;
    (db.changed().ok()? > 0).then(|| json!({"removed": true}))
}

fn expand(db: &Db, asked: &Value, project: &str, raw_name: &str) -> Option<Value> {
    let empty = Map::new();
    let raw_values = match asked.get("values") {
        None => &empty,
        Some(value) => value.as_object()?,
    };
    let mut values = HashMap::with_capacity(raw_values.len());
    for (k, v) in raw_values {
        values.insert(k.as_str(), v.as_str()?);
    }
    Some(json!({"prompt": templates::expand(db, project, raw_name, &values)?}))
}
