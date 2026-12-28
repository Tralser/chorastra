//! Files that go with a question, and what `@diff`, `@staged`, `@map` and `@file:` ask for. Everything is read here and never
//! cut. The checks are the ones of the engine or wider: with any doubt it looks again and explains the refusal.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Value, json};

use super::hash;
use super::quota::{Answer, wait_for};
use crate::map::map;
use crate::outcome::{self, Defer};
use crate::plans;
use crate::server::worker::without_window;
use crate::text::{is_space, length, lines};

pub const FILE_MAX: u64 = 2_000_000;
const PRIVATE_FOLDERS: [&str; 9] = [".ssh", ".aws", ".gnupg", ".azure", ".kube", ".docker", "secrets", "credentials", ".state"];
const PRIVATE_NAMES: [&str; 11] =
    ["credential", "secret", "token", "password", "passwd", ".pem", ".key", "auth.json", ".netrc", ".npmrc", ".pypirc"];

/// A name without its case, also for the letters that only become the same one in capitals.
fn fold(name: &str) -> String {
    name.to_uppercase().to_lowercase().replace('\u{307}', "")
}

/// What the owner of this computer keeps out of any message.
pub struct Rules {
    protected: HashSet<String>,
    attachments: PathBuf,
    /// Where the agents have their copies.
    copies: PathBuf,
}

impl Rules {
    pub fn read(home: &Path) -> Option<Self> {
        Self::read_checked(home).ok()
    }

    pub fn read_checked(home: &Path) -> outcome::Answer<Self> {
        let protected = crate::config::owner_rules_checked(home, "components")?.iter().map(|name| fold(name)).collect();
        let home = real(home).defer()?;
        Ok(Rules { protected, attachments: home.join("adjuntos"), copies: home.join("work") })
    }

    pub fn allows(&self, path: &Path) -> bool {
        let parts: Vec<String> = path.iter().map(|part| fold(&part.to_string_lossy())).collect();
        let system = |two: &[String]| two[0] == "windows" && matches!(two[1].as_str(), "system32" | "syswow64");
        !parts.iter().any(|part| self.protected.contains(part)) && !parts.windows(2).any(system)
    }

    /// Exact match for Python's `policy.is_credential_path` (anchored suffixes, no attachment exemption).
    pub fn is_credential(&self, resolved: &Path) -> bool {
        let name = fold(&resolved.file_name().unwrap_or_default().to_string_lossy());
        let starts = [".env", "id_rsa", "id_ed25519", "id_ecdsa"].iter().any(|start| name.starts_with(start));
        let contains = ["credential", "secret", "token", "password", "passwd"].iter().any(|part| name.contains(part));
        let ends = [".pem", ".key", "auth.json", ".netrc", ".npmrc", ".pypirc"].iter().any(|end| name.ends_with(end));
        if starts || contains || ends {
            return true;
        }
        let copied = resolved.strip_prefix(&self.copies).ok().filter(|rest| rest.iter().count() > 0);
        let own: PathBuf = copied.map_or_else(|| resolved.into(), |rest| rest.iter().skip(1).collect());
        own.iter().any(|part| PRIVATE_FOLDERS.contains(&fold(&part.to_string_lossy()).as_str()))
    }

    /// Whether a file may hold credentials, by its name and its folders. The places for what the user attaches in the app
    /// and for the copies of the agents say nothing, because they are inside the data folder.
    pub fn is_private(&self, path: &Path) -> bool {
        let name = fold(&path.file_name().unwrap_or_default().to_string_lossy());
        let starts = [".env", "id_rsa", "id_ed25519", "id_ecdsa"].iter().any(|start| name.starts_with(start));
        if starts || PRIVATE_NAMES.iter().any(|part| name.contains(part)) {
            return true;
        }
        let folder = path.parent().unwrap_or(path);
        let digits = folder.file_name().unwrap_or_default().to_string_lossy();
        let attached = folder.parent() == Some(&self.attachments)
            && digits.len() == 16
            && digits.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        let copied = path.strip_prefix(&self.copies).ok().filter(|rest| rest.iter().count() > 0);
        let own: PathBuf = copied.map_or_else(|| path.into(), |rest| rest.iter().skip(1).collect());
        !attached && own.iter().any(|part| PRIVATE_FOLDERS.contains(&fold(&part.to_string_lossy()).as_str()))
    }

    /// The whole file, if it is a text that may be sent.
    pub fn read_text(&self, path: &Path) -> Option<(String, String)> {
        let about = path.metadata().ok()?;
        if !self.allows(path) || self.is_private(path) || !about.is_file() || about.len() > FILE_MAX {
            return None;
        }
        let raw = std::fs::read(path).ok()?;
        Some((hash::short(&raw), String::from_utf8(raw).ok()?))
    }
}

