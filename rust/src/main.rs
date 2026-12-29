//! Chorastra in Rust.
//!
//! The port moves one command at a time. What is already here runs natively; everything else, and any request this
//! program does not fully recognize, is handed over unchanged to the Python engine. Both share the same database,
//! settings and texts, so the change is invisible except for the speed.

mod agent;
mod api;
mod asked;
mod assets;
mod assistant;
mod brief;
mod bundle;
mod chats;
mod clean;
mod clock;
mod commands;
mod compaction;
mod compaction_run;
mod compare;
mod config;
mod console;
mod context;
mod copies;
mod db;
mod disk;
mod engine;
mod failures;
mod help;
mod json;
mod keeper;
mod knowledge;
mod map;
mod markdown;
mod memory;
mod messages;
mod outcome;
mod permissions;
mod plan;
mod plans;
mod quality;
mod review;
mod send;
mod server;
mod session;
mod setup;
mod source;
mod statusline;
mod templates;
mod term;
mod text;
mod tui;
mod unicode_tables;
mod zip;

use std::io::IsTerminal;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let words: Option<Vec<&str>> = args.iter().map(|a| a.to_str()).collect();
    if let Some(words) = words {
        if words == [send::local::ARGUMENT] {
            return send::local::run();
        }
        if words.len() == 2 && words[0] == send::fake::ARGUMENT {
            return send::fake::run(words[1]);
        }
        #[cfg(debug_assertions)]
        if words == ["--tui-test"] {
            return tui::harness::run();
        }
        let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
        if let Some(code) = help::handle_early(&words, tty) {
            return code;
        }
        if words.is_empty()
            && tty
            && let Some(code) = outcome::finish(console::loop_run::cmd_console(&[], &config::home(), false), &config::home(), false)
        {
            return code;
        }
        if statusline::requested(&words) {
            return statusline::run(words.contains(&"--plain"));
        }
        if let Some(code) = commands::run(&words) {
            return code;
        }
        if let Some(code) = help::check_error(&words) {
            return code;
        }
    }
    engine::hand_over(&args)
}
