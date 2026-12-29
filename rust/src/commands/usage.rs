//! What each model and each kind of work has used, as the clients reported it.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde_json::{Map, Value, json};

use super::given::Given;
use super::{Session, reported};
use crate::clock::now;
use crate::db::{Cell, Db};
use crate::json::{is_set, object, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, Defer};
use crate::plans::{self, round};
use crate::term::{Icon, NAME_WIDTH, Row, Theme, Tone};
use crate::text::{is_space, median, parse_py_float, thousands};

const DAY: f64 = 86_400.0;

pub struct UsageArgs {
    days: Option<f64>,
    json: bool,
    by_model: bool,
    by_mode: bool,
}

impl UsageArgs {
    pub fn parse(args: &[&str]) -> Option<Self> {
        let known =
            [("--json", "json", false), ("--days", "days", true), ("--dias", "days", true), ("--by", "by", true), ("--por", "by", true)];
        let given = Given::parse_raw(args, 0..=0, &known)?;
        let days = match given.one("days") {
            Some(raw) => Some(parse_py_float(raw)?),
            None => None,
        };
        let (by_model, by_mode) = match given.one("by").map(|s| s.trim_matches(is_space)) {
            None => (true, true),
            Some("model" | "modelo") => (true, false),
            Some("mode" | "modo") => (false, true),
            Some(_) => return None,
        };
        Some(UsageArgs { days, json: given.has("json"), by_model, by_mode })
    }
}

/// A call to a model.
pub struct Call {
    mode: String,
    provider: String,
    model: String,
    prompt: i64,
    succeeded: bool,
    seconds: Option<f64>,
    /// What the client reported, if it did.
    usage: Option<Usage>,
}

struct Usage {
    input: i64,
    cached: i64,
    output: i64,
    reasoning: i64,
}

pub fn calls(db: &Db, since: Option<f64>) -> Option<Vec<Call>> {
    let filter = if since.is_some() { " AND a.started_at>=?" } else { "" };
    let sql = format!(
        "SELECT t.kind, t.meta, a.provider, a.model, a.prompt_chars, a.status, a.duration_s, a.usage FROM attempts a \
         JOIN tasks t ON t.id=a.task_id WHERE a.simulated=0 AND a.started_at IS NOT NULL{filter}"
    );
    let since: Vec<Cell> = since.map(Cell::Real).into_iter().collect();
    let read = |row: Vec<Cell>| {
        let usage = object(&row[7])?;
        let amount = |field: &str| Some(reported(&usage, field)?.unwrap_or(0));
        let usage = match reported(&usage, "input_total")? {
            Some(input) => {
                Some(Usage { input, cached: amount("input_cached")?, output: amount("output")?, reasoning: amount("reasoning")? })
            }
            None => None,
        };
        let mode = match row[0].text() {
            _ if is_set(object(&row[1])?.get("session")) => "chat",
            "ask" => "consulta",
            "council" => "consilio",
            "delegate" => "delegación",
            "critique" => "crítica",
            "synthesize" => "síntesis",
            kind => kind,
        };
        Some(Call {
            mode: mode.to_owned(),
            provider: row[2].text().to_owned(),
            model: row[3].text().to_owned(),
            prompt: row[4].int() / 4,
            succeeded: row[5].text() == "succeeded",
            seconds: row[6].number().filter(|&seconds| seconds != 0.0),
            usage,
        })
    };
    db.query(&sql, &since).ok()?.into_iter().map(read).collect()
}

/// The middle value to the nearest whole number.
fn middle(values: impl Iterator<Item = f64>) -> Value {
    median(&values.collect::<Vec<_>>()).map_or(Value::Null, |value| round(value).into())
}

pub fn by_mode(calls: &[Call]) -> Vec<Value> {
    let mut groups: BTreeMap<(&str, &str), Vec<(&Call, &Usage)>> = BTreeMap::new();
    for call in calls {
        if let Some(usage) = &call.usage {
            groups.entry((&call.mode, &call.provider)).or_default().push((call, usage));
        }
    }
    let show = |((mode, provider), group): ((&str, &str), Vec<(&Call, &Usage)>)| {
        let sum = |field: fn(&Usage) -> i64| group.iter().map(|(_, usage)| field(usage)).sum::<i64>();
        let half = |field: fn(&Usage) -> i64| middle(group.iter().map(|(_, usage)| field(usage) as f64));
        json!({
            "mode": mode, "provider": provider, "n": group.len(),
            "input_median": half(|usage| usage.input), "input_sum": sum(|usage| usage.input),
            "cached_sum": sum(|usage| usage.cached), "prompt_median": middle(group.iter().map(|(call, _)| call.prompt as f64)),
            "output_median": half(|usage| usage.output), "output_sum": sum(|usage| usage.output),
            "reasoning_sum": sum(|usage| usage.reasoning),
        })
    };
    groups.into_iter().map(show).collect()
}

