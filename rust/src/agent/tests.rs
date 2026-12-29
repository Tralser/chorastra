//! The tests that the user approved for a project, run on what an agent did. They cost no tokens.

use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::engine;
use crate::messages::Texts;
use crate::outcome::{Answer, Stop};
use crate::plans::program;
use crate::send::guard::client_environment;
use crate::send::process;
use crate::send::run::INTERRUPTED;
use crate::send::store::three_decimals;
use crate::text::{is_blank, length, lines};

/// How much of what they write is kept.
const KEPT_BYTES: u64 = 65_536;
const KEPT_LINES: usize = 60;

pub struct Tests {
    words: Vec<String>,
    seconds: u64,
}

impl Tests {
    /// The command of a project. Inside, nothing when it has none. Outside, when the engine has to say what is wrong.
    pub fn of(rules: &Map<String, Value>) -> Option<Option<Self>> {
        Self::of_checked(rules, Texts::of("en")).ok()
    }

    /// Checked version of `Tests::of` matching `project_tests.validate(argv, timeout)` order and messages.
    pub fn of_checked(rules: &Map<String, Value>, texts: &Texts) -> Answer<Option<Self>> {
        let words = match rules.get("pruebas") {
            None | Some(Value::Null) => None,
            Some(Value::Array(items)) => {
                let valid_len = (1..=64).contains(&items.len());
                let parsed: Option<Vec<String>> =
                    items.iter().map(|word| word.as_str().filter(|s| !s.contains('\0') && length(s) <= 2000).map(str::to_owned)).collect();
                match parsed.filter(|list| valid_len && !is_blank(&list[0])) {
                    Some(list) => Some(list),
                    None => return Err(Stop::refuse(texts, "err_tests_argv", &[])),
                }
            }
            Some(_) => return Err(Stop::refuse(texts, "err_tests_argv", &[])),
        };
        let seconds = match rules.get("pruebas_timeout_s") {
            None => 600,
            Some(Value::Number(n)) => match n.as_u64().filter(|s| (1..=3600).contains(s)) {
                Some(s) => s,
                None => return Err(Stop::refuse(texts, "err_tests_timeout", &[])),
            },
            Some(_) => return Err(Stop::refuse(texts, "err_tests_timeout", &[])),
        };
        let Some(words) = words else {
            return Ok(None);
        };
        let named = Path::new(&words[0]);
        if named.components().count() >= 2 && !(named.is_absolute() && named.is_file()) {
            return Err(Stop::Defer);
        }
        Ok(Some(Tests { words, seconds }))
    }

    /// The approved command joined with spaces for display.
    pub fn command(&self) -> String {
        self.words.join(" ")
    }

    /// Some words that name a program and what it gets, and the most that it may take.
    pub fn new(words: Vec<String>, seconds: u64) -> Option<Self> {
        if !(1..=64).contains(&words.len()) {
            return None;
        }
        let sound = words.iter().all(|word| !word.contains('\0') && length(word) <= 2000) && !is_blank(&words[0]);
        // The engine knows more ways to name a program with its folder.
        let named = Path::new(&words[0]);
        let sound = sound && (named.components().count() < 2 || named.is_absolute() && named.is_file());
        (sound && (1..=3600).contains(&seconds)).then_some(Tests { words, seconds })
    }

    /// Whether the program that they name is here.
    pub fn can_start(&self, texts: &'static Texts) -> bool {
        self.program(texts).is_ok()
    }

    /// Run them in a folder. `kept` is a file for what they write, which is deleted at the end.
    pub fn run(&self, folder: &Path, kept: &Path, texts: &'static Texts) -> Value {
        let started = Instant::now();
        let (code, note) = match self.launch(folder, kept, texts) {
            Ok(code) => (code, code.is_none().then(|| texts.with("err_tests_time", &[("seconds", &self.seconds.to_string())]))),
            Err(why) => (None, Some(why)),
        };
        let seconds = three_decimals(started.elapsed().as_secs_f64());
        let written = tail(kept).unwrap_or_default();
        let _ = std::fs::remove_file(kept);
        let mut said = lines(&written);
        said.extend(note.as_deref());
        json!({"argv": self.words, "rc": code, "duracion": seconds, "salida": said[said.len().saturating_sub(KEPT_LINES)..].join("\n")})
    }

    /// The same record for tests that could not even start.
    pub fn without_folder(&self, texts: &'static Texts) -> Value {
        json!({"argv": self.words, "rc": -1, "duracion": 0.0, "salida": texts.get("err_tests_folder")})
    }

