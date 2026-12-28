//! `chorastra project` and `chorastra chat`: what a project tells its models, and the name and the branches of a chat.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::json;

use super::given::Given;
use super::review::{broken, plain};
use super::{bundle, print, settings::usual};
use crate::chats::{PROJECT, SESSION, about, is_invalid_name, is_name, pin, rename, text, turns};
use crate::clean::Cleaner;
use crate::clock::now;
use crate::db::{Cell, Db, Error};
use crate::disk;
use crate::knowledge;
use crate::outcome::{Answer, Defer, Stop, py_repr_str};
use crate::send::files::{Rules, has_secret, real};
use crate::send::project::{folder, knowledge_folder_checked, read};
use crate::send::{hash, store};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{first, is_space, length};

const INSTRUCTIONS_MAX: usize = 20_000;
const TITLE_MAX: usize = 80;

fn check_name(home: &Path, value: &str, key: &str) -> Answer<()> {
    if is_invalid_name(value) {
        let shown = py_repr_str(value).defer()?;
        return Err(Stop::install(home, key, &[("name", &shown)]));
    }
    if !is_name(value) {
        return Err(Stop::Defer);
    }
    Ok(())
}

/// Match Python's `pathlib.Path.suffix` lowercased (ignores leading/trailing dots).
fn py_suffix(path: &Path) -> String {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let trimmed = name.trim_start_matches('.');
    match trimmed.rfind('.') {
        Some(at) if at > 0 && at + 1 < trimmed.len() => trimmed[at..].to_lowercase(),
        _ => String::new(),
    }
}

/// Read and validate one `--add` knowledge source in the exact 10-step order of `projects.agregar_conocimiento`.
fn read_knowledge_source(home: &Path, project: &str, named: &str, rules: &Rules) -> Answer<(String, Vec<u8>)> {
    let src = usual(Path::new(named));
    let src_name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !rules.allows(&src) {
        return Err(Stop::install(home, "sec_credential_file_rejected", &[("name", &src_name)]));
    }
    let resolved = real(&src).or_else(|| std::path::absolute(&src).ok()).unwrap_or_else(|| src.clone());
    if !rules.allows(&resolved) || rules.is_credential(&resolved) {
        return Err(Stop::install(home, "sec_credential_file_rejected", &[("name", &src_name)]));
    }
    if !resolved.is_file() {
        return Err(Stop::install(home, "err_source_missing", &[("path", &src.to_string_lossy())]));
    }
    let ext = py_suffix(&src);
    if !knowledge::is_known_kind(&src_name) {
        let shown = py_repr_str(&ext).defer()?;
        return Err(Stop::install(home, "err_knowledge_extension", &[("extension", &shown)]));
    }
    let size = resolved.metadata().defer()?.len();
    if size > knowledge::FILE_MAX as u64 {
        return Err(Stop::install(home, "err_knowledge_size", &[("limit", &knowledge::FILE_MAX.to_string())]));
    }
    let raw = std::fs::read(&resolved).defer()?;
    if raw.len() > knowledge::FILE_MAX {
        return Err(Stop::install(home, "err_knowledge_size", &[("limit", &knowledge::FILE_MAX.to_string())]));
    }
    if raw.contains(&0) {
        return Err(Stop::install(home, "err_file_null", &[]));
    }
    let Ok(decoded) = std::str::from_utf8(&raw) else {
        return Err(Stop::install(home, "err_file_utf8", &[]));
    };
    if has_secret(decoded) {
        return Err(Stop::install(home, "sec_secret_content_rejected", &[("name", &src_name)]));
    }
    check_name(home, project, "err_project")?;
    let _ = knowledge_folder_checked(home, project)?;
    if src_name.contains(':') {
        return Err(Stop::Defer);
    }
    Ok((src_name, raw))
}

fn is_valid_knowledge_name(name: &str) -> bool {
    !name.is_empty()
        && !matches!(name, "." | "..")
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && Path::new(name).file_name().and_then(|n| n.to_str()) == Some(name)
}

