//! `chorastra duel`: the same task for several agents at once, each in its own copy, compared by the tests of the project
//! and by size. Nothing is applied: the user reviews the copies and applies the one they prefer.

use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::agent::{Order, PATIENCE, Prepared, resolve_agent_provider};
use super::ask_args::seconds;
use super::review::broken;
use super::{model_name, print, refuse};
use crate::chats::is_name;
use crate::db::Cell;
use crate::db::Error;
use crate::disk::unique;
use crate::json::{is_set, object, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::plans;
use crate::review::copy::Work;
use crate::send::files::Rules;
use crate::send::{process, quota};
use crate::session::Session;
use crate::term::{Icon, NAME_WIDTH, Row as Look, Theme, Tone};

const AGENTS: std::ops::RangeInclusive<usize> = 2..=3;

#[derive(Default, Debug, PartialEq)]
pub struct DuelArgs<'a> {
    folder: &'a str,
    task: &'a str,
    /// Each one once, preserving order.
    providers: Vec<&'a str>,
    data: Option<&'a str>,
    timeout: Option<f64>,
    project: Option<&'a str>,
    session: Option<&'a str>,
    confirms: bool,
    allowed: Vec<&'a str>,
    denied: Vec<&'a str>,
    json: bool,
}

impl<'a> DuelArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = DuelArgs::default();
        let mut words = words.iter().copied();
        let mut given = Vec::new();
        let mut only_text = false;
        while let Some(word) = words.next() {
            if only_text || !word.starts_with('-') {
                given.push(Some(word).filter(|word| !word.contains('\0'))?);
                continue;
            }
            let (name, joined) = word.split_once('=').map_or((word, None), |(name, value)| (name, Some(value)));
            let mut raw_value = || joined.or_else(|| words.next().filter(|value| !value.starts_with('-')));
            let mut value = || raw_value().filter(|value| !value.is_empty());
            match name {
                "--" | "--confirm-spend" | "--json" if joined.is_some() => return None,
                "--" => only_text = true,
                "--confirm-spend" => args.confirms = true,
                "--json" => args.json = true,
                "-p" | "--provider" => {
                    let provider = raw_value()?;
                    if !args.providers.contains(&provider) {
                        args.providers.push(provider);
                    }
                }
                "--data" => args.data = Some(raw_value()?),
                "--timeout" => args.timeout = Some(seconds(value()?)?),
                "--project" => args.project = Some(raw_value()?),
                "--session" => args.session = Some(raw_value()?),
                "--allow-path" => args.allowed.push(raw_value()?),
                "--deny-path" => args.denied.push(raw_value()?),
                _ => return None,
            }
        }
        let [folder, task] = given[..] else { return None };
        (args.folder, args.task) = (folder, task);
        (!args.providers.is_empty()).then_some(args)
    }

    fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
    }

    fn session_name(&self) -> Option<&'a str> {
        self.session.filter(|s| !s.is_empty())
    }
}

/// How one of them did.
struct Agent {
    task: String,
    provider: String,
    status: String,
    /// Whether the tests passed, if they ran.
    passed: Option<bool>,
    files: usize,
    plus: usize,
    minus: usize,
    tokens: i64,
    seconds: Value,
    chosen: bool,
    applied: bool,
    discarded: bool,
}

impl Agent {
    fn of(session: &Session, home: &Path, rules: &Rules, task: &str) -> Option<Self> {
        let sql = "SELECT a.provider, a.status, a.duration_s, a.usage, t.meta FROM attempts a JOIN tasks t ON t.id=a.task_id \
                   WHERE a.task_id=? ORDER BY a.rowid DESC LIMIT 1";
        let row = session.db.query(sql, &[task.into()]).ok()?.pop()?;
        let (usage, meta) = (if row[3].text().is_empty() { Map::new() } else { object(&row[3])? }, object(&row[4])?);
        let is = |name: &str| is_set(meta.get(name));
        let has_changes = row[1].text() == "succeeded" && !is("discarded");
        let work_exists = meta
            .get("workcopy")
            .and_then(|wc| wc.get("work"))
            .and_then(Value::as_str)
            .is_some_and(|w| !w.is_empty() && Path::new(w).exists());
        let files = if has_changes && work_exists { Work::of(&session.db, home, rules, task)?.changes()? } else { Vec::new() };
        let tokens = |name: &str| usage.get(name).and_then(Value::as_i64).unwrap_or(0);
        let tests = meta.get("pruebas").and_then(|tests| tests.get("copia")).filter(|tests| !tests.is_null());
        let lines = |sign| files.iter().map(|file| file.count(sign)).sum();
        Some(Agent {
            task: task.to_owned(),
            provider: row[0].text().to_owned(),
            status: row[1].text().to_owned(),
            passed: tests.map(|tests| tests["rc"] == 0),
            files: files.len(),
            plus: lines(b'+'),
            minus: lines(b'-'),
            tokens: tokens("input_total") + tokens("output"),
            seconds: row[2].number().map_or(Value::Null, Value::from),
            chosen: meta.get("verdict").is_some_and(|verdict| verdict == "aceptada"),
            applied: is("applied"),
            discarded: is("discarded"),
        })
    }

