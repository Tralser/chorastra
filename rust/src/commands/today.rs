//! What waits for the user in every project, what is working, and the last two weeks.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{Session, model_name, title};
use crate::clock::{iso_day, midnight, now, on_calendar};
use crate::db::Cell;
use crate::json::{from_cell, is_set, pretty};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::review::copy::Work;
use crate::term::{Icon, NAME_WIDTH, Row, Theme, Tone};

const DAY: f64 = 86_400.0;
const RECENT: f64 = 14.0 * DAY;
const FAILED: f64 = 7.0 * DAY;
const MAX_ITEMS: usize = 12;
const DAYS_SHOWN: i64 = 14;

struct Task {
    id: String,
    kind: String,
    status: String,
    text: String,
    updated_at: f64,
    project: String,
    session: String,
    meta: Map<String, Value>,
}

type Changed<'a> = &'a dyn Fn(&str, f64) -> Option<bool>;

/// Something that waits, with its place in the list.
pub struct Item {
    at: f64,
    fields: Map<String, Value>,
}

impl Item {
    fn new(kind: &str, task: &Task, extra: &[(&str, Value)]) -> Self {
        let id = Value::from(task.id.as_str());
        Item::build(task.updated_at, kind, [&task.project, &task.session], id, &task.text, extra)
    }

    fn build(at: f64, kind: &str, chat: [&str; 2], task: Value, text: &str, extra: &[(&str, Value)]) -> Self {
        let mut fields = Map::new();
        for (name, value) in [("kind", kind.into()), ("project", chat[0].into()), ("session", chat[1].into()), ("task", task)] {
            fields.insert(name.into(), value);
        }
        // A message that was not sent has its own number instead of a task.
        let (first, last) = extra.split_at(extra.iter().take_while(|(name, _)| *name == "later").count());
        let rest = [("text", Value::from(text)), ("at", Value::from(at))];
        for (name, value) in first.iter().chain(&rest).chain(last) {
            fields.insert((*name).into(), value.clone());
        }
        Item { at, fields }
    }

    fn text(&self, name: &str) -> &str {
        self.fields.get(name).and_then(Value::as_str).unwrap_or_default()
    }
}

/// Recent tasks of the chats that are in sight, newest first.
fn tasks(session: &Session, since: f64) -> Option<Vec<Task>> {
    let db = &session.db;
    let columns = db.columns("session_meta");
    let mut hidden = HashSet::new();
    if !columns.is_empty() {
        for row in db.query("SELECT project, session, estado FROM session_meta", &[]).ok()? {
            if !row[2].text().is_empty() {
                hidden.insert((row[0].text().to_owned(), row[1].text().to_owned()));
            }
        }
    }
    let rows = db
        .query(
            "SELECT id, kind, status, objective, updated_at, meta FROM tasks WHERE created_at>=? ORDER BY created_at DESC",
            &[Cell::Real(since)],
        )
        .ok()?;
    let mut out = Vec::new();
    for row in rows {
        let meta: Map<String, Value> = if row[5].text().is_empty() { Map::new() } else { serde_json::from_str(row[5].text()).ok()? };
        if !(is_set(meta.get("project")) && is_set(meta.get("session"))) {
            continue;
        }
        let (project, chat) = (meta["project"].as_str()?.to_owned(), meta["session"].as_str()?.to_owned());
        if hidden.contains(&(project.clone(), chat.clone())) {
            continue;
        }
        let text = |at: usize| row[at].text().to_owned();
        out.push(Task {
            id: text(0),
            kind: text(1),
            status: text(2),
            text: title(row[3].text()),
            updated_at: row[4].number()?,
            project,
            session: chat,
            meta,
        });
    }
    Some(out)
}

