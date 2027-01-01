//! What is written about a task and its attempts. Every change is complete before the next step starts.

use serde_json::{Map, Value, json};

use crate::clock::{compact, now};
use crate::db::{Cell, Db, Error};
use crate::json::{line, object};
use crate::server::socket::random;

/// Run several changes as one: all of them stay, or none.
pub fn change<T>(db: &Db, work: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    db.query("BEGIN IMMEDIATE", &[])?;
    let result = work().and_then(|value| db.query("COMMIT", &[]).map(|_| value));
    if result.is_err() {
        let _ = db.query("ROLLBACK", &[]);
    }
    result
}

/// `T-20261223-101500-1a2b3c`, in local time.
pub fn new_id(kind: char) -> Result<String, Error> {
    let mut bytes = [0; 3];
    random(&mut bytes).map_err(|error| Error::new(error.to_string()))?;
    let at = compact(now()).ok_or_else(|| Error::new("no local time"))?;
    let end: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("{kind}-{at}-{end}"))
}

fn event(db: &Db, kind: &str, task: &str, attempt: Option<&str>, data: Value) -> Result<(), Error> {
    tell(db, kind, Some(task), attempt, data)
}

/// Record that something happened, about a task or not.
pub fn tell(db: &Db, kind: &str, task: Option<&str>, attempt: Option<&str>, data: Value) -> Result<(), Error> {
    let cell = |id: Option<&str>| id.map_or(Cell::Null, Cell::from);
    let cells = [Cell::Real(now()), cell(task), cell(attempt), kind.into(), line(&data).as_str().into()];
    db.query("INSERT INTO events(ts,task_id,attempt_id,type,data) VALUES(?,?,?,?,?)", &cells).map(drop)
}

pub struct NewAttempt<'a> {
    pub provider: &'a str,
    pub model: Option<&'a str>,
    pub simulated: bool,
}

pub struct NewTask<'a> {
    pub kind: &'a str,
    pub objective: &'a str,
    /// The task it is about, for a review.
    pub parent: Option<&'a str>,
    pub attempts: &'a [NewAttempt<'a>],
    pub prompt: &'a str,
    pub meta: &'a Value,
}

/// Create a task with its attempts, so that it never exists without them.
pub fn create(db: &Db, new: &NewTask) -> Result<(String, Vec<String>), Error> {
    let task = new_id('T')?;
    Ok((task.clone(), create_as(db, &task, new)?))
}

/// The same with an identifier chosen before.
pub fn create_as(db: &Db, task: &str, new: &NewTask) -> Result<Vec<String>, Error> {
    let NewTask { kind, objective, parent, attempts, prompt, meta } = *new;
    let created = now();
    let ids = attempts.iter().map(|_| new_id('A')).collect::<Result<Vec<_>, _>>()?;
    let (sha, length) = (super::hash::short(prompt), prompt.chars().count() as i64);
    change(db, || {
        db.query(
            "INSERT INTO tasks(id,kind,objective,status,parent_id,created_at,updated_at,meta) VALUES(?,?,?,'queued',?,?,?,?)",
            &[
                task.into(),
                kind.into(),
                objective.into(),
                parent.map_or(Cell::Null, Cell::from),
                Cell::Real(created),
                Cell::Real(created),
                line(meta).as_str().into(),
            ],
        )?;
        event(db, "task.created", task, None, json!({ "kind": kind }))?;
        for (id, attempt) in ids.iter().zip(attempts) {
            db.query(
                "INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars) VALUES(?,?,?,?,?,'queued',?,?)",
                &[
                    id.as_str().into(),
                    task.into(),
                    attempt.provider.into(),
                    attempt.model.map_or(Cell::Null, Cell::from),
                    Cell::Int(attempt.simulated.into()),
                    sha.as_str().into(),
                    Cell::Int(length),
                ],
            )?;
            event(db, "attempt.queued", task, Some(id), json!({ "provider": attempt.provider }))?;
        }
        Ok(())
    })?;
    Ok(ids)
}

