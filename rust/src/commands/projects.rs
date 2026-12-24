//! `chorastra project` and `chorastra chat`: what a project tells its models, and the name and the branches of a chat.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::json;

use super::given::Given;
use super::review::{broken, plain};
use super::{print, settings::usual};
use crate::chats::{PROJECT, SESSION, is_name, turns};
use crate::clock::now;
use crate::db::{Cell, Db, Error};
use crate::disk;
use crate::send::files::{Rules, has_secret, real};
use crate::send::project::{folder, knowledge_folder, read};
use crate::send::{hash, store};
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{first, is_space, length};

const INSTRUCTIONS_MAX: usize = 20_000;
const FILE_MAX: u64 = 512 * 1024;
const KINDS: [&str; 13] = ["md", "txt", "py", "json", "csv", "toml", "yaml", "yml", "html", "js", "ts", "css", "sql"];
const TITLE_MAX: usize = 80;

/// A file that the project will know.
struct Source {
    path: PathBuf,
    name: String,
    content: Vec<u8>,
}

impl Source {
    /// Nothing for a file that is not a small text, or that should not leave its place.
    fn read(named: &str, rules: &Rules) -> Option<Self> {
        let given = Path::new(named);
        let path = real(given)?;
        let name = given.file_name()?.to_str().filter(|name| !name.contains(':'))?;
        let kind = given.extension()?.to_str()?.to_lowercase();
        let about = path.metadata().ok()?;
        let sound = rules.allows(given) && rules.allows(&path) && !rules.is_private(&path) && KINDS.contains(&kind.as_str());
        if !sound || !about.is_file() || about.len() > FILE_MAX {
            return None;
        }
        let content = std::fs::read(&path).ok()?;
        let text = std::str::from_utf8(&content).ok()?;
        (!text.contains('\0') && !has_secret(text)).then(|| Source { name: name.to_owned(), path: given.to_owned(), content })
    }

    /// Save it with its name, or with a number when another file has it.
    fn keep(&self, folder: &Path) -> io::Result<String> {
        let stem = self.path.file_stem().unwrap_or_default().to_string_lossy();
        let end = self.path.extension().unwrap_or_default().to_string_lossy();
        let mut name = self.name.clone();
        let mut number = 1;
        loop {
            let path = folder.join(&name);
            if !path.exists() {
                disk::replace(&path, &self.content)?;
                return Ok(name);
            }
            if path.is_file() && std::fs::read(&path)? == self.content {
                return Ok(name);
            }
            number += 1;
            name = format!("{stem}-{number}.{end}");
        }
    }
}

pub fn project(words: &[&str], home: &Path, is_plain: bool) -> Option<ExitCode> {
    let known = [
        ("--instructions", "instructions", true),
        ("--instrucciones", "instructions", true),
        ("--add", "add", true),
        ("--agregar", "add", true),
        ("--remove", "remove", true),
        ("--quitar", "remove", true),
    ];
    let given = Given::parse(words, 1..=1, &known)?;
    let project = Some(given.places[0]).filter(|project| is_name(project))?;
    let session = Session::open(home)?;
    let place = folder(home, project);
    let files = knowledge_folder(home, project)?;
    let instructions = place.join("instrucciones.md");

    // Everything is checked before the first change, because afterwards the engine cannot start again.
    let new = match given.one("instructions") {
        Some(path) => Some(read(Path::new(path))?.filter(|text| length(text) <= INSTRUCTIONS_MAX)?),
        None => None,
    };
    let mut kept = read(&instructions)?.unwrap_or_default();
    let rules = Rules::read(home)?;
    let sources = given.all("add").map(|named| Source::read(named, &rules)).collect::<Option<Vec<_>>>()?;
    let gone: Vec<&str> = given.all("remove").collect();
    let is_simple =
        |name: &&str| !name.contains(['/', '\\', ':']) && !name.contains("..") && *name != "." && !files.join(name).is_symlink();
    if !gone.iter().all(is_simple) {
        return None;
    }
    list(&files).ok()?;

    let theme = Theme::for_stdout(is_plain);
    let texts = session.texts;
    let mut out = vec![theme.header(texts.get("cli_project_title"), project), String::new()];
    let change = || -> io::Result<()> {
        if let Some(new) = new {
            if !new.is_empty() {
                disk::replace(&instructions, new.as_bytes())?;
            } else if instructions.is_file() {
                std::fs::remove_file(&instructions)?;
            }
            kept = new;
        }
        for source in &sources {
            let (name, bytes) = (source.keep(&files)?, source.content.len().to_string());
            let text = texts.with("cli_proj_knowledge_added", &[("name", &name), ("bytes", &bytes)]);
            out.extend(theme.row(&theme.icon(Icon::Local), "", &text, &plain(Tone::Cyan)));
        }
        for name in gone {
            let path = files.join(name);
            let (icon, key, detail_tone) = if path.is_file() {
                std::fs::remove_file(&path)?;
                (Icon::Local, "cli_proj_removed", Tone::Cyan)
            } else {
                (Icon::Warn, "cli_proj_not_found", Tone::Warn)
            };
            out.extend(theme.row(&theme.icon(icon), name, texts.get(key), &Row { name_width: 14, name_tone: Tone::Cream, detail_tone }));
        }
        Ok(())
    };
    if let Err(error) = change() {
        return Some(broken(error));
    }
    out.extend(theme.pair(texts.get("cli_project_label_instructions"), &length(&kept).to_string(), Tone::Cream));
    out.extend(theme.pair(texts.get("cli_project_label_folder"), &usual(&place).to_string_lossy(), Tone::Muted));
    out.extend([String::new(), theme.section(texts.get("cli_project_knowledge_section"))]);
    let files = match list(&files) {
        Ok(files) => files,
        Err(error) => return Some(broken(error)),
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
    Some(print(&out.join("\n")))
}

/// The files that a project knows, by name.
fn list(folder: &Path) -> io::Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten() {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|_| io::ErrorKind::InvalidData)?;
        if entry.file_type()?.is_file() && !name.starts_with('.') {
            out.push((name, std::fs::read(entry.path())?));
        }
    }
    out.sort();
    Ok(out)
}

