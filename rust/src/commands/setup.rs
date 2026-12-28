//! `chorastra setup`: what is ready, what is missing, guided prompts and the next step.

use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use super::given::Given;
use super::print;
use super::settings::{keep_previous, save};
use super::setup_interactive;
use crate::clock::now;
use crate::config::{self, language, owner_rules_checked};
use crate::json::pretty;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::plans;
use crate::send::hash::whole;
use crate::send::quota::Access;
use crate::session::Session;
use crate::setup::{CLIENTS, OLLAMA, PATIENCE, detected, is_allowed, local_models, look, look_fresh, served};
use crate::term::{Icon, Row, Theme, Tone};

static SAVE_LOCK: Mutex<()> = Mutex::new(());

pub fn setup(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let known = [
        ("--check", "check", false),
        ("--json", "json", false),
        ("--non-interactive", "check", false),
        ("--language", "language", true),
        ("--idioma", "language", true),
        ("--add-local", "add", true),
    ];
    let given = Given::parse_raw(words, 0..=0, &known).defer()?;
    let as_json = given.has("json");
    let wanted = given.one("language");
    if !wanted.is_none_or(|language| matches!(language, "en" | "es")) {
        return Err(Stop::Defer);
    }
    let session = Session::open_checked(home)?;
    let add_model = given.one("add").filter(|m| !m.is_empty());
    // Probe Ollama before saving `--language` so an unreachable Ollama defers cleanly without partial writes.
    // Once Ollama responds, `--language` persists and prints first (matching Python `setup_cli.cmd_setup`),
    // and then an unknown or excluded `--add-local` model is refused in the updated installation language.
    let add_check = match add_model {
        Some(model) => {
            let excluded = owner_rules_checked(home, "excluded_local_models")?;
            let models = served(OLLAMA.url, OLLAMA.style, PATIENCE, &|name| excluded.contains(&name.to_lowercase())).defer()?;
            Some((model, models))
        }
        None => None,
    };
    let path = home.join("config.json");
    let mut said = Vec::new();
    let mut settings = session.settings.clone();
    if let Some(wanted) = wanted {
        keep_previous(&path).defer()?;
        settings.insert("language".into(), wanted.into());
        save(&path, settings.clone()).defer()?;
        let texts = Texts::of(wanted);
        if !as_json {
            let line = texts.with("cli_setup_saved_lang", &[("lang", language_name(wanted, texts))]);
            if add_check.as_ref().is_some_and(|(m, models)| !models.iter().any(|one| one == m)) {
                let _ = print(&line);
            } else {
                said.push(line);
            }
        }
    }
    if let Some((model, models)) = add_check {
        if !models.iter().any(|name| name == model) {
            return Err(Stop::install(home, "err_setup_model", &[]));
        }
        let mut known = local_models(&session).defer()?;
        let address = format!("{}/api/chat", OLLAMA.url);
        let name =
            if let Some(same) = known.iter().find(|one| one["style"] == OLLAMA.style && one["model"] == model && one["url"] == address) {
                same["name"].as_str().defer()?.to_owned()
            } else {
                let name = format!("ollama-{}", &whole(model)[..10]);
                if known.iter().any(|one| one["name"] == name) {
                    return Err(Stop::install(home, "err_local_name", &[]));
                }
                known.push(json!({"name": name, "url": OLLAMA.url, "model": model, "style": OLLAMA.style, "vision": false}));
                keep_previous(&path).defer()?;
                settings.insert("local_models".into(), known.into());
                save(&path, settings).defer()?;
                name
            };
        let texts = Texts::of(language(home));
        said.push(texts.with("cli_setup_saved_local", &[("provider", &name), ("model", model)]));
    }

    let session = Session::open_checked(home)?;
    let _ = owner_rules_checked(home, "excluded_local_models")?;
    let found = inspect(&session, home, false).defer()?;
    if as_json {
        let mut all = json!({"language": language(home)});
        let next = next_step(&found, session.texts).defer()?;
        all.as_object_mut().defer()?.extend(found.as_object().defer()?.clone());
        all["next_step"] = next.into();
        return Ok(print(&pretty(&all)));
    }
    let theme = Theme::for_stdout(plain);
    said.push(draw(&found, language(home), session.texts, &theme).defer()?);
    let interactive = should_prompt(&given, std::io::stdin().is_terminal());
    let code = print(&said.join("\n"));
    if !interactive || code != ExitCode::SUCCESS {
        return Ok(code);
    }
    let _ = print("");
    let Some(changed) = setup_interactive::run_on_terminal(home, &found) else {
        return Ok(ExitCode::from(1));
    };
    if changed {
        let _ = print("");
        let Some(session) = Session::open(home) else { return Ok(ExitCode::from(1)) };
        let Some(refreshed) = inspect(&session, home, false) else { return Ok(ExitCode::from(1)) };
        let Some(rendered) = draw(&refreshed, language(home), session.texts, &theme) else { return Ok(ExitCode::from(1)) };
        return Ok(print(&rendered));
    }
    Ok(ExitCode::SUCCESS)
}

