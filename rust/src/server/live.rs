//! In-memory server state for `/api/state` and `/api/today`: automatic quota readings, local model readiness,
//! official client sign-in state, and cached unreviewed agent changes. All answered natively without stalling the UI.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Map, Value};

use super::access::AccessCache;
use super::quotas::QuotaReader;
use super::readiness::LocalReadiness;
use crate::config;
use crate::db::Db;
use crate::review::copy::Work;

pub struct Live {
    changed: Mutex<HashMap<String, bool>>,
    readiness: Arc<LocalReadiness>,
    access: Arc<AccessCache>,
    quotas: Option<Arc<QuotaReader>>,
}

impl Live {
    pub fn new(home: &Path, readiness: Arc<LocalReadiness>, access: Arc<AccessCache>) -> Self {
        let quotas = auto_interval(home).map(|interval| QuotaReader::start(home.to_path_buf(), interval, Arc::clone(&access)));
        Self { changed: Mutex::default(), readiness, access, quotas }
    }

    /// Record an authenticated GET from the window so automatic quota readings stay active.
    pub fn heartbeat(&self) {
        if let Some(reader) = &self.quotas {
            reader.heartbeat();
        }
    }

    /// Drop failed automatic quota readings so the next pass stores errors in the new language.
    pub fn retry_quotas(&self) {
        if let Some(reader) = &self.quotas {
            reader.retry_failures();
        }
    }

    /// Stop background quota reading cleanly.
    pub fn stop(&self) {
        if let Some(reader) = &self.quotas {
            reader.stop();
        }
    }

    /// Latest live state for `/api/state`, answered directly in Rust without contacting the Python worker.
    pub fn news(&self, home: &Path) -> Arc<Value> {
        let mut out = Map::new();
        out.insert("cuotas_auto".into(), self.quotas.as_ref().map_or(Value::Null, |reader| reader.state_json()));
        out.insert("local_ready".into(), Value::Object(self.readiness.snapshot(home)));
        out.insert("access".into(), Value::Object(self.access.snapshot()));
        Arc::new(Value::Object(out))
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

/// Configured automatic quota interval in seconds, or `None` when turned off (`quota_auto_s: 0`).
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
