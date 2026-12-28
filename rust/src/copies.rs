//! Safety copies of what cannot be made again: the database, the files of each project and the ones attached to messages.
//!
//! A copy is one ZIP. Attachments never change, so each one is saved once, next to the copies, and every copy lists the
//! ones it needs. Settings of this computer are not included.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use crate::clock::{compact, day_of, moment, now};
use crate::config::database;
use crate::db::{Db, Error};
use crate::disk::{self, Draft};
use crate::json::ascii_line;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::send::hash;
use crate::zip::{Reader, Writer};

const DATABASE: &str = "chorastra.db";
/// What the database refers to and is not in it.
const PROJECTS: &str = "proyectos";
const CHAINS: &str = "orquestacion.json";
const ATTACHED: &str = "adjuntos";
const LIST: &str = "adjuntos.json";
const BEFORE_RESTORE: &str = "-before-restore";
const WAIT_MS: i32 = 30_000;
const NEWEST: usize = 3;
const DAYS: usize = 7;
const WEEKS: usize = 4;

/// One at a time, so that two never take the same name.
static MAKING: Mutex<()> = Mutex::new(());

pub struct Copy {
    pub name: String,
    pub made_at: f64,
    pub bytes: u64,
    pub is_before_restore: bool,
}

impl Copy {
    /// Nothing for a file with another name.
    fn of(path: &Path) -> Option<Self> {
        let name = path.file_name()?.to_str()?;
        let stamp = name.strip_prefix("chorastra-")?.strip_suffix(".zip")?;
        let plain = stamp.strip_suffix(BEFORE_RESTORE).unwrap_or(stamp);
        let digits = |range: std::ops::Range<usize>| plain.get(range).filter(|part| part.bytes().all(|b| b.is_ascii_digit()));
        let (year, month, day) = (digits(0..4)?, digits(4..6)?, digits(6..8)?);
        let (hour, minute, second) = (digits(9..11)?, digits(11..13)?, digits(13..15)?);
        let made_at = moment(&format!("{year}-{month}-{day}T{hour}:{minute}:{second}"))?;
        let is_sound = plain.len() == 15 && plain.as_bytes()[8] == b'-';
        let bytes = path.metadata().ok()?.len();
        is_sound.then(|| Copy { name: name.to_owned(), made_at, bytes, is_before_restore: plain.len() < stamp.len() })
    }

    pub fn value(&self) -> Value {
        json!({"name": self.name, "made_at": self.made_at, "bytes": self.bytes, "before_restore": self.is_before_restore})
    }
}

fn folder(home: &Path) -> PathBuf {
    home.join("backups").join("copies")
}

fn saved(home: &Path) -> PathBuf {
    home.join("backups").join("attachments")
}

/// The copies, newest first.
pub fn all(home: &Path) -> Vec<Copy> {
    let files = fs::read_dir(folder(home)).into_iter().flatten().flatten();
    let mut copies: Vec<Copy> = files.filter_map(|entry| Copy::of(&entry.path())).collect();
    copies.sort_by(|a, b| b.made_at.total_cmp(&a.made_at).then_with(|| b.name.cmp(&a.name)));
    copies
}

/// The files below a folder with the name they have from there. Links are not followed, because they can lead outside.
fn below(folder: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> io::Result<()> {
    let entries = match fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        entries => entries?,
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        let name = entry.file_name().into_string().map_err(|_| io::ErrorKind::InvalidFilename)?;
        let name = format!("{prefix}{name}");
        if kind.is_dir() {
            below(&entry.path(), &format!("{name}/"), out)?;
        } else if kind.is_file() {
            out.push((name, entry.path()));
        }
    }
    Ok(())
}

fn files_below(folder: &Path, prefix: &str) -> io::Result<Vec<(String, PathBuf)>> {
    let mut out = Vec::new();
    if !folder.is_symlink() {
        below(folder, prefix, &mut out)?;
    }
    out.sort();
    Ok(out)
}

/// An image is `<fingerprint>.<kind>`, and a text file is `<fingerprint>/<its name>`.
fn is_attachment(name: &str) -> bool {
    let Some((print, rest)) = name.split_at_checked(16) else { return false };
    let is_file = |name: &str| {
        !matches!(name, "." | "..")
            && (1..=120).contains(&name.chars().count())
            && !name.contains(|ch: char| matches!(ch, '/' | '\\' | ':') || ch < ' ')
    };
    print.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && (matches!(rest, ".png" | ".jpg" | ".webp") || rest.strip_prefix('/').is_some_and(is_file))
}

