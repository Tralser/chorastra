//! Which lines of a project have to do with a request. Git and a text search find them, without a model.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;

use crate::code::{self, definitions};
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plans;
use crate::send::files::{FILE_MAX, Rules, git, git_command, real};
use crate::send::quota::wait_for;
use crate::text::{fold, is_blank, is_space, length, lines};

/// The lines around a match that is not inside a function or a class.
const AROUND: usize = 8;
/// What the header of each excerpt takes, more or less.
const HEADER: usize = 60;
const PATIENCE: Duration = Duration::from_secs(60);
const MOST_TERMS: usize = 6;
const MOST_SYMBOLS: usize = 5;
/// A name defined this many times (`register`, `main`) says little.
const COMMON_NAME: usize = 3;
/// A root in this many names (`agent` in every `*Agent*`) does not tell them apart.
const COMMON_ROOT: usize = 3;

/// Words that never lead to a place in the code.
const STOP: &str = "este esta estos estas ese esos aquel cual cuales cuando donde como sobre entre desde hasta hacia porque aunque \
    tambien también todos todas cada otro otra otros otras mismo misma puede pueden debe deben tiene tienen hace hacen sería seria dónde \
    cómo cuál qué quién repositorio archivo archivos línea líneas cita citar máximo mínimo palabras exacta exacto condición estado final \
    toma termina tarea intento intentos responde explica describe muestra about which where there their these those would should could \
    please answer explain using with from that this what when have does into";

/// How a word of a question starts, and the English words that name the same in the code.
const GLOSSARY: [(&str, &str); 59] = [
    ("cuota", "quota reserve"),
    ("reserva", "reserve"),
    ("cuenta", "account fingerprint"),
    ("intento", "attempt"),
    ("tarea", "task"),
    ("relev", "reassign handoff"),
    ("memori", "memory brief note"),
    ("nota", "note"),
    ("contex", "context select"),
    ("mapa", "map structure"),
    ("provee", "provider adapter registry"),
    ("consult", "ask"),
    ("pregun", "ask"),
    ("consil", "council compare"),
    ("compar", "compare"),
    ("sinte", "synthesize"),
    ("critic", "critique"),
    ("cancel", "cancel kill"),
    ("reconc", "reconcile"),
    ("deleg", "delegate"),
    ("prueba", "test tests"),
    ("inform", "report"),
    ("report", "report"),
    ("veredi", "verdict"),
    ("salud", "health check"),
    ("anida", "nesting nest"),
    ("autoll", "self call"),
    ("gasto", "spend"),
    ("presup", "budget spend"),
    ("rafaga", "burst"),
    ("entorn", "env"),
    ("huella", "fingerprint"),
    ("renova", "renewal"),
    ("uso", "usage"),
    ("token", "usage"),
    ("interf", "ui serve"),
    ("servid", "serve"),
    ("levant", "ensure up serve"),
    ("arranc", "ensure up start"),
    ("limite", "limit"),
    ("esfuer", "effort"),
    ("reanud", "resume"),
    ("contin", "continue resume"),
    ("proces", "process job"),
    ("matar", "kill"),
    ("guarda", "store"),
    ("persis", "store"),
    ("evento", "event"),
    ("enruta", "route"),
    ("ruta", "route"),
    ("gratis", "free"),
    ("gratui", "free"),
    ("propue", "proposal proposals"),
    ("acepta", "accept"),
    ("parse", "parse"),
    ("analiz", "parse"),
    ("salida", "output parse"),
    ("error", "error failure"),
    ("fallo", "failure classify"),
];

fn is_stop(word: &str) -> bool {
    STOP.split(' ').any(|stop| stop == word)
}

/// The first and last lines of a function or a class, and its name.
type Named = (usize, usize, String);

/// Some lines of a file, and why they matter.
pub struct Span {
    path: String,
    from: usize,
    to: usize,
    /// The function or class they are. Nothing for lines around a match.
    name: Option<String>,
    /// The line of the first match.
    first: usize,
    /// Which of the terms are there.
    pub terms: BTreeSet<usize>,
    pub hits: usize,
}

impl Span {
    pub fn place(&self) -> String {
        format!("{}:{}-{}", self.path, self.from, self.to)
    }

    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("lines near {}", self.first))
    }
}

