//! `chorastra local-models`: the models on this computer. They are found, kept in the settings and tried here.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::given::Given;
use super::print;
use super::settings::save;
use crate::config::{check_loopback_url, owner_rules_checked};
use crate::disk;
use crate::json::{float, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::send::local::{Address, get, post};
use crate::session::Session;
use crate::setup::{Engine, detected, local_models, served_result, shown};
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{decimals, is_space, squeeze};

const LOOK: Row = Row { name_width: 12, name_tone: Tone::Cyan, detail_tone: Tone::Cream };
/// Names that mean another provider, or that a model could be taken for.
const TAKEN: [&str; 5] = ["codex", "claude", "agy", "agy-claude", "auto"];
const LONGEST_NAME: usize = 20;

pub fn models(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let known = [
        ("--name", "name", true),
        ("--url", "url", true),
        ("--style", "style", true),
        ("--vision", "vision", false),
        ("--json", "json", false),
    ];
    // Extract optional `--discover [URL]` matching argparse `nargs="?", const="__ALL__"`.
    let mut discover_opt: Option<&str> = None;
    let mut rest = Vec::with_capacity(words.len());
    let mut idx = 0;
    while idx < words.len() {
        let word = words[idx];
        if word == "--" {
            rest.extend_from_slice(&words[idx..]);
            break;
        }
        if word == "--discover" {
            if let Some(&next) = words.get(idx + 1)
                && !next.starts_with('-')
            {
                discover_opt = Some(next);
                idx += 2;
            } else {
                discover_opt = Some("__ALL__");
                idx += 1;
            }
            continue;
        }
        if let Some(val) = word.strip_prefix("--discover=") {
            discover_opt = Some(val);
            idx += 1;
            continue;
        }
        rest.push(word);
        idx += 1;
    }
    let given = Given::parse_raw(&rest, 0..=2, &known).defer()?;
    if let Some(style) = given.one("style")
        && !matches!(style, "ollama" | "openai")
    {
        return Err(Stop::Defer);
    }
    let session = Session::open_checked(home)?;
    let all = local_models(&session).defer()?;
    let raw_action = given.places.first().copied();
    let norm_action = raw_action.unwrap_or("").trim_matches(is_space).to_lowercase();
    let target = given.places.get(1).copied();
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let show = Show { texts, theme: &theme, as_json: given.has("json") };
    match norm_action.as_str() {
        "" if discover_opt.is_some() => {
            let custom = discover_opt.filter(|u| *u != "__ALL__" && !u.is_empty()).or(target.filter(|s| !s.is_empty()));
            match custom {
                Some(url) => show.discovered(&at_address(home, url)?).defer(),
                None => {
                    let _ = owner_rules_checked(home, "excluded_local_models")?;
                    show.discovered(&detected(home).defer()?).defer()
                }
            }
        }
        "" | "list" | "listar" => show.list(&all).defer(),
        "discover" | "descubrir" => {
            let custom = discover_opt.filter(|u| *u != "__ALL__" && !u.is_empty()).or(target.filter(|s| !s.is_empty()));
            match custom {
                Some(url) => show.discovered(&at_address(home, url)?).defer(),
                None => {
                    let _ = owner_rules_checked(home, "excluded_local_models")?;
                    show.discovered(&detected(home).defer()?).defer()
                }
            }
        }
        "add" | "agregar" | "anadir" | "añadir" => {
            let Some(target) = target.filter(|s| !s.is_empty()) else {
                return Err(Stop::refuse(texts, "cli_local_models_err_need_model", &[]));
            };
            let (all, name) = with_one_more(&session, home, all, target, &given)?;
            keep(&session, home, all).defer()?;
            let kept = local_models(&Session::open_checked(home)?).defer()?;
            show.added(kept.iter().find(|model| model["name"] == name.as_str()).defer()?).defer()
        }
        "remove" | "rm" | "quitar" => {
            let Some(target) = target.filter(|s| !s.is_empty()) else {
                return Err(Stop::refuse(texts, "cli_local_models_err_need_name", &[("action", "remove")]));
            };
            let name = target.trim_matches(is_space);
            let (removed, rest): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|model| model["name"] == name);
            let Some(removed) = removed.into_iter().next() else {
                return Err(Stop::refuse(texts, "cli_local_models_err_not_found", &[("name", name)]));
            };
            keep(&session, home, rest).defer()?;
            show.removed(&removed).defer()
        }
        "test" | "probar" => {
            let Some(target) = target.filter(|s| !s.is_empty()) else {
                return Err(Stop::refuse(texts, "cli_local_models_err_need_name", &[("action", "test")]));
            };
            let Some(profile) = all.iter().find(|model| model["name"] == target) else {
                return Err(Stop::refuse(texts, "cli_local_models_err_not_found", &[("name", target)]));
            };
            show.tried(&tried(profile, texts).defer()?).defer()
        }
        _ => Err(Stop::refuse(texts, "cli_local_models_err_action", &[("action", raw_action.unwrap_or(""))])),
    }
}

