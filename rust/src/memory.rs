//! What a project remembers, chosen for a question and within a budget of characters.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use crate::db::Cell;
use crate::session::Session;
use crate::text::{first, fold, is_digit, is_space, length};

pub const KINDS: [&str; 6] = ["objective", "rule", "blocker", "next", "decision", "evidence"];
pub const ACTIVE: &str = "FROM notes WHERE closed_at IS NULL AND state='active' AND project IN (?, 'global')";
const LINE_MAX: usize = 240;
const EVIDENCE_MAX: usize = 4;

/// Words that say nothing about a subject, in both languages.
const COMMON: &str = "\
    alli and ante antes are aunque bajo cada como con cuando debe deben del desde donde entre era esa ese eso esta estas este estos \
    for from fue hace hacer hasta hay las los mas misma mismo muy not nota notas otra otras otro otros para pero por porque puede \
    pueden pues que ser sido sin sino sobre solo son tambien tarea that the this tiene tienen toda todas todo todos una uno usa usar \
    uso what which with you";

#[derive(Clone)]
pub struct Note {
    pub id: i64,
    pub kind: String,
    pub text: String,
    pub reference: String,
}

/// A row that starts with id, kind, text and ref.
pub fn note(row: &[Cell]) -> Note {
    Note { id: row[0].int(), kind: row[1].text().into(), text: row[2].text().into(), reference: row[3].text().into() }
}

pub struct Bundle {
    /// The version that a model receives.
    pub text: String,
    pub included: Vec<Note>,
    /// How many did not fit, and which ones by kind.
    pub left_out: i64,
    pub groups: String,
    /// Proposals that wait for the user.
    pub waiting: i64,
}

/// Rules and open work always go in. Decisions and evidence only when they share words with the task.
pub fn bundle(session: &Session, project: &str, task: Option<&str>, budget: i64) -> Option<Bundle> {
    let (db, texts) = (&session.db, session.texts);
    let rows = db.query(&format!("SELECT id, kind, text, ref {ACTIVE} ORDER BY id"), &[project.into()]).ok()?;
    let notes: Vec<Note> = rows.iter().map(|row| note(row)).collect();
    let waiting = "SELECT count(*) FROM notes WHERE state='proposed' AND project IN (?, 'global')";
    let waiting = db.query(waiting, &[project.into()]).ok()?[0][0].int();

    let wanted = task.map(terms).unwrap_or_default();
    let of = |kind: &str| notes.iter().filter(|note| note.kind == kind).collect::<Vec<_>>();
    let related = |kind: &str| {
        let score = |note: &Note| terms(&format!("{} {}", note.text, note.reference)).intersection(&wanted).count();
        let mut scored: Vec<_> = of(kind).into_iter().map(|note| (score(note), note)).filter(|&(score, _)| score > 0).collect();
        scored.sort_by_key(|&(score, note)| Reverse((score, note.id)));
        scored.into_iter().map(|(_, note)| note).collect::<Vec<_>>()
    };
    let (decisions, mut evidence) = if wanted.is_empty() {
        let mut evidence = of("evidence");
        evidence.reverse();
        (of("decision"), evidence)
    } else {
        (related("decision"), related("evidence"))
    };
    evidence.truncate(EVIDENCE_MAX);

    let mark = texts.get("memory_brief_truncated");
    let mut text = texts.with("memory_brief_header", &[("project", project)]);
    let (mut used, mut included) = (length(&text) as i64, Vec::new());
    for note in KINDS[..4].iter().flat_map(|kind| of(kind)).chain(decisions).chain(evidence) {
        let size = length(&line(note, mark)) as i64 + 1;
        if used + size <= budget || matches!(note.kind.as_str(), "objective" | "rule") {
            used += size;
            included.push(note.clone());
        }
    }
    for kind in KINDS {
        let lines: Vec<String> = included.iter().filter(|note| note.kind == kind).map(|note| line(note, mark)).collect();
        if !lines.is_empty() {
            text += &format!("\n\n## {}\n{}", texts.get(&format!("cli_memory_kind_{kind}")), lines.join("\n"));
        }
    }
    let mut groups: Vec<(&str, Vec<i64>)> = Vec::new();
    for note in notes.iter().filter(|note| !included.iter().any(|other| other.id == note.id)) {
        match groups.iter_mut().find(|(kind, _)| *kind == note.kind) {
            Some((_, ids)) => ids.push(note.id),
            None => groups.push((&note.kind, vec![note.id])),
        }
    }
    let left_out = groups.iter().map(|(_, ids)| ids.len() as i64).sum();
    let groups = groups.iter().map(|(kind, ids)| format!("{kind} {}", ranges(ids))).collect::<Vec<_>>().join("; ");
    if left_out > 0 {
        text += &format!("\n\n{}", texts.count_with("memory_brief_omitted", left_out, &[("items", &groups)]));
    }
    if waiting > 0 {
        text += &format!("\n{}", texts.count("memory_brief_pending", waiting));
    }
    Some(Bundle { text, included, left_out, groups, waiting })
}

/// The text of a note, cut when it is long. Objectives and rules are never cut.
pub fn body(note: &Note, mark: &str) -> String {
    let whole = matches!(note.kind.as_str(), "objective" | "rule") || length(&note.text) <= LINE_MAX;
    let cut = first(&note.text, LINE_MAX - 1);
    let text = if whole { note.text.clone() } else { format!("{}{mark}", cut.trim_end_matches(is_space)) };
    if note.reference.is_empty() { text } else { format!("{text} ({})", note.reference) }
}

fn line(note: &Note, mark: &str) -> String {
    format!("- [{}] {}", note.id, body(note, mark))
}

/// `1-3, 7, 9-10`: a long list of ids must not take the room of the notes.
fn ranges(ids: &[i64]) -> String {
    let runs = ids.chunk_by(|a, b| a + 1 == *b);
    runs.map(|run| if run.len() == 1 { run[0].to_string() } else { format!("{}-{}", run[0], run[run.len() - 1]) })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Words of three letters or more, and short codes such as `a15`, without the common ones.
pub fn terms(text: &str) -> BTreeSet<String> {
    let text: Vec<char> = fold(text).chars().collect();
    let in_word = |ch: char| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_';
    let boundary = |at: usize| text.get(at).is_none_or(|&ch| !(ch == '_' || ch.is_alphanumeric()));
    let (mut out, mut at) = (BTreeSet::new(), 0);
    while at < text.len() {
        let mut length = text[at..].iter().take_while(|&&ch| in_word(ch)).count();
        if length < 3 {
            let digits = text[at + 1..].iter().take(3).take_while(|&&ch| is_digit(ch)).count();
            let is_code = text[at].is_ascii_lowercase() && digits > 0 && (at == 0 || boundary(at - 1)) && boundary(at + 1 + digits);
            length = if is_code { digits + 1 } else { 0 };
        }
        if length > 0 {
            out.insert(text[at..at + length].iter().collect());
        }
        at += length.max(1);
    }
    out.retain(|word: &String| !COMMON.split(' ').any(|common| common == word));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_are_words_and_codes_without_the_common_ones() {
        let found = |text| terms(text).into_iter().collect::<Vec<_>>();
        assert_eq!(found("El árbol para A1, b2c y v9 en x_1"), ["a1", "arbol", "b2c", "v9", "x_1"]);
        assert_eq!(ranges(&[1, 2, 3, 7, 9, 10]), "1-3, 7, 9-10");
    }
}
