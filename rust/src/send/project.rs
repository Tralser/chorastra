//! What a project adds to a question: its instructions, its brief, its notes and the excerpts of its files that have to
//! do with it. All of it is chosen here, without a model.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::hash;
use crate::assistant::is_link;
use crate::chats::is_letter;
use crate::json::is_set;
use crate::memory::{bundle, terms};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::session::Session;
use crate::text::{is_blank, is_space, length, lines};

pub const NOTES_BUDGET: i64 = 1500;
const EXCERPT_MAX: usize = 800;
const EXCERPTS: &str = "## Project knowledge (excerpts selected locally)";

/// The folder of a project. A name that is not good for a folder gets a part of its fingerprint.
pub fn folder(home: &Path, project: &str) -> PathBuf {
    let fits = |ch: char| is_letter(ch) || matches!(ch, '.' | '-');
    let name = if project.chars().all(fits) {
        project.to_owned()
    } else {
        let clean: String = project.chars().map(|ch| if fits(ch) { ch } else { '_' }).collect();
        format!("{clean}-{}", &hash::short(project)[..8])
    };
    home.join("proyectos").join(name)
}

/// The folder of the files that a project knows. Nothing when a link in it may lead out of the data.
pub fn knowledge_folder(home: &Path, project: &str) -> Option<PathBuf> {
    knowledge_folder_checked(home, project).ok()
}

/// Checked knowledge folder matching `projects._carpeta_conocimiento` (checks symlinks and Windows junctions).
pub fn knowledge_folder_checked(home: &Path, project: &str) -> Answer<PathBuf> {
    let dir = folder(home, project).join("conocimiento");
    if dir.ancestors().take(3).any(is_link) {
        return Err(Stop::install(home, "sec_symlink_rejected", &[("path", &dir.to_string_lossy())]));
    }
    Ok(dir)
}

/// A text file with its ends of line made the same. Nothing inside when it does not exist.
pub fn read(path: &Path) -> Option<Option<String>> {
    match std::fs::read(path) {
        Ok(raw) => Some(Some(String::from_utf8(raw).ok()?.replace("\r\n", "\n").replace('\r', "\n"))),
        Err(_) if !path.exists() => Some(None),
        Err(_) => None,
    }
}

/// How much the notes may take, as the project decides. Non-numeric values fall back to `NOTES_BUDGET`.
pub fn notes_budget(home: &Path, project: &str) -> Option<i64> {
    let rules = std::fs::read(home.join("permisos.json")).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
    let val = rules.as_ref().and_then(|rules| rules.get(project)?.get("memory_budget")).filter(|budget| is_set(Some(budget)));
    Some(match val {
        Some(budget) => budget.as_i64().or_else(|| budget.as_f64().map(|f| f as i64)).unwrap_or(NOTES_BUDGET),
        None => NOTES_BUDGET,
    })
}

/// Stable project context split into instructions, brief, and open notes, matching `sessions.memoria_partes`.
pub struct MemoryParts {
    pub instructions: String,
    pub brief: String,
    pub notes: String,
}

impl MemoryParts {
    pub fn joined(&self, left_out: &[&str]) -> String {
        let mut parts = Vec::new();
        if !self.instructions.is_empty() && !left_out.contains(&"instructions") {
            parts.push(self.instructions.as_str());
        }
        if !left_out.contains(&"memory") {
            if !self.brief.is_empty() {
                parts.push(self.brief.as_str());
            }
            if !self.notes.is_empty() {
                parts.push(self.notes.as_str());
            }
        }
        parts.join("\n\n")
    }

    pub fn inst_chars(&self) -> usize {
        length(&self.instructions)
    }

