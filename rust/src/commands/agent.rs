//! `chorastra agent` and `chorastra approve-plan`: a client or a local model works on a copy of a folder. The real folder is
//! only changed later, by `chorastra apply`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::ask::Notes;
use super::ask_args::EFFORTS;
use super::review::{Scope, approve, broken, scope, show as show_files, tested, tests, warnings};
use super::{model_name, print, show, value};
use crate::agent::copy::Copy;
use crate::agent::edits::{self, Done, Place};
use crate::agent::events::short;
use crate::agent::message::{LOCAL, Request};
use crate::agent::tests::Tests;
use crate::chats::is_name;
use crate::db::Error;
use crate::json::object;
use crate::markdown;
use crate::permissions;
use crate::plans;
use crate::review::copy::Work;
use crate::review::scope::blocked;
use crate::send::client::{self, Call, Client, Content, Kind};
use crate::send::files::{Rules, real};
use crate::send::guard::Around;
use crate::send::progress::{self, Progress};
use crate::send::run::{self, Attempt, Task};
use crate::send::{process, project, store};
use crate::session::Session;
use crate::term::{Row, Theme, Tone};
use crate::text::{is_blank, is_space, length, lines};

/// What an agent with tools of its own has to know about its place.
const EDITS_NOTE: &str = "You are working in a temporary copy. Edit files only within this folder. Do not run terminal commands. \
    Chorastra runs the tests afterwards, and the client rejects terminal commands and ends the turn. Do not commit.";
const PLAN_NOTE: &str = "Do not edit files. Return a concrete plan listing files and proposed changes.";
/// How a model says that it needs to see something else.
const NEEDS: &str = "NEED:";
/// The longest that an agent works, in seconds, if nobody says otherwise.
pub const PATIENCE: f64 = 1800.0;

#[derive(Default, Debug, PartialEq)]
pub struct AgentArgs<'a> {
    folder: &'a str,
    task: &'a str,
    provider: Option<&'a str>,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    data: Option<&'a str>,
    timeout: Option<f64>,
    project: Option<&'a str>,
    session: Option<&'a str>,
    mode: Option<&'static str>,
    confirms: bool,
    allowed: Vec<&'a str>,
    denied: Vec<&'a str>,
    copy_of: Option<&'a str>,
    handoff: Option<&'a str>,
    full: bool,
}

impl<'a> AgentArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = AgentArgs::default();
        let mut words = words.iter().copied();
        let mut given = Vec::new();
        let mut only_text = false;
        while let Some(word) = words.next() {
            if only_text || !word.starts_with('-') {
                given.push(Some(word).filter(|word| !word.is_empty() && !word.contains('\0'))?);
                continue;
            }
            let (name, joined) = word.split_once('=').map_or((word, None), |(name, value)| (name, Some(value)));
            let mut value =
                || joined.filter(|value| !value.is_empty()).or_else(|| if joined.is_none() { value(words.next()?) } else { None });
            match name {
                "--" | "--confirm-spend" | "--full-agent" if joined.is_some() => return None,
                "--" => only_text = true,
                "--confirm-spend" => args.confirms = true,
                "--full-agent" => args.full = true,
                "-p" | "--provider" => args.provider = Some(value()?),
                "-m" | "--model" => args.model = Some(value()?),
                "--effort" => args.effort = Some(value().filter(|effort| EFFORTS.contains(effort))?),
                "--data" => args.data = Some(value()?),
                "--timeout" => args.timeout = Some(value()?.parse().ok().filter(|seconds| (0.001..1e7).contains(seconds))?),
                "--project" => args.project = Some(value()?),
                "--session" => args.session = Some(value().filter(|name| is_name(name))?),
                "--mode" => args.mode = Some(permissions::mode(value()?)?),
                "--allow-path" => args.allowed.push(value()?),
                "--deny-path" => args.denied.push(value()?),
                "--continue-copy" => args.copy_of = Some(value()?),
                "--handoff" => args.handoff = Some(value()?),
                _ => return None,
            }
        }
        let [folder, task] = given[..] else { return None };
        (args.folder, args.task) = (folder, task);
        (args.session.is_none() || is_name(args.project())).then_some(args)
    }

    fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
    }
}

