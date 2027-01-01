//! What an agent is doing, in a few words, from the events that its client writes.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::connections::{antigravity, named, target};
use crate::json::is_set;
use crate::term::Theme;
use crate::text::{first, length, squeeze};

const LONGEST: usize = 160;

/// The last thing that an agent did, read little by little.
pub struct Steps {
    file: Option<PathBuf>,
    read: u64,
    last: Option<String>,
}

impl Steps {
    pub fn of(file: Option<&PathBuf>) -> Self {
        Steps { file: file.cloned(), read: 0, last: None }
    }

    pub fn last(&mut self) -> Option<&str> {
        let (steps, read) = since(self.file.as_ref()?, self.read);
        self.read = read;
        self.last = steps.into_iter().next_back().or(self.last.take());
        self.last.as_deref()
    }
}

/// The steps in the lines of a file that are complete, from a place on, and where the next ones will start.
pub fn since(path: &Path, start: u64) -> (Vec<String>, u64) {
    let read = || {
        let mut file = File::open(path).ok()?;
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut raw = Vec::new();
        file.read_to_end(&mut raw).ok()?;
        raw.truncate(raw.iter().rposition(|&byte| byte == b'\n')? + 1);
        Some(raw)
    };
    let raw = read().unwrap_or_default();
    let step = |line: &str| about(&serde_json::from_str::<Map<String, Value>>(line).ok()?);
    (String::from_utf8_lossy(&raw).lines().filter_map(step).collect(), start + raw.len() as u64)
}

/// The same with characters that any terminal can show.
pub fn plain(step: &str, theme: &Theme) -> String {
    if theme.has_unicode() {
        return step.to_owned();
    }
    let step = step.replace(['🔧', '💬'], "").replace('✔', "v").replace('✖', "x");
    let shown: String = theme.safe(&step).chars().map(|ch| if ch.is_ascii() { ch } else { '?' }).collect();
    shown.trim().to_owned()
}

/// A text in one line, not too long.
pub fn short(text: &str) -> String {
    let text = squeeze(text);
    if length(&text) <= LONGEST { text } else { format!("{}…", first(&text, LONGEST - 1)) }
}

/// The first of some fields that says something.
fn text<'a>(fields: Option<&'a Value>, names: &[&str]) -> Option<&'a str> {
    names.iter().find_map(|name| fields?.get(name)?.as_str().filter(|text| !text.is_empty()))
}

fn ended(well: bool) -> Option<String> {
    Some(if well { "✔ fin" } else { "✖ error" }.to_owned())
}

