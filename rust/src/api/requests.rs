//! The arguments of the command that each request of the window runs. Nothing for a request that is not right.

use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use super::context::PARTS;
use crate::chats;
use crate::json;
use crate::plans;
use crate::send::files;
use crate::session::Session;
use crate::text;

const AGENT_PROVIDERS: [&str; 3] = ["agy", "claude", "codex"];
const AGENT_EFFORTS: [&str; 4] = ["", "low", "medium", "high"];
const ASK_EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];
const HISTORY_BUDGETS: [&str; 5] = ["economico", "normal", "profundo", "economic", "deep"];
const IMAGE_EXTENSIONS: [&str; 3] = [".png", ".jpg", ".webp"];
const VERDICTS: [&str; 4] = ["aceptada", "rechazada", "accepted", "rejected"];
const PROVIDER_LIMIT: usize = 6;
const GROUPED_LIMIT: usize = 8;
const IMAGE_LIMIT: usize = 4;
const FILE_LIMIT: usize = 5;
const PROMPT_LIMIT: usize = 20_000;
const QUESTION_LIMIT: usize = 4_000;
const NOTE_LIMIT: usize = 2_000;
const TASK_LIMIT: usize = 40;
const PLAN_TASK_LIMIT: usize = 64;

pub fn ask(home: &Path, asked: &Map<String, Value>) -> Option<Vec<String>> {
    let prompt = plain_text(asked.get("prompt"))?.trim_matches(text::is_space);
    if prompt.is_empty() || text::length(prompt) > PROMPT_LIMIT {
        return None;
    }
    let providers: Vec<&str> = asked.get("providers")?.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
    if providers.is_empty() || providers.len() > PROVIDER_LIMIT || !providers.iter().all(|name| is_provider(name)) {
        return None;
    }
    let mut arguments = vec!["ask".to_string(), "--json".to_string()];
    for provider in &providers {
        push_pair(&mut arguments, "-p", provider);
    }
    let data = text_or(asked.get("data"), "personal")?;
    if !plans::DATA_CLASSES.contains(&data) {
        return None;
    }
    push_pair(&mut arguments, "--data", data);
    if let Some(value) = asked.get("prefer").filter(|value| !value.is_null()) {
        let prefer = value.as_str()?;
        if !matches!(prefer, "auto" | "local" | "commercial") || providers != ["auto"] {
            return None;
        }
        push_pair(&mut arguments, "--prefer", prefer);
    }
    if json::is_set(asked.get("find")) {
        push_pair(&mut arguments, "--find", "auto");
    }
    if json::is_set(asked.get("map")) {
        arguments.push("--map".to_string());
    }
    if json::is_set(asked.get("repo")) {
        let repository = Path::new(plain_text(asked.get("repo"))?);
        if !repository.is_dir() {
            return None;
        }
        let resolved = files::real(repository)?;
        push_pair(&mut arguments, "--repo", resolved.to_str()?);
    }
    if let Some(effort) = asked.get("effort").and_then(Value::as_str) {
        if effort.contains('\0') {
            return None;
        }
        if ASK_EFFORTS.contains(&effort) {
            push_pair(&mut arguments, "--effort", effort);
        }
    }
    if json::is_set(asked.get("model")) {
        let model = asked.get("model")?.as_str()?;
        if !is_model(model) {
            return None;
        }
        push_pair(&mut arguments, "--model", model);
    }
    add_auditor(asked, &providers, &mut arguments)?;
    add_grouped(asked, &mut arguments)?;
    if matches!(asked.get("use_reserve"), Some(Value::Bool(true))) {
        arguments.push("--use-reserve".to_string());
    }
    add_session(asked, &mut arguments)?;
    add_images(home, asked, &mut arguments)?;
    let excluded_files = add_excluded(asked, &mut arguments)?;
    if !excluded_files {
        add_files(home, asked, &mut arguments)?;
    }
    push_pair(&mut arguments, "--", prompt);
    Some(arguments)
}

