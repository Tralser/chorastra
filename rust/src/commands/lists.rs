//! Recent tasks and chats.

use std::path::Path;

use super::given::Given;
use super::{Session, title};
use crate::clock::{date, days, midnight};
use crate::db::{Cell, Db};
use crate::outcome::{Answer, Defer, Stop, py_repr_str};
use crate::term::{Row, Theme, Tone, visible_len};
use crate::text::{is_py_int_str, parse_py_int, squeeze};

const SESSION: &str = "json_extract(meta,'$.session')";
const PROJECT: &str = "json_extract(meta,'$.project')";

#[derive(Debug, PartialEq)]
struct ListArgs {
    count: i64,
    pending: bool,
    since: Option<f64>,
}

/// Parse `YYYY-MM-DD` (also accepting single-digit month/day like Python's `strptime`), refusing invalid dates and
/// dates outside the OS local-time range.
pub fn parse_since(home: &Path, text: &str) -> Answer<f64> {
    let mut parts = text.split('-');
    let (Some(y), Some(m), Some(d), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return Err(Stop::install(home, "cli_err_invalid_date", &[]));
    };
    let digits = |s: &str, min: usize, max: usize| (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
    if !(digits(y, 4, 4) && digits(m, 1, 2) && digits(d, 1, 2)) {
        return Err(Stop::install(home, "cli_err_invalid_date", &[]));
    }
    let (Ok(year), Ok(month), Ok(day)) = (y.parse::<i64>(), m.parse::<i64>(), d.parse::<i64>()) else {
        return Err(Stop::install(home, "cli_err_invalid_date", &[]));
    };
    let count = days(year, month, day);
    if !(1..=9999).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) || date(count) != (year, month, day) {
        return Err(Stop::install(home, "cli_err_invalid_date", &[]));
    }
    midnight(count).ok_or_else(|| Stop::install(home, "cli_err_invalid_date", &[]))
}

pub fn list_cmd(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let known = [
        ("--pending", "pending", false),
        ("--pendientes", "pending", false),
        ("-n", "count", true),
        ("--since", "since", true),
        ("--desde", "since", true),
    ];
    let given = Given::parse_raw(words, 0..=0, &known).defer()?;
    let count = match given.one("count") {
        Some(raw) => match parse_py_int(raw) {
            Some(n) => n,
            None if is_py_int_str(raw) => {
                return Err(Stop::install(home, "err_invalid_field", &[("field", "limit"), ("value", &py_repr_str(raw))]));
            }
            None => return Err(Stop::Defer),
        },
        None => 15,
    };
    let session = Session::open_checked(home)?;
    let since = match given.one("since").filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_since(home, raw)?),
        None => None,
    };
    let args = ListArgs { count, pending: given.has("pending"), since };
    list(&args, &session, &Theme::for_stdout(plain)).defer()
}

pub fn sessions_cmd(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let _ = Given::parse_raw(words, 0..=0, &[]).defer()?;
    let session = Session::open_checked(home)?;
    sessions(&session, &Theme::for_stdout(plain)).defer()
}

fn list(args: &ListArgs, session: &Session, theme: &Theme) -> Option<String> {
    let (mut conditions, mut values) = (Vec::new(), Vec::new());
    if args.pending {
        // The answers of a council are judged one by one.
        conditions.push("t.status IN ('completed','partial') AND json_extract(t.meta,'$.verdict') IS NULL AND json_extract(t.meta,'$.attempt_verdicts') IS NULL");
    }
    if let Some(moment) = args.since {
        conditions.push("t.created_at >= ?");
        values.push(Cell::Real(moment));
    }
    values.push(Cell::Int(args.count));
    let filter = if conditions.is_empty() { String::new() } else { format!("WHERE {} ", conditions.join(" AND ")) };
    let rows = session
        .db
        .query(
            &format!(
                "SELECT t.id, t.status, t.objective, group_concat(a.provider||':'||a.status, ' ') FROM tasks t \
                 JOIN attempts a ON a.task_id=t.id {filter}GROUP BY t.id ORDER BY t.created_at DESC LIMIT ?"
            ),
            &values,
        )
        .ok()?;

    let texts = &session.texts;
    let kind = if args.pending { "cli_list_pending" } else { "cli_list" };
    let count = texts.count("cli_list_count", rows.len() as i64);
    let mut out = vec![theme.header(texts.get(&format!("{kind}_title")), &count), String::new()];
    if rows.is_empty() {
        out.push(theme.nothing(texts.get(&format!("{kind}_empty"))));
        return Some(out.join("\n"));
    }
    let dot = theme.separator();
    for row in &rows {
        let (id, status, objective) = (row[0].text(), row[1].text(), squeeze(row[2].text()));
        let (icon, tone) = theme.status(status);
        let label = session.status(status);
        let models: Vec<String> = squeeze(row[3].text())
            .split(' ')
            .map(|word| word.rsplit_once(':').map_or(word.to_owned(), |(name, status)| format!("{name}:{}", session.status(status))))
            .collect();
        let models = models.join(" ");
        let about = if models.is_empty() { label.clone() } else { format!("{label}  {dot}  {models}") };
        if theme.width >= 108 && !objective.is_empty() && visible_len(&format!("  {icon} {id}  {about}  {dot}  {objective}")) <= theme.width
        {
            let mut line = format!("  {icon} {}  {}", theme.bold(id, Tone::Brass), theme.style(&label, tone));
            for (part, tone) in [(&models, Tone::Muted), (&objective, Tone::Cream)] {
                if !part.is_empty() {
                    line += &(theme.dot() + &theme.style(part, tone));
                }
            }
            out.push(line);
            continue;
        }
        out.extend(theme.row(&icon, id, &about, &Row { name_width: 14, name_tone: Tone::Brass, detail_tone: tone }));
        out.extend(theme.wrap(&objective, 4, Tone::Cream));
    }
    out.push(String::new());
    let hint = if args.pending { format!("  {dot}  {}", texts.get("cli_list_pending_hint")) } else { String::new() };
    out.extend(theme.summary(&(count + &hint), Tone::Cream));
    Some(out.join("\n"))
}

