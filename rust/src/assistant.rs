//! New project assistant: read-only folder diagnosis and approved-only setup (0 tokens).

use std::collections::BTreeSet;
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use crate::messages::Texts;
use crate::plans;
use crate::send::files::{Rules, real};
use crate::send::quota::wait_for;
use crate::text;

const IGNORED_DIRS: [&str; 6] = [".git", "node_modules", ".venv", "venv", "__pycache__", ".state"];
const ALLOWED_ROOT_MD: [&str; 7] = ["README", "AGENTS", "CLAUDE", "GEMINI", "RELEVO", "CHANGELOG", "LICENSE"];
const DECISION_LOGS: [&str; 2] = ["DECISIONS.md", "DECISIONES.md"];
const MAX_DEPTH: usize = 3;
const MAX_ENTRIES: usize = 5000;
const MAX_ROOT_FILES: usize = 12;
const MAX_AGENTS_LINES: usize = 60;
/// More links in a row than this go around in circles.
const MAX_LINKS: usize = 40;
const GIT_TIMEOUT: Duration = Duration::from_secs(15);
pub const GITIGNORE_TEMPLATE: &str = ".state/\n.env\n__pycache__/\n*.pyc\n.venv/\n";

#[derive(Debug, PartialEq)]
pub struct Finding {
    pub ok: bool,
    pub text: String,
}

#[derive(Debug, PartialEq)]
pub enum ProposalKind {
    Create { content: String },
    Move { origin: String, dest: String },
    GitInit,
}

impl ProposalKind {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Create { .. } => "crear",
            Self::Move { .. } => "mover",
            Self::GitInit => "git_init",
        }
    }

    pub fn type_key(&self) -> &'static str {
        match self {
            Self::Create { .. } => "init_prop_type_create",
            Self::Move { .. } => "init_prop_type_move",
            Self::GitInit => "init_prop_type_git_init",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Proposal {
    pub n: usize,
    pub kind: ProposalKind,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, PartialEq)]
pub struct Diagnosis {
    pub folder: String,
    pub status: &'static str,
    pub findings: Vec<Finding>,
    pub proposals: Vec<Proposal>,
}

