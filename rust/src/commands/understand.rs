//! `chorastra understand`: learn what a folder is, and see which code would go with a question about it.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;

use super::ask::Notes;
use super::given::Given;
use super::print;
use crate::atlas::{self, Atlas, Left, find, learn, portrait};
use crate::chats::is_name;
use crate::json::pretty;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::files::{Rules, real};
use crate::send::helper::Helper;
use crate::session::Session;
use crate::term::{Theme, Tone};

pub fn understand(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let known = [
        ("--project", "project", true),
        ("--question", "question", true),
        ("--model", "model", true),
        ("--no-model", "no_model", false),
        ("--stop", "stop", false),
        ("--json", "json", false),
    ];
    let given = Given::parse(words, 0..=1, &known).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let project = given.one("project").unwrap_or("general");
    if !is_name(project) {
        return Err(Stop::refuse(texts, "cli_ficha_err_project", &[]));
    }
    let theme = Theme::for_stdout(plain);
    if given.has("stop") {
        let key = if learn::stop(home, project) { "understand_stopping" } else { "understand_idle" };
        return Ok(print(&theme.wrap(texts.get(key), 2, Tone::Muted).join("\n")));
    }
    let before = Atlas::read(home, project);
    let named = given.places.first().filter(|place| !place.is_empty()).map(|place| crate::assistant::expand_user(place));
    let folder: PathBuf = named.or_else(|| before.as_ref().map(|before| before.folder.clone())).unwrap_or_else(|| ".".into());
    let rules = Rules::read_checked(home)?;
    let shown = folder.to_string_lossy().into_owned();
    let folder = real(&folder).filter(|folder| folder.is_dir() && rules.allows(folder));
    let folder = folder.ok_or_else(|| Stop::refuse(texts, "err_understand_folder", &[("path", &shown)]))?;

    if let Some(question) = given.one("question") {
        let survey = atlas::survey(&rules, &folder)?;
        let atlas = before.filter(|before| before.folder == folder).unwrap_or_default();
        let found = find::find(&survey.texts, &atlas, question, find::CODE, false);
        if given.has("json") {
            return Ok(print(&pretty(&json!({"text": found.text, "excerpts": found.excerpts, "others": found.others}))));
        }
        let said = if found.text.is_empty() { texts.get("understand_nothing").to_owned() } else { found.text };
        return Ok(print(&said));
    }

    if learn::progress(home, project).is_some() {
        return Err(Stop::refuse(texts, "err_understand_busy", &[("project", project)]));
    }
    let errors = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &errors, lines: Vec::new() };
    let helper = if given.has("no_model") {
        None
    } else if let Some(name) = given.one("model") {
        let helper = Helper::named(&session, home, name).or_unexpected()?;
        Some(helper.ok_or_else(|| Stop::refuse(texts, "err_understand_model", &[("name", name)]))?)
    } else {
        Helper::any(&session, home).or_unexpected()?
    };
    let helper = helper.filter(|helper| {
        let is_up = helper.is_up();
        if !is_up {
            notes.lines.push(texts.with("understand_model_off", &[("name", &helper.name)]));
        }
        is_up
    });
    notes.say();
    let is_seen = std::io::stderr().is_terminal() && !given.has("json");
    let told = |done: usize, total: usize, file: &str| {
        if is_seen {
            let line = errors.fit(&format!("{done}/{total} {file}"));
            let mut out = std::io::stderr().lock();
            let _ = write!(out, "\r{}{line}\r", errors.clear_line(80)).and_then(|()| out.flush());
        }
    };
    let done = learn::learn(home, project, &folder, helper.as_ref(), texts, &told)?;
    if is_seen && done.read > 0 {
        eprint!("\r{}", errors.clear_line(80));
    }
    let left = |why: Left| done.left.iter().filter(|(_, one)| *one == why).count();
    if given.has("json") {
        return Ok(print(&pretty(&json!({
            "folder": folder.to_string_lossy(), "project": project, "files": done.files, "read": done.read, "portrait": done.atlas.portrait,
            "left": {"private": left(Left::Private), "kind": left(Left::Kind), "size": left(Left::Size)},
            "stopped": done.is_stopped, "error": done.why,
        }))));
    }
    let name = folder.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut out = vec![theme.header(&name, project), String::new()];
    let told = portrait::text(&done.atlas.portrait, usize::MAX);
    out.extend(told.lines().flat_map(|line| theme.wrap(line, 2, Tone::Cream)));
    out.push(String::new());
    let fields = [("files", done.files.to_string()), ("read", done.read.to_string()), ("left", done.left.len().to_string())];
    out.extend(theme.wrap(&texts.with("understand_done", &fields.each_ref().map(|(name, value)| (*name, value.as_str()))), 2, Tone::Muted));
    if let Some(why) = &done.why {
        out.extend(theme.wrap(&texts.with("understand_failed", &[("why", why)]), 2, Tone::Warn));
    }
    Ok(print(&out.join("\n")))
}
