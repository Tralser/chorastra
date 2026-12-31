//! Reading a folder and keeping what it is. Only what changed is read again, and stopping loses nothing.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use serde_json::{Value, json};

use super::{Atlas, Card, Text, opening, portrait, survey};
use crate::code;
use crate::json::parse_python_json;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected};
use crate::send::files::Rules;
use crate::send::hash;
use crate::send::helper::Helper;
use crate::send::{process, project};
use crate::text::{first, length, lines, squeeze};

/// A file that is not longer than this is read whole. Of the others, the start and the names of their parts.
const WHOLE: usize = 9000;
const START: usize = 6000;
const PARTS: usize = 2500;
/// A server of this computer answers several questions together faster than one by one.
const TOGETHER: usize = 2;
/// How often what is learnt is kept.
const EVERY: usize = 10;
/// After this many failures in a row the model is not going to answer.
const PATIENCE: usize = 4;

fn place(home: &Path, project: &str) -> PathBuf {
    project::folder(home, project).join("atlas.now.json")
}

/// How the reading of a folder goes, while a program does it. Deleting its file asks it to stop.
pub fn progress(home: &Path, project: &str) -> Option<Value> {
    let now = parse_python_json(&std::fs::read(place(home, project)).ok()?).ok()?;
    let id = u32::try_from(now["pid"].as_u64()?).ok()?;
    let started = process::started(id)?;
    (now["since"].is_null() || started.is_none() || started == now["since"].as_f64()).then_some(now)
}

pub fn stop(home: &Path, project: &str) -> bool {
    std::fs::remove_file(place(home, project)).is_ok()
}

/// The place where a reading says how it goes.
struct Going {
    path: PathBuf,
    is_stopped: AtomicBool,
}

impl Going {
    fn tell(&self, done: usize, total: usize, file: &str) {
        if done > 0 && !self.path.exists() {
            self.is_stopped.store(true, Ordering::Relaxed);
            return;
        }
        let id = std::process::id();
        let now = json!({"pid": id, "since": process::started(id).flatten(), "done": done, "total": total, "file": file});
        let _ = crate::disk::replace(&self.path, now.to_string().as_bytes());
    }
}

