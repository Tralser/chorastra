//! The accepted work, the use and the failures of the last days. Plain counts, no model takes part.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde_json::{Map, Value, json};

use super::given::Given;
use super::lists::parse_since;
use super::{Session, reported};
use crate::clock::now;
use crate::db::{Cell, Db};
use crate::json::{float, from_cell, is_set, object, pretty};
use crate::outcome::{Answer, OrUnexpected};
use crate::plans::round;
use crate::quality::suggestions;
use crate::term::{Icon, NAME_WIDTH, Row, Theme, Tone};
use crate::text::{decimals, parse_py_float, short_number, thousands};

const DAY: f64 = 86_400.0;
const PAID: [&str; 4] = ["codex", "agy", "agy-claude", "claude"];
const FIELDS: [&str; 5] = ["input_total", "input_cached", "input_uncached", "output", "reasoning"];

pub fn cmd_report(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let known = [
        ("--json", "json", false),
        ("--days", "days", true),
        ("--dias", "days", true),
        ("--since", "since", true),
        ("--desde", "since", true),
    ];
    let given = Given::parse(words, 0..=0, &known).or_unexpected()?;
    let mut days = match given.one("days") {
        Some(raw) => Some(parse_py_float(raw).or_unexpected()?),
        None => None,
    };
    let session = Session::open_checked(home)?;
    if let Some(raw) = given.one("since").filter(|s| !s.is_empty()) {
        let ts = parse_since(home, raw)?;
        days = Some((now() - ts) / DAY);
    }
    let days_f64 = days.unwrap_or(7.0);
    let title = short_number(days_f64);
    let days_val = match days {
        None => json!(7),
        Some(v) if v.is_finite() => Value::from(v),
        Some(_) => Value::Null,
    };
    let rep = build_for(&session, days_f64, days_val).or_unexpected()?;
    if given.has("json") {
        let mut rendered = pretty(&rep);
        if !days_f64.is_finite() {
            let token = if days_f64.is_nan() {
                "NaN"
            } else if days_f64.is_sign_negative() {
                "-Infinity"
            } else {
                "Infinity"
            };
            rendered = rendered.replacen("\"dias\": null", &format!("\"dias\": {token}"), 1);
        }
        Ok(rendered)
    } else {
        draw(&rep, &title, &session, &Theme::for_stdout(plain)).or_unexpected()
    }
}

/// The verdict of a task and who gave it. Without one, a task whose answers were judged is as good as the best of them.
fn verdict(meta: &Map<String, Value>) -> Option<Option<(String, String)>> {
    if is_set(meta.get("verdict")) {
        let by = meta.get("verdict_by").filter(|by| is_set(Some(by))).map_or(Some("humano"), Value::as_str)?;
        return Some(Some((meta["verdict"].as_str()?.to_owned(), by.to_owned())));
    }
    let Some(answers) = meta.get("attempt_verdicts").filter(|answers| is_set(Some(answers))) else { return Some(None) };
    let answers: Vec<&Value> = answers.as_object()?.values().collect();
    let any = |field: &str, value: &str| answers.iter().any(|answer| answer[field] == value);
    let value = if any("value", "aceptada") { "aceptada" } else { "rechazada" };
    Some(Some((value.into(), if any("by", "humano") { "humano" } else { "claude" }.into())))
}

fn add(counts: &mut Map<String, Value>, name: &str, amount: i64) {
    let known = counts.get(name).and_then(Value::as_i64).unwrap_or(0);
    counts.insert(name.to_owned(), (known + amount).into());
}

