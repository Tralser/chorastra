//! Persistent console session state (`ConsoleState`) and `console.json` remember/restore helpers.
//!
//! `console.json` shares the exact JSON structure with Python's `chorastra.console._remember` / `_remembered` so
//! users can alternate seamlessly between the Python and Rust consoles.

use std::collections::HashSet;
use std::path::Path;

use serde_json::{Value, json};

use super::MODES;
use crate::chats::is_name;
use crate::commands::model_name;
use crate::json::pretty;
use crate::plans;
use crate::session::Session;
use crate::text::is_space;

/// Current conversation state held by the interactive console.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by the interactive console commands and loop in the next step"))]
pub struct ConsoleState {
    pub project: String,
    pub session: String,
    pub mode: String,
    pub providers: Vec<String>,
    pub model: Option<String>,
    pub auditor: Option<String>,
    pub folder: Option<String>,
    pub data: String,
    pub last_task: Option<String>,
    pub last_agent_task: Option<String>,
    pub last_plan_task: Option<String>,
}

impl Default for ConsoleState {
    fn default() -> Self {
        Self {
            project: "general".into(),
            session: "main".into(),
            mode: "chat".into(),
            providers: vec!["auto".into()],
            model: None,
            auditor: None,
            folder: None,
            data: "personal".into(),
            last_task: None,
            last_agent_task: None,
            last_plan_task: None,
        }
    }
}

/// Configured local model profiles visible in `session.settings["local_models"]`, respecting `excluded_local_models`.
pub fn local_profiles(session: &Session, home: &Path) -> Vec<(String, String)> {
    let excluded = crate::config::owner_rules(home, "excluded_local_models").unwrap_or_default();
    let Some(models) = session.settings.get("local_models").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in models {
        let Some(name) = entry.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()) else { continue };
        let model = entry.get("model").and_then(Value::as_str).unwrap_or_default();
        if excluded.contains(&model.trim_matches(is_space).to_lowercase()) {
            continue;
        }
        out.push((name.to_owned(), model.to_owned()));
    }
    out
}

/// First configured local model profile, or `["auto"]` when none is configured.
#[expect(dead_code, reason = "used by console startup in the next step")]
pub fn default_providers(session: &Session, home: &Path) -> Vec<String> {
    match local_profiles(session, home).into_iter().next() {
        Some((name, _)) => vec![name],
        None => vec!["auto".into()],
    }
}

pub fn mode_label(mode: &str, session: &Session) -> String {
    session.texts.get(&format!("console_mode_{mode}")).to_owned()
}

pub fn provider_label(name: &str) -> &str {
    model_name(name)
}

pub fn providers_label(providers: &[String]) -> String {
    if providers.is_empty() {
        return "auto".into();
    }
    providers.iter().map(|name| provider_label(name)).collect::<Vec<_>>().join(", ")
}

#[cfg_attr(not(test), expect(dead_code, reason = "used by console status bar and /p command once wired"))]
pub fn provider_display(state: &ConsoleState, session: &Session, home: &Path) -> String {
    let base = providers_label(&state.providers);
    let model = state.model.clone().or_else(|| {
        if state.providers.len() != 1 {
            return None;
        }
        let target = &state.providers[0];
        local_profiles(session, home).into_iter().find(|(name, _)| name == target).map(|(_, model)| model).filter(|m| !m.is_empty())
    });
    match model {
        Some(model) => format!("{base} ({model})"),
        None => base,
    }
}

/// Last choices remembered in `home/console.json`, filtered to values that are still valid.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "used by console startup in the next step"))]
pub struct Remembered {
    pub project: Option<String>,
    pub mode: Option<String>,
    pub providers: Option<Vec<String>>,
    pub folder: Option<String>,
}

/// Read `home/console.json` and return only the remembered project, mode, providers, and folder that are still usable.
/// Matches `chorastra.console._remembered`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by console startup in the next step"))]
pub fn remembered(home: &Path, session: &Session) -> Remembered {
    let Ok(raw) = std::fs::read_to_string(home.join("console.json")) else {
        return Remembered::default();
    };
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&raw) else {
        return Remembered::default();
    };
    let mut known: HashSet<String> = HashSet::from(["auto".to_owned()]);
    if let Some(list) = plans::providers(session, home) {
        known.extend(list.into_iter().map(|p| p.name));
    }
    let mut out = Remembered::default();
    if let Some(project) = saved.get("project").and_then(Value::as_str)
        && is_name(project)
    {
        out.project = Some(project.to_owned());
    }
    if let Some(mode) = saved.get("mode").and_then(Value::as_str)
        && MODES.contains(&mode)
    {
        out.mode = Some(mode.to_owned());
    }
    if let Some(names) = saved.get("providers").and_then(Value::as_array)
        && !names.is_empty()
    {
        let parsed: Option<Vec<String>> =
            names.iter().map(|v| v.as_str().filter(|name| known.contains(*name)).map(str::to_owned)).collect();
        if let Some(valid_names) = parsed {
            out.providers = Some(valid_names);
        }
    }
    if let Some(folder) = saved.get("folder").and_then(Value::as_str)
        && Path::new(folder).is_dir()
    {
        out.folder = Some(folder.to_owned());
    }
    out
}

/// Persist `project`, `mode`, `providers`, and `folder` to `home/console.json` in the exact Python format.
#[cfg_attr(not(test), expect(dead_code, reason = "used on console exit in the next step"))]
pub fn remember(home: &Path, state: &ConsoleState) {
    let keep = json!({
        "project": state.project,
        "mode": state.mode,
        "providers": state.providers,
        "folder": state.folder,
    });
    let _ = std::fs::write(home.join("console.json"), pretty(&keep));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remember_and_remembered_filter_unknown_providers_and_missing_folders() {
        let dir = std::env::temp_dir().join(format!("chorastra-console-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = dir.join("proj");
        std::fs::create_dir_all(&folder).unwrap();
        let db = crate::db::Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        let session = Session { db, texts: crate::messages::Texts::of("en"), settings: serde_json::Map::new() };

        let state = ConsoleState {
            project: "demo".into(),
            mode: "plan".into(),
            providers: vec!["fake-gone".into()],
            folder: Some(folder.to_string_lossy().into_owned()),
            ..ConsoleState::default()
        };
        remember(&dir, &state);
        let loaded = remembered(&dir, &session);
        assert_eq!(loaded.project.as_deref(), Some("demo"));
        assert_eq!(loaded.mode.as_deref(), Some("plan"));
        assert_eq!(loaded.providers, None);
        assert_eq!(loaded.folder.as_deref(), Some(folder.to_string_lossy().as_ref()));

        let state_ok =
            ConsoleState { providers: vec!["claude".into()], folder: Some(dir.join("missing").to_string_lossy().into_owned()), ..state };
        remember(&dir, &state_ok);
        let loaded = remembered(&dir, &session);
        assert_eq!(loaded.providers, Some(vec!["claude".into()]));
        assert_eq!(loaded.folder, None);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
