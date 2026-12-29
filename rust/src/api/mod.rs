//! What the window reads most often, answered here. Each answer is nothing when it meets something this program does
//! not know, and the Python worker then gives it.

mod chats;
pub mod checks;
pub mod commands;
pub mod compaction;
pub mod context;
pub mod copies;
pub mod downloads;
mod health;
pub mod init;
pub mod later;
mod metrics;
mod places;
pub mod plans;
pub mod projects;
pub mod requests;
pub mod restart;
pub mod review;
pub mod settings;
pub mod setup;
mod state;
pub mod streams;
pub mod templates;
pub mod tests;
pub mod uploads;

use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::asked;
use crate::brief;
use crate::chats::{is_invalid_name, is_name};
use crate::clock::now;
use crate::commands::{duel, search, today};
use crate::compare::compare;
use crate::config;
use crate::db::{Cell, Db};
use crate::json::record;
use crate::messages::Texts;
use crate::outcome::{Stop, py_repr_str};
use crate::server::access::AccessCache;
use crate::server::http::Response;
use crate::session::Session;
use crate::text::{is_space, length};

/// Failure inside an HTTP route handler: either a native HTTP error response or deferral to Python.
pub enum ApiErr {
    Http(u16, String),
    Defer,
}

pub type ApiAnswer<T = Value> = Result<T, ApiErr>;

impl ApiErr {
    pub fn bad(texts: &Texts, key: &str, fields: &[(&str, &str)]) -> Self {
        Self::Http(400, texts.with(key, fields))
    }

    pub fn not_found(texts: &Texts, key: &str, fields: &[(&str, &str)]) -> Self {
        Self::Http(404, texts.with(key, fields))
    }

    pub fn unexpected(texts: &Texts, detail: impl std::fmt::Display) -> Self {
        Self::Http(500, texts.with("err_unexpected", &[("detail", &detail.to_string())]))
    }

    pub fn from_stop(stop: Stop) -> Self {
        match stop {
            Stop::Refuse(why) => Self::Http(400, why),
            Stop::Defer => Self::Defer,
        }
    }

    pub fn from_stop_404(stop: Stop) -> Self {
        match stop {
            Stop::Refuse(why) => Self::Http(404, why),
            Stop::Defer => Self::Defer,
        }
    }

    pub fn into_response(self) -> Option<Response> {
        match self {
            Self::Http(status, text) => Some(Response::error(status, &text)),
            Self::Defer => None,
        }
    }
}

pub fn to_response(res: ApiAnswer<Value>) -> Option<Response> {
    match res {
        Ok(value) => Some(Response::json(200, &value)),
        Err(err) => err.into_response(),
    }
}

pub fn open_session(home: &Path) -> ApiAnswer<Session> {
    Session::open_checked(home).map_err(ApiErr::from_stop)
}

/// Parse a base-10 integer like Python `int(raw)`, returning `400 invalid literal for int() with base 10: ...` on failure.
pub fn py_int(raw: &str) -> ApiAnswer<i64> {
    let trimmed = raw.trim_matches(is_space);
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    if !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = trimmed.parse::<i64>()
    {
        return Ok(n);
    }
    let shown = py_repr_str(raw).ok_or(ApiErr::Defer)?;
    Err(ApiErr::Http(400, format!("invalid literal for int() with base 10: {shown}")))
}

/// Python `repr()` for simple JSON values (`None`, `True`, `False`, numbers, strings).
pub fn py_repr_value(value: &Value) -> Option<String> {
    match value {
        Value::Null => Some("None".to_owned()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.to_owned()),
        Value::Number(n) => n
            .as_i64()
            .map(|v| v.to_string())
            .or_else(|| n.as_u64().map(|v| v.to_string()))
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(crate::json::float)),
        Value::String(s) => py_repr_str(s),
        _ => None,
    }
}

/// What an answer can ask to the server that needs it.
pub trait Surroundings {
    fn home(&self) -> &Path;
    /// The latest news of the worker about readings, local models and clients.
    fn news(&self) -> Arc<Value>;
    /// Whether a finished agent left changes to review.
    fn changed(&self, db: &Db, task: &str, updated_at: f64) -> Option<bool>;
    /// Cached signed-in status of official clients.
    fn access(&self) -> &AccessCache;
}

