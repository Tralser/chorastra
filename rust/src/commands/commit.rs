//! `chorastra commit-task`: a commit with only the files that a task applied. Nothing else that is pending goes in.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use super::review::{broken, plain};
use super::{print, value};
use crate::db::Cell;
use crate::disk::unique;
use crate::json::is_set;
use crate::review::copy::{Work, target};
use crate::send::files::{Rules, git, real};
use crate::send::store::add_all_to_meta;
use crate::session::Session;
use crate::term::{Icon, Theme, Tone};
use crate::text::{first, is_blank, is_space, length, lines};

const PATIENCE: Duration = Duration::from_secs(600);
/// The longest message of a commit.
const LONGEST: usize = 4000;
/// What Git gets before the names of the files, so that no name is taken for a pattern.
const BY_NAME: &str = "--literal-pathspecs";

#[derive(Default, Debug, PartialEq)]
struct Args<'a> {
    task: Option<&'a str>,
    message: Option<&'a str>,
    yes: bool,
}

impl<'a> Args<'a> {
    fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = Args::default();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            match word {
                "--yes" => args.yes = true,
                "--message" => args.message = Some(value(words.next()?)?),
                _ => match word.strip_prefix("--message=") {
                    Some(message) => args.message = Some(message),
                    None if args.task.is_none() => args.task = Some(value(word)?),
                    None => return None,
                },
            }
        }
        Some(args)
    }
}

/// What Git answers, if it did what it was asked.
fn done(root: &Path, args: &[&str]) -> Option<String> {
    Some(git(root, args, PATIENCE).filter(|answer| answer.code == Some(0))?.output)
}

/// The same about some files.
fn about(root: &Path, args: &[&str], files: &[&str]) -> Option<String> {
    done(root, &[&[BY_NAME], args, &["--"], files].concat())
}

/// What a commit of a task needs. The engine explains why there cannot be one.
struct Ready {
    root: PathBuf,
    files: Vec<String>,
}

impl Ready {
    fn of(work: &Work, rules: &Rules) -> Option<Self> {
        if work.mode != "worktree" || is_set(work.meta.get("commit")) {
            return None;
        }
        let root = work.folder.clone();
        let top = done(&root, &["rev-parse", "--show-toplevel"])?;
        if real(Path::new(top.trim_matches(is_space)))? != root {
            return None;
        }
        let mut files = Vec::new();
        for file in work.meta.get("applied")?.get("applied")?.as_array()? {
            let (_, name) = target(rules, &root, file.as_str()?)?;
            if !files.contains(&name) {
                files.push(name);
            }
        }
        (!files.is_empty()).then_some(Ready { root, files })
    }

    fn names(&self) -> Vec<&str> {
        self.files.iter().map(String::as_str).collect()
    }

    /// What would go in, for the user to decide.
    fn preview(&self, work: &Work, session: &Session, theme: &Theme) -> Option<String> {
        let texts = session.texts;
        let branch = done(&self.root, &["branch", "--show-current"])?;
        let branch = Some(branch.trim_matches(is_space)).filter(|branch| !branch.is_empty());
        let tests = work.meta.get("pruebas").filter(|tests| is_set(Some(tests)));
        let tests = tests.and_then(|tests| tests.get("real")).filter(|tests| !tests.is_null());
        let passed = match tests {
            None => None,
            Some(tests) => Some(tests.get("rc")?.as_i64() == Some(0)),
        };
        let tests = texts.get(match passed {
            None => "cli_commit_tests_none",
            Some(true) => "cli_commit_tests_ok",
            Some(false) => "cli_commit_tests_fail",
        });
        let pending = done(&self.root, &["status", "--porcelain=v1", "--no-renames", "-z"])?;
        let is_other = |row: &&str| !row.is_empty() && !self.files.iter().any(|file| row[first(row, 3).len()..] == **file);
        let others = pending.split('\0').filter(is_other).count();
        let (icon, tone) = if passed == Some(true) { (Icon::Local, Tone::Cyan) } else { (Icon::Warn, Tone::Warn) };
        let line = |icon, text: &str, tone| theme.row(&theme.icon(icon), "", text, &plain(tone));
        let branch = branch.unwrap_or(texts.get("cli_commit_detached"));
        let mut out = vec![theme.header(texts.get("cli_commit_title"), &work.task), String::new()];
        out.extend(line(Icon::Local, &texts.with("cli_commit_branch", &[("branch", branch)]), Tone::Cyan));
        out.extend(line(icon, &texts.with("cli_commit_tests", &[("tests", tests)]), tone));
        out.extend([String::new(), theme.section(texts.get("cli_commit_files"))]);
        out.extend(self.files.iter().flat_map(|file| line(Icon::Local, file, Tone::Cream)));
        if others > 0 {
            out.push(String::new());
            out.extend(theme.wrap(&texts.count("cli_commit_other_changes", others as i64), 2, Tone::Muted));
        }
        out.push(String::new());
        out.extend(theme.summary(&texts.with("cli_commit_confirm_hint", &[("task", &work.task)]), Tone::Cream));
        Some(out.join("\n"))
    }

