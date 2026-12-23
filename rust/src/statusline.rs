//! The Claude Code status line: `chorastra statusline claude`.
//!
//! Claude Code runs it every time its interface changes and sends one JSON document. The line appears first; then
//! the quota readings are kept, so Chorastra knows them without using a token. It never fails: a problem only makes
//! the line shorter. It never opens Claude's settings or credentials.

use serde_json::Value;
use std::io::{IsTerminal, Read, Write, stdin, stdout};
use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::clock;
use crate::config;
use crate::db::{Cell, Db, Error};
use crate::messages::Texts;
use crate::term::{Icon, Theme, Tone};
use crate::text::{is_printable, is_space, one_decimal};

const LONGEST_INPUT: u64 = 1_000_000;
const LONGEST_MODEL: usize = 40;
const RESERVE: f64 = 5.0;
const KEPT_AGAIN_AFTER_S: f64 = 120.0;
const LAST_YEAR: f64 = 32_503_680_000.0; // 3000, where the clock of Windows ends
const WAIT_MS: i32 = 50; // skipping one reading is harmless, waiting is not

/// Name in the document, name in the quota table, and text of each window.
const WINDOWS: [(&str, &str, &str); 2] = [
    ("five_hour", "Claude / Five Hour Limit Remaining", "cli_win_five_short"),
    ("seven_day", "Claude / Weekly Limit Remaining", "cli_win_week_short"),
];

const QUOTA_TABLE: &str = "CREATE TABLE IF NOT EXISTS quota_obs (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  provider TEXT NOT NULL, scope TEXT, window TEXT, unit TEXT,
  remaining REAL, resets_at TEXT, state TEXT NOT NULL,   -- available|limited|unavailable|unknown
  source TEXT NOT NULL, observed_at REAL NOT NULL, raw TEXT
)";

struct Window {
    used: f64,
    resets_at: Option<String>,
}

#[derive(Default)]
struct Status {
    model: Option<String>,
    context_used: Option<f64>,
    windows: [Option<Window>; 2],
}

pub fn requested(words: &[&str]) -> bool {
    let (flags, names): (Vec<&str>, Vec<&str>) = words.iter().partition(|word| word.starts_with('-'));
    names == ["statusline", "claude"] && flags.iter().all(|flag| *flag == "--plain")
}

pub fn run(plain: bool) -> ExitCode {
    let status = parse(&input());
    let home = config::home();
    let line = render(&status, &Texts::new(config::language(&home)), &Theme::for_status_line(plain));
    let mut out = stdout().lock();
    let _ = out.write_all((line + "\n").as_bytes()).and_then(|()| out.flush());
    let _ = keep(&home, &status);
    ExitCode::SUCCESS
}

fn input() -> Vec<u8> {
    let mut raw = Vec::new();
    if !stdin().is_terminal() {
        let _ = stdin().lock().take(LONGEST_INPUT).read_to_end(&mut raw);
    }
    raw
}

fn percent(value: Option<&Value>) -> Option<f64> {
    Some(value?.as_f64()?.clamp(0.0, 100.0))
}

fn parse(raw: &[u8]) -> Status {
    let mut status = Status::default();
    let Ok(document) = serde_json::from_slice::<Value>(raw) else { return status };
    let model = &document["model"];
    let named = ["display_name", "id"].iter().map(|key| &model[key]).find(|name| !matches!(name, Value::Null) && *name != "");
    if let Some(name) = if model.is_object() { named } else { Some(model) }.and_then(Value::as_str) {
        let name: String = name.chars().filter(|&ch| is_printable(ch)).collect();
        let name: String = name.trim_matches(is_space).chars().take(LONGEST_MODEL).collect();
        status.model = Some(name).filter(|name| !name.is_empty());
    }
    status.context_used = percent(document["context_window"].get("used_percentage"));
    for (slot, (key, ..)) in status.windows.iter_mut().zip(WINDOWS) {
        let window = &document["rate_limits"][key];
        *slot = percent(window.get("used_percentage")).map(|used| Window { used, resets_at: window.get("resets_at").and_then(utc) });
    }
    status
}

