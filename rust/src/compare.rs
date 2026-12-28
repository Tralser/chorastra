//! How the answers to the same question differ, without a model: how alike their texts are and which places of the code
//! each one names. It does not tell which one is right.

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::db::{Cell, Db};
use crate::json::{from_cell, object};
use crate::messages::Texts;
use crate::text::{decimals, length};

/// An answer that counts, as the comparison names it.
struct Answer {
    id: String,
    provider: String,
    text: String,
    places: BTreeSet<String>,
}

/// The files and lines that a text names.
fn places(text: &str) -> BTreeSet<String> {
    static PLACE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"[\p{L}\p{N}_./-]+\.(?:py|md|json|js|ts|toml|ya?ml|txt):\d+(?:-\d+)?").expect("the pattern is checked by the tests")
    });
    PLACE.find_iter(text).map(|found| found.as_str().to_owned()).collect()
}

/// The answers of a task compared by pairs. Nothing when something stored is not as expected.
pub fn compare(db: &Db, task: &str, texts: &Texts) -> Option<Value> {
    let sql = "SELECT id, provider, output, usage, duration_s FROM attempts WHERE task_id=? AND status='succeeded' \
               AND superseded_by IS NULL AND output<>'' ORDER BY rowid";
    let (mut answers, mut shown) = (Vec::new(), Vec::new());
    for row in db.query(sql, &[task.into()]).ok()? {
        let usage = if matches!(row[3], Cell::Null) || row[3].text().is_empty() { Map::new() } else { object(&row[3])? };
        let used = |name: &str| usage.get(name).cloned().unwrap_or(Value::Null);
        let answer = Answer {
            id: row[0].text().to_owned(),
            provider: row[1].text().to_owned(),
            text: row[2].text().to_owned(),
            places: places(row[2].text()),
        };
        shown.push(json!({
            "attempt": answer.id, "provider": answer.provider, "chars": length(&answer.text), "refs": answer.places,
            "input_total": used("input_total"), "output": used("output"), "duration_s": from_cell(&row[4])?,
        }));
        answers.push(answer);
    }
    let pairs = answers.iter().enumerate().flat_map(|(at, one)| answers[at + 1..].iter().map(move |other| (one, other)));
    let pairs: Vec<Value> = pairs
        .map(|(one, other)| {
            json!({
                "a": one.provider, "b": other.provider, "attempt_a": one.id, "attempt_b": other.id,
                "similitud_texto": decimals(likeness(&one.text, &other.text), 3),
                "refs_comunes": one.places.intersection(&other.places).collect::<Vec<_>>(),
                "solo_a": one.places.difference(&other.places).collect::<Vec<_>>(),
                "solo_b": other.places.difference(&one.places).collect::<Vec<_>>(),
            })
        })
        .collect();
    Some(json!({"task": task, "respuestas": shown, "pares": pairs, "nota": texts.get("compare_note")}))
}

/// How much of two texts is the same, from 0 to 1, with the method of the `difflib` module of Python.
pub fn likeness(one: &str, other: &str) -> f64 {
    let (a, b): (Vec<char>, Vec<char>) = (one.chars().collect(), other.chars().collect());
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    let mut at: HashMap<char, Vec<usize>> = HashMap::new();
    for (n, ch) in b.iter().enumerate() {
        at.entry(*ch).or_default().push(n);
    }
    // In a long text, a very common character does not start a match.
    if b.len() >= 200 {
        at.retain(|_, places| places.len() <= b.len() / 100 + 1);
    }
    let mut runs = Runs { before: vec![0; b.len()], now: vec![0; b.len()] };
    let (mut same, mut left) = (0, vec![(0, a.len(), 0, b.len())]);
    while let Some((from_a, to_a, from_b, to_b)) = left.pop() {
        let (in_a, in_b, size) = runs.longest(&a, &b, &at, (from_a, to_a, from_b, to_b));
        if size == 0 {
            continue;
        }
        same += size;
        if from_a < in_a && from_b < in_b {
            left.push((from_a, in_a, from_b, in_b));
        }
        if in_a + size < to_a && in_b + size < to_b {
            left.push((in_a + size, to_a, in_b + size, to_b));
        }
    }
    2.0 * same as f64 / (a.len() + b.len()) as f64
}

/// How long the match that ends at each character of the second text is, for one character of the first and the next.
struct Runs {
    before: Vec<usize>,
    now: Vec<usize>,
}

impl Runs {
    /// The first of the longest matches between two parts: where it starts in each, and its size.
    fn longest(
        &mut self,
        a: &[char],
        b: &[char],
        at: &HashMap<char, Vec<usize>>,
        (from_a, to_a, from_b, to_b): (usize, usize, usize, usize),
    ) -> (usize, usize, usize) {
        let inside = |ch: &char| -> &[usize] {
            let Some(places) = at.get(ch) else { return &[] };
            &places[places.partition_point(|&n| n < from_b)..places.partition_point(|&n| n < to_b)]
        };
        let (mut in_a, mut in_b, mut size) = (from_a, from_b, 0);
        let mut last: &[usize] = &[];
        for (n, ch) in a.iter().enumerate().take(to_a).skip(from_a) {
            let places = inside(ch);
            for &m in places {
                let run = 1 + if m > from_b { self.before[m - 1] } else { 0 };
                self.now[m] = run;
                if run > size {
                    (in_a, in_b, size) = (n + 1 - run, m + 1 - run, run);
                }
            }
            last.iter().for_each(|&m| self.before[m] = 0);
            std::mem::swap(&mut self.before, &mut self.now);
            last = places;
        }
        last.iter().for_each(|&m| self.before[m] = 0);
        while in_a > from_a && in_b > from_b && a[in_a - 1] == b[in_b - 1] {
            (in_a, in_b, size) = (in_a - 1, in_b - 1, size + 1);
        }
        while in_a + size < to_a && in_b + size < to_b && a[in_a + size] == b[in_b + size] {
            size += 1;
        }
        (in_a, in_b, size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texts_are_as_alike_as_in_python() {
        let common = "ab ".repeat(100);
        for (one, other, expected) in [
            ("abcd", "bcde", 0.75),
            ("", "", 1.0),
            ("", "x", 0.0),
            ("tide", "diet", 0.25),
            ("diet", "tide", 0.5),
            ("árbol año", "arbol año", 16.0 / 18.0),
            (common.as_str(), common.as_str(), 1.0),
            (&format!("x{common}"), &format!("{common}y"), 0.0),
        ] {
            assert!((likeness(one, other) - expected).abs() < 1e-12, "{one} {other}: {}", likeness(one, other));
        }
    }

    #[test]
    fn places_are_named_once() {
        let found = places("See src/a.py:3-5, src/a.py:3-5 and ./año.yml:10. Not a.rs:1 nor b.py: 2.");
        assert_eq!(found.into_iter().collect::<Vec<_>>(), ["./año.yml:10", "src/a.py:3-5"]);
    }
}
