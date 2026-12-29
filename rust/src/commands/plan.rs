//! `chorastra orchestrator` and `chorastra plan`: who prepares the plans of a project, and a new plan. When the first of
//! the chain cannot do it, the next one that the user chose gets the same message.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use super::ask::{Conditions, Notes};
use super::ask_args::seconds;
use super::given::{Given, Known, is_value_token, resolve_flag};
use super::review::broken;
use super::{model_name, plan_run, print, refuse, shown};
use crate::assistant::expand_user;
use crate::chats::is_name;
use crate::config;
use crate::db::{Error, Row as Cells};
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::plan::roles::Roles;
use crate::plan::steps;
use crate::plans::{self, Provider};
use crate::review::copy::resolve_best;
use crate::send::client::{Call, Client, Content, choose_model_for_provider};
use crate::send::guard::Around;
use crate::send::hash;
use crate::send::history::{Budget, history};
use crate::send::progress::{Progress, Work};
use crate::send::run::{self, Attempt, Task};
use crate::send::{process, project, quota, store};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{is_space, parse_py_int};

#[derive(Default, Debug, PartialEq)]
pub struct PlanArgs<'a> {
    /// The objective, or `run` and a task.
    words: Vec<&'a str>,
    project: Option<&'a str>,
    session: Option<&'a str>,
    data: Option<&'a str>,
    history: Option<Budget>,
    chain: Option<Vec<&'a str>>,
    executors: Option<Vec<&'a str>>,
    timeout: Option<f64>,
    use_reserve: bool,
    pub folder: Option<&'a str>,
    /// The only steps to run.
    pub steps: Vec<i64>,
    /// Whether to run them, and not only say what would be done.
    pub yes: bool,
    pub confirms: bool,
    pub skips_invalid: bool,
}

/// Names separated by commas, matching `orchestrator._lista`.
fn parse_list(raw: &str) -> Option<Vec<&str>> {
    if raw.is_empty() {
        return None;
    }
    Some(raw.split(',').map(|name| name.trim_matches(is_space)).filter(|name| !name.is_empty()).collect())
}

impl<'a> PlanArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        const KNOWN: [Known; 21] = [
            ("--use-reserve", "use_reserve", false),
            ("--yes", "yes", false),
            ("--si", "yes", false),
            ("--confirm-spend", "confirm", false),
            ("--confirmo-gasto", "confirm", false),
            ("--skip-invalid", "skip_invalid", false),
            ("--project", "project", true),
            ("--session", "session", true),
            ("--data", "data", true),
            ("--budget", "budget", true),
            ("--presupuesto", "budget", true),
            ("--chain", "chain", true),
            ("--cadena", "chain", true),
            ("--executors", "executors", true),
            ("--ejecutores", "executors", true),
            ("--timeout", "timeout", true),
            ("--step", "step", true),
            ("--paso", "step", true),
            ("--folder", "folder", true),
            ("--repo", "folder", true),
            ("--", "sep", false),
        ];
        let mut args = PlanArgs::default();
        let mut words = words.iter().copied();
        let mut is_closed = false;
        while let Some(word) = words.next() {
            if word == "--" {
                if is_closed || !args.words.is_empty() {
                    return None;
                }
                args.words.extend(words.by_ref());
                break;
            }
            if is_value_token(word) {
                // Words after an option are not part of the objective, and argparse reports unrecognized args.
                if is_closed {
                    return None;
                }
                args.words.push(word);
                continue;
            }
            is_closed = !args.words.is_empty();
            let (name, takes, joined) = resolve_flag(word, &KNOWN[..20])?;
            if !takes {
                if joined.is_some() {
                    return None;
                }
                match name {
                    "use_reserve" => args.use_reserve = true,
                    "yes" => args.yes = true,
                    "confirm" => args.confirms = true,
                    "skip_invalid" => args.skips_invalid = true,
                    _ => return None,
                }
                continue;
            }
            let raw_given = joined.or_else(|| words.next().filter(|v| is_value_token(v)))?;
            let given = || (!raw_given.is_empty()).then_some(raw_given);
            match name {
                "project" => args.project = Some(raw_given),
                "session" => args.session = Some(raw_given),
                "data" => args.data = Some(raw_given),
                "budget" => args.history = Some(Budget::named(given()?.trim_matches(is_space))?),
                "chain" => args.chain = parse_list(raw_given).filter(|v| !v.is_empty()),
                "executors" => args.executors = parse_list(raw_given).filter(|v| !v.is_empty()),
                "timeout" => args.timeout = Some(seconds(given()?)?),
                "step" => args.steps.push(parse_py_int(given()?)?),
                "folder" => args.folder = Some(raw_given),
                _ => return None,
            }
        }
        let right = !args.words.is_empty() && args.words.iter().all(|word| !word.contains('\0'));
        right.then_some(args)
    }

    fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
    }

    fn session_name(&self) -> Option<&'a str> {
        self.session.filter(|s| !s.is_empty())
    }
}

