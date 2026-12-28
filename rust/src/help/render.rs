//! Planetarium CLI help and parse-error rendering, matching `chorastra/cli_help.py`.

use std::collections::HashSet;

use crate::messages::Texts;
use crate::term::{Icon, Theme, Tone, visible_len};

use super::spec::{ActionKind, ActionSpec, Nargs, ParserSpec, Spec};

fn action_value_token(action: &ActionSpec) -> String {
    if let Some(mv) = &action.metavar {
        return mv.clone();
    }
    if let Some(choices) = &action.choices {
        return format!("{{{}}}", choices.join(","));
    }
    if action.dest.is_empty() { "VALUE".to_owned() } else { action.dest.to_uppercase() }
}

fn compact_usage_parts(spec: &Spec, parser: &ParserSpec, spanish: bool) -> (String, String, String) {
    let usage_lbl = spec.tr("usage: ", spanish).trim().to_owned();
    let opts_word = spec.tr("options", spanish);
    let has_subparsers = parser.actions.iter().any(|act| act.kind == ActionKind::Subparsers);
    if has_subparsers && parser.prog == "chorastra" {
        return (usage_lbl, parser.prog.clone(), format!("<command> [{opts_word}]"));
    }

    let mut has_optional = false;
    let mut req_opts: Vec<String> = Vec::new();
    let mut pos_parts: Vec<String> = Vec::new();

    for act in &parser.actions {
        if act.suppressed {
            continue;
        }
        if act.kind == ActionKind::Subparsers {
            let names: Vec<&str> = act.subcommands.as_deref().unwrap_or(&[]).iter().map(|s| s.name.as_str()).collect();
            pos_parts.push(format!("{{{}}} ...", names.join(",")));
            continue;
        }
        if !act.flags.is_empty() {
            if act.flags.iter().any(|f| f == "-h" || f == "--help") {
                continue;
            }
            if act.required {
                if let Some(flag) = act.flags.last() {
                    if act.nargs == Nargs::Zero {
                        req_opts.push(flag.clone());
                    } else {
                        req_opts.push(format!("{flag} {}", action_value_token(act)));
                    }
                }
            } else {
                has_optional = true;
            }
        } else {
            let tok = action_value_token(act);
            match act.nargs {
                Nargs::Optional => pos_parts.push(format!("[{tok}]")),
                Nargs::ZeroOrMore => pos_parts.push(format!("[{tok} ...]")),
                Nargs::OneOrMore => {
                    if tok.contains(' ') || tok.contains('|') {
                        pos_parts.push(tok);
                    } else {
                        pos_parts.push(format!("{tok} ..."));
                    }
                }
                _ => pos_parts.push(tok),
            }
        }
    }

    let mut pieces: Vec<String> = Vec::new();
    if has_optional {
        pieces.push(format!("[{opts_word}]"));
    }
    pieces.extend(req_opts);
    pieces.extend(pos_parts);
    (usage_lbl, parser.prog.clone(), pieces.join(" "))
}

pub(crate) fn format_styled_usage(spec: &Spec, parser: &ParserSpec, spanish: bool, theme: &Theme) -> Vec<String> {
    let (usage_lbl, prog, tail) = compact_usage_parts(spec, parser, spanish);
    let plain = if tail.is_empty() { format!("{usage_lbl} {prog}") } else { format!("{usage_lbl} {prog} {tail}") };
    if 2 + theme.safe(&plain).chars().count() <= theme.width {
        let mut line = format!("  {} {}", theme.bold(&usage_lbl, Tone::Brass), theme.style(&prog, Tone::Cyan));
        if !tail.is_empty() {
            line.push(' ');
            line.push_str(&theme.style(&tail, Tone::Cream));
        }
        return vec![line];
    }
    let mut wrapped = theme.wrap_sub(&plain, 2, 4, Tone::Cream);
    if let Some(first) = wrapped.first_mut() {
        let prefix_plain = format!("  {usage_lbl} {prog}");
        if let Some(rest) = first.strip_prefix(&prefix_plain) {
            *first =
                format!("  {} {}{}", theme.bold(&usage_lbl, Tone::Brass), theme.style(&prog, Tone::Cyan), theme.style(rest, Tone::Cream));
        }
    }
    wrapped
}

