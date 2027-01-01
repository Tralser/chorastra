//! What the window shows, read again in the background whenever it may have changed, so that drawing never waits for the disk.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use crate::acts;
use crate::agent::deal::Mark;
use crate::agent::events;
use crate::api::{self, Surroundings, later, requests, streams};
use crate::commands::ask_audit;
use crate::commands::show::without_proposals;
use crate::commands::today;
use crate::config;
use crate::connections::{self, Connection};
use crate::db::Db;
use crate::json::is_set;
use crate::messages::Texts;
use crate::permissions;
use crate::send::files::Rules;
use crate::send::web;
use crate::server::access::AccessCache;
use crate::server::later::LaterSender;
use crate::server::live::Live;
use crate::server::readiness::LocalReadiness;
use crate::session::Session;
use crate::system;
use crate::voice;

const EVERY: Duration = Duration::from_millis(1200);
/// While somebody answers, what they write is read more often.
const LIVELY: Duration = Duration::from_millis(250);
const VOICES_EVERY: Duration = Duration::from_secs(4);
/// The last things that an agent did, which is what the window shows while it works.
const STEPS: usize = 6;

#[derive(Clone, PartialEq, Default)]
pub struct Chat {
    pub project: String,
    pub session: String,
    pub title: String,
    pub turns: i64,
    pub pinned: bool,
    /// Whether it was archived or thrown away. Neither loses anything.
    pub away: Option<Away>,
    /// It has a message that has not gone out yet.
    pub is_waiting: bool,
    /// When something last happened in it.
    pub last: f64,
}

/// Something that waits for the user, in any chat.
#[derive(Clone, PartialEq, Debug)]
pub struct Todo {
    pub place: (String, String),
    /// Empty for a message that did not go out.
    pub task: String,
    pub text: String,
    pub at: f64,
    pub need: Need,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Need {
    /// A plan with so many steps to approve.
    Plan(i64),
    /// Changes to review, and whether the tests pass with them.
    Changes(Option<bool>),
    Duel,
    /// Who did not answer, and the text that says why.
    Failed {
        who: String,
        why: &'static str,
    },
    Unsent,
    /// How many things a model wants to be remembered.
    Memory(i64),
}

/// Something that is being answered now, in any chat.
#[derive(Clone, PartialEq, Debug)]
pub struct Busy {
    pub place: (String, String),
    pub task: String,
    pub text: String,
    pub who: String,
    pub since: Option<f64>,
}

/// Who answered on a day, and how many times.
#[derive(Clone, PartialEq, Debug)]
pub struct Day {
    pub day: i64,
    pub voices: Vec<(String, i64)>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Today {
    pub waiting: Vec<Todo>,
    /// The ones that wait and are not in the list.
    pub more: i64,
    pub working: Vec<Busy>,
    pub days: Vec<Day>,
}

/// One window of a plan that is paid for.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Span {
    pub name: String,
    /// The part that is left, from 0 to 100.
    pub left: f64,
    pub renews: Option<f64>,
    /// How many minutes ago it was read.
    pub age: i64,
    /// The part that would be left now with an even pace.
    pub even: Option<f64>,
    /// When it ends at this pace, if it does.
    pub out_at: Option<f64>,
    /// The part that would be lost at this pace.
    pub spare: Option<f64>,
}

/// A message that goes out by itself when its time comes.
#[derive(Clone, PartialEq, Debug)]
pub struct Later {
    pub id: i64,
    pub project: String,
    pub session: String,
    pub text: String,
    pub at: f64,
    /// The provider whose spare quota it waits for.
    pub spare: Option<String>,
    /// Why it could not go out. It waits until the user says what to do.
    pub trouble: Option<String>,
}

/// A message to use again, with the fields that are filled each time.
#[derive(Clone, PartialEq, Debug)]
pub struct Template {
    pub name: String,
    pub body: String,
    pub fields: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Away {
    Archived,
    Trash,
}

/// Something that a model wants to be remembered in the project.
#[derive(Clone, PartialEq, Debug)]
pub struct Proposal {
    pub id: i64,
    pub kind: String,
    pub text: String,
    /// Nothing until the user decides.
    pub is_kept: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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
    /// It is reading pages of the web.
    pub is_looking: bool,
    /// The text that says what to do about what went wrong, where it is known. What it said is then the detail.
    pub help: Option<&'static str>,
    /// Somebody else could answer it: it had no quota, or its service failed.
    pub can_pass: bool,
    /// The tokens that went in, the ones of them that were kept from before, and the ones that came out.
    pub tokens: [f64; 3],
    /// What was looked at in it, as the program keeps it.
    pub seal: Value,
    /// What it did in other programs, in order.
    pub calls: Value,
    pub verdict: Option<Verdict>,
}

/// Whether an answer was of use, and who says so when it was not the user.
#[derive(Clone, PartialEq, Debug)]
pub struct Verdict {
    pub is_good: bool,
    pub by: Option<String>,
}

#[derive(Clone, PartialEq, Default)]
pub struct Plan {
    /// Empty until the orchestrator answers.
    pub steps: Vec<Step>,
    pub risks: String,
    /// The orchestrator answered, but without steps.
    pub is_empty: bool,
    pub approved_at: Option<f64>,
    /// The folder where its steps already work.
    pub has_folder: bool,
    /// One of its steps is being done, or the next one is about to start.
    pub is_running: bool,
    /// Only the last plan of a chat can go on.
    pub is_last: bool,
}

impl Plan {
    /// The steps that can still be run: the ones that failed and the ones that wait.
    pub fn left(&self) -> Vec<i64> {
        let is_left = |step: &&Step| step.trouble.is_none() && matches!(step.state, None | Some(State::Failed));
        self.steps.iter().filter(is_left).map(|step| step.n).collect()
    }
}

#[derive(Clone, PartialEq)]
pub struct Step {
    pub n: i64,
    pub executor: String,
    pub task: String,
    /// It changes files, and does not only answer.
    pub edits: bool,
    /// Why it cannot be done.
    pub trouble: Option<String>,
    /// Nothing until it starts.
    pub state: Option<State>,
    /// How many letters of what it did went to the steps after it.
    pub passed: i64,
}

impl Turn {
    pub fn is_working(&self) -> bool {
        self.answers.iter().any(|answer| answer.state == State::Working)
    }
}

/// The checks of a task, which somebody wrote before the work.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Deal {
    pub checks: Vec<DealCheck>,
    /// Who does the work once the user accepts them. Empty when it is the one of the turn.
    pub doer: String,
    /// The checks that Chorastra did not take.
    pub left_out: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DealCheck {
    pub says: String,
    pub code: String,
    /// How it ended, once the work was looked at.
    pub mark: Option<Mark>,
    /// Why whoever did the work says that the check is wrong.
    pub doubt: Option<String>,
    /// What it said when it failed.
    pub said: String,
}

#[derive(Clone, PartialEq)]
pub struct Turn {
    pub id: String,
    pub at: f64,
    pub asked: String,
    /// The user asked it, and it can be asked again in another way.
    pub is_question: bool,
    /// It comes from the chat that this one is a branch of.
    pub is_inherited: bool,
    /// It is about the answers of another turn.
    pub review: Option<About>,
    /// It worked in a copy of a folder, and left changes to review.
    pub is_agent: bool,
    /// It only proposed what to do, and waits for leave to do it.
    pub is_proposal: bool,
    /// What the work has to fulfil. Without checks, somebody is writing them.
    pub deal: Option<Deal>,
    /// The text for what became of its changes.
    pub fate: Option<&'static str>,
    /// The turn whose copy it went on with.
    pub goes_on: Option<String>,
    /// The turns of one duel are one column of the score.
    pub duel: Option<String>,
    pub plan: Option<Plan>,
    /// The step of a plan that it does, and how many there are.
    pub step: Option<(i64, usize)>,
    pub answers: Vec<Answer>,
    pub proposals: Vec<Proposal>,
    pub sent: Sent,
}

/// What Chorastra sent with a question, and why to whom.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sent {
    /// The rules of the project that chose.
    pub rules: Vec<String>,
    /// How many turns of the chat, about how many tokens, and with how much memory of them.
    pub history: Option<(usize, i64, String)>,
    pub notes_of: Option<String>,
    pub pieces: Option<i64>,
    /// Whose data it is.
    pub data: String,
    pub effort: String,
    /// Somebody else has to check the answer, and has not yet.
    pub is_audit_pending: bool,
    /// Why nobody could check it.
    pub audit_trouble: Option<String>,
    /// The programs that the answer could use, or nothing.
    pub connections: Value,
    /// Where each picture is kept, with its name.
    pub pictures: Vec<Value>,
}

/// What a model did with the answers of a turn.
#[derive(Clone, PartialEq, Debug)]
pub struct About {
    pub turn: String,
    /// It looks for errors, and does not put the answers together.
    pub is_critique: bool,
    /// Whether it found the answer good, where it says so in a line of its own.
    pub passes: Option<bool>,
}

/// Someone who can answer.
#[derive(Clone, PartialEq, Default)]
pub struct Voice {
    pub name: String,
    pub is_paid: bool,
    /// The part of the quota that is left, from 0 to 100, where it is known.
    pub left: Option<f64>,
    /// The one that answers when the user does not choose another, where it is known.
    pub model: String,
    /// The ones to choose from.
    pub models: Vec<String>,
    /// The text that says why it cannot answer now.
    pub trouble: Option<&'static str>,
    /// It can work in a folder.
    pub is_agent: bool,
    /// Its place when Chorastra chooses the agent. Without one, it is not chosen.
    pub turn: Option<f64>,
    /// The part of its week that would be lost unused at this pace, from 0 to 100.
    pub unused: Option<f64>,
    /// When it has quota again, where it is known.
    pub renews: Option<f64>,
    pub spans: Vec<Span>,
    /// Nobody has said whose account it is.
    pub is_unconfirmed: bool,
    /// So little is left that it only answers when it is asked for.
    pub is_reserve: bool,
    /// Its quota has to be read again before Chorastra chooses it.
    pub needs_reading: bool,
    /// Why its quota could not be read.
    pub misread: Option<String>,
    /// The tokens that every call costs, before the question.
    pub fixed: Option<f64>,
    /// How many times it was called in the last week.
    pub calls: i64,
}

impl Voice {
    /// Its client cannot answer, even if the user wants to pay.
    pub fn is_away(&self) -> bool {
        self.trouble.is_some_and(|trouble| trouble != "paid_disabled")
    }

