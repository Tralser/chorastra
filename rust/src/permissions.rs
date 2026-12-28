//! What each project lets an agent do, in `permisos.json`.

use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::is_letter;
use crate::config;
use crate::disk;
use crate::json::pretty;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop, py_repr_str};

pub const TOOLS: [&str; 5] = ["Read", "Glob", "Grep", "Edit", "Write"];
/// What an agent may do, as the user writes it and as it is stored.
pub const MODES: [(&str, &str); 4] = [("ask", "preguntar"), ("read", "lectura"), ("edit", "edicion"), ("plan", "plan")];
const KNOWN: [&str; 8] =
    ["modo", "herramientas", "umbral_tokens", "pruebas", "pruebas_timeout_s", "allow_paths", "deny_paths", "memory_budget"];

/// The rules of every project. Nothing when the file is damaged.
pub fn read(home: &Path) -> Option<Map<String, Value>> {
    read_checked(home).ok()
}

/// Checked `permisos.json` loader matching `permissions.load` (`err_json_object` for non-object JSON; IO/parse defers).
pub fn read_checked(home: &Path) -> Answer<Map<String, Value>> {
    let path = home.join("permisos.json");
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = std::fs::read(&path).defer()?;
    let value: Value = serde_json::from_slice(&raw).defer()?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(Stop::install(home, "err_json_object", &[("path", &path.to_string_lossy())])),
    }
}

/// A project that can have rules, by its name.
pub fn name(project: &str) -> Option<&str> {
    let fits = |ch| is_letter(ch) || matches!(ch, '.' | '-');
    ((1..=40).contains(&project.chars().count()) && project.chars().all(fits)).then_some(project)
}

/// Whether `project` is definitely rejected by Python's `permissions._PROJECT_RE = r"^[\w.-]{1,40}$"`.
pub fn is_invalid_name(project: &str) -> bool {
    let is_word = |ch: char| ch == '_' || ch.is_alphanumeric();
    let count = project.chars().count();
    !(1..=40).contains(&count) || !project.chars().all(|ch| is_word(ch) || matches!(ch, '.' | '-'))
}

/// Validate a project name for `permisos.json` matching `permissions._validate_project` (`[\w.-]{1,40}`).
pub fn check_project<'a>(home: &Path, project: &'a str) -> Answer<&'a str> {
    let is_word = |ch: char| ch == '_' || ch.is_alphanumeric() || matches!(ch, '.' | '-');
    if project.is_empty() || project.chars().count() > 40 || !project.chars().all(is_word) {
        let shown = py_repr_str(project).defer()?;
        return Err(Stop::install(home, "err_project", &[("name", &shown)]));
    }
    name(project).defer()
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

/// The stored name of a mode (accepts English and Spanish names).
pub fn mode(named: &str) -> Option<&'static str> {
    MODES.iter().find(|(name, stored)| *name == named || *stored == named).map(|(_, stored)| *stored)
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

/// Checked version of `options` matching `permissions.flags` refusals (`err_mode`, `err_tools_list`, `err_tools_empty`).
pub fn options_checked(home: &Path, client: &str, mode: &str, tools: Option<&Value>) -> Answer<Vec<String>> {
    if !matches!(mode, "preguntar" | "lectura" | "edicion" | "plan") {
        let shown = py_repr_str(mode).defer()?;
        return Err(Stop::install(home, "err_mode", &[("mode", &shown)]));
    }
    let list: Option<Vec<&str>> = match tools {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => Some(items.iter().map(|v| v.as_str().unwrap_or("")).collect()),
        Some(_) => {
            if client == "claude" {
                return Err(Stop::install(home, "err_tools_list", &[]));
            }
            None
        }
    };
    if client == "claude"
        && let Some(chosen) = &list
    {
        let usual: &[&str] = if mode == "edicion" { &["Read", "Edit", "Write", "Glob", "Grep"] } else { &["Read", "Glob", "Grep"] };
        if !usual.iter().any(|t| chosen.contains(t)) {
            let shown = py_repr_str(mode).defer()?;
            return Err(Stop::install(home, "err_tools_empty", &[("mode", &shown)]));
        }
    }
    if client == "codex" && mode == "edicion" && !matches!(tools, None | Some(Value::Null)) {
        return Err(Stop::install(home, "err_codex_tools", &[]));
    }
    options(client, mode, list.as_deref()).defer()
}

/// Checked spend threshold guard matching `permissions.check_spend` (`perm_err_spend` / `perm_err_spend_unmeasured`).
/// Returns `Ok(true)` when spend exceeded the threshold and was explicitly confirmed.
pub fn check_spend(home: &Path, commercial: bool, total: Option<i64>, threshold: Option<i64>, confirms: bool) -> Answer<bool> {
    let Some(limit) = threshold.filter(|_| commercial) else { return Ok(false) };
    let over = total.is_none_or(|total| total > limit);
    if over && !confirms {
        let estimated = match total {
            Some(total) => total.to_string(),
            None => Texts::of(config::language(home)).get("perm_err_spend_unmeasured").to_owned(),
        };
        return Err(Stop::install(home, "perm_err_spend", &[("estimated", &estimated), ("threshold", &limit.to_string())]));
    }
    Ok(over)
}
