//! The chosen changes, written in the real folder.
//!
//! `git apply` is not used, because it fails with files that end their lines as Windows does. Each file is built again
//! from its start and keeps its own ends of line. One that has changed meanwhile is not touched.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use super::clash::{merged, plain};
use super::copy::{Work, target_checked};
use super::diff::{File, Hunk, Status};
use crate::clock::{compact, now};
use crate::disk;
use crate::json::pretty;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::files::Rules;
use crate::send::hash;

/// The files to apply, each whole or only some of its blocks.
pub type Selection = Vec<(String, Option<Vec<i64>>)>;

struct Step<'a> {
    file: &'a File,
    target: PathBuf,
    before: Option<Vec<u8>>,
    /// Nothing to delete it.
    after: Option<Vec<u8>>,
    chosen: Option<Vec<&'a Hunk>>,
}

/// What will be written, once everything has been checked.
pub struct Plan<'a> {
    steps: Vec<Step<'a>>,
    conflicts: Vec<(String, &'static str)>,
    files: usize,
}

pub fn for_windows(content: &[u8]) -> Vec<u8> {
    content.iter().flat_map(|&byte| if byte == b'\n' { vec![b'\r', b'\n'] } else { vec![byte] }).collect()
}

/// A text with some blocks changed. Nothing when they overlap.
fn build(base: &[u8], chosen: &[&Hunk]) -> Option<Vec<u8>> {
    let lines: Vec<&[u8]> = base.split_inclusive(|&byte| byte == b'\n').collect();
    let kept = |from: usize, to: usize| lines[from.min(lines.len())..to.min(lines.len())].concat();
    let mut chosen = chosen.to_vec();
    chosen.sort_by_key(|hunk| (hunk.old_start, hunk.id));
    let (mut out, mut next) = (Vec::new(), 0);
    for hunk in chosen {
        let start = if hunk.old_count == 0 { hunk.old_start } else { hunk.old_start.checked_sub(1)? };
        if start < next {
            return None;
        }
        out.extend(kept(next, start));
        for (at, (_, text)) in hunk.lines.iter().enumerate().filter(|(_, (sign, _))| matches!(sign, b' ' | b'+')) {
            out.extend(text.strip_suffix(b"\r").unwrap_or(text));
            if hunk.lines.get(at + 1).is_none_or(|(sign, _)| *sign != b'\\') {
                out.push(b'\n');
            }
        }
        next = start + hunk.old_count;
    }
    out.extend(kept(next, lines.len().max(next)));
    Some(out)
}

/// Look at everything before writing anything. When it `joins`, a file that has changed meanwhile keeps both changes if they are
/// not in the same lines.
pub fn plan_checked<'a>(
    home: &Path,
    work: &Work,
    rules: &Rules,
    files: &'a [File],
    selection: &Selection,
    joins: bool,
) -> Answer<Plan<'a>> {
    let mut chosen: Vec<(String, PathBuf, Option<Vec<i64>>)> = Vec::new();
    for (path, blocks) in selection {
        let (path, name) = target_checked(home, rules, &work.folder, path)?;
        match chosen.iter_mut().find(|(known, ..)| *known == name) {
            Some((_, _, Some(known))) if blocks.is_some() => known.extend(blocks.iter().flatten()),
            Some((_, _, known)) => *known = None,
            None => chosen.push((name, path, blocks.clone())),
        }
    }
    let changed = |name: &str| files.iter().find(|file| file.path == name);
    let known: Vec<&File> = chosen.iter().filter_map(|(name, ..)| changed(name)).collect();
    for file in &known {
        if file.is_link || file.is_module || (file.status != Status::Deleted && !work.holds(&file.path)) {
            return Err(Stop::install(home, "sec_symlink_rejected", &[("path", &file.path)]));
        }
    }
    let wanted: Vec<(&str, bool)> = known.iter().flat_map(|file| [(file.path.as_str(), true), (file.path.as_str(), false)]).collect();
    let mut contents = work.contents(&wanted).or_unexpected()?.into_iter();
    let mut plan = Plan { steps: Vec::new(), conflicts: Vec::new(), files: files.len() };
    for (name, path, blocks) in chosen {
        let Some(file) = changed(&name) else {
            plan.conflicts.push((name, "conflict_unchanged"));
            continue;
        };
        let (base, new) = (contents.next().or_unexpected()?, contents.next().or_unexpected()?);
        let is_new = file.status == Status::Added;
        let Some(base) = (if is_new { Some(Vec::new()) } else { base }) else {
            plan.conflicts.push((file.path.clone(), "conflict_base"));
            continue;
        };
        let before = if path.is_file() { Some(std::fs::read(&path).or_unexpected()?) } else { None };
        let blocks = blocks.filter(|_| file.status != Status::Deleted); // never leaves an empty file
        let has_moved = before.as_ref().is_some_and(|before| !is_new && plain(before) != plain(&base));
        let joins = joins && !file.is_binary && file.status != Status::Deleted;
        let problem = match &before {
            _ if is_new && path.exists() => Some("conflict_exists"),
            None if !is_new => Some("conflict_missing"),
            Some(_) if has_moved && !joins => Some("conflict_changed"),
            _ if file.is_binary && blocks.is_some() => Some("conflict_binary"),
            _ => None,
        };
        if let Some(problem) = problem {
            plan.conflicts.push((file.path.clone(), problem));
            continue;
        }
        let has_windows_ends = |content: &[u8]| content.windows(2).any(|two| two == b"\r\n");
        let is_for_windows = has_windows_ends(&base) || before.as_deref().is_some_and(has_windows_ends);
        let ended = |content: Vec<u8>| if is_for_windows { for_windows(&content) } else { content };
        let (after, chosen) = match blocks {
            _ if file.status == Status::Deleted => (None, None),
            None if file.is_binary => (Some(new.or_unexpected()?), None),
            None => (Some(ended(plain(&new.or_unexpected()?))), None),
            Some(blocks) => {
                let chosen: Vec<&Hunk> = file.hunks.iter().filter(|hunk| blocks.contains(&hunk.id)).collect();
                if chosen.is_empty() {
                    continue;
                }
                let Some(built) = build(&plain(&base), &chosen) else {
                    return Err(Stop::install(home, "err_hunks_overlap", &[("path", &file.path)]));
                };
                (Some(ended(built)), Some(chosen))
            }
        };
        let after = match (&before, after) {
            (Some(before), Some(after)) if has_moved => match merged(&base, &after, before) {
                Some(both) => Some(ended(both)),
                None => {
                    plan.conflicts.push((file.path.clone(), "conflict_changed"));
                    continue;
                }
            },
            (_, after) => after,
        };
        plan.steps.push(Step { file, target: path, before, after, chosen });
    }
    Ok(plan)
}

