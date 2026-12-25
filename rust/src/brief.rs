//! The brief of a project: a short file with what it is for, what was decided, what is done and what is left.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;

use regex::Regex;

use crate::clock::{compact, now};
use crate::disk;
use crate::engine;
use crate::send::project::{folder, read};
use crate::server::worker::without_window;
use crate::text::{first, fold, is_blank, is_space, length, lines};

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

/// How a finished task is told in the brief: the first sentence of what it was for.
fn told(objective: &str) -> String {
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
    format!("- agente: {}", first(sentence, 160)).trim_end_matches(is_space).to_owned()
}

/// A brief without something that is no longer done, ready to be saved.
pub struct Change {
    folder: PathBuf,
    before: String,
    after: String,
}

impl Change {
    /// Inside, nothing when the brief does not tell it. Outside, nothing when the brief cannot be read.
    pub fn without(home: &Path, project: &str, objective: &str) -> Option<Option<Self>> {
        let folder = folder(home, project);
        let path = folder.join("ficha.md");
        let Some(before) = read(&path)? else { return Some(None) };
        let mut sections = parse(&before);
        let wanted = fold(&told(objective));
        let done = lines(&sections[DONE]);
        let kept: Vec<&str> = done.iter().copied().filter(|line| fold(line.trim_matches(is_space)) != wanted).collect();
        if kept.len() == done.len() {
            return Some(None);
        }
        sections[DONE] = kept.join("\n");
        let after = render(&parse(&render(&sections)));
        Some(Some(Change { folder, before, after }))
    }

    pub fn save(self) -> io::Result<()> {
        replace(&self.folder, Some(&self.before), &self.after)
    }
}

/// Save a whole brief.
pub fn save(home: &Path, project: &str, text: &str) -> io::Result<()> {
    let folder = folder(home, project);
    let before = read(&folder.join("ficha.md")).ok_or(io::ErrorKind::InvalidData)?;
    replace(&folder, before.as_deref(), &render(&parse(text)))
}

/// Put a brief in its place, and the one that was there among the last versions.
fn replace(folder: &Path, before: Option<&str>, after: &str) -> io::Result<()> {
    if let Some(before) = before {
        let old = folder.join("ficha_hist");
        let mut moment = now();
        let path = loop {
            let at = compact(moment).ok_or_else(|| io::Error::other("no local time"))?;
            let micros = (moment.fract() * 1e6) as i64;
            let path = old.join(format!("{at}-{micros:06}.md"));
            if !path.exists() {
                break path;
            }
            moment += 1e-6;
        };
        disk::replace(&path, before.as_bytes())?;
        let is_version = |name: &str| {
            let digits = |part: &str, size| part.len() == size && part.bytes().all(|b| b.is_ascii_digit());
            matches!(name.strip_suffix(".md").map(|name| name.split('-').collect::<Vec<_>>()).as_deref(),
                     Some([day, time, micros]) if digits(day, 8) && digits(time, 6) && digits(micros, 6))
        };
        let names = std::fs::read_dir(&old)?.filter_map(|entry| entry.ok()?.file_name().into_string().ok());
        let mut names: Vec<String> = names.filter(|name| is_version(name)).collect();
        names.sort_by(|a, b| b.cmp(a));
        for name in names.iter().skip(VERSIONS) {
            std::fs::remove_file(old.join(name))?;
        }
    }
    disk::replace(&folder.join("ficha.md"), after.as_bytes())
}

/// Bring the brief up to date in the background, which only the engine can do.
pub fn update_later(home: &Path, project: &str) {
    if std::env::var_os("CHORASTRA_FICHA_AUTO").is_some_and(|value| value == "0") {
        return;
    }
    let mut command = engine::command();
    command.args(["-B", "-m", "chorastra", "brief", project, "update"]).env("CHORASTRA_HOME", home);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    without_window(&mut command);
    // Without the engine the brief waits for the next time.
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
        assert_eq!(told(" Do it. Then rest"), "- agente: Do it.");
        assert_eq!(told("v1.5 of it\r\nmore"), "- agente: v1.5 of it");
        assert_eq!(told("Previous step summary: a\n\nb\n\nTask:\nFix"), "- agente: Fix");
        assert_eq!(told(&"x".repeat(200)), format!("- agente: {}", "x".repeat(160)));
    }
}
