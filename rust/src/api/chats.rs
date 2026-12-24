//! The list of chats, the turns of one of them, and a single task.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::commands::title;
use crate::db::{Cell, Db, Row};
use crate::json::{from_cell, is_set, object, record};
use crate::session::Session;

const PROJECT: &str = "json_extract(meta,'$.project')";
const SESSION: &str = "json_extract(meta,'$.session')";
/// Branches of branches are followed this far, in case a damaged database makes a circle.
const MAX_DEPTH: usize = 20;
const TURN: [&str; 25] = [
    "data",
    "effort",
    "route",
    "context_refs",
    "verdict",
    "attempt_verdicts",
    "verdict_by",
    "session_history",
    "memory",
    "selection",
    "models",
    "images",
    "plan",
    "orquestador",
    "step_results",
    "mode",
    "modo",
    "discarded",
    "applied",
    "undone",
    "audit",
    "automatic_audit",
    "pruebas",
    "commit",
    "duel",
];
const TASK: [&str; 15] = [
    "data",
    "effort",
    "route",
    "context_refs",
    "verdict",
    "verdict_note",
    "selection",
    "source_task",
    "images",
    "plan",
    "orquestador",
    "project",
    "session",
    "mode",
    "modo",
];

/// Whoever compares chats needs their names as text. Anything else is for the engine.
fn names(row: &Row) -> Option<(String, String)> {
    match (&row[0], &row[1]) {
        (Cell::Text(project), Cell::Text(session)) => Some((project.clone(), session.clone())),
        _ => None,
    }
}

pub fn list(session: &Session) -> Option<Value> {
    let db = &session.db;
    let mut said: HashMap<(String, String), Vec<(String, String)>> = HashMap::new();
    let objectives = format!("SELECT {PROJECT}, {SESSION}, objective, status FROM tasks WHERE {SESSION} IS NOT NULL ORDER BY created_at");
    for row in db.query(&objectives, &[]).ok()? {
        said.entry(names(&row)?).or_default().push((row[2].text().to_owned(), row[3].text().to_owned()));
    }
    let mut parents = HashMap::new();
    let mut branches = Vec::new();
    for row in db.query("SELECT project, session, parent, created_at FROM session_fork ORDER BY created_at DESC", &[]).ok()? {
        let chat = names(&row)?;
        if !said.contains_key(&chat) {
            branches.push((chat.clone(), from_cell(&row[3])?));
        }
        parents.insert(chat, from_cell(&row[2])?);
    }
    let columns = db.columns("session_meta");
    let mut about = HashMap::new();
    if !columns.is_empty() {
        for row in db.query("SELECT project, session, title, pinned, estado FROM session_meta", &[]).ok()? {
            about.insert(names(&row)?, (from_cell(&row[2])?, row[3].int() != 0, from_cell(&row[4])?));
        }
    }
    let show = |chat: (String, String), count: i64, first: Value, last: Value, said: &[(String, String)]| {
        let own = said.first().map_or_else(|| chat.1.clone(), |(text, _)| title(text));
        let recent: Vec<Value> = said
            .iter()
            .rev()
            .take(3)
            .map(|(text, status)| json!({"objective": text.chars().take(80).collect::<String>(), "status": status}))
            .collect();
        let (given, pinned, state) = about.get(&chat).cloned().unwrap_or_default();
        let title = if is_set(Some(&given)) { given } else { Some(own).filter(|own| *own != chat.1).into() };
        json!({
            "project": chat.0, "session": chat.1, "n": count, "first": first, "last": last, "title": title, "recent": recent,
            "parent": parents.get(&chat), "pinned": pinned, "estado": state,
        })
    };
    // Branches without a turn of their own yet go first, the oldest one at the top.
    let mut out: Vec<Value> = branches.into_iter().rev().map(|(chat, at)| show(chat, 0, at.clone(), at, &[])).collect();
    let chats = format!(
        "SELECT {PROJECT} project, {SESSION} session, count(*), min(created_at), max(created_at) last FROM tasks WHERE {SESSION} IS NOT NULL GROUP BY project, session ORDER BY last DESC"
    );
    for row in db.query(&chats, &[]).ok()? {
        let chat = names(&row)?;
        let said = said.get(&chat).map(Vec::as_slice).unwrap_or_default();
        out.push(show(chat, row[2].int(), from_cell(&row[3])?, from_cell(&row[4])?, said));
    }
    out.sort_by_key(|chat| chat["pinned"] != true);
    Some(out.into())
}

/// A turn as it is stored: id, kind, status, objective, meta and the moment it was created.
struct Turn {
    row: Row,
    from: Option<String>,
}

fn own_turns(db: &Db, project: &str, session: &str) -> Option<Vec<Turn>> {
    let sql =
        format!("SELECT id, kind, status, objective, meta, created_at FROM tasks WHERE {PROJECT}=? AND {SESSION}=? ORDER BY created_at");
    let rows = db.query(&sql, &[project.into(), session.into()]).ok()?;
    Some(rows.into_iter().map(|row| Turn { row, from: None }).collect())
}

