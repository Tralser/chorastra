//! Adding the bundle of a project to one of this computer. It is cleaned again, because anybody can have made it.

use std::collections::{BTreeMap, HashSet};
use std::io::Cursor;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{FORMAT, USED, VERSION};
use crate::chats::{self, PROJECT, SESSION, check_name, is_name};
use crate::clean::Cleaner;
use crate::clock::now;
use crate::db::{Cell, Db, Error};
use crate::json::{is_set, line, parse_python_json};
use crate::knowledge;
use crate::memory::KINDS;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str, py_text};
use crate::plans::{Provider, providers_checked};
use crate::send::files::{Rules, has_secret};
use crate::send::project::{folder, knowledge_folder};
use crate::send::store::{change, new_id, tell};
use crate::session::Session;
use crate::templates::{NAME_MAX, key};
use crate::text::{first, is_blank, is_printable, is_space, length, one_decimal, parse_py_float};
use crate::zip::Reader;
use crate::{brief, disk, preferences};

pub const FILE_MAX: usize = 5 * 1024 * 1024;
const CONTENT_MAX: usize = 10 * 1024 * 1024;
const FILES_MAX: usize = 200;
const INSTRUCTIONS_MAX: usize = 20_000;
const TEMPLATE_MAX: usize = 20_000;
const TITLE_MAX: usize = 80;

/// What the bundle has, already cleaned and checked.
struct Found {
    project: String,
    brief: String,
    instructions: String,
    knowledge: Vec<(String, String)>,
    notes: Vec<(String, String)>,
    chats: Vec<Chat>,
    templates: Vec<(String, String)>,
    preferences: Map<String, Value>,
    knowledge_left: usize,
    notes_left: usize,
}

struct Chat {
    name: String,
    title: Option<String>,
    is_pinned: bool,
    state: Option<String>,
    turns: Vec<Turn>,
}

struct Turn {
    kind: String,
    objective: String,
    status: String,
    created_at: f64,
    updated_at: f64,
    meta: Map<String, Value>,
    attempts: Vec<Attempt>,
}

struct Attempt {
    provider: String,
    model: Option<String>,
    is_simulated: bool,
    status: String,
    started_at: f64,
    ended_at: f64,
    seconds: Option<f64>,
    output: String,
    usage: Map<String, Value>,
    verdict: Map<String, Value>,
}

/// Checked bundle import matching `bundle.import_bundle` refusal order and messages.
pub fn import_checked(session: &Session, home: &Path, raw: &[u8], project: Option<&str>) -> Answer<Value> {
    let known = providers_checked(session, home)?;
    let found = Found::read(session.texts, home, raw, project)?;
    change(&session.db, || found.add(&session.db, home, &known)).map_err(|error| Stop::failed(session.texts, error))
}

/// The files of a bundle by their names, refusing unsafe or oversized archives with Python's exact reasons.
fn unpack(texts: &Texts, raw: &[u8]) -> Answer<BTreeMap<String, Vec<u8>>> {
    let zip_err = |reason: &str| Stop::refuse(texts, "cli_bundle_err_zip", &[("reason", reason)]);
    if raw.is_empty() {
        return Err(zip_err("empty archive"));
    }
    if raw.len() > FILE_MAX {
        return Err(zip_err(&format!("exceeds {FILE_MAX} bytes")));
    }
    let mut zip = Reader::new(Cursor::new(raw)).map_err(|_| zip_err("File is not a zip file"))?;
    if zip.entries.len() > FILES_MAX {
        return Err(zip_err("too many archive entries"));
    }
    let is_sound = |name: &str| {
        !name.is_empty()
            && !name.contains(['\0', '\\', ':'])
            && !name.starts_with('/')
            && name.split('/').all(|part| !matches!(part, "" | "." | ".."))
    };
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    for at in 0..zip.entries.len() {
        let entry = &zip.entries[at];
        if entry.name.ends_with('/') {
            continue;
        }
        if !is_sound(&entry.name) {
            let shown = py_repr_str(&entry.name);
            return Err(zip_err(&format!("unsafe path {shown}")));
        }
        if entry.is_link {
            return Err(zip_err("symlinks are not allowed"));
        }
        if entry.size > CONTENT_MAX {
            return Err(zip_err("uncompressed size limit exceeded"));
        }
        let name = entry.name.clone();
        let data = zip.read(at).map_err(|error| zip_err(&error.to_string()))?;
        total = total.saturating_add(data.len());
        if total > CONTENT_MAX {
            return Err(zip_err("uncompressed size limit exceeded"));
        }
        files.insert(name, data);
    }
    Ok(files)
}

