//! Files that go with a question, and what `@diff`, `@staged`, `@map` and `@file:` ask for. Everything is read here and never
//! cut: what may not go, or does not fit, is refused with its reason.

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
use crate::messages::Texts;
use crate::outcome::{self, OrUnexpected, Stop};
use crate::plans;
use crate::review::copy::{resolve_best, target_checked};
use crate::send::process::without_window;
use crate::shorter;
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
    pub home: PathBuf,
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
        let home = real(home).or_else(|| resolve_best(home)).or_unexpected()?;
        Ok(Rules { protected, attachments: home.join("adjuntos"), copies: home.join("work"), home })
    }

    pub fn allows(&self, path: &Path) -> bool {
        let parts: Vec<String> = path.iter().map(|part| fold(&part.to_string_lossy())).collect();
        let system = |two: &[String]| two[0] == "windows" && matches!(two[1].as_str(), "system32" | "syswow64");
        !parts.iter().any(|part| self.protected.contains(part)) && !parts.windows(2).any(system)
    }

    /// Whether a file holds credentials by its name, or by a folder it is in.
    pub fn is_credential(&self, resolved: &Path) -> bool {
        Self::is_named_like_one(resolved) || self.is_in_private_folder(resolved)
    }

    /// The same for a file to send. What the user attaches is inside the data folder, so there only the name counts.
    pub fn is_credential_for_context(&self, resolved: &Path) -> bool {
        Self::is_named_like_one(resolved) || !self.is_attached(resolved) && self.is_in_private_folder(resolved)
    }

    fn is_named_like_one(path: &Path) -> bool {
        let name = fold(&path.file_name().unwrap_or_default().to_string_lossy());
        let starts = [".env", "id_rsa", "id_ed25519", "id_ecdsa"].iter().any(|start| name.starts_with(start));
        let contains = ["credential", "secret", "token", "password", "passwd"].iter().any(|part| name.contains(part));
        let ends = [".pem", ".key", "auth.json", ".netrc", ".npmrc", ".pypirc"].iter().any(|end| name.ends_with(end));
        starts || contains || ends
    }

    fn is_attached(&self, path: &Path) -> bool {
        let folder = path.parent().unwrap_or(path);
        let digits = folder.file_name().unwrap_or_default().to_string_lossy();
        folder.parent() == Some(&self.attachments)
            && digits.len() == 16
            && digits.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }

    /// The copies of the agents are inside the data folder, so the way to them says nothing.
    fn is_in_private_folder(&self, path: &Path) -> bool {
        let copied = path.strip_prefix(&self.copies).ok().filter(|rest| rest.iter().count() > 0);
        let own: PathBuf = copied.map_or_else(|| path.into(), |rest| rest.iter().skip(1).collect());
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
        !self.is_attached(path) && self.is_in_private_folder(path)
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

/// `path:3-9` names some lines of a file: the path, and the first and last lines as written.
fn split_range(text: &str) -> (&str, Option<(&str, &str)>) {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let range = text.rsplit_once(':').and_then(|(path, range)| Some((path, range.split_once('-')?)));
    match range.filter(|(path, (from, to))| path.chars().nth(1).is_some() && digits(from) && digits(to)) {
        Some((path, range)) => (path, Some(range)),
        None => (text, None),
    }
}

/// Those lines and their numbers. Nothing when the file does not have them.
fn part(text: &str, range: Option<(&str, &str)>, least: usize) -> Option<(String, usize, usize)> {
    let lines = lines(text);
    let (from, to) = match range {
        Some((from, to)) => (from.parse().ok()?, to.parse().ok()?),
        None => (1, lines.len().max(least)),
    };
    let is_there = 1 <= from && from <= to && to <= lines.len().max(1);
    is_there.then(|| (lines.get(from - 1..to).unwrap_or_default().join("\n"), from, to))
}

/// Resolved `@diff`, `@staged`, `@map` and `@file:...` mentions from a question.
#[derive(Default)]
pub struct Mentions {
    pub text: String,
    pub records: Vec<Value>,
    pub said: Option<String>,
    pub paths: Vec<String>,
}

/// Checked version of `attach_file` matching `policy.build_context` exact 8-step order and installation language.
pub fn attach_file_checked(
    home: &Path,
    rules: &Rules,
    spec: &str,
    budget: usize,
    running_total: &mut usize,
) -> outcome::Answer<(String, Value)> {
    let (named, range) = split_range(spec);
    let raw_p = Path::new(named);
    let path = resolve_best(raw_p).or_unexpected()?;
    let shown = path.to_str().or_unexpected()?;
    if !rules.allows(raw_p) || !rules.allows(&path) {
        return Err(Stop::install(home, "err_path_protected", &[("path", shown)]));
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if rules.is_credential_for_context(&path) {
        return Err(Stop::install(home, "sec_credential_file_rejected", &[("name", name)]));
    }
    let Ok(about) = path.metadata() else {
        return Err(Stop::install(home, "err_not_file", &[("path", shown)]));
    };
    if !about.is_file() {
        return Err(Stop::install(home, "err_not_file", &[("path", shown)]));
    }
    if about.len() > FILE_MAX {
        return Err(Stop::install(home, "err_file_big", &[("name", name), ("limit", &FILE_MAX.to_string())]));
    }
    let raw = std::fs::read(&path).or_unexpected()?;
    let print = hash::short(&raw);
    let Ok(text) = String::from_utf8(raw) else {
        return Err(Stop::install(home, "err_not_utf8", &[("name", name)]));
    };
    let Some((body, from, to)) = part(&text, range, 0) else {
        let shown = |line: &str| Some(line.trim_start_matches('0')).filter(|line| !line.is_empty()).unwrap_or("0").to_owned();
        let (from, to) = range.map_or(("1".into(), "0".into()), |(from, to)| (shown(from), shown(to)));
        let count = lines(&text).len().to_string();
        return Err(Stop::install(home, "err_range", &[("start", &from), ("end", &to), ("name", name), ("lines", &count)]));
    };
    if has_secret(&body) {
        return Err(Stop::install(home, "sec_secret_content_rejected", &[("name", name)]));
    }
    let body = if range.is_none() { shorter::file(name, &body).unwrap_or(body) } else { body };
    let block = format!("--- {name} (lines {from}-{to}, sha256:{print}) ---\n{body}");
    *running_total += length(&block) + 2;
    if *running_total > budget {
        return Err(Stop::install(home, "err_context_budget", &[("limit", &budget.to_string()), ("name", name)]));
    }
    let record = json!({"path": shown, "sha256_16": print, "lines": [from, to], "chars": length(&body)});
    Ok((block, record))
}

/// What a mention gives: its block, and the path of its file from the project.
type Seen = (String, Option<String>);

/// Read what one mention names. Empty when there is nothing to say.
fn see(home: &Path, rules: &Rules, texts: &Texts, repo: &Path, (raw, kind, name): (&str, &str, Option<&str>)) -> outcome::Answer<Seen> {
    let refuse = |key: &str| Err(Stop::refuse(texts, key, &[("raw", raw)]));
    let failed = |why: &str| Err(Stop::Refuse(format!("{raw}: {why}")));
    let base = |path: &Path| path.file_name().unwrap_or_default().to_string_lossy().into_owned();
    match kind {
        "diff" | "staged" => {
            let args: &[&str] = if kind == "staged" { &["diff", "--staged", "--no-color"] } else { &["diff", "--no-color"] };
            let Some(answer) = git(repo, args, Duration::from_secs(15)).filter(|answer| answer.code == Some(0)) else {
                return refuse("mention_err_git");
            };
            let body = answer.output.replace('\r', "\n");
            let body = body.trim_matches(is_space);
            if has_secret(body) {
                return refuse("mention_err_secret");
            }
            Ok((if body.is_empty() { String::new() } else { format!("--- {raw} ---\n{body}") }, None))
        }
        "map" => {
            let target = name.map_or(Ok(repo.to_path_buf()), |name| target_checked(home, rules, repo, name).map(|(path, _)| path))?;
            if !target.is_dir() {
                return failed(&base(&target));
            }
            if !rules.allows(&target) {
                return failed("protected");
            }
            let Ok(map) = map(rules, &target) else { return refuse("mention_err_git") };
            Ok((format!("--- {raw} ---\n{}", map.trim_matches(is_space)), None))
        }
        _ => {
            let (named, range) = split_range(name.unwrap_or_default());
            let (target, name) = target_checked(home, rules, repo, named)?;
            if rules.is_credential(&target) {
                return Err(Stop::refuse(texts, "sec_credential_file_rejected", &[("name", &base(&target))]));
            }
            let Some(about) = target.metadata().ok().filter(std::fs::Metadata::is_file) else { return failed("missing") };
            if about.len() > FILE_MAX {
                return failed(&format!("exceeds {FILE_MAX} bytes"));
            }
            let raw_bytes = std::fs::read(&target).map_err(|error| Stop::failed(texts, error))?;
            let print = hash::short(&raw_bytes);
            let Ok(text) = String::from_utf8(raw_bytes) else { return failed("not UTF-8") };
            let Some((body, from, to)) = part(&text, range, 1) else { return refuse("mention_err_range") };
            if has_secret(&body) {
                return refuse("mention_err_secret");
            }
            let body = if range.is_none() { shorter::file(&name, &body).unwrap_or(body) } else { body };
            Ok((format!("--- {name} (lines {from}-{to}, sha256:{print}) ---\n{body}"), Some(name)))
        }
    }
}

/// The project folder, if something may be read from it.
fn readable(rules: &Rules, repo: &Path) -> Option<PathBuf> {
    real(repo).filter(|repo| repo.is_dir() && rules.allows(repo))
}

/// What the mentions of a question bring with it. Any of them that cannot be read stops the question.
pub fn attach_mentions_checked(
    home: &Path,
    rules: &Rules,
    texts: &'static Texts,
    question: &str,
    repo: &Path,
    budget: usize,
) -> outcome::Answer<Mentions> {
    let found = mentions(question);
    if found.is_empty() {
        return Ok(Mentions::default());
    }
    let mut out = Mentions::default();
    let (mut said, mut blocks, mut total) = (Vec::new(), Vec::new(), 0);
    let repo = readable(rules, repo);
    for mention in found {
        let raw = mention.0;
        let repo = repo.as_deref().ok_or_else(|| Stop::refuse(texts, "mention_err_no_repo", &[("raw", raw)]))?;
        let (block, path) = see(home, rules, texts, repo, mention)?;
        let chars = length(&block);
        total += chars;
        said.push(format!("{raw} (~{} tok)", chars / 4));
        out.paths.extend(path.clone());
        if chars > 0 {
            out.records.push(json!({"mention": raw, "path": path, "chars": chars}));
            blocks.push(block);
        }
    }
    if total > budget {
        let shown = texts.number(i64::try_from(budget).ok().or_unexpected()?);
        return Err(Stop::refuse(texts, "mention_err_budget", &[("budget:,", &shown)]));
    }
    out.text = blocks.join("\n\n");
    out.said = Some(said.join(", "));
    Ok(out)
}

/// What the mentions of a question would bring with it, before it is sent: each one, with the reason if it cannot be read,
/// the characters of all of them together, and the files.
pub fn preview_mentions(
    home: &Path,
    rules: &Rules,
    texts: &Texts,
    question: &str,
    repo: Option<&Path>,
) -> (Vec<Value>, usize, Vec<String>) {
    let (mut items, mut blocks, mut files) = (Vec::new(), Vec::new(), Vec::new());
    let repo = repo.and_then(|repo| readable(rules, repo));
    for mention in mentions(question) {
        let (raw, kind, _) = mention;
        let seen = repo.as_deref().ok_or_else(|| Stop::refuse(texts, "mention_err_no_repo", &[("raw", raw)]));
        let seen = seen.and_then(|repo| see(home, rules, texts, repo, mention));
        let ((block, path), error) = match seen {
            Ok(seen) => (seen, None),
            Err(stop) => (Seen::default(), Some(stop.why(texts))),
        };
        items.push(mention_item(raw, kind, path.as_deref(), length(&block), error));
        files.extend(path);
        if !block.is_empty() {
            blocks.push(block);
        }
    }
    (items, length(&blocks.join("\n\n")), files)
}

fn mention_item(raw: &str, kind: &str, path: Option<&str>, chars: usize, error: Option<String>) -> Value {
    json!({
        "raw": raw, "kind": kind, "path": path, "chars": chars, "tokens": chars / 4,
        "empty": chars == 0 && error.is_none(), "error": error,
    })
}

/// The mentions of a question whose files are left out.
pub fn unread_mentions(question: &str) -> Vec<Value> {
    let unread = |(raw, kind, _): (&str, &str, Option<&str>)| {
        let mut item = mention_item(raw, kind, None, 0, None);
        item["empty"] = false.into();
        item
    };
    mentions(question).into_iter().map(unread).collect()
}

/// The characters of the files of a question and of what its mentions name.
pub fn file_chars_checked(
    home: &Path,
    rules: &Rules,
    texts: &Texts,
    specs: &[&str],
    question: &str,
    repo: &Path,
    budget: usize,
) -> outcome::Answer<usize> {
    let mut blocks = Vec::new();
    let mut running = 0usize;
    for &spec in specs {
        let (block, _) = attach_file_checked(home, rules, spec, budget, &mut running)?;
        blocks.push(block);
    }
    Ok(length(&blocks.join("\n\n")) + preview_mentions(home, rules, texts, question, Some(repo)).1)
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
            home: PathBuf::new(),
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
        assert_eq!(split_range("a/b.py:3-9"), ("a/b.py", Some(("3", "9"))));
        assert_eq!(split_range("C:\\a-b"), ("C:\\a-b", None));
        assert_eq!(split_range("a.py:x-9"), ("a.py:x-9", None));
        assert_eq!(part("1\n2\r\n3", Some(("2", "3")), 0), Some(("2\n3".into(), 2, 3)));
        assert_eq!(part("", None, 1), Some((String::new(), 1, 1)));
        assert!(part("", None, 0).is_none() && part("1", Some(("1", "2")), 0).is_none() && part("1", Some(("0", "1")), 0).is_none());
    }
}
