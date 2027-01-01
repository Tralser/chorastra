//! The conversations that Codex and Claude Code keep on this computer, to go on with one of them with any model. They are only read,
//! and only when the user asks: the list needs how each one starts, and nothing is copied until one is chosen.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::bundle::import::bring_chat;
use crate::clock;
use crate::db::Db;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::session::Session;
use crate::text::{first, is_blank, length, squeeze};

/// How many conversations are listed.
const MOST: usize = 60;
/// How much of a file is read to know what it is about, from its start and from its end.
const START: u64 = 6 * 1024 * 1024;
const END: u64 = 256 * 1024;
const TITLE: usize = 80;
/// The most that is kept of a question and of an answer.
const QUESTION: usize = 20_000;
const ANSWER: usize = 60_000;

/// A conversation of another program.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// `codex` or `claude`.
    pub client: &'static str,
    pub path: PathBuf,
    pub id: String,
    pub title: String,
    /// Where it was working.
    pub folder: String,
    /// When it was last written.
    pub at: f64,
}

impl Found {
    pub fn program(&self) -> &'static str {
        if self.client == "codex" { "Codex" } else { "Claude Code" }
    }

    /// The name of its chat here, which is the same each time that it is brought.
    fn chat(&self) -> String {
        let tail: Vec<char> = self.id.chars().filter(char::is_ascii_alphanumeric).collect();
        format!("{}-{}", self.client, tail[tail.len().saturating_sub(10)..].iter().collect::<String>())
    }
}

/// What was asked, and how it was answered.
#[derive(Clone, Debug, Default, PartialEq)]
struct Said {
    asked: String,
    answer: String,
    model: String,
    at: f64,
    until: f64,
}

/// Where a client keeps its things, unless the user has moved them.
pub fn place(named: &str, usual: &str) -> Option<PathBuf> {
    let named = std::env::var_os(named).filter(|named| !named.is_empty()).map(PathBuf::from);
    named.or_else(|| Some(std::env::home_dir()?.join(usual)))
}

/// The files that end in `.jsonl`, some folders below one.
fn records(root: &Path, depth: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let (path, Ok(kind)) = (entry.path(), entry.file_type()) else { continue };
        if kind.is_dir() && depth > 0 {
            out.extend(records(&path, depth - 1));
        } else if kind.is_file() && depth == 0 && path.extension().is_some_and(|end| end == "jsonl") {
            out.push(path);
        }
    }
    out
}

/// The conversations that the user had with other programs, the last one first. The ones that Chorastra started are not among them.
pub fn list(db: &Db) -> Vec<Found> {
    let mut files: Vec<(f64, &'static str, PathBuf)> = Vec::new();
    let codex = place("CODEX_HOME", ".codex");
    let places = [
        ("codex", codex.as_ref().map(|codex| codex.join("sessions")), 3),
        ("claude", place("CLAUDE_CONFIG_DIR", ".claude").map(|own| own.join("projects")), 1),
    ];
    for (client, root, depth) in places {
        for path in root.map(|root| records(&root, depth)).unwrap_or_default() {
            let at = path.metadata().and_then(|about| about.modified()).ok();
            let at = at.and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0.0, |at| at.as_secs_f64());
            files.push((at, client, path));
        }
    }
    files.sort_by(|a, b| b.0.total_cmp(&a.0));
    let own: HashSet<String> = db
        .query("SELECT DISTINCT native_id FROM attempts WHERE native_id IS NOT NULL", &[])
        .unwrap_or_default()
        .iter()
        .map(|row| row[0].text().to_owned())
        .collect();
    let names = codex.map(|codex| names(&codex)).unwrap_or_default();
    let mut out: Vec<Found> = Vec::new();
    for (at, client, path) in files {
        let Some(mut found) = about(client, &path, at).filter(|found| !own.contains(&found.id)) else { continue };
        if let Some(name) = names.get(&found.id) {
            found.title = name.clone();
        }
        // Codex begins another file when it goes on with a conversation of another day.
        if out.iter().any(|other| other.id == found.id) {
            continue;
        }
        out.push(found);
        if out.len() == MOST {
            break;
        }
    }
    out
}

/// The names that Codex gives to its conversations.
fn names(codex: &Path) -> HashMap<String, String> {
    let text = std::fs::read_to_string(codex.join("session_index.jsonl")).unwrap_or_default();
    let name = |line: &str| {
        let line: Value = serde_json::from_str(line).ok()?;
        Some((line["id"].as_str()?.to_owned(), titled(line["thread_name"].as_str()?)?))
    };
    text.lines().filter_map(name).collect()
}

fn titled(text: &str) -> Option<String> {
    let line = squeeze(text);
    (!is_blank(&line)).then(|| if length(&line) > TITLE { format!("{}…", first(&line, TITLE - 1)) } else { line })
}

