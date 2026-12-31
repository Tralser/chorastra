//! A small, safe layer over the SQLite library of the system. It is the only module that talks to it.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::fs;
use std::path::Path;
use std::ptr;

use serde_json::{Value, json};

use crate::config;
use crate::disk;

#[repr(C)]
struct Connection {
    _private: [u8; 0],
}
#[repr(C)]
struct Statement {
    _private: [u8; 0],
}
#[repr(C)]
struct Backup {
    _private: [u8; 0],
}

// Windows ships SQLite as winsqlite3.dll; other systems provide libsqlite3.
#[cfg_attr(windows, link(name = "winsqlite3", kind = "raw-dylib"))]
#[cfg_attr(not(windows), link(name = "sqlite3"))]
unsafe extern "C" {
    fn sqlite3_open_v2(path: *const c_char, db: *mut *mut Connection, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close(db: *mut Connection) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Connection, ms: c_int) -> c_int;
    fn sqlite3_errmsg(db: *mut Connection) -> *const c_char;
    fn sqlite3_prepare_v2(
        db: *mut Connection,
        sql: *const c_char,
        bytes: c_int,
        out: *mut *mut Statement,
        tail: *mut *const c_char,
    ) -> c_int;
    fn sqlite3_finalize(statement: *mut Statement) -> c_int;
    fn sqlite3_step(statement: *mut Statement) -> c_int;
    fn sqlite3_bind_null(statement: *mut Statement, at: c_int) -> c_int;
    fn sqlite3_bind_int64(statement: *mut Statement, at: c_int, value: i64) -> c_int;
    fn sqlite3_bind_double(statement: *mut Statement, at: c_int, value: f64) -> c_int;
    fn sqlite3_bind_text(statement: *mut Statement, at: c_int, text: *const c_char, bytes: c_int, free: *const c_void) -> c_int;
    fn sqlite3_column_count(statement: *mut Statement) -> c_int;
    fn sqlite3_column_type(statement: *mut Statement, at: c_int) -> c_int;
    fn sqlite3_column_int64(statement: *mut Statement, at: c_int) -> i64;
    fn sqlite3_column_double(statement: *mut Statement, at: c_int) -> f64;
    fn sqlite3_column_text(statement: *mut Statement, at: c_int) -> *const u8;
    fn sqlite3_column_bytes(statement: *mut Statement, at: c_int) -> c_int;
    fn sqlite3_backup_init(to: *mut Connection, name: *const c_char, from: *mut Connection, named: *const c_char) -> *mut Backup;
    fn sqlite3_backup_step(backup: *mut Backup, pages: c_int) -> c_int;
    fn sqlite3_backup_finish(backup: *mut Backup) -> c_int;
}

const OK: c_int = 0;
const BUSY: c_int = 5;
const LOCKED: c_int = 6;
const ROW: c_int = 100;
const DONE: c_int = 101;
const READ_ONLY: c_int = 0x1;
const READ_WRITE: c_int = 0x2;
const CREATE: c_int = 0x4;

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
}

impl Cell {
    pub fn text(&self) -> &str {
        match self {
            Cell::Text(text) => text,
            _ => "",
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Cell::Int(n) => Some(*n as f64),
            Cell::Real(n) => Some(*n),
            _ => None,
        }
    }

    pub fn int(&self) -> i64 {
        match self {
            Cell::Int(n) => *n,
            _ => 0,
        }
    }
}

impl From<&str> for Cell {
    fn from(text: &str) -> Self {
        Cell::Text(text.to_owned())
    }
}

pub type Row = Vec<Cell>;

/// Why a statement could not run, in SQLite's words.
#[derive(Debug)]
pub struct Error(String);

impl Error {
    pub fn new(why: impl Into<String>) -> Self {
        Error(why.into())
    }
}

impl std::error::Error for Error {}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        std::io::Error::other(error.0)
    }
}

pub struct Db(*mut Connection);

impl Db {
    /// Open an existing database read-only.
    pub fn open_readonly(path: &Path, wait_ms: i32) -> Result<Self, Error> {
        Self::open_with(path, wait_ms, READ_ONLY)
    }

    /// Open an existing database.
    pub fn open(path: &Path, wait_ms: i32) -> Result<Self, Error> {
        Self::open_with(path, wait_ms, READ_WRITE)
    }

    /// Open a database, creating an empty file when there is none.
    pub fn open_or_create(path: &Path, wait_ms: i32) -> Result<Self, Error> {
        Self::open_with(path, wait_ms, READ_WRITE | CREATE)
    }

