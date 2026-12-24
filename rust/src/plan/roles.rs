//! Who prepares the plans of each project, in order of preference, and who does their steps, in `orquestacion.json`.

use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::disk;
use crate::json::pretty;

const FILE: &str = "orquestacion.json";
const MOST: usize = 8;

pub struct Roles {
    pub chain: Vec<String>,
    pub executors: Vec<String>,
}

/// The names of a list. Nothing when the engine has to say what is wrong with them.
fn sound(names: &[&str]) -> Option<Vec<String>> {
    let is_name = |name: &str| (1..=20).contains(&name.len()) && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
    let is_new = |(at, name): (usize, &&str)| !names[..at].contains(name);
    let right = (1..=MOST).contains(&names.len()) && names.iter().all(|name| is_name(name)) && names.iter().enumerate().all(is_new);
    right.then(|| names.iter().map(|name| (*name).to_owned()).collect())
}

fn read(home: &Path) -> Option<Map<String, Value>> {
    let path = home.join(FILE);
    if !path.exists() {
        return Some(Map::new());
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

impl Roles {
    /// The ones of a project, or the usual ones.
    pub fn of(home: &Path, project: &str) -> Option<Self> {
        let all = read(home)?;
        let own = all.get(project).filter(|own| !own.is_null()).map_or(Some(None), |own| own.as_object().map(Some))?;
        let list = |field: &str, usual: &[&str]| match own.and_then(|own| own.get(field)) {
            Some(names) => sound(&names.as_array()?.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?),
            None => sound(usual),
        };
        Some(Roles { chain: list("cadena", &["claude", "codex", "agy", "ollama"])?, executors: list("ejecutores", &["agy", "ollama"])? })
    }

    /// Change them for a project, only to providers that exist. Nothing when they are not right.
    pub fn change(
        home: &Path,
        project: &str,
        chain: Option<&[&str]>,
        executors: Option<&[&str]>,
        known: &[&str],
    ) -> Option<io::Result<()>> {
        let now = Roles::of(home, project)?;
        let choose = |new: Option<&[&str]>, now: Vec<String>| match new {
            Some(new) => sound(new).filter(|_| new.iter().all(|name| known.contains(name))),
            None => Some(now),
        };
        let (chain, executors) = (choose(chain, now.chain)?, choose(executors, now.executors)?);
        let mut all = read(home)?;
        all.insert(project.to_owned(), json!({"cadena": chain, "ejecutores": executors}));
        Some(disk::replace(&home.join(FILE), (pretty(&Value::Object(all)) + "\n").as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_few_different_names_are_right() {
        assert_eq!(sound(&["claude", "qwen-4b"]).unwrap(), ["claude", "qwen-4b"]);
        let many: Vec<String> = (0..9).map(|n| format!("m{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(sound(&many[..8]).is_some());
        for wrong in [&[][..], &many, &["a", "b", "a"], &["Claude"], &[""], &["a b"], &["abcdefghijklmnopqrstu"]] {
            assert_eq!(sound(wrong), None, "{wrong:?}");
        }
    }
}
