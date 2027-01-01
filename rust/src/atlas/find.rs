//! Which lines of a folder go with a question. It reads the files as they are now, and no model takes part.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use super::words::{Wanted, question, roots};
use super::{Atlas, Text, is_data, opening, threads};
use crate::code;
use crate::context::is_test;
use crate::text::{first, length, lines};

/// How much code goes with a question, in characters.
pub const CODE: usize = 7000;
/// A question that shares less than this with the best pieces is about something else. Measured with questions of both kinds.
const RELATED: f64 = 0.2;
/// The same for a task that changes the files.
pub const TASK_CODE: usize = 18_000;
/// The longest piece of a file.
const PIECE: usize = 1500;
/// How many files give code.
const FILES: usize = 10;
/// How many other files are only named.
const NAMED: usize = 12;
const HEAD: &str = "## Code of the project folder, chosen for this question
Cite it as path:line. If it is not enough for a complete answer, do not guess and do not look for it with tools or commands: answer \
only with up to 8 lines like these, and you will receive what you ask for.
NEED: path:first-last
NEED: path
NEED: words to look for in the folder";
/// The same when nothing of it was chosen. Without it, a model says that it cannot see the folder.
pub const LINKED: &str = "## The project folder
The person linked this folder to the project, and you can read it. Until now you only have the names of its files: you have not seen \
what is in any of them, and a name does not tell it. When the question is about them, or its answer depends on them, your first answer \
is only up to 8 lines like these, and you will receive what you ask for, images too. Never describe a file or an image that you did not \
receive, never say that you cannot see the folder, and do not ask the person to attach its files or look for them with tools.
NEED: path
NEED: path:first-last
NEED: words to look for in the folder";
/// How much the names of the files of a folder may take, and up to how many of them say what each one is for.
const NAMES: usize = 1200;
const TOLD: usize = 12;
/// How much text a model that does not ask receives at once, in characters.
const HANDED: usize = 14_000;
/// How much of the index of a file goes with the ones that are only named, and with the ones that are shown in part.
const INDEX: usize = 260;
const OWN_INDEX: usize = 500;
/// What a whole file may take when a model asks for it, and the most lines of a range.
const ASKED: usize = 12_000;
const RANGE: usize = 400;

/// A file made ready to compare: how much each root counts in it.
struct Weighed<'a> {
    file: &'a Text,
    roots: HashMap<String, f64>,
}

/// Some lines of a file that have to do with a question.
#[derive(Clone)]
struct Piece<'a> {
    path: &'a str,
    first: usize,
    last: usize,
    text: String,
    score: f64,
}

#[derive(Default)]
pub struct Found {
    pub text: String,
    /// Which lines of which files, for the record.
    pub excerpts: Vec<Value>,
    pub others: Vec<String>,
}

/// The names that a line of code declares, and what its comments say.
fn parts(text: &Text) -> (String, String) {
    let names = code::definitions(&text.path, &text.text).iter().map(|one| one.name.to_owned()).collect::<Vec<_>>().join(" ");
    let marks = ["//", "#", "*", "/*", "--", "<!--", "\"\"\""];
    let said = |line: &str| {
        let bare = line.trim_start();
        if marks.iter().any(|mark| bare.starts_with(mark)) {
            Some(bare.to_owned())
        } else {
            line.split_once(" // ").map(|(_, said)| said.to_owned())
        }
    };
    (names, text.text.lines().filter_map(said).collect::<Vec<_>>().join(" "))
}

