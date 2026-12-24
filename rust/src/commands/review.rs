//! `chorastra changes`, `apply`, `undo` and `discard`: what an agent did in its copy, and what becomes of it.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Map, Value, json};

use super::ask::Notes;
use super::{count, print, value};
use crate::brief::{Change, update_later};
use crate::chats::{PROJECT, is_name};
use crate::clock::now;
use crate::db::{Db, Error};
use crate::json::{is_set, pretty};
use crate::messages::Texts;
use crate::permissions;
use crate::review::apply::{Selection, is_safe, plan, write_all};
use crate::review::copy::Work;
use crate::review::diff::{File, Status, shown};
use crate::review::scope::{Blocked, blocked, normalize};
use crate::review::undo::{Action, Undo, last};
use crate::send::files::{Rules, real};
use crate::send::store::add_all_to_meta;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};

/// The text was only a preview, and nothing was done.
const PREVIEW: u8 = 3;

/// The names of a command that repeats options, and the task.
#[derive(Default)]
struct Args<'a> {
    task: Option<&'a str>,
    json: bool,
    yes: bool,
    files: Vec<&'a str>,
    hunks: Vec<&'a str>,
    allowed: Vec<&'a str>,
    denied: Vec<&'a str>,
}

impl<'a> Args<'a> {
    fn parse(args: &[&'a str], known: &[&str]) -> Option<Self> {
        let mut out = Args::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if !arg.starts_with('-') {
                if out.task.replace(value(arg)?).is_some() {
                    return None;
                }
                continue;
            }
            match *known.iter().find(|name| *name == arg)? {
                "--json" => out.json = true,
                "--yes" => out.yes = true,
                name => {
                    let list = match name {
                        "--file" => &mut out.files,
                        "--hunk" => &mut out.hunks,
                        "--allow-path" => &mut out.allowed,
                        _ => &mut out.denied,
                    };
                    list.push(value(args.next()?)?);
                }
            }
        }
        Some(out)
    }
}

/// How the lines without a name look.
pub fn plain(tone: Tone) -> Row {
    Row { name_width: 0, name_tone: Tone::Cream, detail_tone: tone }
}

fn end(text: &str, code: u8) -> ExitCode {
    let printed = print(text);
    if printed == ExitCode::SUCCESS { ExitCode::from(code) } else { printed }
}

/// Something was written and the rest could not be finished: there is no way back to the engine.
pub fn broken(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("Chorastra: {error}");
    ExitCode::from(1)
}

