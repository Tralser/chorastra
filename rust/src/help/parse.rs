//! Reads a command line and reports its errors with the rules of `argparse` of Python, from `cli_commands.json`.
//!
//! The only place that knows how a command line is read. What it understands is written again in one plain form, so that
//! no command has to know about abbreviations, joined values or negative numbers.

use std::collections::{HashMap, HashSet};

use regex::Regex;

use crate::messages::Texts;

use super::spec::{ActionKind, ActionSpec, Nargs, ParserSpec, Spec};
use super::values::{action_name, arg_error, is_negative_number, py_repr, validate_values};

pub(crate) struct ParseError<'a> {
    pub parser: &'a ParserSpec,
    pub message: String,
}

pub(crate) enum Outcome<'a> {
    /// The command, its options as `--name=value` or `--name`, and after a `--` the words with a place of their own.
    Valid(Vec<String>),
    ShowRootHelp,
    ShowSubHelp {
        parser: &'a ParserSpec,
        summary_key: Option<&'a str>,
    },
    ShowVersion,
    Error(ParseError<'a>),
}

pub(crate) enum Flow<'a> {
    Stop(Outcome<'a>),
    Err(ParseError<'a>),
}

/// What has been understood so far.
#[derive(Default)]
struct Said {
    command: String,
    options: Vec<String>,
    places: Vec<String>,
}

impl Said {
    fn words(self) -> Vec<String> {
        let mut words = vec![self.command];
        words.extend(self.options);
        if !self.places.is_empty() {
            words.push("--".into());
            words.extend(self.places);
        }
        words
    }

    fn option(&mut self, act: &ActionSpec, values: &[String]) {
        let Some(name) = act.flags.iter().find(|flag| flag.starts_with("--")).or(act.flags.first()) else { return };
        self.options.push(values.first().map_or_else(|| name.clone(), |value| format!("{name}={value}")));
    }
}

#[derive(Clone)]
struct OptTuple {
    action_idx: Option<usize>,
    option_string: String,
    sep: Option<char>,
    explicit_arg: Option<String>,
}

/// Inspect a normalized argument vector (with `--plain` already hoisted if present).
pub(crate) fn inspect<'a>(spec: &'a Spec, args: &[&str], texts: &Texts, spanish: bool) -> Outcome<'a> {
    let mut owned: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
    // Apply Spanish command aliases to the first non-option token before `--`, matching `_PlanetariumParser`.
    for tok in &mut owned {
        if tok == "--" {
            break;
        }
        if !tok.starts_with('-') {
            if let Some(canonical) = spec.spanish_aliases.get(tok.as_str()) {
                *tok = canonical.clone();
            }
            break;
        }
    }
    let mut said = Said::default();
    match parse_known_args(spec, &spec.root, None, true, &owned, texts, spanish, &mut said) {
        Ok(extras) => {
            if extras.is_empty() {
                Outcome::Valid(said.words())
            } else {
                let tpl = spec.tr("unrecognized arguments: %s", spanish);
                let msg = tpl.replacen("%s", &extras.join(" "), 1);
                Outcome::Error(ParseError { parser: &spec.root, message: msg })
            }
        }
        Err(Flow::Stop(outcome)) => outcome,
        Err(Flow::Err(err)) => Outcome::Error(err),
    }
}

