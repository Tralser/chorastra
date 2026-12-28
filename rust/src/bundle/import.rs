//! Adding the bundle of a project to one of this computer. It is cleaned again, because anybody can have made it.

use std::collections::{BTreeMap, HashSet};
use std::io::Cursor;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{FORMAT, USED, VERSION};
use crate::chats::{self, PROJECT, SESSION, is_invalid_name, is_name};
use crate::clean::Cleaner;
use crate::clock::now;
use crate::db::{Cell, Db, Error};
use crate::json::{is_set, line};
use crate::knowledge;
use crate::memory::KINDS;
use crate::messages::Texts;
use crate::outcome::{Answer, Defer, Stop, py_repr_str};
use crate::send::files::{Rules, has_secret};
use crate::send::project::{folder, knowledge_folder};
use crate::send::store::{change, new_id, tell};
use crate::session::Session;
use crate::templates::{NAME_MAX, key};
use crate::text::{first, is_blank, is_printable, is_space, length, one_decimal};
use crate::zip::Reader;
use crate::{brief, disk};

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

/// Add what a bundle has to a project, and tell what was added. Nothing when the engine has to decide, or to say what is
/// wrong with it: no chat, note or template was added then.
pub fn import(session: &Session, home: &Path, raw: &[u8], project: Option<&str>) -> Option<Value> {
    import_checked(session, home, raw, project).ok()
}

/// Checked bundle import matching `bundle.import_bundle` refusal order and messages.
pub fn import_checked(session: &Session, home: &Path, raw: &[u8], project: Option<&str>) -> Answer<Value> {
    let found = Found::read(session.texts, home, raw, project)?;
    change(&session.db, || found.add(&session.db, home)).defer()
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
    let mut zip = Reader::new(Cursor::new(raw)).defer()?;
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
            let shown = py_repr_str(&entry.name).defer()?;
            return Err(zip_err(&format!("unsafe path {shown}")));
        }
        if entry.is_link {
            return Err(zip_err("symlinks are not allowed"));
        }
        if entry.size > CONTENT_MAX {
            return Err(zip_err("uncompressed size limit exceeded"));
        }
        let name = entry.name.clone();
        let data = zip.read(at).defer()?;
        total = total.saturating_add(data.len());
        if total > CONTENT_MAX {
            return Err(zip_err("uncompressed size limit exceeded"));
        }
        if files.insert(name, data).is_some() {
            return Err(Stop::Defer);
        }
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
    if key(name).is_none() {
        return Err(Stop::Defer);
    }
    Ok((trimmed.to_owned(), body.to_owned()))
}

/// One of the usual words, or nothing.
fn one_of(value: Option<&Value>, known: &[&str]) -> Option<String> {
    value.and_then(Value::as_str).filter(|word| known.contains(word)).map(str::to_owned)
}

