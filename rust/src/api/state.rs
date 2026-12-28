//! Everything the window shows around a chat: recent tasks, providers with their plans, notes and what waits.

use serde_json::{Map, Value, json};

use super::Surroundings;
use crate::clock::now;
use crate::commands::today;
use crate::db::Cell;
use crate::json::{from_cell, object, record};
use crate::plans::{self, Provider};
use crate::session::Session;
use crate::text::one_decimal;

const WEEK: f64 = 7.0 * 86_400.0;
const USAGE: [&str; 5] = ["input_total", "input_cached", "input_uncached", "output", "reasoning"];

pub fn state(session: &Session, around: &impl Surroundings) -> Option<Value> {
    let (db, now) = (&session.db, now());
    let names = ["id", "kind", "status", "objective", "parent_id", "created_at", "updated_at", "project", "session"];
    let recent = "SELECT id, kind, status, objective, parent_id, created_at, updated_at, json_extract(meta,'$.project'), \
                  json_extract(meta,'$.session') FROM tasks ORDER BY created_at DESC LIMIT 40";
    let rows = db.query(recent, &[]).ok()?;
    let tasks: Vec<Value> = rows.iter().map(|row| Some(record(&names, row)?.into())).collect::<Option<_>>()?;
    let ids: Vec<Cell> = rows.into_iter().map(|mut row| row.swap_remove(0)).collect();

    let news = around.news();
    let reserve = session.settings.get("quota_reserve_pct").cloned().unwrap_or(json!(5));
    let mut providers = Vec::new();
    for provider in plans::providers(session, around.home())? {
        providers.push(show_provider(session, around, &provider, &news, reserve.as_f64()?, now)?);
    }

    let rows = |sql: &str, names: &[&str]| -> Option<Vec<Value>> {
        db.query(sql, &[]).ok()?.iter().map(|row| Some(record(names, row)?.into())).collect()
    };
    let notes =
        rows("SELECT id, kind, text, project FROM notes WHERE closed_at IS NULL ORDER BY kind, id", &["id", "kind", "text", "project"])?;
    let last = db.query("SELECT max(seq) FROM events", &[]).ok()?;
    let templates = db.query("SELECT DISTINCT project FROM project_templates ORDER BY project", &[]).ok()?;
    let later = today::later(session)?;
    let waiting = today::waiting(session, &later, now, &|task, at| around.changed(&session.db, task, at))?.len();
    let setting = |name: &str| session.settings.get(name).cloned().unwrap_or(false.into());
    let mut out = json!({
        "tasks": tasks,
        "attempts": attempts(session, &ids)?,
        "providers": providers,
        "notes": notes,
        "seq": last.first()?[0].int(),
        "template_projects": templates.iter().map(|row| from_cell(&row[0])).collect::<Option<Vec<_>>>()?,
        "later": later,
        "waiting": waiting,
        "usage7d": usage(session, now - WEEK)?,
        "policy": {
            "allow_commercial": setting("allow_commercial"), "auto_commercial": setting("auto_commercial"), "reserve_pct": reserve,
        },
    });
    if let Some(readings) = news.get("cuotas_auto").filter(|readings| !readings.is_null()) {
        out["cuotas_auto"] = readings.clone();
    }
    Some(out)
}

fn attempts(session: &Session, tasks: &[Cell]) -> Option<Vec<Value>> {
    if tasks.is_empty() {
        return Some(Vec::new());
    }
    let marks = vec!["?"; tasks.len()].join(",");
    let sql = format!(
        "SELECT id, task_id, provider, status, simulated, duration_s, started_at, ended_at, usage FROM attempts WHERE task_id IN ({marks})"
    );
    let names = ["id", "task_id", "provider", "status", "simulated", "duration_s", "started_at", "ended_at"];
    let mut out = Vec::new();
    for row in session.db.query(&sql, tasks).ok()? {
        let mut attempt = record(&names, &row)?;
        let mut usage = object(&row[8])?;
        let kept =
            ["input_total", "input_cached", "output", "reasoning"].map(|name| (name.to_owned(), usage.remove(name).unwrap_or_default()));
        attempt.insert("usage".into(), Map::from_iter(kept).into());
        out.push(attempt.into());
    }
    Some(out)
}