#[expect(clippy::too_many_arguments, reason = "mirrors the state that argparse keeps while it reads")]
fn parse_known_args<'a>(
    spec: &'a Spec,
    parser: &'a ParserSpec,
    summary_key: Option<&'a str>,
    is_root: bool,
    arg_strings: &[String],
    texts: &Texts,
    spanish: bool,
    said: &mut Said,
) -> Result<Vec<String>, Flow<'a>> {
    let mut opt_map: Vec<(&str, usize)> = Vec::new();
    for (idx, act) in parser.actions.iter().enumerate() {
        for flag in &act.flags {
            opt_map.push((flag.as_str(), idx));
        }
    }

    let mut conflicts: HashMap<usize, Vec<usize>> = HashMap::new();
    for group in &parser.mutex_groups {
        for (pos, &act_idx) in group.action_indices.iter().enumerate() {
            let entry = conflicts.entry(act_idx).or_default();
            entry.extend_from_slice(&group.action_indices[..pos]);
            entry.extend_from_slice(&group.action_indices[pos + 1..]);
        }
    }

    let mut option_indices: HashMap<usize, Vec<OptTuple>> = HashMap::new();
    let mut pattern_chars: Vec<char> = Vec::with_capacity(arg_strings.len());
    let mut after_sep = false;
    for (i, arg) in arg_strings.iter().enumerate() {
        if after_sep {
            pattern_chars.push('A');
        } else if arg == "--" {
            pattern_chars.push('-');
            after_sep = true;
        } else {
            match parse_optional(&opt_map, arg)? {
                None => pattern_chars.push('A'),
                Some(tuples) => {
                    option_indices.insert(i, tuples);
                    pattern_chars.push('O');
                }
            }
        }
    }
    let pattern: String = pattern_chars.into_iter().collect();

    let mut seen_actions: HashSet<usize> = HashSet::new();
    let mut seen_non_default: HashSet<usize> = HashSet::new();
    let mut saw_prompt = false;
    let mut saw_template = false;
    let mut extras: Vec<String> = Vec::new();
    let mut sub_extras: Vec<String> = Vec::new();

    let mut remaining_pos: Vec<usize> =
        parser.actions.iter().enumerate().filter_map(|(i, act)| act.flags.is_empty().then_some(i)).collect();
    let max_opt_index: isize = option_indices.keys().copied().max().map_or(-1, |m| m as isize);
    let mut start_index: usize = 0;

    let mut take_action = |act_idx: usize, values: &[String]| -> Result<(), Flow<'a>> {
        let act = &parser.actions[act_idx];
        seen_actions.insert(act_idx);
        validate_values(spec, parser, act, values, spanish)?;

        if !act.flags.is_empty() || !values.is_empty() {
            seen_non_default.insert(act_idx);
            if let Some(conflicting) = conflicts.get(&act_idx) {
                for &other_idx in conflicting {
                    if seen_non_default.contains(&other_idx) {
                        let other_name = action_name(&parser.actions[other_idx]);
                        let tpl = spec.tr("not allowed with argument %s", spanish);
                        let inner = tpl.replacen("%s", &other_name, 1);
                        return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                    }
                }
            }
        }

        match act.kind {
            ActionKind::Help => {
                if is_root {
                    return Err(Flow::Stop(Outcome::ShowRootHelp));
                }
                return Err(Flow::Stop(Outcome::ShowSubHelp { parser, summary_key }));
            }
            ActionKind::Version => return Err(Flow::Stop(Outcome::ShowVersion)),
            ActionKind::Subparsers => {
                let Some((sub_name, rest)) = values.split_first() else {
                    return Ok(());
                };
                let subs = act.subcommands.as_deref().unwrap_or(&[]);
                let Some(sub) = subs.iter().find(|s| s.name == *sub_name) else {
                    return Ok(());
                };
                // The actions of a command come first among its places, as when they are not commands of their own.
                if said.command.is_empty() {
                    said.command.clone_from(sub_name);
                } else {
                    said.places.push(sub_name.clone());
                }
                let child_extras = parse_known_args(spec, &sub.parser, sub.help_key.as_deref(), false, rest, texts, spanish, said)?;
                sub_extras.extend(child_extras);
            }
            ActionKind::Flag | ActionKind::Store | ActionKind::Append => {
                if act.flags.is_empty() {
                    said.places.extend_from_slice(values);
                } else if act.dest != "plain" {
                    said.option(act, values);
                }
                if act.dest == "prompt" && !values.is_empty() {
                    saw_prompt = true;
                }
                if act.dest == "template" && !values.is_empty() {
                    saw_template = true;
                }
            }
        }
        Ok(())
    };

    while (start_index as isize) <= max_opt_index {
        let mut next_opt = start_index;
        while (next_opt as isize) <= max_opt_index && !option_indices.contains_key(&next_opt) {
            next_opt += 1;
        }
        if start_index != next_opt {
            let pos_end = consume_positionals(parser, &mut remaining_pos, arg_strings, &pattern, start_index, &mut take_action)?;
            if pos_end > start_index {
                start_index = pos_end;
                continue;
            }
            start_index = pos_end;
        }
        if !option_indices.contains_key(&start_index) {
            extras.extend(arg_strings[start_index..next_opt].iter().cloned());
            start_index = next_opt;
        }
        start_index = consume_optional(
            spec,
            parser,
            &opt_map,
            &option_indices,
            arg_strings,
            &pattern,
            start_index,
            &mut extras,
            &mut take_action,
            spanish,
        )?;
    }

    let stop_index = consume_positionals(parser, &mut remaining_pos, arg_strings, &pattern, start_index, &mut take_action)?;
    extras.extend(arg_strings[stop_index..].iter().cloned());

    let required_missing: Vec<String> = parser
        .actions
        .iter()
        .enumerate()
        .filter(|(idx, act)| act.required && !seen_actions.contains(idx))
        .map(|(_, act)| action_name(act))
        .collect();
    if !required_missing.is_empty() {
        let tpl = spec.tr("the following arguments are required: %s", spanish);
        let msg = tpl.replacen("%s", &required_missing.join(", "), 1);
        return Err(Flow::Err(ParseError { parser, message: msg }));
    }

    for group in &parser.mutex_groups {
        if group.required && !group.action_indices.iter().any(|idx| seen_non_default.contains(idx)) {
            let names: Vec<String> = group
                .action_indices
                .iter()
                .filter_map(|&idx| {
                    let act = &parser.actions[idx];
                    (!act.suppressed).then(|| action_name(act))
                })
                .collect();
            let tpl = spec.tr("one of the arguments %s is required", spanish);
            let msg = tpl.replacen("%s", &names.join(" "), 1);
            return Err(Flow::Err(ParseError { parser, message: msg }));
        }
    }

    extras.extend(sub_extras);

    if let Some(key) = &parser.missing_prompt_key
        && !saw_prompt
        && !saw_template
    {
        return Err(Flow::Err(ParseError { parser, message: texts.get(key).to_owned() }));
    }

    Ok(extras)
}

