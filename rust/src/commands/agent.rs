//! `chorastra agent`, `chorastra approve-plan` and `chorastra try-again`: a client or a local model works on a copy of a folder. The real folder is
//! only changed later, by `chorastra apply`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::ask::Notes;
use super::ask_args::{EFFORTS, wait};
use super::given::{Given, Known};
use super::review::{Scope, approve, around, broken, deal_rows, scope, scope_checked, show as show_files, tested, tests, warnings};
use super::{model_name, print, show};
use crate::agent::copy::Copy;
use crate::agent::deal::{self, Deal};
use crate::agent::edits::{self, Done, Place};
use crate::agent::events::short;
use crate::agent::message::{LOCAL, Request};
use crate::agent::tests::Tests;
use crate::chats::is_name;
use crate::connections::{self, Connection};
use crate::db::Error;
use crate::json::{is_set, object};
use crate::markdown;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::permissions;
use crate::plans::{self, Provider};
use crate::review::clash;
use crate::review::copy::{Work, resolve_best};
use crate::review::scope::blocked;
use crate::send::client::{self, Call, Client, Content, Kind};
use crate::send::files::{Rules, real};
use crate::send::guard::Around;
use crate::send::progress::{self, Progress};
use crate::send::rounds::{NEEDS, Rounds};
use crate::send::run::{self, Attempt, Task};
use crate::send::web::Web;
use crate::send::{process, project, store};
use crate::session::Session;
use crate::skills;
use crate::term::{Row, Theme, Tone};
use crate::text::{is_blank, is_space, length, lines, parse_py_float};

/// What an agent with tools of its own has to know about its place.
const EDITS_NOTE: &str = "You are working in a temporary copy. Edit files only within this folder. Do not run terminal commands. \
    Chorastra runs the tests afterwards, and the client rejects terminal commands and ends the turn. Do not commit.";
/// Codex looks at files with commands, and works closed in the folder and without network.
const CODEX_EDITS_NOTE: &str = "You are working in a temporary copy. Edit files only within this folder. Use the terminal only to find and \
    read files: do not build, run tests or commit. Chorastra runs the tests afterwards.";
const PLAN_NOTE: &str = "Do not edit files. Return a concrete plan listing files and proposed changes.";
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
    /// Who writes the checks that the work will have to pass.
    checks_by: Option<&'a str>,
    /// The programs of the project that it can use.
    tools: Vec<&'a str>,
}

impl<'a> AgentArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let known: [Known; 21] = [
            ("--confirm-spend", "confirm", false),
            ("--confirmo-gasto", "confirm", false),
            ("--full-agent", "full", false),
            ("-p", "provider", true),
            ("--provider", "provider", true),
            ("-m", "model", true),
            ("--model", "model", true),
            ("--effort", "effort", true),
            ("--data", "data", true),
            ("--timeout", "timeout", true),
            ("--project", "project", true),
            ("--proyecto", "project", true),
            ("--session", "session", true),
            ("--mode", "mode", true),
            ("--modo", "mode", true),
            ("--allow-path", "allow", true),
            ("--deny-path", "deny", true),
            ("--continue-copy", "copy", true),
            ("--handoff", "handoff", true),
            ("--checks-by", "checks", true),
            ("--tool", "tool", true),
        ];
        let given = Given::parse(words, 2..=2, &known)?;
        let effort = match given.one("effort") {
            Some(v) => Some(Some(v).filter(|e| EFFORTS.contains(e))?),
            None => None,
        };
        let timeout = match given.one("timeout") {
            Some(v) => Some(parse_py_float(v)?),
            None => None,
        };
        let mode = match given.one("mode") {
            Some(v) => Some(permissions::mode(v.trim_matches(is_space))?),
            None => None,
        };
        Some(AgentArgs {
            folder: given.places[0],
            task: given.places[1],
            provider: given.one("provider"),
            model: given.one("model"),
            effort,
            data: given.one("data"),
            timeout,
            project: given.one("project"),
            session: given.one("session"),
            mode,
            confirms: given.has("confirm"),
            allowed: given.all("allow").collect(),
            denied: given.all("deny").collect(),
            copy_of: given.one("copy"),
            handoff: given.one("handoff"),
            full: given.has("full"),
            checks_by: given.one("checks"),
            tools: given.all("tool").collect(),
        })
    }

    fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
    }

    fn session_name(&self) -> Option<&'a str> {
        self.session.filter(|s| !s.is_empty())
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
    /// Only the checks of the task are wanted. Inside, who will do it afterwards.
    pub checks_for: Option<Value>,
    /// The programs of this computer that it can use. What it does in them is not in its copy.
    pub connections: &'a [Connection],
    /// The checks that the work has to pass.
    pub deal: Option<&'a Deal>,
    /// How the task is called, when it is not what the agent has to do.
    pub title: Option<&'a str>,
}