/// Checked folder resolution matching `orchestrator._resolve_folder` (`err_folder`).
pub fn folder_checked(home: &Path, named: &str) -> Answer<PathBuf> {
    let expanded = expand_user(named).unwrap_or_else(|| PathBuf::from(named));
    let resolved = resolve_best(&expanded).defer()?;
    if !resolved.is_dir() {
        return Err(Stop::install(home, "err_folder", &[("path", named)]));
    }
    Ok(resolved)
}

pub fn orchestrator(args: &[&str], home: &Path, theme: &Theme) -> Answer<String> {
    let known =
        [("--chain", "chain", true), ("--cadena", "chain", true), ("--executors", "executors", true), ("--ejecutores", "executors", true)];
    let given = Given::parse_raw(args, 0..=1, &known).defer()?;
    let project = given.places.first().copied().filter(|s| !s.is_empty()).unwrap_or("general");
    let chain = given.one("chain").and_then(parse_list);
    let executors = given.one("executors").and_then(parse_list);
    let session = Session::open_checked(home)?;
    if chain.is_some() || executors.is_some() {
        let known = plans::providers_checked(&session, home)?;
        let known: Vec<&str> = known.iter().map(|provider| provider.name.as_str()).collect();
        Roles::change_checked(home, project, chain.as_deref(), executors.as_deref(), &known)?.ok().defer()?;
    }
    let (roles, texts) = (Roles::of_checked(home, project)?, session.texts);
    let mut out = vec![theme.header(texts.get("cli_orq_title"), project), String::new()];
    out.extend(theme.pair_at(12, texts.get("cli_orq_label_chain"), &roles.chain.join(" → "), Tone::Cyan));
    out.extend(theme.pair_at(12, texts.get("cli_orq_label_executors"), &roles.executors.join(", "), Tone::Cream));
    Ok(out.join("\n"))
}

pub fn plan(args: &PlanArgs, home: &Path, is_plain: bool) -> Option<ExitCode> {
    let theme = Theme::for_stderr(is_plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let mut stdout_prefix: Vec<String> = Vec::new();
    let res = match args.words[..] {
        ["run" | "ejecutar", task] => plan_run::run_checked(task, args, home, is_plain, &mut stdout_prefix),
        ["run" | "ejecutar", ..] => run_usage_error(home),
        _ => request_checked(args, home, is_plain, &mut notes),
    };
    match res {
        Ok(code) => Some(code),
        Err(Stop::Defer) => None,
        Err(Stop::Refuse(why)) => {
            if !stdout_prefix.is_empty() {
                let _ = print(&stdout_prefix.join("\n"));
            }
            notes.say();
            Some(refuse(&why, Texts::of(config::language(home)), is_plain))
        }
    }
}

fn run_usage_error(home: &Path) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    Around::look_checked(&session.db, home)?;
    Err(Stop::refuse(session.texts, "cli_orq_err_exec_usage", &[]))
}

/// Somebody of the chain, ready to be asked.
struct Link {
    client: Client,
    model: Option<String>,
    call: Result<Call, String>,
}

