//! What the official clients say about the account and its plan. They answer by themselves, without a model or tokens.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::Value;

use super::client::{CLAUDE_WINDOWS, executable};
use super::guard::client_environment;
use super::route::short;
use super::store::{Reading, change, observe};
use super::{antigravity, codex};
use crate::clock::{date, days, now, utc};
use crate::db::{Cell, Db};
use crate::json::is_set;
use crate::messages::Texts;
use crate::outcome::{Answer as Outcome, OrUnexpected, Stop};
use crate::plans::{self, Provider};
use crate::send::process::without_window;
use crate::session::Session;
use crate::text::{is_space, one_decimal};

const DAY: i64 = 86_400;
/// Set if Claude `/usage` ever spends a model turn, so the process never calls it again.
static CLAUDE_USAGE_OFF: AtomicBool = AtomicBool::new(false);

pub struct Answer {
    /// Nothing when a signal ended it.
    pub code: Option<i32>,
    pub output: String,
    pub errors: String,
}

/// Run a client and wait for its answer. Nothing when it cannot start or takes too long.
pub fn answer(client: &str, args: &[&str], patience: Duration, kept: bool) -> Option<Answer> {
    let mut command = Command::new(executable(client)?);
    command.args(args).env_clear().envs(client_environment());
    if client == "claude" {
        command.env("TZ", "UTC").current_dir(std::env::temp_dir()); // its dates come without a zone
    }
    wait_for(command, patience, kept)
}

/// Run a program without input. Nothing when it cannot start or takes too long.
pub fn wait_for(mut command: Command, patience: Duration, kept: bool) -> Option<Answer> {
    let output = || if kept { Stdio::piped() } else { Stdio::null() };
    command.stdin(Stdio::null()).stdout(output()).stderr(output());
    without_window(&mut command);
    let mut child = command.spawn().ok()?;
    fn reader(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut text = Vec::new();
            let _ = pipe.map(|mut pipe| pipe.read_to_end(&mut text));
            String::from_utf8_lossy(&text).replace("\r\n", "\n")
        })
    }
    let (output, errors) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < patience => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    Some(Answer { code: status.code(), output: output.join().ok()?, errors: errors.join().ok()? })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Access {
    Open,
    SignedOut,
    NoPlan,
    Missing,
    /// Its answer does not tell. It can be used all the same.
    Unknown,
}

static KNOWN_ACCESS: Mutex<Vec<(&str, Access)>> = Mutex::new(Vec::new());

/// Whether the client can be used now. It is asked once. Its answer has the address of the account, so nothing but the
/// kind of account and the plan is looked at, and nothing is kept.
pub fn access(client: &'static str) -> Access {
    if let Some((_, access)) = KNOWN_ACCESS.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(name, _)| *name == client) {
        return *access;
    }
    check_access(client)
}

/// Ask a client about its account right now and keep its latest result.
pub fn check_access(client: &'static str) -> Access {
    let args: &[&str] = match client {
        "agy" => &["login", "--status"],
        "codex" => &["login", "status"],
        _ => &["auth", "status"],
    };
    let state = match answer(client, args, Duration::from_secs(5), client == "claude") {
        _ if executable(client).is_none() => Access::Missing,
        Some(Answer { code: Some(1), .. }) => Access::SignedOut,
        Some(Answer { code: Some(0), output, .. }) if is_without_plan(&output) => Access::NoPlan,
        Some(Answer { code: Some(0), .. }) => Access::Open,
        _ => Access::Unknown,
    };
    let mut known = KNOWN_ACCESS.lock().unwrap_or_else(PoisonError::into_inner);
    match known.iter_mut().find(|(name, _)| *name == client) {
        Some((_, kept)) => *kept = state,
        None => known.push((client, state)),
    }
    state
}

/// An account of Claude without a subscription. The ones that pay by use have no plan either, and can be used.
fn is_without_plan(answer: &str) -> bool {
    let answer: Value = serde_json::from_str(answer).unwrap_or_default();
    let plan = answer.get("subscriptionType");
    answer["authMethod"] == "claude.ai" && plan.is_some_and(|plan| plan.is_null() || plan == "" || plan == "free")
}

