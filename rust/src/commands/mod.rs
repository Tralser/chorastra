//! The commands that run here. Each one returns nothing when it meets something it does not know, and the request
//! then goes to the Python engine untouched.

mod account;
mod agent;
mod app;
pub mod ask;
pub mod ask_args;
mod ask_audit;
mod ask_context;
mod ask_estimate;
mod backup;
mod brief;
mod bundle;
pub mod check;
mod commit;
mod context;
mod delegate;
pub mod duel;
mod follow;
mod given;
mod handoff;
mod init;
pub mod lists;
mod local_models;
mod map;
mod models;
mod notes;
mod permissions;
mod plan;
pub mod plan_run;
pub mod projects;
pub mod quota;
mod reassign;
pub mod report;
pub mod review;
pub mod search;
pub mod settings;
pub mod setup;
mod setup_interactive;
pub mod show;
mod tasks;
pub mod templates;
pub mod today;
pub mod usage;

use std::io::{Write, stdout};
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Map, Value};

use crate::config::home;
use crate::db::{Cell, Db, Error};
use crate::json::float;
use crate::messages::Texts;
use crate::send::quota::read_all;
use crate::send::store::change;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{is_blank, lines, squeeze};

pub fn run(words: &[&str]) -> Option<ExitCode> {
    // --plain is accepted anywhere before `--`, except for the words that `gh` receives.
    let first = words.iter().find(|word| !word.starts_with('-'))?;
    if *first == "gh" {
        return None;
    }
    let end = words.iter().position(|word| *word == "--").unwrap_or(words.len());
    let plain = words[..end].contains(&"--plain");
    let rest: Vec<&str> = words.iter().enumerate().filter(|&(at, word)| at > end || *word != "--plain").map(|(_, word)| *word).collect();
    if let ["ask", ref args @ ..] = rest[..] {
        return ask::ask(&ask_args::AskArgs::parse(args)?, &home(), plain);
    }
    match rest[..] {
        ["agent", ref args @ ..] => return agent::agent(&agent::AgentArgs::parse(args)?, &home(), plain),
        ["duel", ref args @ ..] => return duel::duel(&duel::DuelArgs::parse(args)?, &home(), plain),
        ["delegate", ref args @ ..] => return delegate::delegate(&delegate::DelegateArgs::parse(args)?, &home(), plain),
        ["plan", ref args @ ..] => return plan::plan(&plan::PlanArgs::parse(args)?, &home(), plain),
        ["project", ref args @ ..] => return projects::project(args, &home(), plain),
        ["backup", ref args @ ..] => return backup::backup(args, &home(), plain),
        ["brief", ref args @ ..] => return brief::brief(args, &home(), plain),
        ["check", ref args @ ..] => return check::check(args, &home(), plain),
        ["context", ref args @ ..] => return context::context(args, &home(), plain),
        ["follow", ref args @ ..] => return follow::follow(args, &home(), plain),
        ["handoff", ref args @ ..] => return handoff::handoff(args, &home(), plain),
        ["local-models", ref args @ ..] => return local_models::models(args, &home(), plain),
        ["reassign", ref args @ ..] => return reassign::reassign(args, &home(), plain),
        ["setup", ref args @ ..] => return setup::setup(args, &home(), plain),
        ["init" | "nuevo", ref args @ ..] => return init::init(args, &home(), plain),
        ["console" | "consola", ref args @ ..] => return crate::console::loop_run::cmd_console(args, &home(), plain),
        _ => {}
    }
    if let Some(text) = decided(&rest, &home(), plain) {
        return Some(print(&text));
    }
    if end < words.len() {
        return None;
    }
    if let ["app" | "ui", ref args @ ..] = words[..] {
        return app::run(words[0] == "app", app::port(args)?);
    }
    let theme = || Theme::for_stdout(plain);
    let text = match rest[..] {
        ["list", ref args @ ..] => lists::list(&lists::ListArgs::parse(args)?, &Session::open(&home())?, &theme())?,
        ["sessions"] => lists::sessions(&Session::open(&home())?, &theme())?,
        ["show", "--json", task] | ["show", task, "--json"] => show::json(value(task)?, &Session::open(&home())?)?,
        ["show", task] => show::show(value(task)?, &Session::open(&home())?, &theme())?,
        ["search", ref args @ ..] => search::search(&search::SearchArgs::parse(args)?, &Session::open(&home())?, &theme())?,
        ["today"] => today::today(&Session::open(&home())?, &theme())?,
        ["today", "--json"] => today::json(&Session::open(&home())?)?,
        ["quota"] | ["quota", "show"] => quota::quota(&Session::open(&home())?, &theme())?,
        ["quota", "--refresh"] | ["quota", "show", "--refresh"] | ["quota", "--refresh", "show"] => {
            let session = Session::open(&home())?;
            read_all(&session);
            quota::quota(&session, &theme())?
        }
        ["account"] | ["account", "show"] => account::accounts(&Session::open(&home())?, &theme(), Vec::new())?,
        ["models", ref args @ ..] => models::models(args, &Session::open(&home())?, &home(), &theme())?,
        ["usage", ref args @ ..] => usage::usage(&usage::UsageArgs::parse(args)?, &Session::open(&home())?, &home(), &theme())?,
        ["report", ref args @ ..] => report::report(&report::ReportArgs::parse(args)?, &Session::open(&home())?, &theme())?,
        ["note", "list"] => notes::list("chorastra", &Session::open(&home())?, &theme())?,
        ["note", "list", "--project", project] => notes::list(value(project)?, &Session::open(&home())?, &theme())?,
        ["note", "show", id] => notes::show(id, &Session::open(&home())?, &theme())?,
        ["memory", "pending"] => notes::pending(&Session::open(&home())?, &theme())?,
        ["memory", "brief", ref args @ ..] => notes::brief(&notes::BriefArgs::parse(args)?, &Session::open(&home())?, &theme())?,
        ["approvals", ref args @ ..] => permissions::approvals(args, &Session::open(&home())?, &theme())?,
        ["permissions", ref args @ ..] => return permissions::permissions(args, &home(), plain),
        ["changes", ref args @ ..] => return review::changes(args, &home(), plain),
        ["apply", ref args @ ..] => return review::apply(args, &home(), plain),
        ["undo", ref args @ ..] => return review::undo(args, &home(), plain),
        ["discard", ref args @ ..] => return review::discard(args, &home(), plain),
        ["orchestrator", ref args @ ..] => plan::orchestrator(args, &Session::open(&home())?, &home(), &theme())?,
        ["commit-task", ref args @ ..] => return commit::commit(args, &home(), plain),
        ["approve-plan", ref args @ ..] => return agent::approve_plan(args, &home(), plain),
        ["map", ref args @ ..] => return map::map(args, &home(), plain),
        _ => return None,
    };
    Some(print(&text))
}

