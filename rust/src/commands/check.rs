//! `chorastra check`: whether everything is ready to work, without asking any model.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::models::by_time;
use super::quota::window_line;
use super::{model_name, print, report};
use crate::clock::now;
use crate::config::owner_rules;
use crate::db::Cell;
use crate::plans;
use crate::send::guard::Around;
use crate::send::process;
use crate::send::quota::Access;
use crate::session::Session;
use crate::setup::{CLIENTS, OLLAMA, PATIENCE, local_models, look, served};
use crate::term::{Icon, Row, Theme, Tone};
use crate::text::length;

const WEEK: f64 = 7.0 * 86_400.0;
const PARTS: [&str; 5] = ["db", "burst", "handoff", "memory", "quality"];

/// How the rows of the clients and their problems look.
const WARNED: Row = Row { name_width: 12, name_tone: Tone::Cream, detail_tone: Tone::Warn };
const ABSENT: Row = Row { name_width: 12, name_tone: Tone::Muted, detail_tone: Tone::Muted };

pub fn check(words: &[&str], home: &Path, plain: bool) -> Option<ExitCode> {
    if !words.is_empty() {
        return None;
    }
    let session = Session::open(home)?;
    let theme = Theme::for_stdout(plain);
    let around = Around::look(&session.db)?;
    let texts = session.texts;
    let models = local_models(&session)?;
    let excluded = owner_rules(home, "excluded_local_models")?;
    let ollama = || served(OLLAMA.url, OLLAMA.style, PATIENCE, &|name| excluded.contains(&name.to_lowercase()));
    let (found, detected) = std::thread::scope(|scope| {
        let detected = scope.spawn(ollama);
        (look(&models), detected.join().ok().flatten().unwrap_or_default())
    });

    let providers = plans::providers(&session, home)?;
    let mut warnings = 0;
    let (mut paid, mut ready_paid) = (Vec::new(), 0);
    for provider in providers.iter().filter(|provider| provider.commercial) {
        let name = model_name(&provider.name);
        let at = CLIENTS.iter().position(|(client, ..)| *client == provider.account)?;
        let (client, access, (_, login, install)) = (CLIENTS[at].0, found.clients[at], CLIENTS[at]);
        let is_missing = !plans::installed(client);
        let problem = if is_missing {
            let hint = if access == Access::Missing { install } else { texts.get("health_not_in_path") };
            Some((Icon::Off, hint, ABSENT))
        } else if around.is_inside(client) {
            Some((Icon::Warn, texts.get("health_self_call_blocked"), WARNED))
        } else if access == Access::SignedOut {
            Some((Icon::Warn, login, WARNED))
        } else if access == Access::NoPlan {
            Some((Icon::Off, texts.get("access_no_plan"), ABSENT))
        } else {
            None
        };
        if let Some((icon, detail, look)) = problem {
            warnings += 1;
            paid.extend(theme.row(&theme.icon(icon), name, detail, &look));
            continue;
        }
        let (now, reserve) = (now(), session.reserve()?);
        let since = plans::account(&session.db, &provider.account)?.map_or(0.0, |account| account.2);
        let plan = plans::plan(&session.db, provider, since, now)?;
        let is_low = plan.remaining.is_some_and(|left| left < reserve);
        // The switch of the client counts for all of its providers.
        let is_closed = access == Access::Open && !is_client_on(&session, &providers, client);
        if is_low || is_closed {
            warnings += 1;
        } else {
            ready_paid += 1;
        }
        let icon = theme.icon(if is_low || is_closed { Icon::Warn } else { Icon::Paid });
        let mut windows = plan.windows;
        by_time(&mut windows);
        if windows.is_empty() {
            let (key, tone) = if is_closed { ("paid_disabled", Tone::Warn) } else { ("cli_check_no_quota", Tone::Muted) };
            paid.push(theme.item(&icon, name, Tone::Cream, &theme.style(texts.get(key), tone)));
        }
        for (n, window) in windows.iter().enumerate() {
            let resets = window["resets_at"].as_str().filter(|at| !at.is_empty());
            let (label, left) = (window["window"].as_str()?, window["remaining"].as_f64()?);
            let mut line = window_line(label, left, resets, reserve, now, &session, &theme)?;
            if n > 0 {
                paid.push(theme.subitem(&line));
                continue;
            }
            if is_low || is_closed {
                let key = if is_closed { "paid_disabled" } else { "cli_check_in_reserve" };
                line += &(theme.dot() + &theme.style(texts.get(key), Tone::Warn));
            }
            paid.push(theme.item(&icon, name, Tone::Cream, &line));
        }
    }

    let (mut local, mut ready_local, mut launched) = (Vec::new(), 0, 0_usize);
    for provider in providers.iter().filter(|provider| !provider.commercial) {
        let launcher = plans::launcher(&session, home, &provider.name)?;
        let is_up = found.up.contains(&provider.name);
        let can_start = launcher.as_ref().is_some_and(|script| script.is_file());
        if is_up || can_start {
            ready_local += 1;
            launched += usize::from(launcher.is_some());
        } else {
            warnings += 1;
        }
        let (icon, key, name_tone, tone) = match (is_up, can_start) {
            (true, _) => (Icon::Local, "cli_check_ready", Tone::Cream, Tone::Cyan),
            (_, true) => (Icon::Off, "cli_check_off_ondemand", Tone::Muted, Tone::Muted),
            _ => (Icon::Off, "cli_check_off", Tone::Muted, Tone::Muted),
        };
        local.push(theme.item(&theme.icon(icon), &provider.name, name_tone, &theme.style(texts.get(key), tone)));
    }
    // The launched servers take turns, so they count as one.
    ready_local -= launched.saturating_sub(1);
    if !detected.is_empty() {
        let line = format!("{}: {}", texts.get("detected_ollama"), detected.join(", "));
        local.extend(theme.wrap(&line, 4, Tone::Muted));
    }

    let mut system = System::new(&session, &theme);
    system.look(&providers)?;
    warnings += system.warnings;
    let errors = system.errors;

    let mut out = vec![theme.header(texts.get("cli_check_title"), texts.get("cli_zero_tokens")), String::new()];
    for (title, lines) in [("cli_section_paid", paid), ("cli_section_local", local), ("cli_section_system", system.lines)] {
        if !lines.is_empty() {
            out.push(theme.section(texts.get(title)));
            out.extend(lines);
            out.push(String::new());
        }
    }
    let counts = [("paid", &*ready_paid.to_string()), ("local", &ready_local.to_string())];
    let mut closing = vec![theme.style(&texts.with("cli_check_summary_counts", &counts), Tone::Cream)];
    let counted = |kind: &str, count: usize| {
        let key = format!("cli_check_{kind}_{}", if count == 1 { "one" } else { "other" });
        texts.with(&key, &[("count", &count.to_string())])
    };
    if errors > 0 {
        closing.push(theme.style(&counted("errors", errors), Tone::Error));
    }
    if warnings > 0 {
        closing.push(theme.style(&counted("warnings", warnings), Tone::Warn));
    } else if errors == 0 {
        closing.push(theme.style(texts.get("cli_check_all_ok"), Tone::Cyan));
    }
    out.push(theme.last_line(&closing.join(&format!("  {}  ", theme.style("·", Tone::Faint)))));
    let printed = print(&out.join("\n"));
    Some(if errors > 0 { ExitCode::from(1) } else { printed })
}