/// The lines that fit in a budget, in the order of the project, and the ones that do not, the best first.
pub struct Choice {
    pub chosen: Vec<Span>,
    pub omitted: Vec<Span>,
    pub chars: usize,
}

/// Each file that matters with its lines, from the first one to the last one, within a budget of characters.
pub type Relevant = BTreeMap<String, Vec<(usize, usize)>>;

/// The lines of a project that a request needs.
pub fn relevant(rules: &Rules, repo: &Path, request: &str, budget: usize) -> Answer<Relevant> {
    let terms = chosen_terms(rules, repo, request)?.terms;
    let mut out = Relevant::new();
    for span in choose(rules, repo, &terms, budget)?.chosen {
        out.entry(span.path).or_default().push((span.from, span.to));
    }
    Ok(out)
}

/// What to look for, and how to tell it to the user.
pub struct Terms {
    pub terms: Vec<String>,
    /// Whether they are functions and classes of the project.
    pub are_symbols: bool,
    pub told: String,
}

/// Whether the request directly names any quoted phrase, identifier, or source file.
pub fn has_direct_names(request: &str) -> bool {
    !names_in(request).is_empty()
}

/// Functions and classes matching the request by words and glossary, with their scores.
pub fn matching_symbols(rules: &Rules, repo: &Path, request: &str) -> Answer<Vec<(String, usize)>> {
    symbols(rules, repo, request)
}

/// What to look for: names of the code in the request, or the rarest of its words.
pub fn chosen_terms(rules: &Rules, repo: &Path, request: &str) -> Answer<Terms> {
    let strong = names_in(request);
    if strong.is_empty() {
        let symbols = symbols(rules, repo, request)?;
        if !symbols.is_empty() {
            let told: Vec<String> = symbols.iter().map(|(name, score)| format!("{name}={score}")).collect();
            let terms = symbols.into_iter().map(|(name, _)| name).collect();
            return Ok(Terms { terms, are_symbols: true, told: told.join(", ") });
        }
    }
    let (mut seen, mut found) = (HashSet::new(), Vec::new());
    let mut is_new = |word: &str| !is_stop(&word.to_lowercase()) && seen.insert(word.to_lowercase());
    found.extend(strong.iter().map(|name| name.trim_matches(is_space)).filter(|name| is_new(name)).map(|name| (false, name)));
    if found.len() < 2 {
        static WORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"[A-Za-zÁÉÍÓÚÜÑáéíóúüñ_][\p{L}\p{N}_]{4,}"));
        found.extend(WORD.find_iter(request).map(|word| word.as_str()).filter(|word| is_new(word)).map(|word| (true, word)));
    }
    let mut scored = Vec::new();
    for (rank, (is_weak, term)) in found.into_iter().enumerate() {
        let files = search(repo, term, &["-l"]).or_unexpected()?.lines().filter(|line| !is_blank(line)).count();
        if files > 0 {
            scored.push((is_weak, files, rank, term));
        }
    }
    scored.sort_unstable();
    let terms: Vec<String> = scored.into_iter().take(MOST_TERMS).map(|(.., term)| term.to_owned()).collect();
    Ok(Terms { told: terms.join(", "), terms, are_symbols: false })
}

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("the pattern is checked by the tests")
}

/// What is between quotes, and then what is written like a name of the code or of a file.
fn names_in(text: &str) -> Vec<&str> {
    static QUOTED: LazyLock<Regex> = LazyLock::new(|| pattern(r#"[`'"‘’“”«]([^`'"‘’“”«»\n]{2,60})[`'"‘’“”»]"#));
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        let word = r"[\p{L}\p{N}_]";
        pattern(&format!(
            r"\b(?:[A-Za-z_]{word}*_{word}*|[a-z]+[A-Z]{word}*|[A-Z][a-z]+[A-Z]{word}*|(?:{word}|-)+\.(?:py|md|json|jsx?|tsx?|toml|ya?ml|rs|go|java|cs|kt|swift|c|h|cpp|hpp|php|html|css|sql|ps1|sh))\b"
        ))
    });
    let quoted = QUOTED.captures_iter(text).filter_map(|found| Some(found.get(1)?.as_str()));
    quoted.chain(NAME.find_iter(text).map(|found| found.as_str())).collect()
}