pub(crate) fn render_error(spec: &Spec, parser: &ParserSpec, message: &str, spanish: bool, theme: &Theme) -> String {
    let mut lines = format_styled_usage(spec, parser, spanish, theme);
    lines.push(format!("  {} {} {}", theme.icon(Icon::Error), theme.bold("error:", Tone::Error), theme.style(message, Tone::Cream)));
    lines.push(theme.last_line(&theme.style(&format!("{} --help", parser.prog), Tone::Muted)));
    lines.join("\n") + "\n"
}

fn action_help<'a>(spec: &'a Spec, action: &'a ActionSpec, texts: &'a Texts, spanish: bool) -> &'a str {
    if let Some(key) = &action.help_key {
        return spec.tr(texts.get(key), spanish);
    }
    if let Some(literal) = &action.help_literal {
        return spec.tr(literal, spanish);
    }
    ""
}

pub(crate) fn render_subcommand(
    spec: &Spec,
    parser: &ParserSpec,
    summary_key: Option<&str>,
    texts: &Texts,
    spanish: bool,
    theme: &Theme,
) -> String {
    let summary = summary_key
        .map(|k| texts.get(k))
        .filter(|s| !s.is_empty())
        .or_else(|| parser.description_key.as_deref().map(|k| texts.get(k)))
        .unwrap_or("")
        .trim();

    let mut lines: Vec<String> = vec![theme.header(&parser.prog, "")];
    if !summary.is_empty() {
        lines.push(String::new());
        lines.extend(theme.wrap(summary, 2, Tone::Muted));
    }
    lines.push(String::new());
    lines.extend(format_styled_usage(spec, parser, spanish, theme));

    let mut sub_actions: Vec<&ActionSpec> = Vec::new();
    let mut pos_actions: Vec<&ActionSpec> = Vec::new();
    let mut opt_actions: Vec<&ActionSpec> = Vec::new();
    for act in &parser.actions {
        if act.suppressed {
            continue;
        }
        if act.kind == ActionKind::Subparsers {
            sub_actions.push(act);
        } else if !act.flags.is_empty() {
            opt_actions.push(act);
        } else {
            pos_actions.push(act);
        }
    }

    let col_w = if theme.width >= 72 { 22 } else { 16 };
    let desc_col = 2 + col_w + 2;
    let desc_prefix = " ".repeat(desc_col);

    let append_row = |lines: &mut Vec<String>, left_plain: &str, left_styled: &str, desc_txt: &str| {
        if desc_txt.is_empty() {
            lines.push(format!("  {left_styled}"));
            return;
        }
        let lw = visible_len(left_plain);
        if lw <= col_w && theme.width >= desc_col + 20 {
            let wrapped = theme.wrap(desc_txt, desc_col, Tone::Cream);
            let pad = " ".repeat(col_w - lw + 2);
            if let Some((first, rest)) = wrapped.split_first() {
                let head = first.strip_prefix(&desc_prefix).unwrap_or(first);
                lines.push(format!("  {left_styled}{pad}{head}"));
                lines.extend_from_slice(rest);
            } else {
                lines.push(format!("  {left_styled}"));
            }
        } else {
            if 2 + lw <= theme.width {
                lines.push(format!("  {left_styled}"));
            } else {
                lines.extend(theme.wrap_sub(left_plain, 2, 4, Tone::Cyan));
            }
            let sub_ind = if theme.width >= desc_col + 24 { desc_col } else { 6 };
            lines.extend(theme.wrap(desc_txt, sub_ind, Tone::Cream));
        }
    };

    for sub_act in sub_actions {
        lines.push(String::new());
        lines.push(theme.section(&format!("{}:", spec.tr("subcommands", spanish))));
        for sub in sub_act.subcommands.as_deref().unwrap_or(&[]) {
            let nm = theme.safe(&sub.name);
            let styled = theme.style(&nm, Tone::Cyan);
            let desc = sub.help_key.as_deref().map(|k| spec.tr(texts.get(k), spanish)).unwrap_or("");
            append_row(&mut lines, &nm, &styled, desc);
        }
    }

    if !pos_actions.is_empty() {
        lines.push(String::new());
        lines.push(theme.section(&format!("{}:", spec.tr("positional arguments", spanish))));
        for act in pos_actions {
            let tok = theme.safe(&action_value_token(act));
            let styled = theme.style(&tok, Tone::Cyan);
            append_row(&mut lines, &tok, &styled, action_help(spec, act, texts, spanish));
        }
    }

    if !opt_actions.is_empty() {
        lines.push(String::new());
        lines.push(theme.section(&format!("{}:", spec.tr("options", spanish))));
        for act in opt_actions {
            let flags = act.flags.join(", ");
            let (plain_spec, styled_spec) = if act.nargs == Nargs::Zero {
                let p = theme.safe(&flags);
                let s = theme.style(&p, Tone::Cyan);
                (p, s)
            } else {
                let mut val = action_value_token(act);
                if act.nargs == Nargs::Optional {
                    val = format!("[{val}]");
                }
                let p = theme.safe(&format!("{flags} {val}"));
                let s = format!("{} {}", theme.style(&theme.safe(&flags), Tone::Cyan), theme.style(&theme.safe(&val), Tone::Muted));
                (p, s)
            };
            append_row(&mut lines, &plain_spec, &styled_spec, action_help(spec, act, texts, spanish));
        }
    }

    let cmd_key = parser.prog.split_once(' ').map_or("", |(_, rest)| rest);
    if let Some(ex_rows) = spec.examples.get(cmd_key)
        && !ex_rows.is_empty()
    {
        let title = texts.get("cli_help_examples_section");
        let ex_title = if title.is_empty() { "Examples" } else { title };
        lines.push(String::new());
        lines.push(theme.section(ex_title));
        for row in ex_rows {
            lines.extend(theme.wrap_sub(&row.command, 2, 4, Tone::Brass));
            let desc_str = texts.get(&row.help_key);
            if !desc_str.is_empty() {
                lines.extend(theme.wrap(desc_str, 4, Tone::Muted));
            }
        }
    }

    lines.join("\n") + "\n"
}

