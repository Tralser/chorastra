//! `chorastra reassign`: another provider gets the message of an attempt that failed. The answers that a task already has
//! stay, and the attempt that failed too.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::ask::Notes;
use super::follow::{ended, patience};
use super::given::Given;
use super::{model_name, refuse};
use crate::config;
use crate::json::{is_set, object};
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::plans;
use crate::send::checks;
use crate::send::client::{Client, Content, choose_model_for_provider};
use crate::send::guard::Around;
use crate::send::images;
use crate::send::progress::{Progress, Work};
use crate::send::run::{self, Attempt, Task};
use crate::send::{process, store};
use crate::session::Session;
use crate::term::Theme;

const TERMINAL: [&str; 6] = ["succeeded", "failed", "rate_limited", "timeout", "cancelled", "interrupted"];

pub fn reassign(words: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    match reassign_checked(words, home, plain, &mut notes) {
        Ok(code) => Some(code),
        Err(Stop::Defer) => None,
        Err(Stop::Refuse(why)) => {
            notes.say();
            Some(refuse(&why, Texts::of(config::language(home)), plain))
        }
    }
}

fn reassign_checked(words: &[&str], home: &Path, plain: bool, notes: &mut Notes) -> Answer<ExitCode> {
    let known = [
        ("--to", "to", true),
        ("--attempt", "attempt", true),
        ("-m", "model", true),
        ("--model", "model", true),
        ("--timeout", "timeout", true),
        ("--json", "json", false),
        ("--use-reserve", "reserve", false),
        ("--allow-self", "allow_self", false),
    ];
    let given = Given::parse_raw(words, 1..=1, &known).defer()?;
    let to = given.one("to").defer()?;
    if let Some(raw) = given.one("timeout") {
        super::ask_args::seconds(raw).defer()?;
    }
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let around = Around::look_checked(&session.db, home)?;
    let task = given.places[0];
    let rows = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]).defer()?;
    let Some(row) = rows.first() else {
        return Err(Stop::refuse(texts, "cli_err_task_not_found", &[("task", task)]));
    };
    let (kind, about) = (row[0].text(), object(&row[1]).defer()?);
    let Some(prompt) = about.get("prompt").and_then(Value::as_str) else {
        return Err(Stop::refuse(texts, "cli_err_task_no_prompt", &[]));
    };
    let effort = about.get("effort").filter(|effort| !effort.is_null()).map_or(Some(None), |effort| effort.as_str().map(Some)).defer()?;
    let data = about.get("data").map_or(Some("personal"), Value::as_str).defer()?;

    let known_providers = plans::providers_checked(&session, home)?;
    let provider = checks::resolve_provider_checked(&session, home, &known_providers, to)?;
    let kept =
        about.get("images").filter(|images| is_set(Some(images))).map_or(Some(&[][..]), |all| all.as_array().map(Vec::as_slice)).defer()?;
    plans::check_vision(&session, &provider, kept.len())?;
    if !provider.name.starts_with("fake") {
        plans::admit_checked(&session, &provider, data, kept.len(), false)?;
        checks::pre_send_checked(
            &session,
            home,
            &around,
            &provider,
            given.has("reserve"),
            given.has("allow_self"),
            1,
            0,
            &mut notes.lines,
        )?;
    }

    let sql = "SELECT id, provider, status, superseded_by IS NOT NULL FROM attempts WHERE task_id=? ORDER BY rowid";
    let attempts = session.db.query(sql, &[task.into()]).defer()?;
    let is_wanted = |row: &&crate::db::Row| match given.one("attempt").filter(|s| !s.is_empty()) {
        Some(id) => row[0].text() == id,
        None => row[2].text() != "succeeded" && row[3].int() == 0,
    };
    let pending: Vec<_> = attempts.iter().filter(is_wanted).collect();
    if pending.len() != 1 {
        return Err(Stop::refuse(texts, "cli_err_choose_attempt", &[("count", &pending.len().to_string())]));
    }
    let old = pending[0];
    let (model, _) = choose_model_for_provider(home, &session, &provider, kind, given.one("model").filter(|s| !s.is_empty()), effort)?;
    let old_status = old[2].text();
    let old_superseded = old[3].int() != 0;
    if !TERMINAL.contains(&old_status) || old_status == "succeeded" || old_superseded {
        let key = if old_superseded { "err_attempt_replaced" } else { "err_attempt_state" };
        return Err(Stop::install(home, key, &[("attempt", old[0].text()), ("state", old_status)]));
    }

    let client = if provider.name.starts_with("fake") { Client::fake(&provider.name) } else { Client::new(provider, &session).defer()? };
    let patience = patience(given.one("timeout"), &session).defer()?;

    let name = client.provider.name.as_str();
    let attempt = store::NewAttempt { provider: name, model: model.as_deref(), simulated: client.is_simulated() };
    let new = store::supersede(&session.db, task, old[0].text(), &attempt).ok().defer()?;
    process::prepare();
    let count = attempts.iter().filter(|row| row[2].text() == "succeeded").count().to_string();
    let fields = [
        ("old", old[0].text()),
        ("provider", old[1].text()),
        ("status", old[2].text()),
        ("new", &new),
        ("to", name),
        ("kept", count.as_str()),
    ];
    notes.lines.push(texts.with("cli_reassigned_line", &fields));
    notes.say();
    let call_res: Result<crate::send::client::Call, String> = (|| {
        let mut loaded = Vec::with_capacity(kept.len());
        for item in kept {
            loaded.push(images::read_stored_ref(home, item)?);
        }
        match client.call_checked(&session, home, &Content { text: prompt, images: &loaded }, model.as_deref(), effort, None) {
            Ok(call) => Ok(call),
            Err(Stop::Refuse(why)) => Err(why),
            Err(Stop::Defer) => Err(texts.get("err_unexpected").to_owned()),
        }
    })();
    match call_res {
        Ok(call) => {
            let theme = Theme::for_stderr(plain);
            let running = [Attempt { id: &new, client: &client, call }];
            let progress = Progress {
                theme: &theme,
                texts,
                names: model_name(name).into(),
                streams: client.streams(),
                home,
                attempts: std::slice::from_ref(&new),
                work: Work::Answer,
            };
            let work = Task { id: task, home, prompt, patience, texts };
            progress.during(!given.has("json") && !plain, || run::all(&work, &running));
        }
        Err(why) => run::fail_admission(&session.db, task, &new, why),
    }
    Ok(ended(task, &session, given.has("json"), plain))
}
