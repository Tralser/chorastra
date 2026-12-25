//! `chorastra setup`: what is ready, what is missing and the next step. The engine asks the questions, when there are any.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use super::given::Given;
use super::print;
use super::settings::{keep_previous, save};
use crate::clock::now;
use crate::config::{language, owner_rules};
use crate::json::pretty;
use crate::messages::Texts;
use crate::plans;
use crate::send::hash::whole;
use crate::send::quota::Access;
use crate::session::Session;
use crate::setup::{CLIENTS, OLLAMA, PATIENCE, detected, is_allowed, local_models, look, served};
use crate::term::{Icon, Row, Theme, Tone};

pub fn setup(words: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let known = [
        ("--check", "check", false),
        ("--json", "json", false),
        ("--non-interactive", "check", false),
        ("--language", "language", true),
        ("--idioma", "language", true),
        ("--add-local", "add", true),
    ];
    let given = Given::parse(words, 0..=0, &known)?;
    let as_json = given.has("json");
    let wanted = given.one("language");
    if !(as_json || given.has("check") || wanted.is_some() || given.has("add"))
        || !wanted.is_none_or(|language| matches!(language, "en" | "es"))
    {
        return None;
    }
    let session = Session::open(home)?;
    // All that can be refused is looked at before anything is written.
    let added = match given.one("add") {
        Some(model) => Some((model, profile(&session, home, model)?)),
        None => None,
    };
    let path = home.join("config.json");
    let mut said = Vec::new();
    let mut settings = session.settings.clone();
    if let Some(wanted) = wanted {
        keep_previous(&path)?;
        settings.insert("language".into(), wanted.into());
        save(&path, settings.clone())?;
        let texts = Texts::of(wanted);
        said.push(texts.with("cli_setup_saved_lang", &[("lang", language_name(wanted, texts))]));
    }
    let texts = Texts::of(language(home));
    if let Some((model, (name, models))) = added {
        if let Some(models) = models {
            keep_previous(&path)?;
            settings.insert("local_models".into(), models);
            save(&path, settings)?;
        }
        said.push(texts.with("cli_setup_saved_local", &[("provider", &name), ("model", model)]));
    }

    let session = Session::open(home)?;
    let found = inspect(&session, home)?;
    if as_json {
        let mut all = json!({"language": language(home)});
        let next = next_step(&found, session.texts)?;
        all.as_object_mut()?.extend(found.as_object()?.clone());
        all["next_step"] = next.into();
        return Some(print(&pretty(&all)));
    }
    said.push(draw(&found, language(home), session.texts, &Theme::for_stdout(plain))?);
    Some(print(&said.join("\n")))
}

/// The provider for a model of Ollama, and the local models with it when it is a new one. Nothing when Ollama does not
/// have the model.
fn profile(session: &Session, home: &Path, model: &str) -> Option<(String, Option<Value>)> {
    let excluded = owner_rules(home, "excluded_local_models")?;
    let models = served(OLLAMA.url, OLLAMA.style, PATIENCE, &|name| excluded.contains(&name.to_lowercase()))?;
    models.iter().find(|name| *name == model)?;
    let mut known = local_models(session)?;
    let address = format!("{}/api/chat", OLLAMA.url);
    if let Some(same) = known.iter().find(|one| one["style"] == OLLAMA.style && one["model"] == model && one["url"] == address) {
        return Some((same["name"].as_str()?.to_owned(), None));
    }
    let name = format!("ollama-{}", &whole(model)[..10]);
    if known.iter().any(|one| one["name"] == name) {
        return None;
    }
    known.push(json!({"name": name, "url": OLLAMA.url, "model": model, "style": OLLAMA.style, "vision": false}));
    Some((name, Some(known.into())))
}

fn language_name<'a>(language: &str, texts: &'a Texts) -> &'a str {
    texts.get(if language == "es" { "spanish" } else { "english" })
}

/// Everything that can be used on this computer, and what each thing lacks.
fn inspect(session: &Session, home: &Path) -> Option<Value> {
    let models = local_models(session)?;
    let known = plans::providers(session, home)?;
    let (found, served) = std::thread::scope(|scope| {
        let served = scope.spawn(|| detected(home));
        (look(&models), served.join().ok().flatten())
    });
    let served = served?;
    let now = now();
    let mut ready = Vec::new();
    let mut local = Vec::new();
    for mut model in models {
        let name = model["name"].as_str()?.to_owned();
        let is_ready = found.up.contains(&name) && is_allowed(session, &known, &name);
        model["ready"] = is_ready.into();
        local.push(model);
        ready.extend(is_ready.then_some(name));
    }
    let mut clients = Vec::new();
    for ((name, login, install), access) in CLIENTS.into_iter().zip(found.clients) {
        let provider = known.iter().find(|provider| provider.name == name)?;
        let is_on = plans::is_on(session, provider);
        let since = plans::account(&session.db, &provider.account)?.map_or(0.0, |account| account.2);
        let status = match access {
            Access::Open => "ready",
            Access::SignedOut => "signed_out",
            Access::NoPlan => "no_plan",
            Access::Missing => "missing",
            Access::Unknown => "unknown",
        };
        clients.push(json!({
            "name": name, "status": status, "login": login, "install": install, "enabled": is_on,
            "windows": plans::plan(&session.db, provider, since, now)?.windows,
        }));
        ready.extend((access == Access::Open && is_on).then(|| name.to_owned()));
    }
    let ollama: Vec<&Value> = served.iter().filter(|one| one["engine"] == OLLAMA.name).map(|one| &one["model"]).collect();
    let may_pay = session.settings.get("allow_commercial") == Some(&Value::Bool(true));
    Some(
        json!({"clients": clients, "local": local, "detected": ollama, "detected_local": served, "ready": ready, "allow_commercial": may_pay}),
    )
}