/// The parts of a name: `readHTTPFile_2x` has `read`, `http` and `file`.
fn parts(name: &str) -> BTreeSet<String> {
    let name = name.as_bytes();
    let (mut out, mut at) = (BTreeSet::new(), 0);
    let run = |from: usize, is: fn(&u8) -> bool| name[from..].iter().take_while(|&byte| is(byte)).count();
    while at < name.len() {
        let (upper, digits) = (run(at, u8::is_ascii_uppercase), run(at, u8::is_ascii_digit));
        let lower = run(at + upper, u8::is_ascii_lowercase);
        let size = match (upper, lower) {
            (0 | 1, 1..) => upper + lower,
            (2.., 1..) => upper - 1,
            _ => upper.max(digits),
        };
        if size > 1 {
            out.insert(String::from_utf8_lossy(&name[at..at + size]).to_lowercase());
        }
        at += size.max(1);
    }
    out
}

/// The words of a text in plain letters, from a length on.
fn words(text: &str, least: usize) -> Vec<String> {
    let text = fold(text);
    let words = text.split(|ch: char| !ch.is_ascii_lowercase()).filter(|word| word.len() >= least && !is_stop(word));
    words.map(str::to_owned).collect()
}

fn root(word: &str) -> &str {
    word.get(..5).unwrap_or(word)
}

/// A function or class of the project, by its parts and the roots of what it says about itself.
struct Symbol {
    name: String,
    parts: BTreeSet<String>,
    roots: HashSet<String>,
}

fn index(rules: &Rules, repo: &Path) -> Answer<Vec<Symbol>> {
    let mut out = Vec::new();
    for file in tracked(rules, repo)?.into_iter().filter(|file| code::is_known(file) && !is_test(file)) {
        let Some(text) = std::fs::read(repo.join(&file)).ok().and_then(|raw| String::from_utf8(raw).ok()) else { continue };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for found in definitions(&file, &text).into_iter().filter(|found| !found.name.starts_with("__")) {
            let roots = words(&found.purpose, 4).iter().map(|word| root(word).to_owned()).collect();
            out.push(Symbol { name: found.name.to_owned(), parts: parts(found.name), roots });
        }
    }
    Ok(out)
}

/// The functions and classes that a request names in its own words, with their points, when it is clear which ones. A part
/// of a name counts twice as much as a word of its text. Each idea puts its best name first, so one with many names leaves
/// room for others.
fn symbols(rules: &Rules, repo: &Path, request: &str) -> Answer<Vec<(String, usize)>> {
    let words = words(request, 3);
    let roots: HashSet<&str> = words.iter().filter(|word| word.len() >= 4).map(|word| root(word)).collect();
    let known = GLOSSARY.iter().filter(|(start, _)| words.iter().any(|word| word.starts_with(start)));
    let english: HashSet<&str> = known.flat_map(|(_, names)| names.split(' ')).chain(words.iter().map(String::as_str)).collect();
    let index = index(rules, repo)?;
    let mut defined: HashMap<&str, usize> = HashMap::new();
    for symbol in &index {
        *defined.entry(&symbol.name).or_default() += 1;
    }
    let is_own = |symbol: &Symbol| defined[symbol.name.as_str()] < COMMON_NAME;
    let mut named_by: HashMap<&str, HashSet<&str>> = HashMap::new();
    for symbol in index.iter().filter(|symbol| is_own(symbol)) {
        for part in symbol.parts.iter().filter(|part| part.len() >= 5 && roots.contains(root(part))) {
            named_by.entry(root(part)).or_default().insert(&symbol.name);
        }
    }
    let is_rare = |part: &str| part.len() >= 5 && named_by.get(root(part)).is_some_and(|names| names.len() < COMMON_ROOT);
    let mut best: BTreeMap<&str, (usize, BTreeSet<&str>)> = BTreeMap::new();
    for symbol in &index {
        let named = symbol.parts.iter().filter(|part| english.contains(part.as_str()) || is_own(symbol) && is_rare(part));
        let ideas: BTreeSet<&str> = named.clone().map(|part| root(part)).collect();
        let score = 2 * named.count() + symbol.roots.iter().filter(|own| roots.contains(own.as_str())).count();
        if score >= 2 && best.get(symbol.name.as_str()).is_none_or(|(other, _)| score > *other) {
            best.insert(&symbol.name, (score, ideas));
        }
    }
    let mut ranked: Vec<(&str, usize, BTreeSet<&str>)> = best.into_iter().map(|(name, (score, ideas))| (name, score, ideas)).collect();
    ranked.sort_by_key(|(_, score, _)| usize::MAX - score);
    let (mut picked, mut covered) = (HashSet::new(), BTreeSet::new());
    for (name, score, ideas) in &ranked {
        if picked.len() < MOST_SYMBOLS && *score >= 3 && !ideas.is_subset(&covered) {
            picked.insert(*name);
            covered.extend(ideas);
        }
    }
    for (name, ..) in &ranked {
        if picked.len() < MOST_SYMBOLS {
            picked.insert(name);
        }
    }
    ranked.retain(|(name, ..)| picked.contains(name));
    let top = ranked.first().map_or(0, |(_, score, _)| *score);
    let is_clear = top >= 3 || ranked.iter().filter(|(_, score, _)| *score == 2).count() == 1;
    Ok(if is_clear { ranked.into_iter().map(|(name, score, _)| (name.to_owned(), score)).collect() } else { Vec::new() })
}