pub fn project(words: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let known = [
        ("--instructions", "instructions", true),
        ("--instrucciones", "instructions", true),
        ("--add", "add", true),
        ("--agregar", "add", true),
        ("--remove", "remove", true),
        ("--quitar", "remove", true),
        ("--export-bundle", "export", true),
        ("--exportar-paquete", "export", true),
        ("--import-bundle", "import", true),
        ("--importar-paquete", "import", true),
        ("--yes", "yes", false),
        ("--si", "yes", false),
    ];
    let given = Given::parse_raw(words, 1..=1, &known).defer()?;
    let project = given.places[0];
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(is_plain);
    if let Some(to) = given.one("export").filter(|s| !s.is_empty()) {
        return bundle::write(project, to, given.has("yes"), &session, home, &theme);
    }
    if let Some(from) = given.one("import").filter(|s| !s.is_empty()) {
        return bundle::read(project, from, &session, home, &theme);
    }
    // Defer before any write if an option uses stdin (`-`) or a non-Latin project name outside `is_name`.
    if given.one("instructions") == Some("-") || (!is_invalid_name(project) && !is_name(project)) {
        return Err(Stop::Defer);
    }
    let adds: Vec<&str> = given.all("add").collect();
    let removes: Vec<&str> = given.all("remove").collect();
    // Pre-read instructions source so missing/unreadable file errors (Python OSError, exit 1) defer before writing.
    let new_inst = match given.one("instructions") {
        Some(path) => {
            let text = read(Path::new(path)).defer()?.defer()?;
            Some(text)
        }
        None => None,
    };
    let rules = if !adds.is_empty() { Some(Rules::read_checked(home)?) } else { None };
    let texts = session.texts;
    let mut out = vec![theme.header(texts.get("cli_project_title"), project), String::new()];

    // Execute sequentially matching Python's exact validation order and partial side effects.
    if let Some(text) = new_inst {
        if length(&text) > INSTRUCTIONS_MAX {
            return Err(Stop::install(home, "err_instructions_size", &[("limit", &INSTRUCTIONS_MAX.to_string())]));
        }
        check_name(home, project, "err_project")?;
        let path = folder(home, project).join("instrucciones.md");
        if !text.is_empty() {
            if let Err(error) = disk::replace(&path, text.as_bytes()) {
                return Ok(broken(error));
            }
        } else if path.is_file()
            && let Err(error) = std::fs::remove_file(&path)
        {
            return Ok(broken(error));
        }
    }
    if let Some(rules) = &rules {
        for named in adds {
            let (name, content) = read_knowledge_source(home, project, named, rules)?;
            let dir = knowledge_folder_checked(home, project)?;
            let saved = match knowledge::keep(&dir, &name, &content) {
                Ok(saved) => saved,
                Err(error) => return Ok(broken(error)),
            };
            let detail = texts.with("cli_proj_knowledge_added", &[("name", &saved), ("bytes", &content.len().to_string())]);
            out.extend(theme.row(&theme.icon(Icon::Local), "", &detail, &plain(Tone::Cyan)));
        }
    }
    for name in removes {
        if !is_valid_knowledge_name(name) {
            let shown = py_repr_str(name).defer()?;
            return Err(Stop::install(home, "err_file_name", &[("name", &shown)]));
        }
        check_name(home, project, "err_project")?;
        let dir = knowledge_folder_checked(home, project)?;
        let removed = if dir.is_dir() {
            let target = dir.join(name);
            let dir_real = real(&dir).defer()?;
            let target_real = real(&target).or_else(|| std::path::absolute(&target).ok()).unwrap_or_else(|| target.clone());
            if !target_real.starts_with(&dir_real) {
                let shown = py_repr_str(name).defer()?;
                return Err(Stop::install(home, "err_knowledge_path", &[("name", &shown)]));
            }
            if target.is_file() {
                if let Err(error) = std::fs::remove_file(&target) {
                    return Ok(broken(error));
                }
                true
            } else {
                false
            }
        } else {
            false
        };
        let (icon, key, tone) =
            if removed { (Icon::Local, "cli_proj_removed", Tone::Cyan) } else { (Icon::Warn, "cli_proj_not_found", Tone::Warn) };
        out.extend(theme.row(&theme.icon(icon), name, texts.get(key), &Row { name_width: 14, name_tone: Tone::Cream, detail_tone: tone }));
    }

    check_name(home, project, "err_project")?;
    let place = folder(home, project);
    let kept = read(&place.join("instrucciones.md")).defer()?.unwrap_or_default();
    out.extend(theme.pair(texts.get("cli_project_label_instructions"), &length(&kept).to_string(), Tone::Cream));
    out.extend(theme.pair(texts.get("cli_project_label_folder"), &usual(&place).to_string_lossy(), Tone::Muted));
    out.extend([String::new(), theme.section(texts.get("cli_project_knowledge_section"))]);
    let dir = knowledge_folder_checked(home, project)?;
    let files = if dir.is_dir() {
        match knowledge::list(&dir) {
            Ok(files) => files,
            Err(error) => return Ok(broken(error)),
        }
    } else {
        Vec::new()
    };
    if files.is_empty() {
        out.push(theme.nothing(texts.get("cli_project_no_knowledge")));
    }
    for (name, content) in files {
        let about = format!("{} B {} sha256:{}", content.len(), theme.separator(), hash::short(&content));
        out.extend(theme.row(
            &theme.icon(Icon::Local),
            &name,
            &about,
            &Row { name_width: 24, name_tone: Tone::Cream, detail_tone: Tone::Muted },
        ));
    }
    Ok(print(&out.join("\n")))
}

