//! What goes in the bundle of a project, and a view of it before it is made.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use super::{FORMAT, USED, VERSION};
use crate::chats::{PROJECT, SESSION, is_name, turns};
use crate::clean::Cleaner;
use crate::clock::now;
use crate::db::{Cell, Db};
use crate::json::{from_cell, is_set, object, pretty};
use crate::knowledge;
use crate::send::files::has_secret;
use crate::send::project::{folder, knowledge_folder, read};
use crate::session::Session;
use crate::text::{decimals, length};
use crate::zip::Writer;

/// What can be left out.
pub const OPTIONAL: [&str; 5] = ["knowledge", "notes", "chats", "templates", "preferences"];

pub struct Bundle {
    pub preview: Value,
    files: BTreeMap<String, Vec<u8>>,
}

impl Bundle {
    pub fn of(session: &Session, home: &Path, project: &str, without: &[&str]) -> Option<Self> {
        if !is_name(project) {
            return None;
        }
        let (db, texts, mut cleaner) = (&session.db, session.texts, Cleaner::new(home)?);
        let has = |part: &str| !without.contains(&part);
        let mut files = BTreeMap::new();
        let mut document = |file: &str, name: &str| {
            let text = cleaner.clean(&read(&folder(home, project).join(file))?.unwrap_or_default());
            if !text.is_empty() {
                files.insert(name.to_owned(), text.clone().into_bytes());
            }
            Some(length(&text))
        };
        let (brief, instructions) = (document("ficha.md", "brief.md")?, document("instrucciones.md", "instructions.md")?);

        let (mut known, mut left_out) = (Vec::new(), Vec::new());
        if has("knowledge") {
            for (name, content) in knowledge_folder(home, project).map_or(Some(Vec::new()), |folder| knowledge::list(&folder).ok())? {
                let text = knowledge::as_text(&content).filter(|_| knowledge::is_known_kind(&name));
                let why = match text {
                    _ if knowledge::is_private_name(&name) => "cli_bundle_excl_credential",
                    None => "cli_bundle_excl_invalid",
                    Some(text) if has_secret(text) => {
                        cleaner.secrets += 1;
                        "cli_bundle_excl_secret"
                    }
                    Some(text) => {
                        let text = cleaner.clean(text);
                        known.push(json!({"name": name, "bytes": text.len()}));
                        files.insert(format!("knowledge/{name}"), text.into_bytes());
                        continue;
                    }
                };
                left_out.push(json!({"name": name, "reason": texts.get(why)}));
            }
        }

        let (mut notes, mut kinds) = (Vec::new(), Map::new());
        if has("notes") {
            let sql = "SELECT kind, text, created_at FROM notes WHERE project = ? AND state = 'active' AND closed_at IS NULL ORDER BY id";
            for row in db.query(sql, &[project.into()]).ok()? {
                let kind = row[0].text();
                notes.push(json!({"kind": kind, "text": cleaner.clean(row[1].text()), "created_at": from_cell(&row[2])?}));
                let count = kinds.get(kind).and_then(Value::as_i64).unwrap_or(0) + 1;
                kinds.insert(kind.to_owned(), count.into());
            }
        }
        let chats = if has("chats") { Chats::of(db, project, &mut cleaner)? } else { Chats::default() };
        let mut templates = Vec::new();
        if has("templates") {
            let sql = "SELECT name, body FROM project_templates WHERE project = ? ORDER BY name_key";
            for row in db.query(sql, &[project.into()]).ok()? {
                templates.push(json!({"name": cleaner.clean(row[0].text()), "body": cleaner.clean(row[1].text())}));
            }
        }
        let mut choices = Map::new();
        if has("preferences") {
            let sql = "SELECT mode, selection FROM project_model_preferences WHERE project = ?";
            for row in db.query(sql, &[project.into()]).ok()? {
                choices.insert(row[0].text().to_owned(), serde_json::from_str(row[1].text()).ok()?);
            }
        }

        let is_empty =
            files.is_empty() && known.is_empty() && notes.is_empty() && chats.list.is_empty() && templates.is_empty() && choices.is_empty();
        let preview = json!({
            "project": project,
            "schema_version": VERSION,
            "brief": {"present": brief > 0, "chars": brief},
            "instructions": {"present": instructions > 0, "chars": instructions},
            "knowledge": known,
            "excluded_knowledge": left_out,
            "notes": {"count": notes.len(), "by_kind": kinds},
            "chats": {"sessions": chats.list.len(), "turns": chats.turns, "answers": chats.answers},
            "templates": templates.len(),
            "preferences": choices.len(),
            "redactions": {"secrets": cleaner.secrets, "paths": cleaner.paths},
            "empty": is_empty,
        });
        let about = json!({
            "format": FORMAT,
            "schema_version": VERSION,
            "project": project,
            "exported_at": decimals(now(), 3),
            "counts": {
                "brief_chars": brief,
                "instructions_chars": instructions,
                "knowledge_files": known.len(),
                "notes": notes.len(),
                "templates": templates.len(),
                "sessions": chats.list.len(),
                "turns": chats.turns,
            },
        });
        let lists = [("notes.json", notes), ("chats.json", chats.list), ("templates.json", templates)];
        let lists = lists.into_iter().map(|(name, list)| (name, Value::Array(list)));
        for (name, value) in lists.chain([("model_preferences.json", Value::Object(choices)), ("manifest.json", about)]) {
            if is_set(Some(&value)) {
                files.insert(name.to_owned(), (pretty(&value) + "\n").into_bytes());
            }
        }
        Some(Bundle { preview, files })
    }

