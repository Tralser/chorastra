//! What would go along with a question, how much it takes and what it would cost, before it is sent.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use super::requests::attachment_path;
use crate::chats::is_name;
use crate::commands::usage::estimate;
use crate::json::is_set;
use crate::plan::roles::Roles;
use crate::plans::{self, DATA_CLASSES, Provider};
use crate::send::history::{Budget, history};
use crate::send::project::{knowledge, memory, notes_budget};
use crate::send::route::{Wish, route};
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
    budget: Option<Budget>,
    providers: Vec<&'a str>,
    images: i64,
    left_out: BTreeSet<&'a str>,
    files: BTreeSet<&'a str>,
}

/// Some texts, or none when the field is not set.
fn texts(value: Option<&Value>, most: usize) -> Option<Vec<&str>> {
    let Some(value) = value.filter(|value| is_set(Some(value))) else { return Some(Vec::new()) };
    value.as_array().filter(|items| items.len() <= most)?.iter().map(Value::as_str).collect()
}

impl<'a> Asked<'a> {
    /// Nothing for a question that names files or changes with a mention: the engine reads those.
    fn read(body: &'a Map<String, Value>) -> Option<Self> {
        static MENTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(^|\W)@(diff|staged|file|map)").expect("a fixed pattern"));
        let given = |name: &str| body.get(name).filter(|value| !value.is_null());
        let asked = Asked {
            project: body.get("project")?.as_str()?,
            chat: given("session").map_or(Some(None), |chat| chat.as_str().map(Some))?,
            prompt: body.get("prompt").map_or(Some(""), Value::as_str)?,
            mode: body.get("mode")?.as_str()?,
            budget: match given("budget").map_or(Some(""), Value::as_str)? {
                "" => None,
                // The window only uses the older names.
                name => Some(Budget::named(name).filter(|budget| budget.name == name)?),
            },
            providers: match given("providers") {
                Some(names) if !names.is_array() => return None,
                names => texts(names, PROVIDERS_MAX)?,
            },
            images: body.get("images").map_or(Some(0), Value::as_i64)?,
            left_out: texts(body.get("exclude"), usize::MAX)?.into_iter().collect(),
            files: texts(body.get("files"), FILES_MAX)?.into_iter().collect(),
        };
        let is_right = is_name(asked.project)
            && asked.chat.is_none_or(is_name)
            && matches!(asked.mode, "chat" | "council" | "audit" | "plan" | "agente")
            && (0..=IMAGES_MAX).contains(&asked.images)
            && asked.left_out.iter().all(|part| PARTS.contains(part))
            && !given("repo").map_or(Some(""), Value::as_str)?.starts_with('~');
        (is_right && !MENTION.is_match(asked.prompt)).then_some(asked)
    }
}

pub fn context(home: &Path, body: &[u8]) -> Option<Response> {
    let body: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let asked = Asked::read(&body)?;
    let session = Session::open(home)?;
    let Asked { project, prompt, mode, .. } = asked;
    let is_out = |part: &str| asked.left_out.contains(part);
    let remembered = |left_out: &[&str]| memory(&session, home, project, prompt, left_out);
    let instructions = length(&remembered(&["memory"])?);
    let about = length(&remembered(&["instructions"])?);
    let left_out: Vec<&str> = asked.left_out.iter().copied().collect();
    let own = remembered(&left_out)?;

    let told = match asked.chat.filter(|_| mode != "agente" && !is_out("history")) {
        Some(chat) => history(&session, project, chat, prompt, Budget::chosen(asked.budget, &session)?, &own)?.preview(),
        None => {
            let layers = if own.is_empty() { json!({}) } else { json!({"memoria": length(&own)}) };
            json!({"layers": layers, "literal": [], "retrieved": [], "folded": 0, "is_new": false, "compaction": null})
        }
    };
    let mut layers = told["layers"].as_object()?.clone();
    let turns: usize = layers.iter().filter(|(name, _)| *name != "memoria").filter_map(|(_, size)| size.as_u64()).sum::<u64>() as usize;
    let mut attached = 0;
    let files = if is_out("files") { BTreeSet::new() } else { asked.files.clone() };
    for hash in &files {
        attached += std::fs::metadata(attachment_path(home, hash)?).map_or(0, |file| file.len() as usize);
    }
    let mut known = 0;
    if matches!(mode, "chat" | "council" | "audit") {
        known = length(&knowledge(&session, home, project, prompt, !files.is_empty())?.text);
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
    let providers = plans::providers(&session, home)?;
    let route = route(&session, home, &providers, &wish)?;
    let mut estimates = Vec::new();
    for provider in targets(home, &asked, &providers, &route.name)? {
        estimates.push(cost(&session, provider, wish.length, asked.images * TOKENS_PER_IMAGE)?);
    }
    let hint = hint(prompt, mode, attached, estimates.iter().any(|row| row["commercial"] == true));
    Some(Response::json(
        200,
        &json!({
            "capas": layers, "chars": around, "prompt_chars": own, "estimates": estimates,
            "routing": {"ok": true, "chosen": [route.name], "reasons": route.reasons},
            "savings_hint": hint, "memory_budget": notes_budget(home, project)?,
            "layer_turns": {"literal": told["literal"], "retrieved": told["retrieved"]},
            "breakdown": breakdown, "mentions": [], "excluded": left_out, "turnos_plegados": told["folded"],
            "plegado_estimado": told["is_new"], "compaction": told["compaction"],
        }),
    ))
}

/// The providers that would answer: the chosen ones, or the usual one of the mode.
fn targets<'a>(home: &Path, asked: &Asked, known: &'a [Provider], routed: &str) -> Option<Vec<&'a Provider>> {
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
        out.extend(named(routed));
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
