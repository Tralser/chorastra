//! What would go along with a question, how much it takes and what it would cost, before it is sent.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::requests::attachment_path_checked;
use super::{ApiAnswer, ApiErr};
use crate::chats::is_name;
use crate::commands::usage::estimate;
use crate::config;
use crate::json::is_set;
use crate::messages::Texts;
use crate::outcome::{Stop, py_repr_str};
use crate::plan::roles::Roles;
use crate::plans::{self, DATA_CLASSES, Provider};
use crate::send::history::{Budget, history};
use crate::send::project::{knowledge_checked, memory, notes_budget};
use crate::send::route::{Wish, route_checked};
use crate::server::http::Response;
use crate::session::Session;
use crate::text::{is_space, length};

/// What can be left out of a question.
pub const PARTS: [&str; 5] = ["instructions", "memory", "knowledge", "history", "files"];
const PROVIDERS_MAX: usize = 8;
const FILES_MAX: usize = 5;
const IMAGES_MAX: i64 = 4;
const TOKENS_PER_IMAGE: i64 = 1_600;

struct Asked<'a> {
    project: &'a str,
    chat: Option<&'a str>,
    prompt: &'a str,
    mode: &'a str,
    budget_raw: Option<&'a str>,
    providers: Vec<&'a str>,
    images: i64,
    left_out: BTreeSet<&'a str>,
    files: Vec<&'a str>,
}

impl<'a> Asked<'a> {
    /// Validate request fields in Python `_post_context` order; defer when prompt contains a `@` mention.
    fn read(body: &'a Map<String, Value>, texts: &Texts) -> ApiAnswer<Self> {
        static MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|\W)@(diff|staged|file|map)").expect("a fixed pattern"));
        let project = match body.get("project").and_then(Value::as_str) {
            Some(p) if is_name(p) => p,
            _ => return Err(ApiErr::bad(texts, "err_context_request", &[])),
        };
        let chat = match body.get("session") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if is_name(s) => Some(s.as_str()),
            _ => return Err(ApiErr::bad(texts, "err_context_request", &[])),
        };
        let Some(prompt) = body.get("prompt").map_or(Some(""), Value::as_str) else {
            return Err(ApiErr::bad(texts, "err_context_request", &[]));
        };
        let Some(mode) =
            body.get("mode").and_then(Value::as_str).filter(|m| matches!(*m, "chat" | "council" | "audit" | "plan" | "agente"))
        else {
            return Err(ApiErr::bad(texts, "err_context_request", &[]));
        };
        let budget_raw = match body.get("budget") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.as_str()),
            _ => return Err(ApiErr::bad(texts, "err_budget", &[])),
        };
        let providers = match body.get("providers") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) if items.len() <= PROVIDERS_MAX => {
                let Some(names) = items.iter().map(Value::as_str).collect::<Option<Vec<_>>>() else {
                    return Err(ApiErr::bad(texts, "err_providers", &[]));
                };
                names
            }
            _ => return Err(ApiErr::bad(texts, "err_providers", &[])),
        };
        let images = match body.get("images") {
            None => 0,
            Some(v) => match v.as_i64().filter(|n| (0..=IMAGES_MAX).contains(n)) {
                Some(n) => n,
                None => return Err(ApiErr::bad(texts, "err_images_request", &[])),
            },
        };
        let left_out = match body.get("exclude") {
            other if !is_set(other) => BTreeSet::new(),
            Some(Value::Array(items)) => {
                let mut set = BTreeSet::new();
                for item in items {
                    let Some(part) = item.as_str().filter(|p| PARTS.contains(p)) else {
                        return Err(ApiErr::bad(texts, "err_exclude", &[]));
                    };
                    set.insert(part);
                }
                set
            }
            _ => return Err(ApiErr::bad(texts, "err_exclude", &[])),
        };
        let files = match body.get("files") {
            other if !is_set(other) => Vec::new(),
            Some(Value::Array(items)) if items.len() <= FILES_MAX => {
                let Some(hashes) = items.iter().map(Value::as_str).collect::<Option<Vec<_>>>() else {
                    return Err(ApiErr::bad(texts, "err_files", &[]));
                };
                hashes
            }
            _ => return Err(ApiErr::bad(texts, "err_files", &[])),
        };
        match body.get("repo") {
            None | Some(Value::Null) => {}
            Some(Value::String(s)) if s.is_empty() => {}
            Some(Value::String(_)) => {}
            _ => return Err(ApiErr::bad(texts, "err_repo", &[])),
        }
        if MENTION.is_match(prompt) {
            return Err(ApiErr::Defer);
        }
        Ok(Asked { project, chat, prompt, mode, budget_raw, providers, images, left_out, files })
    }
}

