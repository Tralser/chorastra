//! `chorastra follow`: something more about the answers of a task. They are compared here without a model, or one provider
//! reviews them or puts them together in a task of its own. The answers do not say who wrote them.

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::ask::{Conditions, Notes};
use super::ask_args::patience;
use super::given::Given;
use super::{model_name, print, show};
use crate::compare::compare;
use crate::json::{is_set, object, pretty};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plans;
use crate::send::checks;
use crate::send::client::{Call, Client, Content, choose_model_for_provider};
use crate::send::guard::Around;
use crate::send::progress::{Progress, Work};
use crate::send::rounds::Rounds;
use crate::send::run::{self, Attempt, Task};
use crate::send::web::Web;
use crate::send::{process, store};
use crate::session::Session;
use crate::term::{Theme, Tone};
use crate::text::parse_py_float;

const CRITIQUE: &str = "Review the answers to the original question. List only concrete errors, unsupported claims, and relevant \
    omissions. Cite the file and line numbers when available. Keep it under 150 words. Answer in the language of the original question.";
const SYNTHESIZE: &str = "Combine the answers into one response to the original question. Keep points of agreement, explain how you \
    resolve contradictions, and mark unverifiable claims. Keep it under 150 words. Answer in the language of the original question.";

pub fn follow(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let done = follow_checked(words, home, plain, &mut notes);
    if done.is_err() {
        notes.say();
    }
    done
}

