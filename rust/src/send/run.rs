//! One attempt per client, all at the same time and independent. Each one is recorded before it starts and when it
//! ends, a failure does not touch the others, and nothing is ever sent again by itself.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::client::{self, Call, Client};
use super::guard::attempt_environment;
use super::process::{self, Started};
use super::rounds::{self, Rounds};
use super::store::{self, Claim, Outcome};
use super::web;
use crate::config;
use crate::connections;
use crate::db::{Db, Error};
use crate::json::line;
use crate::messages::Texts;
use crate::seal;

/// Set by Ctrl+C.
pub static INTERRUPTED: AtomicBool = AtomicBool::new(false);
const POLL: Duration = Duration::from_millis(400);
/// How long the end of a stopped program is waited for.
const END: Duration = Duration::from_secs(10);

pub struct Task<'a> {
    pub id: &'a str,
    pub home: &'a Path,
    pub prompt: &'a str,
    pub patience: Duration,
    pub texts: &'static Texts,
}

pub struct Attempt<'a> {
    pub id: &'a str,
    pub client: &'a Client,
    pub call: Call,
    /// What it can ask to see, if it can.
    pub rounds: Option<&'a Rounds<'a>>,
}

/// The folder with what a client wrote.
pub fn folder(home: &Path, attempt: &str) -> PathBuf {
    home.join("runs").join(attempt)
}

/// Record a post-create admission failure for an attempt (`status='failed', error_class='admission'`),
/// matching `runner.run_attempt` when `adapter.spec(...)` raises `ValueError`.
pub fn fail_admission(db: &Db, task_id: &str, attempt_id: &str, why: String) {
    if matches!(store::claim(db, task_id, attempt_id), Ok(Claim::Mine)) {
        let _ = store::finish(db, task_id, attempt_id, &Outcome::failed("admission", why));
    }
}

/// Run every attempt and wait for all of them.
pub fn all(task: &Task, attempts: &[Attempt]) {
    std::thread::scope(|scope| {
        for attempt in attempts {
            scope.spawn(|| {
                let Ok(db) = Db::open(&config::database(task.home), 30_000) else { return };
                if let Err(why) = one(&db, task, attempt) {
                    let _ = store::finish(&db, task.id, attempt.id, &Outcome::failed("internal", why.0));
                }
            });
        }
    });
}

/// Any failure outside the client.
struct Trouble(String);

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        Trouble(error.to_string())
    }
}

impl From<io::Error> for Trouble {
    fn from(error: io::Error) -> Self {
        Trouble(error.to_string())
    }
}

