//! Putting back what was applied, without touching what the user has changed since.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use super::apply::is_safe;
use super::copy::{Work, crosses_link, target, target_checked};
use crate::assistant::is_link;
use crate::clock::now;
use crate::db::Db;
use crate::disk;
use crate::json::{is_set, object, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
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
    /// Whether it could be run, when that was changed.
    runs: Option<bool>,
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

/// What was kept of a file, if it is still the same. Refuses symlinks along `blob_rel`.
fn kept_checked(home: &Path, folder: &Path, name: Option<&Value>) -> Answer<Option<Vec<u8>>> {
    let Some(raw) = name.and_then(Value::as_str) else { return Ok(None) };
    let Some(digest) =
        raw.strip_prefix("blobs/").filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    else {
        return Ok(None);
    };
    if crosses_link(folder, &["blobs", digest]) {
        return Err(Stop::install(home, "sec_symlink_rejected", &[("path", raw)]));
    }
    let Some((path, _)) = inner_path(folder, raw) else { return Ok(None) };
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(&path).or_unexpected()?;
    Ok((hash::whole(&bytes) == digest).then_some(bytes))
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
    /// Checked checkpoint loader matching `agent._undo_target`, `workcopy._resolve_checkpoint`, `_load_manifest`,
    /// and `preview_undo` refusal order and messages.
    pub fn read_checked(work: &Work, home: &Path, rules: &Rules, texts: &Texts) -> Answer<Self> {
        let bad = || Stop::install(home, "undo_err_bad_checkpoint", &[]);
        let missing = || Stop::install(home, "undo_err_missing_checkpoint", &[]);
        let cp_val = work.meta.get("applied").and_then(Value::as_object).and_then(|a| a.get("checkpoint")).filter(|v| is_set(Some(v)));
        let Some(cp_val) = cp_val else {
            return Err(Stop::refuse(texts, "cli_undo_no_checkpoint", &[("task", &work.task)]));
        };
        let name = match cp_val {
            Value::String(s) => s.clone(),
            _ => return Err(bad()),
        };
        if name.contains('\\') || name.starts_with('/') {
            return Err(bad());
        }
        let parts: Vec<&str> = name.split('/').collect();
        if parts.len() != 2 || !is_safe(parts[0]) || !is_safe(parts[1]) {
            return Err(bad());
        }
        let root = real(home).or_unexpected()?.join("checkpoints");
        if is_link(&root) {
            return Err(bad());
        }
        if crosses_link(&root, &parts) {
            return Err(Stop::install(home, "sec_symlink_rejected", &[("path", &name)]));
        }
        let cp_dir_raw = root.join(parts[0]).join(parts[1]);
        let Some(folder) = real(&cp_dir_raw).filter(|d| d.starts_with(&root) && *d != root && d.is_dir()) else {
            return Err(missing());
        };
        let manifest_path = folder.join("manifest.json");
        if is_link(&manifest_path) || !manifest_path.is_file() {
            return Err(missing());
        }
        let raw_manifest = std::fs::read(&manifest_path).map_err(|_| bad())?;
        let Value::Object(manifest) = serde_json::from_slice(&raw_manifest).map_err(|_| bad())? else {
            return Err(bad());
        };
        let Some(entries) = manifest.get("entries").and_then(Value::as_array) else {
            return Err(bad());
        };
        let manifest_folder = manifest.get("folder").and_then(Value::as_str).unwrap_or("");
        let manifest_real = real(Path::new(manifest_folder));
        if manifest_real.as_deref() != Some(work.folder.as_path()) || !rules.allows(&work.folder) {
            return Err(bad());
        }
        let mut items = Vec::new();
        for entry in entries {
            let Some(entry_obj) = entry.as_object() else {
                return Err(bad());
            };
            let Some(rel) = entry_obj.get("path").and_then(Value::as_str) else {
                return Err(bad());
            };
            let (path, name) = target_checked(home, rules, &work.folder, rel)?;
            let existed_before = is_set(entry_obj.get("existed_before"));
            let after_exists = is_set(entry_obj.get("after_exists"));
            let before = if existed_before { entry_obj.get("before_sha256").and_then(Value::as_str) } else { None };
            let after = if after_exists { entry_obj.get("after_sha256").and_then(Value::as_str) } else { None };
            if path.is_dir() {
                items.push(Item {
                    path: name,
                    action: Action::Conflict,
                    reason: "replaced_with_dir",
                    target: path,
                    before: None,
                    runs: None,
                });
                continue;
            }
            let present = if path.exists() { Some(hash::whole(std::fs::read(&path).or_unexpected()?)) } else { None };
            let needs_blob = matches!(
                (existed_before, after_exists, before, after, present.as_deref()),
                (true, true, _, Some(a), Some(p)) if p == a
            ) || (existed_before && !after_exists && present.is_none());
            let backup = if needs_blob { kept_checked(home, &folder, entry_obj.get("before_blob"))? } else { None };
            let (action, reason) = decide(
                existed_before.then_some(before.unwrap_or("")),
                after_exists.then_some(after.unwrap_or("")),
                present.as_deref(),
                || backup.is_some(),
            );
            let runs = entry_obj.get("before_runs").and_then(Value::as_bool);
            items.push(Item { path: name, action, reason, target: path, before: backup, runs });
        }
        let folders = manifest.get("created_dirs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let new_folders = folders.filter_map(|name| Some(target(rules, &work.folder, name)?.0)).collect();
        Ok(Undo { items, name, folder, new_folders, manifest })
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
                    let written = std::fs::create_dir_all(parent).and_then(|()| std::fs::write(&item.target, before));
                    written.and_then(|()| item.runs.map_or(Ok(()), |runs| disk::let_run(&item.target, runs)))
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
