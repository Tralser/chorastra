//! Where the data lives, and the settings file.

use serde_json::{Map, Value};
use std::collections::HashSet;
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::engine;
use crate::json::{is_set, parse_python_json};
use crate::messages::Texts;
use crate::outcome::{Answer, Stop, py_repr_value};
use crate::send::files::real;
use crate::send::local::Address;

fn absolute(name: &str) -> Option<PathBuf> {
    env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

fn installed_state(local_app_data: Option<PathBuf>, xdg_data_home: Option<PathBuf>, user_home: PathBuf) -> PathBuf {
    if cfg!(windows) {
        local_app_data.filter(|p| p.is_absolute()).unwrap_or_else(|| user_home.join("AppData").join("Local")).join("Chorastra")
    } else {
        xdg_data_home.filter(|p| p.is_absolute()).unwrap_or_else(|| user_home.join(".local").join("share")).join("chorastra")
    }
}

/// A source checkout keeps its data next to the code; an installed program, in the user's own storage.
fn default_state() -> PathBuf {
    if let Some(root) = engine::checkout().filter(|root| root.join(".git").exists()) {
        return root.join(".state");
    }
    installed_state(absolute("LOCALAPPDATA"), absolute("XDG_DATA_HOME"), env::home_dir().unwrap_or_default())
}

/// The active data folder. It is not created here.
pub fn home() -> PathBuf {
    match env::var_os("CHORASTRA_HOME") {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir),
        _ => default_state(),
    }
}

pub fn database(home: &Path) -> PathBuf {
    home.join("chorastra.db")
}

pub fn read(home: &Path) -> Option<Map<String, Value>> {
    match serde_json::from_slice(&std::fs::read(home.join("config.json")).ok()?) {
        Ok(Value::Object(settings)) => Some(settings),
        _ => None,
    }
}

/// The language of the texts: the chosen one, or the system's.
pub fn language(home: &Path) -> &'static str {
    match read(home).as_ref().and_then(|c| c.get("language")).and_then(Value::as_str) {
        Some("es") => "es",
        Some("en") => "en",
        _ if system_language().to_lowercase().starts_with("es") => "es",
        _ => "en",
    }
}

#[cfg(windows)]
fn system_language() -> String {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserDefaultLocaleName(name: *mut u16, size: i32) -> i32;
    }
    let mut name = [0u16; 85];
    // SAFETY: the buffer has the maximum length of a locale name and the call receives that length.
    let length = unsafe { GetUserDefaultLocaleName(name.as_mut_ptr(), name.len() as i32) };
    String::from_utf16_lossy(&name[..(length.max(1) - 1) as usize])
}

#[cfg(not(windows))]
fn system_language() -> String {
    ["LC_ALL", "LC_CTYPE", "LANG"].iter().filter_map(|name| env::var(name).ok()).find(|v| !v.is_empty()).unwrap_or_default()
}

/// The settings when this program knows every one of them to be right. Otherwise the engine explains what is wrong.
pub fn sound(home: &Path) -> Option<Map<String, Value>> {
    checked(home).ok()
}

/// Resolve configured local models, including the legacy `ollama_model` / `ollama_url` keys.
pub fn local_models_of(settings: &Map<String, Value>) -> Vec<Value> {
    if let Some(models) = settings.get("local_models") {
        return models.as_array().cloned().unwrap_or_default();
    }
    match settings.get("ollama_model").filter(|v| is_set(Some(v))) {
        Some(model) => {
            let url = settings.get("ollama_url").cloned().unwrap_or_else(|| Value::String("http://127.0.0.1:11434".into()));
            vec![serde_json::json!({
                "name": "ollama",
                "url": url,
                "model": model,
                "style": "ollama",
                "vision": true,
            })]
        }
        None => Vec::new(),
    }
}

