//! What was asked for on the command line.

use std::time::Duration;

use super::given::{Given, Known};
use crate::connections::Connection;
use crate::json::number;
use crate::send::history::Budget;
use crate::session::Session;
use crate::text::{is_space, parse_py_amount, parse_py_float};

pub const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

/// So long that it is the same as waiting without an end.
const FOREVER: f64 = 1e9;
/// How long an answer is waited for, in seconds, if the settings do not say.
const USUAL: f64 = 600.0;
/// The least when a model works in another program, where stopping halfway leaves things half done.
const AT_WORK: f64 = 1800.0;

/// How long to wait. A time that has already passed ends at once, and one that is not a number never comes.
pub fn wait(seconds: f64) -> Duration {
    Duration::from_secs_f64(if seconds.is_nan() { FOREVER } else { seconds.clamp(0.0, FOREVER) })
}

/// How long an answer is waited for. Nothing asked, or zero, is what the settings say.
pub fn patience(asked: Option<f64>, session: &Session) -> Duration {
    let usual = || session.settings.get("timeout_s").and_then(number).unwrap_or(USUAL);
    wait(asked.filter(|&seconds| seconds != 0.0).unwrap_or_else(usual))
}

/// The same for an answer that may work in other programs.
pub fn patience_with(asked: Option<f64>, session: &Session, connections: &[Connection]) -> Duration {
    let usual = patience(asked, session);
    if connections.is_empty() || asked.is_some_and(|seconds| seconds != 0.0) { usual } else { usual.max(wait(AT_WORK)) }
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct AskArgs<'a> {
    pub prompt: Option<&'a str>,
    pub template: Option<&'a str>,
    pub vars: Vec<&'a str>,
    pub providers: Vec<&'a str>,
    pub more: Vec<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub data: Option<&'a str>,
    /// What goes first when the choice is automatic.
    pub prefer: Option<&'a str>,
    pub timeout: Option<f64>,
    /// Who reviews the answer.
    pub auditor: Option<&'a str>,
    pub auditor_model: Option<&'a str>,
    pub json: bool,
    pub use_reserve: bool,
    pub allow_self: bool,
    pub session: Option<&'a str>,
    pub project: Option<&'a str>,
    /// The project whose notes are attached.
    pub memory: Option<&'a str>,
    pub history: Option<Budget>,
    pub files: Vec<&'a str>,
    pub tools: Vec<&'a str>,
    /// The ones of those that are programs of the project, once they are known.
    pub connections: Vec<Connection>,
    pub images: Vec<&'a str>,
    pub map: bool,
    pub find: Option<&'a str>,
    pub budget: Option<i64>,
    pub with_checks: bool,
    pub estimate: bool,
    pub continue_from: Option<&'a str>,
    /// The folder of what is mentioned, unless it is the current one.
    pub repo: Option<&'a str>,
    /// The parts of the context that stay out.
    pub left_out: Vec<&'a str>,
    /// What the step of a plan before this one did.
    pub handoff: Option<&'a str>,
}

const KNOWN: [Known; 40] = [
    ("--json", "json", false),
    ("--map", "map", false),
    ("--with-checks", "with_checks", false),
    ("--estimate", "estimate", false),
    ("--estimar", "estimate", false),
    ("--use-reserve", "use_reserve", false),
    ("--allow-self", "allow_self", false),
    ("--no-history", "no_history", false),
    ("--sin-historial", "no_history", false),
    ("-p", "provider", true),
    ("--provider", "provider", true),
    ("--template", "template", true),
    ("--var", "var", true),
    ("--and", "and", true),
    ("--y", "and", true),
    ("-m", "model", true),
    ("--model", "model", true),
    ("--auditor", "auditor", true),
    ("--auditor-model", "auditor_model", true),
    ("--data", "data", true),
    ("--effort", "effort", true),
    ("--prefer", "prefer", true),
    ("--timeout", "timeout", true),
    ("--find", "find", true),
    ("--budget", "budget", true),
    ("--continue", "continue", true),
    ("--session", "session", true),
    ("--project", "project", true),
    ("--history-budget", "history", true),
    ("--presupuesto", "history", true),
    ("--exclude", "exclude", true),
    ("-f", "file", true),
    ("--file", "file", true),
    ("--tool", "tool", true),
    ("--herramienta", "tool", true),
    ("--image", "image", true),
    ("--imagen", "image", true),
    ("--repo", "repo", true),
    ("--handoff", "handoff", true),
    ("--memory", "memory", true),
];