fn one(db: &Db, task: &Task, attempt: &Attempt) -> Result<(), Trouble> {
    let close = |outcome: Outcome| store::finish(db, task.id, attempt.id, &outcome).map_err(Trouble::from);
    match store::claim(db, task.id, attempt.id)? {
        Claim::Mine => {}
        Claim::Taken => return Ok(()),
        Claim::Cancelled => {
            return close(Outcome { status: "cancelled", ..Outcome::failed("cancelled", task.texts.get("err_cancelled_early").into()) });
        }
    }
    let folder = folder(task.home, attempt.id);
    create_private_folder(&folder)?;
    let begun = Instant::now();
    let mut asked: Vec<Value> = Vec::new();
    let mut spent: Vec<Map<String, Value>> = Vec::new();
    let mut next: Option<Call> = None;
    // Whoever follows the answer sees what it is doing.
    let looks = || drop(write(&folder, web::LOOKS, ""));
    if let Some(rounds) = attempt.rounds.filter(|rounds| rounds.can_look_first()) {
        // Until the first call starts, this program is the one that answers for the attempt.
        store::running(db, task.id, attempt.id, std::process::id())?;
        if let Some((call, things)) = rounds.first(task.texts, looks) {
            asked.push(things);
            store::add_to_meta(db, task.id, "ask.more", "code_rounds", &asked.clone().into())?;
            next = Some(call);
        }
    }
    // What the conversation had spent before each call, as its client tells it.
    let mut told: Option<Map<String, Value>> = None;
    let mut outcome = loop {
        let call = next.as_ref().unwrap_or(&attempt.call);
        let patience = task.patience.saturating_sub(begun.elapsed());
        let outcome = match once(db, task, attempt, call, &folder, patience)? {
            Ok(mut outcome) => {
                if let Some(lighter) = Client::without_unknown(call, outcome.error.as_deref().unwrap_or_default()) {
                    next = Some(lighter);
                    continue;
                }
                if attempt.client.provider.client == Some("codex") && call.args.iter().any(|arg| arg == "resume") {
                    let before = match told.take() {
                        Some(before) => Some(before),
                        None => outcome.native_id.as_deref().map(|id| store::spent_by(db, id)).transpose()?.flatten(),
                    };
                    told = outcome.usage.get("raw").and_then(Value::as_object).cloned();
                    without_before(&mut outcome.usage, before.as_ref());
                } else {
                    told = outcome.usage.get("raw").and_then(Value::as_object).cloned();
                }
                outcome
            }
            Err(stopped) => return close(with_spent(stopped, &spent)),
        };
        let answer = outcome.output.as_deref().filter(|_| outcome.status == "succeeded" && asked.len() < rounds::MOST);
        // Until the next call starts, this program is the one that answers for it.
        if attempt.rounds.is_some() && answer.is_some_and(rounds::is_request) {
            store::running(db, task.id, attempt.id, std::process::id())?;
        }
        let Some((call, things)) =
            attempt.rounds.zip(answer).and_then(|(rounds, answer)| rounds.next(answer, outcome.native_id.as_deref(), asked.len() + 1))
        else {
            break outcome;
        };
        if rounds::is_looked_up(&things) {
            looks();
        }
        spent.push(outcome.usage);
        asked.push(things);
        store::add_to_meta(db, task.id, "ask.more", "code_rounds", &asked.clone().into())?;
        next = Some(call);
    };
    outcome = with_spent(outcome, &spent);
    let limited = (outcome.status == "rate_limited" && !attempt.client.is_simulated()).then(|| outcome.error.clone().unwrap_or_default());
    if let Some(answer) = outcome.output.as_deref().filter(|_| outcome.status == "succeeded") {
        let given = attempt.rounds.map_or_else(|| task.prompt.to_owned(), Rounds::given);
        if let Some(seal) = seal::of_attempt(db, task.home, task.id, answer, &given) {
            store::add_of_attempt(db, task.id, "seal", attempt.id, &seal)?;
        }
    }
    // The links are visited once the answer is there, so that nobody waits for them.
    let said = outcome.output.clone().filter(|_| outcome.status == "succeeded" && !attempt.client.is_simulated());
    close(outcome)?;
    if let Some(seal) = said.and_then(|said| seal::with_links(db, task.home, task.id, attempt.id, &said)) {
        store::add_of_attempt(db, task.id, "seal", attempt.id, &seal)?;
    }
    if let Some(error) = limited {
        store::observe_limit(db, &attempt.client.provider.name, attempt.id, &error.chars().take(500).collect::<String>())?;
    }
    Ok(())
}

/// Codex tells what the whole conversation has spent. This leaves what the last message did.
fn without_before(usage: &mut Map<String, Value>, before: Option<&Map<String, Value>>) {
    let Some(before) = before else { return };
    let was = |name: &str| before.get(name).and_then(Value::as_i64).unwrap_or_default();
    let names = [
        ("input_total", "input_tokens"),
        ("input_cached", "cached_input_tokens"),
        ("cache_write", "cache_write_input_tokens"),
        ("output", "output_tokens"),
        ("reasoning", "reasoning_output_tokens"),
    ];
    let now = |usage: &Map<String, Value>, name: &str| usage.get(name).and_then(Value::as_i64);
    // A version that tells only what is new would say less than before.
    if names.iter().any(|(name, raw)| now(usage, name).is_some_and(|now| now < was(raw))) {
        return;
    }
    for (name, raw) in names {
        if let Some(all) = now(usage, name) {
            usage.insert(name.into(), (all - was(raw)).into());
        }
    }
    if let (Some(all), Some(cached)) = (now(usage, "input_total"), now(usage, "input_cached")) {
        usage.insert("input_uncached".into(), (all - cached).into());
    }
}

/// The outcome of the last call with what the ones before it spent.
fn with_spent(mut outcome: Outcome, spent: &[Map<String, Value>]) -> Outcome {
    for (name, value) in spent.iter().flatten().filter(|(_, value)| value.is_number()) {
        let sum = match (value.as_i64(), outcome.usage.get(name).map_or(Some(0), Value::as_i64)) {
            (Some(one), Some(other)) => Value::from(one + other),
            _ => Value::from(value.as_f64().unwrap_or_default() + outcome.usage.get(name).and_then(Value::as_f64).unwrap_or_default()),
        };
        outcome.usage.insert(name.clone(), sum);
    }
    outcome
}

