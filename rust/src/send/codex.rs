//! What Codex says about its plan. Its own server answers it, without a model or tokens.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Map, Value, json};

use super::client::native;
use super::guard::client_environment;
use super::store::Reading;
use crate::clock::utc;
use crate::json::is_set;
use crate::messages::Texts;
use crate::send::process::without_window;
use crate::text::first;

const PATIENCE: Duration = Duration::from_secs(30);

/// It goes away with the answer.
struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Codex rate limit windows plus whether the signed-in account showed any plan or credit access.
pub struct Snapshot {
    pub readings: Vec<Reading>,
    pub has_plan: bool,
}

/// Nothing is asked but who it is and what is left: the methods that spend something are never called.
pub fn read(texts: &Texts) -> Result<Snapshot, String> {
    let answer = limits(texts)?;
    let rows = readings(&answer);
    let credits = &answer["rateLimits"]["credits"];
    let has_plan = !rows.is_empty() || is_set(credits.get("hasCredits")) || is_set(credits.get("unlimited"));
    Ok(Snapshot { readings: rows, has_plan })
}

/// Nothing is asked but who it is and what is left: the methods that spend something are never called.
pub fn windows(texts: &Texts) -> Result<Vec<Reading>, String> {
    let snapshot = read(texts)?;
    if snapshot.readings.is_empty() { Err(texts.get("err_codex_no_windows").to_owned()) } else { Ok(snapshot.readings) }
}

fn limits(texts: &Texts) -> Result<Value, String> {
    let silent = || texts.get("err_codex_no_answer").to_owned();
    let mut command = Command::new(native("codex", texts)?);
    command.arg("app-server").env_clear().envs(client_environment());
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    without_window(&mut command);
    let mut server = Server(command.spawn().map_err(|error| error.to_string())?);
    let (Some(mut input), Some(output)) = (server.0.stdin.take(), server.0.stdout.take()) else { return Err(silent()) };
    let (told, lines) = channel();
    std::thread::spawn(move || {
        BufReader::new(output).split(b'\n').map_while(Result::ok).try_for_each(|line| told.send(line)).ok();
    });
    let mut say = |message: Value| tell(&mut input, &message).map_err(|_| silent());
    say(json!({"id": 1, "method": "initialize", "params": {"clientInfo": {"name": "chorastra", "version": "1"}}}))?;
    let started = Instant::now();
    let mut is_known = false;
    while let Ok(line) = lines.recv_timeout(PATIENCE.saturating_sub(started.elapsed())) {
        let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
        let failed = message.get("error").map(why);
        if message["id"] == 1 && !is_known {
            if let Some(error) = failed {
                return Err(format!("codex app-server initialize: {error}"));
            }
            say(json!({"method": "initialized"}))?;
            say(json!({"id": 2, "method": "account/rateLimits/read"}))?;
            is_known = true;
        } else if message["id"] == 2 {
            return match failed {
                Some(error) if error.contains("authentication required") => Err(texts.get("err_codex_signed_out").to_owned()),
                Some(error) => Err(format!("codex rateLimits/read: {error}")),
                None => Ok(message["result"].clone()),
            };
        }
    }
    Err(silent())
}

fn tell(input: &mut ChildStdin, message: &Value) -> std::io::Result<()> {
    writeln!(input, "{message}")?;
    input.flush()
}

fn why(error: &Value) -> String {
    let text = error["message"].as_str().map_or_else(|| error.to_string(), str::to_owned);
    first(&text, 300).to_owned()
}

