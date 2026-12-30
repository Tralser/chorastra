//! The copy of a folder where an agent works. The real folder is only read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::message::{LEFT_OUT, MOST_FILES};
use crate::disk::patiently;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::review::copy::resolve_best;
use crate::send::files::{Rules, git, real};
use crate::text::{first, is_space, length, lines};

const MOST_BYTES: u64 = 100 * 1024 * 1024;
/// A large project takes a while to copy.
const PATIENCE: Duration = Duration::from_secs(3600);

/// A copy that nothing knows about yet. Unless it is kept, it is deleted at the end.
pub struct Copy {
    /// All of it.
    pub place: PathBuf,
    /// The part where the agent works.
    pub folder: PathBuf,
    /// The repository it comes from, if Git made it.
    tree_of: Option<PathBuf>,
    pub about: Value,
    is_kept: bool,
}

/// What Git answers, if it did what it was asked.
fn done(folder: &Path, args: &[&str]) -> Option<String> {
    Some(git(folder, args, PATIENCE).filter(|answer| answer.code == Some(0))?.output)
}

impl Copy {
    /// Checked version matching `workcopy.prepare` exact refusal order and installation language messages.
    pub fn new_checked(rules: &Rules, home: &Path, named: &Path, task: &str) -> Answer<Self> {
        let shown = named.to_str().or_unexpected()?;
        if !named.exists() || !named.is_dir() {
            return Err(Stop::install(home, "err_folder", &[("path", shown)]));
        }
        let (folder, home_res) = (real(named).or_unexpected()?, real(home).or_unexpected()?);
        if !rules.allows(named) || !rules.allows(&folder) {
            return Err(Stop::install(home, "err_folder_policy", &[("path", shown)]));
        }
        if folder.starts_with(&home_res) {
            let data_folder = home_res.to_str().or_unexpected()?;
            return Err(Stop::install(home, "err_folder_in_home", &[("data_folder", data_folder), ("path", shown)]));
        }
        let work_root = home_res.join("work");
        let place = resolve_best(&work_root.join(task)).or_unexpected()?;
        if !place.starts_with(&work_root) || place == work_root {
            return Err(Stop::install(home, "err_copy_id", &[("id", task)]));
        }
        std::fs::create_dir_all(&work_root).ok().or_unexpected()?;
        let top = git(&folder, &["rev-parse", "--show-toplevel"], PATIENCE).or_unexpected()?;
        let top = Some(top.output.trim_matches(is_space)).filter(|path| top.code == Some(0) && !path.is_empty());
        let mut out = Copy { folder: place.clone(), place, tree_of: None, about: Value::Null, is_kept: false };
        match top {
            Some(top) => out.grow_checked(home, rules, &folder, &real(Path::new(top)).or_unexpected()?)?,
            None => out.fill_checked(home, &folder)?,
        }
        Ok(out)
    }

    /// Nobody has to delete it any more.
    pub fn keep(&mut self) {
        self.is_kept = true;
    }

    /// Another tree of the same repository, from its last commit.
    fn grow_checked(&mut self, home: &Path, rules: &Rules, folder: &Path, top: &Path) -> Answer<()> {
        let top_str = top.to_str().or_unexpected()?;
        if !rules.allows(top) {
            return Err(Stop::install(home, "err_repo_protected", &[("path", top_str)]));
        }
        let inner = folder.strip_prefix(top).ok().or_unexpected()?;
        if done(top, &["rev-parse", "--verify", "-q", "HEAD"]).is_none() {
            return Err(Stop::install(home, "err_repo_no_commits", &[("path", top_str)]));
        }
        self.tree_of = Some(top.to_owned());
        done(top, &["worktree", "add", "--detach", self.place.to_str().or_unexpected()?, "HEAD"]).or_unexpected()?;
        let base = done(top, &["rev-parse", "HEAD"]).or_unexpected()?;
        let state = done(top, &["-c", "core.quotepath=false", "status", "--porcelain"]).or_unexpected()?;
        self.folder = self.place.join(inner);
        if inner.as_os_str().is_empty() {
            self.folder = self.place.clone();
        }
        let inner = inner.iter().map(|part| part.to_str()).collect::<Option<Vec<_>>>().or_unexpected()?.join("/");
        self.tell("worktree", top, &inner, &base, &changed(&state)).or_unexpected()
    }