fn status_name(texts: &'static Texts, status: Status) -> &'static str {
    texts.get(match status {
        Status::Added => "cli_diff_status_added",
        Status::Deleted => "cli_diff_status_deleted",
        Status::Modified => "cli_diff_status_modified",
    })
}

/// The list of files and then what changed in each one.
pub fn show(files: &[File], texts: &'static Texts, theme: &Theme) -> Vec<String> {
    if files.is_empty() {
        return vec![theme.style(texts.get("workcopy_no_changes"), Tone::Muted)];
    }
    let mut out = vec![theme.section(texts.get("cli_changes_files_section"))];
    for file in files {
        let status = status_name(texts, file.status);
        let tags = [
            if file.status == Status::Modified { String::new() } else { format!(" ({status})") },
            if file.is_link { texts.get("workcopy_symlink_tag").to_owned() } else { String::new() },
            if file.is_binary { texts.get("workcopy_binary_tag").to_owned() } else { String::new() },
        ];
        let icon = if file.status == Status::Deleted || file.is_link { Icon::Warn } else { Icon::Local };
        let counts = format!("+{} {}{}", file.count(b'+'), theme.safe("−"), file.count(b'-'));
        let look = Row { name_width: 10, name_tone: Tone::Cyan, detail_tone: Tone::Cream };
        out.extend(theme.row(&theme.icon(icon), &counts, &format!("{}{}", file.path, tags.concat()), &look));
    }
    let total = |sign| files.iter().map(|file| file.count(sign)).sum::<usize>().to_string();
    let fields = [("plus", total(b'+')), ("minus", total(b'-'))];
    let total = texts.count_with("workcopy_total", files.len() as i64, &[("plus", &fields[0].1), ("minus", &fields[1].1)]);
    out.push(String::new());
    out.extend(theme.summary(&total, Tone::BrassBright));
    for file in files {
        out.extend([String::new(), theme.section(&format!("{} ({})", file.path, status_name(texts, file.status)))]);
        if file.is_binary {
            out.extend(theme.wrap(texts.get("workcopy_binary_file").trim(), 4, Tone::Muted));
            continue;
        }
        for hunk in &file.hunks {
            let lines = hunk.lines.iter().map(|(sign, text)| (*sign, shown(text)));
            out.extend(theme.diff_hunk(hunk.id, &hunk.header, (hunk.old_start, hunk.new_start), lines));
        }
    }
    out
}

/// The patterns that allow files, and the ones that keep them out of reach.
pub type Scope = (Vec<String>, Vec<String>);

/// The patterns of the project, of the task and of this request. The ones that allow are taken from the closest place.
pub fn scope(home: &Path, project: &str, own: Option<&Value>, (allowed, denied): (&[&str], &[&str])) -> Option<Scope> {
    fn list<'a>(from: Option<&'a Value>, name: &str) -> Option<Vec<&'a str>> {
        let list = from.and_then(|from| from.get(name)).filter(|list| is_set(Some(list)));
        list.map_or(Some(Vec::new()), |list| list.as_array()?.iter().map(Value::as_str).collect())
    }
    let rules = permissions::read(home)?;
    let rules = rules.get(permissions::name(project)?).filter(|rules| rules.is_object());
    let own = own.filter(|own| own.is_object());
    let allowed = [allowed.to_vec(), list(own, "allow")?, list(rules, "allow_paths")?].into_iter().find(|list| !list.is_empty());
    let denied = [list(rules, "deny_paths")?, list(own, "deny")?, denied.to_vec()].concat();
    Some((normalize(allowed.unwrap_or_default())?, normalize(denied)?))
}

fn why(blocked: &Blocked, texts: &Texts) -> String {
    let key = if blocked.is_denied { "scope_blocked_denied" } else { "scope_blocked_outside" };
    texts.with(key, &[("path", &blocked.path), ("pattern", &blocked.pattern)])
}

pub fn warnings(out_of_reach: &[Blocked], texts: &Texts, theme: &Theme) -> Vec<String> {
    let mut out = vec![theme.section(&texts.count("cli_scope_warning_header", out_of_reach.len() as i64))];
    out.extend(out_of_reach.iter().flat_map(|one| theme.row(&theme.icon(Icon::Error), "", &why(one, texts), &plain(Tone::Error))));
    out
}

/// The record of the tests of the project in the copy.
pub fn tested(meta: &Map<String, Value>) -> Option<&Value> {
    meta.get("pruebas").filter(|tests| is_set(Some(tests)))?.get("copia").filter(|tests| !tests.is_null())
}

/// Whether they passed.
pub fn tests(tests: &Value, texts: &Texts, theme: &Theme) -> Option<Vec<String>> {
    let words = tests.get("argv").filter(|words| is_set(Some(words)));
    let words: Vec<&str> = words.map_or(Some(Vec::new()), |words| words.as_array()?.iter().map(Value::as_str).collect())?;
    let number = |name: &str, other: &str| match tests.get(name) {
        None => Some(other.to_owned()),
        Some(Value::Null) => Some("None".to_owned()),
        Some(Value::Number(n)) => Some(n.as_i64().map_or_else(|| crate::json::float(n.as_f64().unwrap_or_default()), |n| n.to_string())),
        _ => None,
    };
    let (code, seconds) = (number("rc", "None")?, number("duracion", "0")?);
    let fields = [("duration", seconds.as_str()), ("command", &words.join(" ")), ("rc", &code)];
    Some(if code == "0" {
        theme.row(&theme.icon_in(Icon::Local, Tone::Ok), "", &texts.with("cli_verify_passed", &fields), &plain(Tone::Ok))
    } else {
        theme.row(&theme.icon(Icon::Error), "", &texts.with("cli_verify_failed", &fields), &plain(Tone::Error))
    })
}