#[expect(clippy::too_many_arguments, reason = "mirrors argparse consume_optional closure state directly")]
fn consume_optional<'a>(
    spec: &'a Spec,
    parser: &'a ParserSpec,
    opt_map: &[(&str, usize)],
    option_indices: &HashMap<usize, Vec<OptTuple>>,
    arg_strings: &[String],
    pattern: &str,
    start_index: usize,
    extras: &mut Vec<String>,
    take_action: &mut impl FnMut(usize, &[String]) -> Result<(), Flow<'a>>,
    spanish: bool,
) -> Result<usize, Flow<'a>> {
    let tuples = &option_indices[&start_index];
    if tuples.len() > 1 {
        let matches: Vec<&str> = tuples.iter().map(|t| t.option_string.as_str()).collect();
        let tpl = spec.tr("ambiguous option: %(option)s could match %(matches)s", spanish);
        let msg = tpl.replace("%(option)s", &arg_strings[start_index]).replace("%(matches)s", &matches.join(", "));
        return Err(Flow::Err(ParseError { parser, message: msg }));
    }
    let first = &tuples[0];
    let mut act_idx = first.action_idx;
    let mut option_string = first.option_string.clone();
    let mut sep = first.sep;
    let mut explicit_arg = first.explicit_arg.clone();

    let mut action_tuples: Vec<(usize, Vec<String>)> = Vec::new();
    let stop: usize;

    loop {
        let Some(idx) = act_idx else {
            extras.push(arg_strings[start_index].clone());
            return Ok(start_index + 1);
        };
        let act = &parser.actions[idx];
        if let Some(exp) = explicit_arg.take() {
            let arg_count = match_argument(spec, parser, act, "A", spanish)?;
            if arg_count == 0 && !option_string.starts_with("--") && !exp.is_empty() {
                if sep == Some('=') || exp.starts_with('-') {
                    let quoted = py_repr(&exp);
                    let tpl = spec.tr("ignored explicit argument %r", spanish);
                    let inner = tpl.replacen("%r", &quoted, 1);
                    return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                }
                action_tuples.push((idx, Vec::new()));
                let mut chars = exp.chars();
                let Some(next_ch) = chars.next() else {
                    stop = start_index + 1;
                    break;
                };
                let next_opt = format!("-{next_ch}");
                let tail = chars.as_str();
                if let Some(&(_, next_idx)) = opt_map.iter().find(|&&(f, _)| f == next_opt) {
                    act_idx = Some(next_idx);
                    option_string = next_opt;
                    if tail.is_empty() {
                        sep = None;
                        explicit_arg = None;
                    } else if let Some(after_eq) = tail.strip_prefix('=') {
                        sep = Some('=');
                        explicit_arg = Some(after_eq.to_owned());
                    } else {
                        sep = Some('\0');
                        explicit_arg = Some(tail.to_owned());
                    }
                    continue;
                }
                extras.push(format!("-{exp}"));
                stop = start_index + 1;
                break;
            } else if arg_count == 1 {
                action_tuples.push((idx, vec![exp]));
                stop = start_index + 1;
                break;
            } else {
                let quoted = py_repr(&exp);
                let tpl = spec.tr("ignored explicit argument %r", spanish);
                let inner = tpl.replacen("%r", &quoted, 1);
                return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
            }
        } else {
            let start = start_index + 1;
            let arg_count = match_argument(spec, parser, act, &pattern[start..], spanish)?;
            stop = start + arg_count;
            action_tuples.push((idx, arg_strings[start..stop].to_vec()));
            break;
        }
    }

    for (idx, values) in action_tuples {
        take_action(idx, &values)?;
    }
    Ok(stop)
}

