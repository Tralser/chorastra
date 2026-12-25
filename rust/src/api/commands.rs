//! The commands that the window offers and runs. The table is the same file that the engine reads.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::chats::is_name;
use crate::commands::usage::{draw_estimates, estimate};
use crate::json::is_set;
use crate::plan::roles::Roles;
use crate::plans::{self, Provider};
use crate::send::files::real;
use crate::server::commands::{launch, run_for, slow};
use crate::server::http::Response;
use crate::session::Session;
use crate::text::{is_blank, is_space, length, lines};

static TABLE: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../../chorastra/commands.json")).unwrap_or_default());

const USUAL_PATIENCE: u64 = 60;
const NUMBER_MAX: u64 = 10_000_000;
const VALUES_MAX: usize = 12;
const LINE_MAX: usize = 500;
const VALUE_MAX: usize = 2_000;
const AREA_MAX: usize = 20_000;
/// What a client adds around a message, more or less, in characters.
const AROUND: usize = 2_000;

/// The whole table, with its texts in the language of the user and the providers that can be chosen now.
pub fn list(session: &Session, home: &Path) -> Option<Value> {
    let mut names: Vec<String> = plans::providers(session, home)?.into_iter().map(|provider| provider.name).collect();
    names.sort();
    let translate = |item: &mut Value, key: &str| {
        if let Some(text) = item[key].as_str().filter(|text| !text.is_empty()) {
            item[key] = session.texts.get(text).into();
        }
    };
    let mut commands = TABLE["commands"].clone();
    for command in commands.as_array_mut()? {
        command.as_object_mut()?.shift_remove("argv");
        for key in ["group", "title", "help"] {
            translate(command, key);
        }
        for field in command["fields"].as_array_mut()? {
            translate(field, "label");
            if field.get("choices").is_some_and(|choices| choices == "providers") {
                field["choices"] = names.clone().into();
            }
        }
    }
    Some(json!({"commands": commands, "excluded": TABLE["excluded"]}))
}

fn named(id: &str) -> Option<&'static Value> {
    let id = TABLE["older_names"][id].as_str().unwrap_or(id);
    TABLE["commands"].as_array()?.iter().find(|command| command["id"] == id)
}

/// The words of a command, once each value is right. A value never becomes an option, whatever it starts with.
pub fn build(id: &str, args: &Map<String, Value>, providers: &[&str], confirmed: bool, extra: Option<&str>) -> Option<Vec<String>> {
    let command = named(id)?;
    let fields = command["fields"].as_array()?;
    if !args.keys().all(|key| fields.iter().any(|field| field["n"] == key.as_str())) {
        return None;
    }
    let (mut options, mut places, mut gap) = (Vec::new(), Vec::new(), false);
    for field in fields {
        let values = values(field, args.get(field["n"].as_str()?), providers)?;
        if values.is_empty() && field["req"] == true {
            return None;
        }
        let Some(flag) = field["flag"].as_str() else {
            if gap && !values.is_empty() {
                return None;
            }
            gap |= values.is_empty();
            places.extend(values);
            continue;
        };
        options.extend(values.into_iter().map(|value| match field["t"] == "bool" {
            true => flag.to_owned(),
            false => format!("{flag}{}{value}", if flag.starts_with("--") { "=" } else { "" }),
        }));
    }
    let first_word = places.first().and_then(|place| place.split(is_space).find(|word| !word.is_empty()));
    if command["id"] == "plan" && matches!(first_word, Some("run" | "ejecutar")) {
        return None;
    }
    let is_for_one = || args.get("provider").and_then(Value::as_array).is_some_and(|names| names.len() == 1);
    if command["id"] == "ask" && is_set(args.get("model")) && !is_for_one() {
        return None;
    }
    options.extend(command["confirm"].as_str().filter(|_| confirmed).map(str::to_owned));
    options.extend(extra.map(str::to_owned));
    let mut words = command["argv"].as_array()?.iter().filter_map(Value::as_str).map(str::to_owned);
    let mut out = vec![words.next()?];
    out.extend(options);
    let places: Vec<String> = words.chain(places).collect();
    if !places.is_empty() {
        out.push("--".to_owned());
        out.extend(places);
    }
    Some(out)
}

/// The values of a field as they go in the command. Empty when it was left out.
fn values(field: &Value, given: Option<&Value>, providers: &[&str]) -> Option<Vec<String>> {
    let given = match given {
        None | Some(Value::Null | Value::Bool(false)) => return Some(Vec::new()),
        Some(Value::String(text)) if text.is_empty() => return Some(Vec::new()),
        Some(Value::Array(items)) if items.is_empty() => return Some(Vec::new()),
        Some(given) => given,
    };
    let is_choice = |value: &str| match &field["choices"] {
        Value::Array(choices) => choices.iter().any(|choice| choice == value),
        choices => choices == "providers" && providers.contains(&value),
    };
    let kind = field["t"].as_str()?;
    let value = match kind {
        "bool" => return (given == true).then(|| vec![String::new()]),
        "multi" => {
            let items = match given {
                Value::Array(items) => items.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?,
                given => lines(given.as_str()?),
            };
            let items = items.into_iter().filter(|item| !is_blank(item)).map(|item| clean(item, VALUE_MAX)).collect::<Option<Vec<_>>>()?;
            let is_step = |item: &str| field["flag"] != "--step" || is_number(item);
            if items.len() > VALUES_MAX || !items.iter().all(|item| (field.get("choices").is_none() || is_choice(item)) && is_step(item)) {
                return None;
            }
            return Some(match field["join"].as_str().filter(|_| !items.is_empty()) {
                Some(between) => vec![items.join(between)],
                None => items.into_iter().map(str::to_owned).collect(),
            });
        }
        "int" => {
            let text =
                given.as_u64().map(|number| number.to_string()).or_else(|| Some(given.as_str()?.trim_matches(is_space).to_owned()))?;
            let is_right = is_number(&text) && text.parse::<u64>().is_ok_and(|number| number <= NUMBER_MAX);
            return is_right.then(|| vec![text]);
        }
        "area" => clean(given.as_str()?, AREA_MAX)?,
        _ => clean(given.as_str()?, LINE_MAX)?,
    };
    let is_right = match kind {
        "choice" => is_choice(value),
        "name" => is_name(value),
        "task" => is_id(value, "T-"),
        "attempt" => is_id(value, "A-"),
        "folder" => return Some(vec![real(Path::new(value)).filter(|folder| folder.is_dir())?.to_str()?.to_owned()]),
        // How the words of a command are told apart depends on the system, so the engine does it.
        "words" => false,
        _ => true,
    };
    is_right.then(|| vec![value.to_owned()])
}

