//! `chorastra changes`, `apply`, `undo` and `discard`: what an agent did in its copy, and what becomes of it.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Map, Value, json};

use super::ask::Notes;
use super::given::{Given, Known};
use super::print;
use crate::agent::deal::{self, Mark};
use crate::brief::{self, Forgetting};
use crate::chats::is_name;
use crate::clock::now;
use crate::db::{Db, Error};
use crate::json::{is_set, pretty};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_str};
use crate::permissions;
use crate::review::apply::{Applied, Plan, Selection, is_safe, plan_checked, write_all};
use crate::review::clash;
use crate::review::copy::Work;
use crate::review::diff::{File, Status, shown};
use crate::review::scope::{Blocked, blocked, normalize_checked};
use crate::review::undo::{Action, Undo, Undone, last};
use crate::send::files::{Rules, real};
use crate::send::store::add_all_to_meta;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::is_space;

/// The text was only a preview, and nothing was done.
const PREVIEW: u8 = 3;

/// The names of a command that repeats options, and the task.
#[derive(Default)]
struct Args<'a> {
    task: Option<&'a str>,
    json: bool,
    yes: bool,
    join: bool,
    files: Vec<&'a str>,
    hunks: Vec<&'a str>,
    allowed: Vec<&'a str>,
    denied: Vec<&'a str>,
}

impl<'a> Args<'a> {
    fn parse(args: &[&'a str], places: std::ops::RangeInclusive<usize>, known: &[Known]) -> Option<Self> {
        let given = Given::parse(args, places, known)?;
        Some(Args {
            task: given.places.first().copied(),
            json: given.has("json"),
            yes: given.has("yes"),
            join: given.has("join"),
            files: given.all("file").collect(),
            hunks: given.all("hunk").collect(),
            allowed: given.all("allow").collect(),
            denied: given.all("deny").collect(),
        })
    }
}

/// How the lines without a name look.
pub fn plain(tone: Tone) -> Row {
    Row { name_width: 0, name_tone: Tone::Cream, detail_tone: tone }
}

fn end_code(text: &str, code: u8) -> u8 {
    if print(text) == ExitCode::SUCCESS { code } else { 1 }
}

fn end(text: &str, code: u8) -> ExitCode {
    ExitCode::from(end_code(text, code))
}

/// Something was written and the rest could not be finished.
pub fn broken(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("Chorastra: {error}");
    ExitCode::from(1)
}

fn broken_code(error: impl std::fmt::Display) -> u8 {
    eprintln!("Chorastra: {error}");
    1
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
    scope_checked(home, project, own, (allowed, denied)).ok()
}

/// Checked version of `scope` matching `agent._effective_scope` and `workcopy.normalize_patterns`.
pub fn scope_checked(home: &Path, project: &str, own: Option<&Value>, (allowed, denied): (&[&str], &[&str])) -> Answer<Scope> {
    fn list<'a>(from: Option<&'a Value>, name: &str) -> Option<Vec<&'a str>> {
        let list = from.and_then(|from| from.get(name)).filter(|list| is_set(Some(list)));
        list.map_or(Some(Vec::new()), |list| list.as_array()?.iter().map(Value::as_str).collect())
    }
    let project = permissions::check_project(home, project)?;
    let rules = permissions::read_checked(home)?;
    let rules = rules.get(project).filter(|rules| rules.is_object());
    let own = own.filter(|own| own.is_object());
    let allowed = [allowed.to_vec(), list(own, "allow").or_unexpected()?, list(rules, "allow_paths").or_unexpected()?]
        .into_iter()
        .find(|list| !list.is_empty());
    let denied = [list(rules, "deny_paths").or_unexpected()?, list(own, "deny").or_unexpected()?, denied.to_vec()].concat();
    Ok((normalize_checked(home, allowed.unwrap_or_default())?, normalize_checked(home, denied)?))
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