impl<'a> AskArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let given = Given::parse(words, 0..=1, &KNOWN)?;
        let mut args = AskArgs { prompt: given.places.first().copied(), memory: given.one_or("memory", "chorastra"), ..Default::default() };
        for (name, value) in given.options() {
            match name {
                "json" => args.json = true,
                "map" => args.map = true,
                "with_checks" => args.with_checks = true,
                "estimate" => args.estimate = true,
                "use_reserve" => args.use_reserve = true,
                "allow_self" => args.allow_self = true,
                "no_history" => args.left_out.push("history"),
                "provider" => args.providers.push(value),
                "template" => args.template = Some(value),
                "var" => args.vars.push(value),
                "and" => args.more.push(value),
                "model" => args.model = Some(value),
                "auditor" => args.auditor = Some(value),
                "auditor_model" => args.auditor_model = Some(value),
                "data" => args.data = Some(value),
                "effort" => args.effort = Some(value),
                "prefer" => args.prefer = Some(value),
                "timeout" => args.timeout = Some(parse_py_float(value)?),
                "find" => args.find = Some(value),
                "budget" => args.budget = Some(parse_py_amount(value)?),
                "continue" => args.continue_from = Some(value),
                "session" => args.session = Some(value),
                "project" => args.project = Some(value),
                "history" => args.history = Some(Budget::named(value.trim_matches(is_space))?),
                "exclude" => args.left_out.push(part(value)?),
                "file" => args.files.push(value),
                "tool" => args.tools.push(value),
                "image" => args.images.push(value),
                "repo" => args.repo = Some(value),
                "handoff" => args.handoff = Some(value),
                _ => {}
            }
        }
        let plain = |text: &&str| !text.contains('\0');
        let all_plain = args
            .prompt
            .iter()
            .chain(&args.template)
            .chain(&args.vars)
            .chain(&args.providers)
            .chain(&args.find)
            .chain(&args.continue_from)
            .chain(&args.more)
            .chain(&args.handoff)
            .all(plain);
        all_plain.then_some(args)
    }

    #[cfg(test)]
    pub fn is_automatic(&self) -> bool {
        self.providers.first().copied() == Some("auto")
    }

    pub fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
    }

    pub fn session_name(&self) -> Option<&'a str> {
        self.session.filter(|s| !s.is_empty())
    }

    pub fn continue_id(&self) -> Option<&'a str> {
        self.continue_from.filter(|s| !s.is_empty())
    }

    pub fn auditor_name(&self) -> Option<&'a str> {
        self.auditor.filter(|s| !s.is_empty())
    }

    pub fn auditor_model_name(&self) -> Option<&'a str> {
        self.auditor_model.filter(|s| !s.is_empty())
    }

    pub fn model_name(&self) -> Option<&'a str> {
        self.model.filter(|s| !s.is_empty())
    }

    pub fn find_spec(&self) -> Option<&'a str> {
        self.find.filter(|s| !s.is_empty())
    }

    pub fn handoff(&self) -> Option<&'a str> {
        self.handoff.map(|text| text.trim_matches(is_space)).filter(|text| !text.is_empty())
    }

    pub fn has(&self, part: &str) -> bool {
        !self.left_out.contains(&part)
    }

    /// Several questions in one call pay once for what the client adds.
    pub fn group_questions(first: &str, more: &[&str]) -> String {
        if more.is_empty() {
            return first.to_owned();
        }
        let all: Vec<&str> = std::iter::once(first)
            .chain(more.iter().copied())
            .map(|question| question.trim_matches(is_space))
            .filter(|q| !q.is_empty())
            .collect();
        if let [only] = all[..] {
            return only.to_owned();
        }
        let list: Vec<String> = all.iter().enumerate().map(|(n, question)| format!("{}. {question}", n + 1)).collect();
        "Answer every question separately and in order. Start each answer with the corresponding number (1., 2., …). \
         Keep the answers separate.\n\n"
            .to_owned()
            + &list.join("\n\n")
    }

    #[cfg(test)]
    pub fn question(&self) -> String {
        Self::group_questions(self.prompt.unwrap_or(""), &self.more)
    }
}