impl Diagnosis {
    pub fn status_key(&self) -> &'static str {
        match self.status {
            "nueva" => "init_status_new",
            "ordenada" => "init_status_tidy",
            _ => "init_status_untidy",
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Outcome {
    pub n: usize,
    pub done: bool,
    pub detail: String,
}

#[derive(Debug, PartialEq)]
pub enum ApplyError {
    /// The folder is protected, or a proposal leaves it.
    Policy(String),
    /// The disk refuses.
    Io(String),
}

impl From<io::Error> for ApplyError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

// ---------------------------------------------------------------------------
// Path resolution and link checks
// ---------------------------------------------------------------------------

/// Resolve a folder like `Path(folder).resolve()`, including folders that do not exist yet and links to nowhere.
pub fn resolve_folder(raw: &Path) -> Option<PathBuf> {
    let mut probe = std::path::absolute(if raw.as_os_str().is_empty() { Path::new(".") } else { raw }).ok()?;
    let mut tail = Vec::new();
    let mut links = 0;
    while !probe.exists() {
        if let Ok(target) = fs::read_link(&probe) {
            links += 1;
            if links > MAX_LINKS {
                break;
            }
            probe.pop();
            probe.push(target);
            continue;
        }
        let Some(part) = probe.components().next_back().filter(|part| matches!(part, Component::Normal(_) | Component::ParentDir)) else {
            break;
        };
        tail.push(part.as_os_str().to_os_string());
        probe.pop();
    }
    let mut resolved = real(&probe).unwrap_or(probe);
    for part in tail.into_iter().rev() {
        if part == ".." {
            resolved.pop();
        } else {
            resolved.push(part);
        }
    }
    Some(resolved)
}

/// A path that may start with `~`, the folder of the user, or with `~name`, the one next to it.
pub fn expand_user(raw: &str) -> PathBuf {
    let own = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|own| !own.is_empty()).map(PathBuf::from);
    let (Some(named), Some(own)) = (raw.strip_prefix('~'), own) else { return raw.into() };
    let (name, rest) = named.split_at(named.find(|ch| ch == '/' || cfg!(windows) && ch == '\\').unwrap_or(named.len()));
    let folder = if name.is_empty() { own } else { own.with_file_name(name) };
    if rest.len() > 1 { folder.join(&rest[1..]) } else { folder }
}

/// Whether `path` is a symbolic link or (on Windows) a directory junction.
pub fn is_link(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else { return false };
    meta.file_type().is_symlink() || is_junction(path, &meta)
}

#[cfg(windows)]
fn is_junction(path: &Path, meta: &std::fs::Metadata) -> bool {
    std::os::windows::fs::MetadataExt::file_attributes(meta) & 0x0400 != 0 && windows_reparse_link(path)
}

#[cfg(not(windows))]
fn is_junction(_path: &Path, _meta: &std::fs::Metadata) -> bool {
    false
}

#[cfg(windows)]
fn windows_reparse_link(path: &Path) -> bool {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct FindData {
        head: [u32; 9],
        reserved0: u32,
        reserved1: u32,
        names: [u16; 274],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn FindFirstFileW(name: *const u16, data: *mut FindData) -> *mut c_void;
        fn FindClose(handle: *mut c_void) -> i32;
    }

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    while wide.last().is_some_and(|&ch| ch == b'\\' as u16 || ch == b'/' as u16) {
        wide.pop();
    }
    wide.push(0);
    let mut data = FindData { head: [0; 9], reserved0: 0, reserved1: 0, names: [0; 274] };
    // SAFETY: `wide` is NUL-terminated UTF-16 and `data` matches WIN32_FIND_DATAW (592 bytes).
    let handle = unsafe { FindFirstFileW(wide.as_ptr(), &mut data) };
    if handle != (-1isize as *mut c_void) {
        // SAFETY: `handle` is a valid search handle from FindFirstFileW.
        unsafe { FindClose(handle) };
        return matches!(data.reserved0, 0xA000_000C | 0xA000_0003);
    }
    fs::read_link(path).is_ok()
}

/// Ensure a relative proposal path stays strictly inside `root`, rejecting `..`, absolute paths,
/// broken links, and symlinks/junctions leading outside.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    if rel.is_empty() || rel.contains('\0') {
        return None;
    }
    let stays = |path: &Path| path == root || path.starts_with(root);
    let mut cur = root.to_path_buf();
    for component in Path::new(rel).components() {
        match component {
            Component::CurDir => continue,
            Component::Normal(part) => {
                cur.push(part);
                if is_link(&cur) {
                    cur = real(&cur).filter(|target| stays(target))?;
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::ParentDir => return None,
        }
    }
    if !stays(&cur) || (cur.exists() && !real(&cur).is_some_and(|resolved| stays(&resolved))) {
        return None;
    }
    Some(cur)
}

// ---------------------------------------------------------------------------
// Part 1: Diagnosis (read-only)
// ---------------------------------------------------------------------------

/// Split a filename into (stem, suffix) matching Python's `PurePath.stem` and `PurePath.suffix`.
fn stem_and_suffix(name: &str) -> (&str, &str) {
    let stripped = name.trim_start_matches('.');
    match stripped.rfind('.').filter(|&dot| dot > 0) {
        Some(dot) => name.split_at(name.len() - stripped.len() + dot),
        None => (name, ""),
    }
}

/// Traverse up to `MAX_DEPTH` levels and `MAX_ENTRIES` entries in Unicode code-point order,
/// skipping symlinks, junctions and `IGNORED_DIRS`.
fn scan_tree(root: &Path) -> Option<Vec<PathBuf>> {
    let mut files = Vec::new();
    if !root.is_dir() {
        return Some(files);
    }
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut seen = 0usize;
    while let Some((current, depth)) = stack.pop() {
        if seen >= MAX_ENTRIES || depth >= MAX_DEPTH {
            continue;
        }
        let Ok(read) = fs::read_dir(&current) else { continue };
        let mut entries: Vec<(String, PathBuf)> = Vec::new();
        for entry in read.flatten() {
            entries.push((entry.file_name().into_string().ok()?, entry.path()));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, path) in entries {
            if seen >= MAX_ENTRIES {
                break;
            }
            seen += 1;
            if is_link(&path) {
                continue;
            }
            if path.is_dir() {
                if !IGNORED_DIRS.contains(&name.as_str()) {
                    stack.push((path, depth + 1));
                }
            } else {
                files.push(path);
            }
        }
    }
    Some(files)
}

fn line_count(path: &Path) -> usize {
    fs::read(path).map_or(0, |bytes| text::lines(&String::from_utf8_lossy(&bytes)).len())
}

/// The instructions for the models in a folder that has none: what it is, and the commands that its own files declare.
fn instructions(root: &Path, rules: Option<&Rules>, texts: &Texts) -> String {
    let portrait = rules.filter(|rules| rules.allows(root)).and_then(|rules| crate::atlas::glance(rules, root).ok()).unwrap_or_default();
    let name = root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let what = portrait["what"].as_str().filter(|what| !what.is_empty()).unwrap_or_else(|| texts.get("start_about_missing"));
    let commands: Vec<String> =
        portrait["runs"].as_array().into_iter().flatten().filter_map(|one| Some(format!("- `{}`\n", one.as_str()?))).collect();
    format!("# {name}\n\n{what}\n\n{}- {}\n", commands.concat(), texts.get("start_rule_other"))
}

/// What someone wants to make in a folder that is still empty.
#[derive(Clone, Copy)]
pub struct Start<'a> {
    pub kind: &'a str,
    pub about: &'a str,
}

