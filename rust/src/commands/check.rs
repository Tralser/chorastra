//! `chorastra check`: whether everything is ready to work, without asking any model.

use std::path::Path;
use std::process::ExitCode;

use serde_json::Value;

use super::models::by_time;
use super::quota::window_line;
use super::{model_name, print, report};
use crate::clock::now;
use crate::config::owner_rules_checked;
use crate::db::Cell;
use crate::outcome::{Answer, OrUnexpected, Stop};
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

pub fn check(words: &[&str], home: &Path, plain: bool) -> Answer<ExitCode> {
    if !words.is_empty() {
        return Err(Stop::unexpected());
    }
    let session = Session::open_checked(home)?;
    let theme = Theme::for_stdout(plain);
    let around = Around::above()?;
    let texts = session.texts;
    let models = local_models(&session).or_unexpected()?;
    let excluded = owner_rules_checked(home, "excluded_local_models")?;
    let ollama = || served(OLLAMA.url, OLLAMA.style, PATIENCE, &|name| excluded.contains(&name.to_lowercase()));
    let (found, detected) = std::thread::scope(|scope| {
        let detected = scope.spawn(ollama);
        (look(&models), detected.join().ok().flatten().unwrap_or_default())
    });

    let providers = plans::providers(&session, home).or_unexpected()?;
    let mut warnings = 0;
    let (mut paid, mut ready_paid) = (Vec::new(), 0);
    for provider in providers.iter().filter(|provider| provider.commercial) {
        let name = model_name(&provider.name);
        let at = CLIENTS.iter().position(|(client, ..)| *client == provider.account).or_unexpected()?;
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
        let (now, reserve) = (now(), session.reserve().or_unexpected()?);
        let since = plans::account(&session.db, &provider.account).or_unexpected()?.map_or(0.0, |account| account.2);
        let plan = plans::plan(&session.db, provider, since, now).or_unexpected()?;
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
            let (label, left) = (window["window"].as_str().or_unexpected()?, window["remaining"].as_f64().or_unexpected()?);
            let mut line = window_line(label, left, resets, reserve, now, &session, &theme).or_unexpected()?;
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
        let launcher = plans::launcher_checked(&session, home, &provider.name)?;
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

    let mut facts = system(&session, &providers).or_unexpected()?;
    let is_handed = |fact: &Fact| fact.part == "handoff" && fact.state == State::Good;
    if let Some(at) = facts.iter().position(is_handed) {
        if facts.iter().any(|fact| fact.part == "handoff" && fact.state != State::Good) {
            facts.remove(at);
        } else {
            facts[at].detail = texts.get("cli_check_handoff_ok").to_owned();
        }
    }
    let count = |state: State| facts.iter().filter(|fact| fact.state == state).count();
    warnings += count(State::Warned);
    let errors = count(State::Wrong);
    let named = |part: &str| texts.get(&format!("health_what_{part}"));
    let width = (PARTS.iter().map(|part| length(named(part))).max().unwrap_or(0) + 1).max(15);
    let show = |fact: &Fact| {
        let (icon, detail_tone) = match fact.state {
            State::Good => (Icon::Local, Tone::Muted),
            State::Warned => (Icon::Warn, Tone::Warn),
            State::Wrong => (Icon::Error, Tone::Error),
        };
        let look = Row { name_width: width, name_tone: Tone::Cream, detail_tone };
        theme.row(&theme.icon(icon), named(fact.part), &fact.detail, &look)
    };
    let known: Vec<String> = facts.iter().flat_map(show).collect();

    let mut out = vec![theme.header(texts.get("cli_check_title"), texts.get("cli_zero_tokens")), String::new()];
    for (title, lines) in [("cli_section_paid", paid), ("cli_section_local", local), ("cli_section_system", known)] {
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
    Ok(if errors > 0 { ExitCode::from(1) } else { printed })
}

fn is_client_on(session: &Session, providers: &[plans::Provider], client: &str) -> bool {
    providers.iter().any(|provider| provider.name == client && plans::is_on(session, provider))
}

/// Whether a part of the system is well.
#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Good,
    Warned,
    Wrong,
}

impl State {
    pub fn warned(is_warned: bool) -> Self {
        if is_warned { State::Warned } else { State::Good }
    }
}

/// What is known about one part of the system.
pub struct Fact {
    pub part: &'static str,
    pub state: State,
    pub detail: String,
}

/// The database and what is recorded in it. The abandoned attempts are only told when there are some.
pub fn system(session: &Session, providers: &[plans::Provider]) -> Option<Vec<Fact>> {
    let Session { db, texts, settings } = session;
    let count = |sql: &str, fields: &[Cell]| Some(db.query(sql, fields).ok()?.first()?[0].int());
    let mut facts = Vec::new();
    let mut say = |part, state, detail| facts.push(Fact { part, state, detail });

    match db.query("PRAGMA quick_check", &[]).ok()?.first()?[0].text() {
        "ok" => say("db", State::Good, texts.get("cli_check_db_ok").to_owned()),
        detail => say("db", State::Wrong, texts.with("cli_check_db_err", &[("detail", detail)])),
    }

    let number = |key: &str, usual: i64| settings.get(key).map_or(Some(usual), Value::as_i64);
    let (window, limit) = (number("burst_window_s", 600)?, number("burst_max_commercial", 15)?);
    let paid: Vec<String> = providers.iter().filter(|one| one.commercial).map(|one| format!("'{}'", one.name)).collect();
    let sql = format!("SELECT count(*) FROM attempts WHERE simulated=0 AND provider IN ({}) AND started_at>?", paid.join(","));
    let sent = count(&sql, &[Cell::Real(now() - window as f64)])?;
    let fields = [("count", &*sent.to_string()), ("limit", &limit.to_string()), ("mins", &(window.div_euclid(60)).to_string())];
    say("burst", State::warned(sent >= limit), texts.with("health_burst_detail", &fields));

    let running = db.query("SELECT pid, owner_pid, status FROM attempts WHERE status IN ('running','starting')", &[]).ok()?;
    let lives = |row: &Vec<Cell>| {
        let id = row[usize::from(row[2].text() != "running")].int();
        id != 0 && u32::try_from(id).is_ok_and(|id| process::started(id).is_some())
    };
    let lost = running.iter().filter(|row| !lives(row)).count();
    if lost > 0 {
        say("handoff", State::Warned, texts.count("health_orphans_detail", lost as i64));
    }
    let sql = "SELECT DISTINCT t.id FROM tasks t JOIN attempts a ON a.task_id=t.id WHERE a.simulated=0 AND \
               t.status IN ('partial','failed','waiting_quota') AND a.status IN ('failed','rate_limited','timeout',\
               'interrupted') AND a.superseded_by IS NULL AND t.created_at>? AND json_extract(t.meta,'$.dismissed') IS NULL";
    let open = db.query(sql, &[Cell::Real(now() - WEEK)]).ok()?;
    let ids: Vec<&str> = open.iter().take(3).map(|row| row[0].text()).collect();
    let ids = if ids.is_empty() { String::new() } else { format!(": {}", ids.join(", ")) };
    let detail = texts.count_with("health_reassignable_detail", open.len() as i64, &[("ids", &ids)]);
    say("handoff", State::warned(!open.is_empty()), detail);

    let proposed = count("SELECT count(*) FROM notes WHERE state='proposed'", &[])?;
    let blockers = count("SELECT count(*) FROM notes WHERE kind='blocker' AND closed_at IS NULL AND state='active'", &[])?;
    let fields = [("pending", &*proposed.to_string()), ("blockers", &blockers.to_string())];
    say("memory", State::warned(proposed > 0), texts.with("health_memory_detail", &fields));

    let week = report::build(session, 7.into())?;
    let amount = |name: &str| week[name].to_string();
    let (accepted, rejected, open) = (amount("aceptadas"), amount("rechazadas"), amount("completadas_sin_revisar"));
    let fields = [("accepted", &*accepted), ("rejected", &rejected), ("unreviewed", &open), ("hint", "")];
    say("quality", State::warned(open != "0"), texts.with("health_quality_detail", &fields));
    Some(facts)
}