/// Seconds (or milliseconds) since 1970 as `2026-12-23T10:00:00Z`.
fn utc(value: &Value) -> Option<String> {
    let number = value.as_f64().filter(|&n| n > 0.0)?;
    let seconds = if number > 1e11 { number / 1000.0 } else { number };
    (seconds < LAST_YEAR).then(|| clock::utc(seconds as i64))
}

fn figure(value: f64) -> String {
    if (value - value.round_ties_even()).abs() < 0.05 { format!("{value:.0}%") } else { format!("{value:.1}%") }
}

fn render(status: &Status, texts: &Texts, theme: &Theme) -> String {
    let quiet = |key: &str| theme.style(texts.get(key), Tone::Muted);
    let number = |shown: f64, left: f64| {
        let tone = theme.quota_tone(left, RESERVE);
        theme.style(&figure(shown), if tone == Tone::Cyan { Tone::Cream } else { tone })
    };
    let mut parts = vec![format!("{} {}", theme.icon(Icon::Brand), theme.bold("Chorastra", Tone::BrassBright))];
    parts.extend(status.model.iter().map(|model| theme.style(model, Tone::Cream)));
    for (window, (.., label)) in status.windows.iter().zip(WINDOWS) {
        if let Some(window) = window {
            let left = 100.0 - window.used;
            parts.push(format!("{} {} {}", quiet(label), number(left, left), quiet("statusline_left")));
        }
    }
    if let Some(used) = status.context_used {
        parts.push(format!("{} {} {}", quiet("statusline_context"), number(used, 100.0 - used), quiet("statusline_used")));
    }
    parts.join(&theme.dot())
}

fn keep(home: &Path, status: &Status) -> Result<(), Error> {
    if status.windows.iter().all(Option::is_none) {
        return Ok(());
    }
    let _ = std::fs::create_dir_all(home);
    let db = Db::open_or_create(&config::database(home), WAIT_MS)?;
    if db.columns("quota_obs").is_empty() {
        db.query(QUOTA_TABLE, &[])?;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |time| time.as_secs_f64());
    for (window, (_, name, _)) in status.windows.iter().zip(WINDOWS) {
        let Some(window) = window else { continue };
        let remaining = one_decimal(100.0 - window.used);
        let resets_at = window.resets_at.as_deref().map_or(Cell::Null, Cell::from);
        let last = db.query(
            "SELECT remaining, resets_at, observed_at FROM quota_obs WHERE provider='claude' AND window=? AND source='statusline' ORDER BY id DESC LIMIT 1",
            &[name.into()],
        )?;
        let known = |row: &Vec<Cell>| {
            row[0].number() == Some(remaining) && row[1] == resets_at && row[2].number().is_some_and(|at| now - at < KEPT_AGAIN_AFTER_S)
        };
        if last.first().is_some_and(known) {
            continue;
        }
        let state = if remaining > 0.0 { "available" } else { "limited" };
        db.query(
            "INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at,raw) VALUES('claude',NULL,?,'%',?,?,?,'statusline',?,NULL)",
            &[name.into(), Cell::Real(remaining), resets_at, state.into(), Cell::Real(now)],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_come_from_seconds_or_milliseconds() {
        assert_eq!(utc(&Value::from(951_782_400)).unwrap(), "2000-02-29T00:00:00Z");
        assert_eq!(utc(&Value::from(1_798_761_599_000i64)).unwrap(), "2026-12-31T23:59:59Z");
        assert_eq!(utc(&Value::from(0)), None);
        assert_eq!(utc(&Value::from("soon")), None);
    }

    #[test]
    fn unexpected_input_only_makes_the_line_shorter() {
        for raw in ["", "[]", "{\"model\": 3, \"rate_limits\": [], \"context_window\": \"x\"}", "{\"model\": {\"id\": 4}}"] {
            let status = parse(raw.as_bytes());
            assert!(status.model.is_none() && status.context_used.is_none() && status.windows.iter().all(Option::is_none));
        }
    }
}
