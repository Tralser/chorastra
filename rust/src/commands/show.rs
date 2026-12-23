//! One task with every answer it got.

use serde_json::{Map, Value};

use super::{Session, model_name};
use crate::db::Cell;
use crate::json::{from_cell, is_set, pretty};
use crate::markdown;
use crate::term::{Icon, NAME_WIDTH, Row, Theme, Tone};
use crate::text::{is_space, lines};

pub fn show(id: &str, session: &Session, theme: &Theme) -> Option<String> {
    let texts = &session.texts;
    let task = session.db.query("SELECT status, objective FROM tasks WHERE id=?", &[id.into()]).ok()?.pop()?;
    let attempts = session
        .db
        .query(
            "SELECT provider, status, simulated, duration_s, model, native_id, usage, output, error_class, error \
             FROM attempts WHERE task_id=? ORDER BY rowid",
            &[id.into()],
        )
        .ok()?;
    let mut out = vec![theme.header(id, &session.status(task[0].text())), String::new()];
    out.extend(theme.wrap(task[1].text(), 2, Tone::Cream));
    let dot = format!(" {} ", theme.separator());
    let mut succeeded = 0;
    for attempt in &attempts {
        let [provider, status, simulated, duration, model, native, usage, output, class, error] = &attempt[..] else { return None };
        let (provider, status, output) = (provider.text(), status.text(), output.text());
        let (mut icon, tone) = theme.status(status);
        if status == "succeeded" {
            succeeded += 1;
            if matches!(provider, "codex" | "claude" | "agy" | "agy-claude") {
                icon = theme.icon(Icon::Paid);
            }
        }
        out.push(String::new());
        let mut about = vec![session.status(status)];
        about.extend(duration.number().map(|seconds| format!("{seconds:.1} s")));
        about.extend((!model.text().is_empty()).then(|| model.text().to_owned()));
        about.extend((!native.text().is_empty()).then(|| texts.with("cli_show_native_id", &[("native_id", native.text())])));
        let name = format!("{}{}", model_name(provider), if simulated.int() != 0 { texts.get("cli_simulated_tag") } else { "" });
        out.extend(theme.row(&icon, &name, &about.join(&dot), &Row { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: tone }));
        out.extend(theme.wrap(&used(usage.text(), session, &dot)?, 4, Tone::Muted));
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
        }
    }
    if !attempts.is_empty() {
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

/// Everything stored about a task, as JSON.
pub fn json(id: &str, session: &Session) -> Option<String> {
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
    Some(pretty(&Value::Object(Map::from_iter([("task".to_owned(), task), ("attempts".to_owned(), Value::Array(attempts))]))))
}

/// The tokens an answer used, in one line. Nothing when they are not written as the engine writes them.
fn used(usage: &str, session: &Session, dot: &str) -> Option<String> {
    let usage: Map<String, Value> = if usage.is_empty() { Map::new() } else { serde_json::from_str(usage).ok()? };
    let tokens = |key: &str| match usage.get(key) {
        None | Some(Value::Null) => Some(None),
        Some(value) => value.as_i64().map(|n| Some((n, thousands(n)))),
    };
    let text = |key: &str, field: &str, value: &str| session.texts.with(key, &[(field, value)]);
    let mut parts = Vec::new();
    let cached = tokens("input_cached")?.filter(|&(n, _)| n != 0);
    if let Some((_, total)) = tokens("input_total")? {
        let cached = cached.map(|(_, n)| format!(" ({})", text("cli_show_usage_cached", "cached", &n)));
        parts.push(text("cli_show_usage_in", "total", &total) + &cached.unwrap_or_default());
    }
    if let Some((_, output)) = tokens("output")? {
        parts.push(text("cli_show_usage_out", "output", &output));
    }
    if let Some((_, reasoning)) = tokens("reasoning")?.filter(|&(n, _)| n != 0) {
        parts.push(text("cli_show_usage_reasoning", "reasoning", &reasoning));
    }
    let models = usage.get("models_used");
    if is_set(models) {
        parts.push(match models? {
            Value::String(model) => model.clone(),
            Value::Array(models) => models.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?.join(", "),
            _ => return None,
        });
    }
    Some(parts.join(dot))
}

fn thousands(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::from(if value < 0 { "-" } else { "" });
    for (n, digit) in digits.chars().enumerate() {
        if n > 0 && (digits.len() - n).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// What the user can do about a failure, for the usual ones.
fn hint(task: &str, provider: &str, class: &str, error: &str, session: &Session) -> Option<String> {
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
            let models = session.settings.get("local_models").and_then(Value::as_array);
            let is = |model: &Value, key: &str, text: &str| model.get(key).and_then(Value::as_str) == Some(text);
            let ollama = models.is_some_and(|all| all.iter().any(|model| is(model, "name", provider) && is(model, "style", "ollama")));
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
fn without_proposals(answer: &str) -> String {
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
    fn thousands_are_separated() {
        assert_eq!([0, 999, 1000, -1234567].map(thousands), ["0", "999", "1,000", "-1,234,567"]);
    }
}