/// What somebody wants an agent to do.
#[derive(Default)]
pub struct Order<'a> {
    pub folder: PathBuf,
    pub task: &'a str,
    pub provider: &'a str,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub data: &'a str,
    pub patience: Duration,
    pub project: &'a str,
    pub session: Option<&'a str>,
    pub mode: Option<&'static str>,
    /// Whether the user accepts what it will cost.
    pub confirms: bool,
    pub allowed: &'a [&'a str],
    pub denied: &'a [&'a str],
    /// The duel that this agent takes part in.
    pub duel: Option<&'a str>,
    /// A task whose copy goes on.
    pub copy_of: Option<&'a str>,
    /// What the step before this one did.
    pub handoff: Option<&'a str>,
    /// Whether the client has to read the folder by itself.
    pub full: bool,
}

/// What is known once everything has been checked.
struct Ready<'a> {
    order: &'a Order<'a>,
    home: &'a Path,
    rules: Rules,
    client: Client,
    edits: bool,
    scope: Scope,
    tests: Option<Tests>,
}

/// What an attempt left.
struct Ended {
    status: String,
    output: String,
}

/// An agent that can start. Nothing is recorded about it yet, and its new copy is deleted if it never does.
pub struct Prepared<'a> {
    ready: Ready<'a>,
    pub id: String,
    /// Nothing when it goes on with the copy of another task.
    new: Option<Copy>,
    folder: PathBuf,
    /// What is known about the copy.
    about: Value,
    meta: Value,
    prompt: String,
    /// The files that the message has whole.
    whole_files: Vec<String>,
    call: Call,
    is_direct: bool,
    /// What the user has accepted to spend, over the limit.
    spent: Option<Value>,
}

/// Do what an order says. Nothing when the engine has to do it, or to say why it cannot be done: then nothing is left
/// behind. Inside, the new task, or what went wrong once it had begun.
fn work(order: &Order, session: &Session, home: &Path, theme: &Theme, is_shown: bool) -> Option<Result<Work, Error>> {
    let mut agent = Prepared::new(order, session, home)?;
    let attempts = agent.record(session).ok()?;
    // From here on the task is recorded, so this program sees it through.
    process::prepare();
    Some(agent.run(session, &attempts, theme, is_shown))
}

