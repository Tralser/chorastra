//! One task with every answer it got.

use std::process::ExitCode;

use serde_json::{Map, Value, json};

use super::given::Given;
use super::{Session, model_name, print};
use crate::connections;
use crate::db::Cell;
use crate::json::{from_cell, is_set, object, pretty};
use crate::markdown;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::seal;
use crate::term::{Icon, NAME_WIDTH, Row, Theme, Tone};
use crate::text::{is_space, lines, thousands};

pub fn run(words: &[&str], home: &std::path::Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 1..=1, &[("--json", "json", false)]).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let id = given.places[0];
    if session.db.query("SELECT 1 FROM tasks WHERE id=?", &[id.into()]).or_unexpected()?.is_empty() {
        return Err(Stop::refuse(session.texts, "cli_err_task_not_found", &[("task", id)]));
    }
    if given.has("json") { json(id, &session).or_unexpected() } else { show(id, &session, &Theme::for_stdout(plain)).or_unexpected() }
}

pub fn show(id: &str, session: &Session, theme: &Theme) -> Option<String> {
    render_task(id, session, theme, false)
}

/// Compact task view for the interactive console: omits header, prompt echo, native id, and totals.
pub fn show_compact(id: &str, session: &Session, theme: &Theme) -> Option<String> {
    render_task(id, session, theme, true)
}

fn render_task(id: &str, session: &Session, theme: &Theme, compact: bool) -> Option<String> {
    let texts = &session.texts;
    let task = session.db.query("SELECT status, objective, meta FROM tasks WHERE id=?", &[id.into()]).ok()?.pop()?;
    let attempts = session
        .db
        .query(
            "SELECT provider, status, simulated, duration_s, model, native_id, usage, output, error_class, error, id \
             FROM attempts WHERE task_id=? ORDER BY rowid",
            &[id.into()],
        )
        .ok()?;
    let mut out = if compact { Vec::new() } else { vec![theme.header(id, &session.status(task[0].text())), String::new()] };
    if !compact {
        out.extend(theme.wrap(task[1].text(), 2, Tone::Cream));
    }
    let dot = format!(" {} ", theme.separator());
    let mut succeeded = 0;
    let mut meta = object(&task[2]).unwrap_or_default();
    let mut of = |name: &str| meta.remove(name).unwrap_or_default();
    let (seals, calls, taken) = (of("seal"), of("connection_calls"), of("connections"));
    for attempt in &attempts {
        let [provider, status, simulated, duration, model, native, usage, output, class, error, own] = &attempt[..] else { return None };
        let (provider, status, output) = (provider.text(), status.text(), output.text());
        let (mut icon, tone) = theme.status(status);
        if status == "succeeded" {
            succeeded += 1;
            if matches!(provider, "codex" | "claude" | "agy" | "agy-claude") {
                icon = theme.icon(Icon::Paid);
            }
        }
        out.push(String::new());
        let mut about = if compact && status == "succeeded" { Vec::new() } else { vec![session.status(status)] };
        about.extend(duration.number().map(|seconds| format!("{seconds:.1} s")));
        about.extend((!model.text().is_empty()).then(|| model.text().to_owned()));
        if !compact {
            about.extend((!native.text().is_empty()).then(|| texts.with("cli_show_native_id", &[("native_id", native.text())])));
        }
        let name = format!("{}{}", model_name(provider), if simulated.int() != 0 { texts.get("cli_simulated_tag") } else { "" });
        out.extend(theme.row(&icon, &name, &about.join(&dot), &Row { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: tone }));
        let usage_line = used(usage.text(), session, &dot)?;
        if !usage_line.is_empty() {
            out.extend(theme.wrap(&usage_line, 4, Tone::Muted));
        }
        let calls = calls[own.text()].as_array().map(Vec::as_slice).unwrap_or_default();
        for used in connections::told(calls, &taken, texts) {
            out.extend(theme.wrap(&used, 4, Tone::Brass));
        }
        if output.is_empty() {
            match hint(id, provider, class.text(), error.text(), session) {
                Some(hint) => out.extend(theme.wrap(&hint, 4, Tone::Warn)),
                None => {
                    let class = if *class == Cell::Null { "None" } else { class.text() };
                    out.extend(theme.wrap(format!("[{class}] {}", error.text()).trim_matches(is_space), 4, Tone::Error));
                }
            }
            continue;
        }
        let answer = without_proposals(output);
        if !answer.is_empty() {
            out.extend([String::new(), markdown::render(theme, &answer)]);
            out.extend(sealed(&seals[own.text()], texts, theme));
        }
    }
    if !compact && !attempts.is_empty() {
        out.push(String::new());
        let tone = match succeeded {
            0 => Tone::Error,
            _ if succeeded == attempts.len() => Tone::Cyan,
            _ => Tone::Warn,
        };
        let fields = [("succeeded", succeeded.to_string()), ("total", attempts.len().to_string())];
        out.extend(theme.summary(&texts.with("cli_show_summary", &fields.each_ref().map(|(name, value)| (*name, value.as_str()))), tone));
    }
    Some(out.join("\n"))
}