/// Add an attempt to a task that goes on.
pub fn add_attempt(db: &Db, task: &str, new: &NewAttempt, prompt: &str) -> Result<String, Error> {
    let id = new_id('A')?;
    change(db, || {
        db.query(
            "INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars) VALUES(?,?,?,?,?,'queued',?,?)",
            &[
                id.as_str().into(),
                task.into(),
                new.provider.into(),
                new.model.map_or(Cell::Null, Cell::from),
                Cell::Int(new.simulated.into()),
                super::hash::short(prompt).as_str().into(),
                Cell::Int(prompt.chars().count() as i64),
            ],
        )?;
        db.query("UPDATE tasks SET status='running', updated_at=? WHERE id=?", &[Cell::Real(now()), task.into()])?;
        event(db, "attempt.queued", task, Some(&id), json!({ "provider": new.provider }))
    })?;
    Ok(id)
}

/// Close a task by what became of its work, which is not always what its attempts say.
pub fn end(db: &Db, task: &str, state: &str, new: &Value) -> Result<(), Error> {
    let mut told = new.clone();
    if let Some(told) = told.as_object_mut() {
        told.shift_remove("diff");
    }
    change(db, || {
        db.query("UPDATE tasks SET status=? WHERE id=?", &[state.into(), task.into()])?;
        extend_meta(db, task, new)?;
        event(db, &format!("task.{state}"), task, None, told)
    })
}

/// Put another attempt in the place of one that failed, which stays as it was. It gets the same message.
pub fn supersede(db: &Db, task: &str, old: &str, new: &NewAttempt) -> Result<String, Error> {
    let id = new_id('A')?;
    change(db, || {
        db.query(
            "INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_sha,prompt_chars) \
             SELECT ?,task_id,?,?,?,'queued',prompt_sha,prompt_chars FROM attempts WHERE id=?",
            &[
                id.as_str().into(),
                new.provider.into(),
                new.model.map_or(Cell::Null, Cell::from),
                Cell::Int(new.simulated.into()),
                old.into(),
            ],
        )?;
        db.query("UPDATE tasks SET status='running', updated_at=? WHERE id=?", &[Cell::Real(now()), task.into()])?;
        event(db, "attempt.queued", task, Some(&id), json!({ "provider": new.provider }))?;
        db.query("UPDATE attempts SET superseded_by=? WHERE id=?", &[id.as_str().into(), old.into()])?;
        event(db, "attempt.superseded", task, Some(old), json!({ "by": id, "provider": new.provider }))
    })?;
    Ok(id)
}

/// Add something to what is recorded about a task, without changing its state.
pub fn add_to_meta(db: &Db, task: &str, kind: &str, name: &str, value: &Value) -> Result<(), Error> {
    add_all_to_meta(db, task, kind, json!({ name: value }))
}

/// The same with several things at once.
pub fn add_all_to_meta(db: &Db, task: &str, kind: &str, new: Value) -> Result<(), Error> {
    add_and_tell(db, task, kind, &new, new.clone())
}

/// The same when the event says something else.
pub fn add_and_tell(db: &Db, task: &str, kind: &str, new: &Value, told: Value) -> Result<(), Error> {
    change(db, || {
        extend_meta(db, task, new)?;
        event(db, kind, task, None, told)
    })
}

/// Record how some tests ended, next to the ones of the other folder.
pub fn add_tests(db: &Db, task: &str, scope: &str, result: &Value) -> Result<(), Error> {
    change(db, || {
        let rows = db.query("SELECT meta FROM tasks WHERE id=?", &[task.into()])?;
        let meta = rows.first().and_then(|row| object(&row[0])).ok_or_else(|| Error::new("no task"))?;
        let mut tests = meta.get("pruebas").and_then(Value::as_object).cloned().unwrap_or_default();
        tests.insert(scope.to_owned(), result.clone());
        extend_meta(db, task, &json!({ "pruebas": tests }))?;
        event(db, "agent.pruebas", task, None, json!({"alcance": scope, "rc": result["rc"]}))
    })
}