/// Checked quota refresh matching `cli_common.pre_send_checks` refresh step for claude, codex and agy.
pub fn refresh_checked(session: &Session, home: &Path, provider: &Provider) -> Outcome<Option<String>> {
    match provider.client {
        Some("claude") => {
            let sql =
                "SELECT 1 FROM quota_obs WHERE provider='claude' AND unit='%' AND source NOT LIKE '%manual%' AND observed_at>? LIMIT 1";
            if !session.db.query(sql, &[Cell::Real(now() - 60.0)]).or_unexpected()?.is_empty() {
                return Ok(None);
            }
            Ok(read_official(session, "claude"))
        }
        Some("codex") => Ok(read_official(session, "codex")),
        Some("agy") => {
            antigravity::check_checked(session, home)?;
            Ok(None)
        }
        _ => Ok(None),
    }
}

/// Read the plan again unless it was read a moment ago. Inside, the warning to show, if there is one.
pub fn refresh(session: &Session, provider: &Provider) -> Option<Option<String>> {
    match provider.client? {
        "claude" => {
            let sql =
                "SELECT 1 FROM quota_obs WHERE provider='claude' AND unit='%' AND source NOT LIKE '%manual%' AND observed_at>? LIMIT 1";
            if !session.db.query(sql, &[Cell::Real(now() - 60.0)]).ok()?.is_empty() {
                return Some(None);
            }
            Some(read_official(session, "claude"))
        }
        "agy" => antigravity::check(session).map(|()| None),
        _ => None,
    }
}

/// Read what is left of a plan and keep it. The warning to show when it cannot be read, which keeps the last reading.
fn read_official(session: &Session, client: &str) -> Option<String> {
    let texts = session.texts;
    let (name, source, read) = match client {
        "codex" => ("Codex", "codex app-server account/rateLimits/read", codex::windows(texts)),
        _ => ("Claude", "claude /usage", claude(texts)),
    };
    let kept = read.and_then(|readings| save(&session.db, client, source, &readings));
    kept.err().map(|error| texts.with("cli_warn_official_quota", &[("provider", name), ("error", &error)]))
}

/// Read again what is left of every plan whose client is installed. A warning goes out for each one that cannot be read.
pub fn read_all(session: &Session) {
    for client in ["agy", "claude", "codex"].into_iter().filter(|client| executable(client).is_some()) {
        let warning = if client == "agy" { antigravity::read(session).err() } else { read_official(session, client) };
        warning.iter().for_each(|text| warn(text));
    }
}

pub fn warn(text: &str) {
    let end = if cfg!(windows) { "\r\n" } else { "\n" };
    eprint!("{}{end}", text.replace('\n', end));
}

fn save(db: &Db, account: &str, source: &str, readings: &[Reading]) -> Result<(), String> {
    let all = || readings.iter().try_for_each(|reading| observe(db, account, source, reading));
    change(db, all).map_err(|error| error.to_string())
}

/// Read Claude quota windows into the database for the background reader. Zero tokens.
pub fn refresh_claude(session: &Session) -> Result<(), String> {
    let readings = claude(session.texts)?;
    save(&session.db, "claude", "claude /usage", &readings)
}

/// Read Codex quota windows into the database and report whether the account has a plan. Zero tokens.
pub fn refresh_codex(session: &Session, note_plan: impl FnOnce(bool)) -> Result<(), String> {
    let snapshot = codex::read(session.texts)?;
    note_plan(snapshot.has_plan);
    if snapshot.readings.is_empty() {
        return Err(session.texts.get("err_codex_no_windows").to_owned());
    }
    save(&session.db, "codex", "codex app-server account/rateLimits/read", &snapshot.readings)
}

/// `--safe-mode` keeps hooks and plugins out. A client that does not know it refuses before sending anything.
fn claude(texts: &Texts) -> Result<Vec<Reading>, String> {
    if CLAUDE_USAGE_OFF.load(Ordering::Acquire) {
        return Err(texts.get("err_claude_usage_turn").to_owned());
    }
    let args = ["-p", "/usage", "--safe-mode", "--tools", "", "--model", "haiku", "--output-format", "json", "--no-session-persistence"];
    let failed = |detail: &str| texts.with("err_claude_usage", &[("detail", detail)]);
    super::client::native("claude", texts)?; // why it cannot be asked
    let answer = answer("claude", &args, Duration::from_secs(30), true).ok_or_else(|| failed(""))?;
    let result = serde_json::from_str::<Value>(&answer.output).ok().filter(|result| result.is_object() && answer.code == Some(0));
    let Some(result) = result else {
        let why = if answer.errors.is_empty() { &answer.output } else { &answer.errors }.trim_matches(is_space);
        let skipped = why.chars().count().saturating_sub(200);
        return Err(failed(&why.chars().skip(skipped).collect::<String>()));
    };
    if is_set(result.get("num_turns")) || is_set(result["usage"].get("output_tokens")) {
        CLAUDE_USAGE_OFF.store(true, Ordering::Release);
        return Err(texts.get("err_claude_usage_turn").to_owned());
    }
    let readings = claude_windows(result["result"].as_str().unwrap_or_default(), now() as i64);
    if readings.is_empty() { Err(texts.get("err_claude_no_windows").to_owned()) } else { Ok(readings) }
}

