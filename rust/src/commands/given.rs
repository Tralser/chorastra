//! The words of a command, sorted into places, options with a value and options without one. They come from `help::read`,
//! which has already checked them: the options first, as `--name=value` or `--name`, and the places after a `--`.

use std::ops::RangeInclusive;

/// An option as it is written, the name it goes by, and whether it takes a value.
pub type Known = (&'static str, &'static str, bool);

#[derive(Default, Debug, PartialEq)]
pub struct Given<'a> {
    pub places: Vec<&'a str>,
    /// An option that may go without its value has none.
    options: Vec<(&'static str, Option<&'a str>)>,
}

impl<'a> Given<'a> {
    /// Nothing for a word that this command does not know.
    pub fn parse(words: &[&'a str], places: RangeInclusive<usize>, known: &[Known]) -> Option<Self> {
        let mut out = Given::default();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            if word == "--" {
                out.places.extend(words.by_ref());
                break;
            }
            let (flag, value) = word.split_once('=').map_or((word, None), |(flag, value)| (flag, Some(value)));
            let &(_, name, takes) = known.iter().find(|(known, ..)| *known == flag)?;
            if value.is_some() && !takes {
                return None;
            }
            out.options.push((name, value));
        }
        // A program cannot be given a zero byte, but the console and the window can.
        let sound = |text: &&str| !text.contains('\0');
        (places.contains(&out.places.len()) && out.places.iter().all(sound)).then_some(out)
    }

    /// Every option in order. Without a value, it is an empty text.
    pub fn options(&self) -> impl Iterator<Item = (&'static str, &'a str)> {
        self.options.iter().map(|&(name, value)| (name, value.unwrap_or_default()))
    }

    pub fn all(&self, name: &str) -> impl Iterator<Item = &'a str> {
        self.options().filter(move |(known, _)| *known == name).map(|(_, text)| text)
    }

    /// The value of an option. The last one counts.
    pub fn one(&self, name: &str) -> Option<&'a str> {
        self.all(name).last()
    }

    /// The same for an option that means something of its own without a value.
    pub fn one_or(&self, name: &str, alone: &'a str) -> Option<&'a str> {
        self.options.iter().rev().find(|(known, _)| *known == name).map(|(_, value)| value.unwrap_or(alone))
    }

    pub fn has(&self, name: &str) -> bool {
        self.one(name).is_some()
    }
}

/// The words of a command as a person types them, for the tests.
#[cfg(test)]
pub fn typed(command: &str, words: &[&str]) -> Option<Vec<&'static str>> {
    let line: Vec<&str> = std::iter::once(command).chain(words.iter().copied()).collect();
    Some(crate::help::understood(&line)?.into_iter().map(|word| &*word.leak()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_word_has_its_place() {
        let known = [("--note", "note", true), ("--nota", "note", true), ("--yes", "yes", false)];
        let given = Given::parse(&["--note=x", "--nota=y = z", "--yes", "--", "a", "--b"], 1..=2, &known).unwrap();
        assert_eq!((given.places.as_slice(), given.one("note"), given.has("yes")), (["a", "--b"].as_slice(), Some("y = z"), true));
        assert_eq!(given.all("note").collect::<Vec<_>>(), ["x", "y = z"]);
        assert_eq!((given.one_or("note", "alone"), given.one_or("other", "alone")), (Some("y = z"), None));
        let alone = Given::parse(&["--note"], 0..=0, &known).unwrap();
        assert_eq!((alone.one("note"), alone.one_or("note", "alone")), (Some(""), Some("alone")));
        for wrong in [&["--yes=1", "--", "a"][..], &["-n", "--", "a"], &[], &["--", "a", "b", "c"], &["--", "a\0"]] {
            assert_eq!(Given::parse(wrong, 1..=2, &known), None, "{wrong:?}");
        }
    }
}