/// The same as `diagnose`, with the files of a new project of that kind as the only suggestions. Nothing for an unknown kind.
pub fn begin(root: &Path, texts: &Texts, start: Start) -> Option<Diagnosis> {
    let mut diagnosis = diagnose(root, None, texts)?;
    let name = root.file_name()?.to_str()?;
    let pieces = crate::start::pieces(start.kind, name, start.about, texts)?;
    let missing = pieces.into_iter().filter(|piece| !root.join(&piece.path).exists());
    let mut all: Vec<(ProposalKind, String, &str)> =
        missing.map(|piece| (ProposalKind::Create { content: piece.content }, piece.path, piece.why)).collect();
    if !root.join(".git").exists() {
        all.push((ProposalKind::GitInit, ".git".into(), "start_why_git"));
    }
    let numbered = all.into_iter().zip(1..);
    diagnosis.proposals = numbered.map(|((kind, path, why), n)| Proposal { n, kind, path, reason: texts.get(why).into() }).collect();
    Some(diagnosis)
}

/// Inspect `root` without modifying anything and return findings and numbered proposals.
/// `root` must already be resolved. With `rules`, what is suggested also uses what its files say. Returns `None` when a file or a
/// name cannot be read.
pub fn diagnose(root: &Path, rules: Option<&Rules>, texts: &Texts) -> Option<Diagnosis> {
    let folder = root.to_str()?.to_owned();
    let exists = root.is_dir();
    let files = if exists { scan_tree(root)? } else { Vec::new() };

    let visible_count = files.iter().filter(|f| !f.file_name().and_then(|n| n.to_str()).unwrap_or_default().starts_with('.')).count();
    let root_files: Vec<String> = files
        .iter()
        .filter(|f| f.parent() == Some(root))
        .map(|f| f.file_name().and_then(|n| n.to_str()).map(str::to_owned))
        .collect::<Option<Vec<_>>>()?;

    let agents_path = root.join("AGENTS.md");
    let has_agents = agents_path.is_file();
    let agents_lines = if has_agents { line_count(&agents_path) } else { 0 };
    let has_claude = root.join("CLAUDE.md").is_file();
    let has_git = root.join(".git").exists();
    let gitignore_path = root.join(".gitignore");
    let has_gitignore = gitignore_path.is_file();
    let has_docs = root.join("docs").is_dir();
    let has_decisions = DECISION_LOGS.iter().any(|name| root.join("docs").join(name).is_file());
    // A folder of documents has them at the top, and has nothing to test.
    let has_code = files.iter().filter_map(|file| file.to_str()).any(crate::code::is_known);
    let has_tests = root.join("tests").is_dir() || root.join("test").is_dir();

    let loose_md: Vec<&str> = root_files
        .iter()
        .map(String::as_str)
        .filter(|_| has_code)
        .filter(|name| {
            let (stem, suffix) = stem_and_suffix(name);
            suffix.eq_ignore_ascii_case(".md") && !ALLOWED_ROOT_MD.contains(&stem.to_uppercase().as_str())
        })
        .collect();
    let loose_tests: Vec<&str> = root_files
        .iter()
        .map(String::as_str)
        .filter(|name| name.starts_with("test_") && stem_and_suffix(name).1.eq_ignore_ascii_case(".py"))
        .collect();
    let too_many_root = root_files.len() > MAX_ROOT_FILES;
    let has_mess = !loose_md.is_empty() || !loose_tests.is_empty() || too_many_root;

    let status = if !exists || (visible_count <= 3 && !has_agents) {
        "nueva"
    } else if has_agents && agents_lines <= MAX_AGENTS_LINES && has_git && has_gitignore && !has_mess {
        "ordenada"
    } else {
        "desordenada"
    };

    let mut findings = Vec::new();
    let mut finding = |ok: bool, text: String| findings.push(Finding { ok, text });
    if !has_agents {
        finding(false, texts.get("init_find_no_agents").to_owned());
    } else if agents_lines > MAX_AGENTS_LINES {
        finding(
            false,
            texts.with("init_find_agents_long", &[("lines", &agents_lines.to_string()), ("max", &MAX_AGENTS_LINES.to_string())]),
        );
    } else {
        finding(true, texts.with("init_find_agents_ok", &[("lines", &agents_lines.to_string())]));
    }
    if has_agents && has_claude {
        finding(false, texts.get("init_find_claude_dup").to_owned());
    }
    finding(has_git, texts.get(if has_git { "init_find_git_ok" } else { "init_find_git_missing" }).to_owned());
    if !has_gitignore {
        finding(false, texts.get("init_find_gitignore_missing").to_owned());
    } else {
        let gi_text = String::from_utf8_lossy(&fs::read(&gitignore_path).ok()?).into_owned();
        let missing: Vec<&str> = [".state/", ".env"].into_iter().filter(|pat| !gi_text.contains(pat)).collect();
        if missing.is_empty() {
            finding(true, texts.get("init_find_gitignore_ok").to_owned());
        } else {
            finding(false, texts.with("init_find_gitignore_incomplete", &[("missing", &missing.join(", "))]));
        }
    }
    if has_docs {
        finding(has_decisions, texts.get(if has_decisions { "init_find_decisions_ok" } else { "init_find_decisions_missing" }).to_owned());
    }
    if has_code {
        finding(has_tests, texts.get(if has_tests { "init_find_tests_ok" } else { "init_find_tests_missing" }).to_owned());
    }
    if has_mess {
        let mut details = Vec::new();
        if too_many_root {
            details.push(texts.count_with("init_mess_files", root_files.len() as i64, &[("max", &MAX_ROOT_FILES.to_string())]));
        }
        if !loose_md.is_empty() {
            details.push(texts.count("init_mess_md", loose_md.len() as i64));
        }
        if !loose_tests.is_empty() {
            details.push(texts.count("init_mess_tests", loose_tests.len() as i64));
        }
        finding(false, texts.with("init_find_root_mess", &[("details", &details.join("; "))]));
    } else {
        finding(true, texts.get("init_find_root_ok").to_owned());
    }

    let mut proposals = Vec::new();
    let mut add = |kind: ProposalKind, path: String, reason: String| {
        proposals.push(Proposal { n: proposals.len() + 1, kind, path, reason });
    };
    if !has_agents {
        add(ProposalKind::Create { content: instructions(root, rules, texts) }, "AGENTS.md".into(), texts.get("init_prop_agents").into());
    }
    if !has_gitignore {
        add(ProposalKind::Create { content: GITIGNORE_TEMPLATE.into() }, ".gitignore".into(), texts.get("init_prop_gitignore").into());
    }
    if has_docs && !has_decisions {
        add(
            ProposalKind::Create { content: texts.get("scaffold_decisions").into() },
            format!("docs/{}", texts.get("scaffold_decisions_file")),
            texts.get("init_prop_decisions").into(),
        );
    }
    if !has_git {
        add(ProposalKind::GitInit, ".git".into(), texts.get("init_prop_git_init").into());
    }
    for name in loose_md {
        let dest = format!("docs/{name}");
        add(ProposalKind::Move { origin: name.into(), dest: dest.clone() }, dest, texts.with("init_prop_move_md", &[("name", name)]));
    }
    for name in loose_tests {
        let dest = format!("tests/{name}");
        add(ProposalKind::Move { origin: name.into(), dest: dest.clone() }, dest, texts.with("init_prop_move_test", &[("name", name)]));
    }

    Some(Diagnosis { folder, status, findings, proposals })
}

