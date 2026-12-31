//! What the models are writing now, read from the files of each attempt.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::agent::events;
use crate::json::from_cell;
use crate::outcome::OrUnexpected;
use crate::plans;
use crate::send::rounds::NEEDS;
use crate::session::Session;
use crate::text::is_blank;

/// The end of a long file is enough.
const LONGEST: u64 = 4_000_000;

fn is_live(status: &str) -> bool {
    matches!(status, "running" | "starting" | "queued")
}

/// How the program of a provider writes its text while it works.
enum Writing {
    Claude,
    Codex,
    Pieces,
    /// Everything comes at the end.
    AtOnce,
}

fn writing(session: &Session, home: &Path, provider: &str) -> Option<Writing> {
    Some(match provider {
        "claude" => Writing::Claude,
        "codex" => Writing::Codex,
        _ if provider.starts_with("fake") => Writing::Pieces,
        _ if plans::providers(session, home)?.iter().any(|known| known.name == provider && !known.commercial) => Writing::Pieces,
        _ => Writing::AtOnce,
    })
}

fn last_part(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(LONGEST)))?;
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

/// The text so far. The first or the last line can be incomplete.
fn text(writing: &Writing, written: &str) -> String {
    let events = || written.split('\n').filter_map(|line| serde_json::from_str::<Map<String, Value>>(line).ok());
    let is = |value: Option<&Value>, name: &str| value.and_then(|value| value.get("type")).is_some_and(|kind| kind == name);
    let said = |value: Option<&Value>| value.and_then(|value| value.get("text")?.as_str()).unwrap_or_default().to_owned();
    match writing {
        Writing::AtOnce => String::new(),
        Writing::Pieces => events().filter_map(|event| Some(event.get("delta")?.as_str()?.to_owned())).collect(),
        Writing::Codex => {
            let items = events().filter(|event| event.get("type").is_some_and(|kind| kind == "item.completed"));
            let messages = items.filter(|event| is(event.get("item"), "agent_message")).map(|event| said(event.get("item")));
            messages.collect::<Vec<_>>().join("\n\n")
        }
        Writing::Claude => {
            let (mut pieces, mut whole) = (String::new(), Vec::new());
            for event in events() {
                match event.get("type").and_then(Value::as_str) {
                    Some("stream_event") => {
                        let (inner, delta) = (event.get("event"), event.get("event").and_then(|inner| inner.get("delta")));
                        if is(inner, "content_block_delta") && is(delta, "text_delta") {
                            pieces += &said(delta);
                        }
                    }
                    Some("assistant") => {
                        let parts = event.get("message").and_then(|message| message.get("content")?.as_array());
                        whole.extend(parts.into_iter().flatten().filter(|part| is(Some(part), "text")).map(|part| said(Some(part))));
                    }
                    _ => {}
                }
            }
            if pieces.is_empty() { whole.join("\n\n") } else { pieces }
        }
    }
}

/// Whether a provider streams partial output incrementally to `stream.jsonl`.
pub fn supports_streaming(session: &Session, home: &Path, provider: &str) -> bool {
    writing(session, home, provider).is_some_and(|kind| !matches!(kind, Writing::AtOnce))
}

/// Partial text streamed so far for one attempt, read from the tail of `home/runs/<attempt>/stream.jsonl`.
pub fn partial_output(session: &Session, home: &Path, provider: &str, attempt: &str) -> String {
    let Some(kind) = writing(session, home, provider).filter(|kind| !matches!(kind, Writing::AtOnce)) else {
        return String::new();
    };
    let path = home.join("runs").join(attempt).join("stream.jsonl");
    last_part(&path).map_or_else(|_| String::new(), |part| told(text(&kind, &part)))
}

/// What a model writes to ask for more code is not an answer, so nobody sees it.
fn told(said: String) -> String {
    let start = said.trim_start_matches([' ', '\n', '-', '*', '`']);
    if start.starts_with(NEEDS) || NEEDS.starts_with(start) { String::new() } else { said }
}

/// The text of every attempt of a question: what is written until now, or the answer when it has ended.
pub fn question(session: &Session, home: &Path, task: &str) -> super::ApiAnswer<Value> {
    if !task.starts_with("T-") || crate::text::length(task) > 40 {
        return Err(super::ApiErr::bad(session.texts, "err_task", &[]));
    }
    let rows =
        session.db.query("SELECT status FROM tasks WHERE id=?", &[task.into()]).map_err(|e| super::ApiErr::unexpected(session.texts, e))?;
    let Some(first) = rows.first() else {
        return Err(super::ApiErr::not_found(session.texts, "err_task_missing", &[]));
    };
    let status = first[0].text();
    let sql = "SELECT id, provider, status, started_at, output FROM attempts WHERE task_id=? ORDER BY rowid";
    let mut attempts = Vec::new();
    for row in session.db.query(sql, &[task.into()]).map_err(|e| super::ApiErr::unexpected(session.texts, e))? {
        let (id, provider, status) = (row[0].text(), row[1].text(), row[2].text());
        let (is_live, mut said, mut comes_in_pieces) = (is_live(status), row[4].text().to_owned(), true);
        if is_live {
            let writing = writing(session, home, provider).unwrap_or(Writing::AtOnce);
            comes_in_pieces = !matches!(writing, Writing::AtOnce);
            // Without a file there is nothing written yet.
            said = last_part(&home.join("runs").join(id).join("stream.jsonl"))
                .map_or_else(|_| String::new(), |part| told(text(&writing, &part)));
        }
        attempts.push(json!({
            "id": id, "provider": provider, "status": status, "live": is_live,
            "started_at": from_cell(&row[3]).or_unexpected()?, "text": said,
            "streaming": comes_in_pieces,
        }));
    }
    Ok(json!({"task": task, "status": status, "attempts": attempts}))
}

/// What an agent has done since a place in its file.
pub fn agent(session: &Session, home: &Path, task: &str, raw_offset: &str) -> super::ApiAnswer<Value> {
    let offset_i64 = if raw_offset.is_empty() { 0 } else { super::py_int(raw_offset)? };
    let Ok(offset) = u64::try_from(offset_i64) else {
        return Err(super::ApiErr::bad(session.texts, "err_offset", &[]));
    };
    if is_blank(task) {
        return Err(super::ApiErr::not_found(session.texts, "err_task_missing", &[]));
    }
    let found = session
        .db
        .query("SELECT 1 FROM tasks WHERE id=? AND kind='agent'", &[task.into()])
        .map_err(|e| super::ApiErr::unexpected(session.texts, e))?;
    if found.is_empty() {
        return Err(super::ApiErr::not_found(session.texts, "err_not_agent_task", &[("task", task)]));
    }
    let attempts = session
        .db
        .query("SELECT id, status FROM attempts WHERE task_id=? ORDER BY rowid", &[task.into()])
        .map_err(|e| super::ApiErr::unexpected(session.texts, e))?;
    let Some(last) = attempts.last() else {
        return Ok(json!({"lines": [], "offset": offset, "live": false}));
    };
    let (steps, end) = events::since(&home.join("runs").join(last[0].text()).join("stream.jsonl"), offset);
    Ok(json!({"lines": steps, "offset": end, "live": is_live(last[1].text())}))
}