/// Messages left for later: waiting ones, and failed ones until they are dismissed.
pub fn later(session: &Session) -> Option<Vec<Map<String, Value>>> {
    const FIELDS: [&str; 9] = ["id", "project", "session", "kind", "objective", "provider", "due_at", "state", "error"];
    let sql = format!("SELECT {}, spare FROM scheduled WHERE state IN ('waiting','failed') ORDER BY due_at, id", FIELDS.join(", "));
    let rows = session.db.query(&sql, &[]).ok()?;
    let show = |row: &Vec<Cell>| {
        let mut one: Map<String, Value> =
            FIELDS.iter().zip(row).map(|(name, cell)| Some(((*name).to_owned(), from_cell(cell)?))).collect::<Option<_>>()?;
        // It waits for what the plan of its provider would lose.
        if row.last()?.int() != 0 {
            one.insert("spare".into(), true.into());
        }
        Some(one)
    };
    rows.iter().map(show).collect()
}

/// How many steps of a plan can run. Nothing when the plan does not have the form of one.
fn steps(meta: &Map<String, Value>) -> Option<usize> {
    let Some(plan) = meta.get("plan").filter(|plan| is_set(Some(plan))) else { return Some(0) };
    let Some(steps) = plan.as_object()?.get("pasos").filter(|steps| is_set(Some(steps))) else { return Some(0) };
    let valid: Option<Vec<bool>> = steps.as_array()?.iter().map(|step| Some(is_set(step.as_object()?.get("valido")))).collect();
    Some(valid?.into_iter().filter(|&valid| valid).count())
}

/// Whether an agent may write in the folder of the user.
fn writes(meta: &Map<String, Value>) -> bool {
    match (meta.get("modo").and_then(Value::as_str), meta.get("mode").and_then(Value::as_str)) {
        (Some(mode @ ("preguntar" | "lectura" | "edicion" | "plan")), _) => mode == "edicion",
        (_, mode) => !matches!(mode, Some("ask" | "read" | "plan")),
    }
}

/// `changed` tells whether a finished agent left changes to review. When it does not know, neither does this.
pub fn waiting(session: &Session, later: &[Map<String, Value>], now: f64, changed: Changed) -> Option<Vec<Item>> {
    let db = &session.db;
    let mut proposals = HashMap::new();
    let proposed = "SELECT ref, count(*) n FROM notes WHERE state='proposed' AND closed_at IS NULL AND ref IS NOT NULL GROUP BY ref";
    for row in db.query(proposed, &[]).ok()? {
        proposals.insert(row[0].text().to_owned(), row[1].int());
    }
    let tasks = tasks(session, now - RECENT)?;
    let (mut out, mut seen_chats) = (Vec::new(), HashSet::new());
    let mut duels: Vec<(&Value, Vec<(&Task, bool)>)> = Vec::new();
    for task in &tasks {
        let has = |key: &str| is_set(task.meta.get(key));
        let last = seen_chats.insert((&task.project, &task.session));
        let (seen, completed, agent) = (has("dismissed"), task.status == "completed", task.kind == "agent");
        if matches!(task.status.as_str(), "queued" | "starting" | "running") {
            continue;
        }
        if let Some(&count) = proposals.get(&task.id).filter(|_| !seen) {
            out.push(Item::new("memory", task, &[("count", count.into())]));
        }
        let settled = has("applied") || has("discarded");
        let work = task.meta.get("workcopy").and_then(|copy| copy.get("work"));
        if agent && has("duel") {
            let duel = &task.meta["duel"];
            let done = settled || seen || task.meta.get("verdict").and_then(Value::as_str) == Some("aceptada");
            match duels.iter_mut().find(|(other, _)| *other == duel) {
                Some((_, entries)) => entries.push((task, done)),
                None => duels.push((duel, vec![(task, done)])),
            }
        } else if seen {
        } else if task.kind == "plan" && last && completed && !has("step_results") {
            let steps = steps(&task.meta)?;
            if steps > 0 {
                out.push(Item::new("plan", task, &[("steps", steps.into())]));
            }
        } else if agent && completed && !settled && is_set(work) {
            let tests = task
                .meta
                .get("pruebas")
                .filter(|tests| is_set(Some(tests)))
                .map_or(Some(None), |tests| Some(tests.as_object()?.get("copia")))?;
            let passed = tests.filter(|tests| !tests.is_null()).map_or(Some(None), |tests| {
                Some(Some(tests.as_object()?.get("rc").is_some_and(|code| code.as_f64() == Some(0.0) || *code == false)))
            })?;
            let present = Path::new(work?.as_str()?).is_dir() && writes(&task.meta);
            if present && out.len() < MAX_ITEMS && changed(&task.id, task.updated_at)? {
                out.push(Item::new("changes", task, &[("tests", passed.into())]));
            }
        } else if last && matches!(task.status.as_str(), "failed" | "waiting_quota") && now - task.updated_at < FAILED {
            let why = db
                .query("SELECT provider, status FROM attempts WHERE task_id=? ORDER BY rowid DESC LIMIT 1", &[task.id.as_str().into()])
                .ok()?;
            let (provider, status) = match why.first() {
                Some(row) => (from_cell(&row[0])?, from_cell(&row[1])?),
                None => (Value::Null, task.status.as_str().into()),
            };
            out.push(Item::new("failed", task, &[("provider", provider), ("status", status)]));
        }
    }
    for (_, entries) in &duels {
        if !entries.iter().any(|entry| entry.1) && entries.iter().any(|entry| entry.0.status == "completed") {
            out.push(Item::new("duel", entries[0].0, &[("count", entries.len().into())]));
        }
    }
    for message in later.iter().filter(|message| message["state"] == "failed") {
        let text = |name: &str| message[name].as_str();
        let chat = [text("project")?, text("session")?];
        let id = [("later", message["id"].clone())];
        out.push(Item::build(message["due_at"].as_f64()?, "unsent", chat, Value::Null, &title(text("objective")?), &id));
    }
    out.sort_by(|a, b| b.at.total_cmp(&a.at));
    Some(out)
}

