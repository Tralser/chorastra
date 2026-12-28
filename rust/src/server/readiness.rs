//! Cached token-free local model readiness shared by `/api/state` and `/api/compaction`.
//!
//! Multiple profiles pointing at the same local server share a single probe. For `/api/state`, stale refreshes run on a
//! background thread and wait at most `SHORT_WAIT` when cached values already exist so a slow server never stalls the UI.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::config::owner_rules;
use crate::plans::{self, Provider};
use crate::send::client::local_model;
use crate::send::local::parts as loopback_parts;
use crate::session::Session;
use crate::setup::served;

const READINESS_TTL: Duration = Duration::from_secs(20);
const READINESS_PROBE: Duration = Duration::from_millis(750);
const SHORT_WAIT: Duration = Duration::from_millis(150);
const FIRST_WAIT: Duration = Duration::from_millis(1500);

type TargetKey = (String, String);
type TargetSpec = (String, String);
type CacheEntries = HashMap<TargetKey, (Instant, Vec<String>)>;

struct Collected {
    locals: Vec<LocalSpec>,
    targets: HashMap<TargetKey, TargetSpec>,
    excluded: HashSet<String>,
}

#[derive(Default)]
struct Inner {
    entries: CacheEntries,
    refreshing: bool,
    rounds: u64,
}

#[derive(Default)]
pub struct LocalReadiness {
    inner: Mutex<Inner>,
    arrived: Condvar,
}

struct LocalSpec {
    name: String,
    base: String,
    style: String,
    model: String,
}

fn ttl() -> Duration {
    std::env::var("CHORASTRA_TEST_LOCAL_TTL_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(READINESS_TTL)
}

fn collect_targets(session: &Session, home: &Path, providers: &[Provider]) -> Option<Collected> {
    let excluded = owner_rules(home, "excluded_local_models")?;
    let mut locals = Vec::new();
    let mut targets: HashMap<TargetKey, TargetSpec> = HashMap::new();
    for provider in providers.iter().filter(|p| !p.commercial) {
        let Some((url, style, model)) = local_model(session, &provider.name) else { continue };
        let base = url.split("/api/").next().unwrap_or(&url).split("/v1/").next().unwrap_or(&url).to_owned();
        let key = (base.clone(), style.clone());
        targets.entry(key).or_insert((url, style.clone()));
        locals.push(LocalSpec { name: provider.name.clone(), base, style, model });
    }
    Some(Collected { locals, targets, excluded })
}

fn probe_stale(stale: Vec<(TargetKey, TargetSpec)>, excluded_list: &HashSet<String>) -> Vec<(TargetKey, Vec<String>)> {
    let excluded = |name: &str| excluded_list.contains(&name.to_lowercase());
    std::thread::scope(|scope| {
        let handles: Vec<_> = stale
            .iter()
            .map(|(key, (url, style))| {
                let base = key.0.clone();
                let style = style.clone();
                let ok_url = loopback_parts(url).is_some();
                scope.spawn(move || if ok_url { served(&base, &style, READINESS_PROBE, &excluded).unwrap_or_default() } else { Vec::new() })
            })
            .collect();
        stale.into_iter().zip(handles).map(|((key, _), h)| (key, h.join().unwrap_or_default())).collect()
    })
}

fn readiness_map(locals: &[LocalSpec], entries: &CacheEntries) -> HashMap<String, bool> {
    let mut ready = HashMap::with_capacity(locals.len());
    for local in locals {
        let names = entries.get(&(local.base.clone(), local.style.clone())).map(|(_, v)| v.as_slice()).unwrap_or_default();
        let is_ready =
            names.iter().any(|found| found == &local.model || (local.style == "ollama" && *found == format!("{}:latest", local.model)));
        ready.insert(local.name.clone(), is_ready);
    }
    ready
}

impl LocalReadiness {
    /// Synchronous readiness lookup (used by compaction previews where exact freshness is needed immediately).
    pub fn get(&self, session: &Session, home: &Path, providers: &[Provider]) -> Option<HashMap<String, bool>> {
        let Collected { locals, targets, excluded } = collect_targets(session, home, providers)?;
        let ttl = ttl();
        let at = Instant::now();
        let stale: Vec<(TargetKey, TargetSpec)> = {
            let inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            targets
                .iter()
                .filter(|(key, _)| inner.entries.get(*key).is_none_or(|(ts, _)| at.saturating_duration_since(*ts) >= ttl))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        };
        let probed = if stale.is_empty() { Vec::new() } else { probe_stale(stale, &excluded) };
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let done_at = Instant::now();
        for (key, models) in probed {
            inner.entries.insert(key, (done_at, models));
        }
        inner.entries.retain(|key, _| targets.contains_key(key));
        Some(readiness_map(&locals, &inner.entries))
    }

    /// Non-blocking snapshot for `/api/state`: returns immediately when warm, or refreshes in the background waiting at
    /// most `SHORT_WAIT` if previous values exist (`FIRST_WAIT` on the initial check).
    pub fn snapshot(self: &Arc<Self>, home: &Path) -> Map<String, Value> {
        let Some(session) = Session::open(home) else { return Map::new() };
        let Some(providers) = plans::providers(&session, home) else { return Map::new() };
        let Some(Collected { locals, targets, excluded }) = collect_targets(&session, home, &providers) else { return Map::new() };
        if locals.is_empty() {
            return Map::new();
        }
        let ttl = ttl();
        let at = Instant::now();
        let mut inner = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let stale: Vec<(TargetKey, TargetSpec)> = targets
            .iter()
            .filter(|(key, _)| inner.entries.get(*key).is_none_or(|(ts, _)| at.saturating_duration_since(*ts) >= ttl))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        if !stale.is_empty() {
            let has_cached = targets.keys().all(|key| inner.entries.contains_key(key));
            if !inner.refreshing {
                inner.refreshing = true;
                let this = Arc::clone(self);
                let kept: HashSet<(String, String)> = targets.keys().cloned().collect();
                std::thread::spawn(move || {
                    let excluded_fn = |name: &str| excluded.contains(&name.to_lowercase());
                    std::thread::scope(|scope| {
                        for (key, (url, style)) in stale {
                            let this = Arc::clone(&this);
                            let excluded_ref = &excluded_fn;
                            scope.spawn(move || {
                                let ok_url = loopback_parts(&url).is_some();
                                let models = if ok_url {
                                    served(&key.0, &style, READINESS_PROBE, excluded_ref).unwrap_or_default()
                                } else {
                                    Vec::new()
                                };
                                let mut inner = this.inner.lock().unwrap_or_else(PoisonError::into_inner);
                                inner.entries.insert(key, (Instant::now(), models));
                            });
                        }
                    });
                    let mut inner = this.inner.lock().unwrap_or_else(PoisonError::into_inner);
                    inner.entries.retain(|key, _| kept.contains(key));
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
        readiness_map(&locals, &inner.entries).into_iter().map(|(k, v)| (k, Value::Bool(v))).collect()
    }
}
