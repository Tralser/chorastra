//! The commands that run here. Each one returns nothing when it meets something it does not know, and the request
//! then goes to the Python engine untouched.

mod lists;
mod notes;
mod quota;
mod search;
mod show;
mod today;

use std::io::{Write, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::{Map, Value};

use crate::config;
use crate::db::{Cell, Db};
use crate::json::float;
use crate::messages::Texts;
use crate::term::Theme;
use crate::text::{is_blank, is_space, lines, squeeze};

const WAIT_MS: i32 = 30_000;

pub fn run(words: &[&str]) -> Option<ExitCode> {
    // --plain is accepted anywhere before `--`, except for the words that `gh` receives.
    let first = words.iter().find(|word| !word.starts_with('-'))?;
    if *first == "gh" || words.contains(&"--") {
        return None;
    }
    let rest: Vec<&str> = words.iter().copied().filter(|word| *word != "--plain").collect();
    let theme = || Theme::for_stdout(words.len() != rest.len());
    let text = match rest[..] {
        ["list", ref args @ ..] => lists::list(&lists::ListArgs::parse(args)?, &Session::open()?, &theme())?,
        ["sessions"] => lists::sessions(&Session::open()?, &theme())?,
        ["show", "--json", task] | ["show", task, "--json"] => show::json(value(task)?, &Session::open()?)?,
        ["show", task] => show::show(value(task)?, &Session::open()?, &theme())?,
        ["search", ref args @ ..] => search::search(&search::SearchArgs::parse(args)?, &Session::open()?, &theme())?,
        ["today"] => today::today(&Session::open()?, &theme())?,
        ["today", "--json"] => today::json(&Session::open()?)?,
        ["quota"] | ["quota", "show"] => quota::quota(&Session::open()?, &theme())?,
        ["note", "list"] => notes::list("chorastra", &Session::open()?, &theme())?,
        ["note", "list", "--project", project] => notes::list(value(project)?, &Session::open()?, &theme())?,
        ["note", "show", id] => notes::show(id, &Session::open()?, &theme())?,
        ["memory", "pending"] => notes::pending(&Session::open()?, &theme())?,
        ["memory", "brief", ref args @ ..] => notes::brief(&notes::BriefArgs::parse(args)?, &Session::open()?, &theme())?,
        _ => return None,
    };
    Some(print(&text))
}

/// A word that cannot be mistaken for an option.
fn value(word: &str) -> Option<&str> {
    (!word.is_empty() && !word.starts_with('-')).then_some(word)
}

/// A number written with digits only.
fn count(word: &str) -> Option<i64> {
    word.bytes().all(|b| b.is_ascii_digit()).then(|| word.parse().ok())?
}

fn print(text: &str) -> ExitCode {
    let text = if cfg!(windows) { text.replace('\n', "\r\n") + "\r\n" } else { format!("{text}\n") };
    let mut out = stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// The open database with the settings and the language of the texts.
struct Session {
    db: Db,
    texts: Texts,
    settings: Map<String, Value>,
}

impl Session {
    /// Only with sound settings and an up-to-date database: the engine creates, migrates and explains the rest.
    fn open() -> Option<Self> {
        let home: PathBuf = config::home();
        let settings = config::sound(&home)?;
        let db = Db::open(&config::database(&home), WAIT_MS).ok()?;
        let has = |table: &str, column: &str| db.columns(table).iter().any(|name| name == column);
        if !(has("tasks", "meta") && has("attempts", "superseded_by") && has("session_fork", "parent") && has("notes", "state")) {
            return None;
        }
        Some(Session { db, texts: Texts::new(config::language(&home)), settings })
    }

    fn status(&self, status: &str) -> String {
        let status = status.trim_matches(is_space);
        let known = status.to_lowercase();
        match known.as_str() {
            "cancelled" | "completed" | "failed" | "interrupted" | "partial" | "queued" | "rate_limited" | "running" | "succeeded"
            | "timeout" | "waiting_quota" => self.texts.get(&format!("cli_status_{known}")).to_owned(),
            _ => status.to_owned(),
        }
    }
}

fn model_name(provider: &str) -> &str {
    match provider {
        "codex" => "Codex",
        "agy" => "Gemini",
        "agy-claude" => "Agy Claude",
        "claude" => "Claude",
        _ => provider,
    }
}

/// A stored value as the engine writes it inside a text.
fn shown(cell: &Cell) -> String {
    match cell {
        Cell::Null => "None".into(),
        Cell::Int(n) => n.to_string(),
        Cell::Real(n) => float(*n),
        Cell::Text(text) => text.clone(),
    }
}

/// Name a chat after its first message: the opening line without list marks, cut at a word.
fn title(message: &str) -> String {
    let line = lines(message).into_iter().find(|line| !is_blank(line)).map(squeeze).unwrap_or_default();
    let line = line.trim_start_matches(['#', '*', '-', '>', ' ']);
    if line.chars().count() <= 60 {
        return line.to_owned();
    }
    let cut: String = line.chars().take(60).collect();
    let words = cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words);
    format!("{}…", words.trim_end_matches([',', '.', ';', ':']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_come_from_the_first_line_and_end_at_a_word() {
        assert_eq!(title("\n  ## Plan   the garden\nmore"), "Plan the garden");
        assert_eq!(title(&"word, ".repeat(20)), format!("{}…", "word, ".repeat(10).trim_end_matches([',', ' '])));
    }
}
