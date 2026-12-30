//! The commands that the window offers and runs.

use std::path::Path;
use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::{ApiAnswer, ApiErr};
use crate::chats::is_name;
use crate::commands::delegate::parse_test_command_checked;
use crate::commands::follow::review_prompt;
use crate::commands::usage::{draw_estimates, estimate};
use crate::json::{is_set, line, object};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plan::roles::Roles;
use crate::plans::{self, Provider};
use crate::send::files::real;
use crate::server::commands::{launch, run_for, slow};
use crate::server::http::Response;
use crate::session::Session;
use crate::text::{is_blank, is_space, length, lines};

static TABLE: LazyLock<Value> =
    LazyLock::new(|| crate::assets::text("commands.json").and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default());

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

fn label<'a>(field: &'a Value, texts: &'a Texts) -> &'a str {
    let key = field["label"].as_str().unwrap_or_default();
    let translated = texts.get(key);
    if translated.is_empty() { key } else { translated }
}

/// Checked version of `build` returning Python-identical `400` validation errors.
pub fn build_checked(
    id: &str,
    args: &Map<String, Value>,
    providers: &[&str],
    confirmed: bool,
    extra: Option<&str>,
    texts: &Texts,
) -> ApiAnswer<Vec<String>> {
    let Some(command) = named(id) else {
        return Err(ApiErr::bad(texts, "cmd_err_unknown_action", &[]));
    };
    let fields = command["fields"].as_array().or_unexpected()?;
    let mut unknown: Vec<&str> = args.keys().map(String::as_str).filter(|key| !fields.iter().any(|field| field["n"] == *key)).collect();
    if !unknown.is_empty() {
        unknown.sort_unstable();
        return Err(ApiErr::bad(texts, "cmd_err_unknown_fields", &[("fields", &unknown.join(", "))]));
    }
    let (mut options, mut places, mut gap) = (Vec::new(), Vec::new(), false);
    for field in fields {
        let vals = values_checked(field, args.get(field["n"].as_str().or_unexpected()?), providers, texts)?;
        if vals.is_empty() && field["req"] == true {
            return Err(ApiErr::bad(texts, "cmd_err_missing", &[("label", label(field, texts))]));
        }
        let Some(flag) = field["flag"].as_str() else {
            if gap && !vals.is_empty() {
                return Err(ApiErr::bad(texts, "cmd_err_missing_prev", &[("label", label(field, texts))]));
            }
            gap |= vals.is_empty();
            places.extend(vals);
            continue;
        };
        options.extend(vals.into_iter().map(|value| match field["t"] == "bool" {
            true => flag.to_owned(),
            false => format!("{flag}{}{value}", if flag.starts_with("--") { "=" } else { "" }),
        }));
    }
    let first_word = places.first().and_then(|place| place.split(is_space).find(|word| !word.is_empty()));
    if command["id"] == "plan" && matches!(first_word, Some("run" | "ejecutar")) {
        return Err(ApiErr::bad(texts, "cmd_err_plan_objective", &[]));
    }
    let is_for_one = || args.get("provider").and_then(Value::as_array).is_some_and(|names| names.len() == 1);
    if command["id"] == "ask" && is_set(args.get("model")) && !is_for_one() {
        return Err(ApiErr::bad(texts, "cmd_err_model_single_provider", &[]));
    }
    options.extend(command["confirm"].as_str().filter(|_| confirmed).map(str::to_owned));
    options.extend(extra.map(str::to_owned));
    let mut words = command["argv"].as_array().or_unexpected()?.iter().filter_map(Value::as_str).map(str::to_owned);
    let mut out = vec![words.next().or_unexpected()?];
    out.extend(options);
    let places: Vec<String> = words.chain(places).collect();
    if !places.is_empty() {
        out.push("--".to_owned());
        out.extend(places);
    }
    Ok(out)
}

