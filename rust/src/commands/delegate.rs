//! `chorastra delegate`: one function of a Python file for a small model. It gets the function and nothing else, its answer
//! goes into a separate tree of the repository, and the tests decide. Nothing reaches the files of the user.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use super::ask::Notes;
use super::ask_args::EFFORTS;
use super::review::broken;
use super::{print, show};
use crate::agent::tests::{Tests, python};
use crate::config;
use crate::db::Error;
use crate::json::{float, object};
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop};
use crate::plans;
use crate::review::copy::{resolve_best, target, target_checked};
use crate::send::checks;
use crate::send::client::{Client, Content, choose_model_for_provider, native};
use crate::send::files::{Rules, git, has_secret, real};
use crate::send::guard::{Around, client_environment};
use crate::send::process;
use crate::send::process::without_window;
use crate::send::route::{Route, Wish, route_checked};
use crate::send::run::{self, Attempt, Task};
use crate::send::store::{self};
use crate::send::web::Web;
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
    repo: Option<&'a str>,
    file: Option<&'a str>,
    function: Option<&'a str>,
    instruction: Option<&'a str>,
    /// Raw command string; parsed and validated inside `delegate_checked`.
    command: Option<&'a str>,
    hint: Option<&'a str>,
    provider: Option<&'a str>,
    model: Option<&'a str>,
    base: Option<&'a str>,
    most: Option<i64>,
    data: Option<&'a str>,
    use_reserve: bool,
    allow_self: bool,
    effort: Option<&'a str>,
}

impl<'a> DelegateArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let known = [
            ("--repo", "repo", true),
            ("--file", "file", true),
            ("--function", "function", true),
            ("--instruction", "instruction", true),
            ("--tests", "tests", true),
            ("--test-hint", "hint", true),
            ("-p", "provider", true),
            ("--provider", "provider", true),
            ("-m", "model", true),
            ("--model", "model", true),
            ("--base", "base", true),
            ("--max-attempts", "most", true),
            ("--data", "data", true),
            ("--effort", "effort", true),
            ("--use-reserve", "reserve", false),
            ("--allow-self", "allow_self", false),
        ];
        let given = super::given::Given::parse(words, 0..=0, &known)?;
        let most = match given.one("most") {
            Some(raw) => Some(crate::text::parse_py_amount(raw)?),
            None => None,
        };
        let args = DelegateArgs {
            repo: given.one("repo"),
            file: given.one("file"),
            function: given.one("function"),
            instruction: given.one("instruction"),
            command: given.one("tests"),
            hint: given.one("hint"),
            provider: given.one("provider"),
            model: given.one("model"),
            base: given.one("base"),
            most,
            data: given.one("data"),
            use_reserve: given.has("reserve"),
            allow_self: given.has("allow_self"),
            effort: given.one("effort"),
        };
        (args.repo.is_some() && args.file.is_some() && args.function.is_some() && args.instruction.is_some() && args.command.is_some())
            .then_some(args)
    }
}

/// Split a shell-like command string matching Python's `shlex.split(command, posix=posix)`.
fn shlex_split(command: &str, posix: bool) -> Result<Vec<String>, &'static str> {
    const SPACES: [char; 4] = [' ', '\t', '\r', '\n'];
    let mut out = Vec::new();
    let mut chars = command.chars().peekable();
    if !posix {
        while let Some(&ch) = chars.peek() {
            if SPACES.contains(&ch) {
                chars.next();
                continue;
            }
            if matches!(ch, '\'' | '"') {
                let quote = chars.next().unwrap();
                let mut token = String::from(quote);
                let mut closed = false;
                for c in chars.by_ref() {
                    token.push(c);
                    if c == quote {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return Err("No closing quotation");
                }
                out.push(token);
            } else {
                let mut token = String::new();
                while let Some(&c) = chars.peek() {
                    if SPACES.contains(&c) {
                        break;
                    }
                    token.push(c);
                    chars.next();
                }
                out.push(token);
            }
        }
        return Ok(out);
    }
    enum State {
        Unquoted,
        Single,
        Double,
    }
    while let Some(&ch) = chars.peek() {
        if SPACES.contains(&ch) {
            chars.next();
            continue;
        }
        let mut token = String::new();
        let mut state = State::Unquoted;
        loop {
            match state {
                State::Unquoted => match chars.peek().copied() {
                    None => break,
                    Some(c) if SPACES.contains(&c) => break,
                    Some('\'') => {
                        chars.next();
                        state = State::Single;
                    }
                    Some('"') => {
                        chars.next();
                        state = State::Double;
                    }
                    Some('\\') => {
                        chars.next();
                        let Some(escaped) = chars.next() else {
                            return Err("No escaped character");
                        };
                        token.push(escaped);
                    }
                    Some(c) => {
                        chars.next();
                        token.push(c);
                    }
                },
                State::Single => match chars.next() {
                    None => return Err("No closing quotation"),
                    Some('\'') => state = State::Unquoted,
                    Some(c) => token.push(c),
                },
                State::Double => match chars.next() {
                    None => return Err("No closing quotation"),
                    Some('"') => state = State::Unquoted,
                    Some('\\') => match chars.next() {
                        None => return Err("No escaped character"),
                        Some(c @ ('"' | '\\')) => token.push(c),
                        Some(c) => {
                            token.push('\\');
                            token.push(c);
                        }
                    },
                    Some(c) => token.push(c),
                },
            }
        }
        out.push(token);
    }
    Ok(out)
}

