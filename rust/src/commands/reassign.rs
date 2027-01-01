//! `chorastra reassign`: another provider gets the message of an attempt that failed. The answers that a task already has
//! stay, and the attempt that failed too.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::ask::Notes;
use super::ask_args::patience_with;
use super::follow::ended;
use super::given::Given;
use super::model_name;
use crate::connections;
use crate::json::{is_set, object};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plans;
use crate::send::checks;
use crate::send::client::{Client, Content, choose_model_for_provider};
use crate::send::guard::Around;
use crate::send::images;
use crate::send::progress::{Progress, Work};
use crate::send::rounds::Rounds;
use crate::send::run::{self, Attempt, Task};
use crate::send::web::Web;
use crate::send::{process, store};
use crate::session::Session;
use crate::term::Theme;
use crate::text::parse_py_float;

const TERMINAL: [&str; 6] = ["succeeded", "failed", "rate_limited", "timeout", "cancelled", "interrupted"];

pub fn reassign(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let done = reassign_checked(words, home, plain, &mut notes);
    if done.is_err() {
        notes.say();
    }
    done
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
    let given = Given::parse(words, 1..=1, &known).or_unexpected()?;
    let to = given.one("to").or_unexpected()?;
    let timeout = given.one("timeout").and_then(parse_py_float);
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let around = Around::look_checked(&session.db, home)?;
    let task = given.places[0];
    let rows = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]).or_unexpected()?;
    let Some(row) = rows.first() else {
        return Err(Stop::refuse(texts, "cli_err_task_not_found", &[("task", task)]));
    };
    let (kind, about) = (row[0].text(), object(&row[1]).or_unexpected()?);
    let Some(prompt) = about.get("prompt").and_then(Value::as_str) else {
        return Err(Stop::refuse(texts, "cli_err_task_no_prompt", &[]));
    };
    let effort =
        about.get("effort").filter(|effort| !effort.is_null()).map_or(Some(None), |effort| effort.as_str().map(Some)).or_unexpected()?;
    let data = about.get("data").map_or(Some("personal"), Value::as_str).or_unexpected()?;

    let known_providers = plans::providers_checked(&session, home)?;
    let provider = checks::resolve_provider_checked(&session, home, &known_providers, to)?;
    let kept = about
        .get("images")
        .filter(|images| is_set(Some(images)))
        .map_or(Some(&[][..]), |all| all.as_array().map(Vec::as_slice))
        .or_unexpected()?;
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
    let attempts = session.db.query(sql, &[task.into()]).or_unexpected()?;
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

    let client =
        if provider.name.starts_with("fake") { Client::fake(&provider.name) } else { Client::new(provider, &session).or_unexpected()? };
    let project = about.get("project").and_then(Value::as_str).unwrap_or("general");
    let taken: Vec<&str> =
        about.get("connections").and_then(Value::as_array).into_iter().flatten().filter_map(|one| one["name"].as_str()).collect();
    let mut own = if taken.is_empty() { Vec::new() } else { connections::list(home, project).map_err(Stop::Refuse)? };
    own.retain(|one| taken.contains(&one.name.as_str()));
    connections::check(&own, &[client.provider.hands()], texts).map_err(Stop::Refuse)?;
    let patience = patience_with(timeout, &session, &own);

    let name = client.provider.name.as_str();
    let attempt = store::NewAttempt { provider: name, model: model.as_deref(), simulated: client.is_simulated() };
    let new = store::supersede(&session.db, task, old[0].text(), &attempt).ok().or_unexpected()?;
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
    let web = Web::of("", data);
    let loaded = kept.iter().map(|item| images::read_stored_ref(home, item)).collect::<Result<Vec<_>, _>>();
    let call_res = loaded.as_ref().map_err(Clone::clone).and_then(|images| {
        let content = Content { text: prompt, images, web, connections: &own };
        client.call_checked(&session, home, &content, model.as_deref(), effort, None).map_err(|stop| stop.why(texts))
    });
    match call_res {
        Ok(call) => {
            let theme = Theme::for_stderr(plain);
            let seen = loaded.as_deref().unwrap_or_default();
            let rounds = Rounds::new(home, "", "", prompt, &client, web).with(model.as_deref(), effort).seeing(seen);
            let rounds = (web != Web::No && own.is_empty()).then_some(&rounds);
            let running = [Attempt { id: &new, client: &client, call, rounds }];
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
