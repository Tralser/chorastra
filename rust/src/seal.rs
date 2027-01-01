//! What can be known of an answer without asking anybody: whether its sums are right, its totals add up, the files and lines it names
//! are there, its quotes are literal and, if the user wants, its links lead somewhere. It says nothing of the rest, and it keeps quiet when it is not sure.

mod links;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Map, Value, json};

use crate::atlas;
use crate::config;
use crate::db::Db;
use crate::json::object;
use crate::send::files::Rules;
use crate::text::first;

/// How many things are kept of an answer.
const MOST: usize = 24;
/// The fewest words of a quote that is looked for.
const WORDS: usize = 5;

/// Something that was looked at.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// `sum`, `total`, `file`, `line`, `quote`, `link` or `site`.
    pub kind: &'static str,
    /// As the answer says it.
    pub what: String,
    /// What there is in its place, when it is wrong.
    pub instead: Option<String>,
}

impl Finding {
    fn right(kind: &'static str, what: &str) -> Self {
        Finding { kind, what: first(what.trim(), 200).to_owned(), instead: None }
    }

    fn wrong(kind: &'static str, what: &str, instead: String) -> Self {
        Finding { instead: Some(first(&instead, 300).to_owned()), ..Self::right(kind, what) }
    }
}

/// The folder that an answer speaks of.
pub trait Folder {
    /// The files that may be read, by their path in it.
    fn paths(&self) -> Vec<String>;
    /// How many lines one of them has. Nothing when it is not text.
    fn lines(&self, path: &str) -> Option<usize>;
    /// Whether something is there, though it may not be read.
    fn has(&self, path: &str) -> bool;
}

/// The one of a project.
pub struct Place {
    pub rules: Rules,
    pub root: PathBuf,
}

impl Folder for Place {
    fn paths(&self) -> Vec<String> {
        atlas::paths(&self.rules, &self.root)
    }

    fn lines(&self, path: &str) -> Option<usize> {
        atlas::text(&self.rules, &self.root, path).map(|text| text.lines().count())
    }

    fn has(&self, path: &str) -> bool {
        !path.split('/').any(|part| part == "..") && self.root.join(path).exists()
    }
}

/// Look at an answer. `given` is what was sent, and `folder` is the one of its project.
pub fn look(said: &str, given: &str, folder: Option<&dyn Folder>) -> Vec<Finding> {
    let prose = without_code(said);
    let mut found = sums(&prose);
    found.extend(totals(&prose));
    found.extend(folder.map(|folder| places(&prose, given, folder)).unwrap_or_default());
    found.extend(quotes(&prose, given));
    let mut once: Vec<Finding> = Vec::new();
    for one in found {
        if !once.contains(&one) {
            once.push(one);
        }
    }
    in_order(once)
}

/// What is wrong matters more than what is right.
fn in_order(mut found: Vec<Finding>) -> Vec<Finding> {
    found.sort_by_key(|one| one.instead.is_none());
    found.truncate(MOST);
    found
}

/// As it is kept. Nothing when there was nothing to look at.
fn json(found: &[Finding]) -> Option<Value> {
    let one = |one: &Finding| json!({"kind": one.kind, "what": one.what, "instead": one.instead});
    (!found.is_empty()).then(|| found.iter().map(one).collect())
}

/// A pattern that is written here.
macro_rules! pattern {
    ($text:expr) => {{
        static FOUND: LazyLock<Regex> = LazyLock::new(|| Regex::new($text).expect("the pattern is checked by the tests"));
        &*FOUND
    }};
}

/// The text without its blocks of code, and with its formulas as they are read.
fn without_code(said: &str) -> String {
    let mut is_code = false;
    let lines = said.lines().filter(|line| {
        let is_fence = line.trim_start().starts_with("```") || line.trim_start().starts_with("~~~");
        is_code ^= is_fence;
        !is_code && !is_fence
    });
    let text = lines.collect::<Vec<_>>().join("\n");
    let text = pattern!(r"\\(?:mathbf|mathrm|textbf|text|boxed)\{([^{}\n]*)\}").replace_all(&text, "$1").into_owned();
    [
        ("\\times", "×"),
        ("\\cdot", "·"),
        ("\\div", "÷"),
        ("\\approx", "≈"),
        ("\\%", "%"),
        ("\\,", ""),
        ("\\$", "$"),
        ("**", ""),
        ("\u{a0}", " "),
    ]
    .iter()
    .fold(text, |text, (from, to)| text.replace(from, to))
}

