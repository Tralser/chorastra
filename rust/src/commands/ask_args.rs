//! What was asked for on the command line. Nothing when some part of it still belongs to the engine.

use crate::chats::is_name;
use crate::send::history::Budget;
use crate::text::{is_blank, is_space};

pub const EFFORTS: [&str; 6] = ["none", "low", "medium", "high", "xhigh", "max"];

/// How long to wait, as it is written.
pub fn seconds(text: &str) -> Option<f64> {
    text.parse().ok().filter(|seconds| (0.001..1e7).contains(seconds))
}

#[derive(Default, Debug, PartialEq)]
pub struct AskArgs<'a> {
    pub prompt: &'a str,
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
    pub session: Option<&'a str>,
    pub project: Option<&'a str>,
    /// The project whose notes are attached.
    pub memory: Option<&'a str>,
    pub history: Option<Budget>,
    pub files: Vec<&'a str>,
    pub images: Vec<&'a str>,
    pub map: bool,
    pub find: Option<&'a str>,
    pub budget: Option<usize>,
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

impl<'a> AskArgs<'a> {
    pub fn parse(words: &[&'a str]) -> Option<Self> {
        let mut args = AskArgs::default();
        let mut words = words.iter().copied().peekable();
        let mut only_text = false;
        while let Some(word) = words.next() {
            let (name, joined) = match word.split_once('=') {
                Some((name, value)) if name.starts_with("--") && !only_text => (name, Some(value)),
                _ => (word, None),
            };
            if only_text || !word.starts_with('-') {
                if !args.prompt.is_empty() || word.is_empty() {
                    return None;
                }
                args.prompt = word;
                continue;
            }
            let mut value = || joined.or_else(|| words.next().filter(|value| !value.starts_with('-'))).filter(|value| !value.is_empty());
            match name {
                "--" if joined.is_none() => only_text = true,
                "--json" if joined.is_none() => args.json = true,
                "--map" if joined.is_none() => args.map = true,
                "--with-checks" if joined.is_none() => args.with_checks = true,
                "--estimate" | "--estimar" if joined.is_none() => args.estimate = true,
                "--use-reserve" if joined.is_none() => args.use_reserve = true,
                "--no-history" | "--sin-historial" if joined.is_none() => args.left_out.push("history"),
                "-p" | "--provider" => args.providers.push(value()?),
                "--template" => args.template = Some(value()?),
                "--var" => args.vars.push(value()?),
                "--and" | "--y" => args.more.push(value()?),
                "-m" | "--model" => args.model = Some(value()?),
                "--auditor" => args.auditor = Some(value()?),
                "--auditor-model" => args.auditor_model = Some(value()?),
                "--data" => args.data = Some(value()?),
                "--effort" => args.effort = Some(value().filter(|v| EFFORTS.contains(v))?),
                "--prefer" => args.prefer = Some(value().filter(|v| matches!(*v, "auto" | "local" | "commercial"))?),
                "--timeout" => args.timeout = Some(seconds(value()?)?),
                "--find" => args.find = Some(value()?),
                "--budget" => args.budget = Some(value()?.parse::<usize>().ok()?),
                "--continue" => args.continue_from = Some(value()?),
                "--session" => args.session = Some(value().filter(|name| is_name(name))?),
                "--project" => args.project = Some(value()?),
                "--history-budget" | "--presupuesto" => args.history = Some(Budget::named(value()?)?),
                "--exclude" => args.left_out.push(part(value()?)?),
                "-f" | "--file" => args.files.push(value()?),
                "--image" | "--imagen" => args.images.push(value()?),
                "--repo" => args.repo = Some(value()?),
                "--handoff" => args.handoff = Some(value()?),
                "--memory" => {
                    let alone = joined.is_none() && words.peek().is_none_or(|next| next.starts_with('-'));
                    args.memory = Some(if alone { "chorastra" } else { joined.or_else(|| words.next())? }).filter(|name| !name.is_empty());
                    args.memory?;
                }
                _ => return None,
            }
        }
        let once = |name: &&str| args.providers.iter().filter(|other| *other == name).count() == 1;
        let automatic = args.is_automatic();
        let has_prompt = match args.template {
            Some(_) => args.prompt.is_empty(),
            None => args.vars.is_empty() && !is_blank(args.prompt) && args.prompt != "-",
        };
        let sound = has_prompt
            && (!args.providers.is_empty() || args.continue_from.is_some())
            && args.providers.iter().all(once)
            && (automatic || !args.providers.contains(&"auto"))
            && (args.continue_from.is_none() || args.providers.len() <= 1 && !automatic)
            && (args.auditor.is_none() || args.providers.len() == 1 && !automatic && args.continue_from.is_none())
            && (args.auditor_model.is_none() || args.auditor.is_some())
            && (args.session.is_none() || is_name(args.project()));
        let plain = |text: &&str| !text.contains('\0');
        let all_plain = plain(&args.prompt)
            && args
                .template
                .iter()
                .chain(&args.vars)
                .chain(&args.find)
                .chain(&args.continue_from)
                .chain(&args.more)
                .chain(&args.handoff)
                .all(plain);
        (sound && all_plain).then_some(args)
    }

    pub fn is_automatic(&self) -> bool {
        self.providers == ["auto"]
    }

    pub fn project(&self) -> &'a str {
        self.project.unwrap_or("general")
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
        Self::group_questions(self.prompt, &self.more)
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
        assert_eq!((args.prompt, &args.providers[..], args.timeout, args.json), ("What = this?", &["claude", "agy"][..], Some(2.5), true));
        assert_eq!((args.more, args.left_out), (vec!["- more"], vec![]));
        let words =
            "-p auto --prefer local --session s --project p --memory --history-budget deep --exclude memoria --sin-historial --repo x --";
        let args = AskArgs::parse(&words.split(' ').chain(["--json = 1"]).collect::<Vec<_>>()).unwrap();
        assert_eq!((args.prompt, args.is_automatic(), args.prefer, args.json), ("--json = 1", true, Some("local"), false));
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
        assert_eq!((args.prompt, args.template, &args.vars[..]), ("", Some("Explain"), &["error=a=b", "x=1"][..]));
        let args = AskArgs::parse(&["x", "-p", "claude", "--map", "--find", "auto", "--budget", "1200", "--with-checks"]).unwrap();
        assert_eq!((args.map, args.find, args.budget, args.with_checks, args.estimate), (true, Some("auto"), Some(1200), true, false));
        assert!(AskArgs::parse(&["x", "-p", "claude", "--estimate"]).unwrap().estimate);
        assert!(AskArgs::parse(&["x", "-p", "claude", "--estimar"]).unwrap().estimate);
        let cont = AskArgs::parse(&["follow up", "--continue", "A-prev"]).unwrap();
        assert_eq!((cont.continue_from, cont.providers.is_empty()), (Some("A-prev"), true));
        let cont_p = AskArgs::parse(&["follow up", "--continue=A-prev", "-p", "claude"]).unwrap();
        assert_eq!((cont_p.continue_from, &cont_p.providers[..]), (Some("A-prev"), &["claude"][..]));
    }