/// Keep what was looked at in an answer, next to the ones of the others.
pub fn add_of_attempt(db: &Db, task: &str, name: &str, attempt: &str, value: &Value) -> Result<(), Error> {
    change(db, || {
        let rows = db.query("SELECT meta FROM tasks WHERE id=?", &[task.into()])?;
        let meta = rows.first().and_then(|row| object(&row[0])).ok_or_else(|| Error::new("no task"))?;
        let mut all = meta.get(name).and_then(Value::as_object).cloned().unwrap_or_default();
        all.insert(attempt.to_owned(), value.clone());
        extend_meta(db, task, &json!({ name: all }))
    })
}

/// Add something to the list that an attempt has in its task.
pub fn more_of_attempt(db: &Db, task: &str, name: &str, attempt: &str, new: Vec<Value>) -> Result<(), Error> {
    let rows = db.query("SELECT meta FROM tasks WHERE id=?", &[task.into()])?;
    let meta = rows.first().and_then(|row| object(&row[0])).ok_or_else(|| Error::new("no task"))?;
    let known = meta.get(name).and_then(|all| all.get(attempt)).and_then(Value::as_array).cloned().unwrap_or_default();
    add_of_attempt(db, task, name, attempt, &known.into_iter().chain(new).collect())
}

fn extend_meta(db: &Db, task: &str, new: &Value) -> Result<(), Error> {
    let rows = db.query("SELECT meta FROM tasks WHERE id=?", &[task.into()])?;
    let mut meta = rows.first().and_then(|row| object(&row[0])).ok_or_else(|| Error::new("no task"))?;
    meta.extend(new.as_object().cloned().unwrap_or_default());
    let cells = [line(&Value::Object(meta)).as_str().into(), Cell::Real(now()), task.into()];
    db.query("UPDATE tasks SET meta=?, updated_at=? WHERE id=?", &cells).map(drop)
}

/// What became of taking an attempt: only one program runs it, and none once its task is cancelled.
#[derive(PartialEq, Debug)]
pub enum Claim {
    Mine,
    Cancelled,
    Taken,
}

pub fn claim(db: &Db, task: &str, attempt: &str) -> Result<Claim, Error> {
    change(db, || {
        let sql = "SELECT t.cancel_requested FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.id=? AND a.status='queued'";
        let Some(row) = db.query(sql, &[attempt.into()])?.pop() else { return Ok(Claim::Taken) };
        if row[0].int() != 0 {
            db.query("UPDATE attempts SET status='starting' WHERE id=?", &[attempt.into()])?;
            return Ok(Claim::Cancelled);
        }
        let owner = i64::from(std::process::id());
        db.query(
            "UPDATE attempts SET status='starting', owner_pid=?, started_at=? WHERE id=?",
            &[Cell::Int(owner), Cell::Real(now()), attempt.into()],
        )?;
        event(db, "attempt.starting", task, Some(attempt), json!({ "owner_pid": owner }))?;
        Ok(Claim::Mine)
    })
}

/// What a conversation of a client had spent the last time, in the words of the client.
pub fn spent_by(db: &Db, native_id: &str) -> Result<Option<Map<String, Value>>, Error> {
    let sql = "SELECT usage FROM attempts WHERE native_id=? AND usage IS NOT NULL ORDER BY rowid DESC LIMIT 1";
    let rows = db.query(sql, &[native_id.into()])?;
    let usage = rows.first().and_then(|row| serde_json::from_str::<Value>(row[0].text()).ok());
    Ok(usage.and_then(|usage| usage["raw"].as_object().cloned()))
}

pub fn running(db: &Db, task: &str, attempt: &str, process: u32) -> Result<(), Error> {
    let process = i64::from(process);
    change(db, || {
        db.query(
            "UPDATE attempts SET status='running', pid=?, started_at=COALESCE(started_at, ?) WHERE id=? AND status IN ('queued','starting','running')",
            &[Cell::Int(process), Cell::Real(now()), attempt.into()],
        )?;
        let cells = [Cell::Real(now()), task.into()];
        db.query("UPDATE tasks SET status='running', updated_at=? WHERE id=? AND status='queued'", &cells)?;
        event(db, "attempt.running", task, Some(attempt), json!({ "pid": process }))
    })
}

