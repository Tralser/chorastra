//! Signed-in status of official paid clients (`claude`, `codex`, `agy`). Zero tokens.
//!
//! Only the coarse state (`Open`, `SignedOut`, `NoPlan`, `Missing`, `Unknown`) is ever kept; account addresses or
//! emails printed by a client are discarded immediately and never stored, shown, or logged.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::send::client::executable;
use crate::send::quota::{Access, check_access};

pub const CLIENTS: [&str; 3] = ["claude", "codex", "agy"];

const TTL: Duration = Duration::from_secs(60);
const NO_PLAN_TTL: Duration = Duration::from_secs(3600);
const SHORT_WAIT: Duration = Duration::from_millis(150);
const FIRST_WAIT: Duration = Duration::from_millis(1500);

#[derive(Default)]
struct Inner {
    states: HashMap<&'static str, (Access, Instant)>,
    without_windows: HashMap<&'static str, Instant>,
    refreshing: bool,
    rounds: u64,
}

#[derive(Default)]
pub struct AccessCache {
    inner: Mutex<Inner>,
    arrived: Condvar,
}

fn ttl() -> Duration {
    std::env::var("CHORASTRA_TEST_ACCESS_TTL_MS").ok().and_then(|raw| raw.parse::<u64>().ok()).map(Duration::from_millis).unwrap_or(TTL)
}

fn no_plan_ttl() -> Duration {
    std::env::var("CHORASTRA_TEST_NO_PLAN_TTL_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(NO_PLAN_TTL)
}

fn canonical(name: &str) -> Option<&'static str> {
    CLIENTS.into_iter().find(|&client| client == name)
}

impl AccessCache {
    /// Remember a freshly probed client state (from setup inspection or background check).
    pub fn remember(&self, client: &str, state: Access) {
        let Some(key) = canonical(client) else { return };
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        inner.states.insert(key, (state, Instant::now()));
    }

    /// Remember a status string returned by `provider-setup` inspection.
    pub fn remember_status(&self, client: &str, status: &str) {
        let state = match status {
            "ready" => Access::Open,
            "signed_out" => Access::SignedOut,
            "no_plan" => Access::NoPlan,
            "missing" => Access::Missing,
            _ => Access::Unknown,
        };
        self.remember(client, state);
    }

    /// Non-blocking refresh of installed clients for `/api/state` while automatic checks are enabled.
    pub fn refresh_installed(self: &Arc<Self>) {
        let installed: Vec<&'static str> = CLIENTS.into_iter().filter(|client| executable(client).is_some()).collect();
        if installed.is_empty() {
            return;
        }
        let max_age = ttl();
        let at = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let stale: Vec<&'static str> = installed
            .iter()
            .copied()
            .filter(|name| inner.states.get(name).is_none_or(|(_, ts)| at.saturating_duration_since(*ts) >= max_age))
            .collect();
        if stale.is_empty() {
            return;
        }
        let has_cached = installed.iter().all(|name| inner.states.contains_key(name));
        if !inner.refreshing {
            inner.refreshing = true;
            let this = Arc::clone(self);
            std::thread::spawn(move || {
                let results: Vec<(&'static str, Access)> = std::thread::scope(|scope| {
                    let handles: Vec<_> = stale.iter().map(|&name| scope.spawn(move || check_access(name))).collect();
                    stale.into_iter().zip(handles).map(|(name, handle)| (name, handle.join().unwrap_or(Access::Unknown))).collect()
                });
                let done_at = Instant::now();
                let mut inner = this.inner.lock().unwrap_or_else(PoisonError::into_inner);
                for (name, state) in results {
                    inner.states.insert(name, (state, done_at));
                }
                inner.refreshing = false;
                inner.rounds += 1;
                this.arrived.notify_all();
            });
        }
        let round = inner.rounds;
        let limit = Instant::now() + if has_cached { SHORT_WAIT } else { FIRST_WAIT };
        while inner.rounds == round {
            let left = limit.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            inner = self.arrived.wait_timeout(inner, left).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Why a client cannot be used, based on its own answers since this server started.
    pub fn reported(&self, client: &str) -> Option<&'static str> {
        let key = canonical(client)?;
        let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        match inner.states.get(key).map(|(state, _)| *state) {
            Some(Access::SignedOut) => return Some("signed_out"),
            Some(Access::NoPlan) => return Some("no_plan"),
            _ => {}
        }
        let limit = no_plan_ttl();
        inner.without_windows.get(key).is_some_and(|at| at.elapsed() < limit).then_some("no_plan")
    }

    /// Snapshot map of `account_key -> "signed_out" | "no_plan" | null` for `/api/state`.
    pub fn snapshot(&self) -> Map<String, Value> {
        CLIENTS.into_iter().map(|client| (client.to_owned(), self.reported(client).map_or(Value::Null, Value::from))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reported_tracks_signed_out_and_no_plan_without_keeping_details() {
        let cache = AccessCache::default();
        assert_eq!(cache.reported("claude"), None);
        cache.remember("claude", Access::SignedOut);
        assert_eq!(cache.reported("claude"), Some("signed_out"));
        cache.remember("claude", Access::NoPlan);
        assert_eq!(cache.reported("claude"), Some("no_plan"));
        cache.remember("claude", Access::Open);
        assert_eq!(cache.reported("claude"), None);
    }
}
