//! The copy where an agent works, and what Git knows about it.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value};

use super::diff::{File, parse};
use crate::db::Db;
use crate::disk::patiently;
use crate::json::{is_set, object};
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

    pub fn project(&self) -> Option<&str> {
        project_of(&self.meta)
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
            patiently(|| std::fs::remove_dir_all(&self.copy))?;
            if is_tree {
                git(&["worktree", "prune"]);
            }
        }
        Ok(())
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