/// Call a client once. An outcome apart when it could not start or did not end by itself.
fn once(
    db: &Db,
    task: &Task,
    attempt: &Attempt,
    call: &Call,
    folder: &Path,
    patience: Duration,
) -> Result<Result<Outcome, Outcome>, Trouble> {
    write(folder, "argv.json", &without_message(call, task.prompt))?;
    if let Some((name, rules)) = client::chat_rules(&call.args) {
        write(folder, name, &rules)?;
    }
    let mut command = Command::new(&call.program);
    command.args(&call.args).env_clear().envs(attempt_environment(&call.env, task.id, attempt.id));
    command.current_dir(call.folder.as_deref().unwrap_or(folder)).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut started = match process::start(&mut command, true) {
        Ok(started) => started,
        Err(error) => return Ok(Err(Outcome::failed("unavailable", error.to_string()))),
    };
    let ended = follow(db, task, attempt.id, call, folder, patience, &mut started);
    if ended.is_err() {
        started.end();
    }
    let Ended { output, errors, code, stopped } = ended?;
    write(folder, "stdout.txt", &output)?;
    write(folder, "stderr.txt", &errors)?;
    // Whatever became of the answer, what it did in other programs is already done.
    let calls =
        if connections::is_in(&call.args) || call.args == [super::local::ARGUMENT] { connections::calls(&output) } else { Vec::new() };
    if !calls.is_empty() {
        // An attempt that asked for something has more than one call, and each of them may have done things.
        store::more_of_attempt(db, task.id, "connection_calls", attempt.id, calls)?;
    }
    if let Some(reason) = stopped {
        let fields = [("reason", reason), ("pid", &started.child.id().to_string()), ("detail", &errors)];
        let error = task.texts.with("err_attempt_stopped", &fields).chars().take(2000).collect();
        return Ok(Err(Outcome { status: reason, exit_code: code, ..Outcome::failed(reason, error) }));
    }
    let client = attempt.client;
    let (mut outcome, readings) = client.read(&output, &errors, code.unwrap_or(-1), task.texts.get("err_empty_output"));
    outcome.exit_code = code;
    if !client.is_simulated() {
        for reading in &readings {
            store::observe(db, &client.provider.account, &format!("{} rate_limit_event", client.provider.name), reading)?;
        }
    }
    Ok(Ok(outcome))
}

struct Ended {
    output: String,
    errors: String,
    code: Option<i32>,
    /// Why it did not end by itself.
    stopped: Option<&'static str>,
}

/// Let the program run until it ends and closes what it writes to, or until it has to be stopped. A program that it
/// left behind with its output open counts as part of it.
fn follow(
    db: &Db,
    task: &Task,
    attempt: &str,
    call: &Call,
    folder: &Path,
    patience: Duration,
    started: &mut Started,
) -> Result<Ended, Trouble> {
    store::running(db, task.id, attempt, started.child.id())?;
    if !started.resume() {
        return Err(Trouble(task.texts.get("err_resume").into()));
    }
    if let Some(mut input) = started.child.stdin.take() {
        // The program may never read it, and that must not stop this one.
        let message = call.input.clone().unwrap_or_default();
        std::thread::spawn(move || input.write_all(message.as_bytes()));
    }
    let (output, errors) = (Arc::new(Mutex::new(String::new())), Arc::new(Mutex::new(String::new())));
    let (tell, told) = channel();
    let live = create(folder, "stream.jsonl")?;
    read_aside(started.child.stdout.take(), Arc::clone(&output), Some(live), tell.clone());
    read_aside(started.child.stderr.take(), Arc::clone(&errors), None, tell);
    let (begun, mut looked, mut open, mut stopped, mut status) = (Instant::now(), Instant::now(), 2, None, None);
    if patience.is_zero() {
        stopped = Some("timeout");
        started.end();
    }
    while stopped.is_none() {
        if open == 0 {
            status = started.child.try_wait()?;
            if status.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        } else if told.recv_timeout(POLL.saturating_sub(looked.elapsed())).is_ok() {
            open -= 1;
            continue;
        }
        if looked.elapsed() < POLL {
            continue;
        }
        looked = Instant::now();
        if INTERRUPTED.load(Ordering::Relaxed) || store::cancel_requested(db, task.id) {
            stopped = Some("cancelled");
        } else if begun.elapsed() > patience {
            stopped = Some("timeout");
        }
        if stopped.is_some() {
            started.end();
        }
    }
    let since = Instant::now();
    while status.is_none() && since.elapsed() < END {
        status = started.child.try_wait()?;
        std::thread::sleep(Duration::from_millis(5));
    }
    while open > 0 && told.recv_timeout(END.saturating_sub(since.elapsed())).is_ok() {
        open -= 1;
    }
    let text = |kept: &Mutex<String>| kept.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut errors = text(&errors);
    if open > 0 {
        errors += "\nreading was abandoned after 10 s: a program it started may still be running";
    }
    Ok(Ended { output: text(&output), errors, code: status.and_then(exit_code), stopped })
}

