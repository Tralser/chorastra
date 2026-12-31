//! The plan windows of each provider, as they were last seen.

use std::path::Path;

use super::given::Given;
use super::{Session, model_name, recorded, shown};
use crate::clock::{moment, now, on_calendar};
use crate::db::{Cell, Row as Cells};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::quota::read_all;
use crate::term::{DETAIL_COLUMN, Icon, NAME_WIDTH, Row, Theme, Tone};
use crate::text::{is_space, parse_py_float};

const DAY: f64 = 86_400.0;

pub fn cmd_quota(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let known = [
        ("--remaining", "left", true),
        ("--window", "window", true),
        ("--resets", "resets", true),
        ("--source", "source", true),
        ("--refresh", "refresh", false),
    ];
    let given = Given::parse(words, 0..=2, &known).or_unexpected()?;
    let action = given.places.first().copied().unwrap_or("show");
    if !matches!(action, "show" | "set") {
        return Err(Stop::unexpected());
    }
    // Validate `--remaining` float syntax before Session/usage checks, matching argparse `type=float`.
    let remaining = match given.one("left") {
        Some(raw) => Some(parse_py_float(raw).or_unexpected()?),
        None => None,
    };
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(plain);
    if action == "set" {
        let (Some(provider), Some(left)) = (given.places.get(1).copied(), remaining) else {
            return Err(Stop::refuse(session.texts, "cli_err_quota_usage", &[]));
        };
        if !(0.0..=100.0).contains(&left) {
            return Err(Stop::refuse(session.texts, "cli_err_quota_range", &[]));
        }
        if let Some(at) = given.one("resets").filter(|at| !at.is_empty()).and_then(moment)
            && on_calendar(at).is_none()
        {
            return Err(Stop::install(home, "cli_err_invalid_date", &[]));
        }
        let state = if left <= session.reserve().or_unexpected()? { "limited" } else { "available" };
        let text = |name| given.one(name).map_or(Cell::Null, Cell::from);
        let source = given.one("source").unwrap_or("observación manual del usuario");
        let sql = "INSERT INTO quota_obs(provider,window,unit,remaining,resets_at,state,source,observed_at) VALUES(?,?,'%',?,?,?,?,?)";
        let cells = [provider.into(), text("window"), Cell::Real(left), text("resets"), state.into(), source.into(), Cell::Real(now())];
        recorded(&session.db, || {
            session.db.query(sql, &cells).ok()?;
            Some(String::new())
        })
        .or_unexpected()?;
    }
    if given.has("refresh") {
        read_all(&session);
    }
    quota(&session, &theme).or_unexpected()
}

pub fn quota(session: &Session, theme: &Theme) -> Option<String> {
    let texts = &session.texts;
    let reserve = session.reserve()?;
    let rows = session
        .db
        .query(
            "SELECT provider, window, remaining, unit, resets_at, state, max(observed_at) o \
             FROM quota_obs GROUP BY provider, window ORDER BY provider, window",
            &[],
        )
        .ok()?;
    let mut out = vec![theme.header(texts.get("cli_quota_title"), texts.get("cli_zero_tokens")), String::new()];
    if rows.is_empty() {
        out.push(theme.nothing(texts.get("cli_quota_empty")));
        return Some(out.join("\n"));
    }
    let now = now();
    let (mut providers, mut count) = (0, 0);
    for windows in rows.chunk_by(|a, b| a[0] == b[0]) {
        providers += 1;
        let windows = in_force(windows, now);
        count += windows.len();
        let short = windows.iter().any(|row| row[2].number().is_some_and(|left| row[3].text() == "%" && left < reserve));
        let limited = windows.iter().any(|row| row[5].text() == "limited");
        let icon = theme.icon(if short || limited { Icon::Warn } else { Icon::Paid });
        let name = model_name(windows[0][0].text());
        for (n, row) in windows.iter().enumerate() {
            let (left, unit, state) = (row[2].number(), row[3].text(), row[5].text());
            let window = Some(row[1].text()).filter(|window| !window.is_empty()).unwrap_or("cuota");
            let resets_at = Some(row[4].text()).filter(|at| !at.is_empty());
            if let Some(left) = left.filter(|_| unit.is_empty() || unit == "%") {
                let detail = window_line(window, left, resets_at, reserve, now, session, theme)?;
                out.push(if n == 0 { theme.item(&icon, name, Tone::Cream, &detail) } else { theme.subitem(&detail) });
                continue;
            }
            let resets = resets_at.map(|at| reset_label(at, now, session));
            let state = match state {
                "available" | "limited" => texts.get(&format!("cli_quota_state_{state}")),
                _ => state,
            };
            let left = if row[2] == Cell::Null { texts.get("cli_unknown_word").to_owned() } else { shown(&row[2]) + unit };
            let parts: Vec<String> = [window_label(window, session), state.to_owned(), left].into_iter().chain(resets).collect();
            let detail = parts.join(&format!(" {} ", theme.separator()));
            out.extend(if n == 0 {
                theme.row(&icon, name, &detail, &Row { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: Tone::Muted })
            } else {
                theme.wrap(&detail, DETAIL_COLUMN, Tone::Muted)
            });
        }
    }
    out.push(String::new());
    let (providers, windows) = (providers.to_string(), count.to_string());
    out.extend(theme.summary(&texts.with("cli_quota_summary", &[("providers", &providers), ("windows", &windows)]), Tone::Cream));
    Some(out.join("\n"))
}

