//! What a chat adds to a question: a summary of its older turns, the last ones word for word, and the older ones that
//! have to do with it. The whole history stays on this computer.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::hash;
use super::store::change;
use crate::chats;
use crate::clock::now;
use crate::db::{Cell, Db, Error};
use crate::json::{ascii_line, object};
use crate::memory::terms;
use crate::session::Session;
use crate::text::{first, is_blank, is_space, length, lines, squeeze};

/// How much of the history goes along.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Budget {
    pub name: &'static str,
    /// Turns that go word for word, and how many more there have to be to fold the oldest ones.
    verbatim: usize,
    every: usize,
    /// Older turns that are brought back.
    found: usize,
    summary: usize,
    turn: usize,
}

impl Budget {
    pub fn named(name: &str) -> Option<Self> {
        let budget = |name, verbatim, every, found, summary, turn| Budget { name, verbatim, every, found, summary, turn };
        match name {
            "economico" | "economic" => Some(budget("economico", 2, 2, 1, 800, 1200)),
            "normal" => Some(budget("normal", 4, 4, 2, 1500, 3000)),
            "profundo" | "deep" => Some(budget("profundo", 8, 4, 4, 3000, 8000)),
            _ => None,
        }
    }

    /// The one that was asked for, or the usual one of the settings.
    pub fn chosen(asked: Option<Self>, session: &Session) -> Option<Self> {
        asked.or_else(|| Budget::named(session.settings.get("session_budget").map_or(Some("normal"), Value::as_str)?))
    }
}

struct Turn {
    id: String,
    question: String,
    answer: String,
    provider: String,
    data: String,
}

/// The turns that were answered and that the user did not reject.
fn told(session: &Session, project: &str, chat: &str) -> Option<Vec<Turn>> {
    let mut out = Vec::new();
    for turn in chats::turns(&session.db, project, chat)? {
        let [id, _, status, question, meta, _] = &turn.row[..] else { return None };
        let meta = object(meta)?;
        if meta.get("verdict").is_some_and(|verdict| verdict == "rechazada") || !matches!(status.text(), "completed" | "partial") {
            continue;
        }
        let sql =
            "SELECT provider, output FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL ORDER BY ended_at";
        let answers = session.db.query(sql, &[id.text().into()]).ok()?;
        let Some(answer) = answers.first() else { continue };
        let data = match meta.get("data").map(Value::as_str) {
            None => "personal",
            Some(Some(data @ ("public" | "synthetic" | "personal" | "work"))) => data,
            Some(_) => "work",
        };
        out.push(Turn {
            id: id.text().into(),
            question: question.text().into(),
            answer: answer[1].text().trim_matches(is_space).into(),
            provider: answer[0].text().into(),
            data: data.into(),
        });
    }
    Some(out)
}

/// What stands for the oldest turns.
#[derive(Clone, Debug, PartialEq)]
struct Summary {
    /// The last turn it covers, and how many.
    upto: String,
    covered: i64,
    text: String,
    source: String,
    is_new: bool,
}

pub struct History {
    pub text: String,
    /// The length of each part: project, summary, last turns, older turns.
    parts: [usize; 4],
    verbatim: Vec<String>,
    found: Vec<String>,
    summary: Option<Summary>,
    /// How many of the oldest turns go as a summary.
    folded: usize,
    /// The length of the whole conversation.
    whole: usize,
    budget: &'static str,
    compaction: Option<Value>,
    /// The kinds of data in a summary that the user asked for, which every provider must be allowed to receive.
    pub classes: Vec<String>,
}

pub fn history(session: &Session, project: &str, chat: &str, question: &str, budget: Budget, memory: &str) -> Option<History> {
    let turns = told(session, project, chat)?;
    let saved = saved_summary(&session.db, project, chat)?;
    let Some(compacted) = compacted(&session.db, project, chat, &turns)? else {
        return Some(package(&turns, question, budget, memory, saved, false));
    };
    let tokens = |history: &History| (history.parts[1..].iter().sum::<usize>() / 4) as i64;
    let before = tokens(&package(&turns, question, budget, "", saved, false));
    let mut history = package(&turns, question, budget, memory, Some(compacted), true);
    let after = tokens(&history);
    history.compaction = Some(json!({"before": before, "after": after, "saved": before - after}));
    history.classes = turns.into_iter().map(|turn| turn.data).collect();
    history.classes.sort();
    history.classes.dedup();
    Some(history)
}