/// Where a path really leads, written as usual. Nothing when it does not exist or is on another computer.
pub fn real(path: &Path) -> Option<PathBuf> {
    let path = std::fs::canonicalize(path).ok()?;
    if cfg!(windows) {
        let text = path.to_str()?.strip_prefix(r"\\?\")?;
        return (!text.starts_with("UNC\\")).then(|| text.into());
    }
    Some(path)
}

/// Whether a text looks like it has a password or a key inside.
pub fn has_secret(text: &str) -> bool {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        let kinds = [
            r"-----BEGIN [^\r\n]*PRIVATE KEY",
            r"AKIA[0-9A-Z]{16}",
            r"gh[pousr]_[A-Za-z0-9]{30,}",
            r"sk-[A-Za-z0-9_-]{20,}",
            r"xox[bp]-",
            r"xox[abprs]-[A-Za-z0-9-]{10,}",
            r"AIza[0-9A-Za-z_-]{30,}",
            r"Bearer[\s\x1c-\x1f]+[A-Za-z0-9._~+/-]{20,}",
            r"eyJ[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{15,}",
            r"npm_[A-Za-z0-9]{20,}",
            r"hf_[A-Za-z0-9]{20,}",
            r"(?i:ap[iıİ][_-]?key|access[_-]?token|refresh[_-]?token|cl[iıİ]ent[_-]?secret|secret[_-]?key|password|passwd)[\s\x1c-\x1f]*[:=][\s\x1c-\x1f]*['\x22]?[^\s'\x22,;]{8}",
        ];
        Regex::new(&kinds.join("|")).expect("the pattern is checked by the tests")
    });
    SECRET.is_match(text)
}

/// `path:3-9` names some lines of a file.
fn split_range(text: &str) -> Option<(&str, Option<(usize, usize)>)> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let range = text.rsplit_once(':').and_then(|(path, range)| Some((path, range.split_once('-')?)));
    match range.filter(|(path, (from, to))| path.chars().nth(1).is_some() && digits(from) && digits(to)) {
        Some((path, (from, to))) => Some((path, Some((from.parse().ok()?, to.parse().ok()?)))),
        None => Some((text, None)),
    }
}

/// Those lines, checked, and the first and last ones.
fn part(text: &str, range: Option<(usize, usize)>, last: impl Fn(usize) -> usize) -> Option<(String, usize, usize)> {
    let lines = lines(text);
    let (from, to) = range.unwrap_or((1, last(lines.len())));
    if !(1 <= from && from <= to && to <= lines.len().max(1)) {
        return None;
    }
    let body = lines.get(from - 1..to).unwrap_or_default().join("\n");
    (!has_secret(&body)).then_some((body, from, to))
}

/// What goes with the question.
#[derive(Default)]
pub struct Attached {
    pub text: String,
    pub records: Vec<Value>,
    /// What to say about what was mentioned.
    pub mentioned: Option<String>,
    /// Whether something names files of the project.
    pub names_files: bool,
    /// The characters of the files and the ones of what was mentioned, as they count for the limit.
    files: usize,
    mentions: usize,
}

impl Attached {
    /// The characters of everything, as the automatic choice counts them.
    pub fn length(&self) -> usize {
        self.files.saturating_sub(2) + self.mentions
    }
}

/// Resolved `@diff`, `@staged`, `@map` and `@file:...` mentions from a question.
#[derive(Default)]
pub struct Mentions {
    pub text: String,
    pub records: Vec<Value>,
    pub said: Option<String>,
    pub names_files: bool,
}

/// Attach a single file or `path:start-end` range after checking protection, credentials, size, and secrets.
pub fn attach_file(rules: &Rules, spec: &str) -> Option<(String, Value)> {
    let (named, range) = split_range(spec)?;
    let path = real(Path::new(named)).filter(|_| rules.allows(Path::new(named)))?;
    let (print, text) = rules.read_text(&path)?;
    let (body, from, to) = part(&text, range, |count| count)?;
    let block = format!("--- {} (lines {from}-{to}, sha256:{print}) ---\n{body}", path.file_name()?.to_str()?);
    let record = json!({"path": path.to_str()?, "sha256_16": print, "lines": [from, to], "chars": length(&body)});
    Some((block, record))
}