/// The model of a provider when nobody asks for another. Nothing inside means that the client chooses.
fn usual_model(session: &Session, name: &str) -> Option<Option<String>> {
    let rule = plans::default_model(session, name)?;
    if is_set(Some(&rule)) {
        return Some(Some(rule.as_str()?.to_owned()));
    }
    let locals = crate::config::local_models_of(&session.settings);
    let own = locals.iter().find(|model| model["name"] == name);
    Some(own.and_then(|model| model["model"].as_str()).map(str::to_owned))
}

fn by_model(session: &Session, home: &Path, calls: &[Call]) -> Option<Vec<Value>> {
    let mut out = Vec::new();
    for provider in plans::providers(session, home)? {
        if plans::is_off(session, &provider.name) {
            continue;
        }
        let mine: Vec<&Call> = calls.iter().filter(|call| call.provider == provider.name).collect();
        let used: Vec<(&Call, &Usage)> = mine.iter().filter_map(|call| Some((*call, call.usage.as_ref()?))).collect();
        let sum = |field: fn(&Usage) -> i64| used.iter().map(|(_, usage)| field(usage)).sum::<i64>();
        let half = |field: fn(&Usage) -> i64| middle(used.iter().map(|(_, usage)| field(usage) as f64));
        let mut modes = Map::new();
        for (call, _) in &used {
            let count = modes.get(&call.mode).and_then(Value::as_i64).unwrap_or(0);
            modes.insert(call.mode.clone(), (count + 1).into());
        }
        let mut models: Vec<&str> = mine.iter().map(|call| call.model.as_str()).filter(|model| !model.is_empty()).collect();
        models.sort_unstable();
        models.dedup();
        let (fixed, regime) = if provider.commercial {
            let fixed = plans::fixed_cost(&session.db, &provider.name)?;
            (fixed["tokens"].clone(), fixed["regime"].clone())
        } else {
            (0.into(), Value::Null)
        };
        out.push(json!({
            "provider": provider.name,
            "model": usual_model(session, &provider.name)?.unwrap_or_else(|| "elección del cliente".into()),
            "models_seen": models, "commercial": provider.commercial, "auto": plans::in_auto(session, &provider),
            "attempts": mine.len(), "succeeded": mine.iter().filter(|call| call.succeeded).count(), "n": used.len(),
            "fixed": fixed, "fixed_regime": regime,
            "input_median": half(|usage| usage.input), "output_median": half(|usage| usage.output),
            "input_sum": sum(|usage| usage.input), "output_sum": sum(|usage| usage.output), "reasoning_sum": sum(|usage| usage.reasoning),
            "seconds_median": middle(mine.iter().filter_map(|call| call.seconds)),
            "modes": modes,
        }));
    }
    Some(out)
}

pub fn cmd_usage(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let args = UsageArgs::parse(words).defer()?;
    let session = Session::open_checked(home)?;
    usage(&args, &session, home, &Theme::for_stdout(plain)).defer()
}

fn usage(args: &UsageArgs, session: &Session, home: &Path, theme: &Theme) -> Option<String> {
    let texts = session.texts;
    let since = args.days.filter(|&days| days != 0.0).map(|days| now() - days * DAY);
    let calls = calls(&session.db, since)?;
    let models = if args.by_model { by_model(session, home, &calls)? } else { Vec::new() };
    let modes = if args.by_mode { by_mode(&calls) } else { Vec::new() };
    if args.json {
        return Some(pretty(&if args.by_mode { modes } else { models }.into()));
    }
    let mut out = vec![theme.header(texts.get("cli_consumo_title"), texts.get("cli_zero_tokens")), String::new()];
    if args.by_model {
        draw_models(&models, texts, theme, &mut out);
    }
    if args.by_mode {
        if args.by_model {
            out.push(String::new());
        }
        draw_modes(&modes, texts, theme, &mut out);
    }
    let sum = |rows: &[Value], field: &str| rows.iter().filter_map(|row| row[field].as_i64()).sum::<i64>().to_string();
    let count = if args.by_mode { sum(&modes, "n") } else { sum(&models, "attempts") };
    let providers = if args.by_model { models.len() } else { modes.iter().map(|row| &row["provider"]).collect::<HashSet<_>>().len() };
    out.push(String::new());
    out.extend(theme.summary(&texts.with("cli_consumo_summary", &[("models", &providers.to_string()), ("calls", &count)]), Tone::Cream));
    Some(out.join("\n"))
}

