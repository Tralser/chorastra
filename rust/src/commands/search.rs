//! Chats that contain every word, in any order. "Quoted words" stay together.

use std::collections::HashMap;

use super::{Session, count, shown, value};
use crate::db::Cell;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{fold, is_space, squeeze};

const AROUND: usize = 60;

pub struct SearchArgs {
    needles: Vec<String>,
    project: Option<String>,
    limit: usize,
}

impl SearchArgs {
    pub fn parse(args: &[&str]) -> Option<Self> {
        let (mut text, mut project, mut limit) = (None, None, 30);
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match *arg {
                "--project" => project = Some(value(args.next()?).filter(|name| is_name(name))?.to_owned()),
                "-n" => limit = count(args.next()?).filter(|&n| n > 0)?,
                _ if text.is_none() => text = Some(value(arg)?),
                _ => return None,
            }
        }
        let text = text?.trim_matches(is_space);
        let needles = needles(&fold(text));
        let long = |text: &str| text.chars().nth(1).is_some();
        (long(text) && needles.iter().any(|needle| long(needle))).then_some(SearchArgs { needles, project, limit: limit as usize })
    }
}

/// Names in the usual letters. The engine decides about the others.
fn is_name(name: &str) -> bool {
    let letter = |ch: char| ch == '_' || ch.is_ascii_alphanumeric() || ('\u{c0}'..='\u{24f}').contains(&ch) && ch.is_alphabetic();
    name.starts_with(letter) && name.chars().count() <= 60 && name.chars().all(|ch| letter(ch) || matches!(ch, ' ' | '.' | ':' | '-'))
}

fn needles(text: &str) -> Vec<String> {
    let (mut out, mut rest) = (Vec::new(), text);
    while let Some(ch) = rest.chars().next() {
        let quoted = rest.strip_prefix('"').and_then(|after| after.find('"').filter(|&end| end > 0).map(|end| &after[..end]));
        if let Some(phrase) = quoted {
            out.push(squeeze(phrase));
            rest = &rest[phrase.len() + 2..];
        } else if ch == '"' || is_space(ch) {
            rest = &rest[ch.len_utf8()..];
        } else {
            let end = rest.find(|ch| ch == '"' || is_space(ch)).unwrap_or(rest.len());
            out.push(rest[..end].to_owned());
            rest = &rest[end..];
        }
    }
    out.retain(|needle| !needle.is_empty());
    out
}

struct Hit {
    chat: String,
    about: String,
    fragment: String,
    at: f64,
}

pub fn search(args: &SearchArgs, session: &Session, theme: &Theme) -> Option<String> {
    let mut hits = Vec::new();
    // The first of the longest ones is what the fragment shows.
    let longest = args.needles.iter().rev().max_by_key(|needle| needle.chars().count())?;
    let mut look = |text: &str, chat: &[Cell], about: &str, at: &Cell| -> Option<bool> {
        let folded = fold(text);
        let found = args.needles.iter().all(|needle| folded.contains(needle.as_str()));
        if found {
            let chat = format!("{}/{}", shown(&chat[0]), shown(&chat[1]));
            hits.push(Hit { chat, about: about.to_owned(), fragment: fragment(text, &folded, longest), at: at.number()? });
        }
        Some(found)
    };
    let project = args.project.as_deref().map_or(Cell::Null, Cell::from);
    let filter = [project.clone(), project];
    if !session.db.columns("session_meta").is_empty() {
        let titles = "SELECT project, session, title, updated_at FROM session_meta WHERE title IS NOT NULL AND (? IS NULL OR project=?)";
        for row in session.db.query(titles, &filter).ok()? {
            look(row[2].text(), &row, "[titulo]", &row[3])?;
        }
    }
    let mut answers: HashMap<String, Vec<Cell>> = HashMap::new();
    let succeeded =
        "SELECT task_id, output FROM attempts WHERE status='succeeded' AND superseded_by IS NULL AND output<>'' ORDER BY ended_at";
    for mut row in session.db.query(succeeded, &[]).ok()? {
        let answer = row.pop()?;
        answers.entry(row[0].text().to_owned()).or_default().push(answer);
    }
    let tasks = "SELECT json_extract(meta, '$.project') project, json_extract(meta, '$.session') session, id, objective, created_at \
                 FROM tasks WHERE json_valid(meta) AND coalesce(json_extract(meta, '$.project'), '')<>'' AND \
                 coalesce(json_extract(meta, '$.session'), '')<>'' AND (? IS NULL OR json_extract(meta, '$.project')=?)";
    for row in session.db.query(tasks, &filter).ok()? {
        let id = row[2].text();
        look(row[3].text(), &row, &format!("[pregunta] {id}"), &row[4])?;
        for answer in answers.get(id).into_iter().flatten() {
            if look(answer.text(), &row, &format!("[respuesta] {id}"), &row[4])? {
                break;
            }
        }
    }
    hits.sort_by(|a, b| b.at.total_cmp(&a.at));
    hits.truncate(args.limit);

    let texts = &session.texts;
    let count = texts.count("cli_search_count", hits.len() as i64);
    let mut out = vec![theme.header(texts.get("cli_search_title"), &count), String::new()];
    if hits.is_empty() {
        out.push(theme.nothing(texts.get("cli_search_empty")));
        return Some(out.join("\n"));
    }
    for hit in &hits {
        let look = Row { name_width: 20, name_tone: Tone::Brass, detail_tone: Tone::Muted };
        out.extend(theme.row(&theme.icon(Icon::Local), &hit.chat, &hit.about, &look));
        out.extend(theme.wrap(&hit.fragment, 4, Tone::Cream));
    }
    out.push(String::new());
    out.extend(theme.summary(&count, Tone::Cream));
    Some(out.join("\n"))
}

/// The text around the first place where `needle` appears.
fn fragment(text: &str, folded: &str, needle: &str) -> String {
    let text: Vec<char> = text.chars().collect();
    let at = folded.find(needle).map_or(0, |at| folded[..at].chars().count());
    let (mut start, mut end) = (at, at + needle.chars().count());
    if folded.chars().count() != text.len() {
        // Without its accents the text has another length: find the same place in the original.
        let (first, last, mut seen) = (at, end, 0);
        (start, end) = (text.len(), text.len());
        for (n, ch) in text.iter().enumerate() {
            seen += fold(&ch.to_string()).chars().count();
            if seen > first {
                start = start.min(n);
            }
            if seen >= last {
                end = n + 1;
                break;
            }
        }
        if start == text.len() {
            (start, end) = (0, text.len());
        }
    }
    let (from, to) = (start.saturating_sub(AROUND), text.len().min(end + AROUND));
    let shown: String = text[from..to].iter().collect();
    format!("{}{shown}{}", if from > 0 { "…" } else { "" }, if to < text.len() { "…" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_words_stay_together() {
        assert_eq!(needles("one \"two  three\" fo\"ur"), ["one", "two three", "fo", "ur"]);
        assert_eq!(needles("\"\"abc\""), ["abc"]);
        assert!(SearchArgs::parse(&["a b"]).is_none() && SearchArgs::parse(&["ab", "--project", "-x"]).is_none());
    }

    #[test]
    fn fragments_are_cut_in_the_original_text() {
        let text = format!("{}e\u{301}xito{}", "e\u{301}".repeat(70), ".".repeat(70));
        let shown = fragment(&text, &fold(&text), "exito");
        assert!(shown.contains("e\u{301}xito") && shown.starts_with('…') && shown.ends_with('…'), "{shown}");
    }
}
