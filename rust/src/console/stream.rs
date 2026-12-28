//! Live single-attempt streaming for the interactive console, reusing `api::streams` and `tui::live::LiveAnswer`.
//!
//! Esc or Ctrl+C cancels only the running attempt via `store::request_cancel` + `run::INTERRUPTED`, terminates the
//! child process tree cleanly, leaves the task `cancelled` in SQLite, and keeps the console open.

use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::state::provider_label;
use crate::api::streams::{partial_output, supports_streaming};
use crate::commands::show;
use crate::send::run::{self, Attempt, Task};
use crate::send::store;
use crate::session::Session;
use crate::term::{Icon, Theme, Tone};
use crate::tui::keys::KeySource;
use crate::tui::live::LiveAnswer;

/// Concise footer printed under one streamed attempt (`1.2 s · 120 in / 45 out`).
/// Matches `chorastra.console._attempt_footer`.
pub fn attempt_footer(status: &str, duration_s: Option<f64>, usage_json: &str, session: &Session, theme: &Theme) -> String {
    let mut parts = if status == "succeeded" { Vec::new() } else { vec![session.status(status)] };
    if let Some(secs) = duration_s {
        parts.push(format!("{secs:.1} s"));
    }
    let usage: Map<String, Value> = serde_json::from_str(usage_json).unwrap_or_default();
    let input = usage.get("input_total").and_then(Value::as_i64);
    let output = usage.get("output").and_then(Value::as_i64);
    if input.is_some() || output.is_some() {
        let in_s = session.texts.number(input.unwrap_or(0));
        let out_s = session.texts.number(output.unwrap_or(0));
        parts.push(session.texts.with("console_usage_in_out", &[("input:,", &in_s), ("output:,", &out_s)]));
    }
    let sep = format!(" {} ", theme.separator());
    parts.join(&sep)
}