/// Split and validate `--tests` matching `delegate.parse_test_command` (`sec_delegate_test_cmd_invalid`).
pub(crate) fn parse_test_command_checked(home: &Path, command: &str) -> Answer<Vec<String>> {
    let invalid = |reason: &str| Err(Stop::install(home, "sec_delegate_test_cmd_invalid", &[("reason", reason)]));
    let install_texts = Texts::of(config::language(home));
    let raw_tokens = match shlex_split(command, cfg!(not(windows))) {
        Ok(tokens) => tokens,
        Err(reason) => return invalid(reason),
    };
    let out: Vec<String> = raw_tokens
        .into_iter()
        .map(|tok| {
            let bytes = tok.as_bytes();
            if bytes.len() >= 2 && bytes[0] == bytes[bytes.len() - 1] && matches!(bytes[0], b'\'' | b'"') {
                tok[1..tok.len() - 1].to_owned()
            } else {
                tok
            }
        })
        .collect();
    if out.is_empty() || out.len() > 64 || out.iter().any(|w| w.contains('\0') || length(w) > 2000) || is_blank(&out[0]) {
        return invalid(install_texts.get("err_tests_argv"));
    }
    let exe = &out[0];
    let stem = Path::new(exe).file_name().and_then(|n| n.to_str()).unwrap_or(exe).to_lowercase();
    let stem = [".exe", ".cmd", ".bat", ".com"].iter().find_map(|end| stem.strip_suffix(end)).unwrap_or(&stem);
    if SHELLS.contains(&stem) {
        return invalid(&format!("shell executable rejected: {exe}"));
    }
    if !exe.eq_ignore_ascii_case("python")
        && let Err(why) = native(exe, install_texts)
    {
        return invalid(&why);
    }
    Ok(out)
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
    fn of_checked(home: &Path, python: &Path, file: &Path, inner: &str, function: &str) -> Answer<Self> {
        let raw = String::from_utf8(std::fs::read(file).ok().or_unexpected()?).ok().or_unexpected()?;
        let text = raw.replace("\r\n", "\n").replace('\r', "\n");
        let code = read(python, function, &text).or_unexpected()?;
        if let Some(error) = code.error {
            return Err(Stop::Refuse(format!("{inner}: {error}")));
        }
        let Some((first, last)) = code.lines else {
            return Err(Stop::install(home, "err_delegate_function", &[("name", function)]));
        };
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        Ok(Place {
            before: lines.get(..first - 1).or_unexpected()?.concat(),
            function: lines.get(first - 1..last).or_unexpected()?.concat(),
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

fn git_checked(folder: &Path, args: &[&str]) -> Answer<String> {
    let answer = git(folder, args, GIT).or_unexpected()?;
    if answer.code != Some(0) {
        let detail = answer.errors.trim_matches(is_space);
        return Err(Stop::Refuse(format!("git {}: {detail}", args.join(" "))));
    }
    Ok(answer.output.replace('\r', "\n").trim_matches(is_space).to_owned())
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
    file_arg: &'a str,
    function: &'a str,
    instruction: &'a str,
    most: Option<i64>,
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
        let function = self.place.function.trim_end_matches('\n');
        let mut out = format!("{RULE}\nGoal: {}\nFile: {}\nCurrent function:\n```python\n{function}\n```", self.instruction, self.file_arg);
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
        for n in 1..=self.most.unwrap_or(2) {
            let prompt = self.message(&failure);
            let new = store::NewAttempt {
                provider: &self.client.provider.name,
                model: self.model.as_deref(),
                simulated: self.client.is_simulated(),
            };
            let attempt = store::add_attempt(db, task, &new, &prompt)?;
            match self.client.call_checked(
                self.session,
                self.home,
                &Content { text: &prompt, images: &[], web: Web::No, connections: &[] },
                self.model.as_deref(),
                self.effort,
                None,
            ) {
                Ok(call) => {
                    let one = Task { id: task, home: self.home, prompt: &prompt, patience: ATTEMPT, texts: self.session.texts };
                    run::all(&one, &[Attempt { id: &attempt, client: &self.client, call, rounds: None }]);
                }
                Err(stop) => run::fail_admission(db, task, &attempt, stop.why(self.session.texts)),
            }
            let rows = db.query("SELECT status, output FROM attempts WHERE id=?", &[attempt.as_str().into()])?;
            let row = rows.first().ok_or_else(|| Error::new("no attempt"))?;
            if row[0].text() != "succeeded" {
                return Ok(("failed", json!({"reason": format!("attempt {n}: {}", row[0].text()), "worktree": self.tree})));
            }
            let answer = code_in(row[1].text());
            let code = read(&self.python, self.function, answer).ok_or_else(|| Error::new("Python did not answer"))?;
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

pub fn delegate(args: &DelegateArgs, home: &Path, is_plain: bool) -> Answer<ExitCode> {
    let theme = Theme::for_stderr(is_plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let done = delegate_checked(args, home, is_plain, &mut notes);
    if done.is_err() {
        notes.say();
    }
    done
}

fn delegate_checked(args: &DelegateArgs, home: &Path, is_plain: bool, notes: &mut Notes) -> Answer<ExitCode> {
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let around = Around::look_checked(&session.db, home)?;
    let rules = Rules::read_checked(home)?;
    let known = plans::providers_checked(&session, home)?;
    let data = args.data.unwrap_or("personal");
    let repo_arg = args.repo.or_unexpected()?;
    let file_arg = args.file.or_unexpected()?;
    let function = args.function.or_unexpected()?;
    let instruction = args.instruction.or_unexpected()?;
    let command = args.command.or_unexpected()?;

    let wanted = args.provider.unwrap_or("auto");
    let provider = if wanted == "auto" {
        let wish = Wish { work: "delegate", data, prefer: "local", length: length(instruction), has_images: false };
        let Route { name: chosen, reasons } = route_checked(&session, home, &known, &wish)?;
        notes.lines.push(texts.with("cli_routed", &[("reasons", &reasons.join("; "))]));
        known.iter().find(|p| p.name == chosen).cloned().or_unexpected()?
    } else {
        checks::resolve_provider_checked(&session, home, &known, wanted)?
    };
    if !provider.name.starts_with("fake") {
        plans::admit_checked(&session, &provider, data, 0, false)?;
        checks::pre_send_checked(&session, home, &around, &provider, args.use_reserve, args.allow_self, 1, 0, &mut notes.lines)?;
    }
    let hint = match args.hint.filter(|s| !s.is_empty()) {
        Some(hint_arg) => {
            let near = Path::new(repo_arg).join(hint_arg);
            let hp = if near.exists() { near } else { PathBuf::from(hint_arg) };
            let resolved_hp = resolve_best(&hp).unwrap_or_else(|| hp.clone());
            let name = hp.file_name().and_then(|n| n.to_str()).unwrap_or(hint_arg);
            if rules.is_credential(&resolved_hp) || rules.is_credential(&hp) {
                return Err(Stop::refuse(texts, "sec_credential_file_rejected", &[("name", name)]));
            }
            if !hp.is_file() {
                let shown = hp.to_str().or_unexpected()?;
                return Err(Stop::refuse(texts, "err_not_file", &[("path", shown)]));
            }
            let raw = std::fs::read(&hp).ok().or_unexpected()?;
            match String::from_utf8(raw) {
                Ok(text) => text.replace("\r\n", "\n").replace('\r', "\n"),
                Err(_) => return Err(Stop::refuse(texts, "err_not_utf8", &[("name", name)])),
            }
        }
        None => String::new(),
    };
    checks::start_local_checked(&session, home, std::slice::from_ref(&provider))?;
    let is_paid = provider.commercial;
    let usual = || session.settings.get("context_effort").map_or(Some("low"), Value::as_str);
    let effort = if args.effort.is_none() && is_paid {
        Some(usual().filter(|effort| EFFORTS.contains(effort)).or_unexpected()?)
    } else {
        args.effort
    };
    let (model, source) = choose_model_for_provider(home, &session, &provider, "delegate", args.model.filter(|s| !s.is_empty()), effort)?;
    if is_paid {
        let shown = model.as_deref().unwrap_or(texts.get("cli_model_client_choice"));
        notes.lines.push(texts.with("cli_model_chosen", &[("provider", &provider.name), ("model", shown), ("source", source)]));
    }

    let repo = resolve_best(Path::new(repo_arg)).or_unexpected()?;
    let (path, inner) = target_checked(home, &rules, &repo, file_arg)?;
    let target_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if rules.is_credential(&path) {
        return Err(Stop::install(home, "sec_credential_file_rejected", &[("name", target_name)]));
    }
    let tests_argv = parse_test_command_checked(home, command)?;
    let known_as = git_checked(&repo, &["--literal-pathspecs", "ls-files", "-s", "--", &inner])?;
    if known_as.is_empty() {
        return Err(Stop::install(home, "sec_delegate_untracked", &[("path", &inner)]));
    }
    if known_as.starts_with("120000") || known_as.starts_with("160000") {
        return Err(Stop::install(home, "sec_symlink_rejected", &[("path", &inner)]));
    }
    let head = git_checked(&repo, &["rev-parse", "HEAD"])?;
    if let Some(base) = args.base.filter(|s| !s.is_empty())
        && !head.starts_with(base)
    {
        let short_head = &head[..head.len().min(12)];
        return Err(Stop::install(home, "err_delegate_base", &[("base", base), ("head", short_head)]));
    }
    if !git_checked(&repo, &["status", "--porcelain"])?.is_empty() {
        return Err(Stop::install(home, "err_delegate_dirty", &[]));
    }
    let _served = checks::start_local_checked(&session, home, std::slice::from_ref(&provider))?;
    let Some(python) = python() else {
        return Err(Stop::install(home, "cli_executable_missing", &[("name", "python")]));
    };
    let place = Place::of_checked(home, &python, &path, &inner, function)?;
    if is_paid && has_secret(&format!("{}\n{hint}", place.function.trim_end_matches('\n'))) {
        return Err(Stop::install(home, "sec_secret_content_rejected", &[("name", target_name)]));
    }
    if let Some(most) = args.most
        && most <= 0
    {
        return Err(Stop::install(home, "err_invalid_field", &[("field", "max_attempts"), ("value", &most.to_string())]));
    }
    let name = provider.name.clone();
    let client = if name.starts_with("fake") { Client::fake(&name) } else { Client::new(provider, &session).or_unexpected()? };
    let tests = Tests::new(tests_argv, TESTS).or_unexpected()?;
    let id = store::new_id('T').ok().or_unexpected()?;
    let mut tree = Tree { repo: repo.clone(), place: real(home).or_unexpected()?.join("worktrees").join(&id), is_kept: false };
    done(&repo, &["worktree", "add", "--detach", tree.place.to_str().or_unexpected()?, &head]).or_unexpected()?;
    let (file, _) = target(&rules, &real(&tree.place).or_unexpected()?, &inner).or_unexpected()?;
    let job = Job {
        file_arg,
        function,
        instruction,
        most: args.most,
        session: &session,
        home,
        client,
        model,
        effort,
        python,
        tests,
        hint,
        place,
        tree: tree.place.clone(),
        file,
    };
    let meta = json!({"repo": repo, "base": head, "file": inner, "function": function, "tests": command, "provider": name});
    let objective = format!("{inner}:{function} — {instruction}");
    let task = store::NewTask { kind: "delegate", objective: &objective, parent: None, attempts: &[], prompt: "", meta: &meta };
    store::create_as(&session.db, &id, &task).ok().or_unexpected()?;

    // From here on the task is recorded, so this program sees it through.
    tree.is_kept = true;
    process::prepare();
    notes.say();
    let ended = job.work(&id).and_then(|(state, record)| store::end(&session.db, &id, state, &record));
    if let Err(error) = ended {
        let _ = store::end(&session.db, &id, "failed", &json!({"reason": error.to_string(), "worktree": job.tree}));
        return Ok(broken(error));
    }
    Ok(report(&id, &session, &Theme::for_stdout(is_plain)).unwrap_or_else(|| broken(&id)))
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
        let home = std::env::temp_dir();
        assert_eq!(
            parse_test_command_checked(&home, " python -m  unittest 'a b' \"\"\t-q").unwrap(),
            ["python", "-m", "unittest", "a b", "", "-q"]
        );
        for wrong in ["", " ", "python 'a", "bash -c x", "tools/CMD.exe /c x"] {
            assert!(matches!(parse_test_command_checked(&home, wrong), Err(Stop::Refuse(_))), "{wrong}");
        }
        assert_eq!(shlex_split("python a\"b c\"d", false).unwrap(), ["python", "a\"b", "c\"d"]);
        assert_eq!(shlex_split("python 'a'b", false).unwrap(), ["python", "'a'", "b"]);
        assert_eq!(shlex_split("python a\"b c\"d", true).unwrap(), ["python", "ab cd"]);
        assert_eq!(shlex_split("python a\\ b", true).unwrap(), ["python", "a b"]);
        assert_eq!(shlex_split("python \"a\\\"b\"", true).unwrap(), ["python", "a\"b"]);
        assert_eq!(shlex_split("python \"a\\xb\"", true).unwrap(), ["python", "a\\xb"]);
        assert_eq!(shlex_split("python \"a\\", true), Err("No escaped character"));
        assert!(parse_test_command_checked(&home, "python a'b'").is_ok());
        assert!(parse_test_command_checked(&home, "python 'a'b").is_ok());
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
