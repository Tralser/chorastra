//! Where the data lives, and the settings file.

use serde_json::{Map, Value};
use std::collections::HashSet;
use std::env;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::engine;

fn absolute(name: &str) -> Option<PathBuf> {
    env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// A source checkout keeps its data next to the code; an installed program, in the user's own storage.
fn default_state() -> PathBuf {
    if let Some(root) = engine::checkout().filter(|root| root.join(".git").exists()) {
        return root.join(".state");
    }
    let home = env::home_dir().unwrap_or_default();
    if cfg!(windows) {
        absolute("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData").join("Local")).join("Chorastra")
    } else {
        absolute("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local").join("share")).join("chorastra")
    }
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
    let settings = read(home)?;
    let is_bool = |key: &str| settings.get(key).is_none_or(Value::is_boolean);
    let number = |key: &str, valid: fn(f64) -> bool| settings.get(key).is_none_or(|v| v.as_f64().is_some_and(valid));
    let sound = is_bool("allow_commercial")
        && is_bool("auto_commercial")
        && number("quota_reserve_pct", |n| (0.0..=100.0).contains(&n))
        && number("context_char_budget", |n| n > 0.0)
        && number("timeout_s", |n| n > 0.0)
        && settings.get("providers").is_none_or(|p| p.as_object().is_some_and(|all| all.values().all(sound_provider)))
        && settings.get("local_models").is_none_or(sound_models);
    sound.then_some(settings)
}

/// The names in a list of `protected_paths.json`, in lower case, from this installation and from another data folder.
/// Nothing when a file cannot be read or has another form.
pub fn owner_rules(home: &Path, list: &str) -> Option<HashSet<String>> {
    let mut names = HashSet::new();
    for folder in [default_state(), home.to_path_buf()] {
        let rules: Value = match std::fs::read(folder.join("protected_paths.json")) {
            Ok(text) => serde_json::from_slice(&text).ok()?,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for key in ["components", "excluded_local_models"] {
            for name in rules.as_object()?.get(key).map_or(Some([].as_slice()), |list| list.as_array().map(Vec::as_slice))? {
                let name = name.as_str().filter(|name| !name.is_empty())?;
                if key == list {
                    names.insert(name.to_lowercase());
                }
            }
        }
    }
    Some(names)
}

fn sound_provider(provider: &Value) -> bool {
    let known = |class: &Value| matches!(class.as_str(), Some("public" | "synthetic" | "personal" | "work"));
    provider.get("enabled").is_some_and(Value::is_boolean)
        && provider.get("auto").is_none_or(Value::is_boolean)
        && provider.get("data").and_then(Value::as_array).is_some_and(|classes| classes.iter().all(known))
}

fn sound_models(models: &Value) -> bool {
    let Some(models) = models.as_array() else { return false };
    let mut names = Vec::new();
    models.iter().all(|model| {
        let field = |key: &str| model.get(key).and_then(Value::as_str).unwrap_or_default();
        let (name, url) = (field("name"), field("url"));
        let unused = !names.contains(&name);
        names.push(name);
        unused
            && (1..=20).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !name.starts_with("fake")
            && !matches!(name, "auto" | "codex" | "claude" | "agy" | "agy-claude")
            && !field("model").trim().is_empty()
            && !field("model").contains('\0')
            && matches!(field("style"), "ollama" | "openai")
            && model.get("vision").is_some_and(Value::is_boolean)
            && sound_address(url)
    })
}

/// A server on this computer: `http://127.0.0.1:PORT/path`. Port 8080 is never used.
fn sound_address(url: &str) -> bool {
    let Some(rest) = ["http://127.0.0.1:", "http://localhost:"].iter().find_map(|host| url.strip_prefix(host)) else { return false };
    let (port, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    port.parse::<u16>().is_ok_and(|port| port != 8080)
        && port.bytes().all(|b| b.is_ascii_digit())
        && !path.contains(['?', '#', '@'])
        && !url.contains(crate::text::is_space)
}
