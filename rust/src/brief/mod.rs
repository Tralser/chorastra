//! The brief of a project: a short file with what it is for, what was decided, what is done and what is left.

mod news;
mod update;

use std::collections::HashSet;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::LazyLock;

use regex::Regex;

use crate::clock::{compact, now};
use crate::disk;
use crate::send::project::{folder, read};
use crate::server::worker::without_window;
use crate::text::{first, fold, is_blank, is_space, length, lines};

pub use news::{Forgetting, tell};
pub use update::{loses_lines, save_by_hand, update};

const SECTIONS: [(&str, &[&str]); 6] = [
    ("Objetivo", &["goal", "objective"]),
    ("Decisiones", &["decisions"]),
    ("Hecho", &["done"]),
    ("Pendiente", &["pending"]),
    ("Archivos clave", &["key files"]),
    ("Reglas", &["rules"]),
];
const DONE: usize = 2;
pub const MAX: usize = 2500;
const VERSIONS: usize = 30;

type Sections = [String; SECTIONS.len()];

/// Which section starts in a line. Inside, nothing for a title of another kind.
fn section(line: &str) -> Option<Option<usize>> {
    let title = line.trim_matches(is_space).strip_prefix("##").filter(|title| title.starts_with(is_space) && !is_blank(title))?;
    let title = title.trim_matches(is_space);
    let known = title.to_lowercase();
    Some(SECTIONS.iter().position(|(name, others)| *name == title || others.contains(&known.as_str())))
}

fn parse(text: &str) -> Sections {
    let mut parts: [Vec<&str>; SECTIONS.len()] = Default::default();
    let mut present = None;
    for line in lines(text) {
        match (section(line), present) {
            (Some(found), _) => present = found,
            (None, Some(n)) => parts[n].push(line),
            _ => {}
        }
    }
    parts.map(|part| part.join("\n").trim_matches(is_space).to_owned())
}

/// The whole brief. When it is too long, the longest sections lose their last lines.
fn render(sections: &Sections) -> String {
    let mut parts = sections.each_ref().map(|text| (lines(text.trim_matches(is_space)), false));
    let content = |(lines, is_cut): &(Vec<&str>, bool)| match (lines.join("\n"), is_cut) {
        (text, false) => text,
        (text, true) if text.is_empty() => "…".to_owned(),
        (text, true) => text + "\n…",
    };
    loop {
        let whole: Vec<String> = SECTIONS.iter().zip(&parts).map(|((name, _), part)| format!("## {name}\n{}", content(part))).collect();
        let whole = whole.join("\n\n").trim_end_matches('\n').to_owned();
        let sizes = parts.iter().map(|part| if part.0.is_empty() { 0 } else { 1 + length(&content(part)) });
        let longest = sizes.enumerate().rev().max_by_key(|(_, size)| *size).filter(|(_, size)| *size > 0);
        let Some((longest, _)) = longest.filter(|_| length(&whole) > MAX) else { return whole };
        let (lines, is_cut) = &mut parts[longest];
        lines.pop();
        *is_cut = true;
        while lines.last().is_some_and(|line| is_blank(line)) {
            lines.pop();
        }
    }
}

/// How something that was done is told in the brief: the first sentence of what it was for.
fn told(kind: &str, objective: &str) -> String {
    static STEP: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?s:Previous step summary:[\s\x1c-\x1f]*.*?\n\nTask:[\s\x1c-\x1f]*\n?)").expect("the pattern is checked by the tests")
    });
    let text = STEP.replace(objective, "");
    let text = text.trim_matches(is_space);
    let mut last = ' ';
    let end = text.char_indices().find(|&(_, ch)| {
        let ends = matches!(ch, '\r' | '\n') || is_space(ch) && matches!(last, '.' | '!' | '?');
        last = ch;
        ends
    });
    let sentence = &text[..end.map_or(text.len(), |(at, _)| at)];
    format!("- {kind}: {}", first(sentence, 160).trim_end_matches(is_space)).trim_end_matches(is_space).to_owned()
}