fn weigh<'a>(texts: &[&'a Text], atlas: &Atlas) -> Vec<Weighed<'a>> {
    const WEIGHTS: [f64; 6] = [2.0, 2.0, 1.5, 1.0, 0.3, 2.0];
    let of = |file: &Text| -> [Vec<String>; 6] {
        let (names, said) = parts(file);
        let learnt = atlas.cards.get(&file.path).map(|card| format!("{} {}", card.purpose, card.words)).unwrap_or_default();
        let top = file.text.lines().take(6).collect::<Vec<_>>().join(" ");
        [roots(&file.path), roots(&top), roots(&names), roots(&said), roots(&file.text), roots(&learnt)]
    };
    let share = texts.len().div_ceil(threads()).max(1);
    let fields: Vec<[Vec<String>; 6]> = std::thread::scope(|scope| {
        let work: Vec<_> =
            texts.chunks(share).map(|some| scope.spawn(move || some.iter().map(|file| of(file)).collect::<Vec<_>>())).collect();
        work.into_iter().flat_map(|one| one.join().unwrap_or_default()).collect()
    });
    let mean = |at: usize| fields.iter().map(|file| file[at].len()).sum::<usize>() as f64 / fields.len().max(1) as f64;
    let means: Vec<f64> = (0..WEIGHTS.len()).map(|at| mean(at).max(1.0)).collect();
    let weighed = texts.iter().zip(&fields).map(|(file, fields)| {
        let mut out: HashMap<String, f64> = HashMap::new();
        for (at, found) in fields.iter().enumerate() {
            let one = WEIGHTS[at] / (0.4 + 0.6 * found.len() as f64 / means[at]);
            for root in found {
                *out.entry(root.clone()).or_default() += one;
            }
        }
        Weighed { file, roots: out }
    });
    weighed.collect()
}

/// How rare each root is, which is how much it says.
struct Rarity(HashMap<String, f64>);

impl Rarity {
    fn of(files: &[Weighed], wanted: &[Wanted]) -> Self {
        let all = files.len() as f64;
        let of = |root: &String| {
            let with = files.iter().filter(|file| file.roots.contains_key(root)).count() as f64;
            (root.clone(), (1.0 + (all - with + 0.5) / (with + 0.5)).ln())
        };
        Rarity(wanted.iter().flatten().map(|(root, _)| of(root)).collect())
    }

    /// What a text is worth for a question: the best form of each word. Also how many words it has.
    fn score(&self, wanted: &[Wanted], times: impl Fn(&str) -> f64) -> (f64, usize) {
        let (mut out, mut known) = (0.0, 0);
        for word in wanted {
            let worth = |(root, share): &(String, f64)| {
                let times = times(root);
                share * self.0.get(root).copied().unwrap_or_default() * times / (times + 1.2)
            };
            let best = word.iter().map(worth).fold(0.0, f64::max);
            out += best;
            known += usize::from(best > 0.0);
        }
        (out, known)
    }

    /// What a name is worth when the question says all of it, which is how people speak of a part that they know.
    fn name(&self, wanted: &[Wanted], name: &str) -> f64 {
        let of = |root: &String| {
            let share = wanted.iter().flatten().filter(|(form, _)| form == root).map(|(_, share)| *share).reduce(f64::max)?;
            Some(share * self.0.get(root).copied().unwrap_or_default())
        };
        roots(name).iter().map(of).sum::<Option<f64>>().unwrap_or_default()
    }

    /// How much of a question a text has, from 0 to 1: a word that is everywhere counts little, and one that is nowhere, a lot.
    fn share(&self, wanted: &[Wanted], text: &str) -> f64 {
        const NOWHERE: f64 = 7.0;
        let own: HashSet<String> = roots(text).into_iter().collect();
        let (mut has, mut whole) = (0.0, 0.0);
        for forms in wanted {
            let worth = forms.iter().filter_map(|(root, _)| self.0.get(root).copied()).fold(NOWHERE, f64::min);
            whole += worth;
            has += if forms.iter().any(|(root, _)| own.contains(root)) { worth } else { 0.0 };
        }
        has / whole
    }
}

/// The files of a folder, the ones that have more to do with a question first.
fn ranked<'a>(texts: &'a [Text], atlas: &Atlas, wanted: &[Wanted]) -> (Vec<(f64, &'a Text)>, Rarity) {
    let files = weigh(&texts.iter().filter(|file| !is_data(file)).collect::<Vec<_>>(), atlas);
    let rarity = Rarity::of(&files, wanted);
    let asks_for_tests = wanted.iter().flatten().any(|(root, _)| root == "test" || root == "tests");
    let score = |one: &Weighed<'a>| {
        let (score, _) = rarity.score(wanted, |root| one.roots.get(root).copied().unwrap_or_default());
        (if is_test(&one.file.path) && !asks_for_tests { score * 0.4 } else { score }, one.file)
    };
    let mut out: Vec<(f64, &Text)> = files.iter().map(score).filter(|(score, _)| *score > 0.0).collect();
    out.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
    (out, rarity)
}

