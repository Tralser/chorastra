//! Skills: ways of working written once, that go with a message only when it names them with `@skill:`.
//!
//! The clients describe every skill they know in every conversation. Here one that is not used costs nothing. They follow the
//! open format that Claude, Codex and Gemini share, a folder with a `SKILL.md`, so the ones that somebody has are found too.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::assistant::is_link;
use crate::clean;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::files::Rules;
use crate::text::length;

/// The skills of the program, whose descriptions are in the messages.
const OWN: [(&str, &str); 6] = [
    ("review", include_str!("../assets/skills/review.md")),
    ("cause", include_str!("../assets/skills/cause.md")),
    ("tests", include_str!("../assets/skills/tests.md")),
    ("decide", include_str!("../assets/skills/decide.md")),
    ("clear", include_str!("../assets/skills/clear.md")),
    ("teach", include_str!("../assets/skills/teach.md")),
];
/// Where people keep theirs, inside a project or their own folder.
const PLACES: [&str; 3] = [".agents/skills", ".claude/skills", ".gemini/skills"];
/// The longest skill, in characters.
const MOST: usize = 60_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    Project,
    /// Written in Chorastra.
    Mine,
    /// Of the user, for any of their programs.
    Shared,
    Program,
}

impl Origin {
    pub fn code(self) -> &'static str {
        self.key().trim_start_matches("skill_from_")
    }

    pub fn key(self) -> &'static str {
        match self {
            Origin::Project => "skill_from_project",
            Origin::Mine => "skill_from_mine",
            Origin::Shared => "skill_from_shared",
            Origin::Program => "skill_from_program",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub about: String,
    pub origin: Origin,
    pub path: Option<PathBuf>,
    pub body: String,
}

impl Skill {
    pub fn told(&self, texts: &Texts) -> Value {
        json!({
            "name": self.name, "about": self.about, "origin": self.origin.code(), "from": texts.get(self.origin.key()),
            "path": self.path, "body": self.body, "tokens": length(&self.body).div_ceil(4),
        })
    }
}

/// Every skill that can be used, the nearest one when two have the same name.
pub fn all(home: &Path, folder: Option<&Path>, rules: &Rules, texts: &Texts) -> Vec<Skill> {
    let mut places: Vec<(PathBuf, Origin)> = Vec::new();
    if let Some(folder) = folder {
        places.extend(PLACES.iter().map(|place| (folder.join(place), Origin::Project)));
    }
    places.push((home.join("skills"), Origin::Mine));
    if let Some(user) = user_home() {
        places.extend(PLACES.iter().map(|place| (user.join(place), Origin::Shared)));
    }
    let mut out: Vec<Skill> = Vec::new();
    for (place, origin) in places {
        let Ok(entries) = fs::read_dir(&place) else { continue };
        let mut found: Vec<Skill> = entries.flatten().filter_map(|entry| read(&entry.path(), origin, rules)).collect();
        found.sort_by(|one, other| one.name.cmp(&other.name));
        found.retain(|one| out.iter().all(|known| known.name != one.name));
        out.append(&mut found);
    }
    for (name, body) in OWN {
        if out.iter().all(|known| known.name != name) {
            let about = texts.get(&format!("skill_{name}")).to_owned();
            out.push(Skill { name: name.into(), about, origin: Origin::Program, path: None, body: body.trim().into() });
        }
    }
    out
}

/// The skill of a folder. Nothing if it is not one, or has something that must not be sent.
fn read(folder: &Path, origin: Origin, rules: &Rules) -> Option<Skill> {
    let name = folder.file_name()?.to_str()?;
    let path = folder.join("SKILL.md");
    let is_fine = is_name(name) && !is_link(folder) && !is_link(&path) && path.is_file();
    if !is_fine || origin != Origin::Mine && !rules.allows(&path) || fs::metadata(&path).ok()?.len() > 4 * MOST as u64 {
        return None;
    }
    let text = String::from_utf8_lossy(&fs::read(&path).ok()?).replace("\r\n", "\n");
    let (about, body) = parts(text.trim_start_matches('\u{feff}'));
    let body = clean::without_secrets(body.trim())?;
    (!body.is_empty() && length(&body) <= MOST).then(|| Skill { name: name.into(), about, origin, path: Some(path), body })
}

/// Keep a skill of the user, or change it.
pub fn save(home: &Path, texts: &Texts, name: &str, about: &str, body: &str) -> Answer<()> {
    if !is_name(name) {
        return Err(Stop::refuse(texts, "skill_err_name", &[]));
    }
    if clean::without_secrets(body).as_deref() != Some(body) {
        return Err(Stop::refuse(texts, "skill_err_secret", &[]));
    }
    if body.trim().is_empty() || length(body) > MOST {
        return Err(Stop::refuse(texts, "skill_err_body", &[("limit", &MOST.to_string())]));
    }
    let folder = home.join("skills").join(name);
    if is_link(&home.join("skills")) || is_link(&folder) || is_link(&folder.join("SKILL.md")) {
        return Err(Stop::refuse(texts, "sec_symlink_rejected", &[("path", &folder.to_string_lossy())]));
    }
    let about = about.split_whitespace().collect::<Vec<_>>().join(" ").replace('"', "'");
    let text = format!("---\nname: {name}\ndescription: \"{about}\"\n---\n\n{}\n", body.trim());
    fs::create_dir_all(&folder).and_then(|()| fs::write(folder.join("SKILL.md"), text)).or_unexpected()
}

