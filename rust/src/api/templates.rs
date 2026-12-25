//! Project prompt templates, as the window lists and manages them.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_name;
use crate::commands::templates::{BODY_MAX, field, key};
use crate::db::Db;
use crate::server::http::Response;
use crate::session::Session;
use crate::text::{is_blank, is_space, length};

const PROMPT_MAX: usize = 80_000;

pub fn list(session: &Session, project: &str) -> Option<Value> {
    if !is_name(project) {
        return None;
    }
    let sql = "SELECT name, body FROM project_templates WHERE project = ? ORDER BY name_key";
    let rows = session.db.query(sql, &[project.into()]).ok()?;
    let mut entries = Vec::with_capacity(rows.len());
    for row in &rows {
        let (name, body) = (row.first()?.text(), row.get(1)?.text());
        entries.push(json!({"fields": fields(body), "name": name, "body": body}));
    }
    Some(Value::Array(entries))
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
        "expand" => expand(&session.db, &asked, project, &name_key)?,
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

fn expand(db: &Db, asked: &Value, project: &str, name_key: &str) -> Option<Value> {
    let empty = Map::new();
    let values = match asked.get("values") {
        None => &empty,
        Some(value) => value.as_object()?,
    };
    let sql = "SELECT body FROM project_templates WHERE project = ? AND name_key = ?";
    let rows = db.query(sql, &[project.into(), name_key.into()]).ok()?;
    let body = rows.first()?.first()?.text();
    let required = fields(body);
    if values.len() != required.len() {
        return None;
    }
    for name in required {
        let value = values.get(name)?.as_str()?;
        if is_blank(value) || value.contains('\0') {
            return None;
        }
    }
    let mut size = length(body);
    for found in field().captures_iter(body) {
        let (whole, name) = (found.get(0)?.as_str(), found.get(1)?.as_str());
        let replacement = values.get(name)?.as_str()?;
        size = size.checked_sub(length(whole))?.checked_add(length(replacement))?;
    }
    if size > PROMPT_MAX {
        return None;
    }
    let mut prompt = String::new();
    let mut cursor = 0;
    for found in field().captures_iter(body) {
        let (whole, name) = (found.get(0)?, found.get(1)?);
        prompt.push_str(&body[cursor..whole.start()]);
        prompt.push_str(values.get(name.as_str())?.as_str()?);
        cursor = whole.end();
    }
    prompt.push_str(&body[cursor..]);
    Some(json!({"prompt": prompt}))
}

fn fields(body: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for name in field().captures_iter(body).filter_map(|capture| capture.get(1)) {
        if !found.contains(&name.as_str()) {
            found.push(name.as_str());
        }
    }
    found
}
