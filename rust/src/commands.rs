//! The commands that run here. Each one returns nothing when it meets something it does not know, and the request
//! then goes to the Python engine untouched.

use std::io::{Write, stdout};
use std::path::PathBuf;
use std::process::ExitCode;

use crate::clock::start_of_day;
use crate::config;
use crate::db::{Cell, Db};
use crate::messages::Texts;
use crate::term::{Row, Theme, Tone, visible_len};
use crate::text::{is_blank, lines, squeeze};

const WAIT_MS: i32 = 30_000;
const SESSION: &str = "json_extract(meta,'$.session')";
const PROJECT: &str = "json_extract(meta,'$.project')";

pub fn run(words: &[&str]) -> Option<ExitCode> {
    // --plain is accepted anywhere before `--`, except for the words that `gh` receives.
    let first = words.iter().find(|word| !word.starts_with('-'))?;
    if *first == "gh" || words.contains(&"--") {
        return None;
    }
    let rest: Vec<&str> = words.iter().copied().filter(|word| *word != "--plain").collect();
    let theme = || Theme::for_stdout(words.len() != rest.len());
    let (command, args) = rest.split_first()?;
    let text = match *command {
        "list" => list(&ListArgs::parse(args)?, &Session::open()?, &theme())?,
        "sessions" if args.is_empty() => sessions(&Session::open()?, &theme())?,
        _ => return None,
    };
    Some(print(&text))
}

fn print(text: &str) -> ExitCode {
    let text = if cfg!(windows) { text.replace('\n', "\r\n") + "\r\n" } else { format!("{text}\n") };
    let mut out = stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::from(1),
    }
}

/// The open database with the language of the texts.
struct Session {
    db: Db,
    texts: Texts,
}

impl Session {
    /// Only with sound settings and an up-to-date database: the engine creates, migrates and explains the rest.
    fn open() -> Option<Self> {
        let home: PathBuf = config::home();
        if !config::is_sound(&home) {
            return None;
        }
        let db = Db::open(&config::database(&home), WAIT_MS).ok()?;
        let has = |table: &str, column: &str| db.columns(table).iter().any(|name| name == column);
        if !(has("tasks", "meta") && has("attempts", "superseded_by") && has("session_fork", "parent") && has("notes", "state")) {
            return None;
        }
        Some(Session { db, texts: Texts::new(config::language(&home)) })
    }

    fn status(&self, status: &str) -> String {
        let key = match status {
            "cancelled" | "completed" | "failed" | "interrupted" | "partial" | "queued" | "rate_limited" | "running" | "succeeded"
            | "timeout" | "waiting_quota" => format!("cli_status_{status}"),
            _ => return status.to_owned(),
        };
        self.texts.get(&key).to_owned()
    }
}

#[derive(Debug, PartialEq)]
struct ListArgs {
    count: i64,
    pending: bool,
    since: Option<f64>,
}

impl ListArgs {
    fn parse(args: &[&str]) -> Option<Self> {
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

/// Name a chat after its first message: the opening line without list marks, cut at a word.
fn title(message: &str) -> String {
    let line = lines(message).into_iter().find(|line| !is_blank(line)).map(squeeze).unwrap_or_default();
    let line = line.trim_start_matches(['#', '*', '-', '>', ' ']);
    if line.chars().count() <= 60 {
        return line.to_owned();
    }
    let cut: String = line.chars().take(60).collect();
    let words = cut.rsplit_once(' ').map_or(cut.as_str(), |(words, _)| words);
    format!("{}…", words.trim_end_matches([',', '.', ';', ':']))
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

fn sessions(session: &Session, theme: &Theme) -> Option<String> {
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

    #[test]
    fn titles_come_from_the_first_line_and_end_at_a_word() {
        assert_eq!(title("\n  ## Plan   the garden\nmore"), "Plan the garden");
        assert_eq!(title(&"word, ".repeat(20)), format!("{}…", "word, ".repeat(10).trim_end_matches([',', ' '])));
    }
}