/// The checks of a deal, and how each one ended once the work was looked at.
pub fn deal_rows(deal: &Value, texts: &Texts, theme: &Theme) -> Vec<String> {
    let checks: Vec<&Value> = deal["checks"].as_array().into_iter().flatten().collect();
    let is_judged = deal::is_judged(deal);
    let mut out = vec![theme.section(texts.get("deal_title"))];
    for (check, n) in checks.iter().zip(1..) {
        let says = format!("{n}. {}", check["says"].as_str().unwrap_or_default());
        let (icon, tone) = match Mark::of(check) {
            _ if !is_judged => (theme.icon(Icon::Local), Tone::Cream),
            Mark::Kept => (theme.icon_in(Icon::Local, Tone::Ok), Tone::Ok),
            Mark::Broken => (theme.icon(Icon::Error), Tone::Error),
            Mark::Doubted => (theme.icon(Icon::Warn), Tone::Warn),
        };
        out.extend(theme.row(&icon, "", &says, &plain(tone)));
        if let Some(why) = check["doubt"].as_str() {
            out.extend(theme.wrap(&texts.with("deal_doubt", &[("why", why)]), 4, Tone::Muted));
        }
    }
    let left_out = deal["left_out"].as_i64().unwrap_or(0);
    if left_out > 0 {
        out.extend(theme.wrap(&texts.count("deal_left_out", left_out), 4, Tone::Muted));
    }
    if is_judged {
        let [kept, ..] = deal::count(deal).map(|count| count.to_string());
        out.extend(theme.wrap(&texts.with("deal_outcome", &[("kept", &kept), ("total", &checks.len().to_string())]), 4, Tone::Cream));
    }
    out
}

pub fn changes(args: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let args = Args::parse(args, 1..=1, &[("--json", "json", false)]).or_unexpected()?;
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let work = Work::of_checked(&session.db, home, &rules, session.texts, args.task.or_unexpected()?, true)?;
    let files = work.changes_checked(session.texts)?;
    if args.json {
        return Ok(print(&pretty(&files.iter().map(File::json).collect())));
    }
    let (texts, theme) = (session.texts, Theme::for_stdout(plain));
    let (allowed, denied) = scope_checked(home, work.project().or_unexpected()?, work.meta.get("scope"), (&args.allowed, &args.denied))?;
    let mut out = vec![theme.header(texts.get("cli_changes_title"), &work.task), String::new()];
    let out_of_reach = blocked(files.iter().map(|file| file.path.as_str()), &allowed, &denied);
    if !out_of_reach.is_empty() {
        out.extend(warnings(&out_of_reach, texts, &theme));
        out.push(String::new());
    }
    if let Some(judged) = work.meta.get("deal").filter(|deal| deal::is_judged(deal)) {
        out.extend(deal_rows(judged, texts, &theme));
        out.push(String::new());
    }
    out.extend(show(&files, texts, &theme));
    out.extend(around(&session, home, &rules, &work, &files, &theme));
    Ok(print(&out.join("\n")))
}

/// What other works do with the same files, and what changed in the folder since this one began.
pub fn around(session: &Session, home: &Path, rules: &Rules, work: &Work, files: &[File], theme: &Theme) -> Vec<String> {
    let texts = session.texts;
    let is_undone = is_set(work.meta.get("undone").and_then(|undone| undone.get("undone")));
    if is_set(work.meta.get("applied")) && !is_undone {
        return Vec::new();
    }
    let mut said: Vec<(String, bool)> =
        clash::find(&session.db, home, rules, work, files).iter().flat_map(|one| clash::told(&one.json(), texts)).collect();
    let moved = clash::moved(rules, work, files);
    for (joins, key) in [(false, "moved_same"), (true, "moved_joins_cli")] {
        let names: Vec<&str> = moved.iter().filter(|one| one.joins == joins).map(|one| one.path.as_str()).collect();
        if !names.is_empty() {
            said.push((texts.with(key, &[("files", &names.join(", "))]), !joins));
        }
    }
    let line = |(said, is_bad): (String, bool)| {
        let (icon, tone) = if is_bad { (Icon::Warn, Tone::Warn) } else { (Icon::Local, Tone::Cream) };
        theme.wrap(&format!("{} {said}", theme.icon(icon)), 2, tone)
    };
    let out: Vec<String> = said.into_iter().flat_map(line).collect();
    if out.is_empty() { out } else { [vec![String::new()], out].concat() }
}

/// What the request names, or everything that changed, matching `agent_cli._parse_selection`.
fn selection_checked(home: &Path, args: &Args, files: &[File]) -> Answer<Selection> {
    if args.files.is_empty() && args.hunks.is_empty() {
        return Ok(files.iter().map(|file| (file.path.clone(), None)).collect());
    }
    let mut out = Selection::new();
    for file in &args.files {
        if !out.iter().any(|(path, _)| path == file) {
            out.push(((*file).to_owned(), None));
        }
    }
    for hunk in &args.hunks {
        let Some((file, id_str)) = hunk.rsplit_once(':') else {
            let shown = py_repr_str(hunk);
            return Err(Stop::install(home, "err_hunk_format", &[("value", &shown)]));
        };
        let Ok(id) = id_str.trim_matches(is_space).parse::<i64>() else {
            let shown = py_repr_str(hunk);
            return Err(Stop::install(home, "err_hunk_id", &[("value", &shown)]));
        };
        match out.iter_mut().find(|(path, _)| path == file) {
            Some((_, Some(ids))) => ids.push(id),
            Some(_) => {}
            None => out.push((file.to_owned(), Some(vec![id]))),
        }
    }
    Ok(out)
}