    /// What is left of its quota, while it says something.
    pub fn known_left(&self) -> Option<f64> {
        self.left.filter(|_| !self.is_away())
    }
}

#[derive(Clone, PartialEq, Default)]
pub struct Shown {
    /// The data folder has been read once.
    pub is_read: bool,
    pub voices: Vec<Voice>,
    pub chats: Vec<Chat>,
    /// The chats that were archived or thrown away.
    pub away: Vec<Chat>,
    pub open: Option<(String, String)>,
    /// Whether the agents of the open project write without proposing first.
    pub edits: bool,
    pub turns: Vec<Turn>,
    pub today: Today,
    /// The messages of every chat that have not gone out.
    pub later: Vec<Later>,
    /// The templates of the open project.
    pub templates: Vec<Template>,
    /// The skills that a message can name, and what each one is for.
    pub skills: Vec<(String, String)>,
    /// Whom the user chose last in the open project, for each way of working.
    pub remembered: Map<String, Value>,
    /// Who works in the open project.
    pub crew: Crew,
    /// The programs that a message of the open project can use.
    pub connections: Vec<Connection>,
    /// Whether the links of each answer are visited.
    pub visits_links: bool,
    pub trouble: Option<String>,
}

/// Who works in a project: the ones that can orchestrate, in their order, and the ones that execute.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Crew {
    pub chain: Vec<String>,
    pub executors: Vec<String>,
}

impl Crew {
    /// Who would work now: one that cannot gives way to the next. What the project says stays as it is.
    pub fn able(&self, voices: &[Voice]) -> Self {
        // Until the voices are read, nobody is known to be away.
        let can = |name: &String| voices.is_empty() || voices.iter().any(|voice| voice.name == *name && voice.trouble.is_none());
        let (mut chain, away): (Vec<String>, Vec<String>) = self.chain.iter().cloned().partition(can);
        chain.extend(away);
        let mut executors: Vec<String> = self.executors.iter().filter(|name| can(name)).cloned().collect();
        if executors.is_empty() {
            executors.clone_from(&self.executors);
        }
        Self { chain, executors }
    }

    pub fn first(&self) -> Option<&String> {
        self.chain.first()
    }
}

/// How to tell that something ended, as the user wants it, and the chat that they asked for from there.
#[derive(Default)]
pub struct Bell {
    /// Over the other programs, while the user is in one of them.
    pub tells: AtomicBool,
    /// With the note of whoever answered.
    pub sings: AtomicBool,
    /// Read the answers of the open chat aloud.
    pub reads: AtomicBool,
    /// The window had the keyboard the last time that it was drawn, which it is not while it is minimized.
    pub is_here: AtomicBool,
    pressed: Mutex<Option<(String, String)>>,
    /// When a phone last looked, so that what it sees is not old because the window is hidden.
    far: Mutex<Option<Instant>>,
}

impl Bell {
    /// The chat of the notice that was pressed.
    pub fn answered(&self) -> Option<(String, String)> {
        self.pressed.lock().ok()?.take()
    }

    fn is_on(&self) -> bool {
        self.is_far() || [&self.tells, &self.sings, &self.reads].iter().any(|one| one.load(Ordering::Relaxed))
    }

    fn is_far(&self) -> bool {
        self.far.lock().is_ok_and(|at| at.is_some_and(|at| at.elapsed() < Duration::from_secs(60)))
    }