fn saved_summary(db: &Db, project: &str, chat: &str) -> Option<Option<Summary>> {
    let sql = "SELECT upto, covered, text, source FROM session_summary WHERE project=? AND session=?";
    let rows = db.query(sql, &[project.into(), chat.into()]).ok()?;
    let summary = |row: &Vec<Cell>| {
        let (upto, text, source) = (row[0].text().into(), row[2].text().into(), row[3].text().into());
        Summary { upto, covered: row[1].int(), text, source, is_new: false }
    };
    Some(rows.first().map(summary))
}

/// The summary that the user approved for this chat, while the turns it covers are still the same.
fn compacted(db: &Db, project: &str, chat: &str, turns: &[Turn]) -> Option<Option<Summary>> {
    static THOUGHT: LazyLock<Regex> = LazyLock::new(|| Regex::new("(?s)<think>.*?</think>").expect("a fixed pattern"));
    let sql = "SELECT t.id, t.meta FROM chat_compaction c JOIN tasks t ON t.id=c.task_id \
               WHERE c.project=? AND c.session=? AND t.kind='compaction' AND t.status='completed'";
    let tasks = db.query(sql, &[project.into(), chat.into()]).ok()?;
    let Some(task) = tasks.first() else { return Some(None) };
    let sql = "SELECT provider, output FROM attempts WHERE task_id=? ORDER BY rowid LIMIT 1";
    let attempts = db.query(sql, &[task[0].text().into()]).ok()?;
    let Some(attempt) = attempts.first() else { return Some(None) };
    let about = object(&task[1])?.remove("compaction")?;
    let text = THOUGHT.replace_all(attempt[1].text(), "").trim_matches(is_space).to_owned();
    if text.is_empty() || length(&text) as i64 > about["target"].as_i64()? {
        return Some(None);
    }
    let (upto, covered) = (about["upto"].as_str()?, about["covered"].as_i64()?);
    let Some(read) = usize::try_from(covered).ok().filter(|&count| count > 0).and_then(|count| turns.get(..count)) else {
        return Some(None);
    };
    if read[read.len() - 1].id != upto || fingerprint(read) != about["fingerprint"].as_str()? {
        return Some(None);
    }
    let source = format!("manual:{}", attempt[0].text());
    Some(Some(Summary { upto: upto.into(), covered, text, source, is_new: false }))
}

fn fingerprint(turns: &[Turn]) -> String {
    let fields = |turn: &Turn| json!({"a": turn.answer, "data": turn.data, "id": turn.id, "prov": turn.provider, "q": turn.question});
    hash::short(ascii_line(&turns.iter().map(fields).collect()))
}

/// Put the parts together, with what changes the least first, so that a client can reuse what it read.
fn package(turns: &[Turn], question: &str, budget: Budget, memory: &str, saved: Option<Summary>, compacted: bool) -> History {
    let covered = saved.as_ref().and_then(|summary| turns.iter().position(|turn| turn.id == summary.upto));
    let mut summary = saved.filter(|_| covered.is_some());
    let mut folded = covered.map_or(0, |at| at + 1);
    let left = turns.len() - folded;
    if !compacted && left >= budget.verbatim + budget.every {
        let folding = &turns[folded..turns.len() - budget.verbatim];
        let (before, covered) = summary.as_ref().map_or(("", 0), |summary| (&summary.text, summary.covered));
        summary = Some(Summary {
            upto: folding[folding.len() - 1].id.clone(),
            covered: covered + folding.len() as i64,
            text: extract(before, folding, budget.summary),
            source: "extractivo".into(),
            is_new: true,
        });
        folded = turns.len() - budget.verbatim;
    }
    let found = if compacted { Vec::new() } else { related(question, &turns[..folded], budget.found) };
    let show = |numbers: &mut dyn Iterator<Item = usize>, room: usize| {
        numbers.map(|at| render(&turns[at], at + 1, room)).collect::<Vec<_>>().join("\n\n")
    };
    let section = |title: &str, text: &str| if text.is_empty() { String::new() } else { format!("{title}\n{text}") };
    let parts = [
        section("## Project memory", memory.trim_matches(is_space)),
        summary.as_ref().map_or_else(String::new, |s| section(&format!("## Session summary (turns 1–{})", s.covered), &s.text)),
        section("## Recent turns (verbatim)", &show(&mut (folded..turns.len()), budget.turn)),
        section("## Relevant earlier turns (retrieved locally)", &show(&mut found.iter().copied(), budget.turn / 2)),
    ];
    let ids = |numbers: &mut dyn Iterator<Item = usize>| numbers.map(|at| turns[at].id.clone()).collect();
    History {
        parts: [0, 1, 2, 3].map(|n| length(&parts[n])),
        text: parts.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n"),
        verbatim: ids(&mut (folded..turns.len())),
        found: ids(&mut found.into_iter()),
        summary,
        folded,
        whole: turns.iter().map(|turn| length(&turn.question) + length(&turn.answer)).sum(),
        budget: budget.name,
        compaction: None,
        classes: Vec::new(),
    }
}