fn about(event: &Map<String, Value>) -> Option<String> {
    match event.get("type").and_then(Value::as_str) {
        Some("assistant") => {
            let parts = event.get("message")?.get("content")?.as_array()?.iter().filter_map(|part| match part.get("type")?.as_str()? {
                "text" => Some(format!("💬 {}", text(Some(part), &["text"])?)),
                "tool_use" => {
                    let name = text(Some(part), &["name"]).unwrap_or("?");
                    if let Some((_, tool)) = named(name) {
                        return Some(format!("🔧 {tool} {}", target(part.get("input")?)));
                    }
                    let target = text(part.get("input"), &["file_path", "path", "pattern"]).unwrap_or_default();
                    Some(format!("🔧 {name} {target}"))
                }
                _ => None,
            });
            let parts: Vec<String> = parts.map(|part| part.trim().to_owned()).collect();
            return (!parts.is_empty()).then(|| short(&parts.join(" | ")));
        }
        Some("result") => {
            let is_success = event.get("subtype").is_none_or(|kind| kind.is_null() || kind == "success");
            return ended(is_success && event.get("is_error") != Some(&Value::Bool(true)));
        }
        Some("item.completed") => {
            let item = event.get("item")?;
            return match item.get("type")?.as_str()? {
                "agent_message" => Some(short(&format!("💬 {}", text(Some(item), &["text"])?))),
                "file_change" => {
                    let paths = item.get("changes").and_then(Value::as_array).into_iter().flatten();
                    let paths: Vec<&str> =
                        paths.filter(|change| change.is_object()).map(|change| text(Some(change), &["path"]).unwrap_or_default()).collect();
                    Some(short(&format!("🔧 {}", paths.join(", "))))
                }
                _ => None,
            };
        }
        Some("item.started") => {
            let item = event.get("item").filter(|item| item["type"] == "mcp_tool_call")?;
            return Some(short(&format!("🔧 {} {}", text(Some(item), &["tool"])?, target(&item["arguments"]))));
        }
        Some(kind @ ("turn.completed" | "turn.failed")) => return ended(kind == "turn.completed"),
        Some(_) => return None,
        None => {}
    }
    match event.get("event")?.as_str()? {
        "step_update" => {
            let step = event.get("step_update")?;
            let is_error = step.get("state")? == "ERROR";
            if step.get("step_type")? != "tool" || !is_error && step.get("state")? != "ACTIVE" {
                return None;
            }
            if let Some((_, tool, given)) = antigravity::used(step) {
                return Some(short(&format!("{} {tool} {}", if is_error { "✖" } else { "🔧" }, target(given))));
            }
            let about = step.get("tool_info").and_then(|tool| tool.get("parameters"));
            let target = text(about, &["Path", "TargetFile", "AbsolutePath", "CommandLine"]).unwrap_or_default();
            let is_command = about.and_then(|about| about.get("CommandLine")).is_some_and(|command| !command.is_null());
            let name = target.trim_end_matches(['/', '\\']).rsplit(['/', '\\']).next().unwrap_or_default();
            let (mark, tool) = (if is_error { "✖" } else { "🔧" }, text(Some(step), &["tool_name"]).unwrap_or("?"));
            Some(short(&format!("{mark} {tool} {}", if is_command { target } else { name })))
        }
        "result" => {
            let result = event.get("result")?;
            let denied = result.get("denied_actions").and_then(Value::as_array).into_iter().flatten();
            let denied: Vec<&str> = denied.map(|one| text(Some(one), &["display_name", "action"]).unwrap_or("?")).collect();
            if result.get("status").is_some_and(|status| status == "SUCCESS") && is_set(result.get("response")) {
                return ended(true);
            }
            let why = if denied.is_empty() { String::new() } else { format!(" (denegado: {})", denied.join(", ")) };
            Some(short(&format!("✖ error{why}")))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_are_told_in_a_few_words() {
        for (event, expected) in [
            (
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"I  look\nat it"},{"type":"tool_use","name":"Read","input":{"file_path":"a.py"}}]}}"#,
                Some("💬 I look at it | 🔧 Read a.py"),
            ),
            (r#"{"type":"assistant","message":{"content":[{"type":"tool_use","input":{}}]}}"#, Some("🔧 ?")),
            (
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"mcp__studio__read","input":{"path":"game.Lamp"}}]}}"#,
                Some("🔧 read game.Lamp"),
            ),
            (r#"{"type":"item.started","item":{"type":"mcp_tool_call","tool":"run","arguments":{"code":"a\nb"}}}"#, Some("🔧 run a b")),
            (r#"{"type":"item.started","item":{"type":"command_execution"}}"#, None),
            (r#"{"type":"assistant","message":{"content":[]}}"#, None),
            (r#"{"type":"system"}"#, None),
            (r#"{"type":"result","subtype":"success","is_error":false}"#, Some("✔ fin")),
            (r#"{"type":"result","subtype":"error_max_turns"}"#, Some("✖ error")),
            (
                r#"{"event":"step_update","step_update":{"step_type":"tool","state":"ACTIVE","tool_name":"view","tool_info":{"parameters":{"Path":"C:\\x\\b.py"}}}}"#,
                Some("🔧 view b.py"),
            ),
            (
                r#"{"event":"step_update","step_update":{"step_type":"tool","state":"ERROR","tool_info":{"parameters":{"CommandLine":"ls a/b"}}}}"#,
                Some("✖ ? ls a/b"),
            ),
            (r#"{"event":"step_update","step_update":{"step_type":"tool","state":"DONE"}}"#, None),
            (r#"{"event":"result","result":{"status":"SUCCESS","response":"x"}}"#, Some("✔ fin")),
            (
                r#"{"event":"result","result":{"status":"SUCCESS","denied_actions":[{"action":"run"},{}]}}"#,
                Some("✖ error (denegado: run, ?)"),
            ),
        ] {
            assert_eq!(about(&serde_json::from_str(event).unwrap()).as_deref(), expected, "{event}");
        }
    }

    #[test]
    fn only_complete_lines_are_read() {
        let path = std::env::temp_dir().join(format!("chorastra-steps-{}", std::process::id()));
        let (done, half) = (r#"{"type":"result"}"#, r#"{"type":"result","is_error":true}"#);
        std::fs::write(&path, format!("{done}\n{half}")).unwrap();
        let mut steps = Steps::of(Some(&path));
        assert_eq!(steps.last(), Some("✔ fin"));
        std::fs::write(&path, format!("{done}\n{half}\nnot json\n")).unwrap();
        assert_eq!(steps.last(), Some("✖ error"));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(steps.last(), Some("✖ error"));
    }
}
