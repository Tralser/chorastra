//! Say the same with fewer words: what a program repeats in its records, and the empty space of a data file.
//!
//! Only long texts are changed, and a few lines of a file that are named by their numbers go as they are.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::text::length;

/// A shorter text goes whole.
const LONG: usize = 6000;
/// How many lines of a kind are nothing new.
const COMMON: usize = 12;
/// How many of the first ones of a common kind stay.
const FIRST: usize = 3;
/// How many lines before a strange one, and after it, tell how it came to happen.
const AROUND: usize = 3;
/// The numbers of a line whose highest value is kept.
const NUMBERS: usize = 4;

static COLOUR: LazyLock<Regex> = LazyLock::new(|| fixed(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)"));
static LEVEL: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"\b(?:TRACE|DEBUG|INFO|NOTICE|WARN|WARNING|ERROR|FATAL|CRITICAL)\b|\[(?:debug|info|warn|error)\]"));
static WHEN: LazyLock<Regex> =
    LazyLock::new(|| fixed(r"^\W{0,2}(?:\d{4}-\d\d-\d\d[T ]?)?(?:\d\d:\d\d:\d\d(?:[.,]\d+)?)?(?:Z|[+-]\d\d:?\d\d)?"));
/// What changes from a line to the next one of its kind.
static CHANGES: LazyLock<Regex> = LazyLock::new(|| {
    fixed(r#""[^"\n]*"|'[^'\n]*'|\b[0-9a-fA-F]{8}(?:-?[0-9a-fA-F]{4,}){0,4}\b|(?:[A-Za-z]:)?(?:[/\\][\w.@%~+-]+)+|\d+(?:\.\d+)?"#)
});

fn fixed(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the patterns are checked by the tests")
}

/// The text of a file in as few words as it can be said. Nothing when it has to go as it is.
pub fn file(name: &str, text: &str) -> Option<String> {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).unwrap_or_default();
    match ending.as_str() {
        "json" => (length(text) > LONG).then(|| packed(text)).flatten(),
        "log" | "out" | "err" | "trace" => records(text, true),
        "txt" | "" => records(text, false),
        _ => None,
    }
}

/// The same for what somebody writes or pastes.
pub fn message(text: &str) -> Option<String> {
    records(text, false)
}

/// The records of a program without what they repeat.
fn records(text: &str, is_known: bool) -> Option<String> {
    let plain = if text.contains('\x1b') { COLOUR.replace_all(text, "") } else { text.into() };
    // A line that is written over itself ends as its last version.
    let lines: Vec<&str> = plain.lines().map(|line| line.trim_end().rsplit('\r').next().unwrap_or_default()).collect();
    let is_changed = plain.len() != text.len();
    let clean = || is_changed.then(|| lines.join("\n"));
    if length(&plain) <= LONG {
        return clean();
    }
    let full = lines.iter().filter(|line| !line.is_empty()).count();
    if !is_known && lines.iter().filter(|line| LEVEL.is_match(line)).count() * 3 < full {
        return clean();
    }

    let kinds: Vec<(String, Vec<f64>)> = lines.iter().map(|line| kind(line)).collect();
    let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
    for (at, (kind, _)) in kinds.iter().enumerate() {
        places.entry(kind).or_default().push(at);
    }
    let mut stays = vec![false; lines.len()];
    for places in places.values() {
        let is_common = places.len() > COMMON;
        let kept = if is_common { &places[..FIRST] } else { &places[..] };
        for &at in kept {
            // What is strange, or common but new here, tells more with what was around it.
            let around = if is_common { 0 } else { AROUND };
            stays[at.saturating_sub(around)..(at + around + 1).min(lines.len())].fill(true);
        }
        stays[places[places.len() - 1]] = true;
        if is_common {
            for number in 0..kinds[places[0]].1.len().min(NUMBERS) {
                let value = |at: &usize| kinds[*at].1.get(number).copied().unwrap_or(f64::MIN);
                let most = places.iter().copied().max_by(|a, b| value(a).total_cmp(&value(b)));
                stays[most.unwrap_or(places[0])] = true;
            }
        }
    }

    let mut out: Vec<String> = Vec::new();
    let mut left = 0;
    for (at, line) in lines.iter().enumerate() {
        if stays[at] {
            if left > 0 {
                out.push(skipped(left));
                left = 0;
            }
            out.push((*line).to_owned());
        } else {
            left += 1;
        }
    }
    if left > 0 {
        out.push(skipped(left));
    }
    let mut common: Vec<(&&str, &Vec<usize>)> = places.iter().filter(|(kind, places)| places.len() > COMMON && !kind.is_empty()).collect();
    common.sort_by_key(|(_, places)| (std::cmp::Reverse(places.len()), places[0]));
    out.push("[In the whole text, the lines that repeat with other values are these:".into());
    out.extend(common.iter().take(20).map(|(kind, places)| format!("{} × {}", places.len(), kind.trim())));
    out.push("Of each one you have the first, the last and those with the highest numbers. The other lines are all here.]".into());
    let out = out.join("\n");
    // It has to be worth the trouble of reading it with holes.
    if length(&out) * 4 < length(&plain) * 3 { Some(out) } else { clean() }
}