    fn open_with(path: &Path, wait_ms: i32, flags: c_int) -> Result<Self, Error> {
        let name = path.to_str().and_then(|p| CString::new(p).ok()).ok_or_else(|| Error("path".into()))?;
        let mut db = ptr::null_mut();
        // SAFETY: `name` outlives the call. SQLite sets `db` even on failure, and `Db` closes it in every case.
        let code = unsafe { sqlite3_open_v2(name.as_ptr(), &mut db, flags, ptr::null()) };
        let db = Db(db);
        if code != OK {
            return Err(db.error());
        }
        // SAFETY: the connection is open.
        unsafe { sqlite3_busy_timeout(db.0, wait_ms) };
        Ok(db)
    }

    fn error(&self) -> Error {
        if self.0.is_null() {
            return Error("out of memory".into());
        }
        // SAFETY: SQLite returns a valid string that is copied before any other call.
        Error(unsafe { CStr::from_ptr(sqlite3_errmsg(self.0)) }.to_string_lossy().into_owned())
    }

    /// Run one statement and return all its rows.
    pub fn query(&self, sql: &str, args: &[Cell]) -> Result<Vec<Row>, Error> {
        let mut raw = ptr::null_mut();
        // SAFETY: the text and its length are passed together, and `raw` is only used when the call succeeds.
        if unsafe { sqlite3_prepare_v2(self.0, sql.as_ptr().cast(), length(sql)?, &mut raw, ptr::null_mut()) } != OK {
            return Err(self.error());
        }
        let statement = Prepared(raw);
        for (cell, at) in args.iter().zip(1..) {
            // SAFETY: `args` outlives the statement, so SQLite may read the texts without copying them (null destructor).
            let code = unsafe {
                match cell {
                    Cell::Null => sqlite3_bind_null(raw, at),
                    Cell::Int(n) => sqlite3_bind_int64(raw, at, *n),
                    Cell::Real(n) => sqlite3_bind_double(raw, at, *n),
                    Cell::Text(text) => sqlite3_bind_text(raw, at, text.as_ptr().cast(), length(text)?, ptr::null()),
                }
            };
            if code != OK {
                return Err(self.error());
            }
        }
        let mut rows = Vec::new();
        loop {
            // SAFETY: the statement is valid until `statement` is dropped.
            match unsafe { sqlite3_step(raw) } {
                ROW => rows.push(statement.row()),
                DONE => return Ok(rows),
                _ => return Err(self.error()),
            }
        }
    }

    /// How many rows the last change touched.
    pub fn changed(&self) -> Result<i64, Error> {
        Ok(self.query("SELECT changes()", &[])?.first().map_or(0, |row| row[0].int()))
    }

