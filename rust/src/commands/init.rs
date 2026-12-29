//! `chorastra init` (and its Spanish alias `nuevo`): diagnose a folder and apply approved setup proposals.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;

use super::given::{Given, Known};
use super::print;
use crate::assistant::{ApplyError, Diagnosis, Outcome, apply, diagnose, resolve_folder};
use crate::config;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop, py_repr_str};
use crate::send::files::Rules;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::is_space;

const KNOWN: [Known; 4] = [("--approve", "approve", true), ("--aprobar", "approve", true), ("--yes", "yes", false), ("--si", "yes", false)];

pub fn init(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let given = Given::parse_raw(words, 1..=1, &KNOWN).defer()?;
    config::checked(home)?;
    let texts = Texts::of(config::language(home));
    let root = resolve_folder(Path::new(given.places[0])).defer()?;
    let diag = diagnose(&root, texts).defer()?;

    let raw_approve = given.one("approve").filter(|s| !s.is_empty());
    let approved_tokens = match raw_approve {
        Some(raw) => parse_approve_tokens(raw, texts)?,
        None => Vec::new(),
    };
    let approved = check_known_tokens(&approved_tokens, &diag, texts)?;

    let confirmed = given.has("yes");
    let outcomes = if confirmed && !approved.is_empty() {
        // Re-diagnose immediately before writing so proposals reflect the folder's current state.
        let fresh = diagnose(&root, texts).defer()?;
        let approved = check_known_tokens(&approved_tokens, &fresh, texts)?;
        let rules = Rules::read_checked(home)?;
        match apply(&root, &fresh, &approved, &rules, texts) {
            Ok(outcomes) => Some(outcomes),
            Err(ApplyError::HandOver) => return Err(Stop::Defer),
            Err(ApplyError::Policy(why)) => return Err(Stop::Refuse(why)),
            Err(ApplyError::Io(why)) => {
                eprintln!("{why}");
                return Ok(ExitCode::from(1));
            }
        }
    } else {
        None
    };

    let theme = Theme::for_stdout(plain);
    let mut out = render(&diag, texts, &theme);
    if confirmed && approved.is_empty() {
        out.push(String::new());
        out.extend(theme.wrap(texts.get("cli_new_warn_yes_no_approve"), 2, Tone::Warn));
    } else if raw_approve.is_some() && !confirmed {
        out.push(String::new());
        out.extend(theme.wrap(texts.get("cli_new_warn_approve_no_yes"), 2, Tone::Warn));
    } else if let Some(outcomes) = outcomes {
        append_results(&mut out, &outcomes, texts, &theme);
    }
    Ok(print(&out.join("\n")))
}

fn check_known_tokens(tokens: &[String], diag: &Diagnosis, texts: &Texts) -> Answer<BTreeSet<usize>> {
    let mut out = BTreeSet::new();
    let mut unknown = Vec::new();
    for tok in tokens {
        match tok.parse::<usize>().ok().filter(|n| diag.proposals.iter().any(|prop| prop.n == *n)) {
            Some(n) => {
                out.insert(n);
            }
            None => unknown.push(tok.as_str()),
        }
    }
    if !unknown.is_empty() {
        let shown = format!("[{}]", unknown.join(", "));
        return Err(Stop::refuse(texts, "cli_new_err_unknown_proposals", &[("items", &shown)]));
    }
    Ok(out)
}

fn parse_approve_tokens(raw: &str, texts: &Texts) -> Answer<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for part in raw.split(',') {
        let part = part.trim_matches(is_space);
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            let shown = py_repr_str(raw);
            return Err(Stop::refuse(texts, "cli_new_err_approve_fmt", &[("raw", &shown)]));
        }
        let norm = part.trim_start_matches('0');
        out.push(if norm.is_empty() { "0" } else { norm }.to_owned());
    }
    out.sort_by(|a, b| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
    out.dedup();
    Ok(out)
}

#[cfg(test)]
fn parse_approve(raw: &str, texts: &Texts) -> Answer<BTreeSet<usize>> {
    parse_approve_tokens(raw, texts)?.into_iter().map(|s| s.parse::<usize>().defer()).collect()
}

fn render(diag: &Diagnosis, texts: &Texts, theme: &Theme) -> Vec<String> {
    let status_label = texts.get(diag.status_key());
    let status_tone = if diag.status == "ordenada" { Tone::Cyan } else { Tone::Warn };
    let mut out = vec![theme.header(texts.get("cli_new_title"), status_label), String::new()];
    out.extend(theme.wrap(&texts.with("cli_new_folder", &[("folder", &diag.folder)]), 2, Tone::Muted));
    out.extend(theme.wrap(&texts.with("cli_new_status", &[("status", status_label)]), 2, status_tone));
    out.push(String::new());
    out.push(theme.section(texts.get("cli_new_findings")));
    for finding in &diag.findings {
        let icon = theme.icon(if finding.ok { Icon::Local } else { Icon::Error });
        let look = Row { name_width: 0, name_tone: Tone::Cream, detail_tone: if finding.ok { Tone::Cream } else { Tone::Warn } };
        out.extend(theme.row(&icon, "", &finding.text, &look));
    }
    out.push(String::new());
    out.push(theme.section(texts.get("cli_new_proposals")));
    if diag.proposals.is_empty() {
        out.push(theme.nothing(texts.get("cli_new_none").trim_matches(is_space)));
    }
    let prop_look = Row { name_width: 4, name_tone: Tone::Brass, detail_tone: Tone::Cream };
    for prop in &diag.proposals {
        let type_label = texts.get(prop.kind.type_key());
        let detail = format!("{type_label} {} {} {}", prop.path, theme.separator(), prop.reason);
        out.extend(theme.row(&theme.icon(Icon::Warn), &format!("[{}]", prop.n), &detail, &prop_look));
    }
    out
}

fn append_results(out: &mut Vec<String>, outcomes: &[Outcome], texts: &Texts, theme: &Theme) {
    out.push(String::new());
    out.push(theme.section(texts.get("cli_new_result")));
    for item in outcomes {
        let icon = theme.icon(if item.done { Icon::Local } else { Icon::Error });
        let look = Row { name_width: 4, name_tone: Tone::Brass, detail_tone: if item.done { Tone::Cyan } else { Tone::Error } };
        out.extend(theme.row(&icon, &format!("[{}]", item.n), &item.detail, &look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approve_list_accepts_digits_and_rejects_noise() {
        let texts = Texts::of("en");
        assert_eq!(parse_approve("1", texts), Ok(BTreeSet::from([1])));
        assert_eq!(parse_approve(" 1 , 3 , 1 ", texts), Ok(BTreeSet::from([1, 3])));
        for bad in ["", " ", "1,x", ",1", "1,", "-1", "1.0", "١"] {
            assert!(matches!(parse_approve(bad, texts), Err(Stop::Refuse(_))), "{bad:?}");
        }
    }
}