/// What a message would cost: the fixed cost that was measured in its client, and its own characters.
pub fn estimate(db: &Db, provider: &plans::Provider, chars: usize) -> Option<Value> {
    let (name, prompt) = (&provider.name, (chars / 4) as i64);
    if !provider.commercial {
        return Some(json!({"provider": name, "fixed": 0, "fixed_n": null, "prompt": prompt, "total": prompt, "commercial": false}));
    }
    let cost = plans::fixed_cost(db, name)?;
    let total = cost["tokens"].as_i64().map(|fixed| fixed + prompt);
    let measured = if cost.is_null() { 0.into() } else { cost["n"].clone() };
    Some(json!({
        "provider": name, "fixed": cost["tokens"], "fixed_n": measured, "prompt": prompt, "total": total, "commercial": true,
        "regime": cost["regime"],
    }))
}

/// Some estimates, one in each line, and their sum when several of them spend a plan.
pub fn draw_estimates(rows: &[Value], texts: &Texts) -> String {
    let amount = |value: &Value| texts.number(value.as_i64().unwrap_or_default());
    let line = |row: &Value| {
        let (provider, prompt) = (row["provider"].as_str().unwrap_or_default(), amount(&row["prompt"]));
        if row["commercial"] == false {
            return texts.with("consumo_est_local", &[("provider", provider), ("prompt:,", &prompt)]);
        }
        if row["fixed"].is_null() {
            return texts.with("consumo_est_unmeasured", &[("provider", provider), ("prompt:,", &prompt)]);
        }
        let old = if row["regime"] == "anterior" { texts.get("consumo_est_old_regime") } else { "" };
        let (total, fixed, n) = (amount(&row["total"]), amount(&row["fixed"]), row["fixed_n"].to_string());
        let fields = [("provider", provider), ("total:,", &*total), ("fixed:,", &fixed), ("n", &n), ("old", old), ("prompt:,", &prompt)];
        texts.with("consumo_est_measured", &fields)
    };
    let mut out: Vec<String> = rows.iter().map(line).collect();
    let paid: Vec<i64> = rows.iter().filter(|row| row["commercial"] == true).filter_map(|row| row["total"].as_i64()).collect();
    if paid.len() > 1 {
        out.push(texts.with("consumo_est_paid_total", &[("total:,", &texts.number(paid.iter().sum()))]));
    }
    out.join("\n")
}

pub fn mode_name<'a>(mode: &'a str, texts: &'a Texts) -> &'a str {
    match mode {
        "consulta" => texts.get("kind_ask"),
        "consilio" => texts.get("kind_council"),
        "delegación" => texts.get("kind_delegate"),
        "crítica" => texts.get("kind_critique"),
        "síntesis" => texts.get("kind_synthesize"),
        "compaction" => texts.get("compact_title"),
        mode => mode,
    }
}

fn number(value: &Value) -> String {
    value.as_i64().map_or_else(|| "−".into(), thousands)
}