#[cfg(unix)]
fn exit_code(status: std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    status.code().or_else(|| status.signal().map(|signal| -signal))
}

#[cfg(not(unix))]
fn exit_code(status: std::process::ExitStatus) -> Option<i32> {
    status.code()
}

/// Keep what a program writes, line by line, and also in a file that others can follow while it runs.
fn read_aside(pipe: Option<impl Read + Send + 'static>, kept: Arc<Mutex<String>>, mut live: Option<File>, tell: Sender<()>) {
    std::thread::spawn(move || {
        let mut raw = Vec::new();
        if let Some(mut pipe) = pipe.map(BufReader::new) {
            while matches!(pipe.read_until(b'\n', &mut raw), Ok(1..)) {
                let text = String::from_utf8_lossy(&raw).replace("\r\n", "\n");
                kept.lock().unwrap_or_else(PoisonError::into_inner).push_str(&text);
                if let Some(live) = &mut live {
                    let _ = live.write_all(text.as_bytes());
                }
                raw.clear();
            }
        }
        let _ = tell.send(());
    });
}

/// The command without the message or the paths of other files: only what tells which permissions the client had.
fn without_message(call: &Call, prompt: &str) -> String {
    let mut kept = vec![Value::from(call.program.to_string_lossy())];
    let mut before = "";
    for arg in &call.args {
        let hidden = matches!(before, "--mcp-config" | "-i")
            || before == "-p" && !arg.starts_with('-')
            || !prompt.is_empty() && arg.contains(prompt)
            || arg.chars().count() > 400;
        kept.push(if hidden { format!("<{} caracteres>", arg.chars().count()) } else { arg.clone() }.into());
        before = arg;
    }
    line(&Value::Array(kept))
}

fn create_private_folder(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(path)
}

fn create(folder: &Path, name: &str) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.write(true).create(true).truncate(true).open(folder.join(name))
}

fn write(folder: &Path, name: &str, text: &str) -> io::Result<()> {
    create(folder, name)?.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_what_the_last_message_spent_counts() {
        let map = |value: Value| value.as_object().unwrap().clone();
        let told = json!({"input_total": 300, "input_cached": 180, "input_uncached": 120, "output": 25});
        let mut usage = map(told.clone());
        without_before(&mut usage, Some(&map(json!({"input_tokens": 100, "cached_input_tokens": 40, "output_tokens": 5}))));
        assert_eq!(Value::Object(usage), json!({"input_total": 200, "input_cached": 140, "input_uncached": 60, "output": 20}));
        // Less than before: this version of the client only tells what is new.
        let mut usage = map(told.clone());
        without_before(&mut usage, Some(&map(json!({"input_tokens": 100, "output_tokens": 50}))));
        assert_eq!(Value::Object(usage), told);
    }

    #[test]
    fn the_recorded_command_has_no_message() {
        let args = ["-p", "hello there", "--tools", "", "--settings", "say hello there now", "--mode", "plan"].map(str::to_owned);
        let call = Call { program: "agy".into(), args: args.into(), input: None, env: Vec::new(), folder: None };
        let expected =
            "[\"agy\", \"-p\", \"<11 caracteres>\", \"--tools\", \"\", \"--settings\", \"<19 caracteres>\", \"--mode\", \"plan\"]";
        assert_eq!(without_message(&call, "hello there"), expected);
    }
}
