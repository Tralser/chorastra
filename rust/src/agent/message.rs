//! The message for a model without tools: the files it needs and how to answer with changes.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::Path;

use crate::context::{Relevant, relevant};
use crate::send::files::Rules;
use crate::text::{first, is_space, length, lines};

/// Folders that a project makes again by itself, or that are not part of it.
pub const LEFT_OUT: [&str; 8] = [".git", ".state", "node_modules", "__pycache__", ".venv", "venv", "dist", "build"];
/// The most files that a project may have.
pub const MOST_FILES: usize = 5000;
/// The names that go in the message. The ones that the task names are searched among all.
const LISTED: usize = 120;
/// Up to this many files, all of them go in the message.
const SMALL: usize = 20;

/// How much of the project a message may have, in characters.
pub struct Size {
    whole: usize,
    file: usize,
}

/// For a model on this computer.
pub const LOCAL: Size = Size { whole: 24_000, file: 6_000 };
/// For a paid client that works in a single call instead of reading the folder step by step. On small changes it takes
/// between four and eleven times less.
pub const DIRECT: Size = Size { whole: 60_000, file: 30_000 };

const EDIT_RULE: &str = "Answer only with edit blocks. The files you need are shown above, and Chorastra applies your blocks to them, \
    so you need no tools or file access.
To change part of a file, write its path and copy the exact current lines into SEARCH:

example.py
<<<<<<< SEARCH
total = 1
=======
total = 2
>>>>>>> REPLACE

Use a separate block for each place you change, and copy enough lines to match only once.
To create a file, leave SEARCH empty.
To delete a file, write <<<DELETE: example.py>>>
Use the relative paths listed above. After the blocks, add a summary of one or two lines.";
const PLAN_RULE: &str = "Do not output edit blocks. Return a concrete plan listing files and proposed changes.";
/// A model that sees only some pieces forgets what depends on them.
const WHOLE_RULE: &str = "You see only some parts of the project, and the change has to be complete: when it makes an existing test, \
    comment or document wrong, change that too. Ask with NEED: for the ones you cannot see, all at once, by the path of a file with lines \
    or by words such as the name of what you change and the word test. Do not add anything that the task does not need.";
const DIRECT_RULE: &str = "This call has no tools: do not run commands, read files or test anything. If the task needs a file whose \
    contents are not shown, answer only with NEED: and its path.";

/// A message, and the files that it has from the first line to the last.
pub struct Message {
    pub text: String,
    pub whole_files: Vec<String>,
}

pub struct Request<'a> {
    pub rules: &'a Rules,
    /// The copy, or the part of it that the user chose.
    pub folder: &'a Path,
    pub task: &'a str,
    /// What goes before everything else: what is known of the project, and how to do the task.
    pub memory: &'a str,
    pub edits: bool,
    /// How to answer when neither changes nor a plan are wanted.
    pub rule: Option<&'a str>,
    pub home: &'a Path,
    pub project: &'a str,
}