    fn succeeded(&self) -> bool {
        self.status == "succeeded"
    }

    fn json(&self) -> Value {
        json!({"task": self.task, "provider": self.provider, "status": self.status, "tests": self.passed, "files": self.files, "plus": self.plus,
               "minus": self.minus, "tokens": self.tokens, "duration_s": self.seconds, "chosen": self.chosen, "applied": self.applied,
               "discarded": self.discarded})
    }
}

/// How the agents of a duel are doing, and how many each provider has won.
/// Returns `Ok(None)` when no duel tasks exist (HTTP 404).
pub fn standing_checked(session: &Session, home: &Path, duel: &str, project: Option<&str>) -> Answer<Option<Value>> {
    let rules = Rules::read_checked(home)?;
    let sql = "SELECT id FROM tasks WHERE kind='agent' AND json_extract(meta,'$.duel')=? ORDER BY created_at, id";
    let tasks = session.db.query(sql, &[duel.into()]).defer()?;
    if tasks.is_empty() {
        return Ok(None);
    }
    let agents: Vec<Agent> = tasks.iter().map(|row| Agent::of(session, home, &rules, row[0].text())).collect::<Option<_>>().defer()?;
    let is_live = agents.iter().any(|agent| matches!(agent.status.as_str(), "queued" | "starting" | "running"));
    let project = project.map_or(Cell::Null, Cell::from);
    let sql = "SELECT a.provider, count(DISTINCT t.id) n FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE t.kind='agent' \
               AND json_extract(t.meta,'$.duel') IS NOT NULL AND json_extract(t.meta,'$.verdict')='aceptada' \
               AND (?1 IS NULL OR json_extract(t.meta,'$.project')=?1) GROUP BY a.provider ORDER BY n DESC, a.provider";
    let won = session.db.query(sql, &[project]).defer()?;
    let won: Map<String, Value> = won.iter().map(|row| (row[0].text().to_owned(), row[1].int().into())).collect();
    Ok(Some(json!({"duel": duel, "live": is_live, "rows": agents.iter().map(Agent::json).collect::<Vec<_>>(),
           "tested": agents.iter().any(|agent| agent.passed.is_some()),
           "suggested": best(&agents).filter(|_| !is_live).map(|agent| &agent.task), "record": won})))
}

/// The one that passes the tests with the smallest change.
fn best(agents: &[Agent]) -> Option<&Agent> {
    let passing = agents.iter().filter(|agent| agent.passed == Some(true) && agent.files > 0);
    passing.min_by_key(|agent| (agent.plus + agent.minus, agent.tokens))
}