/// The models that are served and are not in the settings yet.
fn unused(found: &Value) -> Vec<&Value> {
    let list = |name: &str| found[name].as_array().into_iter().flatten();
    let is_known = |one: &&Value| list("local").any(|known| known["style"] == one["style"] && known["model"] == one["model"]);
    list("detected_local").filter(|one| !is_known(one)).collect()
}

/// The one thing to do now.
fn next_step(found: &Value, texts: &Texts) -> Option<String> {
    if let Some(ready) = found["ready"].as_array()?.first() {
        return Some(texts.with("cli_setup_next_ready", &[("provider", ready.as_str()?)]));
    }
    if let Some(model) = unused(found).first() {
        return Some(match model["engine"] == OLLAMA.name {
            true => texts.with("cli_setup_next_add_local", &[("model", model["model"].as_str()?)]),
            false => texts.get("cli_local_models_add_hint").to_owned(),
        });
    }
    let clients = found["clients"].as_array()?;
    if clients.iter().any(|client| client["status"] == "ready" && client["enabled"] == false) {
        return Some(texts.get("cli_setup_next_enable_paid").to_owned());
    }
    Some(match clients.iter().find(|client| client["status"] == "signed_out") {
        Some(client) => texts.with("cli_setup_next_login", &[("cmd", client["login"].as_str()?)]),
        None => texts.get("cli_setup_next_install").to_owned(),
    })
}

fn draw(found: &Value, language: &str, texts: &Texts, theme: &Theme) -> Option<String> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let badge = match found["ready"].as_array()?.len() {
        0 => texts.get("cli_setup_badge_needs").to_owned(),
        1 => texts.get("cli_setup_badge_ready_one").to_owned(),
        count => texts.with("cli_setup_badge_ready_other", &[("count", &count.to_string())]),
    };
    let mut out = vec![theme.header(texts.get("cli_setup_title"), &badge), String::new()];
    out.extend(theme.wrap(texts.get("cli_setup_intro"), 2, Tone::Muted));
    let row = |out: &mut Vec<String>, icon, name: &str, detail: &str, (name_width, name_tone, detail_tone)| {
        out.extend(theme.row(&theme.icon(icon), name, detail, &Row { name_width, name_tone, detail_tone }));
    };

    out.extend([String::new(), theme.section(texts.get("cli_setup_step1"))]);
    let current = texts.with("cli_setup_lang_current", &[("lang", language_name(language, texts))]);
    row(&mut out, Icon::Local, texts.get("language"), &current, (10, Tone::Cyan, Tone::Cream));

    out.extend([String::new(), theme.section(texts.get("cli_setup_step2"))]);
    let (local, unused) = (found["local"].as_array()?, unused(found));
    if local.is_empty() && unused.is_empty() {
        row(&mut out, Icon::Off, "Local", texts.get("cli_setup_ollama_none"), (10, Tone::Muted, Tone::Muted));
    }
    for model in local {
        let (key, icon, look) = match model["ready"] == true {
            true => ("cli_setup_local_ready", Icon::Local, (14, Tone::Cyan, Tone::Cream)),
            false => ("cli_setup_local_down", Icon::Warn, (14, Tone::Muted, Tone::Warn)),
        };
        row(&mut out, icon, &text(&model["name"]), &texts.with(key, &[("model", &text(&model["model"]))]), look);
    }
    for model in unused {
        let (name, engine) = (text(&model["model"]), text(&model["label"]));
        let detail = match model["engine"] == OLLAMA.name {
            true => texts.with("cli_setup_ollama_detected", &[("model", &name)]),
            false => texts.with("cli_setup_local_detected", &[("engine", &engine), ("model", &name)]),
        };
        row(&mut out, Icon::Warn, &name, &detail, (14, Tone::Brass, Tone::Cream));
    }

    out.extend([String::new(), theme.section(texts.get("cli_setup_step3"))]);
    for client in found["clients"].as_array()? {
        let name = match client["name"].as_str()? {
            "agy" => "Gemini",
            "codex" => "Codex",
            _ => "Claude",
        };
        let status = client["status"].as_str()?;
        let (icon, name_tone, tone, key) = match status {
            "ready" if client["enabled"] == true => (Icon::Paid, Tone::Brass, Tone::Cream, "cli_setup_paid_ready"),
            "ready" => (Icon::Warn, Tone::Brass, Tone::Warn, "cli_setup_paid_disabled"),
            "signed_out" => (Icon::Warn, Tone::Muted, Tone::Cream, "cli_setup_paid_signed_out"),
            "no_plan" => (Icon::Off, Tone::Muted, Tone::Muted, "access_no_plan"),
            "missing" => (Icon::Off, Tone::Muted, Tone::Muted, "cli_setup_paid_missing"),
            _ => (Icon::Warn, Tone::Muted, Tone::Muted, "cli_setup_paid_unknown"),
        };
        let detail = texts.with(key, &[("cmd", &text(&client["login"])), ("url", &text(&client["install"]))]);
        row(&mut out, icon, name, &detail, (10, name_tone, tone));
    }
    let note = if found["allow_commercial"] == true { "cli_setup_paid_note_on" } else { "cli_setup_paid_note_off" };
    out.push(String::new());
    out.extend(theme.wrap(texts.get(note), 2, Tone::Muted));
    out.push(String::new());
    out.extend(theme.summary(&next_step(found, texts)?, Tone::Cream));
    Some(out.join("\n"))
}
