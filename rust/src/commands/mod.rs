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
pub mod show;
mod tasks;
pub mod templates;
pub mod today;
pub mod usage;

use std::io::{Write, stdout};
use std::process::ExitCode;

use serde_json::{Map, Value};

use crate::config::home;
use crate::db::{Cell, Db, Error};
use crate::json::float;
use crate::messages::Texts;
use crate::outcome::{finish, finish_text};
use crate::send::store::change;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{is_blank, lines, squeeze};

fn canonical_command(name: &str) -> &str {
    match name {
        "consola" => "console",
        "asistente" => "setup",
        "ajustes" => "settings",
        "agente" => "agent",
        "cambios" => "changes",
        "aplicar" => "apply",
        "deshacer" => "undo",
        "descartar" => "discard",
        "commit-tarea" => "commit-task",
        "orquestador" => "orchestrator",
        "aprobar-plan" => "approve-plan",
        "permisos" => "permissions",
        "aprobaciones" => "approvals",
        "proyecto" => "project",
        "plantilla" => "template",
        "ficha" => "brief",
        "buscar" => "search",
        "consumo" => "usage",
        "nuevo" => "init",
        other => other,
    }
}

pub fn run(words: &[&str]) -> Option<ExitCode> {
    // --plain is accepted anywhere before `--`.
    let end = words.iter().position(|word| *word == "--").unwrap_or(words.len());
    let plain = words[..end].contains(&"--plain");
    let rest: Vec<&str> = words.iter().enumerate().filter(|&(at, word)| at > end || *word != "--plain").map(|(_, word)| *word).collect();
    let (&first, args) = rest.split_first()?;
    let cmd = canonical_command(first);
    if cmd == "ask" {
        return ask::ask(&ask_args::AskArgs::parse(args)?, &home(), plain);
    }
    let theme = || Theme::for_stdout(plain);
    match cmd {
        "agent" => finish(agent::agent(&agent::AgentArgs::parse(args)?, &home(), plain), &home(), plain),
        "duel" => finish(duel::duel(&duel::DuelArgs::parse(args)?, &home(), plain), &home(), plain),
        "delegate" => delegate::delegate(&delegate::DelegateArgs::parse(args)?, &home(), plain),
        "plan" => plan::plan(&plan::PlanArgs::parse(args)?, &home(), plain),
        "orchestrator" => finish_text(plan::orchestrator(args, &home(), &theme()), &home(), plain),
        "approve-plan" => finish(agent::approve_plan(args, &home(), plain), &home(), plain),
        "project" => finish(projects::project(args, &home(), plain), &home(), plain),
        "chat" => finish_text(projects::chat(args, &home(), plain), &home(), plain),
        "template" => finish_text(templates::template(args, &home(), plain), &home(), plain),
        "backup" => finish(backup::backup(args, &home(), plain), &home(), plain),
        "brief" => finish(brief::brief(args, &home(), plain), &home(), plain),
        "check" => finish(check::check(args, &home(), plain), &home(), plain),
        "context" => finish(context::context(args, &home(), plain), &home(), plain),
        "follow" => follow::follow(args, &home(), plain),
        "handoff" => finish(handoff::handoff(args, &home(), plain), &home(), plain),
        "list" => finish_text(lists::list_cmd(args, &home(), plain), &home(), plain),
        "sessions" => finish_text(lists::sessions_cmd(args, &home(), plain), &home(), plain),
        "show" => finish_text(show::run(args, &home(), plain), &home(), plain),
        "search" => finish_text(search::run(args, &home(), plain), &home(), plain),
        "note" => finish_text(notes::cmd_note(args, &home(), plain), &home(), plain),
        "memory" => finish_text(notes::cmd_memory(args, &home(), plain), &home(), plain),
        "today" => finish_text(today::cmd_today(args, &home(), plain), &home(), plain),
        "cancel" => finish(tasks::cancel(args, &home(), plain), &home(), plain),
        "dismiss" => finish_text(tasks::dismiss(args, &home(), plain), &home(), plain),
        "verdict" => finish_text(tasks::verdict(args, &home(), plain), &home(), plain),
        "reconcile" => finish_text(tasks::reconcile_cmd(args, &home(), plain), &home(), plain),
        "map" => finish(map::map(args, &home(), plain), &home(), plain),
        "permissions" => finish(permissions::permissions(args, &home(), plain), &home(), plain),
        "approvals" => finish_text(permissions::approvals(args, &home(), plain), &home(), plain),
        "changes" => finish(review::changes(args, &home(), plain), &home(), plain),
        "apply" => finish(review::apply(args, &home(), plain), &home(), plain),
        "undo" => finish(review::undo(args, &home(), plain), &home(), plain),
        "discard" => finish(review::discard(args, &home(), plain), &home(), plain),
        "commit-task" => finish(commit::commit(args, &home(), plain), &home(), plain),
        "quota" => finish_text(quota::cmd_quota(args, &home(), plain), &home(), plain),
        "account" => finish_text(account::cmd_account(args, &home(), plain), &home(), plain),
        "models" => finish_text(models::cmd_models(args, &home(), plain), &home(), plain),
        "local-models" => finish(local_models::models(args, &home(), plain), &home(), plain),
        "settings" => finish_text(settings::settings(args, &home(), plain), &home(), plain),
        "usage" => finish_text(usage::cmd_usage(args, &home(), plain), &home(), plain),
        "report" => finish_text(report::cmd_report(args, &home(), plain), &home(), plain),
        "reassign" => reassign::reassign(args, &home(), plain),
        "setup" => finish(setup::setup(args, &home(), plain), &home(), plain),
        "init" => finish(init::init(args, &home(), plain), &home(), plain),
        "console" => finish(crate::console::loop_run::cmd_console(args, &home(), plain), &home(), plain),
        "app" | "ui" => app::run(cmd == "app", app::port(args)?),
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

/// What a client reported about a call. Nothing for a number of another kind, which only the engine can add.
fn reported(usage: &Map<String, Value>, field: &str) -> Option<Option<i64>> {
    usage.get(field).filter(|value| !value.is_null()).map_or(Some(None), |value| value.as_i64().map(Some))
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