/// Every limit has up to two windows. The account may have limits of its own for some models.
fn readings(answer: &Value) -> Vec<Reading> {
    let mut only = Map::new();
    let limits = match answer["rateLimitsByLimitId"].as_object().filter(|limits| !limits.is_empty()) {
        Some(limits) => limits,
        None => {
            only.insert("codex".into(), answer["rateLimits"].clone());
            &only
        }
    };
    let window = |family: &str, window: &Value| {
        let used = window["usedPercent"].as_f64()?;
        let name = match window["windowDurationMins"].as_i64() {
            Some(300) => "Five Hour Limit Remaining".to_owned(),
            Some(10_080) => "Weekly Limit Remaining".to_owned(),
            Some(minutes) => format!("{minutes} min"),
            None => "None min".to_owned(),
        };
        let resets_at = window["resetsAt"].as_f64().map(|at| utc(at as i64));
        Some(Reading { window: format!("{family} / {name}"), remaining: (100.0 - used).max(0.0), resets_at, raw: None })
    };
    let limit = |(id, limit): (&String, &Value)| {
        let own = limit.get("limitName").filter(|name| is_set(Some(name))).and_then(Value::as_str).unwrap_or(id);
        let family = if id == "codex" { "Codex".to_owned() } else { format!("Codex {own}") };
        ["primary", "secondary"].map(|slot| window(&family, &limit[slot]))
    };
    limits.iter().flat_map(limit).flatten().collect()
}

/// The models that Codex offers to choose, the best one first. Its client keeps the list and renews it by itself; without one, it
/// decides which model answers.
pub fn models() -> Vec<String> {
    type Kept = Option<(PathBuf, SystemTime, Vec<String>)>;
    static KEPT: Mutex<Kept> = Mutex::new(None);
    let Some(list) = crate::bring::place("CODEX_HOME", ".codex").map(|codex| codex.join("models_cache.json")) else { return Vec::new() };
    let Ok(at) = list.metadata().and_then(|about| about.modified()) else { return Vec::new() };
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, _, names)) = kept.as_ref().filter(|(of, was, _)| *of == list && *was == at) {
        return names.clone();
    }
    let names = std::fs::read(&list).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).map(|all| offered(&all)).unwrap_or_default();
    *kept = Some((list, at, names.clone()));
    names
}

/// The ones that its own menu shows, in its order.
fn offered(all: &Value) -> Vec<String> {
    let is_name = |name: &&str| !name.starts_with('-') && name.chars().all(|ch| ch.is_ascii_alphanumeric() || "._-".contains(ch));
    let mut shown: Vec<&Value> = all["models"].as_array().into_iter().flatten().filter(|model| model["visibility"] == "list").collect();
    shown.sort_by_key(|model| model["priority"].as_i64().unwrap_or(i64::MAX));
    shown.iter().filter_map(|model| model["slug"].as_str()).filter(is_name).map(str::to_owned).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_models_to_choose_are_those_of_its_menu() {
        let model = |slug: &str, seen: &str, priority: i64| json!({"slug": slug, "visibility": seen, "priority": priority});
        let all = json!({"models": [model("gpt-sol", "list", 3), model("gpt-astra", "list", 1), model("review", "hide", 2), model("-c", "list", 4)]});
        assert_eq!(offered(&all), ["gpt-astra", "gpt-sol"]);
        assert!(offered(&json!({"models": "?"})).is_empty() && offered(&Value::Null).is_empty());
    }

    #[test]
    fn every_limit_has_its_windows() {
        let week = json!({"usedPercent": 30, "windowDurationMins": 10080, "resetsAt": 1_893_456_000});
        let told = |answer: Value| readings(&answer).into_iter().map(|r| (r.window, r.remaining, r.resets_at)).collect::<Vec<_>>();
        let row = |name: &str, left: f64, at: Option<&str>| (name.to_owned(), left, at.map(str::to_owned));
        let date = Some("2030-01-01T00:00:00Z");
        assert_eq!(told(json!({"rateLimits": {"primary": week, "secondary": null}})), [row("Codex / Weekly Limit Remaining", 70.0, date)]);
        let short = json!({"usedPercent": 100.5, "windowDurationMins": 300});
        let many = json!({"codex": {"primary": short}, "x": {"limitName": "Spark", "secondary": {"usedPercent": 1.5, "windowDurationMins": 60}}, "y": null});
        let expected = [row("Codex / Five Hour Limit Remaining", 0.0, None), row("Codex Spark / 60 min", 98.5, None)];
        assert_eq!(told(json!({"rateLimitsByLimitId": many, "rateLimits": {"primary": week}})), expected);
        assert!(told(json!({"rateLimits": null})).is_empty() && told(Value::Null).is_empty());
    }
}