fn should_prompt(given: &Given, is_tty: bool) -> bool {
    !given.has("check") && !given.has("json") && given.one("language").is_none() && given.one("add").is_none_or(str::is_empty) && is_tty
}

/// Update one setting in `config.json` after preserving its previous bytes under `backups/`.
fn save_setting(home: &Path, key: &str, value: Value) -> Option<()> {
    let _guard = SAVE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut settings = config::sound(home)?;
    let path = home.join("config.json");
    keep_previous(&path)?;
    settings.insert(key.into(), value);
    save(&path, settings)
}

/// Persist the interface language (`"en"` or `"es"`).
pub fn save_language(home: &Path, wanted: &str) -> Option<()> {
    matches!(wanted, "en" | "es").then_some(())?;
    save_setting(home, "language", wanted.into())
}

/// Persist explicit paid usage (`allow_commercial`), never touching `auto_commercial`.
pub fn save_paid(home: &Path, enabled: bool) -> Option<()> {
    save_setting(home, "allow_commercial", Value::Bool(enabled))
}

/// Add a detected Ollama model to `local_models` (or return its existing name) under `SAVE_LOCK`.
pub fn save_local(home: &Path, model: &str) -> Option<String> {
    save_local_from(home, model, OLLAMA.url)
}

fn save_local_from(home: &Path, model: &str, url: &str) -> Option<String> {
    if model.is_empty() {
        return None;
    }
    let _guard = SAVE_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let session = Session::open(home)?;
    let (name, models) = profile_from(&session, home, model, url)?;
    if let Some(models) = models {
        let path = home.join("config.json");
        keep_previous(&path)?;
        let mut settings = session.settings.clone();
        settings.insert("local_models".into(), models);
        save(&path, settings)?;
    }
    Some(name)
}

fn profile_from(session: &Session, home: &Path, model: &str, url: &str) -> Option<(String, Option<Value>)> {
    let excluded = owner_rules_checked(home, "excluded_local_models").ok()?;
    let models = served(url, OLLAMA.style, PATIENCE, &|name| excluded.contains(&name.to_lowercase()))?;
    models.iter().find(|name| *name == model)?;
    let mut known = local_models(session)?;
    let address = format!("{url}/api/chat");
    if let Some(same) = known.iter().find(|one| one["style"] == OLLAMA.style && one["model"] == model && one["url"] == address) {
        return Some((same["name"].as_str()?.to_owned(), None));
    }
    let name = format!("ollama-{}", &whole(model)[..10]);
    if known.iter().any(|one| one["name"] == name) {
        return None;
    }
    known.push(json!({"name": name, "url": url, "model": model, "style": OLLAMA.style, "vision": false}));
    Some((name, Some(known.into())))
}