fn is_client_on(session: &Session, providers: &[plans::Provider], client: &str) -> bool {
    providers.iter().any(|provider| provider.name == client && plans::is_on(session, provider))
}

/// The database and what is recorded in it.
struct System<'a> {
    session: &'a Session,
    theme: &'a Theme,
    width: usize,
    lines: Vec<String>,
    warnings: usize,
    errors: usize,
}

impl<'a> System<'a> {
    fn new(session: &'a Session, theme: &'a Theme) -> Self {
        let longest = PARTS.iter().map(|part| length(session.texts.get(&format!("health_what_{part}")))).max().unwrap_or(0);
        System { session, theme, width: (longest + 1).max(15), lines: Vec::new(), warnings: 0, errors: 0 }
    }

    fn say(&mut self, part: &str, detail: &str, icon: Icon) {
        let detail_tone = match icon {
            Icon::Warn => Tone::Warn,
            Icon::Error => Tone::Error,
            _ => Tone::Muted,
        };
        self.warnings += usize::from(detail_tone == Tone::Warn);
        self.errors += usize::from(detail_tone == Tone::Error);
        let look = Row { name_width: self.width, name_tone: Tone::Cream, detail_tone };
        let name = self.session.texts.get(&format!("health_what_{part}"));
        self.lines.extend(self.theme.row(&self.theme.icon(icon), name, detail, &look));
    }

