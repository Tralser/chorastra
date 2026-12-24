//! What only the worker knows while the port lasts: automatic quota readings, which local models answer, which clients
//! are signed in, and which agents left changes. The window never waits long for it.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::worker::Worker;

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
}

impl Live {
    /// The latest news. Asking for them also tells the worker that somebody is watching.
    pub fn news(self: &Arc<Self>, worker: &Arc<Worker>) -> Arc<Value> {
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
        // Until the worker is ready the readings are pending, and the window asks again soon.
        news.last.clone().unwrap_or_else(|| Arc::new(json!({"cuotas_auto": {"pendiente": true, "lecturas": {}}})))
    }

    /// Whether a finished agent left changes to review. Each result is compared only once.
    pub fn changed(&self, worker: &Worker, task: &str, updated_at: f64) -> Option<bool> {
        let key = format!("{task} {updated_at}");
        if let Some(&known) = self.changed.lock().unwrap_or_else(PoisonError::into_inner).get(&key) {
            return Some(known);
        }
        if !task.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return None;
        }
        let changed = worker.question(&format!("/api/changed?task={task}"), PATIENCE)?.get("changed")?.as_bool()?;
        let mut known = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        if known.len() > 500 {
            known.clear();
        }
        known.insert(key, changed);
        Some(changed)
    }
}