/// Where what is replaced is kept, so that it can be undone.
struct Checkpoint {
    folder: PathBuf,
    entries: Vec<Value>,
    new_folders: BTreeSet<String>,
}

impl Checkpoint {
    /// Keep how a file was, before writing it.
    fn keep(&mut self, step: &Step, root: &Path) -> io::Result<()> {
        let mut folder = step.target.parent();
        let mut new_folders = Vec::new();
        while let Some(path) = folder.filter(|path| *path != root && path.starts_with(root) && step.after.is_some()) {
            if !path.exists() {
                let parts: Vec<_> = path.strip_prefix(root).unwrap_or(path).iter().map(|part| part.to_string_lossy()).collect();
                new_folders.push(parts.join("/"));
            }
            folder = path.parent();
        }
        if self.entries.is_empty() {
            std::fs::create_dir_all(&self.folder)?;
            self.folder.ancestors().take(3).for_each(disk::keep_private);
        }
        let name = step.before.as_ref().map(hash::whole);
        if let (Some(name), Some(before)) = (&name, &step.before) {
            let blobs = self.folder.join("blobs");
            std::fs::create_dir_all(&blobs)?;
            disk::keep_private(&blobs);
            if !blobs.join(name).exists() {
                disk::replace(&blobs.join(name), before)?;
            }
        }
        let mut entry = json!({
            "path": step.file.path, "existed_before": step.before.is_some(), "before_sha256": name,
            "before_blob": name.as_ref().map(|name| format!("blobs/{name}")),
            "after_exists": step.after.is_some(), "after_sha256": step.after.as_ref().map(hash::whole),
        });
        if step.before.is_some() && step.file.runs.is_some() {
            entry["before_runs"] = disk::runs(&step.target).into();
        }
        self.entries.push(entry);
        self.new_folders.extend(new_folders);
        Ok(())
    }

    fn save(self, work: &Work) -> io::Result<()> {
        let mut folders: Vec<String> = self.new_folders.into_iter().collect();
        folders.sort_by_key(|path| std::cmp::Reverse(path.matches('/').count()));
        let content = json!({
            "version": 1, "task": work.task, "folder": work.folder.to_string_lossy(), "mode": work.mode, "applied_at": now(),
            "undone": false, "entries": self.entries, "created_dirs": folders,
        });
        disk::replace(&self.folder.join("manifest.json"), (pretty(&content) + "\n").as_bytes())
    }
}

fn write(step: &Step) -> io::Result<()> {
    let Some(after) = &step.after else { return std::fs::remove_file(&step.target) };
    std::fs::create_dir_all(step.target.parent().unwrap_or(&step.target))?;
    std::fs::write(&step.target, after)?;
    step.file.runs.map_or(Ok(()), |runs| disk::let_run(&step.target, runs))
}