    /// Make the commit and say which one it is. If Git refuses, everything is left as it was.
    fn commit(&self, message: &str, author: &str) -> Option<String> {
        let (root, files) = (&self.root, self.names());
        if !about(root, &["diff", "--cached", "--name-only", "-z"], &files)?.is_empty() {
            return None;
        }
        let hooks = NoHooks::new()?;
        let hooks = format!("core.hooksPath={}", hooks.0.to_str()?);
        let is_done = about(root, &["add"], &files).is_some()
            && about(root, &["-c", &hooks, "commit", "--only", "-m", message, "-m", author], &files).is_some();
        if !is_done {
            about(root, &["reset", "-q", "HEAD"], &files);
            return None;
        }
        Some(done(root, &["rev-parse", "HEAD"]).unwrap_or_default().trim_matches(is_space).to_owned())
    }
}

/// An empty folder where Git looks for hooks, so that none of the repository runs.
struct NoHooks(PathBuf);

impl NoHooks {
    fn new() -> Option<Self> {
        let folder = std::env::temp_dir().join(format!("chorastra-hooks-{}", unique().ok()?));
        std::fs::create_dir(&folder).ok()?;
        Some(NoHooks(folder))
    }
}

impl Drop for NoHooks {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// The line that tells which model did the work.
fn author(session: &Session, task: &str) -> Option<String> {
    let sql = "SELECT provider, model FROM attempts WHERE task_id=? AND status='succeeded' ORDER BY rowid DESC LIMIT 1";
    let rows = session.db.query(sql, &[task.into()]).ok()?;
    let (provider, model) = rows.first().map_or(("", &Cell::Null), |row| (row[0].text(), &row[1]));
    let (name, domain) = match provider {
        "codex" => ("Codex", "openai.com"),
        "claude" => ("Claude", "anthropic.com"),
        "agy" => ("Gemini", "google.com"),
        _ => ("Chorastra", "localhost"),
    };
    let model = model.text().split('\n').next().unwrap_or_default().trim_matches(is_space).replace(['<', '>', '\r'], "");
    let model = if model.is_empty() || model.to_lowercase() == name.to_lowercase() { String::new() } else { format!(" ({model})") };
    Some(format!("Co-Authored-By: {name}{model} <noreply@{domain}>"))
}

fn is_sound(message: &str) -> bool {
    let names_author = |line: &&str| line.trim_start_matches(is_space).to_lowercase().starts_with("co-authored-by:");
    !is_blank(message) && length(message) <= LONGEST && !message.contains('\0') && !lines(message).iter().any(names_author)
}

pub fn commit(words: &[&str], home: &Path, is_plain: bool) -> Option<ExitCode> {
    let args = Args::parse(words)?;
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let work = Work::of(&session.db, home, &rules, args.task?)?;
    let ready = Ready::of(&work, &rules)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    if !args.yes {
        return Some(print(&ready.preview(&work, &session, &theme)?));
    }
    let message = args.message.filter(|message| is_sound(message))?;
    let sha = ready.commit(message.trim_matches(is_space), &author(&session, &work.task)?)?;
    let record = json!({"commit": {"sha": sha, "archivos": Value::from(ready.files)}});
    if let Err(error) = add_all_to_meta(&session.db, &work.task, "agent.commit", record) {
        return Some(broken(error));
    }
    let mut out = vec![theme.header(texts.get("cli_commit_title"), &work.task), String::new()];
    out.extend(theme.summary(&texts.with("cli_commit_saved", &[("sha", first(&sha, 12))]), Tone::Cyan));
    Some(print(&out.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_names_one_task() {
        let args = Args::parse(&["T-1", "--message", "Fix it", "--yes"]).unwrap();
        assert_eq!(args, Args { task: Some("T-1"), message: Some("Fix it"), yes: true });
        assert_eq!(Args::parse(&["--message=- a", "T-1"]).unwrap().message, Some("- a"));
        for words in [&["T-1", "T-2"][..], &["T-1", "--message"], &["T-1", "--message", "-x"], &["T-1", "--si"]] {
            assert_eq!(Args::parse(words), None, "{words:?}");
        }
    }

    #[test]
    fn only_this_program_names_the_author() {
        assert!(is_sound("Fix it\n\nBy hand") && is_sound(&"x".repeat(LONGEST)));
        for wrong in ["", " \n", "a\0", "Fix\n  CO-authored-by: me", &"x".repeat(LONGEST + 1)] {
            assert!(!is_sound(wrong), "{wrong}");
        }
    }
}
