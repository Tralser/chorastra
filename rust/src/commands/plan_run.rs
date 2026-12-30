//! `chorastra plan run`: the steps of a plan, one after another. Each one is a call of its own that starts with a short
//! summary of the step before it, and all the ones that change files work on the same copy of the project.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use serde_json::{Map, Value, json};

use super::plan::{PlanArgs, folder_checked};
use super::review::{approve, broken};
use super::{print, refuse};
use crate::agent::message::beside;
use crate::brief;
use crate::db::{Db, Error};
use crate::json::{is_set, object};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::permissions;
use crate::plan::steps;
use crate::plans;
use crate::review::copy::Work;
use crate::send::files::{Rules, real};
use crate::send::guard::Around;
use crate::send::process;
use crate::send::store::add_to_meta;
use crate::session::Session;
use crate::term::{Theme, Tone};
use crate::text::length;

/// A step that can be done.
struct Step<'a> {
    n: i64,
    executor: &'a str,
    task: &'a str,
    edits: bool,
}

/// A plan whose steps are going to be done.
struct Plan<'a> {
    session: &'a Session,
    home: &'a Path,
    rules: Rules,
    task: &'a str,
    meta: &'a Map<String, Value>,
    project: &'a str,
    /// Where the files are, when the plan has a folder.
    folder: Option<PathBuf>,
    /// The most tokens that a step may spend without asking.
    limit: Option<i64>,
    confirms: bool,
    is_plain: bool,
    theme: Theme,
    /// What is known about each step.
    results: RefCell<BTreeMap<i64, Value>>,
}

/// What a step starts from.
struct Start<'a> {
    handoff: &'a str,
    files: &'a [PathBuf],
    /// The copy where the steps before it changed files.
    copy: Option<&'a str>,
    /// Whether the user agrees to spend more than the limit.
    confirms: bool,
    is_first: bool,
}

/// How a step ended.
struct Ended {
    task: Option<String>,
    status: String,
    answer: String,
}