fn language_name<'a>(language: &str, texts: &'a Texts) -> &'a str {
    texts.get(if language == "es" { "spanish" } else { "english" })
}

/// Everything that can be used on this computer, and what each thing lacks.
pub fn inspect(session: &Session, home: &Path, fresh: bool) -> Option<Value> {
    let models = local_models(session)?;
    let known = plans::providers(session, home)?;
    let (found, served) = std::thread::scope(|scope| {
        let served = scope.spawn(|| detected(home));
        (if fresh { look_fresh(&models) } else { look(&models) }, served.join().ok().flatten())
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

pub fn client_label(name: &str) -> &str {
    match name {
        "agy" => "Gemini",
        "codex" => "Codex",
        "claude" => "Claude",
        other => other,
    }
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
        let name = client_label(client["name"].as_str()?);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn mock_ollama(models: &[&str]) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let body = json!({"models": models.iter().map(|m| json!({"name": m})).collect::<Vec<_>>()}).to_string();
        let handle = std::thread::spawn(move || {
            for _ in 0..4 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (url, handle)
    }

    fn test_home(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("chorastra_setup_{label}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.json"), "{\"language\": \"en\", \"allow_commercial\": false, \"local_models\": []}\n").unwrap();
        let db_path = crate::config::database(&dir);
        std::fs::File::create(&db_path).unwrap();
        let db = crate::db::Db::open(&db_path, 5000).unwrap();
        for sql in [
            "CREATE TABLE tasks(id TEXT, meta TEXT)",
            "CREATE TABLE attempts(id TEXT, superseded_by TEXT)",
            "CREATE TABLE session_fork(parent TEXT)",
            "CREATE TABLE notes(state TEXT)",
        ] {
            db.query(sql, &[]).unwrap();
        }
        dir
    }

    #[test]
    fn save_local_adds_once_and_rejects_unknown_or_excluded() {
        let home = test_home("save_local");
        std::fs::write(home.join("protected_paths.json"), "{\"excluded_local_models\": [\"hidden:1b\"]}").unwrap();
        let (url, _srv) = mock_ollama(&["gemma:2b", "Hidden:1b"]);

        assert_eq!(save_local_from(&home, "", &url), None);
        assert_eq!(save_local_from(&home, "invented:1b", &url), None);
        assert_eq!(save_local_from(&home, "Hidden:1b", &url), None);

        let name = save_local_from(&home, "gemma:2b", &url).unwrap();
        assert!(name.starts_with("ollama-"));
        let backups_after_add = std::fs::read_dir(home.join("backups")).unwrap().count();
        assert_eq!(backups_after_add, 1);

        // Idempotent second call returns the same provider name without writing another backup.
        assert_eq!(save_local_from(&home, "gemma:2b", &url).as_deref(), Some(name.as_str()));
        assert_eq!(std::fs::read_dir(home.join("backups")).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn should_prompt_requires_tty_and_no_non_interactive_flags() {
        let known = [
            ("--check", "check", false),
            ("--json", "json", false),
            ("--non-interactive", "check", false),
            ("--language", "language", true),
            ("--idioma", "language", true),
            ("--add-local", "add", true),
        ];
        let parse = |args: &[&'static str]| Given::parse(args, 0..=0, &known).unwrap();
        assert!(should_prompt(&parse(&[]), true));
        assert!(!should_prompt(&parse(&[]), false));
        assert!(!should_prompt(&parse(&["--check"]), true));
        assert!(!should_prompt(&parse(&["--non-interactive"]), true));
        assert!(!should_prompt(&parse(&["--json"]), true));
        assert!(!should_prompt(&parse(&["--language", "es"]), true));
        assert!(!should_prompt(&parse(&["--idioma", "en"]), true));
        assert!(!should_prompt(&parse(&["--add-local", "gemma:2b"]), true));
    }
}