fn follow_checked(words: &[&str], home: &Path, plain: bool, notes: &mut Notes) -> Answer<ExitCode> {
    let known = [
        ("--op", "op", true),
        ("--by", "by", true),
        ("-m", "model", true),
        ("--model", "model", true),
        ("--effort", "effort", true),
        ("--timeout", "timeout", true),
        ("--no-context", "alone", false),
        ("--json", "json", false),
        ("--use-reserve", "reserve", false),
        ("--allow-self", "allow_self", false),
    ];
    let given = Given::parse(words, 1..=1, &known).or_unexpected()?;
    let op = given.one("op").or_unexpected()?;
    let effort = given.one("effort");
    let timeout = given.one("timeout").and_then(parse_py_float);
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let around = if op != "compare" { Some(Around::look_checked(&session.db, home)?) } else { None };
    let source = given.places[0];
    let rows = session.db.query("SELECT objective, meta FROM tasks WHERE id=?", &[source.into()]).or_unexpected()?;
    let Some(row) = rows.first() else {
        return Err(Stop::refuse(texts, "cli_err_task_not_found", &[("task", source)]));
    };
    if op == "compare" {
        return compared(source, &session, given.has("json"), plain).or_unexpected();
    }
    let Some(by) = given.one("by").filter(|s| !s.is_empty()) else {
        return Err(Stop::refuse(texts, "cli_err_follow_by", &[("op", op)]));
    };
    let known_providers = plans::providers_checked(&session, home)?;
    let provider = checks::resolve_provider_checked(&session, home, &known_providers, by)?;
    let (objective, about) = (row[0].text(), object(&row[1]).or_unexpected()?);
    let data = about.get("data").map_or(Some("personal"), Value::as_str).or_unexpected()?;
    let around = around.or_unexpected()?;
    if !provider.name.starts_with("fake") {
        plans::admit_checked(&session, &provider, data, 0, false)?;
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
    let prompt = review_prompt(&session, home, op, source, objective, &about, !given.has("alone"))?;
    let (model, _) = choose_model_for_provider(home, &session, &provider, op, given.one("model").filter(|s| !s.is_empty()), effort)?;
    let _served = checks::start_local_checked(&session, home, std::slice::from_ref(&provider))?;
    let patience = patience(timeout, &session);
    let client =
        if provider.name.starts_with("fake") { Client::fake(&provider.name) } else { Client::new(provider, &session).or_unexpected()? };
    let content = Content { text: &prompt, images: &[], web: Web::of("", data), connections: &[] };
    let call_res = match client.call_checked(&session, home, &content, model.as_deref(), effort, None) {
        Ok(call) => Ok(call),
        Err(Stop::Refuse(why)) => Err(why),
        Err(stop) => return Err(stop),
    };
    let conditions = Conditions::of_one(&session, home, around, data, given.has("reserve"));
    let mut meta = json!({"data": data, "prompt": prompt, "source_task": source, "effort": effort, "automatic_audit": false});
    for name in ["project", "session"] {
        if let Some(value) = about.get(name).filter(|value| is_set(Some(value))) {
            meta[name] = value.as_str().or_unexpected()?.into();
        }
    }
    let title = texts.with(&format!("cli_review_title_{op}"), &[("task", source)]);
    let task = match call_res {
        Ok(call) => {
            let review = Review {
                conditions: &conditions,
                client: &client,
                model: model.as_deref(),
                kind: op,
                title: &title,
                source,
                prompt: &prompt,
                patience,
            };
            review.send(&meta, call, notes, !plain).or_unexpected()?
        }
        Err(why) => {
            let attempt = store::NewAttempt { provider: &client.provider.name, model: model.as_deref(), simulated: client.is_simulated() };
            let new =
                store::NewTask { kind: op, objective: &title, parent: Some(source), attempts: &[attempt], prompt: &prompt, meta: &meta };
            let (id, ids) = store::create(&session.db, &new).ok().or_unexpected()?;
            let fields = [("task", id.as_str()), ("op", op), ("source", source), ("provider", client.provider.name.as_str())];
            notes.add(&texts.with("cli_review_task_created", &fields), Tone::Muted);
            notes.say();
            run::fail_admission(&session.db, &id, &ids[0], why);
            id
        }
    };
    Ok(ended(&task, &session, given.has("json"), plain))
}

fn compared(task: &str, session: &Session, as_json: bool, plain: bool) -> Option<ExitCode> {
    let texts = session.texts;
    let found = compare(&session.db, task, texts)?;
    if as_json {
        return Some(print(&pretty(&found)));
    }
    let theme = Theme::for_stdout(plain);
    let list = |value: &Value| -> Option<String> {
        Some(value.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?.join(", ")).filter(|list| !list.is_empty())
    };
    let mut out = vec![theme.header(texts.get("cli_compare_title"), task), String::new()];
    let answers = found["respuestas"].as_array()?;
    for answer in answers {
        let fields = [("who", model_name(answer["provider"].as_str()?)), ("chars", &answer["chars"].to_string())];
        let took = answer["duration_s"].as_f64().map(|seconds| format!(" {} {seconds:.1} s", theme.separator())).unwrap_or_default();
        out.extend(theme.wrap(&(texts.with("council_cmp_answer_row", &fields) + &took), 2, Tone::Cream));
    }
    for pair in found["pares"].as_array()? {
        let (a, b) = (model_name(pair["a"].as_str()?), model_name(pair["b"].as_str()?));
        let percent = ((pair["similitud_texto"].as_f64()? * 100.0 + 0.5) as i64).to_string();
        out.push(String::new());
        out.extend(theme.wrap(&texts.with("council_cmp_similarity", &[("a", a), ("b", b), ("pct", &percent)]), 2, Tone::Cream));
        let mut rows = Vec::new();
        rows.extend(list(&pair["refs_comunes"]).map(|refs| texts.with("council_cmp_common_refs", &[("refs", &refs)])));
        for (who, name) in [(a, "solo_a"), (b, "solo_b")] {
            rows.extend(list(&pair[name]).map(|refs| texts.with("council_cmp_only_refs", &[("who", who), ("refs", &refs)])));
        }
        if rows.is_empty() {
            rows.push(texts.get("council_cmp_no_refs").to_owned());
        }
        out.extend(rows.iter().flat_map(|row| theme.wrap(row, 4, Tone::Muted)));
    }
    let end = if answers.is_empty() {
        texts.get("stage_error_no_answers")
    } else {
        out.push(String::new());
        texts.get("compare_note")
    };
    out.extend(theme.wrap(end, 2, Tone::Muted));
    Some(print(&out.join("\n")))
}

/// What a model gets to review the answers of a task.
pub fn review_prompt(
    session: &Session,
    home: &Path,
    op: &str,
    source: &str,
    objective: &str,
    about: &Map<String, Value>,
    has_context: bool,
) -> Answer<String> {
    let sql = "SELECT output FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL AND output<>'' ORDER BY rowid";
    let rows = session.db.query(sql, &[source.into()]).or_unexpected()?;
    let answers: Vec<&str> = rows.iter().map(|row| row[0].text()).collect();
    if answers.is_empty() {
        return Err(Stop::install(home, "stage_error_no_answers", &[]));
    }
    if op == "synthesize" && answers.len() < 2 {
        return Err(Stop::install(home, "stage_error_synthesis_count", &[]));
    }
    let question = match about.get("prompt").filter(|asked| has_context && is_set(Some(asked))) {
        Some(asked) => asked.as_str().or_unexpected()?,
        None => objective,
    };
    Ok(message(if op == "synthesize" { SYNTHESIZE } else { CRITIQUE }, question, &answers))
}

/// The message with some answers.
pub fn message(request: &str, question: &str, answers: &[&str]) -> String {
    let answers: Vec<String> = answers.iter().enumerate().map(|(n, answer)| format!("### Response {}\n{answer}", n + 1)).collect();
    format!("{request}\n\n## Original question\n{question}\n\n## Responses\n{}", answers.join("\n\n"))
}

/// Show how a task ended.
pub fn ended(task: &str, session: &Session, as_json: bool, plain: bool) -> ExitCode {
    let printed = match as_json.then(|| show::json(task, session)).flatten() {
        Some(text) => print(&text),
        None => show::print_task(task, session, &Theme::for_stdout(plain)),
    };
    let state = session.db.query("SELECT status FROM tasks WHERE id=?", &[task.into()]).ok();
    let completed = state.is_some_and(|rows| rows.first().is_some_and(|row| row[0].text() == "completed"));
    if completed { printed } else { ExitCode::from(3) }
}

/// A task of one attempt about another task.
pub struct Review<'a> {
    pub conditions: &'a Conditions<'a>,
    pub client: &'a Client,
    pub model: Option<&'a str>,
    pub kind: &'a str,
    pub title: &'a str,
    pub source: &'a str,
    pub prompt: &'a str,
    pub patience: Duration,
}

