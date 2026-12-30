//! `chorastra commit-task`: a commit with only the files that a task applied. Nothing else that is pending goes in.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use super::given::Given;
use super::print;
use super::review::{broken, plain};
use crate::db::Cell;
use crate::disk::unique;
use crate::json::is_set;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::review::copy::{Work, target_checked};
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
        let known = [("--yes", "yes", false), ("--si", "yes", false), ("--message", "message", true), ("--mensaje", "message", true)];
        let given = Given::parse(words, 1..=1, &known)?;
        Some(Args { task: given.places.first().copied(), message: given.one("message"), yes: given.has("yes") })
    }
}

/// Run Git and wrap non-zero exit codes as `err_git` PolicyError, matching `task_commit.command`.
fn done_checked(home: &Path, root: &Path, args: &[&str]) -> Answer<String> {
    let answer = git(root, args, PATIENCE).or_unexpected()?;
    if answer.code == Some(0) {
        return Ok(answer.output);
    }
    let code = answer.code.or_unexpected()?.to_string();
    let command = args.join(" ");
    let detail = answer.errors.trim_matches(is_space);
    Err(Stop::install(home, "err_git", &[("command", &command), ("code", &code), ("detail", detail)]))
}

/// The same about some files.
fn about_checked(home: &Path, root: &Path, args: &[&str], files: &[&str]) -> Answer<String> {
    done_checked(home, root, &[&[BY_NAME], args, &["--"], files].concat())
}

/// What a commit of a task needs, refusing every invalid state in the exact order of `task_commit.prepare`.
struct Ready {
    root: PathBuf,
    files: Vec<String>,
}

impl Ready {
    fn of(home: &Path, work: &Work, rules: &Rules) -> Answer<Self> {
        let applied = work.meta.get("applied").and_then(Value::as_object).and_then(|a| a.get("applied")).and_then(Value::as_array);
        let has_paths = applied.is_some_and(|list| !list.is_empty());
        if !has_paths || work.mode != "worktree" || !rules.allows(&work.folder) {
            return Err(Stop::install(home, "cli_commit_err_need_git", &[]));
        }
        if is_set(work.meta.get("commit")) {
            return Err(Stop::install(home, "cli_commit_err_already", &[]));
        }
        let root = work.folder.clone();
        let top = done_checked(home, &root, &["rev-parse", "--show-toplevel"])?;
        if real(Path::new(top.trim_matches(is_space))).or_unexpected()? != root {
            return Err(Stop::install(home, "cli_commit_err_root", &[]));
        }
        let mut files = Vec::new();
        for file in applied.or_unexpected()? {
            let (_, name) = target_checked(home, rules, &root, file.as_str().or_unexpected()?)?;
            if !files.contains(&name) {
                files.push(name);
            }
        }
        Ok(Ready { root, files })
    }

    fn names(&self) -> Vec<&str> {
        self.files.iter().map(String::as_str).collect()
    }

    /// What would go in, for the user to decide.
    fn preview(&self, home: &Path, work: &Work, session: &Session, theme: &Theme) -> Answer<String> {
        let texts = session.texts;
        let branch = done_checked(home, &self.root, &["branch", "--show-current"])?;
        let branch = Some(branch.trim_matches(is_space)).filter(|branch| !branch.is_empty());
        let tests = work.meta.get("pruebas").filter(|tests| is_set(Some(tests)));
        let tests = tests.and_then(|tests| tests.get("real")).filter(|tests| !tests.is_null());
        let passed = match tests {
            None => None,
            Some(tests) => Some(tests.get("rc").or_unexpected()?.as_i64() == Some(0)),
        };
        let tests = texts.get(match passed {
            None => "cli_commit_tests_none",
            Some(true) => "cli_commit_tests_ok",
            Some(false) => "cli_commit_tests_fail",
        });
        let pending = done_checked(home, &self.root, &["status", "--porcelain=v1", "--no-renames", "-z"])?;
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
        Ok(out.join("\n"))
    }

