//! What a folder is: its files, what each one is for, and which of its lines go with a question. Everything works without
//! a model; one of this computer, when there is one, makes it better.

pub mod find;
pub mod learn;
pub mod portrait;
mod words;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::clean::without_secrets;
use crate::json::parse_python_json;
use crate::map;
use crate::outcome::Answer;
use crate::send::files::{FILE_MAX, Rules, git, has_secret, real};
use crate::send::images::{self, Image};
use crate::send::project;
use crate::text::lines;

const NAME: &str = "atlas.json";
/// How much of the portrait goes with a question about the whole folder, in characters.
const PORTRAIT: usize = 1800;
/// How many images are read at once for a model.
const MOST_PICTURES: usize = 8;

/// A file that can be read.
pub struct Text {
    pub path: String,
    pub text: String,
}

/// Why a file was not read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Left {
    /// It may hold credentials, or the owner keeps it out.
    Private,
    /// It is not text.
    Kind,
    Size,
}

pub struct Survey {
    pub texts: Vec<Text>,
    pub left: Vec<(String, Left)>,
}

impl Survey {
    /// The images, by their path. They are not text, and only go when a model asks for them.
    pub fn pictures(&self) -> Vec<&str> {
        let is_picture = |path: &str| {
            let end = path.rsplit('.').next().unwrap_or_default().to_lowercase();
            ["png", "jpg", "jpeg", "webp"].contains(&end.as_str())
        };
        self.left.iter().filter(|(path, why)| *why != Left::Private && is_picture(path)).map(|(path, _)| path.as_str()).collect()
    }
}

/// What is known of a file.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Card {
    /// The fingerprint of what was read.
    pub seen: String,
    pub lines: usize,
    pub purpose: String,
    /// Other words that somebody could look for it with. Only a model gives them.
    pub words: String,
}

/// What is known of the folder of a project.
#[derive(Default)]
pub struct Atlas {
    pub folder: PathBuf,
    pub at: f64,
    /// The model of this computer that read it, if any did.
    pub model: String,
    pub portrait: Value,
    pub cards: BTreeMap<String, Card>,
}

fn place(home: &Path, project: &str) -> PathBuf {
    project::folder(home, project).join(NAME)
}

impl Atlas {
    /// Nothing when the folder of the project was never read.
    pub fn read(home: &Path, project: &str) -> Option<Self> {
        let found = parse_python_json(&std::fs::read(place(home, project)).ok()?).ok()?;
        let word = |value: &Value, name: &str| value[name].as_str().unwrap_or_default().to_owned();
        let card = |(path, card): (&String, &Value)| {
            let lines = card["lines"].as_u64().unwrap_or_default() as usize;
            let card = Card { seen: word(card, "seen"), lines, purpose: word(card, "purpose"), words: word(card, "words") };
            (path.clone(), card)
        };
        Some(Atlas {
            folder: word(&found, "folder").into(),
            at: found["at"].as_f64()?,
            model: word(&found, "model"),
            portrait: found["portrait"].clone(),
            cards: found["cards"].as_object()?.iter().map(card).collect(),
        })
    }

    pub fn save(&self, home: &Path, project: &str) -> std::io::Result<()> {
        let card = |card: &Card| json!({"seen": card.seen, "lines": card.lines, "purpose": card.purpose, "words": card.words});
        let cards: serde_json::Map<String, Value> = self.cards.iter().map(|(path, one)| (path.clone(), card(one))).collect();
        let whole = json!({
            "folder": self.folder.to_string_lossy(), "at": self.at, "model": self.model, "portrait": self.portrait, "cards": cards,
        });
        crate::disk::replace(&place(home, project), whole.to_string().as_bytes())
    }
}

/// How long the files of a folder are remembered. The window asks at each pause of the writing.
const FRESH: Duration = Duration::from_secs(30);

/// The files of a folder, as they were a moment ago at most.
fn recent(rules: &Rules, folder: &Path) -> Answer<Arc<Survey>> {
    static KEPT: Mutex<Option<(PathBuf, Instant, Arc<Survey>)>> = Mutex::new(None);
    let kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if let Some((of, at, survey)) = kept
        && of == folder
        && at.elapsed() < FRESH
    {
        return Ok(survey);
    }
    let survey = Arc::new(survey(rules, folder)?);
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some((folder.to_path_buf(), Instant::now(), Arc::clone(&survey)));
    Ok(survey)
}

