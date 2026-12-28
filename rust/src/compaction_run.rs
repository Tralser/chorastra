//! Execution path for `POST /api/compaction` (`action == "generate"`).
//!
//! Safety invariant: once a Rust-issued ticket is consumed, this module NEVER returns `None` (so the
//! request is never forwarded to Python after consumption, preventing any double-send).

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::clock::now;
use crate::compaction::{self, CompactionState, TicketLookup};
use crate::db::Cell;
use crate::json::is_set;
use crate::plans::{self, Provider};
use crate::send::antigravity;
use crate::send::client::{Client, Content};
use crate::send::guard::{Around, has_room};
use crate::send::history::{Budget, active_draft, read_draft, told};
use crate::send::process::{ancestors, attempt_around};
use crate::send::quota::{self, Access};
use crate::send::route::short;
use crate::send::run::{self, Attempt, Task};
use crate::send::store::{self, NewAttempt, NewTask};
use crate::server::http::Response;
use crate::session::Session;
use crate::text::length;

const MOST_BURST: f64 = 40.0;
const MAX_TIMEOUT_S: f64 = 180.0;

/// Redeem a single-use preview ticket and run one compaction attempt without retries or fallback.
/// Returns `None` ONLY when `ticket` was never issued by Rust (so Python can redeem its own tickets).
pub fn generate(
    state: &CompactionState,
    session: &Session,
    home: &Path,
    project: &str,
    chat: &str,
    ticket: Option<&str>,
) -> Option<Response> {
    let texts = session.texts;
    let stale = || Response::error(400, texts.get("compact_stale"));
    let Some(ticket) = ticket else { return Some(stale()) };
    let approval = match state.take_ticket(ticket) {
        TicketLookup::Unknown => return None,
        TicketLookup::Expired | TicketLookup::Spent => return Some(stale()),
        TicketLookup::Valid(entry) => entry,
    };
    // Ticket is consumed: from here on we NEVER return `None`.
    Some(run_consumed(state, session, home, project, chat, &approval))
}

fn run_consumed(
    state: &CompactionState,
    session: &Session,
    home: &Path,
    project: &str,
    chat: &str,
    approval: &compaction::TicketEntry,
) -> Response {
    let texts = session.texts;
    let stale = || Response::error(400, texts.get("compact_stale"));
    if approval.project != project || approval.session != chat {
        return stale();
    }
    let Ok(_running) = state.running.try_lock() else {
        return Response::error(400, texts.get("compact_busy"));
    };
    let unexpected = |detail: &str| Response::error(500, &texts.with("err_unexpected", &[("detail", detail)]));
    let Some(turns) = told(session, project, chat) else { return unexpected("db") };
    let Some(current) = active_draft(&session.db, project, chat, &turns) else { return unexpected("db") };
    let Some(providers) = plans::providers(session, home) else { return stale() };
    let Some(provider) = providers.iter().find(|p| p.name == approval.provider) else { return stale() };
    let Some(local_ready) = state.readiness_map(session, home, &providers) else { return stale() };
    if compaction::eligible(session, provider, &turns, &local_ready, now()) != Some(true) {
        return stale();
    }
    let Some(budget) = Budget::exact(&approval.budget) else { return stale() };
    let Some(Some(prepared)) = compaction::prepare(session, project, chat, &turns, budget, provider, current.as_ref()) else {
        return stale();
    };
    if prepared.snapshot != approval.snapshot {
        return stale();
    }
    let Some((_, cost_total, cost_prompt)) = compaction::estimate_cost(&session.db, provider, length(&prepared.prompt)) else {
        return stale();
    };
    if cost_total != approval.cost_total || cost_prompt != approval.cost_prompt {
        return stale();
    }

    let around = match check_nesting(session) {
        Ok(around) => around,
        Err(why) => return Response::error(400, &why),
    };
    let Some(client) = Client::new(provider.clone(), session) else { return stale() };
    let Some((model, _)) = client.choose_model(session, "compaction", None, None) else {
        return Response::error(400, texts.get("compact_failed"));
    };
    let est_tokens = (cost_total.unwrap_or(cost_prompt) + prepared.target / 4).max(0) as usize;
    if let Err(why) = pre_send_checks(session, &client, &around, est_tokens) {
        return Response::error(400, &why);
    }
    let content = Content { text: &prepared.prompt, images: &[] };
    let Some(call) = client.call(session, &content, model.as_deref(), None) else {
        return Response::error(400, texts.get("compact_failed"));
    };

    let meta = json!({"compaction": prepared.snapshot});
    let new_attempt = NewAttempt { provider: &provider.name, model: model.as_deref(), simulated: client.is_simulated() };
    let new_task = NewTask {
        kind: "compaction",
        objective: texts.get("compact_title"),
        parent: None,
        attempts: &[new_attempt],
        prompt: &prepared.prompt,
        meta: &meta,
    };
    let (tid, ids) = match store::create(&session.db, &new_task) {
        Ok(created) => created,
        Err(error) => return unexpected(&error.to_string()),
    };
    let timeout_s = session.settings.get("timeout_s").and_then(Value::as_f64).unwrap_or(600.0).clamp(0.001, MAX_TIMEOUT_S);
    let patience = Duration::from_secs_f64(timeout_s);
    let task = Task { id: &tid, home, prompt: &prepared.prompt, patience, texts };
    let running_attempt = [Attempt { id: &ids[0], client: &client, call }];
    run::all(&task, &running_attempt);

    let draft = match read_draft(&session.db, &tid) {
        Some(Some(draft)) => draft,
        _ => return Response::error(400, texts.get("compact_failed")),
    };
    match compaction::draft_view(&session.db, project, chat, &turns, &draft, current.as_ref()) {
        Some(view) => Response::json(200, &view),
        None => Response::error(400, texts.get("compact_failed")),
    }
}