impl Drop for Going {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// What came of reading a folder.
pub struct Learnt {
    pub atlas: Atlas,
    pub files: usize,
    /// How many of them a model read now.
    pub read: usize,
    pub left: Vec<(String, super::Left)>,
    /// What the model said when it could not go on.
    pub why: Option<String>,
    pub is_stopped: bool,
}

/// The parts of a file, and what a model is asked about it.
fn asked(file: &Text, language: &str) -> (String, Value) {
    let body = if length(&file.text) <= WHOLE {
        file.text.clone()
    } else {
        let parts = code::outline(&file.path, &file.text).join(", ");
        format!("{}\n[...]\nIts parts, with their lines: {}", first(&file.text, START), first(&parts, PARTS))
    };
    let words = if language == "English" { "12 single search words" } else { "12 single search words, 6 in Spanish and 6 in English," };
    let text = format!(
        "File {} of a project:\n{body}\n\nDescribe this file for somebody who looks for where something is done.\n\
         \"purpose\": what it does for the person who uses the project and how, in {language}, one sentence of up to 35 words, \
         concrete, naming what is seen on the screen or in the data when there is something.\n\
         \"words\": {words} that somebody could use to ask for what this file does, synonyms included. No questions, and no \
         generic words such as file, code or function.",
        file.path
    );
    let string = json!({"type": "string"});
    let schema = json!({
        "type": "object",
        "properties": {"purpose": string, "words": {"type": "array", "items": string, "maxItems": 12}},
        "required": ["purpose", "words"], "additionalProperties": false,
    });
    (text, schema)
}

/// Read a folder for a project, with a model of this computer if there is one.
pub fn learn(
    home: &Path,
    project: &str,
    folder: &Path,
    helper: Option<&Helper>,
    texts: &'static Texts,
    told: &(dyn Fn(usize, usize, &str) + Sync),
) -> Answer<Learnt> {
    let rules = Rules::read_checked(home)?;
    let found = survey(&rules, folder)?;
    let before = Atlas::read(home, project).filter(|before| before.folder == folder).unwrap_or_default();
    let mut atlas = Atlas {
        folder: folder.to_path_buf(),
        at: crate::clock::now(),
        model: helper.map(|helper| helper.name.clone()).unwrap_or(before.model),
        portrait: before.portrait,
        ..Atlas::default()
    };
    let mut waiting: Vec<&Text> = Vec::new();
    let worth: std::collections::HashSet<&str> = portrait::worth(&found.texts).iter().map(|file| file.path.as_str()).collect();
    let mut is_same = !atlas.portrait.is_null() && before.cards.len() == found.texts.len();
    for file in &found.texts {
        let seen = hash::short(&file.text);
        let known = before.cards.get(&file.path);
        let is_known = known.is_some_and(|card| card.seen == seen);
        is_same &= is_known;
        // A card without words was written without a model.
        if helper.is_some() && worth.contains(file.path.as_str()) && !(is_known && known.is_some_and(|card| !card.words.is_empty())) {
            waiting.push(file);
        }
        let card = match known {
            // What a model said of a file still says more than nothing after a change.
            Some(card) if is_known || !card.words.is_empty() => {
                Card { seen: if is_known { seen } else { String::new() }, lines: lines(&file.text).len(), ..card.clone() }
            }
            _ => Card { seen, lines: lines(&file.text).len(), purpose: first(&opening(file), 200).to_owned(), words: String::new() },
        };
        atlas.cards.insert(file.path.clone(), card);
    }
    if !is_same {
        let plain = portrait::plain(&found.texts, &atlas.cards);
        atlas.portrait = plain;
    }
    let keep = |atlas: &Atlas| atlas.save(home, project).map_err(|error| crate::outcome::Stop::failed(texts, error));
    keep(&atlas)?;
    let (files, total) = (found.texts.len(), waiting.len());
    let mut out = Learnt { atlas, files, read: 0, left: found.left, why: None, is_stopped: false };
    let Some(helper) = helper.filter(|_| total > 0 || !is_same || out.atlas.portrait["by"].is_null()) else { return Ok(out) };

    let going = Going { path: place(home, project), is_stopped: AtomicBool::new(false) };
    going.tell(0, total, "");
    let language = if texts.is_spanish() { "Spanish" } else { "English" };
    let (next, done, failures) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let shared = Mutex::new((&mut out, None::<std::io::Error>));
    std::thread::scope(|scope| {
        for _ in 0..TOGETHER.min(total) {
            scope.spawn(|| {
                while !going.is_stopped.load(Ordering::Relaxed) && failures.load(Ordering::Relaxed) < PATIENCE {
                    let Some(file) = waiting.get(next.fetch_add(1, Ordering::Relaxed)) else { break };
                    let (text, schema) = asked(file, language);
                    let said = helper.fill(&text, &schema, 8192, 400, texts);
                    let count = done.fetch_add(1, Ordering::Relaxed) + 1;
                    let mut held = shared.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    let (out, broken) = &mut *held;
                    match said {
                        Ok(said) => {
                            failures.store(0, Ordering::Relaxed);
                            let words =
                                said["words"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(" ");
                            if let (Some(purpose), Some(card)) = (said["purpose"].as_str(), out.atlas.cards.get_mut(&file.path)) {
                                card.purpose = first(&squeeze(purpose), 400).to_owned();
                                card.words = first(&squeeze(&words), 300).to_owned();
                                card.seen = hash::short(&file.text);
                                out.read += 1;
                            }
                        }
                        Err(why) => {
                            failures.fetch_add(1, Ordering::Relaxed);
                            out.why = Some(why);
                        }
                    }
                    if count.is_multiple_of(EVERY) && broken.is_none() {
                        *broken = out.atlas.save(home, project).err();
                    }
                    drop(held);
                    going.tell(count, total, &file.path);
                    told(count, total, &file.path);
                }
            });
        }
    });
    if let Some(error) = shared.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner).1 {
        return Err(crate::outcome::Stop::failed(texts, error));
    }
    out.is_stopped = going.is_stopped.load(Ordering::Relaxed);
    if out.read > 0 {
        out.why = out.why.filter(|_| failures.load(Ordering::Relaxed) >= PATIENCE);
    }
    if !out.is_stopped && out.why.is_none() {
        let (text, schema) = portrait::question(&found.texts, &out.atlas.cards, language, 36_000);
        match helper.fill(&text, &schema, 16_384, 1500, texts) {
            Ok(said) => {
                out.atlas.portrait = portrait::told(portrait::plain(&found.texts, &out.atlas.cards), &said, &out.atlas.cards);
                out.atlas.portrait["by"] = helper.name.clone().into();
            }
            Err(why) => out.why = Some(why),
        }
    }
    out.atlas.save(home, project).ok().or_unexpected()?;
    Ok(out)
}
