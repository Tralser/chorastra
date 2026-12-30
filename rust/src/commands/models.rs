//! What is left of each paid plan, the model that the settings choose, and what each client adds to a call.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use super::given::Given;
use super::quota::{reset_at, window_label, window_line};
use super::{Session, model_name};
use crate::clock::now;
use crate::outcome::{Answer, OrUnexpected};
use crate::plans;
use crate::send::{client, quota};
use crate::term::{DETAIL_COLUMN, Icon, Theme, Tone};
use crate::text::is_space;

/// The shortest window first, then the week.
pub fn by_time(windows: &mut [Value]) {
    windows.sort_by_key(|window| {
        let name = window["window"].as_str().unwrap_or_default().to_lowercase();
        let rank = if name.contains("5 horas") || name.contains("five hour") {
            0
        } else {
            2 - i32::from(matches!(name.as_str(), "semanal" | "weekly limit remaining"))
        };
        (rank, name)
    });
}

/// The models that Antigravity can use, by the plan that pays for them.
fn families() -> Vec<(&'static str, String)> {
    let answer = quota::answer("agy", &["models"], Duration::from_secs(60), true);
    let answer = answer.map(|answer| answer.output).unwrap_or_default();
    let names = answer.lines().filter_map(|line| line.split('\t').next()).map(|name| name.trim_matches(is_space));
    let mut found: Vec<(&str, Vec<&str>)> = Vec::new();
    for name in names.filter(|name| !name.is_empty() && !name.contains(' ')) {
        let is_other = name.starts_with("claude-") || name.starts_with("gpt-");
        let family = if is_other { "Claude and GPT models (-p agy-claude)" } else { "Gemini Models (-p agy)" };
        match found.iter_mut().find(|(known, _)| *known == family) {
            Some((_, names)) => names.push(name),
            None => found.push((family, vec![name])),
        }
    }
    found.into_iter().map(|(family, names)| (family, names.join(", "))).collect()
}

pub fn cmd_models(words: &[&str], home: &Path, plain: bool) -> Answer<String> {
    let given = Given::parse(words, 0..=0, &[("--refresh", "refresh", false), ("--list", "list", false)]).or_unexpected()?;
    let session = Session::open_checked(home)?;
    models(&given, &session, home, &Theme::for_stdout(plain)).or_unexpected()
}

fn models(given: &Given, session: &Session, home: &Path, theme: &Theme) -> Option<String> {
    if given.has("refresh") {
        quota::read_all(session);
    }
    let families = if given.has("list") { families() } else { Vec::new() };
    let (texts, now) = (session.texts, now());
    let reserve = session.reserve()?;
    let mut out = vec![
        theme.header(texts.get("cli_models_title"), texts.get("cli_zero_tokens")),
        String::new(),
        theme.section(texts.get("cli_section_paid")),
    ];
    let (mut installed, mut total) = (0, 0);
    for provider in plans::providers(session, home)?.iter().filter(|provider| provider.commercial) {
        let is_installed = provider.client.is_none_or(plans::installed);
        installed += usize::from(is_installed);
        total += 1;
        let since = plans::account(&session.db, &provider.account)?.map_or(0.0, |account| account.2);
        let mut windows = plans::plan(&session.db, provider, since, now)?.windows;
        by_time(&mut windows);
        let is_closed = session.settings.get("allow_commercial") != Some(&Value::Bool(true)) || plans::is_off(session, &provider.name);
        let is_low = windows.iter().any(|window| window["remaining"].as_f64().is_some_and(|left| left < reserve));
        let (icon, tone) = match (is_installed, is_low || is_closed) {
            (false, _) => (Icon::Off, Tone::Muted),
            (true, true) => (Icon::Warn, Tone::Cream),
            (true, false) => (Icon::Paid, Tone::Cream),
        };
        let head = |detail: &str| theme.item(&theme.icon(icon), model_name(&provider.name), tone, detail);
        for (n, window) in windows.iter().enumerate() {
            let name = window["window"].as_str()?;
            let resets = window["resets_at"].as_str().filter(|at| !at.is_empty());
            let line = window_line(name, window["remaining"].as_f64()?, resets, reserve, now, session, theme)?;
            out.push(if n == 0 { head(&line) } else { theme.subitem(&line) });
        }
        for window in &windows {
            let name = window["window"].as_str()?;
            let pace = &window["pace"];
            let (note, tone) = if let Some(at) = pace["out_at"].as_f64() {
                (texts.with("cli_pace_out", &[("when", &reset_at(at, now, session)?)]), Tone::Warn)
            } else if let Some(left) = pace["left_at_reset"].as_i64().filter(|&left| name == "semanal" && left >= 25) {
                (texts.with("cli_pace_left", &[("pct", &left.to_string())]), Tone::Muted)
            } else {
                continue;
            };
            out.extend(theme.wrap(&format!("{}: {note}", window_label(name, session)), DETAIL_COLUMN, tone));
        }
        if !windows.is_empty() {
            if is_closed {
                out.extend(theme.wrap(texts.get("paid_disabled"), DETAIL_COLUMN, Tone::Warn));
            }
        } else if !is_installed {
            out.push(head(&theme.style(texts.get("cli_models_not_installed"), Tone::Muted)));
        } else if is_closed {
            out.push(head(&theme.style(texts.get("paid_disabled"), Tone::Warn)));
        } else {
            out.push(head(&theme.style(texts.get("models_no_obs"), Tone::Muted)));
        }

        let chosen = plans::default_model(session, &provider.name)?;
        let chosen = if chosen.is_null() { "" } else { chosen.as_str()? };
        let model = match client::usual_family(&provider.name) {
            Some(usual) => {
                let family = client::family(if chosen.is_empty() { usual } else { chosen });
                format!("{family}-{}", texts.get("models_effort_placeholder"))
            }
            None if chosen.is_empty() => texts.get("cli_model_client_choice").to_owned(),
            None => chosen.to_owned(),
        };
        let mut about = texts.with("cli_models_default_short", &[("model", &model)]);
        let fixed = plans::fixed_cost(&session.db, &provider.name)?;
        if !fixed.is_null() {
            let fields = [("tokens:,", &*texts.number(fixed["tokens"].as_i64()?)), ("n", &fixed["n"].to_string())];
            about += &format!(" {} {}", theme.separator(), texts.with("cli_models_fixed_short", &fields));
        }
        out.extend(theme.wrap(&about, DETAIL_COLUMN, Tone::Muted));
        if matches!(provider.name.as_str(), "claude" | "codex") {
            out.extend(theme.wrap(texts.get(&format!("models_note_{}", provider.name)), DETAIL_COLUMN, Tone::Faint));
        }
    }
    if !families.is_empty() {
        out.extend([String::new(), theme.section(texts.get("cli_section_families"))]);
    }
    for (family, names) in &families {
        out.extend(theme.wrap(family, 2, Tone::Cream));
        out.extend(theme.wrap(names, 4, Tone::Muted));
    }
    out.push(String::new());
    let count = texts.with("cli_models_summary", &[("installed", &installed.to_string()), ("total", &total.to_string())]);
    let hint = theme.style(texts.get("cli_models_refresh_hint"), Tone::Muted);
    let closing = format!("{}  {}  {hint}", theme.style(&count, Tone::Cream), theme.style("·", Tone::Faint));
    out.extend(theme.summary(&closing, Tone::Cream));
    Some(out.join("\n"))
}