fn check_template_entry(texts: &Texts, name: Option<&str>, body: Option<&str>) -> Answer<(String, String)> {
    let Some(name) = name else {
        return Err(Stop::refuse(texts, "template_invalid_name", &[("limit", &NAME_MAX.to_string())]));
    };
    let trimmed = name.trim_matches(is_space);
    if !(1..=NAME_MAX).contains(&length(trimmed)) || !name.chars().all(is_printable) {
        return Err(Stop::refuse(texts, "template_invalid_name", &[("limit", &NAME_MAX.to_string())]));
    }
    let Some(body) = body else {
        return Err(Stop::refuse(texts, "template_invalid_body", &[("limit", &TEMPLATE_MAX.to_string())]));
    };
    if is_blank(body) || length(body) > TEMPLATE_MAX || body.contains('\0') {
        return Err(Stop::refuse(texts, "template_invalid_body", &[("limit", &TEMPLATE_MAX.to_string())]));
    }
    Ok((trimmed.to_owned(), body.to_owned()))
}

/// One of the usual words, or nothing.
fn one_of(value: Option<&Value>, known: &[&str]) -> Option<String> {
    value.and_then(Value::as_str).filter(|word| known.contains(word)).map(str::to_owned)
}

/// A number, which may come as text, or nothing inside when there is none.
fn number(value: Option<&Value>) -> Option<Option<f64>> {
    match value {
        None | Some(Value::Null) => Some(None),
        Some(Value::String(text)) => parse_py_float(text).filter(|number| number.is_finite()).map(Some),
        Some(value) => value.as_f64().map(Some),
    }
}

/// The items of a list. What cannot have any counts as an empty one, and nothing for a number.
fn items(value: Option<&Value>) -> Option<&[Value]> {
    match value.filter(|value| is_set(Some(value))) {
        Some(Value::Array(items)) => Some(items),
        Some(Value::Number(_) | Value::Bool(_)) => None,
        _ => Some(&[]),
    }
}

/// A moment, or another one when there is none.
fn moment(value: Option<&Value>, other: f64) -> Option<f64> {
    Some(number(value)?.filter(|at| *at != 0.0).unwrap_or(other))
}

