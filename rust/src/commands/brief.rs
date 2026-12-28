//! The brief of a project: reading it, bringing it up to date, its earlier versions, and the one that waits for the user.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use super::given::Given;
use super::print;
use crate::brief;
use crate::chats::{is_invalid_name, is_name};
use crate::json::line;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{decimals, is_space, lines};

const LOOK: Row = Row { name_width: 0, name_tone: Tone::Cream, detail_tone: Tone::Cream };

pub fn brief(words: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let given = Given::parse_raw(words, 1..=2, &[("--version", "version", true), ("--json", "json", false)]).defer()?;
    let action = match given.places.get(1).map(|a| a.trim_matches(is_space)) {
        None | Some("view" | "ver") => "view",
        Some("update" | "actualizar") => "update",
        Some("history" | "historial") => "history",
        Some("accept" | "aceptar") => "accept",
        Some("discard" | "descartar") => "discard",
        _ => return Err(Stop::Defer),
    };
    let project = given.places[0];
    // Pre-ctx() checks match `brief_cli.cmd_ficha`: no config.json or database is touched on refusal.
    if is_invalid_name(project) {
        return Err(Stop::install(home, "cli_ficha_err_project", &[]));
    }
    if !is_name(project) {
        return Err(Stop::Defer);
    }
    if given.one("version").is_some() && action != "view" {
        return Err(Stop::install(home, "cli_ficha_err_version_action", &[]));
    }
    let session = Session::open_checked(home)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    if let Some(version) = given.one("version") {
        if !brief::is_version(version) {
            return Err(Stop::install(home, "err_brief_version", &[]));
        }
        let path = crate::send::project::folder(home, project).join("ficha_hist").join(format!("{version}.md"));
        if !path.exists() {
            return Err(Stop::refuse(texts, "cli_ficha_err_version_missing", &[("version", version), ("project", project)]));
        }
        let text = brief::version(home, project, version).defer()?;
        let told = json!({"proyecto": project, "version": version, "texto": text});
        return Ok(print(&if given.has("json") { line(&told) } else { text }));
    }
    let (told, body) = match action {
        "update" => match brief::update(&session, home, project).defer()? {
            Ok(told) => updated(told, project, texts, &theme),
            Err(_) => return Err(Stop::Defer),
        },
        "history" => history(home, project, texts, &theme).defer()?,
        "accept" => {
            let Some(waiting) = brief::proposal(home, project).defer()? else {
                return Err(Stop::refuse(texts, "cli_ficha_err_no_proposal", &[("project", project)]));
            };
            let saved = brief::save(home, project, &waiting).defer()?;
            let _ = brief::drop_proposal(home, project);
            let told = json!({"estado": "aceptada", "chars": saved.chars, "version": saved.version, "fuente": "propuesta"});
            let fields = [("project", project), ("chars", &saved.chars.to_string())];
            (told, theme.summary(&texts.with("cli_ficha_proposal_accepted", &fields), Tone::Cyan))
        }
        "discard" => {
            if brief::proposal(home, project).defer()?.is_none() {
                return Err(Stop::refuse(texts, "cli_ficha_err_no_proposal", &[("project", project)]));
            }
            brief::drop_proposal(home, project).defer()?;
            let text = texts.with("cli_ficha_proposal_discarded", &[("project", project)]);
            (json!({"estado": "descartada"}), theme.summary(&text, Tone::Cyan))
        }
        _ => view(home, project, texts, &theme).defer()?,
    };
    if given.has("json") {
        return Ok(print(&line(&told)));
    }
    let about = format!("{project} {} {}", theme.separator(), texts.get(&format!("cli_ficha_act_{action}")));
    let out = [vec![theme.header(texts.get("cli_ficha_title"), &about), String::new()], body].concat();
    Ok(print(&out.join("\n")))
}

fn view(home: &Path, project: &str, texts: &Texts, theme: &Theme) -> Option<(Value, Vec<String>)> {
    let (text, waiting) = (brief::text(home, project)?, brief::proposal(home, project)?);
    let mut told = json!({"proyecto": project, "texto": text, "propuesta": waiting});
    let mut out = Vec::new();
    for (name, content) in brief::sections(&text) {
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push(theme.section(texts.get(&format!("cli_ficha_sec_{name}"))));
        for item in lines(&content).into_iter().map(|line| line.trim_matches(is_space)).filter(|line| !line.is_empty()) {
            let item = item.strip_prefix("- ").or_else(|| item.strip_prefix("* ")).unwrap_or(item);
            out.extend(theme.row(&theme.icon(Icon::Local), "", item.trim_matches(is_space), &LOOK));
        }
    }
    if out.is_empty() {
        out.push(theme.nothing(&texts.with("cli_ficha_empty", &[("project", project)])));
    }
    if let Some(waiting) = waiting {
        let lost = brief::lost(&text, &waiting) * 100.0;
        told["borrado_pct"] = lost.into();
        let text = texts.with("cli_ficha_pending_proposal", &[("pct:.1f", &format!("{:.1}", decimals(lost, 1)))]);
        out.push(String::new());
        out.extend(theme.row(&theme.icon(Icon::Warn), "", text.trim_matches(is_space), &Row { detail_tone: Tone::Warn, ..LOOK }));
    }
    Some((told, out))
}

fn history(home: &Path, project: &str, texts: &Texts, theme: &Theme) -> Option<(Value, Vec<String>)> {
    let versions = brief::versions(home, project)?;
    let row = |(name, chars): &(String, usize)| {
        let text = texts.with("version_chars", &[("version", name), ("chars", &chars.to_string())]);
        theme.row(&theme.icon(Icon::Local), "", &text, &LOOK)
    };
    let mut out: Vec<String> = versions.iter().flat_map(row).collect();
    if out.is_empty() {
        out.push(theme.nothing(&texts.with("cli_ficha_no_history", &[("project", project)])));
    }
    Some((versions.iter().map(|(name, chars)| json!({"version": name, "chars": chars})).collect(), out))
}

fn updated(told: Value, project: &str, texts: &Texts, theme: &Theme) -> (Value, Vec<String>) {
    let state = match told["estado"].as_str().unwrap_or_default() {
        "aplicada" => "applied",
        "igual" => "unchanged",
        "ocupada" => "busy",
        "propuesta" => "proposal",
        _ => "no_events",
    };
    let count = told["eventos"].as_i64().unwrap_or_default();
    let mut detail = texts.count("cli_ficha_events", count);
    if let Some(source) = told["fuente"].as_str() {
        let source = if source == "extractivo" { texts.get("cli_ficha_src_extractive") } else { source };
        detail = format!("{source}, {detail}");
    }
    let fields = [("project", project), ("state", texts.get(&format!("cli_ficha_st_{state}"))), ("detail", &detail)];
    let mut text = texts.with("cli_ficha_updated", &fields);
    let error = told["error"].as_str().unwrap_or_default();
    if !error.is_empty() {
        text += &texts.with("cli_ficha_summarizer_err", &[("error", error)]);
    }
    let out = theme.summary(&text, if error.is_empty() { Tone::Cyan } else { Tone::Warn });
    (told, out)
}
