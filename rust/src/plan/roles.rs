//! Who prepares the plans of each project, in order of preference, and who does their steps, in `orquestacion.json`.

use std::io;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::disk;
use crate::json::pretty;
use crate::outcome::{Answer, Defer, Stop, py_repr_str};

const FILE: &str = "orquestacion.json";
const MOST: usize = 8;

pub struct Roles {
    pub chain: Vec<String>,
    pub executors: Vec<String>,
}

fn is_valid_name(name: &str) -> bool {
    (1..=20).contains(&name.len()) && name.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'))
}

fn check_project(home: &Path, project: &str) -> Answer<()> {
    let mut chars = project.chars();
    let is_word = |ch: char| ch == '_' || ch.is_alphanumeric();
    let first_ok = chars.next().is_some_and(is_word);
    let rest_ok = chars.all(|ch| is_word(ch) || matches!(ch, ' ' | '.' | ':' | '-'));
    if !first_ok || !rest_ok || project.chars().count() > 60 {
        let shown = py_repr_str(project).defer()?;
        return Err(Stop::install(home, "err_project", &[("name", &shown)]));
    }
    Ok(())
}

fn check_list(home: &Path, names: &[&str], field: &str, known: Option<&[&str]>) -> Answer<Vec<String>> {
    if names.is_empty() {
        return Err(Stop::install(home, "err_names_empty", &[("field", field)]));
    }
    if names.len() > MOST {
        return Err(Stop::install(home, "err_names_count", &[("field", field), ("limit", &MOST.to_string())]));
    }
    let mut seen = Vec::with_capacity(names.len());
    for &name in names {
        if !is_valid_name(name) {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_names_invalid", &[("field", field), ("name", &shown)]));
        }
        if seen.contains(&name) {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_names_repeated", &[("field", field), ("name", &shown)]));
        }
        if let Some(known) = known
            && !known.contains(&name)
        {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_names_unknown", &[("field", field), ("name", &shown)]));
        }
        seen.push(name);
    }
    Ok(seen.into_iter().map(str::to_owned).collect())
}

fn check_json_list(home: &Path, value: &Value, field: &str) -> Answer<Vec<String>> {
    let Some(items) = value.as_array() else {
        return Err(Stop::install(home, "err_names_list", &[("field", field)]));
    };
    if items.is_empty() {
        return Err(Stop::install(home, "err_names_empty", &[("field", field)]));
    }
    if items.len() > MOST {
        return Err(Stop::install(home, "err_names_count", &[("field", field), ("limit", &MOST.to_string())]));
    }
    let mut seen = Vec::with_capacity(items.len());
    for item in items {
        let Some(name) = item.as_str().filter(|name| is_valid_name(name)) else {
            let shown = match item {
                Value::String(s) => py_repr_str(s).defer()?,
                Value::Null => "None".into(),
                Value::Bool(b) => if *b { "True" } else { "False" }.into(),
                other => other.to_string(),
            };
            return Err(Stop::install(home, "err_names_invalid", &[("field", field), ("name", &shown)]));
        };
        if seen.contains(&name) {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_names_repeated", &[("field", field), ("name", &shown)]));
        }
        seen.push(name);
    }
    Ok(seen.into_iter().map(str::to_owned).collect())
}

fn read_checked(home: &Path) -> Answer<Map<String, Value>> {
    let path = home.join(FILE);
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = std::fs::read(&path).defer()?;
    let value: Value = serde_json::from_slice(&raw).defer()?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(Stop::install(home, "err_orq_object", &[])),
    }
}

impl Roles {
    /// The ones of a project, or the usual ones.
    pub fn of(home: &Path, project: &str) -> Option<Self> {
        Self::of_checked(home, project).ok()
    }

    /// Checked version of `Roles::of` matching `orchestration.get`.
    pub fn of_checked(home: &Path, project: &str) -> Answer<Self> {
        check_project(home, project)?;
        let all = read_checked(home)?;
        let mut chain: Vec<String> = ["claude", "codex", "agy", "ollama"].into_iter().map(str::to_owned).collect();
        let mut executors: Vec<String> = ["agy", "ollama"].into_iter().map(str::to_owned).collect();
        let Some(entry) = all.get(project).filter(|entry| !entry.is_null()) else {
            return Ok(Roles { chain, executors });
        };
        let Some(own) = entry.as_object() else {
            let shown = py_repr_str(project).defer()?;
            return Err(Stop::install(home, "err_orq_entry", &[("name", &shown)]));
        };
        if let Some(val) = own.get("cadena") {
            chain = check_json_list(home, val, "cadena")?;
        }
        if let Some(val) = own.get("ejecutores") {
            executors = check_json_list(home, val, "ejecutores")?;
        }
        Ok(Roles { chain, executors })
    }

    /// Change them for a project, only to providers that exist. Nothing when they are not right.
    pub fn change(
        home: &Path,
        project: &str,
        chain: Option<&[&str]>,
        executors: Option<&[&str]>,
        known: &[&str],
    ) -> Option<io::Result<()>> {
        Self::change_checked(home, project, chain, executors, known).ok()
    }

    /// Checked version of `Roles::change` matching `orchestration.set_`.
    pub fn change_checked(
        home: &Path,
        project: &str,
        chain: Option<&[&str]>,
        executors: Option<&[&str]>,
        known: &[&str],
    ) -> Answer<io::Result<()>> {
        check_project(home, project)?;
        let now = Self::of_checked(home, project)?;
        let new_chain = match chain {
            Some(list) => check_list(home, list, "cadena", Some(known))?,
            None => now.chain,
        };
        let new_executors = match executors {
            Some(list) => check_list(home, list, "ejecutores", Some(known))?,
            None => now.executors,
        };
        let mut all = read_checked(home)?;
        all.insert(project.to_owned(), json!({"cadena": new_chain, "ejecutores": new_executors}));
        Ok(disk::replace(&home.join(FILE), (pretty(&Value::Object(all)) + "\n").as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_few_different_names_are_right() {
        let home = std::env::temp_dir();
        assert_eq!(check_list(&home, &["claude", "qwen-4b"], "cadena", None).unwrap(), ["claude", "qwen-4b"]);
        let many: Vec<String> = (0..9).map(|n| format!("m{n}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(check_list(&home, &many[..8], "cadena", None).is_ok());
        for wrong in [&[][..], &many, &["a", "b", "a"], &["Claude"], &[""], &["a b"], &["abcdefghijklmnopqrstu"]] {
            assert!(matches!(check_list(&home, wrong, "cadena", None), Err(Stop::Refuse(_))), "{wrong:?}");
        }
    }
}