fn cut(text: &str, room: usize) -> String {
    if length(text) <= room { text.to_owned() } else { format!("{}…", first(text, room - 1)) }
}

/// One line per turn: what was asked and the first sentence of the answer. The oldest lines go when there is no room.
fn extract(before: &str, turns: &[Turn], room: usize) -> String {
    let mut kept: Vec<String> = lines(before).into_iter().filter(|line| !is_blank(line)).map(str::to_owned).collect();
    let line = |turn: &Turn| format!("- {} → {}", cut(&squeeze(&turn.question), 120), first_sentence(&turn.answer));
    kept.extend(turns.iter().map(line));
    let mut used = kept.iter().map(|line| length(line) + 1).sum::<usize>() - 1;
    let mut dropped = 0;
    while used > room && dropped + 1 < kept.len() {
        used -= length(&kept[dropped]) + 1;
        dropped += 1;
    }
    cut(&kept[dropped..].join("\n"), room)
}

fn first_sentence(text: &str) -> String {
    let line = lines(text).into_iter().find(|line| !is_blank(line)).unwrap_or_default().trim_matches(is_space);
    let mut chars = line.char_indices().peekable();
    let mut end = line.len();
    while let Some((at, ch)) = chars.next() {
        if matches!(ch, '.' | '!' | '?') && chars.peek().is_none_or(|&(_, next)| is_space(next)) {
            end = at + 1;
            break;
        }
    }
    cut(&squeeze(&line[..end]), 200)
}

/// The places of the turns that share the most words with the question, at least two.
fn related(question: &str, turns: &[Turn], count: usize) -> Vec<usize> {
    let wanted = terms(question);
    if wanted.is_empty() {
        return Vec::new();
    }
    let score = |turn: &Turn| terms(&format!("{} {}", turn.question, turn.answer)).intersection(&wanted).count();
    let mut found: Vec<(usize, usize)> =
        turns.iter().enumerate().map(|(at, turn)| (score(turn), at)).filter(|&(score, _)| score >= 2).collect();
    found.sort_by_key(|&best| std::cmp::Reverse(best));
    let mut places: Vec<usize> = found.into_iter().take(count).map(|(_, at)| at).collect();
    places.sort_unstable();
    places
}

fn render(turn: &Turn, number: usize, room: usize) -> String {
    let (mut question, mut answer) = (turn.question.clone(), turn.answer.clone());
    if length(&question) + length(&answer) > room {
        let mark = format!(" … [trimmed; full turn {} is stored locally]", turn.id);
        if length(&question) > room / 2 {
            question = format!("{} …", first(&question, room / 2).trim_end_matches(is_space));
        }
        let left = room.saturating_sub(length(&question) + length(&mark));
        answer = format!("{}{mark}", first(&answer, left).trim_end_matches(is_space));
    }
    format!("### Turn {number}\nUser: {question}\nAssistant ({}): {answer}", turn.provider)
}

impl History {
    /// Characters in the history layers excluding project memory (summary + verbatim + retrieved).
    pub fn history_chars(&self) -> usize {
        self.parts[1..].iter().sum()
    }

    /// How much of the whole conversation goes along, when there is one.
    pub fn share(&self) -> Option<String> {
        (self.whole > 0).then(|| format!("{:.0}%", length(&self.text) as f64 / self.whole as f64 * 100.0))
    }

