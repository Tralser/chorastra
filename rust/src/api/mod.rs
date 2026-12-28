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
use crate::chats::is_name;
use crate::clock::now;
use crate::commands::{duel, search, today};
use crate::compare::compare;
use crate::db::{Cell, Db};
use crate::json::record;
use crate::server::access::AccessCache;
use crate::server::http::Response;
use crate::session::Session;
use crate::text::length;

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

pub fn answer(around: &impl Surroundings, path: &str, field: &dyn Fn(&str) -> Option<String>) -> Option<Value> {
    let open = || Session::open(around.home());
    let text = |name: &str| field(name).unwrap_or_default();
    match path {
        "/api/state" => state::state(&open()?, around),
        "/api/events" => events(&open()?, &field("since").unwrap_or_else(|| "0".into())),
        "/api/sessions" => chats::list(&open()?),
        "/api/session" => chats::turns(&open()?, &text("project"), &text("session")),
        "/api/backup" => Some(copies::list(around.home())),
        "/api/project-bundle/preview" => downloads::preview(around.home(), field),
        "/api/today" => {
            let session = open()?;
            today::value(&session, now(), &|task, at| around.changed(&session.db, task, at))
        }
        "/api/search" => search::value(&open()?, &text("q"), field("project").as_deref()),
        "/api/changes" => review::changes(around.home(), &text("task")),
        "/api/undo" => review::undo_preview(around.home(), &text("task")),
        "/api/templates" => templates::list(&open()?, &text("project")),
        "/api/project" => projects::about(around.home(), &text("project")),
        "/api/duel" => duel::standing(&open()?, around.home(), &text("id"), field("project").as_deref()),
        "/api/ask/stream" => streams::question(&open()?, around.home(), &text("task")),
        "/api/agent/stream" => streams::agent(&open()?, around.home(), &text("task"), &text("offset")),
        "/api/dirs" => places::folders(around.home(), &text("path")),
        "/api/mentions" => places::mentions(around.home(), open()?.texts, &text("repo"), &text("q")),
        "/api/settings" => settings::read(&open()?, around.home(), &text("project")),
        "/api/provider-setup" => setup::read(&open()?, around.home(), around.access()),
        "/api/commands" => commands::list(&open()?, around.home()),
        "/api/health" => health::health(&open()?, around.home()),
        "/api/metrics" => metrics::metrics(&open()?, around.home(), &text("days")),
        "/api/similar" => asked::similar(&open()?.db, &text("q"), field("project").as_deref(), 2),
        "/api/ficha" => brief::version(around.home(), &Some(text("project")).filter(|name| is_name(name))?, &text("version"))
            .map(|text| json!({"texto": text})),
        "/api/compare" => compared(&open()?, &text("task")),
        "/api/project-init" => init::diagnose(around.home(), &text("path")),
        _ => chats::task(&open()?, path.strip_prefix("/api/task/")?),
    }
}

/// Keep the brief that the user has written.
pub fn write_brief(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Value = serde_json::from_slice(body).ok()?;
    let text = |name: &str| asked.get(name)?.as_str();
    let project = text("project").filter(|name| is_name(name))?;
    let written = text("texto").filter(|text| length(text) <= brief::MAX)?;
    let session = Session::open(home)?;
    Some(match brief::save_by_hand(&session, home, project, written, text("anterior")?)? {
        Some(saved) => Response::json(200, &json!({"chars": saved.chars, "version": saved.version, "fuente": "humano"})),
        None => Response::error(409, session.texts.get("err_brief_changed")),
    })
}

/// Nothing for a task that does not exist.
fn compared(session: &Session, task: &str) -> Option<Value> {
    session.db.query("SELECT 1 FROM tasks WHERE id=?", &[task.into()]).ok()?.first()?;
    compare(&session.db, task, session.texts)
}

fn events(session: &Session, since: &str) -> Option<Value> {
    let since: i64 = since.bytes().all(|b| b.is_ascii_digit()).then(|| since.parse().ok())??;
    let names = ["seq", "ts", "task_id", "attempt_id", "type"];
    let sql = "SELECT seq, ts, task_id, attempt_id, type FROM events WHERE seq>? ORDER BY seq LIMIT 300";
    let rows = session.db.query(sql, &[Cell::Int(since)]).ok()?;
    rows.iter().map(|row| Some(json!(record(&names, row)?))).collect()
}