/// An attachment whose name still tells the fingerprint of its content.
fn intact(path: &Path, name: &str) -> Option<Vec<u8>> {
    fs::read(path).ok().filter(|content| hash::short(content) == name[..16])
}

/// Save the attachments that were not saved yet, and tell the names of all.
fn save_attachments(home: &Path) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for (name, path) in files_below(&home.join(ATTACHED), "")? {
        if !is_attachment(&name) {
            continue;
        }
        let copy = saved(home).join(&name);
        if !copy.metadata().is_ok_and(|about| path.metadata().is_ok_and(|now| now.len() == about.len())) {
            let Some(content) = intact(&path, &name) else { continue };
            disk::replace(&copy, &content)?;
        }
        names.push(name);
    }
    Ok(names)
}

/// The attachments that a copy needs. The first copies have no list.
fn listed(zip: &mut Reader<File>) -> io::Result<Vec<String>> {
    let Some(list) = zip.named(LIST)? else { return Ok(Vec::new()) };
    let list: Value = serde_json::from_slice(&list)?;
    let names = list.as_array().into_iter().flatten().filter_map(Value::as_str);
    Ok(names.filter(|name| is_attachment(name)).map(str::to_owned).collect())
}

/// Whether a file is a whole database of this program.
fn check(db: &Db) -> Result<(), Error> {
    if db.query("PRAGMA quick_check", &[])?.first().is_none_or(|row| row[0].text() != "ok") {
        return Err(Error::new("quick_check"));
    }
    db.query("SELECT (SELECT count(*) FROM tasks), (SELECT count(*) FROM attempts)", &[]).map(drop)
}