impl Found {
    fn read(texts: &Texts, home: &Path, raw: &[u8], project: Option<&str>) -> Answer<Self> {
        let zip_err = |reason: &str| Stop::refuse(texts, "cli_bundle_err_zip", &[("reason", reason)]);
        let files = unpack(texts, raw)?;
        let Some(manifest_bytes) = files.get("manifest.json") else {
            return Err(zip_err("missing manifest.json"));
        };
        let about = parse_python_json(manifest_bytes).map_err(|why| zip_err(&format!("bad manifest: {why}")))?;
        if !about.is_object() || about["format"] != FORMAT || about["schema_version"] != VERSION {
            return Err(zip_err("unsupported bundle format"));
        }
        let eff_project = project.filter(|p| !p.is_empty()).or_else(|| about["project"].as_str()).unwrap_or_default();
        check_name(home, eff_project, "err_project")?;
        let mut cleaner = Cleaner::new(home).or_unexpected()?;
        let mut templates = Vec::new();
        if let Some(content) = files.get("templates.json") {
            let parsed: Value = std::str::from_utf8(content)
                .ok()
                .and_then(|s| serde_json::from_str(s).ok())
                .ok_or_else(|| Stop::refuse(texts, "template_invalid_bundle", &[]))?;
            let Some(items) = parsed.as_array() else {
                return Err(Stop::refuse(texts, "template_invalid_bundle", &[]));
            };
            if items.iter().any(|item| !item.is_object()) {
                return Err(Stop::refuse(texts, "template_invalid_bundle", &[]));
            }
            for item in items {
                let (name, body) =
                    check_template_entry(texts, item.get("name").and_then(Value::as_str), item.get("body").and_then(Value::as_str))?;
                let (clean_name, clean_body) = (cleaner.clean(&name), cleaner.clean(&body));
                templates.push(check_template_entry(texts, Some(&clean_name), Some(&clean_body))?);
            }
        }
        let preferences = files.get("model_preferences.json").and_then(|content| parse_python_json(content).ok());
        let mut document = |name: &str, max: usize| match files.get(name).map(|content| std::str::from_utf8(content)) {
            Some(Ok(text)) => Ok(cleaner.clean(first(text, max))),
            Some(Err(_)) => Err(Stop::install(home, "err_file_utf8", &[])),
            None => Ok(String::new()),
        };
        let mut found = Found {
            project: eff_project.to_owned(),
            brief: Some(document("brief.md", brief::MAX)?).filter(|text| !is_blank(text)).unwrap_or_default(),
            instructions: document("instructions.md", INSTRUCTIONS_MAX)?,
            knowledge: Vec::new(),
            notes: Vec::new(),
            chats: Vec::new(),
            templates,
            preferences: preferences.and_then(|chosen| chosen.as_object().cloned()).unwrap_or_default(),
            knowledge_left: 0,
            notes_left: 0,
        };
        if length(&found.instructions) > INSTRUCTIONS_MAX {
            return Err(Stop::install(home, "err_instructions_size", &[("limit", &INSTRUCTIONS_MAX.to_string())]));
        }
        let rules = Rules::read_checked(home)?;
        for (path, content) in &files {
            let Some(name) = path.strip_prefix("knowledge/") else { continue };
            let is_wanted = !name.contains('/') && !knowledge::is_private_name(name) && knowledge::is_known_kind(name);
            let Some(text) = knowledge::as_text(content).filter(|text| is_wanted && !has_secret(text)) else {
                found.knowledge_left += 1;
                continue;
            };
            let text = cleaner.clean(text);
            let place = Path::new(name);
            if !rules.allows(place) || rules.is_private(place) {
                return Err(Stop::install(home, "sec_credential_file_rejected", &[("name", name)]));
            }
            if text.len() > knowledge::FILE_MAX {
                return Err(Stop::install(home, "err_knowledge_size", &[("limit", &knowledge::FILE_MAX.to_string())]));
            }
            if has_secret(&text) {
                return Err(Stop::install(home, "sec_secret_content_rejected", &[("name", name)]));
            }
            found.knowledge.push((name.to_owned(), text));
        }
        let list = |name: &str| match files.get(name).map(|content| parse_python_json(content)) {
            Some(Ok(Value::Array(items))) => Ok(items),
            Some(Ok(_)) => Err(zip_err(&format!("{name} must be a list"))),
            Some(Err(why)) => Err(zip_err(&format!("bad {name}: {why}"))),
            None => Ok(Vec::new()),
        };
        for note in list("notes.json")?.iter().filter_map(Value::as_object) {
            let text = note.get("text").and_then(Value::as_str).filter(|text| !is_blank(text));
            match one_of(note.get("kind"), &KINDS).zip(text) {
                Some((kind, text)) => found.notes.push((kind, cleaner.clean(text.trim_matches(is_space)))),
                None => found.notes_left += 1,
            }
        }
        for chat in list("chats.json")?.iter().filter_map(Value::as_object) {
            let Some(name) = chat.get("session").and_then(Value::as_str).filter(|name| is_name(name)) else { continue };
            let chat = Chat::read(name, chat, &mut cleaner).ok_or_else(|| zip_err("chats.json has a wrong chat"))?;
            if chat.title.as_ref().is_some_and(|title| !(1..=TITLE_MAX).contains(&length(title))) {
                return Err(Stop::install(home, "err_title_size", &[]));
            }
            found.chats.push(chat);
        }
        Ok(found)
    }

