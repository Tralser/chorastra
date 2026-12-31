//! The commands that the window runs: this same program, with the data folder of the window.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use serde_json::json;

use super::http::Response;
use super::socket;
use crate::api::{ApiAnswer, ApiErr};
use crate::clock::now;
use crate::config;
use crate::db::{Cell, Db};
use crate::disk;
use crate::messages::Texts;
use crate::outcome::OrUnexpected;
use crate::place;
use crate::send::process::without_window;
use crate::send::quota::wait_for;
use crate::text::{first, is_blank, is_space, lines};

const PATIENCE: Duration = Duration::from_secs(30);
const OUTPUT_MAX: usize = 30_000;
const LOG_MAX: u64 = 262_144;
const LOG_KEPT: usize = 65_536;
const STALE_AGE: Duration = Duration::from_secs(86_400);
/// The auditor failed after the question was answered, and the answer is there.
const AUDIT_FAILED: i32 = 3;

static COMMON_LOG_LOCK: Mutex<()> = Mutex::new(());

fn command(home: &Path, args: &[String]) -> Option<Command> {
    let program = std::env::var_os("CHORASTRA_TEST_COMMAND").map(PathBuf::from).or_else(place::program)?;
    let mut command = Command::new(program);
    command.args(args).env("CHORASTRA_HOME", home).current_dir(place::work_dir(home)).stdin(Stdio::null());
    without_window(&mut command);
    Some(command)
}

/// Run a short command, and answer with what it says.
pub fn run(home: &Path, args: &[String]) -> ApiAnswer<Response> {
    Ok(match run_for(home, args, PATIENCE).or_unexpected()? {
        Some((code, said)) => Response::json(if code == 0 { 200 } else { 400 }, &json!({ "out": said })),
        None => slow(home),
    })
}

pub fn slow(home: &Path) -> Response {
    Response::error(504, Texts::of(config::language(home)).get("err_command_slow"))
}

/// The code of a command and the end of what it says. Nothing inside when it takes too long.
pub fn run_for(home: &Path, args: &[String], patience: Duration) -> Option<Option<(i32, String)>> {
    let Some(answer) = wait_for(command(home, args)?, patience, true) else { return Some(None) };
    let between = if answer.output.is_empty() || answer.errors.is_empty() { "" } else { "\n" };
    let said = [&answer.output, between, &answer.errors].concat();
    let said = said.trim_matches(is_space);
    let end = said.char_indices().rev().nth(OUTPUT_MAX - 1).map_or(said, |(at, _)| &said[at..]);
    Some(Some((answer.code.unwrap_or(1), end.to_owned())))
}

/// Start a command that outlives the request, returning an error text when it is refused right away.
pub fn start(home: &Path, args: &[String], recorded_failure: bool) -> Result<(), String> {
    let texts = Texts::of(config::language(home));
    let mut command = command(home, args).ok_or_else(|| texts.with("err_command_code", &[("code", "1")]))?;
    let (own_path, own_file) = create_own_log(home).map_err(|error| error.to_string())?;
    let since = now() - 1.0;
    let child = match command.stdout(Stdio::null()).stderr(Stdio::from(own_file)).spawn() {
        Ok(child) => child,
        Err(error) => {
            let _ = fs::remove_file(&own_path);
            return Err(error.to_string());
        }
    };
    drop(command);
    let is_question = args.first().is_some_and(|name| name == "ask");
    let db = is_question.then(|| Db::open(&config::database(home), 1000).ok()).flatten();
    match ended(child, home.to_path_buf(), own_path.clone(), db, since) {
        None => Ok(()),
        Some(0) => {
            collect_log(home, &own_path);
            Ok(())
        }
        Some(AUDIT_FAILED) if recorded_failure => {
            collect_log(home, &own_path);
            Ok(())
        }
        Some(code) => {
            let reason = read_reason(&own_path, code, texts);
            collect_log(home, &own_path);
            Err(reason)
        }
    }
}

/// Start a command that goes on after the answer. One that is refused ends at once, and its reason goes to the window.
pub fn launch(home: &Path, args: &[String]) -> ApiAnswer<Response> {
    let is_audited = args.iter().take_while(|arg| *arg != "--").any(|arg| arg == "--auditor");
    start(home, args, is_audited).map_err(|why| ApiErr::Http(400, why))?;
    Ok(Response::json(202, &json!({"started": true})))
}

/// Exact name pattern of a per-command stderr log file inside the data folder.
fn is_own_log_name(name: &str) -> bool {
    name.strip_prefix("ui-ask-")
        .and_then(|rest| rest.strip_suffix(".log"))
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Create a fresh, private stderr log file for a single command without reusing an existing one.
fn create_own_log(home: &Path) -> io::Result<(PathBuf, File)> {
    for _ in 0..32 {
        let mut bytes = [0u8; 8];
        socket::random(&mut bytes)?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = home.join(format!("ui-ask-{hex}.log"));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "could not create unique command log"))
}