/// Resolve an official CLI agent (`claude`, `agy`, `codex`) or a free local profile, matching `agent._resolve_agent_adapter`.
pub fn resolve_agent_provider(session: &Session, home: &Path, name: &str) -> Answer<(Provider, bool)> {
    let known = plans::providers_checked(session, home)?;
    if matches!(name, "claude" | "agy" | "codex") {
        let provider = known.into_iter().find(|provider| provider.name == name).or_unexpected()?;
        return Ok((provider, false));
    }
    if let Some(provider) = known.into_iter().find(|provider| provider.name == name && !provider.commercial) {
        return Ok((provider, true));
    }
    Err(Stop::refuse(session.texts, "cli_agent_unknown", &[("provider", name)]))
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
    call: Result<Call, String>,
    is_direct: bool,
    model: Option<String>,
    project: &'a str,
    /// What the user has accepted to spend, over the limit.
    spent: Option<Value>,
}

/// Do what an order says.
fn work_checked(order: &Order, session: &Session, home: &Path, theme: &Theme, is_shown: bool) -> Answer<Result<Work, Error>> {
    let mut agent = Prepared::new_checked(order, session, home, true)?;
    let attempts = agent.record(session).ok().or_unexpected()?;
    // From here on the task is recorded, so this program sees it through.
    process::prepare();
    Ok(agent.run(session, &attempts, theme, is_shown))
}