impl<'a> Prepared<'a> {
    /// Check everything and make the copy. Nothing when the engine has to do it or to say why it cannot be done.
    pub fn new(order: &'a Order<'a>, session: &Session, home: &'a Path) -> Option<Self> {
        Around::look(&session.db)?;
        let settings = &session.settings;
        let provider = plans::providers(session, home)?.into_iter().find(|provider| provider.name == order.provider)?;
        if provider.commercial && !matches!(order.provider, "claude" | "agy")
            || !plans::allowed_data(session, &provider).contains(&order.data)
        {
            return None;
        }
        let own = permissions::of(&permissions::read(home)?, permissions::name(order.project)?);
        let mode = order.mode.or(own.get("modo")?.as_str())?;
        let mode = permissions::MODES.into_iter().find(|(_, own)| *own == mode)?;
        let edits = mode.0 == "edit";
        let tools = own.get("herramientas").filter(|tools| !tools.is_null());
        let tools = tools.map_or(Some(None), |tools| tools.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>().map(Some))?;
        let memory = project::memory(session, home, order.project, order.task, &[])?;
        let handoff = order.handoff.map(|text| text.trim_matches(is_space)).filter(|text| !text.is_empty());
        let task = handoff.map_or_else(|| order.task.to_owned(), |text| format!("Previous step summary:\n{text}\n\nTask:\n{}", order.task));
        let note = if edits { EDITS_NOTE } else { PLAN_NOTE };
        let mut prompt = format!("{task}\n\n{note}");
        if !memory.is_empty() {
            prompt = format!("## Project memory\n{memory}\n\n## Task\n{prompt}");
        }
        let mut spent = None;
        if let Some(limit) = own.get("umbral_tokens").filter(|limit| provider.commercial && !limit.is_null()) {
            let limit = limit.as_i64()?;
            let fixed = plans::fixed_cost(&session.db, order.provider)?;
            let total = if fixed.is_null() { None } else { Some(fixed["tokens"].as_i64()? + (length(&prompt) / 4) as i64) };
            if total.is_none_or(|total| total > limit) {
                if !order.confirms {
                    return None;
                }
                spent = Some(json!({"total": total, "umbral": limit}));
            }
        }
        let ready = Ready {
            order,
            home,
            rules: Rules::read(home)?,
            client: Client::new(provider, session)?,
            edits,
            scope: scope(home, order.project, None, (order.allowed, order.denied))?,
            tests: if edits { Tests::of(&own)? } else { None },
        };
        let is_local = !ready.client.provider.commercial;
        if !is_local {
            ready.client.complete(order.model, order.effort)?;
            client::executable(order.provider)?;
        }
        let id = store::new_id('T').ok()?;
        let mut new = None;
        let (folder, about) = match order.copy_of {
            Some(other) => ready.copy_of(session, other)?,
            None => {
                let copy = new.insert(Copy::new(&ready.rules, home, &order.folder, &id)?);
                (copy.folder.clone(), copy.about.clone())
            }
        };
        let request = Request { rules: &ready.rules, folder: &folder, task: &task, memory: &memory, edits };
        let may_be_direct = !is_local
            && !order.full
            && tools.is_none()
            && settings.get("agent_direct") != Some(&Value::Bool(false))
            && !failed_before(session, order.task)?;
        let mut message = None;
        if is_local {
            message = Some(request.message(&LOCAL)?);
        } else if may_be_direct {
            message = request.direct(ready.client.provider.max_chars)?;
        }
        // A message with many quotes may not fit on a command line: then the client reads the files by itself.
        let model = ready.client.complete(order.model, order.effort)?;
        let call = message
            .as_ref()
            .and_then(|message| ready.client.call(session, &Content { text: &message.text, images: &[] }, model.as_deref(), order.effort));
        let is_direct = !is_local && call.is_some();
        let call = match call {
            Some(call) => call,
            None if is_local => return None,
            None => {
                message = None;
                let place = client::Work { folder: &folder, mode: mode.1, tools: tools.as_deref() };
                ready.client.work(&prompt, model.as_deref(), order.effort, &place)?
            }
        };
        let mut meta = Map::new();
        let mut tell = |name: &str, value: Value| meta.insert(name.to_owned(), value);
        tell("data", order.data.into());
        tell("project", order.project.into());
        tell("mode", mode.0.into());
        tell("proyecto", order.project.into());
        tell("modo", mode.1.into());
        if is_local {
            tell("local_agent", true.into());
        }
        if let Some(other) = order.copy_of {
            tell("continued_from", other.into());
        }
        if let Some(handoff) = handoff {
            tell("handoff", handoff.into());
        }
        let (allowed, denied) = &ready.scope;
        if !allowed.is_empty() || !denied.is_empty() {
            tell("scope", json!({"allow": allowed, "deny": denied}));
        }
        if let Some(duel) = order.duel {
            tell("duel", duel.into());
        }
        if let Some(chat) = order.session {
            tell("session", chat.into());
        }
        let (prompt, whole_files) = message.map_or((prompt, Vec::new()), |message| (message.text, message.whole_files));
        Some(Prepared { ready, id, new, folder, about, meta: Value::Object(meta), prompt, whole_files, call, is_direct, spent })
    }

    /// Write the task down, with its only attempt.
    pub fn record(&mut self, session: &Session) -> Result<Vec<String>, Error> {
        let order = self.ready.order;
        let attempt = store::NewAttempt { provider: order.provider, model: order.model, simulated: false };
        let task = store::NewTask {
            kind: "agent",
            objective: order.task,
            parent: None,
            attempts: &[attempt],
            prompt: order.task,
            meta: &self.meta,
        };
        let attempts = store::create_as(&session.db, &self.id, &task)?;
        if let Some(copy) = &mut self.new {
            copy.keep();
        }
        Ok(attempts)
    }

    /// Let it work and look at what it did. The database is the one of the thread where it runs.
    pub fn run(self, session: &Session, attempts: &[String], theme: &Theme, is_shown: bool) -> Result<Work, Error> {
        let Prepared { ready, id, folder, about, prompt, whole_files, call, is_direct, spent, .. } = self;
        let (order, home) = (ready.order, ready.home);
        if let Some(spent) = spent {
            approve(&session.db, &id, "gasto", spent)?;
        }
        store::add_to_meta(&session.db, &id, "agent.workcopy", "workcopy", &about)?;
        if is_direct {
            store::add_to_meta(&session.db, &id, "agent.direct", "direct_edit", &true.into())?;
        }
        let names = model_name(order.provider).to_owned();
        let progress = Progress { theme, texts: session.texts, names, streams: true, home, attempts, work: progress::Work::Files };
        let running = [Attempt { id: &attempts[0], client: &ready.client, call }];
        let task = Task { id: &id, home, prompt: &prompt, patience: order.patience, texts: session.texts };
        progress.during(is_shown, || run::all(&task, &running));
        if !ready.client.provider.commercial || is_direct {
            ready.finish(session, &id, &attempts[0], &folder, &whole_files)?;
        }
        ready.test(session, &id, &attempts[0], &folder)?;
        Work::of(&session.db, home, &ready.rules, &id)
            .ok_or_else(|| Error::new(session.texts.with("agent_err_not_workcopy", &[("task", &id)])))
    }
}

