//! The copy where an agent works, and what Git knows about it.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value};

use super::diff::{File, parse};
use crate::assistant::is_link;
use crate::db::Db;
use crate::disk::patiently;
use crate::json::{is_set, object};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::send::files::{Rules, git_command, inner_path, real};

/// An agent's task that has a copy of its own.
pub struct Work {
    pub task: String,
    pub objective: String,
    pub meta: Map<String, Value>,
    /// Always inside the data folder.
    pub copy: PathBuf,
    /// As the task has it written.
    pub shown: String,
    pub folder: PathBuf,
    pub mode: String,
    base: String,
}

/// The project of a task.
pub fn project_of(meta: &Map<String, Value>) -> Option<&str> {
    let named = ["project", "proyecto"].iter().filter_map(|name| meta.get(*name)).find(|name| is_set(Some(name)));
    named.map_or(Some("general"), Value::as_str)
}

impl Work {
    pub fn of(db: &Db, home: &Path, rules: &Rules, task: &str) -> Option<Self> {
        let rows = db.query("SELECT kind, objective, meta FROM tasks WHERE id=?", &[task.into()]).ok()?;
        let row = rows.first().filter(|row| row[0].text() == "agent")?;
        let meta = object(&row[2])?;
        let about = |name: &str| meta.get("workcopy")?.get(name)?.as_str().map(str::to_owned);
        let (shown, root) = (about("work")?, real(home)?.join("work"));
        let copy = real(Path::new(&shown)).filter(|copy| copy.starts_with(&root) && *copy != root)?;
        let folder = real(Path::new(&about("folder")?)).filter(|folder| folder.is_dir() && rules.allows(folder))?;
        let base = about("base").filter(|base| base.len() >= 40 && base.bytes().all(|b| b.is_ascii_hexdigit()))?;
        Some(Work { task: task.to_owned(), objective: row[1].text().to_owned(), copy, shown, folder, mode: about("mode")?, base, meta })
    }

    /// Checked version of `Work::of` matching `agent.info_of` refusal order (`cli_err_task_not_found`,
    /// `agent_err_not_workcopy`, `sec_workcopy_outside_home`). `allow_protected_folder` is true for callers such as
    /// `commit-task` and `undo` that report their own refusal when the folder is protected.
    pub fn of_checked(db: &Db, home: &Path, rules: &Rules, texts: &Texts, task: &str, allow_protected_folder: bool) -> Answer<Self> {
        let rows = db.query("SELECT kind, objective, meta FROM tasks WHERE id=?", &[task.into()]).or_unexpected()?;
        let Some(row) = rows.first() else {
            return Err(Stop::refuse(texts, "cli_err_task_not_found", &[("task", task)]));
        };
        let meta = object(&row[2]).or_unexpected()?;
        let wc = meta.get("workcopy").and_then(Value::as_object);
        let shown = wc.and_then(|w| w.get("work")).and_then(Value::as_str).filter(|s| !s.is_empty());
        let Some(shown) = shown.filter(|_| row[0].text() == "agent") else {
            return Err(Stop::refuse(texts, "agent_err_not_workcopy", &[("task", task)]));
        };
        let root = real(home).or_unexpected()?.join("work");
        let work_res = real(Path::new(shown)).or_else(|| lexical_abs(Path::new(shown))).or_unexpected()?;
        if !work_res.starts_with(&root) || work_res == root {
            return Err(Stop::refuse(texts, "sec_workcopy_outside_home", &[("path", shown)]));
        }
        // It may have been deleted by hand, and there are still things to do with the task.
        let copy = real(Path::new(shown)).unwrap_or(work_res);
        let about = |name: &str| wc?.get(name)?.as_str().map(str::to_owned);
        let folder = real(Path::new(&about("folder").or_unexpected()?))
            .filter(|f| f.is_dir() && (allow_protected_folder || rules.allows(f)))
            .or_unexpected()?;
        let base = about("base").filter(|base| base.len() >= 40 && base.bytes().all(|b| b.is_ascii_hexdigit())).or_unexpected()?;
        Ok(Work {
            task: task.to_owned(),
            objective: row[1].text().to_owned(),
            copy,
            shown: shown.to_owned(),
            folder,
            mode: about("mode").or_unexpected()?,
            base,
            meta,
        })
    }

    pub fn project(&self) -> Option<&str> {
        project_of(&self.meta)
    }

    /// What the agent changed, or why it cannot be known.
    pub fn changes_checked(&self, texts: &Texts) -> Answer<Vec<File>> {
        if !self.copy.is_dir() {
            return Err(Stop::refuse(texts, "workcopy_err_missing", &[("task", &self.task)]));
        }
        self.changes().or_unexpected()
    }

