//! `chorastra delegate`: one function of a Python file for a small model. It gets the function and nothing else, its answer
//! goes into a separate tree of the repository, and the tests decide. Nothing reaches the files of the user.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use super::ask::{Conditions, Notes};
use super::ask_args::EFFORTS;
use super::review::broken;
use super::{count, print, show, value};
use crate::agent::tests::{Tests, python};
use crate::db::Error;
use crate::json::{float, object};
use crate::plans;
use crate::review::copy::target;
use crate::send::client::{Client, Content};
use crate::send::files::{Rules, git, has_secret, real};
use crate::send::guard::{Around, client_environment};
use crate::send::process;
use crate::send::route::{Route, Wish, route};
use crate::send::run::{self, Attempt, Task};
use crate::send::store::{self, Outcome};
use crate::server::worker::without_window;
use crate::session::Session;
use crate::term::{NAME_WIDTH, Row, Theme, Tone};
use crate::text::{is_blank, is_space, length, one_decimal};

/// The most that Git, an attempt and the tests take, in seconds.
const GIT: Duration = Duration::from_secs(600);
const ATTEMPT: Duration = Duration::from_secs(600);
const TESTS: u64 = 300;
/// These would run anything that the command says.
const SHELLS: [&str; 14] =
    ["cmd", "powershell", "pwsh", "bash", "sh", "zsh", "dash", "ksh", "fish", "wsl", "mshta", "rundll32", "cscript", "wscript"];
const RULE: &str = "Small editing task. Return ONLY the complete corrected function in a ```python block.\n\
    Keep its name and signature. Add no imports or other functions. No explanation.";
const NOT_ONE: &str = "The answer was not exactly one definition of the requested function.";
/// Only Python knows for sure where one of its functions ends and whether an answer is right.
const READER: &str = r#"
import ast, json, sys
name, kinds = sys.argv[1], (ast.FunctionDef, ast.AsyncFunctionDef)
try:
    tree = ast.parse(sys.stdin.buffer.read().decode())
except Exception as error:
    print(json.dumps({"error": f"SyntaxError: {error}"}))
else:
    found = next((node for node in ast.walk(tree) if isinstance(node, kinds) and node.name == name), None)
    lines = found and [min(node.lineno for node in [found, *found.decorator_list]), found.end_lineno]
    print(json.dumps({"lines": lines, "is_alone": len(tree.body) == 1 and tree.body[0] is found}))
"#;

#[derive(Default, Debug, PartialEq)]
pub struct DelegateArgs<'a> {
    repo: &'a str,
    file: &'a str,
    function: &'a str,
    instruction: &'a str,
    /// As it was given, and in words.
    command: &'a str,
    tests: Vec<String>,
    hint: Option<&'a str>,
    provider: Option<&'a str>,
    model: Option<&'a str>,
    base: Option<&'a str>,
    most: Option<i64>,
    data: Option<&'a str>,
    use_reserve: bool,
    effort: Option<&'a str>,
}

impl<'a> DelegateArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = DelegateArgs::default();
        let mut words = words.iter().copied();
        while let Some(word) = words.next() {
            if word == "--use-reserve" {
                args.use_reserve = true;
                continue;
            }
            let (name, given) = match word.split_once('=') {
                Some((name, value)) => (name, Some(value).filter(|value| !value.is_empty())?),
                None => (word, value(words.next()?)?),
            };
            if given.contains('\0') {
                return None;
            }
            match name {
                "--repo" => args.repo = given,
                "--file" => args.file = given,
                "--function" => args.function = given,
                "--instruction" => args.instruction = given,
                "--tests" => (args.command, args.tests) = (given, split(given)?),
                "--test-hint" => args.hint = Some(given),
                "-p" | "--provider" => args.provider = Some(given),
                "-m" | "--model" => args.model = Some(given),
                "--base" => args.base = Some(given),
                "--max-attempts" => args.most = Some(count(given).filter(|&most| most > 0)?),
                "--data" => args.data = Some(given),
                "--effort" => args.effort = Some(given).filter(|effort| EFFORTS.contains(effort)),
                _ => return None,
            }
            if name == "--effort" && args.effort.is_none() {
                return None;
            }
        }
        let needed = [args.repo, args.file, args.function, args.instruction];
        (!needed.contains(&"") && !args.tests.is_empty()).then_some(args)
    }
}