fn consume_positionals<'a>(
    parser: &'a ParserSpec,
    remaining_pos: &mut Vec<usize>,
    arg_strings: &[String],
    pattern: &str,
    mut start_index: usize,
    take_action: &mut impl FnMut(usize, &[String]) -> Result<(), Flow<'a>>,
) -> Result<usize, Flow<'a>> {
    if remaining_pos.is_empty() {
        return Ok(start_index);
    }
    let selected_pattern = &pattern[start_index..];
    let counts = match_arguments_partial(parser, remaining_pos, selected_pattern);
    for (&pos_idx, &count) in remaining_pos.iter().zip(&counts) {
        let act = &parser.actions[pos_idx];
        let mut slice: Vec<String> = arg_strings[start_index..start_index + count].to_vec();
        let seg = &pattern[start_index..start_index + count];
        if act.nargs == Nargs::Parser {
            if seg.starts_with('-')
                && let Some(pos) = slice.iter().position(|s| s == "--")
            {
                slice.remove(pos);
            }
        } else if seg.contains('-')
            && let Some(pos) = slice.iter().position(|s| s == "--")
        {
            slice.remove(pos);
        }
        start_index += count;
        take_action(pos_idx, &slice)?;
    }
    remaining_pos.drain(..counts.len());
    Ok(start_index)
}

fn parse_optional<'a>(opt_map: &[(&str, usize)], arg: &str) -> Result<Option<Vec<OptTuple>>, Flow<'a>> {
    if arg.is_empty() || !arg.starts_with('-') {
        return Ok(None);
    }
    if let Some(&(_, idx)) = opt_map.iter().find(|&&(f, _)| f == arg) {
        return Ok(Some(vec![OptTuple { action_idx: Some(idx), option_string: arg.to_owned(), sep: None, explicit_arg: None }]));
    }
    if arg.len() == 1 {
        return Ok(None);
    }
    if let Some((opt, rhs)) = arg.split_once('=')
        && let Some(&(_, idx)) = opt_map.iter().find(|&&(f, _)| f == opt)
    {
        return Ok(Some(vec![OptTuple {
            action_idx: Some(idx),
            option_string: opt.to_owned(),
            sep: Some('='),
            explicit_arg: Some(rhs.to_owned()),
        }]));
    }
    let tuples = get_option_tuples(opt_map, arg);
    if !tuples.is_empty() {
        return Ok(Some(tuples));
    }
    if is_negative_number(arg) || arg.contains(' ') {
        return Ok(None);
    }
    Ok(Some(vec![OptTuple { action_idx: None, option_string: arg.to_owned(), sep: None, explicit_arg: None }]))
}

