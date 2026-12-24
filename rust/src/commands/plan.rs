//! `chorastra orchestrator` and `chorastra plan`: who prepares the plans of a project, and a new plan. When the first of
//! the chain cannot do it, the next one that the user chose gets the same message.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Value, json};

use super::ask::{Conditions, Notes};
use super::review::broken;
use super::{count, model_name, plan_run, print, refuse, shown, value};
use crate::chats::is_name;
use crate::db::{Error, Row as Cells};
use crate::engine;
use crate::plan::roles::Roles;
use crate::plan::steps;
use crate::plans::{self, DATA_CLASSES, Provider};
use crate::send::client::{Call, Client, Content};
use crate::send::files::real;
use crate::send::guard::Around;
use crate::send::hash;
use crate::send::history::{Budget, history};
use crate::send::progress::{Progress, Work};
use crate::send::run::{self, Attempt, Task};
use crate::send::{process, project, quota, store};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::is_space;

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

/// Names separated by commas.
fn names(list: &str) -> Option<Vec<&str>> {
    let names: Vec<&str> = list.split(',').map(|name| name.trim_matches(is_space)).filter(|name| !name.is_empty()).collect();
    (!names.is_empty()).then_some(names)
}

impl<'a> PlanArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = PlanArgs::default();
        let mut words = words.iter().copied();
        let mut is_closed = false;
        while let Some(word) = words.next() {
            if !word.starts_with('-') {
                // Words after an option are not part of the objective, and only the engine can say so.
                if is_closed {
                    return None;
                }
                args.words.push(word);
                continue;
            }
            is_closed = !args.words.is_empty();
            let (name, joined) = word.split_once('=').map_or((word, None), |(name, value)| (name, Some(value)));
            let flag = match name {
                "--use-reserve" => Some(&mut args.use_reserve),
                "--yes" | "--si" => Some(&mut args.yes),
                "--confirm-spend" => Some(&mut args.confirms),
                "--skip-invalid" => Some(&mut args.skips_invalid),
                _ => None,
            };
            if let Some(flag) = flag {
                *flag = joined.is_none();
                joined.is_none().then_some(())?;
                continue;
            }
            if word == "--" {
                if is_closed {
                    return None;
                }
                args.words.extend(words.by_ref());
                break;
            }
            let given = if joined.is_some() { joined.filter(|value| !value.is_empty())? } else { value(words.next()?)? };
            match name {
                "--project" => args.project = Some(given),
                "--session" => args.session = Some(given).filter(|name| is_name(name)).map(Some)?,
                "--data" => args.data = DATA_CLASSES.contains(&given).then_some(Some(given))?,
                "--budget" | "--presupuesto" => args.history = Some(Budget::named(given)?),
                "--chain" | "--cadena" => args.chain = Some(names(given)?),
                "--executors" | "--ejecutores" => args.executors = Some(names(given)?),
                "--timeout" => args.timeout = Some(given.parse().ok().filter(|seconds| (0.001..1e7).contains(seconds))?),
                "--step" | "--paso" => args.steps.push(count(given)?),
                "--folder" | "--repo" => args.folder = Some(given),
                _ => return None,
            }
        }
        let right = !args.words.is_empty() && is_name(args.project()) && args.words.iter().all(|word| !word.contains('\0'));
        right.then_some(args)
    }

    fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
    }
}

/// The folder that somebody names. Nothing when the engine has to look for it or to say that it is not one.
pub fn folder(named: &str) -> Option<PathBuf> {
    real(Path::new(named)).filter(|folder| !named.starts_with('~') && folder.is_dir())
}

pub fn orchestrator(args: &[&str], session: &Session, home: &Path, theme: &Theme) -> Option<String> {
    let (mut project, mut chain, mut executors) = (None, None, None);
    let mut words = args.iter().copied();
    while let Some(word) = words.next() {
        if !word.starts_with('-') {
            project = Some(word).filter(|word| project.is_none() && is_name(word)).map(Some)?;
            continue;
        }
        let (name, joined) = word.split_once('=').map_or((word, None), |(name, value)| (name, Some(value)));
        let list = match name {
            "--chain" | "--cadena" => &mut chain,
            "--executors" | "--ejecutores" => &mut executors,
            _ => return None,
        };
        *list = Some(names(if joined.is_some() { joined? } else { value(words.next()?)? })?);
    }
    let project = project.unwrap_or("general");
    if chain.is_some() || executors.is_some() {
        let known = plans::providers(session, home)?;
        let known: Vec<&str> = known.iter().map(|provider| provider.name.as_str()).collect();
        Roles::change(home, project, chain.as_deref(), executors.as_deref(), &known)?.ok()?;
    }
    let (roles, texts) = (Roles::of(home, project)?, session.texts);
    let mut out = vec![theme.header(texts.get("cli_orq_title"), project), String::new()];
    out.extend(theme.pair_at(12, texts.get("cli_orq_label_chain"), &roles.chain.join(" → "), Tone::Cyan));
    out.extend(theme.pair_at(12, texts.get("cli_orq_label_executors"), &roles.executors.join(", "), Tone::Cream));
    Some(out.join("\n"))
}