fn skipped(count: usize) -> String {
    format!("[… {count} lines]")
}

/// A line without what changes in the ones of its kind, and its numbers.
fn kind(line: &str) -> (String, Vec<f64>) {
    let line = &line[WHEN.find(line).map_or(0, |when| when.end())..];
    let mut numbers = Vec::new();
    let kind = CHANGES.replace_all(line, |found: &regex::Captures| {
        if let Ok(number) = found[0].parse::<f64>() {
            numbers.push(number);
        }
        "#"
    });
    (kind.into_owned(), numbers)
}

/// A JSON text without the space between its parts. Nothing when it is not one.
fn packed(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text).ok()?;
    let mut out = String::with_capacity(text.len());
    let (mut is_text, mut is_escaped) = (false, false);
    for ch in text.chars() {
        if is_text {
            is_text = is_escaped || ch != '"';
            is_escaped = ch == '\\' && !is_escaped;
        } else if ch.is_ascii_whitespace() {
            continue;
        } else {
            is_text = ch == '"';
        }
        out.push(ch);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log() -> String {
        let mut lines: Vec<String> = (0..900)
            .map(|n| {
                format!(
                    "2026-12-30 10:{:02}:{:02} INFO request /items/{n} took {} ms",
                    n / 60,
                    n % 60,
                    if n == 500 { 9000 } else { 10 + n % 7 }
                )
            })
            .collect();
        lines[700] = "2026-12-30 10:11:40 ERROR pool is empty, 32 of 32 used".into();
        lines.join("\n")
    }

    #[test]
    fn a_long_record_keeps_what_is_strange() {
        let (whole, short) = (log(), file("app.log", &log()).unwrap());
        assert!(length(&short) * 20 < length(&whole), "{short}");
        for kept in [
            "/items/0 ",
            "/items/899 ",
            "took 9000 ms",
            "pool is empty, 32 of 32",
            "/items/697 ",
            "/items/703 ",
            "899 × INFO request # took # ms",
        ] {
            assert!(short.contains(kept), "{kept}\n{short}");
        }
        assert_eq!(message(&format!("Why?\n{whole}")).unwrap().lines().next(), Some("Why?"));
    }

    #[test]
    fn what_is_not_a_record_goes_as_it_is() {
        let table = (0..900).map(|n| format!("2026-12-30 10:00:00,{n},kitchen")).collect::<Vec<_>>().join("\n");
        assert_eq!((file("data.csv", &table), file("data.txt", &table), message(&table)), (None, None, None));
        assert_eq!(file("app.log", "INFO one\nINFO two"), None);
        assert_eq!(file("app.log", "\x1b[32mok\x1b[0m 10%").as_deref(), Some("ok 10%"));
        let different = (0..300).map(|n| format!("INFO {}", "word".repeat(n + 1))).collect::<Vec<_>>().join("\n");
        assert_eq!(file("app.log", &different), None);
    }

    #[test]
    fn data_loses_only_its_empty_space() {
        let rows: Vec<_> = (0..200).map(|n| serde_json::json!({"name": format!("a \"b\" \\ {n}"), "value": 1.50})).collect();
        let long = serde_json::to_string_pretty(&rows).unwrap();
        let short = file("a.json", &long).unwrap();
        assert_eq!(short, serde_json::to_string(&rows).unwrap());
        assert_eq!((file("a.json", "[1, 2]"), file("a.json", &format!("{long}x"))), (None, None));
    }
}