pub fn agent(home: &Path, asked: &Map<String, Value>) -> Option<Vec<String>> {
    let folder = plain_text(asked.get("folder"))?.trim_matches(text::is_space);
    if folder.is_empty() {
        return None;
    }
    let folder_path = Path::new(folder);
    if !folder_path.is_dir() {
        return None;
    }
    let resolved = files::real(folder_path)?;
    let resolved = resolved.to_str()?;
    let task = plain_text(asked.get("task"))?.trim_matches(text::is_space);
    if task.is_empty() || text::length(task) > PROMPT_LIMIT {
        return None;
    }
    let provider = asked.get("provider")?.as_str()?;
    let allowed = AGENT_PROVIDERS.contains(&provider)
        || Session::open(home)
            .and_then(|session| plans::providers(&session, home))
            .is_some_and(|list| list.iter().any(|item| !item.commercial && item.name == provider));
    if !allowed {
        return None;
    }
    let data = match asked.get("data") {
        None | Some(Value::Null) => "personal",
        Some(value) => value.as_str()?,
    };
    if !plans::DATA_CLASSES.contains(&data) {
        return None;
    }
    let effort = match asked.get("effort") {
        None | Some(Value::Null) => "",
        Some(value) => value.as_str()?,
    };
    if !AGENT_EFFORTS.contains(&effort) {
        return None;
    }
    let mut arguments = vec!["agent".to_string()];
    push_pair(&mut arguments, "-p", provider);
    push_pair(&mut arguments, "--data", data);
    if !effort.is_empty() {
        push_pair(&mut arguments, "--effort", effort);
    }
    arguments.push("--".to_string());
    arguments.push(resolved.to_string());
    arguments.push(task.to_string());
    Some(arguments)
}

pub fn approve_plan(asked: &Map<String, Value>) -> Option<Vec<String>> {
    let task = plain_text(asked.get("task"))?;
    if !task.starts_with("T-") || text::length(task) > PLAN_TASK_LIMIT {
        return None;
    }
    let mut arguments = vec!["approve-plan".to_string(), task.to_string()];
    if matches!(asked.get("confirmo_gasto"), Some(Value::Bool(true))) {
        arguments.push("--confirm-spend".to_string());
    }
    Some(arguments)
}

pub fn verdict(asked: &Map<String, Value>) -> Option<Vec<String>> {
    let task = plain_text(asked.get("task"))?;
    if !task.starts_with("T-") || text::length(task) > TASK_LIMIT {
        return None;
    }
    let value = asked.get("value")?.as_str()?;
    if !VERDICTS.contains(&value) {
        return None;
    }
    let mut arguments = vec!["verdict".to_string(), task.to_string(), value.to_string()];
    if json::is_set(asked.get("attempt")) {
        let attempt = plain_text(asked.get("attempt"))?;
        if !attempt.starts_with("A-") || text::length(attempt) > TASK_LIMIT {
            return None;
        }
        push_pair(&mut arguments, "--attempt", attempt);
    }
    Some(arguments)
}

pub fn cancel(asked: &Map<String, Value>) -> Option<Vec<String>> {
    let task = plain_text(asked.get("task"))?;
    if !task.starts_with("T-") || text::length(task) > TASK_LIMIT {
        return None;
    }
    Some(vec!["cancel".to_string(), task.to_string()])
}

pub fn memory(asked: &Map<String, Value>) -> Option<Vec<String>> {
    let action = asked.get("action")?.as_str()?;
    match action {
        "close" => {
            let number = asked.get("id")?.as_i64()?;
            if number < 1 {
                return None;
            }
            Some(vec!["note".to_string(), "close".to_string(), number.to_string()])
        }
        "add" => {
            let kind = text_or(asked.get("kind"), "decision")?.trim_matches(text::is_space);
            let content = plain_text(asked.get("text"))?.trim_matches(text::is_space);
            let project = text_or(asked.get("project"), "general")?.trim_matches(text::is_space);
            if !crate::memory::KINDS.contains(&kind) || !chats::is_name(project) {
                return None;
            }
            if content.is_empty() || text::length(content) > NOTE_LIMIT {
                return None;
            }
            Some(vec![
                "note".to_string(),
                "add".to_string(),
                "--project".to_string(),
                project.to_string(),
                kind.to_string(),
                "--".to_string(),
                content.to_string(),
            ])
        }
        "accept" | "reject" => {
            let number = asked.get("id")?.as_i64()?;
            Some(vec!["memory".to_string(), action.to_string(), number.to_string()])
        }
        _ => None,
    }
}

fn add_auditor(asked: &Map<String, Value>, providers: &[&str], arguments: &mut Vec<String>) -> Option<()> {
    let auditor = optional_text(asked.get("auditor"))?;
    let auditor_model = optional_text(asked.get("auditor_model"))?;
    if let Some(name) = auditor {
        if !is_provider(name) || name == "auto" || providers.len() != 1 || providers[0] == "auto" {
            return None;
        }
        push_pair(arguments, "--auditor", name);
    }
    if let Some(model) = auditor_model {
        if auditor.is_none() || !is_model(model) {
            return None;
        }
        push_pair(arguments, "--auditor-model", model);
    }
    Some(())
}

fn add_grouped(asked: &Map<String, Value>, arguments: &mut Vec<String>) -> Option<()> {
    let Some(value) = asked.get("y").filter(|value| !value.is_null()) else {
        return Some(());
    };
    let questions = value.as_array()?;
    if questions.len() > GROUPED_LIMIT {
        return None;
    }
    for item in questions {
        let question = plain_text(Some(item))?.trim_matches(text::is_space);
        if question.is_empty() || text::length(question) > QUESTION_LIMIT {
            return None;
        }
        arguments.push(format!("--and={question}"));
    }
    Some(())
}