/// A number in one of the two ways of writing it, with its decimals.
fn number(written: &str, decimal: char) -> Option<(f64, i32)> {
    let grouping = if decimal == '.' { ',' } else { '.' };
    let bare: String = written.chars().filter(|ch| *ch != ' ').map(|ch| if ch == '−' { '-' } else { ch }).collect();
    let (whole, rest) = bare.split_once(decimal).map_or((bare.as_str(), ""), |(whole, rest)| (whole, rest));
    let mut groups = whole.trim_start_matches('-').split(grouping);
    let is_first = groups.next().is_some_and(|group| !group.is_empty() && (!whole.contains(grouping) || group.len() <= 3));
    if !is_first || groups.any(|group| group.len() != 3) || rest.contains([',', '.']) {
        return None;
    }
    let value = format!("{}.{}", whole.replace(grouping, ""), if rest.is_empty() { "0" } else { rest });
    Some((value.parse().ok()?, rest.len() as i32))
}

/// A number as the answer would have written it.
fn written(value: f64, decimals: i32, decimal: char) -> String {
    let text = format!("{value:.*}", decimals.clamp(0, 6) as usize);
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_owned() } else { text };
    text.replace('.', &decimal.to_string())
}

const NUMBER: &str = r"[-−]?\d+(?:[.,]\d+)*";

/// The operations with their result: `12 × 3 = 36`, or `15 % of 80 is 12`.
fn sums(text: &str) -> Vec<Finding> {
    static SUM: LazyLock<Regex> = LazyLock::new(|| {
        let one = format!(r"[€$£]?[ \t]?{NUMBER}[ \t]?[€$£%]?");
        let whole = format!(r"({one}(?:[ \t]*(?:[+×·÷*/−-]|\bx\b)[ \t]*{one})+)[ \t]*([=≈])[ \t]*([€$£]?[ \t]?{NUMBER})([ \t]?%)?");
        Regex::new(&whole).expect("the pattern is checked by the tests")
    });
    static SHARE: LazyLock<Regex> = LazyLock::new(|| {
        let whole = format!(
            r"(?i)({NUMBER})[ \t]?%[ \t]+(?:de|of)[ \t]+(?:the[ \t]+)?[€$£]?({NUMBER})[ \t]?[€$£]?[ \t]*(?:=|≈|es|son|is|are|equals)[ \t]*[€$£]?({NUMBER})"
        );
        Regex::new(&whole).expect("the pattern is checked by the tests")
    });
    // Formulas in code say something else.
    let text = pattern!(r"`[^`\n]*`").replace_all(text, "`");
    let is_alone = |found: &Captures| {
        let whole = found.get(0).expect("it is there");
        let start = whole.end() - whole.as_str().trim_start().len();
        let line = &text[text[..start].rfind('\n').map_or(0, |at| at + 1)..start];
        // What opens an item of a list is not a sign.
        let line = pattern!(r"^\s*(?:[*+-]|\d+[.)])\s").replace(line, "");
        let before = line.trim_end_matches([' ', '$', '€']).chars().last();
        let touching = text[..start].chars().last();
        let after = &text[whole.end()..];
        // A part of something longer, or a result in other units.
        !before.is_some_and(|ch| "+-−×·÷*/^(√".contains(ch))
            && !touching.is_some_and(|ch| ch.is_alphanumeric() || ".,:_^".contains(ch))
            && !pattern!(r"^(?:[\d^²³:]|[.,]\d|\s*[+−×·÷*/^]|\s*-\s*\d|\s?(?i:k|m|bn|mil|mill[oó]n|million|billion|thousand|millones)\b)")
                .is_match(after)
            && !(whole.as_str().contains(['€', '$', '£']) && pattern!(r"^\s?(?i:c[eé]nt|cent)").is_match(after))
    };
    let mut out = Vec::new();
    for found in SUM.captures_iter(&text).filter(|found| is_alone(found)) {
        let is_near = &found[2] == "≈";
        out.extend(judged(&found[0], |decimal| {
            let (value, most) = worked_out(&found[1], decimal)?;
            let (told, decimals) = number(bare(&found[3]), decimal)?;
            // Shares that are only added up are already in hundredths.
            let share = if found.get(4).is_some() && !is_of_shares(&found[1]) { 100.0 } else { 1.0 };
            Some(((value.0 * share, value.1 * share), told, decimals, most, is_near))
        }));
    }
    for found in SHARE.captures_iter(&text).filter(|found| is_alone(found)) {
        out.extend(judged(&found[0], |decimal| {
            let [(share, _), (whole, _), (told, decimals)] =
                [number(&found[1], decimal)?, number(&found[2], decimal)?, number(&found[3], decimal)?];
            let value = share * whole / 100.0;
            // Another share cannot be the result of one: "20 % of 50 is 10 %" speaks of something else.
            Some(((value, value), told, decimals, if value.fract() == 0.0 { 0.0 } else { 1.0 }, false))
        }));
    }
    out
}

