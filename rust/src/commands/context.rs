//! `chorastra context`: which lines of a project would go with a question, without asking any model.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

use super::given::Given;
use super::{ask::Notes, print};
use crate::config;
use crate::context::{Span, choose, chosen_terms};
use crate::json::pretty;
use crate::messages::Texts;
use crate::outcome::{Answer, OrUnexpected, Stop, py_repr_value};
use crate::review::copy::resolve_best;
use crate::send::files::Rules;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::{is_space, parse_py_amount};

pub fn context(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    let known = [
        ("--find", "find", true),
        ("--question", "question", true),
        ("--repo", "repo", true),
        ("--budget", "budget", true),
        ("--json", "json", false),
    ];
    let given = Given::parse(words, 0..=1, &known).or_unexpected()?;
    let budget_arg = match given.one("budget") {
        Some(raw) => Some(parse_py_amount(raw).or_unexpected()?),
        None => None,
    };
    let session = Session::open_checked(home)?;
    let texts = session.texts;
    let spec = given.one("find").filter(|s| !s.is_empty()).or_else(|| given.places.first().copied().filter(|s| !s.is_empty()));
    let Some(spec) = spec else {
        return Err(Stop::refuse(texts, "cli_context_err_missing_find", &[]));
    };
    let repo_arg = given.one("repo").filter(|r| !r.is_empty()).unwrap_or(".");
    let repo = resolve_best(Path::new(repo_arg)).or_unexpected()?;
    let budget = match budget_arg {
        Some(0) | None => session.settings.get("context_char_budget").map_or(Some(60_000), Value::as_i64).or_unexpected()?,
        Some(b) => b,
    };
    let theme = Theme::for_stderr(plain);
    let mut notes = Notes { theme: &theme, lines: Vec::new() };
    let rules = Rules::read_checked(home)?;
    let terms: Vec<String> = if spec.trim_matches(is_space).to_lowercase() == "auto" {
        let found = chosen_terms(&rules, &repo, given.one("question").unwrap_or_default())?;
        let install = Texts::of(config::language(home));
        if found.terms.is_empty() {
            notes.lines.push(install.with("cli_terms_derived", &[("terms", install.get("cli_none_paren"))]));
            notes.say();
            return Err(Stop::install(home, "cli_err_no_terms_found", &[]));
        }
        let (key, field) = if found.are_symbols { ("cli_symbols_chosen", "scored") } else { ("cli_terms_derived", "terms") };
        notes.lines.push(install.with(key, &[(field, &found.told)]));
        found.terms
    } else {
        spec.split(',').map(|term| term.trim_matches(is_space)).filter(|term| !term.is_empty()).map(str::to_owned).collect()
    };
    let choice = choose(&rules, &repo, &terms, usize::try_from(budget).unwrap_or(0))?;
    let named = |span: &Span| {
        let mut own: Vec<&str> = span.terms.iter().map(|&n| terms[n].as_str()).collect();
        own.sort_unstable();
        own
    };
    notes.say();
    if given.has("json") {
        let list = |spans: &[Span]| -> Vec<Value> {
            let one = |span: &Span| json!({"spec": span.place(), "label": span.label(), "terms": named(span), "hits": span.hits});
            spans.iter().map(one).collect()
        };
        return Ok(print(&pretty(&json!({
            "repo": repo.to_string_lossy(), "terms": terms, "chars": choice.chars, "budget": budget,
            "chosen": list(&choice.chosen), "omitted": list(&choice.omitted),
        }))));
    }
    let theme = Theme::for_stdout(plain);
    let fields = [("chars", choice.chars.to_string()), ("budget", budget.to_string()), ("terms", py_repr_value(&json!(terms)))];
    let mut out = vec![theme.header(texts.get("cli_context_title"), texts.get("cli_zero_tokens")), String::new()];
    let about = texts.with("cli_context_header", &fields.each_ref().map(|(name, value)| (*name, value.as_str())));
    out.extend(theme.wrap(&about, 2, Tone::Muted));
    let mut section = |title: &str, spans: &[Span], icon: Icon, look: &Row, end: &dyn Fn(&Span) -> String| {
        if !spans.is_empty() {
            out.extend([String::new(), theme.section(texts.get(title))]);
        }
        for span in spans {
            let detail = format!("{} {} {}", span.label(), theme.separator(), end(span));
            out.extend(theme.row(&theme.icon(icon), &span.place(), &detail, look));
        }
    };
    let look = Row { name_width: 24, name_tone: Tone::Cyan, detail_tone: Tone::Muted };
    section("cli_context_chosen_section", &choice.chosen, Icon::Local, &look, &|span| named(span).join(","));
    let look = Row { name_width: 24, name_tone: Tone::Muted, detail_tone: Tone::Faint };
    section("cli_context_omitted_section", &choice.omitted, Icon::Off, &look, &|_| texts.get("cli_omitted_tag").to_owned());
    Ok(print(&out.join("\n")))
}
