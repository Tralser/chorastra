//! `chorastra skills`: the ways of working that a message can name with `@skill:`.

use std::fs;
use std::path::Path;
use std::process::ExitCode;

use super::given::{Given, Known};
use super::print;
use crate::json::pretty;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::send::files::Rules;
use crate::session::Session;
use crate::skills;
use crate::term::{Icon, Row, Theme, Tone};

const KNOWN: [Known; 5] = [
    ("--folder", "folder", true),
    ("--save", "save", true),
    ("--about", "about", true),
    ("--remove", "remove", false),
    ("--json", "json", false),
];

pub fn skills(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let given = Given::parse(words, 0..=1, &KNOWN).or_unexpected()?;
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let folder = given.one("folder").map_or_else(|| ".".into(), crate::assistant::expand_user);
    let all = skills::all(home, Some(&folder), &Rules::read_checked(home)?, texts);
    if let Some(name) = given.places.first() {
        let name = name.trim_start_matches("@skill:");
        if let Some(file) = given.one("save") {
            let body = fs::read_to_string(file).map_err(|_| Stop::refuse(texts, "skill_err_file", &[("path", file)]))?;
            skills::save(home, texts, name, given.one("about").unwrap_or_default(), &body)?;
            return Ok(print(&texts.with("skill_saved", &[("name", name)])));
        }
        if given.has("remove") {
            skills::remove(home, texts, name)?;
            return Ok(print(&texts.with("skill_removed", &[("name", name)])));
        }
        let one = all.iter().find(|one| one.name == name).ok_or_else(|| Stop::refuse(texts, "skill_unknown", &[("name", name)]))?;
        return Ok(print(&one.body));
    }
    if given.has("json") {
        return Ok(print(&pretty(&all.iter().map(|one| one.told(texts)).collect::<Vec<_>>().into())));
    }
    let theme = Theme::for_stdout(plain);
    let mut out = vec![theme.header(texts.get("skills_title"), &texts.count("skills_count", all.len() as i64)), String::new()];
    let width = all.iter().map(|one| one.name.len()).max().unwrap_or(0).min(24) + 2;
    let look = Row { name_width: width, name_tone: Tone::Brass, detail_tone: Tone::Cream };
    for one in &all {
        let about: String = one.about.chars().take(160).collect();
        let detail = format!("{about} {} {}", theme.separator(), texts.get(one.origin.key()));
        out.extend(theme.row(&theme.icon(Icon::Local), &one.name, &detail, &look));
    }
    out.push(String::new());
    out.extend(theme.wrap(texts.get("skills_hint"), 2, Tone::Muted));
    Ok(print(&out.join("\n")))
}
