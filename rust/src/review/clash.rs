//! What other agents did at the same time in the same folder, and what changed in it since an agent began: whether it all fits
//! together, and whether the tests still pass when it does.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::{Map, Value, json};

use super::copy::{Work, crosses_link};
use super::diff::File;
use crate::agent::copy::Copy;
use crate::agent::tests::Tests;
use crate::db::Db;
use crate::disk::unique;
use crate::json::is_set;
use crate::messages::Texts;
use crate::send::files::{Rules, git_command};
use crate::text::{first, length};

/// How many of the last works of a folder are looked at.
const MOST: usize = 6;
/// How many of them are tested together with a new one.
const TESTED: usize = 3;
/// How much of what was asked of another work is shown.
const SHOWN: usize = 80;

/// A file that is there or not.
type Content = Option<Vec<u8>>;

/// Another work of the same folder that touches the same files, or that breaks its tests.
#[derive(Clone, Debug, PartialEq)]
pub struct Clash {
    pub task: String,
    pub objective: String,
    /// Both change the same lines of these.
    pub same: Vec<String>,
    /// Both change these, and nothing is lost.
    pub joined: Vec<String>,
    /// How the tests ended with both, when they were run.
    pub tests: Value,
}

impl Clash {
    pub fn json(&self) -> Value {
        json!({"task": self.task, "objective": self.objective, "same": self.same, "joined": self.joined, "tests": self.tests})
    }
}

/// The text that says what happens with another work, and what goes in it.
pub fn told(clash: &Value, texts: &Texts) -> Vec<(String, bool)> {
    let names = |name: &str| {
        let all: Vec<&str> = clash[name].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        all.join(", ")
    };
    let what = clash["objective"].as_str().unwrap_or_default().lines().next().unwrap_or_default();
    let what = if length(what) > SHOWN { format!("{}…", first(what, SHOWN - 1).trim_end()) } else { what.to_owned() };
    let (same, joined, code) = (names("same"), names("joined"), &clash["tests"]["rc"]);
    let mut out = Vec::new();
    if !same.is_empty() {
        out.push((texts.with("clash_same", &[("what", &what), ("files", &same)]), true));
    }
    if !joined.is_empty() {
        out.push((texts.with("clash_joined", &[("what", &what), ("files", &joined)]), false));
    }
    if clash["tests"].is_object() && *code != 0 {
        out.push((texts.with("clash_tests_failed", &[("what", &what)]), true));
    } else if *code == 0 {
        out.push((texts.get("clash_tests_passed").to_owned(), false));
    }
    out
}

/// What changed in the folder since the work began.
pub struct Moved {
    pub path: String,
    /// Both changes can be kept.
    pub joins: bool,
}

/// With `\n` at the end of every line.
pub fn plain(content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len());
    for (at, &byte) in content.iter().enumerate() {
        if byte != b'\r' || content.get(at + 1) != Some(&b'\n') {
            out.push(byte);
        }
    }
    out
}

/// A folder for a moment.
struct Brief(PathBuf);