/// Ask a task to stop. Whether there is one with that name.
pub fn request_cancel(db: &Db, task: &str) -> Result<bool, Error> {
    change(db, || {
        db.query("UPDATE tasks SET cancel_requested=1, updated_at=? WHERE id=?", &[Cell::Real(now()), task.into()])?;
        let is_known = db.changed()? > 0;
        event(db, "task.cancel_requested", task, None, json!({}))?;
        Ok(is_known)
    })
}

/// Take an attempt from a program that is gone, unless somebody has changed it meanwhile.
pub fn take_from(db: &Db, attempt: &str, status: &str, process: &Cell) -> Result<bool, Error> {
    change(db, || {
        let same = "id=? AND status=? AND COALESCE(pid,-1)=COALESCE(?,-1)";
        let cells = [attempt.into(), status.into(), process.clone()];
        db.query(&format!("UPDATE attempts SET status='reconciling' WHERE {same}"), &cells)?;
        Ok(db.changed()? > 0)
    })
}

pub fn cancel_requested(db: &Db, task: &str) -> bool {
    let rows = db.query("SELECT cancel_requested FROM tasks WHERE id=?", &[task.into()]).unwrap_or_default();
    rows.first().is_some_and(|row| row[0].int() != 0)
}

/// How an attempt ended.
#[derive(Default, Debug)]
pub struct Outcome {
    pub status: &'static str,
    pub output: Option<String>,
    pub usage: Map<String, Value>,
    pub native_id: Option<String>,
    pub class: Option<String>,
    pub error: Option<String>,
    pub exit_code: Option<i32>,
}

impl Outcome {
    pub fn failed(class: &str, error: String) -> Self {
        Outcome { status: "failed", class: Some(class.into()), error: Some(error), ..Outcome::default() }
    }
}

const ENDED: [&str; 6] = ["succeeded", "failed", "rate_limited", "timeout", "cancelled", "interrupted"];

/// Close an attempt, and its task when it was the last one. A closed attempt never changes.
pub fn finish(db: &Db, task: &str, attempt: &str, outcome: &Outcome) -> Result<(), Error> {
    let ended = now();
    let text = |value: &Option<String>| value.as_deref().map_or(Cell::Null, Cell::from);
    change(db, || {
        let Some(row) = db.query("SELECT started_at, status FROM attempts WHERE id=?", &[attempt.into()])?.pop() else { return Ok(()) };
        if ENDED.contains(&row[1].text()) {
            return Ok(());
        }
        let took = row[0].number().filter(|&started| started != 0.0).map(|started| three_decimals(ended - started));
        db.query(
            "UPDATE attempts SET status=?, ended_at=?, duration_s=?, output=?, error_class=?, error=?, exit_code=?, usage=?, \
             native_id=COALESCE(?, native_id) WHERE id=?",
            &[
                outcome.status.into(),
                Cell::Real(ended),
                took.map_or(Cell::Null, Cell::Real),
                text(&outcome.output),
                text(&outcome.class),
                text(&outcome.error),
                outcome.exit_code.map_or(Cell::Null, |code| Cell::Int(code.into())),
                line(&Value::Object(outcome.usage.clone())).as_str().into(),
                text(&outcome.native_id),
                attempt.into(),
            ],
        )?;
        event(db, &format!("attempt.{}", outcome.status), task, Some(attempt), json!({ "error_class": outcome.class }))?;
        roll_up(db, task)
    })
}

/// Correct the recorded usage of an attempt and log `attempt.usage_corrected`.
pub fn update_usage(db: &Db, attempt: &str, usage: &Value, reason: &str) -> Result<(), Error> {
    change(db, || {
        let Some(row) = db.query("SELECT task_id FROM attempts WHERE id=?", &[attempt.into()])?.pop() else {
            return Ok(());
        };
        let task = row[0].text().to_owned();
        db.query("UPDATE attempts SET usage=? WHERE id=?", &[line(usage).as_str().into(), attempt.into()])?;
        event(db, "attempt.usage_corrected", &task, Some(attempt), json!({ "reason": reason }))
    })
}

