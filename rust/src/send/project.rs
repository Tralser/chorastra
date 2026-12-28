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
use crate::outcome::{Answer, Stop};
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

/// How much the notes may take, as the project decides.
pub fn notes_budget(home: &Path, project: &str) -> Option<i64> {
    let named = length(project) <= 40 && project.chars().all(|ch| is_letter(ch) || matches!(ch, '.' | '-'));
    let rules = std::fs::read(home.join("permisos.json")).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok());
    match rules.as_ref().and_then(|rules| rules.get(project)?.get("memory_budget")).filter(|budget| named && is_set(Some(budget))) {
        Some(budget) => budget.as_i64(),
        None => Some(NOTES_BUDGET),
    }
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

/// The excerpts that share the most words with the question. Nothing when the folder may lead out of the data, or when
/// a file is only for some files and the question names files.
pub fn knowledge(session: &Session, home: &Path, project: &str, question: &str, names_files: bool) -> Option<Knowledge> {
    let budget = session.settings.get("knowledge_char_budget").map_or(Some(4000), Value::as_i64)?;
    let wanted = terms(question);
    if budget <= 0 || wanted.len() < 2 {
        return Some(Knowledge::default());
    }
    let folder = knowledge_folder(home, project)?;
    let mut files = Vec::new();
    for entry in std::fs::read_dir(&folder).into_iter().flatten() {
        let entry = entry.ok()?;
        let name = entry.file_name().into_string().ok()?;
        if entry.file_type().ok()?.is_file() && !name.starts_with('.') {
            files.push((name, entry.path()));
        }
    }
    files.sort();
    let mut found = Vec::new();
    for (name, path) in files {
        let Some(Some(text)) = read(&path) else { continue };
        let own = without_scope(&text);
        if names_files && own.is_some() {
            return None;
        }
        for (first, last, text) in split(own.as_ref().unwrap_or(&text)) {
            let score = terms(&text).intersection(&wanted).count();
            if score >= 2 {
                found.push(Excerpt { file: name.clone(), first, last, text, score });
            }
        }
    }
    found.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| (&a.file, a.first).cmp(&(&b.file, b.first))));
    let mut used = length(EXCERPTS) as i64;
    found.retain(|excerpt| {
        let size = 2 + length(&excerpt.show()) as i64;
        let fits = used + size <= budget;
        used += if fits { size } else { 0 };
        fits
    });
    if found.is_empty() {
        return Some(Knowledge::default());
    }
    found.sort_by(|a, b| (&a.file, a.first).cmp(&(&b.file, b.first)));
    let shown: Vec<String> = found.iter().map(Excerpt::show).collect();
    let record = |excerpt: &Excerpt| json!({"nombre": excerpt.file, "ini": excerpt.first, "fin": excerpt.last, "puntos": excerpt.score});
    Some(Knowledge { text: format!("{EXCERPTS}\n\n{}", shown.join("\n\n")), excerpts: found.iter().map(record).collect() })
}

/// A file can say in its first lines which files it is about. That line is not for the model. Nothing when it does not.
fn without_scope(text: &str) -> Option<String> {
    static SCOPE: LazyLock<Regex> = LazyLock::new(|| {
        let line = r"(?i)^\s*(?:<!--\s*scope\s*:\s*(.+?)\s*-->|(?:#|//|--)\s*scope\s*:\s*(.+?))\s*$";
        Regex::new(line).expect("the pattern is checked by the tests")
    });
    let mut kept = lines(text);
    let at = kept.iter().take(5).position(|line| SCOPE.is_match(line))?;
    kept.remove(at);
    Some(kept.join("\n"))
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
        assert_eq!(without_scope("# T\n<!-- Scope: src/*.py, b -->\ntext\n").as_deref(), Some("# T\ntext"));
        assert_eq!(without_scope("# scope: x\r\ny").as_deref(), Some("y"));
        assert_eq!(without_scope("1\n2\n3\n4\n5\n# scope: x\n"), None);
        assert_eq!(without_scope("scope: x\n"), None);
    }
}