pub fn apply(args: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    apply_code(args, home, is_plain).map(ExitCode::from)
}

/// The same with its code as a number.
pub fn apply_code(args: &[&str], home: &Path, is_plain: bool) -> Answer<u8> {
    let known = [
        ("--yes", "yes", false),
        ("--si", "yes", false),
        ("--file", "file", true),
        ("--archivo", "file", true),
        ("--hunk", "hunk", true),
        ("--bloque", "hunk", true),
        ("--allow-path", "allow", true),
        ("--deny-path", "deny", true),
        ("--join", "join", false),
    ];
    let args = Args::parse(args, 1..=1, &known).or_unexpected()?;
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let work = Work::of_checked(&session.db, home, &rules, session.texts, args.task.or_unexpected()?, true)?;
    let files = work.changes_checked(session.texts)?;
    let selection = selection_checked(home, &args, &files)?;
    let (allowed, denied) = scope_checked(home, work.project().or_unexpected()?, work.meta.get("scope"), (&args.allowed, &args.denied))?;
    let out_of_reach = blocked(selection.iter().map(|(path, _)| path.as_str()), &allowed, &denied);
    let is_blocked = |path: &str| out_of_reach.iter().any(|one| one.path == path);
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(texts.get("cli_apply_title"), &work.task), String::new()];
    if !args.yes {
        out.extend(match tested(&work.meta) {
            Some(record) => tests(record, texts, &theme).or_unexpected()?,
            None => vec![theme.nothing(texts.get("cli_verify_none"))],
        });
        if !out_of_reach.is_empty() {
            out.push(String::new());
            out.extend(warnings(&out_of_reach, texts, &theme));
        }
        out.push(String::new());
        if selection.is_empty() {
            out.push(theme.nothing(texts.get("cli_apply_no_changes")));
            return Ok(end_code(&out.join("\n"), PREVIEW));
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
        out.extend(around(&session, home, &rules, &work, &files, &theme));
        if selection.iter().any(|(path, _)| !is_blocked(path)) {
            out.push(String::new());
            out.extend(theme.summary(&texts.with("cli_apply_confirm_hint", &[("task", &work.task)]), Tone::Cream));
        }
        return Ok(end_code(&out.join("\n"), PREVIEW));
    }
    let allowed: Selection = selection.iter().filter(|(path, _)| !is_blocked(path)).cloned().collect();
    if !allowed.is_empty() && !is_safe(&work.task) {
        return Err(Stop::install(home, "undo_err_bad_checkpoint", &[]));
    }
    let plan = plan_checked(home, &work, &rules, &files, &allowed, args.join)?;
    let own = real(home).or_unexpected()?;
    // From here on things are written: what fails is told together with what was done.
    let applied = match carry_out(&session.db, &own, &work, plan, &out_of_reach, (texts, "cli")) {
        Ok(applied) => applied,
        Err(error) => return Ok(broken_code(error)),
    };
    let fields = [("plus", applied.plus.to_string()), ("minus", applied.minus.to_string())];
    let fields = [("plus", fields[0].1.as_str()), ("minus", &fields[1].1)];
    out.extend(theme.summary(&texts.count_with("cli_apply_done", applied.files.len() as i64, &fields), Tone::Cyan));
    if applied.checkpoint.is_some() {
        out.extend(theme.wrap(&texts.with("cli_apply_checkpoint_saved", &[("task", &work.task)]), 2, Tone::Muted));
    }
    let said = applied.conflicts.iter().map(|(path, reason)| texts.with("cli_apply_conflict", &[("path", path), ("reason", reason)]));
    Ok(with_conflicts_code(&out.join("\n"), &said.collect::<Vec<_>>(), is_plain))
}

/// Write what was chosen in the folder of the user, and record it with the place where it was decided.
pub fn carry_out(
    db: &Db,
    home: &Path,
    work: &Work,
    plan: Plan,
    out_of_reach: &[Blocked],
    (texts, place): (&Texts, &str),
) -> Result<Applied, Box<dyn std::error::Error>> {
    let mut applied = write_all(plan, work, home, texts)?;
    applied.leave_out(out_of_reach.iter().map(|one| (one.path.clone(), why(one, texts))).collect());
    if !applied.files.is_empty() {
        add_all_to_meta(db, &work.task, "agent.applied", json!({"applied": applied.json(), "undone": null}))?;
        approve(db, &work.task, "aplicar", place, json!({"archivos": applied.files}))?;
        brief::tell(db, home, &work.task);
    }
    Ok(applied)
}

