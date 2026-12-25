//! Finding a question the user already asked, so its answer can be read again instead of paid again. No models.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{Value, json};

use crate::db::{Cell, Db};
use crate::json::from_cell;
use crate::memory::terms;
use crate::text::{decimals, first, fold, is_digit, is_space, length, squeeze};

const MIN_WORDS: usize = 3;
const MIN_SCORE: f64 = 0.72;
const LOOK_BACK: i64 = 4000;
const LONGEST: usize = 4000;
/// How alike a misspelled word has to be.
const SPELLING: f64 = 0.8;

fn in_word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

/// What makes two similar questions different: their numbers, and a "not".
fn exact(text: &str) -> (BTreeSet<&str>, bool) {
    let numbers = text.split(|ch| !is_digit(ch)).filter(|number| !number.is_empty()).collect();
    let folded = fold(text);
    let words: Vec<&str> = folded.split(|ch| !in_word(ch)).collect();
    let is_not = |word: &str| matches!(word, "no" | "not" | "never" | "without" | "sin" | "nunca" | "tampoco");
    let mut end = 0;
    let shortened = words.windows(2).any(|pair| {
        let apostrophe = end + pair[0].len();
        end = apostrophe + folded[apostrophe..].chars().next().map_or(0, char::len_utf8);
        length(pair[0]) > 1 && pair[0].ends_with('n') && folded[apostrophe..].starts_with('\'') && pair[1] == "t"
    });
    (numbers, shortened || words.into_iter().any(is_not))
}

/// Meaning-bearing words; a plural counts as its singular.
fn words(text: &str) -> BTreeSet<String> {
    let singular = |word: String| match word.strip_suffix('s') {
        Some(one) if word.len() > 4 && !one.ends_with('s') => one.to_owned(),
        _ => word,
    };
    terms(text).into_iter().map(singular).collect()
}

/// Whether a question brings content that changes, such as a file.
fn has_mention(text: &str) -> bool {
    let mut before = ' ';
    text.chars().zip(text.chars().skip(1)).any(|(ch, next)| {
        let starts = is_space(std::mem::replace(&mut before, ch));
        starts && ch == '@' && in_word(next)
    })
}

/// The longest run of characters that both texts have, the first one if there are several: where it starts in each, and
/// its length. The `frequent` characters do not start a run, but can make it longer.
fn longest_run(one: &[char], other: &[char], frequent: &HashSet<char>) -> (usize, usize, usize) {
    let (mut at, mut there, mut size) = (0, 0, 0);
    let mut before = vec![0; other.len() + 1];
    for (i, ch) in one.iter().enumerate() {
        let mut runs = vec![0; other.len() + 1];
        if !frequent.contains(ch) {
            for j in (0..other.len()).filter(|&j| other[j] == *ch) {
                let run = before[j] + 1;
                runs[j + 1] = run;
                if run > size {
                    (at, there, size) = (i + 1 - run, j + 1 - run, run);
                }
            }
        }
        before = runs;
    }
    while at > 0 && there > 0 && one[at - 1] == other[there - 1] {
        (at, there, size) = (at - 1, there - 1, size + 1);
    }
    while one.get(at + size).is_some_and(|ch| other.get(there + size) == Some(ch)) {
        size += 1;
    }
    (at, there, size)
}

/// How many characters two texts share, in the same order.
fn in_common(one: &[char], other: &[char], frequent: &HashSet<char>) -> usize {
    let (at, there, size) = longest_run(one, other, frequent);
    if size == 0 {
        return 0;
    }
    size + in_common(&one[..at], &other[..there], frequent) + in_common(&one[at + size..], &other[there + size..], frequent)
}

/// The option most like a word, as `difflib.get_close_matches` chooses it.
fn closest<'a>(word: &str, options: &[&'a String]) -> Option<&'a String> {
    let word: Vec<char> = word.chars().collect();
    let mut frequent = HashMap::new();
    if word.len() >= 200 {
        word.iter().for_each(|&ch| *frequent.entry(ch).or_insert(0) += 1);
    }
    let frequent = frequent.into_iter().filter(|&(_, times)| times > word.len() / 100 + 1).map(|(ch, _)| ch).collect();
    let alike = |option: &'a String| {
        let option: Vec<char> = option.chars().collect();
        let ratio = |shared: usize| 2.0 * shared as f64 / (option.len() + word.len()) as f64;
        let is_possible = ratio(option.len().min(word.len())) >= SPELLING;
        is_possible.then(|| ratio(in_common(&option, &word, &frequent))).filter(|&ratio| ratio >= SPELLING)
    };
    let rated = options.iter().filter_map(|&option| Some((alike(option)?, option)));
    rated.max_by(|one, other| one.0.total_cmp(&other.0).then_with(|| one.1.cmp(other.1))).map(|(_, option)| option)
}

