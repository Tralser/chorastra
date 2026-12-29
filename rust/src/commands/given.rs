//! The words of a command, sorted into places, options with a value and options without one.

use std::ops::RangeInclusive;

use super::value;
use crate::text::is_digit;

/// An option as it is written, the name it goes by, and whether it takes a value.
pub type Known = (&'static str, &'static str, bool);

/// Resolve a flag token against `known`, supporting exact matches, unambiguous `--` long prefixes,
/// `--opt=val`, and glued short options (`-n5`, `-pclaude`) matching Python's `argparse`.
pub fn resolve_flag<'a>(word: &'a str, known: &[Known]) -> Option<(&'static str, bool, Option<&'a str>)> {
    if word.starts_with("--") {
        let (flag, joined) = word.split_once('=').map_or((word, None), |(f, v)| (f, Some(v)));
        if let Some(&(_, name, takes)) = known.iter().find(|&&(w, ..)| w == flag) {
            return Some((name, takes, joined));
        }
        let mut matches = known.iter().filter(|&&(w, ..)| w.starts_with("--") && w.starts_with(flag));
        let first = matches.next()?;
        if matches.next().is_some() {
            return None;
        }
        return Some((first.1, first.2, joined));
    }
    if !word.starts_with('-') || word.len() < 2 {
        return None;
    }
    if let Some(&(_, name, takes)) = known.iter().find(|&&(w, ..)| w == word) {
        return Some((name, takes, None));
    }
    let short = &word[..2];
    if let Some(&(_, name, takes)) = known.iter().find(|&&(w, ..)| w == short) {
        let rest = &word[2..];
        let joined = rest.strip_prefix('=').unwrap_or(rest);
        return takes.then_some((name, true, Some(joined)));
    }
    None
}

/// Whether `word` is treated by Python's `argparse` as an ordinary value rather than a flag
/// (anything not starting with `-`, bare `"-"`, or a negative number literal like `-5` / `-.5`).
pub fn is_value_token(word: &str) -> bool {
    !word.starts_with('-') || word == "-" || is_negative_number(word)
}

#[derive(Default, Debug, PartialEq)]
pub struct Given<'a> {
    pub places: Vec<&'a str>,
    options: Vec<(&'static str, &'a str)>,
}

impl<'a> Given<'a> {
    /// Nothing for a word that only the engine knows how to read.
    pub fn parse(words: &[&'a str], places: RangeInclusive<usize>, known: &[Known]) -> Option<Self> {
        Self::parse_inner(words, places, known, false)
    }

    /// Like `parse`, but accepts empty positional/option strings, bare `"-"`, negative number values,
    /// glued short flags, and unambiguous long option abbreviations matching Python's `argparse`.
    pub fn parse_raw(words: &[&'a str], places: RangeInclusive<usize>, known: &[Known]) -> Option<Self> {
        Self::parse_inner(words, places, known, true)
    }

    fn parse_inner(words: &[&'a str], places: RangeInclusive<usize>, known: &[Known], raw: bool) -> Option<Self> {
        let mut out = Given::default();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            if word == "--" {
                out.places.extend(words.by_ref());
                break;
            }
            if !word.starts_with('-') || (raw && (word == "-" || is_negative_number(word))) {
                out.places.push(if raw { word } else { value(word)? });
                continue;
            }
            let (name, takes, joined) = resolve_flag(word, known)?;
            let text = match (takes, joined) {
                (true, Some(text)) if raw => text,
                (true, Some(text)) => Some(text).filter(|text| !text.is_empty())?,
                (true, None) if raw => {
                    let next = words.next()?;
                    if !is_value_token(next) {
                        return None;
                    }
                    next
                }
                (true, None) => value(words.next()?)?,
                (false, None) => "",
                (false, Some(_)) => return None,
            };
            out.options.push((name, text));
        }
        let sound = |text: &&str| (raw || !text.is_empty()) && !text.contains('\0');
        (places.contains(&out.places.len()) && out.places.iter().all(sound)).then_some(out)
    }

    pub fn all(&self, name: &str) -> impl Iterator<Item = &'a str> {
        self.options.iter().filter(move |(known, _)| *known == name).map(|(_, text)| *text)
    }

    /// The value of an option. The last one counts.
    pub fn one(&self, name: &str) -> Option<&'a str> {
        self.all(name).last()
    }

    pub fn has(&self, name: &str) -> bool {
        self.one(name).is_some()
    }
}

/// Negative number literals (`-1`, `-3.5`, `-.5`, Unicode digits) that Python's `argparse` treats as values rather than flags.
pub fn is_negative_number(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('-') else { return false };
    if rest.is_empty() {
        return false;
    }
    if rest.chars().all(is_digit) {
        return true;
    }
    if let Some((left, right)) = rest.split_once('.') {
        return !right.is_empty() && left.chars().all(is_digit) && right.chars().all(is_digit);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_its_place() {
        let known = [("--note", "note", true), ("--nota", "note", true), ("--yes", "yes", false)];
        let given = Given::parse(&["a", "--note", "x", "--nota=y z", "--yes", "--", "--b"], 1..=2, &known).unwrap();
        assert_eq!((given.places.as_slice(), given.one("note"), given.has("yes")), (["a", "--b"].as_slice(), Some("y z"), true));
        assert_eq!(given.all("note").collect::<Vec<_>>(), ["x", "y z"]);
        for wrong in [
            &["a", "--note"][..],
            &["a", "--note", "-x"],
            &["a", "--note="],
            &["a", "--yes=1"],
            &["a", "-n"],
            &[],
            &["a", "b", "c"],
            &["--", ""],
        ] {
            assert_eq!(Given::parse(wrong, 1..=2, &known), None, "{wrong:?}");
        }
    }
}