impl<'a> Prepared<'a> {
    /// Checked version matching `agent.run_agent` exact refusal order and DB admission record on `workcopy.prepare` refusal.
    pub fn new_checked(order: &'a Order<'a>, session: &Session, home: &'a Path, record_copy_refusal: bool) -> Answer<Self> {
        let around = Around::look_checked(&session.db, home)?;
        let settings = &session.settings;
        let (provider, is_local) = resolve_agent_provider(session, home, order.provider)?;
        plans::admit_checked(session, &provider, order.data, 0, false)?;
        if order.provider == "codex" {
            around.check_self(home, &provider, false)?;
        }
        let project = permissions::check_project(home, order.project)?;
        let perm_all = permissions::read_checked(home)?;
        let own = permissions::of(&perm_all, project);
        let raw_mode = order.mode.or_else(|| own.get("modo").and_then(Value::as_str)).or_unexpected()?;
        let Some(mode) = permissions::MODES.into_iter().find(|(_, stored)| *stored == raw_mode) else {
            let shown = py_repr_str(raw_mode);
            return Err(Stop::install(home, "err_mode", &[("mode", &shown)]));
        };
        let edits = mode.0 == "edit";
        // One that proposes does not change anything there either, and nobody needs them to write the checks.
        let mut taken = if order.checks_for.is_some() { Vec::new() } else { order.connections.to_vec() };
        taken.iter_mut().for_each(|one| one.changes &= edits);
        connections::check(&taken, &[provider.hands()], session.texts).map_err(Stop::Refuse)?;
        let checks_rule = match &order.checks_for {
            Some(_) => Some(deal::rule(session.texts).ok_or_else(|| Stop::refuse(session.texts, "deal_err_language", &[]))?),
            None => None,
        };
        if order.provider == "codex" {
            permissions::options_checked(home, "codex", mode.1, own.get("herramientas"))?;
        }
        let skilled = skills::apply(home, Some(&order.folder), &Rules::read_checked(home)?, session.texts, order.task)?;
        let memory = project::memory(session, home, project, &skilled.text, &[]).or_unexpected()?;
        let memory = Some(memory).filter(|memory| !memory.is_empty()).map(|memory| format!("## Project memory\n{memory}"));
        let memory = memory.into_iter().chain(skilled.said).collect::<Vec<_>>().join("\n\n");
        let handoff = order.handoff.map(|text| text.trim_matches(is_space)).filter(|text| !text.is_empty());
        let mut task =
            handoff.map_or_else(|| skilled.text.clone(), |text| format!("Previous step summary:\n{text}\n\nTask:\n{}", skilled.text));
        if let Some(deal) = order.deal {
            task += "\n\n";
            task += &deal.told();
        }
        let note = match order.provider {
            _ if checks_rule.is_some() => checks_rule.as_deref().unwrap_or_default(),
            _ if !edits => PLAN_NOTE,
            "codex" => CODEX_EDITS_NOTE,
            _ => EDITS_NOTE,
        };
        let mut prompt = format!("{task}\n\n{note}");
        if !memory.is_empty() {
            prompt = format!("{memory}\n\n## Task\n{prompt}");
        }
        let limit = own.get("umbral_tokens").filter(|limit| !limit.is_null()).map(|limit| limit.as_i64().or_unexpected()).transpose()?;
        let total = if provider.commercial {
            let fixed = plans::fixed_cost(&session.db, order.provider).or_unexpected()?;
            if fixed.is_null() { None } else { Some(fixed["tokens"].as_i64().or_unexpected()? + (length(&prompt) / 4) as i64) }
        } else {
            None
        };
        let over = permissions::check_spend(home, provider.commercial, total, limit, order.confirms)?;
        let spent = over.then(|| json!({"total": total, "umbral": limit}));
        let rules = Rules::read_checked(home)?;
        let reused = match order.copy_of.filter(|s| !s.is_empty()) {
            Some(other) => Some(copy_of_checked(session, home, &rules, &order.folder, other)?),
            None => None,
        };
        let scope = scope_checked(home, project, None, (order.allowed, order.denied))?;
        let mut meta = Map::new();
        let mut tell = |name: &str, value: Value| meta.insert(name.to_owned(), value);
        tell("data", order.data.into());
        tell("project", project.into());
        tell("mode", mode.0.into());
        tell("proyecto", project.into());
        tell("modo", mode.1.into());
        if is_local {
            tell("local_agent", true.into());
        }
        if let Some(other) = order.copy_of.filter(|s| !s.is_empty()) {
            tell("continued_from", other.into());
        }
        if let Some(handoff) = handoff {
            tell("handoff", handoff.into());
        }
        let (allowed, denied) = &scope;
        if !allowed.is_empty() || !denied.is_empty() {
            tell("scope", json!({"allow": allowed, "deny": denied}));
        }
        if !skilled.names.is_empty() {
            tell("skills", json!(skilled.names));
        }
        if let Some(who) = &order.checks_for {
            tell("deal", json!({"who": who}));
        }
        if !order.connections.is_empty() {
            tell("connections", order.connections.iter().map(Connection::record).collect());
        }
        if let Some(duel) = order.duel {
            tell("duel", duel.into());
        }
        if let Some(chat) = order.session {
            tell("session", chat.into());
        }
        let meta = Value::Object(meta);
        let id = store::new_id('T').ok().or_unexpected()?;
        let mut new = None;
        let (folder, about) = match reused {
            Some(reused) => reused,
            None => match Copy::new_checked(&rules, home, &order.folder, &id) {
                Ok(copy) => {
                    let pair = (copy.folder.clone(), copy.about.clone());
                    new = Some(copy);
                    pair
                }
                Err(Stop::Refuse(why)) => {
                    if record_copy_refusal {
                        record_failed_prepare(session, &id, order, &meta, spent.as_ref(), &why);
                    }
                    return Err(Stop::Refuse(why));
                }
                Err(stop) => return Err(stop),
            },
        };
        let tools = own.get("herramientas").filter(|tools| !tools.is_null());
        let tools = tools
            .map_or(Some(None), |tools| tools.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>().map(Some))
            .or_unexpected()?;
        let client = Client::new(provider, session).or_unexpected()?;
        let tests = if edits { Tests::of(&own, session.texts)? } else { None };
        let ready = Ready { order, home, rules, client, edits, scope, tests };
        let model = client::complete_for_provider(home, session, &ready.client.provider, order.model, order.effort)?;
        let request = Request {
            rules: &ready.rules,
            folder: &folder,
            task: &task,
            memory: &memory,
            edits,
            rule: checks_rule.as_deref(),
            home,
            project,
        };
        let may_be_direct = !is_local
            && !order.full
            && taken.is_empty()
            && tools.is_none()
            && settings.get("agent_direct") != Some(&Value::Bool(false))
            && !failed_before(session, order.task).or_unexpected()?;
        let mut message = None;
        if is_local {
            message = Some(request.message(&LOCAL).or_unexpected()?);
        } else if may_be_direct {
            message = request.direct(ready.client.provider.max_chars).or_unexpected()?;
        }
        let codex_lean = settings.get("codex_lean") != Some(&Value::Bool(false));
        let web = Web::of(order.task, order.data);
        let direct_call = if !is_local {
            message.as_ref().and_then(|msg| {
                ready
                    .client
                    .call_checked(
                        session,
                        home,
                        &Content { text: &msg.text, images: &[], web, connections: &[] },
                        model.as_deref(),
                        order.effort,
                        None,
                    )
                    .ok()
            })
        } else {
            None
        };
        let is_direct = !is_local && direct_call.is_some();
        let call = match direct_call {
            Some(call) => Ok(call),
            None if is_local => {
                let msg = message.as_ref().or_unexpected()?;
                match ready.client.call_checked(
                    session,
                    home,
                    &Content { text: &msg.text, images: &[], web: Web::No, connections: &taken },
                    model.as_deref(),
                    order.effort,
                    None,
                ) {
                    Ok(call) => Ok(call),
                    Err(Stop::Refuse(why)) => Err(why),
                    Err(stop) => return Err(stop),
                }
            }
            None => {
                message = None;
                let place = client::Work { folder: &folder, mode: mode.1, tools: tools.as_deref(), connections: &taken };
                match ready.client.work_checked(home, codex_lean, &prompt, model.as_deref(), order.effort, &place) {
                    Ok(call) => Ok(call),
                    Err(Stop::Refuse(why)) => Err(why),
                    Err(stop) => return Err(stop),
                }
            }
        };
        let (prompt, whole_files) = message.map_or((prompt, Vec::new()), |message| (message.text, message.whole_files));
        Ok(Prepared { ready, id, new, folder, about, meta, prompt, whole_files, call, is_direct, model, project, spent })
    }

