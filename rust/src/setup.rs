//! What is ready on this computer: the official clients and the servers of local models. No model is asked anything.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::owner_rules;
use crate::plans;
use crate::send::client::local_model;
use crate::send::local::{get, is_up};
use crate::send::quota::{Access, access, check_access};
use crate::session::Session;
use crate::text::is_space;

/// A server that is there answers at once, unless the computer is very busy.
pub const PATIENCE: Duration = Duration::from_secs(3);

/// The official clients: how to sign in, and where to get them.
pub const CLIENTS: [(&str, &str, &str); 3] = [
    ("codex", "codex login", "https://developers.openai.com/codex/cli/"),
    ("claude", "claude auth login", "https://code.claude.com/docs/en/setup"),
    ("agy", "agy login", "https://antigravity.google/docs/install/"),
];

/// A program that serves models on this computer, at its usual address.
pub struct Engine {
    pub name: &'static str,
    pub label: &'static str,
    pub url: &'static str,
    pub style: &'static str,
}

pub const OLLAMA: Engine = Engine { name: "ollama", label: "Ollama", url: "http://127.0.0.1:11434", style: "ollama" };
pub const ENGINES: [Engine; 3] = [
    OLLAMA,
    Engine { name: "lmstudio", label: "LM Studio", url: "http://127.0.0.1:1234", style: "openai" },
    Engine { name: "llamacpp", label: "llama.cpp", url: "http://127.0.0.1:8081", style: "openai" },
];

/// The models that a server says it has, without the ones that the owner excludes.
/// Returns the error detail string when the server does not answer or returns unexpected data.
pub fn served_result(url: &str, style: &str, patience: Duration, excluded: &impl Fn(&str) -> bool) -> Result<Vec<String>, String> {
    let is_ollama = style == "ollama";
    let (status, body) = get(url, if is_ollama { "/api/tags" } else { "/v1/models" }, patience).map_err(|e| e.to_string())?;
    let mut text = Vec::new();
    body.take(2_000_000).read_to_end(&mut text).map_err(|e| e.to_string())?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let answer: Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    let models = if is_ollama { answer["models"].as_array() } else { answer["data"].as_array().or(answer["models"].as_array()) }
        .ok_or_else(|| "unexpected response".to_owned())?;
    let names: &[&str] = if is_ollama { &["name", "model"] } else { &["id", "name", "model"] };
    let named = models.iter().filter_map(|model| names.iter().filter_map(|name| model[name].as_str()).find(|name| !name.is_empty()));
    let named = named.map(|name| if is_ollama { name } else { name.trim_matches(is_space) }).filter(|name| !name.is_empty());
    Ok(named.filter(|name| !excluded(name)).map(str::to_owned).collect::<BTreeSet<_>>().into_iter().collect())
}

/// The models that a server says it has, without the ones that the owner excludes. Nothing when it does not answer.
pub fn served(url: &str, style: &str, patience: Duration, excluded: &impl Fn(&str) -> bool) -> Option<Vec<String>> {
    served_result(url, style, patience, excluded).ok()
}

/// Every model that a known program serves now, in the order of the programs.
pub fn detected(home: &Path) -> Option<Vec<Value>> {
    let excluded = owner_rules(home, "excluded_local_models")?;
    let excluded = |name: &str| excluded.contains(&name.to_lowercase());
    let ask = |engine: &Engine| served(engine.url, engine.style, PATIENCE, &excluded).unwrap_or_default();
    let found = thread::scope(|scope| {
        let asked = ENGINES.each_ref().map(|engine| scope.spawn(move || ask(engine)));
        asked.map(|models| models.join().unwrap_or_default())
    });
    let show = |(engine, models): (&Engine, Vec<String>)| -> Vec<Value> { models.iter().map(|model| shown(engine, model)).collect() };
    Some(ENGINES.iter().zip(found).flat_map(show).collect())
}

pub fn shown(engine: &Engine, model: &str) -> Value {
    json!({"engine": engine.name, "label": engine.label, "style": engine.style, "url": engine.url, "model": model})
}

/// The local models of the settings, each one with the whole address of its server.
pub fn local_models(session: &Session) -> Option<Vec<Value>> {
    let models = crate::config::local_models_of(&session.settings);
    let show = |model: &Value| {
        let name = model["name"].as_str()?;
        let (url, style, id) = local_model(session, name)?;
        Some(json!({"name": name, "url": url, "model": id, "style": style, "vision": model["vision"].as_bool()?}))
    };
    models.iter().map(show).collect()
}

/// What each client answers about its account, and which local servers respond, all asked at once.
pub struct Found {
    /// In the order of `CLIENTS`.
    pub clients: [Access; 3],
    /// The names of the local models whose server responds.
    pub up: Vec<String>,
}

pub fn look(models: &[Value]) -> Found {
    look_with(models, false)
}

/// Ask every client and local server fresh, without relying on cached client access.
pub fn look_fresh(models: &[Value]) -> Found {
    look_with(models, true)
}

fn look_with(models: &[Value], fresh: bool) -> Found {
    thread::scope(|scope| {
        let clients = CLIENTS.map(|(name, ..)| scope.spawn(move || if fresh { check_access(name) } else { access(name) }));
        let field = |model: &Value, name: &str| model[name].as_str().unwrap_or_default().to_owned();
        let servers: Vec<_> = models
            .iter()
            .map(|model| {
                let (name, url, style) = (field(model, "name"), field(model, "url"), field(model, "style"));
                scope.spawn(move || is_up(&url, &style).then_some(name))
            })
            .collect();
        Found {
            clients: clients.map(|client| client.join().unwrap_or(Access::Unknown)),
            up: servers.into_iter().filter_map(|server| server.join().ok().flatten()).collect(),
        }
    })
}

/// Whether the settings and the rules of the owner let a local model be used.
pub fn is_allowed(session: &Session, known: &[plans::Provider], name: &str) -> bool {
    known.iter().any(|provider| provider.name == name && !provider.commercial && plans::is_on(session, provider))
}
