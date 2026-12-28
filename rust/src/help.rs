//! Grouped CLI help, `--version`, and argparse-compatible parse errors driven by `cli_commands.json`.
//!
//! Python's `build_parser` is the single source of truth via `chorastra/cli_commands.json`.
//! Valid command lines that Rust does not handle natively return `None` silently so the Python engine runs them.

mod parse;
mod render;
mod spec;
mod values;

use std::io::{Write, stderr, stdout};
use std::process::ExitCode;

use crate::config;
use crate::engine;
use crate::messages::Texts;
use crate::term::Theme;

use parse::{Outcome, ParseError};
use spec::Spec;

/// Handle bare non-TTY help, `--help`/`-h` (general, complete, or subcommand), and `--version` before commands run.
/// Never touches `chorastra gh ...` and returns `None` for normal commands or errors so ported commands run fast.
pub fn handle_early(words: &[&str], tty: bool) -> Option<ExitCode> {
    if is_gh_passthrough(words) {
        return None;
    }
    let (plain, normalized, non_plain) = normalize_plain(words);
    if non_plain.is_empty() {
        if !plain && tty {
            return None;
        }
        let spec = Spec::load();
        let (texts, spanish) = language_texts();
        let theme = Theme::for_stdout(plain);
        return Some(write_out(&render::render_root(spec, false, texts, spanish, &theme)));
    }
    if matches!(non_plain.as_slice(), ["--help", "all"] | ["-h", "all"] | ["all", "--help"] | ["all", "-h"]) {
        let spec = Spec::load();
        let (texts, spanish) = language_texts();
        let theme = Theme::for_stdout(plain);
        return Some(write_out(&render::render_root(spec, true, texts, spanish, &theme)));
    }
    if !may_trigger_help_or_version(&normalized) {
        return None;
    }
    let spec = Spec::load();
    let (texts, spanish) = language_texts();
    match parse::inspect(spec, &normalized, texts, spanish) {
        Outcome::ShowRootHelp => {
            let theme = Theme::for_stdout(plain);
            Some(write_out(&render::render_root(spec, false, texts, spanish, &theme)))
        }
        Outcome::ShowSubHelp { parser, summary_key } => {
            let theme = Theme::for_stdout(plain);
            Some(write_out(&render::render_subcommand(spec, parser, summary_key, texts, spanish, &theme)))
        }
        Outcome::ShowVersion => {
            let version = engine::version()?;
            Some(write_out(&format!("chorastra {version}\n")))
        }
        Outcome::Valid | Outcome::Error(_) | Outcome::Defer => None,
    }
}

/// Check CLI syntax after `commands::run` returned `None`.
/// Prints the exact Planetarium parse error and exits 2 on invalid syntax; returns `None` silently for valid lines.
pub fn check_error(words: &[&str]) -> Option<ExitCode> {
    if is_gh_passthrough(words) {
        return None;
    }
    let (plain, normalized, non_plain) = normalize_plain(words);
    if non_plain.is_empty() {
        return None;
    }
    let spec = Spec::load();
    let (texts, spanish) = language_texts();
    match parse::inspect(spec, &normalized, texts, spanish) {
        Outcome::Error(ParseError { parser, message }) => {
            let theme = Theme::for_stderr(plain);
            let rendered = render::render_error(spec, parser, &message, spanish, &theme);
            Some(write_err(&rendered))
        }
        Outcome::ShowRootHelp => {
            let theme = Theme::for_stdout(plain);
            Some(write_out(&render::render_root(spec, false, texts, spanish, &theme)))
        }
        Outcome::ShowSubHelp { parser, summary_key } => {
            let theme = Theme::for_stdout(plain);
            Some(write_out(&render::render_subcommand(spec, parser, summary_key, texts, spanish, &theme)))
        }
        Outcome::ShowVersion => {
            let version = engine::version()?;
            Some(write_out(&format!("chorastra {version}\n")))
        }
        Outcome::Valid | Outcome::Defer => None,
    }
}

/// `chorastra gh ...` forwards every argument unchanged, including `--plain` and `--help`.
pub fn is_gh_passthrough(words: &[&str]) -> bool {
    words.iter().find(|word| !word.starts_with('-')).copied() == Some("gh")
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

/// Fast pre-filter so normal commands skip loading `cli_commands.json` on the early path.
fn may_trigger_help_or_version(words: &[&str]) -> bool {
    for &word in words {
        if word == "--" {
            break;
        }
        if word == "-h" {
            return true;
        }
        if let Some(long) = word.strip_prefix("--") {
            let head = long.split('=').next().unwrap_or(long);
            if !head.is_empty() && ("help".starts_with(head) || "version".starts_with(head)) {
                return true;
            }
        } else if let Some(short) = word.strip_prefix('-')
            && !short.is_empty()
            && short.starts_with('h')
        {
            return true;
        }
    }
    false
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
    fn gh_passthrough_leaves_all_gh_invocations_untouched() {
        assert!(is_gh_passthrough(&["gh", "--help"]));
        assert!(is_gh_passthrough(&["gh", "--plain"]));
        assert!(is_gh_passthrough(&["--plain", "gh", "pr", "list"]));
        assert!(!is_gh_passthrough(&["ask", "gh"]));
        assert!(!is_gh_passthrough(&["--help"]));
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
}
