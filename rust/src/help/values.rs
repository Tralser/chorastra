//! Value validation, Python-compatible `repr`, and `difflib` choice suggestions for CLI parse errors.

use crate::compare::likeness;
use crate::text::{is_digit, is_printable, is_space};

use super::parse::{Flow, Outcome, ParseError};
use super::spec::{ActionKind, ActionSpec, ParserSpec, Spec, ValueType};

pub(crate) fn validate_values<'a>(
    spec: &'a Spec,
    parser: &'a ParserSpec,
    act: &ActionSpec,
    values: &[String],
    spanish: bool,
) -> Result<(), Flow<'a>> {
    if act.kind == ActionKind::Subparsers {
        if let Some(sub_name) = values.first() {
            let names: Vec<String> = act.subcommands.as_deref().unwrap_or(&[]).iter().map(|s| s.name.clone()).collect();
            check_choice(spec, parser, act, sub_name, &names, spanish)?;
        }
        return Ok(());
    }
    if values.is_empty() {
        return Ok(());
    }
    for val in values {
        match act.value_type {
            Some(ValueType::Int) => {
                if !is_valid_py_int(val)? {
                    let quoted = py_repr(val).ok_or(Flow::Stop(Outcome::Defer))?;
                    let tpl = spec.tr("invalid %(type)s value: %(value)r", spanish);
                    let inner = tpl.replace("%(type)s", "int").replace("%(value)r", &quoted);
                    return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                }
            }
            Some(ValueType::Float) => {
                if !is_valid_py_float(val)? {
                    let quoted = py_repr(val).ok_or(Flow::Stop(Outcome::Defer))?;
                    let tpl = spec.tr("invalid %(type)s value: %(value)r", spanish);
                    let inner = tpl.replace("%(type)s", "float").replace("%(value)r", &quoted);
                    return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                }
            }
            Some(ValueType::ChoiceMap) => {
                if let Some(cm) = &act.choice_map {
                    let key = val.trim_matches(is_space);
                    if !cm.allowed.iter().any(|allowed| allowed == key) {
                        let quoted = py_repr(val).ok_or(Flow::Stop(Outcome::Defer))?;
                        // `choice_map` raises ArgumentTypeError directly in English (never passed to argparse._).
                        let inner = format!("invalid choice: {quoted} (choose from {})", cm.shown);
                        return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                    }
                }
            }
            None => {}
        }
        if let Some(choices) = &act.choices {
            check_choice(spec, parser, act, val, choices, spanish)?;
        }
    }
    Ok(())
}

pub(crate) fn check_choice<'a>(
    spec: &'a Spec,
    parser: &'a ParserSpec,
    act: &ActionSpec,
    value: &str,
    choices: &[String],
    spanish: bool,
) -> Result<(), Flow<'a>> {
    if choices.iter().any(|c| c == value) {
        return Ok(());
    }
    let quoted_val = py_repr(value).ok_or(Flow::Stop(Outcome::Defer))?;
    let mut quoted_choices = Vec::with_capacity(choices.len());
    for c in choices {
        quoted_choices.push(py_repr(c).ok_or(Flow::Stop(Outcome::Defer))?);
    }
    let choices_str = quoted_choices.join(", ");
    let inner = if let Some(closest) = close_match(value, choices) {
        let quoted_closest = py_repr(closest).ok_or(Flow::Stop(Outcome::Defer))?;
        let tpl = spec.tr("invalid choice: %(value)r, maybe you meant %(closest)r? (choose from %(choices)s)", spanish);
        tpl.replace("%(value)r", &quoted_val).replace("%(closest)r", &quoted_closest).replace("%(choices)s", &choices_str)
    } else {
        let tpl = spec.tr("invalid choice: %(value)r (choose from %(choices)s)", spanish);
        tpl.replace("%(value)r", &quoted_val).replace("%(choices)s", &choices_str)
    };
    Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)))
}

pub(crate) fn close_match<'a>(word: &str, choices: &'a [String]) -> Option<&'a str> {
    let mut best: Option<(f64, &'a str)> = None;
    for choice in choices {
        let ratio = likeness(choice, word);
        if ratio >= 0.6 && best.is_none_or(|(best_r, best_s)| ratio > best_r || (ratio == best_r && choice.as_str() > best_s)) {
            best = Some((ratio, choice.as_str()));
        }
    }
    best.map(|(_, s)| s)
}

pub(crate) fn action_name(act: &ActionSpec) -> String {
    if !act.flags.is_empty() {
        return act.flags.join("/");
    }
    if let Some(mv) = &act.metavar {
        return mv.clone();
    }
    act.dest.clone()
}

pub(crate) fn arg_error<'a>(spec: &'a Spec, parser: &'a ParserSpec, act: &ActionSpec, inner: &str, spanish: bool) -> ParseError<'a> {
    let name = action_name(act);
    let msg = if name.is_empty() {
        inner.to_owned()
    } else {
        let tpl = spec.tr("argument %(argument_name)s: %(message)s", spanish);
        tpl.replace("%(argument_name)s", &name).replace("%(message)s", inner)
    };
    ParseError { parser, message: msg }
}