fn draw_models(rows: &[Value], texts: &Texts, theme: &Theme, out: &mut Vec<String>) {
    out.push(theme.section(texts.get("consumo_model_title")));
    let titles = ["provider", "model", "type", "auto", "ok", "fixed", "in_med", "out_med", "in_total", "out_total", "sec_med"];
    let titles = titles.map(|name| if name == "auto" { name } else { texts.get(&format!("consumo_col_{name}")) });
    let text = |row: &Value, field: &str| row[field].as_str().unwrap_or_default().to_owned();
    let model = |row: &Value| match row["model"].as_str() {
        Some("elección del cliente") => texts.get("cli_model_client_choice").to_owned(),
        _ => text(row, "model"),
    };
    let kind = |row: &Value| texts.get(if row["commercial"] == true { "consumo_type_paid" } else { "consumo_type_local" }).to_owned();
    let is_old = |row: &Value| row["fixed_regime"] == "anterior";
    let fixed = |row: &Value| theme.safe(&number(&row["fixed"])) + if is_old(row) { "*" } else { "" };
    let modes = |row: &Value| {
        let mut modes: Vec<(&str, i64)> =
            row["modes"].as_object().into_iter().flatten().map(|(mode, count)| (mode.as_str(), count.as_i64().unwrap_or(0))).collect();
        modes.sort_by_key(|(_, count)| -count);
        if modes.is_empty() {
            return texts.get("consumo_no_data").to_owned();
        }
        modes.iter().map(|(mode, count)| format!("{} {count}", mode_name(mode, texts))).collect::<Vec<_>>().join(", ")
    };
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let mut cells = vec![
                theme.style(&text(row, "provider"), Tone::Cream),
                theme.style(&model(row), Tone::Muted),
                kind(row),
                texts.get(if row["auto"] == true { "classic_yes_lower" } else { "classic_no_lower" }).to_owned(),
                format!("{}/{}", row["succeeded"], row["attempts"]),
                fixed(row),
            ];
            cells.extend(["input_median", "output_median", "input_sum", "output_sum", "seconds_median"].map(|field| number(&row[field])));
            cells
        })
        .collect();
    if let Some(table) = theme.table(&titles, 4, &cells) {
        out.extend(table);
        for row in rows.iter().filter(|row| row["attempts"] != 0) {
            out.extend(theme.wrap(&format!("{}: {}", text(row, "provider"), modes(row)), 4, Tone::Muted));
        }
    } else {
        for row in rows {
            let icon = match (row["attempts"] == 0, row["commercial"] == true) {
                (true, _) => Icon::Off,
                (false, true) => Icon::Paid,
                (false, false) => Icon::Local,
            };
            let auto = texts.get(if row["auto"] == true { "cli_consumo_auto_yes" } else { "cli_consumo_auto_no" });
            let about = [&model(row), &kind(row), auto].join(&format!(" {} ", theme.separator()));
            let look = Row { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: Tone::Muted };
            out.extend(theme.row(&theme.icon(icon), &text(row, "provider"), &about, &look));
            if row["attempts"] == 0 {
                out.extend(theme.wrap(&modes(row), 4, Tone::Faint));
                continue;
            }
            let fields = [
                ("ok", row["succeeded"].to_string()),
                ("total", row["attempts"].to_string()),
                ("fixed", fixed(row)),
                ("in_med", number(&row["input_median"])),
                ("in_tot", number(&row["input_sum"])),
                ("out_med", number(&row["output_median"])),
                ("out_tot", number(&row["output_sum"])),
                ("sec", number(&row["seconds_median"])),
            ];
            out.extend(theme.wrap(
                &texts.with("cli_consumo_model_stats", &fields.each_ref().map(|(k, v)| (*k, v.as_str()))),
                4,
                Tone::Cream,
            ));
            out.extend(theme.wrap(&format!("{}: {}", texts.get("consumo_col_modes"), modes(row)), 4, Tone::Muted));
        }
    }
    if rows.iter().any(is_old) {
        out.push(String::new());
        out.extend(theme.wrap(texts.get("consumo_old_footnote"), 2, Tone::Muted));
    }
}

fn draw_modes(rows: &[Value], texts: &Texts, theme: &Theme, out: &mut Vec<String>) {
    out.push(theme.section(texts.get("consumo_mode_title")));
    if rows.is_empty() {
        out.push(theme.nothing(texts.get("cli_consumo_no_mode_data")));
        return;
    }
    let titles = ["mode", "provider", "n", "in_med", "prompt_med", "in_total", "cached", "out_total", "reasoning"];
    let titles = titles.map(|name| if name == "n" { name } else { texts.get(&format!("consumo_col_{name}")) });
    let mode = |row: &Value| mode_name(row["mode"].as_str().unwrap_or_default(), texts).to_owned();
    let provider = |row: &Value| row["provider"].as_str().unwrap_or_default().to_owned();
    let cells: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let mut cells = vec![theme.style(&mode(row), Tone::Cream), theme.style(&provider(row), Tone::Cyan), row["n"].to_string()];
            let fields = ["input_median", "prompt_median", "input_sum", "cached_sum", "output_sum", "reasoning_sum"];
            cells.extend(fields.map(|field| number(&row[field])));
            cells
        })
        .collect();
    if let Some(table) = theme.table(&titles, 2, &cells) {
        out.extend(table);
        return;
    }
    for row in rows {
        let head = format!("{}  {}  {}", mode(row), theme.separator(), provider(row));
        let look = Row { name_width: 24, name_tone: Tone::Cream, detail_tone: Tone::Muted };
        out.extend(theme.row(&theme.icon(Icon::Local), &head, &format!("n={}", row["n"]), &look));
        let fields = [
            ("in_med", number(&row["input_median"])),
            ("in_tot", number(&row["input_sum"])),
            ("cached", number(&row["cached_sum"])),
            ("prompt", number(&row["prompt_median"])),
            ("out_tot", number(&row["output_sum"])),
            ("reasoning", number(&row["reasoning_sum"])),
        ];
        out.extend(theme.wrap(&texts.with("cli_consumo_mode_stats", &fields.each_ref().map(|(k, v)| (*k, v.as_str()))), 4, Tone::Muted));
    }
}
