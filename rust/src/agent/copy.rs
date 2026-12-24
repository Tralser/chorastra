//! The copy of a folder where an agent works. The real folder is only read.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use super::message::{LEFT_OUT, MOST_FILES};
use crate::disk::patiently;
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
    /// Nothing when the engine has to say why this folder cannot be copied. Then nothing is left behind.
    pub fn new(rules: &Rules, home: &Path, named: &Path, task: &str) -> Option<Self> {
        let (folder, home) = (real(named).filter(|folder| folder.is_dir())?, real(home)?);
        if !rules.allows(named) || !rules.allows(&folder) || folder.starts_with(&home) {
            return None;
        }
        let place = home.join("work").join(task);
        std::fs::create_dir_all(place.parent()?).ok()?;
        let top = git(&folder, &["rev-parse", "--show-toplevel"], PATIENCE)?;
        let top = Some(top.output.trim_matches(is_space)).filter(|path| top.code == Some(0) && !path.is_empty());
        let mut out = Copy { folder: place.clone(), place, tree_of: None, about: Value::Null, is_kept: false };
        match top {
            Some(top) => out.grow(rules, &folder, &real(Path::new(top))?)?,
            None => out.fill(&folder)?,
        }
        Some(out)
    }

    /// Nobody has to delete it any more.
    pub fn keep(&mut self) {
        self.is_kept = true;
    }

    /// Another tree of the same repository, from its last commit.
    fn grow(&mut self, rules: &Rules, folder: &Path, top: &Path) -> Option<()> {
        let inner = folder.strip_prefix(top).ok().filter(|_| rules.allows(top))?;
        done(top, &["rev-parse", "--verify", "-q", "HEAD"])?;
        self.tree_of = Some(top.to_owned());
        done(top, &["worktree", "add", "--detach", self.place.to_str()?, "HEAD"])?;
        let base = done(top, &["rev-parse", "HEAD"])?;
        let state = done(top, &["-c", "core.quotepath=false", "status", "--porcelain"])?;
        self.folder = self.place.join(inner);
        if inner.as_os_str().is_empty() {
            self.folder = self.place.clone();
        }
        let inner = inner.iter().map(|part| part.to_str()).collect::<Option<Vec<_>>>()?.join("/");
        self.tell("worktree", top, &inner, &base, &changed(&state))
    }

    /// The files of a folder that Git does not follow, with a first commit to compare with.
    fn fill(&mut self, folder: &Path) -> Option<()> {
        let (mut waiting, mut files, mut bytes) = (vec![PathBuf::new()], Vec::new(), 0);
        while let Some(inner) = waiting.pop() {
            for entry in std::fs::read_dir(folder.join(&inner)).into_iter().flatten().filter_map(Result::ok) {
                let (name, Ok(kind)) = (entry.file_name(), entry.file_type()) else { continue };
                let path = inner.join(&name);
                if kind.is_symlink() {
                    continue;
                }
                if kind.is_dir() {
                    if !LEFT_OUT.iter().any(|left_out| name == *left_out) {
                        waiting.push(path);
                    }
                    continue;
                }
                bytes += entry.metadata().ok()?.len();
                files.push(path);
                if files.len() > MOST_FILES || bytes > MOST_BYTES {
                    return None;
                }
            }
            std::fs::create_dir_all(self.place.join(inner)).ok()?;
        }
        for file in files {
            copy(&folder.join(&file), &self.place.join(&file)).ok()?;
        }
        done(&self.place, &["init", "-q"])?;
        done(&self.place, &["add", "-A"])?;
        let own = ["-c", "user.name=chorastra", "-c", "user.email=chorastra@localhost", "-c", "commit.gpgsign=false"];
        done(&self.place, &[&own[..], &["commit", "-q", "-m", "base", "--allow-empty"]].concat())?;
        let base = done(&self.place, &["rev-parse", "HEAD"])?;
        self.tell("copy", folder, "", &base, &[])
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