/// What a file is about, from how it starts. Nothing when it is not a conversation of the user.
fn about(client: &'static str, path: &Path, at: f64) -> Option<Found> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let stem = path.file_stem()?.to_str()?;
    let mut found = Found { client, path: path.to_owned(), id: stem.to_owned(), title: String::new(), folder: String::new(), at };
    let mut asked = None;
    let mut named = None;
    for line in lines_of(BufReader::new((&mut file).take(START))) {
        if client == "codex" {
            if line.contains("\"session_meta\"") {
                let about = parsed(&line)?;
                let about = &about["payload"];
                // What a program started, or one conversation started for another, is not of the user.
                if about["source"] == "exec" || !about["source"].is_string() {
                    return None;
                }
                found.id = about["id"].as_str()?.to_owned();
                found.folder = about["cwd"].as_str().unwrap_or_default().to_owned();
            } else if let Some(Step::Asked(text)) = codex_step(&line).map(|(step, _)| step) {
                asked = Some(text);
            }
        } else {
            named = claude_name(&line).or(named);
            if line.contains("\"entrypoint\":\"sdk") {
                return None;
            }
            if let Some((Step::Asked(text), about)) = claude_step(&line) {
                found.folder = about["cwd"].as_str().unwrap_or_default().to_owned();
                asked = Some(text);
            }
        }
        if asked.is_some() {
            break;
        }
    }
    if client == "claude" {
        // Its name is written again as it goes on.
        file.seek(SeekFrom::Start(size.saturating_sub(END))).ok()?;
        let last = lines_of(BufReader::new(file)).filter_map(|line| claude_name(&line)).last();
        named = last.or(named);
    }
    found.title = named.or_else(|| titled(asked.as_ref()?))?;
    asked.map(|_| found)
}

/// The lines of a file that are text. One that was cut at the end is not read.
fn lines_of(mut reader: impl BufRead) -> impl Iterator<Item = String> {
    let mut raw = Vec::new();
    std::iter::from_fn(move || {
        loop {
            raw.clear();
            if reader.read_until(b'\n', &mut raw).ok()? == 0 {
                return None;
            }
            if let Ok(line) = std::str::from_utf8(&raw) {
                return Some(line.trim_end().to_owned());
            }
        }
    })
}

fn parsed(line: &str) -> Option<Value> {
    serde_json::from_str(line).ok()
}

enum Step {
    Asked(String),
    /// A program asked for something by itself, which is not part of the conversation.
    Aside,
    /// Something that was said, which is the answer if nothing comes after it.
    Told(String),
    /// The answer.
    Ended(String),
    Model(String),
}

fn claude_name(line: &str) -> Option<String> {
    let is_name = line.starts_with("{\"type\":\"custom-title\"") || line.starts_with("{\"type\":\"ai-title\"");
    let line = parsed(line).filter(|_| is_name)?;
    titled(line["customTitle"].as_str().or(line["aiTitle"].as_str())?)
}

/// What a line of Claude Code says, if it is something of the user or of the model.
fn claude_step(line: &str) -> Option<(Step, Value)> {
    // Most of a file is what its tools gave and took, which is not looked at.
    let is_user = line.contains("\"type\":\"user\"") && !line.contains("\"type\":\"tool_result\"");
    let is_model = !is_user && line.contains("\"type\":\"assistant\"") && line.contains("\"type\":\"text\"");
    if !(is_user || is_model) || line.starts_with("{\"type\":\"api-request") {
        return None;
    }
    let row = parsed(line)?;
    let is_set = |name: &str| row[name] == true;
    if is_set("isMeta") || is_set("isSidechain") || is_set("isCompactSummary") || row["rowSource"] == "harness" {
        return None;
    }
    let text = match &row["message"]["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => {
            let texts = parts.iter().filter(|part| part["type"] == "text").filter_map(|part| part["text"].as_str());
            texts.collect::<Vec<_>>().join("\n")
        }
        _ => return None,
    };
    match row["type"].as_str()? {
        "user" if row["turnOrigin"].as_str().is_none_or(|origin| origin == "human") => {
            let text = without(&text, "<system-reminder>", "</system-reminder>");
            let text = text.trim();
            // What the program writes in the name of the user.
            let is_of_program = text.starts_with("[Request interrupted")
                || text.starts_with("Caveat:")
                || text.strip_prefix('<').is_some_and(|rest| rest.starts_with(|ch: char| ch.is_ascii_lowercase()) && rest.contains("</"));
            (!text.is_empty() && !is_of_program).then(|| (Step::Asked(text.to_owned()), row.clone()))
        }
        "assistant" if !is_blank(&text) => Some((Step::Told(text), row.clone())),
        _ => None,
    }
}