pub(crate) fn render_root(spec: &Spec, show_all: bool, texts: &Texts, _spanish: bool, theme: &Theme) -> String {
    let subcommands =
        spec.root.actions.iter().find(|a| a.kind == ActionKind::Subparsers).and_then(|a| a.subcommands.as_deref()).unwrap_or(&[]);

    let cmd_helps: Vec<(&str, &str)> =
        subcommands.iter().map(|s| (s.name.as_str(), s.help_key.as_deref().map_or("", |k| texts.get(k)))).collect();
    let help_of = |name: &str| cmd_helps.iter().find(|(n, _)| *n == name).map(|(_, h)| *h);

    let mut lines: Vec<String> = vec![theme.header(texts.get("cli_help_usage_line"), ""), String::new()];
    lines.extend(theme.wrap(texts.get("cli_help_tagline"), 2, Tone::Muted));

    let append_command = |lines: &mut Vec<String>, name: &str, desc_text: &str| {
        let name_len = name.chars().count();
        let column = 16.max(name_len + 4);
        let desc = theme.wrap(desc_text, column, Tone::Cream);
        let head = format!("  {}", theme.style(name, Tone::Cyan));
        if let Some((first, rest)) = desc.split_first() {
            let prefix = " ".repeat(column);
            let pad = " ".repeat(column.saturating_sub(name_len + 2));
            let body = first.strip_prefix(&prefix).unwrap_or(first);
            lines.push(format!("{head}{pad}{body}"));
            lines.extend_from_slice(rest);
        } else {
            lines.push(head);
        }
    };

    let mut seen: HashSet<&str> = HashSet::new();
    let mut shown_count: usize = 0;
    for group in &spec.help_groups {
        let present: Vec<(&str, &str)> = group
            .commands
            .iter()
            .filter_map(|name| {
                let h = help_of(name)?;
                (show_all || spec.essential.contains(name.as_str())).then_some((name.as_str(), h))
            })
            .collect();
        if present.is_empty() {
            continue;
        }
        lines.push(String::new());
        lines.push(theme.section(texts.get(&group.key)));
        for (name, h) in present {
            seen.insert(name);
            shown_count += 1;
            append_command(&mut lines, name, h);
        }
    }

    if show_all {
        let extras: Vec<(&str, &str)> = cmd_helps.iter().copied().filter(|(name, _)| !seen.contains(*name)).collect();
        if !extras.is_empty() {
            lines.push(String::new());
            lines.push(theme.section(texts.get("cli_help_group_maintenance")));
            for (name, h) in extras {
                shown_count += 1;
                append_command(&mut lines, name, h);
            }
        }
    }

    lines.push(String::new());
    lines.push(theme.section(texts.get("cli_help_section_symbols")));
    let sym_pairs = [
        (theme.icon(Icon::Brand), texts.get("cli_help_sym_brand")),
        (theme.icon(Icon::Paid), texts.get("cli_help_sym_paid")),
        (theme.icon(Icon::Local), texts.get("cli_help_sym_local")),
        (theme.icon(Icon::Warn), texts.get("cli_help_sym_warn")),
        (theme.icon(Icon::Off), texts.get("cli_help_sym_off")),
        (theme.icon(Icon::Error), texts.get("cli_help_sym_error")),
        (theme.icon(Icon::Summary), texts.get("cli_help_sym_summary")),
    ];
    let sep = format!("  {}  ", theme.style(&theme.separator(), Tone::Faint));
    let sep_w = visible_len(&sep);
    let mut cur = String::from("  ");
    let mut cur_w: usize = 2;
    for (icon, lbl) in sym_pairs {
        let piece = format!("{icon} {}", theme.style(lbl, Tone::Muted));
        let pw = visible_len(&piece);
        if cur_w > 2 && cur_w + sep_w + pw > theme.width {
            lines.push(cur);
            cur = format!("  {piece}");
            cur_w = 2 + pw;
        } else {
            if cur_w > 2 {
                cur.push_str(&sep);
                cur_w += sep_w;
            }
            cur.push_str(&piece);
            cur_w += pw;
        }
    }
    if cur_w > 2 {
        lines.push(cur);
    }

    lines.push(String::new());
    lines.push(theme.section(texts.get("cli_help_group_options")));
    lines.extend(theme.pair_at(13, "--plain", texts.get("cli_help_plain"), Tone::Muted));
    lines.extend(theme.pair_at(13, "--version", texts.get("cli_help_version"), Tone::Muted));
    lines.extend(theme.pair_at(13, "-h, --help", texts.get("cli_help_opt_help"), Tone::Muted));

    lines.push(String::new());
    lines.push(theme.section(texts.get("cli_help_section_example")));
    let examples = [
        ("chorastra check", texts.get("cli_help_ex_check")),
        (texts.get("cli_help_ex_ask_cmd"), texts.get("cli_help_ex_ask")),
        ("chorastra app", texts.get("cli_help_ex_app")),
    ];
    let ex_w: usize = 36;
    for (cmd_s, desc) in examples {
        if 2 + ex_w + 2 + theme.safe(desc).chars().count() <= theme.width {
            let pad = " ".repeat(ex_w.saturating_sub(cmd_s.chars().count()).max(2));
            lines.push(format!("  {}{pad}{}", theme.style(cmd_s, Tone::Brass), theme.style(desc, Tone::Muted)));
        } else {
            lines.extend(theme.wrap(cmd_s, 2, Tone::Brass));
            lines.extend(theme.wrap(desc, 4, Tone::Muted));
        }
    }

    lines.push(String::new());
    let footer = if !show_all && shown_count < cmd_helps.len() {
        let shown = shown_count.to_string();
        let total = cmd_helps.len().to_string();
        texts.with("cli_help_footer_more", &[("shown", shown.as_str()), ("total", total.as_str())])
    } else {
        texts.get("cli_help_footer").to_owned()
    };
    lines.extend(theme.summary(&footer, Tone::Cream));
    lines.join("\n") + "\n"
}
