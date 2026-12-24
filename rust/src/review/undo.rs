//! Putting back what was applied, without touching what the user has changed since.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::apply::is_safe;
use super::copy::{Work, target};
use crate::clock::now;
use crate::db::Db;
use crate::disk;
use crate::json::{is_set, object, pretty};
use crate::send::files::{Rules, inner_path, real};
use crate::send::hash;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Restore,
    Recreate,
    Delete,
    Nothing,
    Conflict,
}

impl Action {
    fn name(self) -> &'static str {
        match self {
            Action::Restore => "restore",
            Action::Recreate => "recreate",
            Action::Delete => "delete",
            Action::Nothing => "noop",
            Action::Conflict => "conflict",
        }
    }
}

pub struct Item {
    pub path: String,
    pub action: Action,
    pub reason: &'static str,
    target: PathBuf,
    before: Option<Vec<u8>>,
}

pub struct Undo {
    pub items: Vec<Item>,
    name: String,
    folder: PathBuf,
    manifest: Map<String, Value>,
    new_folders: Vec<PathBuf>,
}

/// The last task that was applied and not undone, and its checkpoint.
pub fn last(db: &Db) -> Option<String> {
    for row in db.query("SELECT id, meta FROM tasks WHERE kind='agent' ORDER BY updated_at DESC", &[]).ok()? {
        let meta = object(&row[1])?;
        let of = |part: &str, name: &str| is_set(meta.get(part).and_then(|part| part.get(name)));
        if of("applied", "checkpoint") && !of("undone", "undone") {
            return Some(row[0].text().to_owned());
        }
    }
    None
}

/// What was kept of a file, if it is still the same.
fn kept(folder: &Path, name: Option<&Value>) -> Option<Vec<u8>> {
    let digest = name?.as_str()?.strip_prefix("blobs/").filter(|name| name.len() == 64 && is_safe(name))?;
    let (path, _) = inner_path(folder, &format!("blobs/{digest}"))?;
    std::fs::read(path).ok().filter(|content| hash::whole(content) == digest)
}

/// What to do with one file: what it was, what was applied and what there is now decide it.
fn decide(before: Option<&str>, after: Option<&str>, present: Option<&str>, has_backup: impl FnOnce() -> bool) -> (Action, &'static str) {
    let or_missing = |action, has_backup: bool| if has_backup { (action, "") } else { (Action::Conflict, "missing_backup") };
    match (before, after, present) {
        (Some(_), Some(after), Some(present)) if present == after => or_missing(Action::Restore, has_backup()),
        (None, Some(after), Some(present)) if present == after => (Action::Delete, ""),
        (Some(_), None, None) => or_missing(Action::Recreate, has_backup()),
        (before, _, present) if before == present => (Action::Nothing, "already_reverted"),
        (Some(_), Some(_), None) => (Action::Conflict, "deleted_by_user"),
        (Some(_), None, Some(_)) => (Action::Conflict, "recreated_by_user"),
        (None, None, _) => (Action::Nothing, "already_reverted"),
        _ => (Action::Conflict, "modified_by_user"),
    }
}