    pub fn is_empty(&self) -> bool {
        self.preview["empty"] == true
    }

    pub fn pack(&self) -> io::Result<Vec<u8>> {
        let mut zip = Writer::new(Vec::new());
        for (name, content) in &self.files {
            zip.add(name, content)?;
        }
        zip.finish()
    }
}

#[derive(Default)]
struct Chats {
    list: Vec<Value>,
    turns: usize,
    answers: usize,
}

impl Chats {
    fn of(db: &Db, project: &str, cleaner: &mut Cleaner) -> Option<Self> {
        let mut out = Chats::default();
        let sql = format!("SELECT DISTINCT {SESSION} AS session FROM tasks WHERE {PROJECT} = ? AND {SESSION} IS NOT NULL ORDER BY session");
        for row in db.query(&sql, &[project.into()]).ok()? {
            let name = row[0].text();
            if name.is_empty() {
                continue;
            }
            let sql = "SELECT title, pinned, estado FROM session_meta WHERE project=? AND session=?";
            let about = db.query(sql, &[project.into(), name.into()]).ok()?.pop().unwrap_or_else(|| vec![Cell::Null; 3]);
            let title = Some(cleaner.clean(about[0].text())).filter(|title| !title.is_empty());
            let mut list = Vec::new();
            for turn in turns(db, project, name)? {
                list.push(out.turn(db, &turn.row, cleaner)?);
                out.turns += 1;
            }
            out.list.push(json!({
                "session": name,
                "title": title,
                "pinned": about[1].int() != 0,
                "state": from_cell(&about[2])?,
                "turns": list,
            }));
        }
        Some(out)
    }

    fn turn(&mut self, db: &Db, row: &[Cell], cleaner: &mut Cleaner) -> Option<Value> {
        let [id, kind, status, objective, meta, created] = row else { return None };
        let meta = object(meta)?;
        let objective = cleaner.clean(objective.text());
        let verdicts = match meta.get("attempt_verdicts").filter(|verdicts| is_set(Some(verdicts))) {
            Some(verdicts) => verdicts.as_object()?.clone(),
            None => Map::new(),
        };
        let sql = "SELECT id, provider, model, simulated, status, duration_s, usage, output, started_at, ended_at \
                   FROM attempts WHERE task_id = ? ORDER BY started_at, id";
        let mut attempts = Vec::new();
        for attempt in db.query(sql, std::slice::from_ref(id)).ok()? {
            let output = cleaner.clean(attempt[7].text());
            self.answers += usize::from(attempt[4].text() == "succeeded" && !output.is_empty());
            let cell = |at: usize| from_cell(&attempt[at]);
            attempts.push(json!({
                "provider": cell(1)?,
                "model": cell(2)?,
                "simulated": attempt[3].int() != 0,
                "status": cell(4)?,
                "duration_s": cell(5)?,
                "started_at": cell(8)?,
                "ended_at": cell(9)?,
                "output": output,
                "usage": only(&object(&attempt[6])?, &USED),
                "verdict": verdicts.get(attempt[0].text()).filter(|verdict| verdict.is_object()),
            }));
        }
        Some(json!({
            "kind": from_cell(kind)?,
            "objective": objective,
            "status": from_cell(status)?,
            "created_at": from_cell(created)?,
            "updated_at": from_cell(created)?,
            "meta": only(&meta, &["data", "effort", "verdict", "verdict_by", "automatic_audit"]),
            "attempts": attempts,
        }))
    }
}

/// Some of the fields, if they have a value.
fn only(fields: &Map<String, Value>, names: &[&str]) -> Map<String, Value> {
    let known = names.iter().filter_map(|name| fields.get(*name).map(|value| ((*name).to_owned(), value.clone())));
    known.filter(|(_, value)| !value.is_null()).collect()
}