    /// Put everything it has in another database, instead of what that one had. It is one moment of it, even while
    /// something is being written.
    pub fn copy_to(&self, other: &Db) -> Result<(), Error> {
        const MAIN: *const c_char = c"main".as_ptr();
        // SAFETY: both connections are open and outlive the backup, which is finished once and not used afterwards.
        unsafe {
            let backup = sqlite3_backup_init(other.0, MAIN, self.0, MAIN);
            if backup.is_null() {
                return Err(other.error());
            }
            let mut tries = 0;
            while matches!(sqlite3_backup_step(backup, -1), BUSY | LOCKED) && tries < 120 {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            if sqlite3_backup_finish(backup) == OK { Ok(()) } else { Err(other.error()) }
        }
    }

    pub fn columns(&self, table: &str) -> Vec<String> {
        let rows = self.query("SELECT name FROM pragma_table_info(?)", &[table.into()]).unwrap_or_default();
        rows.iter().map(|row| row[0].text().to_owned()).collect()
    }
}

const SCHEMA_STATEMENTS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS tasks (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        objective TEXT NOT NULL,
        status TEXT NOT NULL,
        parent_id TEXT,
        created_at REAL NOT NULL,
        updated_at REAL NOT NULL,
        cancel_requested INTEGER NOT NULL DEFAULT 0,
        meta TEXT NOT NULL DEFAULT '{}'
    )",
    "CREATE TABLE IF NOT EXISTS attempts (
        id TEXT PRIMARY KEY,
        task_id TEXT NOT NULL REFERENCES tasks(id),
        provider TEXT NOT NULL,
        model TEXT,
        simulated INTEGER NOT NULL DEFAULT 0,
        status TEXT NOT NULL,
        prompt_sha TEXT, prompt_chars INTEGER,
        native_id TEXT, pid INTEGER, owner_pid INTEGER, superseded_by TEXT,
        started_at REAL, ended_at REAL, duration_s REAL,
        output TEXT, error_class TEXT, error TEXT, exit_code INTEGER,
        usage TEXT NOT NULL DEFAULT '{}'
    )",
    "CREATE TABLE IF NOT EXISTS events (
        seq INTEGER PRIMARY KEY AUTOINCREMENT,
        ts REAL NOT NULL, task_id TEXT, attempt_id TEXT, type TEXT NOT NULL, data TEXT NOT NULL DEFAULT '{}'
    )",
    "CREATE TABLE IF NOT EXISTS quota_obs (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        provider TEXT NOT NULL, scope TEXT, window TEXT, unit TEXT,
        remaining REAL, resets_at TEXT, state TEXT NOT NULL,
        source TEXT NOT NULL, observed_at REAL NOT NULL, raw TEXT
    )",
    "CREATE TABLE IF NOT EXISTS accounts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        provider TEXT NOT NULL, label TEXT, fingerprint TEXT, confirmed INTEGER NOT NULL,
        source TEXT NOT NULL, observed_at REAL NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS chat_compaction (
        project TEXT NOT NULL, session TEXT NOT NULL, task_id TEXT NOT NULL REFERENCES tasks(id),
        PRIMARY KEY (project, session)
    )",
    "CREATE TABLE IF NOT EXISTS project_model_preferences (
        project TEXT NOT NULL, mode TEXT NOT NULL, selection TEXT NOT NULL,
        PRIMARY KEY (project, mode)
    )",
    "CREATE TABLE IF NOT EXISTS project_templates (
        project TEXT NOT NULL, name_key TEXT NOT NULL, name TEXT NOT NULL, body TEXT NOT NULL,
        PRIMARY KEY (project, name_key)
    )",
    "CREATE TABLE IF NOT EXISTS scheduled (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        project TEXT NOT NULL, session TEXT NOT NULL, kind TEXT NOT NULL, body TEXT NOT NULL, objective TEXT NOT NULL,
        provider TEXT, due_at REAL NOT NULL, first_due_at REAL NOT NULL, created_at REAL NOT NULL,
        state TEXT NOT NULL DEFAULT 'waiting',
        error TEXT, spare INTEGER NOT NULL DEFAULT 0
    )",
    "CREATE TABLE IF NOT EXISTS notes (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        kind TEXT NOT NULL,
        text TEXT NOT NULL, ref TEXT, created_at REAL NOT NULL, closed_at REAL,
        project TEXT NOT NULL DEFAULT 'chorastra',
        state TEXT NOT NULL DEFAULT 'active',
        source TEXT
    )",
    "CREATE TABLE IF NOT EXISTS session_summary (
        project TEXT NOT NULL,
        session TEXT NOT NULL,
        upto TEXT NOT NULL,
        covered INTEGER NOT NULL,
        text TEXT NOT NULL,
        source TEXT NOT NULL,
        updated_at REAL NOT NULL,
        PRIMARY KEY (project, session)
    )",
    "CREATE TABLE IF NOT EXISTS session_meta (
        project TEXT NOT NULL,
        session TEXT NOT NULL,
        title TEXT,
        pinned INTEGER NOT NULL DEFAULT 0,
        updated_at REAL NOT NULL,
        estado TEXT,
        PRIMARY KEY(project, session)
    )",
    "CREATE TABLE IF NOT EXISTS session_fork (
        project TEXT NOT NULL, session TEXT NOT NULL, parent TEXT NOT NULL, upto REAL NOT NULL,
        from_task TEXT, include INTEGER NOT NULL, created_at REAL NOT NULL,
        PRIMARY KEY(project, session)
    )",
];

fn ensure_home_dir(home: &Path) {
    let _ = fs::create_dir_all(home);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(home, fs::Permissions::from_mode(0o700));
    }
}

