//! What only the worker knows while the port lasts: automatic quota readings, which local models answer, which clients
//! are signed in, and which agents left changes. The window never waits long for it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::access::AccessCache;
use super::readiness::LocalReadiness;
use super::worker::Worker;
use crate::config;
use crate::db::Db;
use crate::review::copy::Work;

/// How long an answer may wait for fresh news when there are older ones, and when there are none.
const SHORT_WAIT: Duration = Duration::from_millis(150);
const FIRST_WAIT: Duration = Duration::from_millis(1500);
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct News {
    last: Option<Arc<Value>>,
    asking: bool,
    rounds: u64,
}

#[derive(Default)]
pub struct Live {
    news: Mutex<News>,
    arrived: Condvar,
    changed: Mutex<HashMap<String, bool>>,
    readiness: Arc<LocalReadiness>,
    access: Arc<AccessCache>,
}

impl Live {
    pub fn new(readiness: Arc<LocalReadiness>, access: Arc<AccessCache>) -> Self {
        Self { readiness, access, ..Self::default() }
    }

    /// The latest news. Asking for them also tells the worker that somebody is watching.
    pub fn news(self: &Arc<Self>, home: &Path, worker: &Arc<Worker>) -> Arc<Value> {
        let ready = worker.status()["ready"] == true;
        let mut news = self.news.lock().unwrap_or_else(PoisonError::into_inner);
        if ready && !news.asking {
            news.asking = true;
            let (live, worker) = (Arc::clone(self), Arc::clone(worker));
            std::thread::spawn(move || {
                let answer = worker.question("/api/live", PATIENCE);
                let mut news = live.news.lock().unwrap_or_else(PoisonError::into_inner);
                news.asking = false;
                news.rounds += 1;
                if let Some(answer) = answer {
                    news.last = Some(Arc::new(answer));
                }
                live.arrived.notify_all();
            });
        }
        if ready {
            let (round, limit) = (news.rounds, Instant::now() + if news.last.is_some() { SHORT_WAIT } else { FIRST_WAIT });
            while news.rounds == round {
                let left = limit.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                news = self.arrived.wait_timeout(news, left).unwrap_or_else(PoisonError::into_inner).0;
            }
        }
        let mut out = news.last.as_deref().cloned().unwrap_or_else(|| json!({"cuotas_auto": {"pendiente": true, "lecturas": {}}}));
        drop(news);
        if auto_interval(home).is_some() {
            self.access.refresh_installed();
        }
        if let Some(map) = out.as_object_mut() {
            map.insert("local_ready".into(), Value::Object(self.readiness.snapshot(home)));
            map.insert("access".into(), Value::Object(self.access.snapshot()));
        }
        Arc::new(out)
    }

    /// Whether a finished agent left changes to review. Each result is compared only once per `(task, updated_at)`.
    pub fn changed(&self, db: &Db, home: &Path, task: &str, updated_at: f64) -> Option<bool> {
        let key = format!("{task} {updated_at}");
        if let Some(&known) = self.changed.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return Some(known);
        }
        let changed = Work::has_changes(db, home, task);
        let mut known = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        if known.len() > 500 {
            known.clear();
        }
        known.insert(key, changed);
        Some(changed)
    }
}

/// Configured automatic quota/access interval in seconds, or `None` when turned off (`quota_auto_s: 0`).
pub fn auto_interval(home: &Path) -> Option<f64> {
    let Some(settings) = config::read(home) else {
        return Some(300.0);
    };
    match settings.get("quota_auto_s") {
        None => Some(300.0),
        Some(Value::Number(value)) => value.as_f64().filter(|&secs| secs > 0.0),
        Some(Value::Bool(true)) => Some(1.0),
        Some(_) => None,
    }
}