    fn add(&self, db: &Db, home: &Path, known_providers: &[Provider]) -> Result<Value, Error> {
        let project = self.project.as_str();
        let mut known: HashSet<(String, String)> = HashSet::new();
        for row in db.query("SELECT kind, text FROM notes WHERE project=? AND state='active' AND closed_at IS NULL", &[project.into()])? {
            known.insert((row[0].text().to_owned(), row[1].text().to_owned()));
        }
        let mut notes = 0;
        for (kind, text) in &self.notes {
            if known.insert((kind.clone(), text.clone())) {
                let sql = "INSERT INTO notes(kind,text,ref,created_at,project,state,source) VALUES(?,?,NULL,?,?,'active',NULL)";
                db.query(sql, &[kind.as_str().into(), text.as_str().into(), Cell::Real(now()), project.into()])?;
                notes += 1;
            }
        }

        let (turns, turns_left) = add_chats(db, project, &self.chats)?;

        let mut templates = 0;
        for (name, body) in &self.templates {
            let key = key(name).ok_or_else(|| Error::new("not a name"))?;
            let sql = "INSERT INTO project_templates VALUES (?, ?, ?, ?) ON CONFLICT(project, name_key) DO NOTHING";
            db.query(sql, &[project.into(), key.as_str().into(), name.as_str().into(), body.as_str().into()])?;
            templates += db.changed()?;
        }
        let mut preferences = 0;
        for (mode, choice) in &self.preferences {
            if preferences::is_valid(known_providers, project, mode, choice) {
                preferences::save(db, project, mode, choice)?;
                preferences += 1;
            }
        }
        self.write(home).map_err(|error| Error::new(error.to_string()))?;
        Ok(json!({
            "project": project,
            "brief": !self.brief.is_empty(),
            "instructions": !self.instructions.is_empty(),
            "knowledge_added": self.knowledge.len(),
            "knowledge_skipped": self.knowledge_left,
            "notes_added": notes,
            "notes_skipped": self.notes_left + self.notes.len() - notes,
            "sessions_imported": self.chats.len(),
            "turns_added": turns,
            "turns_skipped": turns_left,
            "templates_added": templates,
            "templates_skipped": self.templates.len() as i64 - templates,
            "preferences_added": preferences,
            "preferences_skipped": self.preferences.len() - preferences,
        }))
    }

    fn write(&self, home: &Path) -> std::io::Result<()> {
        if !self.brief.is_empty() {
            brief::save(home, &self.project, &self.brief)?;
        }
        if !self.instructions.is_empty() {
            disk::replace(&folder(home, &self.project).join("instrucciones.md"), self.instructions.as_bytes())?;
        }
        for (name, text) in &self.knowledge {
            let folder = knowledge_folder(home, &self.project).ok_or(std::io::ErrorKind::InvalidInput)?;
            knowledge::keep(&folder, name, text.as_bytes())?;
        }
        Ok(())
    }
}

/// Add some chats without repeating what is already here. Returns how many turns were added, and how many were not.
fn add_chats(db: &Db, project: &str, chats: &[Chat]) -> Result<(usize, usize), Error> {
    let moment = |at: f64| one_decimal(at).to_bits();
    let sql = format!("SELECT {SESSION}, objective, created_at FROM tasks WHERE {PROJECT}=? AND {SESSION} IS NOT NULL");
    let mut said: HashSet<(String, String, u64)> = HashSet::new();
    for row in db.query(&sql, &[project.into()])? {
        let at = row[2].number().ok_or_else(|| Error::new("no moment"))?;
        said.insert((row[0].text().to_owned(), row[1].text().to_owned(), moment(at)));
    }
    let (mut turns, mut turns_left) = (0, 0);
    for chat in chats {
        if let Some(title) = &chat.title {
            chats::rename(db, project, &chat.name, title)?;
        }
        if chat.is_pinned {
            chats::pin(db, project, &chat.name, true)?;
        }
        if let Some(state) = &chat.state {
            chats::put_away(db, project, &chat.name, Some(state))?;
        }
        for turn in &chat.turns {
            if said.insert((chat.name.clone(), turn.objective.clone(), moment(turn.created_at))) {
                turn.add(db, project, &chat.name)?;
                turns += 1;
            } else {
                turns_left += 1;
            }
        }
    }
    Ok((turns, turns_left))
}