/// Whether `path` is a known GET API route (anything else returns 404 `err_route` natively).
pub fn is_known_get(path: &str) -> bool {
    matches!(
        path,
        "/api/state"
            | "/api/events"
            | "/api/sessions"
            | "/api/session"
            | "/api/backup"
            | "/api/project-bundle/preview"
            | "/api/project-bundle"
            | "/api/export"
            | "/api/today"
            | "/api/search"
            | "/api/changes"
            | "/api/undo"
            | "/api/templates"
            | "/api/project"
            | "/api/duel"
            | "/api/ask/stream"
            | "/api/agent/stream"
            | "/api/dirs"
            | "/api/mentions"
            | "/api/settings"
            | "/api/provider-setup"
            | "/api/commands"
            | "/api/health"
            | "/api/metrics"
            | "/api/similar"
            | "/api/ficha"
            | "/api/compare"
            | "/api/project-init"
    ) || path.starts_with("/api/task/")
}

pub fn answer_get(around: &impl Surroundings, path: &str, field: &dyn Fn(&str) -> Option<String>) -> Option<Response> {
    to_response(dispatch_get(around, path, field))
}

fn dispatch_get(around: &impl Surroundings, path: &str, field: &dyn Fn(&str) -> Option<String>) -> ApiAnswer<Value> {
    let home = around.home();
    let text = |name: &str| field(name).unwrap_or_default();
    let opt = |value: Option<Value>| value.ok_or(ApiErr::Defer);
    match path {
        "/api/state" => opt(state::state(&open_session(home)?, around)),
        "/api/events" => events(&open_session(home)?, &field("since").unwrap_or_else(|| "0".into())),
        "/api/sessions" => opt(chats::list(&open_session(home)?)),
        "/api/session" => opt(chats::turns(&open_session(home)?, &text("project"), &text("session"))),
        "/api/backup" => Ok(copies::list(home)),
        "/api/project-bundle/preview" => downloads::preview(home, field),
        "/api/today" => {
            let session = open_session(home)?;
            opt(today::value(&session, now(), &|task, at| around.changed(&session.db, task, at)))
        }
        "/api/search" => {
            search::value_checked(&open_session(home)?, home, &text("q"), field("project").as_deref()).map_err(ApiErr::from_stop)
        }
        "/api/changes" => review::changes(home, &text("task")),
        "/api/undo" => review::undo_preview(home, &text("task")),
        "/api/templates" => templates::list(&open_session(home)?, &text("project")),
        "/api/project" => projects::about(home, &text("project")),
        "/api/duel" => {
            let session = open_session(home)?;
            let Some(data) = duel::standing_checked(&session, home, &text("id"), field("project").as_deref()).map_err(ApiErr::from_stop)?
            else {
                return Err(ApiErr::not_found(session.texts, "err_not_found", &[]));
            };
            Ok(data)
        }
        "/api/ask/stream" => streams::question(&open_session(home)?, home, &text("task")),
        "/api/agent/stream" => streams::agent(&open_session(home)?, home, &text("task"), &text("offset")),
        "/api/dirs" => places::folders(home, &text("path")),
        "/api/mentions" => {
            let session = open_session(home)?;
            places::mentions(home, session.texts, &text("repo"), &text("q"))
        }
        "/api/settings" => settings::read(&open_session(home)?, home, &text("project")),
        "/api/provider-setup" => opt(setup::read(&open_session(home)?, home, around.access())),
        "/api/commands" => opt(commands::list(&open_session(home)?, home)),
        "/api/health" => opt(health::health(&open_session(home)?, home)),
        "/api/metrics" => metrics::metrics(&open_session(home)?, home, &text("days")),
        "/api/similar" => opt(asked::similar(&open_session(home)?.db, &text("q"), field("project").as_deref(), 2)),
        "/api/ficha" => read_brief(home, &text("project"), &text("version")),
        "/api/compare" => compared(&open_session(home)?, &text("task")),
        "/api/project-init" => init::diagnose(home, &text("path")),
        _ if path.starts_with("/api/task/") => {
            let id = path.rsplit('/').next().unwrap_or("");
            chats::task(&open_session(home)?, id)
        }
        _ => Err(ApiErr::Defer),
    }
}