fn without(text: &str, from: &str, to: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, inside)) = rest.split_once(from) {
        out += before;
        rest = inside.split_once(to).map_or("", |(_, after)| after);
    }
    out + rest
}

/// What a line of Codex says, in the form that it has now or in the one that it had before.
fn codex_step(line: &str) -> Option<(Step, Value)> {
    const WANTED: [&str; 6] =
        ["\"UserMessage\"", "\"AgentMessage\"", "\"user_message\"", "\"agent_message\"", "\"task_complete\"", "\"turn_context\""];
    if !WANTED.iter().any(|name| line.contains(name)) {
        return None;
    }
    let row = parsed(line)?;
    let about = &row["payload"];
    let parts = |item: &Value| {
        let parts = item["content"].as_array().into_iter().flatten().filter_map(|part| part["text"].as_str());
        parts.collect::<Vec<_>>().join("\n")
    };
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let step = match (row["type"].as_str()?, about["type"].as_str()) {
        ("turn_context", _) => Step::Model(word(&about["model"])),
        ("event_msg", Some("item_completed")) => match about["item"]["type"].as_str()? {
            "UserMessage" => Step::Asked(parts(&about["item"])),
            "AgentMessage" => Step::Told(parts(&about["item"])),
            _ => return None,
        },
        ("event_msg", Some("user_message")) => Step::Asked(word(&about["message"])),
        ("event_msg", Some("agent_message")) => Step::Told(word(&about["message"])),
        ("event_msg", Some("task_complete")) => Step::Ended(word(&about["last_agent_message"])),
        _ => return None,
    };
    let step = match step {
        // The files that the user attached go before what was asked.
        Step::Asked(text) => {
            let text = text.split_once("## My request for Codex:").map_or(text.as_str(), |(_, asked)| asked).trim().to_owned();
            if text.starts_with("<heartbeat>") { Step::Aside } else { Step::Asked(Some(text).filter(|text| !text.is_empty())?) }
        }
        Step::Told(text) | Step::Ended(text) if is_blank(&text) => return None,
        step => step,
    };
    Some((step, row))
}

/// The whole conversation: what the user asked, with the last thing that was said about it.
fn read(client: &str, path: &Path) -> std::io::Result<Vec<Said>> {
    let mut out: Vec<Said> = Vec::new();
    let (mut model, mut is_aside) = (String::new(), false);
    for line in lines_of(BufReader::with_capacity(1 << 20, File::open(path)?)) {
        let Some((step, row)) = (if client == "codex" { codex_step(&line) } else { claude_step(&line) }) else { continue };
        let at = row["timestamp"].as_str().and_then(clock::moment).unwrap_or_default();
        match step {
            Step::Asked(_) => is_aside = false,
            Step::Aside => is_aside = true,
            _ => {}
        }
        match step {
            Step::Model(name) => model = name,
            Step::Asked(text) => match out.last_mut().filter(|last| last.answer.is_empty()) {
                // Something more that was said before the answer came.
                Some(last) => last.asked = format!("{}\n\n{text}", last.asked),
                None => out.push(Said { asked: text, at, until: at, ..Said::default() }),
            },
            Step::Aside => {}
            Step::Told(text) | Step::Ended(text) => {
                if let Some(last) = out.last_mut().filter(|_| !is_aside) {
                    let named = row["message"]["model"].as_str().unwrap_or(&model);
                    (last.model, last.answer, last.until) = (named.to_owned(), text, at.max(last.at));
                }
            }
        }
    }
    out.retain(|said| !said.answer.is_empty());
    Ok(out)
}

/// The files of a conversation, which Codex can have in several.
fn parts(found: &Found) -> Vec<PathBuf> {
    if found.client != "codex" {
        return vec![found.path.clone()];
    }
    let root = place("CODEX_HOME", ".codex").map(|codex| codex.join("sessions"));
    let is_its = |path: &PathBuf| about("codex", path, 0.0).is_some_and(|other| other.id == found.id);
    let mut all: Vec<PathBuf> = root.map(|root| records(&root, 3)).unwrap_or_default().into_iter().filter(is_its).collect();
    all.sort_by_key(|path| path.file_name().map(std::ffi::OsStr::to_owned));
    all
}

