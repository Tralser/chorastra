//! `chorastra permissions` and `chorastra approvals`: what agents may do, and what the user has decided.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::{count, days, print, shown, value};
use crate::clock::{iso_day, now, on_calendar};
use crate::db::Cell;
use crate::json::{object, python};
use crate::permissions::{TOOLS, name, of, options, read, save};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};

pub fn permissions(args: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let (mut project, mut mode, mut tools, mut limit) = (None, None, None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let slot = match *arg {
            "--mode" => &mut mode,
            "--tools" => &mut tools,
            "--threshold" => &mut limit,
            word => {
                if project.replace(value(word)?).is_some() {
                    return None;
                }
                continue;
            }
        };
        *slot = Some(value(args.next()?)?);
    }
    let texts = Session::open(home)?.texts;
    let project = name(project.unwrap_or("general"))?;
    let all = read(home)?;
    let mut rules = of(&all, project);
    let is_change = mode.or(tools).or(limit).is_some();
    if let Some(mode) = mode {
        let mode = match mode {
            "ask" => "preguntar",
            "read" => "lectura",
            "edit" => "edicion",
            "plan" => "plan",
            _ => return None,
        };
        rules.insert("modo".into(), mode.into());
    }
    if let Some(tools) = tools {
        let chosen: Vec<&str> = tools.split(',').collect();
        let is_all = matches!(tools, "all" | "todas");
        if !is_all && chosen.iter().any(|tool| !TOOLS.contains(tool)) {
            return None;
        }
        rules.insert("herramientas".into(), if is_all { Value::Null } else { chosen.into() });
    }
    if let Some(limit) = limit {
        rules.insert("umbral_tokens".into(), if matches!(limit, "none" | "sin") { Value::Null } else { count(limit)?.into() });
    }
    let theme = Theme::for_stdout(plain);
    let mode = rules.get("modo")?.as_str()?;
    let mode_name = texts.get(match mode {
        "preguntar" => "cli_perm_mode_ask",
        "lectura" => "cli_perm_mode_read",
        "edicion" => "cli_perm_mode_edit",
        "plan" => "cli_perm_mode_plan",
        _ => return None,
    });
    let tools: Option<Vec<&str>> = match rules.get("herramientas")? {
        Value::Null => None,
        tools => Some(tools.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?),
    };
    let tool_names = tools.as_ref().filter(|tools| !tools.is_empty()).map(|tools| tools.join(","));
    let limit = match rules.get("umbral_tokens")? {
        Value::Null => texts.get("no_threshold").to_owned(),
        limit => limit.as_i64()?.to_string(),
    };
    let mut out = vec![theme.header(texts.get("cli_perm_title"), project), String::new()];
    out.extend(theme.pair_at(13, texts.get("cli_perm_label_mode"), mode_name, Tone::Cyan));
    let tool_names = tool_names.as_deref().unwrap_or(texts.get("cli_perm_all_tools"));
    out.extend(theme.pair_at(13, texts.get("cli_perm_label_tools"), tool_names, Tone::Cream));
    out.extend(theme.pair_at(13, texts.get("cli_perm_label_threshold"), &limit, Tone::Cream));
    out.extend([String::new(), theme.section(texts.get("cli_perm_section_flags"))]);
    for client in ["claude", "agy", "codex"] {
        let options = options(client, mode, tools.as_deref().filter(|_| client == "claude"))?;
        let look = Row { name_width: 0, name_tone: Tone::Cream, detail_tone: Tone::Muted };
        out.extend(theme.row(&theme.icon(Icon::Paid), "", &format!("{client}: {}", options.join(" ")), &look));
    }
    if is_change && let Err(error) = save(home, all, project, &rules) {
        eprintln!("Chorastra: {error}");
        return Some(ExitCode::from(1));
    }
    Some(print(&out.join("\n")))
}

pub fn approvals(args: &[&str], session: &Session, theme: &Theme) -> Option<String> {
    let days = match args {
        [] => 7.0,
        ["--days", number] => days(number)?,
        _ => return None,
    };
    let texts = session.texts;
    let mut out = vec![theme.header(texts.get("cli_approvals_title"), texts.get("cli_zero_tokens")), String::new()];
    let sql = "SELECT ts, task_id, type, data FROM events WHERE type LIKE 'approval.%' AND ts>=? ORDER BY ts DESC, seq DESC";
    let mut rows = Vec::new();
    for row in session.db.query(sql, &[Cell::Real(now() - days * 86_400.0)]).ok()? {
        let data = object(&row[3])?;
        let approval = data.get("approval").and_then(Value::as_object).unwrap_or(&data);
        let own = |name: &str| approval.get(name).map(python);
        let at = on_calendar(approval.get("ts").map_or_else(|| row[0].number(), Value::as_f64)?)?;
        let is_detail = |name: &str| !matches!(name, "seq" | "task_id" | "type" | "ts" | "accion" | "via");
        let details: Vec<String> =
            approval.iter().filter(|(name, _)| is_detail(name)).map(|(name, value)| format!("{name}={}", python(value))).collect();
        let action = approval.get("accion").map_or(Some(""), Value::as_str)?;
        rows.push([
            format!("{} {:02}:{:02}:{:02}", iso_day(at.count), at.hour, at.minute, at.second),
            shown(&row[1]),
            if action.is_empty() { row[2].text().strip_prefix("approval.")?.to_owned() } else { action.to_owned() },
            own("via").unwrap_or_default(),
            if details.is_empty() { "-".to_owned() } else { details.join(", ") },
        ]);
    }
    if rows.is_empty() {
        out.push(theme.style(texts.get("perm_no_approvals"), Tone::Muted));
        return Some(out.join("\n"));
    }
    let titles = ["perm_col_date", "perm_col_task", "perm_col_action", "perm_col_via", "perm_col_detail"].map(|key| texts.get(key));
    let tones = [Tone::Muted, Tone::Brass, Tone::Cyan, Tone::Cream, Tone::Cream];
    let styled: Vec<Vec<String>> =
        rows.iter().map(|row| row.iter().zip(tones).map(|(cell, tone)| theme.style(cell, tone)).collect()).collect();
    if let Some(table) = theme.table(&titles, titles.len(), &styled) {
        out.extend(table);
        return Some(out.join("\n"));
    }
    for [at, task, action, via, detail] in &rows {
        let about = [action.as_str(), via, at].join(&format!(" {} ", theme.safe("·")));
        let look = Row { name_width: 14, name_tone: Tone::Brass, detail_tone: Tone::Cyan };
        out.extend(theme.row(&theme.icon(Icon::Local), task, &about, &look));
        if detail != "-" {
            out.extend(theme.wrap(detail, 4, Tone::Muted));
        }
    }
    Some(out.join("\n"))
}