pub fn changes(args: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    let args = Args::parse(args, &["--json"])?;
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let work = Work::of(&session.db, home, &rules, args.task?)?;
    let files = work.changes()?;
    if args.json {
        return Some(print(&pretty(&files.iter().map(File::json).collect())));
    }
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let (allowed, denied) = scope(home, work.project()?, work.meta.get("scope"), (&args.allowed, &args.denied))?;
    let mut out = vec![theme.header(texts.get("cli_changes_title"), &work.task), String::new()];
    let out_of_reach = blocked(files.iter().map(|file| file.path.as_str()), &allowed, &denied);
    if !out_of_reach.is_empty() {
        out.extend(warnings(&out_of_reach, texts, &theme));
        out.push(String::new());
    }
    out.extend(show(&files, texts, &theme));
    Some(print(&out.join("\n")))
}

/// What the request names, or everything that changed.
fn selection(args: &Args, files: &[File]) -> Option<Selection> {
    if args.files.is_empty() && args.hunks.is_empty() {
        return Some(files.iter().map(|file| (file.path.clone(), None)).collect());
    }
    let mut out = Selection::new();
    for file in &args.files {
        if !out.iter().any(|(path, _)| path == file) {
            out.push(((*file).to_owned(), None));
        }
    }
    for hunk in &args.hunks {
        let (file, id) = hunk.rsplit_once(':').filter(|(file, id)| !file.is_empty() && !id.is_empty())?;
        let id = count(id)?;
        match out.iter_mut().find(|(path, _)| path == file) {
            Some((_, Some(ids))) => ids.push(id),
            Some(_) => {}
            None => out.push((file.to_owned(), Some(vec![id]))),
        }
    }
    Some(out)
}

pub fn apply(args: &[&str], home: &Path, is_plain: bool) -> Option<ExitCode> {
    let args = Args::parse(args, &["--yes", "--file", "--hunk", "--allow-path", "--deny-path"])?;
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let work = Work::of(&session.db, home, &rules, args.task?)?;
    let files = work.changes()?;
    let selection = selection(&args, &files)?;
    let (allowed, denied) = scope(home, work.project()?, work.meta.get("scope"), (&args.allowed, &args.denied))?;
    let out_of_reach = blocked(selection.iter().map(|(path, _)| path.as_str()), &allowed, &denied);
    let is_blocked = |path: &str| out_of_reach.iter().any(|one| one.path == path);
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(texts.get("cli_apply_title"), &work.task), String::new()];
    if !args.yes {
        out.extend(match tested(&work.meta) {
            Some(record) => tests(record, texts, &theme)?,
            None => vec![theme.nothing(texts.get("cli_verify_none"))],
        });
        if !out_of_reach.is_empty() {
            out.push(String::new());
            out.extend(warnings(&out_of_reach, texts, &theme));
        }
        out.push(String::new());
        if selection.is_empty() {
            out.push(theme.nothing(texts.get("cli_apply_no_changes")));
            return Some(end(&out.join("\n"), PREVIEW));
        }
        out.push(theme.section(texts.get("cli_apply_preview_header")));
        for (path, blocks) in &selection {
            let what = blocks.as_ref().map_or_else(
                || texts.get("cli_apply_full_file").to_owned(),
                |ids| texts.with("cli_apply_blocks", &[("blocks", &format!("{ids:?}"))]),
            );
            let (icon, tone) = if is_blocked(path) { (Icon::Error, Tone::Error) } else { (Icon::Local, Tone::Cream) };
            out.extend(theme.row(&theme.icon(icon), "", &format!("{path}: {what}"), &plain(tone)));
        }
        if selection.iter().any(|(path, _)| !is_blocked(path)) {
            out.push(String::new());
            out.extend(theme.summary(&texts.with("cli_apply_confirm_hint", &[("task", &work.task)]), Tone::Cream));
        }
        return Some(end(&out.join("\n"), PREVIEW));
    }
    if !is_safe(&work.task) || work.is_of_a_plan(&session.db)? {
        return None;
    }
    let allowed: Selection = selection.iter().filter(|(path, _)| !is_blocked(path)).cloned().collect();
    let plan = plan(&work, &rules, &files, &allowed)?;
    let own = real(home)?;
    // From here on things are written, so the engine cannot start again.
    let mut applied = match write_all(plan, &work, &own, texts) {
        Ok(applied) => applied,
        Err(error) => return Some(broken(error)),
    };
    applied.leave_out(out_of_reach.iter().map(|one| (one.path.clone(), why(one, texts))).collect());
    if !applied.files.is_empty() {
        let saved = add_all_to_meta(&session.db, &work.task, "agent.applied", json!({"applied": applied.json(), "undone": null}))
            .and_then(|()| approve(&session.db, &work.task, "aplicar", json!({"archivos": applied.files})));
        if let Err(error) = saved {
            return Some(broken(error));
        }
        if is_news(&session.db, &work.task)
            && let Some(project) = own_project(&work)
        {
            update_later(&own, project);
        }
    }
    let fields = [("plus", applied.plus.to_string()), ("minus", applied.minus.to_string())];
    let fields = [("plus", fields[0].1.as_str()), ("minus", &fields[1].1)];
    out.extend(theme.summary(&texts.count_with("cli_apply_done", applied.files.len() as i64, &fields), Tone::Cyan));
    if applied.checkpoint.is_some() {
        out.extend(theme.wrap(&texts.with("cli_apply_checkpoint_saved", &[("task", &work.task)]), 2, Tone::Muted));
    }
    let said = applied.conflicts.iter().map(|(path, reason)| texts.with("cli_apply_conflict", &[("path", path), ("reason", reason)]));
    Some(with_conflicts(&out.join("\n"), &said.collect::<Vec<_>>(), is_plain))
}

