//! The changes that a model without tools writes in its answer, and how they reach the copy.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::{Value, json};

use crate::json::quoted;
use crate::messages::Texts;
use crate::review::apply::for_windows;
use crate::review::copy::target;
use crate::review::scope::{Blocked, blocked};
use crate::send::files::Rules;
use crate::text::{is_space, lines};

/// What to do with a file.
#[derive(Debug, PartialEq)]
enum Action {
    Write(String),
    /// Some lines, and what goes in their place.
    Change(String, String),
    Delete,
}

#[derive(Debug, PartialEq)]
pub struct Edit {
    path: String,
    action: Action,
}

const SPACE: &str = r"[\s\x1c-\x1f]*";

fn pattern(text: &str) -> Regex {
    Regex::new(&text.replace('~', SPACE)).expect("the pattern is checked by the tests")
}

/// Every edit of an answer, in order. A model may use any of the forms it knows.
pub fn read(answer: &str) -> Vec<Edit> {
    static PATCH: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"(?s)<<<PATCH:~([^\r\n>]+?)~>>>\r?\n<<<SEARCH>>>\r?\n(.*?)\r?\n<<<REPLACE>>>\r?\n(.*?)\r?\n<<<END>>>"));
    static FILE: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?s)<<<FILE:~([^\r\n>]+?)~>>>\r?\n(.*?)\r?\n<<<END>>>"));
    static CONFLICT: LazyLock<Regex> =
        LazyLock::new(|| pattern(r"(?sm)^<{5,9} ?SEARCH>*[ \t]*\r?\n(.*?)^={5,9}[ \t]*\r?\n(.*?)^>{5,9} ?REPLACE"));
    static DELETE: LazyLock<Regex> = LazyLock::new(|| pattern(r"<<<DELETE:~([^\r\n>]+?)~>>>"));
    let text = |found: &Captures, n| found.get(n).map_or("", |part| part.as_str()).replace("\r\n", "\n");
    let path = |found: &Captures| text(found, 1).trim_matches(is_space).to_owned();
    let mut out = Vec::new();
    for found in PATCH.captures_iter(answer) {
        out.push((found.get_match().start(), Edit { path: path(&found), action: Action::Change(text(&found, 2), text(&found, 3)) }));
    }
    for found in FILE.captures_iter(answer) {
        let mut content = text(&found, 2);
        if !content.ends_with('\n') {
            content.push('\n');
        }
        out.push((found.get_match().start(), Edit { path: path(&found), action: Action::Write(content) }));
    }
    let (mut current, mut end) = (String::new(), 0);
    for found in CONFLICT.captures_iter(answer) {
        let whole = found.get_match();
        if let Some(path) = path_above(&answer[end..whole.start()]) {
            current = path;
        }
        end = whole.end();
        if current.is_empty() {
            continue;
        }
        let (old, new) = (text(&found, 1), text(&found, 2));
        let without_end = |text: &str| text.strip_suffix('\n').unwrap_or(text).to_owned();
        // With nothing to look for, it is the whole file.
        let is_whole = old.chars().all(is_space);
        let action = if is_whole { Action::Write(new) } else { Action::Change(without_end(&old), without_end(&new)) };
        out.push((whole.start(), Edit { path: current.clone(), action }));
    }
    out.extend(DELETE.captures_iter(answer).map(|found| (found.get_match().start(), Edit { path: path(&found), action: Action::Delete })));
    out.sort_by_key(|(at, _)| *at);
    out.into_iter().map(|(_, edit)| edit).collect()
}

/// The path written on the last line before an edit, without the marks of Markdown.
fn path_above(text: &str) -> Option<String> {
    static PATH: LazyLock<Regex> = LazyLock::new(|| {
        let word = r"[\p{L}\p{N}_]";
        let any = r"[\p{L}\p{N}_.@/\\-]*";
        pattern(&format!(
            r"^(?:<+(?:PATCH|FILE): *)?({any}(?:{word}|-)\.{word}+|{any}/[\p{{L}}\p{{N}}_.-]+|\.?[A-Za-z](?:{word}|-)*)(?:>+|:)?$"
        ))
    });
    for line in lines(text).into_iter().rev() {
        let line = line.trim_matches(is_space);
        let clean = line.trim_matches(['`', '*', '#', '-', ' ']);
        // A code fence may name the file.
        if clean.is_empty() || line.starts_with("```") && !clean.contains('.') {
            continue;
        }
        return PATH.captures(clean).map(|found| found[1].to_owned());
    }
    None
}

