//! A model that sees some code of a folder can ask for more, and it gets just that. It is much less than letting it read
//! the folder by itself, where each step sends again everything before it.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use super::client::{Call, Client, Content, Kind};
use super::helper::Helper;
use super::images::{self, Image};
use super::lookup;
use super::web::{self, Web};
use crate::atlas;
use crate::connections::Connection;
use crate::messages::Texts;
use crate::session::Session;
use crate::text::length;

/// The characters of what was said before a question that say what it is about.
const BEFORE: usize = 800;
/// How many times it can ask in a question.
pub const MOST: usize = 3;
/// How a model says that it needs to see something else.
pub const NEEDS: &str = "NEED:";
/// The same for an agent, whose message starts with more code.
const MOST_AGENT: usize = 2;
/// How many things it can ask for at once.
const THINGS: usize = 8;
/// The most code that goes the first time, in characters. Each time after it, half of the one before.
const CODE: usize = 24_000;
/// How many images go with a question, with those that the user attached.
const PICTURES: usize = 4;

pub struct Rounds<'a> {
    home: &'a Path,
    project: &'a str,
    /// The copy where an agent works.
    folder: Option<&'a Path>,
    question: &'a str,
    client: &'a Client,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    images: &'a [Image],
    /// The programs that it can use, which go with every call.
    connections: &'a [Connection],
    /// Without the code of a folder, it can only ask for the web.
    has_code: bool,
    has_web: bool,
    talk: Mutex<Talk>,
}

/// What a model has received and asked for until now.
struct Talk {
    said: String,
    asked: HashSet<String>,
    /// The images of the folder that it asked for.
    seen: Vec<Image>,
    /// It was told that there is no more.
    is_over: bool,
    web: Web,
}

impl<'a> Rounds<'a> {
    pub fn new(home: &'a Path, project: &'a str, question: &'a str, message: &str, client: &'a Client, web: Web) -> Self {
        let talk = Talk { said: message.to_owned(), asked: HashSet::new(), seen: Vec::new(), is_over: false, web };
        let talk = Mutex::new(talk);
        Rounds {
            home,
            project,
            folder: None,
            question,
            client,
            model: None,
            effort: None,
            images: &[],
            connections: &[],
            has_code: false,
            has_web: web != Web::No,
            talk,
        }
    }

    /// The images of the question, which go again when the conversation cannot go on.
    pub fn seeing(self, images: &'a [Image]) -> Self {
        Rounds { images, ..self }
    }

    pub fn using(self, connections: &'a [Connection]) -> Self {
        Rounds { connections, ..self }
    }

    pub fn with_code(self, has_code: bool) -> Self {
        Rounds { has_code, ..self }
    }

    pub fn with(self, model: Option<&'a str>, effort: Option<&'a str>) -> Self {
        Rounds { model, effort, ..self }
    }

    pub fn inside(self, folder: &'a Path) -> Self {
        Rounds { folder: Some(folder), has_code: true, ..self }
    }

    /// Whether the web can be read for this model before it answers.
    pub fn can_look_first(&self) -> bool {
        self.has_web && matches!(self.client.kind, Kind::Local { .. }) && lookup::reader().is_some()
    }

    /// The first call of a model of this computer, with what its question needs of the web, and what was looked up.
    /// `begins` is called when it starts to read.
    pub fn first(&self, texts: &'static Texts, begins: impl FnOnce()) -> Option<(Call, Value)> {
        let helper = Helper::behind(self.client, self.model)?;
        let mut talk = self.talk.lock().unwrap_or_else(PoisonError::into_inner);
        talk.web = Web::No;
        let before = talk.said.rfind(self.question).map_or("", |at| &talk.said[..at]);
        let before = &before[before.char_indices().rev().nth(BEFORE).map_or(0, |(at, _)| at)..];
        let (names, found) = lookup::look_up(self.home, &helper, self.question, before.trim(), texts, begins)?;
        talk.said += "\n\n";
        talk.said += &found;
        let content = Content { text: &talk.said, images: self.images, web: Web::No, connections: &[] };
        let call = self.client.call_with_resume(&Session::open(self.home)?, &content, self.model, self.effort, None)?;
        Some((call, json!(names)))
    }

    /// All that the model has received.
    pub fn given(&self) -> String {
        self.talk.lock().unwrap_or_else(PoisonError::into_inner).said.clone()
    }

    /// The next call for an answer that only asks for something, and what it asks for. It goes on with the same conversation
    /// of the client when it can, which reads again for less what it already has.
    pub fn next(&self, answer: &str, conversation: Option<&str>, round: usize) -> Option<(Call, Value)> {
        let wanted = wanted(answer)?;
        let mut talk = self.talk.lock().unwrap_or_else(PoisonError::into_inner);
        if talk.is_over {
            return None;
        }
        let (looks_up, code): (Vec<String>, Vec<String>) = wanted.iter().cloned().partition(|one| is_web(one));
        let (mut new, had) = (String::new(), talk.seen.len());
        if !looks_up.is_empty() {
            // Whoever asks for what it already has would go on asking.
            let has_web = talk.web == Web::Offered;
            (talk.web, talk.is_over) = (if has_web { Web::Here } else { talk.web }, !has_web);
            new = if has_web {
                "## You have the web now\nLook up what you need and answer the question, with links to what you used.".to_owned()
            } else {
                "There is nothing else to give you: answer now, and say what you could not check.".to_owned()
            };
        }
        if !code.is_empty() || looks_up.is_empty() {
            let (more, is_over) = self.more(&mut talk, &code, round);
            talk.is_over |= is_over;
            new = [more, new].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n\n");
        }
        talk.said += "\n\n";
        talk.said += &new;
        let conversation = conversation.filter(|_| matches!(self.client.provider.client, Some("codex" | "claude")));
        let all: Vec<Image> = self.images.iter().chain(&talk.seen).cloned().collect();
        let session = Session::open(self.home)?;
        let (text, images) = if conversation.is_some() { (&new, &talk.seen[had..]) } else { (&talk.said, &all[..]) };
        let content = Content { text, images, web: talk.web, connections: self.connections };
        let call = self.client.call_with_resume(&session, &content, self.model, self.effort, conversation)?;
        Some((call, json!(wanted)))
    }