/// Extract the refusal reason solely from the command's own stderr log.
fn read_reason(own: &Path, code: i32, texts: &Texts) -> String {
    let raw = fs::read(own).unwrap_or_default();
    let said = String::from_utf8_lossy(&raw);
    let last = last_error(&said, &texts.with("cli_agent_error", &[("error", "")]));
    let coded = || texts.with("err_command_code", &[("code", &code.to_string())]);
    first(&last.unwrap_or_else(coded), 500).to_owned()
}

/// The last thing that a command said. An error of an agent takes several lines, and all of them are needed.
fn last_error(said: &str, label: &str) -> Option<String> {
    let said: Vec<&str> = lines(said).into_iter().filter(|line| !is_blank(line) && !line.starts_with("warning")).collect();
    let last = said.last()?;
    let labelled = said.iter().rposition(|line| line.trim_start_matches(is_space).starts_with(label.trim_end_matches(is_space)));
    // A long reason goes on in lines that start under its first word.
    let long = || said.iter().rposition(|line| !line.starts_with("      ")).filter(|at| at + 1 < said.len());
    let whole = |at: usize| said[at..].iter().map(|line| line.trim_matches(is_space)).collect::<Vec<_>>().join(" ");
    Some(labelled.or_else(long).map_or_else(|| (*last).to_owned(), whole))
}

/// Trim `ui-ask.log` when over limit and append `data` in a single write.
fn append_common(home: &Path, data: &[u8]) -> io::Result<()> {
    let _guard = COMMON_LOG_LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    let path = home.join("ui-ask.log");
    if fs::metadata(&path).is_ok_and(|meta| meta.len() > LOG_MAX) {
        let _ = fs::read(&path).and_then(|text| fs::write(&path, &text[text.len().saturating_sub(LOG_KEPT)..]));
    }
    if data.is_empty() {
        return Ok(());
    }
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut common = options.open(&path)?;
    common.write_all(data)
}

/// Fold a finished command's own stderr log into `ui-ask.log`, removing it only if appending succeeded.
fn collect_log(home: &Path, own: &Path) {
    let Ok(data) = fs::read(own) else { return };
    if append_common(home, &data).is_ok() {
        let _ = disk::patiently(|| fs::remove_file(own));
    }
}

/// On server startup, fold leftover per-command logs older than one day into `ui-ask.log` and remove them.
/// Recent files, symlinks, directories, and differently named files are left untouched.
pub fn sweep_stale(home: &Path) {
    let Ok(entries) = fs::read_dir(home) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !is_own_log_name(name) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else { continue };
        if !meta.file_type().is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        if now.duration_since(modified).is_ok_and(|age| age > STALE_AGE) {
            collect_log(home, &path);
        }
    }
}

/// The code of a command that ends soon. A question that is already recorded will not be refused.
fn ended(mut child: Child, home: PathBuf, own_path: PathBuf, questions: Option<Db>, since: f64) -> Option<i32> {
    let process = [Cell::Int(child.id().into()), Cell::Real(since)];
    let is_recorded = |db: &Db| {
        let rows = db.query("SELECT 1 FROM attempts WHERE owner_pid=? AND started_at>?", &process);
        rows.is_ok_and(|rows| !rows.is_empty())
    };
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(50));
        match child.try_wait() {
            Ok(None) if questions.as_ref().is_some_and(is_recorded) => break,
            Ok(None) => {}
            Ok(Some(status)) => return Some(status.code().unwrap_or(1)),
            Err(_) => {
                collect_log(&home, &own_path);
                return None;
            }
        }
    }
    // Somebody has to wait for it, or it would stay in the list of the system when it ends.
    std::thread::spawn(move || {
        let _ = child.wait();
        collect_log(&home, &own_path);
    });
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_log_name_matches_only_exact_hex_pattern() {
        assert!(is_own_log_name("ui-ask-0123456789abcdef.log"));
        for other in [
            "ui-ask.log",
            "ui-ask-.log",
            "ui-ask-0123456789abcdef.log.bak",
            "ui-ask-0123456789ABCDEF.log",
            "ui-ask-short.log",
            "x-ui-ask-0123456789abcdef.log",
        ] {
            assert!(!is_own_log_name(other), "{other}");
        }
    }

    #[test]
    fn an_error_is_told_whole() {
        let said = "  a note\r\n  Error: nothing changed. Try\r\n  a larger model.\r\n\r\nwarning: x\n";
        assert_eq!(last_error(said, "Error: ").as_deref(), Some("Error: nothing changed. Try a larger model."));
        assert_eq!(last_error("one\ntwo\n", "Error: ").as_deref(), Some("two"));
        assert_eq!(last_error("\n", "Error: "), None);
        let long = "asking\n  ✗ rejected  No eligible provider: codex is a\n              paid provider\n              and it is off\n";
        assert_eq!(
            last_error(long, "Error: ").as_deref(),
            Some("✗ rejected  No eligible provider: codex is a paid provider and it is off")
        );
    }
}
