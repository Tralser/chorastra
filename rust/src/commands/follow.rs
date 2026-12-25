//! `chorastra follow`: something more about the answers of a task. They are compared here without a model, or one provider
//! reviews them or puts them together in a task of its own. The answers do not say who wrote them.

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use super::ask::{Conditions, Notes};
use super::ask_args::{EFFORTS, seconds};
use super::given::Given;
use super::{model_name, print, show};
use crate::compare::compare;
use crate::json::{is_set, object, pretty};
use crate::plans;
use crate::send::client::{Call, Client, Content};
use crate::send::guard::Around;
use crate::send::progress::{Progress, Work};
use crate::send::run::{self, Attempt, Task};
use crate::send::{process, store};
use crate::session::Session;
use crate::term::{Theme, Tone};

const CRITIQUE: &str = "Review the answers to the original question. List only concrete errors, unsupported claims, and relevant \
    omissions. Cite the file and line numbers when available. Keep it under 150 words. Answer in the language of the original question.";
const SYNTHESIZE: &str = "Combine the answers into one response to the original question. Keep points of agreement, explain how you \
    resolve contradictions, and mark unverifiable claims. Keep it under 150 words. Answer in the language of the original question.";

pub fn follow(words: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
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
    ];
    let given = Given::parse(words, 1..=1, &known)?;
    let session = Session::open(home)?;
    let source = given.places[0];
    let request = match given.one("op")? {
        "compare" => return compared(source, &session, given.has("json"), plain),
        "critique" => CRITIQUE,
        "synthesize" => SYNTHESIZE,
        _ => return None,
    };
    let kind = given.one("op")?;
    let around = Around::look(&session.db)?;
    let row = session.db.query("SELECT objective, meta FROM tasks WHERE id=?", &[source.into()]).ok()?.pop()?;
    let (objective, about) = (row[0].text(), object(&row[1])?);
    let text = |name: &str| match about.get(name).filter(|value| is_set(Some(value))) {
        Some(value) => value.as_str().map(Some),
        None => Some(None),
    };
    let sql = "SELECT output FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL AND output<>'' ORDER BY rowid";
    let answers = session.db.query(sql, &[source.into()]).ok()?;
    let answers: Vec<&str> = answers.iter().map(|row| row[0].text()).collect();
    if answers.len() < if kind == "synthesize" { 2 } else { 1 } {
        return None;
    }
    let question = if given.has("alone") { None } else { text("prompt")? };
    let prompt = message(request, question.unwrap_or(objective), &answers);
    let effort = match given.one("effort") {
        Some(effort) => Some(effort).filter(|effort| EFFORTS.contains(effort)).map(Some)?,
        None => None,
    };
    let patience = patience(given.one("timeout"), &session)?;
    let client = client(&session, home, given.one("by")?)?;
    let (model, _) = client.choose_model(&session, kind, given.one("model"), effort)?;
    let call = client.call(&session, &Content { text: &prompt, images: &[] }, model.as_deref(), effort)?;
    let data = about.get("data").map_or(Some("personal"), Value::as_str)?;
    let conditions = Conditions::of_one(&session, home, around, data, given.has("reserve"));
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: conditions.check(&client, 1, 0)?.into_iter().collect() };
    let mut meta = json!({"data": data, "prompt": prompt, "source_task": source, "effort": effort, "automatic_audit": false});
    for name in ["project", "session"] {
        if let Some(value) = text(name)? {
            meta[name] = value.into();
        }
    }
    let title = session.texts.with(&format!("cli_review_title_{kind}"), &[("task", source)]);
    let review = Review {
        conditions: &conditions,
        client: &client,
        model: model.as_deref(),
        kind,
        title: &title,
        source,
        prompt: &prompt,
        patience,
    };
    let task = review.send(&meta, call, &mut notes, !plain)?;
    Some(ended(&task, &session, given.has("json"), plain))
}

fn compared(task: &str, session: &Session, as_json: bool, plain: bool) -> Option<ExitCode> {
    if session.db.query("SELECT 1 FROM tasks WHERE id=?", &[task.into()]).ok()?.is_empty() {
        return None;
    }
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

/// What a model gets to review some answers.
pub fn message(request: &str, question: &str, answers: &[&str]) -> String {
    let answers: Vec<String> = answers.iter().enumerate().map(|(n, answer)| format!("### Response {}\n{answer}", n + 1)).collect();
    format!("{request}\n\n## Original question\n{question}\n\n## Responses\n{}", answers.join("\n\n"))
}

/// A provider by its name, simulated ones included.
pub fn client(session: &Session, home: &Path, name: &str) -> Option<Client> {
    if name.starts_with("fake") {
        return Some(Client::fake(name));
    }
    Client::new(plans::providers(session, home)?.into_iter().find(|provider| provider.name == name)?, session)
}

/// How long an answer is waited for.
pub fn patience(asked: Option<&str>, session: &Session) -> Option<Duration> {
    let seconds = match asked {
        Some(text) => seconds(text)?,
        None => session.settings.get("timeout_s").map_or(Some(600.0), Value::as_f64)?,
    };
    Duration::try_from_secs_f64(seconds).ok()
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
        let running = [Attempt { id: &attempts[0], client: self.client, call }];
        let work = Task { id: &task, home, prompt: self.prompt, patience: self.patience, texts };
        progress.during(shows_progress, || run::all(&work, &running));
        Some(task)
    }
}