    /// Tell what is not being done any more.
    fn ring(self: &Arc<Self>, home: &Path, before: &[Busy], shown: &Shown, wake: &Arc<dyn Fn() + Send + Sync>) {
        let texts = Texts::of(crate::config::language(home));
        let ended: Vec<&Busy> = before.iter().filter(|one| !shown.today.working.iter().any(|now| now.task == one.task)).collect();
        if ended.is_empty() {
            return;
        }
        if self.reads.load(Ordering::Relaxed) {
            // Only what was asked in the chat that is seen, and one after another is too much: the first answer.
            let turn = shown.turns.iter().find(|turn| turn.is_question && ended.iter().any(|one| one.task == turn.id));
            if let Some(answer) = turn.and_then(|turn| turn.answers.iter().find(|answer| !answer.said.is_empty())) {
                let wake = wake.clone();
                voice::read(home, &answer.id, &answer.said, &answer.provider, move || wake());
            }
        }
        // A note would end what is being read.
        if self.sings.load(Ordering::Relaxed) && voice::reading().is_none() {
            let parts = crate::score::cast(texts, shown);
            let line = |who: &str| parts.iter().position(|part| part.name == who).map_or(2, |at| crate::score::line_of(at, parts.len()));
            let lines: Vec<_> = ended.iter().map(|one| line(&one.who)).collect();
            system::play(crate::song::chime(&lines));
        }
        let is_away = system::is_elsewhere(self.is_here.load(Ordering::Relaxed));
        if !self.tells.load(Ordering::Relaxed) || !is_away {
            return;
        }
        let mut told: Vec<&str> = Vec::new();
        for one in ended {
            // Several may answer the same question.
            if told.contains(&one.task.as_str()) {
                continue;
            }
            told.push(&one.task);
            let need = shown.today.waiting.iter().find(|todo| todo.task == one.task);
            let ending = need.map_or_else(|| texts.get("complete").to_owned(), |todo| crate::agenda::about(texts, &todo.need));
            let (bell, wake, place) = (Arc::clone(self), Arc::clone(wake), one.place.clone());
            system::notify(format!("Chorastra: {ending}"), one.text.chars().take(140).collect(), move || {
                if let Ok(mut pressed) = bell.pressed.lock() {
                    *pressed = Some(place);
                }
                wake();
            });
        }
    }
}

pub struct Reader {
    shown: Arc<Mutex<Arc<Shown>>>,
    /// The chat to open, or nothing to read the same one again.
    asked: Sender<Option<(String, String)>>,
    home: PathBuf,
    wake: Arc<dyn Fn() + Send + Sync>,
    pub is_hidden: Arc<AtomicBool>,
    pub bell: Arc<Bell>,
    /// What each client said of its account.
    pub access: Arc<AccessCache>,
    /// It sends what was left for later, while the window is open.
    pub later: Arc<LaterSender>,
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.later.stop();
    }
}

impl Reader {
    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn start(home: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Self {
        let shown = Arc::new(Mutex::new(Arc::new(Shown::default())));
        let (sender, asked) = channel();
        let (place, wake, is_hidden) =
            (Arc::clone(&shown), Arc::new(wake) as Arc<dyn Fn() + Send + Sync>, Arc::new(AtomicBool::new(false)));
        let (own, wakes, hidden) = (home.clone(), Arc::clone(&wake), Arc::clone(&is_hidden));
        let (access, bell) = (Arc::new(AccessCache::default()), Arc::new(Bell::default()));
        let (known, rung) = (Arc::clone(&access), Arc::clone(&bell));
        let later = LaterSender::start(home.clone(), Arc::clone(&access));
        std::thread::spawn(move || {
            crate::db::prepare_home(&own);
            let live = Live::new(&own, Arc::new(LocalReadiness::default()), Arc::clone(&access));
            keep_reading(&Around { home: own, access, live }, &asked, &place, &wakes, &hidden, &rung);
        });
        Self { shown, asked: sender, home, wake, is_hidden, bell, access: known, later }
    }

    pub fn shown(&self) -> Arc<Shown> {
        self.shown.lock().map_or_else(|lock| Arc::clone(&lock.into_inner()), |now| Arc::clone(&now))
    }

    pub fn open(&self, project: &str, session: &str) {
        let _ = self.asked.send(Some((project.to_owned(), session.to_owned())));
    }

    /// The same for whoever looks from a phone.
    pub fn far(&self) -> Far {
        Far {
            home: self.home.clone(),
            shown: Arc::clone(&self.shown),
            access: Arc::clone(&self.access),
            bell: Arc::clone(&self.bell),
            asked: self.asked.clone(),
            later: Arc::clone(&self.later),
        }
    }

    /// Do something in a thread of its own. Then the open chat is read again at once.
    pub fn act(&self, run: impl FnOnce(&Path) -> acts::Answer + Send + 'static) -> Receiver<acts::Answer> {
        let (said, answer) = channel();
        let (home, wake, asked) = (self.home.clone(), Arc::clone(&self.wake), self.asked.clone());
        std::thread::spawn(move || {
            let done = run(&home);
            let _ = asked.send(None);
            let _ = said.send(done);
            wake();
        });
        answer
    }
}

/// What a phone sees and does, which has nothing to do with the chat that the window has open.
#[derive(Clone)]
pub struct Far {
    pub home: PathBuf,
    shown: Arc<Mutex<Arc<Shown>>>,
    access: Arc<AccessCache>,
    bell: Arc<Bell>,
    asked: Sender<Option<(String, String)>>,
    pub later: Arc<LaterSender>,
}

impl Far {
    pub fn shown(&self) -> Arc<Shown> {
        if let Ok(mut far) = self.bell.far.lock() {
            *far = Some(Instant::now());
        }
        self.shown.lock().map_or_else(|lock| Arc::clone(&lock.into_inner()), |now| Arc::clone(&now))
    }

    /// What was said in a chat, with what is being written now.
    pub fn turns(&self, project: &str, session: &str, steps: &mut Steps) -> Result<Vec<Turn>, String> {
        let field = |name: &str| match name {
            "project" => Some(project.to_owned()),
            "session" => Some(session.to_owned()),
            _ => None,
        };
        let list = api::read(self, "/api/session", &field).map_err(|error| error.why(Texts::of(config::language(&self.home))))?;
        Ok(follow(&self.home, turns_of(&list), steps))
    }

    /// Who works in a project, among the ones that can.
    pub fn crew(&self, project: &str, voices: &[Voice]) -> Crew {
        crew_of(&self.home, project).able(voices)
    }

    /// Something was just done: the window reads it at once.
    pub fn tell(&self) {
        let _ = self.asked.send(None);
    }
}

impl Surroundings for Far {
    fn home(&self) -> &Path {
        &self.home
    }

    fn news(&self) -> Arc<Value> {
        Arc::default()
    }

    fn changed(&self, _: &Db, _: &str, _: f64) -> Option<bool> {
        None
    }