/// What each provider reported. A field that some answers left out is marked, and it is unknown when all of them did.
fn usage_by_provider(db: &Db, since: f64) -> Option<Map<String, Value>> {
    struct Use {
        attempts: i64,
        succeeded: i64,
        silent: i64,
        seconds: f64,
        sums: [i64; 5],
        missing: [i64; 5],
    }
    let sql = "SELECT provider, status, usage, simulated, duration_s FROM attempts WHERE COALESCE(started_at,0) >= ?";
    let mut all: Vec<(String, Use)> = Vec::new();
    for row in db.query(sql, &[Cell::Real(since)]).ok()?.iter().filter(|row| row[3].int() == 0) {
        let name = row[0].text();
        let at = all.iter().position(|(known, _)| known == name).unwrap_or_else(|| {
            all.push((name.to_owned(), Use { attempts: 0, succeeded: 0, silent: 0, seconds: 0.0, sums: [0; 5], missing: [0; 5] }));
            all.len() - 1
        });
        let one = &mut all[at].1;
        one.attempts += 1;
        one.succeeded += i64::from(row[1].text() == "succeeded");
        one.seconds += row[4].number().unwrap_or(0.0);
        let usage = object(&row[2])?;
        if usage.is_empty() {
            one.silent += 1;
            continue;
        }
        for (n, field) in FIELDS.iter().enumerate() {
            match reported(&usage, field) {
                Some(amount) => one.sums[n] += amount,
                None => one.missing[n] += 1,
            }
        }
    }
    let show = |one: Use| {
        let speaking = one.attempts - one.silent;
        let mut out = Map::new();
        for (name, value) in [("attempts", one.attempts), ("succeeded", one.succeeded), ("without_usage", one.silent)] {
            out.insert(name.into(), value.into());
        }
        out.insert("seconds".into(), decimals(one.seconds, 1).into());
        for (n, field) in FIELDS.iter().enumerate() {
            let is_unknown = speaking > 0 && one.missing[n] == speaking;
            out.insert((*field).into(), if is_unknown { Value::Null } else { one.sums[n].into() });
        }
        let which = |test: &dyn Fn(i64) -> bool| -> Value {
            let mut names: Vec<&str> =
                FIELDS.iter().zip(one.missing).filter(|(_, missing)| test(*missing)).map(|(name, _)| *name).collect();
            names.sort_unstable();
            names.into()
        };
        out.insert("unknown_fields".into(), which(&|missing| missing > 0));
        out.insert("partial_fields".into(), which(&|missing| 0 < missing && missing < speaking));
        Value::from(out)
    };
    Some(all.into_iter().map(|(name, one)| (name, show(one))).collect())
}

struct Task {
    id: String,
    kind: String,
    status: String,
    meta: Map<String, Value>,
    is_audit: bool,
}

pub fn build(session: &Session, days: Value) -> Option<Value> {
    let length = days.as_f64()?;
    build_for(session, length, days)
}