impl Request<'_> {
    fn rule(&self) -> &str {
        self.rule.unwrap_or(if self.edits { EDIT_RULE } else { PLAN_RULE })
    }

    /// Nothing when the files of the folder cannot be listed.
    pub fn message(&self, size: &Size) -> Option<Message> {
        self.write(size, &list(self.rules, self.folder)?)
    }

    /// The message for a single call to a paid client. Inside, nothing when it has to read the folder by itself: it needs
    /// whole every file that the task names or, when it names none, a small project.
    pub fn direct(&self, most_chars: Option<i64>) -> Option<Option<Message>> {
        let files = list(self.rules, self.folder)?;
        let mut wanted = named(self.task, &files);
        if wanted.is_empty() && files.len() <= SMALL {
            wanted = files.iter().map(String::as_str).collect();
        }
        wanted.retain(|file| !is_binary(&self.folder.join(file)));
        if wanted.is_empty() {
            // Nobody said which files: the ones that have to do with the task go, and the model can ask for others.
            let code = crate::atlas::for_task(self.home, self.project, self.rules, self.folder, self.task);
            let message = code.map(|code| {
                let memory = if self.memory.is_empty() { String::new() } else { format!("{}\n\n", self.memory) };
                let rule = if self.edits { format!("{EDIT_RULE}\n{WHOLE_RULE}") } else { self.rule().to_owned() };
                Message { text: format!("{memory}{code}\n\n## Task\n{}\n\n{rule}\n{DIRECT_RULE}", self.task), whole_files: Vec::new() }
            });
            return Some(message.filter(|message| most_chars.is_none_or(|most| length(&message.text) as i64 <= most)));
        }
        let mut message = self.write(&DIRECT, &files)?;
        message.text += "\n";
        message.text += DIRECT_RULE;
        let fits = most_chars.is_none_or(|most| length(&message.text) as i64 <= most);
        let has_all = wanted.iter().all(|file| message.whole_files.iter().any(|whole| whole == file));
        Some((fits && has_all).then_some(message))
    }

    fn write(&self, size: &Size, files: &[String]) -> Option<Message> {
        let named = named(self.task, files);
        let is_small = files.len() <= SMALL;
        let find = || relevant(self.rules, self.folder, self.task, size.whole).ok();
        let mut relevant: Option<Relevant> = if is_small { None } else { Some(find()?) };
        let known: HashSet<&str> = files.iter().map(String::as_str).collect();
        let others: Vec<String> = match &relevant {
            Some(relevant) => relevant.keys().filter(|file| known.contains(file.as_str())).cloned().collect(),
            None => files.to_vec(),
        };
        let mut seen = HashSet::new();
        let (mut shown, mut whole_files, mut used) = (Vec::new(), Vec::new(), 0);
        for file in named.iter().copied().chain(others.iter().map(String::as_str)).filter(|file| seen.insert(*file)) {
            let Ok(raw) = std::fs::read(self.folder.join(file)) else { continue };
            if raw[..raw.len().min(4096)].contains(&0) {
                continue;
            }
            let mut text = String::from_utf8_lossy(&raw).replace("\r\n", "\n");
            let is_whole = length(&text) <= size.file;
            if !is_whole {
                if relevant.is_none() {
                    relevant = Some(find()?);
                }
                let parts = relevant.as_ref().and_then(|relevant| relevant.get(file)).map(Vec::as_slice).unwrap_or_default();
                text = excerpt(&text, parts, size.file).unwrap_or_else(|| cut(&text, size.file));
            }
            let head = format!("--- {file} ---\n");
            let block = format!("{head}{text}");
            if used + length(&block) <= size.whole || shown.is_empty() {
                used += length(&block);
                shown.push(block);
                whole_files.extend(is_whole.then(|| file.to_owned()));
                continue;
            }
            let left = size.whole.saturating_sub(used);
            if named.contains(&file) && left > length(&head) + 200 {
                let block = format!("{head}{}", cut(&text, left - length(&head) - 60));
                used += length(&block);
                shown.push(block);
            }
        }
        let mut parts = Vec::new();
        if !self.memory.is_empty() {
            parts.push(self.memory.to_owned());
        }
        if !files.is_empty() {
            parts.push(format!("## Working copy files\n{}", files[..files.len().min(LISTED)].join("\n")));
        }
        if !shown.is_empty() {
            parts.push(format!("## Current file contents\n{}", shown.join("\n\n")));
        }
        parts.push(format!("## Task\n{}", self.task));
        parts.push(self.rule().to_owned());
        Some(Message { text: parts.join("\n\n"), whole_files })
    }
}

/// What goes with a question about a folder for a model that cannot open it: the files that the question names or, when it
/// names none, the ones of a small project. When none of them can go, the names of what there is.
pub fn beside(rules: &Rules, folder: &Path, question: &str) -> (Vec<String>, Option<String>) {
    let files = list(rules, folder).unwrap_or_default();
    let named = named(question, &files);
    if !named.is_empty() {
        return (named.into_iter().map(str::to_owned).collect(), None);
    }
    let (mut out, mut used) = (Vec::new(), 0);
    for file in files.iter().filter(|_| files.len() <= SMALL) {
        // Only a text can be attached.
        let Ok(text) = std::fs::read_to_string(folder.join(file)) else { continue };
        let size = length(&text);
        if text.as_bytes().iter().take(4096).any(|byte| *byte == 0) || size > LOCAL.file {
            continue;
        }
        if used + size > LOCAL.whole && !out.is_empty() {
            break;
        }
        used += size;
        out.push(file.clone());
    }
    let note = (out.is_empty() && !files.is_empty()).then(|| format!("Project files:\n{}", files.join("\n")));
    (out, note)
}

/// The start of a text, and a sign that there is more.
fn cut(text: &str, size: usize) -> String {
    first(text, size).trim_end_matches(is_space).to_owned() + "\n# ... [file trimmed to save tokens]"
}