/// Why somebody of the chain is left out, matching `orchestrator.estado_de` + `orchestration.disponibles`.
fn left_out(session: &Session, provider: Option<&Provider>, data: &str) -> Option<Option<String>> {
    let because = |key: &str| Some(Some(session.texts.get(key).to_owned()));
    let Some(provider) = provider else { return because("orq_skip_no_status") };
    if provider.client.is_some_and(|client| !plans::installed(client)) {
        return because("orq_skip_not_installed");
    }
    let enabled = plans::is_on(session, provider);
    let admits = plans::admit_checked(session, provider, data, 0, false).is_ok();
    if provider.commercial
        && enabled
        && admits
        && let Some(why) = quota::closed(&session.db, provider)?
    {
        return because(&format!("access_{why}"));
    }
    if !enabled {
        return because("orq_skip_disabled");
    }
    if !admits {
        return because("orq_skip_data");
    }
    if provider.client.is_some() && quota::is_in_reserve(session, provider)? {
        return because("orq_skip_reserve");
    }
    Some(None)
}

/// Ask for a plan, explaining refusals directly in Rust before creating any task.
fn request_checked(args: &PlanArgs, home: &Path, is_plain: bool, notes: &mut Notes) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let around = Around::look_checked(&session.db, home)?;
    let objective = args.words.join(" ");
    let objective = objective.trim_matches(is_space);
    let project = args.project();
    if objective.is_empty() || !is_name(project) || args.session_name().is_some_and(|s| !is_name(s)) {
        return Err(Stop::refuse(texts, "cli_orq_err_plan_usage", &[]));
    }
    let data = args.data.unwrap_or("personal");
    let roles = Roles::of_checked(home, project)?;
    let own = |list: &Vec<&str>| list.iter().map(|name| (*name).to_owned()).collect();
    let chain = args.chain.as_ref().map_or(roles.chain, own);
    let wanted = args.executors.as_ref().map_or(roles.executors, own);
    let known = plans::providers_checked(&session, home)?;
    let find = |name: &str| known.iter().find(|provider| provider.name == name);
    let may_pay = session.settings.get("allow_commercial") == Some(&Value::Bool(true));
    if may_pay {
        let mut clients: Vec<_> = chain.iter().chain(&wanted).filter_map(|name| find(name)?.client).collect();
        clients.sort_unstable();
        clients.dedup();
        clients.retain(|client| plans::installed(client));
        std::thread::scope(|scope| {
            for client in clients {
                scope.spawn(move || quota::access(client));
            }
        });
    }
    let (mut usable_providers, mut skipped, mut skipped_details) = (Vec::new(), Vec::new(), Vec::new());
    for name in &chain {
        if name.starts_with("fake") {
            usable_providers.push(Provider::unpaid(name, true));
        } else if let Some(why) = left_out(&session, find(name), data).defer()? {
            notes.lines.push(texts.with("cli_orq_skipped", &[("provider", name), ("reason", &why)]));
            skipped_details.push(format!("{name}: {why}"));
            skipped.push(json!([name, why]));
        } else {
            usable_providers.push(find(name).defer()?.clone());
        }
    }
    if usable_providers.is_empty() {
        return Err(Stop::refuse(texts, "cli_orq_none_available", &[("details", &skipped_details.join("; "))]));
    }
    let (mut executors, mut exec_skipped) = (Vec::new(), Vec::new());
    for name in &wanted {
        let why = match find(name).filter(|_| may_pay) {
            Some(provider) => quota::closed(&session.db, provider).defer()?,
            None => None,
        };
        let Some(why) = why else {
            executors.push(name.clone());
            continue;
        };
        let why = texts.get(&format!("access_{why}"));
        exec_skipped.push(format!("{name}: {why}"));
        notes.lines.push(texts.with("cli_orq_executor_skipped", &[("provider", name), ("reason", why)]));
    }
    if !wanted.is_empty() && executors.is_empty() {
        return Err(Stop::refuse(texts, "cli_orq_no_executors", &[("details", &exec_skipped.join("; "))]));
    }
    let memory = project::memory(&session, home, project, objective, &[]).defer()?;
    let history = match args.session_name() {
        Some(chat) => {
            let budget = Budget::chosen(args.history, &session).defer()?;
            let hist = history(&session, project, chat, objective, budget, &memory).defer()?;
            if !hist.classes.is_empty() {
                let mut classes = hist.classes.clone();
                classes.sort();
                classes.dedup();
                for provider in &usable_providers {
                    if !provider.name.starts_with("fake") {
                        for class in &classes {
                            plans::admit_checked(&session, provider, class, 0, false)?;
                        }
                    }
                }
            }
            Some(hist)
        }
        None => None,
    };
    let before = match &history {
        Some(history) => history.text.clone(),
        None if memory.is_empty() => String::new(),
        None => format!("## Project memory\n{memory}"),
    };
    let prompt = steps::request(&before, objective, &executors);
    let (first_model, _) = choose_model_for_provider(home, &session, &usable_providers[0], "plan", None, None)?;
    let folder = match args.folder.filter(|s| !s.is_empty()) {
        Some(named) => Some(folder_checked(home, named)?),
        None => None,
    };
    let mut links = Vec::new();
    for (idx, provider) in usable_providers.into_iter().enumerate() {
        let model =
            if idx == 0 { first_model.clone() } else { choose_model_for_provider(home, &session, &provider, "plan", None, None)?.0 };
        let client =
            if provider.name.starts_with("fake") { Client::fake(&provider.name) } else { Client::new(provider, &session).defer()? };
        let call = match client.call_checked(&session, home, &Content { text: &prompt, images: &[] }, model.as_deref(), None, None) {
            Ok(call) => Ok(call),
            Err(Stop::Refuse(why)) => Err(why),
            Err(Stop::Defer) => return Err(Stop::Defer),
        };
        links.push(Link { client, model, call });
    }
    let patience = args.timeout.or_else(|| session.settings.get("timeout_s")?.as_f64()).unwrap_or(600.0);
    let patience = Duration::try_from_secs_f64(patience).ok().defer()?;
    let conditions = Conditions::of_one(&session, home, around, data, args.use_reserve);
    let record = history.as_ref().map(|history| {
        let mut record = history.record(Vec::new());
        if let Some(fields) = record.as_object_mut() {
            fields.retain(|name, _| !matches!(name.as_str(), "resumen_error" | "compaction"));
        }
        record
    });
    let mut meta = json!({"data": data, "prompt": prompt, "project": project, "session": args.session_name(), "session_history": record});
    if let Some(folder) = &folder {
        meta["folder"] = folder.to_str().defer()?.into();
    }
    let roles = json!({"cadena": chain, "ejecutores": executors, "saltados": skipped, "relevos": []});
    meta["orquestacion"] = roles.clone();
    if let (Some(chat), Some(history)) = (args.session_name(), &history) {
        history.keep_summary(&session.db, project, chat).ok().defer()?;
    }
    let first = &links[0];
    let attempt =
        store::NewAttempt { provider: &first.client.provider.name, model: first.model.as_deref(), simulated: first.client.is_simulated() };
    let new = store::NewTask { kind: "plan", objective, parent: None, attempts: &[attempt], prompt: &prompt, meta: &meta };
    let (task, mut attempts) = store::create(&session.db, &new).ok().defer()?;

    // From here on the plan is recorded, so this program sees it through.
    process::prepare();
    let request = Request { conditions: &conditions, task: &task, prompt: &prompt, patience, is_plain };
    Ok(request.ask(links, attempts.pop().defer()?, roles, &executors, notes).unwrap_or_else(broken))
}

