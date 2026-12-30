//! What the window shows, read again in the background whenever it may have changed, so that drawing never waits for the disk.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::api::{self, ApiAnswer, Surroundings, requests, streams};
use crate::commands::show::without_proposals;
use crate::db::Db;
use crate::messages::Texts;
use crate::server::access::AccessCache;
use crate::server::commands;
use crate::server::http::Response;
use crate::server::live::Live;
use crate::server::readiness::LocalReadiness;

const EVERY: Duration = Duration::from_millis(1200);
/// While somebody answers, what they write is read more often.
const LIVELY: Duration = Duration::from_millis(250);
const VOICES_EVERY: Duration = Duration::from_secs(4);

#[derive(Clone, PartialEq, Eq, Default)]
pub struct Chat {
    pub project: String,
    pub session: String,
    pub title: String,
    pub turns: i64,
    pub pinned: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Working,
    Done,
    Failed,
}

#[derive(Clone, PartialEq)]
pub struct Answer {
    pub id: String,
    pub provider: String,
    pub model: String,
    pub state: State,
    /// The text for what happened when it did not end well.
    pub ending: &'static str,
    pub seconds: Option<f64>,
    pub said: String,
}

impl Turn {
    pub fn is_working(&self) -> bool {
        self.answers.iter().any(|answer| answer.state == State::Working)
    }
}

#[derive(Clone, PartialEq)]
pub struct Turn {
    pub id: String,
    pub at: f64,
    pub asked: String,
    /// The turns of one duel are one column of the score.
    pub duel: Option<String>,
    pub answers: Vec<Answer>,
}

/// Someone who can answer.
#[derive(Clone, PartialEq, Default)]
pub struct Voice {
    pub name: String,
    pub is_paid: bool,
    /// The part of the quota that is left, from 0 to 100, where it is known.
    pub left: Option<f64>,
    pub model: String,
    /// The text that says why it cannot answer now.
    pub trouble: Option<&'static str>,
}

/// What to ask, to whom and where.
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub project: String,
    pub session: String,
    pub text: String,
    /// Nobody chosen is Chorastra's own choice.
    pub to: Vec<String>,
}

#[derive(Clone, PartialEq, Default)]
pub struct Shown {
    /// The data folder has been read once.
    pub is_read: bool,
    pub voices: Vec<Voice>,
    pub chats: Vec<Chat>,
    pub open: Option<(String, String)>,
    pub turns: Vec<Turn>,
    pub trouble: Option<String>,
}

pub struct Reader {
    shown: Arc<Mutex<Arc<Shown>>>,
    wanted: Sender<(String, String)>,
    home: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    pub is_hidden: Arc<AtomicBool>,
}

impl Reader {
    pub fn start(home: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let shown = Arc::new(Mutex::new(Arc::new(Shown::default())));
        let (wanted, asked) = channel();
        let (place, wake, is_hidden) =
            (Arc::clone(&shown), Arc::new(wake) as Arc<dyn Fn() + Send + Sync>, Arc::new(AtomicBool::new(false)));
        let (own, wakes, hidden) = (home.clone(), Arc::clone(&wake), Arc::clone(&is_hidden));
        std::thread::spawn(move || keep_reading(&own, &asked, &place, &*wakes, &hidden));
        Self { shown, wanted, home, wake, is_hidden }
    }

    pub fn shown(&self) -> Arc<Shown> {
        self.shown.lock().map_or_else(|lock| Arc::clone(&lock.into_inner()), |now| Arc::clone(&now))
    }

    pub fn open(&self, project: &str, session: &str) {
        let _ = self.wanted.send((project.to_owned(), session.to_owned()));
    }

    /// Send a question. It goes on by itself, also when the window closes; the answer here is whether it was accepted.
    pub fn send(&self, question: &Question) -> Receiver<Result<(), String>> {
        let to = if question.to.is_empty() { vec!["auto".to_owned()] } else { question.to.clone() };
        let asked = json!({"prompt": question.text, "providers": to, "project": question.project, "session": question.session});
        self.act(question.clone(), asked, |home, asked| commands::launch(home, &requests::ask(home, asked)?))
    }

    pub fn stop(&self, project: &str, session: &str, task: &str) -> Receiver<Result<(), String>> {
        let place = Question { project: project.into(), session: session.into(), text: String::new(), to: Vec::new() };
        self.act(place, json!({"task": task}), |home, asked| commands::run(home, &requests::cancel(home, asked)?))
    }