/// The answer, and below, in the errors, what could not be done.
fn with_conflicts(text: &str, conflicts: &[String], plain: bool) -> ExitCode {
    let printed = end(text, u8::from(!conflicts.is_empty()));
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    conflicts.iter().for_each(|conflict| notes.add(conflict, Tone::Error));
    notes.say();
    printed
}

/// Record what the user decided, with some details.
pub fn approve(db: &Db, task: &str, action: &str, details: Value) -> Result<(), Error> {
    let mut approval = object(json!({"accion": action, "via": "cli", "ts": now()}));
    approval.extend(object(details));
    add_all_to_meta(db, task, &format!("approval.{action}"), json!({ "approval": approval }))
}

fn object(value: Value) -> Map<String, Value> {
    if let Value::Object(fields) = value { fields } else { Map::new() }
}

/// The project whose brief tells what this task did.
fn own_project(work: &Work) -> Option<&str> {
    work.project().filter(|name| is_name(name) && ["project", "proyecto"].iter().any(|key| is_set(work.meta.get(*key))))
}

/// Whether the brief has something new to tell: a real task, finished, applied and not rejected.
fn is_news(db: &Db, task: &str) -> bool {
    let sql = format!(
        "SELECT 1 FROM tasks WHERE id=? AND json_extract(meta,'$.ficha') IS NULL AND COALESCE(json_extract(meta,'$.automatic_audit'),0)=0
         AND EXISTS (SELECT 1 FROM attempts a WHERE a.task_id=tasks.id AND a.simulated=0) AND status='completed'
         AND COALESCE(json_extract(meta,'$.verdict'),'')<>'rechazada' AND COALESCE({PROJECT},json_extract(meta,'$.proyecto')) IS NOT NULL"
    );
    db.query(&sql, &[task.into()]).is_ok_and(|rows| !rows.is_empty())
}

fn reason(reason: &'static str, texts: &'static Texts) -> &'static str {
    texts.get(match reason {
        "modified_by_user" => "undo_reason_modified",
        "deleted_by_user" => "undo_reason_deleted",
        "recreated_by_user" => "undo_reason_recreated",
        "replaced_with_dir" => "undo_reason_dir",
        "missing_backup" => "undo_reason_missing_backup",
        "write_failed" => "conflict_write",
        _ => "undo_reason_already",
    })
}