    #[test]
    fn the_rest_is_for_the_engine() {
        for words in [
            &["x"][..],
            &["-p", "claude"],
            &["x", "--template", "Explain", "-p", "claude"],
            &["--template", "Explain", "x", "-p", "claude"],
            &["x", "--var", "a=1", "-p", "claude"],
            &["--var", "a=1", "-p", "claude"],
            &["--template", "", "-p", "claude"],
            &["-", "-p", "claude"],
            &["-p", "claude", "--", "-"],
            &["-p", "claude", "--", "x", "y"],
            &["  ", "-p", "claude"],
            &["x", "y", "-p", "claude"],
            &["x", "-p", "auto", "-p", "2"],
            &["x", "-p", "claude", "-p", "claude"],
            &["x", "-p", "claude", "--session", ".s"],
            &["x", "-p", "claude", "--session", "s", "--project", "a/b"],
            &["x", "-p", "claude", "--exclude", "all"],
            &["x", "-p", "claude", "--memory="],
            &["x", "-p", "claude", "--find="],
            &["x", "-p", "claude", "--budget", "-5"],
            &["x", "-p", "claude", "--budget", "abc"],
            &["x", "-p", "claude", "--timeout", "nan"],
            &["x", "-p", "claude", "--effort", "huge"],
            &["x", "-p", "-m", "y"],
            &["x", "-p", "claude", "-f", "-m"],
            &["x", "-p", "auto", "--auditor", "agy"],
            &["x", "-p", "claude", "-p", "mine", "--auditor", "agy"],
            &["x", "-p", "claude", "--auditor-model", "opus"],
            &["x", "--continue", "A-1", "--auditor", "claude"],
            &["x", "--continue", "A-1", "-p", "auto"],
            &["x", "--continue", "A-1", "-p", "claude", "-p", "mine"],
            &["x", "--continue="],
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