pub fn is_test(path: &str) -> bool {
    let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
    let is_named = name.starts_with("test_") || ["_test.", ".test.", ".spec."].iter().any(|mark| name.contains(mark));
    is_named || folders.split('/').any(|folder| matches!(folder, "tests" | "test" | "__tests__"))
}

/// The files that Git follows.
pub fn tracked(rules: &Rules, repo: &Path) -> Answer<BTreeSet<String>> {
    let answer = git(repo, &["ls-files", "-z"], PATIENCE).or_unexpected()?;
    if answer.code != Some(0) {
        return Err(Stop::install(&rules.home, "err_not_git", &[("path", &repo.to_string_lossy())]));
    }
    Ok(answer.output.split('\0').filter(|file| !file.is_empty()).map(str::to_owned).collect())
}

/// Search a text in every file, whatever its case. The usual search program is used if it is there, and otherwise Git.
fn search(repo: &Path, term: &str, form: &[&str]) -> Option<String> {
    let run = |mut command: Command| {
        command.current_dir(repo);
        wait_for(command, PATIENCE, true)
    };
    if let Some(program) = searcher() {
        let mut command = Command::new(program);
        command.args(if form == ["-l"] { "-l" } else { "--json" }.split(' ')).args(["-i", "-F", "--", term, "."]);
        return Some(run(command)?.output);
    }
    let with_git = |own: &[&str], places: &[&str]| {
        let mut command = git_command(repo)?;
        command.args(["-c", "core.quotepath=false", "grep"]).args(own).args(form).args(["-i", "-F", "-I", "--", term]).args(places);
        run(command)
    };
    let answer = with_git(&[], &[])?;
    // This is what Git says of a folder that it does not follow.
    let answer = if answer.code == Some(128) { with_git(&["--no-index"], &["."])? } else { answer };
    Some(answer.output)
}

fn searcher() -> Option<std::path::PathBuf> {
    plans::program("rg").filter(|path| !cfg!(windows) || path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("exe")))
}

/// Where a text appears: files and lines.
fn places(repo: &Path, term: &str) -> Option<Vec<(String, usize)>> {
    let own = |path: &str| {
        let path = path.replace('\\', "/");
        path.strip_prefix("./").map(str::to_owned).unwrap_or(path)
    };
    let output = search(repo, term, &["-n", "-z"])?;
    if searcher().is_some() {
        let events = output.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let matches = events.filter(|event| event["type"] == "match");
        return Some(
            matches
                .filter_map(|found| Some((own(found["data"]["path"]["text"].as_str()?), found["data"]["line_number"].as_u64()? as usize)))
                .collect(),
        );
    }
    let found = output.lines().filter_map(|line| {
        let mut fields = line.splitn(3, '\0');
        Some((own(fields.next()?), fields.next()?.parse().ok()?))
    });
    Some(found.collect())
}