fn clean(text: &str, longest: usize) -> Option<&str> {
    let text = text.trim_matches(is_space);
    let is_wrong = |ch: char| ch == '\x7f' || (ch < ' ' && (longest <= LINE_MAX || !matches!(ch, '\t' | '\n')));
    (length(text) <= longest && !text.contains(is_wrong)).then_some(text)
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_id(text: &str, start: &str) -> bool {
    let is_right =
        |rest: &str| (1..=40).contains(&rest.len()) && rest.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    text.strip_prefix(start).is_some_and(is_right)
}

/// Whether it spends a plan or cannot be undone, with these values.
fn has_risk(command: &Value, args: &Map<String, Value>) -> bool {
    let Some(condition) = command.get("risk_if") else { return !command["risk"].is_null() };
    let value = condition[0].as_str().and_then(|name| args.get(name));
    condition[1].as_array().map_or_else(|| is_set(value), |risky| value.is_some_and(|value| risky.contains(value)))
}

/// Run a command. One with a risk is only described until the user confirms it.
pub fn run(home: &Path, body: &[u8]) -> Option<Response> {
    let asked: Map<String, Value> = serde_json::from_slice(body).ok()?;
    let none = Map::new();
    let args = match asked.get("args") {
        None | Some(Value::Null) => &none,
        Some(args) => args.as_object()?,
    };
    let id = asked.get("id")?.as_str()?;
    let (command, confirmed) = (named(id)?, asked.get("confirm") == Some(&Value::Bool(true)));
    let session = Session::open(home)?;
    let providers = plans::providers(&session, home)?;
    let names: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
    let words = build(id, args, &names, confirmed, None)?;
    if command["id"] == "delegate" && is_set(args.get("tests")) {
        return None;
    }
    let patience = Duration::from_secs(command.get("timeout").map_or(Some(USUAL_PATIENCE), Value::as_u64)?);
    let described = !confirmed && has_risk(command, args);
    if !described && command["run"] == "launch" {
        return launch(home, &words);
    }
    let words = match (described, command["preview"].as_str()) {
        (false, _) | (true, Some("dry")) => words,
        (true, Some("estimar")) => build(id, args, &names, false, Some("--estimate"))?,
        (true, preview) => {
            let text = if preview.is_some() {
                expected(&session, home, command, args, &providers)?
            } else {
                session.texts.get("cmd_preview_spends_quota").into()
            };
            return Some(describe(&session, command, &text));
        }
    };
    // Only the engine knows what else has to be confirmed before a plan runs.
    if described && command["id"] == "plan-run" {
        return None;
    }
    Some(match run_for(home, &words, patience)? {
        None => slow(home),
        Some((_, said)) if described => describe(&session, command, &said),
        Some((code, said)) => Response::json(200, &json!({"rc": code, "ok": code == 0, "out": said})),
    })
}

fn describe(session: &Session, command: &Value, preview: &str) -> Response {
    let title = session.texts.get(command["title"].as_str().unwrap_or_default());
    Response::json(200, &json!({"confirm": true, "risk": command["risk"], "title": title, "preview": preview}))
}

/// What a command would spend, without asking any model.
fn expected(session: &Session, home: &Path, command: &Value, args: &Map<String, Value>, providers: &[Provider]) -> Option<String> {
    let given = |at: usize| command["est"][at].as_str().and_then(|name| args.get(name));
    // These read the answers of the task, and the engine measures them.
    if command["id"] == "follow" {
        return None;
    }
    let mut names: Vec<&str> = match given(0) {
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        name => name.and_then(Value::as_str).filter(|name| !name.is_empty()).into_iter().collect(),
    };
    let roles;
    if names.is_empty() && command["id"] == "plan" {
        let project = args.get("project").and_then(Value::as_str).filter(|name| !name.is_empty());
        roles = Roles::of(home, project.unwrap_or("general"))?;
        names.extend(roles.chain.first().map(String::as_str));
    }
    let chars = given(1).and_then(Value::as_str).map_or(0, length) + AROUND;
    let known = names.iter().filter_map(|name| providers.iter().find(|provider| provider.name == *name));
    let rows = known.map(|provider| estimate(&session.db, provider, chars)).collect::<Option<Vec<_>>>()?;
    Some(if rows.is_empty() { session.texts.get("cmd_est_by_rule").to_owned() } else { draw_estimates(&rows, session.texts) })
}