/// The models of one server, whichever of the two ways of asking it understands.
fn at_address(home: &Path, url: &str) -> Answer<Vec<Value>> {
    check_loopback_url(home, url)?;
    let Address { server, port, path, .. } = Address::of(url).defer()?;
    let excluded = owner_rules_checked(home, "excluded_local_models")?;
    let styles = if port == 11434 || path.starts_with("/api") { ["ollama", "openai"] } else { ["openai", "ollama"] };
    let texts = Texts::of(crate::config::language(home));
    let mut last_err = String::new();
    for style in styles {
        match served_result(&server, style, Duration::from_millis(2500), &|name| excluded.contains(&name.to_lowercase())) {
            Ok(models) => {
                let (name, label) = engine_of(port, style);
                let show = |model: &String| {
                    let mut one = shown(&Engine { name, label, url: "", style }, model);
                    one["url"] = server.clone().into();
                    one
                };
                return Ok(models.iter().map(show).collect());
            }
            Err(detail) => {
                let key = if style == "ollama" { "err_ollama_list" } else { "err_openai_list" };
                last_err = texts.with(key, &[("detail", &detail)]);
            }
        }
    }
    Err(Stop::refuse(texts, "cli_local_models_err_unreachable_url", &[("url", &server), ("error", &last_err)]))
}

fn engine_of(port: u16, style: &str) -> (&'static str, &'static str) {
    match port {
        _ if port == 11434 || style == "ollama" => ("ollama", "Ollama"),
        1234 => ("lmstudio", "LM Studio"),
        8081 => ("llamacpp", "llama.cpp"),
        _ => ("local", "Local"),
    }
}

/// The local models with a new one, and its name, matching `local_models.add_profile` check order.
fn with_one_more(session: &Session, home: &Path, mut all: Vec<Value>, model: &str, given: &Given) -> Answer<(Vec<Value>, String)> {
    let texts = session.texts;
    let model = model.trim_matches(is_space);
    if model.is_empty() || model.contains('\0') {
        return Err(Stop::refuse(texts, "cli_local_models_err_need_model", &[]));
    }
    if owner_rules_checked(home, "excluded_local_models")?.contains(&model.to_lowercase()) {
        return Err(Stop::refuse(texts, "cli_local_models_err_excluded", &[("model", model)]));
    }
    let wanted = given.one("style");
    let (engine, url, style) = match given.one("url").filter(|u| !u.is_empty()) {
        Some(url) => {
            check_loopback_url(home, url)?;
            let Address { server, port, path, .. } = Address::of(url).defer()?;
            let usual = if port == 11434 || path.starts_with("/api") { "ollama" } else { "openai" };
            let style = wanted.unwrap_or(usual);
            let url = if path.trim_end_matches('/').is_empty() { server } else { url.to_owned() };
            (engine_of(port, style).0.to_owned(), url, style.to_owned())
        }
        None => {
            let found = detected(home).defer()?;
            let Some(one) = found.iter().find(|one| one["model"] == model && wanted.is_none_or(|style| one["style"] == style)) else {
                return Err(Stop::refuse(texts, "cli_local_models_err_not_detected", &[("model", model)]));
            };
            let field = |name: &str| one[name].as_str().map(str::to_owned);
            (field("engine").defer()?, field("url").defer()?, field("style").defer()?)
        }
    };
    let is_used = |name: &str| all.iter().any(|one| one["name"] == name);
    let name = match given.one("name").filter(|n| !n.is_empty()) {
        Some(raw) => {
            let name = raw.trim_matches(is_space);
            if is_used(name) {
                return Err(Stop::refuse(texts, "cli_local_models_err_exists", &[("name", name)]));
            }
            if !is_name(name) {
                return Err(Stop::install(home, "err_local_name", &[]));
            }
            name.to_owned()
        }
        None => new_name(model, &engine, is_used).ok_or_else(|| Stop::install(home, "err_local_unique", &[]))?,
    };
    all.push(json!({"name": name, "url": url, "model": model, "style": style, "vision": given.has("vision")}));
    if !session.settings.get("local_models").is_none_or(Value::is_array) {
        return Err(Stop::Defer);
    }
    Ok((all, name))
}

fn is_name(name: &str) -> bool {
    let is_plain = name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (1..=LONGEST_NAME).contains(&name.len()) && is_plain && !TAKEN.contains(&name) && !name.starts_with("fake")
}

