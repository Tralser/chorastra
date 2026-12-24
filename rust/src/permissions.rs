//! What each project lets an agent do, in `permisos.json`.

use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_letter;
use crate::disk;
use crate::json::pretty;

pub const TOOLS: [&str; 5] = ["Read", "Glob", "Grep", "Edit", "Write"];
/// What an agent may do, as the user writes it and as it is stored.
pub const MODES: [(&str, &str); 4] = [("ask", "preguntar"), ("read", "lectura"), ("edit", "edicion"), ("plan", "plan")];
const KNOWN: [&str; 8] =
    ["modo", "herramientas", "umbral_tokens", "pruebas", "pruebas_timeout_s", "allow_paths", "deny_paths", "memory_budget"];

/// The rules of every project. Nothing when the file is damaged.
pub fn read(home: &Path) -> Option<Map<String, Value>> {
    let path = home.join("permisos.json");
    if !path.exists() {
        return Some(Map::new());
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A project that can have rules, by its name.
pub fn name(project: &str) -> Option<&str> {
    let fits = |ch| is_letter(ch) || matches!(ch, '.' | '-');
    ((1..=40).contains(&project.chars().count()) && project.chars().all(fits)).then_some(project)
}

/// The rules of one project, with the usual ones for what it does not say.
pub fn of(all: &Map<String, Value>, project: &str) -> Map<String, Value> {
    let usual = json!({"modo": "preguntar", "herramientas": null, "umbral_tokens": 50_000});
    let mut out = usual.as_object().cloned().unwrap_or_default();
    if let Some(Value::Object(own)) = all.get(project) {
        out.extend(KNOWN.iter().filter_map(|key| Some(((*key).to_owned(), own.get(*key)?.clone()))));
    }
    out
}

pub fn save(home: &Path, mut all: Map<String, Value>, project: &str, rules: &Map<String, Value>) -> io::Result<()> {
    all.insert(project.to_owned(), Value::Object(rules.clone()));
    disk::replace(&home.join("permisos.json"), (pretty(&Value::Object(all)) + "\n").as_bytes())
}

/// The stored name of a mode.
pub fn mode(named: &str) -> Option<&'static str> {
    MODES.iter().find(|(name, _)| *name == named).map(|(_, stored)| *stored)
}

/// The official options that hold a client to a mode. Nothing for a mode that cannot be asked of it.
pub fn options(client: &str, mode: &str, tools: Option<&[&str]>) -> Option<Vec<String>> {
    let edits = match mode {
        "edicion" => true,
        "plan" | "preguntar" | "lectura" => false,
        _ => return None,
    };
    let words: Vec<&str> = match client {
        "claude" => {
            let usual: &[&str] = if edits { &["Read", "Edit", "Write", "Glob", "Grep"] } else { &["Read", "Glob", "Grep"] };
            let chosen: Vec<&str> = usual.iter().copied().filter(|tool| tools.is_none_or(|tools| tools.contains(tool))).collect();
            if chosen.is_empty() {
                return None;
            }
            let own = match mode {
                "edicion" => "acceptEdits",
                "lectura" => "default",
                _ => "plan",
            };
            return Some(["--permission-mode", own, "--tools", &chosen.join(",")].map(str::to_owned).to_vec());
        }
        "agy" => vec!["--mode", if edits { "accept-edits" } else { "plan" }],
        _ if !edits => vec!["--sandbox", "read-only"],
        _ if tools.is_some() => return None,
        _ => vec![
            "--sandbox",
            "workspace-write",
            "-c",
            "sandbox_workspace_write.exclude_tmpdir_env_var=true",
            "-c",
            "sandbox_workspace_write.exclude_slash_tmp=true",
            "-c",
            "sandbox_workspace_write.network_access=false",
        ],
    };
    Some(words.into_iter().map(str::to_owned).collect())
}