/// Subtract cumulative usage reported by `agy -p --conversation` from the previous attempt so only this turn's delta is stored.
pub fn turn_usage_from_cumulative(db: &Db, attempt: &str, prev_id: &str) -> Result<(), Error> {
    let Some(cur_row) = db.query("SELECT usage FROM attempts WHERE id=?", &[attempt.into()])?.pop() else {
        return Ok(());
    };
    let Some(prev_row) = db.query("SELECT usage FROM attempts WHERE id=?", &[prev_id.into()])?.pop() else {
        return Ok(());
    };
    let Some(cur_obj) = object(&cur_row[0]) else { return Ok(()) };
    let Some(cur_raw) = cur_obj.get("raw").and_then(Value::as_object).filter(|raw| !raw.is_empty()) else {
        return Ok(());
    };
    let Some(prev_obj) = object(&prev_row[0]) else { return Ok(()) };
    let before_raw = prev_obj
        .get("raw_cumulative")
        .and_then(Value::as_object)
        .filter(|raw| !raw.is_empty())
        .or_else(|| prev_obj.get("raw").and_then(Value::as_object).filter(|raw| !raw.is_empty()));
    let Some(before_raw) = before_raw else { return Ok(()) };

    let mut delta = Map::new();
    for (key, value) in cur_raw {
        if !value.is_number() {
            continue;
        }
        let prev_val = before_raw.get(key);
        if let (Some(cur_i), Some(prev_i)) = (value.as_i64(), prev_val.map_or(Some(0), Value::as_i64)) {
            delta.insert(key.clone(), Value::from(cur_i - prev_i));
        } else if let Some(cur_f) = value.as_f64() {
            let prev_f = prev_val.and_then(Value::as_f64).unwrap_or(0.0);
            delta.insert(key.clone(), json!(cur_f - prev_f));
        }
    }
    let unc = delta.get("input_tokens").cloned().unwrap_or(Value::Null);
    let cached = delta.get("cache_read_tokens").cloned().unwrap_or(Value::Null);
    let input_total = match (unc.as_i64(), cached.as_i64(), unc.is_null(), cached.is_null()) {
        (Some(u), Some(c), _, _) => Value::from(u + c),
        (Some(u), None, _, true) => Value::from(u),
        (None, Some(c), true, _) => Value::from(c),
        (None, None, true, true) => Value::from(0),
        _ => json!(unc.as_f64().unwrap_or(0.0) + cached.as_f64().unwrap_or(0.0)),
    };
    let updated = json!({
        "input_total": input_total,
        "input_cached": cached,
        "input_uncached": unc,
        "output": delta.get("output_tokens").cloned().unwrap_or(Value::Null),
        "reasoning": delta.get("thinking_tokens").cloned().unwrap_or(Value::Null),
        "coverage": "native-delta",
        "raw": Value::Object(delta),
        "raw_cumulative": Value::Object(cur_raw.clone()),
    });
    update_usage(db, attempt, &updated, "agy informa acumulado al reanudar")
}

/// Turn an answer that did not do the task into a failure.
pub fn reject(db: &Db, task: &str, attempt: &str, why: &str) -> Result<(), Error> {
    change(db, || {
        let sql = "UPDATE attempts SET status='failed', error_class='no_changes', error=? WHERE id=?";
        db.query(sql, &[why.into(), attempt.into()])?;
        event(db, "attempt.failed", task, Some(attempt), json!({"error_class": "no_changes"}))?;
        roll_up(db, task)
    })
}

/// Give a task the state that follows from its attempts, once all of them have ended.
fn roll_up(db: &Db, task: &str) -> Result<(), Error> {
    let rows = db.query("SELECT status FROM attempts WHERE task_id=? AND superseded_by IS NULL", &[task.into()])?;
    let states: Vec<&str> = rows.iter().map(|row| row[0].text()).collect();
    if !states.iter().all(|state| ENDED.contains(state)) {
        return Ok(());
    }
    let (all, any) = (|wanted: &str| states.iter().all(|state| *state == wanted), |wanted: &str| states.contains(&wanted));
    let state = if all("succeeded") {
        "completed"
    } else if any("succeeded") {
        "partial"
    } else if all("cancelled") {
        "cancelled"
    } else if any("rate_limited") {
        "waiting_quota"
    } else {
        "failed"
    };
    db.query("UPDATE tasks SET status=?, updated_at=? WHERE id=?", &[state.into(), Cell::Real(now()), task.into()])?;
    event(db, &format!("task.{state}"), task, None, json!({}))
}