    /// Write the task down, with its only attempt.
    pub fn record(&mut self, session: &Session) -> Result<Vec<String>, Error> {
        let order = self.ready.order;
        let attempt = store::NewAttempt { provider: order.provider, model: order.model, simulated: false };
        let task = store::NewTask {
            kind: "agent",
            objective: order.title.unwrap_or(order.task),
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
        let Prepared { ready, id, folder, about, prompt, whole_files, call, is_direct, model, project, spent, .. } = self;
        let (order, home) = (ready.order, ready.home);
        if let Some(spent) = spent {
            approve(&session.db, &id, "gasto", "cli", spent)?;
        }
        store::add_to_meta(&session.db, &id, "agent.workcopy", "workcopy", &about)?;
        if is_direct {
            store::add_to_meta(&session.db, &id, "agent.direct", "direct_edit", &true.into())?;
        }
        let names = model_name(order.provider).to_owned();
        let progress = Progress { theme, texts: session.texts, names, streams: true, home, attempts, work: progress::Work::Files };
        let checks = run::folder(home, &attempts[0]).join("checks");
        let mut deal = order.deal.cloned();
        if let Some(deal) = deal.as_mut().filter(|deal| !deal.is_seen() && call.is_ok()) {
            deal.look(&folder, &checks, session.texts);
        }
        match call {
            Ok(call) => {
                let rounds = Rounds::new(home, project, order.task, &prompt, &ready.client, Web::of(order.task, order.data))
                    .with(model.as_deref(), order.effort)
                    .inside(&folder);
                let running = [Attempt { id: &attempts[0], client: &ready.client, call, rounds: is_direct.then_some(&rounds) }];
                let task = Task { id: &id, home, prompt: &prompt, patience: order.patience, texts: session.texts };
                progress.during(is_shown, || run::all(&task, &running));
            }
            Err(why) => run::fail_admission(&session.db, &id, &attempts[0], why),
        }
        if !ready.client.provider.commercial || is_direct {
            ready.finish(session, &id, &attempts[0], &folder, &whole_files)?;
        }
        if order.checks_for.is_some() {
            ready.agree(session, &id, &attempts[0])?;
        }
        ready.test(session, &id, &attempts[0], &folder)?;
        ready.test_together(session, &id, &attempts[0])?;
        if let Some(deal) = &deal {
            ready.judge(session, (&id, &attempts[0]), deal, &folder, &checks)?;
        }
        Work::of(&session.db, home, &ready.rules, &id)
            .ok_or_else(|| Error::new(session.texts.with("agent_err_not_workcopy", &[("task", &id)])))
    }
}

/// Record the failed `admission` task/attempt when `workcopy.prepare` refuses.
fn record_failed_prepare(session: &Session, id: &str, order: &Order, meta: &Value, spent: Option<&Value>, why: &str) {
    let attempt = store::NewAttempt { provider: order.provider, model: order.model, simulated: false };
    let task = store::NewTask { kind: "agent", objective: order.task, parent: None, attempts: &[attempt], prompt: order.task, meta };
    if let Ok(attempts) = store::create_as(&session.db, id, &task) {
        if let Some(spent) = spent {
            let _ = approve(&session.db, id, "gasto", "cli", spent.clone());
        }
        if let Some(aid) = attempts.first() {
            let _ = store::finish(&session.db, id, aid, &store::Outcome::failed("admission", why.to_owned()));
        }
    }
}

/// Validate `--continue-copy TASK` in a fixed order.
fn copy_of_checked(session: &Session, home: &Path, rules: &Rules, folder: &Path, task: &str) -> Answer<(PathBuf, Value)> {
    let rows = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]).or_unexpected()?;
    let Some(row) = rows.first().filter(|row| row[0].text() == "agent") else {
        return Err(Stop::install(home, "err_not_agent_task", &[("task", task)]));
    };
    let meta = object(&row[1]).or_unexpected()?;
    if is_set(meta.get("discarded")) {
        return Err(Stop::install(home, "err_copy_gone_discarded", &[("task", task)]));
    }
    if is_set(meta.get("applied")) {
        return Err(Stop::install(home, "err_copy_gone_applied", &[("task", task)]));
    }
    let wc = meta.get("workcopy").and_then(Value::as_object);
    let Some(shown) = wc.and_then(|w| w.get("work")).and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return Err(Stop::refuse(session.texts, "agent_err_not_workcopy", &[("task", task)]));
    };
    let root = real(home).or_unexpected()?.join("work");
    let work_res = resolve_best(Path::new(shown)).or_unexpected()?;
    if !work_res.starts_with(&root) || work_res == root {
        return Err(Stop::refuse(session.texts, "sec_workcopy_outside_home", &[("path", shown)]));
    }
    let src_folder = wc.and_then(|w| w.get("folder")).and_then(Value::as_str).or_unexpected()?;
    if resolve_best(Path::new(src_folder)).or_unexpected()? != resolve_best(folder).or_unexpected()? {
        return Err(Stop::install(home, "err_copy_other_folder", &[]));
    }
    if !Path::new(shown).exists() {
        return Err(Stop::install(home, "err_copy_gone", &[("task", task)]));
    }
    let mut about = meta.get("workcopy").or_unexpected()?.clone();
    let cwd_raw = about.get("cwd").and_then(Value::as_str).or_unexpected()?;
    let cwd = real(Path::new(cwd_raw)).filter(|cwd| cwd.starts_with(&work_res) && rules.allows(cwd)).or_unexpected()?;
    about["continued_from"] = task.into();
    Ok((cwd, about))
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