pub fn duel(args: &DuelArgs, home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let project = args.project();
    if !is_name(project) || args.session_name().is_some_and(|s| !is_name(s)) {
        return Err(Stop::refuse(texts, "cli_err_invalid_project_or_session", &[]));
    }
    if !AGENTS.contains(&args.providers.len()) {
        return Err(Stop::refuse(texts, "duel_err_count", &[("low", "2"), ("high", "3")]));
    }
    let data = args.data.unwrap_or("personal");
    // All of them can start, or none spends anything.
    for &name in &args.providers {
        let (provider, _) = resolve_agent_provider(&session, home, name)?;
        plans::admit_checked(&session, &provider, data, 0, false)?;
        if let Some(reason) = quota::closed(&session.db, &provider).defer()? {
            return Err(Stop::Refuse(format!("{name}: {}", texts.get(&format!("access_{reason}")))));
        }
    }
    let rules = Rules::read_checked(home)?;
    let id = format!("D-{}{}", unique().ok().defer()?, &unique().ok().defer()?[..4]);
    let patience = Duration::try_from_secs_f64(args.timeout.unwrap_or(PATIENCE)).ok().defer()?;
    let orders: Vec<Order> = args
        .providers
        .iter()
        .map(|&provider| Order {
            folder: args.folder.into(),
            task: args.task,
            provider,
            data,
            patience,
            project,
            session: args.session_name(),
            mode: Some("edicion"),
            confirms: args.confirms,
            allowed: &args.allowed,
            denied: &args.denied,
            duel: Some(&id),
            ..Order::default()
        })
        .collect();
    let mut prepared: Vec<Result<Prepared, String>> = Vec::with_capacity(orders.len());
    for order in &orders {
        match Prepared::new_checked(order, &session, home, true) {
            Ok(agent) => prepared.push(Ok(agent)),
            Err(Stop::Refuse(why)) => prepared.push(Err(why)),
            Err(Stop::Defer) => return Err(Stop::Defer),
        }
    }
    if prepared.iter().all(Result::is_err) {
        let all: Vec<String> =
            args.providers.iter().zip(&prepared).filter_map(|(name, res)| Some(format!("{name}: {}", res.as_ref().err()?))).collect();
        return Err(Stop::Refuse(all.join("; ")));
    }
    let mut ready_agents: Vec<(usize, Prepared, Vec<String>)> = Vec::new();
    let mut failed_map: Vec<Option<String>> = vec![None; orders.len()];
    for (idx, item) in prepared.into_iter().enumerate() {
        match item {
            Ok(mut agent) => match agent.record(&session) {
                Ok(attempts) => ready_agents.push((idx, agent, attempts)),
                Err(error) => failed_map[idx] = Some(error.to_string()),
            },
            Err(why) => failed_map[idx] = Some(why),
        }
    }
    if ready_agents.is_empty() {
        let all: Vec<String> =
            args.providers.iter().zip(&failed_map).filter_map(|(name, why)| Some(format!("{name}: {}", why.as_deref()?))).collect();
        return Err(Stop::Refuse(all.join("; ")));
    }

    // From here on something is recorded, so this program sees it through.
    process::prepare();
    let tasks: Vec<String> = ready_agents.iter().map(|(_, agent, _)| agent.id.clone()).collect();
    let quiet = Theme::for_stderr(true);
    let work = |agent: Prepared, attempts: Vec<String>| {
        let own = Session::open(home).ok_or_else(|| Error::new("no database"))?;
        agent.run(&own, &attempts, &quiet, false).map(drop)
    };
    let outcomes: Vec<(usize, Result<(), Error>)> = std::thread::scope(|scope| {
        let started: Vec<_> = ready_agents.into_iter().map(|(idx, agent, attempts)| (idx, scope.spawn(|| work(agent, attempts)))).collect();
        started.into_iter().map(|(idx, handle)| (idx, handle.join().unwrap_or_else(|_| Err(Error::new("it broke"))))).collect()
    });
    for (idx, res) in outcomes {
        if let Err(err) = res {
            failed_map[idx] = Some(err.to_string());
        }
    }
    let failed: Vec<(&str, String)> = args.providers.iter().zip(failed_map).filter_map(|(&name, why)| Some((name, why?))).collect();
    if failed.len() == orders.len() {
        let all: Vec<String> = failed.iter().map(|(name, why)| format!("{name}: {why}")).collect();
        return Ok(refuse(&all.join("; "), texts, is_plain));
    }
    let agents: Option<Vec<Agent>> = tasks.iter().map(|task| Agent::of(&session, home, &rules, task)).collect();
    let Some(agents) = agents else {
        return Ok(broken(texts.with("agent_err_not_workcopy", &[("task", &tasks.join(", "))])));
    };
    let printed = if args.json {
        let failed: Map<String, Value> = failed.into_iter().map(|(name, why)| (name.to_owned(), why.into())).collect();
        print(&pretty(&json!({
            "duel": id, "live": false, "rows": agents.iter().map(Agent::json).collect::<Vec<_>>(), "tested": agents.iter().any(|agent| agent.passed.is_some()),
            "suggested": best(&agents).map(|agent| &agent.task), "failed": failed,
        })))
    } else {
        print(&show(&id, &agents, &failed, texts, &Theme::for_stdout(is_plain)))
    };
    Ok(if agents.iter().any(Agent::succeeded) { printed } else { ExitCode::from(1) })
}