    /// The files of a folder that Git does not follow, scanned for limits before creating the copy.
    fn fill_checked(&mut self, home: &Path, folder: &Path) -> Answer<()> {
        let (mut dirs, mut files, mut bytes) = (Vec::new(), Vec::new(), 0u64);
        let mut stack = vec![PathBuf::new()];
        while let Some(inner) = stack.pop() {
            if !inner.as_os_str().is_empty() {
                dirs.push(inner.clone());
            }
            let mut entries: Vec<_> = std::fs::read_dir(folder.join(&inner)).into_iter().flatten().filter_map(Result::ok).collect();
            entries.sort_by_key(|entry| entry.file_name());
            let mut subdirs = Vec::new();
            for entry in entries {
                let (name, Ok(kind)) = (entry.file_name(), entry.file_type()) else { continue };
                let path = inner.join(&name);
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    if !LEFT_OUT.iter().any(|left_out| name == *left_out) {
                        subdirs.push(path);
                    }
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                bytes += meta.len();
                files.push(path);
                if files.len() > MOST_FILES {
                    return Err(Stop::install(home, "err_folder_files", &[("limit", &MOST_FILES.to_string())]));
                }
                if bytes > MOST_BYTES {
                    return Err(Stop::install(home, "err_folder_size", &[("limit", &(MOST_BYTES / (1024 * 1024)).to_string())]));
                }
            }
            for sub in subdirs.into_iter().rev() {
                stack.push(sub);
            }
        }
        std::fs::create_dir_all(&self.place).ok().or_unexpected()?;
        for dir in dirs {
            std::fs::create_dir_all(self.place.join(dir)).ok().or_unexpected()?;
        }
        for file in files {
            copy(&folder.join(&file), &self.place.join(&file)).ok().or_unexpected()?;
        }
        done(&self.place, &["init", "-q"]).or_unexpected()?;
        done(&self.place, &["add", "-A"]).or_unexpected()?;
        let own = ["-c", "user.name=chorastra", "-c", "user.email=chorastra@localhost", "-c", "commit.gpgsign=false"];
        done(&self.place, &[&own[..], &["commit", "-q", "-m", "base", "--allow-empty"]].concat()).or_unexpected()?;
        let base = done(&self.place, &["rev-parse", "HEAD"]).or_unexpected()?;
        self.tell("copy", folder, "", &base, &[]).or_unexpected()
    }

    fn tell(&mut self, mode: &str, folder: &Path, inner: &str, base: &str, changed: &[String]) -> Option<()> {
        self.about = json!({
            "work": self.place.to_str()?, "cwd": self.folder.to_str()?, "folder": folder.to_str()?, "rel": inner, "mode": mode,
            "base": base.trim_matches(is_space), "dirty": changed,
        });
        Some(())
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        if self.is_kept {
            return;
        }
        if let (Some(top), Some(place)) = (&self.tree_of, self.place.to_str()) {
            git(top, &["worktree", "remove", "--force", place], PATIENCE);
        }
        if self.place.exists() {
            let _ = patiently(|| std::fs::remove_dir_all(&self.place));
            if let Some(top) = &self.tree_of {
                git(top, &["worktree", "prune"], PATIENCE);
            }
        }
    }
}

/// A file with its dates, which some programs look at to know what is new.
fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::copy(from, to)?;
    #[cfg(unix)]
    if let Ok(modified) = from.metadata().and_then(|about| about.modified()) {
        let _ = std::fs::File::options().append(true).open(to).and_then(|file| file.set_modified(modified));
    }
    Ok(())
}

/// The files with changes that no commit has, from what Git says about each one.
fn changed(state: &str) -> Vec<String> {
    let name = |line: &str| {
        let path = &line[first(line, 3).len()..];
        path.split_once(" -> ").map_or(path, |(_, new)| new).trim_matches('"').to_owned()
    };
    lines(state).into_iter().filter(|line| length(line) > 3).map(name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changed_files_are_named() {
        assert_eq!(changed(" M a.py\n?? \"b c.py\"\nR  old.py -> new.py\n\n"), ["a.py", "b c.py", "new.py"]);
    }
}