/// What was looked at in an answer: what is wrong, and how much is right.
fn sealed(seal: &Value, texts: &'static Texts, theme: &Theme) -> Vec<String> {
    let (right, all) = seal::count(seal);
    if all == 0 {
        return Vec::new();
    }
    let mut out = vec![String::new()];
    for (key, fields) in seal.as_array().into_iter().flatten().filter_map(seal::wrong) {
        out.extend(theme.wrap(&format!("{} {}", theme.icon(Icon::Warn), texts.with(key, &fields)), 2, Tone::Warn));
    }
    if right > 0 {
        out.extend(theme.wrap(&texts.count("seal_right", right as i64), 2, Tone::Muted));
    }
    out
}

/// Print a task.
pub fn print_task(id: &str, session: &Session, theme: &Theme) -> ExitCode {
    match show(id, session, theme) {
        Some(text) => print(&text),
        None => ExitCode::from(1),
    }
}

/// Print a compact task for the interactive console.
pub fn print_task_compact(id: &str, session: &Session, theme: &Theme) -> ExitCode {
    match show_compact(id, session, theme) {
        Some(text) => print(&text),
        None => ExitCode::from(1),
    }
}

/// Everything stored about a task, as JSON.
pub fn json(id: &str, session: &Session) -> Option<String> {
    let (task, attempts) = records(id, session)?;
    Some(pretty(&json!({"task": task, "attempts": attempts})))
}

/// A task and its attempts with all their fields.
pub fn records(id: &str, session: &Session) -> Option<(Value, Value)> {
    let records = |table: &str, filter: &str| -> Option<Vec<Value>> {
        let names = session.db.columns(table);
        let rows = session.db.query(&format!("SELECT * FROM {table} WHERE {filter}"), &[id.into()]).ok()?;
        rows.iter()
            .map(|row| names.iter().zip(row).map(|(name, cell)| Some((name.clone(), from_cell(cell)?))).collect::<Option<Map<_, _>>>())
            .map(|record| record.map(Value::Object))
            .collect()
    };
    let task = records("tasks", "id=?")?.pop()?;
    let attempts = records("attempts", "task_id=? ORDER BY rowid")?;
    Some((task, attempts.into()))
}

/// Format a JSON numeric/boolean usage counter like Python `f"{value:,}"`.
fn format_usage_num(value: &Value) -> Option<String> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Some(thousands(i));
            }
            let f = n.as_f64().filter(|f| f.is_finite())?;
            let raw = crate::json::float(f);
            if raw.contains(['e', 'E']) {
                return Some(raw);
            }
            let (int_part, frac_part) = raw.split_once('.').unwrap_or((&raw, ""));
            let neg = int_part.starts_with('-');
            let digits = int_part.strip_prefix('-').unwrap_or(int_part);
            let grouped = digits.parse::<i64>().map(thousands).unwrap_or_else(|_| digits.to_owned());
            let prefix = if neg && !grouped.starts_with('-') { "-" } else { "" };
            Some(if frac_part.is_empty() { format!("{prefix}{grouped}") } else { format!("{prefix}{grouped}.{frac_part}") })
        }
        Value::Bool(b) => Some(if *b { "1" } else { "0" }.to_owned()),
        _ => None,
    }
}

/// Format a non-string JSON value similarly to Python `str(value)` for `models_used`.
fn py_str_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Value::Null => "None".to_owned(),
        Value::Number(n) => n.as_i64().map(|v| v.to_string()).unwrap_or_else(|| n.to_string()),
        other => other.to_string(),
    }
}

/// The tokens an answer used, in one line, matching `cli_tasks._format_usage_line`.
pub fn used(usage: &str, session: &Session, dot: &str) -> Option<String> {
    if usage.is_empty() {
        return Some(String::new());
    }
    let parsed: Value = serde_json::from_str(usage).ok()?;
    if !is_set(Some(&parsed)) {
        return Some(String::new());
    }
    let Value::Object(usage) = parsed else {
        return None;
    };
    let text = |key: &str, field: &str, value: &str| session.texts.with(key, &[(field, value)]);
    let mut parts = Vec::new();
    if let Some(total_val) = usage.get("input_total").filter(|v| !v.is_null()) {
        let total = format_usage_num(total_val)?;
        let cached = match usage.get("input_cached").filter(|v| is_set(Some(*v))) {
            Some(v) => format!(" ({})", text("cli_show_usage_cached", "cached", &format_usage_num(v)?)),
            None => String::new(),
        };
        parts.push(text("cli_show_usage_in", "total", &total) + &cached);
    }
    if let Some(output_val) = usage.get("output").filter(|v| !v.is_null()) {
        let output = format_usage_num(output_val)?;
        parts.push(text("cli_show_usage_out", "output", &output));
    }
    if let Some(reasoning_val) = usage.get("reasoning").filter(|v| is_set(Some(*v))) {
        let reasoning = format_usage_num(reasoning_val)?;
        parts.push(text("cli_show_usage_reasoning", "reasoning", &reasoning));
    }
    if let Some(models) = usage.get("models_used").filter(|v| is_set(Some(*v))) {
        parts.push(match models {
            Value::String(model) => model.clone(),
            Value::Array(items) => items.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?.join(", "),
            other => py_str_value(other),
        });
    }
    Some(parts.join(dot))
}