fn claude_windows(text: &str, now: i64) -> Vec<Reading> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        let line =
            concat!(r"(?m)^Current (session|week)(?: \(([^)]+)\))?: (\d+(?:\.\d+)?)% used", r"(?:.*?\bresets ([^(]+?)(?: \(UTC\))?)?\s*$");
        Regex::new(line).expect("the pattern is checked by the tests")
    });
    let window = |found: &regex::Captures| {
        let scope = found.get(2).map_or("", |scope| scope.as_str().trim_matches(is_space));
        let name = match (&found[1], scope.to_lowercase().as_str()) {
            ("session", _) => CLAUDE_WINDOWS[0].1.to_owned(),
            (_, "" | "all models") => CLAUDE_WINDOWS[1].1.to_owned(),
            _ => format!("Weekly {} Limit Remaining", capitals(scope.strip_suffix(" only").unwrap_or(scope))),
        };
        let used: f64 = found[3].parse().ok()?;
        let resets_at = found.get(4).and_then(|text| renewal(text.as_str(), now)).map(utc);
        Some(Reading { window: format!("Claude / {name}"), remaining: one_decimal(100.0 - used).max(0.0), resets_at, raw: None })
    };
    LINE.captures_iter(text).filter_map(|found| window(&found)).collect()
}

/// Every word with a capital letter and the rest in lower case.
fn capitals(text: &str) -> String {
    let mut inside = false;
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if inside {
            out.extend(ch.to_lowercase())
        } else {
            out.extend(ch.to_uppercase())
        }
        inside = ch.is_alphabetic();
    }
    out
}

/// `Dec 23, 4am`, `Dec 23, 3:59am` or `4am`, always UTC. Without a year or a day, the next one.
fn renewal(text: &str, now: i64) -> Option<i64> {
    let clean = text.trim_matches(is_space).replace(" at ", ", ");
    let (day, hour) = clean.rsplit_once(", ").unwrap_or(("", &clean));
    let hour = hour.replace(' ', "").to_lowercase();
    let (clock, afternoon) = hour.strip_suffix("am").map(|hour| (hour, 0)).or_else(|| Some((hour.strip_suffix("pm")?, 12)))?;
    let (hours, minutes) = clock.split_once(':').unwrap_or((clock, "0"));
    let number = |text: &str, last: i64| text.parse::<i64>().ok().filter(|n| (0..=last).contains(n) && !text.starts_with('+'));
    let hours = number(hours, 12).filter(|&hours| hours > 0)? % 12 + afternoon;
    let time = hours * 3600 + number(minutes, 59)? * 60;
    let today = now.div_euclid(DAY);
    let late = now - 3600;
    if day.is_empty() {
        let at = today * DAY + time;
        return Some(if at < late { at + DAY } else { at });
    }
    let (month, day) = day.split_once(' ')?;
    let names = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let month = names.iter().position(|name| *name == month.to_lowercase())? as i64 + 1;
    let day = number(day.trim(), 31)?;
    let in_year = |year| Some(days(year, month, day)).filter(|&count| date(count) == (year, month, day)).map(|count| count * DAY + time);
    let year = date(today).0;
    in_year(year).and_then(|at| if at < late { in_year(year + 1) } else { Some(at) })
}

/// Why a provider that is installed cannot be used now, as a part of the names of some texts.
pub fn closed(db: &Db, provider: &Provider) -> Option<Option<&'static str>> {
    let Some(client) = provider.client else { return Some(None) };
    Some(match access(client) {
        Access::SignedOut => Some("signed_out"),
        Access::NoPlan => Some("no_plan"),
        _ if plans::plan_was_refused(db, &provider.name, now())? => Some("no_plan"),
        _ => None,
    })
}

