//! Deterministic cost estimate and context breakdown rendering for `chorastra ask --estimate`.

use super::ask::Chosen;
use crate::json::is_set;
use crate::messages::Texts;
use crate::plans;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::thousands;

/// One row of the context breakdown shown by `chorastra ask --estimate`.
pub struct BreakdownRow {
    pub key: &'static str,
    pub chars: usize,
    pub excluded: bool,
}

/// Render the deterministic token breakdown by context part, matching `chorastra.usage.render_breakdown`.
pub fn render_breakdown(rows: &[BreakdownRow], texts: &'static Texts, theme: &Theme) -> Vec<String> {
    let mut out = vec![
        theme.header(texts.get("cli_estimate_title"), texts.get("cli_zero_tokens")),
        String::new(),
        theme.section(texts.get("consumo_breakdown_title")),
    ];
    let shown: Vec<&BreakdownRow> = rows.iter().filter(|row| row.chars > 0 || row.excluded).collect();
    if shown.is_empty() {
        out.push(theme.nothing(texts.get("consumo_breakdown_empty")));
        return out;
    }
    let total_chars: usize = shown.iter().filter(|row| !row.excluded).map(|row| row.chars).sum();
    let total_tokens: usize = shown.iter().filter(|row| !row.excluded).map(|row| row.chars / 4).sum();
    let bar_w = if theme.has_unicode() { 10 } else { 11 };
    for row in shown {
        let label = texts.get(&format!("ctx_part_{}", row.key));
        if row.excluded {
            let bar = theme.prop_bar(0, 1, 8, Tone::Cyan);
            let detail = texts.with("consumo_breakdown_excluded", &[("label", label)]);
            let look = Row { name_width: bar_w, name_tone: Tone::Cream, detail_tone: Tone::Muted };
            out.extend(theme.row(&theme.icon(Icon::Off), &bar, &detail, &look));
        } else {
            let tokens = row.chars / 4;
            let bar = theme.prop_bar(row.chars, total_chars.max(1), 8, Tone::Cyan);
            let tok_text = texts.number(tokens as i64);
            let chr_text = texts.number(row.chars as i64);
            let detail = texts.with("consumo_breakdown_row", &[("label", label), ("tokens:,", &tok_text), ("chars:,", &chr_text)]);
            let look = Row { name_width: bar_w, name_tone: Tone::Cream, detail_tone: Tone::Cream };
            out.extend(theme.row(&theme.icon(Icon::Local), &bar, &detail, &look));
        }
    }
    out.push(String::new());
    // Python passes pre-formatted `f"{total_tokens:,}"` strings to `{tokens}`/`{chars}` (commas in both EN and ES).
    let total_tok_str = thousands(total_tokens as i64);
    let total_chr_str = thousands(total_chars as i64);
    out.extend(theme.wrap(&texts.with("cli_estimate_total_ctx", &[("tokens", &total_tok_str), ("chars", &total_chr_str)]), 2, Tone::Brass));
    out.extend(theme.wrap(texts.get("consumo_breakdown_hint"), 2, Tone::Muted));
    out
}

/// What the question will cost, as far as earlier calls tell. Nothing inside when only simulated providers get it.
pub fn expected_cost(session: &Session, chosen: &[Chosen], length: usize) -> Option<Option<String>> {
    let texts = session.texts;
    let tokens = (length / 4) as i64;
    let prompt = ("prompt:,", texts.number(tokens));
    let (mut parts, mut paid) = (Vec::new(), Vec::new());
    for one in chosen.iter().filter(|one| !one.client.is_simulated()) {
        let provider = &one.client.provider;
        let name = ("provider", provider.name.clone());
        let mut say = |key: &str, more: &[(&str, String)]| {
            let fields: Vec<(&str, &str)> =
                [&name, &prompt].into_iter().chain(more).map(|(field, value)| (*field, value.as_str())).collect();
            parts.push(texts.with(key, &fields));
        };
        if !provider.commercial {
            say("consumo_est_local", &[]);
            continue;
        }
        let fixed = plans::fixed_cost(&session.db, &provider.name)?;
        if !is_set(Some(&fixed)) {
            say("consumo_est_unmeasured", &[]);
            continue;
        }
        let around = fixed["tokens"].as_i64()?;
        let old = if fixed["regime"] == "anterior" { texts.get("consumo_est_old_regime") } else { "" };
        let total = around + tokens;
        let more =
            [("total:,", texts.number(total)), ("fixed:,", texts.number(around)), ("n", fixed["n"].to_string()), ("old", old.into())];
        say("consumo_est_measured", &more);
        paid.push(total);
    }
    if paid.len() > 1 {
        parts.push(texts.with("consumo_est_paid_total", &[("total:,", &texts.number(paid.iter().sum()))]));
    }
    Some((!parts.is_empty()).then(|| parts.join("; ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_empty_excluded_and_spanish_thousands_parity() {
        let theme = Theme::for_stderr(true);
        let en = Texts::of("en");
        let empty = render_breakdown(&[], en, &theme).join("\n");
        assert!(empty.contains("No extra context attached"));

        let es = Texts::of("es");
        let rows = [BreakdownRow { key: "files", chars: 0, excluded: true }, BreakdownRow { key: "prompt", chars: 4800, excluded: false }];
        let rendered = render_breakdown(&rows, es, &theme).join("\n");
        assert!(rendered.contains("Archivos y menciones: excluido"));
        assert!(rendered.contains("Mensaje: ~1.200 tok (4.800 caracteres)"));
        assert!(rendered.contains("Contexto total: ~1,200 tok (4,800 car.)"));
    }
}