/// The agents of a duel may share what the tests use, so their tests go one at a time.
static TURN: Mutex<()> = Mutex::new(());

impl Ready<'_> {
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
        // Whoever only says that a check is wrong has nothing to change.
        if self.order.deal.is_some() && blocked.is_empty() && !deal::doubts(&output).is_empty() {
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

    /// Keep the checks that a model wrote, for the user to accept them. An answer without any is a failure.
    fn agree(&self, session: &Session, task: &str, attempt: &str) -> Result<(), Error> {
        let (texts, db) = (session.texts, &session.db);
        let Ended { status, output } = self.ended(session, attempt)?;
        if status != "succeeded" {
            return Ok(());
        }
        match Deal::read(&output) {
            Ok((deal, left_out)) => {
                let mut kept = deal.json();
                (kept["who"], kept["left_out"]) = (json!(self.order.checks_for), left_out.into());
                store::add_and_tell(db, task, "agent.deal", &json!({"deal": kept}), json!({"checks": deal.checks.len()}))
            }
            Err(why) => {
                let details = if why.is_empty() { short(&output) } else { why };
                store::reject(db, task, attempt, &texts.with("deal_err_none", &[("details", &details), ("provider", self.order.provider)]))
            }
        }
    }

    /// See whether the work is what was agreed.
    fn judge(&self, session: &Session, (task, attempt): (&str, &str), deal: &Deal, folder: &Path, place: &Path) -> Result<(), Error> {
        let Ended { status, output } = self.ended(session, attempt)?;
        if status != "succeeded" || !real(folder).is_some_and(|folder| folder.is_dir() && self.rules.allows(&folder)) {
            return Ok(());
        }
        let judged = deal.judge(folder, place, &output, session.texts);
        let [kept, broken, doubted] = deal::count(&judged);
        store::add_and_tell(
            &session.db,
            task,
            "agent.deal",
            &json!({"deal": judged}),
            json!({"kept": kept, "broken": broken, "doubted": doubted}),
        )
    }

    /// When the tests pass, run them again with what other agents did meanwhile in the same folder: what passes on its own may not
    /// pass together.
    fn test_together(&self, session: &Session, task: &str, attempt: &str) -> Result<(), Error> {
        let (db, home) = (&session.db, self.home);
        let Some(tests) = self.tests.as_ref().filter(|_| self.order.duel.is_none()) else { return Ok(()) };
        let Some(work) = Work::of(db, home, &self.rules, task) else { return Ok(()) };
        let passed = work.meta.get("pruebas").is_some_and(|tests| tests["copia"]["rc"] == 0);
        if !passed || !work.changes().is_some_and(|files| !files.is_empty()) {
            return Ok(());
        }
        let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = run::folder(home, attempt).join("together.txt");
        let found = clash::test(db, home, &self.rules, &work, tests, &kept, session.texts);
        if found.is_empty() {
            return Ok(());
        }
        let told: Map<String, Value> = found.iter().map(|(other, result)| (other.clone(), result["rc"].clone())).collect();
        store::add_and_tell(db, task, "agent.together", &json!({"together": found}), told.into())
    }

    /// Run the tests that the user approved for the project, if the agent did its part.
    fn test(&self, session: &Session, task: &str, attempt: &str, folder: &Path) -> Result<(), Error> {
        let Some(tests) = &self.tests else { return Ok(()) };
        if self.ended(session, attempt)?.status != "succeeded" {
            return Ok(());
        }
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

pub fn agent(args: &AgentArgs, home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    if let Some(chat) = args.session_name()
        && !(is_name(chat) && is_name(args.project()))
    {
        return Err(Stop::refuse(session.texts, "cli_err_invalid_project_or_session", &[]));
    }
    if args.checks_by.is_some() && args.copy_of.is_some_and(|copy| !copy.is_empty()) {
        return Err(Stop::refuse(session.texts, "deal_err_copy", &[]));
    }
    if args.checks_by.is_some() {
        // Nobody writes checks for a work that could not start.
        let (provider, _) = resolve_agent_provider(&session, home, args.provider.unwrap_or("claude"))?;
        plans::admit_checked(&session, &provider, args.data.unwrap_or("personal"), 0, false)?;
    }
    let theme = Theme::for_stderr(is_plain);
    let (provider, model) = (args.provider.unwrap_or("claude"), args.model.filter(|s| !s.is_empty()));
    // Whoever writes the checks goes first, and the one of the order does the work once the user accepts them.
    let checks_for = args.checks_by.map(|_| json!({"provider": provider, "model": model, "effort": args.effort}));
    let is_deal = checks_for.is_some();
    let connections = connections::named_in(home, args.project(), &args.tools, session.texts).map_err(Stop::Refuse)?;
    let order = Order {
        folder: args.folder.into(),
        task: args.task,
        provider: args.checks_by.unwrap_or(provider),
        model: model.filter(|_| !is_deal),
        effort: args.effort.filter(|_| !is_deal),
        data: args.data.unwrap_or("personal"),
        patience: wait(args.timeout.unwrap_or(PATIENCE)),
        project: args.project(),
        session: args.session_name(),
        mode: if is_deal { Some("preguntar") } else { args.mode },
        confirms: args.confirms,
        allowed: &args.allowed,
        denied: &args.denied,
        duel: None,
        copy_of: args.copy_of,
        handoff: args.handoff,
        full: args.full,
        checks_for,
        connections: &connections,
        deal: None,
        title: None,
    };
    Ok(match work_checked(&order, &session, home, &theme, !is_plain)? {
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
    if let Some(deal) = work.meta.get("deal").filter(|deal| deal["checks"].is_array()) {
        out.push(String::new());
        out.extend(deal_rows(deal, texts, &theme));
        if order.checks_for.is_some() {
            out.push(String::new());
            out.extend(theme.summary(&texts.with("cli_deal_next", &[("task", &work.task)]), Tone::Cream));
            notes.say();
            return Some(print(&out.join("\n")));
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
        out.extend(around(session, home, &Rules::read(home)?, work, &files, &theme));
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
pub fn approve_plan(args: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let known = [("--confirm-spend", "confirm", false), ("--confirmo-gasto", "confirm", false), ("--without-check", "without", true)];
    let given = Given::parse(args, 1..=1, &known).or_unexpected()?;
    let (task_id, confirms) = (given.places[0], given.has("confirm"));
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let rows = session.db.query("SELECT kind, objective, meta FROM tasks WHERE id=?", &[task_id.into()]).or_unexpected()?;
    let Some(row) = rows.first() else {
        return Err(Stop::install(home, "err_agent_plan_not_pending", &[("task", task_id)]));
    };
    let meta = object(&row[2]).or_unexpected()?;
    let raw_mode = meta.get("modo").and_then(Value::as_str).or_else(|| meta.get("mode").and_then(Value::as_str)).unwrap_or("preguntar");
    let writes = matches!(raw_mode, "edicion" | "edit");
    if row[0].text() != "agent" || writes {
        return Err(Stop::install(home, "err_agent_plan_not_pending", &[("task", task_id)]));
    }
    let sql = "SELECT provider, status, output FROM attempts WHERE task_id=? ORDER BY rowid DESC LIMIT 1";
    let att_rows = session.db.query(sql, &[task_id.into()]).or_unexpected()?;
    let Some(att) = att_rows.first().filter(|r| r[1].text() == "succeeded" && !r[2].text().is_empty()) else {
        return Err(Stop::install(home, "err_agent_plan_failed", &[("task", task_id)]));
    };
    let plan = Work::of_checked(&session.db, home, &rules, session.texts, task_id, true)?;
    let text = |name: &str| plan.meta.get(name).filter(|value| !value.is_null()).map(|value| value.as_str().ok_or(()));
    let inner = plan.meta.get("workcopy").and_then(|wc| wc.get("rel")).map_or(Some(""), Value::as_str).or_unexpected()?;
    let deal = plan.meta.get("deal").and_then(Deal::of);
    let checks = deal.as_ref().map_or(0, |deal| deal.checks.len());
    let mut left_out: Vec<usize> = Vec::new();
    for number in given.all("without") {
        let known = number.trim().parse().ok().filter(|n| (1..=checks).contains(n));
        left_out.push(known.ok_or_else(|| Stop::refuse(session.texts, "deal_err_number", &[("number", number)]))?);
    }
    let deal = deal.map(|deal| deal.without(&left_out));
    if deal.as_ref().is_some_and(|deal| deal.checks.is_empty()) {
        return Err(Stop::refuse(session.texts, "deal_err_empty", &[]));
    }
    // Somebody else wrote the checks, and the one that the user chose does the work.
    let who = deal.as_ref().and_then(|_| plan.meta.get("deal")?.get("who"));
    let who = |name: &str| who.and_then(|who| who.get(name)).and_then(Value::as_str);
    let objective =
        if deal.is_some() { plan.objective.clone() } else { format!("{}\n\nApproved plan:\n{}", plan.objective, att[2].text()) };
    let globs = |name: &str| -> Vec<&str> {
        let named = plan.meta.get("scope").and_then(|scope| scope.get(name)).and_then(Value::as_array);
        named.into_iter().flatten().filter_map(Value::as_str).collect()
    };
    let (allowed, denied) = (globs("allow"), globs("deny"));
    // It was proposed over the work of another task, so it is done there. What was applied is already in the folder.
    let shared = text("continued_from").transpose().ok().or_unexpected()?;
    let goes_on = |task: &&str| {
        let rows = session.db.query("SELECT meta FROM tasks WHERE id=?", &[(*task).into()]).unwrap_or_default();
        rows.first().and_then(|row| object(&row[0])).is_some_and(|meta| !is_set(meta.get("applied")))
    };
    let project = plan.project().or_unexpected()?;
    let named = plan.meta.get("connections").and_then(Value::as_array).into_iter().flatten();
    let named: Vec<&str> = named.filter_map(|one| one["name"].as_str()).collect();
    let connections = connections::named_in(home, project, &named, session.texts).map_err(Stop::Refuse)?;
    let order = Order {
        copy_of: shared.filter(goes_on),
        connections: &connections,
        folder: inner.split('/').filter(|part| !part.is_empty()).fold(plan.folder.clone(), |folder, part| folder.join(part)),
        task: &objective,
        provider: who("provider").unwrap_or(att[0].text()),
        model: who("model"),
        effort: who("effort"),
        data: text("data").unwrap_or(Ok("personal")).ok().or_unexpected()?,
        patience: Duration::from_secs_f64(PATIENCE),
        project,
        session: text("session").transpose().ok().or_unexpected()?,
        mode: Some("edicion"),
        confirms,
        allowed: &allowed,
        denied: &denied,
        deal: deal.as_ref(),
        ..Order::default()
    };
    let aside = Theme::for_stderr(is_plain);
    let mut new = match work_checked(&order, &session, home, &aside, !is_plain)? {
        Ok(new) => new,
        Err(error) => return Ok(broken(error)),
    };
    if let Some(again) = second_try(&order, &new, &session, home, &aside, !is_plain)? {
        new = again;
    }
    // The plan did not write anything, so nobody needs its copy.
    let closed = approve(&session.db, &plan.task, "plan", "cli", json!({"nueva": new.task}))
        .and_then(|()| if shared.is_some() { Ok(()) } else { plan.discard().map_err(|error| Error::new(error.to_string())) })
        .and_then(|()| store::add_to_meta(&session.db, &plan.task, "agent.discarded", "discarded", &true.into()));
    if let Err(error) = closed {
        return Ok(broken(error));
    }
    let title = session.texts.get("cli_approve_plan_title");
    how_it_went(&session, &new, (title, &plan.task), "cli_plan_approved_run", deal.is_some(), is_plain)
}

/// Say how the work of a plan or of a deal ended. It is a failure while it does not do what was agreed.
fn how_it_went(session: &Session, new: &Work, (title, task): (&str, &str), done: &str, is_deal: bool, is_plain: bool) -> Answer<ExitCode> {
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(title, task), String::new()];
    let judged = new.meta.get("deal").filter(|judged| deal::is_judged(judged));
    if let Some(judged) = judged {
        out.extend(deal_rows(judged, texts, &theme));
        out.push(String::new());
    }
    out.extend(theme.summary(&texts.with(done, &[("task", &new.task)]), Tone::Cyan));
    let sql = "SELECT error FROM attempts WHERE task_id=? AND status<>'succeeded' ORDER BY rowid DESC LIMIT 1";
    let trouble = session.db.query(sql, &[new.task.as_str().into()]).or_unexpected()?.pop();
    if let Some(row) = trouble.filter(|row| !row[0].text().is_empty()) {
        out.extend(theme.wrap(&texts.with("cli_agent_error", &[("error", row[0].text())]), 2, Tone::Error));
    }
    let printed = print(&out.join("\n"));
    let is_kept = judged.is_some_and(|judged| deal::pending(judged).is_none());
    Ok(if is_deal && !is_kept { ExitCode::from(1) } else { printed })
}

/// Give what a work did not fulfil of its deal to another model, which corrects it in the same copy.
pub fn try_again(args: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let known = [
        ("-p", "provider", true),
        ("--provider", "provider", true),
        ("-m", "model", true),
        ("--model", "model", true),
        ("--effort", "effort", true),
        ("--confirm-spend", "confirm", false),
    ];
    let given = Given::parse(args, 1..=1, &known).or_unexpected()?;
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let (texts, task) = (session.texts, given.places[0]);
    let provider = given.one("provider").or_unexpected()?;
    let first = Work::of_checked(&session.db, home, &rules, texts, task, true)?;
    let judged = first.meta.get("deal").filter(|judged| deal::is_judged(judged));
    let failed = judged.and_then(|judged| Some((Deal::of(judged)?, deal::pending(judged)?, deal::failed(judged).join("; "))));
    let Some((deal, pending, failed)) = failed else {
        return Err(Stop::refuse(texts, "again_err_nothing", &[("task", task)]));
    };
    let objective = objective_of(&session, &first, &deal).or_unexpected()?;
    let title = texts.with("deal_again", &[("who", model_name(provider)), ("failed", &failed)]);
    let text = |name: &str| first.meta.get(name).and_then(Value::as_str);
    let globs = |name: &str| -> Vec<&str> {
        let named = first.meta.get("scope").and_then(|scope| scope.get(name)).and_then(Value::as_array);
        named.into_iter().flatten().filter_map(Value::as_str).collect()
    };
    let (allowed, denied) = (globs("allow"), globs("deny"));
    let project = first.project().or_unexpected()?;
    let named = first.meta.get("connections").and_then(Value::as_array).into_iter().flatten();
    let named: Vec<&str> = named.filter_map(|one| one["name"].as_str()).collect();
    let connections = connections::named_in(home, project, &named, texts).map_err(Stop::Refuse)?;
    let order = Order {
        folder: first.folder.clone(),
        task: &objective,
        provider,
        model: given.one("model").filter(|model| !model.is_empty()),
        effort: given.one("effort").filter(|effort| EFFORTS.contains(effort)),
        data: text("data").unwrap_or("personal"),
        patience: Duration::from_secs_f64(PATIENCE),
        project,
        session: text("session"),
        mode: Some("edicion"),
        confirms: given.has("confirm"),
        allowed: &allowed,
        denied: &denied,
        copy_of: Some(task),
        handoff: Some(&pending),
        connections: &connections,
        deal: Some(&deal),
        title: Some(&title),
        ..Order::default()
    };
    match work_checked(&order, &session, home, &Theme::for_stderr(is_plain), !is_plain)? {
        Ok(new) => how_it_went(&session, &new, (texts.get("cli_try_again_title"), task), "cli_again_done", true, is_plain),
        Err(error) => Ok(broken(error)),
    }
}

/// What was asked when the deal was made. The tries after the first are called by what had failed.
fn objective_of(session: &Session, work: &Work, deal: &Deal) -> Option<String> {
    let (mut objective, mut meta) = (work.objective.clone(), work.meta.clone());
    for _ in 0..100 {
        let Some(before) = meta.get("continued_from").and_then(Value::as_str) else { break };
        let row = session.db.query("SELECT objective, meta FROM tasks WHERE id=?", &[before.into()]).ok()?.pop()?;
        let about = object(&row[1])?;
        // The copy may have had other work before, with other checks or none.
        if about.get("deal").and_then(Deal::of).is_none_or(|known| !known.is_same(deal)) {
            break;
        }
        (objective, meta) = (row[0].text().to_owned(), about);
    }
    Some(objective)
}

/// Give the agent what failed, once, to correct it in the same copy. Nothing when there is nothing to correct or it cannot go on.
fn second_try(order: &Order, first: &Work, session: &Session, home: &Path, theme: &Theme, is_shown: bool) -> Answer<Option<Work>> {
    let Some(judged) = first.meta.get("deal").filter(|_| order.deal.is_some() && !run::INTERRUPTED.load(Ordering::Relaxed)) else {
        return Ok(None);
    };
    let (Some(pending), Some(deal)) = (deal::pending(judged).filter(|_| deal::is_judged(judged)), Deal::of(judged)) else {
        return Ok(None);
    };
    let title = session.texts.with("deal_second_try", &[("failed", &deal::failed(judged).join("; "))]);
    let again = Order {
        folder: order.folder.clone(),
        copy_of: Some(&first.task),
        handoff: Some(&pending),
        deal: Some(&deal),
        title: Some(&title),
        checks_for: None,
        ..*order
    };
    match work_checked(&again, session, home, theme, is_shown) {
        Ok(work) => Ok(work.ok()),
        // Without quota or leave to spend, the first try is what there is.
        Err(Stop::Refuse(_)) => Ok(None),
        Err(stop) => Err(stop),
    }
}

#[cfg(test)]
mod tests_of_arguments {
    use super::*;
    use crate::commands::given::typed;

    fn parse(words: &[&str]) -> Option<AgentArgs<'static>> {
        AgentArgs::parse(&typed("agent", words)?)
    }

    #[test]
    fn an_order_has_a_folder_and_a_task() {
        let words = [".", "Fix it", "-p=agy", "--mode", "edit", "--allow-path", "a/**", "--allow-path=b", "--full-agent", "--timeout", "5"];
        let args = parse(&words).unwrap();
        assert_eq!((args.folder, args.task, args.provider, args.mode), (".", "Fix it", Some("agy"), Some("edicion")));
        assert_eq!((args.allowed, args.full, args.confirms, args.timeout), (vec!["a/**", "b"], true, false, Some(5.0)));
        let args = parse(&["--handoff=- done", "--", ".", "-x --full-agent"]).unwrap();
        assert_eq!((args.folder, args.task, args.handoff, args.full), (".", "-x --full-agent", Some("- done"), false));
        // Runtime-refusable flags and aliases now parse cleanly.
        assert_eq!(parse(&[".", "a", "--modo", "edicion"]).unwrap().mode, Some("edicion"));
        assert!(parse(&[".", "a", "--session", ".s"]).is_some());
        assert!(parse(&[".", "a", "--confirmo-gasto"]).unwrap().confirms);
    }

    #[test]
    fn what_is_wrong_is_not_an_order() {
        for words in [
            &["."][..],
            &[".", "a", "b"],
            &[".", "a", "--mode", "write"],
            &[".", "a", "--effort", "huge"],
            &[".", "a", "--full-agent=1"],
            &[".", "a", "--model"],
        ] {
            assert_eq!(parse(words), None, "{words:?}");
        }
    }
}
