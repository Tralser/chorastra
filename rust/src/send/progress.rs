//! The line that shows, in a terminal, that the answer is on its way.

use std::io::{IsTerminal, Read, Seek, SeekFrom, Write, stderr};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::run::folder;
use crate::agent::events::{self, Steps};
use crate::messages::Texts;
use crate::term::{Theme, Tone, visible_len};

const BEAT: Duration = Duration::from_millis(250);

/// What is waited for.
#[derive(Clone, Copy, PartialEq)]
pub enum Work {
    Answer,
    /// Changes in some files.
    Files,
    Plan,
}

pub struct Progress<'a> {
    pub theme: &'a Theme,
    pub texts: &'static Texts,
    pub names: String,
    /// Whether some client sends its text little by little.
    pub streams: bool,
    pub home: &'a Path,
    pub attempts: &'a [String],
    pub work: Work,
}

impl Progress<'_> {
    /// Do the work while the line moves. Without a terminal there is no line.
    pub fn during<T>(&self, wanted: bool, work: impl FnOnce() -> T) -> T {
        if !wanted || !stderr().is_terminal() {
            return work();
        }
        let files: Vec<PathBuf> = self.attempts.iter().map(|id| folder(self.home, id).join("stream.jsonl")).collect();
        let (finished, told) = channel::<()>();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let (started, mut shown) = (Instant::now(), 0);
                let mut steps = Steps::of(files.first().filter(|_| self.work == Work::Files));
                loop {
                    let text = self
                        .theme
                        .truncate(&self.line(started.elapsed(), &files, steps.last()), self.theme.width.saturating_sub(1).max(20));
                    let cells = visible_len(&text);
                    let rest = " ".repeat(shown.max(cells) - cells);
                    let _ = write!(stderr(), "\r{text}{rest}");
                    shown = cells;
                    if told.recv_timeout(BEAT) != Err(RecvTimeoutError::Timeout) {
                        break;
                    }
                }
                let _ = write!(stderr(), "{}", self.theme.clear_line(shown));
            });
            let result = work();
            drop(finished);
            result
        })
    }

    fn line(&self, elapsed: Duration, files: &[PathBuf], step_now: Option<&str>) -> String {
        let (theme, texts) = (self.theme, self.texts);
        let tokens: i64 = files.iter().filter_map(|file| tokens_so_far(file)).sum();
        let mut parts = vec![
            theme.style(&self.names, Tone::Cream),
            theme.style(&texts.with("cli_progress_elapsed", &[("secs", &elapsed.as_secs().to_string())]), Tone::Muted),
        ];
        if let Some((step, total)) = step() {
            let fields = [("step", step.as_str()), ("total", total.as_str())];
            parts.push(theme.style(&texts.with("cli_progress_step", &fields), Tone::Brass));
        }
        let is_moving = self.streams || tokens > 0;
        let waiting = match self.work {
            Work::Files => "cli_progress_agent_running",
            Work::Plan => "cli_progress_planning",
            Work::Answer if is_moving => "cli_progress_waiting",
            Work::Answer => "cli_progress_waiting_full",
        };
        parts.push(theme.style(texts.get(waiting), Tone::Cyan));
        if let Some(step) = step_now {
            parts.push(theme.style(&events::plain(step, theme), Tone::Muted));
        } else if tokens > 0 {
            parts.push(theme.style(&texts.with("cli_progress_streaming", &[("tokens:,", &texts.number(tokens))]), Tone::Muted));
        } else if self.work == Work::Plan && !is_moving {
            parts.push(theme.style(texts.get("cli_progress_waiting_full"), Tone::Muted));
        }
        format!("  {} {}", theme.spinner(elapsed), parts.join(&theme.dot()))
    }
}

/// The step of a plan that this call is, as `2/5`.
fn step() -> Option<(String, String)> {
    let given = std::env::var("CHORASTRA_PROGRESS_STEP").ok()?;
    let (step, total) = given.trim().split_once('/')?;
    let (step, total): (u32, u32) = (step.trim().parse().ok()?, total.trim().parse().ok()?);
    (1..=total).contains(&step).then(|| (step.to_string(), total.to_string()))
}

/// The tokens of the last usage that a client wrote, if any.
fn tokens_so_far(file: &Path) -> Option<i64> {
    const TAIL: u64 = 16_384;
    let mut file = std::fs::File::open(file).ok()?;
    let length = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL))).ok()?;
    let mut raw = Vec::new();
    file.take(TAIL).read_to_end(&mut raw).ok()?;
    String::from_utf8_lossy(&raw).lines().rev().find_map(tokens_in)
}

fn tokens_in(line: &str) -> Option<i64> {
    let event: Value = serde_json::from_str(line).ok()?;
    let usage = [event.get("usage"), event.get("message").and_then(|message| message.get("usage"))];
    let usage = usage.into_iter().flatten().find(|usage| usage.is_object())?;
    let keys = ["input_tokens", "output_tokens", "cache_read_input_tokens", "cache_read_tokens"];
    let total: f64 = keys.iter().filter_map(|key| usage.get(key)?.as_f64()).sum();
    Some(total as i64).filter(|&total| total > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_come_from_the_event_or_its_message() {
        assert_eq!(tokens_in("{\"usage\":{\"input_tokens\":3,\"output_tokens\":4}}"), Some(7));
        assert_eq!(tokens_in("{\"message\":{\"usage\":{\"cache_read_input_tokens\":9}}}"), Some(9));
        assert!(["", "x", "[]", "{\"usage\":{}}", "{\"usage\":4}"].iter().all(|line| tokens_in(line).is_none()));
    }
}