/// Write one copy, checked before it gets its name.
pub fn make(home: &Path, is_before_restore: bool) -> io::Result<Copy> {
    let _turn = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = folder(home);
    fs::create_dir_all(&folder)?;
    disk::keep_private(&folder);
    let mut at = now();
    let path = loop {
        let stamp = compact(at).ok_or_else(|| io::Error::other("no local time"))?;
        let path = folder.join(format!("chorastra-{stamp}{}.zip", if is_before_restore { BEFORE_RESTORE } else { "" }));
        if !path.exists() {
            break path;
        }
        at += 1.0;
    };
    let (snapshot, _) = Draft::new(&folder, "copy")?;
    {
        let copy = Db::open(snapshot.path(), WAIT_MS)?;
        Db::open(&database(home), WAIT_MS)?.copy_to(&copy)?;
        copy.query("PRAGMA journal_mode=DELETE", &[])?;
        check(&copy)?;
    }
    let attached = save_attachments(home)?;
    let (packed, file) = Draft::new(&folder, "copy")?;
    let mut zip = Writer::new(file);
    zip.add(DATABASE, &fs::read(snapshot.path())?)?;
    for (name, path) in files_below(&home.join(PROJECTS), &format!("{PROJECTS}/"))? {
        zip.add(&name, &fs::read(path)?)?;
    }
    let chains = home.join(CHAINS);
    if chains.is_file() && !chains.is_symlink() {
        zip.add(CHAINS, &fs::read(chains)?)?;
    }
    if !attached.is_empty() {
        zip.add(LIST, ascii_line(&json!(attached)).as_bytes())?;
    }
    let mut file = zip.finish()?;
    file.flush()?;
    drop(file);
    packed.place(&path)?;
    Copy::of(&path).ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// The copies that are no longer needed: beyond the newest three, one per day for a week and one per week for a month.
fn surplus(copies: &[Copy]) -> Vec<&Copy> {
    let (mut days, mut weeks) = (HashSet::new(), HashSet::new());
    let mut is_kept = |at: usize, copy: &Copy| {
        let Some(day) = day_of(copy.made_at) else { return true };
        let week = (day + 3).div_euclid(7);
        let is_first = if days.contains(&day) {
            false
        } else if days.len() < DAYS {
            days.insert(day)
        } else {
            weeks.len() < WEEKS && weeks.insert(week)
        };
        is_first || at < NEWEST
    };
    copies.iter().enumerate().filter(|&(at, copy)| !is_kept(at, copy)).map(|(_, copy)| copy).collect()
}

/// Throw away the copies that are no longer needed, and the attachments that only they had.
pub fn prune(home: &Path) -> io::Result<()> {
    let _turn = MAKING.lock().unwrap_or_else(PoisonError::into_inner);
    for copy in surplus(&all(home)) {
        fs::remove_file(folder(home).join(&copy.name))?;
    }
    let mut needed = HashSet::new();
    for copy in all(home) {
        // Without every list, nothing can be called unneeded.
        let list = File::open(folder(home).join(&copy.name)).and_then(Reader::new).and_then(|mut zip| listed(&mut zip));
        let Ok(list) = list else { return Ok(()) };
        needed.extend(list);
    }
    let saved = saved(home);
    for (name, path) in files_below(&saved, "")? {
        if !needed.contains(&name) {
            fs::remove_file(&path)?;
        }
    }
    for entry in fs::read_dir(saved).into_iter().flatten().flatten() {
        if entry.file_type()?.is_dir() {
            let _ = fs::remove_dir(entry.path()); // only an empty one goes
        }
    }
    Ok(())
}

/// Whether a day has passed since the last copy, and something changed since then.
fn is_due(home: &Path, at: f64) -> bool {
    const DAY: f64 = 86_400.0;
    let changed = |ending: &str| {
        let mut file = database(home).into_os_string();
        file.push(ending);
        let at = Path::new(&file).metadata().and_then(|about| about.modified()).ok()?;
        Some(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64())
    };
    let Some(whole) = changed("") else { return false };
    all(home).first().is_none_or(|last| at - last.made_at >= DAY && changed("-wal").unwrap_or(whole).max(whole) > last.made_at)
}

/// The copy that the app makes by itself while it is open.
pub fn daily(home: &Path) -> io::Result<()> {
    if is_due(home, now()) {
        make(home, false)?;
        prune(home)?;
    }
    Ok(())
}

/// Whether an entry is a file that a copy may bring back. A path that leaves the data folder never is.
fn may_return(name: &str) -> bool {
    let is_sound = !name.contains(['\\', ':', '\0']) && name.split('/').all(|part| !matches!(part, "" | "." | ".."));
    is_sound && (name == CHAINS || name.strip_prefix(PROJECTS).is_some_and(|rest| rest.starts_with('/')))
}

/// Whether a database has all that this one has, so that nothing has to be brought up to date.
fn is_current(old: &Db, present: &Db) -> Option<bool> {
    let read = |db: &Db| {
        let version = db.query("PRAGMA user_version", &[]).ok()?.first()?[0].int();
        let sql = "SELECT m.name, c.name FROM sqlite_master m JOIN pragma_table_info(m.name) c WHERE m.type='table'";
        let columns = db.query(sql, &[]).ok()?.into_iter().map(|row| (row[0].text().to_owned(), row[1].text().to_owned()));
        Some((version, columns.collect::<HashSet<_>>()))
    };
    let ((old_version, old), (version, present)) = (read(old)?, read(present)?);
    Some(old_version == version && old.is_superset(&present))
}

/// Bring back a copy, and tell the name of the one that has what there was. Files that only exist now stay where they
/// are. Outside, nothing when the engine has to decide, and then nothing has changed.
pub fn restore(db: &Db, home: &Path, name: &str) -> Option<io::Result<String>> {
    restore_checked(db, home, name, Texts::of("en")).ok()
}

/// Checked version of `restore` matching `backup.restore` refusals (`backup_err_missing`, `backup_err_busy`,
/// `backup_err_damaged`). Old-schema backups defer to Python for post-restore migration.
pub fn restore_checked(db: &Db, home: &Path, name: &str, texts: &Texts) -> Answer<io::Result<String>> {
    let path = folder(home).join(name);
    if Copy::of(&path).filter(|copy| copy.name == name && path.is_file()).is_none() {
        return Err(Stop::refuse(texts, "backup_err_missing", &[]));
    }
    if !db.query("SELECT 1 FROM attempts WHERE status IN ('queued','starting','running') LIMIT 1", &[]).defer()?.is_empty() {
        return Err(Stop::refuse(texts, "backup_err_busy", &[]));
    }
    let damaged = || Stop::refuse(texts, "backup_err_damaged", &[]);
    let mut zip = Reader::new(File::open(&path).map_err(|_| damaged())?).map_err(|_| damaged())?;
    let (draft, mut file) = Draft::new(&folder(home), "copy").defer()?;
    let db_bytes = zip.named(DATABASE).map_err(|_| damaged())?.ok_or_else(damaged)?;
    file.write_all(&db_bytes).defer()?;
    drop(file);
    let mut files = Vec::new();
    for at in 0..zip.entries.len() {
        if may_return(&zip.entries[at].name) {
            files.push((home.join(&zip.entries[at].name), zip.read(at).map_err(|_| damaged())?));
        }
    }
    let attached = listed(&mut zip).map_err(|_| damaged())?;
    let snapshot = Db::open(draft.path(), WAIT_MS).map_err(|_| damaged())?;
    check(&snapshot).map_err(|_| damaged())?;
    if !is_current(&snapshot, db).defer()? {
        return Err(Stop::Defer);
    }
    let undo = make(home, true).defer()?;
    let bring = || -> io::Result<()> {
        snapshot.copy_to(db)?;
        for (path, content) in &files {
            disk::replace(path, content)?;
        }
        for name in &attached {
            let path = home.join(ATTACHED).join(name);
            if intact(&path, name).is_none()
                && let Some(content) = intact(&saved(home).join(name), name)
            {
                disk::replace(&path, &content)?;
            }
        }
        Ok(())
    };
    let done = bring().map(|()| undo.name);
    drop(snapshot);
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attachments_and_files_are_told_by_their_names() {
        let print = "0123456789abcdef";
        for name in [".png", ".webp", "/a b.txt", "/..x"] {
            assert!(is_attachment(&format!("{print}{name}")), "{name}");
        }
        for name in ["", ".gif", "/", "/.", "/..", "/a/b", "/a\\b", "/a:b", "/a\n", "x.png"] {
            assert!(!is_attachment(&format!("{print}{name}")), "{name}");
        }
        assert!(!is_attachment("0123456789ABCDEF.png") && !is_attachment("short") && !is_attachment("0123456789abcdé.png"));
        assert!(["proyectos/web/ficha.md", "orquestacion.json"].into_iter().all(may_return));
        for name in
            ["config.json", "proyectos", "proyectos/../config.json", "proyectos//x", "proyectosx/a", "/proyectos/a", "proyectos/a:b"]
        {
            assert!(!may_return(name), "{name}");
        }
    }

    #[test]
    fn a_copy_is_due_a_day_later_if_something_changed() {
        let home = std::env::temp_dir().join(format!("chorastra-due-{}", disk::unique().unwrap()));
        fs::create_dir_all(folder(&home)).unwrap();
        let at = |seconds: f64| std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(seconds);
        let write = |path: PathBuf, seconds: f64| File::create(path).unwrap().set_modified(at(seconds)).unwrap();
        let (day, copy) = (86_400.0, 1_800_000_000.0);
        assert!(!is_due(&home, copy), "there is no database");
        write(database(&home), copy + 10.0);
        assert!(is_due(&home, copy), "there is no copy");
        let stamp = compact(copy).unwrap();
        write(folder(&home).join(format!("chorastra-{stamp}.zip")), copy);
        assert_eq!([copy + day - 1.0, copy + day].map(|now| is_due(&home, now)), [false, true]);
        write(database(&home), copy - 10.0);
        assert!(!is_due(&home, copy + day), "nothing changed");
        write(home.join("chorastra.db-wal"), copy + 10.0);
        assert!(is_due(&home, copy + day), "what changed is not in the database yet");
        fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn old_copies_thin_out() {
        let copy =
            |days: f64| Copy { name: days.to_string(), made_at: 1_800_000_000.0 - days * 86_400.0, bytes: 1, is_before_restore: false };
        let copies: Vec<Copy> = (0..200).map(|half| copy(f64::from(half) / 2.0)).collect();
        let gone: HashSet<&str> = surplus(&copies).iter().map(|copy| copy.name.as_str()).collect();
        let kept: Vec<f64> =
            copies.iter().filter(|copy| !gone.contains(copy.name.as_str())).map(|copy| copy.name.parse().unwrap()).collect();
        assert!((11..=13).contains(&kept.len()), "{kept:?}");
        assert!(kept.starts_with(&[0.0, 0.5, 1.0]) && kept.last().is_some_and(|last| (21.0..35.0).contains(last)), "{kept:?}");
    }
}
