//! `chorastra handoff`: what somebody needs to go on with the work, taken from what is recorded. No model writes it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value};

use super::{print, shown};
use crate::clean::Cleaner;
use crate::clock::{now, plain_minute};
use crate::db::Cell;
use crate::json::object;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::place;
use crate::send::files::git;
use crate::session::Session;
use crate::term::{Theme, Tone};
use crate::text::{first, is_space, length};

const FILE: &str = "RELEVO.md";
const KINDS: [&str; 6] = ["objective", "rule", "next", "blocker", "decision", "evidence"];
const USED: [&str; 5] = ["input_total", "input_cached", "input_uncached", "output", "reasoning"];
const PATIENCE: Duration = Duration::from_secs(60);

pub fn handoff(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let writes = match words {
        [] => false,
        ["--write"] => true,
        _ => return Err(Stop::unexpected()),
    };
    let session = Session::open_checked(home)?;
    let checkout = place::checkout().filter(|root| root.join(".git").exists() && root.join("pyproject.toml").is_file());
    let checkout = checkout.and_then(|root| std::path::absolute(root).ok());
    let folder = checkout.clone().or_else(|| std::env::current_dir().ok()).or_unexpected()?;
    let text = Cleaner::new(home).or_unexpected()?.clean(&written(&session, &folder).or_unexpected()?);
    if !writes {
        return Ok(print(&text));
    }
    let folder: PathBuf = match checkout {
        Some(root) => Some(root.join("privado")).filter(|private| private.is_dir()).unwrap_or(root),
        None => home.to_path_buf(),
    };
    let path = folder.join(FILE);
    std::fs::write(&path, if cfg!(windows) { text.replace('\n', "\r\n") } else { text }).or_unexpected()?;
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let mut out = vec![theme.header(texts.get("cli_handoff_title"), texts.get("cli_zero_tokens")), String::new()];
    out.extend(theme.summary(&texts.with("cli_handoff_written", &[("path", path.to_str().or_unexpected()?)]), Tone::Cyan));
    Ok(print(&out.join("\n")))
}

fn written(session: &Session, folder: &Path) -> Option<String> {
    let (db, texts) = (&session.db, session.texts);
    let none = || vec![texts.get("handoff_none").to_owned()];
    let read = |sql: &str| db.query(sql, &[]).ok();
    let said = |args: &[&str]| -> Option<String> {
        let answer = git(folder, args, PATIENCE)?;
        let text = answer.output.replace("\r\n", "\n");
        Some(if answer.code == Some(0) { text.trim_matches(is_space).to_owned() } else { format!("(git {} failed)", args.join(" ")) })
    };
    let (branch, head) = (said(&["rev-parse", "--abbrev-ref", "HEAD"])?, said(&["rev-parse", "--short", "HEAD"])?);
    let changes = Some(said(&["status", "--short"])?).filter(|text| !text.is_empty());
    let name = folder.file_name().and_then(|name| name.to_str()).unwrap_or("repo");
    let text = |key: &str| texts.get(key).to_owned();
    let mut out = vec![
        texts.with("handoff_title", &[("now", &plain_minute(now())?)]),
        String::new(),
        text("handoff_intro"),
        String::new(),
        text("handoff_sec_repo"),
        String::new(),
        texts.with("handoff_repo_path", &[("root", name)]),
        texts.with("handoff_repo_head", &[("branch", &branch), ("head", &head)]),
        text("handoff_repo_dirty"),
        String::new(),
        "```".into(),
        changes.unwrap_or_else(|| text("handoff_clean")),
        "```".into(),
        String::new(),
    ];
    let mut add = |title: String, lines: Vec<String>, when_empty: Vec<String>| {
        out.extend([title, String::new()]);
        out.extend(if lines.is_empty() { when_empty } else { lines });
        out.push(String::new());
    };

    let notes = read(
        "SELECT kind, id, text, ref FROM notes WHERE closed_at IS NULL AND state='active' AND project IN ('chorastra','global') \
         ORDER BY kind, id",
    )?;
    for kind in KINDS {
        let own = notes.iter().filter(|note| note[0].text() == kind);
        let title = texts.get(&format!("cli_memory_kind_{kind}"));
        // The evidence is long: here only what it is about.
        if kind == "evidence" {
            let lines = own.map(|note| format!("- [{}] {}", note[1].int(), headline(note[2].text()))).collect();
            add(texts.with("handoff_evidence_heading", &[("title", title)]), lines, none());
            continue;
        }
        let about = |of: &str| if of.is_empty() { String::new() } else { format!(" ({of})") };
        let lines = own.map(|note| format!("- [{}] {}{}", note[1].int(), note[2].text(), about(note[3].text()))).collect();
        add(format!("## {title}"), lines, none());
    }

    let open = read(
        "SELECT id, kind, status, objective FROM tasks WHERE status IN ('queued','running','waiting_quota','partial') \
         ORDER BY created_at DESC LIMIT 20",
    )?;
    let line = |task: &Vec<Cell>| {
        let [id, kind, status, objective] = [0, 1, 2, 3].map(|n| task[n].text());
        format!("- `{id}` {kind} **{status}**: {}", first(objective, 90))
    };
    add(text("handoff_sec_open_tasks"), open.iter().map(line).collect(), none());
    let recent = read(
        "SELECT t.id, t.status, group_concat(a.provider || ':' || a.status, ', '), t.objective FROM tasks t \
         JOIN attempts a ON a.task_id=t.id GROUP BY t.id ORDER BY t.created_at DESC LIMIT 10",
    )?;
    let line = |task: &Vec<Cell>| {
        let [id, status, attempts, objective] = [0, 1, 2, 3].map(|n| task[n].text());
        format!("- `{id}` **{status}** [{attempts}] {}", first(objective, 70))
    };
    add(text("handoff_sec_recent_tasks"), recent.iter().map(line).collect(), Vec::new());

    let mut table = vec![text("handoff_usage_cols"), "|---|---:|---:|---:|---:|---:|---:|---|".to_owned()];
    table.extend(usage(session)?.iter().map(|(provider, used)| used.line(provider, texts.get("cli_unknown_word"))));
    add(text("handoff_sec_usage"), table, Vec::new());

    let quota = read(
        "SELECT provider, window, state, remaining, unit, resets_at, source, max(observed_at) FROM quota_obs \
         WHERE provider NOT LIKE 'fake%' GROUP BY provider, window ORDER BY provider",
    )?;
    let mut lines = Vec::new();
    for row in &quota {
        let window = Some(row[1].text()).filter(|window| !window.is_empty()).unwrap_or("-");
        let mut line = format!("- {} · {window}: {}", row[0].text(), row[2].text());
        if row[3] != Cell::Null {
            line += &texts.with("handoff_quota_remaining", &[("remaining", &shown(&row[3])), ("unit", row[4].text())]);
        }
        if !row[5].text().is_empty() {
            line += &texts.with("handoff_quota_resets", &[("when", row[5].text())]);
        }
        line += &texts.with("handoff_quota_source", &[("source", &shown(&row[6])), ("when", &plain_minute(row[7].number()?)?)]);
        lines.push(line);
    }
    add(text("handoff_sec_quota"), lines, vec![text("handoff_quota_none")]);
    Some(out.join("\n"))
}

