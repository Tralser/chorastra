//! What a folder is as a whole: what it says of itself, how it is started, and its areas.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::{Card, Text, is_data, is_data_name};
use crate::context::is_test;
use crate::json::parse_python_json;
use crate::text::{first, length, lines, squeeze};

/// The most areas of a folder.
const AREAS: usize = 12;
/// An area is not split below this many files.
const SMALL: usize = 6;
const WHAT: usize = 420;

/// A folder with the files that no smaller area has.
pub struct Area {
    pub folder: String,
    pub files: Vec<String>,
}

/// The areas of a folder, by splitting the largest ones. Files of data do not make one.
pub fn areas(cards: &BTreeMap<String, Card>) -> Vec<Area> {
    let mut out = vec![Area { folder: String::new(), files: cards.keys().filter(|path| !is_data_name(path)).cloned().collect() }];
    let mut whole: Vec<bool> = vec![false];
    while out.len() < AREAS {
        let largest = (0..out.len()).filter(|&at| !whole[at] && out[at].files.len() > SMALL).max_by_key(|&at| out[at].files.len());
        let Some(at) = largest else { break };
        let folder = out[at].folder.clone();
        let mut inside: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut own = Vec::new();
        for file in std::mem::take(&mut out[at].files) {
            let rest = file[folder.len()..].trim_start_matches('/');
            match rest.split_once('/') {
                Some((next, _)) => {
                    inside.entry(if folder.is_empty() { next.into() } else { format!("{folder}/{next}") }).or_default().push(file)
                }
                None => own.push(file),
            }
        }
        let room = AREAS - out.len() + 1;
        let mut inside: Vec<(String, Vec<String>)> = inside.into_iter().collect();
        inside.sort_by_key(|(_, files)| std::cmp::Reverse(files.len()));
        for (n, (name, files)) in inside.into_iter().enumerate() {
            if n < room && files.len() >= 3 {
                out.push(Area { folder: name, files });
                whole.push(false);
            } else {
                own.extend(files);
            }
        }
        own.sort_unstable();
        out[at].files = own;
        whole[at] = true;
    }
    out.retain(|area| !area.files.is_empty());
    out.sort_by(|a, b| a.folder.cmp(&b.folder));
    out
}

/// A link of Markdown: what matters of it here is its text.
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\[\]]*)\]\([^()]*\)").unwrap());

/// The first words that a presentation says, without its title, its pictures or its links.
fn introduction(text: &str) -> String {
    let is_said = |line: &&str| {
        let line = line.trim();
        let marks = ["#", "<", "[!", "![", "|", "---", "===", "```", "- [", "* ["];
        !line.is_empty() && !marks.iter().any(|mark| line.starts_with(mark))
    };
    let mut said = String::new();
    let mut is_code = false;
    for line in lines(text) {
        if line.trim_start().starts_with("```") {
            is_code = !is_code;
        }
        if is_code || !is_said(&line) {
            // The first paragraph that says enough is the one.
            if length(&said) >= 80 {
                break;
            }
            continue;
        }
        said = format!("{said} {}", line.trim().trim_start_matches(['>', '*', ' ']));
    }
    let said = LINK.replace_all(&said, "$1");
    let said = squeeze(&said.replace("**", "").replace('`', ""));
    let short = first(&said, WHAT);
    if short.len() == said.len() { said } else { short.rfind(". ").map_or_else(|| format!("{short}…"), |at| short[..=at].to_owned()) }
}

fn is_readme(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    name.starts_with("readme") || name.starts_with("leeme")
}

/// The files that say how a project is made, the ones nearest to the top first.
pub fn manifests(texts: &[Text]) -> Vec<&Text> {
    const NAMES: [&str; 14] = [
        "package.json",
        "cargo.toml",
        "pyproject.toml",
        "requirements.txt",
        "makefile",
        "justfile",
        "docker-compose.yml",
        "compose.yaml",
        "go.mod",
        "pom.xml",
        "build.gradle",
        "composer.json",
        "pubspec.yaml",
        "gemfile",
    ];
    let depth = |path: &str| path.matches('/').count();
    let is_one = |file: &&Text| {
        let name = file.path.rsplit('/').next().unwrap_or(&file.path).to_lowercase();
        depth(&file.path) <= 2
            && (NAMES.contains(&name.as_str()) || name.ends_with(".csproj") || is_readme(&file.path) && depth(&file.path) == 0)
    };
    let mut out: Vec<&Text> = texts.iter().filter(is_one).collect();
    out.sort_by_key(|file| (depth(&file.path), !is_readme(&file.path)));
    out.truncate(6);
    out
}