    /// Make the commit and say which one it is. If Git refuses, everything is left as it was.
    fn commit(&self, home: &Path, message: &str, author: &str) -> Answer<String> {
        let (root, files) = (&self.root, self.names());
        if !about_checked(home, root, &["diff", "--cached", "--name-only", "-z"], &files)?.is_empty() {
            return Err(Stop::install(home, "cli_commit_err_staged", &[]));
        }
        about_checked(home, root, &["add"], &files)?;
        let hooks = NoHooks::new().or_unexpected()?;
        let hooks = format!("core.hooksPath={}", hooks.0.to_str().or_unexpected()?);
        if let Err(err) = about_checked(home, root, &["-c", &hooks, "commit", "--only", "-m", message, "-m", author], &files) {
            let _ = about_checked(home, root, &["reset", "-q", "HEAD"], &files);
            return Err(err);
        }
        Ok(done_checked(home, root, &["rev-parse", "HEAD"])?.trim_matches(is_space).to_owned())
    }
}

/// An empty folder where Git looks for hooks, so that none of the repository runs.
struct NoHooks(PathBuf);

impl NoHooks {
    fn new() -> Option<Self> {
        let suffix = format!("{}{}", unique().ok()?, &unique().ok()?[..2]);
        let folder = std::env::temp_dir().join(format!("chorastra-hooks-{suffix}"));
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

fn check_message<'a>(home: &Path, message: Option<&'a str>) -> Answer<&'a str> {
    let Some(message) = message else {
        return Err(Stop::install(home, "cli_commit_err_message", &[]));
    };
    if is_blank(message) || length(message) > LONGEST || message.contains('\0') {
        return Err(Stop::install(home, "cli_commit_err_message", &[]));
    }
    let names_author = |line: &&str| line.trim_start_matches(is_space).to_lowercase().starts_with("co-authored-by:");
    if lines(message).iter().any(names_author) {
        return Err(Stop::install(home, "cli_commit_err_coauthor", &[]));
    }
    Ok(message.trim_matches(is_space))
}

pub fn commit(words: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let args = Args::parse(words).or_unexpected()?;
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let work = Work::of_checked(&session.db, home, &rules, session.texts, args.task.or_unexpected()?, true)?;
    let ready = Ready::of(home, &work, &rules)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    if !args.yes {
        return Ok(print(&ready.preview(home, &work, &session, &theme)?));
    }
    let message = check_message(home, args.message)?;
    let sha = ready.commit(home, message, &author(&session, &work.task).or_unexpected()?)?;
    let record = json!({"commit": {"sha": sha, "archivos": Value::from(ready.files)}});
    if let Err(error) = add_all_to_meta(&session.db, &work.task, "agent.commit", record) {
        return Ok(broken(error));
    }
    let mut out = vec![theme.header(texts.get("cli_commit_title"), &work.task), String::new()];
    out.extend(theme.summary(&texts.with("cli_commit_saved", &[("sha", first(&sha, 12))]), Tone::Cyan));
    Ok(print(&out.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::given::typed;

    fn parse(words: &[&str]) -> Option<Args<'static>> {
        Args::parse(&typed("commit-task", words)?)
    }

    #[test]
    fn a_request_names_one_task() {
        let args = parse(&["T-1", "--message", "Fix it", "--yes"]).unwrap();
        assert_eq!(args, Args { task: Some("T-1"), message: Some("Fix it"), yes: true });
        assert_eq!(parse(&["--message=- a", "T-1"]).unwrap().message, Some("- a"));
        assert!(parse(&["T-1", "--si"]).unwrap().yes);
        for words in [&["T-1", "T-2"][..], &["T-1", "--message"], &["T-1", "--message", "-x"]] {
            assert_eq!(parse(words), None, "{words:?}");
        }
    }

    #[test]
    fn only_this_program_names_the_author() {
        let home = std::env::temp_dir();
        assert!(check_message(&home, Some("Fix it\n\nBy hand")).is_ok());
        assert!(check_message(&home, Some(&"x".repeat(LONGEST))).is_ok());
        for wrong in ["", " \n", "a\0", "Fix\n  CO-authored-by: me", &"x".repeat(LONGEST + 1)] {
            assert!(matches!(check_message(&home, Some(wrong)), Err(Stop::Refuse(_))), "{wrong}");
        }
    }
}