fn add_session(asked: &Map<String, Value>, arguments: &mut Vec<String>) -> Option<()> {
    if !json::is_set(asked.get("session")) {
        return Some(());
    }
    let session = plain_text(asked.get("session"))?;
    let project = text_or(asked.get("project"), "general")?;
    if !chats::is_name(session) || !chats::is_name(project) {
        return None;
    }
    push_pair(arguments, "--project", project);
    push_pair(arguments, "--session", session);
    if json::is_set(asked.get("memory")) {
        push_pair(arguments, "--memory", project);
    }
    if let Some(budget) = asked.get("presupuesto").and_then(Value::as_str) {
        if budget.contains('\0') {
            return None;
        }
        if HISTORY_BUDGETS.contains(&budget) {
            push_pair(arguments, "--history-budget", budget);
        }
    }
    Some(())
}

fn add_images(home: &Path, asked: &Map<String, Value>, arguments: &mut Vec<String>) -> Option<()> {
    if !json::is_set(asked.get("images")) {
        return Some(());
    }
    let images = asked.get("images")?.as_array()?;
    if images.len() > IMAGE_LIMIT {
        return None;
    }
    let folder = home.join("adjuntos");
    for item in images {
        let hash = item.as_str()?;
        if !is_hash(hash) {
            return None;
        }
        let path =
            IMAGE_EXTENSIONS.iter().map(|extension| folder.join(format!("{hash}{extension}"))).find(|candidate| candidate.is_file())?;
        push_pair(arguments, "--image", path.to_str()?);
    }
    Some(())
}

fn add_excluded(asked: &Map<String, Value>, arguments: &mut Vec<String>) -> Option<bool> {
    let Some(value) = asked.get("exclude").filter(|value| !value.is_null()) else {
        return Some(false);
    };
    let parts = value.as_array()?;
    let mut seen = Vec::new();
    for item in parts {
        let part = item.as_str()?;
        if !PARTS.contains(&part) {
            return None;
        }
        if !seen.contains(&part) {
            seen.push(part);
            push_pair(arguments, "--exclude", part);
        }
    }
    Some(seen.contains(&"files"))
}

fn add_files(home: &Path, asked: &Map<String, Value>, arguments: &mut Vec<String>) -> Option<()> {
    if !json::is_set(asked.get("files")) {
        return Some(());
    }
    let files = asked.get("files")?.as_array()?;
    if files.len() > FILE_LIMIT {
        return None;
    }
    let mut seen = Vec::new();
    for item in files {
        let hash = item.as_str()?;
        if seen.contains(&hash) {
            continue;
        }
        seen.push(hash);
        let path = attachment_path(home, hash)?;
        push_pair(arguments, "-f", &path);
    }
    Some(())
}

pub fn attachment_path(home: &Path, hash: &str) -> Option<String> {
    if !is_hash(hash) {
        return None;
    }
    let folder = home.join("adjuntos").join(hash);
    if !folder.is_dir() {
        return None;
    }
    let mut entries = fs::read_dir(&folder).ok()?;
    let first = entries.next()?.ok()?.path();
    if entries.next().is_some() || !first.is_file() {
        return None;
    }
    Some(first.to_str()?.to_string())
}

fn plain_text(value: Option<&Value>) -> Option<&str> {
    let content = value?.as_str()?;
    (!content.contains('\0')).then_some(content)
}

fn text_or<'a>(value: Option<&'a Value>, fallback: &'a str) -> Option<&'a str> {
    match value {
        None | Some(Value::Null) => Some(fallback),
        Some(Value::String(content)) if content.contains('\0') => None,
        Some(Value::String(content)) if content.is_empty() => Some(fallback),
        Some(Value::String(content)) => Some(content.as_str()),
        Some(_) => None,
    }
}

fn optional_text(value: Option<&Value>) -> Option<Option<&str>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(content)) if content.is_empty() => Some(None),
        Some(Value::String(content)) if content.contains('\0') => None,
        Some(Value::String(content)) => Some(Some(content.as_str())),
        Some(_) => None,
    }
}

fn push_pair(arguments: &mut Vec<String>, flag: &str, value: &str) {
    arguments.push(flag.to_string());
    arguments.push(value.to_string());
}

fn is_provider(name: &str) -> bool {
    !name.is_empty() && name.len() <= 20 && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn is_model(name: &str) -> bool {
    let bytes = name.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    bytes.len() <= 60
        && first.is_ascii_alphanumeric()
        && bytes[1..].iter().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-'))
}

fn is_hash(value: &str) -> bool {
    value.len() == 16 && value.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}
