//! What the brief of a project has still to tell: plans that ended, changes that were applied and answers that the user
//! accepted.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value};

use super::{Change, update_later};
use crate::chats::{PROJECT, is_name};
use crate::db::{Cell, Db, Error};
use crate::json::{is_set, object};
use crate::plan::steps;

/// The most tasks that one update tells.
const MOST: usize = 10;

/// Tasks that a brief may tell. Simulated ones never count.
const TOLD: &str = "json_extract(meta,'$.ficha') IS NULL AND COALESCE(json_extract(meta,'$.automatic_audit'),0)=0 \
    AND EXISTS (SELECT 1 FROM attempts a WHERE a.task_id=tasks.id AND a.simulated=0) AND ( \
    kind='plan' AND json_extract(meta,'$.ejecutado')=1 \
    OR kind='agent' AND status='completed' AND COALESCE(json_extract(meta,'$.verdict'),'')<>'rechazada' \
       AND json_type(meta,'$.applied.applied')='array' AND json_array_length(meta,'$.applied.applied')>0 \
       AND COALESCE(json_extract(meta,'$.undone.undone'),0)=0 \
    OR kind NOT IN ('plan','agent') AND json_extract(meta,'$.verdict')='aceptada')";

/// The project of a task. Agents that were asked for outside a chat name it in their own way.
fn project() -> String {
    format!("COALESCE({PROJECT}, CASE WHEN kind='agent' THEN json_extract(meta,'$.proyecto') END)")
}

/// Something that was done, as the brief tells it.
#[derive(Debug, PartialEq)]
pub struct Event {
    pub kind: &'static str,
    pub objective: String,
    pub result: String,
}

/// A task and what it did.
pub struct News {
    pub task: String,
    pub events: Vec<Event>,
}

/// The oldest tasks that the brief does not tell yet. Nothing when something is stored in an unknown way.
pub fn of(db: &Db, name: &str) -> Option<Vec<News>> {
    let project = project();
    let sql = format!("SELECT id, kind, objective, meta FROM tasks WHERE {project}=? AND {TOLD} ORDER BY created_at, rowid");
    let rows = db.query(&sql, &[name.into()]).ok()?;
    let owned = if rows.is_empty() { HashSet::new() } else { agents_of_plans(db, name)? };
    let mut out = Vec::new();
    for row in rows {
        let (task, kind, objective, meta) = (row[0].text(), row[1].text(), row[2].text(), object(&row[3])?);
        let one = |kind, result| vec![Event { kind, objective: objective.to_owned(), result }];
        let events = match kind {
            "agent" if owned.contains(task) => continue,
            "agent" => one("agente", answer(db, task)?),
            "plan" => match Outcome::of(db, &meta)? {
                Outcome::OnlyTexts => one("plan", listed(&meta)?),
                Outcome::Nothing => continue,
                Outcome::Applied { steps, files } => {
                    let same = |text: String| Event { kind: "plan", objective: text.clone(), result: text };
                    steps.into_iter().chain((!files.is_empty()).then(|| partly(&files))).map(same).collect()
                }
            },
            _ => one("chat", answer(db, task)?),
        };
        out.push(News { task: task.to_owned(), events });
        if out.len() == MOST {
            break;
        }
    }
    Some(out)
}

/// The first answer that a task got.
fn answer(db: &Db, task: &str) -> Option<String> {
    let sql = "SELECT output FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL ORDER BY ended_at LIMIT 1";
    Some(db.query(sql, &[task.into()]).ok()?.first().map_or_else(String::new, |row| row[0].text().to_owned()))
}

fn list<'a>(meta: &'a Map<String, Value>, path: &[&str]) -> impl Iterator<Item = &'a Value> {
    let mut found = path.split_first().and_then(|(first, rest)| Some((meta.get(*first)?, rest)));
    while let Some((value, [name, rest @ ..])) = found {
        found = value.get(*name).map(|value| (value, rest));
    }
    found.and_then(|(value, _)| value.as_array()).into_iter().flatten()
}

fn listed(meta: &Map<String, Value>) -> Option<String> {
    let line = |step| steps::parts(step).map(|(n, executor, task)| format!("{n}. [{executor}] {task}"));
    list(meta, &["plan", "pasos"]).map(line).collect::<Option<Vec<_>>>().map(|lines| lines.join("\n"))
}

