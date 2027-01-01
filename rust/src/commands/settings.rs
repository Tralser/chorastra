//! `chorastra settings`: the language, the local model that helps with summaries, and a view of the rest.

use std::path::{Component, Path, PathBuf};

use serde_json::{Map, Value};

use super::given::Given;
use super::said;
use super::setup::save_links;
use crate::config::language;
use crate::disk;
use crate::json::{is_set, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plans;
use crate::seal::LINKS;
use crate::session::Session;
use crate::term::{Theme, Tone};
use crate::text::is_space;

const COLUMN: usize = 16;

pub fn settings(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 0..=2, &[]).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(plain);
    let raw_key = given.places.first().copied();
    let raw_value = given.places.get(1).copied();
    let key = raw_key.unwrap_or("").trim_matches(is_space).to_lowercase();
    if key.is_empty() {
        return overview(&session, home, &theme).or_unexpected();
    }
    let texts = session.texts;
    let path = home.join("config.json");
    match (key.as_str(), raw_value) {
        ("language" | "idioma", None) => Ok(one(&theme, texts, ("language", 14, language(home)))),
        ("auxiliary" | "auxiliar", None) => Ok(one(&theme, texts, ("auxiliary", COLUMN, &auxiliary(&session).or_unexpected()?.0))),
        ("language" | "idioma", Some(raw)) => {
            let value = raw.trim_matches(is_space).to_lowercase();
            if !matches!(value.as_str(), "en" | "es") {
                return Err(Stop::refuse(texts, "cli_settings_err_language", &[("value", raw)]));
            }
            keep_previous(&path).or_unexpected()?;
            let mut settings = session.settings.clone();
            settings.insert("language".into(), value.as_str().into());
            save(&path, settings).or_unexpected()?;
            let texts = Texts::of(&value);
            Ok(saved(&theme, texts, &texts.with("cli_settings_language_saved", &[("language", &value)])))
        }
        ("links" | "enlaces", None) => {
            let is_on = session.settings.get(LINKS) == Some(&Value::Bool(true));
            let value = texts.get(if is_on { "cli_settings_enabled" } else { "cli_settings_disabled" });
            Ok(one(&theme, texts, ("links", COLUMN, value)))
        }
        ("links" | "enlaces", Some(raw)) => {
            let is_on = match raw.trim_matches(is_space).to_lowercase().as_str() {
                "on" => true,
                "off" => false,
                _ => return Err(Stop::refuse(texts, "cli_settings_err_links", &[("value", raw)])),
            };
            save_links(home, is_on).or_unexpected()?;
            Ok(saved(&theme, texts, texts.get(if is_on { "cli_settings_links_on" } else { "cli_settings_links_off" })))
        }
        ("auxiliary" | "auxiliar", Some(raw)) => {
            let trimmed = raw.trim_matches(is_space);
            let name = (!trimmed.is_empty() && trimmed.to_lowercase() != "none").then_some(trimmed);
            let mut settings = session.settings.clone();
            settings.shift_remove("ficha_resumidor");
            match name {
                Some(name) => {
                    let providers = plans::providers(&session, home).or_unexpected()?;
                    let Some(found) = providers.iter().find(|known| known.name == name) else {
                        return Err(Stop::refuse(texts, "aux_err_unknown", &[("name", name)]));
                    };
                    if found.commercial {
                        return Err(Stop::refuse(texts, "aux_err_commercial", &[("name", name)]));
                    }
                    settings.insert("session_summarizer".into(), name.into());
                }
                None => drop(settings.shift_remove("session_summarizer")),
            }
            save(&path, settings).or_unexpected()?;
            let shown = name.unwrap_or(texts.get("cli_settings_disabled"));
            Ok(saved(&theme, texts, &texts.with("cli_settings_auxiliary_saved", &[("model", shown)])))
        }
        _ => Err(Stop::refuse(texts, "cli_settings_err_unknown", &[("setting", raw_key.unwrap_or(""))])),
    }
}

fn overview(session: &Session, home: &Path, theme: &Theme) -> Option<String> {
    let (texts, settings) = (session.texts, &session.settings);
    let locals = crate::config::local_models_of(settings).len();
    let (auxiliary, tone) = auxiliary(session)?;
    let switch = |key| match settings.get(key).and_then(Value::as_bool) {
        Some(true) => (texts.get("cli_settings_enabled").to_owned(), Tone::Cream),
        _ => (texts.get("cli_settings_disabled").to_owned(), Tone::Muted),
    };
    let path = usual(&home.join("config.json"));
    let mut out = head(theme, texts);
    for (label, (value, tone)) in [
        ("language", (language(home).to_owned(), Tone::Cyan)),
        ("auxiliary", (auxiliary, tone)),
        ("paid", switch("allow_commercial")),
        ("auto_paid", switch("auto_commercial")),
        ("links", switch(LINKS)),
        ("local", (locals.to_string(), Tone::Cream)),
        ("config", (path.to_string_lossy().into_owned(), Tone::Muted)),
    ] {
        out.extend(theme.pair_at(COLUMN, texts.get(&format!("cli_settings_label_{label}")), &value, tone));
    }
    out.push(String::new());
    out.extend(theme.summary(texts.get("cli_settings_language_hint"), Tone::Muted));
    Some(out.join("\n"))
}

/// The local model for summaries, or the word for none. Nothing for a value that is not a name.
fn auxiliary(session: &Session) -> Option<(String, Tone)> {
    let named = |key| session.settings.get(key).filter(|name| is_set(Some(name)));
    let tone = if named("session_summarizer").is_some() { Tone::Cyan } else { Tone::Muted };
    let name = match named("session_summarizer").or_else(|| named("ficha_resumidor")) {
        Some(name) => name.as_str()?,
        None => session.texts.get("cli_settings_disabled"),
    };
    Some((name.to_owned(), tone))
}

fn head(theme: &Theme, texts: &Texts) -> Vec<String> {
    vec![theme.header(texts.get("cli_settings_title"), texts.get("cli_zero_tokens")), String::new()]
}

fn one(theme: &Theme, texts: &Texts, (name, column, value): (&str, usize, &str)) -> String {
    let mut out = head(theme, texts);
    out.extend(theme.pair_at(column, texts.get(&format!("cli_settings_label_{name}")), value, Tone::Cyan));
    out.push(String::new());
    out.extend(theme.summary(texts.get(&format!("cli_settings_{name}_hint")), Tone::Muted));
    out.join("\n")
}

fn saved(theme: &Theme, texts: &Texts, text: &str) -> String {
    said(theme, texts.get("cli_settings_title"), texts.get("cli_zero_tokens"), text, Tone::Cyan)
}

/// A path with the usual separators of the system, and without the parts that only mean "here".
pub fn usual(path: &Path) -> PathBuf {
    path.components().filter(|part| *part != Component::CurDir).collect()
}

/// A copy of the settings as they were, next to the other backups.
pub fn keep_previous(path: &Path) -> Option<()> {
    let name = format!("provider-setup-{}.json", disk::unique().ok()?);
    disk::replace(&path.parent()?.join("backups").join(name), &std::fs::read(path).ok()?).ok()
}

pub fn save(path: &Path, settings: Map<String, Value>) -> Option<()> {
    disk::replace(path, (pretty(&Value::Object(settings)) + "\n").as_bytes()).ok()
}
