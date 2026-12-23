//! The shared memory: notes, proposals and the brief that fits a budget.

use std::collections::BTreeSet;

use super::{Session, count, shown, value};
use crate::db::Cell;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{fold, is_digit, is_space};

const KINDS: [&str; 6] = ["objective", "rule", "blocker", "next", "decision", "evidence"];
const LINE_MAX: usize = 240;
const EVIDENCE_MAX: usize = 4;
const ACTIVE: &str = "FROM notes WHERE closed_at IS NULL AND state='active' AND project IN (?, 'global')";

/// Words that say nothing about a subject, in both languages.
const COMMON: &str = "\
    alli and ante antes are aunque bajo cada como con cuando debe deben del desde donde entre era esa ese eso esta estas este estos \
    for from fue hace hacer hasta hay las los mas misma mismo muy not nota notas otra otras otro otros para pero por porque puede \
    pueden pues que ser sido sin sino sobre solo son tambien tarea that the this tiene tienen toda todas todo todos una uno usa usar \
    uso what which with you";

struct Note {
    id: i64,
    kind: String,
    text: String,
    reference: String,
}

/// A row that starts with id, kind, text and ref.
fn note(row: &[Cell]) -> Note {
    Note { id: row[0].int(), kind: row[1].text().into(), text: row[2].text().into(), reference: row[3].text().into() }
}

impl Session {
    fn kind(&self, kind: &str) -> String {
        if KINDS.contains(&kind) { self.texts.get(&format!("cli_memory_kind_{kind}")).to_lowercase() } else { kind.to_owned() }
    }
}

pub fn list(project: &str, session: &Session, theme: &Theme) -> Option<String> {
    let rows = session.db.query(&format!("SELECT id, kind, text, ref {ACTIVE} ORDER BY kind, id"), &[project.into()]).ok()?;
    let mut out = vec![theme.header(session.texts.get("cli_note_title"), project), String::new()];
    if rows.is_empty() {
        out.push(theme.nothing(session.texts.get("cli_note_empty")));
    }
    for note in rows.iter().map(|row| note(row)) {
        let name = format!("[{}] {}", note.id, session.kind(&note.kind));
        let look = Row { name_width: 15, name_tone: Tone::Brass, detail_tone: Tone::Cream };
        out.extend(theme.row(&theme.icon(Icon::Local), &name, &note.text, &look));
    }
    Some(out.join("\n"))
}

pub fn show(id: &str, session: &Session, theme: &Theme) -> Option<String> {
    let texts = &session.texts;
    let row =
        session.db.query("SELECT id, kind, text, ref, project, state, closed_at FROM notes WHERE id=?", &[Cell::Int(count(id)?)]).ok()?;
    let mut out = vec![theme.header(texts.get("cli_note_title"), &format!("#{id}")), String::new()];
    let Some(row) = row.first() else {
        out.push(theme.nothing(texts.get("cli_none_paren")));
        return Some(out.join("\n"));
    };
    let (note, state) = (note(row), row[5].text());
    let label = match state {
        "active" | "proposed" | "rejected" => texts.get(&format!("cli_note_state_{state}")),
        _ => state,
    };
    let closed = if row[6].number().is_some_and(|at| at != 0.0) { texts.get("cli_closed_suffix") } else { "" };
    let dot = theme.separator();
    let about = format!("{} {dot} {} {dot} {label}{closed}", session.kind(&note.kind), row[4].text());
    let look = Row { name_width: 6, name_tone: Tone::Brass, detail_tone: Tone::Muted };
    out.extend(theme.row(&theme.status(state).0, &format!("[{}]", note.id), &about, &look));
    out.extend(theme.wrap(&note.text, 4, Tone::Cream));
    if !note.reference.is_empty() {
        out.extend(theme.wrap(&format!("ref: {}", note.reference), 4, Tone::Muted));
    }
    Some(out.join("\n"))
}

pub fn pending(session: &Session, theme: &Theme) -> Option<String> {
    let rows = session.db.query("SELECT id, kind, text, project, source FROM notes WHERE state='proposed' ORDER BY id", &[]).ok()?;
    let mut out = vec![theme.header(session.texts.get("cli_memory_pending_title"), &rows.len().to_string()), String::new()];
    for row in &rows {
        let name = format!("[{}] {}", row[0].int(), row[1].text());
        let detail = format!("({}, {}) {}", row[3].text(), shown(&row[4]), row[2].text());
        let look = Row { name_width: 14, name_tone: Tone::Brass, detail_tone: Tone::Cream };
        out.extend(theme.row(&theme.icon(Icon::Warn), &name, &detail, &look));
    }
    if rows.is_empty() {
        out.push(theme.nothing(session.texts.get("cli_memory_no_proposals")));
    }
    Some(out.join("\n"))
}

pub struct BriefArgs {
    project: String,
    task: Option<String>,
    budget: usize,
}

impl BriefArgs {
    pub fn parse(args: &[&str]) -> Option<Self> {
        let mut out = BriefArgs { project: "chorastra".into(), task: None, budget: 3000 };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match *arg {
                "--project" => out.project = value(args.next()?)?.into(),
                "--budget" => out.budget = count(args.next()?)? as usize,
                _ if out.task.is_none() => out.task = Some(value(arg)?.into()),
                _ => return None,
            }
        }
        Some(out)
    }
}

