//! The commands of the terminal. Each one answers with its exit code, or says why it was refused.

mod account;
mod agent;
pub mod app;
pub mod ask;
pub mod ask_args;
pub mod ask_audit;
mod ask_context;
mod ask_estimate;
mod backup;
mod brief;
mod bring;
mod bundle;
pub mod check;
mod commit;
mod connections;
mod context;
pub mod delegate;
pub mod duel;
pub mod follow;
pub mod given;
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
mod shortcut;
pub mod show;
mod skills;
mod tasks;
pub mod templates;
pub mod today;
mod understand;
pub mod usage;

use std::io::{Read, Write, stdin, stdout};
use std::process::ExitCode;

use serde_json::{Map, Value};

use crate::config::home;
use crate::db::{Cell, Db, Error};
use crate::help::{self, Reading};
use crate::json::float;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, finish};
use crate::send::store::change;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{is_blank, lines, squeeze};

/// Run a command line.
pub fn run(words: &[&str]) -> ExitCode {
    match help::read(words) {
        Reading::Said(code) => code,
        Reading::Command { plain, words } => {
            let words: Vec<&str> = words.iter().map(String::as_str).collect();
            finish(command(words[0], &words[1..], plain), &home(), plain)
        }
    }
}

/// Run a command whose words have already been read.
pub fn command(cmd: &str, args: &[&str], plain: bool) -> Answer<ExitCode> {
    let theme = || Theme::for_stdout(plain);
    match cmd {
        "ask" => ask::ask(&ask_args::AskArgs::parse(args).or_unexpected()?, &home(), plain),
        "agent" => agent::agent(&agent::AgentArgs::parse(args).or_unexpected()?, &home(), plain),
        "duel" => duel::duel(&duel::DuelArgs::parse(args).or_unexpected()?, &home(), plain),
        "delegate" => delegate::delegate(&delegate::DelegateArgs::parse(args).or_unexpected()?, &home(), plain),
        "plan" => plan::plan(&plan::PlanArgs::parse(args).or_unexpected()?, &home(), plain),
        "orchestrator" => plan::orchestrator(args, &home(), &theme()).map(|text| print(&text)),
        "approve-plan" => agent::approve_plan(args, &home(), plain),
        "try-again" => agent::try_again(args, &home(), plain),
        "project" => projects::project(args, &home(), plain),
        "chat" => projects::chat(args, &home(), plain).map(|text| print(&text)),
        "template" => templates::template(args, &home(), plain).map(|text| print(&text)),
        "backup" => backup::backup(args, &home(), plain),
        "bring" => bring::run(args, &home(), plain).map(|text| print(&text)),
        "brief" => brief::brief(args, &home(), plain),
        "check" => check::check(args, &home(), plain),
        "connections" => connections::run(args, &home(), plain).map(|text| print(&text)),
        "context" => context::context(args, &home(), plain),
        "follow" => follow::follow(args, &home(), plain),
        "handoff" => handoff::handoff(args, &home(), plain),
        "list" => lists::list_cmd(args, &home(), plain).map(|text| print(&text)),
        "sessions" => lists::sessions_cmd(args, &home(), plain).map(|text| print(&text)),
        "show" => show::run(args, &home(), plain).map(|text| print(&text)),
        "search" => search::run(args, &home(), plain).map(|text| print(&text)),
        "note" => notes::cmd_note(args, &home(), plain).map(|text| print(&text)),
        "memory" => notes::cmd_memory(args, &home(), plain).map(|text| print(&text)),
        "today" => today::cmd_today(args, &home(), plain).map(|text| print(&text)),
        "cancel" => tasks::cancel(args, &home(), plain),
        "dismiss" => tasks::dismiss(args, &home(), plain).map(|text| print(&text)),
        "verdict" => tasks::verdict(args, &home(), plain).map(|text| print(&text)),
        "reconcile" => tasks::reconcile_cmd(args, &home(), plain).map(|text| print(&text)),
        "map" => map::map(args, &home(), plain),
        "skills" => skills::skills(args, &home(), plain),
        "understand" => understand::understand(args, &home(), plain),
        "permissions" => permissions::permissions(args, &home(), plain),
        "approvals" => permissions::approvals(args, &home(), plain).map(|text| print(&text)),
        "changes" => review::changes(args, &home(), plain),
        "apply" => review::apply(args, &home(), plain),
        "undo" => review::undo(args, &home(), plain),
        "discard" => review::discard(args, &home(), plain),
        "commit-task" => commit::commit(args, &home(), plain),
        "quota" => quota::cmd_quota(args, &home(), plain).map(|text| print(&text)),
        "account" => account::cmd_account(args, &home(), plain).map(|text| print(&text)),
        "models" => models::cmd_models(args, &home(), plain).map(|text| print(&text)),
        "local-models" => local_models::models(args, &home(), plain),
        "settings" => settings::settings(args, &home(), plain).map(|text| print(&text)),
        "usage" => usage::cmd_usage(args, &home(), plain).map(|text| print(&text)),
        "report" => report::cmd_report(args, &home(), plain).map(|text| print(&text)),
        "reassign" => reassign::reassign(args, &home(), plain),
        "setup" => setup::setup(args, &home(), plain),
        "init" => init::init(args, &home(), plain),
        "console" => crate::console::loop_run::cmd_console(args, &home(), plain),
        "app" => app::app(args, &home(), plain),
        "ui" => app::ui(args, &home()),
        _ => Err(Stop::unexpected()),
    }
}

/// Keep something and say how things are now. Without an answer nothing is kept.
fn recorded(db: &Db, work: impl FnOnce() -> Option<String>) -> Option<String> {
    change(db, || work().ok_or_else(|| Error::new("without an answer"))).ok()
}

/// All of the standard input as text, with every end of line as `\n`.
fn typed_in(texts: &Texts) -> Answer {
    let mut raw = Vec::new();
    stdin().read_to_end(&mut raw).or_unexpected()?;
    let text = String::from_utf8(raw).map_err(|_| Stop::refuse(texts, "err_file_utf8", &[]))?;
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

/// A title and one line that says what was done.
fn said(theme: &Theme, title: &str, about: &str, text: &str, tone: Tone) -> String {
    let mut out = vec![theme.header(title, about), String::new()];
    out.extend(theme.summary(text, tone));
    out.join("\n")
}

/// How much a client reported about a call, in whole tokens. Nothing when it reported no amount.
fn reported(usage: &Map<String, Value>, field: &str) -> Option<i64> {
    let amount = usage.get(field)?;
    amount.as_i64().or_else(|| amount.as_f64().map(|amount| amount.round() as i64))
}

pub(crate) fn print(text: &str) -> ExitCode {
    let text = if cfg!(windows) { text.replace('\n', "\r\n") + "\r\n" } else { format!("{text}\n") };
    let mut out = stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// Say why something that is already recorded could not go on.
pub(crate) fn refuse(why: &str, texts: &Texts, is_plain: bool) -> ExitCode {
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

/// A stored value inside a text.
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
