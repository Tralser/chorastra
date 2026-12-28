//! Recent tasks and chats.

use super::{Session, title};
use crate::clock::start_of_day;
use crate::db::{Cell, Db};
use crate::term::{Row, Theme, Tone, visible_len};
use crate::text::squeeze;

const SESSION: &str = "json_extract(meta,'$.session')";
const PROJECT: &str = "json_extract(meta,'$.project')";

#[derive(Debug, PartialEq)]
pub struct ListArgs {
    count: i64,
    pending: bool,
    since: Option<f64>,
}

impl ListArgs {
    pub fn parse(args: &[&str]) -> Option<Self> {
        let mut out = ListArgs { count: 15, pending: false, since: None };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match *arg {
                "--pending" | "--pendientes" => out.pending = true,
                "-n" => out.count = args.next().filter(|n| n.bytes().all(|b| b.is_ascii_digit()))?.parse().ok()?,
                "--since" | "--desde" => out.since = Some(start_of_day(args.next()?)?),
                _ => return None,
            }
        }
        Some(out)
    }
}

pub fn list(args: &ListArgs, session: &Session, theme: &Theme) -> Option<String> {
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
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console once wired"))]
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
    fn unknown_arguments_are_left_to_the_engine() {
        assert_eq!(ListArgs::parse(&["-n", "3", "--pending"]), Some(ListArgs { count: 3, pending: true, since: None }));
        for args in [&["-n"][..], &["-n", "-3"], &["--pend"], &["--help"], &["--since", "today"], &["-n", ""]] {
            assert_eq!(ListArgs::parse(args), None, "{args:?}");
        }
    }
}
