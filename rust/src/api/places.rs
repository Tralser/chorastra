//! The folders and the files that the window offers to choose from.

use crate::assistant;
use crate::config;
use crate::messages::Texts;
use crate::outcome::OrUnexpected;
use crate::send::files;
use crate::skills;
use crate::text;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

const FOLDER_LIMIT: usize = 500;
const MENTION_LIMIT: usize = 15;
const GIT_PATIENCE: Duration = Duration::from_secs(15);
const EXCLUDED_PARTS: [&str; 4] = [".git", ".state", "node_modules", "__pycache__"];
const BASE_MENTIONS: [(&str, &str, &str); 3] =
    [("@diff", "diff", "mention_desc_diff"), ("@staged", "staged", "mention_desc_staged"), ("@map", "map", "mention_desc_map")];

pub fn folders(home: &Path, path: &str) -> super::ApiAnswer<Value> {
    config::checked(home)?;
    let texts = Texts::of(config::language(home));
    let user = skills::user_home().or_unexpected()?;
    let target = if path.is_empty() { user.clone() } else { assistant::expand_user(path) };
    let base = if target.is_dir() { files::real(&target) } else { None };
    let Some(base) = base.filter(|p| p.is_dir()) else {
        return Err(super::ApiErr::bad(texts, "cmd_dir_missing", &[]));
    };
    let rules = files::Rules::read_checked(home)?;
    if !rules.allows(&base) || rules.is_private(&base) {
        return Err(super::ApiErr::bad(texts, "sec_dir_protected", &[]));
    }
    let mut names = match subfolders(&base) {
        Ok(names) => names,
        Err(error) => return Err(super::ApiErr::bad(texts, "cmd_dir_unreadable", &[("reason", &error.to_string())])),
    };
    names.sort_by_cached_key(|name| name.to_lowercase());
    let more = names.len() > FOLDER_LIMIT;
    names.truncate(FOLDER_LIMIT);
    let parent = match base.parent().filter(|parent| *parent != base.as_path()) {
        Some(parent) => Some(parent.to_str().or_unexpected()?),
        None => None,
    };
    Ok(json!({
        "path": base.to_str().or_unexpected()?,
        "parent": parent,
        "dirs": names,
        "more": more,
        "home": user.to_str().or_unexpected()?,
        "roots": roots(),
    }))
}

pub fn mentions(home: &Path, session_texts: &Texts, folder: &str, query: &str) -> super::ApiAnswer<Value> {
    let resolved = resolve_folder(home, folder)?;
    let filter = query.trim_matches(text::is_space).trim_start_matches('@').to_lowercase();
    let mut items = Vec::with_capacity(MENTION_LIMIT);
    for (value, kind, key) in BASE_MENTIONS {
        if filter.is_empty() || value.contains(&filter) {
            items.push(json!({
                "value": value,
                "kind": kind,
                "label": value,
                "desc": session_texts.get(key),
            }));
        }
    }
    let has_repository = resolved.is_some();
    let rules = files::Rules::read_checked(home)?;
    let folder = resolved.as_ref().map(|(folder, _)| folder.as_path());
    for skill in skills::all(home, folder, &rules, session_texts) {
        let value = format!("@skill:{}", skill.name);
        if !filter.is_empty() && (skill.name.starts_with(&filter) || value[1..].starts_with(&filter)) {
            items.push(json!({"value": value, "kind": "skill", "label": value, "desc": skill.about}));
        }
    }
    if let Some((repository, rules)) = resolved {
        let file_filter = if let Some(rest) = filter.strip_prefix("file:") {
            rest
        } else if filter == "file" {
            ""
        } else {
            filter.as_str()
        };
        append_tracked_files(&repository, &rules, file_filter, session_texts.get("mention_desc_file"), &mut items);
    }
    items.truncate(MENTION_LIMIT);
    Ok(json!({
        "items": items,
        "has_repo": has_repository,
    }))
}

fn subfolders(base: &Path) -> std::io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        // The links to a folder are folders too.
        if !entry.file_type()?.is_dir() && !entry.path().is_dir() {
            continue;
        }
        if let Ok(name) = entry.file_name().into_string()
            && !name.starts_with('.')
        {
            names.push(name);
        }
    }
    Ok(names)
}

fn roots() -> Vec<String> {
    if !cfg!(windows) {
        return vec!["/".to_owned()];
    }
    ('A'..='Z').map(|letter| format!("{letter}:\\")).filter(|drive| Path::new(drive).is_dir()).collect()
}

fn resolve_folder(home: &Path, folder: &str) -> super::ApiAnswer<Option<(PathBuf, files::Rules)>> {
    let trimmed = folder.trim_matches(text::is_space);
    if trimmed.is_empty() {
        return Ok(None);
    }
    let candidate = assistant::expand_user(trimmed);
    if !candidate.is_dir() {
        return Ok(None);
    }
    let rules = files::Rules::read_checked(home)?;
    let Some(resolved) = files::real(&candidate) else { return Ok(None) };
    Ok(rules.allows(&resolved).then_some((resolved, rules)))
}

fn append_tracked_files(repository: &Path, rules: &files::Rules, file_filter: &str, description: &str, items: &mut Vec<Value>) {
    let Some(answer) = files::git(repository, &["ls-files"], GIT_PATIENCE).filter(|answer| answer.code == Some(0)) else {
        return;
    };
    for line in text::lines(&answer.output) {
        if items.len() >= MENTION_LIMIT {
            break;
        }
        let relative = line.trim_matches(text::is_space);
        if relative.is_empty() || (!file_filter.is_empty() && !relative.to_lowercase().contains(file_filter)) {
            continue;
        }
        if is_excluded(relative) {
            continue;
        }
        let full = repository.join(relative);
        if full.is_symlink() || !rules.allows(&full) || rules.is_private(&full) {
            continue;
        }
        let value = format!("@file:{relative}");
        items.push(json!({
            "value": &value,
            "kind": "file",
            "label": &value,
            "desc": description,
        }));
    }
}

fn is_excluded(relative: &str) -> bool {
    Path::new(relative).iter().any(|part| {
        let clean = part.to_string_lossy().trim_end_matches([' ', '.']).to_uppercase().to_lowercase();
        EXCLUDED_PARTS.contains(&clean.as_str())
    })
}
