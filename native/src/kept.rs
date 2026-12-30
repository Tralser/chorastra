//! What the window remembers from one time to the next: how it looks, how it tells that something ended, and the folder of each
//! project. The program itself does not use any of it.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::acts::Attachment;

const NAME: &str = "window.json";
const DRAFTS: &str = "drafts";
const DRAFTS_MAX: usize = 40;
const DRAFT_MAX: usize = 40_000;

#[derive(Default)]
pub struct Kept {
    path: PathBuf,
    all: Map<String, Value>,
    /// The last change could not be written: another program had the file.
    pub is_late: bool,
}

impl Kept {
    /// A file that is not there or cannot be read is a window that is opened for the first time.
    pub fn read(home: &Path) -> Self {
        let path = home.join(NAME);
        let all = std::fs::read(&path).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        Self { path, all, is_late: false }
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.all.get(name) == Some(&Value::Bool(true))
    }

    pub fn word(&self, name: &str) -> &str {
        self.all.get(name).and_then(Value::as_str).unwrap_or_default()
    }

    pub fn keep(&mut self, name: &str, value: impl Into<Value>) {
        let value = value.into();
        if self.all.get(name) != Some(&value) {
            self.all.insert(name.to_owned(), value);
            self.write();
        }
    }

    /// The folder where the agents of a project work.
    pub fn folder(&self, project: &str) -> Option<PathBuf> {
        self.all.get("folders")?.get(project)?.as_str().map(PathBuf::from)
    }

    pub fn keep_folder(&mut self, project: &str, folder: &Path) {
        let mut folders = self.all.get("folders").filter(|folders| folders.is_object()).cloned().unwrap_or_else(|| json!({}));
        folders[project] = folder.to_string_lossy().into();
        self.keep("folders", folders);
    }

    /// What was being written in a chat, and what went with it. The chats that do not exist yet share one for each project.
    pub fn draft(&self, project: &str, session: &str) -> Option<(String, Vec<Attachment>)> {
        let found = self.all.get(DRAFTS)?.get(project)?.get(session)?;
        let word = |value: &Value| value.as_str().map(str::to_owned);
        let attached = found["attached"].as_array().into_iter().flatten();
        let attached = attached
            .filter_map(|one| Some(Attachment { id: word(&one["id"])?, name: word(&one["name"])?, is_image: one["is_image"] == true }));
        Some((word(&found["text"])?, attached.collect()))
    }

    /// Without a text or anything else, it is forgotten.
    pub fn keep_draft(&mut self, project: &str, session: &str, text: &str, attached: &[Attachment]) {
        let mut drafts = self.all.get(DRAFTS).and_then(Value::as_object).cloned().unwrap_or_default();
        let own = drafts.entry(project).or_insert_with(|| json!({}));
        let Some(own) = own.as_object_mut() else { return };
        if text.trim().is_empty() && attached.is_empty() {
            own.remove(session);
        } else {
            let attached: Vec<Value> =
                attached.iter().map(|one| json!({"id": one.id, "name": one.name, "is_image": one.is_image})).collect();
            let text: String = text.chars().take(DRAFT_MAX).collect();
            own.insert(session.to_owned(), json!({"text": text, "attached": attached, "at": crate::clock::now()}));
        }
        drafts.retain(|_, own| own.as_object().is_some_and(|own| !own.is_empty()));
        // The oldest ones make room for the new ones.
        let time = |draft: &Value| draft["at"].as_f64().unwrap_or_default();
        while drafts.values().filter_map(Value::as_object).map(Map::len).sum::<usize>() > DRAFTS_MAX {
            let all = drafts
                .iter()
                .flat_map(|(project, own)| own.as_object().into_iter().flatten().map(move |(name, draft)| (project, name, draft)));
            let oldest =
                all.min_by(|one, other| time(one.2).total_cmp(&time(other.2))).map(|(project, name, _)| (project.clone(), name.clone()));
            let Some((project, name)) = oldest else { break };
            drafts[&project].as_object_mut().map(|own| own.remove(&name));
        }
        self.keep(DRAFTS, drafts);
    }

    /// The chats with something that is being written, of a project.
    pub fn has_draft(&self, project: &str, session: &str) -> bool {
        self.all.get(DRAFTS).is_some_and(|drafts| drafts[project].get(session).is_some())
    }

    /// Losing one of these does not matter, so a full disk is not worth a warning.
    pub fn write(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let written = serde_json::to_vec_pretty(&self.all).map(|text| crate::disk::replace(&self.path, &text));
            self.is_late = !matches!(written, Ok(Ok(_)));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_there_the_next_time() {
        let home = std::env::temp_dir().join(format!("chorastra-native-kept-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut kept = Kept::read(&home);
        assert!(!kept.is_on("sings") && kept.word("sky").is_empty() && kept.folder("garden").is_none());
        kept.keep("sings", true);
        kept.keep("sky", "brass");
        kept.keep_folder("garden", Path::new("beds"));
        kept.keep_folder("kitchen", Path::new("pans"));
        let kept = Kept::read(&home);
        assert!(kept.is_on("sings") && kept.word("sky") == "brass");
        assert_eq!(kept.folder("garden").as_deref(), Some(Path::new("beds")));
        let mut kept = kept;
        let picture = Attachment { id: "f1".into(), name: "a.png".into(), is_image: true };
        kept.keep_draft("garden", "", "half a thought", std::slice::from_ref(&picture));
        let next = Kept::read(&home);
        assert_eq!(next.draft("garden", ""), Some(("half a thought".into(), vec![picture])));
        assert!(next.has_draft("garden", "") && !next.has_draft("garden", "one") && !next.has_draft("choir", ""));
        (0..DRAFTS_MAX).for_each(|at| kept.keep_draft("choir", &at.to_string(), "x", &[]));
        assert!(!kept.has_draft("garden", "") && kept.has_draft("choir", "0"));
        kept.keep_draft("choir", "0", " ", &[]);
        assert!(kept.draft("choir", "0").is_none());
        std::fs::write(home.join(NAME), "[1").unwrap();
        assert!(!Kept::read(&home).is_on("sings"));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