fn part(name: &str) -> Option<&'static str> {
    Some(match name.trim_matches(is_space) {
        "instructions" | "instrucciones" => "instructions",
        "memory" | "memoria" => "memory",
        "knowledge" | "conocimiento" => "knowledge",
        "history" | "historial" => "history",
        "files" | "archivos" => "files",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::given::typed;

    fn parse(words: &[&str]) -> Option<AskArgs<'static>> {
        AskArgs::parse(&typed("ask", words)?)
    }

    #[test]
    fn a_question_can_have_a_chat() {
        let args = parse(&["What = this?", "-p", "claude", "--provider=agy", "--json", "--timeout", "2.5", "--and=- more"]).unwrap();
        assert_eq!(
            (args.prompt, &args.providers[..], args.timeout, args.json),
            (Some("What = this?"), &["claude", "agy"][..], Some(2.5), true)
        );
        assert_eq!((args.more, args.left_out), (vec!["- more"], vec![]));
        let words =
            "-p auto --prefer local --session s --project p --memory --history-budget deep --exclude memoria --sin-historial --repo x --";
        let args = parse(&words.split(' ').chain(["--json = 1"]).collect::<Vec<_>>()).unwrap();
        assert_eq!((args.prompt, args.is_automatic(), args.prefer, args.json), (Some("--json = 1"), true, Some("local"), false));
        assert_eq!((args.session, args.project(), args.memory), (Some("s"), "p", Some("chorastra")));
        assert_eq!((args.history, args.left_out), (Budget::named("deep"), vec!["memory", "history"]));
        assert_eq!(args.repo, Some("x"));
        assert_eq!(parse(&["-p", "claude", "--handoff=- a=1\nb", "--", "x"]).unwrap().handoff, Some("- a=1\nb"));
        let args = parse(&["x", "-f", "a", "--file=b:1-2", "--image", "c", "--imagen", "d", "-p", "claude"]).unwrap();
        assert_eq!((args.files, args.images), (vec!["a", "b:1-2"], vec!["c", "d"]));
        let args = parse(&["x", "-p", "claude", "--auditor", "claude", "--auditor-model=opus"]).unwrap();
        assert_eq!((args.auditor, args.auditor_model), (Some("claude"), Some("opus")));
        assert_eq!(parse(&["x", "--memory", "a b", "-p", "claude"]).unwrap().memory, Some("a b"));
        let args = parse(&["--template", "Explain", "--var", "error=a=b", "--var=x=1", "-p", "claude"]).unwrap();
        assert_eq!((args.prompt, args.template, &args.vars[..]), (None, Some("Explain"), &["error=a=b", "x=1"][..]));
        let args = parse(&["x", "-p", "claude", "--map", "--find", "auto", "--budget", "1200", "--with-checks"]).unwrap();
        assert_eq!((args.map, args.find, args.budget, args.with_checks, args.estimate), (true, Some("auto"), Some(1200), true, false));
        assert!(parse(&["x", "-p", "claude", "--estimate"]).unwrap().estimate);
        assert!(parse(&["x", "-p", "claude", "--estimar"]).unwrap().estimate);
        let cont = parse(&["follow up", "--continue", "A-prev"]).unwrap();
        assert_eq!((cont.continue_from, cont.providers.is_empty()), (Some("A-prev"), true));
        let cont_p = parse(&["follow up", "--continue=A-prev", "-p", "claude"]).unwrap();
        assert_eq!((cont_p.continue_from, &cont_p.providers[..]), (Some("A-prev"), &["claude"][..]));
        // Runtime-refusable combinations now parse so Rust explains their PolicyError directly.
        assert!(parse(&["x"]).is_some());
        assert!(parse(&["x", "--template", "Explain", "-p", "claude"]).is_some());
        assert!(parse(&["x", "--var", "a=1", "-p", "claude"]).is_some());
        assert!(parse(&["  ", "-p", "claude"]).is_some());
        assert!(parse(&["x", "-p", "claude", "-p", "claude"]).is_some());
        assert!(parse(&["x", "-p", "claude", "--tool", "web", "--allow-self"]).is_some());
        assert!(parse(&["x", "-p", "claude", "--session", ".s"]).is_some());
        assert!(parse(&["x", "-p", "auto", "--auditor", "agy"]).is_some());
        assert!(parse(&["x", "-p", "claude", "--auditor-model", "opus"]).is_some());
        assert_eq!(parse(&["x", "-p", "claude", "--memory="]).unwrap().memory, Some(""));
        assert_eq!(parse(&["x", "-pclaude", "--budget", "-5", "--js"]).unwrap().budget, Some(-5));
        assert!(parse(&["x", "-pclaude", "--budget", "-5", "--js"]).unwrap().json);
    }

    #[test]
    fn what_is_wrong_is_not_a_question() {
        for words in [
            &["-p", "claude"][..],
            &["--var", "a=1", "-p", "claude"],
            &["-p", "claude", "--", "x", "y"],
            &["x", "y", "-p", "claude"],
            &["x", "-p", "claude", "--exclude", "all"],
            &["x", "-p", "claude", "--budget", "abc"],
            &["x", "-p", "claude", "--timeout", "soon"],
            &["x", "-p", "claude", "--effort", "huge"],
            &["x", "-p", "-m", "y"],
            &["x", "-p", "claude", "-f", "-m"],
        ] {
            assert_eq!(parse(words), None, "{words:?}");
        }
    }

    #[test]
    fn several_questions_are_numbered() {
        let args = parse(&[" one ", "-p", "claude", "--and", "two"]).unwrap();
        assert!(args.question().ends_with("separate.\n\n1. one\n\n2. two"));
        assert_eq!(parse(&[" one ", "-p", "claude"]).unwrap().question(), " one ");
    }
}