/// Resolve all `@diff`, `@staged`, `@map`, and `@file:...` mentions in `question`.
pub fn attach_mentions(rules: &Rules, question: &str, repo: &Path) -> Option<Mentions> {
    let found_mentions = mentions(question);
    if found_mentions.is_empty() {
        return Some(Mentions::default());
    }
    let repo = real(repo).filter(|repo| repo.is_dir() && rules.allows(repo))?;
    let mut out = Mentions::default();
    let (mut said, mut blocks) = (Vec::new(), Vec::new());
    for (raw, kind, name) in found_mentions {
        let (block, path) = match kind {
            "file" => rules.file_of(&repo, name?).map(|(block, path)| (block, Some(path)))?,
            "diff" => (changes(&repo, raw, &["diff", "--no-color"])?, None),
            "staged" => (changes(&repo, raw, &["diff", "--staged", "--no-color"])?, None),
            _ => (rules.map_of(&repo, name).map(|map| format!("--- {raw} ---\n{map}"))?, None),
        };
        let chars = length(&block);
        said.push(format!("{raw} (~{} tok)", chars / 4));
        out.names_files |= path.is_some();
        if chars > 0 {
            out.records.push(json!({"mention": raw, "path": path, "chars": chars}));
            blocks.push(block);
        }
    }
    out.text = blocks.join("\n\n");
    out.said = Some(said.join(", "));
    Some(out)
}

pub fn attach(rules: &Rules, specs: &[&str], question: &str, repo: &Path) -> Option<Attached> {
    let mut out = Attached { names_files: !specs.is_empty(), ..Attached::default() };
    let mut blocks = Vec::new();
    for spec in specs {
        let (block, record) = attach_file(rules, spec)?;
        out.files += length(&block) + 2;
        out.records.push(record);
        blocks.push(block);
    }
    let mentions = attach_mentions(rules, question, repo)?;
    out.mentions = length(&mentions.text);
    out.mentioned = mentions.said;
    out.names_files |= mentions.names_files;
    out.records.extend(mentions.records);
    if !mentions.text.is_empty() {
        blocks.push(mentions.text);
    }
    out.text = blocks.join("\n\n");
    Some(out)
}

/// Each different `@diff`, `@staged`, `@map` or `@file:path` that starts a word, with its kind and what it names.
fn mentions(text: &str) -> Vec<(&str, &str, Option<&str>)> {
    static MENTION: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"@(diff|staged|map|file)(?::([^\s\x1c-\x1f,;()\[\]{}"']+))?"#).expect("the pattern is checked by the tests")
    });
    let mut out: Vec<(&str, &str, Option<&str>)> = Vec::new();
    for found in MENTION.captures_iter(text) {
        let whole = found.get_match();
        let (kind, name) = (found.get(1).map_or("", |kind| kind.as_str()), found.get(2).map(|name| name.as_str()));
        let starts = text[..whole.start()].chars().next_back().is_none_or(is_space);
        let complete = if kind == "file" { name.is_some() } else { kind == "map" || name.is_none() };
        if starts && complete && !out.iter().any(|(raw, ..)| *raw == whole.as_str()) {
            out.push((whole.as_str(), kind, name));
        }
    }
    out
}

impl Rules {
    fn file_of(&self, repo: &Path, name: &str) -> Option<(String, String)> {
        let (named, range) = split_range(name)?;
        let (path, name) = inside(repo, named)?;
        let (print, text) = self.read_text(&path)?;
        let (body, from, to) = part(&text, range, |count| count.max(1))?;
        Some((format!("--- {name} (lines {from}-{to}, sha256:{print}) ---\n{body}"), name))
    }

    /// The map of the project, or of one of its folders.
    fn map_of(&self, repo: &Path, name: Option<&str>) -> Option<String> {
        let folder = name.map_or(Some(repo.to_path_buf()), |name| Some(inside(repo, name)?.0))?;
        let map = Some(folder).filter(|folder| folder.is_dir() && self.allows(folder)).and_then(|folder| map(self, &folder))?;
        Some(map.trim_matches(is_space).to_owned())
    }
}

/// Something in the project folder, which no link may leave, and its name from there.
fn inside(repo: &Path, named: &str) -> Option<(PathBuf, String)> {
    let (path, name) = inner_path(repo, named)?;
    Some((real(&path).filter(|path| path.starts_with(repo) && path != repo)?, name))
}

/// A place below a folder, that may not exist yet, reached through no link.
pub fn inner_path(repo: &Path, named: &str) -> Option<(PathBuf, String)> {
    if named.contains(':') || named.starts_with(['/', '\\']) {
        return None;
    }
    let (mut path, mut parts) = (repo.to_path_buf(), Vec::new());
    for part in Path::new(named).components() {
        let part = match part {
            Component::Normal(part) => part.to_str()?,
            Component::CurDir => continue,
            _ => return None,
        };
        path.push(part);
        let own = part.trim_end_matches([' ', '.']).to_lowercase();
        if matches!(own.as_str(), ".git" | ".state") || path.is_symlink() {
            return None;
        }
        parts.push(part);
    }
    Some((path, parts.join("/")))
}