/// Write the default `config.json` if missing, matching `chorastra.policy.load_config`.
pub fn ensure_config(home: &Path) {
    ensure_home_dir(home);
    let cfg_path = home.join("config.json");
    if !cfg_path.exists() {
        let default_cfg = json!({
            "allow_commercial": false,
            "auto_commercial": false,
            "context_char_budget": 60000,
            "quota_reserve_pct": 5,
            "timeout_s": 600,
            "local_models": [],
            "providers": {
                "codex": {"enabled": true, "data": ["public", "synthetic", "personal"]},
                "agy": {"enabled": true, "data": ["public", "synthetic", "personal"]},
                "agy-claude": {"enabled": true, "data": ["public", "synthetic", "personal"], "auto": false},
                "claude": {"enabled": true, "data": ["public", "synthetic", "personal"]},
            }
        });
        let raw = crate::json::pretty(&default_cfg);
        let text = if cfg!(windows) { raw.replace('\n', "\r\n") } else { raw };
        let _ = disk::replace(&cfg_path, text.as_bytes());
    }
}

/// Create and initialize `chorastra.db` with the current schema if missing.
pub fn ensure_db(home: &Path) {
    ensure_home_dir(home);
    let db_path = config::database(home);
    let Ok(db) = Db::open_or_create(&db_path, 30_000) else {
        return;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600));
    }
    let _ = db.query("PRAGMA journal_mode=WAL", &[]);
    for sql in SCHEMA_STATEMENTS {
        if db.query(sql, &[]).is_err() {
            return;
        }
    }
    let add_cols = |table: &str, additions: &[(&str, &str)]| {
        let existing = db.columns(table);
        for (col, ddl) in additions {
            if !existing.iter().any(|name| name == col) {
                let _ = db.query(&format!("ALTER TABLE {table} ADD COLUMN {ddl}"), &[]);
            }
        }
    };
    add_cols("attempts", &[("owner_pid", "owner_pid INTEGER"), ("superseded_by", "superseded_by TEXT")]);
    add_cols(
        "notes",
        &[
            ("project", "project TEXT NOT NULL DEFAULT 'chorastra'"),
            ("state", "state TEXT NOT NULL DEFAULT 'active'"),
            ("source", "source TEXT"),
        ],
    );
    add_cols("session_meta", &[("estado", "estado TEXT")]);
    add_cols("scheduled", &[("spare", "spare INTEGER NOT NULL DEFAULT 0")]);
    if let Ok(ver) = db.query("PRAGMA user_version", &[])
        && ver.first().is_some_and(|r| r[0].int() == 0)
        && db.query("SELECT 1 FROM tasks LIMIT 1", &[]).is_ok_and(|r| r.is_empty())
    {
        let _ = db.query("PRAGMA user_version = 1", &[]);
    }
}

/// Ensure all tables/columns exist and run idempotent task-metadata migration (matching `Store._prepare` and
/// `task_metadata.migrate_task_metadata`).
pub fn migrate_db(db: &Db, db_path: &Path, home: &Path) -> crate::outcome::Answer<()> {
    let corrupt = |err: Error| {
        let shown = db_path.to_string_lossy();
        crate::outcome::Stop::install(home, "cli_err_db_corrupt", &[("path", &shown), ("error", &err.to_string())])
    };
    let _ = db.query("PRAGMA journal_mode=WAL", &[]);
    for sql in SCHEMA_STATEMENTS {
        db.query(sql, &[]).map_err(&corrupt)?;
    }
    let add_cols = |table: &str, additions: &[(&str, &str)]| -> crate::outcome::Answer<()> {
        let existing = db.columns(table);
        for (col, ddl) in additions {
            if !existing.iter().any(|name| name == col) {
                db.query(&format!("ALTER TABLE {table} ADD COLUMN {ddl}"), &[]).map_err(&corrupt)?;
            }
        }
        Ok(())
    };
    add_cols("attempts", &[("owner_pid", "owner_pid INTEGER"), ("superseded_by", "superseded_by TEXT")])?;
    add_cols(
        "notes",
        &[
            ("project", "project TEXT NOT NULL DEFAULT 'chorastra'"),
            ("state", "state TEXT NOT NULL DEFAULT 'active'"),
            ("source", "source TEXT"),
        ],
    )?;
    add_cols("session_meta", &[("estado", "estado TEXT")])?;
    add_cols("scheduled", &[("spare", "spare INTEGER NOT NULL DEFAULT 0")])?;
    migrate_task_metadata(db, db_path, home)
}