/// A plan that is already recorded.
struct Request<'a> {
    conditions: &'a Conditions<'a>,
    task: &'a str,
    prompt: &'a str,
    patience: Duration,
    is_plain: bool,
}

impl Request<'_> {
    /// Ask one after another until somebody answers, matching `orchestrator.walk_chain`.
    fn ask(&self, links: Vec<Link>, attempt: String, mut roles: Value, executors: &[String], notes: &mut Notes) -> Result<ExitCode, Error> {
        let Conditions { session, home, .. } = *self.conditions;
        let (db, texts, mut attempt) = (&session.db, session.texts, attempt);
        let mut links = links.into_iter().peekable();
        while let Some(Link { client, call, .. }) = links.next() {
            let name = client.provider.name.as_str();
            let mut policy_failed = false;
            if client.provider.commercial && !client.is_simulated() {
                match self.conditions.check_checked(&client.provider, 1, 0, &mut notes.lines) {
                    Ok(()) => {}
                    Err(stop) => {
                        let why = match stop {
                            Stop::Refuse(why) => why,
                            Stop::Defer => texts.get("err_unexpected").to_owned(),
                        };
                        store::finish(db, self.task, &attempt, &store::Outcome::failed("policy", why.clone()))?;
                        notes.lines.push(texts.with("cli_orq_not_sent", &[("provider", name), ("error", &why)]));
                        policy_failed = true;
                    }
                }
            }
            notes.say();
            if !policy_failed {
                match call {
                    Ok(call) => {
                        let progress = Progress {
                            theme: notes.theme,
                            texts,
                            names: model_name(name).into(),
                            streams: client.streams(),
                            home,
                            attempts: std::slice::from_ref(&attempt),
                            work: Work::Plan,
                        };
                        let task = Task { id: self.task, home, prompt: self.prompt, patience: self.patience, texts };
                        progress.during(true, || run::all(&task, &[Attempt { id: &attempt, client: &client, call }]));
                    }
                    Err(why) => run::fail_admission(db, self.task, &attempt, why),
                }
            }
            let sql = "SELECT status, error_class, output FROM attempts WHERE id=?";
            let row = db.query(sql, &[attempt.as_str().into()])?.pop().ok_or_else(|| Error::new("no attempt"))?;
            let (status, class) = (row[0].text(), shown(&row[1]));
            if status == "succeeded" {
                let plan = steps::read(row[2].text(), executors);
                store::add_all_to_meta(db, self.task, "orquesta.plan", json!({"plan": plan, "orquestador": name}))?;
                let printed = print(&show(self.task, name, &plan, session, &Theme::for_stdout(self.is_plain)));
                let is_empty = plan["pasos"].as_array().is_none_or(Vec::is_empty);
                return Ok(if is_empty { ExitCode::from(3) } else { printed });
            }
            let next = links.peek().filter(|_| goes_on(&row));
            let Some(next) = next else {
                store::add_to_meta(db, self.task, "orquesta.sin_relevo", "orquestacion", &roles)?;
                let mut fields = vec![("provider", name), ("task", self.task)];
                let was_declined = class == "policy_refusal";
                let key = if was_declined { "cli_orq_policy_refusal" } else { "cli_orq_no_fallback" };
                fields.extend([("status", status), ("error_class", class.as_str())]);
                let why = texts.with(key, &fields);
                if was_declined {
                    notes.lines.push(why.clone());
                    notes.say();
                }
                return Ok(refuse(&why, texts, self.is_plain));
            };
            let other = next.client.provider.name.as_str();
            let new = store::NewAttempt { provider: other, model: next.model.as_deref(), simulated: next.client.is_simulated() };
            attempt = store::supersede(db, self.task, &attempt, &new)?;
            let sha = hash::short(self.prompt);
            if let Some(relays) = roles["relevos"].as_array_mut() {
                relays.push(json!({"de": name, "a": other, "motivo": format!("{status}/{class}"), "prompt_sha": sha}));
            }
            store::add_to_meta(db, self.task, "orquesta.relevo", "orquestacion", &roles)?;
            let fields = [("from_provider", name), ("status", status), ("to_provider", other), ("sha", &sha)];
            notes.lines.push(texts.with("cli_orq_handoff", &fields));
        }
        Err(Error::new("nobody was asked"))
    }
}