    /// How they ended, or nothing when they had to be stopped.
    fn launch(&self, folder: &Path, kept: &Path, texts: &'static Texts) -> Result<Option<i64>, String> {
        let program = self.program(texts)?;
        let said = |error: io::Error| error.to_string();
        let output = std::fs::File::create(kept).map_err(said)?;
        let errors = output.try_clone().map_err(said)?;
        let mut command = Command::new(program);
        command.args(&self.words[1..]).current_dir(folder).env_clear().envs(client_environment());
        command.stdin(Stdio::null()).stdout(output).stderr(errors);
        let mut started = process::start(&mut command, false).map_err(said)?;
        if !started.resume() {
            started.end();
            return Err(texts.get("err_tests_start").to_owned());
        }
        let begun = Instant::now();
        loop {
            match started.child.try_wait().map_err(said)? {
                Some(status) => return Ok(Some(code(status))),
                None if begun.elapsed() < Duration::from_secs(self.seconds) && !INTERRUPTED.load(Ordering::Relaxed) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                None => {
                    started.end();
                    let _ = started.child.wait();
                    return Ok(None);
                }
            }
        }
    }

    fn program(&self, texts: &'static Texts) -> Result<PathBuf, String> {
        let name = self.words[0].as_str();
        if name.eq_ignore_ascii_case("python") {
            return python().ok_or_else(|| texts.with("cli_executable_missing", &[("name", name)]));
        }
        let named = Path::new(name);
        let found = if named.is_absolute() { Some(named.to_owned()) } else { program(name) };
        let path = found.ok_or_else(|| texts.with("cli_executable_missing", &[("name", name)]))?;
        let shown = path.to_string_lossy();
        if [".cmd", ".bat"].iter().any(|end| shown.to_lowercase().ends_with(end)) {
            return Err(texts.with("cli_executable_shim", &[("name", name), ("path", &shown)]));
        }
        Ok(path)
    }
}

/// The Python of the user, for the code of their projects: the one of the engine, unless it is the private copy of the installer.
pub fn python() -> Option<PathBuf> {
    let named = PathBuf::from(engine::python());
    let own = if named.is_absolute() { Some(named).filter(|path| path.is_file()) } else { program(&named.to_string_lossy()) };
    // Windows has an empty file with this name that only opens its store.
    let works = |path: &PathBuf| path.metadata().is_ok_and(|about| about.is_file() && about.len() > 0);
    let is_private = |path: &PathBuf| path.with_file_name("chorastra-runtime.txt").is_file();
    own.filter(|path| works(path) && !is_private(path)).or_else(|| {
        let folders = std::env::var_os("PATH")?;
        let names: &[&str] = if cfg!(windows) { &["python.exe"] } else { &["python3", "python"] };
        let all = std::env::split_paths(&folders).flat_map(|folder| names.iter().map(move |name| folder.join(name)));
        all.filter(|path| path.is_absolute()).find(|path| works(path) && !is_private(path))
    })
}

#[cfg(windows)]
fn code(status: std::process::ExitStatus) -> i64 {
    // A program that breaks ends with a large number, which must not look negative.
    status.code().map_or(-1, |code| i64::from(code as u32))
}

#[cfg(unix)]
fn code(status: std::process::ExitStatus) -> i64 {
    use std::os::unix::process::ExitStatusExt;
    status.code().or_else(|| status.signal().map(|signal| -signal)).unwrap_or(-1).into()
}

fn tail(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(KEPT_BYTES)))?;
    let mut raw = Vec::new();
    file.read_to_end(&mut raw)?;
    Ok(String::from_utf8_lossy(&raw).into_owned())
}

#[cfg(test)]
mod validation {
    use super::*;

    #[test]
    fn tests_of_validates_argv_and_timeout_even_when_unconfigured() {
        let map = |v: Value| v.as_object().cloned().unwrap();
        assert!(Tests::of(&map(json!({}))).unwrap().is_none());
        assert!(Tests::of(&map(json!({"pruebas": null, "pruebas_timeout_s": 30}))).unwrap().is_none());
        assert!(Tests::of(&map(json!({"pruebas": null, "pruebas_timeout_s": 0}))).is_none());
        assert!(Tests::of(&map(json!({"pruebas": null, "pruebas_timeout_s": 3601}))).is_none());
        assert!(Tests::of(&map(json!({"pruebas": null, "pruebas_timeout_s": true}))).is_none());
        assert!(Tests::of(&map(json!({"pruebas": []}))).is_none());
        assert!(Tests::of(&map(json!({"pruebas": "python"}))).is_none());
        let configured = Tests::of(&map(json!({"pruebas": ["python", "-c", "print(1)"], "pruebas_timeout_s": 45}))).unwrap().unwrap();
        assert_eq!(configured.command(), "python -c print(1)");
    }
}