/// Add a chat of another program, with the form that a bundle gives to its own. Returns how many of its turns are new.
pub fn bring_chat(session: &Session, home: &Path, project: &str, chat: &Map<String, Value>) -> Answer<usize> {
    check_name(home, project, "err_project")?;
    let name = chat.get("session").and_then(Value::as_str).or_unexpected()?;
    check_name(home, name, "err_chat")?;
    let mut chat = Chat::read(name, chat, &mut Cleaner::new(home).or_unexpected()?).or_unexpected()?;
    // The name that the user has given to it since stays.
    if chats::about(&session.db, project, name).or_unexpected()?.0.is_some() {
        chat.title = None;
    }
    let db = &session.db;
    change(db, || add_chats(db, project, &[chat])).map(|(added, _)| added).map_err(|error| Stop::failed(session.texts, error))
}

impl Chat {
    fn read(name: &str, about: &Map<String, Value>, cleaner: &mut Cleaner) -> Option<Self> {
        let title = about.get("title").and_then(Value::as_str).filter(|title| !is_blank(title));
        let title = title.map(|title| cleaner.clean(title.trim_matches(is_space)).trim_matches(is_space).to_owned());
        let turns = items(about.get("turns"))?;
        let mut out = Chat {
            name: name.to_owned(),
            title,
            is_pinned: about.get("pinned") == Some(&Value::Bool(true)),
            state: one_of(about.get("state"), &["archivado", "eliminado"]),
            turns: Vec::new(),
        };
        for turn in turns {
            if let Some(objective) = turn.get("objective").and_then(Value::as_str) {
                out.turns.push(Turn::read(cleaner.clean(objective), turn.as_object()?, cleaner)?);
            }
        }
        Some(out)
    }
}

impl Turn {
    fn read(objective: String, about: &Map<String, Value>, cleaner: &mut Cleaner) -> Option<Self> {
        let created_at = moment(about.get("created_at"), now())?;
        let updated_at = moment(about.get("updated_at"), created_at)?;
        let mut meta = Map::new();
        if let Some(Value::Object(given)) = about.get("meta") {
            let fields = [
                ("data", &["public", "synthetic", "personal", "work"][..]),
                ("effort", &["none", "low", "medium", "high", "xhigh", "max"]),
                ("verdict", &VERDICTS),
                ("verdict_by", &PEOPLE),
            ];
            meta.extend(fields.iter().filter_map(|(name, known)| Some(((*name).to_owned(), one_of(given.get(*name), known)?.into()))));
            if let Some(audit @ Value::Bool(_)) = given.get("automatic_audit") {
                meta.insert("automatic_audit".into(), audit.clone());
            }
        }
        let attempts = items(about.get("attempts"))?;
        let mut out = Turn {
            kind: one_of(about.get("kind"), &["ask", "council", "critique", "synthesize", "plan"]).unwrap_or_else(|| "ask".into()),
            objective,
            status: one_of(about.get("status"), &["completed", "partial", "failed", "cancelled"]).unwrap_or_else(|| "completed".into()),
            created_at,
            updated_at,
            meta,
            attempts: Vec::new(),
        };
        for attempt in attempts.iter().filter_map(Value::as_object).filter(|attempt| is_set(attempt.get("provider"))) {
            out.attempts.push(Attempt::read(attempt, &out, cleaner)?);
        }
        Some(out)
    }