    fn look(&mut self, providers: &[plans::Provider]) -> Option<()> {
        let Session { db, texts, settings } = self.session;
        let warned = |is_warned: bool| if is_warned { Icon::Warn } else { Icon::Local };
        let count = |sql: &str, fields: &[Cell]| Some(db.query(sql, fields).ok()?.first()?[0].int());

        match db.query("PRAGMA quick_check", &[]).ok()?.first()?[0].text() {
            "ok" => self.say("db", texts.get("cli_check_db_ok"), Icon::Local),
            detail => self.say("db", &texts.with("cli_check_db_err", &[("detail", detail)]), Icon::Error),
        }

        let number = |key: &str, usual: i64| settings.get(key).map_or(Some(usual), Value::as_i64);
        let (window, limit) = (number("burst_window_s", 600)?, number("burst_max_commercial", 15)?);
        let paid: Vec<String> = providers.iter().filter(|one| one.commercial).map(|one| format!("'{}'", one.name)).collect();
        let sql = format!("SELECT count(*) FROM attempts WHERE simulated=0 AND provider IN ({}) AND started_at>?", paid.join(","));
        let sent = count(&sql, &[Cell::Real(now() - window as f64)])?;
        let fields = [("count", &*sent.to_string()), ("limit", &limit.to_string()), ("mins", &(window.div_euclid(60)).to_string())];
        self.say("burst", &texts.with("health_burst_detail", &fields), warned(sent >= limit));

        let running = db.query("SELECT pid, owner_pid, status FROM attempts WHERE status IN ('running','starting')", &[]).ok()?;
        let lives = |row: &Vec<Cell>| {
            let id = row[usize::from(row[2].text() != "running")].int();
            id != 0 && u32::try_from(id).is_ok_and(|id| process::started(id).is_some())
        };
        let lost = running.iter().filter(|row| !lives(row)).count();
        if lost > 0 {
            self.say("handoff", &texts.count("health_orphans_detail", lost as i64), Icon::Warn);
        }
        let sql = "SELECT DISTINCT t.id FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE a.simulated=0 AND \
                   t.status IN ('partial','failed','waiting_quota') AND a.status IN ('failed','rate_limited','timeout',\
                   'interrupted') AND a.superseded_by IS NULL AND t.created_at>? AND json_extract(t.meta,'$.dismissed') IS NULL";
        let open = db.query(sql, &[Cell::Real(now() - WEEK)]).ok()?;
        if !open.is_empty() {
            let ids: Vec<&str> = open.iter().take(3).map(|row| row[0].text()).collect();
            let ids = format!(": {}", ids.join(", "));
            self.say("handoff", &texts.count_with("health_reassignable_detail", open.len() as i64, &[("ids", &ids)]), Icon::Warn);
        } else if lost == 0 {
            self.say("handoff", texts.get("cli_check_handoff_ok"), Icon::Local);
        }

        let proposed = count("SELECT count(*) FROM notes WHERE state='proposed'", &[])?;
        let blockers = count("SELECT count(*) FROM notes WHERE kind='blocker' AND closed_at IS NULL AND state='active'", &[])?;
        let fields = [("pending", &*proposed.to_string()), ("blockers", &blockers.to_string())];
        self.say("memory", &texts.with("health_memory_detail", &fields), warned(proposed > 0));

        let week = report::build(self.session, 7.into())?;
        let amount = |name: &str| week[name].to_string();
        let (accepted, rejected, open) = (amount("aceptadas"), amount("rechazadas"), amount("completadas_sin_revisar"));
        let fields = [("accepted", &*accepted), ("rejected", &rejected), ("unreviewed", &open), ("hint", "")];
        self.say("quality", &texts.with("health_quality_detail", &fields), warned(open != "0"));
        Some(())
    }
}
