//! Console opening banner, Planetarium orbit emblem, quota summary row, grouped help, and plain prompt.

use std::path::Path;

use serde_json::Value;

use super::state::{ConsoleState, local_profiles, mode_label, provider_label, providers_label};
use super::{COMMANDS, KEYS_HELP};
use crate::clock::now;
use crate::commands::quota::window_label;
use crate::engine;
use crate::plans;
use crate::server::access::AccessCache;
use crate::session::Session;
use crate::term::{Icon, Row, Theme, Tone, visible_len};

/// Draw the Chorastra orbit: a ring, its core, and one bright planet (14 cells by 7 rows).
/// Matches `chorastra.console._orbit_emblem` pixel-for-pixel in both Unicode Braille and ASCII fallback.
pub fn orbit_emblem(theme: &Theme) -> Vec<String> {
    if !theme.has_unicode() {
        return vec![
            "    .-----.   ".into(),
            format!("  .'       {}  ", theme.bold("O", Tone::BrassBright)),
            " /           \\".into(),
            format!("|      {}      ", theme.bold("@", Tone::Cream)),
            " \\           /".into(),
            "  '.       .' ".into(),
            "    '-----'   ".into(),
        ];
    }
    const SIZE: usize = 28;
    const CENTER: f64 = 13.5;
    const PLANET: (f64, f64) = (CENTER + 8.9, CENTER - 8.9);
    const BITS: [[u32; 2]; 4] = [[0x01, 0x08], [0x02, 0x10], [0x04, 0x20], [0x40, 0x80]];

    let mut rows = Vec::with_capacity(SIZE / 4);
    for cy in 0..(SIZE / 4) {
        let mut row = String::new();
        for cx in 0..(SIZE / 2) {
            let mut mask = 0u32;
            let mut tone = Tone::Brass;
            for (dy, bit_row) in BITS.iter().enumerate() {
                for (dx, &bit) in bit_row.iter().enumerate() {
                    let x = (cx * 2 + dx) as f64;
                    let y = (cy * 4 + dy) as f64;
                    let to_planet = ((x - PLANET.0).powi(2) + (y - PLANET.1).powi(2)).sqrt();
                    let radius = ((x - CENTER).powi(2) + (y - CENTER).powi(2)).sqrt();
                    if to_planet <= 3.3 {
                        mask |= bit;
                        tone = Tone::BrassBright;
                    } else if to_planet > 5.2 && ((radius - 12.4).abs() <= 0.9 || radius <= 3.4) {
                        mask |= bit;
                        if radius <= 3.4 {
                            tone = Tone::Cream;
                        }
                    }
                }
            }
            if mask != 0
                && let Some(ch) = char::from_u32(0x2800 + mask)
            {
                row.push_str(&theme.style(&ch.to_string(), tone));
            } else {
                row.push(' ');
            }
        }
        rows.push(row);
    }
    rows
}

/// Instant config-only summary of configured local model profiles (no network blocking).
fn local_summary(session: &Session, home: &Path, theme: &Theme) -> (String, bool) {
    let rows = local_profiles(session, home);
    if rows.is_empty() {
        return (theme.style(session.texts.get("console_no_local"), Tone::Muted), false);
    }
    let mut parts: Vec<String> =
        rows.iter().take(3).map(|(name, _)| format!("{} {}", theme.icon(Icon::Local), theme.style(name, Tone::Cream))).collect();
    if rows.len() > 3 {
        parts.push(theme.style(&format!("+{}", rows.len() - 3), Tone::Muted));
    }
    let sep = format!(" {} ", theme.style(&theme.separator(), Tone::Faint));
    (parts.join(&sep), true)
}