fn bare(written: &str) -> &str {
    written.trim_matches(|ch: char| ch.is_whitespace() || "€$£%".contains(ch))
}

/// What a sum comes to between its limits, what the answer says with its decimals, how many of its last units may be missing, and
/// whether it is only about.
type Told = ((f64, f64), f64, i32, f64, bool);

/// It is right if it is right in one of the two ways of writing numbers.
fn judged(what: &str, told: impl Fn(char) -> Option<Told>) -> Option<Finding> {
    let mut nearest: Option<(f64, String)> = None;
    for decimal in ['.', ','] {
        let Some(((low, high), said, decimals, units, is_near)) = told(decimal) else { continue };
        let room = 10_f64.powi(-decimals) * units + (low.abs() * if is_near { 0.03 } else { 1e-9 });
        if said >= low - room && said <= high + room {
            return Some(Finding::right("sum", what));
        }
        let value = f64::midpoint(low, high);
        let away = (value - said).abs() / value.abs().max(said.abs());
        if nearest.as_ref().is_none_or(|(other, _)| away < *other) {
            nearest = Some((away, written(value, decimals.max(2), decimal)));
        }
    }
    Some(Finding::wrong("sum", what, nearest?.1))
}

fn has_product(operations: &str) -> bool {
    operations.contains(['×', '·', '÷', '*', '/', 'x'])
}

/// Whether every number is a share, and they are only added up.
fn is_of_shares(operations: &str) -> bool {
    !has_product(operations) && pattern!(r"^(?:\s*[+−-]?\s*\d[\d.,]*\s?%)+\s*$").is_match(operations)
}

