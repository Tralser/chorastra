//! Bringing the brief of a project up to date, with a model of this computer when there is one.

use std::collections::HashSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::mpsc::channel;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use super::news::{self, Event, News};
use super::{DONE, MAX, Saved, comparable, lost, parse, propose, render, save, section, told};
use crate::config::owner_rules;
use crate::db::{Db, Error};
use crate::disk::unique;
use crate::json::is_set;
use crate::send::client::local_model;
use crate::send::local;
use crate::send::project::{folder, read};
use crate::send::store::{add_to_meta, change};
use crate::session::Session;
use crate::text::{first, fold, is_blank, is_space, length, lines};

const REQUEST: &str = "Update the project brief using the supplied turns and previous brief.
Return only the brief in Markdown. Keep the content in its primary language and use these exact headings:

## Goal
## Decisions
## Done
## Pending
## Key files
## Rules

Use only the supplied material. Preserve existing decisions and rules.
Move completed items from Pending to Done. Use short bullets.
Keep the brief within";
const PATIENCE: Duration = Duration::from_secs(180);
/// How much of each objective and answer the model reads.
const PART: usize = 1500;
/// A new brief that loses more than this waits for the user.
const LOSS: f64 = 0.2;
/// After this long, whoever was updating it is gone.
const ABANDONED: Duration = Duration::from_secs(600);

/// Only one program at a time changes a brief.
struct Lock<'a> {
    db: &'a Db,
    path: PathBuf,
    mark: String,
}

impl<'a> Lock<'a> {
    /// Inside, nothing when somebody else has it.
    fn take(db: &'a Db, folder: &Path) -> Result<Option<Self>, Error> {
        let failed = |error: std::io::Error| Error::new(error.to_string());
        std::fs::create_dir_all(folder).map_err(failed)?;
        let (path, mark) = (folder.join("ficha.lock"), unique().map_err(failed)?);
        // The database makes them take turns to replace an abandoned one.
        let is_taken = change(db, || {
            let age = std::fs::metadata(&path).and_then(|about| about.modified()).ok().map(|at| at.elapsed().unwrap_or_default());
            if age.is_some_and(|age| age >= ABANDONED) {
                let _ = std::fs::remove_file(&path);
            }
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            match options.open(&path).and_then(|mut file| file.write_all(mark.as_bytes())) {
                Ok(()) => Ok(true),
                Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
                Err(error) => Err(failed(error)),
            }
        })?;
        Ok(is_taken.then_some(Lock { db, path, mark }))
    }
}

impl Drop for Lock<'_> {
    fn drop(&mut self) {
        let _ = change(self.db, || {
            if std::fs::read(&self.path).is_ok_and(|mark| mark == self.mark.as_bytes()) {
                let _ = std::fs::remove_file(&self.path);
            }
            Ok(())
        });
    }
}

/// The model of this computer that writes briefs, when the settings have one.
struct Writer {
    name: String,
    url: String,
    style: String,
    model: String,
}

impl Writer {
    /// Nothing for settings that the engine has to explain.
    fn of(session: &Session, home: &Path) -> Option<Option<Self>> {
        let setting = ["ficha_resumidor", "session_summarizer"].iter().find_map(|name| session.settings.get(*name));
        let Some(name) =
            setting.map_or(Some(Some("qwen-4b")), |name| if is_set(Some(name)) { name.as_str().map(Some) } else { Some(None) })?
        else {
            return Some(None);
        };
        let Some((url, style, model)) = local_model(session, name) else { return Some(None) };
        let is_excluded = owner_rules(home, "excluded_local_models")?.contains(&model.to_lowercase());
        Some((!is_excluded).then(|| Writer { name: name.to_owned(), url, style, model }))
    }

    fn write(self, before: &str, events: &[&Event], session: &Session) -> Result<String, String> {
        let texts = session.texts;
        let told = |event: &&Event| format!("[{}] {}\nResult: {}", event.kind, first(&event.objective, PART), first(&event.result, PART));
        let turns = events.iter().map(told).collect::<Vec<_>>().join("\n\n");
        let before = if before.is_empty() { "(empty)" } else { before };
        let prompt = format!("{REQUEST} {MAX} characters.\n\nPrevious brief:\n{before}\n\nTurns:\n{turns}");
        let request = json!({"url": self.url, "style": self.style, "model": self.model, "prompt": prompt});
        let (told, answers) = channel();
        // A server that never ends must not keep the brief for itself: the call ends with this program.
        std::thread::spawn(move || told.send(local::ask(&request, texts, |_| ())));
        let late = || local::Failure { class: "unavailable", text: texts.with("err_http_down", &[("detail", "timed out")]) };
        let answer = answers.recv_timeout(PATIENCE).unwrap_or_else(|_| Err(late()));
        let answer = answer.map_err(|failure| format!("{}: {} {}", self.name, failure.class, first(&failure.text, 200)))?;
        static THOUGHTS: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?s)<think>.*?</think>").expect("the pattern is checked by the tests"));
        let sections = parse(&THOUGHTS.replace_all(answer["output"].as_str().unwrap_or_default(), ""));
        if sections.iter().all(String::is_empty) {
            return Err(texts.get("err_brief_summary_empty").to_owned());
        }
        Ok(render(&sections))
    }
}

