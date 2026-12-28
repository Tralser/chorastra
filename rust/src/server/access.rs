//! Signed-in status of official paid clients (`claude`, `codex`, `agy`). Zero tokens.
//!
//! Only the coarse state (`Open`, `SignedOut`, `NoPlan`, `Missing`, `Unknown`) is ever kept; account addresses or
//! emails printed by a client are discarded immediately and never stored, shown, or logged.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::db::Db;
use crate::plans::{self, Provider};
use crate::send::client::executable;
use crate::send::quota::{Access, check_access};

pub const CLIENTS: [&str; 3] = ["claude", "codex", "agy"];

const TTL: Duration = Duration::from_secs(60);
const NO_PLAN_TTL: Duration = Duration::from_secs(3600);
const RETRY_CLOSED: Duration = Duration::from_secs(5);

#[derive(Default)]
struct Inner {
    states: HashMap<&'static str, (Access, Instant)>,
    without_windows: HashMap<&'static str, Instant>,
}

#[derive(Default)]
pub struct AccessCache {
    inner: Mutex<Inner>,
}

pub(crate) fn ttl() -> Duration {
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

    /// Record whether a signed-in account's quota reading showed any plan limits or credits.
    pub fn note_plan(&self, client: &str, has_plan: bool) {
        let Some(key) = canonical(client) else { return };
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if has_plan {
            inner.without_windows.remove(key);
        } else {
            inner.without_windows.insert(key, Instant::now());
        }
    }

    /// Last known state reported directly by the client, if any.
    pub fn known_state(&self, client: &str) -> Option<Access> {
        let key = canonical(client)?;
        self.inner.lock().unwrap_or_else(PoisonError::into_inner).states.get(key).map(|(state, _)| *state)
    }

    /// Probe, in parallel, every listed client whose cached state is missing or older than `max_age`.
    pub fn check(&self, names: &[&'static str], max_age: Duration) {
        let now = Instant::now();
        let mut stale: Vec<&'static str> = Vec::new();
        {
            let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            for &name in names {
                if !CLIENTS.contains(&name) || stale.contains(&name) {
                    continue;
                }
                if inner.states.get(name).is_none_or(|(_, at)| now.saturating_duration_since(*at) >= max_age) {
                    stale.push(name);
                }
            }
        }
        if stale.is_empty() {
            return;
        }
        let results: Vec<(&'static str, Access)> = std::thread::scope(|scope| {
            let handles: Vec<_> = stale.iter().map(|&name| scope.spawn(move || check_access(name))).collect();
            stale.into_iter().zip(handles).map(|(name, handle)| (name, handle.join().unwrap_or(Access::Unknown))).collect()
        });
        let done_at = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        for (name, state) in results {
            inner.states.insert(name, (state, done_at));
        }
    }

    /// Probe listed clients using the default TTL.
    pub fn check_default(&self, names: &[&'static str]) {
        self.check(names, ttl());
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

    /// `signed_out`, `no_plan`, or `None` from cached state and recent DB refusals.
    pub fn known(&self, db: &Db, provider: &Provider, now: f64) -> Option<&'static str> {
        if !provider.commercial {
            return None;
        }
        self.reported(&provider.account)
            .or_else(|| plans::plan_was_refused(db, &provider.name, now).filter(|&refused| refused).map(|_| "no_plan"))
    }

    /// Like `known`, asking the client first when its cached state is stale (with a short retry when closed).
    pub fn blocked(&self, db: &Db, provider: &Provider, now: f64) -> Option<&'static str> {
        if provider.commercial
            && let Some(client) = provider.client
            && executable(client).is_some()
        {
            let max_age =
                if matches!(self.known_state(client), Some(Access::SignedOut | Access::NoPlan)) { ttl().min(RETRY_CLOSED) } else { ttl() };
            self.check(&[client], max_age);
        }
        self.known(db, provider, now)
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
        cache.note_plan("codex", false);
        assert_eq!(cache.reported("codex"), Some("no_plan"));
        cache.note_plan("codex", true);
        assert_eq!(cache.reported("codex"), None);
    }
}
