//! What was asked for on the command line. Nothing when some part of it still belongs to the engine.

use super::given::{Known, is_value_token, resolve_flag};
use crate::send::history::Budget;
use crate::text::{is_space, parse_py_float, parse_py_int};

pub const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

/// How long to wait, as it is written.
pub fn seconds(text: &str) -> Option<f64> {
    parse_py_float(text).filter(|seconds| seconds.is_finite() && (0.0..1e12).contains(seconds))
}

#[derive(Default, Debug, PartialEq)]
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

const KNOWN: [Known; 36] = [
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
];

const EXTRA_KNOWN: [Known; 4] =
    [("--imagen", "image", true), ("--repo", "repo", true), ("--handoff", "handoff", true), ("--memory", "memory", true)];

fn resolve_ask_flag(word: &str) -> Option<(&'static str, bool, Option<&str>)> {
    let all: Vec<Known> = KNOWN.into_iter().chain(EXTRA_KNOWN).collect();
    resolve_flag(word, &all)
}

impl<'a> AskArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = AskArgs::default();
        let mut words = words.iter().copied().peekable();
        let mut only_text = false;
        while let Some(word) = words.next() {
            if !only_text && word == "--" {
                only_text = true;
                continue;
            }
            if only_text || is_value_token(word) {
                if args.prompt.is_some() {
                    return None;
                }
                args.prompt = Some(word);
                continue;
            }
            let (name, takes, joined) = resolve_ask_flag(word)?;
            if name == "memory" {
                let alone = joined.is_none() && words.peek().is_none_or(|next| !is_value_token(next));
                args.memory = Some(if alone { "chorastra" } else { joined.or_else(|| words.next())? });
                continue;
            }
            if !takes {
                if joined.is_some() {
                    return None;
                }
                match name {
                    "json" => args.json = true,
                    "map" => args.map = true,
                    "with_checks" => args.with_checks = true,
                    "estimate" => args.estimate = true,
                    "use_reserve" => args.use_reserve = true,
                    "allow_self" => args.allow_self = true,
                    "no_history" => args.left_out.push("history"),
                    _ => return None,
                }
                continue;
            }
            let raw_val = joined.or_else(|| words.next().filter(|value| is_value_token(value)))?;
            let value = || (!raw_val.is_empty()).then_some(raw_val);
            match name {
                "provider" => args.providers.push(raw_val),
                "template" => args.template = Some(raw_val),
                "var" => args.vars.push(raw_val),
                "and" => args.more.push(raw_val),
                "model" => args.model = Some(raw_val),
                "auditor" => args.auditor = Some(raw_val),
                "auditor_model" => args.auditor_model = Some(raw_val),
                "data" => args.data = Some(raw_val),
                "effort" => args.effort = Some(value().filter(|v| EFFORTS.contains(v))?),
                "prefer" => args.prefer = Some(value().filter(|v| matches!(*v, "auto" | "local" | "commercial"))?),
                "timeout" => args.timeout = Some(seconds(value()?)?),
                "find" => args.find = Some(raw_val),
                "budget" => args.budget = Some(parse_py_int(value()?)?),
                "continue" => args.continue_from = Some(raw_val),
                "session" => args.session = Some(raw_val),
                "project" => args.project = Some(raw_val),
                "history" => args.history = Some(Budget::named(value()?.trim_matches(is_space))?),
                "exclude" => args.left_out.push(part(value()?)?),
                "file" => args.files.push(raw_val),
                "tool" => args.tools.push(raw_val),
                "image" => args.images.push(raw_val),
                "repo" => args.repo = Some(raw_val),
                "handoff" => args.handoff = Some(raw_val),
                _ => return None,
            }
        }
        // When both positional prompt and --template are absent, argparse reports the missing-prompt error.
        if args.prompt.is_none() && args.template.is_none() {
            return None;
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

    #[test]
    fn a_question_can_have_a_chat() {
        let args =
            AskArgs::parse(&["What = this?", "-p", "claude", "--provider=agy", "--json", "--timeout", "2.5", "--and=- more"]).unwrap();
        assert_eq!(
            (args.prompt, &args.providers[..], args.timeout, args.json),
            (Some("What = this?"), &["claude", "agy"][..], Some(2.5), true)
        );
        assert_eq!((args.more, args.left_out), (vec!["- more"], vec![]));
        let words =
            "-p auto --prefer local --session s --project p --memory --history-budget deep --exclude memoria --sin-historial --repo x --";
        let args = AskArgs::parse(&words.split(' ').chain(["--json = 1"]).collect::<Vec<_>>()).unwrap();
        assert_eq!((args.prompt, args.is_automatic(), args.prefer, args.json), (Some("--json = 1"), true, Some("local"), false));
        assert_eq!((args.session, args.project(), args.memory), (Some("s"), "p", Some("chorastra")));
        assert_eq!((args.history, args.left_out), (Budget::named("deep"), vec!["memory", "history"]));
        assert_eq!(args.repo, Some("x"));
        assert_eq!(AskArgs::parse(&["-p", "claude", "--handoff=- a=1\nb", "--", "x"]).unwrap().handoff, Some("- a=1\nb"));
        let args = AskArgs::parse(&["x", "-f", "a", "--file=b:1-2", "--image", "c", "--imagen", "d", "-p", "claude"]).unwrap();
        assert_eq!((args.files, args.images), (vec!["a", "b:1-2"], vec!["c", "d"]));
        let args = AskArgs::parse(&["x", "-p", "claude", "--auditor", "claude", "--auditor-model=opus"]).unwrap();
        assert_eq!((args.auditor, args.auditor_model), (Some("claude"), Some("opus")));
        assert_eq!(AskArgs::parse(&["x", "--memory", "a b", "-p", "claude"]).unwrap().memory, Some("a b"));
        let args = AskArgs::parse(&["--template", "Explain", "--var", "error=a=b", "--var=x=1", "-p", "claude"]).unwrap();
        assert_eq!((args.prompt, args.template, &args.vars[..]), (None, Some("Explain"), &["error=a=b", "x=1"][..]));
        let args = AskArgs::parse(&["x", "-p", "claude", "--map", "--find", "auto", "--budget", "1200", "--with-checks"]).unwrap();
        assert_eq!((args.map, args.find, args.budget, args.with_checks, args.estimate), (true, Some("auto"), Some(1200), true, false));
        assert!(AskArgs::parse(&["x", "-p", "claude", "--estimate"]).unwrap().estimate);
        assert!(AskArgs::parse(&["x", "-p", "claude", "--estimar"]).unwrap().estimate);
        let cont = AskArgs::parse(&["follow up", "--continue", "A-prev"]).unwrap();
        assert_eq!((cont.continue_from, cont.providers.is_empty()), (Some("A-prev"), true));
        let cont_p = AskArgs::parse(&["follow up", "--continue=A-prev", "-p", "claude"]).unwrap();
        assert_eq!((cont_p.continue_from, &cont_p.providers[..]), (Some("A-prev"), &["claude"][..]));
        // Runtime-refusable combinations now parse so Rust explains their PolicyError directly.
        assert!(AskArgs::parse(&["x"]).is_some());
        assert!(AskArgs::parse(&["x", "--template", "Explain", "-p", "claude"]).is_some());
        assert!(AskArgs::parse(&["x", "--var", "a=1", "-p", "claude"]).is_some());
        assert!(AskArgs::parse(&["  ", "-p", "claude"]).is_some());
        assert!(AskArgs::parse(&["x", "-p", "claude", "-p", "claude"]).is_some());
        assert!(AskArgs::parse(&["x", "-p", "claude", "--tool", "web", "--allow-self"]).is_some());
        assert!(AskArgs::parse(&["x", "-p", "claude", "--session", ".s"]).is_some());
        assert!(AskArgs::parse(&["x", "-p", "auto", "--auditor", "agy"]).is_some());
        assert!(AskArgs::parse(&["x", "-p", "claude", "--auditor-model", "opus"]).is_some());
        assert_eq!(AskArgs::parse(&["x", "-p", "claude", "--memory="]).unwrap().memory, Some(""));
        assert_eq!(AskArgs::parse(&["x", "-pclaude", "--budget", "-5", "--js"]).unwrap().budget, Some(-5));
        assert!(AskArgs::parse(&["x", "-pclaude", "--budget", "-5", "--js"]).unwrap().json);
    }

    #[test]
    fn the_rest_is_for_the_engine() {
        for words in [
            &["-p", "claude"][..],
            &["--var", "a=1", "-p", "claude"],
            &["-p", "claude", "--", "x", "y"],
            &["x", "y", "-p", "claude"],
            &["x", "-p", "claude", "--exclude", "all"],
            &["x", "-p", "claude", "--budget", "abc"],
            &["x", "-p", "claude", "--timeout", "nan"],
            &["x", "-p", "claude", "--effort", "huge"],
            &["x", "-p", "-m", "y"],
            &["x", "-p", "claude", "-f", "-m"],
        ] {
            assert_eq!(AskArgs::parse(words), None, "{words:?}");
        }
    }

    #[test]
    fn several_questions_are_numbered() {
        let args = AskArgs::parse(&[" one ", "-p", "claude", "--and", "two"]).unwrap();
        assert!(args.question().ends_with("separate.\n\n1. one\n\n2. two"));
        assert_eq!(AskArgs::parse(&[" one ", "-p", "claude"]).unwrap().question(), " one ");
    }
}