/// A brief that stops telling some things. Nothing is written until it is saved.
pub struct Change {
    folder: PathBuf,
    /// As it is, and after each thing that it stops telling. Empty without a brief.
    texts: Vec<String>,
}

impl Change {
    /// Nothing when the brief cannot be read.
    pub fn of(home: &Path, project: &str) -> Option<Self> {
        let folder = folder(home, project);
        let texts = read(&folder.join("ficha.md"))?.filter(|text| !text.is_empty()).into_iter().collect();
        Some(Change { folder, texts })
    }

    pub fn forget(&mut self, kind: &str, objective: &str) {
        let Some(before) = self.texts.last() else { return };
        let mut sections = parse(before);
        let wanted = fold(&told(kind, objective));
        let done = lines(&sections[DONE]);
        let kept: Vec<&str> = done.iter().copied().filter(|line| fold(line.trim_matches(is_space)) != wanted).collect();
        if kept.len() < done.len() {
            sections[DONE] = kept.join("\n");
            self.texts.push(render(&parse(&render(&sections))));
        }
    }

    pub fn save(self) -> io::Result<()> {
        self.texts.windows(2).try_for_each(|pair| replace(&self.folder, Some(&pair[0]), &pair[1]).map(drop))
    }
}

/// How a brief was saved.
pub struct Saved {
    pub chars: usize,
    /// The moment, which names what was there before.
    pub version: String,
}

/// Save a whole brief.
pub fn save(home: &Path, project: &str, text: &str) -> io::Result<Saved> {
    let folder = folder(home, project);
    let before = read(&folder.join("ficha.md")).ok_or(io::ErrorKind::InvalidData)?;
    replace(&folder, before.as_deref(), &render(&parse(text)))
}

/// Put a brief in its place, and the one that was there among the last versions.
fn replace(folder: &Path, before: Option<&str>, after: &str) -> io::Result<Saved> {
    let old = folder.join("ficha_hist");
    let mut moment = now();
    let version = loop {
        let at = compact(moment).ok_or_else(|| io::Error::other("no local time"))?;
        let version = format!("{at}-{:06}", (moment.fract() * 1e6) as i64);
        if !old.join(format!("{version}.md")).exists() {
            break version;
        }
        moment += 1e-6;
    };
    if let Some(before) = before {
        disk::replace(&old.join(format!("{version}.md")), before.as_bytes())?;
        for name in names(&old).iter().skip(VERSIONS) {
            std::fs::remove_file(old.join(format!("{name}.md")))?;
        }
    }
    disk::replace(&folder.join("ficha.md"), after.as_bytes())?;
    Ok(Saved { chars: length(after), version })
}

/// The versions in a folder, the newest one first.
fn names(folder: &Path) -> Vec<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().filter_map(|entry| Some(entry.ok()?.path()));
    let files = entries.filter(|path| path.is_file()).filter_map(|path| path.file_name()?.to_str()?.strip_suffix(".md").map(str::to_owned));
    let mut names: Vec<String> = files.filter(|name| is_version(name)).collect();
    names.sort_by(|a, b| b.cmp(a));
    names
}

/// Whether a text names a version, and so can be a part of a path.
pub fn is_version(name: &str) -> bool {
    let digits = |part: &str, size| part.len() == size && part.bytes().all(|b| b.is_ascii_digit());
    let parts: Vec<&str> = name.split('-').collect();
    matches!(parts[..], [day, time, micros] if digits(day, 8) && digits(time, 6) && digits(micros, 6))
}

/// The versions of a brief with their length, the newest one first. Nothing when one cannot be read.
pub fn versions(home: &Path, project: &str) -> Option<Vec<(String, usize)>> {
    let old = folder(home, project).join("ficha_hist");
    names(&old).into_iter().map(|name| read(&old.join(format!("{name}.md")))?.map(|text| (name, length(&text)))).collect()
}