/// The commands that start, test or build a project, from the files that declare them.
fn commands(texts: &[Text]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for file in manifests(texts) {
        let (folder, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let mut found: Vec<String> = match name.to_lowercase().as_str() {
            "package.json" => {
                let scripts = parse_python_json(file.text.as_bytes()).ok().and_then(|all| all["scripts"].as_object().cloned());
                let scripts = scripts.unwrap_or_default();
                ["dev", "start", "test", "build"]
                    .iter()
                    .filter(|name| scripts.contains_key(**name))
                    .map(|name| format!("npm run {name}"))
                    .collect()
            }
            "cargo.toml" => vec!["cargo run".into(), "cargo test".into()],
            "makefile" => {
                let target = |line: &str| line.split_once(':').map(|(name, _)| name.to_owned());
                let known = |name: &String| ["run", "dev", "start", "test", "build", "all"].contains(&name.as_str());
                lines(&file.text).into_iter().filter_map(target).filter(known).map(|name| format!("make {name}")).collect()
            }
            "docker-compose.yml" | "compose.yaml" => vec!["docker compose up".into()],
            "go.mod" => vec!["go run .".into(), "go test ./...".into()],
            "pubspec.yaml" => vec!["flutter run".into()],
            name if name.ends_with(".csproj") => vec!["dotnet run".into()],
            _ => Vec::new(),
        };
        if !folder.is_empty() {
            found.iter_mut().for_each(|command| *command = format!("{command}  ({folder})"));
        }
        out.extend(found.into_iter().filter(|command| !out.contains(command)).collect::<Vec<_>>());
    }
    out.truncate(6);
    out
}

/// Where to begin to read: what starts the program, the nearest to the top first.
fn entries(cards: &BTreeMap<String, Card>) -> Vec<String> {
    let is_entry = |path: &&String| {
        let name = path.rsplit('/').next().unwrap_or(path);
        let bare = name.split('.').next().unwrap_or(name).to_lowercase();
        let is_code = crate::code::is_known(name) || name.ends_with(".html");
        is_code && ["main", "app", "index", "__main__", "server", "cli", "program", "manage"].contains(&bare.as_str()) && !is_test(path)
    };
    let mut out: Vec<String> = cards.keys().filter(is_entry).cloned().collect();
    out.sort_by_key(|path| (path.matches('/').count(), path.clone()));
    out.truncate(5);
    out
}

/// What can be told of a folder without a model.
pub fn plain(texts: &[Text], cards: &BTreeMap<String, Card>) -> Value {
    let what = texts.iter().find(|file| is_readme(&file.path) && !file.path.contains('/')).map(|file| introduction(&file.text));
    let area = |area: &Area| {
        // The file that opens a folder usually tells what is in it.
        let heads = ["mod.rs", "__init__.py", "index.js", "index.ts", "README.md", "lib.rs", "main.rs"];
        let said = heads.iter().find_map(|name| {
            // What is at the top is told by the whole.
            cards.get(&format!("{}/{name}", area.folder)).map(|card| card.purpose.clone()).filter(|said| !said.is_empty())
        });
        json!({"folder": area.folder, "name": "", "purpose": said.unwrap_or_default(), "files": area.files.len()})
    };
    json!({
        "what": what.unwrap_or_default(), "runs": commands(texts), "start": entries(cards), "doubts": [],
        "areas": areas(cards).iter().map(area).collect::<Vec<_>>(),
    })
}

/// What a model needs to tell what a folder is: how it is made, and what each file is for.
pub fn question(texts: &[Text], cards: &BTreeMap<String, Card>, language: &str, most: usize) -> (String, Value) {
    let mut out = Vec::new();
    for file in manifests(texts) {
        out.push(format!("--- {} ---\n{}", file.path, first(&file.text, if is_readme(&file.path) { 3000 } else { 1000 })));
    }
    let areas = areas(cards);
    let room = most.saturating_sub(out.iter().map(|part| length(part)).sum()) / areas.len().max(1);
    for (n, area) in areas.iter().enumerate() {
        let mut part = format!("--- Area {n}: {}/ ({} files) ---", area.folder, area.files.len());
        for path in &area.files {
            let card = &cards[path];
            if !card.purpose.is_empty() && length(&part) < room {
                part += &format!("\n{path}: {}", first(&card.purpose, 160));
            }
        }
        out.push(part);
    }
    let asked = format!(
        "{}\n\nThis is what a folder has. Explain it in {language} to a person who sees it for the first time. Say only what is \
         above, in plain words.\n\
         \"what\": what it is and what it is for, in two or three sentences.\n\
         \"areas\": for each area, its number, a name of up to four words and what it does in one short sentence.\n\
         \"start\": up to four paths to read first, exactly as written above.\n\
         \"doubts\": up to four things that somebody would need to know and that are not answered above.",
        out.join("\n\n")
    );
    let text = json!({"type": "string"});
    let area = json!({"type": "object", "properties": {"n": {"type": "integer"}, "name": text, "purpose": text}, "required": ["n", "name", "purpose"], "additionalProperties": false});
    let schema = json!({
        "type": "object",
        "properties": {
            "what": text, "areas": {"type": "array", "items": area, "maxItems": areas.len()},
            "start": {"type": "array", "items": text, "maxItems": 4}, "doubts": {"type": "array", "items": text, "maxItems": 4},
        },
        "required": ["what", "areas", "start", "doubts"], "additionalProperties": false,
    });
    (asked, schema)
}

/// The plain portrait with what a model said of it. What it names has to exist.
pub fn told(mut plain: Value, said: &Value, cards: &BTreeMap<String, Card>) -> Value {
    if let Some(what) = said["what"].as_str().map(str::trim).filter(|what| !what.is_empty()) {
        plain["what"] = what.into();
    }
    for one in said["areas"].as_array().into_iter().flatten() {
        let Some(area) = one["n"].as_u64().and_then(|n| plain["areas"].get_mut(n as usize)) else { continue };
        area["name"] = one["name"].clone();
        area["purpose"] = one["purpose"].clone();
    }
    let start: Vec<&str> = said["start"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|path| cards.contains_key(*path) && (crate::code::is_known(path) || path.ends_with(".md") || path.ends_with(".html")))
        .collect();
    if !start.is_empty() {
        plain["start"] = json!(start);
    }
    plain["doubts"] = said["doubts"].as_array().cloned().unwrap_or_default().into();
    plain
}

/// The portrait as a model or a terminal reads it.
pub fn text(portrait: &Value, most: usize) -> String {
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let list = |name: &str| portrait[name].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>();
    let mut out = vec![word(&portrait["what"])];
    let runs = list("runs");
    if !runs.is_empty() {
        out.push(format!("Commands: {}", runs.join(", ")));
    }
    for area in portrait["areas"].as_array().into_iter().flatten() {
        let about =
            [word(&area["name"]), word(&area["purpose"])].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(": ");
        let about = if about.is_empty() { about } else { format!(" — {about}") };
        out.push(format!("- {}/ ({}){about}", area["folder"].as_str().filter(|name| !name.is_empty()).unwrap_or("."), area["files"]));
    }
    let start = list("start");
    if !start.is_empty() {
        out.push(format!("Start with: {}", start.join(", ")));
    }
    out.retain(|line| !line.is_empty());
    first(&out.join("\n"), most).to_owned()
}

/// The files of a folder that a model would learn something from.
pub fn worth(texts: &[Text]) -> Vec<&Text> {
    texts.iter().filter(|file| !is_data(file) && !file.text.trim().is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(paths: &[&str]) -> BTreeMap<String, Card> {
        paths.iter().map(|path| ((*path).to_owned(), Card { purpose: format!("About {path}"), ..Card::default() })).collect()
    }

    #[test]
    fn the_largest_folders_are_areas_of_their_own() {
        let files =
            ["README.md", "src/main.rs", "src/a/1.rs", "src/a/2.rs", "src/a/3.rs", "src/b/1.rs", "docs/1.md", "docs/2.md", "docs/3.md"];
        let found: Vec<(String, usize)> = areas(&cards(&files)).into_iter().map(|area| (area.folder, area.files.len())).collect();
        assert_eq!(found, [(String::new(), 1), ("docs".into(), 3), ("src".into(), 5)]);
    }

    #[test]
    fn a_presentation_says_what_it_is() {
        let text = "<p align=center>x</p>\n\n# Name\n\n[![b](c)](d)\n\n**Name** keeps the garden of `you`\nand waters it every day without asking anybody for it.\n\nMore.";
        assert_eq!(introduction(text), "Name keeps the garden of you and waters it every day without asking anybody for it.");
        assert_eq!(introduction("# Only a title"), "");
    }

    #[test]
    fn a_model_only_names_what_exists() {
        let cards = cards(&["src/main.py", "a.md"]);
        let texts = [Text { path: "package.json".into(), text: r#"{"scripts": {"test": "x", "dev": "y", "odd": "z"}}"#.into() }];
        let first = plain(&texts, &cards);
        assert_eq!((&first["runs"], &first["start"]), (&json!(["npm run dev", "npm run test"]), &json!(["src/main.py"])));
        let said = json!({"what": "A garden", "areas": [{"n": 0, "name": "All", "purpose": "Everything"}, {"n": 9, "name": "No", "purpose": "No"}], "start": ["lost.py", "a.md"], "doubts": ["Why?"]});
        let whole = told(first, &said, &cards);
        assert_eq!((&whole["start"], &whole["areas"][0]["name"]), (&json!(["a.md"]), &json!("All")));
        assert_eq!(text(&whole, 500), "A garden\nCommands: npm run dev, npm run test\n- ./ (2) — All: Everything\nStart with: a.md");
    }
}