/// How many answers each model gave on each of the last days, oldest first.
fn fortnight(session: &Session, now: f64) -> Option<Vec<Value>> {
    let first = on_calendar(now)?.count - (DAYS_SHOWN - 1);
    let mut days: Vec<Map<String, Value>> = vec![Map::new(); DAYS_SHOWN as usize];
    let answers = "SELECT provider, started_at FROM attempts WHERE simulated=0 AND status='succeeded' AND started_at>=?";
    for row in session.db.query(answers, &[Cell::Real(midnight(first)?)]).ok()? {
        let at = on_calendar(row[1].number()?)?.count - first;
        if let Some(voices) = usize::try_from(at).ok().and_then(|at| days.get_mut(at)) {
            let count = voices.get(row[0].text()).and_then(Value::as_i64).unwrap_or(0);
            voices.insert(row[0].text().to_owned(), (count + 1).into());
        }
    }
    Some(days.into_iter().zip(first..).map(|(voices, day)| json!({"day": iso_day(day), "voices": voices})).collect())
}

struct Today {
    waiting: Vec<Item>,
    more: usize,
    working: Vec<Map<String, Value>>,
    later: Vec<Map<String, Value>>,
}

fn build(session: &Session, now: f64, changed: Changed) -> Option<Today> {
    let mut later = later(session)?;
    let mut waiting = waiting(session, &later, now, changed)?;
    let more = waiting.len().saturating_sub(MAX_ITEMS);
    waiting.truncate(MAX_ITEMS);
    later.retain(|message| message["state"] == "waiting");
    let rows = session
        .db
        .query(
            "SELECT t.id, t.objective, json_extract(t.meta,'$.project'), json_extract(t.meta,'$.session'), a.provider, a.started_at \
             FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.status IN ('queued','starting','running') \
             AND json_extract(t.meta,'$.session') IS NOT NULL ORDER BY a.started_at",
            &[],
        )
        .ok()?;
    let mut working = Vec::new();
    for mut row in rows {
        row[1] = Cell::Text(title(row[1].text()));
        let names = ["task", "text", "project", "session", "provider", "started_at"];
        working
            .push(names.iter().zip(&row).map(|(name, cell)| Some(((*name).to_owned(), from_cell(cell)?))).collect::<Option<Map<_, _>>>()?);
    }
    Some(Today { waiting, more, working, later })
}