fn build_for(session: &Session, length: f64, days: Value) -> Option<Value> {
    let db = &session.db;
    let since = now() - length * DAY;
    let sql = "SELECT id, kind, status, meta, json_extract(meta, '$.automatic_audit') automatic_audit FROM tasks WHERE created_at>=? AND EXISTS \
               (SELECT 1 FROM attempts WHERE task_id=tasks.id AND simulated=0)";
    let read = |row: &Vec<Cell>| {
        let text = |at: usize| row[at].text().to_owned();
        let is_audit = is_set(Some(&from_cell(&row[4])?));
        Some(Task { id: text(0), kind: text(1), status: text(2), meta: object(&row[3])?, is_audit })
    };
    let tasks: Vec<Task> = db.query(sql, &[Cell::Real(since)]).ok()?.iter().map(read).collect::<Option<_>>()?;
    let (audits, real): (Vec<&Task>, Vec<&Task>) = tasks.iter().partition(|task| task.is_audit);

    let paid = PAID.map(|name| format!("'{name}'")).join(",");
    let sql = format!(
        "SELECT a.task_id, sum(json_extract(a.usage,'$.input_total')) FROM attempts a JOIN tasks t ON t.id=a.task_id \
         WHERE t.created_at>=? AND a.simulated=0 AND a.provider IN ({paid}) GROUP BY a.task_id"
    );
    let mut paid_input: HashMap<String, i64> = HashMap::new();
    for row in db.query(&sql, &[Cell::Real(since)]).ok()? {
        match row[1] {
            Cell::Null => {}
            Cell::Int(tokens) => drop(paid_input.insert(row[0].text().to_owned(), tokens)),
            Cell::Real(tokens) => drop(paid_input.insert(row[0].text().to_owned(), tokens.round() as i64)),
            Cell::Text(_) => return None,
        }
    }
    let paid_input = |task: &Task| paid_input.get(&task.id).copied().unwrap_or(0);

    let mut by_source = Map::from_iter([("humano".to_owned(), 0.into()), ("claude".to_owned(), 0.into())]);
    let (mut by_status, mut by_kind, mut modes) = (Map::new(), Map::new(), Map::new());
    let (mut accepted, mut rejected, mut unreviewed, mut both, mut agree) = (0, 0, 0, 0, 0);
    let (mut layered, mut full, mut sent) = (0, 0, 0);
    for task in &real {
        let verdict = verdict(&task.meta)?;
        if let Some((_, by)) = &verdict {
            add(&mut by_source, by, 1);
        }
        let opinions = ["verdict_humano", "verdict_claude"].map(|name| task.meta.get(name));
        if opinions.iter().all(|opinion| is_set(*opinion)) {
            both += 1;
            agree += i64::from(opinions[0] == opinions[1]);
        }
        add(&mut by_status, &task.status, 1);
        add(&mut by_kind, &task.kind, 1);
        let is_done = task.status == "completed";
        let group = match verdict.as_ref().map(|(verdict, _)| verdict.as_str()) {
            Some("aceptada") if is_done => "aceptadas",
            Some("rechazada") => "rechazadas",
            _ if is_done => "sin_revisar",
            _ => "fallidas",
        };
        accepted += i64::from(group == "aceptadas");
        rejected += i64::from(group == "rechazadas");
        unreviewed += i64::from(is_done && verdict.is_none());
        let empty = || json!({"tareas": 0, "aceptadas": 0, "rechazadas": 0, "sin_revisar": 0, "fallidas": 0, "entrada_comercial": 0});
        let mode = modes.entry(&task.kind).or_insert_with(empty).as_object_mut()?;
        add(mode, "tareas", 1);
        add(mode, group, 1);
        add(mode, "entrada_comercial", paid_input(task));
        if let Some(history) = task.meta.get("session_history").filter(|history| is_set(Some(history))) {
            let history = history.as_object()?;
            let size = |name: &str| history.get(name).and_then(Value::as_f64).map(|size| size as i64);
            if let (Some(whole), Some(part)) = (size("completo_chars"), size("chars")) {
                (layered, full, sent) = (layered + 1, full + whole, sent + part);
            }
        }
    }
    let mut audit_status = Map::new();
    audits.iter().for_each(|audit| add(&mut audit_status, &audit.status, 1));
    let sql = "SELECT provider, error_class, count(*) n FROM attempts WHERE simulated=0 AND COALESCE(started_at,0)>=? AND status!='succeeded' \
               GROUP BY provider, error_class ORDER BY n DESC";
    let mut failures = Vec::new();
    for row in db.query(sql, &[Cell::Real(since)]).ok()? {
        failures.push(json!({"provider": row[0].text(), "error_class": from_cell(&row[1])?, "n": row[2].int()}));
    }

    let usage = usage_by_provider(db, since)?;
    let (mut input, mut local_ok, mut paid_ok) = (0, 0, 0);
    for (name, one) in &usage {
        let succeeded = one["succeeded"].as_i64()?;
        if PAID.contains(&name.as_str()) {
            input += one["input_total"].as_i64().unwrap_or(0);
            paid_ok += succeeded;
        } else {
            local_ok += succeeded;
        }
    }
    let answered = local_ok + paid_ok;
    let saved = (full - sent).max(0);
    let suggest_days = if length.is_nan() { f64::NAN } else { length.max(30.0) };
    Some(json!({
        "dias": days, "tareas_reales": real.len(), "por_estado": by_status, "por_tipo": by_kind,
        "aceptadas": accepted, "rechazadas": rejected, "veredictos_por": by_source,
        "sugerencias": suggestions(db, session.texts, suggest_days)?,
        "calibracion": {"ambos": both, "coinciden": agree}, "completadas_sin_revisar": unreviewed,
        "fallos": failures, "uso": usage,
        "auditorias_automaticas": {
            "total": audits.len(), "por_estado": audit_status, "entrada_comercial": audits.iter().map(|audit| paid_input(audit)).sum::<i64>(),
        },
        "entrada_comercial_total": input, "por_modo": modes,
        "entrada_comercial_por_aceptada": (accepted > 0).then(|| round(input as f64 / accepted as f64)),
        "aceptadas_por_100k": (accepted > 0 && input > 0).then(|| decimals(accepted as f64 * 100_000.0 / input as f64, 2)),
        "local_ok": local_ok, "paid_ok": paid_ok,
        "cuota_local_pct": (answered > 0).then(|| decimals(local_ok as f64 * 100.0 / answered as f64, 1)),
        "ahorro_contexto": {"tasks": layered, "full_chars": full, "sent_chars": sent, "saved_chars": saved, "saved_tokens_est": saved / 4},
    }))
}