/// What was applied, for the record of the task.
pub struct Applied {
    pub files: Vec<String>,
    pub plus: usize,
    pub minus: usize,
    pub conflicts: Vec<(String, String)>,
    whole: Vec<String>,
    partial: Vec<String>,
    is_partial: bool,
    pub checkpoint: Option<String>,
}

impl Applied {
    pub fn json(&self) -> Value {
        let conflicts: Vec<Value> = self.conflicts.iter().map(|(path, reason)| json!({"path": path, "reason": reason})).collect();
        let mut out = json!({
            "applied": self.files, "full_applied": self.whole, "partial_files": self.partial, "partial": self.is_partial,
            "conflicts": conflicts, "plus": self.plus, "minus": self.minus,
        });
        if let Some(checkpoint) = &self.checkpoint {
            out["checkpoint"] = checkpoint.as_str().into();
        }
        out
    }

    /// Changes that were left out because they are out of reach.
    pub fn leave_out(&mut self, conflicts: Vec<(String, String)>) {
        self.is_partial |= !conflicts.is_empty();
        self.conflicts.extend(conflicts);
    }
}

/// Write a plan. A file that cannot be written is told apart, and the others can still be undone.
pub fn write_all(plan: Plan, work: &Work, home: &Path, texts: &Texts) -> io::Result<Applied> {
    let at = compact(now()).ok_or_else(|| io::Error::other("no local time"))?;
    let name = format!("{}-{}", at.replace('-', "T"), disk::unique()?);
    let mut checkpoint =
        Checkpoint { folder: home.join("checkpoints").join(&work.task).join(&name), entries: Vec::new(), new_folders: BTreeSet::new() };
    let conflicts = plan.conflicts.into_iter().map(|(path, reason)| (path, texts.get(reason).to_owned())).collect();
    let mut out = Applied {
        files: Vec::new(),
        plus: 0,
        minus: 0,
        conflicts,
        whole: Vec::new(),
        partial: Vec::new(),
        is_partial: false,
        checkpoint: None,
    };
    for step in &plan.steps {
        let path = &step.file.path;
        if checkpoint.keep(step, &work.folder).and_then(|()| write(step)).is_err() {
            out.conflicts.push((path.clone(), texts.get("conflict_write").to_owned()));
            continue;
        }
        out.files.push(path.clone());
        let is_whole = step.chosen.as_ref().is_none_or(|chosen| chosen.len() == step.file.hunks.len());
        if is_whole { &mut out.whole } else { &mut out.partial }.push(path.clone());
        let count =
            |sign| step.chosen.as_ref().map_or_else(|| step.file.count(sign), |chosen| chosen.iter().map(|hunk| hunk.count(sign)).sum());
        out.plus += count(b'+');
        out.minus += count(b'-');
    }
    out.is_partial = !out.conflicts.is_empty() || out.whole.len() != plan.files;
    if !checkpoint.entries.is_empty() {
        checkpoint.save(work)?;
        out.checkpoint = (!out.files.is_empty()).then(|| format!("{}/{name}", work.task));
    }
    Ok(out)
}

/// Whether the task has a name that is good for a folder.
pub fn is_safe(name: &str) -> bool {
    let fits = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    (1..=64).contains(&name.len()) && name.bytes().all(fits) && name != "." && name != ".."
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::review::diff::parse;

    #[test]
    fn some_blocks_can_be_chosen() {
        let diff = b"diff --git a/a b/a\n@@ -1,2 +1,2 @@\n-1\n+one\n 2\n@@ -4,0 +5 @@\n+new\r\n@@ -6 +7 @@\n-6\n\\ No newline at end of file\n+six\n\\ No newline at end of file\n";
        let files = parse(diff).unwrap();
        let hunks: Vec<&Hunk> = files[0].hunks.iter().collect();
        let base = b"1\n2\n3\n4\n5\n6";
        let built = |chosen: &[&Hunk]| String::from_utf8(build(base, chosen).unwrap()).unwrap();
        assert_eq!(built(&hunks), "one\n2\n3\n4\nnew\n5\nsix");
        assert_eq!(built(&[hunks[1]]), "1\n2\n3\n4\nnew\n5\n6");
        assert!(build(base, &[hunks[0], hunks[0]]).is_none());
    }

    #[test]
    fn ends_of_line_are_the_ones_of_the_file() {
        assert_eq!(plain(b"a\r\nb\rc\r\r\n\r"), b"a\nb\rc\r\n\r");
        assert_eq!(for_windows(b"a\nb"), b"a\r\nb");
        assert!(is_safe("T-1.a_b") && !is_safe("..") && !is_safe("a/b") && !is_safe(""));
    }
}