fn show(id: &str, agents: &[Agent], failed: &[(&str, String)], texts: &Texts, theme: &Theme) -> String {
    let look = |tone| Look { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: tone };
    let suggested = best(agents).map(|agent| &agent.task);
    let mut out = vec![theme.header(texts.get("duel_title"), id), String::new()];
    for agent in agents {
        let mut about = Vec::new();
        if agent.succeeded() {
            let numbers =
                [("files", agent.files), ("plus", agent.plus), ("minus", agent.minus)].map(|(name, count)| (name, count.to_string()));
            about.push(texts.with("duel_changes", &numbers.each_ref().map(|(name, count)| (*name, count.as_str()))));
        } else {
            about.push(agent.status.clone());
        }
        about.extend(agent.passed.map(|passed| texts.get(if passed { "duel_tests_ok" } else { "duel_tests_bad" }).to_owned()));
        if agent.tokens != 0 {
            about.push(texts.with("duel_tokens", &[("count", &crate::text::thousands(agent.tokens))]));
        }
        let icon = if !agent.succeeded() || agent.passed == Some(false) { Icon::Error } else { Icon::Paid };
        let tone = if agent.succeeded() { Tone::Cream } else { Tone::Error };
        let about = format!("{} · {}", about.join(", "), agent.task);
        out.extend(theme.row(&theme.icon(icon), model_name(&agent.provider), &about, &look(tone)));
        if Some(&agent.task) == suggested {
            out.push(theme.subitem(&theme.style(texts.get("duel_suggested"), Tone::Cyan)));
        }
    }
    for (name, why) in failed {
        out.extend(theme.row(&theme.icon(Icon::Error), model_name(name), why, &look(Tone::Error)));
    }
    out.push(String::new());
    if agents.iter().all(|agent| agent.passed.is_none()) {
        out.extend(theme.wrap(texts.get("duel_no_tests"), 2, Tone::Muted));
    }
    let next = suggested.or_else(|| agents.iter().find(|agent| agent.files > 0).map(|agent| &agent.task));
    if let Some(task) = next {
        out.extend(theme.summary(&texts.with("duel_next", &[("task", task)]), Tone::Cream));
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duel_has_two_or_three_agents() {
        let args = DuelArgs::parse(&[".", "Fix it", "-p", "claude", "-p=agy", "--provider", "claude", "--json"]).unwrap();
        assert_eq!((args.folder, args.task, args.providers, args.json), (".", "Fix it", vec!["claude", "agy"], true));
        // Runtime-refusable counts and invalid project names now parse cleanly.
        assert_eq!(DuelArgs::parse(&[".", "Fix it", "-p", "claude", "-p", "claude"]).unwrap().providers, vec!["claude"]);
        assert_eq!(DuelArgs::parse(&[".", "Fix it", "-p", "a", "-p", "b", "-p", "c", "-p", "d"]).unwrap().providers.len(), 4);
        assert!(DuelArgs::parse(&[".", "Fix it", "-p", "a", "-p", "b", "--project", "../x"]).is_some());
        for words in [&[".", "-p", "a", "-p", "b"][..], &[".", "Fix it", "-p", "a", "-p", "b", "--mode", "plan"]] {
            assert_eq!(DuelArgs::parse(words), None, "{words:?}");
        }
    }

    #[test]
    fn the_smallest_change_that_passes_wins() {
        let agent = |task: &str, passed, files, plus, tokens| Agent {
            task: task.into(),
            provider: "x".into(),
            status: "succeeded".into(),
            passed,
            files,
            plus,
            minus: 1,
            tokens,
            seconds: Value::Null,
            chosen: false,
            applied: false,
            discarded: false,
        };
        let agents = [
            agent("a", Some(true), 1, 9, 1),
            agent("b", Some(true), 1, 5, 9),
            agent("c", Some(true), 1, 5, 8),
            agent("d", Some(false), 1, 1, 1),
        ];
        assert_eq!(best(&agents).unwrap().task, "c");
        assert!(best(&[agent("a", None, 1, 1, 1), agent("b", Some(true), 0, 0, 1)]).is_none());
    }
}
