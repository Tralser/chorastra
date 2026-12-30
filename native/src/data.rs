//! What the window shows, read again in the background whenever it may have changed, so that drawing never waits for the disk.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};

use crate::api::{self, Surroundings};
use crate::db::Db;
use crate::messages::Texts;
use crate::server::access::AccessCache;

const EVERY: Duration = Duration::from_millis(1200);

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
    pub provider: String,
    pub model: String,
    pub state: State,
    pub seconds: Option<f64>,
    pub said: String,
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

#[derive(Clone, PartialEq, Default)]
pub struct Shown {
    pub chats: Vec<Chat>,
    pub open: Option<(String, String)>,
    pub turns: Vec<Turn>,
    pub trouble: Option<String>,
}

pub struct Reader {
    shown: Arc<Mutex<Arc<Shown>>>,
    wanted: Sender<(String, String)>,
}

impl Reader {
    pub fn start(home: PathBuf, wake: impl Fn() + Send + 'static) -> Self {
        let shown = Arc::new(Mutex::new(Arc::new(Shown::default())));
        let (wanted, asked) = channel();
        let place = Arc::clone(&shown);
        std::thread::spawn(move || keep_reading(&home, &asked, &place, &wake));
        Self { shown, wanted }
    }

    pub fn shown(&self) -> Arc<Shown> {
        self.shown.lock().map_or_else(|lock| Arc::clone(&lock.into_inner()), |now| Arc::clone(&now))
    }

    pub fn open(&self, chat: &Chat) {
        let _ = self.wanted.send((chat.project.clone(), chat.session.clone()));
    }
}

fn keep_reading(home: &Path, asked: &Receiver<(String, String)>, place: &Mutex<Arc<Shown>>, wake: &dyn Fn()) {
    let around = Alone { home: home.to_path_buf(), access: AccessCache::default() };
    let (mut open, mut last) = (None, None);
    loop {
        let now = look(&around, &mut open);
        if last.as_ref() != Some(&now) {
            if let Ok(mut place) = place.lock() {
                *place = Arc::new(now.clone());
            }
            last = Some(now);
            wake();
        }
        match asked.recv_timeout(EVERY) {
            Ok(chat) => open = Some(asked.try_iter().last().unwrap_or(chat)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn look(around: &Alone, open: &mut Option<(String, String)>) -> Shown {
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
        Some(Ok(list)) => (turns_of(&list), None),
        Some(Err(why)) => (Vec::new(), Some(why)),
        None => (Vec::new(), None),
    };
    Shown { chats, open: open.clone(), turns, trouble }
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
    let said = [text(&attempt["output"]), text(&attempt["error"])];
    Answer {
        provider: text(&attempt["provider"]),
        model: text(&attempt["model"]),
        state: match attempt["status"].as_str().unwrap_or_default() {
            "running" | "starting" | "queued" => State::Working,
            "succeeded" | "completed" => State::Done,
            _ => State::Failed,
        },
        seconds: attempt["duration_s"].as_f64(),
        said: said.into_iter().find(|said| !said.is_empty()).unwrap_or_default(),
    }
}

/// This window asks nothing of the clients nor of the local models.
struct Alone {
    home: PathBuf,
    access: AccessCache,
}

impl Surroundings for Alone {
    fn home(&self) -> &Path {
        &self.home
    }

    fn news(&self) -> Arc<Value> {
        Arc::new(json!({}))
    }

    fn changed(&self, _: &Db, _: &str, _: f64) -> Option<bool> {
        None
    }

    fn access(&self) -> &AccessCache {
        &self.access
    }
}