/// Whether the last readings leave a plan at its reserve or below.
pub fn is_in_reserve(session: &Session, provider: &Provider) -> Option<bool> {
    let since = plans::account(&session.db, &provider.account)?.map_or(0.0, |(.., since)| since);
    let least = plans::plan(&session.db, provider, since, now())?.remaining;
    let reserve = session.reserve()?;
    Some(least.is_some_and(|least| least <= reserve))
}

/// Checked account guard matching `router.account_guard` (`router_err_account_unconfirmed`).
pub fn account_guard_checked(session: &Session, provider: &Provider) -> Outcome<()> {
    if let Some((_, confirmed, _, source)) = plans::account_with_source(&session.db, &provider.account).or_unexpected()?
        && !confirmed
    {
        return Err(Stop::refuse(session.texts, "router_err_account_unconfirmed", &[("provider", &provider.name), ("source", &source)]));
    }
    Ok(())
}

/// Checked reserve guard matching `cli_common.reserve_guard` (`cli_err_reserve_guard`).
pub fn reserve_guard_checked(session: &Session, provider: &Provider, use_reserve: bool) -> Outcome<()> {
    if !provider.commercial || use_reserve {
        return Ok(());
    }
    let since = plans::account(&session.db, &provider.account).or_unexpected()?.map_or(0.0, |(.., since)| since);
    let plan = plans::plan(&session.db, provider, since, now()).or_unexpected()?;
    let reserve = session.reserve().or_unexpected()?;
    if let Some(rem) = plan.remaining
        && rem <= reserve
    {
        let window = plan.window.as_str().unwrap_or_else(|| session.texts.get("cli_quota_word"));
        return Err(Stop::refuse(
            session.texts,
            "cli_err_reserve_guard",
            &[("provider", &provider.name), ("remaining", &short(rem)), ("window", window)],
        ));
    }
    Ok(())
}

/// Whether the account is a known one and has more left than the reserve of the settings.
pub fn is_above_reserve(session: &Session, provider: &Provider, use_reserve: bool) -> Option<bool> {
    let account = plans::account(&session.db, &provider.account)?;
    if account.is_some_and(|(_, confirmed, _)| !confirmed) {
        return Some(false);
    }
    Some(use_reserve || !is_in_reserve(session, provider)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_798_027_200; // 2026-12-23T12:00:00Z

    #[test]
    fn an_account_can_have_no_plan() {
        let without = |plan: &str| is_without_plan(&format!(r#"{{"authMethod": "claude.ai", "subscriptionType": {plan}}}"#));
        assert!(without("null") && without("\"free\"") && !without("\"max\""));
        assert!(
            !is_without_plan(r#"{"authMethod": "claude.ai"}"#) && !is_without_plan(r#"{"authMethod": "api", "subscriptionType": null}"#)
        );
        assert!(!is_without_plan("") && !is_without_plan("[]"));
    }

    #[test]
    fn dates_without_a_year_are_the_next_ones() {
        let at = |text| renewal(text, NOW).map(utc);
        for (text, expected) in [
            ("Dec 24, 4am", "2026-12-24T04:00:00Z"),
            ("Dec 24 at 3:59pm", "2026-12-24T15:59:00Z"),
            ("Jan 2, 12am", "2027-01-02T00:00:00Z"),
            ("12pm", "2026-12-23T12:00:00Z"),
            ("11:30am", "2026-12-23T11:30:00Z"),
            ("4 am", "2026-12-24T04:00:00Z"),
        ] {
            assert_eq!(at(text).as_deref(), Some(expected), "{text}");
        }
        assert!(["", "soon", "13pm", "Feb 30, 4am", "Foo 3, 4am", "4:77am"].iter().all(|text| at(text).is_none()));
    }

    #[test]
    fn the_usage_of_claude_is_read_line_by_line() {
        let text = "Total cost: $0\n\nCurrent session: 12% used · resets 4pm (UTC)\nCurrent week (all models): 40.5% used\n\
                    Current week (opus only): 3% used · resets Dec 24, 4am (UTC)\nCurrent month: 3% used\n";
        let found: Vec<_> = claude_windows(text, NOW).into_iter().map(|r| (r.window, r.remaining, r.resets_at)).collect();
        let row = |name: &str, left: f64, at: Option<&str>| (format!("Claude / {name} Limit Remaining"), left, at.map(str::to_owned));
        let expected = [
            row("Five Hour", 88.0, Some("2026-12-23T16:00:00Z")),
            row("Weekly", 59.5, None),
            row("Weekly Opus", 97.0, Some("2026-12-24T04:00:00Z")),
        ];
        assert_eq!(found, expected);
    }
}