/// What a note is about: its first sentence, not too long.
fn headline(note: &str) -> String {
    const LONGEST: usize = 90;
    // A sign near the start does not end a sentence, and then the whole note counts.
    let ends = note.char_indices().zip(1..).find(|&((at, ch), _)| matches!(ch, ':' | '.') && note[at + 1..].starts_with(is_space));
    let head = ends.filter(|(_, count)| *count > 12).map_or(note, |((at, _), _)| &note[..at]);
    if length(head) <= LONGEST {
        return head.to_owned();
    }
    format!("{}…", first(head, LONGEST - 1).trim_end_matches(is_space))
}

/// What the attempts of a provider used.
#[derive(Default)]
struct Usage {
    attempts: usize,
    succeeded: usize,
    without: usize,
    totals: [i64; 5],
    /// How many attempts did not tell each figure.
    untold: [usize; 5],
}

impl Usage {
    fn line(&self, provider: &str, unknown: &str) -> String {
        let told = self.attempts - self.without;
        // With some attempts that do not tell it, the sum is only the least that it can be.
        let figure = |n: usize| match self.untold[n] {
            0 => self.totals[n].to_string(),
            untold if untold == told => unknown.to_owned(),
            _ => format!("≥{}", self.totals[n]),
        };
        let figures: Vec<String> = (0..4).map(figure).collect();
        let mut untold: Vec<&str> = (0..USED.len()).filter(|&n| self.untold[n] > 0).map(|n| USED[n]).collect();
        untold.sort_unstable();
        let untold = if untold.is_empty() { "-".to_owned() } else { untold.join(", ") };
        format!("| {provider} | {} | {} | {} | {untold} |", self.attempts, self.succeeded, figures.join(" | "))
    }
}

fn usage(session: &Session) -> Option<BTreeMap<String, Usage>> {
    let sql = "SELECT provider, status, usage FROM attempts WHERE COALESCE(started_at,0)>=0 AND COALESCE(simulated,0)=0";
    let mut out: BTreeMap<String, Usage> = BTreeMap::new();
    for row in session.db.query(sql, &[]).ok()? {
        let own = out.entry(row[0].text().to_owned()).or_default();
        own.attempts += 1;
        own.succeeded += usize::from(row[1].text() == "succeeded");
        let usage: Map<String, Value> = if row[2].text().is_empty() { Map::new() } else { object(&row[2])? };
        if usage.is_empty() {
            own.without += 1;
            continue;
        }
        for (n, name) in USED.iter().enumerate() {
            match usage.get(*name).filter(|figure| !figure.is_null()) {
                Some(figure) => own.totals[n] += figure.as_i64()?,
                None => own.untold[n] += 1,
            }
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_told_by_its_first_sentence() {
        let long = "x".repeat(100);
        for (note, expected) in [
            ("The server is slow: it reads twice. More", "The server is slow"),
            ("Twelve chars. Then more", "Twelve chars"),
            ("Elevenchar. Then more", "Elevenchar. Then more"),
            ("Port 80:81 is used. Yes", "Port 80:81 is used"),
            (&long, &format!("{}…", "x".repeat(89))),
        ] {
            assert_eq!(headline(note), expected);
        }
    }
}