/// What goes with a question of a project from its folder, if it has one that was read.
/// `asks` is whether the model can be trusted to ask for what it needs. A small one answers from the names alone, so it receives
/// the files that the question names.
pub fn about(home: &Path, project: &str, question: &str, asks: bool) -> Answer<Option<find::Found>> {
    let Some(atlas) = Atlas::read(home, project).filter(|atlas| atlas.folder.is_dir()) else { return Ok(None) };
    let rules = Rules::read_checked(home)?;
    if !rules.allows(&atlas.folder) {
        return Ok(None);
    }
    let survey = recent(&rules, &atlas.folder)?;
    let mut found = find::find(&survey.texts, &atlas, question, find::CODE, false);
    let begin: Vec<&str> = atlas.portrait["start"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if found.text.is_empty() {
        let text = if asks {
            find::listed(&survey.texts, &atlas, &begin)
        } else {
            find::handed(&survey.texts, question, words::is_general(question), survey.pictures().len())
        };
        found.text = text.unwrap_or_default();
    }
    if let Some(pictures) = find::pictures(&survey.pictures()).filter(|_| asks) {
        found.text = if found.text.is_empty() { format!("{}\n{pictures}", find::LINKED) } else { format!("{}\n\n{pictures}", found.text) };
    }
    if words::is_general(question) {
        let whole = portrait::text(&atlas.portrait, PORTRAIT);
        if !whole.is_empty() {
            let between = if found.text.is_empty() { "" } else { "\n\n" };
            found.text = format!("## What the project folder is\n{whole}{between}{}", found.text);
        }
    }
    Ok(Some(found).filter(|found| !found.text.is_empty()))
}

/// The code of a folder that goes with a task, whether or not its project was read before.
pub fn for_task(home: &Path, project: &str, rules: &Rules, folder: &Path, task: &str) -> Option<String> {
    let atlas = Atlas::read(home, project).unwrap_or_default();
    let found = find::find(&survey(rules, folder).ok()?.texts, &atlas, task, find::TASK_CODE, true);
    Some(found.text).filter(|text| !text.is_empty())
}

/// What can be told of a folder at once, without a model and without keeping anything.
pub fn glance(rules: &Rules, folder: &Path) -> Answer<Value> {
    let survey = recent(rules, folder)?;
    Ok(portrait::plain(&survey.texts, &BTreeMap::new()))
}

/// The images that a model asked for, by their path, their name or the folder where they are. The ones that cannot be sent come
/// without their content.
pub fn pictures(home: &Path, project: &str, folder: Option<&Path>, things: &[String]) -> Option<Vec<(String, Option<Image>)>> {
    let folder = folder.map(Path::to_path_buf).or_else(|| Some(Atlas::read(home, project)?.folder)).filter(|folder| folder.is_dir())?;
    let rules = Rules::read_checked(home).ok().filter(|rules| rules.allows(&folder))?;
    let survey = recent(&rules, &folder).ok()?;
    let is_asked = |path: &str| {
        things.iter().map(|thing| thing.replace('\\', "/")).any(|thing| {
            let thing = thing.trim_start_matches("./").trim_end_matches('/');
            path == thing || path.ends_with(&format!("/{thing}")) || path.starts_with(&format!("{thing}/"))
        })
    };
    let asked = survey.pictures().into_iter().filter(|path| is_asked(path)).take(MOST_PICTURES);
    Some(asked.map(|path| (path.to_owned(), images::of_folder(&rules, &folder, path))).collect())
}

/// What a model asked to see of the folder of a project.
/// `folder` is the copy where an agent works, if it is not the one of the project. `room` is how much fits, and `said` is what
/// it has already received, which does not go again.
pub fn more(
    home: &Path,
    project: &str,
    folder: Option<&Path>,
    question: &str,
    things: &[String],
    (room, said): (usize, &str),
) -> Answer<Option<String>> {
    let mut atlas = Atlas::read(home, project).unwrap_or_default();
    if let Some(folder) = folder {
        atlas.folder = folder.to_path_buf();
    }
    if !atlas.folder.is_dir() {
        return Ok(None);
    }
    let rules = Rules::read_checked(home)?;
    if !rules.allows(&atlas.folder) {
        return Ok(None);
    }
    let survey = recent(&rules, &atlas.folder)?;
    let is_asked = |path: &str| things.iter().any(|thing| thing.starts_with(path));
    let pictures = survey.pictures();
    let kept: Vec<String> = survey
        .left
        .iter()
        .filter(|(path, _)| is_asked(path) && !pictures.contains(&path.as_str()))
        .map(|(path, _)| format!("{path} is not sent: it is private, too large or not text."))
        .collect();
    let found = find::more(&survey.texts, &atlas, question, things, room, said);
    Ok(found.into_iter().chain(kept).reduce(|all, one| format!("{all}\n\n{one}")))
}

/// Every file of a folder that may be read, with its text. Git says which ones are part of it when it follows the folder.
pub fn survey(rules: &Rules, folder: &Path) -> Answer<Survey> {
    let paths = paths(rules, folder);
    let share = paths.len().div_ceil(threads()).max(1);
    let found: Vec<(String, Result<String, Left>)> = std::thread::scope(|scope| {
        let of = |path: &String| Some((path.clone(), read(rules, folder, path)?));
        let work: Vec<_> = paths.chunks(share).map(|some| scope.spawn(move || some.iter().filter_map(of).collect::<Vec<_>>())).collect();
        work.into_iter().flat_map(|one| one.join().unwrap_or_default()).collect()
    });
    let mut out = Survey { texts: Vec::new(), left: Vec::new() };
    for (path, text) in found {
        match text {
            Ok(text) => out.texts.push(Text { path, text }),
            Err(why) => out.left.push((path, why)),
        }
    }
    Ok(out)
}

/// The files that a folder has, by their path in it.
pub fn paths(rules: &Rules, folder: &Path) -> Vec<String> {
    let listed = git(folder, &["ls-files", "-co", "--exclude-standard", "-z"], Duration::from_secs(60));
    let followed: Vec<String> = listed
        .filter(|answer| answer.code == Some(0))
        .map(|answer| answer.output.split('\0').filter(|path| !path.is_empty()).map(str::to_owned).collect())
        .unwrap_or_default();
    let mut paths = if followed.is_empty() { crate::agent::message::list(rules, folder).unwrap_or_default() } else { followed };
    paths.sort_unstable();
    paths.dedup();
    paths
}

/// The text of one of them, if it may be read.
pub fn text(rules: &Rules, folder: &Path, path: &str) -> Option<String> {
    read(rules, folder, path)?.ok()
}

/// How many files are read at the same time.
fn threads() -> usize {
    std::thread::available_parallelism().map_or(2, usize::from).min(8)
}

/// The text of a file, or why it cannot be read. Nothing for a link, or for one that Git follows and is no longer there.
fn read(rules: &Rules, folder: &Path, path: &str) -> Option<Result<String, Left>> {
    let mut whole = folder.to_path_buf();
    let is_link = path.split('/').any(|part| {
        whole.push(part);
        whole.is_symlink()
    });
    if is_link || !whole.is_file() {
        return None;
    }
    if !real(&whole).is_some_and(|real| rules.allows(&real) && !rules.is_private(&whole)) {
        return Some(Err(Left::Private));
    }
    if whole.metadata().is_ok_and(|about| about.len() > FILE_MAX) {
        return Some(Err(Left::Size));
    }
    let raw = std::fs::read(&whole).ok().filter(|raw| !raw.iter().take(4096).any(|byte| *byte == 0));
    Some(match raw.map(String::from_utf8) {
        // An example of a key inside of a file is taken out, and the rest is read.
        Some(Ok(text)) if has_secret(&text) => without_secrets(&text.replace("\r\n", "\n")).ok_or(Left::Private),
        Some(Ok(text)) => Ok(text.replace("\r\n", "\n")),
        _ => Err(Left::Kind),
    })
}

/// What a file says of itself at its start.
fn opening(file: &Text) -> String {
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    map::describe(map::ending(name), &file.text).0
}

/// The parts of a file with their lines.
fn parts(file: &Text) -> Vec<String> {
    let name = file.path.rsplit('/').next().unwrap_or(&file.path);
    map::describe(map::ending(name), &file.text).1
}

/// Whether a file has data and not something to understand: a model learns nothing from it.
pub fn is_data(file: &Text) -> bool {
    let count = lines(&file.text).len().max(1);
    is_data_name(&file.path) || file.text.len() / count > 400
}

fn is_data_name(path: &str) -> bool {
    let name = path.to_lowercase();
    let ends = [".json", ".jsonl", ".csv", ".tsv", ".lock", ".svg", ".xml", ".map", ".snap", ".po", ".min.js", ".min.css"];
    ends.iter().any(|end| name.ends_with(end))
}