/// What became of the edits.
#[derive(Default)]
pub struct Done {
    pub written: Vec<String>,
    pub deleted: Vec<String>,
    /// Each file that could not be changed, and why.
    pub blocked: Vec<(String, String)>,
    pub unchanged: Vec<String>,
}

impl Done {
    pub fn json(&self) -> Value {
        let blocked: Vec<Value> = self.blocked.iter().map(|(path, reason)| json!({"path": path, "reason": reason})).collect();
        json!({"written": self.written, "deleted": self.deleted, "blocked": blocked, "unchanged": self.unchanged})
    }

    pub fn has_changes(&self) -> bool {
        !self.written.is_empty() || !self.deleted.is_empty()
    }

    /// The first files that could not be changed, with their reasons.
    pub fn why(&self) -> String {
        let blocked: Vec<String> = self.blocked.iter().take(5).map(|(path, reason)| format!("{path}: {reason}")).collect();
        blocked.join("; ")
    }
}

/// Where the edits may be done.
pub struct Place<'a> {
    pub rules: &'a Rules,
    pub folder: &'a Path,
    pub allowed: &'a [String],
    pub denied: &'a [String],
    /// The files that the model saw whole, so it can write them again.
    pub whole_files: &'a [String],
    pub texts: &'static Texts,
}

impl Place<'_> {
    pub fn apply(&self, edits: &[Edit]) -> Done {
        let (mut out, mut new) = (Done::default(), HashSet::new());
        for edit in edits {
            if let Err((path, reason)) = self.one(edit, &mut out, &mut new) {
                out.blocked.push((path, reason));
            }
        }
        out
    }

    fn one(&self, edit: &Edit, out: &mut Done, new: &mut HashSet<String>) -> Result<(), (String, String)> {
        let Some((path, name)) = target(self.rules, self.folder, &edit.path) else {
            return Err((edit.path.clone(), self.refusal(&edit.path)));
        };
        let refuse = |key: &str| Err((name.clone(), self.texts.get(key).to_owned()));
        let failed = |_: io::Error| (name.clone(), self.texts.get("conflict_write").to_owned());
        if self.rules.is_private(&path) {
            return refuse("edit_credential");
        }
        if let [Blocked { is_denied, .. }] = blocked([name.as_str()], self.allowed, self.denied)[..] {
            return Err((name, if is_denied { "denied_pattern" } else { "outside_allowed" }.to_owned()));
        }
        let exists = path.is_file();
        match &edit.action {
            Action::Delete if exists => {
                std::fs::remove_file(&path).map_err(failed)?;
                out.deleted.push(name);
            }
            Action::Delete => {}
            Action::Change(..) if !exists => return refuse("edit_missing"),
            Action::Change(old, _) if old.is_empty() => return refuse("edit_empty"),
            Action::Change(old, new) => {
                // As bytes, so the rest of the file stays as it is in any encoding.
                let whole = std::fs::read(&path).map_err(failed)?;
                let before = without_returns(&whole);
                let (mut old, mut new) = (old.as_str(), new.as_str());
                let mut places = places(&before, old.as_bytes());
                if places.is_empty() {
                    // Models often add empty lines around.
                    (old, new) = (old.trim_matches('\n'), new.trim_matches('\n'));
                    places = self::places(&before, old.as_bytes());
                }
                let at = match places[..] {
                    [] => return refuse("edit_not_found"),
                    [at] => at,
                    _ => return Err((name, self.texts.with("edit_repeated", &[("count", &places.len().to_string())]))),
                };
                if old == new {
                    keep(&mut out.unchanged, name);
                } else {
                    let after = [&before[..at], new.as_bytes(), &before[at + old.len()..]].concat();
                    std::fs::write(&path, as_before(after, &whole)).map_err(failed)?;
                    out.written.push(name);
                }
            }
            Action::Write(content) => {
                let mut content = content.as_bytes().to_vec();
                if exists {
                    if !self.whole_files.contains(&name) && !new.contains(&name) {
                        return refuse("edit_not_full");
                    }
                    let before = std::fs::read(&path).map_err(failed)?;
                    if without_returns(&before) == without_returns(&content) {
                        keep(&mut out.unchanged, name);
                        return Ok(());
                    }
                    content = as_before(content, &before);
                }
                path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&path, content)).map_err(failed)?;
                if !exists {
                    new.insert(name.clone());
                }
                out.written.push(name);
            }
        }
        Ok(())
    }

    /// Why a path cannot be written.
    fn refusal(&self, path: &str) -> String {
        let parts: Vec<&str> = path.split(|ch| ch == '/' || cfg!(windows) && ch == '\\').collect();
        let has_drive = path.as_bytes().get(1) == Some(&b':');
        let is_reserved = |part: &&str| matches!(part.trim_end_matches([' ', '.']).to_lowercase().as_str(), ".git" | ".state");
        let key = if path.is_empty() || path.starts_with(['/', '\\']) {
            "err_selection_path"
        } else if has_drive && path[2..].starts_with(['/', '\\']) {
            "err_selection_absolute"
        } else if has_drive {
            "err_selection_drive"
        } else if parts.contains(&"..") {
            "err_selection_parent"
        } else if parts.iter().any(is_reserved) {
            "sec_reserved_path_rejected"
        } else if parts
            .iter()
            .scan(self.folder.to_path_buf(), |at, part| {
                at.push(part);
                Some(at.is_symlink())
            })
            .any(|is_link| is_link)
        {
            "sec_symlink_rejected"
        } else if !self.rules.allows(&self.folder.join(path)) {
            "err_target_protected"
        } else {
            "err_target_outside"
        };
        self.texts.with(key, &[("path", path), ("path!r", &quoted(path))])
    }
}