/// Whether the same task was tried last in a single call that did not do it. Then the client reads the folder.
fn failed_before(session: &Session, task: &str) -> Option<bool> {
    let sql = "SELECT t.meta, a.error_class FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE t.kind='agent' AND t.objective=? \
               ORDER BY t.created_at DESC, t.rowid DESC LIMIT 1";
    let rows = session.db.query(sql, &[task.into()]).ok()?;
    let Some(row) = rows.first() else { return Some(false) };
    let failed = matches!(row[1].text(), "no_changes" | "provider_error" | "parse_error");
    Some(failed && object(&row[0])?.contains_key("direct_edit"))
}

impl Ready<'_> {
    /// The copy of another task, to go on with it: where to work, and what is known about it.
    fn copy_of(&self, session: &Session, task: &str) -> Option<(PathBuf, Value)> {
        let other = Work::of(&session.db, self.home, &self.rules, task)?;
        let is_gone = ["discarded", "applied"].iter().any(|state| crate::json::is_set(other.meta.get(*state)));
        if is_gone || real(&self.order.folder)? != other.folder {
            return None;
        }
        let mut about = other.meta.get("workcopy")?.clone();
        let folder = real(Path::new(about.get("cwd")?.as_str()?)).filter(|folder| folder.starts_with(&other.copy))?;
        about["continued_from"] = task.into();
        Some((folder, about))
    }

    fn ended(&self, session: &Session, attempt: &str) -> Result<Ended, Error> {
        let rows = session.db.query("SELECT status, output FROM attempts WHERE id=?", &[attempt.into()])?;
        let row = rows.first().ok_or_else(|| Error::new("no attempt"))?;
        Ok(Ended { status: row[0].text().to_owned(), output: row[1].text().to_owned() })
    }

    /// Turn the answer of a model without tools into changes of the copy. An answer that does not do the task is a failure.
    fn finish(&self, session: &Session, task: &str, attempt: &str, folder: &Path, whole_files: &[String]) -> Result<(), Error> {
        let (texts, db) = (session.texts, &session.db);
        let Ended { status, output } = self.ended(session, attempt)?;
        if status != "succeeded" {
            return Ok(());
        }
        let is_local = matches!(self.client.kind, Kind::Local { .. });
        let not_done = |details: String| {
            let details = if details.is_empty() { short(&output) } else { details };
            texts.with("direct_edit_failed", &[("details", &details), ("provider", self.order.provider)])
        };
        if !self.edits {
            let answer = output.trim_matches(is_space);
            if !is_local && answer.starts_with(NEEDS) {
                store::reject(db, task, attempt, &not_done(short(answer)))?;
            }
            return Ok(());
        }
        let edits = edits::read(&output);
        let (allowed, denied) = &self.scope;
        let done = Place { rules: &self.rules, folder, allowed, denied, whole_files, texts }.apply(&edits);
        let mut record = done.json();
        if edits.is_empty()
            && let Some(record) = record.as_object_mut()
        {
            record.remove("unchanged");
        }
        store::add_to_meta(db, task, "agent.local_edits", "local_agent_edits", &record)?;
        let Done { blocked, unchanged, .. } = &done;
        if done.has_changes() && (is_local || blocked.is_empty()) {
            return Ok(());
        }
        let why = if !is_local {
            not_done(done.why())
        } else if !blocked.is_empty() {
            texts.with("local_agent_all_blocked", &[("details", &done.why())])
        } else if !unchanged.is_empty() {
            texts.with("local_agent_identical_files", &[("files", &unchanged[..unchanged.len().min(5)].join(", "))])
        } else {
            texts.get("local_agent_no_blocks").to_owned()
        };
        store::reject(db, task, attempt, &why)
    }

    /// Run the tests that the user approved for the project, if the agent did its part.
    fn test(&self, session: &Session, task: &str, attempt: &str, folder: &Path) -> Result<(), Error> {
        let Some(tests) = &self.tests else { return Ok(()) };
        if self.ended(session, attempt)?.status != "succeeded" {
            return Ok(());
        }
        // The agents of a duel may share what the tests use, so their tests go one at a time.
        static TURN: Mutex<()> = Mutex::new(());
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let texts = session.texts;
        let is_usable = real(folder).is_some_and(|folder| folder.is_dir() && self.rules.allows(&folder));
        let result = if is_usable {
            tests.run(folder, &run::folder(self.home, attempt).join("tests.txt"), texts)
        } else {
            tests.without_folder(texts)
        };
        let told = json!({"alcance": "copia", "rc": result["rc"]});
        store::add_and_tell(&session.db, task, "agent.pruebas", &json!({"pruebas": {"copia": result}}), told)
    }
}