/// A number, or nothing inside when there is none.
fn number(value: Option<&Value>) -> Option<Option<f64>> {
    value.filter(|value| !value.is_null()).map_or(Some(None), |value| value.as_f64().map(Some))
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
        let manifest_text = std::str::from_utf8(manifest_bytes).defer()?;
        let about: Value = serde_json::from_str(manifest_text).defer()?;
        if !about.is_object() || about["format"] != FORMAT || about["schema_version"] != VERSION {
            return Err(zip_err("unsupported bundle format"));
        }
        let eff_project = project.filter(|p| !p.is_empty()).or_else(|| about["project"].as_str());
        let Some(eff_project) = eff_project else {
            return Err(Stop::Defer);
        };
        if is_invalid_name(eff_project) {
            let shown = py_repr_str(eff_project).defer()?;
            return Err(Stop::install(home, "err_project", &[("name", &shown)]));
        }
        if !is_name(eff_project) {
            return Err(Stop::Defer);
        }
        let mut cleaner = Cleaner::new(home).defer()?;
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
        // Whether a model can be chosen here is for the engine to say.
        if files.contains_key("model_preferences.json") {
            return Err(Stop::Defer);
        }
        let mut document = |name: &str, max: usize| match files.get(name) {
            Some(content) => Some(cleaner.clean(first(std::str::from_utf8(content).ok()?, max))),
            None => Some(String::new()),
        };
        let mut found = Found {
            project: eff_project.to_owned(),
            brief: Some(document("brief.md", brief::MAX).defer()?).filter(|text| !is_blank(text)).unwrap_or_default(),
            instructions: document("instructions.md", INSTRUCTIONS_MAX).filter(|text| length(text) <= INSTRUCTIONS_MAX).defer()?,
            knowledge: Vec::new(),
            notes: Vec::new(),
            chats: Vec::new(),
            templates,
            knowledge_left: 0,
            notes_left: 0,
        };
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
            if !rules.allows(place) || rules.is_private(place) || has_secret(&text) || text.len() > knowledge::FILE_MAX {
                return Err(Stop::Defer);
            }
            found.knowledge.push((name.to_owned(), text));
        }
        let has_prior_docs = !found.brief.is_empty() || !found.instructions.is_empty() || !found.knowledge.is_empty();
        if let Some(content) = files.get("notes.json") {
            let parsed: Value = serde_json::from_str(std::str::from_utf8(content).defer()?).defer()?;
            let Some(items) = parsed.as_array() else {
                return if has_prior_docs { Err(Stop::Defer) } else { Err(zip_err("notes.json must be a list")) };
            };
            for note in items {
                let Value::Object(note) = note else { continue };
                let text = note.get("text").and_then(Value::as_str).filter(|text| !is_blank(text));
                match one_of(note.get("kind"), &KINDS).zip(text) {
                    Some((kind, text)) => found.notes.push((kind, cleaner.clean(text.trim_matches(is_space)))),
                    None => found.notes_left += 1,
                }
            }
        }
        let has_prior_notes = has_prior_docs || !found.notes.is_empty();
        if let Some(content) = files.get("chats.json") {
            let parsed: Value = serde_json::from_str(std::str::from_utf8(content).defer()?).defer()?;
            let Some(items) = parsed.as_array() else {
                return if has_prior_notes { Err(Stop::Defer) } else { Err(zip_err("chats.json must be a list")) };
            };
            for chat in items {
                let Value::Object(chat) = chat else { continue };
                let Some(name) = chat.get("session").and_then(Value::as_str) else { continue };
                if !is_name(name) {
                    if name.is_ascii() {
                        continue;
                    }
                    return Err(Stop::Defer);
                }
                found.chats.push(Chat::read(name, chat, &mut cleaner).defer()?);
            }
        }
        Ok(found)
    }

    fn add(&self, db: &Db, home: &Path) -> Result<Value, Error> {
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

        let moment = |at: f64| one_decimal(at).to_bits();
        let sql = format!("SELECT {SESSION}, objective, created_at FROM tasks WHERE {PROJECT}=? AND {SESSION} IS NOT NULL");
        let mut said: HashSet<(String, String, u64)> = HashSet::new();
        for row in db.query(&sql, &[project.into()])? {
            let at = row[2].number().ok_or_else(|| Error::new("no moment"))?;
            said.insert((row[0].text().to_owned(), row[1].text().to_owned(), moment(at)));
        }
        let (mut turns, mut turns_left) = (0, 0);
        for chat in &self.chats {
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

        let mut templates = 0;
        for (name, body) in &self.templates {
            let key = key(name).ok_or_else(|| Error::new("not a name"))?;
            let sql = "INSERT INTO project_templates VALUES (?, ?, ?, ?) ON CONFLICT(project, name_key) DO NOTHING";
            db.query(sql, &[project.into(), key.as_str().into(), name.as_str().into(), body.as_str().into()])?;
            templates += db.changed()?;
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
            "preferences_added": 0,
            "preferences_skipped": 0,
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

impl Chat {
    fn read(name: &str, about: &Map<String, Value>, cleaner: &mut Cleaner) -> Option<Self> {
        let title = about.get("title").and_then(Value::as_str).filter(|title| !is_blank(title));
        let title = title.map(|title| cleaner.clean(title.trim_matches(is_space)).trim_matches(is_space).to_owned());
        if title.as_ref().is_some_and(|title| !(1..=TITLE_MAX).contains(&length(title))) {
            return None;
        }
        let turns = match about.get("turns").filter(|turns| is_set(Some(turns))) {
            Some(turns) => turns.as_array()?.as_slice(),
            None => &[],
        };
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
        let attempts = match about.get("attempts").filter(|attempts| is_set(Some(attempts))) {
            Some(attempts) => attempts.as_array()?.as_slice(),
            None => &[],
        };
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

    /// The same that the engine leaves when it creates a task and then says how it ended.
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
        let output = match about.get("output").filter(|output| is_set(Some(output))) {
            Some(output) => cleaner.clean(output.as_str()?),
            None => String::new(),
        };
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
            provider: first(about.get("provider")?.as_str()?, 20).to_owned(),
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