/// The brief with one more line for each thing that was done.
fn extended(before: &str, events: &[&Event]) -> String {
    let mut sections = parse(before);
    let mut known: HashSet<String> = comparable(before).collect();
    let mut done: Vec<String> = lines(&sections[DONE]).into_iter().map(str::to_owned).collect();
    for event in events {
        let line = told(event.kind, &event.objective);
        if known.insert(fold(&line)) {
            done.push(line);
        }
    }
    sections[DONE] = done.join("\n");
    render(&sections)
}

/// How an update went, as it is told. Nothing when the engine has to do it.
pub fn update(session: &Session, home: &Path, project: &str) -> Option<Result<Value, Error>> {
    let nothing = || json!({"estado": "sin_eventos", "eventos": 0});
    let folder = folder(home, project);
    let writer = Writer::of(session, home)?;
    let before = read(&folder.join("ficha.md"))?.unwrap_or_default();
    if news::of(&session.db, project)?.is_empty() {
        return Some(Ok(nothing()));
    }
    let Some(_lock) = Lock::take(&session.db, &folder).ok()? else { return Some(Ok(json!({"estado": "ocupada", "eventos": 0}))) };
    // Another update may have just ended.
    let news = news::of(&session.db, project)?;
    let before = read(&folder.join("ficha.md"))?.unwrap_or(before);
    if news.is_empty() {
        return Some(Ok(nothing()));
    }
    let events: Vec<&Event> = news.iter().flat_map(|news: &News| &news.events).collect();
    let source = writer.as_ref().map(|writer| format!("local:{}", writer.name));
    let written = writer.map(|writer| writer.write(&before, &events, session)).transpose();
    let (text, source, error) = match written {
        Ok(Some(text)) => (text, source.unwrap_or_default(), None),
        Ok(None) => (extended(&before, &events), "extractivo".to_owned(), None),
        Err(error) => (extended(&before, &events), "extractivo".to_owned(), Some(error.trim_matches(is_space).to_owned())),
    };
    let (state, kept) = if text == before {
        ("igual", Ok(()))
    } else if lost(&before, &text) > LOSS {
        ("propuesta", propose(home, project, &text))
    } else {
        ("aplicada", save(home, project, &text).map(drop))
    };
    let told = json!({"estado": state, "fuente": source});
    let mark = |one: &News| add_to_meta(&session.db, &one.task, "ficha.update", "ficha", &told);
    if let Err(error) = kept.map_err(|error| Error::new(error.to_string())).and_then(|()| news.iter().try_for_each(mark)) {
        return Some(Err(error));
    }
    Some(Ok(json!({"estado": state, "fuente": source, "error": error, "chars": length(&text), "eventos": events.len()})))
}

/// Whether normalizing `text` through `render(parse(text))` drops any non-blank line.
pub fn loses_lines(text: &str) -> bool {
    let written = |text: &str| -> Vec<String> {
        lines(text)
            .into_iter()
            .filter(|line| !is_blank(line))
            .map(|line| {
                section(line).flatten().map_or_else(|| line.trim_matches(is_space).to_owned(), |n| format!("## {}", super::SECTIONS[n].0))
            })
            .collect()
    };
    let mut kept = written(&render(&parse(text)));
    for line in written(text) {
        let Some(pos) = kept.iter().position(|kept| *kept == line) else {
            return true;
        };
        kept.swap_remove(pos);
    }
    false
}

/// Save what the user wrote over the brief that was on the screen. Inside, nothing when it is no longer that one. Nothing
/// when a line would be lost, which the engine explains.
pub fn save_by_hand(session: &Session, home: &Path, project: &str, text: &str, before: &str) -> Option<Option<Saved>> {
    if loses_lines(text) {
        return None;
    }
    let folder = folder(home, project);
    let Some(_lock) = Lock::take(&session.db, &folder).ok()? else { return Some(None) };
    if read(&folder.join("ficha.md"))?.unwrap_or_default() != before {
        return Some(None);
    }
    save(home, project, text).ok().map(Some)
}