/// An earlier version. Nothing when there is no such one.
pub fn version(home: &Path, project: &str, name: &str) -> Option<String> {
    read(&folder(home, project).join("ficha_hist").join(format!("{name}.md"))).filter(|_| is_version(name))?
}

/// The brief of a project, empty when there is none. Nothing when it cannot be read.
pub fn text(home: &Path, project: &str) -> Option<String> {
    Some(read(&folder(home, project).join("ficha.md"))?.unwrap_or_default())
}

fn proposal_path(home: &Path, project: &str) -> PathBuf {
    folder(home, project).join("ficha_propuesta.md")
}

/// A new brief that waits for the user, because it loses too much. Outside, nothing when it cannot be read.
pub fn proposal(home: &Path, project: &str) -> Option<Option<String>> {
    read(&proposal_path(home, project))
}

fn propose(home: &Path, project: &str, text: &str) -> io::Result<()> {
    disk::replace(&proposal_path(home, project), text.as_bytes())
}

pub fn drop_proposal(home: &Path, project: &str) -> io::Result<()> {
    match std::fs::remove_file(proposal_path(home, project)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// The lines that count when two briefs are compared.
fn comparable(text: &str) -> impl Iterator<Item = String> {
    let all = lines(text).into_iter().map(|line| line.trim_matches(is_space));
    all.filter(|line| !line.is_empty() && !line.starts_with("##")).map(fold)
}

/// The part of the lines of a brief that another one does not have.
pub fn lost(before: &str, after: &str) -> f64 {
    let after: HashSet<String> = comparable(after).collect();
    let before: Vec<String> = comparable(before).collect();
    let lost = before.iter().filter(|line| !after.contains(*line)).count();
    if before.is_empty() { 0.0 } else { lost as f64 / before.len() as f64 }
}

/// What a brief says, under the name that each section has in the messages.
pub fn sections(text: &str) -> impl Iterator<Item = (&'static str, String)> {
    let names = ["goal", "decisions", "done", "pending", "files", "rules"];
    names.into_iter().zip(parse(text)).filter(|(_, text)| !text.is_empty())
}

/// Bring the brief up to date in the background, in a program of its own.
pub fn update_later(home: &Path, project: &str) {
    if std::env::var_os("CHORASTRA_FICHA_AUTO").is_some_and(|value| value == "0") {
        return;
    }
    let Ok(program) = std::env::current_exe() else { return };
    let mut command = Command::new(program);
    command.args(["brief", project, "update"]).env("CHORASTRA_HOME", home);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    without_window(&mut command);
    // When it cannot start, the brief waits for the next time.
    let _ = command.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sections_are_known_by_their_names() {
        let sections = parse("lost\n## Goal\n\n a \n##  Done \n- x\n## Other\nlost\n##\n## hecho\nlost\n## Hecho\n- y\n");
        assert_eq!((sections[0].as_str(), sections[DONE].as_str()), ("a", "- x\n- y"));
        assert!(render(&sections).starts_with("## Objetivo\na\n\n## Decisiones\n\n\n## Hecho\n- x\n- y\n\n## Pendiente\n"));
    }

    #[test]
    fn a_long_brief_loses_the_end_of_its_longest_section() {
        let mut sections = Sections::default();
        sections[1] = "d".repeat(900);
        sections[DONE] = format!("{}\n\n{}", "a".repeat(1500), "b".repeat(200));
        let text = render(&sections);
        assert!(text.contains("a\n…\n\n## Pendiente") && length(&text) <= MAX);
    }

    #[test]
    fn tasks_are_told_by_their_first_sentence() {
        assert_eq!(told("agente", " Do it. Then rest"), "- agente: Do it.");
        assert_eq!(told("plan", "v1.5 of it\r\nmore"), "- plan: v1.5 of it");
        assert_eq!(told("agente", "Previous step summary: a\n\nb\n\nTask:\nFix"), "- agente: Fix");
        assert_eq!(told("agente", &"x".repeat(200)), format!("- agente: {}", "x".repeat(160)));
    }
}