/// The values of a field as they go in the command. Empty when it was left out.
fn values_checked(field: &Value, given: Option<&Value>, providers: &[&str], texts: &Texts) -> ApiAnswer<Vec<String>> {
    let given = match given {
        None | Some(Value::Null | Value::Bool(false)) => return Ok(Vec::new()),
        Some(Value::String(text)) if text.is_empty() => return Ok(Vec::new()),
        Some(Value::Array(items)) if items.is_empty() => return Ok(Vec::new()),
        Some(given) => given,
    };
    let lbl = label(field, texts);
    let is_choice = |value: &str| match &field["choices"] {
        Value::Array(choices) => choices.iter().any(|choice| choice == value),
        choices => choices == "providers" && providers.contains(&value),
    };
    let kind = field["t"].as_str().or_unexpected()?;
    let value = match kind {
        "bool" => {
            return if given == true {
                Ok(vec![String::new()])
            } else {
                Err(ApiErr::bad(texts, "cmd_err_bool_expected", &[("label", lbl)]))
            };
        }
        "multi" => {
            let mut items = Vec::new();
            let told;
            match given {
                Value::Number(_) | Value::Bool(_) => {
                    told = if given == true { "True".to_owned() } else { given.to_string() };
                    items.push(clean_checked(&told, VALUE_MAX, lbl, texts)?);
                }
                Value::Array(raw) => {
                    for item in raw {
                        let Some(s) = item.as_str() else {
                            return Err(ApiErr::bad(texts, "cmd_err_text_expected", &[("label", lbl)]));
                        };
                        if !is_blank(s) {
                            items.push(clean_checked(s, VALUE_MAX, lbl, texts)?);
                        }
                    }
                }
                Value::String(s) => {
                    for item in lines(s) {
                        if !is_blank(item) {
                            items.push(clean_checked(item, VALUE_MAX, lbl, texts)?);
                        }
                    }
                }
                _ => return Err(ApiErr::bad(texts, "cmd_err_text_expected", &[("label", lbl)])),
            }
            if items.len() > VALUES_MAX {
                return Err(ApiErr::bad(texts, "cmd_err_too_many", &[("label", lbl)]));
            }
            if field.get("choices").is_some_and(|c| !c.is_null()) && items.iter().any(|item| !is_choice(item)) {
                return Err(ApiErr::bad(texts, "cmd_err_invalid_choice", &[("label", lbl)]));
            }
            if matches!(field["flag"].as_str(), Some("--step" | "--paso")) && items.iter().any(|item| !is_number(item)) {
                return Err(ApiErr::bad(texts, "cmd_err_steps_numbers", &[]));
            }
            return Ok(match field["join"].as_str().filter(|_| !items.is_empty()) {
                Some(between) => vec![items.join(between)],
                None => items.into_iter().map(str::to_owned).collect(),
            });
        }
        "int" => {
            let text = match given {
                Value::Number(n) => n.as_u64().map(|v| v.to_string()).unwrap_or_default(),
                Value::String(s) => s.trim_matches(is_space).to_owned(),
                _ => String::new(),
            };
            if !is_number(&text) || text.parse::<u64>().map_or(true, |n| n > NUMBER_MAX) {
                return Err(ApiErr::bad(texts, "cmd_err_int_expected", &[("label", lbl)]));
            }
            return Ok(vec![text]);
        }
        "area" => {
            let Some(s) = given.as_str() else {
                return Err(ApiErr::bad(texts, "cmd_err_text_expected", &[("label", lbl)]));
            };
            clean_checked(s, AREA_MAX, lbl, texts)?
        }
        _ => {
            let Some(s) = given.as_str() else {
                return Err(ApiErr::bad(texts, "cmd_err_text_expected", &[("label", lbl)]));
            };
            clean_checked(s, LINE_MAX, lbl, texts)?
        }
    };
    match kind {
        "choice" if !is_choice(value) => Err(ApiErr::bad(texts, "cmd_err_invalid_choice", &[("label", lbl)])),
        "name" if !is_name(value) => Err(ApiErr::bad(texts, "cmd_err_invalid_name", &[("label", lbl)])),
        "task" if !is_id(value, "T-") => Err(ApiErr::bad(texts, "cmd_err_invalid_task", &[])),
        "attempt" if !is_id(value, "A-") => Err(ApiErr::bad(texts, "cmd_err_invalid_attempt", &[])),
        "folder" => {
            let Some(folder) = real(Path::new(value)).filter(|folder| folder.is_dir()) else {
                return Err(ApiErr::bad(texts, "cmd_err_folder_missing", &[("label", lbl)]));
            };
            Ok(vec![folder.to_str().or_unexpected()?.to_owned()])
        }
        _ => Ok(vec![value.to_owned()]),
    }
}

