//! `chorastra project --export-bundle` and `--import-bundle`: a whole project in one file, to take it elsewhere.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::settings::usual;
use super::{print, said};
use crate::bundle::export::Bundle;
use crate::bundle::import::{FILE_MAX, import};
use crate::disk;
use crate::messages::Texts;
use crate::send::files::{Rules, real};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};

/// Show what the bundle of a project would have, and write it when the user has said yes.
pub fn write(project: &str, to: &str, is_sure: bool, session: &Session, home: &Path, theme: &Theme) -> Option<ExitCode> {
    let bundle = Bundle::of(session, home, project, &[])?;
    let path = usual(Path::new(to));
    if !is_sure {
        return Some(print(&preview(&bundle.preview, Some(&path.to_string_lossy()), session.texts, theme)));
    }
    if path.exists() || bundle.is_empty() {
        return None;
    }
    let content = bundle.pack().ok()?;
    disk::replace(&path, &content).ok()?;
    let fields = [("path", &*path.to_string_lossy()), ("bytes", &content.len().to_string())];
    let mut out = vec![preview(&bundle.preview, None, session.texts, theme), String::new()];
    out.extend(theme.summary(&session.texts.with("cli_bundle_written", &fields), Tone::Cyan));
    Some(print(&out.join("\n")))
}

/// Add the bundle in a file to a project.
pub fn read(project: &str, from: &str, session: &Session, home: &Path, theme: &Theme) -> Option<ExitCode> {
    let (path, rules) = (Path::new(from), Rules::read(home)?);
    let about = path.symlink_metadata().ok()?;
    if !about.is_file() || about.len() > FILE_MAX as u64 || !rules.allows(path) || !rules.allows(&real(path)?) {
        return None;
    }
    let added = import(session, home, &std::fs::read(path).ok()?, Some(project))?;
    let texts = session.texts;
    let count = |name: &str| added[name].to_string();
    let fields = ["knowledge_added", "notes_added", "turns_added", "sessions_imported"].map(count);
    let names = ["knowledge", "notes", "turns", "sessions"];
    let mut fields: Vec<(&str, &str)> = names.into_iter().zip(fields.iter().map(String::as_str)).collect();
    fields.push(("project", project));
    let templates = [("added", &*count("templates_added")), ("skipped", &count("templates_skipped"))];
    let summary = texts.with("cli_bundle_imported_summary", &fields);
    let mut out = vec![said(theme, texts.get("cli_bundle_imported_title"), project, &summary, Tone::Cyan)];
    out.extend(theme.summary(&texts.with("template_bundle_imported", &templates), Tone::Cyan));
    Some(print(&out.join("\n")))
}

fn preview(bundle: &Value, to: Option<&str>, texts: &Texts, theme: &Theme) -> String {
    let count = |part: &str, name: &str| bundle[part][name].as_u64().unwrap_or(0);
    let list = |name: &str| bundle[name].as_array().map_or(&[][..], Vec::as_slice);
    let pair = |label: &str, value: Option<String>| {
        let tone = if value.is_some() { Tone::Cream } else { Tone::Muted };
        theme.pair_at(16, texts.get(label), &value.unwrap_or_else(|| texts.get("cli_bundle_absent").to_owned()), tone)
    };
    let document = |label: &str, part: &str| {
        let is_present = bundle[part]["present"] == true;
        pair(label, is_present.then(|| texts.with("cli_bundle_present_chars", &[("chars", &count(part, "chars").to_string())])))
    };
    let row = |icon: Icon, tone: Tone, name: &Value, about: &str| {
        let look = Row { name_width: 22, name_tone: tone, detail_tone: Tone::Muted };
        theme.row(&theme.icon(icon), name.as_str().unwrap_or_default(), about, &look)
    };

    let mut out = vec![theme.header(texts.get("cli_bundle_preview_title"), bundle["project"].as_str().unwrap_or_default()), String::new()];
    out.extend(document("cli_bundle_brief", "brief"));
    out.extend(document("cli_bundle_instructions", "instructions"));
    let files = list("knowledge");
    let bytes: u64 = files.iter().filter_map(|file| file["bytes"].as_u64()).sum();
    let fields = [("count", &*files.len().to_string()), ("bytes", &bytes.to_string())];
    out.extend(pair("cli_bundle_knowledge", (!files.is_empty()).then(|| texts.with("cli_bundle_knowledge_count", &fields))));
    out.extend(files.iter().flat_map(|file| row(Icon::Local, Tone::Cyan, &file["name"], &format!("{} B", file["bytes"]))));
    let notes = count("notes", "count");
    out.extend(pair("cli_bundle_notes", (notes > 0).then(|| texts.with("cli_bundle_notes_count", &[("count", &notes.to_string())]))));
    let fields = ["sessions", "turns", "answers"].map(|name| (name, count("chats", name).to_string()));
    let fields = fields.each_ref().map(|(name, count)| (*name, count.as_str()));
    out.extend(pair("cli_bundle_chats", (count("chats", "sessions") > 0).then(|| texts.with("cli_bundle_chats_count", &fields))));
    out.extend(pair("template_heading", Some(bundle["templates"].to_string())));

    let (secrets, paths) = (count("redactions", "secrets"), count("redactions", "paths"));
    let (text, tone) = if secrets + paths > 0 {
        (texts.with("cli_bundle_redactions_summary", &[("secrets", &secrets.to_string()), ("paths", &paths.to_string())]), Tone::Warn)
    } else {
        (texts.get("cli_bundle_redactions_clean").to_owned(), Tone::Cyan)
    };
    out.push(String::new());
    out.extend(theme.pair_at(16, texts.get("cli_bundle_redactions"), &text, tone));
    let left_out = list("excluded_knowledge");
    if !left_out.is_empty() {
        out.extend([String::new(), theme.section(texts.get("cli_bundle_excluded"))]);
    }
    out.extend(left_out.iter().flat_map(|file| row(Icon::Warn, Tone::Warn, &file["name"], file["reason"].as_str().unwrap_or_default())));
    if let Some(to) = to {
        out.push(String::new());
        out.extend(theme.summary(&texts.with("cli_bundle_preview_hint", &[("path", to)]), Tone::Muted));
    }
    out.join("\n")
}