fn draw(report: &Value, days: &str, session: &Session, theme: &Theme) -> Option<String> {
    let texts = session.texts;
    let count = |value: &Value| value.as_i64().unwrap_or(0).to_string();
    let amount = |value: &Value| texts.number(value.as_i64().unwrap_or(0));
    let list = |value: &Value| {
        let sorted: BTreeMap<&String, &Value> = value.as_object().into_iter().flatten().collect();
        let all: Vec<String> = sorted.iter().map(|(name, count)| format!("{name} {count}")).collect();
        if all.is_empty() { texts.get("report_na").to_owned() } else { all.join(", ") }
    };
    let mut out = vec![
        theme.header(&texts.with("report_title", &[("days:g", days)]), texts.get("cli_zero_tokens")),
        String::new(),
        theme.section(texts.get("report_section_overview")),
    ];
    let mut say = |label: &str, line: &str, fields: &[(&str, &str)], tone: Tone| {
        out.extend(theme.pair(texts.get(label), &texts.with(line, fields), tone));
    };
    let (tasks, accepted) = (count(&report["tareas_reales"]), count(&report["aceptadas"]));
    let fields = [("count", &*tasks), ("by_status", &list(&report["por_estado"])), ("by_kind", &list(&report["por_tipo"]))];
    say("report_label_tasks", "report_real_tasks", &fields, Tone::Cream);
    let waits = report["completadas_sin_revisar"] != 0;
    let fields =
        [("accepted", &*accepted), ("rejected", &count(&report["rechazadas"])), ("unreviewed", &count(&report["completadas_sin_revisar"]))];
    say("report_label_verdicts", "report_verdicts_line", &fields, if waits { Tone::Warn } else { Tone::Cream });
    if waits {
        out.extend(theme.wrap(texts.get("report_verdicts_hint"), 17, Tone::Muted));
    }
    let mut say = |label: &str, line: &str, fields: &[(&str, &str)], tone: Tone| {
        out.extend(theme.pair(texts.get(label), &texts.with(line, fields), tone));
    };
    let (by, calibration) = (&report["veredictos_por"], &report["calibracion"]);
    let fields = [
        ("human", &*count(&by["humano"])),
        ("claude", &count(&by["claude"])),
        ("agree", &count(&calibration["coinciden"])),
        ("both", &count(&calibration["ambos"])),
    ];
    say("report_label_effective", "report_effective_verdicts", &fields, Tone::Muted);
    let each = report["entrada_comercial_por_aceptada"].as_i64().map_or_else(|| texts.get("report_na").to_owned(), thousands);
    let fields = [("total:,", &*amount(&report["entrada_comercial_total"])), ("per_accepted", &each)];
    say("report_label_paid_in", "report_commercial_input", &fields, Tone::Cream);
    if let Some(rate) = report["aceptadas_por_100k"].as_f64() {
        say("report_label_efficiency", "report_efficiency_line", &[("rate", &float(rate))], Tone::Cream);
    }
    if let Some(share) = report["cuota_local_pct"].as_f64() {
        let fields = [("pct", &*float(share)), ("local", &count(&report["local_ok"])), ("paid", &count(&report["paid_ok"]))];
        say("report_label_local_share", "report_local_share_line", &fields, Tone::Cream);
    }
    let context = &report["ahorro_contexto"];
    if context["tasks"] != 0 {
        let fields = [
            ("tokens:,", &*amount(&context["saved_tokens_est"])),
            ("saved:,", &amount(&context["saved_chars"])),
            ("full:,", &amount(&context["full_chars"])),
            ("tasks", &count(&context["tasks"])),
        ];
        say("report_label_ctx_saved", "report_ctx_saved_line", &fields, Tone::Cream);
    }
    let audits = &report["auditorias_automaticas"];
    if audits["total"] != 0 {
        let fields = [
            ("total", &*count(&audits["total"])),
            ("by_status", &list(&audits["por_estado"])),
            ("paid:,", &amount(&audits["entrada_comercial"])),
        ];
        say("report_label_audits", "report_auto_audits", &fields, Tone::Cream);
    }

    let looks = |name_width, detail_tone| Row { name_width, name_tone: Tone::Cream, detail_tone };
    out.extend([String::new(), theme.section(texts.get("report_usage_header"))]);
    let usage: BTreeMap<&String, &Value> = report["uso"].as_object()?.iter().collect();
    if usage.is_empty() {
        out.push(theme.nothing(texts.get("report_no_usage")));
    } else {
        let known = |one: &Value, field: &str| match one[field].as_i64() {
            None => texts.get("cli_unknown_word").to_owned(),
            Some(tokens) => {
                let is_partial = one["partial_fields"].as_array().is_some_and(|fields| fields.iter().any(|name| name == field));
                theme.safe(if is_partial { "≥" } else { "" }) + &thousands(tokens)
            }
        };
        let rows: Vec<Vec<String>> = usage
            .iter()
            .map(|(name, one)| {
                let mut row = vec![theme.style(name, Tone::Cream), count(&one["attempts"]), count(&one["succeeded"])];
                row.extend(["input_total", "input_cached", "output", "reasoning"].map(|field| known(one, field)));
                row.push(float(one["seconds"].as_f64().unwrap_or(0.0)));
                row
            })
            .collect();
        let titles = ["provider", "attempts", "ok", "input", "cache", "output", "reasoning", "seconds"];
        let titles = titles.map(|name| texts.get(&format!("report_col_{name}")));
        if let Some(table) = theme.table(&titles, 1, &rows) {
            out.extend(table);
        } else {
            for (name, row) in usage.keys().zip(&rows) {
                let names = ["att", "ok", "inp", "cache", "out", "reas", "sec"];
                let fields: Vec<(&str, &str)> = names.into_iter().zip(row[1..].iter().map(String::as_str)).collect();
                let detail = texts.with("report_usage_narrow", &fields);
                out.extend(theme.row(&theme.icon(Icon::Local), name, &detail, &looks(NAME_WIDTH, Tone::Muted)));
            }
        }
    }

    let modes: BTreeMap<&String, &Value> = report["por_modo"].as_object()?.iter().collect();
    if !modes.is_empty() {
        out.extend([String::new(), theme.section(texts.get("report_quality_by_mode"))]);
        let name = |mode: &str| match mode {
            "ask" | "council" | "delegate" | "synthesize" | "critique" => texts.get(&format!("kind_{mode}")).to_owned(),
            mode => mode.to_owned(),
        };
        let fields = ["tareas", "aceptadas", "rechazadas", "sin_revisar", "fallidas"];
        let rows: Vec<Vec<String>> = modes
            .iter()
            .map(|(mode, one)| {
                let mut row = vec![theme.style(&name(mode), Tone::Cream)];
                row.extend(fields.map(|field| count(&one[field])));
                row.push(thousands(one["entrada_comercial"].as_i64().unwrap_or(0)));
                row
            })
            .collect();
        let titles = ["mode", "tasks", "accepted", "rejected", "unreviewed", "failed", "paid_in"];
        let titles = titles.map(|name| texts.get(&format!("report_col_{name}")));
        if let Some(table) = theme.table(&titles, 1, &rows) {
            out.extend(table);
        } else {
            for ((mode, one), row) in modes.iter().zip(&rows) {
                let paid = amount(&one["entrada_comercial"]);
                let names = ["tasks", "acc", "rej", "unrev", "fail"];
                let mut fields: Vec<(&str, &str)> = names.into_iter().zip(row[1..].iter().map(String::as_str)).collect();
                fields.push(("paid:,", &paid));
                let detail = texts.with("report_mode_narrow", &fields);
                out.extend(theme.row(&theme.icon(Icon::Local), &name(mode), &detail, &looks(NAME_WIDTH, Tone::Muted)));
            }
        }
    }

    let advice = report["sugerencias"].as_array()?;
    if !advice.is_empty() {
        out.extend([String::new(), theme.section(texts.get("report_suggestions_header"))]);
        for one in advice {
            out.extend(theme.row(&theme.icon(Icon::Warn), "", one.as_str()?, &looks(0, Tone::Cream)));
        }
    }
    let failures = report["fallos"].as_array()?;
    if !failures.is_empty() {
        out.extend([String::new(), theme.section(texts.get("report_failures_prefix"))]);
        for one in failures {
            let detail = format!("{} {}{}", one["error_class"].as_str().unwrap_or("None"), theme.safe("×"), one["n"]);
            out.extend(theme.row(&theme.icon(Icon::Error), one["provider"].as_str()?, &detail, &looks(NAME_WIDTH, Tone::Error)));
        }
    }
    out.push(String::new());
    let fields = [("tasks", &*tasks), ("accepted", &accepted), ("paid:,", &amount(&report["entrada_comercial_total"]))];
    out.extend(theme.summary(&texts.with("report_summary", &fields), Tone::Cream));
    Some(out.join("\n"))
}