    pub fn changes(&self) -> Option<Vec<File>> {
        parse(&raw_diff(&self.copy, &self.base)?)
    }

    /// Whether an agent's working copy has unreviewed differences from its base commit.
    /// Missing metadata or Git failures count as no changes, matching `chorastra.today.has_changes`.
    pub fn has_changes(db: &Db, home: &Path, task: &str) -> bool {
        has_changes_inner(db, home, task).unwrap_or(false)
    }

    /// What Git keeps of some files, from the start or as the agent left them. Nothing for one it does not have.
    pub fn contents(&self, files: &[(&str, bool)]) -> Option<Vec<Option<Vec<u8>>>> {
        if files.iter().any(|(path, _)| path.contains('\n')) {
            return None;
        }
        if files.is_empty() {
            return Some(Vec::new());
        }
        let names: String = files.iter().map(|(path, first)| format!("{}:{path}\n", if *first { &self.base } else { ":0" })).collect();
        let mut command = git_command(&self.copy)?;
        let mut child =
            command.args(["cat-file", "--batch"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut input = child.stdin.take()?;
        let writer = std::thread::spawn(move || input.write_all(names.as_bytes()).is_ok());
        let mut answer = Vec::new();
        let is_read = child.stdout.take()?.read_to_end(&mut answer).is_ok();
        if !(writer.join().ok()? && is_read && child.wait().ok()?.success()) {
            return None;
        }
        let mut rest = answer.as_slice();
        let mut out = Vec::new();
        for _ in files {
            let end = rest.iter().position(|&byte| byte == b'\n')?;
            let head = String::from_utf8_lossy(&rest[..end]);
            if head.ends_with(" missing") {
                out.push(None);
                rest = &rest[end + 1..];
                continue;
            }
            let size: usize = head.split(' ').nth(2).filter(|_| head.split(' ').nth(1) == Some("blob"))?.parse().ok()?;
            out.push(Some(rest.get(end + 1..end + 1 + size)?.to_vec()));
            rest = rest.get(end + 2 + size..)?;
        }
        Some(out)
    }

    /// Whether no link of the copy stands between it and one of its files.
    pub fn holds(&self, path: &str) -> bool {
        inner_path(&self.copy, path).is_some()
    }

    /// Delete the copy. This cannot be undone.
    pub fn discard(&self) -> std::io::Result<()> {
        let git = |args: &[&str]| git_command(&self.folder).and_then(|mut git| git.args(args).stdin(Stdio::null()).output().ok());
        let is_tree = self.mode == "worktree";
        if is_tree && let Some(copy) = self.copy.to_str() {
            git(&["worktree", "remove", "--force", copy]);
        }
        if self.copy.exists() {
            patiently(|| {
                make_writable(&self.copy);
                std::fs::remove_dir_all(&self.copy)
            })?;
            if is_tree {
                git(&["worktree", "prune"]);
            }
        }
        Ok(())
    }
}

/// Clear read-only attributes inside a copy directory (e.g. Git objects on Windows) without following links.
fn make_writable(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = meta.permissions().mode();
            if mode & 0o200 == 0 {
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode | 0o200));
            }
        }
        #[cfg(windows)]
        {
            let mut perms = meta.permissions();
            if perms.readonly() {
                #[expect(
                    clippy::permissions_set_readonly_false,
                    reason = "Windows read-only attribute clearing before deleting a work copy"
                )]
                perms.set_readonly(false);
                let _ = std::fs::set_permissions(&path, perms);
            }
        }
        if meta.file_type().is_dir()
            && !is_link(&path)
            && let Ok(entries) = std::fs::read_dir(&path)
        {
            stack.extend(entries.flatten().map(|e| e.path()));
        }
    }
}

fn git_in(copy: &Path, args: &[&str]) -> Option<Vec<u8>> {
    for pause in [50, 100, 250, 500, 1000, 2000, 0] {
        let answer = git_command(copy)?.args(args).stdin(Stdio::null()).output().ok()?;
        if answer.status.success() {
            return Some(answer.stdout);
        }
        // Another Git command is using the same copy: wait for its turn.
        if !String::from_utf8_lossy(&answer.stderr).contains("index.lock") {
            return None;
        }
        std::thread::sleep(Duration::from_millis(pause));
    }
    None
}

fn raw_diff(copy: &Path, base: &str) -> Option<Vec<u8>> {
    git_in(copy, &["add", "-A"])?;
    // The settings of the user must not change the form of what is read here.
    let settings = ["-c", "core.quotepath=false", "-c", "diff.suppressBlankEmpty=false", "diff", "--cached", "--no-renames", "--no-color"];
    let form = ["--no-ext-diff", "--no-textconv", "--src-prefix=a/", "--dst-prefix=b/", "-U3", base];
    git_in(copy, &[&settings[..], &form].concat())
}