/// What some operations come to, products first, and how many units of the last figure the result may be away.
fn worked_out(operations: &str, decimal: char) -> Option<((f64, f64), f64)> {
    let signs = pattern!(r"^\s*([+×·÷*/−-]|x\b)\s*");
    let one = pattern!(r"^\s*[€$£]?\s?([-−]?\d+(?:[.,]\d+)*)\s?([€$£%]?)");
    let has_product = has_product(operations);
    // "200 + 10 %" may mean that a tenth of it is added.
    if !is_of_shares(operations) && pattern!(r"[+−-]\s*\d[\d.,]*\s?%\s*(?:[+−-]|$)").is_match(operations) {
        return None;
    }
    let (mut rest, mut sign) = (operations, '+');
    let (mut sum, mut term): ((f64, f64), Option<(f64, f64)>) = ((0.0, 0.0), None);
    let mut is_exact = true;
    loop {
        let found = one.captures(rest)?;
        let (mut value, decimals) = number(&found[1], decimal)?;
        // What was rounded may be a little more or less, which a product makes larger.
        let mut about = if decimals > 0 && has_product { 0.5 * 10_f64.powi(-decimals) } else { 0.0 };
        is_exact &= decimals == 0;
        if &found[2] == "%" {
            // A share of something is multiplied, and in a sum of shares it is only a unit.
            if has_product {
                (value, about, is_exact) = (value / 100.0, about / 100.0, false);
            }
        }
        rest = &rest[found.get(0)?.end()..];
        let ends = |(low, high): (f64, f64), by: &dyn Fn(f64, f64) -> f64| {
            let all = [by(low, value - about), by(low, value + about), by(high, value - about), by(high, value + about)];
            (all.iter().copied().fold(f64::INFINITY, f64::min), all.iter().copied().fold(f64::NEG_INFINITY, f64::max))
        };
        term = Some(match (sign, term) {
            ('×', Some(before)) => ends(before, &|a, b| a * b),
            ('÷', Some(before)) => {
                if value.abs() <= about {
                    return None;
                }
                is_exact = false;
                ends(before, &|a, b| a / b)
            }
            (sign, before) => {
                let before = before.unwrap_or_default();
                sum = (sum.0 + before.0, sum.1 + before.1);
                if sign == '-' { (-value - about, -value + about) } else { (value - about, value + about) }
            }
        });
        if rest.trim().is_empty() {
            let last = term.unwrap_or_default();
            return Some(((sum.0 + last.0, sum.1 + last.1), if is_exact { 0.0 } else { 1.0 }));
        }
        let found = signs.captures(rest)?;
        sign = match &found[1] {
            "+" => '+',
            "-" | "−" => '-',
            "÷" | "/" => '÷',
            _ => '×',
        };
        rest = &rest[found.get(0)?.end()..];
    }
}

/// The totals of the tables: the last row, when it says that it is one.
fn totals(text: &str) -> Vec<Finding> {
    let cells = |line: &str| -> Vec<String> { line.trim().trim_matches('|').split('|').map(|cell| cell.trim().to_owned()).collect() };
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let is_row = |line: &&&str| line.trim_start().starts_with('|');
    let mut at = 0;
    while at < lines.len() {
        let rows: Vec<Vec<String>> = lines[at..].iter().take_while(is_row).map(|line| cells(line)).collect();
        at += rows.len().max(1);
        let is_rule = |row: &Vec<String>| row.iter().all(|cell| !cell.is_empty() && cell.chars().all(|ch| "-: ".contains(ch)));
        let [names, rule, body @ .., last] = &rows[..] else { continue };
        let says_total = |row: &Vec<String>| pattern!(r"(?i)^[_*\s]*(?:sub)?(?:total(?:es|s)?|sum|suma)\b").is_match(&row[0]);
        // With parts that are already added up, it is not known what goes in.
        if !is_rule(rule) || body.len() < 2 || !says_total(last) || body.iter().any(says_total) {
            continue;
        }
        for (column, (name, total)) in names.iter().zip(last).enumerate().skip(1) {
            let values: Option<Vec<&str>> = body.iter().map(|row| row.get(column).map(|cell| bare(cell))).collect();
            let Some(values) = values.filter(|_| !total.contains('%') && !total.is_empty()) else { continue };
            let what = format!("{name}: {total}");
            let (mut instead, mut is_right) = (None, false);
            for decimal in ['.', ','] {
                let read: Option<Vec<(f64, i32)>> = values.iter().map(|cell| number(cell, decimal)).collect();
                let (Some(read), Some((told, decimals))) = (read, number(bare(total), decimal)) else { continue };
                let sum: f64 = read.iter().map(|(value, _)| value).sum();
                let most = read.iter().map(|(_, decimals)| *decimals).max().unwrap_or_default();
                let room = if most > decimals { 10_f64.powi(-decimals) } else { 1e-6 };
                // Some columns are not added up: their last row has the average, or the highest.
                let average = sum / read.len() as f64;
                let is_other =
                    (told - average).abs() <= 10_f64.powi(-decimals) || read.iter().any(|(value, _)| (value - told).abs() < 1e-9);
                if (sum - told).abs() <= room {
                    is_right = true;
                } else if !is_other {
                    instead.get_or_insert_with(|| written(sum, most.max(decimals), decimal));
                } else {
                    instead = None;
                    break;
                }
            }
            if is_right {
                out.push(Finding::right("total", &what));
            } else if let Some(instead) = instead {
                out.push(Finding::wrong("total", &what, instead));
            }
        }
    }
    out
}