    pub fn mem_chars(&self) -> usize {
        let joined =
            [self.brief.as_str(), self.notes.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        length(&joined)
    }
}

/// Read instructions, brief, and open notes as separate parts.
pub fn memory_parts(session: &Session, home: &Path, project: &str, question: &str) -> Option<MemoryParts> {
    let folder = folder(home, project);
    let inst_raw = read(&folder.join("instrucciones.md"))?.unwrap_or_default();
    let brief_raw = read(&folder.join("ficha.md"))?.unwrap_or_default();
    let instructions =
        if is_blank(&inst_raw) { String::new() } else { format!("### Project instructions\n{}", inst_raw.trim_matches(is_space)) };
    let brief = if is_blank(&brief_raw) {
        String::new()
    } else {
        format!("### Project brief (current state)\n{}", brief_raw.trim_matches(is_space))
    };
    let bundle_res = bundle(session, project, Some(question), notes_budget(home, project)?)?;
    let notes = if bundle_res.included.is_empty() || is_blank(&bundle_res.text) {
        String::new()
    } else {
        format!("### Project notes\n{}", bundle_res.text.trim_matches(is_space))
    };
    Some(MemoryParts { instructions, brief, notes })
}

/// Instructions, brief and notes. They hardly change, so they go first and a client can reuse what it read.
pub fn memory(session: &Session, home: &Path, project: &str, question: &str, left_out: &[&str]) -> Option<String> {
    Some(memory_parts(session, home, project, question)?.joined(left_out))
}

#[derive(Default)]
pub struct Knowledge {
    pub text: String,
    /// Which lines of which files, for the record.
    pub excerpts: Vec<Value>,
    /// Whether some of it is code of the folder of the project.
    pub has_code: bool,
}

struct Excerpt {
    file: String,
    first: usize,
    last: usize,
    text: String,
    score: usize,
}

impl Excerpt {
    fn show(&self) -> String {
        format!("### {}:{}-{}\n{}", self.file, self.first, self.last, self.text)
    }
}

/// The excerpts that share the most words with the question, filtering scoped notes against `active_paths`.
pub fn knowledge(session: &Session, home: &Path, project: &str, question: &str, active_paths: &[String]) -> Option<Knowledge> {
    knowledge_checked(session, home, project, question, active_paths).ok()
}

/// Checked version of `knowledge` that propagates symlink refusals from `knowledge_folder_checked`. The code of the folder
/// of the project goes after the files that the user gave it.
pub fn knowledge_checked(session: &Session, home: &Path, project: &str, question: &str, active_paths: &[String]) -> Answer<Knowledge> {
    knowledge_for(session, home, project, question, active_paths, true)
}

/// The same for a model that may not ask for the files it needs.
pub fn knowledge_for(
    session: &Session,
    home: &Path,
    project: &str,
    question: &str,
    active_paths: &[String],
    asks: bool,
) -> Answer<Knowledge> {
    let mut out = given_checked(session, home, project, question, active_paths)?;
    if let Some(found) = crate::atlas::about(home, project, question, asks)? {
        let between = if out.text.is_empty() { "" } else { "\n\n" };
        out.text = format!("{}{between}{}", out.text, found.text);
        out.has_code = true;
        out.excerpts.extend(found.excerpts);
    }
    Ok(out)
}

/// What the files that the user gave to a project have to say about a question.
fn given_checked(session: &Session, home: &Path, project: &str, question: &str, active_paths: &[String]) -> Answer<Knowledge> {
    let budget = match session.settings.get("knowledge_char_budget") {
        None => 4000.0,
        Some(v) => v.as_f64().or_unexpected()?,
    };
    let wanted = terms(question);
    if budget <= 0.0 || wanted.len() < 2 {
        return Ok(Knowledge::default());
    }
    let folder = knowledge_folder_checked(home, project)?;
    if !folder.is_dir() {
        return Ok(Knowledge::default());
    }
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&folder).into_iter().flatten() {
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else { continue };
        let path = entry.path();
        if !is_link(&path) && entry.file_type().is_ok_and(|t| t.is_file()) && !name.starts_with('.') {
            files.push((name, path));
        }
    }
    files.sort();
    let active_clean: Vec<&str> = active_paths.iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
    let mut found = Vec::new();
    for (name, path) in files {
        let Some(Some(text)) = read(&path) else { continue };
        let (scope_pats, body) = extract_scope(&text);
        if !scope_pats.is_empty() && !active_clean.is_empty() && !scope_matches(&scope_pats, &active_clean) {
            continue;
        }
        for (first, last, text) in split(&body) {
            let score = terms(&text).intersection(&wanted).count();
            if score >= 2 {
                found.push(Excerpt { file: name.clone(), first, last, text, score });
            }
        }
    }
    found.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| (&a.file, a.first).cmp(&(&b.file, b.first))));
    let mut used = length(EXCERPTS) as f64;
    found.retain(|excerpt| {
        let size = (2 + length(&excerpt.show())) as f64;
        let fits = used + size <= budget;
        if fits {
            used += size;
        }
        fits
    });
    if found.is_empty() {
        return Ok(Knowledge::default());
    }
    found.sort_by(|a, b| (&a.file, a.first).cmp(&(&b.file, b.first)));
    let shown: Vec<String> = found.iter().map(Excerpt::show).collect();
    let record = |excerpt: &Excerpt| json!({"nombre": excerpt.file, "ini": excerpt.first, "fin": excerpt.last, "puntos": excerpt.score});
    Ok(Knowledge { text: format!("{EXCERPTS}\n\n{}", shown.join("\n\n")), excerpts: found.iter().map(record).collect(), has_code: false })
}

