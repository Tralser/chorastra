//! Grouped CLI help, `--version`, and argparse-compatible parse errors driven by `cli_commands.json`.
//!
//! Python's `build_parser` is the single source of truth via `chorastra/cli_commands.json`.

mod parse;
mod render;
mod spec;
mod values;

use std::io::{Write, stderr, stdout};
use std::process::ExitCode;

use crate::config;
use crate::messages::Texts;
use crate::place;
use crate::term::Theme;

use parse::{Outcome, ParseError};
use spec::Spec;

/// What a command line asks for.
pub enum Reading {
    /// Everything is said: the help, the version, or what is wrong with it.
    Said(ExitCode),
    /// A command to run, in the form that `Given` reads: `[command, --name=value, --name, "--", place, …]`.
    Command { plain: bool, words: Vec<String> },
}

/// The help of a line without a command, before the terminal of the console opens. Nothing for the other lines.
pub fn handle_early(words: &[&str], tty: bool) -> Option<ExitCode> {
    let (plain, _, non_plain) = normalize_plain(words);
    let all = matches!(non_plain.as_slice(), ["--help", "all"] | ["-h", "all"] | ["all", "--help"] | ["all", "-h"]);
    if !all && (!non_plain.is_empty() || !plain && tty) {
        return None;
    }
    let (texts, spanish) = language_texts();
    Some(write_out(&render::render_root(Spec::load(), all, texts, spanish, &Theme::for_stdout(plain))))
}

/// Read a command line, and answer it when there is nothing to run.
pub fn read(words: &[&str]) -> Reading {
    let (plain, normalized, _) = normalize_plain(words);
    let spec = Spec::load();
    let (texts, spanish) = language_texts();
    Reading::Said(match parse::inspect(spec, &normalized, texts, spanish) {
        Outcome::Valid(words) => return Reading::Command { plain, words },
        Outcome::Error(ParseError { parser, message }) => {
            write_err(&render::render_error(spec, parser, &message, spanish, &Theme::for_stderr(plain)))
        }
        Outcome::ShowRootHelp => write_out(&render::render_root(spec, false, texts, spanish, &Theme::for_stdout(plain))),
        Outcome::ShowSubHelp { parser, summary_key } => {
            write_out(&render::render_subcommand(spec, parser, summary_key, texts, spanish, &Theme::for_stdout(plain)))
        }
        Outcome::ShowVersion => write_out(&format!("chorastra {}\n", place::version())),
    })
}

/// The words of a command without its name, in the form that `Given` reads. Nothing for a line that is not right.
pub fn understood(words: &[&str]) -> Option<Vec<String>> {
    let (_, normalized, _) = normalize_plain(words);
    match parse::inspect(Spec::load(), &normalized, Texts::of("en"), false) {
        Outcome::Valid(mut words) => Some(words.split_off(1)),
        _ => None,
    }
}

/// Hoist `--plain` appearing anywhere before `--`, mirroring `chorastra.cli.main`.
fn normalize_plain<'a>(words: &[&'a str]) -> (bool, Vec<&'a str>, Vec<&'a str>) {
    let sep = words.iter().position(|word| *word == "--").unwrap_or(words.len());
    let plain = words[..sep].contains(&"--plain");
    let mut normalized = Vec::with_capacity(words.len());
    if plain {
        normalized.push("--plain");
    }
    for (idx, &word) in words.iter().enumerate() {
        if !(plain && idx < sep && word == "--plain") {
            normalized.push(word);
        }
    }
    let non_plain: Vec<&'a str> = normalized.iter().copied().filter(|&word| word != "--plain").collect();
    (plain, normalized, non_plain)
}

fn language_texts() -> (&'static Texts, bool) {
    let lang = config::language(&config::home());
    (Texts::of(lang), lang == "es")
}

fn write_out(text: &str) -> ExitCode {
    let body = if cfg!(windows) { text.replace('\n', "\r\n") } else { text.to_owned() };
    let mut out = stdout().lock();
    match out.write_all(body.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

fn write_err(text: &str) -> ExitCode {
    let body = if cfg!(windows) { text.replace('\n', "\r\n") } else { text.to_owned() };
    let mut err = stderr().lock();
    let _ = err.write_all(body.as_bytes()).and_then(|()| err.flush());
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use spec::ActionKind;

    #[test]
    fn embedded_spec_loads_all_commands_and_aliases() {
        let spec = Spec::load();
        assert!(!spec.help_groups.is_empty());
        assert!(spec.essential.contains("ask"));
        assert_eq!(spec.spanish_aliases.get("nuevo").map(String::as_str), Some("init"));
        assert!(spec.root.actions.iter().any(|a| a.kind == ActionKind::Subparsers));
    }

    #[test]
    fn plain_flag_is_hoisted_only_before_double_dash() {
        let (plain, norm, non_plain) = normalize_plain(&["ask", "--plain", "hi"]);
        assert!(plain);
        assert_eq!(norm, vec!["--plain", "ask", "hi"]);
        assert_eq!(non_plain, vec!["ask", "hi"]);

        let (plain_after, norm_after, _) = normalize_plain(&["ask", "--", "--plain"]);
        assert!(!plain_after);
        assert_eq!(norm_after, vec!["ask", "--", "--plain"]);
    }

    #[test]
    fn a_line_is_written_again_in_one_form() {
        let read = |words: &[&str]| understood(words).map(|words| words.join("|"));
        for (words, form) in [
            (&["list"][..], ""),
            (&["list", "-n5", "--pendin"], "-n=5|--pending"),
            (&["list", "-n", "-5"], "-n=-5"),
            (&["ask", "-pclaude", "- hello", "--mem"], "--provider=claude|--memory|--|- hello"),
            (&["ask", "x", "--memory", "web", "--and=--y=1"], "--memory=web|--and=--y=1|--|x"),
            (&["ask", "x", "--memory="], "--memory=|--|x"),
            (&["ask", "--", "--json"], "--|--json"),
            (&["ask", "-1.5.2 y"], "--|-1.5.2 y"),
            (&["buscar", ""], "--|"),
            (&["plan", "a", "--", "--b", "--"], "--|a|--b|--"),
        ] {
            assert_eq!(read(words).as_deref(), Some(form), "{words:?}");
        }
        for wrong in [
            &["list", "--"][..],
            &["ask", "x", "-ñ"],
            &["ask", "x", "-é=1"],
            &["list", "-"],
            &["list", "--pend"],
            &["nothing"],
            &["ask"],
            &[],
        ] {
            assert_eq!(read(wrong), None, "{wrong:?}");
        }
    }
}