fn read_brief(home: &Path, project: &str, version: &str) -> ApiAnswer<Value> {
    let texts = Texts::of(config::language(home));
    if !brief::is_version(version) {
        return Err(ApiErr::bad(texts, "err_brief_version", &[]));
    }
    if is_invalid_name(project) {
        let shown = py_repr_str(project).ok_or(ApiErr::Defer)?;
        return Err(ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    if !is_name(project) {
        return Err(ApiErr::Defer);
    }
    let path = home.join("proyectos").join(project).join("ficha_hist").join(format!("{version}.md"));
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(json!({"texto": text})),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(ApiErr::not_found(texts, "err_brief_version_missing", &[])),
        Err(error) => Err(ApiErr::unexpected(texts, error)),
    }
}

/// Keep the brief that the user has written.
pub fn write_brief(home: &Path, body: &[u8]) -> Option<Response> {
    to_response(write_brief_inner(home, body))
}

fn write_brief_inner(home: &Path, body: &[u8]) -> ApiAnswer<Value> {
    let texts = Texts::of(config::language(home));
    let asked: Value = serde_json::from_slice(body).ok().ok_or(ApiErr::Defer)?;
    let Some(project) = asked.get("project").and_then(Value::as_str) else {
        return Err(ApiErr::bad(texts, "err_brief_size", &[("limit", &brief::MAX.to_string())]));
    };
    let Some(written) = asked.get("texto").and_then(Value::as_str).filter(|t| length(t) <= brief::MAX) else {
        return Err(ApiErr::bad(texts, "err_brief_size", &[("limit", &brief::MAX.to_string())]));
    };
    let Some(anterior) = asked.get("anterior").and_then(Value::as_str) else {
        return Err(ApiErr::bad(texts, "err_brief_previous", &[]));
    };
    if brief::loses_lines(written) {
        return Err(ApiErr::bad(texts, "cli_ficha_err_loss", &[]));
    }
    if is_invalid_name(project) {
        let shown = py_repr_str(project).ok_or(ApiErr::Defer)?;
        return Err(ApiErr::bad(texts, "err_project", &[("name", &shown)]));
    }
    if !is_name(project) {
        return Err(ApiErr::Defer);
    }
    let session = open_session(home)?;
    match brief::save_by_hand(&session, home, project, written, anterior).ok_or(ApiErr::Defer)? {
        Some(saved) => Ok(json!({"chars": saved.chars, "version": saved.version, "fuente": "humano"})),
        None => Err(ApiErr::Http(409, session.texts.get("err_brief_changed").to_owned())),
    }
}

/// 404 for a task that does not exist.
fn compared(session: &Session, task: &str) -> ApiAnswer<Value> {
    let rows = session.db.query("SELECT 1 FROM tasks WHERE id=?", &[task.into()]).map_err(|e| ApiErr::unexpected(session.texts, e))?;
    if rows.is_empty() {
        return Err(ApiErr::not_found(session.texts, "err_not_found", &[]));
    }
    compare(&session.db, task, session.texts).ok_or(ApiErr::Defer)
}

fn events(session: &Session, since: &str) -> ApiAnswer<Value> {
    let trimmed = since.trim_matches(is_space);
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let since: i64 = if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
        trimmed.parse::<i64>().map_err(|_| ApiErr::bad(session.texts, "err_offset", &[]))?
    } else {
        return Err(ApiErr::bad(session.texts, "err_offset", &[]));
    };
    let names = ["seq", "ts", "task_id", "attempt_id", "type"];
    let sql = "SELECT seq, ts, task_id, attempt_id, type FROM events WHERE seq>? ORDER BY seq LIMIT 300";
    let rows = session.db.query(sql, &[Cell::Int(since)]).map_err(|e| ApiErr::unexpected(session.texts, e))?;
    rows.iter().map(|row| Some(json!(record(&names, row)?))).collect::<Option<Value>>().ok_or(ApiErr::Defer)
}