/// The files that the answer names, with their lines when it says them.
fn places(text: &str, given: &str, folder: &dyn Folder) -> Vec<Finding> {
    let named = pattern!(r"[`(\[]([\w.@+-]+(?:[/\\][\w.@+-]+)*\.[A-Za-z]\w{0,7})(?::(\d{1,6})(?:[-–](\d{1,6}))?)?[`)\]]");
    let mut known: Option<Vec<String>> = None;
    let mut out = Vec::new();
    for found in named.captures_iter(text) {
        let path = found[1].replace('\\', "/");
        let what = &found[0][1..found[0].len() - 1];
        let known = known.get_or_insert_with(|| folder.paths());
        if known.is_empty() {
            break;
        }
        let ends = format!("/{path}");
        let same: Vec<&String> = known.iter().filter(|one| **one == path || one.ends_with(&ends)).collect();
        let last = found.get(3).or(found.get(2)).and_then(|line| line.as_str().parse::<usize>().ok());
        let is_known = !same.is_empty();
        let lines = last.and_then(|last| Some((last, same.iter().filter_map(|one| folder.lines(one)).max()?)));
        match lines {
            Some((last, lines)) if last > lines => out.push(Finding::wrong("line", what, lines.to_string())),
            Some(_) => out.push(Finding::right("line", what)),
            None if is_known => out.push(Finding::right("file", what)),
            // It is only missing when its folder is there, nobody sent it, and the answer does not speak of making it.
            None => {
                let around = path.rsplit_once('/').map(|(around, _)| format!("{around}/"));
                let is_near = around.is_some_and(|around| known.iter().any(|one| one.starts_with(&around)));
                let at = found.get(0).expect("it is there").start();
                let line = &text[text[..at].rfind('\n').map_or(0, |at| at + 1)..];
                let line = line.lines().next().unwrap_or_default();
                let is_new = pattern!(
                    r"(?i)\b(?:cre\w*|new|nuev\w*|add\w*|añad\w*|agreg\w*|writ\w*|escrib\w*|guard\w*|save\w*|gener\w*|renam\w*|renombr\w*|mov\w*|would|could|podr\w*|example|ejemplo|like|como|no existe|missing|falta\w*|delet\w*|borr\w*|elimin\w*|not exist|doesn't exist|remov\w*)"
                );
                if is_near && !given.contains(&path) && !is_new.is_match(line) && !folder.has(&path) {
                    out.push(Finding::wrong("file", what, String::new()));
                }
            }
        }
    }
    out
}

/// A word as it is compared, and where it is.
struct Word {
    plain: String,
    from: usize,
    to: usize,
}

fn words(text: &str) -> Vec<Word> {
    let is_part = |ch: char| ch.is_alphanumeric() || ch == '%';
    let mut out: Vec<Word> = Vec::new();
    for (at, ch) in text.char_indices().filter(|(_, ch)| is_part(*ch)) {
        match out.last_mut().filter(|word| word.to == at) {
            Some(word) => {
                word.plain.extend(ch.to_lowercase());
                word.to = at + ch.len_utf8();
            }
            None => out.push(Word { plain: ch.to_lowercase().collect(), from: at, to: at + ch.len_utf8() }),
        }
    }
    out
}

