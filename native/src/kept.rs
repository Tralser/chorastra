//! What the window remembers from one time to the next: how it looks, how it tells that something ended, and the folder of each
//! project. The program itself does not use any of it.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

const NAME: &str = "window.json";

#[derive(Default)]
pub struct Kept {
    path: PathBuf,
    all: Map<String, Value>,
}

impl Kept {
    /// A file that is not there or cannot be read is a window that is opened for the first time.
    pub fn read(home: &Path) -> Self {
        let path = home.join(NAME);
        let all = std::fs::read(&path).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        Self { path, all }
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

    /// Losing one of these does not matter, so a full disk is not worth a warning.
    fn write(&self) {
        if !self.path.as_os_str().is_empty() {
            let _ = serde_json::to_vec_pretty(&self.all).map(|text| crate::disk::replace(&self.path, &text));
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
        std::fs::write(home.join(NAME), "[1").unwrap();
        assert!(!Kept::read(&home).is_on("sings"));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
