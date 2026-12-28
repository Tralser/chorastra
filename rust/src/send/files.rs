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
use crate::messages::Texts;
use crate::outcome::{self, Defer, Stop};
use crate::plans;
use crate::review::copy::{resolve_best, target_checked};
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

    /// Exact match for `policy.build_context` credential check: attachment files check filename only,
    /// regular files check full `policy.is_credential_path`.
    pub fn is_credential_for_context(&self, resolved: &Path) -> bool {
        let name = fold(&resolved.file_name().unwrap_or_default().to_string_lossy());
        let starts = [".env", "id_rsa", "id_ed25519", "id_ecdsa"].iter().any(|start| name.starts_with(start));
        let contains = ["credential", "secret", "token", "password", "passwd"].iter().any(|part| name.contains(part));
        let ends = [".pem", ".key", "auth.json", ".netrc", ".npmrc", ".pypirc"].iter().any(|end| name.ends_with(end));
        if starts || contains || ends {
            return true;
        }
        let folder = resolved.parent().unwrap_or(resolved);
        let digits = folder.file_name().unwrap_or_default().to_string_lossy();
        let attached = folder.parent() == Some(&self.attachments)
            && digits.len() == 16
            && digits.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if attached {
            return false;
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

/// Resolved `@diff`, `@staged`, `@map` and `@file:...` mentions from a question.
#[derive(Default)]
pub struct Mentions {
    pub text: String,
    pub records: Vec<Value>,
    pub said: Option<String>,
    pub names_files: bool,
}

/// Checked version of `attach_file` matching `policy.build_context` exact 8-step order and installation language.
pub fn attach_file_checked(
    home: &Path,
    rules: &Rules,
    spec: &str,
    budget: usize,
    running_total: &mut usize,
) -> outcome::Answer<(String, Value)> {
    let (named, range) = split_range(spec).defer()?;
    let raw_p = Path::new(named);
    let path = resolve_best(raw_p).defer()?;
    let shown = path.to_str().defer()?;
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
    let raw = std::fs::read(&path).defer()?;
    let print = hash::short(&raw);
    let Ok(text) = String::from_utf8(raw) else {
        return Err(Stop::install(home, "err_not_utf8", &[("name", name)]));
    };
    let all_lines = lines(&text);
    let (from, to) = range.unwrap_or((1, all_lines.len()));
    if !(1 <= from && from <= to && to <= all_lines.len().max(1)) {
        return Err(Stop::install(
            home,
            "err_range",
            &[("start", &from.to_string()), ("end", &to.to_string()), ("name", name), ("lines", &all_lines.len().to_string())],
        ));
    }
    let body = all_lines.get(from - 1..to).unwrap_or_default().join("\n");
    if has_secret(&body) {
        return Err(Stop::install(home, "sec_secret_content_rejected", &[("name", name)]));
    }
    let block = format!("--- {name} (lines {from}-{to}, sha256:{print}) ---\n{body}");
    *running_total += length(&block) + 2;
    if *running_total > budget {
        return Err(Stop::install(home, "err_context_budget", &[("limit", &budget.to_string()), ("name", name)]));
    }
    let record = json!({"path": shown, "sha256_16": print, "lines": [from, to], "chars": length(&body)});
    Ok((block, record))
}

/// Checked version of `attach_mentions` matching `mentions.resolve_mentions(..., strict=True)`.
pub fn attach_mentions_checked(
    home: &Path,
    rules: &Rules,
    texts: &'static Texts,
    question: &str,
    repo: &Path,
    budget: usize,
) -> outcome::Answer<Mentions> {
    let found_mentions = mentions(question);
    if found_mentions.is_empty() {
        return Ok(Mentions::default());
    }
    let repo_ok = real(repo).filter(|r| r.is_dir() && rules.allows(r));
    let mut out = Mentions::default();
    let (mut said, mut blocks, mut total_chars) = (Vec::new(), Vec::new(), 0usize);
    for (raw, kind, name) in found_mentions {
        let Some(repo_p) = &repo_ok else {
            return Err(Stop::refuse(texts, "mention_err_no_repo", &[("raw", raw)]));
        };
        let (block, rel_path) = match kind {
            "diff" | "staged" => {
                let args: &[&str] = if kind == "staged" { &["diff", "--staged", "--no-color"] } else { &["diff", "--no-color"] };
                let Some(ans) = git(repo_p, args, Duration::from_secs(15)).filter(|a| a.code == Some(0)) else {
                    return Err(Stop::refuse(texts, "mention_err_git", &[("raw", raw)]));
                };
                let body = ans.output.replace('\r', "\n");
                let body = body.trim_matches(is_space);
                if body.is_empty() {
                    (String::new(), None)
                } else {
                    if has_secret(body) {
                        return Err(Stop::refuse(texts, "mention_err_secret", &[("raw", raw)]));
                    }
                    (format!("--- {raw} ---\n{body}"), None)
                }
            }
            "map" => {
                let target = match name {
                    Some(arg) => {
                        let (path, _) = target_checked(home, rules, repo_p, arg)?;
                        if !path.is_dir() {
                            let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                            return Err(Stop::Refuse(format!("{raw}: {base}")));
                        }
                        path
                    }
                    None => repo_p.clone(),
                };
                if !rules.allows(&target) {
                    return Err(Stop::Refuse(format!("{raw}: protected")));
                }
                let Some(mapped) = map(rules, &target) else {
                    return Err(Stop::refuse(texts, "mention_err_git", &[("raw", raw)]));
                };
                let trimmed = mapped.trim_matches(is_space);
                (if trimmed.is_empty() { String::new() } else { format!("--- {raw} ---\n{trimmed}") }, None)
            }
            _ => {
                let arg = name.defer()?;
                let (path_part, rng) = split_range(arg).defer()?;
                let (target, norm_rel) = target_checked(home, rules, repo_p, path_part)?;
                let base = target.file_name().and_then(|n| n.to_str()).unwrap_or("");
                if rules.is_credential(&target) {
                    return Err(Stop::refuse(texts, "sec_credential_file_rejected", &[("name", base)]));
                }
                let Ok(about) = target.metadata() else {
                    return Err(Stop::Refuse(format!("{raw}: missing")));
                };
                if !about.is_file() {
                    return Err(Stop::Refuse(format!("{raw}: missing")));
                }
                if about.len() > FILE_MAX {
                    return Err(Stop::Refuse(format!("{raw}: exceeds {FILE_MAX} bytes")));
                }
                let raw_bytes = std::fs::read(&target).defer()?;
                let print = hash::short(&raw_bytes);
                let Ok(decoded) = String::from_utf8(raw_bytes) else {
                    return Err(Stop::Refuse(format!("{raw}: not UTF-8")));
                };
                let all_lines = lines(&decoded);
                let (from, to) = rng.unwrap_or((1, all_lines.len().max(1)));
                if rng.is_some() && !(1 <= from && from <= to && to <= all_lines.len().max(1)) {
                    return Err(Stop::refuse(texts, "mention_err_range", &[("raw", raw)]));
                }
                let body = if all_lines.is_empty() { String::new() } else { all_lines[from - 1..to].join("\n") };
                if has_secret(&body) {
                    return Err(Stop::refuse(texts, "mention_err_secret", &[("raw", raw)]));
                }
                (format!("--- {norm_rel} (lines {from}-{to}, sha256:{print}) ---\n{body}"), Some(norm_rel))
            }
        };
        let chars = length(&block);
        total_chars += chars;
        said.push(format!("{raw} (~{} tok)", chars / 4));
        out.names_files |= rel_path.is_some();
        if chars > 0 {
            out.records.push(json!({"mention": raw, "path": rel_path, "chars": chars}));
            blocks.push(block);
        }
    }
    if total_chars > budget {
        let shown = texts.number(i64::try_from(budget).ok().defer()?);
        return Err(Stop::refuse(texts, "mention_err_budget", &[("budget:,", &shown)]));
    }
    out.text = blocks.join("\n\n");
    out.said = Some(said.join(", "));
    Ok(out)
}

/// Character length of explicit `-f` files (strict) plus valid `@mentions` (lenient), matching `cli_ask._file_chars`.
pub fn file_chars_checked(
    home: &Path,
    rules: &Rules,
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
    let files_len = length(&blocks.join("\n\n"));
    let mention_len = mentions_len_lenient(rules, question, repo);
    Ok(files_len + mention_len)
}

/// Non-strict total character count of resolvable mentions, matching `mentions.resolve_mentions(..., strict=False)`.
fn mentions_len_lenient(rules: &Rules, question: &str, repo: &Path) -> usize {
    let found = mentions(question);
    if found.is_empty() {
        return 0;
    }
    let Some(repo) = real(repo).filter(|repo| repo.is_dir() && rules.allows(repo)) else {
        return 0;
    };
    let mut blocks = Vec::new();
    for (raw, kind, name) in found {
        let block = match kind {
            "file" => name.and_then(|n| rules.file_of(&repo, n)).map(|(b, _)| b),
            "diff" => changes(&repo, raw, &["diff", "--no-color"]),
            "staged" => changes(&repo, raw, &["diff", "--staged", "--no-color"]),
            _ => rules.map_of(&repo, name).map(|m| format!("--- {raw} ---\n{m}")),
        };
        if let Some(b) = block.filter(|b| !b.is_empty()) {
            blocks.push(b);
        }
    }
    length(&blocks.join("\n\n"))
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