/// The pieces of a file: its functions, or its paragraphs when it is not code. A long one is seen by parts.
fn pieces(file: &Text) -> Vec<(usize, usize)> {
    let all = lines(&file.text);
    let size = |from: usize, to: usize| all[from - 1..to].iter().map(|line| length(line) + 1).sum::<usize>();
    if !all.is_empty() && size(1, all.len()) <= PIECE {
        return vec![(1, all.len())];
    }
    let mut cuts: Vec<usize> = code::definitions(&file.path, &file.text).iter().map(|one| one.first_line).collect();
    if cuts.is_empty() {
        cuts = (1..all.len()).filter(|&at| all[at - 1].trim().is_empty() && !all[at].trim().is_empty()).map(|at| at + 1).collect();
    }
    cuts.extend([1, all.len() + 1]);
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for pair in cuts.windows(2) {
        let (mut from, to) = (pair[0], pair[1] - 1);
        // What is very short goes with what follows it.
        if let Some(before) = out.last().copied()
            && size(before.0, to) <= PIECE / 4
        {
            out.pop();
            from = before.0;
        }
        while size(from, to) > PIECE && from < to {
            let mut end = from;
            while end < to && size(from, end + 1) <= PIECE {
                end += 1;
            }
            out.push((from, end));
            from = end + 1;
        }
        if from <= to {
            out.push((from, to));
        }
    }
    out
}

/// The best pieces of the best files: one of each before the second of any.
fn best_pieces<'a>(files: &[(f64, &'a Text)], rarity: &Rarity, wanted: &[Wanted], least: usize) -> Vec<Piece<'a>> {
    let best = files.first().map_or(1.0, |(score, _)| *score);
    let (mut all, mut more): (Vec<Piece>, Vec<Piece>) = (Vec::new(), Vec::new());
    for &(score, file) in files.iter().take(FILES) {
        let text = lines(&file.text);
        let names: Vec<(usize, f64)> =
            code::definitions(&file.path, &file.text).iter().map(|one| (one.first_line, rarity.name(wanted, one.name))).collect();
        let mut own: Vec<Piece> = pieces(file)
            .into_iter()
            .filter_map(|(from, to)| {
                let text = text[from - 1..to].join("\n");
                let mut times: HashMap<String, f64> = HashMap::new();
                for root in roots(&text) {
                    *times.entry(root).or_default() += 1.0;
                }
                let (own, known) = rarity.score(wanted, |root| times.get(root).copied().unwrap_or_default());
                let named = names.iter().filter(|(at, _)| (from..=to).contains(at)).map(|(_, worth)| *worth).fold(0.0, f64::max);
                let (own, known) = (own + named, known + usize::from(named > 0.0));
                (known >= least).then(|| Piece { path: &file.path, first: from, last: to, text, score: own * (0.5 + score / best) })
            })
            .collect();
        own.sort_by(|a, b| b.score.total_cmp(&a.score));
        let mut own = own.into_iter();
        all.extend(own.next());
        more.extend(own);
    }
    all.sort_by(|a, b| b.score.total_cmp(&a.score));
    more.sort_by(|a, b| b.score.total_cmp(&a.score));
    all.extend(more);
    all
}

/// The best pieces for some words, without looking at how much they have to do with them.
fn pieces_for<'a>(texts: &'a [Text], atlas: &Atlas, wanted: &[Wanted], least: usize, most: usize) -> Vec<Piece<'a>> {
    let (files, rarity) = ranked(texts, atlas, wanted);
    let mut out = best_pieces(&files, &rarity, wanted, least);
    out.truncate(most);
    out
}