/// Words both questions have, a misspelled one included. Empty when one word took the place of another: "rye bread" is
/// not "sourdough bread", however alike the rest is.
fn shared<'a>(want: &'a BTreeSet<String>, words: &'a BTreeSet<String>) -> BTreeSet<&'a String> {
    let mut common: BTreeSet<&String> = want.intersection(words).collect();
    let missing: Vec<&String> = words.difference(want).collect();
    if !missing.is_empty() {
        for word in want.difference(words) {
            let Some(meant) = Some(word).filter(|word| length(word) > 4).and_then(|word| closest(word, &missing)) else {
                return BTreeSet::new();
            };
            common.insert(meant);
        }
    }
    common
}

/// Earlier questions that say nearly the same, with their answer. A different number or name is another question, so the
/// rarest words weigh the most and the numbers have to match.
pub fn similar(db: &Db, text: &str, project: Option<&str>, limit: usize) -> Option<Value> {
    let want = if length(text) <= LONGEST { words(text) } else { BTreeSet::new() };
    if want.len() < MIN_WORDS || has_mention(text) {
        return Some(json!([]));
    }
    let rows = db
        .query(
            "SELECT t.id, t.objective, t.created_at, json_extract(t.meta,'$.project'), json_extract(t.meta,'$.session') \
             FROM tasks t LEFT JOIN session_meta m ON m.project=json_extract(t.meta,'$.project') AND m.session=json_extract(t.meta,'$.session') \
             WHERE t.kind IN ('ask','council') AND t.status IN ('completed','partial') AND json_extract(t.meta,'$.session') IS NOT NULL \
             AND coalesce(json_extract(t.meta,'$.verdict'),'')<>'rechazada' AND coalesce(json_extract(t.meta,'$.automatic_audit'),0)=0 \
             AND m.estado IS NULL ORDER BY t.created_at DESC LIMIT ?",
            &[Cell::Int(LOOK_BACK)],
        )
        .ok()?;
    let seen: Vec<_> = rows.iter().map(|row| (row, words(row[1].text()))).collect();
    let mut known: HashMap<&String, usize> = HashMap::new();
    seen.iter().flat_map(|(_, words)| words).for_each(|word| *known.entry(word).or_default() += 1);
    let weight = |word: &String| (1.0 + (seen.len() + 1) as f64 / (1 + known.get(word).unwrap_or(&0)) as f64).ln();
    let weigh = |words: &BTreeSet<String>| words.iter().map(weight).sum::<f64>();
    let (total, asked) = (weigh(&want), exact(text));
    let mut hits = Vec::new();
    for (row, words) in &seen {
        let common = shared(&want, words);
        if common.len() < MIN_WORDS || exact(row[1].text()) != asked {
            continue;
        }
        let score = 2.0 * common.into_iter().map(weight).sum::<f64>() / (total + weigh(words));
        if score >= MIN_SCORE {
            let is_here = project.is_some_and(|project| matches!(&row[3], Cell::Text(own) if own == project));
            hits.push((decimals(score + if is_here { 0.05 } else { 0.0 }, 2), row));
        }
    }
    // The newest come first already.
    hits.sort_by(|one, other| other.0.total_cmp(&one.0));
    let (mut out, mut questions) = (Vec::new(), HashSet::new());
    for (_, row) in hits {
        let answers = db
            .query(
                "SELECT provider FROM attempts WHERE task_id=? AND status='succeeded' AND superseded_by IS NULL \
                 AND trim(coalesce(output,''))<>'' ORDER BY ended_at",
                &[row[0].text().into()],
            )
            .ok()?;
        if answers.is_empty() || !questions.insert(squeeze(&fold(row[1].text()))) {
            continue;
        }
        let providers: Option<Vec<Value>> = answers.iter().map(|answer| from_cell(&answer[0])).collect();
        out.push(json!({
            "task": from_cell(&row[0])?, "project": from_cell(&row[3])?, "session": from_cell(&row[4])?,
            "question": first(row[1].text(), 300), "providers": providers?, "at": from_cell(&row[2])?,
        }));
        if out.len() == limit {
            break;
        }
    }
    Some(out.into())
}
