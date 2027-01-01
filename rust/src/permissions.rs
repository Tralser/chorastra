//! What each project lets an agent do, in `permisos.json`.

use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::chats::check_name;
use crate::config;
use crate::disk;
use crate::json::{parse_python_json, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, Stop, py_repr_str};

pub const TOOLS: [&str; 5] = ["Read", "Glob", "Grep", "Edit", "Write"];
/// How Claude looks something up.
const WEB: &str = "WebSearch,WebFetch";
/// What an agent may do, as the user writes it and as it is stored.
pub const MODES: [(&str, &str); 4] = [("ask", "preguntar"), ("read", "lectura"), ("edit", "edicion"), ("plan", "plan")];
const KNOWN: [&str; 8] =
    ["modo", "herramientas", "umbral_tokens", "pruebas", "pruebas_timeout_s", "allow_paths", "deny_paths", "memory_budget"];

/// The rules of every project. Nothing when the file is damaged.
pub fn read(home: &Path) -> Option<Map<String, Value>> {
    read_checked(home).ok()
}

/// Checked `permisos.json` loader matching `permissions.load` (`err_read`, `err_json_object`).
pub fn read_checked(home: &Path) -> Answer<Map<String, Value>> {
    let path = home.join("permisos.json");
    if !path.exists() {
        return Ok(Map::new());
    }
    let shown = path.to_string_lossy();
    let raw = std::fs::read(&path).map_err(|e| Stop::install(home, "err_read", &[("path", &shown), ("detail", &e.to_string())]))?;
    let value = parse_python_json(&raw).map_err(|e| Stop::install(home, "err_read", &[("path", &shown), ("detail", &e)]))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(Stop::install(home, "err_json_object", &[("path", &shown)])),
    }
}

/// Refuse what is not the name of a project. Any project can have rules.
pub fn check_project<'a>(home: &Path, project: &'a str) -> Answer<&'a str> {
    check_name(home, project, "err_project").map(|()| project)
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
    let mut words: Vec<&str> = match client {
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
            // Whoever chose its tools did not choose the web. What it finds only goes to a copy that the user reviews.
            if tools.is_none() {
                let all = chosen.join(",") + "," + WEB;
                return Some(["--permission-mode", own, "--tools", &all, "--allowedTools", WEB].map(str::to_owned).to_vec());
            }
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
    // The settings of the user are left out, and on Windows Codex runs no command, not even to read, unless it is told how to
    // close the folder.
    if cfg!(windows) && client == "codex" {
        words.extend(["-c", "windows.sandbox=\"unelevated\""]);
    }
    Some(words.into_iter().map(str::to_owned).collect())
}

/// Checked version of `options` matching `permissions.flags` refusals (`err_mode`, `err_tools_list`, `err_tools_empty`).
pub fn options_checked(home: &Path, client: &str, mode: &str, tools: Option<&Value>) -> Answer<Vec<String>> {
    if !matches!(mode, "preguntar" | "lectura" | "edicion" | "plan") {
        let shown = py_repr_str(mode);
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
            let shown = py_repr_str(mode);
            return Err(Stop::install(home, "err_tools_empty", &[("mode", &shown)]));
        }
    }
    if client == "codex" && mode == "edicion" && !matches!(tools, None | Some(Value::Null)) {
        return Err(Stop::install(home, "err_codex_tools", &[]));
    }
    match options(client, mode, list.as_deref()) {
        Some(flags) => Ok(flags),
        None => Err(Stop::install(home, "err_mode", &[("mode", &py_repr_str(mode))])),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_project_can_have_rules() {
        let long = "a".repeat(60);
        for name in ["my game", "web", "a.b:c-d", "juego ñandú", &long] {
            assert_eq!(check_project(Path::new("nowhere"), name).ok(), Some(name));
        }
        for name in ["", " web", "a/b", "..", &"a".repeat(61)] {
            assert!(check_project(Path::new("nowhere"), name).is_err(), "{name}");
        }
    }
}
