//! What Antigravity says about its plans, and which account it uses. It has one at a time and does not say which, but its
//! weeks renew at different moments.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::client::executable;
use super::quota::{Answer as CmdAnswer, answer};
use super::store::{Reading, change, observe, tell};
use crate::clock::{moment, now};
use crate::config;
use crate::db::{Cell, Db, Error};
use crate::json::is_set;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::session::Session;
use crate::text::is_space;

const SOURCE: &str = "agy usage";

/// The account as it was last seen.
pub struct Account {
    pub label: Cell,
    pub mark: String,
    pub is_confirmed: bool,
    seen_at: f64,
}

pub fn account(db: &Db) -> Result<Option<Account>, Error> {
    let sql = "SELECT label, fingerprint, confirmed, observed_at FROM accounts WHERE provider='agy' ORDER BY id DESC LIMIT 1";
    let row = db.query(sql, &[])?.pop();
    Ok(row.map(|row| {
        let (mark, seen_at) = (row[1].text().to_owned(), row[3].number().unwrap_or(0.0));
        Account { mark, is_confirmed: row[2].int() != 0, seen_at, label: row.into_iter().next().unwrap_or(Cell::Null) }
    }))
}

/// Remember an account from now on. What was left of another one no longer counts.
pub fn record(db: &Db, label: &Cell, mark: Option<&str>, is_confirmed: bool, source: &str) -> Result<(), Error> {
    change(db, || {
        let sql = "INSERT INTO accounts(provider,label,fingerprint,confirmed,source,observed_at) VALUES('agy',?,?,?,?,?)";
        let mark = mark.map_or(Cell::Null, Cell::from);
        db.query(sql, &[label.clone(), mark, Cell::Int(is_confirmed.into()), source.into(), Cell::Real(now())])?;
        let name = if *label == Cell::Null { Value::Null } else { label.text().into() };
        tell(db, "account.observed", None, None, json!({"provider": "agy", "label": name, "confirmed": is_confirmed, "source": source}))
    })
}

/// Before a question: read the plans again unless it was done a moment ago. Nothing when they cannot be read, which the
/// engine explains.
pub fn check(session: &Session) -> Option<()> {
    let setting = |key: &str| session.settings.get(key);
    if setting("account_check").is_some_and(|check| !is_set(Some(check))) {
        return Some(());
    }
    let recent = setting("account_check_ttl_s").map_or(Some(60.0), Value::as_f64)?;
    if recent != 0.0 {
        let since = account(&session.db).ok()?.map_or(0.0, |account| account.seen_at).max(now() - recent);
        let sql = "SELECT 1 FROM quota_obs WHERE provider='agy' AND source=? AND observed_at>?";
        if !session.db.query(sql, &[SOURCE.into(), Cell::Real(since)]).ok()?.is_empty() {
            return Some(());
        }
    }
    read(session).ok()
}

/// Checked version of `check` matching `cli_common.refresh_agy_safe(..., required=True)`.
pub fn check_checked(session: &Session, home: &Path) -> Answer<()> {
    let setting = |key: &str| session.settings.get(key);
    if setting("account_check").is_some_and(|check| !is_set(Some(check))) {
        return Ok(());
    }
    let recent = setting("account_check_ttl_s").map_or(Some(60.0), Value::as_f64).or_unexpected()?;
    if recent != 0.0 {
        let since = account(&session.db).or_unexpected()?.map_or(0.0, |account| account.seen_at).max(now() - recent);
        let sql = "SELECT 1 FROM quota_obs WHERE provider='agy' AND source=? AND observed_at>?";
        if !session.db.query(sql, &[SOURCE.into(), Cell::Real(since)]).or_unexpected()?.is_empty() {
            return Ok(());
        }
    }
    let install_texts = Texts::of(config::language(home));
    let Some(ans) = answer("agy", &["usage"], Duration::from_secs(60), true) else {
        let detail = if executable("agy").is_none() { "agy not found" } else { "Command 'agy usage' timed out after 60 seconds" };
        return Err(Stop::install(home, "cli_err_agy_check_failed", &[("error", detail)]));
    };
    let readings = windows(&ans.output);
    if ans.code != Some(0) || readings.is_empty() {
        let raw = if ans.errors.is_empty() { &ans.output } else { &ans.errors };
        let skipped = raw.chars().count().saturating_sub(200);
        let detail: String = raw.chars().skip(skipped).collect();
        let obs = install_texts.with(
            "err_agy_usage",
            &[("code", &ans.code.unwrap_or(-1).to_string()), ("rows", &readings.len().to_string()), ("detail", &detail)],
        );
        return Err(Stop::install(home, "cli_err_agy_check_failed", &[("error", &obs)]));
    }
    keep(&session.db, &readings).or_unexpected()
}

/// Read what is left and keep it, or say in a warning what went wrong.
pub fn read(session: &Session) -> Result<(), String> {
    let failed = |kind: &str| session.texts.with("cli_warn_agy_usage", &[("kind", kind)]);
    let Some(answer) = answer("agy", &["usage"], Duration::from_secs(60), true) else {
        return Err(failed(if executable("agy").is_none() { "FileNotFoundError" } else { "TimeoutExpired" }));
    };
    let readings = match answer {
        CmdAnswer { code: Some(0), output, .. } => windows(&output),
        _ => Vec::new(),
    };
    if readings.is_empty() {
        return Err(failed("ObservationError"));
    }
    keep(&session.db, &readings).map_err(|error| failed(&error.to_string()))
}