fn get_option_tuples(opt_map: &[(&str, usize)], arg: &str) -> Vec<OptTuple> {
    let mut out = Vec::new();
    if arg.starts_with("--") {
        let (prefix, sep, explicit) = match arg.split_once('=') {
            Some((p, r)) => (p, Some('='), Some(r.to_owned())),
            None => (arg, None, None),
        };
        for &(flag, idx) in opt_map {
            if flag.starts_with(prefix) {
                out.push(OptTuple { action_idx: Some(idx), option_string: flag.to_owned(), sep, explicit_arg: explicit.clone() });
            }
        }
    } else if arg.starts_with('-') {
        let (opt_prefix, sep, explicit) = match arg.split_once('=') {
            Some((p, r)) => (p, Some('='), Some(r.to_owned())),
            None => (arg, None, None),
        };
        let mut chars = arg.chars();
        chars.next();
        let Some(second) = chars.next() else {
            return out;
        };
        let short_end = 1 + second.len_utf8();
        let short_prefix = &arg[..short_end];
        let short_explicit = &arg[short_end..];
        for &(flag, idx) in opt_map {
            if flag == short_prefix {
                out.push(OptTuple {
                    action_idx: Some(idx),
                    option_string: flag.to_owned(),
                    sep: Some('\0'),
                    explicit_arg: Some(short_explicit.to_owned()),
                });
            } else if flag.starts_with(opt_prefix) {
                out.push(OptTuple { action_idx: Some(idx), option_string: flag.to_owned(), sep, explicit_arg: explicit.clone() });
            }
        }
    }
    out
}

fn nargs_pattern(act: &ActionSpec) -> &'static str {
    let opt = !act.flags.is_empty();
    match (act.nargs, opt) {
        (Nargs::Zero, true) => "()",
        (Nargs::Zero, false) => "(-*)",
        (Nargs::One, true) => "(A)",
        (Nargs::One, false) => "(-*A-*)",
        (Nargs::Optional, true) => "(A?)",
        (Nargs::Optional, false) => "(-*A?-*)",
        (Nargs::ZeroOrMore, true) => "(A*)",
        (Nargs::ZeroOrMore, false) => "(-*[A-]*)",
        (Nargs::OneOrMore, true) => "(A+)",
        (Nargs::OneOrMore, false) => "(-*A[A-]*)",
        (Nargs::Parser, true) => "(A[AO]*)",
        (Nargs::Parser, false) => "(-*A[-AO]*)",
    }
}

fn match_argument<'a>(spec: &'a Spec, parser: &'a ParserSpec, act: &ActionSpec, pat: &str, spanish: bool) -> Result<usize, Flow<'a>> {
    let matched = match (act.nargs, !act.flags.is_empty()) {
        (Nargs::Zero, true) => Some(0),
        (Nargs::One, true) => pat.starts_with('A').then_some(1),
        (Nargs::Optional, true) => Some(usize::from(pat.starts_with('A'))),
        (Nargs::ZeroOrMore, true) => Some(pat.bytes().take_while(|&b| b == b'A').count()),
        (Nargs::OneOrMore, true) => {
            let n = pat.bytes().take_while(|&b| b == b'A').count();
            (n > 0).then_some(n)
        }
        _ => {
            let re = Regex::new(&format!("^{}", nargs_pattern(act))).ok();
            re.and_then(|r| r.captures(pat)).and_then(|c| c.get(1)).map(|m| m.as_str().len())
        }
    };
    if let Some(n) = matched {
        return Ok(n);
    }
    let key = match act.nargs {
        Nargs::Optional => "expected at most one argument",
        Nargs::OneOrMore => "expected at least one argument",
        _ => "expected one argument",
    };
    Err(Flow::Err(arg_error(spec, parser, act, spec.tr(key, spanish), spanish)))
}

fn match_arguments_partial(parser: &ParserSpec, pos_indices: &[usize], pat: &str) -> Vec<usize> {
    for count in (1..=pos_indices.len()).rev() {
        let mut expr = String::from("^");
        for &idx in &pos_indices[..count] {
            expr.push_str(nargs_pattern(&parser.actions[idx]));
        }
        let Ok(re) = Regex::new(&expr) else {
            continue;
        };
        if let Some(caps) = re.captures(pat) {
            let end = caps.get(0).map_or(0, |m| m.end());
            let mut result: Vec<usize> = (1..=count).map(|g| caps.get(g).map_or(0, |m| m.as_str().len())).collect();
            if end < pat.len() && pat.as_bytes()[end] == b'O' {
                while result.last() == Some(&0) {
                    result.pop();
                }
            }
            return result;
        }
    }
    Vec::new()
}