fn show_provider(
    session: &Session,
    around: &impl Surroundings,
    provider: &Provider,
    news: &Value,
    reserve: f64,
    now: f64,
) -> Option<Value> {
    let (db, name) = (&session.db, provider.name.as_str());
    let account = plans::account(db, &provider.account)?;
    let since = account.as_ref().map_or(0.0, |account| account.2);
    let mut blocked = Value::Null;
    if provider.commercial {
        blocked = news["access"][&provider.account].clone();
        if blocked.is_null() && plans::plan_was_refused(db, name, now)? {
            blocked = "no_plan".into();
        }
    }
    let plan = if provider.commercial && blocked.is_null() { plans::plan(db, provider, since, now)? } else { plans::Plan::default() };
    Some(json!({
        "name": name,
        "commercial": provider.commercial,
        "installed": provider.client.is_none_or(plans::installed),
        "access": blocked,
        "windows": plan.windows,
        "fixed": if provider.commercial { plans::fixed_cost(db, name)? } else { Value::Null },
        "default_model": plans::default_model(session, name)?,
        "models": provider.models,
        "local_ready": news["local_ready"][name],
        "allowed_data": plans::allowed_data(session, provider),
        "vision": provider.vision,
        "in_auto": plans::in_auto(session, provider),
        "exclusive_local": plans::launcher(session, around.home(), name)?.is_some(),
        "remaining": plan.remaining,
        "window": plan.window,
        "turn": plan.turn,
        "max_chars": provider.max_chars,
        "expires_pct": plan.left_at_reset,
        "quota_needs_confirmation": name == "claude" && plans::is_stale(db, provider, since, now)?,
        "account": account.as_ref().map(|account| account.0.clone()),
        "confirmed": account.as_ref().map(|account| account.1),
        "reserve": plan.remaining.is_some_and(|left| left <= reserve),
    }))
}

/// What each provider used since a moment. A field that no answer reported is unknown, not zero.
fn usage(session: &Session, since: f64) -> Option<Value> {
    #[derive(Default)]
    struct Used {
        attempts: i64,
        succeeded: i64,
        silent: i64,
        seconds: f64,
        totals: [i64; USAGE.len()],
        unknown: [i64; USAGE.len()],
    }
    let sql = "SELECT provider, status, usage, simulated, duration_s FROM attempts WHERE COALESCE(started_at,0) >= ?";
    let mut all: Vec<(String, Used)> = Vec::new();
    for row in session.db.query(sql, &[Cell::Real(since)]).ok()? {
        if row[3].int() != 0 {
            continue;
        }
        let name = row[0].text();
        let at = all.iter().position(|(known, _)| known == name).unwrap_or_else(|| {
            all.push((name.to_owned(), Used::default()));
            all.len() - 1
        });
        let used = &mut all[at].1;
        used.attempts += 1;
        used.succeeded += i64::from(row[1].text() == "succeeded");
        used.seconds += row[4].number().unwrap_or(0.0);
        let reported = object(&row[2])?;
        if reported.is_empty() {
            used.silent += 1;
            continue;
        }
        for (at, field) in USAGE.iter().enumerate() {
            match reported.get(*field) {
                None | Some(Value::Null) => used.unknown[at] += 1,
                Some(value) => used.totals[at] = used.totals[at].checked_add(value.as_i64()?)?,
            }
        }
    }
    let show = |used: Used| {
        let reported = used.attempts - used.silent;
        let mut out = Map::new();
        for (name, value) in [("attempts", used.attempts), ("succeeded", used.succeeded), ("without_usage", used.silent)] {
            out.insert(name.into(), value.into());
        }
        out.insert("seconds".into(), one_decimal(used.seconds).into());
        for (at, field) in USAGE.iter().enumerate() {
            let known = reported == 0 || used.unknown[at] != reported;
            out.insert((*field).into(), if known { used.totals[at].into() } else { Value::Null });
        }
        let mut fields: Vec<(&str, i64)> = USAGE.into_iter().zip(used.unknown).filter(|field| field.1 > 0).collect();
        fields.sort_unstable();
        out.insert("unknown_fields".into(), fields.iter().map(|field| field.0).collect());
        out.insert("partial_fields".into(), fields.iter().filter(|field| field.1 < reported).map(|field| field.0).collect());
        Value::from(out)
    };
    Some(Map::from_iter(all.into_iter().map(|(name, used)| (name, show(used)))).into())
}