/// The turns a branch received from the chat it comes from.
fn inherited(db: &Db, project: &str, session: &str, depth: usize) -> Option<Vec<Turn>> {
    let rows = db.query("SELECT parent, upto FROM session_fork WHERE project=? AND session=?", &[project.into(), session.into()]).ok()?;
    let Some(origin) = rows.first().filter(|_| depth < MAX_DEPTH) else { return Some(Vec::new()) };
    let (parent, until) = (origin[0].text(), origin[1].number()?);
    let mut turns = inherited(db, project, parent, depth + 1)?;
    turns.extend(own_turns(db, project, parent)?);
    let mut out = Vec::new();
    for turn in turns {
        if turn.row[5].number()? <= until {
            out.push(Turn { from: turn.from.or_else(|| Some(parent.to_owned())), ..turn });
        }
    }
    Some(out)
}

pub fn turns(session: &Session, project: &str, chat: &str) -> Option<Value> {
    let db = &session.db;
    let mut turns = inherited(db, project, chat, 0)?;
    turns.extend(own_turns(db, project, chat)?);
    let mut out = Vec::new();
    for Turn { row, from } in turns {
        let mut turn = record(&["id", "kind", "status", "objective"], &row)?;
        turn.insert("created_at".into(), from_cell(&row[5])?);
        if let Some(from) = from {
            turn.insert("from_session".into(), from.into());
        }
        let meta = object(&row[4])?;
        let mut about = Map::new();
        for name in TURN {
            let value = meta.get(name).cloned().unwrap_or_default();
            let value = match name {
                "plan" => plan(value)?,
                "selection" if is_set(Some(&value)) => {
                    let count = |name: &str| value.get(name).map_or(Some(0), |list| list.as_array().map(Vec::len));
                    let terms = value.as_object()?.get("terms");
                    json!({"terms": terms, "chosen": count("chosen")?, "omitted": count("omitted")?})
                }
                _ => value,
            };
            about.insert(name.into(), value);
        }
        turn.insert("orq".into(), about.into());
        let names = ["id", "provider", "model", "status", "simulated", "duration_s", "usage", "output", "error_class", "error"];
        let sql = format!("SELECT {} FROM attempts WHERE task_id=? ORDER BY started_at", names.join(", "));
        let mut attempts = Vec::new();
        for attempt in db.query(&sql, &row[..1]).ok()? {
            let mut fields = record(&names, &attempt)?;
            fields.insert("usage".into(), object(&attempt[6])?.into());
            attempts.push(Value::from(fields));
        }
        turn.insert("attempts".into(), attempts.into());
        let proposals = "SELECT id, kind, text, state FROM notes WHERE ref=? AND source IS NOT NULL ORDER BY id";
        let proposals = db.query(proposals, &row[..1]).ok()?;
        let proposals = proposals.iter().map(|note| Some(record(&["id", "kind", "text", "state"], note)?.into()));
        turn.insert("memoria".into(), Value::Array(proposals.collect::<Option<_>>()?));
        out.push(Value::from(turn));
    }
    Some(out.into())
}

/// A plan with the type of every step in its place. Nothing when a type has to be worked out from the text.
fn plan(mut plan: Value) -> Option<Value> {
    let known = |step: &Value, name: &str| step.get(name).filter(|kind| matches!(kind.as_str(), Some("edit" | "text"))).cloned();
    let mut kinds = Vec::new();
    let Some(steps) = plan.get_mut("pasos").and_then(Value::as_array_mut) else { return Some(plan) };
    for step in steps.iter_mut().filter(|step| step.is_object()) {
        let kind = match known(step, "tipo") {
            Some(kind) => kind,
            None if is_set(Some(step.get("valido").unwrap_or(&Value::Bool(true)))) => return None,
            None => Value::Null,
        };
        if let Some(number) = step.get("n").filter(|_| !kind.is_null()) {
            kinds.push((number.clone(), kind.clone()));
        }
        step["tipo"] = kind;
    }
    for step in plan.get_mut("steps").and_then(Value::as_array_mut).into_iter().flatten().filter(|step| step.is_object()) {
        if known(step, "type").is_none() {
            let number = step.get("number").cloned().unwrap_or_default();
            step["type"] = kinds.iter().rfind(|(known, _)| *known == number)?.1.clone();
        }
    }
    Some(plan)
}

pub fn task(session: &Session, id: &str) -> Option<Value> {
    let db = &session.db;
    let read = |table: &str, filter: &str| -> Option<(Vec<String>, Vec<Row>)> {
        let columns = db.columns(table);
        let rows = db.query(&format!("SELECT {} FROM {table} WHERE {filter}", columns.join(", ")), &[id.into()]).ok()?;
        Some((columns, rows))
    };
    let fields = |columns: &[String], row: &Row| record(&columns.iter().map(String::as_str).collect::<Vec<_>>(), row);
    let (columns, rows) = read("tasks", "id=?")?;
    let row = rows.first()?;
    let mut task = fields(&columns, row)?;
    let meta = object(&row[columns.iter().position(|name| name == "meta")?])?;
    let mut about = Map::new();
    for name in TASK {
        let value = meta.get(name).cloned().unwrap_or_default();
        about.insert(name.into(), if name == "plan" { plan(value)? } else { value });
    }
    task.insert("meta".into(), about.into());
    let (columns, rows) = read("attempts", "task_id=? ORDER BY rowid")?;
    let at = columns.iter().position(|name| name == "usage")?;
    let mut attempts = Vec::new();
    for row in &rows {
        let mut usage = object(&row[at])?;
        for name in ["raw", "raw_cumulative"] {
            usage.shift_remove(name);
        }
        let mut attempt = fields(&columns, row)?;
        attempt.insert("usage".into(), usage.into());
        attempts.push(Value::from(attempt));
    }
    Some(json!({"task": task, "attempts": attempts}))
}