/// Whether the next one may try after an attempt that ended this way. What a provider declines is not sent to another.
fn goes_on(row: &Cells) -> bool {
    let classes = ["rate_limited", "provider_error", "parse_error", "auth", "no_plan", "policy", ""];
    matches!(row[0].text(), "rate_limited" | "timeout") || row[0].text() == "failed" && classes.contains(&row[1].text())
}

fn show(task: &str, name: &str, plan: &Value, session: &Session, theme: &Theme) -> String {
    let texts = session.texts;
    let title = format!("{} · {task}", texts.get("cli_plan_title"));
    let mut out = vec![theme.header(&title, model_name(name)), String::new(), theme.section(texts.get("cli_plan_steps_section"))];
    let steps = plan["pasos"].as_array().map(Vec::as_slice).unwrap_or_default();
    if steps.is_empty() {
        out.extend(theme.wrap(texts.get("cli_orq_plan_empty").trim_matches(is_space), 2, Tone::Warn));
    }
    for step in steps {
        let Some((n, executor, task)) = steps::parts(step) else { continue };
        let is_valid = steps::is_valid(step);
        let was_chosen = step.get("ejecutor_asignado").is_some();
        let assigned = if was_chosen { format!(" ({})", texts.get("plan_executor_assigned")) } else { String::new() };
        let tag = format!("{n}. [{executor}{assigned} · {}]", steps::kind(step));
        let look = |name, detail| Row { name_width: 24, name_tone: name, detail_tone: detail };
        out.extend(if is_valid {
            theme.row(&theme.icon(Icon::Local), &tag, task, &look(Tone::Cyan, Tone::Cream))
        } else {
            let why = format!("{task}  ✗ {}", step["motivo"].as_str().unwrap_or_default());
            theme.row(&theme.icon(Icon::Error), &tag, &why, &look(Tone::Error, Tone::Error))
        });
    }
    if let Some(risks) = plan["riesgos"].as_str() {
        out.push(String::new());
        let look = Row { name_width: 10, name_tone: Tone::Warn, detail_tone: Tone::Cream };
        out.extend(theme.row(&theme.icon(Icon::Warn), texts.get("cli_plan_risks_label"), risks, &look));
    }
    out.push(String::new());
    out.extend(theme.summary(&texts.with("cli_orq_plan_run_hint", &[("task", task)]), Tone::Cream));
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_objective_may_have_many_words() {
        let args = PlanArgs::parse(&["--chain", "a, b", "--budget=deep", "Fix", "it", "--step", "2", "--step=3", "--yes"]).unwrap();
        assert_eq!((args.words, args.chain, args.steps, args.yes), (vec!["Fix", "it"], Some(vec!["a", "b"]), vec![2, 3], true));
        assert_eq!((args.history, args.confirms), (Budget::named("deep"), false));
        let args = PlanArgs::parse(&["--skip-invalid", "--", "run", "--yes"]).unwrap();
        assert_eq!((args.words, args.yes, args.skips_invalid), (vec!["run", "--yes"], false, true));
        // Runtime-refusable flags now parse cleanly so Rust explains them.
        assert!(PlanArgs::parse(&["a", "--project", "x/y"]).is_some());
        assert!(PlanArgs::parse(&["a", "--session", ".s"]).is_some());
        assert!(PlanArgs::parse(&["a", "--data", "secret"]).is_some());
        assert!(PlanArgs::parse(&["a", "--chain", ","]).unwrap().chain.is_none());
        assert_eq!(PlanArgs::parse(&["a", "--step=-1"]).unwrap().steps, vec![-1]);
    }

    #[test]
    fn the_rest_is_for_the_engine() {
        for words in [
            &[][..],
            &["--yes"],
            &["a", "--yes", "b"],
            &["a", "--", "b"],
            &["a", "--yes=1"],
            &["a", "--step", "two"],
            &["a", "--budget", "huge"],
            &["a", "--timeout", "nan"],
            &["a", "--folder"],
            &["a", "--quiet"],
        ] {
            assert_eq!(PlanArgs::parse(words), None, "{words:?}");
        }
    }
}
