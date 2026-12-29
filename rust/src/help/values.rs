//! Value validation, Python-compatible `repr`, and `difflib` choice suggestions for CLI parse errors.

use crate::compare::likeness;
use crate::json::quoted;
use crate::text::{decimal_digit, is_digit, is_space};

use super::parse::{Flow, ParseError};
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
                if !is_valid_py_int(val) {
                    let quoted_val = quoted(val);
                    let tpl = spec.tr("invalid %(type)s value: %(value)r", spanish);
                    let inner = tpl.replace("%(type)s", "int").replace("%(value)r", &quoted_val);
                    return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                }
            }
            Some(ValueType::Float) => {
                if !is_valid_py_float(val) {
                    let quoted_val = quoted(val);
                    let tpl = spec.tr("invalid %(type)s value: %(value)r", spanish);
                    let inner = tpl.replace("%(type)s", "float").replace("%(value)r", &quoted_val);
                    return Err(Flow::Err(arg_error(spec, parser, act, &inner, spanish)));
                }
            }
            Some(ValueType::ChoiceMap) => {
                if let Some(cm) = &act.choice_map {
                    let key = val.trim_matches(is_space);
                    if !cm.allowed.iter().any(|allowed| allowed == key) {
                        let quoted_val = quoted(val);
                        // `choice_map` raises ArgumentTypeError directly in English (never passed to argparse._).
                        let inner = format!("invalid choice: {quoted_val} (choose from {})", cm.shown);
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
    let quoted_val = quoted(value);
    let quoted_choices: Vec<String> = choices.iter().map(|c| quoted(c)).collect();
    let choices_str = quoted_choices.join(", ");
    let inner = if let Some(closest) = close_match(value, choices) {
        let quoted_closest = quoted(closest);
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

pub(crate) fn is_negative_number(arg: &str) -> bool {
    let Some(rest) = arg.strip_prefix('-') else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    if rest.chars().all(is_digit) {
        return true;
    }
    if let Some((left, right)) = rest.split_once('.') {
        return !right.is_empty() && left.chars().all(is_digit) && right.chars().all(is_digit);
    }
    false
}

fn normalize_digits(s: &str) -> String {
    s.chars().map(|ch| decimal_digit(ch).map_or(ch, |d| (b'0' + d) as char)).collect()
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

fn is_valid_py_int(s: &str) -> bool {
    let trimmed = s.trim_matches(is_space);
    let body = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let normalized = normalize_digits(body);
    valid_digits(&normalized)
}

fn is_valid_py_float(s: &str) -> bool {
    let trimmed = s.trim_matches(is_space);
    let body = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let lower = body.to_ascii_lowercase();
    if matches!(lower.as_str(), "inf" | "infinity" | "nan") {
        return true;
    }
    let normalized = normalize_digits(body);
    let (mantissa, exp) = match normalized.find(['e', 'E']) {
        Some(pos) => (&normalized[..pos], Some(&normalized[pos + 1..])),
        None => (normalized.as_str(), None),
    };
    if let Some(e) = exp {
        let e_digits = e.strip_prefix(['+', '-']).unwrap_or(e);
        if !valid_digits(e_digits) {
            return false;
        }
    }
    match mantissa.split_once('.') {
        None => valid_digits(mantissa),
        Some(("", "")) => false,
        Some((int_part, "")) => valid_digits(int_part),
        Some(("", frac_part)) => valid_digits(frac_part),
        Some((int_part, frac_part)) => valid_digits(int_part) && valid_digits(frac_part),
    }
}

/// Format a string identically to Python 3 `repr(str)`.
pub(crate) fn py_repr(s: &str) -> String {
    quoted(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_int_and_float_rules_match_stdlib() {
        for good in ["0", "-5", "+5", " 42 ", "1_000", "٥", "\u{00a0}٥_٠\u{00a0}", "123456789012345678901234567890"] {
            assert!(is_valid_py_int(good), "{good}");
        }
        for bad in ["", "abc", "1.5", "1_", "_1", "1__0", "+", "-"] {
            assert!(!is_valid_py_int(bad), "{bad}");
        }
        for good in ["0", "-1.5", "+.5", "1.", "1e999", "inf", "-Infinity", "NaN", "1_0.5_0", " 3.14 ", "٥.٥"] {
            assert!(is_valid_py_float(good), "{good}");
        }
        for bad in ["", ".", "abc", "1_.5", "1._5", "1e", "1e+", "1e_2"] {
            assert!(!is_valid_py_float(bad), "{bad}");
        }
    }

    #[test]
    fn py_repr_switches_quotes_like_python() {
        assert_eq!(py_repr("abc"), "'abc'");
        assert_eq!(py_repr("a'b"), "\"a'b\"");
        assert_eq!(py_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(py_repr("a\\b\nc"), "'a\\\\b\\nc'");
        assert_eq!(py_repr("año 星"), "'año 星'");
        assert_eq!(py_repr("x\x07y"), r"'x\x07y'");
    }

    #[test]
    fn close_match_reproduces_difflib_suggestions() {
        let cmds: Vec<String> = ["ask", "list", "show", "setup"].iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(close_match("asx", &cmds), Some("ask"));
        assert_eq!(close_match("zzzunknown", &cmds), None);
    }
}