pub fn chat(words: &[&str], home: &Path, is_plain: bool) -> Answer<String> {
    let known = [
        ("--title", "title", true),
        ("--titulo", "title", true),
        ("--pin", "pin", false),
        ("--fijar", "fijar", false),
        ("--unpin", "unpin", false),
        ("--desfijar", "desfijar", false),
        ("--export", "export", true),
        ("--exportar", "export", true),
        ("--branch", "branch", true),
        ("--rama", "branch", true),
        ("--include", "include", false),
        ("--incluir", "include", false),
    ];
    let given = Given::parse_raw(words, 2..=2, &known).defer()?;
    let pin_flags = ["pin", "fijar", "unpin", "desfijar"].iter().filter(|k| given.has(k)).count();
    if pin_flags > 1 {
        return Err(Stop::Defer);
    }
    let session = Session::open_checked(home)?;
    let (db, texts) = (&session.db, session.texts);
    if !db.columns("session_meta").iter().any(|name| name == "estado") {
        return Err(Stop::Defer);
    }
    let (project, chat) = (given.places[0], given.places[1]);
    let title = given.one("title").filter(|t| !t.is_empty());
    let want_pin = given.has("pin") || given.has("fijar");
    let want_unpin = given.has("unpin") || given.has("desfijar");
    let export = given.one("export").filter(|p| !p.is_empty()).map(|p| usual(Path::new(p)));
    let branch = given.one("branch").filter(|t| !t.is_empty());
    // Defer before any write if names use non-Latin scripts outside `is_name` or export needs unavailable cleaner.
    let mutates = title.is_some() || want_pin || want_unpin || export.is_some() || branch.is_some();
    if mutates && ((!is_invalid_name(project) && !is_name(project)) || (!is_invalid_name(chat) && !is_name(chat))) {
        return Err(Stop::Defer);
    }
    if export.is_some() && Cleaner::new(home).is_none() {
        return Err(Stop::Defer);
    }
    let theme = Theme::for_stdout(is_plain);
    let mut head = vec![theme.header(texts.get("cli_chat_title"), &format!("{project}/{chat}")), String::new()];

    if let Some(raw_title) = title {
        check_name(home, project, "err_project")?;
        check_name(home, chat, "err_chat")?;
        let trimmed = raw_title.trim_matches(is_space);
        if !(1..=TITLE_MAX).contains(&length(trimmed)) {
            return Err(Stop::install(home, "err_title_size", &[]));
        }
        store::change(db, || rename(db, project, chat, trimmed)).defer()?;
    }
    if want_pin || want_unpin {
        check_name(home, project, "err_project")?;
        check_name(home, chat, "err_chat")?;
        store::change(db, || pin(db, project, chat, want_pin)).defer()?;
    }
    if let Some(path) = &export {
        if path.exists() {
            return Err(Stop::refuse(texts, "cli_chat_err_exists", &[("path", &path.to_string_lossy())]));
        }
        check_name(home, project, "err_project")?;
        check_name(home, chat, "err_chat")?;
        let exported = text(&session, home, project, chat).defer()?;
        let mut file = OpenOptions::new().write(true).create_new(true).open(path).defer()?;
        file.write_all(exported.as_bytes()).defer()?;
        let detail = texts.with("cli_chat_exported", &[("path", &path.to_string_lossy())]);
        head.extend(theme.row(&theme.icon(Icon::Local), "", &detail, &plain(Tone::Cyan)));
    }
    let made = if let Some(task) = branch {
        if is_invalid_name(project) || is_invalid_name(chat) {
            return Err(Stop::install(home, "err_project_session", &[]));
        }
        if !task.starts_with("T-") || length(task) > 40 {
            return Err(Stop::install(home, "err_task", &[]));
        }
        let history = turns(db, project, chat).defer()?;
        if !history.iter().any(|turn| turn.row[0].text() == task) {
            return Err(Stop::install(home, "err_not_a_turn", &[("task", task), ("project", project), ("session", chat)]));
        }
        Some(store::change(db, || split(db, project, chat, task, given.has("include"))).defer()?)
    } else {
        None
    };

    let (summary, tone) = if let Some(made) = made {
        let fields = [("project", project), ("session", &made.name), ("title", &made.title), ("source", chat)];
        (texts.count_with("cli_chat_branched", made.turns, &fields), Tone::Cyan)
    } else {
        let (title, is_pinned) = about(db, project, chat).defer()?;
        let pinned = if is_pinned { texts.get("cli_chat_pinned_suffix") } else { "" };
        let title = title.unwrap_or_else(|| chat.to_owned());
        let fields = [("project", project), ("session", chat), ("title", &title), ("pinned", pinned)];
        (texts.with("cli_chat_summary", &fields), Tone::Cream)
    };
    Ok([head, theme.summary(&summary, tone)].concat().join("\n"))
}