/// What is left of a plan, as its client said.
pub struct Reading {
    pub window: String,
    pub remaining: f64,
    pub resets_at: Option<String>,
    pub raw: Option<String>,
}

pub fn observe(db: &Db, account: &str, source: &str, reading: &Reading) -> Result<(), Error> {
    let text = |value: &Option<String>| value.as_deref().map_or(Cell::Null, Cell::from);
    let state = if reading.remaining > 0.0 { "available" } else { "limited" };
    db.query(
        "INSERT INTO quota_obs(provider,scope,window,unit,remaining,resets_at,state,source,observed_at,raw) VALUES(?,NULL,?,'%',?,?,?,?,?,?)",
        &[
            account.into(),
            reading.window.as_str().into(),
            Cell::Real(reading.remaining),
            text(&reading.resets_at),
            state.into(),
            source.into(),
            Cell::Real(now()),
            text(&reading.raw),
        ],
    )
    .map(drop)
}

/// A provider that answered that its limit is reached, without saying which.
pub fn observe_limit(db: &Db, provider: &str, attempt: &str, error: &str) -> Result<(), Error> {
    db.query(
        "INSERT INTO quota_obs(provider,state,source,observed_at,raw) VALUES(?,'limited',?,?,?)",
        &[provider.into(), format!("attempt:{attempt}").as_str().into(), Cell::Real(now()), error.into()],
    )
    .map(drop)
}