/// The code that goes with a question, and the names of other files that may matter. Nothing for a question that has little
/// to do with the folder.
pub fn find(texts: &[Text], atlas: &Atlas, asked: &str, room: usize, is_sure: bool) -> Found {
    let wanted = question(asked);
    if wanted.len() < 2 {
        return Found::default();
    }
    let (files, rarity) = ranked(texts, atlas, &wanted);
    let mut all = best_pieces(&files, &rarity, &wanted, wanted.len().div_ceil(3).clamp(2, 3));
    // In a long message each piece has only some of it.
    let together = all.iter().take(4).map(|piece| piece.text.as_str()).collect::<Vec<_>>().join("\n");
    let is_related = |text: &str| rarity.share(&wanted, text) >= RELATED;
    if !is_sure && !is_related(&together) && !all.iter().any(|piece| is_related(&piece.text)) {
        return Found::default();
    }
    let mut used = 0;
    all.retain(|piece| {
        let size = length(&piece.text) + length(piece.path) + 16;
        let fits = used + size <= room;
        used += if fits { size } else { 0 };
        fits
    });
    if all.is_empty() {
        return Found::default();
    }
    let given: HashSet<&str> = all.iter().map(|piece| piece.path).collect();
    let others: Vec<&Text> = files.iter().map(|(_, file)| *file).filter(|file| !given.contains(file.path.as_str())).take(NAMED).collect();
    all.sort_by(|a, b| (a.path, a.first).cmp(&(b.path, b.first)));
    let mut out = vec![HEAD.to_owned()];
    let mut last = "";
    for piece in &all {
        if last != piece.path {
            last = piece.path;
            // A model can only ask for the rest of a file if it knows what is there.
            let file = files.iter().map(|(_, file)| *file).find(|file| file.path == piece.path);
            let has_more = file.is_some_and(|file| lines(&file.text).len() > piece.last - piece.first + 1);
            let parts = file.filter(|_| has_more).map(|file| index(file, OWN_INDEX)).filter(|parts| !parts.is_empty());
            out.extend(parts.map(|parts| format!("{} has these parts{parts}", piece.path)));
        }
        out.push(format!("### {}:{}-{}\n{}", piece.path, piece.first, piece.last, piece.text));
    }
    if !others.is_empty() {
        let line = |file: &&Text| {
            let said = atlas.cards.get(&file.path).map(|card| card.purpose.clone()).filter(|said| !said.is_empty());
            let said = said.unwrap_or_else(|| opening(file));
            let said = if said.is_empty() { said } else { format!(": {}", first(&said, 90)) };
            format!("- {}{said}{}", file.path, index(file, INDEX))
        };
        out.push(format!(
            "### Other files that may matter, with the lines of their parts\n{}",
            others.iter().map(line).collect::<Vec<_>>().join("\n")
        ));
    }
    let record = |piece: &Piece| json!({"nombre": piece.path, "ini": piece.first, "fin": piece.last, "puntos": piece.score.round() as i64});
    Found {
        text: out.join("\n\n"),
        excerpts: all.iter().map(record).collect(),
        others: others.iter().map(|file| file.path.clone()).collect(),
    }
}

/// What a folder has, for a question that says nothing of it. `first` are the files where somebody would start to read.
pub fn listed(texts: &[Text], atlas: &Atlas, begin: &[&str]) -> Option<String> {
    let mut files: Vec<&Text> = super::portrait::worth(texts);
    files.sort_by_key(|file| (begin.iter().position(|path| *path == file.path).unwrap_or(usize::MAX), file.path.matches('/').count()));
    let is_few = files.len() <= TOLD;
    let (mut out, mut used, mut count) = (String::new(), 0, 0);
    for file in &files {
        let said = atlas.cards.get(&file.path).map(|card| first(&card.purpose, 90)).filter(|said| is_few && !said.is_empty());
        let line = format!("\n- {}{}", file.path, said.map(|said| format!(": {said}")).unwrap_or_default());
        used += length(&line);
        if used > NAMES {
            break;
        }
        out += &line;
        count += 1;
    }
    if count < files.len() {
        out += &format!("\n- and {} more, which you can look for with words", files.len() - count);
    }
    (!out.is_empty()).then(|| format!("{LINKED}\nIts files:{out}"))
}

/// The files that a question names, or all of a small folder when it is about the whole of it, for a model that does not ask.
pub fn handed(texts: &[Text], asked: &str, is_general: bool, images: usize) -> Option<String> {
    let wanted = question(asked);
    let is_named = |file: &&Text| {
        let of_path = roots(file.path.rsplit_once('.').map_or(&file.path, |(path, _)| path));
        wanted.iter().flatten().any(|(form, _)| of_path.contains(form))
    };
    let all = super::portrait::worth(texts);
    let size = |files: &[&Text]| files.iter().map(|file| length(&file.text)).sum::<usize>();
    let named: Vec<&Text> = all.iter().copied().filter(is_named).collect();
    let fit = |files: &[&Text]| !files.is_empty() && size(files) <= HANDED;
    let files = [all, named].into_iter().enumerate().find(|(n, files)| (*n == 1 || is_general) && fit(files))?.1;
    let mut out = vec!["## Files of the project folder".to_owned()];
    out.extend(files.iter().map(|file| format!("### {}\n{}", file.path, file.text.trim())));
    if images > 0 {
        out.push(format!(
            "The folder also has {images} images that you did not receive. If they matter for the answer, say that you have not seen them."
        ));
    }
    Some(out.join("\n\n"))
}