fn has_changes_inner(db: &Db, home: &Path, task: &str) -> Option<bool> {
    let rows = db.query("SELECT meta FROM tasks WHERE id=?", &[task.into()]).ok()?;
    let meta = object(&rows.first()?[0])?;
    let workcopy = meta.get("workcopy")?.as_object()?;
    let shown = workcopy.get("work")?.as_str()?;
    let base = workcopy.get("base")?.as_str()?;
    if base.len() < 7 || !base.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(false);
    }
    let root = real(home)?.join("work");
    let copy = real(Path::new(shown)).filter(|copy| copy.is_dir() && copy.starts_with(&root) && *copy != root)?;
    let raw = raw_diff(&copy, base)?;
    Some(
        parse(&raw)
            .map_or_else(|| raw.split(|&byte| byte == b'\n').any(|line| line.starts_with(b"diff --git ")), |files| !files.is_empty()),
    )
}

/// A file of the real folder that may be written: inside it, through no link, and out of what is protected.
pub fn target(rules: &Rules, root: &Path, named: &str) -> Option<(PathBuf, String)> {
    let (path, name) = inner_path(root, named).filter(|(path, _)| path != root)?;
    if cfg!(windows) && name.split('/').any(|part| part.ends_with([' ', '.'])) {
        return None;
    }
    // The part that exists may have another name, such as a short one.
    let known = real(path.ancestors().find(|folder| folder.exists())?)?;
    (known.starts_with(root) && rules.allows(&known) && rules.allows(&path)).then_some((path, name))
}

/// Checked version of `target` matching `workcopy._validate_target` in exact 8-step order.
pub fn target_checked(home: &Path, rules: &Rules, root: &Path, rel: &str) -> Answer<(PathBuf, String)> {
    let repr = |key| -> Answer<_> {
        let shown = py_repr_str(rel);
        Err(Stop::install(home, key, &[("path", &shown)]))
    };
    if rel.is_empty() || rel.starts_with(['/', '\\']) {
        return repr("err_selection_path");
    }
    let bytes = rel.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if has_drive && matches!(bytes.get(2), Some(b'/' | b'\\')) {
        return repr("err_selection_absolute");
    }
    if has_drive {
        return repr("err_selection_drive");
    }
    let segments: Vec<&str> = rel.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if segments.contains(&"..") {
        return repr("err_selection_parent");
    }
    if segments.iter().any(|p| matches!(p.trim_end_matches([' ', '.']).to_lowercase().as_str(), ".git" | ".state")) {
        return Err(Stop::install(home, "sec_reserved_path_rejected", &[("path", rel)]));
    }
    if crosses_link(root, &segments) {
        return Err(Stop::install(home, "sec_symlink_rejected", &[("path", rel)]));
    }
    let joined: PathBuf = segments.iter().filter(|&&p| p != ".").fold(root.to_path_buf(), |acc, p| acc.join(p));
    let resolved = resolve_best(&joined).or_unexpected()?;
    if !resolved.starts_with(root) || resolved == root {
        return repr("err_target_outside");
    }
    if !rules.allows(&resolved) || !rules.allows(&joined) {
        return repr("err_target_protected");
    }
    let posix: Vec<&str> = segments.into_iter().filter(|&p| p != ".").collect();
    if posix.is_empty() {
        return repr("err_target_outside");
    }
    // Windows would write another file.
    if cfg!(windows) && posix.iter().any(|p| p.ends_with([' ', '.'])) {
        return repr("err_target_outside");
    }
    Ok((joined, posix.join("/")))
}

/// Whether any path component below `root` is a symlink or Windows directory junction.
pub fn crosses_link(root: &Path, segments: &[&str]) -> bool {
    let mut cur = root.to_path_buf();
    for seg in segments {
        if *seg == "." {
            continue;
        }
        cur.push(seg);
        if is_link(&cur) {
            return true;
        }
    }
    false
}

/// Canonicalize the longest existing prefix and append remaining segments, matching Python `Path.resolve()`.
pub fn resolve_best(path: &Path) -> Option<PathBuf> {
    if let Some(existing) = real(path) {
        return Some(existing);
    }
    let normalized = lexical_abs(path)?;
    let mut tail = Vec::new();
    let mut cur = normalized.as_path();
    while !cur.exists() {
        tail.push(cur.file_name()?.to_os_string());
        cur = cur.parent()?;
    }
    let mut base = real(cur)?;
    for part in tail.into_iter().rev() {
        base.push(part);
    }
    Some(base)
}

fn lexical_abs(path: &Path) -> Option<PathBuf> {
    let abs = std::path::absolute(path).ok()?;
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    Some(out)
}