pub fn agent(args: &AgentArgs, home: &Path, is_plain: bool) -> Option<ExitCode> {
    let session = Session::open(home)?;
    let theme = Theme::for_stderr(is_plain);
    let order = Order {
        folder: args.folder.into(),
        task: args.task,
        provider: args.provider.unwrap_or("claude"),
        model: args.model,
        effort: args.effort,
        data: args.data.unwrap_or("personal"),
        patience: Duration::try_from_secs_f64(args.timeout.unwrap_or(PATIENCE)).ok()?,
        project: args.project(),
        session: args.session,
        mode: args.mode,
        confirms: args.confirms,
        allowed: &args.allowed,
        denied: &args.denied,
        duel: None,
        copy_of: args.copy_of,
        handoff: args.handoff,
        full: args.full,
    };
    Some(match work(&order, &session, home, &theme, !is_plain)? {
        Ok(work) => report(&work, &order, &session, home, is_plain)
            .unwrap_or_else(|| show::print_task(&work.task, &session, &Theme::for_stdout(is_plain))),
        Err(error) => broken(error),
    })
}

/// Say how it went, what changed and what to do next.
fn report(work: &Work, order: &Order, session: &Session, home: &Path, is_plain: bool) -> Option<ExitCode> {
    let (texts, theme, aside) = (session.texts, Theme::for_stdout(is_plain), Theme::for_stderr(is_plain));
    let sql = "SELECT status, usage, error, error_class, output FROM attempts WHERE task_id=? ORDER BY rowid DESC LIMIT 1";
    let row = session.db.query(sql, &[work.task.as_str().into()]).ok()?.pop()?;
    let [status, usage, error, class, output] = &row[..] else { return None };
    let mut out = vec![theme.header(texts.get("cli_agent_title"), &work.task), String::new()];
    let (icon, tone) = theme.status(status.text());
    let state = texts.with("cli_agent_status", &[("status", &session.status(status.text()))]);
    out.extend(theme.row(&icon, order.provider, &state, &Row { name_width: 10, name_tone: Tone::Cream, detail_tone: tone }));
    let used = show::used(usage.text(), session, &format!(" {} ", theme.separator()))?;
    if !used.is_empty() {
        out.extend(theme.wrap(&used, 4, Tone::Muted));
    }
    let mut notes = Notes { theme: &aside, lines: Vec::new() };
    if !error.text().is_empty() {
        let hint = show::hint(&work.task, order.provider, class.text(), error.text(), session);
        notes.add(&hint.unwrap_or_else(|| texts.with("cli_agent_error", &[("error", error.text())])), Tone::Error);
    }
    let changed = work.meta.get("workcopy")?.get("dirty").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
    let changed = changed.collect::<Vec<_>>().join(", ");
    if !changed.is_empty() {
        notes.add(&texts.with("cli_agent_dirty_warn", &[("files", &changed)]), Tone::Warn);
    }
    if let Some(record) = tested(&work.meta) {
        out.push(String::new());
        out.extend(tests(record, texts, &theme)?);
        if record["rc"] != 0 {
            let said: Vec<&str> = lines(record["salida"].as_str()?).into_iter().filter(|line| !is_blank(line)).collect();
            out.extend(said[said.len().saturating_sub(10)..].iter().flat_map(|line| theme.wrap(line, 4, Tone::Muted)));
        }
    }
    let files = work.changes()?;
    let (allowed, denied) = scope(home, order.project, work.meta.get("scope"), (&[], &[]))?;
    let out_of_reach = blocked(files.iter().map(|file| file.path.as_str()), &allowed, &denied);
    if !out_of_reach.is_empty() {
        out.push(String::new());
        out.extend(warnings(&out_of_reach, texts, &theme));
    }
    let edits = work.meta.get("mode")? == "edit";
    if edits || !files.is_empty() || output.text().is_empty() {
        out.push(String::new());
        out.extend(show_files(&files, texts, &theme));
        if !files.is_empty() && order.copy_of.is_none() {
            out.push(String::new());
            out.extend(theme.summary(&texts.with("cli_agent_next_apply", &[("task", &work.task)]), Tone::Cream));
        }
    } else {
        let plan = show::without_proposals(output.text());
        if !plan.is_empty() {
            out.extend([String::new(), markdown::render(&theme, &plan)]);
        }
    }
    notes.say();
    let printed = print(&out.join("\n"));
    Some(if status.text() == "succeeded" { printed } else { ExitCode::from(1) })
}

