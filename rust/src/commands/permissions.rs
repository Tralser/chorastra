//! `chorastra permissions` and `chorastra approvals`: what agents may do, and what the user has decided.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::given::Given;
use super::{print, shown};
use crate::clock::{iso_day, now, on_calendar};
use crate::db::Cell;
use crate::json::{float, object, python};
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::permissions::{TOOLS, check_project, of, options_checked, read_checked, save};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{is_space, parse_py_float, parse_py_int};

pub fn permissions(args: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let known = [
        ("--mode", "mode", true),
        ("--modo", "mode", true),
        ("--tools", "tools", true),
        ("--herramientas", "tools", true),
        ("--threshold", "limit", true),
        ("--umbral", "limit", true),
    ];
    let given = Given::parse(args, 0..=1, &known).or_unexpected()?;
    // Validate `--mode` choice before Session/project checks, matching argparse `choice_map`.
    let mode_arg = match given.one("mode") {
        Some(raw) => Some(crate::permissions::mode(raw.trim_matches(is_space)).or_unexpected()?),
        None => None,
    };
    let tools_arg = given.one("tools").filter(|s| !s.is_empty());
    let limit_arg = given.one("limit").filter(|s| !s.is_empty());
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let project = check_project(home, given.places.first().copied().unwrap_or("general"))?;
    let all = read_checked(home)?;
    let mut rules = of(&all, project);
    let parsed_limit = match limit_arg {
        None => None,
        Some("none" | "sin") => Some(None),
        Some(raw) => match parse_py_int(raw) {
            Some(v) => Some(Some(v)),
            None => return Err(Stop::install(home, "classic_threshold_int_err", &[])),
        },
    };
    let is_change = mode_arg.is_some() || tools_arg.is_some() || parsed_limit.is_some();
    if let Some(mode) = mode_arg {
        rules.insert("modo".into(), mode.into());
    }
    if let Some(tools) = tools_arg {
        let is_all = matches!(tools, "all" | "todas");
        if is_all {
            rules.insert("herramientas".into(), Value::Null);
        } else {
            let chosen: Vec<&str> = tools.split(',').collect();
            let invalid: Vec<String> = chosen.iter().filter(|t| !TOOLS.contains(t)).map(|t| py_repr_str(t)).collect();
            if !invalid.is_empty() {
                return Err(Stop::install(home, "err_tools_unknown", &[("names", &invalid.join(", "))]));
            }
            rules.insert("herramientas".into(), chosen.into());
        }
    }
    if let Some(limit) = parsed_limit {
        if let Some(val) = limit
            && val < 0
        {
            return Err(Stop::install(home, "err_threshold", &[("value", &val.to_string())]));
        }
        rules.insert("umbral_tokens".into(), limit.map_or(Value::Null, Value::from));
    }
    // The rules are read whole before saving, so nothing is written for a mode or a threshold that cannot be shown.
    let mode = match rules.get("modo") {
        Some(Value::String(m)) => m.as_str(),
        _ => return Err(Stop::unexpected()),
    };
    let limit_text = match rules.get("umbral_tokens") {
        None | Some(Value::Null) => texts.get("no_threshold").to_owned(),
        Some(Value::Number(n)) => n.as_i64().or_unexpected()?.to_string(),
        _ => return Err(Stop::unexpected()),
    };
    let tools_value = rules.get("herramientas");
    let tool_names = match tools_value {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let list: Vec<&str> = items.iter().map(Value::as_str).collect::<Option<_>>().or_unexpected()?;
            (!list.is_empty()).then(|| list.join(","))
        }
        Some(Value::String(_)) => None, // `permissions.flags` refuses string tools with `err_tools_list`.
        _ => return Err(Stop::unexpected()),
    };
    // Match Python `_cmd_permisos`: `permissions.set_` persists BEFORE `render_permisos` validates `flags()`.
    if is_change && let Err(error) = save(home, all, project, &rules) {
        eprintln!("Chorastra: {error}");
        return Ok(ExitCode::from(1));
    }
    let theme = Theme::for_stdout(plain);
    let mode_name = match mode {
        "preguntar" => texts.get("cli_perm_mode_ask"),
        "lectura" => texts.get("cli_perm_mode_read"),
        "edicion" => texts.get("cli_perm_mode_edit"),
        "plan" => texts.get("cli_perm_mode_plan"),
        other => other,
    };
    let mut out = vec![theme.header(texts.get("cli_perm_title"), project), String::new()];
    out.extend(theme.pair_at(13, texts.get("cli_perm_label_mode"), mode_name, Tone::Cyan));
    let tool_names = tool_names.as_deref().unwrap_or(texts.get("cli_perm_all_tools"));
    out.extend(theme.pair_at(13, texts.get("cli_perm_label_tools"), tool_names, Tone::Cream));
    out.extend(theme.pair_at(13, texts.get("cli_perm_label_threshold"), &limit_text, Tone::Cream));
    out.extend([String::new(), theme.section(texts.get("cli_perm_section_flags"))]);
    for client in ["claude", "agy", "codex"] {
        let options = options_checked(home, client, mode, tools_value.filter(|_| client == "claude"))?;
        let look = Row { name_width: 0, name_tone: Tone::Cream, detail_tone: Tone::Muted };
        out.extend(theme.row(&theme.icon(Icon::Paid), "", &format!("{client}: {}", options.join(" ")), &look));
    }
    Ok(print(&out.join("\n")))
}