impl Drop for Brief {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A text with two changes that began at the same place. Nothing when they touch the same lines.
pub fn merged(base: &[u8], new: &[u8], current: &[u8]) -> Option<Vec<u8>> {
    let all = [current, base, new].map(plain);
    if all.iter().any(|content| content.contains(&0)) {
        return None;
    }
    let place = Brief(std::env::temp_dir().join(format!("chorastra-merge-{}", unique().ok()?)));
    std::fs::create_dir_all(&place.0).ok()?;
    crate::disk::keep_private(&place.0);
    let names = ["current", "base", "new"];
    for (name, content) in names.iter().zip(&all) {
        std::fs::write(place.0.join(name), content).ok()?;
    }
    let mut git = git_command(&place.0)?;
    let answer = git.args(["merge-file", "-p", "-q"]).args(names).stdin(Stdio::null()).output().ok()?;
    answer.status.success().then_some(answer.stdout)
}

/// Take a file from how it is to how it is with a change. Nothing when it cannot have both.
fn step(base: &Content, new: &Content, current: &Content) -> Option<Content> {
    let is_same = |one: &Content, other: &Content| match (one, other) {
        (Some(one), Some(other)) => plain(one) == plain(other),
        (None, None) => true,
        _ => false,
    };
    if is_same(current, base) || is_same(current, new) {
        return Some(new.clone());
    }
    let (Some(base), Some(new), Some(current)) = (base, new, current) else { return None };
    merged(base, new, current).map(Some)
}

/// The start and the end of some files of a work.
fn ends(work: &Work, files: &[&File]) -> Option<Vec<(Content, Content)>> {
    let wanted: Vec<(&str, bool)> = files.iter().flat_map(|file| [(file.path.as_str(), true), (file.path.as_str(), false)]).collect();
    let mut found = work.contents(&wanted)?.into_iter();
    files.iter().map(|_| Some((found.next()?, found.next()?))).collect()
}

/// The works of the same folder that the user has not decided about, the last ones first.
fn others(db: &Db, home: &Path, rules: &Rules, work: &Work) -> Vec<Work> {
    let sql = "SELECT id FROM tasks WHERE kind='agent' AND status='completed' AND id<>? ORDER BY created_at DESC, rowid DESC LIMIT 60";
    let mut seen = vec![work.copy.clone()];
    let mut out = Vec::new();
    for row in db.query(sql, &[work.task.as_str().into()]).unwrap_or_default() {
        let Some(other) = Work::of(db, home, rules, row[0].text()) else { continue };
        let is_decided = is_set(other.meta.get("discarded"))
            || is_set(other.meta.get("applied")) && !is_set(other.meta.get("undone").and_then(|undone| undone.get("undone")));
        // The ones of a duel do the same thing, and only one of them stays.
        let duel = |work: &Work| work.meta.get("duel").filter(|duel| is_set(Some(duel))).cloned();
        let is_rival = duel(&other).is_some() && duel(&other) == duel(work);
        if other.folder == work.folder && !is_decided && !is_rival && !seen.contains(&other.copy) {
            seen.push(other.copy.clone());
            out.push(other);
            if out.len() == MOST {
                break;
            }
        }
    }
    out
}

/// The other works that touch the same files, or that do not pass the tests together with this one.
pub fn find(db: &Db, home: &Path, rules: &Rules, work: &Work, files: &[File]) -> Vec<Clash> {
    if files.is_empty() {
        return Vec::new();
    }
    let with = |other: Work| -> Option<Clash> {
        let theirs = other.changes()?;
        let shared: Vec<(&File, &File)> =
            files.iter().filter_map(|file| Some((file, theirs.iter().find(|other| other.path == file.path)?))).collect();
        let (own, their): (Vec<&File>, Vec<&File>) = shared.into_iter().unzip();
        let (mut same, mut joined) = (Vec::new(), Vec::new());
        for ((file, (_, mine)), (base, new)) in own.iter().zip(ends(work, &own)?).zip(ends(&other, &their)?) {
            let is_whole = file.is_link || file.is_module;
            let fits = !is_whole && step(&base, &new, &mine).is_some();
            if fits { &mut joined } else { &mut same }.push(file.path.clone());
        }
        let kept = |meta: &Map<String, Value>, task: &str| meta.get("together").and_then(|all| all.get(task)).cloned();
        let tests = kept(&work.meta, &other.task).or_else(|| kept(&other.meta, &work.task)).unwrap_or_default();
        let is_broken = tests.is_object() && tests["rc"] != 0;
        let says = !same.is_empty() || !joined.is_empty() || is_broken;
        says.then_some(Clash { task: other.task, objective: other.objective, same, joined, tests })
    };
    others(db, home, rules, work).into_iter().filter_map(with).collect()
}

/// The files of a work that changed in the real folder since it began.
pub fn moved(rules: &Rules, work: &Work, files: &[File]) -> Vec<Moved> {
    let files: Vec<&File> = files.iter().filter(|file| !file.is_link && !file.is_module).collect();
    let of = |(file, (base, new)): (&&File, (Content, Content))| {
        let (path, _) = super::copy::target(rules, &work.folder, &file.path)?;
        let current = if path.is_file() { Some(std::fs::read(path).ok()?) } else { None };
        let is_same = |one: &Content| one.as_deref().map(plain) == current.as_deref().map(plain);
        (!is_same(&base) && !is_same(&new)).then(|| Moved { path: file.path.clone(), joins: step(&base, &new, &current).is_some() })
    };
    ends(work, &files).map(|found| files.iter().zip(found).filter_map(of).collect()).unwrap_or_default()
}

/// Run the tests of the project over a copy with the changes of a work and the ones of each of the last others that fit with it.
/// Neither the folder of the user nor their copies are touched.
pub fn test(db: &Db, home: &Path, rules: &Rules, work: &Work, tests: &Tests, kept: &Path, texts: &'static Texts) -> Map<String, Value> {
    let is_broken = |other: &Work| other.meta.get("pruebas").is_some_and(|tests| tests["copia"].is_object() && tests["copia"]["rc"] != 0);
    let mut out = Map::new();
    let has_changes = |other: &Work| other.changes().is_some_and(|files| !files.is_empty());
    for other in others(db, home, rules, work).iter().filter(|other| !is_broken(other) && has_changes(other)).take(TESTED) {
        if let Some(result) = together(home, rules, [other, work], tests, kept, texts) {
            out.insert(other.task.clone(), result);
        }
    }
    out
}

fn together(home: &Path, rules: &Rules, works: [&Work; 2], tests: &Tests, kept: &Path, texts: &'static Texts) -> Option<Value> {
    let work = works[1];
    let inner = work.meta.get("workcopy")?.get("rel").and_then(Value::as_str).unwrap_or_default();
    let copy = Copy::new_checked(rules, home, &work.folder.join(inner), &format!("{}-both", work.task)).ok()?;
    for work in works {
        let files = work.changes()?;
        let files: Vec<&File> = files.iter().collect();
        for (file, (base, new)) in files.iter().zip(ends(work, &files)?) {
            if file.is_link || file.is_module || crosses_link(&copy.place, &file.path.split('/').collect::<Vec<_>>()) {
                return None;
            }
            let path = copy.place.join(&file.path);
            let current = if path.is_file() { Some(std::fs::read(&path).ok()?) } else { None };
            match step(&base, &new, &current)? {
                Some(content) => {
                    std::fs::create_dir_all(path.parent()?).ok()?;
                    std::fs::write(&path, content).ok()?;
                }
                None if path.exists() => std::fs::remove_file(&path).ok()?,
                None => {}
            }
        }
    }
    Some(tests.run(&copy.folder, kept, texts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(lines: &[&str]) -> Vec<u8> {
        lines.iter().flat_map(|line| format!("{line}\n").into_bytes()).collect()
    }

    #[test]
    fn two_changes_are_joined_when_they_are_apart() {
        let base = text(&["a", "b", "c", "d", "e", "f", "g"]);
        let first = text(&["A", "b", "c", "d", "e", "f", "g"]);
        let last = text(&["a", "b", "c", "d", "e", "f", "G"]);
        assert_eq!(merged(&base, &first, &last), Some(text(&["A", "b", "c", "d", "e", "f", "G"])));
        assert_eq!(merged(&base, &first, &text(&["other", "b", "c", "d", "e", "f", "g"])), None);
        // The ends of line of Windows are not a change.
        let windows = String::from_utf8(last).unwrap().replace('\n', "\r\n").into_bytes();
        assert_eq!(merged(&base, &first, &windows), Some(text(&["A", "b", "c", "d", "e", "f", "G"])));
        assert_eq!(merged(b"a\0b", b"a\0c", b"a\0d"), None);
    }

    #[test]
    fn a_file_that_one_deletes_and_the_other_changes_cannot_have_both() {
        let some = |content: &str| Some(content.as_bytes().to_vec());
        assert_eq!(step(&some("a\n"), &None, &some("a\r\n")), Some(None));
        assert_eq!(step(&some("a\n"), &None, &some("b\n")), None);
        assert_eq!(step(&None, &some("a\n"), &some("a\n")), Some(some("a\n")));
        assert_eq!(step(&None, &some("a\n"), &some("b\n")), None);
    }
}