/// What the user can do about a failure, for the usual ones.
pub fn hint(task: &str, provider: &str, class: &str, error: &str, session: &Session) -> Option<String> {
    let texts = &session.texts;
    let paid = matches!(provider, "claude" | "codex" | "agy" | "agy-claude");
    let name = ("provider", model_name(provider));
    match class {
        "auth" => {
            let other = format!("{provider} login");
            let command = match provider {
                "codex" => "codex login",
                "claude" => "claude auth login",
                "agy" | "agy-claude" => "agy login",
                _ => &other,
            };
            return Some(texts.with("cli_hint_auth", &[("cmd", command), name]));
        }
        "no_plan" => return Some(texts.with("cli_hint_no_plan", &[name])),
        "rate_limited" => return Some(texts.with("cli_hint_rate_limited", &[("task", task)])),
        "unavailable" if !paid => {
            let models = crate::config::local_models_of(&session.settings);
            let is = |model: &Value, key: &str, text: &str| model.get(key).and_then(Value::as_str) == Some(text);
            let ollama = models.iter().any(|model| is(model, "name", provider) && is(model, "style", "ollama"));
            let key = if provider == "ollama" || ollama { "cli_hint_ollama" } else { "cli_hint_unavailable" };
            return Some(texts.get(key).to_owned());
        }
        _ => {}
    }
    let error = error.to_lowercase();
    ["enotfound", "getaddrinfo", "nameresolutionerror", "eai_again", "network error", "connection refused"]
        .iter()
        .any(|sign| error.contains(sign))
        .then(|| texts.get("cli_hint_network").to_owned())
}

/// The answer without the lines where a model proposes something to remember, which are shown elsewhere.
pub fn without_proposals(answer: &str) -> String {
    let (mut in_code, mut kept, mut blank) = (false, Vec::new(), 0);
    for line in lines(answer) {
        let start = line.trim_start_matches(is_space);
        if start.starts_with("```") || start.starts_with("~~~") {
            in_code = !in_code;
        } else if !in_code && is_proposal(start) {
            continue;
        }
        blank = if line.is_empty() { blank + 1 } else { 0 };
        if blank < 2 {
            kept.push(line);
        }
    }
    kept.join("\n").trim_matches(is_space).to_owned()
}

fn is_proposal(line: &str) -> bool {
    let item = line.strip_prefix(['-', '*', '•']).filter(|rest| rest.starts_with(is_space));
    let line = item.map_or(line, |rest| rest.trim_start_matches(is_space));
    let line = ["**", "*", "__", "_"].iter().find_map(|mark| line.strip_prefix(mark)).unwrap_or(line);
    line.strip_prefix("MEMORIA").is_some_and(|rest| rest.trim_start_matches(is_space).starts_with('('))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_are_hidden_outside_code() {
        assert_eq!(without_proposals("a\n\n- **MEMORIA (rule): x**\n\nb"), "a\n\nb");
        assert_eq!(without_proposals("```\nMEMORIA(x)\n```"), "```\nMEMORIA(x)\n```");
        assert!(!is_proposal("MEMORIA es una palabra") && !is_proposal("memoria(x)"));
    }

    #[test]
    fn usage_formats_floats_falsy_json_and_orphan_cached() {
        let session = Session {
            db: crate::db::Db::open(std::path::Path::new(":memory:"), 1000).unwrap(),
            settings: Map::new(),
            texts: crate::messages::Texts::of("en"),
        };
        for empty in ["", "null", "[]", "0", "false", "{}"] {
            assert_eq!(used(empty, &session, " · ").as_deref(), Some(""), "empty={empty}");
        }
        assert_eq!(
            used(r#"{"input_total": 1234.5, "input_cached": 100.0, "output": 50.0, "reasoning": 0.0, "models_used": 42}"#, &session, " · ")
                .as_deref(),
            Some("in 1,234.5 (cached 100.0) · out 50.0 · 42")
        );
        // `input_cached` without `input_total` is ignored without failing even if non-numeric.
        assert_eq!(used(r#"{"input_cached": "bad", "output": 10}"#, &session, " · ").as_deref(), Some("out 10"));
    }
}