/// What Git answers about a folder. Nothing when it cannot be run.
pub fn git(folder: &Path, args: &[&str], patience: Duration) -> Option<Answer> {
    let mut command = git_command(folder)?;
    command.args(args);
    wait_for(command, patience, true)
}

/// Git, ready to work in a folder. Nothing when it is not a program of its own.
pub fn git_command(folder: &Path) -> Option<Command> {
    let git = if cfg!(windows) { plans::program("git")? } else { "git".into() };
    let name = git.to_string_lossy().to_lowercase();
    if name.ends_with(".cmd") || name.ends_with(".bat") {
        return None;
    }
    let mut command = Command::new(git);
    command.arg("-C").arg(folder).arg("--no-pager");
    without_window(&mut command);
    Some(command)
}

/// What Git says has changed. Empty when nothing has.
fn changes(repo: &Path, raw: &str, args: &[&str]) -> Option<String> {
    let answer = git(repo, args, Duration::from_secs(15)).filter(|answer| answer.code == Some(0))?;
    let body = answer.output.replace('\r', "\n");
    let body = body.trim_matches(is_space);
    if has_secret(body) {
        return None;
    }
    Some(if body.is_empty() { String::new() } else { format!("--- {raw} ---\n{body}") })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_start_a_word_and_count_once() {
        let kinds = |text| mentions(text).into_iter().map(|(raw, ..)| raw).collect::<Vec<_>>();
        assert_eq!(
            kinds("@diff a@diff (@staged) @diff\n@file:a/b.py:1-3, @file @map @map:src @diff:x"),
            ["@diff", "@file:a/b.py:1-3", "@map", "@map:src"]
        );
        assert_eq!(kinds("see @diffs"), ["@diff"]);
    }

    #[test]
    fn secrets_are_seen() {
        let long = "a1".repeat(20);
        for text in [
            format!("-----BEGIN RSA {} KEY-----", "PRIVATE"),
            format!("x ghp_{long}"),
            format!("sk-{long}"),
            format!("Authorization: Bearer {long}"),
            format!("eyJ{long}.{long}.{long}"),
            "PassWord = 'hunter2hunter2'".into(),
            "API_KEY\u{1c}:abcdefgh".into(),
            "cl\u{131}ent-secret=abcdefgh".into(),
        ] {
            assert!(has_secret(&text), "{text}");
        }
        assert!(!has_secret("the password is short: abc; token = x; password: 1234567"));
    }

    #[test]
    fn private_files_are_told_by_their_place() {
        let base = if cfg!(windows) { "C:\\" } else { "/" };
        let rules = Rules {
            protected: ["strasse".to_owned()].into(),
            attachments: Path::new(base).join(".state").join("adjuntos"),
            copies: Path::new(base).join(".state").join("work"),
        };
        let is_private = |path: &str| rules.is_private(&Path::new(base).join(path));
        assert!(
            ["a/.env.local", "a/My-Token.txt", "Secrets/a.txt", ".state/a.txt", "x/id_rsa", "a.PEM", "\u{17f}ecret.txt"]
                .into_iter()
                .all(is_private)
        );
        assert!(is_private(".state/adjuntos/0123456789abcdef/x/a.txt") && is_private(".state/adjuntos/0123456789abcdef/token.txt"));
        assert!(is_private(".state/work") && is_private(".state/work/T-1/secrets/a.txt") && is_private(".state/work/T-1/.env"));
        assert!(!is_private(".state/work/T-1/a/b.py"));
        assert!(!is_private("a/b.py") && !is_private(".state/adjuntos/0123456789abcdef/a.txt"));
        assert!(
            !rules.allows(Path::new("a/Stra\u{df}e/b")) && !rules.allows(Path::new("Windows/System32/x")) && rules.allows(Path::new("a/b"))
        );
    }

    #[test]
    fn some_lines_can_be_named() {
        assert_eq!(split_range("a/b.py:3-9"), Some(("a/b.py", Some((3, 9)))));
        assert_eq!(split_range("C:\\a-b"), Some(("C:\\a-b", None)));
        assert_eq!(split_range("a.py:x-9"), Some(("a.py:x-9", None)));
        assert_eq!(part("1\n2\r\n3", Some((2, 3)), |n| n), Some(("2\n3".into(), 2, 3)));
        assert_eq!(part("", None, |n| n.max(1)), Some((String::new(), 1, 1)));
        assert!(part("", None, |n| n).is_none() && part("1", Some((1, 2)), |n| n).is_none() && part("1", Some((0, 1)), |n| n).is_none());
    }
}