    fn access(&self) -> &AccessCache {
        &self.access
    }
}

fn keep_reading(
    around: &Around,
    asked: &Receiver<Option<(String, String)>>,
    place: &Mutex<Arc<Shown>>,
    wake: &Arc<dyn Fn() + Send + Sync>,
    hidden: &AtomicBool,
    bell: &Arc<Bell>,
) {
    let (mut open, mut last, mut voices, mut today, mut voices_at) = (None, None::<Shown>, Vec::new(), Today::default(), None::<Instant>);
    let (mut steps, mut today_at) = (Steps::new(), Instant::now());
    loop {
        let is_quiet = hidden.load(Ordering::Relaxed) && !bell.is_on(); // a hidden window still tells what ends
        if voices_at.is_none_or(|at| at.elapsed() > VOICES_EVERY) && !(is_quiet && voices_at.is_some()) {
            // The chats do not wait for the first reading, which asks the local models whether they are there.
            if last.is_some() {
                around.live.heartbeat();
                voices = voices_of(around);
                today = today_of(around);
                voices_at = Some(Instant::now());
            }
        } else if bell.is_on() && !today.working.is_empty() && today_at.elapsed() > EVERY {
            (today, today_at) = (today_of(around), Instant::now()); // so that the end is told at once
        }
        let mut now = Shown { voices: voices.clone(), today: today.clone(), ..look(around, &mut open, &mut steps) };
        now.crew = now.crew.able(&voices);
        if bell.is_on() && now.is_read {
            let before = last.as_ref().map(|last| last.today.working.as_slice()).unwrap_or_default();
            bell.ring(&around.home, before, &now, wake);
        }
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
            Ok(chat) => {
                today = today_of(around); // something was just done
                if let Some(chat) = std::iter::once(chat).chain(asked.try_iter()).flatten().last() {
                    open = Some(chat);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// How far the file of each agent was read, and the last things that it did.
pub type Steps = HashMap<String, (String, Vec<String>)>;

fn look(around: &Around, open: &mut Option<(String, String)>, steps: &mut Steps) -> Shown {
    let texts = Texts::of(crate::config::language(&around.home));
    let ask = |path: &str, chat: &(String, String)| {
        let field = |name: &str| match name {
            "project" => Some(chat.0.clone()),
            "session" => Some(chat.1.clone()),
            _ => None,
        };
        api::read(around, path, &field).map_err(|error| error.why(texts))
    };
    let (mut chats, away): (Vec<Chat>, Vec<Chat>) = match ask("/api/sessions", &Default::default()) {
        Ok(list) => chats_of(&list).into_iter().partition(|chat| chat.away.is_none()),
        Err(why) => return Shown { trouble: Some(why), ..Shown::default() },
    };
    let session = api::open_session(&around.home).ok();
    let later = session.as_ref().and_then(today::later).unwrap_or_default().into_iter().map(Value::Object);
    let later: Vec<Later> = later.map(|one| later_of(&one)).collect();
    mark_waiting(&mut chats, &away, &later);
    if open.is_none() {
        *open = chats.first().map(|chat| (chat.project.clone(), chat.session.clone()));
    }
    let (turns, trouble) = match open.as_ref().map(|chat| ask("/api/session", chat)) {
        Some(Ok(list)) => (follow(&around.home, turns_of(&list), steps), None),
        Some(Err(why)) => (Vec::new(), Some(why)),
        None => (Vec::new(), None),
    };
    let edits = open.as_ref().is_some_and(|(project, _)| {
        permissions::read(&around.home).is_some_and(|rules| permissions::of(&rules, project)["modo"] == "edicion")
    });
    let remembered = session.as_ref().zip(open.as_ref()).and_then(|(session, (project, _))| remembered(session, project));
    let visits_links = session.as_ref().is_some_and(|session| session.settings.get(crate::seal::LINKS) == Some(&Value::Bool(true)));
    let templates = session.zip(open.as_ref()).and_then(|(session, (project, _))| api::templates::list(&session, project).ok());
    let templates = templates.map(|list| templates_of(&list)).unwrap_or_default();
    let remembered = remembered.unwrap_or_default();
    let texts = Texts::of(config::language(&around.home));
    let skills = Rules::read(&around.home).map(|rules| crate::skills::all(&around.home, None, &rules, texts)).unwrap_or_default();
    let skills = skills.into_iter().map(|one| (one.name, one.about)).collect();
    let connections = open.as_ref().and_then(|(project, _)| connections::list(&around.home, project).ok()).unwrap_or_default();
    let crew = open.as_ref().map(|(project, _)| crew_of(&around.home, project)).unwrap_or_default();
    Shown {
        is_read: true,
        chats,
        away,
        open: open.clone(),
        edits,
        turns,
        later,
        templates,
        skills,
        remembered,
        crew,
        connections,
        visits_links,
        trouble,
        ..Shown::default()
    }
}

fn crew_of(home: &Path, project: &str) -> Crew {
    let roles = crate::plan::roles::Roles::of(home, project);
    roles.map(|roles| Crew { chain: roles.chain, executors: roles.executors }).unwrap_or_default()
}

fn remembered(session: &Session, project: &str) -> Option<Map<String, Value>> {
    let rows = session.db.query("SELECT mode, selection FROM project_model_preferences WHERE project=?", &[project.into()]).ok()?;
    Some(rows.iter().filter_map(|row| Some((row[0].text().to_owned(), serde_json::from_str(row[1].text()).ok()?))).collect())
}

fn today_of(around: &Around) -> Today {
    api::read(around, "/api/today", &|_| None).map(|today| agenda_of(&today)).unwrap_or_default()
}

fn agenda_of(today: &Value) -> Today {
    let list = |name: &str| today[name].as_array().map(Vec::as_slice).unwrap_or_default();
    let place = |one: &Value| (text(&one["project"]), text(&one["session"]));
    let need = |one: &Value| match one["kind"].as_str().unwrap_or_default() {
        "plan" => Need::Plan(one["steps"].as_i64().unwrap_or_default()),
        "changes" => Need::Changes(one["tests"].as_bool()),
        "duel" => Need::Duel,
        "memory" => Need::Memory(one["count"].as_i64().unwrap_or_default()),
        "unsent" => Need::Unsent,
        _ => Need::Failed {
            who: text(&one["provider"]),
            why: match one["status"].as_str() {
                Some("rate_limited" | "waiting_quota") => "today_failed_quota",
                Some("interrupted") => "today_failed_cut",
                _ => "today_failed",
            },
        },
    };
    let todo = |one: &Value| Todo {
        place: place(one),
        task: text(&one["task"]),
        text: text(&one["text"]),
        at: one["at"].as_f64().unwrap_or_default(),
        need: need(one),
    };
    let busy = |one: &Value| Busy {
        place: place(one),
        task: text(&one["task"]),
        text: text(&one["text"]),
        who: text(&one["provider"]),
        since: one["started_at"].as_f64(),
    };
    let day = |one: &Value| {
        let mut parts = one["day"].as_str()?.split('-').map(|part| part.parse().ok());
        let voices = one["voices"].as_object()?.iter().filter_map(|(name, count)| Some((name.clone(), count.as_i64()?)));
        Some(Day { day: crate::clock::days(parts.next()??, parts.next()??, parts.next()??), voices: voices.collect() })
    };
    Today {
        waiting: list("waiting").iter().map(todo).collect(),
        more: today["more"].as_i64().unwrap_or_default(),
        working: list("working").iter().map(busy).collect(),
        days: list("days").iter().filter_map(day).collect(),
    }
}

fn later_of(one: &Value) -> Later {
    Later {
        id: one["id"].as_i64().unwrap_or_default(),
        project: text(&one["project"]),
        session: text(&one["session"]),
        text: text(&one["objective"]),
        at: one["due_at"].as_f64().unwrap_or_default(),
        spare: (one["spare"] == true).then(|| text(&one["provider"])),
        trouble: (one["state"] == "failed").then(|| text(&one["error"])),
    }
}

/// A chat with nothing but a message that waits is known only by it.
fn mark_waiting(chats: &mut Vec<Chat>, away: &[Chat], later: &[Later]) {
    for one in later {
        let is_its = |chat: &Chat| chat.project == one.project && chat.session == one.session;
        if let Some(chat) = chats.iter_mut().find(|chat| is_its(chat)) {
            chat.is_waiting = true;
        } else if !away.iter().any(is_its) {
            let (project, session) = (one.project.clone(), one.session.clone());
            let title = one.text.lines().next().unwrap_or(&session).to_owned();
            chats.insert(0, Chat { project, session, title, is_waiting: true, ..Chat::default() });
        }
    }
}

pub fn templates_of(list: &Value) -> Vec<Template> {
    let template = |one: &Value| Template {
        name: text(&one["name"]),
        body: one["body"].as_str().unwrap_or_default().to_owned(),
        fields: one["fields"].as_array().into_iter().flatten().map(text).collect(),
    };
    list.as_array().into_iter().flatten().map(template).collect()
}

/// The turns, with what those who are still answering have written until now.
fn follow(home: &Path, mut turns: Vec<Turn>, steps: &mut Steps) -> Vec<Turn> {
    if !turns.iter().any(Turn::is_working) {
        steps.clear();
        return turns;
    }
    let Ok(session) = api::open_session(home) else { return turns };
    let is_asked = |turn: &&mut Turn| turn.is_working() && turn.plan.is_none();
    for turn in turns.iter_mut().filter(is_asked) {
        if turn.is_agent {
            let (read, last) = steps.entry(turn.id.clone()).or_default();
            if let Ok(new) = streams::agent(&session, home, &turn.id, read) {
                *read = new["offset"].to_string();
                last.extend(new["lines"].as_array().into_iter().flatten().map(text));
                last.drain(..last.len().saturating_sub(STEPS));
            }
            if let Some(answer) = turn.answers.iter_mut().rfind(|answer| answer.state == State::Working) {
                answer.said = last.join("\n");
            }
            continue;
        }
        // What it does in another program matters more than what it says meanwhile.
        if turn.sent.connections.is_array() {
            for answer in turn.answers.iter_mut().filter(|answer| answer.state == State::Working) {
                let (read, last) = steps.entry(answer.id.clone()).or_default();
                let path = home.join("runs").join(&answer.id).join("stream.jsonl");
                let (new, next) = events::since(&path, read.parse().unwrap_or_default());
                *read = next.to_string();
                last.extend(new);
                last.drain(..last.len().saturating_sub(STEPS));
                answer.said = last.join("\n");
            }
            continue;
        }
        let Ok(live) = streams::question(&session, home, &turn.id) else { continue };
        for part in live["attempts"].as_array().map(Vec::as_slice).unwrap_or_default() {
            if let Some(answer) = turn.answers.iter_mut().find(|answer| part["id"] == answer.id.as_str() && answer.state == State::Working)
            {
                answer.said = spoken(&text(&part["text"]));
                answer.is_looking = home.join("runs").join(&answer.id).join(web::LOOKS).is_file();
            }
        }
    }
    turns
}

impl Voice {
    /// The name of one of its models for a person: `claude-opus-5-5` is Opus 5.5. A short name of Claude is the newest of its family.
    pub fn name_of_model(&self, texts: &Texts, model: &str) -> String {
        let apart = |model: &str| {
            let (family, number) = model.strip_prefix("claude-")?.split_once('-')?;
            let is_number = number.chars().all(|letter| letter.is_ascii_digit() || letter == '-');
            is_number.then(|| (family[..1].to_uppercase() + &family[1..], number.replace('-', ".")))
        };
        if let Some((family, number)) = apart(model) {
            return format!("{family} {number}");
        }
        let newest = self.models.iter().filter(|_| is_short(model)).find(|one| one.starts_with(&format!("claude-{model}-")));
        match newest.and_then(|newest| apart(newest)) {
            Some((name, number)) => texts.with("newest_model", &[("name", &name), ("number", &number)]),
            None => model.to_owned(),
        }
    }

    /// The models to choose from. A short name is only there while it is the chosen one, because its newest version already is.
    pub fn offers<'a>(&'a self, chosen: &'a str) -> impl Iterator<Item = &'a String> {
        self.models.iter().filter(move |model| !is_short(model) || *model == chosen)
    }
}

/// Whether a model is a short name of Claude.
fn is_short(model: &str) -> bool {
    ["opus", "sonnet", "haiku"].contains(&model)
}

/// Who can answer: the clients that are installed and the local models.
fn voices_of(around: &Around) -> Vec<Voice> {
    let Ok(state) = api::read(around, "/api/state", &|_| None) else { return Vec::new() };
    let list = state["providers"].as_array().map(Vec::as_slice).unwrap_or_default();
    let (session, now) = (api::open_session(&around.home).ok(), crate::clock::now());
    let may_pay = state["policy"]["allow_commercial"] == true;
    let installed = list.iter().filter(|voice| voice["installed"].as_bool().unwrap_or_default());
    let mut voices: Vec<Voice> = installed
        .map(|voice| {
            let (name, is_paid) = (text(&voice["name"]), voice["commercial"].as_bool().unwrap_or_default());
            let trouble = match voice["access"].as_str() {
                Some("signed_out") => Some("access_signed_out_help"),
                Some(_) => Some("access_no_plan_help"),
                None if is_paid && !may_pay => Some("paid_disabled"),
                None if voice["local_ready"] == false && voice["exclusive_local"] != true => Some("model_pref_offline"),
                None => None,
            };
            let renews = session.as_ref().filter(|_| is_paid && trouble.is_none());
            let is_agent = !is_paid || requests::AGENT_PROVIDERS.contains(&name.as_str());
            let is_held = voice["in_auto"] == false || voice["reserve"] == true || voice["quota_needs_confirmation"] == true;
            let is_free = is_agent && trouble.is_none() && !(is_paid && is_held);
            Voice {
                is_agent,
                turn: is_free.then(|| voice["turn"].as_f64().unwrap_or_default()),
                unused: voice["expires_pct"].as_f64(),
                renews: renews.and_then(|session| later::renewal(session, &around.home, &name, now)),
                is_paid,
                left: voice["remaining"].as_f64(),
                model: text(&voice["default_model"]),
                models: voice["models"].as_array().into_iter().flatten().map(text).collect(),
                spans: voice["windows"].as_array().into_iter().flatten().map(span_of).collect(),
                is_unconfirmed: is_paid && voice["confirmed"] == false,
                is_reserve: voice["reserve"] == true,
                needs_reading: voice["quota_needs_confirmation"] == true,
                misread: {
                    let account = if name == "agy-claude" { "agy" } else { &name };
                    let read = &state["cuotas_auto"]["lecturas"][account];
                    (read["ok"] == false).then(|| text(&read["error"]))
                },
                fixed: voice["fixed"]["tokens"].as_f64(),
                calls: state["usage7d"][&name]["attempts"].as_i64().unwrap_or_default(),
                trouble,
                name,
            }
        })
        .collect();
    voices.sort_by_key(|voice| !voice.is_paid);
    voices
}

fn span_of(span: &Value) -> Span {
    let pace = &span["pace"];
    Span {
        name: text(&span["window"]),
        left: span["remaining"].as_f64().unwrap_or_default(),
        renews: span["resets_at"].as_str().and_then(crate::clock::moment),
        age: span["age_min"].as_i64().unwrap_or_default(),
        even: pace["even"].as_f64(),
        out_at: pace["out_at"].as_f64(),
        spare: pace["left_at_reset"].as_f64(),
    }
}

/// An answer that is only something to remember is shown as it is.
fn spoken(said: &str) -> String {
    Some(without_proposals(said)).filter(|shown| !shown.trim().is_empty()).unwrap_or_else(|| said.to_owned())
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().trim().to_owned()
}

fn chats_of(list: &Value) -> Vec<Chat> {
    let list = list.as_array().or_else(|| list["sessions"].as_array()).map(Vec::as_slice).unwrap_or_default();
    let chat = |chat: &Value| {
        let session = text(&chat["session"]);
        let first = text(&chat["recent"][0]["objective"]);
        let title = [text(&chat["title"]), first.lines().next().unwrap_or_default().to_owned(), session.clone()];
        Chat {
            project: text(&chat["project"]),
            session,
            title: title.into_iter().find(|title| !title.is_empty()).unwrap_or_default(),
            turns: chat["n"].as_i64().unwrap_or_default(),
            pinned: chat["pinned"].as_bool().unwrap_or_else(|| chat["pinned"].as_i64().is_some_and(|pinned| pinned != 0)),
            away: match chat["estado"].as_str() {
                Some("archivado") => Some(Away::Archived),
                Some("eliminado") => Some(Away::Trash),
                _ => None,
            },
            is_waiting: false,
            last: chat["last"].as_f64().unwrap_or_default(),
        }
    };
    list.iter().map(chat).collect()
}

fn turns_of(list: &Value) -> Vec<Turn> {
    let list = list.as_array().or_else(|| list["turns"].as_array()).map(Vec::as_slice).unwrap_or_default();
    turns_at(list, crate::clock::now())
}

fn turns_at(list: &[Value], now: f64) -> Vec<Turn> {
    // The program names what it reviews at the end of the title.
    let review = |turn: &Value| {
        let is_critique = turn["kind"] == "critique";
        let source = turn["objective"].as_str()?.rsplit(' ').next()?.to_owned();
        let said = turn["attempts"][0]["output"].as_str().filter(|_| is_critique).unwrap_or_default();
        let passes = ask_audit::verdict(said).map(|verdict| verdict == "pass");
        (is_critique || turn["kind"] == "synthesize").then_some(About { turn: source, is_critique, passes })
    };
    let turn = |turn: &Value| Turn {
        id: text(&turn["id"]),
        at: turn["created_at"].as_f64().unwrap_or_default(),
        // The plan that was approved is already in the turn before.
        asked: text(&turn["objective"]).split("\n\nApproved plan:\n").next().unwrap_or_default().to_owned(),
        is_question: turn["kind"] == "ask" || turn["kind"] == "council",
        is_inherited: turn["from_session"].is_string(),
        review: review(turn),
        is_agent: turn["kind"] == "agent",
        is_proposal: turn["kind"] == "agent" && turn["status"] == "completed" && turn["orq"]["modo"] != "edicion",
        deal: deal_of(&turn["orq"]["deal"]),
        fate: fate_of(&turn["orq"]),
        goes_on: turn["orq"]["continued_from"].as_str().map(str::to_owned),
        duel: turn["orq"]["duel"].as_str().map(str::to_owned),
        plan: (turn["kind"] == "plan").then(|| plan_of(&turn["orq"])),
        step: None,
        answers: answers_of(turn),
        proposals: turn["memoria"].as_array().into_iter().flatten().map(proposal).collect(),
        sent: sent_of(&turn["orq"]),
    };
    let mut turns: Vec<Turn> = list.iter().map(turn).collect();
    for review in turns.iter_mut().filter(|turn| turn.review.as_ref().is_some_and(|review| review.passes.is_some())) {
        review.answers.iter_mut().for_each(|answer| answer.said = without_verdict(&answer.said));
    }
    for answer in turns.iter_mut().filter(|turn| turn.is_agent).flat_map(|turn| &mut turn.answers) {
        if answer.state == State::Done {
            answer.said = without_edits(&answer.said);
        }
    }
    follow_plans(&mut turns, list, now);
    turns
}

/// What an agent says beside its edits, which are reviewed in their own place.
fn without_edits(said: &str) -> String {
    let is_mark = |line: &str, mark: char, word: &str| {
        let rest = line.trim_start_matches(mark);
        (5..=9).contains(&(line.len() - rest.len())) && rest.trim_start().starts_with(word)
    };
    let is_fence = |line: &str| line.trim_start().starts_with("```");
    let mut out: Vec<&str> = Vec::new();
    let mut lines = said.lines().peekable();
    while let Some(line) = lines.next() {
        // An edit that does not end is shown as it is.
        let ends = |line: &str| is_mark(line, '>', "REPLACE");
        if !is_mark(line, '<', "SEARCH") || !lines.clone().any(ends) {
            out.push(line);
            continue;
        }
        let is_fenced = out.last().is_some_and(|line| is_fence(line));
        out.truncate(out.len() - usize::from(is_fenced));
        while out.last().is_some_and(|line| line.trim().is_empty()) {
            out.pop();
        }
        // The name of the file goes above.
        if out.last().is_some_and(|line| line.contains(['.', '/']) && !line.trim().contains(' ')) {
            out.pop();
        }
        lines.by_ref().find(|line| ends(line));
        lines.next_if(|line| is_fenced && is_fence(line));
    }
    out.join("\n").trim().to_owned()
}

/// The line of the verdict is shown in another way.
fn without_verdict(said: &str) -> String {
    let own = said.lines().position(|line| ask_audit::verdict(line).is_some());
    let rest: Vec<&str> = said.lines().enumerate().filter(|(at, _)| Some(*at) != own).map(|(_, line)| line).collect();
    rest.join("\n").trim().to_owned()
}

fn sent_of(about: &Value) -> Sent {
    let history = &about["session_history"];
    let turns = history["tasks"].as_array().map(Vec::len).filter(|turns| *turns > 0);
    let rules = about["route"].as_array().into_iter().flatten().map(text);
    Sent {
        rules: rules.filter(|rule| rule.starts_with("elegido")).collect(),
        history: turns.map(|turns| (turns, history["chars"].as_i64().unwrap_or_default() / 4, text(&history["presupuesto"]))),
        notes_of: about["memory"]["project"].as_str().map(str::to_owned),
        pieces: about["selection"]["chosen"].as_i64(),
        data: text(&about["data"]),
        effort: text(&about["effort"]),
        is_audit_pending: about["audit"]["status"] == "pending",
        audit_trouble: about["audit"]["error"].as_str().map(str::to_owned),
        connections: about["connections"].clone(),
        pictures: about["images"].as_array().cloned().unwrap_or_default(),
    }
}

fn deal_of(deal: &Value) -> Option<Deal> {
    let is_judged = crate::agent::deal::is_judged(deal);
    let check = |check: &Value| DealCheck {
        says: text(&check["says"]),
        code: text(&check["code"]),
        mark: is_judged.then(|| Mark::of(check)),
        doubt: check["doubt"].as_str().map(str::to_owned),
        said: text(&check["said"]),
    };
    deal.is_object().then(|| Deal {
        checks: deal["checks"].as_array().into_iter().flatten().map(check).collect(),
        doer: text(&deal["who"]["provider"]),
        left_out: deal["left_out"].as_i64().unwrap_or_default(),
    })
}

fn proposal(note: &Value) -> Proposal {
    Proposal {
        id: note["id"].as_i64().unwrap_or_default(),
        kind: text(&note["kind"]),
        text: text(&note["text"]),
        is_kept: (note["state"] != "proposed").then(|| note["state"] == "active"),
    }
}

fn plan_of(about: &Value) -> Plan {
    let plan = &about["plan"];
    let step = |step: &Value| Step {
        n: step["n"].as_i64().unwrap_or_default(),
        executor: text(&step["ejecutor"]),
        task: text(&step["tarea"]),
        edits: step["tipo"] == "edit",
        trouble: (!is_set(Some(&step["valido"]))).then(|| text(&step["motivo"])),
        state: None,
        passed: 0,
    };
    let steps: Vec<Step> = plan["pasos"].as_array().into_iter().flatten().map(step).collect();
    Plan { is_empty: plan.is_object() && steps.is_empty(), steps, risks: text(&plan["riesgos"]), ..Plan::default() }
}

/// Between a step and the next one the program starts again, and nothing says that the plan goes on.
const BETWEEN_STEPS: f64 = 20.0;

/// Find the turn that did each step. The program writes down its task once the whole run ends, so until then it is known by what it asks.
fn follow_plans(turns: &mut [Turn], list: &[Value], now: f64) {
    let last = turns.iter().rposition(|turn| turn.plan.is_some());
    for at in 0..turns.len() {
        let Some(mut plan) = turns[at].plan.take() else { continue };
        plan.is_last = Some(at) == last;
        let recorded = list[at]["orq"]["step_results"].as_array().map(Vec::as_slice).unwrap_or_default();
        let result_of = |n: i64| recorded.iter().find(|result| result["step"] == n);
        let total = plan.steps.len();
        for step in plan.steps.iter_mut().filter(|step| step.trouble.is_none()) {
            let result = result_of(step.n);
            step.passed = result.and_then(|result| result["summary_chars"].as_i64()).unwrap_or_default();
            let known = result.and_then(|result| result["task_id"].as_str());
            let asked = format!("\n\nTask:\n{}", step.task);
            let is_its = |turn: &usize| {
                let objective = list[*turn]["objective"].as_str().unwrap_or_default();
                known == Some(turns[*turn].id.as_str())
                    || plan.is_last && !step.task.is_empty() && (objective.trim() == step.task || objective.trim_end().ends_with(&asked))
            };
            let after = (at + 1..turns.len()).filter(|turn| turns[*turn].plan.is_none() && turns[*turn].step.is_none());
            // A step that failed and was tried again has several turns, and the last one counts.
            let tries: Vec<usize> = after.filter(is_its).collect();
            let (Some(&first), Some(&done)) = (tries.first(), tries.last()) else { continue };
            tries.iter().for_each(|turn| turns[*turn].step = Some((step.n, total)));
            let began = turns[first].at;
            let turn = &turns[done];
            let state = turn.answers.last().map_or(State::Failed, |answer| answer.state);
            step.state = Some(state);
            plan.has_folder |= turn.is_agent;
            plan.approved_at = Some(plan.approved_at.map_or(began, |at| at.min(began)));
            let ended = turn.at + turn.answers.last().and_then(|answer| answer.seconds).unwrap_or_default();
            plan.is_running |= state == State::Working || known != Some(turn.id.as_str()) && now - ended < BETWEEN_STEPS;
        }
        // Its answer is the list of steps, which is shown better.
        if !plan.steps.is_empty() {
            turns[at].answers.iter_mut().filter(|answer| answer.state == State::Done).for_each(|answer| answer.said.clear());
        }
        turns[at].plan = Some(plan);
    }
}

/// The answers of a turn, each one with what was thought of it. The verdict of the only answer is the one of the turn.
fn answers_of(turn: &Value) -> Vec<Answer> {
    let attempts = turn["attempts"].as_array().map(Vec::as_slice).unwrap_or_default();
    let about = &turn["orq"];
    let verdict = |value: &Value, by: &Value| {
        let by = by.as_str().filter(|by| !matches!(*by, "" | "humano")).map(str::to_owned);
        Some(Verdict { is_good: value.as_str().filter(|value| !value.is_empty())? == "aceptada", by })
    };
    let answer = |attempt: &Value| {
        let answer = answer_of(attempt);
        let own = &about["attempt_verdicts"][answer.id.as_str()];
        let given = if attempts.len() > 1 { verdict(&own["value"], &own["by"]) } else { verdict(&about["verdict"], &about["verdict_by"]) };
        let of = |name: &str| about[name][answer.id.as_str()].clone();
        Answer { verdict: given, seal: of("seal"), calls: of("connection_calls"), ..answer }
    };
    attempts.iter().map(answer).collect()
}

fn fate_of(about: &Value) -> Option<&'static str> {
    if is_set(Some(&about["discarded"])) {
        Some("discarded")
    } else if is_set(Some(&about["undone"]["undone"])) {
        Some("undone_badge")
    } else {
        is_set(Some(&about["applied"])).then_some("duel_applied")
    }
}

fn answer_of(attempt: &Value) -> Answer {
    let said = [spoken(&text(&attempt["output"])), text(&attempt["error"])];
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
        is_looking: false,
        help: match attempt["error_class"].as_str().unwrap_or_default() {
            "denied_tool" => Some("fail_denied_tool"),
            "empty_output" => Some("fail_empty_output"),
            "rate_limited" => Some("fail_rate_limited"),
            "auth" => Some("fail_auth"),
            "no_plan" => Some("fail_no_plan"),
            "admission" => Some("fail_admission"),
            "policy" => Some("fail_policy"),
            _ => None,
        },
        can_pass: matches!(attempt["status"].as_str(), Some("rate_limited" | "waiting_quota"))
            || matches!(attempt["error_class"].as_str(), Some("rate_limited" | "timeout" | "provider_error")),
        tokens: ["input_total", "input_cached", "output"].map(|name| attempt["usage"][name].as_f64().unwrap_or_default()),
        seal: Value::Null,
        calls: Value::Null,
        verdict: None,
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

/// A question with one answer.
#[cfg(test)]
pub fn one_turn(provider: &str) -> Turn {
    let answer = serde_json::json!({"id": "A-1", "provider": provider, "status": "succeeded", "output": "so"});
    let turn = serde_json::json!({"id": "T-1", "kind": "ask", "objective": "how", "created_at": 1.0, "attempts": [answer]});
    turns_at(&[turn], 2.0).remove(0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_model_says_its_version() {
        let texts = Texts::of("en");
        let models = ["claude-opus-5-6", "claude-opus-5-5", "opus"].map(str::to_owned).to_vec();
        let voice = Voice { models, ..Voice::default() };
        for (model, name) in [("claude-opus-5-5", "Opus 5.5"), ("opus", "Opus 5.6 or newer"), ("sonnet", "sonnet"), ("gpt-sol", "gpt-sol")]
        {
            assert_eq!(voice.name_of_model(texts, model), name);
        }
        assert_eq!(voice.offers("").count(), 2);
        assert_eq!(voice.offers("opus").last().unwrap(), "opus");
    }

    fn turn(id: &str, kind: &str, objective: &str, at: f64, status: &str, about: Value) -> Value {
        let attempts = json!([{"id": format!("A-{id}"), "provider": "mine", "status": status, "duration_s": 1.0, "output": "said"}]);
        json!({"id": id, "kind": kind, "objective": objective, "created_at": at, "attempts": attempts, "orq": about})
    }

    fn plan(results: Value) -> Value {
        let step = |n: i64, is_valid: bool| json!({"n": n, "ejecutor": "mine", "tarea": format!("do {n}"), "tipo": "text", "valido": is_valid, "motivo": "no"});
        let plan = json!({"pasos": [step(1, true), step(2, true), step(3, false)], "riesgos": "few"});
        turn("P", "plan", "goal", 10.0, "succeeded", json!({"plan": plan, "step_results": results}))
    }

    /// The states of the steps, whether the plan is going on, and what is left.
    fn seen(list: &[Value], now: f64) -> (Vec<Option<State>>, bool, Vec<i64>) {
        let turns = turns_at(list, now);
        let plan = turns[0].plan.clone().unwrap();
        (plan.steps.iter().map(|step| step.state).collect(), plan.is_running, plan.left())
    }

    #[test]
    fn a_plan_knows_how_its_steps_go() {
        let (done, failed, working) = (Some(State::Done), Some(State::Failed), Some(State::Working));
        assert_eq!(seen(&[plan(json!(null))], 11.0), (vec![None; 3], false, vec![1, 2]));
        let first = turn("T1", "ask", "do 1", 20.0, "running", json!({}));
        assert_eq!(seen(&[plan(json!(null)), first], 21.0), (vec![working, None, None], true, vec![2]));

        // The next step has not begun yet. If nothing comes for a while, the run was cut.
        let first = turn("T1", "ask", "do 1", 20.0, "succeeded", json!({}));
        assert_eq!(seen(&[plan(json!(null)), first.clone()], 25.0), (vec![done, None, None], true, vec![2]));
        assert!(!seen(&[plan(json!(null)), first.clone()], 90.0).1);

        let second = turn("T2", "ask", "Before.\n\nTask:\ndo 2", 30.0, "failed", json!({}));
        let results = json!([{"step": 1, "task_id": "T1"}, {"step": 2, "task_id": "T2"}]);
        let list = [plan(results), first, second];
        assert_eq!(seen(&list, 32.0), (vec![done, failed, None], false, vec![2]));

        // While a step is tried again, what counts is the new turn and not the one that failed.
        let again = turn("T3", "ask", "do 2", 40.0, "running", json!({}));
        let list: Vec<Value> = list.into_iter().chain([again]).collect();
        assert_eq!(seen(&list, 41.0), (vec![done, working, None], true, vec![]));
        let turns = turns_of(&json!(list));
        assert_eq!(turns[1..].iter().map(|turn| turn.step).collect::<Vec<_>>(), [Some((1, 3)), Some((2, 3)), Some((2, 3))]);
        let plan = turns[0].plan.as_ref().unwrap();
        assert_eq!((turns[0].answers[0].said.as_str(), plan.approved_at), ("", Some(20.0)));
    }

    #[test]
    fn what_was_put_away_and_what_is_proposed_are_known() {
        let list = json!([{"project": "a", "session": "1", "estado": null}, {"project": "a", "session": "2", "estado": "archivado"}, {"project": "a", "session": "3", "estado": "eliminado"}]);
        let away: Vec<_> = chats_of(&list).into_iter().map(|chat| chat.away).collect();
        assert_eq!(away, [None, Some(Away::Archived), Some(Away::Trash)]);
        let mut one = turn("T", "ask", "how", 1.0, "succeeded", json!({}));
        one["memoria"] = json!([{"id": 1, "state": "proposed"}, {"id": 2, "state": "active"}, {"id": 3, "state": "rejected"}]);
        let kept: Vec<_> = turns_at(&[one], 2.0)[0].proposals.iter().map(|note| (note.id, note.is_kept)).collect();
        assert_eq!(kept, [(1, None), (2, Some(true)), (3, Some(false))]);
    }

    #[test]
    fn a_chat_with_only_a_message_that_waits_is_in_the_list() {
        let list = json!([{"project": "a", "session": "1", "n": 2}, {"project": "a", "session": "2", "estado": "archivado"}]);
        let (mut chats, away): (Vec<Chat>, Vec<Chat>) = chats_of(&list).into_iter().partition(|chat| chat.away.is_none());
        let later = |session: &str, state: &str| {
            later_of(
                &json!({"id": 1, "project": "a", "session": session, "objective": "water\nseeds", "due_at": 5, "state": state, "error": null}),
            )
        };
        let all = [later("1", "waiting"), later("2", "waiting"), later("3", "failed")];
        assert_eq!(all.iter().map(|one| one.trouble.clone()).collect::<Vec<_>>(), [None, None, Some(String::new())]);
        mark_waiting(&mut chats, &away, &all);
        let seen: Vec<_> = chats.iter().map(|chat| (chat.session.as_str(), chat.title.as_str(), chat.turns, chat.is_waiting)).collect();
        assert_eq!(seen, [("3", "water", 0, true), ("1", "1", 2, true)]);
    }

    #[test]
    fn a_review_knows_what_it_is_about() {
        let list = [
            turn("T-1", "ask", "how", 1.0, "succeeded", json!({})),
            {
                let mut review = turn("T-2", "critique", "Critique of T-1", 2.0, "succeeded", json!({}));
                review["attempts"][0]["output"] = "Verdict: ISSUES\n1. It leaks".into();
                review
            },
            turn("T-3", "synthesize", "Síntesis de T-1", 3.0, "succeeded", json!({})),
            turn("T-4", "council", "why", 4.0, "succeeded", json!({})),
        ];
        let turns = turns_at(&list, 5.0);
        assert_eq!(turns.iter().map(|turn| turn.is_question).collect::<Vec<_>>(), [true, false, false, true]);
        assert_eq!(turns[1].answers[0].said, "1. It leaks");
        let about = |is_critique, passes| Some(About { turn: "T-1".into(), is_critique, passes });
        assert_eq!(
            turns.into_iter().map(|turn| turn.review).collect::<Vec<_>>(),
            [None, about(true, Some(false)), about(false, None), None]
        );
    }

    #[test]
    fn each_answer_has_its_own_verdict() {
        let one = turn("T", "ask", "how", 1.0, "succeeded", json!({"verdict": "aceptada", "verdict_by": "claude"}));
        assert_eq!(answers_of(&one)[0].verdict, Some(Verdict { is_good: true, by: Some("claude".into()) }));
        let mut two =
            turn("T", "ask", "how", 1.0, "succeeded", json!({"attempt_verdicts": {"A-T": {"value": "rechazada", "by": "humano"}}}));
        two["attempts"].as_array_mut().unwrap().push(json!({"id": "A-2", "status": "succeeded"}));
        let verdicts: Vec<_> = answers_of(&two).into_iter().map(|answer| answer.verdict).collect();
        assert_eq!(verdicts, [Some(Verdict { is_good: false, by: None }), None]);
    }

    #[test]
    fn what_an_answer_did_in_other_programs_is_known() {
        let about = json!({
            "connections": [{"name": "toy", "label": "Toy Studio", "changes": true}],
            "connection_calls": {"A-T": [{"connection": "toy", "tool": "write", "on": "Door", "ok": false}]},
        });
        let one = turn("T", "ask", "how", 1.0, "failed", about);
        let calls = &answers_of(&one)[0].calls;
        assert_eq!(calls[0]["tool"], "write");
        let told = connections::told(calls.as_array().unwrap(), &sent_of(&one["orq"]).connections, Texts::of("en"));
        assert_eq!(told, ["Used Toy Studio: write (1 failed)"]);
    }

    #[test]
    fn the_edits_of_an_agent_are_not_in_what_it_says() {
        let edit = "<<<<<<< SEARCH\none\n=======\ntwo\n>>>>>>> REPLACE";
        let said = format!("I round it.\n\nsrc/a.py\n{edit}\n\n**b.txt**\n```\n{edit}\n```\nIt was wrong.");
        assert_eq!(without_edits(&said), "I round it.\n\n\nIt was wrong.");
        assert_eq!(without_edits(&format!("a.py\n{edit}")), "");
        for whole in ["Nothing to do.\n\nx < 1", "a.py\n<<<<<<< SEARCH\none"] {
            assert_eq!(without_edits(whole), whole);
        }
    }
}