/// What the answer says that is written in what it was given.
fn quotes(text: &str, given: &str) -> Vec<Finding> {
    let quoted = pattern!(r#"«([^«»\n]{12,600})»|“([^“”\n]{12,600})”|"([^"\n]{12,600})""#);
    let told = pattern!(
        r"(?i)\b(?:dice|dicen|pone|según|segun|cita|citando|textual\w*|literal\w*|indica|establece|señala|afirma|says?|said|states?|stated|reads?|according|quot\w+|writes?|wrote|verbatim|clause|cláusula|artículo|article)\b"
    );
    let mut there: Option<Vec<Word>> = None;
    let mut out = Vec::new();
    for found in quoted.captures_iter(text) {
        let quote = (1..=3).find_map(|at| found.get(at)).expect("one of them is there");
        let parts: Vec<Vec<Word>> =
            pattern!(r"\[?(?:…|\.\.\.)\]?").split(quote.as_str()).map(words).filter(|part| !part.is_empty()).collect();
        if parts.iter().map(Vec::len).sum::<usize>() < WORDS {
            continue;
        }
        let there = there.get_or_insert_with(|| words(given));
        let is_at = |part: &[Word], at: usize| part.iter().zip(&there[at..]).all(|(one, other)| one.plain == other.plain);
        let mut from = 0;
        let is_literal = parts.iter().all(|part| {
            let place = (from..(there.len() + 1).saturating_sub(part.len())).find(|at| is_at(part, *at));
            from = place.map_or(from, |at| at + part.len());
            place.is_some()
        });
        if is_literal {
            out.push(Finding::right("quote", quote.as_str()));
            continue;
        }
        // Without saying where it comes from, it can be a better way of writing it.
        let before = &text[..quote.start()];
        let before = &before[before.char_indices().rev().nth(80).map_or(0, |(at, _)| at)..];
        let ([part], true) = (&parts[..], told.is_match(before)) else { continue };
        if let Some(near) = nearest(part, there) {
            let near = &given[there[near].from..there[near + part.len() - 1].to];
            out.push(Finding::wrong("quote", quote.as_str(), near.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
    }
    out
}

/// Where there is something that is almost the same.
fn nearest(part: &[Word], there: &[Word]) -> Option<usize> {
    let size = part.len();
    let shared = |at: usize| {
        let mut left: Vec<&str> = there[at..at + size].iter().map(|word| word.plain.as_str()).collect();
        let is_taken = |word: &&Word| left.iter().position(|other| *other == word.plain).map(|at| left.swap_remove(at)).is_some();
        part.iter().filter(is_taken).count()
    };
    let (best, at) =
        (0..(there.len() + 1).saturating_sub(size)).map(|at| (shared(at), at)).max_by_key(|(count, at)| (*count, usize::MAX - at))?;
    (best * 4 >= size * 3).then_some(at)
}

/// How many are right, and how many there are.
pub fn count(seal: &Value) -> (usize, usize) {
    let all = seal.as_array().map(Vec::as_slice).unwrap_or_default();
    (all.iter().filter(|one| one["instead"].is_null()).count(), all.len())
}

/// The text for something that is wrong, and what it says in it.
pub fn wrong(one: &Value) -> Option<(&'static str, [(&'static str, &str); 2])> {
    let instead = one["instead"].as_str()?;
    let key = match one["kind"].as_str()? {
        "sum" => "seal_sum",
        "total" => "seal_total",
        "file" => "seal_file",
        "line" => "seal_line",
        "link" => "seal_link",
        "site" => "seal_site",
        _ => "seal_quote",
    };
    Some((key, [("what", one["what"].as_str()?), ("instead", instead)]))
}

/// The setting that lets the links be visited.
pub const LINKS: &str = "check_links";

/// The answers that are looked at: the ones that speak to the user.
const KINDS: [&str; 4] = ["ask", "council", "synthesize", "critique"];
/// A longer one is a file.
const LONGEST: usize = 200_000;

/// What is known of a task whose answer is looked at.
fn about(db: &Db, task: &str, answer: &str) -> Option<Map<String, Value>> {
    let row = db.query("SELECT kind, meta FROM tasks WHERE id=?", &[task.into()]).ok()?.pop()?;
    (KINDS.contains(&row[0].text()) && answer.len() <= LONGEST).then(|| object(&row[1]))?
}

/// Look at the answer of an attempt before it is told. `given` is all that its model received. Whatever fails here is left out.
pub fn of_attempt(db: &Db, home: &Path, task: &str, answer: &str, given: &str) -> Option<Value> {
    let about = about(db, task, answer)?;
    let place = about.get("project").and_then(Value::as_str).and_then(|project| {
        let rules = Rules::read(home)?;
        let root = atlas::Atlas::read(home, project)?.folder;
        (root.is_dir() && rules.allows(&root)).then_some(Place { rules, root })
    });
    json(&look(answer, given, place.as_ref().map(|place| place as &dyn Folder)))
}

/// Visit the links of an answer that was already told, when the user wants it. Gives all that is known of the answer then.
pub fn with_links(db: &Db, home: &Path, task: &str, attempt: &str, answer: &str) -> Option<Value> {
    let about = about(db, task, answer)?;
    // What is of the job does not leave this computer, and a link could say something of it.
    if config::sound(home)?.get(LINKS) != Some(&Value::Bool(true)) || about.get("data").and_then(Value::as_str) == Some("work") {
        return None;
    }
    let found = json(&in_order(links::look(&without_code(answer))))?;
    let known = about.get("seal").and_then(|all| all.get(attempt)).and_then(Value::as_array).cloned().unwrap_or_default();
    let mut all: Vec<Value> = known.into_iter().chain(found.as_array().cloned()?).collect();
    all.sort_by_key(|one| one["instead"].is_null());
    Some(Value::Array(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Listed<'a>(&'a [(&'a str, usize)]);

    impl Folder for Listed<'_> {
        fn paths(&self) -> Vec<String> {
            self.0.iter().map(|(path, _)| (*path).to_owned()).collect()
        }

        fn lines(&self, path: &str) -> Option<usize> {
            self.0.iter().find(|(known, _)| *known == path).map(|(_, lines)| *lines)
        }

        fn has(&self, path: &str) -> bool {
            path == "src/kept.txt"
        }
    }

    fn wrong_ones(said: &str, given: &str, files: &[(&str, usize)]) -> Vec<(String, String)> {
        look(said, given, Some(&Listed(files))).into_iter().filter_map(|one| Some((one.what, one.instead?))).collect()
    }

    fn all(said: &str) -> (usize, usize) {
        let found = look(said, "", None);
        (found.iter().filter(|one| one.instead.is_none()).count(), found.len())
    }

    #[test]
    fn sums_are_worked_out_in_both_ways_of_writing_numbers() {
        for right in [
            "12 × 3 = 36",
            "1.234,50 + 100 = 1.334,50",
            "1,234.50 + 100 = 1,334.50",
            "10 / 3 = 3,33",
            "100 / 3 ≈ 33",
            "2 + 3 × 4 = 14",
            "So 3 € × 4 = 12 € in all",
            "25 / 50 = 50 %",
            "15 % de 80 es 12",
            "15% of $1,200 is $180",
            "33.33 × 3 = 100",
            "5 − 8 = −3",
            "$19.99 \\times 3 = 59.97$",
            "20 % + 30 % = 50 %",
            "200 × 15 % = 30",
            "1.500 × 2 = 3.000",
            "**7 x 8 = 56**",
            "0,1 + 0,2 = 0,3",
        ] {
            assert_eq!(all(right), (1, 1), "{right}");
        }
        // Two items of a list, and a formula with its marks.
        assert_eq!(all("* $320 × 2.5$\n* $320 × 2 = 640$\n*   $\\mathbf{2 \\times 2 = 4}$"), (2, 2));
        for (wrong, instead) in [
            ("12 × 3 = 35", "36"),
            ("1.200 + 350 = 1.500", "1550"),
            ("15 % de 80 es 14", "12"),
            ("2 + 3 × 4 = 20", "14"),
            ("48,50 € × 3 = 154,50 €", "145,5"),
            ("1000 / 8 = 120", "125"),
        ] {
            let found = wrong_ones(wrong, "", &[]);
            assert_eq!(found.len(), 1, "{wrong}");
            assert_eq!(found[0].1.replace(',', "."), instead.replace(',', "."), "{wrong}");
        }
    }

    #[test]
    fn what_is_not_a_sum_is_left_alone() {
        for other in [
            "a + 3 × 4 = 20",
            "(2 + 3) × 4 = 20",
            "`1 + 1 = 3`",
            "```\n1 + 1 = 3\n```",
            "x = 3",
            "2 + 2 = 4 + 1",
            "3 h + 20 min = 200 min",
            "1.5 × 1000 = 1.5 k",
            "2^3 + 1 = 9",
            "On 12/31 = the last day",
            "3 € × 4 = 1200 céntimos",
            "v1.2 + 3 = 9",
            "2 × 3² = 18",
            "3 × 4 = 12²",
            "200 + 10 % = 220",
        ] {
            assert_eq!(all(other), (0, 0), "{other}");
        }
    }

    #[test]
    fn the_last_row_of_a_table_adds_up() {
        let table = |total: &str| {
            format!("| What | Units | Price |\n|---|--:|---|\n| A | 2 | 10,50 € |\n| B | 3 | 4,25 € |\n| Total | 5 | {total} |\n")
        };
        assert_eq!(all(&table("14,75 €")), (2, 2));
        assert_eq!(wrong_ones(&table("15,75 €"), "", &[]), [("Price: 15,75 €".to_owned(), "14,75".to_owned())]);
        assert_eq!(all(&table("")), (1, 1));
        // The average, or a part that was already added up.
        assert_eq!(all("| a | b |\n|---|---|\n| x | 4 |\n| y | 8 |\n| Total | 6 |"), (0, 0));
        assert_eq!(all("| a | b |\n|---|---|\n| x | 4 |\n| Subtotal | 4 |\n| y | 8 |\n| Total | 12 |"), (0, 0));
    }

    #[test]
    fn files_and_lines_are_the_ones_of_the_folder() {
        let files = [("src/cart.py", 40), ("src/tax.py", 9), ("README.md", 3)];
        assert!(wrong_ones("See `src/cart.py:12-40`, `cart.py` and [tax](src/tax.py).", "", &files).is_empty());
        assert_eq!(wrong_ones("See `src/tax.py:20`.", "", &files), [("src/tax.py:20".to_owned(), "9".to_owned())]);
        assert_eq!(wrong_ones("It is in `src/total.py`.", "", &files), [("src/total.py".to_owned(), String::new())]);
        // One that was sent, one to be made, one of somewhere else, and without a folder.
        assert!(wrong_ones("It is in `src/total.py`.", "### src/total.py\n", &files).is_empty());
        assert!(wrong_ones("Crea `src/total.py` y `package.json`.", "", &files).is_empty());
        assert!(wrong_ones("It is in `etc/total.py` or `total.py`.", "", &files).is_empty());
        assert!(wrong_ones("It is in `src/total.py`.", "", &[]).is_empty());
        assert!(wrong_ones("It is in `src/kept.txt`.", "", &files).is_empty());
    }

    #[test]
    fn a_quote_is_literal_or_it_is_told() {
        let given = "El contrato dura doce meses desde la firma.\nEl cliente puede salir con *treinta días* de aviso, por escrito.";
        assert_eq!(look("Dice «El cliente puede salir con treinta días de aviso»", given, None).len(), 1);
        assert!(wrong_ones("Dice «el contrato dura doce meses […] con treinta días de aviso»", given, &[]).is_empty());
        let found = wrong_ones("El contrato dice: «El cliente puede salir con quince días de aviso».", given, &[]);
        assert_eq!(found[0].1, "El cliente puede salir con *treinta días* de aviso");
        // A better way of writing it, and something that is not there at all.
        assert!(wrong_ones("Mejor: «El cliente puede salir con quince días de aviso».", given, &[]).is_empty());
        assert!(wrong_ones("Dice «algo completamente distinto que nadie escribió nunca aquí»", given, &[]).is_empty());
    }
}
