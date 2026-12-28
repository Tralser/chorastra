//! Chats that contain every word, in any order. "Quoted words" stay together.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{Value, json};

use super::given::Given;
use super::{Session, shown};
use crate::chats::{is_invalid_name, is_name};
use crate::db::Cell;
use crate::json::from_cell;
use crate::outcome::{Answer, Defer, Stop, py_repr_str};
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{fold, is_space, squeeze};

const AROUND: usize = 60;

struct SearchArgs {
    needles: Vec<String>,
    project: Option<String>,
    limit: usize,
}

pub fn run(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse_raw(words, 1..=1, &[("--project", "project", true), ("-n", "limit", true)]).defer()?;
    let limit = match given.one("limit") {
        Some(raw) => raw.parse::<i64>().defer()?,
        None => 30,
    };
    let session = Session::open_checked(home)?;
    let query = given.places[0].trim_matches(is_space);
    if query.chars().nth(1).is_none() {
        return Err(Stop::install(home, "err_search_short", &[]));
    }
    let project = match given.one("project") {
        Some(name) if is_invalid_name(name) => {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_project", &[("name", &shown)]));
        }
        Some(name) if !is_name(name) => return Err(Stop::Defer),
        Some(name) => Some(name.to_owned()),
        None => None,
    };
    let theme = Theme::for_stdout(plain);
    if limit <= 0 {
        return Ok(render(&[], &session, &theme));
    }
    let needles = needles(&fold(query));
    if !needles.iter().any(|needle| needle.chars().nth(1).is_some()) {
        return Err(Stop::install(home, "err_search_short", &[]));
    }
    let args = SearchArgs { needles, project, limit: usize::try_from(limit).defer()? };
    let hits = find(&args, &session).defer()?;
    Ok(render(&hits, &session, &theme))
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
    chat: [Cell; 2],
    task: Option<String>,
    place: &'static str,
    fragment: String,
    at: Cell,
}

/// The same search for the window, returning typed refusal errors matching `projects.buscar`.
pub fn value_checked(session: &Session, home: &Path, text: &str, project: Option<&str>) -> Answer<Value> {
    let query = text.trim_matches(is_space);
    if query.chars().nth(1).is_none() {
        return Err(Stop::install(home, "err_search_short", &[]));
    }
    let project = match project {
        Some(name) if is_invalid_name(name) => {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_project", &[("name", &shown)]));
        }
        Some(name) if !is_name(name) => return Err(Stop::Defer),
        Some(name) => Some(name.to_owned()),
        None => None,
    };
    let needles = needles(&fold(query));
    if !needles.iter().any(|needle| needle.chars().nth(1).is_some()) {
        return Err(Stop::install(home, "err_search_short", &[]));
    }
    let hits = find(&SearchArgs { needles, project, limit: 30 }, session).defer()?;
    let show = |hit: Hit| {
        Some(json!({
            "project": from_cell(&hit.chat[0])?, "session": from_cell(&hit.chat[1])?, "task_id": hit.task, "campo": hit.place,
            "fragmento": hit.fragment, "created_at": from_cell(&hit.at)?,
        }))
    };
    hits.into_iter().map(show).collect::<Option<Value>>().defer()
}

fn find(args: &SearchArgs, session: &Session) -> Option<Vec<Hit>> {
    let mut hits = Vec::new();
    // The first of the longest ones is what the fragment shows.
    let longest = args.needles.iter().rev().max_by_key(|needle| needle.chars().count())?;
    let mut look = |text: &str, chat: &[Cell], task: Option<&str>, place: &'static str, at: &Cell| -> Option<bool> {
        let folded = fold(text);
        let found = args.needles.iter().all(|needle| folded.contains(needle.as_str()));
        if found {
            at.number()?;
            let (chat, fragment) = ([chat[0].clone(), chat[1].clone()], fragment(text, &folded, longest));
            hits.push(Hit { chat, task: task.map(str::to_owned), place, fragment, at: at.clone() });
        }
        Some(found)
    };
    let project = args.project.as_deref().map_or(Cell::Null, Cell::from);
    let filter = [project.clone(), project];
    if !session.db.columns("session_meta").is_empty() {
        let titles = "SELECT project, session, title, updated_at FROM session_meta WHERE title IS NOT NULL AND (? IS NULL OR project=?)";
        for row in session.db.query(titles, &filter).ok()? {
            look(row[2].text(), &row, None, "titulo", &row[3])?;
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
        look(row[3].text(), &row, Some(id), "pregunta", &row[4])?;
        for answer in answers.get(id).into_iter().flatten() {
            if look(answer.text(), &row, Some(id), "respuesta", &row[4])? {
                break;
            }
        }
    }
    let at = |hit: &Hit| hit.at.number().unwrap_or(0.0);
    hits.sort_by(|a, b| at(b).total_cmp(&at(a)));
    hits.truncate(args.limit);
    Some(hits)
}

fn render(hits: &[Hit], session: &Session, theme: &Theme) -> String {
    let texts = &session.texts;
    let count = texts.count("cli_search_count", hits.len() as i64);
    let mut out = vec![theme.header(texts.get("cli_search_title"), &count), String::new()];
    if hits.is_empty() {
        out.push(theme.nothing(texts.get("cli_search_empty")));
        return out.join("\n");
    }
    for hit in hits {
        let look = Row { name_width: 20, name_tone: Tone::Brass, detail_tone: Tone::Muted };
        let chat = format!("{}/{}", shown(&hit.chat[0]), shown(&hit.chat[1]));
        let about = format!("[{}]{}", hit.place, hit.task.as_ref().map(|task| format!(" {task}")).unwrap_or_default());
        out.extend(theme.row(&theme.icon(Icon::Local), &chat, &about, &look));
        out.extend(theme.wrap(&hit.fragment, 4, Tone::Cream));
    }
    out.push(String::new());
    out.extend(theme.summary(&count, Tone::Cream));
    out.join("\n")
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
        assert!(!needles(&fold("a b")).iter().any(|n| n.chars().nth(1).is_some()));
    }

    #[test]
    fn fragments_are_cut_in_the_original_text() {
        let text = format!("{}e\u{301}xito{}", "e\u{301}".repeat(70), ".".repeat(70));
        let shown = fragment(&text, &fold(&text), "exito");
        assert!(shown.contains("e\u{301}xito") && shown.starts_with('…') && shown.ends_with('…'), "{shown}");
    }
}