impl Undo {
    pub fn read(work: &Work, home: &Path, rules: &Rules) -> Option<Self> {
        let name = work.meta.get("applied")?.get("checkpoint")?.as_str()?;
        let (task, moment) = name.split_once('/').filter(|(task, moment)| is_safe(task) && is_safe(moment))?;
        let root = real(home)?.join("checkpoints");
        let (folder, _) = inner_path(&root, &format!("{task}/{moment}")).filter(|_| !root.is_symlink())?;
        let (path, _) = inner_path(&folder, "manifest.json")?;
        let Value::Object(manifest) = serde_json::from_slice(&std::fs::read(path).ok()?).ok()? else { return None };
        if real(Path::new(manifest.get("folder")?.as_str()?))? != work.folder {
            return None;
        }
        let mut items = Vec::new();
        for entry in manifest.get("entries")?.as_array()? {
            let (path, name) = target(rules, &work.folder, entry.get("path")?.as_str()?)?;
            let side = |exists: &str, digest: &str| -> Option<Option<&str>> {
                if entry.get(exists)?.as_bool()? { entry.get(digest)?.as_str().map(Some) } else { Some(None) }
            };
            let (before, after) = (side("existed_before", "before_sha256")?, side("after_exists", "after_sha256")?);
            if path.is_dir() {
                items.push(Item { path: name, action: Action::Conflict, reason: "replaced_with_dir", target: path, before: None });
                continue;
            }
            let present = if path.exists() { Some(hash::whole(std::fs::read(&path).ok()?)) } else { None };
            let backup = kept(&folder, entry.get("before_blob"));
            let (action, reason) = decide(before, after, present.as_deref(), || backup.is_some());
            items.push(Item { path: name, action, reason, target: path, before: backup });
        }
        let folders = manifest.get("created_dirs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let new_folders = folders.filter_map(|name| Some(target(rules, &work.folder, name)?.0)).collect();
        Some(Undo { items, name: name.to_owned(), folder, new_folders, manifest })
    }

    fn paths(&self, wanted: &[Action]) -> Vec<&str> {
        self.items.iter().filter(|item| wanted.contains(&item.action)).map(|item| item.path.as_str()).collect()
    }

    pub fn can_do_something(&self) -> bool {
        !self.paths(&[Action::Restore, Action::Recreate, Action::Delete]).is_empty()
    }

    pub fn has_conflicts(&self) -> bool {
        !self.paths(&[Action::Conflict]).is_empty()
    }

    /// What would be done, without doing it.
    pub fn json(&self, work: &Work) -> Value {
        let item = |item: &Item| json!({"path": item.path, "action": item.action.name(), "reason": item.reason});
        let conflicts = self.items.iter().filter(|item| item.action == Action::Conflict);
        json!({
            "checkpoint": self.name,
            "task": self.manifest.get("task").unwrap_or(&Value::from("")),
            "folder": work.folder.to_string_lossy(),
            "applied_at": self.manifest.get("applied_at"),
            "undone": is_set(self.manifest.get("undone")),
            "items": self.items.iter().map(item).collect::<Vec<_>>(),
            "revertible": self.paths(&[Action::Restore, Action::Recreate, Action::Delete]),
            "conflicts": conflicts.map(|item| json!({"path": item.path, "reason": item.reason})).collect::<Vec<_>>(),
            "noop": self.paths(&[Action::Nothing]),
        })
    }

    pub fn write_all(mut self) -> io::Result<Undone> {
        let (mut reverted, mut skipped, mut conflicts) = (Vec::new(), Vec::new(), Vec::new());
        for item in std::mem::take(&mut self.items) {
            let written = match (item.action, &item.before) {
                (Action::Conflict, _) => {
                    conflicts.push((item.path, item.reason));
                    continue;
                }
                (Action::Nothing, _) => {
                    skipped.push(item.path);
                    continue;
                }
                (Action::Delete, _) => std::fs::remove_file(&item.target),
                (Action::Restore | Action::Recreate, None) => {
                    conflicts.push((item.path, "missing_backup"));
                    continue;
                }
                (Action::Restore | Action::Recreate, Some(before)) => {
                    let parent = item.target.parent().unwrap_or(&item.target);
                    std::fs::create_dir_all(parent).and_then(|()| std::fs::write(&item.target, before))
                }
            };
            match written {
                Ok(()) => reverted.push(item.path),
                Err(_) => conflicts.push((item.path, "write_failed")),
            }
        }
        for folder in &self.new_folders {
            let _ = std::fs::remove_dir(folder); // only when nothing is left inside
        }
        let known = self.manifest.get("reverted").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let all: BTreeSet<String> = known.map(str::to_owned).chain(reverted.iter().cloned()).collect();
        let undone =
            Undone { name: self.name, is_partial: !all.is_empty() && !conflicts.is_empty(), reverted, conflicts, skipped, at: now() };
        self.manifest.insert("undone".into(), undone.conflicts.is_empty().into());
        self.manifest.insert("reverted".into(), json!(all));
        self.manifest.insert("conflicts".into(), undone.conflicts());
        self.manifest.insert("undone_at".into(), undone.at.into());
        disk::replace(&self.folder.join("manifest.json"), (pretty(&Value::Object(self.manifest)) + "\n").as_bytes())?;
        Ok(undone)
    }
}

pub struct Undone {
    name: String,
    is_partial: bool,
    pub reverted: Vec<String>,
    pub conflicts: Vec<(String, &'static str)>,
    skipped: Vec<String>,
    at: f64,
}

impl Undone {
    fn conflicts(&self) -> Value {
        self.conflicts.iter().map(|(path, reason)| json!({"path": path, "reason": reason})).collect()
    }

    pub fn json(&self) -> Value {
        json!({
            "checkpoint": self.name, "undone": self.conflicts.is_empty(), "partial": self.is_partial, "reverted": self.reverted,
            "conflicts": self.conflicts(), "skipped": self.skipped, "ts": self.at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_of_the_user_is_never_touched() {
        let action = |before, after, present| decide(before, after, present, || true);
        assert_eq!(action(Some("a"), Some("b"), Some("b")), (Action::Restore, ""));
        assert_eq!(action(None, Some("b"), Some("b")), (Action::Delete, ""));
        assert_eq!(action(Some("a"), None, None), (Action::Recreate, ""));
        for (before, after, present) in
            [(Some("a"), Some("b"), Some("a")), (None, Some("b"), None), (Some("a"), None, Some("a")), (None, None, Some("c"))]
        {
            assert_eq!(action(before, after, present), (Action::Nothing, "already_reverted"));
        }
        assert_eq!(action(Some("a"), Some("b"), Some("c")), (Action::Conflict, "modified_by_user"));
        assert_eq!(action(None, Some("b"), Some("c")), (Action::Conflict, "modified_by_user"));
        assert_eq!(action(Some("a"), Some("b"), None), (Action::Conflict, "deleted_by_user"));
        assert_eq!(action(Some("a"), None, Some("c")), (Action::Conflict, "recreated_by_user"));
        assert_eq!(decide(Some("a"), Some("b"), Some("b"), || false), (Action::Conflict, "missing_backup"));
    }
}