pub fn chat(words: &[&str], session: &Session, theme: &Theme) -> Option<String> {
    let known = [
        ("--title", "title", true),
        ("--titulo", "title", true),
        ("--pin", "pin", false),
        ("--fijar", "pin", false),
        ("--unpin", "unpin", false),
        ("--desfijar", "unpin", false),
        ("--branch", "branch", true),
        ("--rama", "branch", true),
        ("--include", "include", false),
        ("--incluir", "include", false),
    ];
    let given = Given::parse(words, 2..=2, &known)?;
    let (project, chat) = (given.places[0], given.places[1]);
    let title = given.one("title").map(|title| title.trim_matches(is_space));
    let branch = given.one("branch");
    if ![project, chat].into_iter().all(is_name)
        || title.is_some_and(|title| !(1..=TITLE_MAX).contains(&length(title)))
        || given.has("pin") && given.has("unpin")
        || branch.is_some_and(|task| !task.starts_with("T-") || length(task) > 40)
    {
        return None;
    }
    let (db, texts) = (&session.db, session.texts);
    if !db.columns("session_meta").iter().any(|name| name == "estado") {
        return None;
    }
    // Both are done, or neither: with a turn that is not in the chat the engine starts again.
    let made = store::change(db, || {
        if let Some(title) = title {
            rename(db, project, chat, title)?;
        }
        if given.has("pin") || given.has("unpin") {
            let sql = "INSERT INTO session_meta (project, session, title, pinned, updated_at) VALUES (?, ?, NULL, ?, ?) \
                       ON CONFLICT(project, session) DO UPDATE SET pinned = excluded.pinned, updated_at = excluded.updated_at";
            db.query(sql, &[project.into(), chat.into(), Cell::Int(given.has("pin").into()), Cell::Real(now())])?;
        }
        branch.map(|task| split(db, project, chat, task, given.has("include"))).transpose()
    });
    let made = made.ok()?;
    let head = vec![theme.header(texts.get("cli_chat_title"), &format!("{project}/{chat}")), String::new()];
    let (text, tone) = if let Some(made) = made {
        let fields = [("project", project), ("session", &made.name), ("title", &made.title), ("source", chat)];
        (texts.count_with("cli_chat_branched", made.turns, &fields), Tone::Cyan)
    } else {
        let (title, is_pinned) = about(db, project, chat).ok()?;
        let pinned = if is_pinned { texts.get("cli_chat_pinned_suffix") } else { "" };
        let title = title.unwrap_or_else(|| chat.to_owned());
        let fields = [("project", project), ("session", chat), ("title", &title), ("pinned", pinned)];
        (texts.with("cli_chat_summary", &fields), Tone::Cream)
    };
    Some([head, theme.summary(&text, tone)].concat().join("\n"))
}

/// The title that a chat was given, and whether it is pinned.
fn about(db: &Db, project: &str, chat: &str) -> Result<(Option<String>, bool), Error> {
    let rows = db.query("SELECT title, pinned FROM session_meta WHERE project=? AND session=?", &[project.into(), chat.into()])?;
    let title = rows.first().map(|row| row[0].text().to_owned()).filter(|title| !title.is_empty());
    Ok((title, rows.first().is_some_and(|row| row[1].int() != 0)))
}

fn rename(db: &Db, project: &str, chat: &str, title: &str) -> Result<(), Error> {
    let sql = "INSERT INTO session_meta (project, session, title, pinned, updated_at) VALUES (?, ?, ?, 0, ?) \
               ON CONFLICT(project, session) DO UPDATE SET title = excluded.title, updated_at = excluded.updated_at";
    db.query(sql, &[project.into(), chat.into(), title.into(), Cell::Real(now())]).map(drop)
}

struct Branch {
    name: String,
    title: String,
    turns: i64,
}

/// Go on from a turn in another chat, with that turn or only with the ones before it. The first chat stays as it is.
fn split(db: &Db, project: &str, chat: &str, task: &str, with_it: bool) -> Result<Branch, Error> {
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