pub fn run_checked(task: &str, args: &PlanArgs, home: &Path, is_plain: bool, stdout_prefix: &mut Vec<String>) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    Around::look_checked(&session.db, home)?;
    let texts = session.texts;
    let theme = Theme::for_stdout(is_plain);
    stdout_prefix.push(theme.header(texts.get("cli_plan_exec_title"), task));
    stdout_prefix.push(String::new());
    let rows = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]).or_unexpected()?;
    let Some(row) = rows.first().filter(|row| row[0].text() == "plan") else {
        return Err(Stop::refuse(texts, "cli_orq_err_not_plan", &[("task", task)]));
    };
    let meta = object(&row[1]).or_unexpected()?;
    let all = meta.get("plan").and_then(|plan| plan.get("pasos")).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let step = |step| {
        let (n, executor, task) = steps::parts(step)?;
        Some(Step { n, executor, task, edits: steps::kind(step) == "edit" })
    };
    let is_chosen = |n: i64| args.steps.is_empty() || args.steps.contains(&n);
    let valid: Vec<Step> = all.iter().filter(|one| steps::is_valid(one)).map(step).collect::<Option<_>>().or_unexpected()?;
    let chosen: Vec<&Step> = valid.iter().filter(|step| is_chosen(step.n)).collect();
    if chosen.is_empty() {
        return Err(Stop::refuse(texts, "cli_orq_err_no_steps", &[]));
    }
    let text = |name: &str| meta.get(name).filter(|value| is_set(Some(value))).map(|value| value.as_str().ok_or(()));
    let own_folder = ["folder", "repo"].iter().find_map(|name| text(name)).transpose().ok().or_unexpected()?;
    let folder = match args.folder.filter(|s| !s.is_empty()).or(own_folder) {
        Some(named) => Some(folder_checked(home, named)?),
        None => None,
    };
    let project = text("project").transpose().ok().or_unexpected()?.unwrap_or("general");
    let perm_all = permissions::read_checked(home)?;
    let own = permissions::of(&perm_all, permissions::check_project(home, project)?);
    let limit =
        own.get("umbral_tokens").filter(|limit| !limit.is_null()).map(|limit| limit.as_i64().ok_or(())).transpose().ok().or_unexpected()?;
    let mut said = Vec::new();
    for Step { n, executor, task, .. } in &chosen {
        said.push(texts.with("cli_orq_step_line", &[("n", &n.to_string()), ("executor", executor), ("task", task)]));
    }
    let mut left_out = Vec::new();
    for one in all.iter().filter(|one| !steps::is_valid(one)) {
        let (n, _, task) = steps::parts(one).or_unexpected()?;
        if is_chosen(n) {
            let reason = one.get("motivo").and_then(Value::as_str).filter(|reason| !reason.is_empty()).unwrap_or("?");
            said.push(texts.with("cli_orq_invalid_step_warn", &[("n", &n.to_string()), ("reason", reason), ("task", task)]));
            left_out.push((n, reason.to_owned()));
        }
    }
    if folder.is_none() && chosen.iter().any(|step| step.edits) {
        said.push(texts.get("cli_orq_no_folder_warn").to_owned());
    }
    let plan = Plan {
        session: &session,
        home,
        rules: Rules::read_checked(home)?,
        task,
        meta: &meta,
        project,
        folder,
        limit,
        confirms: args.confirms,
        is_plain,
        theme,
        results: RefCell::new(known_results(&meta).or_unexpected()?),
    };
    if !args.yes {
        for step in chosen.iter().filter(|_| !args.confirms) {
            if let Some(why) = plan.too_much(step, 0).or_unexpected()? {
                said.push(texts.with("cli_orq_spend_warn", &[("n", &step.n.to_string()), ("reason", &why)]));
            }
        }
        said.push(texts.get("cli_orq_dry_note").to_owned());
    } else if !left_out.is_empty() && !args.skips_invalid {
        for text in &said {
            stdout_prefix.extend(plan.theme.wrap(text, 2, Tone::Cream));
        }
        let details = left_out.iter().map(|(n, r)| format!("#{n} ({r})")).collect::<Vec<_>>().join(", ");
        return Err(Stop::refuse(texts, "cli_orq_invalid_steps_confirm", &[("steps", &details)]));
    }
    let _ = print(&format!("{}\n", plan.theme.header(texts.get("cli_plan_exec_title"), task)));
    said.iter().for_each(|text| plan.say(text));
    if !args.yes {
        return Ok(ExitCode::from(3));
    }

    // From here on something is done, so this program sees it through.
    process::prepare();
    let ended = plan.run(&chosen, &valid);
    let recorded = plan.record();
    Ok(match ended.and_then(|code| recorded.map(|()| code)) {
        Ok(Some(code)) => code,
        Ok(None) => plan.close(&valid).map_or_else(broken, |()| ExitCode::SUCCESS),
        Err(error) => broken(error),
    })
}

/// Spend-limit warnings for all valid steps of a saved plan (matches `orchestrator.plan_spend_warnings`).
pub fn spend_warnings(session: &Session, home: &Path, task: &str) -> Vec<String> {
    spend_warnings_for(session, home, task, None)
}

/// Spend-limit warnings for the chosen valid steps of a saved plan (or all valid steps if `chosen` is `None`).
pub fn spend_warnings_for(session: &Session, home: &Path, task: &str, chosen: Option<&[i64]>) -> Vec<String> {
    let Ok(rows) = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]) else {
        return Vec::new();
    };
    let Some(meta) = rows.first().filter(|row| row[0].text() == "plan").and_then(|row| object(&row[1])) else {
        return Vec::new();
    };
    let Some(all) = meta.get("plan").and_then(|p| p.get("pasos")).and_then(Value::as_array) else {
        return Vec::new();
    };
    let project = meta.get("project").and_then(Value::as_str).unwrap_or("general");
    let Some(perm_all) = permissions::read(home) else { return Vec::new() };
    let own = permissions::of(&perm_all, permissions::name(project).unwrap_or("general"));
    let limit = own.get("umbral_tokens").and_then(Value::as_i64);
    let Some(known) = plans::providers(session, home) else { return Vec::new() };
    let texts = session.texts;
    let mut out = Vec::new();
    for one in all.iter().filter(|one| steps::is_valid(one)) {
        let Some((n, executor, task_text)) = steps::parts(one) else { continue };
        if chosen.is_some_and(|picked| !picked.contains(&n)) {
            continue;
        }
        let Some(limit) = limit.filter(|_| !executor.starts_with("fake")) else { continue };
        if !known.iter().any(|p| p.name == executor && p.commercial) {
            continue;
        }
        let Some(fixed) = plans::fixed_cost(&session.db, executor) else { continue };
        let total = if fixed.is_null() { None } else { fixed["tokens"].as_i64().map(|t| t + (length(task_text) / 4) as i64) };
        if total.is_some_and(|t| t <= limit) {
            continue;
        }
        let estimated = total.map_or_else(|| texts.get("perm_err_spend_unmeasured").to_owned(), |t| t.to_string());
        let why = texts.with("perm_err_spend", &[("estimated", &estimated), ("threshold", &limit.to_string())]);
        out.push(texts.with("cli_orq_spend_warn", &[("n", &n.to_string()), ("reason", &why)]));
    }
    out
}

