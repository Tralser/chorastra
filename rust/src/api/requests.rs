//! The arguments of the command that each request of the window runs, and why it is refused.

use std::fs;
use std::path::Path;

use serde_json::{Map, Value};

use super::context::PARTS;
use super::{ApiAnswer, ApiErr, open_session};
use crate::chats;
use crate::config;
use crate::connections;
use crate::json;
use crate::messages::Texts;
use crate::outcome::{OrUnexpected, py_text};
use crate::plans;
use crate::send::files;
use crate::text;

pub const AGENT_PROVIDERS: [&str; 3] = ["agy", "claude", "codex"];
const AGENT_EFFORTS: [&str; 4] = ["", "low", "medium", "high"];
const ASK_EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];
const HISTORY_BUDGETS: [&str; 5] = ["economico", "normal", "profundo", "economic", "deep"];
const IMAGE_EXTENSIONS: [&str; 3] = [".png", ".jpg", ".webp"];
const VERDICTS: [&str; 4] = ["aceptada", "rechazada", "accepted", "rejected"];
const PROVIDER_LIMIT: usize = 6;
const GROUPED_LIMIT: usize = 8;
const IMAGE_LIMIT: usize = 4;
const FILE_LIMIT: usize = 5;
/// The most characters of a message. It travels on a command line.
pub const PROMPT_LIMIT: usize = 20_000;
const QUESTION_LIMIT: usize = 4_000;
const NOTE_LIMIT: usize = 2_000;
const TASK_LIMIT: usize = 40;
const PLAN_TASK_LIMIT: usize = 64;