/// The words of a command, where quotes may keep some together. Nothing for what only the engine can read.
fn split(command: &str) -> Option<Vec<String>> {
    const SPACES: [char; 4] = [' ', '\t', '\r', '\n'];
    if cfg!(not(windows)) && command.contains('\\') {
        return None;
    }
    let (mut rest, mut out) = (command.trim_start_matches(SPACES), Vec::new());
    while let Some(first) = rest.chars().next() {
        let word;
        if matches!(first, '"' | '\'') {
            (word, rest) = rest[1..].split_once(first)?;
            if !rest.is_empty() && !rest.starts_with(SPACES) {
                return None;
            }
        } else {
            (word, rest) = rest.split_at(rest.find(SPACES).unwrap_or(rest.len()));
            if word.contains(['"', '\'']) {
                return None;
            }
        }
        out.push(word.to_owned());
        rest = rest.trim_start_matches(SPACES);
    }
    let name = Path::new(out.first()?).file_name()?.to_str()?.to_lowercase();
    let name = [".exe", ".cmd", ".bat", ".com"].iter().find_map(|end| name.strip_suffix(end)).unwrap_or(&name);
    (!SHELLS.contains(&name)).then_some(out)
}

/// What Python says about some code.
#[derive(Debug, PartialEq)]
struct Code {
    /// The first and last lines of the function, counted from one.
    lines: Option<(usize, usize)>,
    /// Whether there is nothing else.
    is_alone: bool,
    error: Option<String>,
}

fn read(python: &Path, function: &str, code: &str) -> Option<Code> {
    let mut command = Command::new(python);
    command.args(["-I", "-S", "-B", "-c", READER, function]).env_clear().envs(client_environment());
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    without_window(&mut command);
    let mut child = command.spawn().ok()?;
    let mut input = child.stdin.take()?;
    let code = code.to_owned();
    let writer = std::thread::spawn(move || input.write_all(code.as_bytes()));
    let answer = child.wait_with_output().ok()?;
    writer.join().ok()?.ok()?;
    let answer: Value = serde_json::from_slice(&answer.stdout).ok()?;
    let line = |at: usize| usize::try_from(answer["lines"][at].as_u64()?).ok();
    Some(Code { lines: line(0).zip(line(1)), is_alone: answer["is_alone"] == true, error: answer["error"].as_str().map(str::to_owned) })
}

/// The function that has to change, and the file around it.
struct Place {
    before: String,
    function: String,
    after: String,
    /// The one that the file has.
    line_end: &'static str,
}

impl Place {
    fn of(python: &Path, file: &Path, function: &str) -> Option<Self> {
        let raw = String::from_utf8(std::fs::read(file).ok()?).ok()?;
        let text = raw.replace("\r\n", "\n").replace('\r', "\n");
        let (first, last) = read(python, function, &text)?.lines?;
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        Some(Place {
            before: lines.get(..first - 1)?.concat(),
            function: lines.get(first - 1..last)?.concat(),
            after: lines[last..].concat(),
            line_end: if raw.contains("\r\n") { "\r\n" } else { "\n" },
        })
    }

    fn whole(&self) -> String {
        [self.before.as_str(), &self.function, &self.after].concat()
    }

    /// The file with another function in its place, as far to the right as the old one.
    fn with(&self, new: &str) -> String {
        let margin = &self.function[..self.function.len() - self.function.trim_start_matches(is_space).len()];
        let lines = new.split_inclusive('\n').map(|line| if is_blank(line) { line.to_owned() } else { format!("{margin}{line}") });
        format!("{}{}\n{}", self.before, lines.collect::<String>().trim_end_matches('\n'), self.after)
    }

    fn write(&self, file: &Path, text: &str) -> std::io::Result<()> {
        std::fs::write(file, text.replace('\n', self.line_end))
    }
}

/// A separate tree of the repository. It is deleted unless some task has it.
struct Tree {
    repo: PathBuf,
    place: PathBuf,
    is_kept: bool,
}

impl Drop for Tree {
    fn drop(&mut self) {
        if let Some(place) = self.place.to_str().filter(|_| !self.is_kept) {
            git(&self.repo, &["worktree", "remove", "--force", place], GIT);
        }
    }
}