/// Whether any selected step (or any step if `chosen` is `None`) of plan `task` is invalid.
pub fn has_invalid_steps(session: &Session, task: &str, chosen: Option<&[i64]>) -> bool {
    let Ok(rows) = session.db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]) else {
        return false;
    };
    let Some(meta) = rows.first().filter(|row| row[0].text() == "plan").and_then(|row| object(&row[1])) else {
        return false;
    };
    let Some(all) = meta.get("plan").and_then(|p| p.get("pasos")).and_then(Value::as_array) else {
        return false;
    };
    all.iter().any(|one| {
        one.is_object()
            && !steps::is_valid(one)
            && chosen.is_none_or(|picked| one.get("n").and_then(Value::as_i64).is_some_and(|n| picked.contains(&n)))
    })
}

/// The results of the steps that were done before, by their number.
fn known_results(meta: &Map<String, Value>) -> Option<BTreeMap<i64, Value>> {
    let Some(all) = meta.get("step_results").filter(|all| is_set(Some(all))) else { return Some(BTreeMap::new()) };
    Some(all.as_array()?.iter().filter_map(|one| Some((one.get("step")?.as_i64()?, one.clone()))).collect())
}

impl Plan<'_> {
    fn say(&self, text: &str) {
        let _ = print(&self.theme.wrap(text, 2, Tone::Cream).join("\n"));
    }

    /// Why a step needs the leave of the user to spend, with so many characters around its task.
    fn too_much(&self, step: &Step, around: usize) -> Option<Option<String>> {
        let Some(limit) = self.limit.filter(|_| !step.executor.starts_with("fake")) else { return Some(None) };
        let known = plans::providers(self.session, self.home)?;
        if !known.iter().any(|provider| provider.name == step.executor && provider.commercial) {
            return Some(None);
        }
        let fixed = plans::fixed_cost(&self.session.db, step.executor)?;
        let total = if fixed.is_null() { None } else { Some(fixed["tokens"].as_i64()? + ((length(step.task) + around) / 4) as i64) };
        if total.is_some_and(|total| total <= limit) {
            return Some(None);
        }
        let texts = self.session.texts;
        let estimated = total.map_or_else(|| texts.get("perm_err_spend_unmeasured").to_owned(), |total| total.to_string());
        Some(Some(texts.with("perm_err_spend", &[("estimated", &estimated), ("threshold", &limit.to_string())])))
    }

    /// Do the steps. Inside, the code to end with when one of them could not be done.
    fn run(&self, chosen: &[&Step], valid: &[Step]) -> Result<Option<ExitCode>, Error> {
        let (db, texts) = (&self.session.db, self.session.texts);
        if let Some(folder) = self.folder.as_ref().filter(|_| !is_set(self.meta.get("folder"))) {
            add_to_meta(db, self.task, "plan.folder", "folder", &folder.to_string_lossy().into())?;
        }
        approve(db, self.task, "plan", "cli", json!({"pasos": chosen.iter().map(|step| step.n).collect::<Vec<_>>()}))?;
        // The first step that changes files made the copy, and the last one knows all that has changed in it.
        let mut copy = self.field("agent_copy_task").map(str::to_owned);
        let mut last = copy.clone();
        let mut before = self.told_before(chosen[0], valid)?;
        for (at, step) in chosen.iter().enumerate() {
            let n = step.n.to_string();
            let (files, others) = self.files_for(step, copy.as_deref());
            let handoff: Vec<&str> = [before.as_deref(), others.as_deref()].into_iter().flatten().collect();
            let handoff = handoff.join("\n\n");
            let size: u64 = files.iter().filter_map(|file| Some(file.metadata().ok()?.len())).sum();
            let around = length(&handoff) + usize::try_from(size).unwrap_or(usize::MAX / 2);
            let too_much = self.too_much(step, around).ok_or_else(|| Error::new("no estimate"))?;
            if let Some(why) = &too_much {
                if !self.confirms {
                    let why = texts.with("cli_orq_spend_stopped", &[("n", &n), ("reason", why)]);
                    return Ok(Some(refuse(&why, texts, self.is_plain)));
                }
                approve(db, self.task, "gasto", "cli", json!({"step": step.n}))?;
            }
            let start = Start {
                handoff: &handoff,
                files: &files,
                copy: copy.as_deref(),
                confirms: too_much.is_some(),
                is_first: at == 0 && before.is_none(),
            };
            let known = recent(db)?;
            let own = std::env::current_exe().map_err(|error| Error::new(error.to_string()))?;
            let mut command = Command::new(own);
            command.args(self.arguments(step, &start)).env("CHORASTRA_PROGRESS_STEP", format!("{}/{}", at + 1, chosen.len()));
            let code = command.stdin(Stdio::null()).status().map_err(|error| Error::new(error.to_string()))?.code().unwrap_or(1);
            let Ended { task, status, answer } = ended(db, &known, step.executor)?;
            if self.works(step).is_some() && task.is_some() {
                last.clone_from(&task);
                if copy.is_none() {
                    copy.clone_from(&task);
                    add_to_meta(db, self.task, "plan.agent_copy", "agent_copy_task", &json!(copy))?;
                }
            }
            let keep = |status: &str, summary: usize| {
                let result =
                    json!({"step": step.n, "executor": step.executor, "task_id": task, "status": status, "summary_chars": summary});
                self.results.borrow_mut().insert(step.n, result);
            };
            if code != 0 {
                keep(if task.is_some() { &status } else { "failed" }, 0);
                self.say(&texts.with("cli_orq_step_failed", &[("n", &n), ("rc", &code.to_string())]));
                return Ok(Some(ExitCode::from(u8::try_from(code).unwrap_or(1))));
            }
            let told = steps::handoff(step.n, step.executor, &status, &answer, task.as_deref());
            keep(&status, length(&told));
            if at + 1 < chosen.len() {
                self.say(&texts.with("cli_orq_step_handoff", &[("n", &n), ("chars", &length(&told).to_string())]));
            }
            before = Some(told);
        }
        if let Some(last) = last {
            self.say(&texts.with("cli_orq_shared_diff_hint", &[("task", &last)]));
        }
        Ok(None)
    }

    /// A text that is stored with the plan.
    fn field(&self, name: &str) -> Option<&str> {
        self.meta.get(name).and_then(Value::as_str).filter(|text| !text.is_empty())
    }

    /// The folder whose files a step changes, if it does.
    fn works(&self, step: &Step) -> Option<&Path> {
        self.folder.as_deref().filter(|_| step.edits)
    }

    /// What a step that only answers can read, as the steps before it have left it: some files, or the names of all.
    fn files_for(&self, step: &Step, copy: Option<&str>) -> (Vec<PathBuf>, Option<String>) {
        let Some(folder) = self.folder.as_deref().filter(|_| !step.edits) else { return (Vec::new(), None) };
        let folder = copy.and_then(|task| self.copy_of(task)).unwrap_or_else(|| folder.to_owned());
        let (files, others) = beside(&self.rules, &folder, step.task);
        (files.iter().map(|file| file.split('/').fold(folder.clone(), |path, part| path.join(part))).collect(), others)
    }

    /// How this program is asked to do a step.
    fn arguments(&self, step: &Step, start: &Start) -> Vec<OsString> {
        let works = self.works(step);
        let mut args: Vec<OsString> = Vec::new();
        let mut add = |words: &[&str]| args.extend(words.iter().map(OsString::from));
        add(&[if works.is_some() { "agent" } else { "ask" }, "-p", step.executor]);
        add(&["--data", self.meta.get("data").and_then(Value::as_str).unwrap_or("personal"), "--project", self.project]);
        if let Some(chat) = self.field("session") {
            add(&["--session", chat]);
        }
        if works.is_some() {
            add(&["--mode", "edit"]);
            if start.confirms {
                add(&["--confirm-spend"]);
            }
            if let Some(copy) = start.copy {
                add(&["--continue-copy", copy]);
            }
        } else if !start.is_first {
            add(&["--no-history"]);
        }
        if !start.handoff.is_empty() {
            add(&[&format!("--handoff={}", start.handoff)]);
        }
        args.extend(start.files.iter().flat_map(|file| ["-f".into(), file.into()]));
        args.push("--".into());
        args.extend(works.map(OsString::from));
        args.push(step.task.into());
        args
    }

    /// What the last step before the first one left, when the plan goes on from the middle.
    fn told_before(&self, first: &Step, valid: &[Step]) -> Result<Option<String>, Error> {
        let results = self.results.borrow();
        let before = valid.iter().filter(|step| first.n > 1 && step.n < first.n && results.contains_key(&step.n));
        let Some(last) = before.max_by_key(|step| step.n) else { return Ok(None) };
        let result = &results[&last.n];
        let task = result.get("task_id").and_then(Value::as_str).filter(|_| result["status"] == "succeeded");
        let Some(task) = task else { return Ok(None) };
        let sql = "SELECT output FROM attempts WHERE task_id=? AND status='succeeded' ORDER BY rowid DESC LIMIT 1";
        let rows = self.session.db.query(sql, &[task.into()])?;
        Ok(rows.first().map(|row| steps::handoff(last.n, last.executor, "succeeded", row[0].text(), Some(task))))
    }

    /// Where the steps that change files have been working.
    fn copy_of(&self, task: &str) -> Option<PathBuf> {
        let work = Work::of(&self.session.db, self.home, &self.rules, task)?;
        real(Path::new(work.meta.get("workcopy")?.get("cwd")?.as_str()?)).filter(|folder| folder.is_dir())
    }

    fn record(&self) -> Result<(), Error> {
        let results = self.results.borrow();
        if results.is_empty() {
            return Ok(());
        }
        let results: Vec<&Value> = results.values().collect();
        add_to_meta(&self.session.db, self.task, "plan.step_results", "step_results", &json!(results))
    }

    /// Record that the plan is done when all of its steps are, and tell it in the brief of the project.
    fn close(&self, valid: &[Step]) -> Result<(), Error> {
        let results = self.results.borrow();
        let is_done = |step: &Step| {
            let status = results.get(&step.n).and_then(|result| result.get("status")).and_then(Value::as_str);
            matches!(status, Some("succeeded" | "completed"))
        };
        if !valid.iter().all(is_done) {
            return Ok(());
        }
        let db = &self.session.db;
        add_to_meta(db, self.task, "plan.ejecutado", "ejecutado", &true.into())?;
        brief::tell(db, self.home, self.task);
        Ok(())
    }
}

/// The newest tasks.
fn recent(db: &Db) -> Result<Vec<String>, Error> {
    let rows = db.query("SELECT id FROM tasks ORDER BY created_at DESC LIMIT 20", &[])?;
    Ok(rows.iter().map(|row| row[0].text().to_owned()).collect())
}

/// How the task that a step has just made ended, by who did it.
fn ended(db: &Db, known: &[String], executor: &str) -> Result<Ended, Error> {
    for task in recent(db)?.into_iter().filter(|task| !known.contains(task)) {
        let sql = "SELECT provider, status, output FROM attempts WHERE task_id=? ORDER BY started_at DESC LIMIT 1";
        let rows = db.query(sql, &[task.as_str().into()])?;
        if let Some(row) = rows.first().filter(|row| row[0].text() == executor) {
            return Ok(Ended { task: Some(task), status: row[1].text().to_owned(), answer: row[2].text().to_owned() });
        }
    }
    Ok(Ended { task: None, status: "completed".to_owned(), answer: String::new() })
}