/// Validate `config.json` with the exact rules and order of `policy.load_config` and `local_models.profiles`.
/// Creates the default `config.json` when missing and refuses invalid JSON/BOM/schema cleanly.
pub fn checked(home: &Path) -> Answer<Map<String, Value>> {
    let path = home.join("config.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == ErrorKind::NotFound => {
            crate::db::ensure_config(home);
            std::fs::read(&path).map_err(|e| Stop::install(home, "policy_err_config_json", &[("error", &e.to_string())]))?
        }
        Err(err) => return Err(Stop::install(home, "policy_err_config_json", &[("error", &err.to_string())])),
    };
    let parsed = parse_python_json(&bytes).map_err(|err| Stop::install(home, "policy_err_config_json", &[("error", &err)]))?;
    let Value::Object(settings) = parsed else {
        return Err(Stop::install(home, "policy_err_config_providers", &[]));
    };
    let texts = Texts::of(language_of(&settings));
    if let Some(providers) = settings.get("providers")
        && !providers.is_object()
    {
        return Err(Stop::refuse(texts, "policy_err_config_providers", &[]));
    }
    for key in ["allow_commercial", "auto_commercial"] {
        if let Some(value) = settings.get(key)
            && !value.is_boolean()
        {
            let shown = py_repr_value(value);
            return Err(Stop::refuse(texts, "policy_err_config_bool", &[("setting", key), ("value", &shown)]));
        }
    }
    if let Some(reserve) = settings.get("quota_reserve_pct")
        && reserve.as_f64().is_none_or(|n| !(0.0..=100.0).contains(&n))
    {
        return Err(Stop::refuse(texts, "policy_err_config_reserve", &[]));
    }
    for key in ["context_char_budget", "timeout_s"] {
        if let Some(value) = settings.get(key)
            && value.as_f64().is_none_or(|n| n <= 0.0)
        {
            return Err(Stop::refuse(texts, "policy_err_config_positive", &[("setting", key)]));
        }
    }
    if let Some(providers) = settings.get("providers").and_then(Value::as_object) {
        for (name, provider) in providers {
            check_provider(texts, name, provider)?;
        }
    }
    if let Some(models) = settings.get("local_models") {
        check_local_models(home, models)?;
    } else if settings.get("ollama_model").is_some_and(|v| is_set(Some(v))) {
        let synthetic = Value::Array(local_models_of(&settings));
        check_local_models(home, &synthetic)?;
    }
    Ok(settings)
}

fn language_of(settings: &Map<String, Value>) -> &'static str {
    match settings.get("language").and_then(Value::as_str) {
        Some("es") => "es",
        Some("en") => "en",
        _ if system_language().to_lowercase().starts_with("es") => "es",
        _ => "en",
    }
}

fn check_provider(texts: &Texts, name: &str, provider: &Value) -> Answer<()> {
    let known = |class: &Value| matches!(class.as_str(), Some("public" | "synthetic" | "personal" | "work"));
    if !provider.is_object() || !provider.get("enabled").is_some_and(Value::is_boolean) {
        return Err(Stop::refuse(texts, "policy_err_provider_bool", &[("name", name), ("field", "enabled")]));
    }
    if provider.get("auto").is_some_and(|v| !v.is_boolean()) {
        return Err(Stop::refuse(texts, "policy_err_provider_bool", &[("name", name), ("field", "auto")]));
    }
    let data = provider.get("data").and_then(Value::as_array);
    if data.is_none_or(|classes| !classes.iter().all(known)) {
        let classes = "('public', 'synthetic', 'personal', 'work')";
        return Err(Stop::refuse(texts, "policy_err_provider_data", &[("name", name), ("classes", classes)]));
    }
    Ok(())
}

/// Validate `local_models` matching `local_models.profiles` in exact order.
pub fn check_local_models(home: &Path, models: &Value) -> Answer<()> {
    let Some(list) = models.as_array() else {
        return Err(Stop::install(home, "err_local_list", &[]));
    };
    let mut used = HashSet::new();
    for entry in list {
        if !entry.is_object() {
            return Err(Stop::install(home, "err_local_object", &[]));
        }
        let name = entry.get("name").and_then(Value::as_str);
        let valid_name = name.is_some_and(|n| {
            (1..=20).contains(&n.len())
                && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !n.starts_with("fake")
                && !matches!(n, "auto" | "codex" | "claude" | "agy" | "agy-claude")
                && !used.contains(n)
        });
        let Some(name) = name.filter(|_| valid_name) else {
            return Err(Stop::install(home, "err_local_name", &[]));
        };
        let model = entry.get("model").and_then(Value::as_str);
        if model.is_none_or(|m| m.trim_matches(crate::text::is_space).is_empty() || m.contains('\0')) {
            return Err(Stop::install(home, "err_local_model_id", &[("name", name)]));
        }
        let style = entry.get("style").and_then(Value::as_str);
        let vision = entry.get("vision").is_some_and(Value::is_boolean);
        if !matches!(style, Some("ollama" | "openai")) || !vision {
            return Err(Stop::install(home, "err_local_style", &[("name", name)]));
        }
        match entry.get("url").and_then(Value::as_str) {
            Some(url) => check_loopback_url(home, url)?,
            None => return Err(Stop::install(home, "err_local_url", &[])),
        }
        used.insert(name);
    }
    Ok(())
}