pub fn ask(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Vec<String>> {
    let texts = Texts::of(config::language(home));
    let prompt = py_text(asked.get("prompt"));
    let prompt = prompt.trim_matches(text::is_space);
    if prompt.is_empty() {
        return Err(ApiErr::bad(texts, "ui_err_prompt_empty", &[]));
    }
    if text::length(prompt) > PROMPT_LIMIT {
        return Err(ApiErr::bad(texts, "ui_err_prompt_too_long", &[("max", "20,000")]));
    }
    let Some(providers) =
        asked.get("providers").and_then(Value::as_array).and_then(|arr| arr.iter().map(Value::as_str).collect::<Option<Vec<_>>>())
    else {
        return Err(ApiErr::bad(texts, "err_providers", &[]));
    };
    if providers.is_empty() || providers.len() > PROVIDER_LIMIT || !providers.iter().all(|name| is_provider(name)) {
        return Err(ApiErr::bad(texts, "err_providers", &[]));
    }
    let project = asked.get("project").and_then(Value::as_str).unwrap_or("general");
    let mut arguments = vec!["ask".to_string(), "--json".to_string()];
    for provider in &providers {
        push_pair(&mut arguments, "-p", provider);
    }
    let data = match asked.get("data") {
        other if !json::is_set(other) => "personal",
        Some(Value::String(s)) if !s.contains('\0') && plans::DATA_CLASSES.contains(&s.as_str()) => s.as_str(),
        _ => return Err(ApiErr::bad(texts, "err_data_class", &[])),
    };
    push_pair(&mut arguments, "--data", data);
    if let Some(value) = asked.get("prefer").filter(|value| !value.is_null()) {
        let Some(prefer) = value.as_str().filter(|p| matches!(*p, "auto" | "local" | "commercial") && providers == ["auto"]) else {
            return Err(ApiErr::bad(texts, "err_prefer", &[]));
        };
        push_pair(&mut arguments, "--prefer", prefer);
    }
    if json::is_set(asked.get("find")) {
        push_pair(&mut arguments, "--find", "auto");
    }
    if json::is_set(asked.get("map")) {
        arguments.push("--map".to_string());
    }
    if json::is_set(asked.get("repo")) {
        let Some(repo_s) = asked.get("repo").and_then(Value::as_str).filter(|s| !s.contains('\0')) else {
            return Err(ApiErr::bad(texts, "err_repo", &[]));
        };
        let repository = Path::new(repo_s);
        if !repository.is_dir() {
            return Err(ApiErr::bad(texts, "err_repo", &[]));
        }
        let resolved = files::real(repository).or_unexpected()?;
        push_pair(&mut arguments, "--repo", resolved.to_str().or_unexpected()?);
    }
    if let Some(effort) = asked.get("effort").and_then(Value::as_str)
        && ASK_EFFORTS.contains(&effort)
    {
        push_pair(&mut arguments, "--effort", effort);
    }
    if json::is_set(asked.get("model")) {
        let Some(model) = asked.get("model").and_then(Value::as_str).filter(|m| is_model(m)) else {
            return Err(ApiErr::bad(texts, "err_model", &[]));
        };
        push_pair(&mut arguments, "--model", model);
    }
    for name in asked.get("connections").and_then(Value::as_array).into_iter().flatten() {
        // The ones of the project are the only names that mean a program here.
        let known = name.as_str().filter(|name| connections::list(home, project).is_ok_and(|own| own.iter().any(|one| one.name == *name)));
        let fields = [("name", name.as_str().unwrap_or_default()), ("project", project)];
        let name = known.ok_or_else(|| ApiErr::bad(texts, "connection_err_unknown", &fields))?;
        push_pair(&mut arguments, "--tool", name);
    }
    add_auditor(asked, &providers, &mut arguments, texts)?;
    add_grouped(asked, &mut arguments, texts)?;
    if matches!(asked.get("use_reserve"), Some(Value::Bool(true))) {
        arguments.push("--use-reserve".to_string());
    }
    add_session(asked, &mut arguments, texts)?;
    add_images(home, asked, &mut arguments, texts)?;
    let excluded_files = add_excluded(asked, &mut arguments, texts)?;
    if !excluded_files {
        add_files(home, asked, &mut arguments, texts)?;
    }
    if prompt.contains('\0') {
        // No program can be given one, and Python says it in the words of each system.
        let why = if cfg!(windows) { "embedded null character" } else { "embedded null byte" };
        return Err(ApiErr::Http(400, why.to_owned()));
    }
    push_pair(&mut arguments, "--", prompt);
    Ok(arguments)
}

pub fn agent(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Vec<String>> {
    let texts = Texts::of(config::language(home));
    let Some(folder) =
        asked.get("folder").and_then(Value::as_str).map(|s| s.trim_matches(text::is_space)).filter(|s| !s.is_empty() && !s.contains('\0'))
    else {
        return Err(ApiErr::bad(texts, "err_folder_invalid", &[]));
    };
    let folder_path = Path::new(folder);
    if !folder_path.is_dir() {
        return Err(ApiErr::bad(texts, "err_folder_missing", &[]));
    }
    let resolved = files::real(folder_path).or_unexpected()?;
    let resolved = resolved.to_str().or_unexpected()?;
    let Some(task) = asked
        .get("task")
        .and_then(Value::as_str)
        .map(|s| s.trim_matches(text::is_space))
        .filter(|s| !s.is_empty() && text::length(s) <= PROMPT_LIMIT && !s.contains('\0'))
    else {
        return Err(ApiErr::bad(texts, "err_task_text", &[]));
    };
    let provider = asked.get("provider").and_then(Value::as_str).unwrap_or("");
    let is_local = || -> ApiAnswer<bool> {
        let known = plans::providers_checked(&open_session(home)?, home)?;
        Ok(known.iter().any(|item| !item.commercial && item.name == provider))
    };
    if provider.is_empty() || !AGENT_PROVIDERS.contains(&provider) && !is_local()? {
        return Err(ApiErr::bad(texts, "err_agent_provider", &[]));
    }
    let data = match asked.get("data") {
        None | Some(Value::Null) => "personal",
        Some(Value::String(s)) if plans::DATA_CLASSES.contains(&s.as_str()) => s.as_str(),
        _ => return Err(ApiErr::bad(texts, "err_data_class", &[])),
    };
    let effort = match asked.get("effort") {
        None | Some(Value::Null) => "",
        Some(Value::String(s)) if AGENT_EFFORTS.contains(&s.as_str()) => s.as_str(),
        _ => return Err(ApiErr::bad(texts, "err_effort_choice", &[])),
    };
    let mut arguments = vec!["agent".to_string()];
    push_pair(&mut arguments, "-p", provider);
    push_pair(&mut arguments, "--data", data);
    if !effort.is_empty() {
        push_pair(&mut arguments, "--effort", effort);
    }
    arguments.push("--".to_string());
    arguments.push(resolved.to_string());
    arguments.push(task.to_string());
    Ok(arguments)
}

pub fn approve_plan(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Vec<String>> {
    let texts = Texts::of(config::language(home));
    let Some(task) = asked
        .get("task")
        .and_then(Value::as_str)
        .filter(|t| !t.contains('\0') && t.starts_with("T-") && text::length(t) <= PLAN_TASK_LIMIT)
    else {
        return Err(ApiErr::bad(texts, "err_task", &[]));
    };
    let mut arguments = vec!["approve-plan".to_string(), task.to_string()];
    for number in asked.get("without").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64) {
        push_pair(&mut arguments, "--without-check", &number.to_string());
    }
    if matches!(asked.get("confirmo_gasto"), Some(Value::Bool(true))) {
        arguments.push("--confirm-spend".to_string());
    }
    Ok(arguments)
}

pub fn verdict(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Vec<String>> {
    let texts = Texts::of(config::language(home));
    let Some(task) =
        asked.get("task").and_then(Value::as_str).filter(|t| !t.contains('\0') && t.starts_with("T-") && text::length(t) <= TASK_LIMIT)
    else {
        return Err(ApiErr::bad(texts, "err_task", &[]));
    };
    let Some(value) = asked.get("value").and_then(Value::as_str).filter(|v| VERDICTS.contains(v)) else {
        return Err(ApiErr::bad(texts, "err_verdict", &[]));
    };
    let mut arguments = vec!["verdict".to_string(), task.to_string(), value.to_string()];
    if json::is_set(asked.get("attempt")) {
        let Some(attempt) = asked
            .get("attempt")
            .and_then(Value::as_str)
            .filter(|a| !a.contains('\0') && a.starts_with("A-") && text::length(a) <= TASK_LIMIT)
        else {
            return Err(ApiErr::bad(texts, "err_attempt", &[]));
        };
        push_pair(&mut arguments, "--attempt", attempt);
    }
    Ok(arguments)
}

pub fn cancel(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Vec<String>> {
    let texts = Texts::of(config::language(home));
    let Some(task) =
        asked.get("task").and_then(Value::as_str).filter(|t| !t.contains('\0') && t.starts_with("T-") && text::length(t) <= TASK_LIMIT)
    else {
        return Err(ApiErr::bad(texts, "err_task", &[]));
    };
    Ok(vec!["cancel".to_string(), task.to_string()])
}

pub fn memory(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Vec<String>> {
    let texts = Texts::of(config::language(home));
    match asked.get("action").and_then(Value::as_str) {
        Some("close") => {
            let Some(number) = asked.get("id").and_then(Value::as_i64).filter(|&n| n >= 1) else {
                return Err(ApiErr::bad(texts, "err_note_id", &[]));
            };
            Ok(vec!["note".to_string(), "close".to_string(), number.to_string()])
        }
        Some("add") => {
            let word = |name: &str, usual: &str| {
                let given = py_text(asked.get(name));
                if given.is_empty() { usual.to_owned() } else { given.trim_matches(text::is_space).to_owned() }
            };
            let (kind, content, project) = (word("kind", "decision"), word("text", ""), word("project", "general"));
            if !crate::memory::KINDS.contains(&kind.as_str()) {
                return Err(ApiErr::bad(texts, "err_note_kind", &[]));
            }
            if content.contains('\0') {
                return Err(ApiErr::bad(texts, "err_prompt_null", &[]));
            }
            if content.is_empty() || text::length(&content) > NOTE_LIMIT {
                return Err(ApiErr::bad(texts, "err_note_size", &[]));
            }
            if !chats::is_name(&project) {
                return Err(ApiErr::bad(texts, "err_project_invalid", &[]));
            }
            Ok(vec!["note".to_string(), "add".to_string(), "--project".to_string(), project, kind, "--".to_string(), content])
        }
        Some(action @ ("accept" | "reject")) => {
            let Some(number) = asked.get("id").and_then(Value::as_i64) else {
                return Err(ApiErr::bad(texts, "err_proposal", &[]));
            };
            Ok(vec!["memory".to_string(), action.to_string(), number.to_string()])
        }
        _ => Err(ApiErr::bad(texts, "err_proposal", &[])),
    }
}

fn add_auditor(asked: &Map<String, Value>, providers: &[&str], arguments: &mut Vec<String>, texts: &Texts) -> ApiAnswer<()> {
    let auditor = match asked.get("auditor") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) if is_provider(s) && s != "auto" && providers.len() == 1 && providers[0] != "auto" => Some(s.as_str()),
        Some(_) => return Err(ApiErr::bad(texts, "err_audit_pair", &[])),
    };
    if let Some(name) = auditor {
        push_pair(arguments, "--auditor", name);
    }
    let auditor_model = match asked.get("auditor_model") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) if auditor.is_some() && is_model(s) => Some(s.as_str()),
        Some(_) => return Err(ApiErr::bad(texts, "err_audit_model", &[])),
    };
    if let Some(model) = auditor_model {
        push_pair(arguments, "--auditor-model", model);
    }
    Ok(())
}

fn add_grouped(asked: &Map<String, Value>, arguments: &mut Vec<String>, texts: &Texts) -> ApiAnswer<()> {
    let raw = asked.get("y");
    if !json::is_set(raw) {
        return Ok(());
    }
    let Some(questions) = raw.and_then(Value::as_array) else {
        return Err(ApiErr::bad(texts, "err_grouped", &[]));
    };
    if questions.len() > GROUPED_LIMIT {
        return Err(ApiErr::bad(texts, "err_grouped", &[]));
    }
    for item in questions {
        let Some(question) = item.as_str().filter(|s| !s.contains('\0')).map(|s| s.trim_matches(text::is_space)) else {
            return Err(ApiErr::bad(texts, "err_grouped", &[]));
        };
        if question.is_empty() || text::length(question) > QUESTION_LIMIT {
            return Err(ApiErr::bad(texts, "err_grouped", &[]));
        }
        arguments.push(format!("--and={question}"));
    }
    Ok(())
}

fn add_session(asked: &Map<String, Value>, arguments: &mut Vec<String>, texts: &Texts) -> ApiAnswer<()> {
    if !json::is_set(asked.get("session")) {
        return Ok(());
    }
    let session = asked.get("session").and_then(Value::as_str);
    let project = match asked.get("project") {
        other if !json::is_set(other) => Some("general"),
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    };
    let (Some(session), Some(project)) = (session, project) else {
        return Err(ApiErr::bad(texts, "err_project_session", &[]));
    };
    if !chats::is_name(session) || !chats::is_name(project) {
        return Err(ApiErr::bad(texts, "err_project_session", &[]));
    }
    push_pair(arguments, "--project", project);
    push_pair(arguments, "--session", session);
    if json::is_set(asked.get("memory")) {
        push_pair(arguments, "--memory", project);
    }
    if let Some(budget) = asked.get("presupuesto").and_then(Value::as_str)
        && HISTORY_BUDGETS.contains(&budget)
    {
        push_pair(arguments, "--history-budget", budget);
    }
    Ok(())
}

fn add_images(home: &Path, asked: &Map<String, Value>, arguments: &mut Vec<String>, texts: &Texts) -> ApiAnswer<()> {
    if !json::is_set(asked.get("images")) {
        return Ok(());
    }
    let Some(images) = asked.get("images").and_then(Value::as_array) else {
        return Err(ApiErr::bad(texts, "err_images", &[("limit", &IMAGE_LIMIT.to_string())]));
    };
    if images.len() > IMAGE_LIMIT || !images.iter().all(|item| item.as_str().is_some_and(is_hash)) {
        return Err(ApiErr::bad(texts, "err_images", &[("limit", &IMAGE_LIMIT.to_string())]));
    }
    let folder = home.join("adjuntos");
    for item in images {
        let hash = item.as_str().unwrap_or_default();
        let Some(path) =
            IMAGE_EXTENSIONS.iter().map(|extension| folder.join(format!("{hash}{extension}"))).find(|candidate| candidate.is_file())
        else {
            return Err(ApiErr::bad(texts, "err_image_missing", &[("id", hash)]));
        };
        push_pair(arguments, "--image", path.to_str().or_unexpected()?);
    }
    Ok(())
}

fn add_excluded(asked: &Map<String, Value>, arguments: &mut Vec<String>, texts: &Texts) -> ApiAnswer<bool> {
    let Some(value) = asked.get("exclude").filter(|value| !value.is_null()) else {
        return Ok(false);
    };
    let Some(parts) = value.as_array() else {
        return Err(ApiErr::bad(texts, "err_exclude", &[]));
    };
    let mut seen = Vec::new();
    for item in parts {
        let Some(part) = item.as_str().filter(|p| PARTS.contains(p)) else {
            return Err(ApiErr::bad(texts, "err_exclude", &[]));
        };
        if !seen.contains(&part) {
            seen.push(part);
            push_pair(arguments, "--exclude", part);
        }
    }
    Ok(seen.contains(&"files"))
}

fn add_files(home: &Path, asked: &Map<String, Value>, arguments: &mut Vec<String>, texts: &Texts) -> ApiAnswer<()> {
    if !json::is_set(asked.get("files")) {
        return Ok(());
    }
    let Some(files) = asked.get("files").and_then(Value::as_array) else {
        return Err(ApiErr::bad(texts, "err_attach_list", &[]));
    };
    if files.len() > FILE_LIMIT {
        return Err(ApiErr::bad(texts, "err_attach_count", &[("limit", &FILE_LIMIT.to_string())]));
    }
    let mut seen = Vec::new();
    for item in files {
        let Some(hash) = item.as_str() else {
            return Err(ApiErr::bad(texts, "err_attach_id", &[]));
        };
        if seen.contains(&hash) {
            continue;
        }
        seen.push(hash);
        let path = attachment_path_checked(home, hash, texts)?;
        push_pair(arguments, "-f", &path);
    }
    Ok(())
}

pub fn attachment_path_checked(home: &Path, hash: &str, texts: &Texts) -> ApiAnswer<String> {
    if !is_hash(hash) {
        return Err(ApiErr::bad(texts, "err_attach_id", &[]));
    }
    let folder = home.join("adjuntos").join(hash);
    if !folder.is_dir() {
        return Err(ApiErr::not_found(texts, "err_attach_missing", &[("id", hash)]));
    }
    let mut entries = fs::read_dir(&folder).map_err(|e| ApiErr::unexpected(texts, e))?;
    let Some(first) = entries.next().transpose().map_err(|e| ApiErr::unexpected(texts, e))? else {
        return Err(ApiErr::not_found(texts, "err_attach_ambiguous", &[("id", hash)]));
    };
    if entries.next().is_some() || !first.path().is_file() {
        return Err(ApiErr::not_found(texts, "err_attach_ambiguous", &[("id", hash)]));
    }
    Ok(first.path().to_str().or_unexpected()?.to_string())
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
