//! A model that sees some code of a folder can ask for more, and it gets just that. It is much less than letting it read
//! the folder by itself, where each step sends again everything before it.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use super::client::{Call, Client, Content};
use crate::atlas;
use crate::session::Session;
use crate::text::length;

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

pub struct Rounds<'a> {
    home: &'a Path,
    project: &'a str,
    /// The copy where an agent works.
    folder: Option<&'a Path>,
    question: &'a str,
    client: &'a Client,
    model: Option<&'a str>,
    effort: Option<&'a str>,
    talk: Mutex<Talk>,
}

/// What a model has received and asked for until now.
struct Talk {
    said: String,
    asked: HashSet<String>,
    /// It was told that there is no more.
    is_over: bool,
}

impl<'a> Rounds<'a> {
    pub fn new(home: &'a Path, project: &'a str, question: &'a str, message: &str, client: &'a Client) -> Self {
        let talk = Talk { said: message.to_owned(), asked: HashSet::new(), is_over: false };
        Rounds { home, project, folder: None, question, client, model: None, effort: None, talk: Mutex::new(talk) }
    }

    pub fn with(self, model: Option<&'a str>, effort: Option<&'a str>) -> Self {
        Rounds { model, effort, ..self }
    }

    pub fn inside(self, folder: &'a Path) -> Self {
        Rounds { folder: Some(folder), ..self }
    }

    /// The next call for an answer that only asks for something, and what it asks for. It goes on with the same conversation
    /// of the client when it can, which reads again for less what it already has.
    pub fn next(&self, answer: &str, conversation: Option<&str>, round: usize) -> Option<(Call, Value)> {
        let wanted = wanted(answer)?;
        let mut talk = self.talk.lock().unwrap_or_else(PoisonError::into_inner);
        if talk.is_over {
            return None;
        }
        // What it already has, or what is not there, will not be there the next time either.
        let fresh: Vec<String> = wanted.iter().filter(|one| talk.asked.insert((*one).clone())).cloned().collect();
        let most = self.client.provider.max_chars.and_then(|most| usize::try_from(most).ok()).unwrap_or(usize::MAX);
        let room = (CODE >> (round - 1)).min(most.saturating_sub(length(&talk.said) + 600));
        let code = atlas::more(self.home, self.project, self.folder, self.question, &fresh, (room, &talk.said))
            .ok()
            .flatten()
            .filter(|_| !fresh.is_empty());
        talk.is_over = round >= if self.folder.is_some() { MOST_AGENT } else { MOST } || code.is_none();
        let code = code.unwrap_or_else(|| "Nothing in the folder matches that.".to_owned());
        let last = if talk.is_over {
            "This is all the code there is for this question: answer now, and say what you could not see."
        } else {
            "If this is enough, answer the question. If something is still missing for a complete answer, ask for all of it at once, in the same way."
        };
        let new = format!("## You asked for: {}\n{code}\n\n{last}", wanted.join("; "));
        talk.said += "\n\n";
        talk.said += &new;
        let conversation = conversation.filter(|_| matches!(self.client.provider.client, Some("codex" | "claude")));
        let session = Session::open(self.home)?;
        let content = Content { text: if conversation.is_some() { &new } else { &talk.said }, images: &[] };
        let call = self.client.call_with_resume(&session, &content, self.model, self.effort, conversation)?;
        Some((call, json!(wanted)))
    }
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
}