fn done(folder: &Path, args: &[&str]) -> Option<String> {
    let answer = git(folder, args, GIT).filter(|answer| answer.code == Some(0))?;
    Some(answer.output.replace('\r', "\n").trim_matches(is_space).to_owned())
}

/// The last characters of a text.
fn last(text: &str, most: usize) -> &str {
    let start = length(text).saturating_sub(most);
    text.char_indices().nth(start).map_or("", |(at, _)| &text[at..])
}

/// Everything that is needed once the task is recorded.
struct Job<'a> {
    args: &'a DelegateArgs<'a>,
    session: &'a Session,
    home: &'a Path,
    client: Client,
    model: Option<String>,
    effort: Option<&'a str>,
    python: PathBuf,
    tests: Tests,
    hint: String,
    place: Place,
    tree: PathBuf,
    /// Inside the tree.
    file: PathBuf,
}

impl Job<'_> {
    fn message(&self, failure: &str) -> String {
        let args = self.args;
        let function = self.place.function.trim_end_matches('\n');
        let mut out = format!("{RULE}\nGoal: {}\nFile: {}\nCurrent function:\n```python\n{function}\n```", args.instruction, args.file);
        if !self.hint.is_empty() {
            out += &format!("\nTests that must pass (excerpt):\n```python\n{}\n```", self.hint);
        }
        if !failure.is_empty() {
            out += &format!("\nYour previous attempt failed with this test output (tail only):\n```\n{}\n```", last(failure, 1500));
        }
        out
    }

    /// Ask until the tests pass, always from the first version of the function. The state of the task and what to record.
    fn work(&self, task: &str) -> Result<(&'static str, Value), Error> {
        let (db, begun, mut failure) = (&self.session.db, Instant::now(), String::new());
        let problem = |error: std::io::Error| Error::new(error.to_string());
        for n in 1..=self.args.most.unwrap_or(2) {
            let prompt = self.message(&failure);
            let new = store::NewAttempt {
                provider: &self.client.provider.name,
                model: self.model.as_deref(),
                simulated: self.client.is_simulated(),
            };
            let attempt = store::add_attempt(db, task, &new, &prompt)?;
            match self.client.call(self.session, &Content { text: &prompt, images: &[] }, self.model.as_deref(), self.effort) {
                Some(call) => {
                    let one = Task { id: task, home: self.home, prompt: &prompt, patience: ATTEMPT, texts: self.session.texts };
                    run::all(&one, &[Attempt { id: &attempt, client: &self.client, call }]);
                }
                None => {
                    let why = self.session.texts.get("cli_agy_command_too_long").to_owned();
                    store::finish(db, task, &attempt, &Outcome::failed("admission", why))?;
                }
            }
            let rows = db.query("SELECT status, output FROM attempts WHERE id=?", &[attempt.as_str().into()])?;
            let row = rows.first().ok_or_else(|| Error::new("no attempt"))?;
            if row[0].text() != "succeeded" {
                return Ok(("failed", json!({"reason": format!("attempt {n}: {}", row[0].text()), "worktree": self.tree})));
            }
            let answer = code_in(row[1].text());
            let code = read(&self.python, self.args.function, answer).ok_or_else(|| Error::new("Python did not answer"))?;
            if !code.is_alone {
                failure = code.error.unwrap_or_else(|| NOT_ONE.to_owned());
                continue;
            }
            self.place.write(&self.file, &self.place.with(answer)).map_err(problem)?;
            let kept = run::folder(self.home, &attempt).join("tests.txt");
            let result = self.tests.run(&self.tree, &kept, self.session.texts);
            if result["rc"] == 0 {
                let diff = done(&self.tree, &["diff", "--no-ext-diff", "--no-color"]).ok_or_else(|| Error::new("git diff"))?;
                let seconds = one_decimal(begun.elapsed().as_secs_f64());
                let record = json!({"worktree": self.tree, "attempts": n, "diff": diff, "seconds": seconds, "integrated": false});
                return Ok(("completed", record));
            }
            failure = result["salida"].as_str().unwrap_or_default().to_owned();
            self.place.write(&self.file, &self.place.whole()).map_err(problem)?;
        }
        Ok(("needs_review", json!({"worktree": self.tree, "reason": "tests not passed", "last_error": last(&failure, 2000)})))
    }
}