/// The name of the program when it is free, or one taken from the model.
fn new_name(model: &str, engine: &str, is_used: impl Fn(&str) -> bool) -> Option<String> {
    let is_free = |name: &str| !is_used(name) && !TAKEN.contains(&name) && !name.starts_with("fake");
    if matches!(engine, "ollama" | "lmstudio" | "llamacpp") && is_free(engine) {
        return Some(engine.to_owned());
    }
    let lower = model.to_lowercase();
    let words: Vec<&str> =
        lower.split(|ch: char| !ch.is_ascii_lowercase() && !ch.is_ascii_digit()).filter(|word| !word.is_empty()).collect();
    let mut slug = words.join("-");
    if slug.is_empty() {
        slug = "local".into();
    } else if slug.starts_with("fake") || TAKEN.contains(&&*slug) {
        slug = format!("m-{slug}");
    }
    let cut = |length: usize| slug[..slug.len().min(length)].trim_end_matches('-');
    let base = cut(LONGEST_NAME);
    if is_free(base) {
        return Some(base.to_owned());
    }
    (2..1000).map(|n| format!("-{n}")).map(|end| format!("{}{end}", cut(LONGEST_NAME - end.len()))).find(|name| is_free(name))
}

/// Save the local models, with a copy of the settings as they were.
fn keep(session: &Session, home: &Path, models: Vec<Value>) -> Option<()> {
    let path = home.join("config.json");
    let copy = home.join("backups").join(format!("local-models-{}.json", disk::unique().ok()?));
    let mut settings = session.settings.clone();
    settings.insert("local_models".into(), models.into());
    disk::replace(&copy, &std::fs::read(&path).ok()?).ok()?;
    save(&path, settings)
}

/// Ask a model for two letters. Nothing for a failure that only the engine can put into words.
fn tried(model: &Value, texts: &Texts) -> Option<Value> {
    let field = |name: &str| model[name].as_str();
    let (url, style) = (field("url")?, field("style")?);
    let Address { server, port, .. } = Address::of(url)?;
    let started = Instant::now();
    let told = |reachable: bool, ok: bool, reply: &str, error: Option<String>| {
        json!({
            "name": model["name"], "model": model["model"], "style": style, "url": url, "reachable": reachable, "ok": ok,
            "elapsed_s": decimals(started.elapsed().as_secs_f64(), 2), "reply": reply, "error": error,
        })
    };
    let is_ollama = style == "ollama";
    let answer = get(&server, if is_ollama { "/api/tags" } else { "/v1/models" }, Duration::from_millis(2500));
    if !answer.is_ok_and(|(status, _)| status == 200) {
        let fields = [("url", server.as_str()), ("engine", engine_of(port, style).1)];
        return Some(told(false, false, "", Some(texts.with("cli_local_models_test_unreachable", &fields))));
    }
    let mut request = json!({"model": model["model"], "messages": [{"role": "user", "content": "Reply with OK."}], "stream": false});
    if is_ollama {
        request["think"] = false.into();
        request["options"] = json!({"num_predict": 16});
    } else {
        request["max_tokens"] = 16.into();
    }
    let (status, body) = match post(url, &request.to_string(), Duration::from_secs(20)) {
        Ok(res) => res,
        Err(err) => return Some(told(true, false, "", Some(err.to_string()))),
    };
    let read = |most: u64| {
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(body, most), &mut text).map(|_| text)
    };
    if status >= 400 {
        let raw = read(300).unwrap_or_default();
        let text = String::from_utf8_lossy(&raw).trim_matches(is_space).to_owned();
        let error = if text.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}: {text}") };
        return Some(told(true, false, "", Some(error)));
    }
    if status != 200 {
        return Some(told(true, false, "", Some(format!("HTTP {status}"))));
    }
    let raw = match read(1_000_000) {
        Ok(raw) => raw,
        Err(err) => return Some(told(true, false, "", Some(err.to_string()))),
    };
    let answer: Value = match serde_json::from_slice(&raw) {
        Ok(val) => val,
        Err(err) => return Some(told(true, false, "", Some(err.to_string()))),
    };
    let reply_raw = if is_ollama {
        answer.get("message").and_then(|m| m.get("content"))
    } else {
        answer
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("message"))
            .and_then(|m| m.get("content"))
    };
    let reply_text = match reply_raw {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    };
    let reply = squeeze(reply_text.trim_matches(is_space));
    if reply.is_empty() {
        return Some(told(true, false, "", Some("empty response".into())));
    }
    Some(told(true, true, &reply.chars().take(80).collect::<String>(), None))
}

struct Show<'a> {
    texts: &'a Texts,
    theme: &'a Theme,
    as_json: bool,
}