/// Read-only 0-token summary of paid clients reusing `plans::plan` (no subprocesses).
fn paid_summary(session: &Session, home: &Path, access: Option<&AccessCache>, theme: &Theme) -> (String, bool) {
    let texts = session.texts;
    if session.settings.get("allow_commercial") != Some(&Value::Bool(true)) {
        return (theme.style(texts.get("console_no_paid_enabled"), Tone::Muted), false);
    }
    let Some(providers) = plans::providers(session, home) else {
        return (theme.style(texts.get("console_no_paid_ready"), Tone::Muted), false);
    };
    let reserve = session.reserve().unwrap_or(5.0);
    let current_time = now();
    let mut parts = Vec::new();
    let mut any_ready = false;
    for name in ["codex", "claude", "agy"] {
        let Some(provider) = providers.iter().find(|p| p.name == name) else { continue };
        if !provider.client.is_none_or(plans::installed) || plans::is_off(session, name) {
            continue;
        }
        let label = provider_label(name);
        if let Some(state) = access.and_then(|cache| cache.reported(&provider.account)) {
            parts.push(format!(
                "{} {} {}",
                theme.icon(Icon::Off),
                theme.style(label, Tone::Muted),
                theme.style(texts.get(&format!("access_{state}")), Tone::Faint)
            ));
            continue;
        }
        any_ready = true;
        let since = plans::account(&session.db, &provider.account).flatten().map_or(0.0, |a| a.2);
        let windows = plans::plan(&session.db, provider, since, current_time).map(|p| p.windows).unwrap_or_default();
        let min_rem = windows.iter().filter_map(|w| w["remaining"].as_f64()).reduce(f64::min);
        if let Some(least) = min_rem {
            let pct = least.round_ties_even() as i64;
            let tone = theme.quota_tone(pct as f64, reserve);
            let icon = theme.icon(if tone == Tone::Cyan { Icon::Paid } else { Icon::Warn });
            parts.push(format!("{icon} {} {}", theme.style(label, Tone::Cream), theme.style(&format!("{pct}%"), tone)));
        } else {
            parts.push(format!("{} {}", theme.icon(Icon::Paid), theme.style(label, Tone::Cream)));
        }
    }
    if parts.is_empty() {
        return (theme.style(texts.get("console_no_paid_ready"), Tone::Muted), false);
    }
    let sep = format!(" {} ", theme.style(&theme.separator(), Tone::Faint));
    (parts.join(&sep), any_ready)
}

/// What is left of each plan, window by window: `Claude 74% 5 h, 96% week`. Empty without readings.
/// Matches `chorastra.console.quota_row`.
#[expect(dead_code, reason = "used by the console live status row in the next step")]
pub fn quota_row(session: &Session, home: &Path, names: &[&str], access: Option<&AccessCache>, theme: &Theme) -> String {
    let Some(providers) = plans::providers(session, home) else { return String::new() };
    let reserve = session.reserve().unwrap_or(5.0);
    let current_time = now();
    let comma = theme.style(", ", Tone::Faint);
    let mut parts = Vec::new();
    for &name in names {
        let Some(provider) = providers.iter().find(|p| p.name == name) else { continue };
        let label = provider_label(name);
        if let Some(state) = access.and_then(|cache| cache.reported(&provider.account)) {
            let text = format!("{label} {}", session.texts.get(&format!("access_{state}")));
            parts.push(theme.style(&text, Tone::Faint));
            continue;
        }
        let since = plans::account(&session.db, &provider.account).flatten().map_or(0.0, |a| a.2);
        let windows = plans::plan(&session.db, provider, since, current_time).map(|p| p.windows).unwrap_or_default();
        let mut left = Vec::new();
        for win in &windows {
            let Some(pct) = win["remaining"].as_f64() else { continue };
            let Some(win_name) = win["window"].as_str() else { continue };
            let tone = theme.quota_tone(pct, reserve);
            let num_tone = if tone == Tone::Cyan { Tone::Cream } else { tone };
            let short = window_label(win_name, session);
            left.push(format!("{} {}", theme.style(&format!("{pct:.0}%"), num_tone), theme.style(&short, Tone::Faint)));
        }
        if !left.is_empty() {
            parts.push(format!("{} {}", theme.style(label, Tone::Muted), left.join(&comma)));
        }
    }
    parts.join(&theme.dot())
}