pub fn context(home: &Path, body: &[u8]) -> Option<Response> {
    super::to_response(context_inner(home, body))
}

fn context_inner(home: &Path, body: &[u8]) -> ApiAnswer<Value> {
    let body: Map<String, Value> = serde_json::from_slice(body).ok().ok_or(ApiErr::Defer)?;
    let texts = Texts::of(config::language(home));
    let asked = Asked::read(&body, texts)?;
    let session = super::open_session(home)?;
    let Asked { project, prompt, mode, .. } = asked;
    let is_out = |part: &str| asked.left_out.contains(part);
    let remembered = |left_out: &[&str]| memory(&session, home, project, prompt, left_out);
    let instructions = length(&remembered(&["memory"]).ok_or(ApiErr::Defer)?);
    let about = length(&remembered(&["instructions"]).ok_or(ApiErr::Defer)?);
    let left_out: Vec<&str> = asked.left_out.iter().copied().collect();
    let own = remembered(&left_out).ok_or(ApiErr::Defer)?;

    let told = match asked.chat.filter(|_| mode != "agente" && !is_out("history")) {
        Some(chat) => {
            let budget = match asked.budget_raw.filter(|b| !b.is_empty()) {
                Some(name) => match Budget::exact(name) {
                    Some(budget) => budget,
                    None => {
                        let shown = py_repr_str(name);
                        return Err(ApiErr::bad(session.texts, "err_budget_unknown", &[("value", &shown)]));
                    }
                },
                None => Budget::chosen(None, &session).ok_or(ApiErr::Defer)?,
            };
            history(&session, project, chat, prompt, budget, &own).ok_or(ApiErr::Defer)?.preview()
        }
        None => {
            let layers = if own.is_empty() { json!({}) } else { json!({"memoria": length(&own)}) };
            json!({"layers": layers, "literal": [], "retrieved": [], "folded": 0, "is_new": false, "compaction": null})
        }
    };
    let mut layers = told["layers"].as_object().ok_or(ApiErr::Defer)?.clone();
    let turns: usize = layers.iter().filter(|(name, _)| *name != "memoria").filter_map(|(_, size)| size.as_u64()).sum::<u64>() as usize;
    let mut attached = 0;
    let mut active_files: Vec<String> = Vec::new();
    if !is_out("files") {
        let mut seen = BTreeSet::new();
        for &hash in &asked.files {
            if !seen.insert(hash) {
                continue;
            }
            let path = attachment_path_checked(home, hash, session.texts)?;
            if let Some(name) = Path::new(&path).file_name().and_then(|n| n.to_str()) {
                active_files.push(name.to_owned());
            }
            attached += std::fs::metadata(&path).map_or(0, |file| file.len() as usize);
        }
    }
    let mut known = 0;
    if matches!(mode, "chat" | "council" | "audit") {
        known = length(&knowledge_checked(&session, home, project, prompt, &active_files).map_err(ApiErr::from_stop)?.text);
        if known > 0 && !is_out("knowledge") {
            layers.insert("conocimiento".into(), known.into());
        }
    }

    let own = length(prompt);
    let sizes = [("instructions", instructions), ("memory", about), ("knowledge", known), ("history", turns), ("files", attached)];
    let around: usize = sizes.iter().filter(|(part, _)| !is_out(part)).map(|(_, size)| size).sum();
    let show = |(part, size): (&str, usize), can_go: bool| json!({"key": part, "chars": size, "tokens": size / 4, "excluded": is_out(part), "removable": can_go});
    let mut breakdown = sizes.map(|size| show(size, true)).to_vec();
    breakdown.push(show(("prompt", own), false));

    let one_of = |name: &str, known: &[&'static str]| known.iter().copied().find(|one| body.get(name).is_some_and(|value| value == one));
    let wish = Wish {
        work: if mode == "council" { "council" } else { "ask" },
        data: one_of("data", &DATA_CLASSES).unwrap_or("personal"),
        prefer: one_of("prefer", &["auto", "local", "commercial"]).unwrap_or("auto"),
        length: own + around,
        has_images: asked.images > 0,
    };
    let providers = plans::providers_checked(&session, home).map_err(ApiErr::from_stop)?;
    // Nobody can answer: the window says why, and shows the sizes all the same.
    let (chosen, reasons) = match route_checked(&session, home, &providers, &wish) {
        Ok(route) => (Some(route.name), route.reasons),
        Err(Stop::Refuse(why)) => (None, vec![why]),
        Err(Stop::Defer) => return Err(ApiErr::Defer),
    };
    let mut estimates = Vec::new();
    for provider in targets(home, &asked, &providers, chosen.as_deref()).ok_or(ApiErr::Defer)? {
        estimates.push(cost(&session, provider, wish.length, asked.images * TOKENS_PER_IMAGE).ok_or(ApiErr::Defer)?);
    }
    let hint = hint(prompt, mode, attached, estimates.iter().any(|row| row["commercial"] == true));
    Ok(json!({
        "capas": layers, "chars": around, "prompt_chars": own, "estimates": estimates,
        "routing": {"ok": chosen.is_some(), "chosen": Vec::from_iter(chosen), "reasons": reasons},
        "savings_hint": hint, "memory_budget": notes_budget(home, project).ok_or(ApiErr::Defer)?,
        "layer_turns": {"literal": told["literal"], "retrieved": told["retrieved"]},
        "breakdown": breakdown, "mentions": [], "excluded": left_out, "turnos_plegados": told["folded"],
        "plegado_estimado": told["is_new"], "compaction": told["compaction"],
    }))
}

/// The providers that would answer: the chosen ones, or the usual one of the mode.
fn targets<'a>(home: &Path, asked: &Asked, known: &'a [Provider], routed: Option<&str>) -> Option<Vec<&'a Provider>> {
    let named = |name: &str| known.iter().find(|provider| provider.name == name);
    let mut out: Vec<&Provider> = Vec::new();
    for provider in asked.providers.iter().filter_map(|name| named(name)) {
        if !out.iter().any(|one| one.name == provider.name) {
            out.push(provider);
        }
    }
    if out.is_empty() && asked.mode == "plan" {
        out.extend(Roles::of(home, asked.project)?.chain.first().and_then(|name| named(name)));
    } else if out.is_empty() && asked.mode == "chat" {
        out.extend(routed.and_then(named));
    }
    Some(out)
}

fn cost(session: &Session, provider: &Provider, chars: usize, images: i64) -> Option<Value> {
    let mut row = estimate(&session.db, provider, chars)?;
    if let Some(most) = provider.max_chars.filter(|&most| chars as i64 > most) {
        row["max_chars"] = most.into();
    }
    for part in ["prompt", "total"] {
        if let Some(tokens) = row[part].as_i64() {
            row[part] = (tokens + images).into();
        }
    }
    Some(row)
}

/// How to spend less, from the length of the question alone.
fn hint(prompt: &str, mode: &str, attached: usize, spends: bool) -> Value {
    let blocks = prompt.matches("```").count() / 2;
    let size = length(prompt.trim_matches(is_space)) + attached;
    if mode == "chat" && spends && size < 180 && blocks == 0 && attached == 0 {
        return json!({"level": "light", "suggest_local": true, "suggest_budget": "economic", "reason": "short_simple"});
    }
    if size >= 4_000 || blocks >= 2 {
        return json!({"level": "heavy", "suggest_local": false, "suggest_budget": "deep", "reason": "heavy_context"});
    }
    json!({"level": "normal", "suggest_local": false, "suggest_budget": null, "reason": "balanced"})
}