    /// The code that was asked for, and whether there is no more after it.
    fn more(&self, talk: &mut Talk, wanted: &[String], round: usize) -> (String, bool) {
        // What it already has, or what is not there, will not be there the next time either.
        let fresh: Vec<String> = wanted.iter().filter(|one| talk.asked.insert((*one).clone())).cloned().collect();
        let most = self.client.provider.max_chars.and_then(|most| usize::try_from(most).ok()).unwrap_or(usize::MAX);
        let room = (CODE >> (round - 1)).min(most.saturating_sub(length(&talk.said) + 600));
        let code = if self.has_code && !fresh.is_empty() {
            atlas::more(self.home, self.project, self.folder, self.question, &fresh, (room, &talk.said)).ok().flatten()
        } else {
            None
        };
        let seen = self.pictures(talk, &fresh);
        let is_over = round >= if self.folder.is_some() { MOST_AGENT } else { MOST } || code.is_none() && seen.is_none();
        let code = [code, seen].into_iter().flatten().reduce(|all, one| format!("{all}\n\n{one}"));
        let code = code.unwrap_or_else(|| "Nothing in the folder matches that.".to_owned());
        let last = if is_over {
            "This is all the code there is for this question: answer now, and say what you could not see."
        } else {
            "If this is enough, answer the question. If something is still missing for a complete answer, ask for all of it at once, in the same way."
        };
        (format!("## You asked for: {}\n{code}\n\n{last}", wanted.join("; ")), is_over)
    }
}

impl Rounds<'_> {
    /// Keep the images that were asked for, and say which ones go.
    fn pictures(&self, talk: &mut Talk, fresh: &[String]) -> Option<String> {
        let room = PICTURES.saturating_sub(self.images.len() + talk.seen.len());
        if !self.has_code || fresh.is_empty() {
            return None;
        }
        let asked = atlas::pictures(self.home, self.project, self.folder, fresh)?;
        if asked.is_empty() {
            return None;
        }
        if !self.client.provider.vision {
            return Some("The images are there, but you cannot see images. Say so, and that another model can.".to_owned());
        }
        let mut told = Vec::new();
        let mut found = Vec::new();
        for (path, image) in asked {
            match image {
                Some(image) if found.len() < room => found.push(image),
                Some(_) => told.push(format!("{path} is not sent: no more than {PICTURES} images go with a question.")),
                None => told.push(format!("{path} is not sent: it is too large or not an image.")),
            }
        }
        if !found.is_empty() {
            told.insert(0, images::note(&found).trim().to_owned());
        }
        talk.seen.extend(found);
        Some(told.join("\n"))
    }
}

/// Whether the web is among what was asked for.
pub fn is_looked_up(things: &Value) -> bool {
    things.as_array().into_iter().flatten().filter_map(Value::as_str).any(is_web)
}

/// Whether what is asked for is the web: `web`, or `web: what to look for`.
fn is_web(wanted: &str) -> bool {
    wanted.split(':').next().unwrap_or_default().trim_matches([' ', '.']).eq_ignore_ascii_case(web::ASKED)
}

/// Whether an answer only asks for something.
pub fn is_request(answer: &str) -> bool {
    wanted(answer).is_some()
}

/// What an answer asks for, when it does nothing else.
fn wanted(answer: &str) -> Option<Vec<String>> {
    let bare = |line: &str| line.trim().trim_start_matches(['-', '*', '`', ' ']).trim_end_matches('`').to_owned();
    let lines: Vec<String> = answer.lines().map(bare).filter(|line| !line.is_empty()).collect();
    let asked: Vec<String> =
        lines.iter().filter_map(|line| line.strip_prefix(NEEDS)).map(|one| one.trim().trim_matches('`').to_owned()).collect();
    let other: usize = lines.iter().filter(|line| !line.starts_with(NEEDS)).map(|line| length(line)).sum();
    let asked: Vec<String> = asked.into_iter().filter(|one| !one.is_empty()).take(THINGS).collect();
    (!asked.is_empty() && other < 200).then_some(asked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_answer_that_asks_is_a_request() {
        assert_eq!(
            wanted("NEED: src/a.rs:3-9\n- `NEED: how copies are kept`\n"),
            Some(vec!["src/a.rs:3-9".into(), "how copies are kept".into()])
        );
        assert_eq!(wanted("The answer is 3."), None);
        assert_eq!(wanted(&format!("{}\nNEED: a.rs", "It works like this. ".repeat(20))), None);
        assert_eq!(wanted("NEED:"), None);
    }

    #[test]
    fn the_web_is_not_a_file_that_is_called_like_it() {
        assert!(["web", "Web.", "web: the last version of Rust"].iter().all(|one| is_web(one)));
        assert!(!["web/server.rs", "web server", "src/web", ""].iter().any(|one| is_web(one)));
    }
}