/// The commands that only keep something the user decides.
fn decided(words: &[&str], home: &Path, is_plain: bool) -> Option<String> {
    let theme = Theme::for_stdout(is_plain);
    let session = || Session::open(home);
    match *words {
        ["cancel", ref args @ ..] => tasks::cancel(args, &session()?, &theme),
        ["dismiss", ref args @ ..] => tasks::dismiss(args, &session()?, &theme),
        ["verdict", ref args @ ..] => tasks::verdict(args, &session()?, home, &theme),
        ["reconcile"] => tasks::reconcile(&session()?, &theme),
        ["note", "add", ref args @ ..] => notes::add(args, &session()?, &theme),
        ["note", "close", id] => notes::close(id, &session()?, &theme),
        ["memory", action @ ("accept" | "reject"), id] => notes::decide(action, id, &session()?, &theme),
        ["account", "set", ref args @ ..] => account::set(args, &session()?, &theme),
        ["quota", "set", ref args @ ..] => quota::set(args, &session()?, &theme),
        ["settings", ref args @ ..] => settings::settings(args, &session()?, home, &theme),
        ["template", ref args @ ..] => templates::template(args, &session()?, &theme),
        ["chat", ref args @ ..] => projects::chat(args, &session()?, home, &theme),
        _ => None,
    }
}

/// Keep something and say how things are now. With an answer that cannot be written here nothing is kept, so that the
/// engine can do all of it.
fn recorded(db: &Db, work: impl FnOnce() -> Option<String>) -> Option<String> {
    change(db, || work().ok_or_else(|| Error::new("for the engine"))).ok()
}

/// A title and one line that says what was done.
fn said(theme: &Theme, title: &str, about: &str, text: &str, tone: Tone) -> String {
    let mut out = vec![theme.header(title, about), String::new()];
    out.extend(theme.summary(text, tone));
    out.join("\n")
}

/// A word that cannot be mistaken for an option.
fn value(word: &str) -> Option<&str> {
    (!word.is_empty() && !word.starts_with('-')).then_some(word)
}

/// Days written with digits and at most one point.
fn days(word: &str) -> Option<f64> {
    let is_plain = word.bytes().all(|b| b.is_ascii_digit() || b == b'.') && word.bytes().any(|b| b.is_ascii_digit());
    word.parse().ok().filter(|_| is_plain)
}

/// What a client reported about a call. Nothing for a number of another kind, which only the engine can add.
fn reported(usage: &Map<String, Value>, field: &str) -> Option<Option<i64>> {
    usage.get(field).filter(|value| !value.is_null()).map_or(Some(None), |value| value.as_i64().map(Some))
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

/// Say why something that is already recorded could not go on.
fn refuse(why: &str, texts: &Texts, is_plain: bool) -> ExitCode {
    let theme = Theme::for_stderr(is_plain);
    let look = Row { name_width: 9, name_tone: Tone::Error, detail_tone: Tone::Cream };
    let lines = theme.row(&theme.icon(Icon::Error), texts.get("cli_rejected_word"), why, &look);
    ask::Notes { theme: &theme, lines }.say();
    ExitCode::from(2)
}

pub fn model_name(provider: &str) -> &str {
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
pub fn title(message: &str) -> String {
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