impl Show<'_> {
    fn print(&self, value: &Value, title: &str, about: &str, lines: Vec<String>) -> Option<ExitCode> {
        if self.as_json {
            return Some(print(&pretty(value)));
        }
        let mut out = vec![self.theme.header(title, about), String::new()];
        out.extend(lines);
        Some(print(&out.join("\n")))
    }

    fn list(&self, models: &[Value]) -> Option<ExitCode> {
        let (texts, theme) = (self.texts, self.theme);
        let mut lines = Vec::new();
        if models.is_empty() {
            lines.extend([theme.nothing(texts.get("cli_local_models_empty")), String::new()]);
            lines.extend(theme.summary(texts.get("cli_local_models_empty_hint"), Tone::Muted));
        }
        for model in models {
            let [name, id, style, url] = ["name", "model", "style", "url"].map(|name| model[name].as_str().unwrap_or_default());
            let detail = [id, style, url].join(&format!(" {} ", theme.separator()));
            lines.extend(theme.row(&theme.icon(Icon::Local), name, &detail, &Row { detail_tone: Tone::Muted, ..LOOK }));
        }
        self.print(&models.into(), texts.get("cli_local_models_title"), texts.get("cli_zero_tokens"), lines)
    }

    fn discovered(&self, models: &[Value]) -> Option<ExitCode> {
        let (texts, theme) = (self.texts, self.theme);
        let mut lines = Vec::new();
        for model in models {
            let [label, id, url] = ["label", "model", "url"].map(|name| model[name].as_str().unwrap_or_default());
            let detail = format!("{id} {} {url}", theme.separator());
            lines.extend(theme.row(&theme.icon(Icon::Local), label, &detail, &Row { name_width: 10, ..LOOK }));
        }
        if models.is_empty() {
            let look = Row { name_width: 0, name_tone: Tone::Cream, detail_tone: Tone::Muted };
            lines.extend(theme.row(&theme.icon(Icon::Off), "", texts.get("cli_local_models_discover_empty"), &look));
        } else {
            lines.push(String::new());
            lines.extend(theme.summary(texts.get("cli_local_models_add_hint"), Tone::Muted));
        }
        self.print(&models.into(), texts.get("cli_local_models_discovered"), texts.get("cli_zero_tokens"), lines)
    }

    fn added(&self, model: &Value) -> Option<ExitCode> {
        let (texts, theme) = (self.texts, self.theme);
        let fields = ["name", "model", "style", "url"].map(|name| (name, model[name].as_str().unwrap_or_default()));
        let mut lines = theme.row(&theme.icon(Icon::Local), fields[0].1, &texts.with("cli_local_models_added", &fields), &LOOK);
        lines.push(String::new());
        lines.extend(theme.summary(&texts.with("cli_local_models_added_next", &fields[..1]), Tone::Muted));
        self.print(model, texts.get("cli_local_models_title"), fields[0].1, lines)
    }

    fn removed(&self, model: &Value) -> Option<ExitCode> {
        let name = model["name"].as_str()?;
        let line = self.texts.with("cli_local_models_removed", &[("name", name)]);
        self.print(model, self.texts.get("cli_local_models_title"), name, self.theme.summary(&line, Tone::Cyan))
    }

    fn tried(&self, result: &Value) -> Option<ExitCode> {
        let (texts, theme) = (self.texts, self.theme);
        let [name, reply, error] = ["name", "reply", "error"].map(|name| result[name].as_str().unwrap_or_default());
        let seconds = float(result["elapsed_s"].as_f64()?);
        let is_ok = result["ok"] == true;
        let (key, icon, look) = match is_ok {
            true => ("cli_local_models_test_ok", Icon::Local, LOOK),
            false => ("cli_local_models_test_fail", Icon::Error, Row { name_tone: Tone::Error, detail_tone: Tone::Warn, ..LOOK }),
        };
        let detail = texts.with(key, &[("secs", &seconds), ("reply", reply), ("error", error)]);
        let lines = theme.row(&theme.icon(icon), name, &detail, &look);
        let printed = self.print(result, texts.get("cli_local_models_test_title"), name, lines)?;
        Some(if is_ok { printed } else { ExitCode::from(1) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_gets_a_free_name() {
        let used = ["ollama", "qwen3-5-9b", "local"];
        let name = |model: &str, engine: &str| new_name(model, engine, |name| used.contains(&name)).unwrap();
        for (model, engine, expected) in [
            ("qwen3.5:9b", "lmstudio", "lmstudio"),
            ("qwen3.5:9b", "ollama", "qwen3-5-9b-2"),
            ("Año/x", "local", "a-o-x"),
            ("ñ", "local", "local-2"),
            ("fakery", "local", "m-fakery"),
            ("auto", "local", "m-auto"),
            ("a-very-long-name-is:cut", "local", "a-very-long-name-is"),
        ] {
            assert_eq!(name(model, engine), expected, "{model}");
        }
    }
}