fn partly(files: &[String]) -> String {
    format!("aplicado parcialmente: {}", files.join(", "))
}

/// The tasks that carried out the steps of a plan.
fn tasks_of(plan: &Map<String, Value>) -> impl Iterator<Item = &str> {
    let steps = list(plan, &["step_results"]).filter_map(|step| step.get("task_id"));
    plan.get("agent_copy_task").into_iter().chain(steps).filter_map(Value::as_str).filter(|task| !task.is_empty())
}

struct Plan {
    id: String,
    objective: String,
    meta: Map<String, Value>,
}

fn plans(db: &Db, name: &str) -> Option<Vec<Plan>> {
    let sql = format!("SELECT id, objective, meta FROM tasks WHERE kind='plan' AND {}=?", project());
    let rows = db.query(&sql, &[name.into()]).ok()?;
    let plan = |row: &Vec<Cell>| {
        let text = |at: usize| row[at].text().to_owned();
        Some(Plan { id: text(0), objective: text(1), meta: object(&row[2])? })
    };
    rows.iter().map(plan).collect()
}

/// The agents that a plan tells about as its own.
fn agents_of_plans(db: &Db, name: &str) -> Option<HashSet<String>> {
    Some(plans(db, name)?.iter().flat_map(|plan| tasks_of(&plan.meta)).map(str::to_owned).collect())
}

/// What a plan has done that can be told.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// None of its steps changes files.
    OnlyTexts,
    /// Its changes are not applied yet.
    Nothing,
    /// The steps that are applied, and the files of the ones that are only in part.
    Applied { steps: Vec<String>, files: Vec<String> },
}

fn meta_of(db: &Db, task: &str) -> Option<Option<Map<String, Value>>> {
    let rows = db.query("SELECT meta FROM tasks WHERE id=?", &[task.into()]).ok()?;
    rows.first().map_or(Some(None), |row| object(&row[0]).map(Some))
}

/// The copy where an agent worked. Several steps may share one.
fn copy_of(meta: &Map<String, Value>) -> Option<&str> {
    meta.get("workcopy")?.get("work")?.as_str().filter(|copy| !copy.is_empty())
}