/// Render the opening view: orbit emblem, ready models, and where the conversation is (0 tokens, instant).
/// Matches `chorastra.console.render_banner`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the console loop and /clear command in the next step"))]
pub fn render_banner(state: &ConsoleState, session: &Session, home: &Path, access: Option<&AccessCache>, theme: &Theme) -> String {
    let texts = session.texts;
    let (paid, paid_ready) = paid_summary(session, home, access, theme);
    let (local, local_ready) = local_summary(session, home, theme);
    let label_keys = ["local_label", "console_label_paid", "console_label_project", "console_label_folder"];
    let label_w = 2 + label_keys.iter().map(|k| visible_len(texts.get(k))).max().unwrap_or(0);
    let fact = |key: &str, value: &str| {
        let name = texts.get(key);
        let pad = " ".repeat(label_w.saturating_sub(visible_len(name)));
        format!("{}{pad}{value}", theme.style(name, Tone::Muted))
    };
    let folder = match &state.folder {
        Some(path) => theme.style(path, Tone::Cream),
        None => theme.style(texts.get("console_no_folder"), Tone::Faint),
    };
    let where_now = format!("{}{}{}", theme.bold(&state.project, Tone::Cream), theme.dot(), theme.style(&state.session, Tone::Muted));
    let version = engine::version().unwrap_or_default();
    let facts = [
        format!("{}  {}", theme.bold("Chorastra", Tone::BrassBright), theme.style(&version, Tone::Faint)),
        theme.style(texts.get("console_banner_tagline"), Tone::Muted),
        String::new(),
        fact("local_label", &local),
        fact("console_label_paid", &paid),
        fact("console_label_project", &where_now),
        fact("console_label_folder", &folder),
    ];
    let width = theme.width.saturating_sub(1).min(100);
    let rows: Vec<String> = if width >= 64 {
        orbit_emblem(theme).into_iter().zip(facts).map(|(art, text)| format!("  {art}   {text}")).collect()
    } else {
        facts.into_iter().map(|text| format!("  {text}")).collect()
    };
    let mut lines = vec![String::new()];
    lines.extend(rows.into_iter().map(|row| theme.truncate(row.trim_end(), width)));
    lines.push(String::new());
    if paid_ready || local_ready {
        lines.extend(theme.wrap(texts.get("console_ready_tip"), 2, Tone::Muted));
    } else {
        lines.extend(theme.summary(texts.get("console_setup_tip"), Tone::Warn));
    }
    lines.join("\n")
}

/// Render the keys and grouped slash commands, matching `chorastra.console.render_help_box`.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the console /help command in the next step"))]
pub fn render_help_box(session: &Session, theme: &Theme) -> String {
    let texts = session.texts;
    let look = Row { name_width: 12, name_tone: Tone::Cyan, detail_tone: Tone::Cream };
    let mut lines = vec![String::new(), theme.section(texts.get("console_help_keys"))];
    for &(key, desc) in KEYS_HELP {
        lines.extend(theme.row(" ", key, texts.get(desc), &look));
    }
    for &(section, group) in COMMANDS {
        lines.push(String::new());
        lines.push(theme.section(texts.get(section)));
        for &(cmd, arg, desc, _) in group {
            let full = if arg.is_empty() { cmd.to_owned() } else { format!("{cmd} {arg}") };
            lines.extend(theme.row(" ", &full, texts.get(desc), &look));
        }
    }
    lines.join("\n")
}

/// Build the one-line prompt used when the interactive editor is unavailable.
#[cfg_attr(not(test), expect(dead_code, reason = "used by the console plain-input fallback in the next step"))]
pub fn format_prompt(state: &ConsoleState, session: &Session, theme: &Theme) -> String {
    let parts = [
        theme.style(&format!("{}/{}", state.project, state.session), Tone::Muted),
        theme.style(&mode_label(&state.mode, session), Tone::Brass),
        theme.style(&providers_label(&state.providers), Tone::Cyan),
    ];
    format!("  {} {} ", parts.join(&theme.dot()), theme.bold("›", Tone::BrassBright))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::term::Color;

    #[test]
    fn orbit_emblem_is_14_by_7_in_unicode_and_ascii() {
        let uni = orbit_emblem(&Theme::new(Color::Full, true, 80));
        assert_eq!(uni.len(), 7);
        assert!(uni.iter().all(|row| visible_len(row) == 14));
        let asc = orbit_emblem(&Theme::new(Color::None, false, 80));
        assert_eq!(asc.len(), 7);
        assert!(asc[1].contains('O') && asc[3].contains('@'));
    }

    #[test]
    fn banner_and_help_render_across_widths_and_languages() {
        let dir = std::env::temp_dir().join(format!("chorastra-console-banner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = crate::db::Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        let session = Session { db, texts: crate::messages::Texts::of("es"), settings: serde_json::Map::new() };
        let state = ConsoleState::default();

        for width in [60, 80, 120] {
            let th = Theme::new(Color::None, true, width);
            let banner = render_banner(&state, &session, &dir, None, &th);
            assert!(banner.contains("Chorastra"));
            assert!(banner.lines().all(|line| visible_len(line) <= width));
            let help = render_help_box(&session, &th);
            assert!(help.contains("/mode") && help.contains("Shift+Tab"));
        }
        let prompt = format_prompt(&state, &session, &Theme::new(Color::None, false, 80));
        assert!(prompt.contains("general/main") && prompt.ends_with("> "));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