    fn act(
        &self,
        place: Question,
        asked: Value,
        run: fn(&Path, &Map<String, Value>) -> ApiAnswer<Response>,
    ) -> Receiver<Result<(), String>> {
        let (said, answer) = channel();
        let (home, wake, wanted) = (self.home.clone(), Arc::clone(&self.wake), self.wanted.clone());
        std::thread::spawn(move || {
            let done = asked.as_object().map(|asked| run(&home, asked));
            let texts = Texts::of(crate::config::language(&home));
            let done = match done {
                Some(Ok(response)) if response.status < 400 => Ok(()),
                Some(Ok(response)) => Err(reason(&response)),
                Some(Err(why)) => Err(why.why(texts)),
                None => Ok(()),
            };
            let _ = wanted.send((place.project, place.session)); // read it again at once
            let _ = said.send(done);
            wake();
        });
        answer
    }
}

/// What a command said when it did not go well.
fn reason(response: &Response) -> String {
    let said: Value = serde_json::from_slice(&response.body).unwrap_or_default();
    said["out"].as_str().or_else(|| said["error"].as_str()).unwrap_or_default().to_owned()
}

fn keep_reading(home: &Path, asked: &Receiver<(String, String)>, place: &Mutex<Arc<Shown>>, wake: &dyn Fn(), hidden: &AtomicBool) {
    crate::db::prepare_home(home);
    let access = Arc::new(AccessCache::default());
    let live = Live::new(home, Arc::new(LocalReadiness::default()), Arc::clone(&access));
    let around = Around { home: home.to_path_buf(), access, live };
    let (mut open, mut last, mut voices, mut voices_at) = (None, None::<Shown>, Vec::new(), None::<Instant>);
    loop {
        if voices_at.is_none_or(|at| at.elapsed() > VOICES_EVERY) && !(hidden.load(Ordering::Relaxed) && voices_at.is_some()) {
            // The chats do not wait for the first reading, which asks the local models whether they are there.
            if last.is_some() {
                around.live.heartbeat();
                voices = voices_of(&around);
                voices_at = Some(Instant::now());
            }
        }
        let now = Shown { voices: voices.clone(), ..look(&around, &mut open) };
        let is_first = last.is_none();
        let is_lively = now.turns.iter().any(Turn::is_working);
        if last.as_ref() != Some(&now) {
            if let Ok(mut place) = place.lock() {
                *place = Arc::new(now.clone());
            }
            last = Some(now);
            wake();
        }
        let patience = if is_first {
            Duration::ZERO
        } else if is_lively {
            LIVELY
        } else {
            EVERY
        };
        match asked.recv_timeout(patience) {
            Ok(chat) => open = Some(asked.try_iter().last().unwrap_or(chat)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn look(around: &Around, open: &mut Option<(String, String)>) -> Shown {
    let texts = Texts::of(crate::config::language(&around.home));
    let ask = |path: &str, chat: &(String, String)| {
        let field = |name: &str| match name {
            "project" => Some(chat.0.clone()),
            "session" => Some(chat.1.clone()),
            _ => None,
        };
        api::read(around, path, &field).map_err(|error| error.why(texts))
    };
    let chats = match ask("/api/sessions", &Default::default()) {
        Ok(list) => chats_of(&list),
        Err(why) => return Shown { trouble: Some(why), ..Shown::default() },
    };
    if open.is_none() {
        *open = chats.first().map(|chat| (chat.project.clone(), chat.session.clone()));
    }
    let (turns, trouble) = match open.as_ref().map(|chat| ask("/api/session", chat)) {
        Some(Ok(list)) => (follow(around, turns_of(&list)), None),
        Some(Err(why)) => (Vec::new(), Some(why)),
        None => (Vec::new(), None),
    };
    Shown { is_read: true, chats, open: open.clone(), turns, trouble, voices: Vec::new() }
}

/// The turns, with what those who are still answering have written until now.
fn follow(around: &Around, mut turns: Vec<Turn>) -> Vec<Turn> {
    if !turns.iter().any(Turn::is_working) {
        return turns;
    }
    let Ok(session) = api::open_session(&around.home) else { return turns };
    for turn in turns.iter_mut().filter(|turn| turn.is_working()) {
        let Ok(live) = streams::question(&session, &around.home, &turn.id) else { continue };
        for part in live["attempts"].as_array().map(Vec::as_slice).unwrap_or_default() {
            if let Some(answer) = turn.answers.iter_mut().find(|answer| part["id"] == answer.id.as_str() && answer.state == State::Working)
            {
                answer.said = without_proposals(&text(&part["text"]));
            }
        }
    }
    turns
}

/// Who can answer: the clients that are installed and the local models.
fn voices_of(around: &Around) -> Vec<Voice> {
    let Ok(state) = api::read(around, "/api/state", &|_| None) else { return Vec::new() };
    let list = state["providers"].as_array().map(Vec::as_slice).unwrap_or_default();
    let installed = list.iter().filter(|voice| voice["installed"].as_bool().unwrap_or_default());
    let mut voices: Vec<Voice> = installed
        .map(|voice| {
            let trouble = match voice["access"].as_str() {
                Some("signed_out") => Some("access_signed_out_help"),
                Some(_) => Some("access_no_plan_help"),
                None if voice["local_ready"] == false && voice["exclusive_local"] != true => Some("model_pref_offline"),
                None => None,
            };
            Voice {
                name: text(&voice["name"]),
                is_paid: voice["commercial"].as_bool().unwrap_or_default(),
                left: voice["remaining"].as_f64(),
                model: text(&voice["default_model"]),
                trouble,
            }
        })
        .collect();
    voices.sort_by_key(|voice| !voice.is_paid);
    voices
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_owned()
}

/// The chats that are neither archived nor in the trash.
fn chats_of(list: &Value) -> Vec<Chat> {
    let list = list.as_array().or_else(|| list["sessions"].as_array()).map(Vec::as_slice).unwrap_or_default();
    let here = list.iter().filter(|chat| text(&chat["estado"]).is_empty());
    here.map(|chat| {
        let session = text(&chat["session"]);
        let first = text(&chat["recent"][0]["objective"]);
        let title = [text(&chat["title"]), first.lines().next().unwrap_or_default().to_owned(), session.clone()];
        Chat {
            project: text(&chat["project"]),
            session,
            title: title.into_iter().find(|title| !title.is_empty()).unwrap_or_default(),
            turns: chat["n"].as_i64().unwrap_or_default(),
            pinned: chat["pinned"].as_bool().unwrap_or_else(|| chat["pinned"].as_i64().is_some_and(|pinned| pinned != 0)),
        }
    })
    .collect()
}

fn turns_of(list: &Value) -> Vec<Turn> {
    let list = list.as_array().or_else(|| list["turns"].as_array()).map(Vec::as_slice).unwrap_or_default();
    let turn = |turn: &Value| Turn {
        id: text(&turn["id"]),
        at: turn["created_at"].as_f64().unwrap_or_default(),
        asked: text(&turn["objective"]),
        duel: turn["orq"]["duel"].as_str().map(str::to_owned),
        answers: turn["attempts"].as_array().map(Vec::as_slice).unwrap_or_default().iter().map(answer_of).collect(),
    };
    list.iter().map(turn).collect()
}

fn answer_of(attempt: &Value) -> Answer {
    let said = [without_proposals(&text(&attempt["output"])), text(&attempt["error"])];
    Answer {
        id: text(&attempt["id"]),
        provider: text(&attempt["provider"]),
        model: text(&attempt["model"]),
        state: match attempt["status"].as_str().unwrap_or_default() {
            "running" | "starting" | "queued" => State::Working,
            "succeeded" | "completed" => State::Done,
            _ => State::Failed,
        },
        ending: match attempt["status"].as_str().unwrap_or_default() {
            "cancelled" => "stopped",
            "rate_limited" | "waiting_quota" => "out_of_quota",
            _ => "failed_short",
        },
        seconds: attempt["duration_s"].as_f64(),
        said: said.into_iter().find(|said| !said.is_empty()).unwrap_or_default(),
    }
}

/// What the program knows of its clients and local models. Asking them costs no tokens.
struct Around {
    home: PathBuf,
    access: Arc<AccessCache>,
    live: Live,
}

impl Surroundings for Around {
    fn home(&self) -> &Path {
        &self.home
    }

    fn news(&self) -> Arc<Value> {
        self.live.news(&self.home)
    }

    fn changed(&self, db: &Db, task: &str, updated_at: f64) -> Option<bool> {
        self.live.changed(db, &self.home, task, updated_at)
    }

    fn access(&self) -> &AccessCache {
        &self.access
    }
}