/// The code of an answer: its first block, or all of it.
fn code_in(answer: &str) -> &str {
    static BLOCK: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)```(?:python)?[\s\x1c-\x1f]*\n(.*?)```").expect("the pattern is checked by the tests"));
    BLOCK.captures(answer).and_then(|found| found.get(1)).map_or(answer, |code| code.as_str()).trim_matches('\n')
}

pub fn delegate(args: &DelegateArgs, home: &Path, is_plain: bool) -> Option<ExitCode> {
    let session = Session::open(home)?;
    let texts = session.texts;
    let (around, rules) = (Around::look(&session.db)?, Rules::read(home)?);
    let known = plans::providers(&session, home)?;
    let data = args.data.unwrap_or("personal");
    let theme = Theme::for_stderr(is_plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let mut name = args.provider.unwrap_or("auto").to_owned();
    if name == "auto" {
        let wish = Wish { work: "delegate", data, prefer: "local", length: length(args.instruction), has_images: false };
        let Route { name: chosen, reasons } = route(&session, home, &known, &wish)?;
        notes.lines.push(texts.with("cli_routed", &[("reasons", &reasons.join("; "))]));
        name = chosen;
    }
    let client = if name.starts_with("fake") {
        Client::fake(&name)
    } else {
        Client::new(known.iter().find(|provider| provider.name == name)?.clone(), &session)?
    };
    let is_paid = client.provider.commercial;
    let usual = || session.settings.get("context_effort").map_or(Some("low"), Value::as_str);
    let effort = if args.effort.is_none() && is_paid { Some(usual().filter(|effort| EFFORTS.contains(effort))?) } else { args.effort };
    let (model, source) = client.choose_model(&session, "delegate", args.model, effort)?;

    let repo = real(Path::new(args.repo))?;
    let (path, inner) = target(&rules, &repo, args.file).filter(|(path, _)| !rules.is_private(path))?;
    let hint = match args.hint {
        Some(hint) => {
            let near = Path::new(args.repo).join(hint);
            let hint =
                real(&if near.exists() { near } else { hint.into() }).filter(|hint| rules.allows(hint) && !rules.is_private(hint))?;
            String::from_utf8(std::fs::read(hint).ok()?).ok()?.replace("\r\n", "\n").replace('\r', "\n")
        }
        None => String::new(),
    };
    let known_as = done(&repo, &["--literal-pathspecs", "ls-files", "-s", "--", &inner])?;
    let is_file = !known_as.is_empty() && !known_as.starts_with("120000") && !known_as.starts_with("160000");
    let head = done(&repo, &["rev-parse", "HEAD"])?;
    let is_clean = done(&repo, &["status", "--porcelain"])?.is_empty();
    if !is_file || !is_clean || !head.starts_with(args.base.unwrap_or_default()) {
        return None;
    }
    let tests = Tests::new(args.tests.clone(), TESTS).filter(|tests| tests.can_start(texts))?;
    let python = python()?;
    let place = Place::of(&python, &path, args.function)?;
    if is_paid && has_secret(&format!("{}\n{hint}", place.function)) {
        return None;
    }
    notes.lines.extend(Conditions::of_one(&session, home, around, data, args.use_reserve).check(&client, 1, 0)?);
    if is_paid {
        let shown = model.as_deref().unwrap_or(texts.get("cli_model_client_choice"));
        notes.lines.push(texts.with("cli_model_chosen", &[("provider", &name), ("model", shown), ("source", source)]));
    }
    let id = store::new_id('T').ok()?;
    let mut tree = Tree { repo: repo.clone(), place: real(home)?.join("worktrees").join(&id), is_kept: false };
    done(&repo, &["worktree", "add", "--detach", tree.place.to_str()?, &head])?;
    let (file, _) = target(&rules, &real(&tree.place)?, &inner)?;
    let job = Job { args, session: &session, home, client, model, effort, python, tests, hint, place, tree: tree.place.clone(), file };
    let content = job.message("");
    job.client.call(&session, &Content { text: &content, images: &[] }, job.model.as_deref(), effort)?;
    let meta = json!({"repo": repo, "base": head, "file": inner, "function": args.function, "tests": args.command, "provider": name});
    let objective = format!("{inner}:{} — {}", args.function, args.instruction);
    let task = store::NewTask { kind: "delegate", objective: &objective, parent: None, attempts: &[], prompt: "", meta: &meta };
    store::create_as(&session.db, &id, &task).ok()?;

    // From here on the task is recorded, so this program sees it through.
    tree.is_kept = true;
    process::prepare();
    notes.say();
    let ended = job.work(&id).and_then(|(state, record)| store::end(&session.db, &id, state, &record));
    if let Err(error) = ended {
        let _ = store::end(&session.db, &id, "failed", &json!({"reason": error.to_string(), "worktree": job.tree}));
        return Some(broken(error));
    }
    Some(report(&id, &session, &Theme::for_stdout(is_plain)).unwrap_or_else(|| broken(&id)))
}

fn report(task: &str, session: &Session, theme: &Theme) -> Option<ExitCode> {
    let row = session.db.query("SELECT status, meta FROM tasks WHERE id=?", &[task.into()]).ok()?.pop()?;
    let meta = object(&row[1])?;
    let text = |name: &str| meta.get(name).and_then(Value::as_str).filter(|text| !text.is_empty());
    let (state, dot) = (row[0].text(), format!(" {} ", theme.separator()));
    let title = format!("{}{dot}{task}", session.texts.get("cli_delegate_title"));
    let mut out = vec![theme.header(&title, &session.status(state)), String::new()];
    out.extend(theme.pair_at(10, "worktree", text("worktree")?, Tone::Muted));
    let sql = "SELECT provider, status, duration_s, usage FROM attempts WHERE task_id=? ORDER BY rowid";
    for attempt in session.db.query(sql, &[task.into()]).ok()? {
        let (icon, tone) = theme.status(attempt[1].text());
        let mut about = vec![session.status(attempt[1].text())];
        about.extend(attempt[2].number().map(|seconds| format!("{}s", float(seconds))));
        about.extend(Some(show::used(attempt[3].text(), session, &dot)?).filter(|used| !used.is_empty()));
        let look = Row { name_width: NAME_WIDTH, name_tone: Tone::Cream, detail_tone: tone };
        out.extend(theme.row(&icon, attempt[0].text(), &about.join(&dot), &look));
    }
    if let Some(diff) = text("diff") {
        out.extend([String::new(), diff.to_owned()]);
    } else if let Some(error) = text("last_error") {
        out.push(String::new());
        out.extend(theme.wrap(last(error, 800), 2, Tone::Error));
    }
    let printed = print(&out.join("\n"));
    Some(if state == "completed" { printed } else { ExitCode::from(3) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_split_in_words() {
        assert_eq!(split(" python -m  unittest 'a b' \"\"\t-q").unwrap(), ["python", "-m", "unittest", "a b", "", "-q"]);
        for wrong in ["", " ", "python 'a", "python a'b'", "python 'a'b", "bash -c x", "tools/CMD.exe /c x"] {
            assert_eq!(split(wrong), None, "{wrong}");
        }
        assert_eq!(split("a\\b c"), cfg!(windows).then(|| vec!["a\\b".to_owned(), "c".to_owned()]));
    }

    #[test]
    fn the_code_is_the_first_block() {
        assert_eq!(code_in("Yes:\n```python\n\ndef a():\n    pass\n```\n```\nb\n```"), "def a():\n    pass");
        assert_eq!(code_in("\ndef a(): pass\n"), "def a(): pass");
        assert_eq!(code_in("```js\nx\n```"), "```js\nx\n```");
    }

    #[test]
    fn a_function_keeps_its_margin_and_its_neighbours() {
        let place = Place {
            before: "class A:\n".into(),
            function: "    def a(self):\n        pass\n".into(),
            after: "\nx = 1\n".into(),
            line_end: "\n",
        };
        assert_eq!(place.with("def a(self):\n\n    return 1\n\n"), "class A:\n    def a(self):\n\n        return 1\n\nx = 1\n");
        assert_eq!((last("añb", 2), last("a", 9), last("", 2)), ("ñb", "a", ""));
    }
}
