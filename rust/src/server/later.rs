//! Background sender for messages scheduled for later.
//!
//! Mirrors `chorastra.later` (`tick`, `_postponed`, `Sender`): every due message is claimed atomically in SQLite
//! (`waiting -> sent`) before launching so it never goes out twice even with two servers open on the same database.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value};

use super::access::AccessCache;
use super::commands;
use crate::api::{commands as api_commands, later as api_later, requests};
use crate::clock;
use crate::db::{Cell, Db};
use crate::engine;
use crate::messages::Texts;
use crate::plans;
use crate::send;
use crate::send::quota::wait_for;
use crate::session::Session;
use crate::text::first;

const GIVE_UP_S: f64 = 86_400.0;
const MARGIN_S: f64 = 60.0;
const RETRY_S: f64 = 300.0;
/// How long the engine may take to explain a message.
const ENGINE: Duration = Duration::from_secs(30);
const DEFAULT_POLL: Duration = Duration::from_secs(15);

pub struct LaterSender {
    home: PathBuf,
    access: Arc<AccessCache>,
    stopped: Mutex<bool>,
    wake: Condvar,
}

fn poll_interval() -> Duration {
    std::env::var("CHORASTRA_TEST_LATER_POLL_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis)
        .unwrap_or(DEFAULT_POLL)
}

impl LaterSender {
    /// Start the daemon thread that sends scheduled messages as they become due.
    pub fn start(home: PathBuf, access: Arc<AccessCache>) -> Arc<Self> {
        let sender = Arc::new(Self { home, access, stopped: Mutex::new(false), wake: Condvar::new() });
        let bg = Arc::clone(&sender);
        let _ = std::thread::Builder::new().name("chorastra-later".into()).spawn(move || bg.run());
        sender
    }

    /// Run one pass immediately (used by `/api/later` `action == "now"`).
    pub fn tick_now(&self, home: &Path) -> Vec<i64> {
        tick(home, &self.access, clock::now(), |args| commands::start(home, args, false))
    }

    /// Wake and terminate the background thread cleanly.
    pub fn stop(&self) {
        let mut stopped = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
        *stopped = true;
        self.wake.notify_all();
    }

    fn run(&self) {
        let every = poll_interval();
        loop {
            let guard = self.stopped.lock().unwrap_or_else(PoisonError::into_inner);
            let (guard, _) = self.wake.wait_timeout_while(guard, every, |stopped| !*stopped).unwrap_or_else(PoisonError::into_inner);
            if *guard || !self.home.is_dir() {
                break;
            }
            drop(guard);
            let _ = tick(&self.home, &self.access, clock::now(), |args| commands::start(&self.home, args, false));
        }
    }
}

fn providers_of(kind: &str, body: &Map<String, Value>) -> Vec<String> {
    let key = match kind {
        "ask" => "providers",
        "plan" => "cadena",
        _ => "provider",
    };
    match body.get(key) {
        Some(Value::String(name)) if !name.is_empty() => vec![name.clone()],
        Some(Value::Array(items)) => items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect(),
        _ => Vec::new(),
    }
}

/// Next moment to try when a commercial provider needed by the message is in reserve or lacks access.
fn postponed(session: &Session, home: &Path, access: &AccessCache, kind: &str, body: &Map<String, Value>, now: f64) -> Option<f64> {
    if kind == "ask" && body.get("use_reserve") == Some(&Value::Bool(true)) {
        return None;
    }
    let reserve = session.reserve().unwrap_or(5.0);
    let providers = plans::providers(session, home)?;
    for name in providers_of(kind, body) {
        let Some(provider) = providers.iter().find(|provider| provider.name == name) else { continue };
        if !provider.commercial {
            continue;
        }
        let since = plans::account(&session.db, &provider.account).flatten().map_or(0.0, |account| account.2);
        let left = plans::plan(&session.db, provider, since, now).and_then(|plan| plan.remaining);
        if left.is_some_and(|remaining| remaining <= reserve) {
            let next_renewal = api_later::renewal(session, home, &name, now).unwrap_or(0.0);
            return Some((now + RETRY_S).max(next_renewal + MARGIN_S));
        }
        if access.blocked(&session.db, provider, now).is_some() {
            return Some(now + RETRY_S);
        }
    }
    None
}

/// The command that sends a message, with native refusal errors matching `chorastra.later.argv_of`.
fn argv_of(session: &Session, home: &Path, kind: &str, body: &Map<String, Value>) -> crate::api::ApiAnswer<Vec<String>> {
    if kind == "ask" {
        return requests::ask(home, body);
    }
    if !matches!(kind, "plan" | "agent" | "duel") {
        return Err(crate::api::ApiErr::bad(session.texts, "later_err_kind", &[]));
    }
    let providers = plans::providers_checked(session, home).map_err(crate::api::ApiErr::from_stop)?;
    let names: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
    api_commands::build_checked(kind, body, &names, true, None, session.texts)
}

/// The command according to the engine, or why the message cannot go out: a file that is gone, a provider that was
/// removed. Nothing when the engine does not answer.
fn ask_engine(home: &Path, id: i64, texts: &Texts) -> Option<Result<Vec<String>, String>> {
    let Some(root) = engine::package_root() else {
        return Some(Err(texts.get("err_python_engine_missing").to_owned()));
    };
    let mut command = engine::python_command(&root);
    command.args(["-B", "-m", "chorastra.scheduled_command", &id.to_string()]).env("CHORASTRA_HOME", home);
    let answer = wait_for(command, ENGINE, true).filter(|answer| answer.code == Some(0))?;
    let answer: Value = serde_json::from_str(&answer.output).ok()?;
    if let Some(why) = answer["error"].as_str() {
        return Some(Err(why.to_owned()));
    }
    answer["argv"].as_array()?.iter().map(|arg| arg.as_str().map(str::to_owned)).collect::<Option<_>>().map(Ok)
}

fn claim(db: &Db, id: i64) -> bool {
    let sql = "UPDATE scheduled SET state='sent', error=NULL WHERE id=? AND state='waiting'";
    send::store::change(db, || {
        db.query(sql, &[Cell::Int(id)])?;
        db.changed()
    })
    .ok()
        == Some(1)
}

fn mark_failed(db: &Db, id: i64, from: &str, error: &str) {
    let sql = "UPDATE scheduled SET state='failed', error=? WHERE id=? AND state=?";
    let _ = send::store::change(db, || {
        db.query(sql, &[Cell::from(first(error, 500)), Cell::Int(id), Cell::from(from)])?;
        Ok(())
    });
}

fn postpone_due(db: &Db, id: i64, next_due: f64) {
    let sql = "UPDATE scheduled SET due_at=? WHERE id=? AND state='waiting'";
    let _ = send::store::change(db, || {
        db.query(sql, &[Cell::Real(next_due), Cell::Int(id)])?;
        Ok(())
    });
}

/// Send every scheduled message whose `due_at <= now`. Each row is claimed atomically before launching.
pub fn tick<F>(home: &Path, access: &AccessCache, now: f64, mut launch: F) -> Vec<i64>
where
    F: FnMut(&[String]) -> Result<(), String>,
{
    let Some(session) = Session::open(home) else { return Vec::new() };
    let sql = "SELECT id, kind, body, first_due_at FROM scheduled WHERE state='waiting' AND due_at<=? ORDER BY due_at, id";
    let Ok(rows) = session.db.query(sql, &[Cell::Real(now)]) else { return Vec::new() };
    if rows.is_empty() {
        return Vec::new();
    }
    let mut sent = Vec::new();
    for row in rows {
        let id = row[0].int();
        let kind = row[1].text();
        let Some(first_due_at) = row[3].number() else { continue };
        let Ok(Value::Object(body)) = serde_json::from_str::<Value>(row[2].text()) else {
            mark_failed(&session.db, id, "waiting", session.texts.get("err_json"));
            continue;
        };
        if let Some(next_due) = postponed(&session, home, access, kind, &body, now)
            && now - first_due_at < GIVE_UP_S
        {
            postpone_due(&session.db, id, next_due);
            continue;
        }
        let built = match argv_of(&session, home, kind, &body) {
            Ok(argv) => Some(Ok(argv)),
            Err(crate::api::ApiErr::Http(_, error)) => Some(Err(error)),
            Err(crate::api::ApiErr::Defer) => ask_engine(home, id, session.texts),
        };
        let argv = match built {
            Some(Ok(argv)) => argv,
            Some(Err(error)) => {
                mark_failed(&session.db, id, "waiting", &error);
                continue;
            }
            None if now - first_due_at < GIVE_UP_S => {
                postpone_due(&session.db, id, now + RETRY_S);
                continue;
            }
            None => {
                mark_failed(&session.db, id, "waiting", session.texts.get("err_server_down"));
                continue;
            }
        };
        if !claim(&session.db, id) {
            continue;
        }
        match launch(&argv) {
            Ok(()) => sent.push(id),
            Err(error) => mark_failed(&session.db, id, "sent", &error),
        }
    }
    sent
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn providers_of_matches_each_scheduled_kind() {
        let ask = json!({"providers": ["claude", "agy"]}).as_object().unwrap().clone();
        let plan = json!({"cadena": ["codex"]}).as_object().unwrap().clone();
        let agent = json!({"provider": "claude"}).as_object().unwrap().clone();
        assert_eq!(providers_of("ask", &ask), vec!["claude", "agy"]);
        assert_eq!(providers_of("plan", &plan), vec!["codex"]);
        assert_eq!(providers_of("agent", &agent), vec!["claude"]);
    }
}