/// Do what an agent proposed without writing, now with leave to write.
pub fn approve_plan(args: &[&str], home: &Path, is_plain: bool) -> Option<ExitCode> {
    let (mut task, mut confirms) = (None, false);
    for arg in args {
        if *arg == "--confirm-spend" {
            confirms = true;
        } else if task.replace(value(arg)?).is_some() {
            return None;
        }
    }
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let plan = Work::of(&session.db, home, &rules, task?)?;
    let text = |name: &str| plan.meta.get(name).filter(|value| !value.is_null()).map(|value| value.as_str().ok_or(()));
    if text("mode")?.ok()? == "edit" || text("modo")?.ok()? == "edicion" {
        return None;
    }
    let sql = "SELECT provider, status, output FROM attempts WHERE task_id=? ORDER BY rowid DESC LIMIT 1";
    let row = session.db.query(sql, &[plan.task.as_str().into()]).ok()?.pop().filter(|row| row[1].text() == "succeeded")?;
    if row[2].text().is_empty() {
        return None;
    }
    let inner = plan.meta.get("workcopy")?.get("rel").map_or(Some(""), Value::as_str)?;
    let order = Order {
        folder: inner.split('/').filter(|part| !part.is_empty()).fold(plan.folder.clone(), |folder, part| folder.join(part)),
        task: &format!("{}\n\nApproved plan:\n{}", plan.objective, row[2].text()),
        provider: row[0].text(),
        data: text("data").unwrap_or(Ok("personal")).ok()?,
        patience: Duration::from_secs_f64(PATIENCE),
        project: plan.project()?,
        session: text("session").transpose().ok()?,
        mode: Some("edicion"),
        confirms,
        ..Order::default()
    };
    let new = match work(&order, &session, home, &Theme::for_stderr(is_plain), !is_plain)? {
        Ok(new) => new,
        Err(error) => return Some(broken(error)),
    };
    // The plan did not write anything, so nobody needs its copy.
    let closed = approve(&session.db, &plan.task, "plan", json!({"nueva": new.task}))
        .and_then(|()| plan.discard().map_err(|error| Error::new(error.to_string())))
        .and_then(|()| store::add_to_meta(&session.db, &plan.task, "agent.discarded", "discarded", &true.into()));
    if let Err(error) = closed {
        return Some(broken(error));
    }
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(texts.get("cli_approve_plan_title"), &plan.task), String::new()];
    out.extend(theme.summary(&texts.with("cli_plan_approved_run", &[("task", &new.task)]), Tone::Cyan));
    Some(print(&out.join("\n")))
}

#[cfg(test)]
mod tests_of_arguments {
    use super::*;

    #[test]
    fn an_order_has_a_folder_and_a_task() {
        let words = [".", "Fix it", "-p=agy", "--mode", "edit", "--allow-path", "a/**", "--allow-path=b", "--full-agent", "--timeout", "5"];
        let args = AgentArgs::parse(&words).unwrap();
        assert_eq!((args.folder, args.task, args.provider, args.mode), (".", "Fix it", Some("agy"), Some("edicion")));
        assert_eq!((args.allowed, args.full, args.confirms, args.timeout), (vec!["a/**", "b"], true, false, Some(5.0)));
        let args = AgentArgs::parse(&["--handoff=- done", "--", ".", "-x --full-agent"]).unwrap();
        assert_eq!((args.folder, args.task, args.handoff, args.full), (".", "-x --full-agent", Some("- done"), false));
    }

    #[test]
    fn the_rest_is_for_the_engine() {
        for words in [
            &["."][..],
            &[".", "a", "b"],
            &[".", "a", "--modo", "edicion"],
            &[".", "a", "--mode", "write"],
            &[".", "a", "--effort", "huge"],
            &[".", "a", "--session", ".s"],
            &[".", "a", "--full-agent=1"],
            &[".", "a", "--model"],
            &[".", "a", "--model="],
            &[".", ""],
        ] {
            assert_eq!(AgentArgs::parse(words), None, "{words:?}");
        }
    }
}