fn clean_checked<'a>(text: &'a str, longest: usize, lbl: &str, texts: &Texts) -> ApiAnswer<&'a str> {
    let text = text.trim_matches(is_space);
    let is_wrong = |ch: char| ch == '\x7f' || (ch < ' ' && (longest <= LINE_MAX || !matches!(ch, '\t' | '\n')));
    if length(text) > longest || text.contains(is_wrong) {
        return Err(ApiErr::bad(texts, "cmd_err_text_invalid", &[("label", lbl)]));
    }
    Ok(text)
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
pub fn run(home: &Path, asked: &Map<String, Value>) -> ApiAnswer<Response> {
    let session = super::open_session(home)?;
    let texts = session.texts;
    let id = asked.get("id").and_then(Value::as_str).unwrap_or_default();
    let Some(command) = named(id) else {
        return Err(ApiErr::bad(texts, "cmd_err_unknown_action", &[]));
    };
    let none = Map::new();
    let args = match asked.get("args") {
        other if !is_set(other) => &none,
        Some(Value::Object(map)) => map,
        _ => return Err(ApiErr::bad(texts, "cmd_err_args_object", &[])),
    };
    let confirmed = asked.get("confirm") == Some(&Value::Bool(true));
    let providers = plans::providers_checked(&session, home)?;
    let names: Vec<&str> = providers.iter().map(|provider| provider.name.as_str()).collect();
    let words = build_checked(id, args, &names, confirmed, None, texts)?;
    let tests = match args.get("tests").filter(|tests| command["id"] == "delegate" && is_set(Some(tests))) {
        Some(tests) => Some(parse_test_command_checked(home, tests.as_str().or_unexpected()?)?),
        None => None,
    };
    let patience = Duration::from_secs(command.get("timeout").map_or(Some(USUAL_PATIENCE), Value::as_u64).or_unexpected()?);
    let described = !confirmed && has_risk(command, args);
    if !described && command["run"] == "launch" {
        return launch(home, &words);
    }
    let words = match (described, command["preview"].as_str()) {
        (false, _) | (true, Some("dry")) => words,
        (true, Some("estimar")) => build_checked(id, args, &names, false, Some("--estimate"), texts)?,
        (true, preview) => {
            let mut text = if preview.is_some() {
                expected(&session, home, command, args, &providers)?
            } else {
                texts.get("cmd_preview_spends_quota").into()
            };
            if let Some(tests) = tests {
                text += "\n";
                text += &texts.with("sec_delegate_test_preview", &[("argv", &line(&json!(tests)))]);
            }
            return Ok(describe(&session, command, &text));
        }
    };
    Ok(match run_for(home, &words, patience).or_unexpected()? {
        None => slow(home),
        Some((_, said)) if described => describe_dry(&session, home, id, command, args, &said),
        Some((code, said)) => Response::json(200, &json!({"rc": code, "ok": code == 0, "out": said})),
    })
}

fn describe(session: &Session, command: &Value, preview: &str) -> Response {
    let title = session.texts.get(command["title"].as_str().unwrap_or_default());
    Response::json(200, &json!({"confirm": true, "risk": command["risk"], "title": title, "preview": preview}))
}

fn describe_dry(session: &Session, home: &Path, id: &str, command: &Value, args: &Map<String, Value>, preview: &str) -> Response {
    let title = session.texts.get(command["title"].as_str().unwrap_or_default());
    let mut payload = json!({"confirm": true, "risk": command["risk"], "title": title, "preview": preview});
    if id == "plan-run"
        && let Some(tid) = args.get("tarea").and_then(Value::as_str)
    {
        let steps: Vec<i64> = args
            .get("paso")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| match item {
                        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => s.parse().ok(),
                        Value::Number(n) => n.as_i64().filter(|&v| v >= 0),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let chosen = (!steps.is_empty()).then_some(steps.as_slice());
        if let Some(map) = payload.as_object_mut() {
            if !crate::commands::plan_run::spend_warnings_for(session, home, tid, chosen).is_empty() {
                map.insert("confirm_spend_required".to_owned(), true.into());
            }
            if crate::commands::plan_run::has_invalid_steps(session, tid, chosen) {
                map.insert("skip_invalid_required".to_owned(), true.into());
            }
        }
    }
    Response::json(200, &payload)
}

/// What a command would spend, without asking any model.
fn expected(session: &Session, home: &Path, command: &Value, args: &Map<String, Value>, providers: &[Provider]) -> Answer<String> {
    let given = |at: usize| command["est"][at].as_str().and_then(|name| args.get(name));
    let mut names: Vec<&str> = match given(0) {
        Some(Value::Array(names)) => names.iter().filter_map(Value::as_str).collect(),
        name => name.and_then(Value::as_str).filter(|name| !name.is_empty()).into_iter().collect(),
    };
    let roles;
    if names.is_empty() && command["id"] == "plan" {
        let project = args.get("project").and_then(Value::as_str).filter(|name| !name.is_empty());
        roles = Roles::of(home, project.unwrap_or("general")).or_unexpected()?;
        names.extend(roles.chain.first().map(String::as_str));
    }
    let word = |name: &str| args.get(name).and_then(Value::as_str).filter(|word| !word.is_empty());
    let mut chars = given(1).and_then(Value::as_str).map_or(0, length) + AROUND;
    if let (true, Some(task), Some(op @ ("critique" | "synthesize"))) = (command["id"] == "follow", word("tarea"), word("op")) {
        let rows = session.db.query("SELECT objective, meta FROM tasks WHERE id=?", &[task.into()]).or_unexpected()?;
        if let Some(row) = rows.first() {
            let about = object(&row[1]).or_unexpected()?;
            match review_prompt(session, home, op, task, row[0].text(), &about, !is_set(args.get("no_context"))) {
                Ok(prompt) => chars = length(&prompt),
                Err(Stop::Refuse(_)) => {}
                Err(stop) => return Err(stop),
            }
        }
    }
    let known = names.iter().filter_map(|name| providers.iter().find(|provider| provider.name == *name));
    let rows = known.map(|provider| estimate(&session.db, provider, chars)).collect::<Option<Vec<_>>>().or_unexpected()?;
    Ok(if rows.is_empty() { session.texts.get("cmd_est_by_rule").to_owned() } else { draw_estimates(&rows, session.texts) })
}
