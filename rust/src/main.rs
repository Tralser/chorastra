//! Chorastra: the commands of the terminal, the console, and the server of the window.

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
mod place;
mod plan;
mod plans;
mod preferences;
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
    let words: Result<Vec<&str>, &std::ffi::OsString> = args.iter().map(|word| word.to_str().ok_or(word)).collect();
    let words = match words {
        Ok(words) => words,
        Err(odd) => {
            let texts = messages::Texts::of(config::language(&config::home()));
            let shown = outcome::py_repr_str(&odd.to_string_lossy());
            let why = texts.with("err_invalid_field", &[("field", "argument"), ("value", &shown)]);
            return commands::refuse(&why, texts, args.iter().any(|word| word == "--plain"));
        }
    };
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
    if words.is_empty() {
        let home = config::home();
        return outcome::finish(console::loop_run::cmd_console(&[], &home, false), &home, false);
    }
    if statusline::requested(&words) {
        return statusline::run(words.contains(&"--plain"));
    }
    commands::run(&words)
}