/// Rules and open work always go in. Decisions and evidence only when they share words with the task.
pub fn brief(args: &BriefArgs, session: &Session, theme: &Theme) -> Option<String> {
    let (db, texts, project) = (&session.db, &session.texts, args.project.as_str());
    let rows = db.query(&format!("SELECT id, kind, text, ref {ACTIVE} ORDER BY id"), &[project.into()]).ok()?;
    let notes: Vec<Note> = rows.iter().map(|row| note(row)).collect();
    let waiting =
        db.query("SELECT count(*) FROM notes WHERE state='proposed' AND project IN (?, 'global')", &[project.into()]).ok()?[0][0].int();

    let of = |kind: &str| notes.iter().filter(|note| note.kind == kind).collect::<Vec<_>>();
    let wanted = args.task.as_deref().map(terms).unwrap_or_default();
    let related = |kind: &str| {
        let score = |note: &Note| terms(&format!("{} {}", note.text, note.reference)).intersection(&wanted).count();
        let mut scored: Vec<_> = of(kind).into_iter().map(|note| (score(note), note)).filter(|&(score, _)| score > 0).collect();
        scored.sort_by_key(|&(score, note)| std::cmp::Reverse((score, note.id)));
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

    // The budget counts the characters of the plain version that a model receives.
    let length = |text: &str| text.chars().count();
    let header = texts.with("memory_brief_header", &[("project", project)]);
    let (mut used, mut chars) = (length(&header), length(&header));
    let mut included: Vec<&Note> = Vec::new();
    for note in KINDS[..4].iter().flat_map(|kind| of(kind)).chain(decisions).chain(evidence) {
        let size = length(&plain_line(note, texts.get("memory_brief_truncated"))) + 1;
        if used + size > args.budget && !matches!(note.kind.as_str(), "objective" | "rule") {
            continue;
        }
        used += size;
        chars += size;
        included.push(note);
    }
    let sections: Vec<(&str, Vec<&&Note>)> = KINDS
        .iter()
        .map(|&kind| (kind, included.iter().filter(|note| note.kind == kind).collect::<Vec<_>>()))
        .filter(|(_, notes)| !notes.is_empty())
        .collect();
    for (kind, _) in &sections {
        chars += length(texts.get(&format!("cli_memory_kind_{kind}"))) + "\n\n## ".len();
    }
    let omitted: Vec<&Note> = notes.iter().filter(|note| !included.iter().any(|other| other.id == note.id)).collect();
    let mut groups: Vec<(&str, Vec<i64>)> = Vec::new();
    for note in &omitted {
        match groups.iter_mut().find(|(kind, _)| *kind == note.kind) {
            Some((_, ids)) => ids.push(note.id),
            None => groups.push((&note.kind, vec![note.id])),
        }
    }
    let groups = groups.iter().map(|(kind, ids)| format!("{kind} {}", ranges(ids))).collect::<Vec<_>>().join("; ");
    let left_out = omitted.len() as i64;
    if left_out > 0 {
        chars += length(&texts.count_with("memory_brief_omitted", left_out, &[("items", &groups)])) + 2;
    }
    if waiting > 0 {
        chars += length(&texts.count("memory_brief_pending", waiting)) + 1;
    }

    let tokens = (chars / 4).to_string();
    let mut out =
        vec![theme.header(&texts.with("cli_memory_brief_title", &[("project", project)]), &format!("~{tokens} tok")), String::new()];
    for (kind, notes) in &sections {
        out.push(theme.section(texts.get(&format!("cli_memory_kind_{kind}"))));
        let icon = theme.icon(if *kind == "blocker" { Icon::Warn } else { Icon::Local });
        for note in notes {
            let look = Row { name_width: 6, name_tone: Tone::Brass, detail_tone: Tone::Cream };
            out.extend(theme.row(&icon, &format!("[{}]", note.id), &body(note, "…"), &look));
        }
        out.push(String::new());
    }
    if sections.is_empty() {
        out.extend([theme.nothing(texts.get("cli_none_paren")), String::new()]);
    }
    if left_out > 0 {
        out.extend(theme.wrap(&texts.count_with("cli_memory_omitted", left_out, &[("groups", &groups)]), 2, Tone::Muted));
    }
    if waiting > 0 {
        out.extend(theme.wrap(&texts.count("cli_memory_pending_notice", waiting), 2, Tone::Warn));
    }
    if left_out > 0 || waiting > 0 {
        out.push(String::new());
    }
    let (inside, total, chars) = (included.len().to_string(), notes.len().to_string(), chars.to_string());
    let fields = [("included", inside.as_str()), ("total", &total), ("chars", &chars), ("tokens", &tokens)];
    out.extend(theme.summary(&texts.with("cli_memory_brief_footer", &fields), Tone::Cream));
    Some(out.join("\n"))
}

/// The text of a note, cut when it is long. Objectives and rules are never cut.
fn body(note: &Note, mark: &str) -> String {
    let whole = matches!(note.kind.as_str(), "objective" | "rule") || note.text.chars().count() <= LINE_MAX;
    let cut: String = note.text.chars().take(LINE_MAX - 1).collect();
    let text = if whole { note.text.clone() } else { format!("{}{mark}", cut.trim_end_matches(is_space)) };
    if note.reference.is_empty() { text } else { format!("{text} ({})", note.reference) }
}

fn plain_line(note: &Note, mark: &str) -> String {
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
fn terms(text: &str) -> BTreeSet<String> {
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