/// The images of a folder, which a model can ask for too.
pub fn pictures(names: &[&str]) -> Option<String> {
    let (mut out, mut used) = (Vec::new(), 0);
    for name in names {
        used += length(name) + 2;
        if used > NAMES / 2 {
            out.push("…");
            break;
        }
        out.push(name);
    }
    (!out.is_empty()).then(|| {
        format!("Images of the folder, which you have not seen yet and can ask for in the same way, each with its path: {}", out.join("; "))
    })
}

/// The parts of a file with their lines, as many as fit.
fn index(file: &Text, most: usize) -> String {
    let (mut out, mut parts) = (String::new(), super::parts(file).into_iter().peekable());
    while let Some(part) = parts.next() {
        if length(&out) + length(&part) > most {
            return out + ", …";
        }
        out += if out.is_empty() { " · " } else { ", " };
        out += &part;
        if parts.peek().is_none() {
            break;
        }
    }
    out
}

/// What a model asked for: some lines, a file, or what has to do with some words. Nothing when there is none of it.
pub fn more(texts: &[Text], atlas: &Atlas, asked: &str, things: &[String], room: usize, said: &str) -> Option<String> {
    let (mut out, mut used) = (Vec::<String>::new(), 0);
    let mut add = |path: &str, from: usize, to: usize, text: String| {
        if said.contains(&text) || out.iter().any(|one| one.contains(&text)) {
            return;
        }
        let text = format!("### {path}:{from}-{to}\n{text}");
        if used + length(&text) <= room {
            used += length(&text) + 2;
            out.push(text);
        }
    };
    for thing in things {
        let (path, range) = match thing.rsplit_once(':') {
            Some((path, range)) if range.starts_with(|ch: char| ch.is_ascii_digit()) => (path.trim(), Some(range.trim())),
            _ => (thing.as_str(), None),
        };
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./");
        let is_it = |file: &&Text| file.path == path || path.contains('.') && file.path.ends_with(&format!("/{path}"));
        if let Some(file) = texts.iter().find(is_it) {
            let all = lines(&file.text);
            let range = range.map(|range| {
                let (from, to) = range.split_once('-').unwrap_or((range, range));
                let from = from.parse().unwrap_or(1).clamp(1, all.len().max(1));
                (from, to.parse().unwrap_or(from).clamp(from, all.len().max(1)).min(from + RANGE))
            });
            let range = range.or_else(|| (length(&file.text) <= ASKED).then_some((1, all.len())));
            if let Some((from, to)) = range {
                add(path, from, to, all.get(from - 1..to).unwrap_or_default().join("\n"));
                continue;
            }
            // A long file is seen by the parts that have to do with the question.
            let own = [Text { path: file.path.clone(), text: file.text.clone() }];
            for piece in pieces_for(&own, atlas, &question(asked), 1, 4) {
                add(piece.path, piece.first, piece.last, piece.text.clone());
            }
            continue;
        }
        for piece in pieces_for(texts, atlas, &question(thing), 1, 3) {
            add(piece.path, piece.first, piece.last, piece.text.clone());
        }
    }
    (!out.is_empty()).then(|| out.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_that_can_ask_is_told_what_there_is() {
        let file = |path: &str| Text { path: path.into(), text: "# Something\n".into() };
        let few = [file("docs/Plan.md"), file("README.md"), file("data.json")];
        let told = listed(&few, &Atlas::default(), &["docs/Plan.md"]).unwrap();
        assert!(told.ends_with("Its files:\n- docs/Plan.md\n- README.md"), "{told}");
        let many: Vec<Text> = (0..500).map(|n| file(&format!("src/part_{n}.rs"))).collect();
        let told = listed(&many, &Atlas::default(), &[]).unwrap();
        assert!(length(&told) < length(LINKED) + NAMES + 100 && told.contains("more, which you can look for with words"));
        assert_eq!((listed(&[], &Atlas::default(), &[]), pictures(&[])), (None, None));
    }
}