pub fn cmd_today(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let as_json = match words {
        [] => false,
        ["--json"] => true,
        _ => return Err(Stop::unexpected()),
    };
    let session = Session::open_checked(home)?;
    if as_json { json(&session, home).or_unexpected() } else { today(&session, home, &Theme::for_stdout(plain)).or_unexpected() }
}

pub fn json(session: &Session, home: &Path) -> Option<String> {
    value(session, now(), &|task, _| Some(Work::has_changes(&session.db, home, task))).map(|today| pretty(&today))
}

pub fn value(session: &Session, now: f64, changed: Changed) -> Option<Value> {
    let today = build(session, now, changed)?;
    let waiting: Vec<Value> = today.waiting.into_iter().map(|item| Value::Object(item.fields)).collect();
    Some(json!({
        "waiting": waiting, "more": today.more, "working": today.working, "later": today.later, "days": fortnight(session, now)?,
    }))
}

fn detail(item: &Item, session: &Session) -> String {
    let texts = &session.texts;
    let kind = item.text("kind");
    match kind {
        "plan" | "memory" => {
            let count = item.fields.get("steps").or(item.fields.get("count")).and_then(Value::as_i64).unwrap_or(0);
            texts.count(&format!("today_{kind}"), count)
        }
        "failed" => {
            let key = match item.text("status") {
                "rate_limited" | "waiting_quota" => "today_failed_quota",
                "interrupted" => "today_failed_cut",
                _ => "today_failed",
            };
            texts.with(key, &[("provider", model_name(item.text("provider")))])
        }
        "changes" => texts
            .get(match item.fields["tests"].as_bool() {
                None => "today_changes",
                Some(true) => "today_changes_pass",
                Some(false) => "today_changes_fail",
            })
            .to_owned(),
        _ => texts.get(&format!("today_{kind}")).to_owned(),
    }
}

pub fn today(session: &Session, home: &Path, theme: &Theme) -> Option<String> {
    let texts = &session.texts;
    let today = build(session, now(), &|task, _| Some(Work::has_changes(&session.db, home, task)))?;
    let look = Row { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: Tone::Cream };
    let mut rows = Vec::new();
    for work in &today.working {
        let text = |name: &str| work[name].as_str();
        let detail = format!("{} · {}", text("text")?, text("project")?);
        rows.extend(theme.row(&theme.icon(Icon::Paid), model_name(text("provider")?), &detail, &look));
    }
    for item in &today.waiting {
        let mut about = format!("{} {}", detail(item, session), item.text("text"));
        if !item.text("task").is_empty() {
            about += &format!(" · {}", item.text("task"));
        }
        rows.extend(theme.row(&theme.icon(Icon::Warn), item.text("project"), &about, &look));
    }
    for message in &today.later {
        let due = on_calendar(message["due_at"].as_f64()?)?;
        let when = format!("{:02}-{:02} {:02}:{:02}", due.day, due.month, due.hour, due.minute);
        let detail = format!("{} · {when}", title(message["objective"].as_str()?));
        rows.extend(theme.row(&theme.icon(Icon::Local), texts.get("today_later"), &detail, &look));
    }
    let mut out = vec![theme.header(texts.get("today"), texts.get("cli_zero_tokens")), String::new()];
    if !rows.is_empty() {
        out.extend(rows);
        out.push(String::new());
    }
    let count = (today.waiting.len() + today.more) as i64;
    let summary = if count == 0 { texts.get("today_none").to_owned() } else { texts.count("today_count", count) };
    out.extend(theme.summary(&summary, Tone::Cream));
    Some(out.join("\n"))
}