/// Validate a local loopback HTTP URL matching `local_models._loopback`.
pub fn check_loopback_url(home: &Path, url: &str) -> Answer<()> {
    if url.contains(crate::text::is_space) {
        return Err(Stop::install(home, "err_local_url", &[]));
    }
    if Address::of(url).is_none() {
        return Err(Stop::install(home, "err_local_url_parts", &[]));
    }
    Ok(())
}

/// The names in a list of `protected_paths.json`, in lower case, from this installation and from another data folder.
/// Nothing when a file cannot be read or has another form.
pub fn owner_rules(home: &Path, list: &str) -> Option<HashSet<String>> {
    owner_rules_checked(home, list).ok()
}

/// Checked version of `owner_rules` that refuses deterministic schema errors in `protected_paths.json`.
pub fn owner_rules_checked(home: &Path, list: &str) -> Answer<HashSet<String>> {
    let mut paths = Vec::new();
    for folder in [default_state(), home.to_path_buf()] {
        let resolved = real(&folder).unwrap_or(folder).join("protected_paths.json");
        if !paths.contains(&resolved) {
            paths.push(resolved);
        }
    }
    let mut names = HashSet::new();
    let mut failures = Vec::new();
    for path in paths {
        let shown = path.to_string_lossy();
        let raw = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                failures.push(Stop::install(home, "err_protection_read", &[("path", &shown), ("detail", &error.to_string())]));
                continue;
            }
        };
        let rules = match parse_python_json(&raw) {
            Ok(val) => val,
            Err(detail) => {
                failures.push(Stop::install(home, "err_protection_file", &[("path", &shown), ("detail", &detail)]));
                continue;
            }
        };
        let Some(obj) = rules.as_object() else {
            failures.push(Stop::install(home, "err_protection_file", &[("path", &shown), ("detail", "expected a JSON object")]));
            continue;
        };
        for key in ["components", "excluded_local_models"] {
            let entries = match obj.get(key) {
                None => &[][..],
                Some(Value::Array(items)) => items.as_slice(),
                Some(_) => {
                    let detail = format!("{key} must be a list of nonempty strings");
                    failures.push(Stop::install(home, "err_protection_file", &[("path", &shown), ("detail", &detail)]));
                    break;
                }
            };
            if entries.iter().any(|item| item.as_str().is_none_or(str::is_empty)) {
                let detail = format!("{key} must be a list of nonempty strings");
                failures.push(Stop::install(home, "err_protection_file", &[("path", &shown), ("detail", &detail)]));
                break;
            }
            if key == list {
                for item in entries {
                    if let Some(name) = item.as_str() {
                        names.insert(crate::text::casefold(name));
                    }
                }
            }
        }
    }
    match failures.into_iter().next() {
        None => Ok(names),
        Some(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_state_matches_platform_storage_rules() {
        let user = PathBuf::from(if cfg!(windows) { r"C:\Users\demo" } else { "/home/demo" });
        let custom = PathBuf::from(if cfg!(windows) { r"C:\Temp\Local" } else { "/tmp/xdg" });
        if cfg!(windows) {
            assert_eq!(installed_state(Some(custom.clone()), None, user.clone()), custom.join("Chorastra"));
            assert_eq!(
                installed_state(Some(PathBuf::from("relative")), None, user.clone()),
                user.join("AppData").join("Local").join("Chorastra")
            );
            assert_eq!(installed_state(None, None, user.clone()), user.join("AppData").join("Local").join("Chorastra"));
        } else {
            assert_eq!(installed_state(None, Some(custom.clone()), user.clone()), custom.join("chorastra"));
            assert_eq!(
                installed_state(None, Some(PathBuf::from("relative")), user.clone()),
                user.join(".local").join("share").join("chorastra")
            );
            assert_eq!(installed_state(None, None, user.clone()), user.join(".local").join("share").join("chorastra"));
        }
    }
}