/// Nesting check matching `chorastra.guard.check_nesting` with exact error messages.
fn check_nesting(session: &Session) -> Result<Around, String> {
    let texts = session.texts;
    if let Some(around) = Around::look(&session.db) {
        return Ok(around);
    }
    for name in ["CHORASTRA_DEPTH", "ORQ_DEPTH"] {
        if std::env::var_os(name).is_some_and(|depth| !depth.is_empty() && depth != "0") {
            let attempt = std::env::var("CHORASTRA_ATTEMPT").unwrap_or_else(|_| "?".into());
            return Err(texts.with("err_nested_attempt", &[("attempt", &attempt)]));
        }
    }
    if let Ok(Some(pid)) = attempt_around() {
        return Err(texts.with("err_nested_job", &[("pid", &pid.to_string())]));
    }
    if let (Ok(chain), Ok(rows)) =
        (ancestors(), session.db.query("SELECT id, pid FROM attempts WHERE status IN ('running','starting') AND pid IS NOT NULL", &[]))
    {
        for row in rows {
            if chain.iter().any(|proc| i64::from(proc.id) == row[1].int()) {
                return Err(texts.with("err_nested_inside", &[("attempt", row[0].text())]));
            }
        }
    }
    Err(texts.with("err_nested_attempt", &[("attempt", "?")]))
}

/// Commercial pre-send checks matching `chorastra.cli_common.pre_send_checks` with exact error messages.
fn pre_send_checks(session: &Session, client: &Client, around: &Around, est_tokens: usize) -> Result<(), String> {
    let provider = &client.provider;
    if !provider.commercial || client.is_simulated() {
        return Ok(());
    }
    let texts = session.texts;
    let Some(program) = provider.client else { return Ok(()) };
    if !plans::installed(program) {
        let url = match program {
            "claude" => "https://code.claude.com/docs/en/setup",
            "agy" => "https://antigravity.google/docs/install/",
            _ => "https://ollama.com",
        };
        return Err(texts.with("cli_err_client_missing", &[("provider", &provider.name), ("url", url)]));
    }
    if around.is_inside(program) {
        return Err(texts.with("err_self_call", &[("name", &provider.name)]));
    }
    if quota::access(program) == Access::SignedOut {
        let label = match provider.name.as_str() {
            "claude" => "Claude",
            "agy" => "Gemini",
            "agy-claude" => "Agy Claude",
            other => other,
        };
        let cmd = match program {
            "claude" => "claude auth login",
            "agy" => "agy login",
            _ => "codex login",
        };
        return Err(texts.with("cli_hint_auth", &[("provider", label), ("cmd", cmd)]));
    }
    check_spend(session, provider, est_tokens)?;
    match program {
        "claude" => {
            let _ = quota::refresh(session, provider);
        }
        "agy" if antigravity::check(session).is_none() => {
            return Err(texts.with("cli_err_agy_check_failed", &[("error", "agy usage")]));
        }
        _ => {}
    }
    account_guard(session, provider)?;
    reserve_guard(session, provider)?;
    // The checks above find the words for a refusal. What could not be read is a refusal too, as for any other call.
    let is_sure =
        has_room(session, provider, 1, est_tokens) == Some(true) && quota::is_above_reserve(session, provider, false) == Some(true);
    if is_sure { Ok(()) } else { Err(texts.with("err_unexpected", &[("detail", texts.get("cli_quota_word"))])) }
}

