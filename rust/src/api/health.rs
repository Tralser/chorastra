//! Whether everything is ready, as the window shows it, and the notes that wait for the user.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::clock::now;
use crate::commands::check::{State, system};
use crate::db::Cell;
use crate::json::{is_set, python, record};
use crate::messages::Texts;
use crate::plans::{self, Provider};
use crate::send::client::local_model;
use crate::send::local::is_up;
use crate::send::route::short;
use crate::session::Session;
use crate::text::is_space;

pub fn health(session: &Session, home: &Path) -> Option<Value> {
    let (db, texts) = (&session.db, session.texts);
    let providers = plans::providers(session, home)?;
    let mut parts: Vec<_> = system(session, &providers)?
        .into_iter()
        .map(|fact| (fact.part, fact.state, texts.get(&format!("health_what_{}", fact.part)).to_owned(), fact.detail))
        .collect();
    if let Some(quality) = parts.iter_mut().find(|part| part.0 == "quality" && part.1 == State::Warned) {
        quality.3 += texts.get("health_quality_hint");
    }
    let rest = parts.split_off(1);
    // A server that is not running takes a moment to know, so all of them are asked at the same time.
    let running: Vec<Option<bool>> = std::thread::scope(|scope| {
        let ask = |provider: &Provider| {
            let (url, style, _) = local_model(session, &provider.name)?;
            Some(scope.spawn(move || is_up(&url, &style)))
        };
        let asked: Vec<_> = providers.iter().map(|provider| if provider.commercial { None } else { ask(provider) }).collect();
        asked.into_iter().map(|answer| answer?.join().ok()).collect()
    });
    let (mut usable, mut launched) = (Vec::new(), Vec::new());
    for (provider, running) in providers.iter().zip(running) {
        let name = provider.name.as_str();
        let what = texts.with(if provider.commercial { "health_what_provider" } else { "health_what_local" }, &[("name", name)]);
        let (is_usable, detail) = if provider.commercial {
            plan(session, provider)?
        } else {
            let launcher = plans::launcher(session, home, name)?;
            let is_ready = launcher.as_ref().is_some_and(|script| script.is_file());
            launched.extend(launcher.filter(|_| running == Some(true) || is_ready).map(|_| name));
            let key = match (running?, is_ready) {
                (true, _) => "health_local_up",
                (_, true) => "health_local_ondemand",
                _ => "health_local_down",
            };
            (key != "health_local_down", texts.get(key).to_owned())
        };
        usable.extend(is_usable.then_some(name));
        parts.push(("provider", State::warned(!is_usable), what, detail));
    }
    let mut turns = String::new();
    // The launched servers take turns, so they count as one.
    if launched.len() > 1 {
        usable.retain(|name| !launched.contains(name));
        usable.push(launched[0]);
        turns = texts.with("health_strata_one_at_a_time", &[("names", &launched.join(texts.get("health_or_word")))]);
    }
    let named = if usable.is_empty() { texts.get("health_none_word").to_owned() } else { usable.join(", ") };
    let detail = texts.count_with("health_council_detail", usable.len() as i64, &[("providers", &named), ("strata", &turns)]);
    parts.push(("council", State::warned(usable.len() < 2), texts.get("health_what_council").to_owned(), detail));
    parts.extend(rest);
    let show = |(_, state, what, detail): (_, State, String, String)| {
        let state = match state {
            State::Good => "ok",
            State::Warned => "aviso",
            State::Wrong => "fallo",
        };
        json!({"s": state, "what": what, "detail": detail})
    };
    let notes = db.query("SELECT id, kind, project, source, text FROM notes WHERE state='proposed' ORDER BY id", &[]).ok()?;
    let notes: Option<Vec<Map<String, Value>>> =
        notes.iter().map(|row: &Vec<Cell>| record(&["id", "kind", "project", "source", "text"], row)).collect();
    Some(json!({"checks": parts.into_iter().map(show).collect::<Vec<_>>(), "pending": notes?}))
}

/// Whether a plan can be used, and what is known about it.
fn plan(session: &Session, provider: &Provider) -> Option<(bool, String)> {
    let texts = session.texts;
    if !plans::installed(provider.client?) {
        return Some((false, texts.get("health_not_in_path").to_owned()));
    }
    let account = plans::account(&session.db, &provider.account)?;
    let label = match account.as_ref().map(|account| &account.0).filter(|label| is_set(Some(label))) {
        Some(label) => texts.with("health_account_labeled", &[("label", label.as_str()?)]),
        None => texts.get("health_account_undeclared").to_owned(),
    };
    let plan = plans::plan(&session.db, provider, account.map_or(0.0, |account| account.2), now())?;
    let Some(left) = plan.remaining else {
        let fields = [("quota", texts.get("health_no_quota_obs")), ("label", &label)];
        return Some((true, texts.with("health_available_detail", &fields)));
    };
    let (amount, window) = (short(left), window(plan.window.as_str().unwrap_or_default(), texts));
    let fields = [("rem:g", amount.as_str()), ("win", &window)];
    if left < session.reserve()? {
        let least = python(session.settings.get("quota_reserve_pct").unwrap_or(&5.into()));
        return Some((false, texts.with("health_in_reserve", &[&fields[..], &[("pct", &least), ("label", &label)]].concat())));
    }
    let quota = texts.with("health_quota_remaining", &fields);
    Some((true, texts.with("health_available_detail", &[("quota", &quota), ("label", &label)])))
}

/// The name of a window of a plan, in the language of the user when it is a known one.
fn window(name: &str, texts: &Texts) -> String {
    let (before, last) = name.rsplit_once(" / ").unwrap_or(("", name));
    let key = match last.trim_matches(is_space).to_lowercase().as_str() {
        "weekly limit remaining" | "semanal" => "models_window_weekly",
        "five hour limit remaining" | "5 horas" => "models_window_five_hours",
        "cuota" | "" => "cli_quota_word",
        _ => return name.to_owned(),
    };
    let before = before.trim_matches(is_space);
    if before.is_empty() { texts.get(key).to_owned() } else { format!("{before} / {}", texts.get(key)) }
}