// ---------------------------------------------------------------------------
// Part 2: Application (approved-only)
// ---------------------------------------------------------------------------

fn find_git() -> Option<PathBuf> {
    let git = plans::program("git")?;
    let name = git.to_string_lossy().to_lowercase();
    (!(cfg!(windows) && (name.ends_with(".cmd") || name.ends_with(".bat")))).then_some(git)
}

fn move_file(src: &Path, dest: &Path) -> io::Result<()> {
    match fs::rename(src, dest) {
        Err(err) if err.kind() == io::ErrorKind::CrossesDevices => {
            fs::copy(src, dest)?;
            fs::remove_file(src)
        }
        moved => moved,
    }
}

/// Apply only the proposals listed in `approved`, never overwriting existing files or destinations.
/// Rejects protected folders before touching disk.
pub fn apply(root: &Path, diag: &Diagnosis, approved: &BTreeSet<usize>, rules: &Rules, texts: &Texts) -> Result<Vec<Outcome>, ApplyError> {
    if !rules.allows(root) {
        return Err(ApplyError::Policy(texts.with("err_folder_protected", &[("path", &root.to_string_lossy())])));
    }
    let mut outcomes = Vec::new();
    let outside = |rel: &str| ApplyError::Policy(texts.with("err_path_outside", &[("path", rel)]));

    for prop in diag.proposals.iter().filter(|p| approved.contains(&p.n)) {
        match &prop.kind {
            ProposalKind::Create { content } => {
                let dest = inside(root, &prop.path).ok_or_else(|| outside(&prop.path))?;
                if dest.exists() {
                    outcomes.push(Outcome { n: prop.n, done: false, detail: texts.with("init_res_exists", &[("path", &prop.path)]) });
                    continue;
                }
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                let text = if cfg!(windows) { content.replace('\n', "\r\n") } else { content.clone() };
                let mut file = OpenOptions::new().write(true).create_new(true).open(&dest)?;
                file.write_all(text.as_bytes())?;
                outcomes.push(Outcome { n: prop.n, done: true, detail: texts.with("init_res_created", &[("path", &prop.path)]) });
            }
            ProposalKind::Move { origin, dest: dest_rel } => {
                let src = inside(root, origin).ok_or_else(|| outside(origin))?;
                let dest = inside(root, dest_rel).ok_or_else(|| outside(dest_rel))?;
                if !src.exists() {
                    outcomes.push(Outcome { n: prop.n, done: false, detail: texts.with("init_res_missing_src", &[("path", origin)]) });
                    continue;
                }
                if dest.exists() {
                    outcomes.push(Outcome { n: prop.n, done: false, detail: texts.with("init_res_dest_exists", &[("path", dest_rel)]) });
                    continue;
                }
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent)?;
                }
                move_file(&src, &dest)?;
                outcomes.push(Outcome {
                    n: prop.n,
                    done: true,
                    detail: texts.with("init_res_moved", &[("src", origin), ("dest", dest_rel)]),
                });
            }
            ProposalKind::GitInit => {
                let Some(git) = find_git() else {
                    let missing = texts.with("cli_executable_missing", &[("name", "git")]);
                    outcomes.push(Outcome { n: prop.n, done: false, detail: texts.with("init_res_git_err", &[("error", &missing)]) });
                    continue;
                };
                fs::create_dir_all(root)?;
                let mut command = Command::new(git);
                command.arg("init").current_dir(root);
                let (done, detail) = match wait_for(command, GIT_TIMEOUT, true) {
                    Some(answer) if answer.code == Some(0) => (true, texts.get("init_res_git_ok").to_owned()),
                    Some(answer) => {
                        let raw = if !answer.errors.is_empty() { &answer.errors } else { &answer.output };
                        (false, texts.with("init_res_git_fail", &[("error", raw.trim_matches(text::is_space))]))
                    }
                    None => (false, texts.with("init_res_git_err", &[("error", "git init timed out or failed to start")])),
                };
                outcomes.push(Outcome { n: prop.n, done, detail });
            }
        }
    }
    Ok(outcomes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("chorastra_init_{label}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        real(&dir).unwrap()
    }

    #[test]
    fn stem_and_suffix_match_python() {
        assert_eq!(stem_and_suffix(".md"), (".md", ""));
        assert_eq!(stem_and_suffix("..md"), ("..md", ""));
        assert_eq!(stem_and_suffix(".a.md"), (".a", ".md"));
        assert_eq!(stem_and_suffix("a..md"), ("a.", ".md"));
        assert_eq!(stem_and_suffix("a.md."), ("a.md", "."));
        assert_eq!(stem_and_suffix("README.md"), ("README", ".md"));
        assert_eq!(stem_and_suffix("test_.py"), ("test_", ".py"));
        assert_eq!(stem_and_suffix("test_a.PY"), ("test_a", ".PY"));
    }

    #[test]
    fn inside_rejects_escapes() {
        let root = temp_dir("inside");
        assert!(inside(&root, "AGENTS.md").is_some());
        assert!(inside(&root, "docs/DECISIONS.md").is_some());
        for bad in ["", "../out.md", "docs/../../out.md", "/etc/passwd", "a\0b"] {
            assert!(inside(&root, bad).is_none(), "{bad:?}");
        }
        if cfg!(windows) {
            assert!(inside(&root, r"C:\Windows\System32\x").is_none());
            assert!(inside(&root, r"C:foo.txt").is_none());
            assert!(inside(&root, r"\Windows\x").is_none());
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn diagnose_and_apply_never_overwrite_existing() {
        let root = temp_dir("no_overwrite");
        let home = root.join(".home");
        fs::create_dir_all(&home).unwrap();
        let proj = root.join("proj");
        fs::create_dir_all(&proj).unwrap();
        let texts = Texts::of("en");
        let rules = Rules::read(&home).unwrap();

        let diag = diagnose(&proj, None, texts).unwrap();
        assert_eq!(diag.status, "nueva");
        assert_eq!(diag.proposals[0].path, "AGENTS.md");

        fs::write(proj.join("AGENTS.md"), "KEEP").unwrap();
        let outcomes = apply(&proj, &diag, &BTreeSet::from([1usize]), &rules, texts).unwrap();
        assert_eq!(outcomes.len(), 1);
        assert!(!outcomes[0].done);
        assert_eq!(fs::read_to_string(proj.join("AGENTS.md")).unwrap(), "KEEP");
        let _ = fs::remove_dir_all(&root);
    }
}
