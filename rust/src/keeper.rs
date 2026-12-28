//! What the app does by itself while it is open: close the work whose program is gone, and make the daily safety copy.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::clock::now;
use crate::copies;
use crate::db::{Cell, Db, Error};
use crate::messages::Texts;
use crate::send::process;
use crate::send::store::{self, Outcome};
use crate::session::Session;

const EVERY: Duration = Duration::from_secs(60);
const COPY_EVERY: Duration = Duration::from_secs(3600);
/// In seconds. An attempt that waits longer than this has nobody left to start it.
const LOST_IN_QUEUE: f64 = 1800.0;

/// Handle that wakes and stops the keeper thread on server shutdown.
pub struct Stop {
    signal: Arc<(Mutex<bool>, Condvar)>,
}

impl Stop {
    pub fn stop(&self) {
        let mut stopped = self.signal.0.lock().unwrap_or_else(PoisonError::into_inner);
        *stopped = true;
        self.signal.1.notify_all();
    }
}

/// Do it now and every minute, until stopped or the data folder is gone. A busy database or a full disk only means a later try.
pub fn keep(home: Arc<Path>) -> Stop {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let bg = Arc::clone(&signal);
    std::thread::spawn(move || {
        let mut copied: Option<Instant> = None;
        loop {
            if *bg.0.lock().unwrap_or_else(PoisonError::into_inner) || !home.is_dir() {
                break;
            }
            // An old database waits until the engine brings it up to date.
            if let Some(session) = Session::open(&home) {
                let _ = close_lost(&session.db, session.texts, now());
                if copied.is_none_or(|at| at.elapsed() >= COPY_EVERY) {
                    copied = Some(Instant::now());
                    let _ = copies::daily(&home);
                }
            }
            let guard = bg.0.lock().unwrap_or_else(PoisonError::into_inner);
            let (guard, _) = bg.1.wait_timeout_while(guard, EVERY, |stopped| !*stopped).unwrap_or_else(PoisonError::into_inner);
            if *guard {
                break;
            }
        }
    });
    Stop { signal }
}

/// Without this, a chat would seem to be working forever after the computer turns off in the middle of an answer.
fn close_lost(db: &Db, texts: &Texts, at: f64) -> Result<(), Error> {
    close_abandoned(db, texts)?;
    let sql = "SELECT a.id, a.task_id FROM attempts a WHERE a.status='queued' AND NOT EXISTS (SELECT 1 FROM attempts b WHERE \
               b.task_id=a.task_id AND b.status IN ('starting','running')) AND (SELECT max(ts) FROM events e WHERE \
               e.task_id=a.task_id) < ?";
    for row in db.query(sql, &[Cell::Real(at - LOST_IN_QUEUE)])? {
        store::finish(db, row[1].text(), row[0].text(), &lost(texts))?;
    }
    Ok(())
}

/// Close the attempts whose programs are gone, for example after a power cut. None is sent again by itself.
pub fn close_abandoned(db: &Db, texts: &Texts) -> Result<Vec<String>, Error> {
    let sql = "SELECT id, task_id, status, pid, owner_pid, started_at, (SELECT max(ts) FROM events e WHERE e.attempt_id=attempts.id \
               AND e.type='attempt.running') FROM attempts WHERE status IN ('running','starting')";
    let mut closed = Vec::new();
    for row in db.query(sql, &[])? {
        let is_running = row[2].text() == "running";
        let lives = |id: usize, seen: usize| is_ours(row[id].number(), row[seen].number(), process::started);
        // While it runs, one of the two is enough: the program that started it still has to save the answer.
        if lives(4, 5) || is_running && lives(3, 6) {
            continue;
        }
        let (attempt, task) = (row[0].text(), row[1].text());
        if store::take_from(db, attempt, row[2].text(), &row[3])? {
            store::finish(db, task, attempt, &lost(texts))?;
            closed.push(attempt.to_owned());
        }
    }
    Ok(closed)
}

fn lost(texts: &Texts) -> Outcome {
    Outcome { status: "interrupted", ..Outcome::failed("interrupted", texts.get("err_process_lost").to_owned()) }
}

/// Whether a process is still the one that was seen. A younger one only has the same number.
fn is_ours(id: Option<f64>, seen: Option<f64>, started: impl Fn(u32) -> Option<Option<f64>>) -> bool {
    let Some(start) = id.and_then(|id| started(id as u32)) else { return false };
    start.zip(seen).is_none_or(|(start, seen)| start <= seen + 5.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_that_is_used_again_is_another_process() {
        let started = |id| match id {
            1 => Some(Some(100.0)),
            2 => Some(None),
            _ => None,
        };
        for (id, seen, expected) in [
            (Some(1.0), Some(100.0), true),
            (Some(1.0), Some(96.0), true),
            (Some(1.0), Some(94.0), false),
            (Some(1.0), None, true),
            (Some(2.0), Some(1.0), true),
            (Some(3.0), Some(100.0), false),
            (None, Some(100.0), false),
        ] {
            assert_eq!(is_ours(id, seen, started), expected, "{id:?} {seen:?}");
        }
    }
}
