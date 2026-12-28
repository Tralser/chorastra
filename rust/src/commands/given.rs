//! The words of a command, sorted into places, options with a value and options without one.

use std::ops::RangeInclusive;

use super::value;

/// An option as it is written, the name it goes by, and whether it takes a value.
pub type Known = (&'static str, &'static str, bool);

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

    /// Like `parse`, but accepts empty positional/option strings and negative number values so commands can explain
    /// runtime policy refusals instead of deferring empty or negative inputs to Python.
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
            if !word.starts_with('-') || (raw && is_negative_number(word)) {
                out.places.push(if raw { word } else { value(word)? });
                continue;
            }
            let (name, joined) = word.split_once('=').map_or((word, None), |(name, text)| (name, Some(text)));
            let (_, name, takes) = known.iter().find(|(written, ..)| *written == name)?;
            let text = match (takes, joined) {
                (true, Some(text)) if raw => text,
                (true, Some(text)) => Some(text).filter(|text| !text.is_empty())?,
                (true, None) if raw => {
                    let next = words.next()?;
                    if next.starts_with('-') && !is_negative_number(next) {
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

/// Negative number literals (`-1`, `-3.5`, `-.5`) that Python's `argparse` treats as values rather than flags.
pub fn is_negative_number(word: &str) -> bool {
    let Some(rest) = word.strip_prefix('-') else { return false };
    !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        && rest.bytes().filter(|&b| b == b'.').count() <= 1
        && rest.bytes().any(|b| b.is_ascii_digit())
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