struct Chat {
    project: String,
    session: String,
    turns: i64,
    title: String,
}

fn chats(db: &Db) -> Option<Vec<Chat>> {
    let rows = db
        .query(&format!("SELECT {PROJECT} project, {SESSION} session, count(*), max(created_at) last FROM tasks WHERE {SESSION} IS NOT NULL GROUP BY project, session ORDER BY last DESC"), &[])
        .ok()?;
    let mut out = Vec::new();
    for row in rows {
        // A chat always names its project; anything else is for the engine.
        let (Cell::Text(project), Cell::Text(session)) = (&row[0], &row[1]) else { return None };
        let first = db
            .query(&format!("SELECT objective FROM tasks WHERE {PROJECT}=? AND {SESSION}=? ORDER BY created_at LIMIT 1"), &row[..2])
            .ok()?;
        out.push(Chat { project: project.clone(), session: session.clone(), turns: row[2].int(), title: title(first.first()?[0].text()) });
    }
    // Branches without a turn of their own yet go first.
    let known = out.len();
    let mut branches = Vec::new();
    for row in db.query("SELECT project, session FROM session_fork ORDER BY created_at DESC", &[]).ok()? {
        let (project, session) = (row[0].text(), row[1].text());
        if !out[..known].iter().any(|chat| chat.project == project && chat.session == session) {
            branches.push(Chat { project: project.into(), session: session.into(), turns: 0, title: session.into() });
        }
    }
    branches.reverse();
    branches.extend(out);
    Some(branches)
}

/// Known `(project, session, title)` chats for pickers, newest first.
pub fn list_chats(db: &Db) -> Vec<(String, String, String)> {
    chats(db).unwrap_or_default().into_iter().map(|chat| (chat.project, chat.session, chat.title)).collect()
}

pub fn sessions(session: &Session, theme: &Theme) -> Option<String> {
    let (chats, texts) = (chats(&session.db)?, &session.texts);
    let name = texts.get("cli_sessions_title");
    let mut out = vec![theme.header(name, &chats.len().to_string()), String::new()];
    if chats.is_empty() {
        out.push(theme.nothing(texts.get("cli_sessions_empty")));
        return Some(out.join("\n"));
    }
    let (icon, _) = theme.status("completed");
    for chat in &chats {
        let turns = texts.count("cli_sessions_turns", chat.turns);
        let detail = if chat.title.is_empty() { turns } else { format!("{turns} {} {}", theme.separator(), chat.title) };
        let look = Row { name_width: 22, name_tone: Tone::Brass, detail_tone: Tone::Cream };
        out.extend(theme.row(&icon, &format!("{}/{}", chat.project, chat.session), &detail, &look));
    }
    out.push(String::new());
    out.extend(theme.summary(&format!("{} {name}", chats.len()), Tone::Cream));
    Some(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn since_accepts_valid_dates_and_refuses_bad_ones() {
        let home = std::env::temp_dir();
        assert!(parse_since(&home, "2026-12-23").is_ok());
        assert!(parse_since(&home, "2026-2-5").is_ok());
        for bad in ["today", "2026-13-01", "2026-02-30", "2026/01/01", "2026-01-01x"] {
            assert!(matches!(parse_since(&home, bad), Err(Stop::Refuse(_))), "{bad:?}");
        }
        assert!(parse_since(&home, "1969-12-31").is_ok());
        #[cfg(windows)]
        assert!(matches!(parse_since(&home, "0999-01-01"), Err(Stop::Refuse(_))));
    }
}
