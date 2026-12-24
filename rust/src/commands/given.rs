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
        let mut out = Given::default();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            if word == "--" {
                out.places.extend(words.by_ref());
                break;
            }
            if !word.starts_with('-') {
                out.places.push(value(word)?);
                continue;
            }
            let (name, joined) = word.split_once('=').map_or((word, None), |(name, text)| (name, Some(text)));
            let (_, name, takes) = known.iter().find(|(written, ..)| *written == name)?;
            let text = match (takes, joined) {
                (true, Some(text)) => Some(text).filter(|text| !text.is_empty())?,
                (true, None) => value(words.next()?)?,
                (false, None) => "",
                (false, Some(_)) => return None,
            };
            out.options.push((name, text));
        }
        let sound = |text: &&str| !text.is_empty() && !text.contains('\0');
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