fn keep(names: &mut Vec<String>, name: String) {
    if !names.contains(&name) {
        names.push(name);
    }
}

/// Where a text is, without counting the same characters twice.
fn places(content: &[u8], text: &[u8]) -> Vec<usize> {
    let (mut out, mut at) = (Vec::new(), 0);
    while !text.is_empty() && at + text.len() <= content.len() {
        let is_here = content[at..].starts_with(text);
        if is_here {
            out.push(at);
        }
        at += if is_here { text.len() } else { 1 };
    }
    out
}

/// A new content with the ends of line that every line of the file had, so only what changed looks changed.
fn as_before(content: Vec<u8>, before: &[u8]) -> Vec<u8> {
    let lines = before.iter().filter(|&&byte| byte == b'\n').count();
    let is_for_windows = lines > 0 && lines == before.windows(2).filter(|two| *two == b"\r\n").count();
    if is_for_windows { for_windows(&content) } else { content }
}

fn without_returns(content: &[u8]) -> Vec<u8> {
    let next = content.iter().skip(1).map(Some).chain([None]);
    content.iter().zip(next).filter(|&(byte, next)| !(*byte == b'\r' && next == Some(&b'\n'))).map(|(byte, _)| *byte).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(path: &str, old: &str, new: &str) -> Edit {
        Edit { path: path.into(), action: Action::Change(old.into(), new.into()) }
    }

    fn whole(path: &str, text: &str) -> Edit {
        Edit { path: path.into(), action: Action::Write(text.into()) }
    }

    #[test]
    fn edits_are_read_in_any_form() {
        let answer = "**src/a.py**\n```python\n<<<<<<< SEARCH\nx = 1\n=======\nx = 2\n>>>>>>> REPLACE\n```\nand then\n\n<<<<< SEARCH\r\ny\r\n=====\r\n>>>>> REPLACE\n\
                      ```b.txt\n<<<<<<< SEARCH\n=======\nnew\n>>>>>>> REPLACE\n<<<DELETE: old.py >>>\n<<<FILE: c.md>>>\none\n<<<END>>>\n\
                      <<<PATCH: d e.py>>>\n<<<SEARCH>>>\na\n<<<REPLACE>>>\n\n<<<END>>>";
        let expected = [
            change("src/a.py", "x = 1", "x = 2"),
            change("src/a.py", "y", ""),
            whole("b.txt", "new\n"),
            Edit { path: "old.py".into(), action: Action::Delete },
            whole("c.md", "one\n"),
            change("d e.py", "a", ""),
        ];
        assert_eq!(read(answer), expected);
        assert!(read("nothing here\n<<<<<<< SEARCH\nx\n=======\ny\n").is_empty());
    }

    #[test]
    fn the_path_is_on_the_last_line_above() {
        for (text, expected) in [
            ("a/b.py\n\n```py\n", Some("a/b.py")),
            ("### `Makefile`\n", Some("Makefile")),
            ("see a.py now\n", None),
            ("<<<FILE: x\\y.rs>>>\n", Some("x\\y.rs")),
            ("a.py\nthen\n```\n", Some("then")),
            ("", None),
        ] {
            assert_eq!(path_above(text).as_deref(), expected, "{text}");
        }
    }
}