/// Keep a conversation as a chat of a project, without secrets or personal folders, and return its name and how many turns are new.
/// Brought again, it only gets what was said since.
pub fn add(session: &Session, home: &Path, found: &Found, project: &str) -> Answer<(String, usize)> {
    let mut said = Vec::new();
    for path in parts(found) {
        said.extend(read(found.client, &path).map_err(|error| Stop::failed(session.texts, error))?);
    }
    if said.is_empty() {
        return Err(Stop::refuse(session.texts, "bring_err_empty", &[]));
    }
    let turns: Vec<Value> = said
        .iter()
        .map(|one| {
            json!({
                "kind": "ask", "objective": first(&one.asked, QUESTION), "status": "completed", "created_at": one.at, "updated_at": one.until,
                "meta": {"data": "personal"},
                "attempts": [{"provider": found.client, "model": one.model, "status": "succeeded", "output": first(&one.answer, ANSWER)}],
            })
        })
        .collect();
    let chat = json!({"session": found.chat(), "title": found.title, "turns": turns});
    let added = bring_chat(session, home, project, chat.as_object().or_unexpected()?)?;
    Ok((found.chat(), added))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(name: &str, lines: &[Value]) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("chorastra-bring-{}", crate::disk::unique().unwrap()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, lines.iter().map(|line| format!("{line}\n")).collect::<String>()).unwrap();
        path
    }

    fn pairs(said: &[Said]) -> Vec<(&str, &str)> {
        said.iter().map(|one| (one.asked.as_str(), one.answer.as_str())).collect()
    }

    #[test]
    fn a_conversation_of_claude_code_is_read_without_its_tools() {
        let user = |text: Value| json!({"type": "user", "cwd": "C:/shop", "timestamp": "2026-12-31T10:00:00Z", "message": {"role": "user", "content": text}});
        let model = |text: &str| json!({"type": "assistant", "timestamp": "2026-12-31T10:01:00Z", "message": {"model": "claude-x", "content": [{"type": "text", "text": text}]}});
        let mut meta = user(json!("a skill"));
        meta["isMeta"] = true.into();
        let path = written(
            "11111111-aaaa.jsonl",
            &[
                meta,
                user(json!("<command-name>/clear</command-name>")),
                user(json!("Fix the cart<system-reminder>be brief</system-reminder>")),
                model("I will look."),
                user(json!([{"type": "tool_result", "content": "secret things"}])),
                model("It is fixed."),
                user(json!("[Request interrupted by user]")),
                user(json!([{"type": "text", "text": "And the tax?"}])),
                user(json!("In euros")),
                model("Done."),
                user(json!("Without an answer")),
                json!({"type": "custom-title", "customTitle": "The cart"}),
            ],
        );
        let said = read("claude", &path).unwrap();
        assert_eq!(pairs(&said), [("Fix the cart", "It is fixed."), ("And the tax?\n\nIn euros", "Done.")]);
        assert_eq!((said[0].model.as_str(), said[0].until - said[0].at), ("claude-x", 60.0));
        let found = about("claude", &path, 5.0).unwrap();
        assert_eq!((found.title.as_str(), found.folder.as_str(), found.chat().as_str()), ("The cart", "C:/shop", "claude-111111aaaa"));
        let mut by_program = user(json!("Do it"));
        by_program["entrypoint"] = "sdk-cli".into();
        assert_eq!(about("claude", &written("2.jsonl", &[by_program]), 0.0), None);
    }

    #[test]
    fn a_conversation_of_codex_is_read_in_both_forms() {
        let event = |about: Value| json!({"type": "event_msg", "timestamp": "2026-12-31T10:00:00.5Z", "payload": about});
        let start = |source: Value| json!({"type": "session_meta", "payload": {"id": "01a2-b3", "cwd": "C:/game", "source": source}});
        let item = |kind: &str, text: &str| {
            event(json!({"type": "item_completed", "item": {"type": kind, "content": [{"type": "text", "text": text}]}}))
        };
        let path = written(
            "rollout-1.jsonl",
            &[
                start(json!("vscode")),
                json!({"type": "turn_context", "payload": {"model": "gpt-x"}}),
                item("UserMessage", "# Files mentioned by the user:\n\n## My request for Codex:\nA racing game"),
                item("AgentMessage", "Let me think."),
                event(json!({"type": "task_complete", "last_agent_message": "Here is the plan."})),
                event(json!({"type": "user_message", "message": "Go"})),
                event(json!({"type": "agent_message", "message": "Gone."})),
                item("UserMessage", "<heartbeat>\n<automation_id>1</automation_id></heartbeat>"),
                item("AgentMessage", "Nothing new."),
            ],
        );
        let said = read("codex", &path).unwrap();
        assert_eq!(pairs(&said), [("A racing game", "Here is the plan."), ("Go", "Gone.")]);
        assert_eq!(said[1].model, "gpt-x");
        let found = about("codex", &path, 5.0).unwrap();
        assert_eq!((found.title.as_str(), found.id.as_str(), found.folder.as_str()), ("A racing game", "01a2-b3", "C:/game"));
        for other in [json!("exec"), json!({"subagent": "review"})] {
            assert_eq!(about("codex", &written("rollout-2.jsonl", &[start(other), item("UserMessage", "x")]), 0.0), None);
        }
    }
}