pub fn plan(args: &PlanArgs, home: &Path, is_plain: bool) -> Option<ExitCode> {
    match args.words[..] {
        ["run" | "ejecutar", task] => plan_run::run(task, args, home, is_plain),
        ["run" | "ejecutar", ..] => None,
        _ => request(args, home, is_plain),
    }
}

/// Somebody of the chain, ready to be asked.
struct Link {
    client: Client,
    model: Option<String>,
    call: Call,
}

/// Why somebody of the chain is left out. Nothing inside when it can be asked.
fn left_out(session: &Session, provider: Option<&Provider>, data: &str) -> Option<Option<String>> {
    let because = |key: &str| Some(Some(session.texts.get(key).to_owned()));
    let Some(provider) = provider else { return because("orq_skip_no_status") };
    if provider.client.is_some_and(|client| !plans::installed(client)) {
        return because("orq_skip_not_installed");
    }
    if !plans::is_on(session, provider) {
        return because("orq_skip_disabled");
    }
    if !plans::allowed_data(session, provider).contains(&data) {
        return because("orq_skip_data");
    }
    if let Some(why) = quota::closed(&session.db, provider)? {
        return because(&format!("access_{why}"));
    }
    if provider.client.is_some() && quota::is_in_reserve(session, provider)? {
        return because("orq_skip_reserve");
    }
    Some(None)
}