/// The answer, and below, in the errors, what could not be done.
fn with_conflicts_code(text: &str, conflicts: &[String], plain: bool) -> u8 {
    let code = end_code(text, u8::from(!conflicts.is_empty()));
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    conflicts.iter().for_each(|conflict| notes.add(conflict, Tone::Error));
    notes.say();
    code
}

/// Record what the user decided, with some details.
pub fn approve(db: &Db, task: &str, action: &str, place: &str, details: Value) -> Result<(), Error> {
    let mut approval = object(json!({"accion": action, "via": place, "ts": now()}));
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

pub fn undo(args: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    undo_code(args, home, is_plain).map(ExitCode::from)
}

/// The same with its code as a number.
pub fn undo_code(args: &[&str], home: &Path, is_plain: bool) -> Answer<u8> {
    let known = [("--yes", "yes", false), ("--si", "yes", false), ("--json", "json", false)];
    let args = Args::parse(args, 0..=1, &known).or_unexpected()?;
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let task = match args.task.filter(|t| !t.is_empty()) {
        Some(task) => task.to_owned(),
        None => last(&session.db).ok_or_else(|| Stop::refuse(session.texts, "cli_undo_none", &[]))?,
    };
    let work = Work::of_checked(&session.db, home, &rules, session.texts, &task, true)?;
    let undo = Undo::read_checked(&work, home, &rules, session.texts)?;
    let (texts, theme) = (session.texts, Theme::for_stdout(is_plain));
    let mut out = vec![theme.header(texts.get("cli_undo_title"), &task), String::new()];
    let left = |path: &str, why| texts.with("undo_conflict_item", &[("path", path), ("reason", reason(why, texts))]);
    if !args.yes {
        if args.json {
            return Ok(end_code(&pretty(&undo.json(&work)), PREVIEW));
        }
        if undo.items.is_empty() {
            out.push(theme.nothing(texts.get("undo_nothing")));
            return Ok(end_code(&out.join("\n"), PREVIEW));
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
        return Ok(end_code(&out.join("\n"), PREVIEW));
    }
    let undone = match take_back(&session.db, home, &work, undo, "cli").or_unexpected()? {
        Ok(undone) => undone,
        Err(error) => return Ok(broken_code(error)),
    };
    if args.json {
        return Ok(end_code(&pretty(&undone.json()), u8::from(!undone.conflicts.is_empty())));
    }
    out.extend(theme.summary(&texts.count("cli_undo_done", undone.reverted.len() as i64), Tone::Cyan));
    let said: Vec<String> = undone.conflicts.iter().map(|(path, why)| left(path, why)).collect();
    Ok(with_conflicts_code(&out.join("\n"), &said, is_plain))
}

/// Return the files of the user to what they were, and record it with the place where it was decided.
pub fn take_back(db: &Db, home: &Path, work: &Work, undo: Undo, place: &str) -> Option<Result<Undone, Box<dyn std::error::Error>>> {
    let forgetting = |project| Forgetting::of(db, home, project, &work.task, &work.objective, &work.meta).map(Some);
    let brief = own_project(work).map_or(Some(None), forgetting)?;
    // From here on things are written: what fails is told together with what was done.
    let write = || {
        let undone = undo.write_all()?;
        add_all_to_meta(db, &work.task, "agent.undone", json!({"undone": undone.json()}))?;
        approve(db, &work.task, "deshacer", place, json!({"archivos": undone.reverted}))?;
        if let Some(brief) = brief.filter(|_| undone.conflicts.is_empty() || !undone.reverted.is_empty()) {
            brief.save(db)?;
        }
        Ok(undone)
    };
    Some(write())
}

/// Delete the copy of an agent, and record it with the place where it was decided.
pub fn throw_away(db: &Db, work: &Work, place: &str) -> Result<(), Box<dyn std::error::Error>> {
    work.discard()?;
    add_all_to_meta(db, &work.task, "agent.discarded", json!({"discarded": true}))?;
    Ok(approve(db, &work.task, "descartar", place, json!({}))?)
}

pub fn discard(args: &[&str], home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let args = Args::parse(args, 1..=1, &[("--yes", "yes", false), ("--si", "yes", false)]).or_unexpected()?;
    let (session, rules) = (Session::open_checked(home)?, Rules::read_checked(home)?);
    let work = Work::of_checked(&session.db, home, &rules, session.texts, args.task.or_unexpected()?, true)?;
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
        return Ok(end(&out.join("\n"), PREVIEW));
    }
    if let Err(error) = throw_away(&session.db, &work, "cli") {
        return Ok(broken(error));
    }
    out.extend(theme.summary(&texts.with("cli_discard_done", &task), Tone::Cyan));
    Ok(print(&out.join("\n")))
}