    /// The same as when a task is created here and then ends.
    fn add(&self, db: &Db, project: &str, chat: &str) -> Result<(), Error> {
        let task = new_id('T')?;
        let mut meta = self.meta.clone();
        meta.extend([("project".to_owned(), project.into()), ("session".to_owned(), chat.into())]);
        let ids = self.attempts.iter().map(|_| new_id('A')).collect::<Result<Vec<_>, _>>()?;
        let mut verdicts = Map::new();
        for (id, attempt) in ids.iter().zip(&self.attempts).filter(|(_, attempt)| !attempt.verdict.is_empty()) {
            verdicts.insert(id.clone(), attempt.verdict.clone().into());
        }
        if !verdicts.is_empty() {
            meta.insert("attempt_verdicts".into(), verdicts.into());
        }
        db.query(
            "INSERT INTO tasks(id,kind,objective,status,created_at,updated_at,meta) VALUES(?,?,?,?,?,?,?)",
            &[
                task.as_str().into(),
                self.kind.as_str().into(),
                self.objective.as_str().into(),
                self.status.as_str().into(),
                Cell::Real(self.created_at),
                Cell::Real(self.updated_at),
                line(&meta.into()).as_str().into(),
            ],
        )?;
        tell(db, "task.created", Some(&task), None, json!({"kind": self.kind}))?;
        for (id, attempt) in ids.iter().zip(&self.attempts) {
            attempt.add(db, &task, id, length(&self.objective))?;
        }
        Ok(())
    }
}

const VERDICTS: [&str; 4] = ["accepted", "rejected", "aceptada", "rechazada"];
const PEOPLE: [&str; 3] = ["human", "claude", "humano"];

impl Attempt {
    fn read(about: &Map<String, Value>, turn: &Turn, cleaner: &mut Cleaner) -> Option<Self> {
        let model = about.get("model").and_then(Value::as_str).map(|model| first(model.trim_matches(is_space), 120));
        let output = cleaner.clean(&py_text(about.get("output")));
        let mut usage = Map::new();
        if let Some(Value::Object(given)) = about.get("usage") {
            usage.extend(USED.iter().filter_map(|name| {
                let count = given.get(*name).filter(|count| count.is_number())?;
                Some(((*name).to_owned(), count.clone()))
            }));
        }
        let mut verdict = Map::new();
        if let Some(Value::Object(given)) = about.get("verdict") {
            let words = [("value", &VERDICTS[..]), ("by", &PEOPLE)];
            verdict.extend(words.iter().filter_map(|(name, known)| Some(((*name).to_owned(), one_of(given.get(*name), known)?.into()))));
            if let Some(note) = given.get("note").and_then(Value::as_str).filter(|note| !is_blank(note)) {
                verdict.insert("note".into(), cleaner.clean(first(note, 1000)).into());
            }
            if let Some(at) = given.get("ts").and_then(Value::as_f64) {
                verdict.insert("ts".into(), at.into());
            }
        }
        const ENDS: [&str; 6] = ["succeeded", "failed", "rate_limited", "timeout", "cancelled", "interrupted"];
        Some(Attempt {
            provider: first(&py_text(about.get("provider")), 20).to_owned(),
            model: model.filter(|model| !model.is_empty()).map(|model| cleaner.clean(model)),
            is_simulated: is_set(about.get("simulated")),
            status: one_of(about.get("status"), &ENDS).unwrap_or_else(|| "succeeded".into()),
            started_at: moment(about.get("started_at"), turn.created_at)?,
            ended_at: moment(about.get("ended_at"), turn.updated_at)?,
            seconds: number(about.get("duration_s"))?,
            output,
            usage,
            verdict,
        })
    }

    fn add(&self, db: &Db, task: &str, id: &str, length: usize) -> Result<(), Error> {
        db.query(
            "INSERT INTO attempts(id,task_id,provider,model,simulated,status,prompt_chars,started_at,ended_at,duration_s,output,usage) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)",
            &[
                id.into(),
                task.into(),
                self.provider.as_str().into(),
                self.model.as_deref().map_or(Cell::Null, Cell::from),
                Cell::Int(self.is_simulated.into()),
                self.status.as_str().into(),
                Cell::Int(length as i64),
                Cell::Real(self.started_at),
                Cell::Real(self.ended_at),
                self.seconds.map_or(Cell::Null, Cell::Real),
                self.output.as_str().into(),
                line(&self.usage.clone().into()).as_str().into(),
            ],
        )?;
        tell(db, "attempt.queued", Some(task), Some(id), json!({"provider": self.provider}))
    }
}
