//! The commands that the window runs: this same program, with the data folder of the window. What a command does not do
//! by itself, it hands over to the engine.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::json;

use super::http::Response;
use super::worker::without_window;
use crate::clock::now;
use crate::config;
use crate::db::{Cell, Db};
use crate::engine;
use crate::messages::Texts;
use crate::send::quota::wait_for;
use crate::text::{first, is_blank, is_space, lines};

const PATIENCE: Duration = Duration::from_secs(30);
const OUTPUT_MAX: usize = 30_000;
const LOG_MAX: u64 = 262_144;
const LOG_KEPT: usize = 65_536;
/// The auditor failed after the question was answered, and the answer is there.
const AUDIT_FAILED: i32 = 3;

static ACTIVE_LAUNCHES: AtomicUsize = AtomicUsize::new(0);

/// Tracks one background command spawned by `launch` until the child exits.
struct ActiveLaunch;

impl ActiveLaunch {
    fn enter() -> Self {
        ACTIVE_LAUNCHES.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for ActiveLaunch {
    fn drop(&mut self) {
        ACTIVE_LAUNCHES.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Whether the Rust server currently has any launched background commands still running.
pub fn has_running() -> bool {
    ACTIVE_LAUNCHES.load(Ordering::Acquire) > 0
}

fn command(home: &Path, args: &[String]) -> Option<Command> {
    let mut command = Command::new(std::env::current_exe().ok()?);
    command.args(args).env("CHORASTRA_HOME", home).current_dir(engine::package_root()?).stdin(Stdio::null());
    without_window(&mut command);
    Some(command)
}

/// Run a short command, and answer with what it says.
pub fn run(home: &Path, args: &[String]) -> Option<Response> {
    Some(match run_for(home, args, PATIENCE)? {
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
    let (log, start_at) = log(home).map_err(|error| error.to_string())?;
    let since = now() - 1.0;
    let stderr = log.try_clone().map_err(|error| error.to_string())?;
    let child = command.stdout(Stdio::null()).stderr(stderr).spawn().map_err(|error| error.to_string())?;
    let active = ActiveLaunch::enter();
    let is_question = args.first().is_some_and(|name| name == "ask");
    match ended(child, active, is_question.then(|| Db::open(&config::database(home), 1000).ok()).flatten(), since) {
        None | Some(0) => Ok(()),
        Some(AUDIT_FAILED) if recorded_failure => Ok(()),
        Some(code) => {
            let said = written(log, start_at);
            let last = lines(&said).into_iter().rfind(|line| !is_blank(line) && !line.starts_with("warning"));
            let coded = || texts.with("err_command_code", &[("code", &code.to_string())]);
            Err(first(&last.map_or_else(coded, str::to_owned), 500).to_owned())
        }
    }
}

/// Start a command that goes on after the answer. One that is refused ends at once, and its reason goes to the window.
pub fn launch(home: &Path, args: &[String]) -> Option<Response> {
    command(home, args)?;
    let is_audited = args.iter().take_while(|arg| *arg != "--").any(|arg| arg == "--auditor");
    Some(match start(home, args, is_audited) {
        Ok(()) => Response::json(202, &json!({"started": true})),
        Err(error) => Response::error(400, &error),
    })
}

/// What the commands complain about is kept in a file, that is cut when it grows too much.
fn log(home: &Path) -> io::Result<(File, u64)> {
    let path = home.join("ui-ask.log");
    if std::fs::metadata(&path).is_ok_and(|log| log.len() > LOG_MAX) {
        // A running command can have it open. It will be cut the next time.
        let _ = std::fs::read(&path).and_then(|text| std::fs::write(&path, &text[text.len().saturating_sub(LOG_KEPT)..]));
    }
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let log = options.open(path)?;
    let start = log.metadata()?.len();
    Ok((log, start))
}

fn written(mut log: File, start: u64) -> String {
    let mut text = Vec::new();
    // Without its reason, the code of the command is told.
    let _ = log.seek(SeekFrom::Start(start)).and_then(|_| log.read_to_end(&mut text));
    String::from_utf8_lossy(&text).into_owned()
}

/// The code of a command that ends soon. A question that is already recorded will not be refused.
fn ended(mut child: Child, active: ActiveLaunch, questions: Option<Db>, since: f64) -> Option<i32> {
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
            Err(_) => return None,
        }
    }
    // Somebody has to wait for it, or it would stay in the list of the system when it ends.
    std::thread::spawn(move || {
        let _active = active;
        let _ = child.wait();
    });
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_launch_tracks_running_count() {
        let before = ACTIVE_LAUNCHES.load(Ordering::Acquire);
        {
            let _guard = ActiveLaunch::enter();
            assert!(has_running());
            assert_eq!(ACTIVE_LAUNCHES.load(Ordering::Acquire), before + 1);
        }
        assert_eq!(ACTIVE_LAUNCHES.load(Ordering::Acquire), before);
    }
}
