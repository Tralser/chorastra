//! What the program does with its arguments.

use std::io::IsTerminal;
use std::process::ExitCode;

use crate::{commands, config, console, help, messages, outcome, send, statusline};

/// Do what the arguments ask.
pub fn run() -> ExitCode {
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
        return crate::tui::harness::run();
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