/// Run one attempt in a worker thread while rendering partial Markdown output live.
/// Esc or Ctrl+C cancels the attempt cleanly without terminating the console.
#[cfg_attr(not(test), expect(dead_code, reason = "used by console send once wired"))]
#[expect(clippy::too_many_arguments, reason = "carries session, attempt, terminal stream, and optional key watcher")]
pub fn stream_single_attempt<K: KeySource, W: Write>(
    session: &Session,
    task: &Task<'_>,
    attempt: &Attempt<'_>,
    home: &Path,
    out: &mut W,
    theme: &Theme,
    is_tty: bool,
    mut keys: Option<&mut K>,
    lines_fn: &dyn Fn() -> usize,
) {
    let live = is_tty && theme.has_color();
    let provider = attempt.client.provider.name.as_str();
    let can_stream = supports_streaming(session, home, provider);
    let icon = theme.icon(if attempt.client.provider.commercial { Icon::Paid } else { Icon::Local });
    let _ = writeln!(out, "\n  {icon} {}", theme.bold(provider_label(provider), Tone::BrassBright));
    let _ = out.flush();

    let done = AtomicBool::new(false);
    let gate = Mutex::new(false);
    let wake = Condvar::new();
    let mut cancelled = false;
    let mut shown = String::new();
    let started = Instant::now();
    let has_keys = keys.is_some();

    let mut answer = LiveAnswer::with_lines(&mut *out, theme, live, 2, lines_fn);
    let received = || if can_stream { partial_output(session, home, provider, attempt.id) } else { String::new() };

    if let Some(k) = keys.as_deref_mut() {
        let _ = k.start(false);
    }

    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            run::all(task, std::slice::from_ref(attempt));
            done.store(true, Ordering::Release);
            let mut flag = gate.lock().unwrap_or_else(PoisonError::into_inner);
            *flag = true;
            wake.notify_all();
        });

        while !done.load(Ordering::Acquire) {
            let guard = gate.lock().unwrap_or_else(PoisonError::into_inner);
            if !*guard {
                let _ = wake.wait_timeout(guard, Duration::from_millis(80));
            }
            if done.load(Ordering::Acquire) {
                break;
            }
            let text = received();
            let fresh = text.strip_prefix(&shown).unwrap_or("");
            if !fresh.is_empty() {
                shown.push_str(fresh);
            }
            let elapsed = started.elapsed();
            let state_key = if shown.is_empty() { "console_thinking" } else { "console_writing" };
            let secs = format!("{} s", elapsed.as_secs());
            let mut bits = vec![session.texts.get(state_key).to_owned(), secs];
            if has_keys {
                bits.push(session.texts.get("console_esc_cancels").to_owned());
            }
            let sep = format!(" {} ", theme.separator());
            let status_line = format!("  {} {}", theme.spinner(elapsed), theme.style(&bits.join(&sep), Tone::Muted));
            if live || !fresh.is_empty() {
                let _ = answer.write(fresh, &status_line);
            }
            let key_cancel = keys.as_deref_mut().is_some_and(KeySource::poll_cancel);
            if key_cancel || run::INTERRUPTED.load(Ordering::Relaxed) {
                cancelled = true;
                let _ = store::request_cancel(&session.db, task.id);
                run::INTERRUPTED.store(true, Ordering::Relaxed);
                let _ = answer.finish();
                break;
            }
        }
        let _ = worker.join();
    });

    if let Some(k) = keys {
        k.stop();
    }
    if cancelled {
        run::INTERRUPTED.store(false, Ordering::Relaxed);
        let _ = writeln!(out, "\n  {}", theme.style(session.texts.get("console_cancelled"), Tone::Warn));
        let _ = out.flush();
        return;
    }

    let row = session
        .db
        .query("SELECT status, duration_s, usage, output, error_class, error FROM attempts WHERE id=?", &[attempt.id.into()])
        .ok()
        .and_then(|mut rows| rows.pop());
    let (status, duration_s, usage, saved_output, err_class, err_text) = match &row {
        Some(r) if r.len() >= 6 => (r[0].text(), r[1].number(), r[2].text(), r[3].text(), r[4].text(), r[5].text()),
        _ => ("", None, "{}", "", "", ""),
    };

    let final_text = if saved_output.starts_with(&shown) { saved_output.to_owned() } else { received() };
    if let Some(tail) = final_text.strip_prefix(&shown)
        && !tail.is_empty()
    {
        let _ = answer.write(tail, "");
    }
    let _ = answer.finish();
    let wrote = answer.wrote;
    drop(answer);

    if status == "succeeded" && !wrote {
        let _ = writeln!(out, "  {}", theme.style(session.texts.get("console_stream_empty"), Tone::Muted));
    }
    if status != "succeeded" {
        let hint = show::hint(task.id, provider, err_class, err_text, session);
        let msg = hint.clone().unwrap_or_else(|| format!("[{err_class}] {err_text}").trim().to_owned());
        let tone = if hint.is_some() { Tone::Warn } else { Tone::Error };
        let _ = writeln!(out, "{}", theme.wrap(&msg, 2, tone).join("\n"));
    }
    let footer = attempt_footer(status, duration_s, usage, session, theme);
    let _ = writeln!(out, "\n  {}", theme.style(&footer, Tone::Faint));
    let _ = out.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::term::Color;

    #[test]
    fn attempt_footer_formats_succeeded_failed_and_usage() {
        let dir = std::env::temp_dir().join(format!("chorastra-stream-footer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open_or_create(&crate::config::database(&dir), 5000).unwrap();
        let session = Session { db, texts: crate::messages::Texts::of("en"), settings: serde_json::Map::new() };
        let th = Theme::new(Color::None, true, 80);

        let ok = attempt_footer("succeeded", Some(1.25), r#"{"input_total":120,"output":45}"#, &session, &th);
        assert!(ok.starts_with("1.2 s · ") || ok.starts_with("1.3 s · "), "{ok}");
        assert!(ok.contains("120") && ok.contains("45"), "{ok}");

        let err = attempt_footer("cancelled", Some(0.4), "{}", &session, &th);
        assert!(err.contains("0.4 s") && err.contains(&session.status("cancelled")), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