/// Extract an optional glob scope directive from the first five lines and return `(patterns, cleaned_text)`.
fn extract_scope(text: &str) -> (Vec<String>, String) {
    static SCOPE: LazyLock<Regex> = LazyLock::new(|| {
        let line = r"(?i)^\s*(?:<!--\s*scope\s*:\s*(.+?)\s*-->|(?:#|//|--)\s*scope\s*:\s*(.+?))\s*$";
        Regex::new(line).expect("the pattern is checked by the tests")
    });
    let mut kept = lines(text);
    for idx in 0..kept.len().min(5) {
        if let Some(caps) = SCOPE.captures(kept[idx]) {
            let raw = caps.get(1).or_else(|| caps.get(2)).map_or("", |m| m.as_str());
            let patterns: Vec<String> = raw.split(',').map(|p| p.trim_matches(is_space).to_owned()).filter(|p| !p.is_empty()).collect();
            kept.remove(idx);
            return (patterns, kept.join("\n"));
        }
    }
    (Vec::new(), text.to_owned())
}

fn scope_matches(patterns: &[String], active_paths: &[&str]) -> bool {
    for &raw_path in active_paths {
        let norm = raw_path.replace('\\', "/");
        let name = norm.rsplit('/').next().unwrap_or(&norm);
        for pat in patterns {
            if crate::review::scope::glob_matches(pat, &norm) || crate::review::scope::glob_matches(pat, name) {
                return true;
            }
        }
    }
    false
}

/// Paragraphs that follow each other, together while they are short: first line, last line and text.
fn split(text: &str) -> Vec<(usize, usize, String)> {
    let lines = lines(text);
    let mut paragraphs: Vec<(usize, usize)> = Vec::new();
    for (at, _) in lines.iter().enumerate().filter(|(_, line)| !is_blank(line)) {
        match paragraphs.last_mut() {
            Some((_, last)) if *last + 1 == at => *last = at,
            _ => paragraphs.push((at, at)),
        }
    }
    let together = |first: usize, last: usize| lines[first..=last].join("\n");
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (first, last) in paragraphs {
        match out.last_mut() {
            Some((start, end)) if length(&together(*start, last)) <= EXCERPT_MAX => *end = last,
            _ => out.push((first, last)),
        }
    }
    out.into_iter().map(|(first, last)| (first + 1, last + 1, together(first, last))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_project_has_its_folder() {
        let name = |project| folder(Path::new("h"), project).file_name().unwrap().to_str().unwrap().to_owned();
        assert_eq!(name("jardín-1.b"), "jardín-1.b");
        assert_eq!(name("a b"), "a_b-c8687a08");
    }

    #[test]
    fn short_paragraphs_stay_together() {
        assert_eq!(split("\na\nb\n\n\nc\n"), [(2, 6, "a\nb\n\n\nc".to_owned())]);
        let long = "x".repeat(500);
        let parts: Vec<_> = split(&format!("{long}\n\n{long}\n{long}\n\ny")).into_iter().map(|(first, last, _)| (first, last)).collect();
        assert_eq!(parts, [(1, 1), (3, 4), (6, 6)]);
        assert!(split(" \n\n").is_empty());
    }

    #[test]
    fn the_scope_is_not_for_the_model() {
        assert_eq!(extract_scope("# T\n<!-- Scope: src/*.py, b -->\ntext\n"), (vec!["src/*.py".into(), "b".into()], "# T\ntext".into()));
        assert_eq!(extract_scope("# scope: x\r\ny"), (vec!["x".into()], "y".into()));
        assert_eq!(extract_scope("1\n2\n3\n4\n5\n# scope: x\n").0, Vec::<String>::new());
        assert_eq!(extract_scope("scope: x\n").0, Vec::<String>::new());
        assert!(scope_matches(&["src/*.py".into()], &["src/app.py"]));
        assert!(!scope_matches(&["src/*.py".into()], &["docs/readme.md"]));
    }
}