/// Read Antigravity quota for the background reader, formatting errors identically to `router.refresh_agy`.
pub fn refresh(session: &Session) -> Result<(), String> {
    let Some(answer) = answer("agy", &["usage"], Duration::from_secs(60), true) else {
        return Err(session.texts.with("err_agy_usage", &[("code", "-1"), ("rows", "0"), ("detail", "")]));
    };
    let readings = windows(&answer.output);
    if answer.code != Some(0) || readings.is_empty() {
        let raw = if answer.errors.is_empty() { &answer.output } else { &answer.errors };
        let skipped = raw.chars().count().saturating_sub(200);
        let detail: String = raw.chars().skip(skipped).collect();
        return Err(session.texts.with(
            "err_agy_usage",
            &[("code", &answer.code.unwrap_or(-1).to_string()), ("rows", &readings.len().to_string()), ("detail", &detail)],
        ));
    }
    keep(&session.db, &readings).map_err(|error| error.to_string())
}

fn keep(db: &Db, readings: &[Reading]) -> Result<(), Error> {
    change(db, || readings.iter().try_for_each(|reading| observe(db, "agy", SOURCE, reading)))?;
    let Some(mark) = mark(readings) else { return Ok(()) };
    let another = "la renovación semanal cambió antes de cumplirse: posible cambio de cuenta";
    match account(db)? {
        None => record(db, &Cell::Null, Some(&mark), false, "primera observación: falta declarar la cuenta"),
        Some(known) if known.mark == mark => Ok(()),
        Some(known) if known.mark.is_empty() => {
            record(db, &known.label, Some(&mark), known.is_confirmed, "huella asociada a la cuenta declarada")
        }
        Some(known) if is_renewed(&known.mark, &mark, now()) => {
            record(db, &known.label, Some(&mark), known.is_confirmed, "ventana semanal renovada")
        }
        Some(_) => record(db, &Cell::Null, Some(&mark), false, another),
    }
}

/// `family, window, 45%, date` in columns separated by tabs.
fn windows(text: &str) -> Vec<Reading> {
    let reading = |line: &str| {
        let line = line.trim_matches(is_space);
        let columns: Vec<&str> = line.split('\t').collect();
        let (columns, resets_at) = match columns[..] {
            [.., last] if last.ends_with('%') => (&columns[..], None),
            [ref rest @ .., last] if !last.is_empty() && !last.contains(is_space) => (rest, Some(last.to_owned())),
            _ => return None,
        };
        let [family, window @ .., left] = columns else { return None };
        let left = left.strip_suffix('%').filter(|left| !left.is_empty() && left.bytes().all(|b| b.is_ascii_digit()))?;
        let window = window.join("\t");
        let named = !family.is_empty() && !window.is_empty();
        let window = format!("{family} / {window}");
        named.then_some(Reading { window, remaining: left.parse().ok()?, resets_at, raw: Some(line.to_owned()) })
    };
    text.lines().filter_map(reading).collect()
}

/// What tells an account from another: when the week of each family renews.
fn mark(readings: &[Reading]) -> Option<String> {
    let weekly = readings.iter().filter_map(|reading| {
        let (family, window) = reading.window.split_once(" / ")?;
        window.contains("Weekly").then_some(format!("{family}={}", reading.resets_at.as_ref()?))
    });
    let mut weekly: Vec<String> = weekly.collect();
    weekly.sort();
    (!weekly.is_empty()).then(|| weekly.join("|"))
}

/// Whether the same account has only started new weeks: the families are the same, and the dates that changed had passed.
fn is_renewed(old: &str, new: &str, now: f64) -> bool {
    let weeks = |mark: &'_ str| -> BTreeMap<String, String> {
        mark.split('|').filter_map(|week| week.split_once('=')).map(|(family, at)| (family.to_owned(), at.to_owned())).collect()
    };
    let (old, new) = (weeks(old), weeks(new));
    let is_over = |at: &str| moment(at).is_some_and(|at| at <= now);
    old.keys().eq(new.keys()) && old.iter().all(|(family, at)| new[family] == *at || is_over(at))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_account_is_told_by_its_dates() {
        let readings =
            windows("Usage\nB\tWeekly Limit\t45%\t2026-12-30\nA\tWeekly Limit\t5%\t2026-12-29\nA\tFive Hour\t0%\nA\t9%\n\tx\t9%\n");
        let found: Vec<_> = readings.iter().map(|r| (r.window.as_str(), r.remaining)).collect();
        assert_eq!(found, [("B / Weekly Limit", 45.0), ("A / Weekly Limit", 5.0), ("A / Five Hour", 0.0)]);
        assert_eq!(mark(&readings).unwrap(), "A=2026-12-29|B=2026-12-30");
        assert_eq!(mark(&readings[2..]), None);
    }

    #[test]
    fn a_new_week_is_the_same_account() {
        let (first, second, third) = ("2026-12-20T00:00:00Z", "2026-12-24T00:00:00Z", "2026-12-31T00:00:00Z");
        let at = |a: &str, b: &str| format!("A={a}|B={b}");
        let now = moment("2026-12-22T00:00:00Z").unwrap();
        assert!(is_renewed(&at(first, second), &at(third, second), now));
        assert!(!is_renewed(&at(first, second), &at(first, third), now));
        assert!(!is_renewed(&at(first, second), &format!("A={third}"), now) && !is_renewed(&format!("A={first}"), &at(third, second), now));
        assert!(!is_renewed("A=soon", &format!("A={third}"), now));
    }
}
