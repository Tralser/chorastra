//! Automatic official quota reading while the window is open. Zero tokens.
//!
//! Mirrors `chorastra.quota_refresh.LectorCuotas`: Claude is read every `min(60, intervalo)` seconds and Codex / agy
//! every `intervalo` seconds (`quota_auto_s`, default 300; 0 disables automatic reading). Reading happens only while a
//! heartbeat arrived within `LATIDO_S` seconds (authenticated API requests from an open window).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::access::AccessCache;
use crate::clock;
use crate::config;
use crate::messages::Texts;
use crate::send::antigravity;
use crate::send::client::executable;
use crate::send::quota::{self, Access};
use crate::session::Session;
use crate::text::first;

const CLAUDE_S: f64 = 60.0;
const LATIDO_S: f64 = 90.0;
const READERS: [&str; 3] = ["claude", "codex", "agy"];

#[derive(Clone, Debug)]
struct Reading {
    ts: f64,
    ok: bool,
    error: Option<String>,
}

#[derive(Default)]
struct State {
    visto: f64,
    ultima: HashMap<&'static str, Reading>,
    stopped: bool,
    retry_now: bool,
}

pub struct QuotaReader {
    home: PathBuf,
    clients: Vec<&'static str>,
    intervalo: f64,
    latido: f64,
    access: Arc<AccessCache>,
    state: Mutex<State>,
    wake: Condvar,
}

fn heartbeat_ttl() -> f64 {
    std::env::var("CHORASTRA_TEST_QUOTA_HEARTBEAT_S")
        .ok()
        .and_then(|raw| raw.parse::<f64>().ok())
        .filter(|&secs| secs > 0.0)
        .unwrap_or(LATIDO_S)
}

impl QuotaReader {
    /// Start the background reader thread for all installed official clients.
    pub fn start(home: PathBuf, intervalo: f64, access: Arc<AccessCache>) -> Arc<Self> {
        let clients: Vec<&'static str> = READERS.into_iter().filter(|client| executable(client).is_some()).collect();
        Self::start_with_idle(home, intervalo, heartbeat_ttl(), access, clients)
    }

    /// Start the background reader thread with an explicit idle timeout and client list (reused by the console).
    pub fn start_with_idle(home: PathBuf, intervalo: f64, latido: f64, access: Arc<AccessCache>, clients: Vec<&'static str>) -> Arc<Self> {
        let reader = Arc::new(Self { home, clients, intervalo, latido, access, state: Mutex::default(), wake: Condvar::new() });
        let bg = Arc::clone(&reader);
        let _ = std::thread::Builder::new().name("chorastra-cuotas".into()).spawn(move || bg.run());
        reader
    }

    /// Record an authenticated page poll so background reads stay active while the window is open.
    pub fn heartbeat(&self) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.visto = clock::now();
    }

    /// Drop failed readings so the next pass retries them immediately (e.g. after a language change).
    pub fn retry_failures(&self) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.ultima.retain(|_, reading| reading.ok);
        st.retry_now = true;
        self.wake.notify_all();
    }

    /// Signal the background thread to exit promptly.
    pub fn stop(&self) {
        let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        st.stopped = true;
        self.wake.notify_all();
    }

    fn is_stopped(&self) -> bool {
        self.state.lock().unwrap_or_else(PoisonError::into_inner).stopped
    }

    fn is_open(&self, now: f64) -> bool {
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        now - st.visto <= self.latido
    }

    fn span_for(&self, client: &str) -> f64 {
        if client == "claude" { self.intervalo.min(CLAUDE_S) } else { self.intervalo }
    }

    /// Status payload for `/api/state["cuotas_auto"]`, matching `LectorCuotas.estado()`.
    pub fn state_json(&self) -> Value {
        let now = clock::now();
        let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let abierta = now - st.visto <= self.latido;
        let pendiente = st.ultima.len() < self.clients.len();
        let mut lecturas = Map::new();
        for (&name, reading) in &st.ultima {
            let ts = if reading.ts == 0.0 { Value::from(0) } else { Value::from(reading.ts) };
            lecturas.insert(name.to_owned(), json!({"ts": ts, "ok": reading.ok, "error": reading.error}));
        }
        let intervalo = if self.intervalo.fract() == 0.0 && self.intervalo >= 0.0 && self.intervalo <= i64::MAX as f64 {
            Value::from(self.intervalo as i64)
        } else {
            Value::from(self.intervalo)
        };
        json!({
            "intervalo_s": intervalo,
            "abierta": abierta,
            "pendiente": pendiente,
            "lecturas": lecturas,
        })
    }

    /// Run one pass over due clients when the window is open.
    pub fn pass(&self) {
        if !self.is_open(clock::now()) || self.clients.is_empty() {
            return;
        }
        self.access.check_default(&self.clients);
        for &client in &self.clients {
            if self.is_stopped() {
                break;
            }
            if self.access.known_state(client) == Some(Access::SignedOut) {
                let error = Texts::of(config::language(&self.home)).get("access_signed_out").to_owned();
                let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                st.ultima.insert(client, Reading { ts: 0.0, ok: false, error: Some(error) });
                continue;
            }
            let due = {
                let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                st.ultima.get(client).is_none_or(|prev| clock::now() - prev.ts >= self.span_for(client))
            };
            if !due {
                continue;
            }
            let Some(session) = Session::open(&self.home) else {
                continue;
            };
            let outcome = match client {
                "claude" => quota::refresh_claude(&session),
                "codex" => quota::refresh_codex(&session, |has_plan| self.access.note_plan("codex", has_plan)),
                "agy" => antigravity::refresh(&session),
                _ => continue,
            };
            let reading = match outcome {
                Ok(()) => Reading { ts: clock::now(), ok: true, error: None },
                Err(err) => Reading { ts: clock::now(), ok: false, error: Some(first(&err, 200).to_owned()) },
            };
            let mut st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            st.ultima.insert(client, reading);
        }
    }

    fn run(&self) {
        loop {
            let wait = {
                let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                if st.stopped || !self.home.is_dir() {
                    break;
                }
                let limit = if st.ultima.is_empty() { 2.0 } else { 10.0 };
                Duration::from_secs_f64(self.intervalo.min(limit).max(0.01))
            };
            let st = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let (mut guard, _) =
                self.wake.wait_timeout_while(st, wait, |st| !st.stopped && !st.retry_now).unwrap_or_else(PoisonError::into_inner);
            guard.retry_now = false;
            if guard.stopped || !self.home.is_dir() {
                break;
            }
            drop(guard);
            self.pass();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_failures_drops_only_failed_readings() {
        let reader = QuotaReader {
            home: PathBuf::new(),
            clients: vec!["claude", "agy"],
            intervalo: 300.0,
            latido: 90.0,
            access: Arc::default(),
            state: Mutex::default(),
            wake: Condvar::new(),
        };
        {
            let mut st = reader.state.lock().unwrap();
            st.ultima.insert("claude", Reading { ts: 100.0, ok: true, error: None });
            st.ultima.insert("agy", Reading { ts: 100.0, ok: false, error: Some("err".into()) });
        }
        reader.retry_failures();
        let st = reader.state.lock().unwrap();
        assert!(st.ultima.contains_key("claude"));
        assert!(!st.ultima.contains_key("agy"));
    }
}