pub fn approvals(args: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(args, 0..=0, &[("--days", "days", true), ("--dias", "days", true)]).or_unexpected()?;
    let days = match given.one("days") {
        Some(raw) => parse_py_float(raw).or_unexpected()?,
        None => 7.0,
    };
    let session = Session::open_checked(home)?;
    if days < 0.0 {
        return Err(Stop::install(home, "err_days", &[("days", &float(days))]));
    }
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let mut out = vec![theme.header(texts.get("cli_approvals_title"), texts.get("cli_zero_tokens")), String::new()];
    let sql = "SELECT ts, task_id, type, data FROM events WHERE type LIKE 'approval.%' AND ts>=? ORDER BY ts DESC, seq DESC";
    let mut rows = Vec::new();
    for row in session.db.query(sql, &[Cell::Real(now() - days * 86_400.0)]).or_unexpected()? {
        let data = object(&row[3]).or_unexpected()?;
        let approval = data.get("approval").and_then(Value::as_object).unwrap_or(&data);
        let own = |name: &str| approval.get(name).map(python);
        let at = on_calendar(approval.get("ts").map_or_else(|| row[0].number(), Value::as_f64).or_unexpected()?).or_unexpected()?;
        let is_detail = |name: &str| !matches!(name, "seq" | "task_id" | "type" | "ts" | "accion" | "via");
        let details: Vec<String> =
            approval.iter().filter(|(name, _)| is_detail(name)).map(|(name, value)| format!("{name}={}", python(value))).collect();
        let action = approval.get("accion").map_or(Some(""), Value::as_str).or_unexpected()?;
        rows.push([
            format!("{} {:02}:{:02}:{:02}", iso_day(at.count), at.hour, at.minute, at.second),
            shown(&row[1]),
            if action.is_empty() { row[2].text().strip_prefix("approval.").or_unexpected()?.to_owned() } else { action.to_owned() },
            own("via").unwrap_or_default(),
            if details.is_empty() { "-".to_owned() } else { details.join(", ") },
        ]);
    }
    if rows.is_empty() {
        out.push(theme.style(texts.get("perm_no_approvals"), Tone::Muted));
        return Ok(out.join("\n"));
    }
    let titles = ["perm_col_date", "perm_col_task", "perm_col_action", "perm_col_via", "perm_col_detail"].map(|key| texts.get(key));
    let tones = [Tone::Muted, Tone::Brass, Tone::Cyan, Tone::Cream, Tone::Cream];
    let styled: Vec<Vec<String>> =
        rows.iter().map(|row| row.iter().zip(tones).map(|(cell, tone)| theme.style(cell, tone)).collect()).collect();
    if let Some(table) = theme.table(&titles, titles.len(), &styled) {
        out.extend(table);
        return Ok(out.join("\n"));
    }
    for [at, task, action, via, detail] in &rows {
        let about = [action.as_str(), via, at].join(&format!(" {} ", theme.safe("·")));
        let look = Row { name_width: 14, name_tone: Tone::Brass, detail_tone: Tone::Cyan };
        out.extend(theme.row(&theme.icon(Icon::Local), task, &about, &look));
        if detail != "-" {
            out.extend(theme.wrap(detail, 4, Tone::Muted));
        }
    }
    Ok(out.join("\n"))
}