pub struct Branch {
    pub name: String,
    pub title: String,
    pub turns: i64,
}

/// Go on from a turn in another chat, with that turn or only with the ones before it. The first chat stays as it is.
pub fn split(db: &Db, project: &str, chat: &str, task: &str, with_it: bool) -> Result<Branch, Error> {
    static NUMBERS: LazyLock<[Regex; 2]> =
        LazyLock::new(|| [r"(-r\d+)+$", r"( · rama \d+)+$"].map(|end| Regex::new(end).expect("the patterns are checked by the tests")));
    let turns = turns(db, project, chat).ok_or_else(|| Error::new("no turns"))?;
    let at = turns.iter().position(|turn| turn.row[0].text() == task).ok_or_else(|| Error::new("not a turn"))?;
    let kept = &turns[..at + usize::from(with_it)];
    let until = kept.last().map_or(Cell::Real(0.0), |turn| turn.row[5].clone());

    let sql = format!("SELECT {SESSION} FROM tasks WHERE {PROJECT}=? UNION SELECT session FROM session_fork WHERE project=?");
    let used = db.query(&sql, &[project.into(), project.into()])?;
    let whole = NUMBERS[0].replace(chat, "");
    let base = first(&whole, 50);
    let number = (2..).find(|n| !used.iter().any(|row| row[0].text() == format!("{base}-r{n}"))).unwrap_or(2);
    let name = format!("{base}-r{number}");
    let title = about(db, project, chat)?.0.unwrap_or_else(|| chat.to_owned());
    let title = format!("{} · rama {number}", first(&NUMBERS[1].replace(&title, ""), 64));
    if length(&title) > TITLE_MAX {
        return Err(Error::new("too long a title"));
    }

    let sql = "INSERT INTO session_fork (project, session, parent, upto, from_task, include, created_at) VALUES (?,?,?,?,?,?,?)";
    let cells = [project.into(), name.as_str().into(), chat.into(), until, task.into(), Cell::Int(with_it.into()), Cell::Real(now())];
    db.query(sql, &cells)?;
    let told = json!({"project": project, "session": name, "parent": chat, "include": with_it, "heredados": kept.len()});
    store::tell(db, "chat.rama", Some(task), None, told)?;
    rename(db, project, &name, &title)?;
    Ok(Branch { name, title, turns: kept.len() as i64 })
}