/// Take away a skill that was written here. The ones of other programs are not touched.
pub fn remove(home: &Path, texts: &Texts, name: &str) -> Answer<()> {
    let folder = home.join("skills").join(name);
    if !is_name(name) || is_link(&home.join("skills")) || is_link(&folder) || !folder.join("SKILL.md").is_file() {
        return Err(Stop::refuse(texts, "skill_unknown", &[("name", name)]));
    }
    fs::remove_file(folder.join("SKILL.md")).or_unexpected()?;
    // Whatever else somebody put there stays.
    let _ = fs::remove_dir(&folder);
    Ok(())
}

pub fn is_name(name: &str) -> bool {
    (1..=64).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte))
}

/// The description of a `SKILL.md`, and what comes after its first lines between dashes.
fn parts(text: &str) -> (String, &str) {
    let Some((head, body)) = text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---")) else {
        return (String::new(), text);
    };
    let body = body.split_once('\n').map_or("", |(_, body)| body);
    let mut lines = head.lines().skip_while(|line| !line.starts_with("description:"));
    let first = lines.next().and_then(|line| line.split_once(':')).map_or("", |(_, rest)| rest.trim());
    // A long one goes on in the lines that are further in.
    let more = lines.take_while(|line| line.starts_with([' ', '\t'])).map(str::trim);
    let first = if first.starts_with(['>', '|']) { "" } else { first };
    let about = std::iter::once(first).chain(more).filter(|line| !line.is_empty()).collect::<Vec<_>>().join(" ");
    let quote = about.chars().next().filter(|ch| "\"'".contains(*ch));
    let bare = quote.and_then(|quote| about.strip_prefix(quote)?.strip_suffix(quote)).map(str::to_owned);
    (bare.unwrap_or(about), body)
}

/// A message without the names of its skills, and what they say, to go before it.
pub struct Applied {
    pub text: String,
    pub said: Option<String>,
    pub names: Vec<String>,
}

pub fn apply(home: &Path, folder: Option<&Path>, rules: &Rules, texts: &Texts, text: &str) -> Answer<Applied> {
    static NAMED: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|\s)@skill:([A-Za-z0-9_-]+)[ \t]?").expect("the pattern is checked by the tests"));
    let mut names: Vec<String> = Vec::new();
    for found in NAMED.captures_iter(text) {
        let name = found[2].to_lowercase();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    if names.is_empty() {
        return Ok(Applied { text: text.to_owned(), said: None, names });
    }
    let known = all(home, folder, rules, texts);
    let mut said = Vec::new();
    for name in &names {
        let Some(skill) = known.iter().find(|skill| skill.name == *name) else {
            return Err(Stop::refuse(texts, "skill_unknown", &[("name", name)]));
        };
        said.push(format!("## How to do it ({name})\n{}", skill.body));
    }
    let text = NAMED.replace_all(text, "$1").trim().to_owned();
    if text.is_empty() {
        return Err(Stop::refuse(texts, "skill_alone", &[("name", &names[0])]));
    }
    Ok(Applied { text, said: Some(said.join("\n\n")), names })
}

pub fn user_home() -> Option<PathBuf> {
    let value = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    (!value.is_empty()).then(|| PathBuf::from(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_skill_says_what_it_is_for() {
        assert_eq!(parts("---\nname: a\ndescription: \"Does: this\"\n---\n\nBody\n"), ("Does: this".into(), "\nBody\n"));
        assert_eq!(parts("---\ndescription: >\n  Does\n  that\nname: a\n---\nBody"), ("Does that".into(), "Body"));
        assert_eq!(parts("Only a body"), (String::new(), "Only a body"));
        assert_eq!(parts("---\nname: a\n---"), (String::new(), ""));
    }

    #[test]
    fn a_message_takes_only_the_skills_that_it_names() {
        let home = std::env::temp_dir().join(format!("chorastra-skills-{}", std::process::id()));
        let place = home.join("skills").join("watering");
        fs::create_dir_all(&place).unwrap();
        fs::write(place.join("SKILL.md"), "---\nname: watering\ndescription: How to water\n---\nWater at dawn.\n").unwrap();
        let (rules, texts) = (Rules::read(&home).unwrap(), Texts::of("en"));
        let apply = |text: &str| apply(&home, None, &rules, texts, text);

        let plain = apply("Mail me@skill:review.com").unwrap();
        assert!(plain.said.is_none() && plain.names.is_empty());
        let both = apply("@skill:watering Plan the week @skill:review\nthanks").unwrap();
        assert_eq!(both.text, "Plan the week \nthanks");
        let said = both.said.unwrap();
        assert!(said.contains("Water at dawn.") && said.contains(OWN[0].1.trim()) && !said.contains("How to water"));
        save(&home, texts, "pruning", "When \"cold\"\ncomes", "Cut above a bud.").unwrap();
        let kept = all(&home, None, &rules, texts);
        let one = kept.iter().find(|one| one.name == "pruning").unwrap();
        assert_eq!((one.about.as_str(), one.body.as_str(), one.origin), ("When 'cold' comes", "Cut above a bud.", Origin::Mine));
        remove(&home, texts, "pruning").unwrap();
        assert!(remove(&home, texts, "pruning").is_err() && save(&home, texts, "../out", "", "x").is_err());
        assert!(apply("@skill:nothing x").is_err() && apply("@skill:review").is_err());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn the_skills_of_the_program_are_short() {
        for (name, body) in OWN {
            assert!(is_name(name) && length(body) < 520, "{name}: {}", length(body));
        }
    }
}