fn check_spend(session: &Session, provider: &Provider, est_tokens: usize) -> Result<(), String> {
    let texts = session.texts;
    let at = now();
    let window = session.settings.get("burst_window_s").and_then(Value::as_f64).unwrap_or(600.0);
    let limit = session.settings.get("burst_max_commercial").and_then(Value::as_f64).unwrap_or(15.0).min(MOST_BURST);
    let sql = "SELECT count(*) FROM attempts a JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND \
               a.provider IN ('codex','agy','agy-claude','claude') AND COALESCE(a.started_at, t.created_at)>?";
    let used = session.db.query(sql, &[Cell::Real(at - window)]).ok().and_then(|r| r.first().map(|row| row[0].int())).unwrap_or(0);
    if (used as f64) + 1.0 > limit {
        let mins = (window as i64 / 60).to_string();
        return Err(texts.with(
            "err_burst",
            &[("used", &used.to_string()), ("minutes", &mins), ("planned", "1"), ("limit", &(limit as i64).to_string())],
        ));
    }
    let budget = session
        .settings
        .get("daily_input_budget")
        .and_then(Value::as_object)
        .and_then(|map| map.get(&provider.name))
        .filter(|val| is_set(Some(val)))
        .and_then(Value::as_f64);
    if let Some(budget) = budget {
        let sql = "SELECT COALESCE(sum(COALESCE(json_extract(usage,'$.input_total'), prompt_chars/4)),0) FROM attempts \
                   WHERE provider=? AND simulated=0 AND COALESCE(started_at, ?)>?";
        let cells = [provider.name.as_str().into(), Cell::Real(at), Cell::Real(at - 86_400.0)];
        let spent = session.db.query(sql, &cells).ok().and_then(|r| r.first()?.first()?.number()).unwrap_or(0.0);
        if spent + est_tokens as f64 > budget {
            let (u_s, e_s, b_s) = (texts.number(spent as i64), texts.number(est_tokens as i64), texts.number(budget as i64));
            return Err(
                texts.with("err_daily_budget", &[("name", &provider.name), ("used:,", &u_s), ("estimate:,", &e_s), ("budget:,", &b_s)])
            );
        }
    }
    Ok(())
}

fn account_guard(session: &Session, provider: &Provider) -> Result<(), String> {
    let sql = "SELECT confirmed, source FROM accounts WHERE provider=? ORDER BY id DESC LIMIT 1";
    let Ok(rows) = session.db.query(sql, &[provider.account.as_str().into()]) else { return Ok(()) };
    if let Some(row) = rows.first()
        && row[0].int() == 0
    {
        return Err(session.texts.with("router_err_account_unconfirmed", &[("provider", &provider.name), ("source", row[1].text())]));
    }
    Ok(())
}

fn reserve_guard(session: &Session, provider: &Provider) -> Result<(), String> {
    let Ok(Some(since)) = plans::account(&session.db, &provider.account).ok_or(()).map(|acc| Some(acc.map_or(0.0, |(.., s)| s))) else {
        return Ok(());
    };
    let Some(plan) = plans::plan(&session.db, provider, since, now()) else { return Ok(()) };
    let reserve = session.reserve().unwrap_or(5.0);
    if let Some(rem) = plan.remaining.filter(|&rem| rem <= reserve) {
        let window = plan.window.as_str().unwrap_or_else(|| session.texts.get("cli_quota_word"));
        return Err(session
            .texts
            .with("cli_err_reserve_guard", &[("provider", &provider.name), ("remaining", &short(rem)), ("window", window)]));
    }
    Ok(())
}