pub fn undo(args: &[&str], home: &Path, is_plain: bool) -> Option<ExitCode> {
    let args = Args::parse(args, &["--yes", "--json"])?;
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let task = args.task.map_or_else(|| last(&session.db), |task| Some(task.to_owned()))?;
    let work = Work::of(&session.db, home, &rules, &task)?;
    let undo = Undo::read(&work, home, &rules)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(texts.get("cli_undo_title"), &task), String::new()];
    let left = |path: &str, why| texts.with("undo_conflict_item", &[("path", path), ("reason", reason(why, texts))]);
    if !args.yes {
        if args.json {
            return Some(end(&pretty(&undo.json(&work)), PREVIEW));
        }
        if undo.items.is_empty() {
            out.push(theme.nothing(texts.get("undo_nothing")));
            return Some(end(&out.join("\n"), PREVIEW));
        }
        out.push(theme.section(texts.get("cli_undo_preview_header")));
        for item in &undo.items {
            let (what, icon, tone) = match item.action {
                Action::Conflict => {
                    out.extend(theme.row(&theme.icon(Icon::Error), "", &left(&item.path, item.reason), &plain(Tone::Error)));
                    continue;
                }
                Action::Restore => ("undo_action_restore", Icon::Local, Tone::Cyan),
                Action::Recreate => ("undo_action_recreate", Icon::Local, Tone::Ok),
                Action::Delete => ("undo_action_delete", Icon::Warn, Tone::Warn),
                Action::Nothing => ("undo_action_noop", Icon::Off, Tone::Muted),
            };
            out.extend(theme.row(&theme.icon_in(icon, tone), "", &format!("{}: {}", item.path, texts.get(what)), &plain(tone)));
        }
        out.push(String::new());
        if undo.can_do_something() {
            out.extend(theme.summary(&texts.with("cli_undo_confirm_hint", &[("task", &task)]), Tone::Cream));
        } else {
            let (key, tone) = if undo.has_conflicts() { ("undo_only_conflicts", Tone::Warn) } else { ("undo_nothing", Tone::Muted) };
            out.extend(theme.wrap(texts.get(key), 2, tone));
        }
        return Some(end(&out.join("\n"), PREVIEW));
    }
    if work.is_of_a_plan(&session.db)? {
        return None;
    }
    let brief = own_project(&work).map_or(Some(None), |project| Change::without(home, project, &work.objective))?;
    // From here on things are written, so the engine cannot start again.
    let undone = match undo.write_all() {
        Ok(undone) => undone,
        Err(error) => return Some(broken(error)),
    };
    let saved = add_all_to_meta(&session.db, &task, "agent.undone", json!({"undone": undone.json()}))
        .and_then(|()| approve(&session.db, &task, "deshacer", json!({"archivos": undone.reverted})));
    if let Err(error) = saved {
        return Some(broken(error));
    }
    if (undone.conflicts.is_empty() || !undone.reverted.is_empty())
        && let Some(Err(error)) = brief.map(Change::save)
    {
        return Some(broken(error));
    }
    if args.json {
        return Some(end(&pretty(&undone.json()), u8::from(!undone.conflicts.is_empty())));
    }
    out.extend(theme.summary(&texts.count("cli_undo_done", undone.reverted.len() as i64), Tone::Cyan));
    let said: Vec<String> = undone.conflicts.iter().map(|(path, why)| left(path, why)).collect();
    Some(with_conflicts(&out.join("\n"), &said, is_plain))
}

pub fn discard(args: &[&str], home: &Path, is_plain: bool) -> Option<ExitCode> {
    let args = Args::parse(args, &["--yes"])?;
    let (session, rules) = (Session::open(home)?, Rules::read(home)?);
    let work = Work::of(&session.db, home, &rules, args.task?)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(texts.get("cli_discard_title"), &work.task), String::new()];
    let task = [("task", work.task.as_str())];
    if !args.yes {
        out.extend(theme.row(
            &theme.icon(Icon::Warn),
            "",
            &texts.with("cli_discard_preview", &[("work", &work.shown)]),
            &plain(Tone::Warn),
        ));
        out.push(String::new());
        out.extend(theme.summary(&texts.with("cli_discard_confirm_hint", &task), Tone::Cream));
        return Some(end(&out.join("\n"), PREVIEW));
    }
    if let Err(error) = work.discard() {
        return Some(broken(error));
    }
    let saved = add_all_to_meta(&session.db, &work.task, "agent.discarded", json!({"discarded": true}))
        .and_then(|()| approve(&session.db, &work.task, "descartar", json!({})));
    if let Err(error) = saved {
        return Some(broken(error));
    }
    out.extend(theme.summary(&texts.with("cli_discard_done", &task), Tone::Cyan));
    Some(print(&out.join("\n")))
}