/// Some lines of a long file, as many parts as fit.
fn excerpt(text: &str, parts: &[(usize, usize)], size: usize) -> Option<String> {
    let lines = lines(text);
    let (mut out, mut used) = (Vec::new(), 0);
    for &(from, to) in parts {
        let part = format!("[lines {from}-{to}]\n{}", lines.get(from - 1..to.min(lines.len())).unwrap_or_default().join("\n"));
        if used + length(&part) < size {
            used += length(&part) + 1;
            out.push(part);
        }
    }
    (!out.is_empty()).then(|| out.join("\n") + "\n# ... [excerpt trimmed to save tokens]")
}

/// Every file of a folder that a model may see, the ones of each folder before the ones inside its folders.
pub fn list(rules: &Rules, folder: &Path) -> Option<Vec<String>> {
    let (mut out, mut waiting) = (Vec::new(), vec![String::new()]);
    while let Some(inner) = waiting.pop() {
        let (mut files, mut folders) = (Vec::new(), Vec::new());
        let Ok(entries) = std::fs::read_dir(folder.join(&inner)) else { continue };
        for entry in entries.filter_map(Result::ok) {
            let (name, kind) = (entry.file_name().into_string().ok()?, entry.file_type().ok()?);
            if LEFT_OUT.contains(&name.as_str()) || kind.is_symlink() {
                continue;
            }
            let is_folder = kind.is_dir();
            let path = if inner.is_empty() { name } else { format!("{inner}/{name}") };
            if is_folder {
                folders.push(path);
            } else if !rules.is_private(&entry.path()) && rules.allows(&entry.path()) {
                files.push(path);
            }
        }
        files.sort_unstable();
        folders.sort_unstable_by(|a, b| b.cmp(a));
        out.extend(files);
        waiting.extend(folders);
        if out.len() >= MOST_FILES {
            out.truncate(MOST_FILES);
            break;
        }
    }
    Some(out)
}

/// The files that a task names, by their path or by a name that no other file has.
fn named<'a>(task: &str, files: &'a [String]) -> Vec<&'a str> {
    // In lowercase, with the letter that is an `s` in capitals.
    let plain = |text: &str| text.to_lowercase().replace('\u{17f}', "s");
    let task = plain(&task.replace('\\', "/"));
    let is_in = |name: &str| {
        let name = plain(name);
        let in_word = |ch: char| ch == '_' || ch.is_alphanumeric() || matches!(ch, '/' | '-');
        let mut start = 0;
        while let Some(at) = task[start..].find(&name).map(|at| start + at) {
            let before = task[..at].chars().next_back();
            let after = task[at + name.len()..].chars().next();
            if !before.is_some_and(|ch| in_word(ch) || ch == '.') && !after.is_some_and(in_word) {
                return true;
            }
            start = at + name.chars().next().map_or(1, char::len_utf8);
        }
        false
    };
    let mut out: Vec<&str> = files.iter().map(String::as_str).filter(|file| is_in(file)).collect();
    let name = |file: &'a str| file.rsplit('/').next().unwrap_or(file);
    let mut times: HashMap<&str, usize> = HashMap::new();
    for file in files {
        *times.entry(name(file)).or_default() += 1;
    }
    let by_name: Vec<&str> = files.iter().map(String::as_str).filter(|file| times[name(file)] == 1 && is_in(name(file))).collect();
    for file in by_name {
        if !out.contains(&file) {
            out.push(file);
        }
    }
    out
}

fn is_binary(path: &Path) -> bool {
    let mut start = Vec::new();
    std::fs::File::open(path).is_ok_and(|file| file.take(4096).read_to_end(&mut start).is_ok()) && start.contains(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_names_files() {
        let files = ["a.py", "src/a.py", "src/Main.rs", "src/b-c.md", "tool"].map(String::from);
        for (task, expected) in [
            ("fix a.py", vec!["a.py"]),
            ("fix src\\a.py, please", vec!["src/a.py"]),
            ("see main.RS.", vec!["src/Main.rs"]),
            ("see xa.py, a.pyc, b-c.md-x and ./tool", vec![]),
            ("tool (b-c.md)", vec!["tool", "src/b-c.md"]),
        ] {
            assert_eq!(named(task, &files), expected, "{task}");
        }
    }

    #[test]
    fn a_long_file_is_shown_by_parts() {
        assert_eq!(excerpt("a\nb\r\nc\nd", &[(2, 3)], 40).unwrap(), "[lines 2-3]\nb\nc\n# ... [excerpt trimmed to save tokens]");
        assert_eq!(excerpt("a\nb", &[(1, 2)], 15), None);
        assert_eq!(cut("ab \ncd", 4), "ab\n# ... [file trimmed to save tokens]");
    }
}