pub fn three_decimals(value: f64) -> f64 {
    format!("{value:.3}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn database() -> Db {
        let db = Db::open_or_create(Path::new(":memory:"), 0).unwrap();
        for table in [
            "tasks(id, kind, objective, status, parent_id, created_at, updated_at, cancel_requested DEFAULT 0, meta)",
            "attempts(id, task_id, provider, model, simulated, status, prompt_sha, prompt_chars, native_id, pid, owner_pid, superseded_by, \
             started_at, ended_at, duration_s, output, error_class, error, exit_code, usage)",
            "events(ts, task_id, attempt_id, type, data)",
        ] {
            db.query(&format!("CREATE TABLE {table}"), &[]).unwrap();
        }
        db
    }

    fn state(db: &Db, task: &str) -> String {
        db.query("SELECT status FROM tasks WHERE id=?", &[task.into()]).unwrap()[0][0].text().to_owned()
    }

    #[test]
    fn a_task_ends_with_its_last_attempt() {
        for (ends, expected) in [
            (["succeeded", "succeeded"], "completed"),
            (["succeeded", "failed"], "partial"),
            (["cancelled", "cancelled"], "cancelled"),
            (["cancelled", "failed"], "failed"),
            (["failed", "rate_limited"], "waiting_quota"),
        ] {
            let db = database();
            let new = || NewAttempt { provider: "fake", model: None, simulated: true };
            let (task, ids) = create(
                &db,
                &NewTask { kind: "council", objective: "x", parent: None, attempts: &[new(), new()], prompt: "x", meta: &json!({}) },
            )
            .unwrap();
            for (id, status) in ids.iter().zip(ends) {
                assert_eq!(state(&db, &task), "queued");
                assert_eq!(claim(&db, &task, id).unwrap(), Claim::Mine);
                assert_eq!(claim(&db, &task, id).unwrap(), Claim::Taken);
                finish(&db, &task, id, &Outcome { status, ..Outcome::default() }).unwrap();
                finish(&db, &task, id, &Outcome { status: "timeout", ..Outcome::default() }).unwrap();
            }
            assert_eq!(state(&db, &task), expected);
        }
    }

    #[test]
    fn a_failed_change_leaves_nothing() {
        let db = database();
        let result: Result<(), Error> = change(&db, || {
            db.query("INSERT INTO tasks(id) VALUES('x')", &[])?;
            db.query("SELECT * FROM missing", &[]).map(drop)
        });
        assert!(result.is_err() && db.query("SELECT * FROM tasks", &[]).unwrap().is_empty());
        change(&db, || Ok(())).unwrap();
    }

    #[test]
    fn cumulative_agy_usage_becomes_per_turn_delta_across_resumes() {
        let db = database();
        let new = || NewAttempt { provider: "agy", model: Some("gemini-4-hydrogen-low"), simulated: false };
        let (t1, ids1) =
            create(&db, &NewTask { kind: "ask", objective: "first", parent: None, attempts: &[new()], prompt: "a", meta: &json!({}) })
                .unwrap();
        let u1 = json!({
            "input_total": 1500, "input_cached": 300, "input_uncached": 1200, "output": 45, "reasoning": 5, "coverage": "native",
            "raw": {"input_tokens": 1200, "cache_read_tokens": 300, "output_tokens": 45, "thinking_tokens": 5}
        });
        finish(&db, &t1, &ids1[0], &Outcome { status: "succeeded", usage: u1.as_object().unwrap().clone(), ..Outcome::default() }).unwrap();

        // Turn 2 reports cumulative totals (turn 1 + turn 2)
        let (t2, ids2) =
            create(&db, &NewTask { kind: "ask", objective: "second", parent: None, attempts: &[new()], prompt: "b", meta: &json!({}) })
                .unwrap();
        let u2 = json!({
            "input_total": 3100, "input_cached": 1800, "input_uncached": 1300, "output": 100, "reasoning": 12, "coverage": "native",
            "raw": {"input_tokens": 1300, "cache_read_tokens": 1800, "output_tokens": 100, "thinking_tokens": 12}
        });
        finish(&db, &t2, &ids2[0], &Outcome { status: "succeeded", usage: u2.as_object().unwrap().clone(), ..Outcome::default() }).unwrap();
        turn_usage_from_cumulative(&db, &ids2[0], &ids1[0]).unwrap();
        let stored2 = object(&db.query("SELECT usage FROM attempts WHERE id=?", &[ids2[0].as_str().into()]).unwrap()[0][0]).unwrap();
        assert_eq!(stored2["coverage"], "native-delta");
        assert_eq!(stored2["input_total"], 1600);
        assert_eq!(stored2["input_uncached"], 100);
        assert_eq!(stored2["input_cached"], 1500);
        assert_eq!(stored2["output"], 55);
        assert_eq!(stored2["reasoning"], 7);
        assert_eq!(stored2["raw_cumulative"]["input_tokens"], 1300);

        // Turn 3 chains off turn 2's `raw_cumulative`, NOT its delta `raw`!
        let (t3, ids3) =
            create(&db, &NewTask { kind: "ask", objective: "third", parent: None, attempts: &[new()], prompt: "c", meta: &json!({}) })
                .unwrap();
        let u3 = json!({
            "input_total": 5000, "input_cached": 3500, "input_uncached": 1500, "output": 160, "reasoning": 20, "coverage": "native",
            "raw": {"input_tokens": 1500, "cache_read_tokens": 3500, "output_tokens": 160, "thinking_tokens": 20}
        });
        finish(&db, &t3, &ids3[0], &Outcome { status: "succeeded", usage: u3.as_object().unwrap().clone(), ..Outcome::default() }).unwrap();
        turn_usage_from_cumulative(&db, &ids3[0], &ids2[0]).unwrap();
        let stored3 = object(&db.query("SELECT usage FROM attempts WHERE id=?", &[ids3[0].as_str().into()]).unwrap()[0][0]).unwrap();
        assert_eq!(stored3["input_total"], 1900);
        assert_eq!(stored3["input_uncached"], 200);
        assert_eq!(stored3["input_cached"], 1700);
        assert_eq!(stored3["output"], 60);
        assert_eq!(stored3["reasoning"], 8);
        let events = db
            .query("SELECT type, data FROM events WHERE attempt_id=? AND type='attempt.usage_corrected'", &[ids3[0].as_str().into()])
            .unwrap();
        assert_eq!(events.len(), 1);
        assert_eq!(object(&events[0][1]).unwrap()["reason"], "agy informa acumulado al reanudar");
    }
}
