//! A small, safe layer over the SQLite library of the system. It is the only module that talks to it.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::Path;
use std::ptr;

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
}