/// The windows of a provider without the ones that a later reading left behind: they renewed since, or are more than a week old.
fn in_force(windows: &[Cells], now: f64) -> Vec<&Cells> {
    let seen = |row: &Cells| row[6].number().unwrap_or_default();
    let last = windows.iter().map(seen).fold(0.0, f64::max);
    let is_past = |row: &&Cells| now - seen(row) > 7.0 * DAY || moment(row[4].text()).is_some_and(|at| at < now);
    windows.iter().filter(|row| seen(row) == last || !is_past(row)).collect()
}

/// The bar of a window, its name and when it renews.
pub fn window_line(
    window: &str,
    left: f64,
    resets_at: Option<&str>,
    reserve: f64,
    now: f64,
    session: &Session,
    theme: &Theme,
) -> Option<String> {
    let mut line = format!("{}  {}", theme.quota_meter(left, reserve), theme.style(&window_label(window, session), Tone::Muted));
    if let Some(at) = resets_at {
        let when = reset_label(at, now, session);
        line += &(theme.dot() + &theme.style(&session.texts.with("cli_resets_short", &[("when", &when)]), Tone::Muted));
    }
    Some(line)
}

/// A short name for the usual windows, after the family of models when there is one.
pub fn window_label(window: &str, session: &Session) -> String {
    let (family, name) = window.rsplit_once(" / ").unwrap_or(("", window));
    let (family, name) = (family.trim_matches(is_space), name.trim_matches(is_space));
    let label = match name.to_lowercase().as_str() {
        "semanal" | "weekly limit remaining" => session.texts.get("cli_win_week_short"),
        "5 horas" | "five hour limit remaining" => session.texts.get("cli_win_five_short"),
        "cuota" => session.texts.get("cli_quota_word"),
        _ => name,
    };
    if family.is_empty() { label.to_owned() } else { format!("{family} / {label}") }
}

/// Format an ISO reset timestamp, or fall back to the raw text matching `models.format_reset`.
fn reset_label(when: &str, now: f64, session: &Session) -> String {
    moment(when).and_then(|at| reset_at(at, now, session)).unwrap_or_else(|| when.to_owned())
}

/// The hour within a day, or the date.
pub fn reset_at(at: f64, now: f64, session: &Session) -> Option<String> {
    let local = on_calendar(at)?;
    if (at - now).abs() < DAY {
        return Some(format!("{:02}:{:02}", local.hour, local.minute));
    }
    let month = session.texts.get("cli_months_short").split(',').nth(local.month as usize - 1)?;
    Some(format!("{} {month}", local.day))
}

#[cfg(test)]
mod tests {
    use super::{Cells, DAY, in_force};
    use crate::db::Cell;

    #[test]
    fn a_later_reading_leaves_the_old_windows_behind() {
        let now = 100.0 * DAY;
        let row = |window: &str, resets: &str, at: f64| -> Cells {
            vec!["codex".into(), window.into(), Cell::Real(1.0), "%".into(), resets.into(), "available".into(), Cell::Real(at)]
        };
        let old = row("said by hand", "", now - 15.0 * DAY);
        let past = row("5h", "1970-04-10T00:00:00Z", now - 2.0 * DAY);
        let new = row("weekly", "1970-05-01T00:00:00Z", now);
        let all = [old.clone(), past, new.clone()];
        let left: Vec<&str> = in_force(&all, now).iter().map(|row| row[1].text()).collect();
        assert_eq!(left, ["weekly"]);
        // The only reading there is stays, however old.
        assert_eq!(in_force(&[old], now).len(), 1);
    }
}