/// Ask for a plan. Nothing when the engine has to do it: then nothing is left behind.
fn request(args: &PlanArgs, home: &Path, is_plain: bool) -> Option<ExitCode> {
    let session = Session::open(home)?;
    let (texts, theme) = (session.texts, Theme::for_stderr(is_plain));
    let around = Around::look(&session.db)?;
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let objective = args.words.join(" ");
    let objective = objective.trim_matches(is_space);
    if objective.is_empty() {
        return None;
    }
    let (project, data) = (args.project(), args.data.unwrap_or("personal"));
    let roles = Roles::of(home, project)?;
    let own = |list: &Vec<&str>| list.iter().map(|name| (*name).to_owned()).collect();
    let chain = args.chain.as_ref().map_or(roles.chain, own);
    let wanted = args.executors.as_ref().map_or(roles.executors, own);
    let known = plans::providers(&session, home)?;
    let find = |name: &str| known.iter().find(|provider| provider.name == name);
    let may_pay = session.settings.get("allow_commercial") == Some(&Value::Bool(true));
    if may_pay {
        let mut clients: Vec<_> = chain.iter().chain(&wanted).filter_map(|name| find(name)?.client).collect();
        clients.sort_unstable();
        clients.dedup();
        clients.retain(|client| plans::installed(client));
        // Each one takes a moment to say whether it can be used, so they are asked at the same time.
        std::thread::scope(|scope| {
            for client in clients {
                scope.spawn(move || quota::access(client));
            }
        });
    }
    let (mut clients, mut skipped) = (Vec::new(), Vec::new());
    for name in &chain {
        if name.starts_with("fake") {
            clients.push(Client::fake(name));
        } else if let Some(why) = left_out(&session, find(name), data)? {
            notes.lines.push(texts.with("cli_orq_skipped", &[("provider", name), ("reason", &why)]));
            skipped.push(json!([name, why]));
        } else {
            clients.push(Client::new(find(name)?.clone(), &session)?);
        }
    }
    let mut executors = Vec::new();
    for name in wanted {
        let why = match find(&name).filter(|_| may_pay) {
            Some(provider) => quota::closed(&session.db, provider)?,
            None => None,
        };
        let Some(why) = why else {
            executors.push(name);
            continue;
        };
        let why = texts.get(&format!("access_{why}"));
        notes.lines.push(texts.with("cli_orq_executor_skipped", &[("provider", &name), ("reason", why)]));
    }
    if clients.is_empty() || executors.is_empty() {
        return None;
    }
    let memory = project::memory(&session, home, project, objective, &[])?;
    let history = match args.session {
        Some(chat) => Some(history(&session, project, chat, objective, Budget::chosen(args.history, &session)?, &memory)?),
        None => None,
    };
    let before = match &history {
        Some(history) => history.text.clone(),
        None if memory.is_empty() => String::new(),
        None => format!("## Project memory\n{memory}"),
    };
    let prompt = steps::request(&before, objective, &executors);
    let mut links = Vec::new();
    for client in clients {
        let may_have = |class: &String| client.is_simulated() || plans::allowed_data(&session, &client.provider).contains(&class.as_str());
        if !history.iter().flat_map(|history| &history.classes).all(may_have) {
            return None;
        }
        let (model, _) = client.choose_model(&session, "plan", None, None)?;
        let call = client.call(&session, &Content { text: &prompt, images: &[] }, model.as_deref(), None)?;
        links.push(Link { client, model, call });
    }
    let folder = match args.folder {
        Some(named) => Some(folder(named)?),
        None => None,
    };
    let patience = args.timeout.or_else(|| session.settings.get("timeout_s")?.as_f64()).unwrap_or(600.0);
    let patience = Duration::try_from_secs_f64(patience).ok()?;
    let first = &links[0];
    let conditions = Conditions::of_one(&session, home, around, data, args.use_reserve);
    if first.client.provider.commercial {
        notes.lines.extend(conditions.check(&first.client, 1, 0)?);
    }
    let record = history.as_ref().map(|history| {
        let mut record = history.record(Vec::new());
        if let Some(fields) = record.as_object_mut() {
            fields.retain(|name, _| !matches!(name.as_str(), "resumen_error" | "compaction"));
        }
        record
    });
    let mut meta = json!({"data": data, "prompt": prompt, "project": project, "session": args.session, "session_history": record});
    if let Some(folder) = &folder {
        meta["folder"] = folder.to_str()?.into();
    }
    let roles = json!({"cadena": chain, "ejecutores": executors, "saltados": skipped, "relevos": []});
    meta["orquestacion"] = roles.clone();
    if let (Some(chat), Some(history)) = (args.session, &history) {
        history.keep_summary(&session.db, project, chat).ok()?;
    }
    let attempt =
        store::NewAttempt { provider: &first.client.provider.name, model: first.model.as_deref(), simulated: first.client.is_simulated() };
    let new = store::NewTask { kind: "plan", objective, parent: None, attempts: &[attempt], prompt: &prompt, meta: &meta };
    let (task, mut attempts) = store::create(&session.db, &new).ok()?;

    // From here on the plan is recorded, so this program sees it through.
    process::prepare();
    let request = Request { conditions: &conditions, task: &task, prompt: &prompt, patience, is_plain };
    Some(request.ask(links, attempts.pop()?, roles, &executors, &mut notes).unwrap_or_else(broken))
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
    /// Ask one after another until somebody answers.
    fn ask(&self, links: Vec<Link>, attempt: String, mut roles: Value, executors: &[String], notes: &mut Notes) -> Result<ExitCode, Error> {
        let Conditions { session, home, .. } = *self.conditions;
        let (db, texts, mut attempt) = (&session.db, session.texts, attempt);
        let mut links = links.into_iter().peekable();
        while let Some(Link { client, call, .. }) = links.next() {
            notes.say();
            let name = client.provider.name.as_str();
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
            if next.client.provider.commercial {
                match self.conditions.check(&next.client, 1, 0) {
                    Some(warning) => notes.lines.extend(warning),
                    None => {
                        notes.say();
                        return Ok(self.leave_to_the_engine());
                    }
                }
            }
        }
        Err(Error::new("nobody was asked"))
    }

    /// The engine explains why the next one cannot be asked, and goes on with the rest of the chain.
    fn leave_to_the_engine(&self) -> ExitCode {
        let mut args = vec![self.task.to_owned(), format!("--timeout={}", self.patience.as_secs_f64())];
        let flags = [(self.conditions.use_reserve, "--use-reserve"), (self.is_plain, "--plain")];
        args.extend(flags.iter().filter(|(wanted, _)| *wanted).map(|(_, flag)| (*flag).to_owned()));
        engine::run("chorastra.finish_plan", &args)
    }
}

/// Whether the next one may try after an attempt that ended this way. What a provider declines is not sent to another.
fn goes_on(row: &Cells) -> bool {
    let classes = ["rate_limited", "provider_error", "parse_error", "auth", "no_plan", ""];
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
            &["a", "--step=-1"],
            &["a", "--project", "x/y"],
            &["a", "--session", ".s"],
            &["a", "--chain", ","],
            &["a", "--data", "secret"],
            &["a", "--budget", "huge"],
            &["a", "--timeout", "nan"],
            &["a", "--folder"],
            &["a", "--quiet"],
        ] {
            assert_eq!(PlanArgs::parse(words), None, "{words:?}");
        }
    }
}
