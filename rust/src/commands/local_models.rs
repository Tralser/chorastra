//! `chorastra local-models`: the models on this computer. They are found, kept in the settings and tried here.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::given::Given;
use super::print;
use super::settings::save;
use crate::config::owner_rules;
use crate::disk;
use crate::json::{float, pretty};
use crate::messages::Texts;
use crate::send::local::{self, get, post};
use crate::session::Session;
use crate::setup::{Engine, detected, local_models, served, shown};
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{decimals, is_space, squeeze};

const LOOK: Row = Row { name_width: 12, name_tone: Tone::Cyan, detail_tone: Tone::Cream };
/// Names that mean another provider, or that a model could be taken for.
const TAKEN: [&str; 5] = ["codex", "claude", "agy", "agy-claude", "auto"];
const LONGEST_NAME: usize = 20;

pub fn models(words: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let known = [
        ("--name", "name", true),
        ("--url", "url", true),
        ("--style", "style", true),
        ("--vision", "vision", false),
        ("--json", "json", false),
    ];
    // `--discover` may come without an address, and only then is it read here.
    let discovers = words.contains(&"--discover");
    let words: Vec<&str> = words.iter().copied().filter(|word| *word != "--discover").collect();
    let given = Given::parse(&words, 0..=2, &known)?;
    let session = Session::open(home)?;
    let all = local_models(&session)?;
    let action = given.places.first().map(|word| word.trim_matches(is_space).to_lowercase());
    if discovers && action.is_some() {
        return None;
    }
    let target = given.places.get(1).copied();
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let show = Show { texts, theme: &theme, as_json: given.has("json") };
    match action.as_deref() {
        None if discovers => show.discovered(&detected(home)?),
        None | Some("list" | "listar") => show.list(&all),
        Some("discover" | "descubrir") => match target {
            Some(url) => show.discovered(&at_address(home, url)?),
            None => show.discovered(&detected(home)?),
        },
        Some("add" | "agregar" | "anadir" | "añadir") => {
            let (all, name) = with_one_more(&session, home, all, target?, &given)?;
            keep(&session, home, all)?;
            let kept = local_models(&Session::open(home)?)?;
            show.added(kept.iter().find(|model| model["name"] == name.as_str())?)
        }
        Some("remove" | "rm" | "quitar") => {
            let name = target?.trim_matches(is_space);
            let (removed, rest): (Vec<Value>, Vec<Value>) = all.into_iter().partition(|model| model["name"] == name);
            let removed = removed.into_iter().next()?;
            keep(&session, home, rest)?;
            show.removed(&removed)
        }
        Some("test" | "probar") => {
            let name = target?;
            show.tried(&tried(all.iter().find(|model| model["name"] == name)?, texts)?)
        }
        Some(_) => None,
    }
}

/// The models of one server, whichever of the two ways of asking it understands.
fn at_address(home: &Path, url: &str) -> Option<Vec<Value>> {
    let (server, port, path) = local::parts(url)?;
    let excluded = owner_rules(home, "excluded_local_models")?;
    let ask = |style| served(server, style, Duration::from_millis(2500), &|name| excluded.contains(&name.to_lowercase()));
    let styles = if port == 11434 || path.starts_with("/api") { ["ollama", "openai"] } else { ["openai", "ollama"] };
    let (style, models) = styles.into_iter().find_map(|style| Some((style, ask(style)?)))?;
    let (name, label) = engine_of(port, style);
    let url = server.to_owned();
    let show = |model: &String| {
        let mut one = shown(&Engine { name, label, url: "", style }, model);
        one["url"] = url.clone().into();
        one
    };
    Some(models.iter().map(show).collect())
}

fn engine_of(port: u16, style: &str) -> (&'static str, &'static str) {
    match port {
        _ if port == 11434 || style == "ollama" => ("ollama", "Ollama"),
        1234 => ("lmstudio", "LM Studio"),
        8081 => ("llamacpp", "llama.cpp"),
        _ => ("local", "Local"),
    }
}

