//! The use and the quality of the last days, as the window draws them.

use crate::clock;
use crate::commands;
use crate::json::is_set;
use crate::plans;
use crate::session::Session;
use crate::text;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::path::Path;

struct ProviderRow {
    name: String,
    commercial: bool,
    attempts: i64,
    input_total: i64,
    output: i64,
    reasoning: i64,
    total_tokens: i64,
}

/// Only the two periods that the window offers.
pub fn metrics(session: &Session, home: &Path, raw_days: &str) -> super::ApiAnswer<Value> {
    let days: i64 = if raw_days.is_empty() { 7 } else { super::py_int(raw_days)? };
    if !matches!(days, 7 | 30) {
        return Err(super::ApiErr::bad(session.texts, "err_days_choice", &[]));
    }
    let since = clock::now() - days as f64 * 86_400.0;
    let Value::Object(mut report) = commands::report::build(session, json!(days as f64)).ok_or(super::ApiErr::Defer)? else {
        return Err(super::ApiErr::Defer);
    };
    let providers = plans::providers_checked(session, home).map_err(super::ApiErr::from_stop)?;
    let commercial: BTreeSet<&str> =
        providers.iter().filter(|provider| provider.commercial).map(|provider| provider.name.as_str()).collect();
    let (provider_rows, balance) = provider_summary(&mut report, &commercial).ok_or(super::ApiErr::Defer)?;
    let modes = mode_rows(session, since).ok_or(super::ApiErr::Defer)?;
    let fixed_costs = fixed_cost_rows(session, &commercial).ok_or(super::ApiErr::Defer)?;
    let real_tasks = integer(report.get("tareas_reales")).ok_or(super::ApiErr::Defer)?;
    let accepted = integer(report.get("aceptadas")).ok_or(super::ApiErr::Defer)?;
    let rejected = integer(report.get("rechazadas")).ok_or(super::ApiErr::Defer)?;
    let unreviewed = integer(report.get("completadas_sin_revisar")).ok_or(super::ApiErr::Defer)?;
    let judged = accepted + rejected;
    let commercial_input_total = integer(report.get("entrada_comercial_total")).ok_or(super::ApiErr::Defer)?;
    let commercial_input_per_accepted = report.remove("entrada_comercial_por_aceptada").unwrap_or(Value::Null);
    let accepted_per_hundred_thousand = report.remove("aceptadas_por_100k").unwrap_or(Value::Null);
    let context_savings = match report.remove("ahorro_contexto") {
        Some(savings) if is_set(Some(&savings)) => savings,
        _ => json!({
            "tasks": 0,
            "full_chars": 0,
            "sent_chars": 0,
            "saved_chars": 0,
            "saved_tokens_est": 0,
        }),
    };
    Ok(json!({
        "days": days,
        "quality": {
            "real_tasks": real_tasks,
            "accepted": accepted,
            "rejected": rejected,
            "unreviewed": unreviewed,
            "judged": judged,
            "accept_rate_pct": share(accepted, judged),
            "commercial_in_total": commercial_input_total,
            "commercial_in_per_accepted": commercial_input_per_accepted,
            "accepted_per_100k": accepted_per_hundred_thousand,
        },
        "context_savings": context_savings,
        "balance": balance,
        "providers": provider_rows,
        "modes": modes,
        "fixed_costs": fixed_costs,
    }))
}

fn provider_summary(report: &mut Map<String, Value>, commercial: &BTreeSet<&str>) -> Option<(Vec<Value>, Value)> {
    let entries = match report.remove("uso") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(entries)) => entries,
        Some(_) => return None,
    };
    let mut rows = Vec::new();
    let mut local_calls = 0;
    let mut paid_calls = 0;
    let mut local_tokens = 0;
    let mut paid_tokens = 0;
    for (name, usage) in entries {
        let Value::Object(fields) = usage else {
            return None;
        };
        let paid = commercial.contains(name.as_str());
        let attempts = integer(fields.get("attempts"))?;
        let input_total = integer(fields.get("input_total"))?;
        let output = integer(fields.get("output"))?;
        let reasoning = integer(fields.get("reasoning"))?;
        let total_tokens = input_total + output;
        if paid {
            paid_calls += attempts;
            paid_tokens += total_tokens;
        } else {
            local_calls += attempts;
            local_tokens += total_tokens;
        }
        rows.push(ProviderRow { name, commercial: paid, attempts, input_total, output, reasoning, total_tokens });
    }
    rows.sort_by(|left, right| {
        right.total_tokens.cmp(&left.total_tokens).then_with(|| right.attempts.cmp(&left.attempts)).then_with(|| left.name.cmp(&right.name))
    });
    let providers = rows
        .into_iter()
        .map(|row| {
            json!({
                "name": row.name,
                "commercial": row.commercial,
                "attempts": row.attempts,
                "input_total": row.input_total,
                "output": row.output,
                "reasoning": row.reasoning,
                "total_tokens": row.total_tokens,
            })
        })
        .collect();
    let balance = json!({
        "local_calls": local_calls,
        "paid_calls": paid_calls,
        "local_tokens": local_tokens,
        "paid_tokens": paid_tokens,
        "local_share_pct": share(local_calls, local_calls + paid_calls),
    });
    Some((providers, balance))
}

fn mode_rows(session: &Session, since: f64) -> Option<Vec<Value>> {
    let calls = commands::usage::calls(&session.db, Some(since))?;
    let mut modes = Vec::new();
    for row in commands::usage::by_mode(&calls) {
        let Value::Object(mut fields) = row else {
            return None;
        };
        let mode = fields.remove("mode")?;
        let label = commands::usage::mode_name(mode.as_str()?, session.texts).to_owned();
        modes.push(json!({
            "mode": mode,
            "mode_label": label,
            "provider": fields.remove("provider")?,
            "n": fields.remove("n")?,
            "input_median": fields.remove("input_median")?,
            "input_sum": fields.remove("input_sum")?,
            "output_sum": fields.remove("output_sum")?,
            "cached_sum": fields.remove("cached_sum")?,
            "reasoning_sum": fields.remove("reasoning_sum")?,
        }));
    }
    Some(modes)
}

fn fixed_cost_rows(session: &Session, commercial: &BTreeSet<&str>) -> Option<Vec<Value>> {
    let mut fixed_costs = Vec::new();
    for &name in commercial {
        let cost = plans::fixed_cost(&session.db, name)?;
        if !is_set(Some(&cost)) {
            continue;
        }
        let Value::Object(mut fields) = cost else {
            return None;
        };
        fixed_costs.push(json!({
            "provider": name,
            "tokens": fields.remove("tokens")?,
            "n": fields.remove("n")?,
            "regime": fields.remove("regime").unwrap_or(Value::Null),
        }));
    }
    Some(fixed_costs)
}

fn integer(value: Option<&Value>) -> Option<i64> {
    match value {
        None | Some(Value::Null) => Some(0),
        Some(Value::Bool(flag)) => Some(i64::from(*flag)),
        Some(Value::Number(number)) => {
            number.as_i64().or_else(|| number.as_f64().filter(|float| float.is_finite()).map(|float| float as i64))
        }
        Some(_) => None,
    }
}

fn share(part: i64, total: i64) -> Option<i64> {
    (total != 0).then(|| text::decimals(100.0 * part as f64 / total as f64, 0) as i64)
}