    /// Keep a new summary, so that the next question starts from it.
    pub fn keep_summary(&self, db: &Db, project: &str, chat: &str) -> Result<(), Error> {
        let Some(summary) = self.summary.as_ref().filter(|summary| summary.is_new) else { return Ok(()) };
        let cells = [
            project.into(),
            chat.into(),
            summary.upto.as_str().into(),
            Cell::Int(summary.covered),
            summary.text.as_str().into(),
            summary.source.as_str().into(),
            Cell::Real(now()),
        ];
        let sql = "INSERT OR REPLACE INTO session_summary(project, session, upto, covered, text, source, updated_at) VALUES(?,?,?,?,?,?,?)";
        change(db, || db.query(sql, &cells).map(drop))
    }

    /// What the window tells about it before the question is sent.
    pub fn preview(&self) -> Value {
        let [memory, summary, verbatim, found] = self.parts;
        json!({
            "layers": {"memoria": memory, "resumen": summary, "literales": verbatim, "recuperados": found},
            "literal": self.verbatim, "retrieved": self.found, "folded": self.folded - self.found.len(),
            "is_new": self.summary.as_ref().is_some_and(|summary| summary.is_new), "compaction": self.compaction,
        })
    }

    /// What is written about it in the task.
    pub fn record(&self, excerpts: Vec<Value>) -> Value {
        let [memory, summary, verbatim, found] = self.parts;
        let about = self.summary.as_ref();
        let about = about.map(|s| json!({"upto": s.upto, "covered": s.covered, "source": s.source, "actualizado": s.is_new}));
        let tasks = [&self.verbatim[..], &self.found].concat();
        let mut out = json!({
            "tasks": tasks, "chars": length(&self.text),
            "capas": {"memoria": memory, "resumen": summary, "literales": verbatim, "recuperados": found},
            "presupuesto": self.budget, "resumen": about, "completo_chars": self.whole, "resumen_error": null, "compaction": self.compaction,
        });
        if !excerpts.is_empty() {
            out["conocimiento"] = excerpts.into();
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(id: usize, question: &str, answer: &str) -> Turn {
        let own = str::to_owned;
        Turn { id: format!("T-{id}"), question: own(question), answer: own(answer), provider: own("claude"), data: own("personal") }
    }

    #[test]
    fn old_turns_become_a_summary_that_grows() {
        let budget = Budget::named("economic").unwrap();
        let turns: Vec<Turn> = (1..=6).map(|n| turn(n, &format!("question {n}"), "Yes. More")).collect();
        let three = package(&turns[..3], "x", budget, "", None, false);
        assert_eq!((three.summary.clone(), three.verbatim.len()), (None, 3));
        let four = package(&turns[..4], "x", budget, "", None, false).summary.unwrap();
        assert_eq!((four.covered, four.text.as_str(), four.is_new), (2, "- question 1 → Yes.\n- question 2 → Yes.", true));
        let six = package(&turns, "x", budget, "", Some(four), false);
        let summary = six.summary.clone().unwrap();
        assert_eq!(
            (summary.covered, summary.upto.as_str(), six.verbatim.as_slice()),
            (4, "T-4", &["T-5".to_owned(), "T-6".to_owned()][..])
        );
        assert!(six.text.starts_with("## Session summary (turns 1–4)\n- question 1"));
    }

    #[test]
    fn an_old_turn_comes_back_when_it_is_about_the_same() {
        let budget = Budget::named("economic").unwrap();
        let mut turns: Vec<Turn> = (1..=5).map(|n| turn(n, "other", "thing")).collect();
        turns[1].question = "How do I water the garden?".into();
        assert_eq!(package(&turns, "the garden needs water", budget, "", None, false).found, ["T-2"]);
        assert!(package(&turns, "garden", budget, "", None, false).found.is_empty());
    }

    #[test]
    fn long_turns_are_cut_and_say_so() {
        let text = render(&turn(7, &"q".repeat(900), &"a".repeat(900)), 1, 1200);
        assert!(
            text.contains(&format!("User: {} …\n", "q".repeat(600))) && text.ends_with("a … [trimmed; full turn T-7 is stored locally]")
        );
        assert_eq!(first_sentence("\n  v1.2 is out! Go"), "v1.2 is out!");
        assert_eq!(length(&extract("", &[turn(1, &"q".repeat(500), &"a".repeat(500))], 100)), 100);
    }
}