fn canonical_plan(plan: &serde_json::Map<String, Value>) -> Option<Value> {
    if plan.contains_key("steps") {
        return None;
    }
    let old_steps = plan.get("pasos")?.as_array()?;
    let mapping = [
        ("n", "number"),
        ("ejecutor", "executor"),
        ("ejecutor_asignado", "executor_assigned"),
        ("tipo", "type"),
        ("tarea", "task"),
        ("valido", "valid"),
        ("motivo", "reason"),
    ];
    let mut steps = Vec::with_capacity(old_steps.len());
    for step in old_steps {
        let obj = step.as_object()?;
        let mut out = serde_json::Map::new();
        for (old_k, new_k) in mapping {
            if let Some(v) = obj.get(old_k) {
                out.insert(new_k.to_owned(), v.clone());
            }
        }
        steps.push(Value::Object(out));
    }
    let mut updated = plan.clone();
    updated.insert("steps".to_owned(), Value::Array(steps));
    Some(Value::Object(updated))
}

fn migrate_task_metadata(db: &Db, db_path: &Path, home: &Path) -> crate::outcome::Answer<()> {
    let corrupt = |err: Error| {
        let shown = db_path.to_string_lossy();
        crate::outcome::Stop::install(home, "cli_err_db_corrupt", &[("path", &shown), ("error", &err.to_string())])
    };
    let version = db.query("PRAGMA user_version", &[]).map_err(&corrupt)?.first().map_or(0, |row| row[0].int());
    if version >= 1 {
        return Ok(());
    }
    db.query("BEGIN IMMEDIATE", &[]).map_err(&corrupt)?;
    let result = (|| -> crate::outcome::Answer<()> {
        let ver = db.query("PRAGMA user_version", &[]).map_err(&corrupt)?.first().map_or(0, |row| row[0].int());
        if ver >= 1 {
            return Ok(());
        }
        let rows = db.query("SELECT id, kind, meta FROM tasks WHERE kind IN ('agent', 'plan')", &[]).map_err(&corrupt)?;
        let mut changes: Vec<(String, String)> = Vec::new();
        for row in rows {
            let (id, kind, raw_meta) = (row[0].text(), row[1].text(), row[2].text());
            let Ok(Value::Object(mut meta)) = serde_json::from_str::<Value>(raw_meta) else {
                continue;
            };
            if kind == "plan" {
                if let Some(old_plan) = meta.get("plan").and_then(Value::as_object)
                    && let Some(new_plan) = canonical_plan(old_plan)
                {
                    meta.insert("plan".to_owned(), new_plan);
                    changes.push((crate::json::line(&Value::Object(meta)), id.to_owned()));
                }
                continue;
            }
            let mut changed = false;
            if !meta.contains_key("project")
                && let Some(proj) = meta.get("proyecto").and_then(Value::as_str).filter(|s| !s.is_empty())
            {
                meta.insert("project".to_owned(), proj.into());
                changed = true;
            }
            if !meta.contains_key("mode")
                && let Some(mode) = meta.get("modo").and_then(Value::as_str)
            {
                let canonical = match mode {
                    "preguntar" => Some("ask"),
                    "lectura" => Some("read"),
                    "edicion" => Some("edit"),
                    "plan" => Some("plan"),
                    _ => None,
                };
                if let Some(canonical) = canonical {
                    meta.insert("mode".to_owned(), canonical.into());
                    changed = true;
                }
            }
            if changed {
                changes.push((crate::json::line(&Value::Object(meta)), id.to_owned()));
            }
        }
        if !changes.is_empty() {
            backup_before_metadata_migration(db_path, home)?;
            for (meta_json, id) in changes {
                db.query("UPDATE tasks SET meta = ? WHERE id = ?", &[Cell::Text(meta_json), Cell::Text(id)]).map_err(&corrupt)?;
            }
        }
        db.query("PRAGMA user_version = 1", &[]).map_err(&corrupt)?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            let _ = db.query("COMMIT", &[]);
            Ok(())
        }
        Err(err) => {
            let _ = db.query("ROLLBACK", &[]);
            Err(err)
        }
    }
}

fn backup_before_metadata_migration(db_path: &Path, home: &Path) -> crate::outcome::Answer<()> {
    let parent = db_path.parent().unwrap_or(home);
    let mut backup_name = db_path.file_name().unwrap_or_default().to_os_string();
    backup_name.push(".before-task-metadata");
    let backup_path = parent.join(backup_name);
    let fail = |e: String| crate::outcome::Stop::install(home, "task_metadata_backup_error", &[("error", &e)]);
    let (draft, file) = disk::Draft::new(parent, "task-metadata").map_err(|e| fail(e.to_string()))?;
    drop(file);
    let source = Db::open_readonly(db_path, 30_000).map_err(|e| fail(e.to_string()))?;
    let target = Db::open_or_create(draft.path(), 30_000).map_err(|e| fail(e.to_string()))?;
    source.copy_to(&target).map_err(|e| fail(e.to_string()))?;
    let _ = target.query("PRAGMA journal_mode=DELETE", &[]);
    drop(target);
    drop(source);
    draft.place(&backup_path).map_err(|e| fail(e.to_string()))
}