pub(crate) fn is_negative_number<'a>(arg: &str) -> Result<bool, Flow<'a>> {
    let Some(rest) = arg.strip_prefix('-') else {
        return Ok(false);
    };
    if rest.is_empty() {
        return Ok(false);
    }
    if rest.chars().any(|c| !c.is_ascii() && is_digit(c)) {
        return Err(Flow::Stop(Outcome::Defer));
    }
    if rest.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(true);
    }
    if let Some((left, right)) = rest.split_once('.') {
        return Ok(!right.is_empty() && left.bytes().all(|b| b.is_ascii_digit()) && right.bytes().all(|b| b.is_ascii_digit()));
    }
    Ok(false)
}

fn valid_digits(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() || !bytes[bytes.len() - 1].is_ascii_digit() {
        return false;
    }
    let mut prev_under = false;
    for &b in bytes {
        if b == b'_' {
            if prev_under {
                return false;
            }
            prev_under = true;
        } else if b.is_ascii_digit() {
            prev_under = false;
        } else {
            return false;
        }
    }
    true
}

fn is_valid_py_int<'a>(s: &str) -> Result<bool, Flow<'a>> {
    if s.chars().any(|c| !c.is_ascii() && (is_digit(c) || is_space(c))) {
        return Err(Flow::Stop(Outcome::Defer));
    }
    let trimmed = s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    let body = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    Ok(valid_digits(body))
}

fn is_valid_py_float<'a>(s: &str) -> Result<bool, Flow<'a>> {
    if s.chars().any(|c| !c.is_ascii() && (is_digit(c) || is_space(c))) {
        return Err(Flow::Stop(Outcome::Defer));
    }
    let trimmed = s.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'));
    let body = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let lower = body.to_ascii_lowercase();
    if matches!(lower.as_str(), "inf" | "infinity" | "nan") {
        return Ok(true);
    }
    let (mantissa, exp) = match body.find(['e', 'E']) {
        Some(pos) => (&body[..pos], Some(&body[pos + 1..])),
        None => (body, None),
    };
    if let Some(e) = exp {
        let e_digits = e.strip_prefix(['+', '-']).unwrap_or(e);
        if !valid_digits(e_digits) {
            return Ok(false);
        }
    }
    match mantissa.split_once('.') {
        None => Ok(valid_digits(mantissa)),
        Some(("", "")) => Ok(false),
        Some((int_part, "")) => Ok(valid_digits(int_part)),
        Some(("", frac_part)) => Ok(valid_digits(frac_part)),
        Some((int_part, frac_part)) => Ok(valid_digits(int_part) && valid_digits(frac_part)),
    }
}

/// Format a string identically to Python 3 `repr(str)` for printable text; return `None` for exotic control chars.
pub(crate) fn py_repr(s: &str) -> Option<String> {
    let use_double = s.contains('\'') && !s.contains('"');
    let quote = if use_double { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(quote);
            }
            c if c.is_ascii_control() || (!c.is_ascii() && !is_printable(c)) => return None,
            c => out.push(c),
        }
    }
    out.push(quote);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_int_and_float_rules_match_stdlib() {
        for good in ["0", "-5", "+5", " 42 ", "1_000", "123456789012345678901234567890"] {
            assert!(matches!(is_valid_py_int(good), Ok(true)), "{good}");
        }
        for bad in ["", "abc", "1.5", "1_", "_1", "1__0", "+", "-"] {
            assert!(matches!(is_valid_py_int(bad), Ok(false)), "{bad}");
        }
        for good in ["0", "-1.5", "+.5", "1.", "1e999", "inf", "-Infinity", "NaN", "1_0.5_0", " 3.14 "] {
            assert!(matches!(is_valid_py_float(good), Ok(true)), "{good}");
        }
        for bad in ["", ".", "abc", "1_.5", "1._5", "1e", "1e+", "1e_2"] {
            assert!(matches!(is_valid_py_float(bad), Ok(false)), "{bad}");
        }
    }

    #[test]
    fn py_repr_switches_quotes_like_python() {
        assert_eq!(py_repr("abc").as_deref(), Some("'abc'"));
        assert_eq!(py_repr("a'b").as_deref(), Some("\"a'b\""));
        assert_eq!(py_repr("a'b\"c").as_deref(), Some("'a\\'b\"c'"));
        assert_eq!(py_repr("a\\b\nc").as_deref(), Some("'a\\\\b\\nc'"));
        assert_eq!(py_repr("año 星").as_deref(), Some("'año 星'"));
        assert!(py_repr("x\x07y").is_none());
    }

    #[test]
    fn close_match_reproduces_difflib_suggestions() {
        let cmds: Vec<String> = ["ask", "list", "show", "setup"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(close_match("asx", &cmds), Some("ask"));
        assert_eq!(close_match("zzzunknown", &cmds), None);
    }
}