impl Outcome {
    fn of(db: &Db, plan: &Map<String, Value>) -> Option<Self> {
        let edits: Vec<&Value> =
            list(plan, &["plan", "pasos"]).filter(|step| steps::is_valid(step) && steps::kind(step) == "edit").collect();
        if edits.is_empty() {
            return Some(Outcome::OnlyTexts);
        }
        let result = |step: &Value| list(plan, &["step_results"]).filter(|result| result.get("step") == step.get("n")).last();
        let task = |step: &Value| result(step)?.get("task_id")?.as_str().filter(|task| !task.is_empty()).map(str::to_owned);
        let mut agents: BTreeMap<String, Map<String, Value>> = BTreeMap::new();
        for task in
            plan.get("agent_copy_task").and_then(Value::as_str).map(str::to_owned).into_iter().chain(edits.iter().filter_map(|s| task(s)))
        {
            if let Some(meta) = meta_of(db, &task)? {
                agents.insert(task, meta);
            }
        }
        let part = |meta: &Map<String, Value>, name: &str, field: &str| is_set(meta.get(name).and_then(|part| part.get(field)));
        let copy = |task: &str| agents.get(task).map(|meta| copy_of(meta).unwrap_or(task).to_owned());
        let applied = agents.iter().filter(|(_, meta)| part(meta, "applied", "applied") && !part(meta, "undone", "undone"));
        let is_partial = |meta: &Map<String, Value>| part(meta, "applied", "partial") || part(meta, "applied", "conflicts");
        let (partial, whole): (Vec<_>, Vec<_>) = applied.partition(|(_, meta)| is_partial(meta));
        let whole: HashSet<String> = whole.iter().filter_map(|(task, _)| copy(task)).collect();
        // The last agent of a copy says what is in part.
        let mut in_part: Vec<(String, &Map<String, Value>)> = Vec::new();
        for (copy, meta) in partial.iter().filter_map(|(task, meta)| Some((copy(task)?, *meta))).filter(|(copy, _)| !whole.contains(copy)) {
            match in_part.iter_mut().find(|(known, _)| *known == copy) {
                Some(known) => known.1 = meta,
                None => in_part.push((copy, meta)),
            }
        }
        let partial = in_part;
        if whole.is_empty() && partial.is_empty() {
            return Some(Outcome::Nothing);
        }

        let is_done = |step: &&&Value| {
            let status = result(step).and_then(|result| result.get("status")).and_then(Value::as_str);
            matches!(status, Some("succeeded" | "completed"))
        };
        let done: Vec<&Value> = edits.iter().filter(is_done).copied().collect();
        // Which files each step changed, when it is known: only the small edits tell it.
        let touched = |step: &Value| -> HashSet<String> {
            let meta = task(step).and_then(|task| agents.get(&task));
            let edits = |path: [&str; 2]| meta.into_iter().flat_map(|meta| list(meta, &path)).collect::<Vec<_>>();
            let changed = [edits(["local_agent_edits", "written"]), edits(["local_agent_edits", "deleted"])].concat();
            changed.into_iter().filter_map(Value::as_str).map(str::to_owned).collect()
        };
        let files: Vec<HashSet<String>> = done.iter().map(|step| touched(step)).collect();
        let (mut told, mut of_steps) = (Vec::new(), HashSet::new());
        for (step, own) in done.iter().zip(&files) {
            let Some(copy) = task(step).and_then(|task| copy(&task)) else { continue };
            let is_applied = whole.contains(&copy)
                || partial.iter().find(|(known, _)| *known == copy).is_some_and(|(_, meta)| {
                    let complete: HashSet<&str> = list(meta, &["applied", "full_applied"]).filter_map(Value::as_str).collect();
                    let is_only_here = |file: &String| files.iter().filter(|other| other.contains(file)).count() == 1;
                    let is_applied = !own.is_empty() && own.iter().all(|file| complete.contains(file.as_str()) && is_only_here(file));
                    if is_applied {
                        of_steps.extend(own.iter().cloned());
                    }
                    is_applied
                });
            if is_applied {
                told.push(step.get("tarea").and_then(Value::as_str).unwrap_or_default().to_owned());
            }
        }
        let mut rest: Vec<String> = Vec::new();
        for file in partial.iter().flat_map(|(_, meta)| list(meta, &["applied", "applied"])).filter_map(Value::as_str) {
            if !of_steps.contains(file) && !rest.iter().any(|known| known == file) {
                rest.push(file.to_owned());
            }
        }
        let is_nothing = told.is_empty() && rest.is_empty();
        Some(if is_nothing { Outcome::Nothing } else { Outcome::Applied { steps: told, files: rest } })
    }
}

/// Bring the brief of a project up to date in the background when a task has something new to tell.
pub fn tell(db: &Db, home: &Path, task: &str) {
    if let Some(Some(project)) = teller(db, task) {
        update_later(home, &project);
    }
}

/// The project whose brief tells what a task did, or what its plan did.
fn teller(db: &Db, task: &str) -> Option<Option<String>> {
    let sql = format!("SELECT kind, meta, {} FROM tasks WHERE id=? AND {TOLD}", project());
    let rows = db.query(&sql, &[task.into()]).ok()?;
    let Some(row) = rows.first().filter(|row| is_name(row[2].text())) else { return Some(None) };
    let (kind, name) = (row[0].text(), row[2].text());
    let has_news = |plan: &Map<String, Value>| Some(Outcome::of(db, plan)? != Outcome::Nothing);
    let is_told = match kind {
        "plan" => has_news(&object(&row[1])?)?,
        "agent" => {
            let plans = plans(db, name)?;
            let is_own = plans.iter().any(|plan| tasks_of(&plan.meta).any(|own| own == task));
            !is_own || plans.iter().map(|plan| has_news(&plan.meta)).collect::<Option<Vec<_>>>()?.contains(&true)
        }
        _ => true,
    };
    Some(is_told.then(|| name.to_owned()))
}

/// A brief that no longer tells some changes, nor the plans that ordered them.
pub struct Forgetting {
    change: Change,
    /// They can be told again.
    plans: Vec<String>,
}