/// Ensure a server data directory has `config.json` and an initialized SQLite schema so the app starts cleanly.
/// Errors on corrupt existing files are ignored so routes report them normally.
pub fn prepare_home(home: &Path) {
    ensure_config(home);
    ensure_db(home);
}

impl Drop for Db {
    fn drop(&mut self) {
        // SAFETY: every statement was finalized before; closing a null connection does nothing.
        unsafe { sqlite3_close(self.0) };
    }
}

fn length(text: &str) -> Result<c_int, Error> {
    c_int::try_from(text.len()).map_err(|_| Error("too long".into()))
}

struct Prepared(*mut Statement);

impl Prepared {
    fn row(&self) -> Row {
        // SAFETY: called only after a step returned a row. A text pointer is valid until the next step, and it is
        // copied here with the length SQLite gives for it.
        unsafe {
            (0..sqlite3_column_count(self.0))
                .map(|at| match sqlite3_column_type(self.0, at) {
                    1 => Cell::Int(sqlite3_column_int64(self.0, at)),
                    2 => Cell::Real(sqlite3_column_double(self.0, at)),
                    5 => Cell::Null,
                    _ => {
                        let text = sqlite3_column_text(self.0, at);
                        let bytes = sqlite3_column_bytes(self.0, at);
                        if text.is_null() || bytes <= 0 {
                            return Cell::Text(String::new());
                        }
                        let bytes = std::slice::from_raw_parts(text, bytes as usize);
                        Cell::Text(String::from_utf8_lossy(bytes).into_owned())
                    }
                })
                .collect()
        }
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        // SAFETY: the statement was prepared by SQLite and is finalized once.
        unsafe { sqlite3_finalize(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_come_back_as_they_went_in() {
        let db = Db::open_or_create(Path::new(":memory:"), 0).unwrap();
        let sent = vec![Cell::Null, Cell::Int(-7), Cell::Real(0.1), "ñ → 星".into(), "".into()];
        assert_eq!(db.query("SELECT ?, ?, ?, ?, ?", &sent).unwrap(), [sent]);
        assert_eq!(db.query("SELECT * FROM missing", &[]).unwrap_err().to_string(), "no such table: missing");
        assert!(Db::open(Path::new("no/such/file.db"), 0).is_err());
    }

    #[test]
    fn a_whole_database_can_be_copied() {
        let [one, other] = [0, 1].map(|_| Db::open_or_create(Path::new(":memory:"), 0).unwrap());
        for (db, sql) in [(&one, "CREATE TABLE a AS SELECT 7 x"), (&other, "CREATE TABLE b AS SELECT 8 x")] {
            db.query(sql, &[]).unwrap();
        }
        one.copy_to(&other).unwrap();
        assert_eq!(other.query("SELECT x FROM a", &[]).unwrap(), [[Cell::Int(7)]]);
        assert!(other.query("SELECT x FROM b", &[]).is_err());
        other.query("BEGIN IMMEDIATE", &[]).unwrap();
        assert!(one.copy_to(&other).is_err());
    }

    #[test]
    fn prepare_home_bootstraps_config_and_all_tables() {
        let dir = std::env::temp_dir().join(format!("chorastra-prepare-home-{}", disk::unique().unwrap()));
        prepare_home(&dir);
        assert!(dir.join("config.json").is_file());
        let db = Db::open(&config::database(&dir), 1000).unwrap();
        let tables: Vec<String> = db
            .query("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name", &[])
            .unwrap()
            .into_iter()
            .map(|r| r[0].text().to_owned())
            .collect();
        for expected in [
            "accounts",
            "attempts",
            "chat_compaction",
            "events",
            "notes",
            "project_model_preferences",
            "project_templates",
            "quota_obs",
            "scheduled",
            "session_fork",
            "session_meta",
            "session_summary",
            "tasks",
        ] {
            assert!(tables.iter().any(|t| t == expected), "missing table {expected} in {tables:?}");
        }
        assert_eq!(db.query("PRAGMA user_version", &[]).unwrap()[0][0].int(), 1);
        prepare_home(&dir);
        drop(db);
        let _ = fs::remove_dir_all(&dir);
    }
}