impl Review<'_> {
    /// Record it, send it and wait for the answer. Nothing when it could not be recorded.
    pub fn send(&self, meta: &Value, call: Call, notes: &mut Notes, shows_progress: bool) -> Option<String> {
        let Conditions { session, home, .. } = *self.conditions;
        let (texts, name) = (session.texts, self.client.provider.name.as_str());
        let new = store::NewTask {
            kind: self.kind,
            objective: self.title,
            parent: Some(self.source),
            attempts: &[store::NewAttempt { provider: name, model: self.model, simulated: self.client.is_simulated() }],
            prompt: self.prompt,
            meta,
        };
        let (task, attempts) = store::create(&session.db, &new).ok()?;
        process::prepare();
        let fields = [("task", task.as_str()), ("op", self.kind), ("source", self.source), ("provider", name)];
        notes.add(&texts.with("cli_review_task_created", &fields), Tone::Muted);
        notes.say();
        let progress = Progress {
            theme: notes.theme,
            texts,
            names: model_name(name).into(),
            streams: self.client.streams(),
            home,
            attempts: &attempts,
            work: Work::Answer,
        };
        // Whoever checks an answer may have to look something up.
        let web = Web::of("", self.conditions.data);
        let effort = meta["effort"].as_str();
        let rounds = Rounds::new(home, "", self.title, self.prompt, self.client, web).with(self.model, effort);
        let rounds = (web != Web::No).then_some(&rounds);
        let running = [Attempt { id: &attempts[0], client: self.client, call, rounds }];
        let work = Task { id: &task, home, prompt: self.prompt, patience: self.patience, texts };
        progress.during(shows_progress, || run::all(&work, &running));
        Some(task)
    }
}