impl Forgetting {
    /// Nothing when the brief or a plan cannot be read. The objective and the record are the ones of the agent.
    pub fn of(db: &Db, home: &Path, name: &str, task: &str, objective: &str, meta: &Map<String, Value>) -> Option<Self> {
        let mut change = Change::of(home, name)?;
        change.forget("agente", objective);
        let copy = copy_of(meta);
        let mut own_plans = Vec::new();
        for Plan { id, objective, meta: plan } in plans(db, name)? {
            let mut is_own = false;
            for other in tasks_of(&plan) {
                is_own |= other == task || copy.is_some() && meta_of(db, other)?.as_ref().and_then(copy_of) == copy;
            }
            if !is_own {
                continue;
            }
            for step in list(&plan, &["plan", "pasos"]).filter_map(|step| step.get("tarea")?.as_str()).filter(|step| !step.is_empty()) {
                change.forget("plan", step);
            }
            change.forget("plan", &objective);
            for field in ["applied", "partial_files"] {
                let files: Vec<String> = list(meta, &["applied", field]).filter_map(Value::as_str).map(str::to_owned).collect();
                if !files.is_empty() {
                    change.forget("plan", &partly(&files));
                }
            }
            own_plans.push(id);
        }
        Some(Forgetting { change, plans: own_plans })
    }

    pub fn save(self, db: &Db) -> Result<(), Error> {
        self.change.save().map_err(|error| Error::new(error.to_string()))?;
        for plan in &self.plans {
            db.query("UPDATE tasks SET meta=json_remove(meta,'$.ficha') WHERE id=?", &[Cell::from(plan.as_str())])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_brief_tells_what_is_real() {
        let db = Db::open_or_create(Path::new(":memory:"), 0).unwrap();
        db.query("CREATE TABLE tasks(id, kind, objective, status, meta)", &[]).unwrap();
        db.query("CREATE TABLE attempts(task_id, simulated)", &[]).unwrap();
        let cases = [
            ("a", "ask", r#"{"project":"web","verdict":"aceptada"}"#, 0, Some("web")),
            ("b", "ask", r#"{"project":"web","verdict":"aceptada"}"#, 1, None),
            ("c", "ask", r#"{"project":"web","verdict":"aceptada","automatic_audit":true}"#, 0, None),
            ("d", "ask", r#"{"verdict":"aceptada"}"#, 0, None),
            ("e", "agent", r#"{"proyecto":"web"}"#, 0, None),
            ("f", "agent", r#"{"proyecto":"web","applied":{"applied":["a.py"]}}"#, 0, Some("web")),
            ("g", "agent", r#"{"proyecto":"web","applied":{"applied":["a.py"]},"undone":{"undone":true}}"#, 0, None),
            ("h", "plan", r#"{"project":"web"}"#, 0, None),
            // An agent of a plan counts when what its plan did can be told.
            ("i", "agent", r#"{"project":"one","applied":{"applied":["a.py"]}}"#, 0, None),
            (
                "j",
                "plan",
                r#"{"project":"one","ejecutado":1,"agent_copy_task":"i","plan":{"pasos":[{"n":1,"valido":1,"tipo":"edit"}]}}"#,
                0,
                None,
            ),
            ("k", "agent", r#"{"project":"two","applied":{"applied":["a.py"],"partial":true}}"#, 0, Some("two")),
            (
                "l",
                "plan",
                r#"{"project":"two","ejecutado":1,"agent_copy_task":"k","plan":{"pasos":[{"n":1,"valido":1,"tipo":"edit"}]}}"#,
                0,
                Some("two"),
            ),
        ];
        let add = "INSERT INTO tasks VALUES(?,?,'x','completed',?)";
        for (id, kind, meta, simulated, _) in cases {
            db.query(add, &[id.into(), kind.into(), meta.into()]).unwrap();
            db.query("INSERT INTO attempts VALUES(?,?)", &[id.into(), Cell::Int(simulated)]).unwrap();
        }
        for (id, .., expected) in cases {
            assert_eq!(teller(&db, id).unwrap().as_deref(), expected, "{id}");
        }
    }
}
