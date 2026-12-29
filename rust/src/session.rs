//! What every answer needs: the database, the settings and the texts.

use std::path::Path;

use serde_json::{Map, Value};

use crate::config;
use crate::db::Db;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::text::is_space;

const WAIT_MS: i32 = 30_000;

/// The open database with the settings and the language of the texts.
pub struct Session {
    pub db: Db,
    pub texts: &'static Texts,
    pub settings: Map<String, Value>,
}

impl Session {
    /// Only with sound settings and an up-to-date database: the engine creates, migrates and explains the rest.
    pub fn open(home: &Path) -> Option<Self> {
        Self::open_checked(home).ok()
    }

    /// Open the database and validate `config.json`, bootstrapping or migrating older schemas natively.
    pub fn open_checked(home: &Path) -> Answer<Self> {
        let db_path = config::database(home);
        if !db_path.exists() {
            crate::db::ensure_db(home);
        }
        let db = Db::open(&db_path, WAIT_MS).defer()?;
        if let Err(err) = db.query("SELECT 1 FROM sqlite_master LIMIT 1", &[]) {
            let shown = db_path.to_string_lossy();
            return Err(Stop::install(home, "cli_err_db_corrupt", &[("path", &shown), ("error", &err.to_string())]));
        }
        let has = |table: &str, column: &str| db.columns(table).iter().any(|name| name == column);
        let ver = db.query("PRAGMA user_version", &[]).ok().and_then(|r| r.first().map(|row| row[0].int())).unwrap_or(0);
        if ver < 1
            || !(has("tasks", "meta")
                && has("attempts", "superseded_by")
                && has("session_fork", "parent")
                && has("notes", "state")
                && has("session_meta", "estado"))
        {
            crate::db::migrate_db(&db, &db_path, home)?;
        }
        if !home.join("config.json").exists() {
            crate::db::ensure_config(home);
        }
        let settings = config::checked(home)?;
        Ok(Session { db, texts: Texts::of(config::language(home)), settings })
    }

    /// Below this percentage a plan is kept for the user.
    pub fn reserve(&self) -> Option<f64> {
        self.settings.get("quota_reserve_pct").map_or(Some(5.0), Value::as_f64)
    }

    pub fn status(&self, status: &str) -> String {
        let status = status.trim_matches(is_space);
        let known = status.to_lowercase();
        match known.as_str() {
            "cancelled" | "completed" | "failed" | "interrupted" | "partial" | "queued" | "rate_limited" | "running" | "succeeded"
            | "timeout" | "waiting_quota" => self.texts.get(&format!("cli_status_{known}")).to_owned(),
            _ => status.to_owned(),
        }
    }
}