/// The lines of a project where some terms are, the best ones within a budget of characters.
pub fn choose(rules: &Rules, repo: &Path, terms: &[String], budget: usize) -> Answer<Choice> {
    let tracked = tracked(rules, repo)?;
    // Each file with its functions and classes, or nothing for one that must not be read.
    let mut known: HashMap<String, Option<(String, Vec<Named>)>> = HashMap::new();
    let mut spans: Vec<Span> = Vec::new();
    for term in terms {
        let n = terms.iter().position(|known| known == term).or_unexpected()?;
        for (path, line) in places(repo, term).or_unexpected()? {
            if !known.contains_key(&path) {
                let file = if tracked.contains(&path) { read(rules, repo, &path) } else { None };
                let file = match file.map(|text| lines(&text).join("\n")) {
                    Some(text) if code::is_known(&path) => {
                        let found =
                            definitions(&path, &text).into_iter().map(|one| (one.first_line, one.last_line, one.name.to_owned())).collect();
                        Some((text, found))
                    }
                    other => other.map(|text| (text, Vec::new())),
                };
                known.insert(path.clone(), file);
            }
            let Some((text, definitions)) = &known[&path] else { continue };
            let inside = definitions.iter().filter(|(from, to, _)| (*from..=*to).contains(&line)).min_by_key(|(from, to, _)| to - from);
            let (from, to, name) = match inside {
                Some((from, to, name)) => (*from, *to, Some(name.clone())),
                None => (line.saturating_sub(AROUND).max(1), lines(text).len().min(line + AROUND), None),
            };
            match spans.iter_mut().find(|span| span.path == path && (span.from, span.to) == (from, to)) {
                Some(span) => {
                    span.terms.insert(n);
                    span.hits += 1;
                }
                None => spans.push(Span { path, from, to, name, first: line, terms: [n].into(), hits: 1 }),
            }
        }
    }
    spans.sort_by(|a, b| (&a.path, a.from).cmp(&(&b.path, b.from)));
    let mut merged: Vec<Span> = Vec::new();
    for span in spans {
        match merged.last_mut().filter(|last| last.path == span.path) {
            Some(last)
                if (last.name.is_none() && span.name.is_none() && span.from <= last.to + 1)
                    || (last.from <= span.from && span.to <= last.to) =>
            {
                last.to = last.to.max(span.to);
                last.terms.extend(span.terms);
                last.hits += span.hits;
            }
            _ => merged.push(span),
        }
    }
    // Code first: a whole function is worth more than some lines with more words.
    merged.sort_by_cached_key(|span| {
        let is_named = span.name.as_ref().is_some_and(|name| span.terms.iter().any(|&n| terms[n] == *name));
        (span.name.is_none(), is_test(&span.path), !is_named, usize::MAX - span.terms.len(), usize::MAX - span.hits, span.to - span.from)
    });
    let mut out = Choice { chosen: Vec::new(), omitted: Vec::new(), chars: 0 };
    for span in merged {
        let Some((text, _)) = &known[&span.path] else { continue };
        let cost = HEADER + lines(text)[span.from - 1..span.to].iter().map(|line| length(line) + 1).sum::<usize>();
        if out.chars + cost <= budget {
            out.chars += cost;
            out.chosen.push(span);
        } else {
            out.omitted.push(span);
        }
    }
    out.chosen.sort_by(|a, b| (&a.path, a.from).cmp(&(&b.path, b.from)));
    Ok(out)
}

/// A text of the project that may be read, reached through no link.
fn read(rules: &Rules, repo: &Path, file: &str) -> Option<String> {
    let mut path = repo.to_path_buf();
    for part in file.split('/') {
        path.push(part);
        if path.is_symlink() {
            return None;
        }
    }
    let own = real(&path).filter(|own| own.starts_with(repo) && rules.allows(own) && rules.allows(&path))?;
    let text = own.metadata().ok().filter(|about| about.len() <= FILE_MAX).and_then(|_| std::fs::read(own).ok())?;
    Some(String::from_utf8(text).ok()?.replace("\r\n", "\n").replace('\r', "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_parts() {
        for (name, expected) in [
            ("readHTTPFile_2x", "file http read"),
            ("HTTP", "http"),
            ("aB", ""),
            ("ABc_12", "12 bc"),
            ("_x_", ""),
            ("Ünico_dos", "dos nico"),
        ] {
            assert_eq!(parts(name).into_iter().collect::<Vec<_>>().join(" "), expected, "{name}");
        }
    }

    #[test]
    fn requests_name_code() {
        let text = "fix `the total` in readFile, my_name, a-b.json and MyClass; not Word or x.txt";
        assert_eq!(names_in(text), ["the total", "readFile", "my_name", "a-b.json", "MyClass"]);
    }
}