/// The local models with a new one, and its name. Nothing for one that cannot be added.
fn with_one_more(session: &Session, home: &Path, mut all: Vec<Value>, model: &str, given: &Given) -> Option<(Vec<Value>, String)> {
    let model = model.trim_matches(is_space);
    if model.is_empty() || owner_rules(home, "excluded_local_models")?.contains(&model.to_lowercase()) {
        return None;
    }
    let wanted = given.one("style");
    if wanted.is_some_and(|style| !matches!(style, "ollama" | "openai")) {
        return None;
    }
    let (engine, url, style) = match given.one("url") {
        Some(url) => {
            let (server, port, path) = local::parts(url)?;
            let usual = if port == 11434 || path.starts_with("/api") { "ollama" } else { "openai" };
            let style = wanted.unwrap_or(usual);
            let url = if path.trim_end_matches('/').is_empty() { server } else { url };
            (engine_of(port, style).0.to_owned(), url.to_owned(), style.to_owned())
        }
        None => {
            let found = detected(home)?;
            let one = found.iter().find(|one| one["model"] == model && wanted.is_none_or(|style| one["style"] == style))?;
            let field = |name: &str| one[name].as_str().map(str::to_owned);
            (field("engine")?, field("url")?, field("style")?)
        }
    };
    let is_used = |name: &str| all.iter().any(|one| one["name"] == name);
    let name = match given.one("name") {
        Some(name) => Some(name.trim_matches(is_space).to_owned()).filter(|name| is_name(name) && !is_used(name))?,
        None => new_name(model, &engine, is_used)?,
    };
    all.push(json!({"name": name, "url": url, "model": model, "style": style, "vision": given.has("vision")}));
    session.settings.get("local_models").is_none_or(Value::is_array).then_some((all, name))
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
    let (server, port, _) = local::parts(url)?;
    let started = Instant::now();
    let told = |reachable: bool, ok: bool, reply: &str, error: Option<String>| {
        json!({
            "name": model["name"], "model": model["model"], "style": style, "url": url, "reachable": reachable, "ok": ok,
            "elapsed_s": decimals(started.elapsed().as_secs_f64(), 2), "reply": reply, "error": error,
        })
    };
    let is_ollama = style == "ollama";
    let answer = get(server, if is_ollama { "/api/tags" } else { "/v1/models" }, Duration::from_millis(2500));
    if !answer.is_ok_and(|(status, _)| status == 200) {
        let fields = [("url", server), ("engine", engine_of(port, style).1)];
        return Some(told(false, false, "", Some(texts.with("cli_local_models_test_unreachable", &fields))));
    }
    let mut request = json!({"model": model["model"], "messages": [{"role": "user", "content": "Reply with OK."}], "stream": false});
    if is_ollama {
        request["think"] = false.into();
        request["options"] = json!({"num_predict": 16});
    } else {
        request["max_tokens"] = 16.into();
    }
    let (status, body) = post(url, &request.to_string(), Duration::from_secs(20)).ok()?;
    let read = |most: u64| {
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut std::io::Read::take(body, most), &mut text).ok().map(|_| text)
    };
    if status >= 400 {
        let text = String::from_utf8_lossy(&read(300)?).trim_matches(is_space).to_owned();
        let error = if text.is_empty() { format!("HTTP {status}") } else { format!("HTTP {status}: {text}") };
        return Some(told(true, false, "", Some(error)));
    }
    let answer: Value = serde_json::from_slice(&read(1_000_000)?).ok().filter(|_| status == 200)?;
    let reply = if is_ollama { &answer["message"] } else { &answer["choices"][0]["message"] };
    let reply = squeeze(reply["content"].as_str()?);
    (!reply.is_empty()).then(|| told(true, true, &reply.chars().take(80).collect::<String>(), None))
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
