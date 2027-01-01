//! The window: the chats at the left, and at the right the score of the open one with its conversation below.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, CentralPanel, CursorIcon, Frame, IconData, Key, Label, Margin, Modifiers, RichText, Rounding, ScrollArea,
    SidePanel, Stroke, TopBottomPanel, Ui, ViewportBuilder, vec2,
};

use serde_json::Value;

use crate::acts::{self, Change, Opinion, Question, Reply, Terms, When};
use crate::agenda;
use crate::ahead::{Ahead, Shrinking};
use crate::browser::{self, Browser};
use crate::compaction::CompactionState;
use crate::composer::{self, Act, Composer, Draft, audited};
use crate::data::{Answer, Away, Chat, Reader, Shown, State, Turn, Voice};
use crate::deals::Better;
use crate::ear;
use crate::elsewhere;
use crate::home;
use crate::kept::Kept;
use crate::land;
use crate::look::{self, SKIES, Sky};
use crate::menus::Menus;
use crate::messages::Texts;
use crate::palette::{self, Palette};
use crate::phone::Phones;
use crate::planning::Planning;
use crate::project::{self, Page, View};
use crate::quotas::Quotas;
use crate::reviews::{Decision, Review};
use crate::score::Score;
use crate::settings::{self, Part, Settings};
use crate::starters;
use crate::threads::Threads;
use crate::{natural, score, system, tray};

mod log;
mod side;
pub mod top;

use side::Found;
use top::Tab;

/// Lines longer than this tire the eye.
const COLUMN: f32 = 820.0;

/// From so many turns on, a summary of the first ones is worth it.
const LONG_CHAT: i64 = 8;

/// How the window keeps that the side or the score are folded.
const NO_SIDE: &str = "no_side";
/// What is asked about the inside of the folder of a project.
const LAND: &str = "land";
/// What a page is doing while it looks for conversations of other programs, or brings one.
const ELSEWHERE: &str = "elsewhere";
const FOLDED: &str = "folded";

/// How long what is being written may wait to be kept.
const KEEPING: Duration = Duration::from_millis(500);

/// Something asked of the program that has not answered yet.
struct Pending {
    answer: Receiver<acts::Answer>,
    about: About,
}

enum About {
    Question(Box<Question>),
    /// What goes with the message of a chat.
    Draft((String, String)),
    /// What is said for the message of a chat, or what that needs.
    Said((String, String)),
    /// The messages of every chat that have what is being looked for.
    Found(String),
    /// The changes of an agent.
    Review(String),
    /// To run the steps of a plan, in a chat.
    Run((String, String), acts::Run),
    /// How a project works.
    Page(String),
    /// To have the answers of a turn reviewed, in a chat.
    Opinion((String, String), Opinion),
    /// To go on in a new chat of a project.
    Branch(String),
    /// What sets the answers of a turn apart.
    Compared(String),
    /// How the agents of a duel did.
    Duel(String),
    /// To read a quota again, or to say whose it is.
    Quotas,
    Spent,
    /// What would go with a message.
    Ahead(Value),
    /// What can be named with some letters, in the message of a chat.
    Names((String, String), String),
    /// The folder of the files that the message of a chat names.
    LookIn((String, String)),
    /// Something about the summary of a chat.
    Compact((String, String), String),
    /// Something of the settings of the whole program.
    Settings(Part),
    /// The brief, the folder or the copy of a project, and what was being done with it.
    Home(String, &'static str),
    /// The commands of the program, one that was run, and the folder that one needs.
    Commands,
    Command,
    CommandFolder,
    /// The folder where the agents of a chat begin, and how they work.
    Begin((String, String), &'static str),
    /// Whoever orchestrates a project now, and what to say of it.
    Crew(String),
    Other,
}

/// Something over the window, until it is closed.
enum Sheet {
    Palette(Box<Palette>),
    Keys,
}

/// What was last kept of a message: under which name, and what it was.
#[derive(Default, PartialEq)]
struct Kepts {
    chat: String,
    text: String,
    attached: Vec<acts::Attachment>,
}

/// What the user can do again with a question of theirs.
enum Again {
    Edit,
    Elsewhere,
    /// Keep it to use it again.
    Template,
    /// Ask it again, to the same ones or to another.
    Retry(Vec<String>),
}

/// What the user says of an answer.
enum Heard {
    Verdict(bool),
    Copy,
    /// Read it aloud, or stop.
    Aloud,
    /// Who has to read it, and with which model.
    Review(String, String),
    /// Keep it in the notes of the project.
    Note,
    /// Who has to do what it says.
    Implement(String),
    /// Something with its question.
    Again(Again),
    /// Who goes on with the question, in the same chat.
    Pass(String),
    /// Ask again once it has quota.
    Wait(String),
}

/// The turn of an answer, and who else is there.
struct Round<'a> {
    turn: &'a Turn,
    locals: &'a [String],
    /// Who can review it, and who can do something else with it.
    readers: &'a [&'a Voice],
    ready: &'a [&'a Voice],
}

/// What the user can do with a chat from its menu.
enum Filing {
    /// Write it as text in a file.
    Export,
    /// Put a summary in the place of its first turns.
    Compact,
    Rename,
    Pin(bool),
    Away(Away),
}

/// A page of the whole program, in place of the open chat.
enum Hall {
    Today,
    /// The first steps of somebody new.
    Welcome,
}

/// Something that waits until the user accepts what it costs, in the chat where it was asked.
struct Cost {
    place: (String, String),
    asked: Asked,
    title: String,
    preview: String,
}

enum Asked {
    Question(Question),
    /// The same question again, in a new chat.
    Retry(Question),
    /// To do what an agent proposed.
    Approval(String, Vec<usize>),
    /// To correct what failed of a deal.
    Again(String, Better),
    /// To run the steps of a plan.
    Run(acts::Run),
    Opinion(Opinion),
}

/// How long a plan may take to show its first step.
const STARTING: Duration = Duration::from_secs(8);

/// Whether any of them can spend a quota. One that is not known counts as if it could.
fn costs(shown: &Shown, names: &[String]) -> bool {
    if names.is_empty() {
        return true; // whoever Chorastra chooses
    }
    let is_local = |name: &String| shown.voices.iter().any(|voice| !voice.is_paid && voice.name == *name);
    !names.iter().all(is_local)
}

/// The window is not told of a paste without text, only that the key is up again: that is how an image is known.
#[derive(Default)]
struct Pasting {
    has_text: bool,
    is_letter: bool,
}

impl Pasting {
    fn is_image(&mut self, events: &[egui::Event]) -> bool {
        let mut is_image = false;
        for event in events {
            match event {
                egui::Event::Paste(_) => self.has_text = true,
                egui::Event::Key { key: Key::V, pressed: true, .. } => self.is_letter = true,
                egui::Event::Key { key: Key::V, pressed: false, .. } => {
                    is_image = !self.has_text && !self.is_letter;
                    *self = Self::default();
                }
                _ => {}
            }
        }
        is_image
    }
}

struct Window {
    reader: Reader,
    texts: &'static Texts,
    sky: Sky,
    wanted: String,
    /// The turn to bring into view, and the one that the score marks.
    go_to: Option<String>,
    marked: Option<String>,
    /// The chat that was drawn last: a different one is read from its end.
    drawn: Option<(String, String)>,
    /// What is written in each chat and not sent.
    drafts: HashMap<(String, String), Draft>,
    pending: Vec<Pending>,
    /// Why the last thing asked was refused.
    notice: Option<String>,
    cost: Option<Cost>,
    /// The changes that are being reviewed, by the agent that made them.
    reviews: HashMap<String, Review>,
    /// What is being decided about each plan.
    plans: HashMap<String, Planning>,
    /// The checks that are left out of each deal, by their number.
    deals: HashMap<String, HashSet<usize>>,
    /// The plan that was just sent to run, until its first step is seen.
    started: Option<(String, Instant)>,
    pasting: Pasting,
    /// The name of the project that is being created.
    naming: Option<String>,
    /// The chat whose title is being written.
    renaming: Option<((String, String), String)>,
    /// The last chat that was put away, to bring it back at once.
    put_away: Option<Chat>,
    /// The page of a project, in place of the open chat.
    page: Option<Page>,
    hall: Option<Hall>,
    /// What was just done, for a moment.
    news: Option<(String, Instant)>,
    /// The turns whose answers are being compared, with what sets them apart.
    compared: HashMap<String, Option<Result<Value, String>>>,
    /// How each duel stands, and what was known of it when that was read.
    duels: HashMap<String, (String, Option<Value>)>,
    /// What goes with the message that is being written.
    ahead: Ahead,
    /// The summary of the chat that is open.
    shrinking: ((String, String), Shrinking),
    summaries: Arc<CompactionState>,
    program: Settings,
    phones: Option<Arc<Phones>>,
    kept: Kept,
    /// What was kept of each message that is not sent, and when.
    written: HashMap<(String, String), Kepts>,
    written_at: Instant,
    sheet: Option<Sheet>,
    /// What is beside the chat, and what is seen in each part of it.
    panel: Option<Tab>,
    browser: Browser,
    threads: Threads,
    quotas: Quotas,
    /// The agent whose changes are beside the chat.
    under_review: Option<String>,
    found: Found,
    /// The chat that is heard.
    singing: Option<Singing>,
    /// A new user was already shown where to begin.
    is_welcomed: bool,
}

/// The music of a chat, while it is heard.
struct Singing {
    place: (String, String),
    /// When it began, once it is composed.
    since: Arc<OnceLock<Instant>>,
    seconds: f32,
    beat: f32,
}

impl Singing {
    fn at(&self) -> Option<f32> {
        self.since.get().map(|since| since.elapsed().as_secs_f32())
    }
}

pub fn open() -> eframe::Result {
    let home = crate::config::home();
    let texts = Texts::of(crate::config::language(&home));
    if !tray::start(&home, ["tray_open", "tray_end"].map(|key| texts.get(key))) {
        return Ok(());
    }
    let viewport = ViewportBuilder::default()
        .with_title("Chorastra")
        .with_inner_size([1240.0, 820.0])
        .with_min_inner_size([800.0, 560.0])
        .with_icon(icon());
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let made = move |creation: &eframe::CreationContext| -> Result<Box<dyn eframe::App>, _> {
        let ctx = creation.egui_ctx.clone();
        look::letters(&ctx);
        let kept = Kept::read(&home);
        let sky = SKIES.into_iter().find(|sky| sky.name == kept.word("sky")).unwrap_or(SKIES[0]);
        sky.wear(&ctx);
        let texts = Texts::of(crate::config::language(&home));
        let reader = Reader::start(home, move || ctx.request_repaint());
        tray::settle(kept.is_on(settings::STAYS), kept.word(settings::KEYS));
        reader.bell.tells.store(kept.is_on(settings::TELLS), Ordering::Relaxed);
        reader.bell.sings.store(kept.is_on(settings::SINGS), Ordering::Relaxed);
        reader.bell.reads.store(kept.is_on(settings::READS), Ordering::Relaxed);
        let ctx = creation.egui_ctx.clone();
        let phones = Phones::start(reader.far(), move || ctx.request_repaint());
        Ok(Box::new(Window { phones: Some(phones), ..Window::new(reader, texts, sky, kept) }))
    };
    eframe::run_native("chorastra-native", options, Box::new(made))
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let shown = self.reader.shown();
        self.draw(ctx, &shown);
        if ctx.input(|input| input.viewport().close_requested()) {
            if tray::stays() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                #[cfg(windows)]
                system::go_away(true);
            } else {
                tray::end();
            }
        }
    }
}

impl Window {
    fn draw(&mut self, ctx: &egui::Context, shown: &Shown) {
        self.reader.is_hidden.store(ctx.input(|input| input.viewport().minimized.unwrap_or_default()), Ordering::Relaxed);
        let is_here = ctx.input(|input| input.viewport().focused.unwrap_or(input.focused));
        self.reader.bell.is_here.store(is_here, Ordering::Relaxed);
        if system::remember_window() {
            tray::settle(self.kept.is_on(settings::STAYS), self.kept.word(settings::KEYS)); // now it has its icon
        }
        if tray::arrived() && self.page.is_none() && self.hall.is_none() {
            look::focus(ctx, composer::field());
        }
        if let Some((project, session)) = self.reader.bell.answered() {
            self.visit(&project, &session);
        }
        if shown.is_read && !std::mem::replace(&mut self.is_welcomed, true) && shown.chats.is_empty() && shown.away.is_empty() {
            self.welcome();
        }
        self.hear(ctx, shown);
        self.gather(ctx, shown);
        self.keep_drafts(ctx, shown);
        self.sheet(ctx, shown);
        self.shortcuts(ctx, shown);
        let is_stop = self.is_stop(ctx);
        self.panel(ctx, shown);
        let side = Frame::none().fill(self.sky.side);
        // A narrow window has no room for the three of them, and the chat keeps its own.
        let has_room = self.panel.is_none() || ctx.screen_rect().width() > 1080.0;
        if self.kept.is_on(NO_SIDE) {
            let strip = side.inner_margin(Margin { left: 9.0, right: 4.0, top: 16.0, bottom: 12.0 });
            let strip = SidePanel::left("strip").frame(strip).exact_width(50.0).resizable(false).show_separator_line(false);
            strip.show(ctx, |ui| self.strip(ui));
        } else if has_room {
            let left = SidePanel::left("chats").frame(side).default_width(side::WIDTH).width_range(230.0..=420.0);
            let place = left.show_separator_line(false).show(ctx, |ui| self.side(ui, shown)).response.rect;
            let edge = Stroke::new(1.0_f32, self.sky.line(0.14));
            ctx.layer_painter(egui::LayerId::background()).vline(place.right(), place.y_range(), edge);
        }
        CentralPanel::default().frame(Frame::none().fill(self.sky.ground)).show(ctx, |ui| match (&self.page, &self.hall) {
            (Some(_), _) => self.page(ui, shown),
            (None, Some(_)) => self.hall(ui, shown),
            (None, None) => self.chat(ui, shown),
        });
        if is_stop {
            self.stop(shown);
        }
        self.tell(ctx);
        // What is linked is read beside the chat.
        if let Some(link) = ctx.output_mut(|output| output.open_url.take()) {
            self.browse(&link.url);
        }
        self.browser.settle(ctx, &self.sky);
    }

    fn browse(&mut self, address: &str) {
        if !browser::is_web(address) {
            return;
        }
        if browser::HAS_BROWSER {
            self.panel = Some(Tab::Web);
        }
        self.browser.go(self.reader.home(), address);
    }

    fn new(reader: Reader, texts: &'static Texts, sky: Sky, kept: Kept) -> Self {
        Self {
            reader,
            texts,
            sky,
            wanted: String::new(),
            go_to: None,
            marked: None,
            drawn: None,
            drafts: HashMap::new(),
            pending: Vec::new(),
            notice: None,
            cost: None,
            reviews: HashMap::new(),
            plans: HashMap::new(),
            deals: HashMap::new(),
            started: None,
            pasting: Pasting::default(),
            naming: None,
            renaming: None,
            put_away: None,
            page: None,
            hall: None,
            news: None,
            compared: HashMap::new(),
            duels: HashMap::new(),
            ahead: Ahead::default(),
            shrinking: Default::default(),
            summaries: Arc::default(),
            kept,
            program: Settings::default(),
            phones: None,
            written: HashMap::new(),
            written_at: Instant::now(),
            sheet: None,
            panel: None,
            browser: Browser::default(),
            threads: Threads::default(),
            quotas: Quotas::default(),
            under_review: None,
            found: Found::default(),
            singing: None,
            is_welcomed: false,
        }
    }

    /// Bring a turn into view. Marked, the chat does not go back to its end.
    fn show_turn(&mut self, turn: String) {
        (self.marked, self.go_to) = (Some(turn.clone()), Some(turn));
    }

    fn compact(&mut self, place: &(String, String), action: Value) {
        if self.shrinking.0 != *place {
            self.shrinking = (place.clone(), Shrinking::default());
        }
        let name = action["action"].as_str().unwrap_or_default().to_owned();
        self.shrinking.1.wait(&name);
        let budget = self.drafts.get(place).map_or("", |draft| draft.terms.budget);
        let (chat, summaries) = (place.clone(), Arc::clone(&self.summaries));
        self.act(About::Compact(place.clone(), name), move |home| acts::compact(home, &chat, budget, action, &summaries));
    }

    /// What was just done, over everything else for a moment.
    fn tell(&mut self, ctx: &egui::Context) {
        const MOMENT: Duration = Duration::from_secs(5);
        let Some((said, since)) = &self.news else { return };
        let Some(left) = MOMENT.checked_sub(since.elapsed()) else {
            self.news = None;
            return;
        };
        ctx.request_repaint_after(left);
        let area =
            egui::Area::new(egui::Id::new("news")).anchor(egui::Align2::CENTER_TOP, vec2(141.0, 62.0)).order(egui::Order::Foreground);
        let frame = Frame::none().fill(self.sky.surface).stroke(Stroke::new(1.0_f32, self.sky.star)).rounding(Rounding::same(12.0));
        let said = area.show(ctx, |ui| {
            frame.inner_margin(Margin::symmetric(16.0, 10.0)).show(ui, |ui| {
                ui.set_max_width(520.0);
                ui.add(Label::new(RichText::new(said).font(look::text(15.0))).wrap());
            });
        });
        if said.response.clicked() {
            self.news = None;
        }
    }

    fn say(&mut self, said: impl Into<String>) {
        self.news = Some((said.into(), Instant::now()));
    }

    /// Take the answers that have come. A question that was accepted leaves the field; a refused one stays there.
    fn hear(&mut self, ctx: &egui::Context, shown: &Shown) {
        let mut waiting = Vec::new();
        for Pending { answer, about } in std::mem::take(&mut self.pending) {
            match answer.try_recv() {
                Ok(said) => self.take(ctx, said, about, shown),
                Err(TryRecvError::Empty) => waiting.push(Pending { answer, about }),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        self.pending.append(&mut waiting);
    }

    fn take(&mut self, ctx: &egui::Context, said: acts::Answer, about: About, shown: &Shown) {
        match (said, about) {
            (said, About::Commands | About::Command | About::CommandFolder) if !matches!(self.sheet, Some(Sheet::Palette(_))) => {
                drop(said); // it was closed before
            }
            (said, about @ (About::Commands | About::Command | About::CommandFolder)) => {
                let Some(Sheet::Palette(palette)) = &mut self.sheet else { return };
                match (said, about) {
                    (Ok(Reply::Folder(folder)), _) => palette.choose_folder(Some(&folder)),
                    (_, About::CommandFolder) => palette.choose_folder(None),
                    (Ok(Reply::Told(found)), About::Commands) => palette.receive(Ok(found), self.texts, shown),
                    (Err(why), About::Commands) => palette.receive(Err(why), self.texts, shown),
                    (Ok(Reply::Told(said)), _) => palette.hear(Ok(said), self.texts),
                    (Err(why), _) => palette.hear(Err(why), self.texts),
                    (Ok(_), _) => {}
                }
            }
            (Ok(Reply::Folder(folder)), About::Begin(place, mode)) => {
                self.kept.keep_folder(&place.0, &folder);
                let text = self.texts.get(&format!("starter_{mode}_text"));
                let draft = self.drafts.entry(place).or_default();
                if !starters::is_own(self.texts, &draft.text) {
                    draft.text.clear();
                }
                draft.begin(mode, Some(folder), text, &shown.voices);
            }
            (Ok(Reply::Rules(..)), About::Crew(said)) => self.say(said),
            (Ok(Reply::Confirm { title, preview, .. }), About::Question(question)) => {
                let place = (question.project.clone(), question.session.clone());
                self.cost = Some(Cost { place, asked: Asked::Question(*question), title, preview });
            }
            (Ok(Reply::Confirm { title, preview, is_costly }), About::Run(place, run)) => {
                self.cost = Some(Cost { place, asked: Asked::Run(acts::Run { is_costly, ..run }), title, preview });
            }
            (Ok(Reply::Confirm { preview, .. }), About::Opinion(place, opinion)) => {
                let title = if opinion.is_critique { "council_linked_critique" } else { "council_linked_synthesis" };
                let title = self.texts.with(title, &[("who", &score::name_of(&opinion.by))]);
                self.cost = Some(Cost { place, asked: Asked::Opinion(opinion), title, preview });
            }
            (Ok(Reply::Branch(session)), About::Branch(project)) => self.visit(&project, &session),
            // The message goes on in its new chat, and what was being written before stays in the first one.
            (Ok(Reply::Branch(session)), About::Question(question)) => {
                let place = (question.project.clone(), question.session.clone());
                let is_here = self.reader.shown().open.as_ref() == Some(&place);
                let is_edited = |draft: &Draft| draft.editing.as_ref().is_some_and(|one| Some(&one.turn) == question.instead_of.as_ref());
                match self.drafts.remove(&place) {
                    Some(mut draft) if is_edited(&draft) => {
                        if draft.is_same(&question) {
                            draft.sent();
                        }
                        let before = draft.editing.take().map(|editing| *editing.before);
                        self.drafts.insert(place, before.unwrap_or_default());
                        self.drafts.insert((question.project.clone(), session.clone()), draft);
                    }
                    // It was asked again without writing it.
                    Some(draft) => drop(self.drafts.insert(place, draft)),
                    None => {}
                }
                if is_here {
                    self.visit(&question.project, &session);
                }
            }
            (said, About::Compared(task)) => {
                let found = match said {
                    Ok(Reply::Told(found)) => Ok(found),
                    Ok(_) => return,
                    Err(why) => Err(why),
                };
                self.compared.entry(task).and_modify(|known| *known = Some(found));
            }
            (Ok(Reply::Told(standing)), About::Duel(duel)) => {
                self.duels.entry(duel).and_modify(|known| known.1 = Some(standing));
            }
            (Ok(Reply::Said(said)), About::Other | About::Draft(_) | About::Said(_)) => self.say(said),
            (said, About::Ahead(asked)) => {
                let found = match said {
                    Ok(Reply::Told(found)) => Ok(found),
                    Ok(_) => return,
                    Err(why) => Err(why),
                };
                self.ahead.receive(&asked, found);
            }
            (Ok(Reply::Told(found)), About::Names(place, word)) => {
                if let Some(naming) = self.drafts.get_mut(&place).and_then(|draft| draft.naming.as_mut()) {
                    naming.receive(&word, &found);
                }
            }
            (Ok(Reply::Folder(folder)), About::LookIn(place)) => {
                self.kept.keep_folder(&place.0, &folder);
                self.drafts.entry(place).or_default().terms.looks_in = Some(folder);
            }
            (said, About::Compact(place, action)) => {
                let found = match said {
                    Ok(Reply::Told(found)) => Ok(found),
                    Ok(_) => return,
                    Err(why) => Err(why),
                };
                if self.shrinking.0 == place
                    && let Some(key) = self.shrinking.1.receive(&action, found)
                {
                    self.ahead.forget();
                    self.say(self.texts.get(key));
                }
            }
            (Err(why), About::Run(..)) => (self.started, self.notice) = (None, Some(why)),
            (Ok(_), About::Question(question)) => {
                let draft = self.drafts.get_mut(&(question.project.clone(), question.session.clone()));
                if let Some(draft) = draft.filter(|draft| draft.is_same(&question)) {
                    draft.sent();
                }
            }
            (Ok(Reply::Attached(kept, mut refused)), About::Draft(place)) => {
                let trouble = self.drafts.entry(place).or_default().attach(kept);
                refused.extend(trouble.map(|key| self.texts.get(key).to_owned()));
                self.notice = Some(refused.join("\n")).filter(|refused| !refused.is_empty());
            }
            (Ok(Reply::Shortened { was, now, file }), About::Draft(place)) => {
                self.drafts.entry(place).or_default().shorten(&was, &now, file);
                self.notice = None;
                self.say(self.texts.get("long_message_done"));
            }
            (Ok(Reply::Folder(folder)), About::Draft(place)) => {
                self.kept.keep_folder(&place.0, &folder);
                self.drafts.entry(place).or_default().folder = Some(folder);
                self.notice = None;
            }
            (Ok(Reply::Changes(changes)), About::Review(task)) => self.reviews.entry(task).or_default().receive(changes, Vec::new(), false),
            (Ok(Reply::Decided { said, is_bad, now }), About::Review(task)) => {
                self.duels.values_mut().for_each(|(known, _)| known.clear()); // it may have changed how one stands
                self.reviews.entry(task).or_default().receive(now, said, is_bad);
            }
            (Ok(Reply::Asked(ask)), About::Review(task)) => self.reviews.entry(task).or_default().ask(ask),
            (Ok(Reply::Text(text)), About::Draft(place)) => {
                self.drafts.entry(place).or_default().insert(&text);
                self.notice = None;
            }
            (Ok(Reply::Text(text)), About::Said(place)) => {
                let is_here = self.writing(shown).as_ref() == Some(&place);
                let cursor = composer::cursor(ctx).filter(|_| is_here);
                let cursor = self.drafts.entry(place).or_default().hear(&text, cursor);
                if is_here {
                    composer::put_cursor(ctx, cursor);
                    look::focus(ctx, composer::field());
                }
                self.notice = None;
            }
            (Err(key), About::Said(_)) => self.notice = Some(self.texts.get(&key).to_owned()),
            (Err(why), About::Review(task)) => self.reviews.entry(task).or_default().fail(why),
            (Ok(Reply::Rules(rules, refused)), About::Page(project)) => {
                if let Some(page) = self.page.as_mut().filter(|page| page.project == project) {
                    page.receive(*rules, &refused);
                }
            }
            (Err(why), About::Page(project)) => match self.page.as_mut().filter(|page| page.project == project) {
                Some(page) => page.fail(why),
                None => self.notice = Some(why),
            },
            (said, About::Settings(part)) => {
                let found = match said {
                    Ok(Reply::Told(found)) => Ok(found),
                    Ok(_) => return,
                    Err(why) => Err(why),
                };
                if let Some(language) = found.as_ref().ok().filter(|_| part == Part::Setup).and_then(|found| found["language"].as_str()) {
                    self.texts = Texts::of(if language == "es" { "es" } else { "en" });
                }
                self.program.receive(part, found);
            }
            (said, About::Home(project, what)) => self.settle(&project, what, said),
            (said, About::Quotas) => {
                self.quotas.is_reading = false;
                self.quotas.said = match said {
                    Ok(Reply::Said(said)) => Some(said).filter(|said| !said.is_empty()).map(Ok),
                    Ok(_) => None,
                    Err(why) => Some(Err(why)),
                };
            }
            (said, About::Spent) => {
                self.quotas.spent = match said {
                    Ok(Reply::Told(spent)) => Some(Ok(spent)),
                    Ok(_) => None,
                    Err(why) => Some(Err(why)),
                };
            }
            (Ok(Reply::Found(hits)), About::Found(word)) => self.found.receive(&word, Ok(hits)),
            (Err(why), About::Found(word)) => self.found.receive(&word, Err(why)),
            (Err(why), _) => self.notice = Some(why),
            (Ok(_), _) => {}
        }
    }

    fn act(&mut self, about: About, run: impl FnOnce(&std::path::Path) -> acts::Answer + Send + 'static) {
        self.pending.push(Pending { answer: self.reader.act(run), about });
    }

    /// Files and images that are dropped or pasted go with the message of the open chat.
    fn gather(&mut self, ctx: &egui::Context, shown: &Shown) {
        let dropped: Vec<PathBuf> = ctx.input(|input| input.raw.dropped_files.iter().filter_map(|file| file.path.clone()).collect());
        if let Some(page) = &self.page {
            if !dropped.is_empty() {
                let project = page.project.clone();
                self.change(&project, Change::Add(dropped));
            }
            return;
        }
        let Some(place) = shown.open.clone().filter(|_| self.hall.is_none()) else { return };
        if !dropped.is_empty() {
            self.act(About::Draft(place.clone()), move |home| acts::attach(home, &dropped));
        }
        if self.pasting.is_image(&ctx.input(|input| input.events.clone())) {
            self.act(About::Draft(place), acts::paste);
        }
    }

    fn send(&mut self, question: Question, is_confirmed: bool) {
        self.notice = None;
        self.marked = None;
        self.drawn = None; // go to the end, where the answer will be
        let sent = question.clone();
        self.act(About::Question(Box::new(question)), move |home| acts::send(home, &sent, is_confirmed));
    }

    fn postpone(&mut self, question: Question, when: When) {
        self.notice = None;
        self.marked = None;
        self.drawn = None;
        let (left, sender) = (question.clone(), Arc::clone(&self.reader.later));
        self.act(About::Question(Box::new(question)), move |home| acts::postpone(home, &left, &when, &sender));
    }

    fn review(&mut self, task: &str, decision: Decision) {
        let id = task.to_owned();
        let doing = if matches!(decision, Decision::Test { .. }) { "running_tests" } else { "loading" };
        self.reviews.entry(id.clone()).or_default().wait(doing);
        self.act(About::Review(id.clone()), move |home| match decision {
            Decision::Test { is_applied, accepted } => acts::test(home, &id, is_applied, accepted),
            Decision::Commit { message, is_confirmed } => acts::commit(home, &id, &message, is_confirmed),
            Decision::Apply(chosen) => acts::apply(home, &id, &chosen),
            Decision::Discard => acts::discard(home, &id),
            Decision::Undo { is_confirmed } => acts::undo(home, &id, is_confirmed),
            Decision::Repair { .. } => Ok(Reply::Done),
        });
    }

    fn go(&mut self, ctx: &egui::Context, project: &str, session: &str) {
        self.visit(project, session);
        ctx.request_repaint();
    }

    fn visit(&mut self, project: &str, session: &str) {
        self.reader.open(project, session);
        self.close_page();
        self.hall = None;
        self.marked = None;
        self.notice = None;
    }

    fn consult(&mut self, place: (String, String), opinion: Opinion, is_confirmed: bool) {
        self.notice = None;
        self.marked = None;
        self.drawn = None;
        self.act(About::Opinion(place, opinion.clone()), move |home| acts::consult(home, &opinion, is_confirmed));
    }

    /// A chat exists once something is sent in it. Until then only the window knows it.
    fn start_chat(&mut self, ctx: &egui::Context, project: &str, shown: &Shown) {
        self.start_chat_with(ctx, project, shown, String::new());
    }

    /// The same with something already written.
    fn start_chat_with(&mut self, ctx: &egui::Context, project: &str, shown: &Shown, text: String) {
        let session = new_chat(project, shown);
        self.go(ctx, project, &session);
        look::focus(ctx, composer::field());
        if !text.is_empty() {
            self.drafts.entry((project.to_owned(), session)).or_default().text = text;
        }
    }

    fn change(&mut self, project: &str, change: Change) {
        if let Some(page) = self.page.as_mut().filter(|page| page.project == project) {
            page.wait();
        }
        let project = project.to_owned();
        self.act(About::Page(project.clone()), move |home| acts::change(home, &project, change));
    }

    /// Leave the page of a project. What was written in it is kept.
    fn close_page(&mut self) {
        self.program = Settings::default();
        let Some(mut page) = self.page.take() else { return };
        for change in page.unkept() {
            self.change(&page.project, change);
        }
    }

    fn open_page(&mut self, project: &str) {
        if self.page.as_ref().is_some_and(|page| page.project == project) {
            return;
        }
        self.close_page();
        self.hall = None;
        let shown = self.reader.shown();
        let next = new_chat(project, &shown);
        let mut page = Page::new(project, next);
        page.home.folder = self.kept.folder(project);
        let has_folder = page.home.folder.is_some();
        self.page = Some(page);
        let name = project.to_owned();
        self.act(About::Page(name.clone()), move |home| acts::rules(home, &name));
        if has_folder {
            self.at_home(project, home::Act::Check);
        }
    }

    /// What came of something about the brief, the folder or the copy of a project.
    fn settle(&mut self, project: &str, what: &'static str, said: acts::Answer) {
        if let Ok(Reply::Folder(folder)) = &said {
            self.kept.keep_folder(project, folder);
        }
        let Some(page) = self.page.as_mut().filter(|page| page.project == project) else { return };
        if what == ELSEWHERE {
            match said {
                Ok(Reply::Told(found)) => page.elsewhere.receive(&found),
                Ok(Reply::Branch(chat)) => self.visit(project, &chat),
                Ok(_) => page.elsewhere.fail(),
                Err(why) => {
                    page.elsewhere.fail();
                    page.fail(why);
                }
            }
            return;
        }
        if what == LAND {
            match said {
                Ok(Reply::Told(known)) => page.home.land.receive(known),
                Ok(_) => page.home.land.fail(),
                Err(why) => {
                    page.home.land.fail();
                    page.home.fail(why);
                }
            }
            return;
        }
        match said {
            Err(why) => page.home.fail(why),
            Ok(Reply::Text(text)) => page.home.read(text),
            Ok(Reply::Folder(folder)) => {
                page.home.folder = Some(folder);
                page.home.land.forget();
                page.home.zero = Default::default();
                self.at_home(project, home::Act::Check);
            }
            Ok(Reply::Told(done)) => match what {
                "bundle_exporting" => page.home.pack(done),
                "bundle_importing" => {
                    page.home.say(home::imported(self.texts, &done));
                    let name = project.to_owned();
                    self.act(About::Page(name.clone()), move |home| acts::rules(home, &name));
                }
                "init_applying" => {
                    let results = done["results"].as_array().map(Vec::as_slice).unwrap_or_default();
                    let ended = results.iter().filter(|one| one["done"] == true).count().to_string();
                    let fields = [("done", ended.as_str()), ("total", &results.len().to_string())];
                    page.home.say(self.texts.with("init_applied_summary", &fields));
                    page.home.check(done["diagnosis"].clone());
                    page.home.zero = Default::default();
                    page.home.land.forget();
                }
                _ => page.home.check(done),
            },
            Ok(Reply::Said(said)) => page.home.say(said),
            Ok(_) => page.home.say(String::new()),
        }
    }

    /// Do something with the brief, the folder or the copy of the project whose page is open.
    fn at_home(&mut self, project: &str, act: home::Act) {
        let Some(page) = self.page.as_mut().filter(|page| page.project == project) else { return };
        let (name, folder) = (project.to_owned(), page.home.folder.clone().unwrap_or_default());
        let start = page.home.zero.chosen();
        let act = match act {
            // This does not make the rest of the page wait.
            home::Act::Land(act) => {
                self.act(About::Home(name.clone(), LAND), move |home| acts::land(home, &name, &folder, &act));
                return;
            }
            other => other,
        };
        let what = match &act {
            home::Act::Version(_) | home::Act::Change(_) => "loading",
            home::Act::Choose(_) | home::Act::Check => "init_checking",
            home::Act::Prepare(_) => "init_applying",
            home::Act::Preview | home::Act::Export(..) => "bundle_exporting",
            home::Act::Import(_) => "bundle_importing",
            home::Act::Visit(_) | home::Act::Begin | home::Act::Go(_) | home::Act::Land(_) => return,
        };
        page.home.wait(what);
        self.act(About::Home(name.clone(), what), move |home| match act {
            home::Act::Change(change) => acts::change(home, &name, change),
            home::Act::Version(version) => acts::brief_before(home, &name, &version),
            home::Act::Choose(owner) => {
                Ok(system::choose(system::Wanted::Folder, owner).into_iter().next().map_or(Reply::Done, Reply::Folder))
            }
            home::Act::Check => acts::folder(home, &folder, start, None),
            home::Act::Prepare(chosen) => acts::folder(home, &folder, start, Some(chosen)),
            home::Act::Preview => acts::preview(home, &name),
            home::Act::Export(left_out, owner) => acts::pack(home, &name, &left_out, owner),
            home::Act::Import(owner) => acts::unpack(home, &name, owner),
            home::Act::Visit(_) | home::Act::Begin | home::Act::Go(_) | home::Act::Land(_) => Ok(Reply::Done),
        });
    }

    /// Whoever answers the next message of the open chat.
    fn answer_with(&mut self, ctx: &egui::Context, who: String, shown: &Shown) {
        let Some(place) = shown.open.clone() else { return };
        let draft = self.drafts.entry(place).or_default();
        if draft.mode() != "chat" {
            let text = std::mem::take(&mut draft.text);
            draft.begin("chat", None, &text, &shown.voices);
        }
        (draft.to, draft.model) = (vec![who], String::new());
        draft.own();
        look::focus(ctx, composer::field());
    }

    /// Begin a way of working in an empty chat. Agents need a folder, which is chosen when it is not known.
    fn begin(&mut self, ctx: &egui::Context, mode: &'static str, shown: &Shown) {
        let Some(place) = shown.open.clone() else { return };
        let is_agent = matches!(mode, "agente" | "duel");
        let folder = self.kept.folder(&place.0).filter(|_| is_agent);
        if is_agent && folder.is_none() && system::HAS_DIALOGS {
            let owner = system::owner();
            return self.act(About::Begin(place, mode), move |_| {
                Ok(system::choose(system::Wanted::Folder, owner).into_iter().next().map_or(Reply::Done, Reply::Folder))
            });
        }
        let draft = self.drafts.entry(place).or_default();
        if !starters::is_own(self.texts, &draft.text) {
            draft.text.clear();
        }
        draft.begin(mode, folder, self.texts.get(&format!("starter_{mode}_text")), &shown.voices);
        composer::to_end(ctx, &draft.text);
        look::focus(ctx, composer::field());
    }

    fn stop(&mut self, shown: &Shown) {
        let working: Vec<String> = shown.turns.iter().filter(|turn| turn.is_working()).map(|turn| turn.id.clone()).collect();
        if !working.is_empty() {
            self.act(About::Other, move |home| acts::stop(home, &working));
        }
    }

    /// Escape stops what works in the chat, once there is nothing else for it to close.
    fn is_stop(&mut self, ctx: &egui::Context) -> bool {
        let has_popup = ctx.memory(|memory| memory.any_popup_open());
        let focused = ctx.memory(|memory| memory.focused());
        let is_free = self.sheet.is_none() && self.page.is_none() && self.hall.is_none() && self.cost.is_none() && !has_popup;
        let is_pressed = ctx.input(|input| input.key_pressed(Key::Escape));
        if matches!(ear::state(), ear::State::Listening(..)) || !is_free || !is_pressed || focused.is_some_and(|id| id != composer::field())
        {
            return false;
        }
        if focused.is_none() && self.panel.is_some() {
            self.close_panel();
            return false;
        }
        let place = self.writing(&self.reader.shown()).unwrap_or_default();
        !self.drafts.get(&place).is_some_and(|draft| draft.editing.is_some() || draft.naming.is_some() || draft.filling.is_some())
    }

    /// The keys that work wherever the user is.
    fn shortcuts(&mut self, ctx: &egui::Context, shown: &Shown) {
        if self.sheet.is_some() {
            return;
        }
        let pressed = |modifiers, key| ctx.input_mut(|input| input.consume_key(modifiers, key));
        // The one with more keys goes first, or the other would take it.
        if pressed(Modifiers::COMMAND | Modifiers::SHIFT, Key::F) {
            self.kept.keep(NO_SIDE, false);
            look::focus(ctx, search());
        } else if pressed(Modifiers::COMMAND, Key::K) {
            self.open_palette(ctx, None);
        } else if pressed(Modifiers::ALT, Key::N) || pressed(Modifiers::COMMAND, Key::N) {
            let project = shown.open.as_ref().map_or("general", |(project, _)| project);
            self.start_chat(ctx, project, shown);
        } else if pressed(Modifiers::ALT, Key::T) {
            self.open_hall(Hall::Today);
        } else if pressed(Modifiers::COMMAND, Key::B) {
            self.kept.keep(NO_SIDE, !self.kept.is_on(NO_SIDE));
        } else if pressed(Modifiers::COMMAND, Key::Comma) {
            self.open_settings(shown);
        } else if pressed(Modifiers::NONE, Key::F1) {
            self.sheet = Some(Sheet::Keys);
        }
    }

    /// Every command of the program, open at one when it is known which.
    fn open_palette(&mut self, ctx: &egui::Context, first: Option<(&str, Value)>) {
        self.sheet = Some(Sheet::Palette(Box::new(Palette::new(ctx, first))));
        self.act(About::Commands, acts::commands);
    }

    /// What is over the window. It is drawn before the rest, so that the keys are for it.
    fn sheet(&mut self, ctx: &egui::Context, shown: &Shown) {
        let act = match &mut self.sheet {
            Some(Sheet::Keys) if !palette::show_keys(ctx, &self.sky, self.texts) => return,
            Some(Sheet::Keys) => Some(palette::Act::Close),
            Some(Sheet::Palette(palette)) => palette.show(ctx, &self.sky, self.texts, shown, &score::locals(shown)),
            None => return,
        };
        match act {
            Some(palette::Act::Run(asked)) => self.act(About::Command, move |home| acts::command(home, &asked)),
            Some(palette::Act::Choose) => {
                let owner = system::owner();
                self.act(About::CommandFolder, move |_| {
                    Ok(system::choose(system::Wanted::Folder, owner).into_iter().next().map_or(Reply::Done, Reply::Folder))
                });
            }
            Some(palette::Act::Template(name)) => {
                self.sheet = None;
                let (Some(place), Some(template)) = (shown.open.clone(), shown.templates.iter().find(|one| one.name == name)) else {
                    return;
                };
                self.visit(&place.0, &place.1);
                if self.drafts.entry(place.clone()).or_default().start_filling(ctx, template) {
                    let project = place.0.clone();
                    self.act(About::Draft(place), move |home| acts::fill(home, &project, &name, &[]));
                    look::focus(ctx, composer::field());
                }
            }
            Some(palette::Act::Review(task)) => {
                self.sheet = None;
                if let Some((project, session)) = shown.open.clone() {
                    self.visit(&project, &session);
                }
                self.look_at(&task);
                self.show_turn(task);
            }
            Some(palette::Act::Close) => {
                self.sheet = None;
                look::focus(ctx, composer::field());
            }
            None => {}
        }
    }

    /// Keep what is being written, so that closing the window loses nothing. A chat is known once something was sent in it, and
    /// until then what is written in it is the one of the next new chat of its project.
    fn keep_drafts(&mut self, ctx: &egui::Context, shown: &Shown) {
        if !shown.is_read {
            return;
        }
        let known = |place: &(String, String)| {
            let is_known = shown.chats.iter().chain(&shown.away).any(|chat| (&chat.project, &chat.session) == (&place.0, &place.1));
            if is_known { place.1.clone() } else { String::new() }
        };
        let now = self.writing(shown);
        if let Some(place) = now.as_ref().filter(|place| !self.written.contains_key(*place)) {
            let chat = known(place);
            let (text, attached) = self.kept.draft(&place.0, &chat).unwrap_or_default();
            let draft = self.drafts.entry(place.clone()).or_default();
            if draft.text.is_empty() && draft.attached.is_empty() {
                (draft.text, draft.attached) = (text.clone(), attached.clone());
            }
            self.written.insert(place.clone(), Kepts { chat, text, attached });
        }
        let is_last = ctx.input(|input| input.viewport().close_requested());
        let left = KEEPING.saturating_sub(self.written_at.elapsed());
        if self.kept.is_late {
            ctx.request_repaint_after(left.max(KEEPING / 5));
            if left.is_zero() || is_last {
                self.kept.write();
                self.written_at = Instant::now();
            }
        }
        let mut is_kept = false;
        for (place, draft) in &self.drafts {
            let chat = known(place);
            if chat.is_empty() && now.as_ref() != Some(place) {
                continue;
            }
            // While a message is written again, the one that was being written waits.
            let own = draft.editing.as_ref().map_or(draft, |editing| &editing.before);
            let Some(before) = self.written.get_mut(place) else { continue };
            if (&before.chat, &before.text, &before.attached) == (&chat, &own.text, &own.attached) {
                continue;
            }
            if !left.is_zero() && !is_last {
                ctx.request_repaint_after(left);
                return;
            }
            if before.chat != chat {
                self.kept.keep_draft(&place.0, &before.chat, "", &[]);
            }
            self.kept.keep_draft(&place.0, &chat, &own.text, &own.attached);
            *before = Kepts { chat, text: own.text.clone(), attached: own.attached.clone() };
            is_kept = true;
        }
        if is_kept {
            self.written_at = Instant::now();
        }
    }

    /// Put one of them first in the chain of the project. The others go on after it, in their order.
    fn orchestrate(&mut self, who: &str, shown: &Shown) {
        let Some((project, _)) = shown.open.clone() else { return };
        let others: Vec<&String> = shown.crew.chain.iter().filter(|name| *name != who).collect();
        let relay: Vec<String> = others.iter().map(|name| score::name_of(name)).collect();
        let (name, relay) = (score::name_of(who), relay.join(self.texts.get("list_then")));
        let key = if relay.is_empty() { "orchestrator_set" } else { "orchestrator_set_with_relay" };
        let said = self.texts.with(key, &[("provider", &name), ("project", &project), ("relay", &relay)]);
        let chain: Vec<&str> = std::iter::once(who).chain(others.into_iter().map(String::as_str)).collect();
        let change = Change::Rules(serde_json::json!({"cadena": chain}));
        self.act(About::Crew(said), move |home| acts::change(home, &project, change));
    }

    /// A new user comes here first.
    fn welcome(&mut self) {
        self.open_hall(Hall::Welcome);
        self.set_up(None);
    }

    /// The settings of the open project, with the ones of the whole program below.
    fn open_settings(&mut self, shown: &Shown) {
        let project = self.project_now(shown).to_owned();
        self.open_page(if project.is_empty() { "general" } else { &project });
        if let Some(page) = &mut self.page {
            page.show_rules();
        }
    }

    fn set_up(&mut self, change: Option<Value>) {
        self.program.wait(Part::Setup);
        let access = Arc::clone(&self.reader.access);
        self.act(About::Settings(Part::Setup), move |home| acts::set_up(home, &access, change));
    }

    fn settle_copies(&mut self, change: Option<Value>) {
        self.program.wait(Part::Copies);
        self.act(About::Settings(Part::Copies), move |home| acts::copies(home, change));
    }

    fn settle_skills(&mut self, change: Option<Value>) {
        self.program.wait(Part::Skills);
        self.act(About::Settings(Part::Skills), move |home| acts::skills(home, change));
    }

    fn check_health(&mut self, decided: Option<(i64, bool)>) {
        self.program.wait(Part::Health);
        self.act(About::Settings(Part::Health), move |home| acts::health(home, decided));
    }

    fn set_program(&mut self, ctx: &egui::Context, act: settings::Act, shown: &Shown) {
        match act {
            settings::Act::SetUp(change) => self.set_up(change),
            settings::Act::Links(is_on) => self.act(About::Other, move |home| acts::visit_links(home, is_on)),
            settings::Act::Copy(change) => {
                self.program.promise(if change["action"] == "now" { "backup_done" } else { "backup_restored" });
                self.settle_copies(Some(change));
            }
            settings::Act::Skill(change) => self.settle_skills(Some(change)),
            settings::Act::Voices(is_wanted) => {
                let texts = self.texts;
                let done = texts.get("voices_ready").to_owned();
                self.act(About::Other, move |home| {
                    match is_wanted {
                        true => natural::fetch(home).map(|is_done| if is_done { Reply::Said(done) } else { Reply::Done }),
                        false => natural::KIT.forget(home).map(|()| Reply::Done),
                    }
                    .map_err(|why| texts.get(if is_wanted { why } else { "voices_not_removed" }).to_owned())
                });
            }
            settings::Act::Deafen => {
                let failed = self.texts.get("ear_not_removed");
                self.act(About::Other, move |home| ear::forget(home).map(|()| Reply::Done).map_err(|_| failed.to_owned()));
            }
            settings::Act::Health => self.check_health(None),
            settings::Act::Memory(id, is_kept) => self.check_health(Some((id, is_kept))),
            settings::Act::Sky(sky) => self.wear(ctx, sky),
            settings::Act::Keys(keys) => {
                self.kept.keep(settings::KEYS, keys);
                tray::settle(self.kept.is_on(settings::STAYS), keys);
            }
            settings::Act::Keep(settings::STAYS, is_on) => {
                self.kept.keep(settings::STAYS, is_on);
                tray::settle(is_on, self.kept.word(settings::KEYS));
            }
            settings::Act::Keep(settings::MUTE, is_on) => {
                self.kept.keep(settings::MUTE, is_on);
                if is_on && self.singing.take().is_some() {
                    system::play(Vec::new());
                }
            }
            settings::Act::Keep(name, is_on) => {
                self.kept.keep(name, is_on);
                let bell = &self.reader.bell;
                let place = match name {
                    settings::SINGS => &bell.sings,
                    settings::READS => &bell.reads,
                    _ => &bell.tells,
                };
                place.store(is_on, Ordering::Relaxed);
                if is_on && name == settings::SINGS {
                    system::play(crate::song::chime(&[2])); // so that it is known how it sounds
                }
            }
            settings::Act::Browse(page) => crate::commands::app::open(&page),
            settings::Act::Start => {
                self.hall = None;
                if shown.open.is_none() {
                    self.start_chat(ctx, "general", shown);
                }
                look::focus(ctx, composer::field());
            }
            settings::Act::Guide => self.welcome(),
        }
    }

    fn wear(&mut self, ctx: &egui::Context, sky: Sky) {
        self.sky = sky;
        self.kept.keep("sky", sky.name);
        sky.wear(ctx);
    }

    fn open_hall(&mut self, hall: Hall) {
        self.close_page();
        self.hall = Some(hall);
    }

    /// The page of today, the one of the quotas or the settings.
    fn hall(&mut self, ui: &mut Ui, shown: &Shown) {
        let is_escape = ui.memory(|memory| memory.focused().is_none()) && ui.input(|input| input.key_pressed(Key::Escape));
        let (locals, can_hear) = (score::locals(shown), ear::is_ready(self.reader.home()));
        let has_voices = natural::KIT.is_ready(self.reader.home());
        let (name, place) = match &self.hall {
            Some(Hall::Welcome) => ("welcome_title", String::new()),
            _ => ("today", score::long_day(self.texts, crate::clock::day_of(crate::clock::now()).unwrap_or_default())),
        };
        let is_left = self.page_title(ui, self.texts.get(name), &place, shown) || is_escape;
        match &mut self.hall {
            Some(Hall::Today) => match agenda::show(ui, &self.sky, self.texts, shown, &locals) {
                Some(agenda::Act::Open { place: (project, session), task, is_review }) => {
                    self.visit(&project, &session);
                    if !task.is_empty() {
                        self.marked = Some(task.clone());
                        self.go_to = Some(task.clone());
                    }
                    if is_review {
                        self.look_at(&task);
                    }
                }
                Some(agenda::Act::Project(project)) => self.open_page(&project),
                Some(agenda::Act::Dismiss(tasks)) => self.act(About::Other, move |home| acts::dismiss(home, &tasks)),
                None => {}
            },
            Some(Hall::Welcome) => {
                let view = View {
                    sky: &self.sky,
                    texts: self.texts,
                    shown,
                    locals: &locals,
                    project: "",
                    phones: self.phones.as_ref(),
                    can_hear,
                    has_voices,
                };
                if let Some(act) = self.program.show(ui, &view) {
                    self.set_program(&ui.ctx().clone(), act, shown);
                }
            }
            None => {}
        }
        if is_left {
            self.hall = None;
        }
    }

    fn page(&mut self, ui: &mut Ui, shown: &Shown) {
        let Some(page) = &self.page else { return };
        if page.is_of_rules() && self.program.begin() {
            self.settle_skills(None);
            self.settle_copies(None);
            self.check_health(None);
        }
        let locals = score::locals(shown);
        if self.page.as_ref().is_some_and(Page::is_home) {
            self.compose_beside(ui, shown, &locals);
        }
        let Some(page) = &self.page else { return };
        let (name, place) = page.title(self.texts, shown);
        let is_escape = ui.memory(|memory| memory.focused().is_none()) && ui.input(|input| input.key_pressed(Key::Escape));
        let is_left = self.page_title(ui, &name, &place, shown) || is_escape;
        let Some(page) = &mut self.page else { return };
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        let (project, can_hear) = (page.project.clone(), ear::is_ready(self.reader.home()));
        let has_voices = natural::KIT.is_ready(self.reader.home());
        let view = View {
            sky: &self.sky,
            texts: self.texts,
            shown,
            locals: &locals,
            project: &project,
            phones: self.phones.as_ref(),
            can_hear,
            has_voices,
        };
        let act = page.show(ui, &view, margin, &mut self.program, |name| self.kept.is_on(name));
        match act {
            Some(project::Act::Change(change)) => self.change(&project, change),
            Some(project::Act::File(chat, away)) => self.put(&chat, away),
            Some(project::Act::Home(home::Act::Land(land::Act::Ask(question)))) => {
                self.start_chat_with(&ui.ctx().clone(), &project, shown, question);
            }
            Some(project::Act::Home(act)) => self.at_home(&project, act),
            Some(project::Act::Elsewhere(act)) => {
                let name = project.clone();
                self.act(About::Home(project, ELSEWHERE), move |home| match act {
                    elsewhere::Act::Look => acts::elsewhere(home),
                    elsewhere::Act::Bring(id) => acts::bring(home, &name, &id),
                });
            }
            Some(project::Act::Visit(session)) => self.visit(&project, &session),
            Some(project::Act::Begin) => self.start_chat(&ui.ctx().clone(), &project, shown),
            Some(project::Act::Program(act)) => self.set_program(&ui.ctx().clone(), act, shown),
            None if is_left => self.close_page(),
            None => {}
        }
    }

    /// The first page of a project has where to begin its next chat.
    fn compose_beside(&mut self, ui: &mut Ui, shown: &Shown, locals: &[String]) {
        let Some((project, session)) = self.writing(shown) else { return };
        let is_same = shown.open.as_ref().is_some_and(|(open, _)| *open == project);
        let mut own = Shown { open: Some((project.clone(), session.clone())), turns: Vec::new(), ..shown.clone() };
        if !is_same {
            (own.templates, own.remembered, own.edits) = Default::default();
        }
        self.below(ui, |window, ui| window.compose(ui, &own, &project, &session, locals));
    }

    /// The chat that began in the first page of its project goes on in its own.
    fn leave_home(&mut self, project: &str, session: &str) {
        if self.page.is_some() {
            self.visit(project, session);
        }
    }

    /// The place of the message, under everything else.
    fn below(&mut self, ui: &mut Ui, show: impl FnOnce(&mut Self, &mut Ui)) {
        let edge = ((ui.available_width() - 860.0) / 2.0).max(top::GUTTER);
        let below = Frame::none().fill(self.sky.ground).inner_margin(Margin { left: edge, right: edge, top: 8.0, bottom: 10.0 });
        let place = TopBottomPanel::bottom("composer").frame(below).show_separator_line(false);
        place.show_inside(ui, |ui| show(self, ui));
    }

    /// The chat of what is being written now: the open one, or the next one of the project whose first page is open.
    fn writing(&self, shown: &Shown) -> Option<(String, String)> {
        match &self.page {
            Some(page) if page.is_home() => Some((page.project.clone(), page.next.clone())),
            _ => shown.open.clone(),
        }
    }

    /// Archive a chat, throw it away, or bring it back.
    fn put(&mut self, chat: &Chat, away: Option<Away>) {
        self.put_away = away.map(|_| Chat { away, ..chat.clone() });
        let state = away.map(|away| if away == Away::Trash { "eliminado" } else { "archivado" });
        self.file(chat, serde_json::json!({"estado": state}));
    }

    fn file(&mut self, chat: &Chat, change: serde_json::Value) {
        let (project, session) = (chat.project.clone(), chat.session.clone());
        self.act(About::Other, move |home| acts::file(home, &project, &session, change));
    }

    /// Do what was chosen in the menu of a chat.
    fn arrange(&mut self, ctx: &egui::Context, chat: &Chat, filing: Filing, shown: &Shown) {
        match filing {
            Filing::Rename => {
                self.wanted.clear();
                if !is_open(shown, chat) || self.page.is_some() || self.hall.is_some() {
                    self.go(ctx, &chat.project, &chat.session);
                }
                self.renaming = Some(((chat.project.clone(), chat.session.clone()), chat.title.clone()));
            }
            Filing::Export => {
                let (project, session, owner) = (chat.project.clone(), chat.session.clone(), system::owner());
                self.act(About::Other, move |home| acts::export(home, &project, &session, owner));
            }
            Filing::Compact => {
                let place = (chat.project.clone(), chat.session.clone());
                self.go(ctx, &chat.project, &chat.session);
                self.panel = Some(Tab::Context);
                self.compact(&place, serde_json::json!({"action": "preview"}));
            }
            Filing::Pin(is_pinned) => self.file(chat, serde_json::json!({"pinned": is_pinned})),
            Filing::Away(away) => {
                if is_open(shown, chat) {
                    let others = || shown.chats.iter().filter(|other| *other != chat);
                    match others().find(|other| other.project == chat.project).or_else(|| others().next()) {
                        Some(next) => self.go(ctx, &next.project, &next.session),
                        None => self.start_chat(ctx, &chat.project, shown),
                    }
                }
                self.put(chat, Some(away));
            }
        }
    }

    fn menus(&self) -> Menus {
        Menus { sky: self.sky, texts: self.texts }
    }

    fn menu(&self, ui: &mut Ui, chat: &Chat) -> Option<Filing> {
        let mut chosen = None;
        self.menus().wear(ui);
        let mut item = |key: &str, hint: &str, filing: Filing| {
            let button = Button::new(self.texts.get(key));
            let button = ui.add(if hint.is_empty() { button } else { button.shortcut_text(self.texts.get(hint)) });
            if button.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                chosen = Some(filing);
            }
        };
        item("rename", "", Filing::Rename);
        item(if chat.pinned { "unpin" } else { "pin_top" }, "", Filing::Pin(!chat.pinned));
        item("export_markdown", "", Filing::Export);
        if chat.turns > 1 {
            item(if chat.turns >= LONG_CHAT { "compact_suggest" } else { "compact_open" }, "", Filing::Compact);
        }
        item("archive", "archive_hint", Filing::Away(Away::Archived));
        item("delete", "delete_hint", Filing::Away(Away::Trash));
        if chosen.is_some() {
            ui.close_menu();
        }
        chosen
    }

    fn compose(&mut self, ui: &mut Ui, shown: &Shown, project: &str, session: &str, locals: &[String]) {
        let place = (project.to_owned(), session.to_owned());
        let folder = self.kept.folder(project);
        let composer = Composer {
            sky: &self.sky,
            texts: self.texts,
            shown,
            locals,
            is_sending: self.pending.iter().any(|pending| matches!(pending.about, About::Question(_))),
            notice: self.notice.as_deref(),
            ahead: &self.ahead,
            folder: folder.as_deref(),
            cost: self.cost.as_ref().filter(|cost| cost.place == place).map(|cost| (cost.title.as_str(), cost.preview.as_str())),
        };
        let draft = self.drafts.entry(place.clone()).or_default();
        draft.recall(&shown.remembered, &shown.voices);
        draft.fit(&shown.voices);
        let before = (draft.mode(), draft.choice());
        let act = composer.show(ui, draft);
        let now = (draft.mode(), draft.choice());
        let too_long = draft.too_long();
        // Whoever the user chooses is the one of the next chats too, and to leave it to Chorastra forgets them. Another way of
        // working has its own.
        let is_chosen = now.0 == before.0 && now.1 != before.1;
        if is_chosen && draft.editing.is_none() && !shown.voices.is_empty() {
            draft.own();
            let (mode, choice) = now;
            let is_nobody = draft.to.is_empty();
            let is_whole = !matches!(mode, "council" | "audit") || draft.to.len() > usize::from(mode == "council");
            let choice = if is_nobody { Value::Null } else { choice };
            if is_whole && shown.remembered.get(mode).unwrap_or(&Value::Null) != &choice {
                let project = project.to_owned();
                self.act(About::Other, move |home| acts::prefer(home, &project, mode, choice));
            }
        }
        if let Some(text) = too_long {
            self.act(About::Draft(place.clone()), move |home| acts::shorten(home, &text));
        }
        let draft = self.drafts.entry(place.clone()).or_default();
        match act {
            Some(Act::Send) => match draft.question(project, session, &shown.voices).and_then(|one| audited(one, self.ahead.chosen())) {
                Ok(question) => {
                    // A local model spends no quota, so there is nothing to accept.
                    let auditor = question.terms.auditor.iter().map(|(name, _)| name);
                    let is_accepted =
                        !costs(shown, &question.to.iter().chain(auditor).chain(&question.checks_by).cloned().collect::<Vec<_>>());
                    self.send(question, is_accepted);
                    self.leave_home(project, session);
                    look::focus(ui.ctx(), composer::field());
                }
                Err(key) => self.notice = Some(self.texts.get(key).to_owned()),
            },
            Some(Act::Postpone(when)) => {
                match draft.question(project, session, &shown.voices).and_then(|one| audited(one, self.ahead.chosen())) {
                    Ok(question) => {
                        self.postpone(question, when);
                        self.leave_home(project, session);
                    }
                    Err(key) => self.notice = Some(self.texts.get(key).to_owned()),
                }
            }
            Some(Act::Fill(name, fields)) => {
                let project = project.to_owned();
                self.act(About::Draft(place), move |home| acts::fill(home, &project, &name, &fields));
                look::focus(ui.ctx(), composer::field());
            }
            Some(Act::Spend(is_accepted)) => {
                if let Some(cost) = self.cost.take().filter(|_| is_accepted) {
                    match cost.asked {
                        Asked::Question(question) => self.send(question, true),
                        Asked::Retry(question) => self.ask_again(question),
                        Asked::Run(run) => {
                            self.started = Some((run.task.clone(), Instant::now()));
                            self.act(About::Run(place, run.clone()), move |home| acts::run(home, &run, true));
                        }
                        Asked::Opinion(opinion) => self.consult(place, opinion, true),
                        Asked::Approval(task, without) => self.act(About::Other, move |home| acts::approve(home, &task, &without)),
                        Asked::Again(task, by) => self.act(About::Other, move |home| acts::try_again(home, &task, &by)),
                    }
                }
            }
            Some(Act::Choose(wanted)) => {
                let owner = system::owner();
                self.act(About::Draft(place), move |home| match system::choose(wanted, owner) {
                    chosen if chosen.is_empty() => Ok(Reply::Done),
                    chosen => acts::attach(home, &chosen),
                });
            }
            Some(Act::Listen) => {
                self.notice = None;
                if matches!(ear::state(), ear::State::Listening(..)) {
                    ear::finish();
                } else if ear::is_ready(self.reader.home()) {
                    self.act(About::Said(place), |home| Ok(ear::listen(home)?.map_or(Reply::Done, Reply::Text)));
                } else {
                    draft.is_deaf = true;
                }
            }
            Some(Act::Fetch(is_wanted)) => {
                draft.is_deaf = false;
                if is_wanted {
                    let ready = self.texts.get("ear_ready").to_owned();
                    self.act(About::Said(place), move |home| Ok(if ear::fetch(home)? { Reply::Said(ready) } else { Reply::Done }));
                }
            }
            Some(Act::Name(word)) => {
                draft.terms.looks_in = draft.terms.looks_in.take().or(folder);
                let folder = draft.terms.looks_in.clone();
                self.act(About::Names(place, word.clone()), move |home| acts::names(home, folder.as_deref(), &word));
            }
            Some(Act::LookIn) => {
                let owner = system::owner();
                self.act(About::LookIn(place), move |_| {
                    Ok(system::choose(system::Wanted::Folder, owner).into_iter().next().map_or(Reply::Done, Reply::Folder))
                });
            }
            Some(Act::Failures) => {
                let (project, folder) = (project.to_owned(), draft.folder.clone().or_else(|| draft.terms.looks_in.clone()));
                self.say(self.texts.get("checks_running"));
                self.act(About::Draft(place), move |home| acts::failures(home, &project, folder.as_deref()));
            }
            Some(Act::Context) if self.panel == Some(Tab::Context) => self.close_panel(),
            Some(Act::Context) => self.panel = Some(Tab::Context),
            Some(Act::Read(earlier)) => {
                let word = |name: &str| earlier[name].as_str().unwrap_or_default().to_owned();
                self.go(ui.ctx(), &word("project"), &word("session"));
                self.show_turn(word("task"));
            }
            Some(Act::Hush) => self.ahead.hush(),
            Some(Act::Stop) => self.stop(shown),
            None => {}
        }
        let place = (project.to_owned(), session.to_owned());
        let draft = self.drafts.entry(place).or_default();
        let wanted = shown.is_read.then(|| draft.about(project, session, shown, self.ahead.chosen()));
        if let Some(wanted) = self.ahead.follow(ui, wanted) {
            self.act(About::Ahead(wanted.clone()), move |home| acts::ahead(home, &wanted));
        }
    }

    fn chat(&mut self, ui: &mut Ui, shown: &Shown) {
        let Some((project, session)) = &shown.open else {
            // Without any chat, the first one is ready to be written.
            match &shown.trouble {
                Some(why) => drop(ui.centered_and_justified(|ui| ui.label(RichText::new(why).color(self.sky.muted)))),
                None if shown.is_read => self.start_chat(ui.ctx(), "general", shown),
                None => {}
            }
            return;
        };
        let known = shown.chats.iter().find(|chat| is_open(shown, chat));
        let locals = score::locals(shown);
        let parts = score::cast(self.texts, shown);
        let is_folded = self.kept.is_on(FOLDED);
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(top::GUTTER);
        self.below(ui, |window, ui| window.compose(ui, shown, project, session, &locals));
        ui.spacing_mut().item_spacing.y = 0.0;
        self.head(ui, shown, project, known);
        // In a low window the conversation needs the room more than the score.
        let has_room = !is_folded && ui.available_height() > 2.0 * score::HEIGHT;
        let sung = self.singing.as_ref().and_then(|song| Some((song.at()? / song.beat) as usize));
        let (turns, chosen) = (&shown.turns[..], self.marked.as_deref());
        let score = Score { sky: &self.sky, texts: self.texts, project, parts: &parts, turns, locals: &locals, chosen, sung };
        match has_room.then(|| score::show(ui, &score)).flatten() {
            // The same column again lets go of the turn, and the chat follows its end as before.
            Some(score::Act::Turn(turn)) => {
                self.marked = if self.marked.as_deref() == Some(&turn) { None } else { Some(turn) };
                self.go_to.clone_from(&self.marked);
            }
            Some(score::Act::Voice(who)) => {
                self.threads.who = Some(who);
                self.open_panel(Tab::Threads, shown);
            }
            Some(score::Act::All) => {
                self.threads.who = None;
                self.open_panel(Tab::Threads, shown);
            }
            None => {}
        }
        self.conduct(ui, shown, &parts);
        ui.spacing_mut().item_spacing.y = 6.0;
        let is_new = self.drawn.as_ref() != Some(&(project.clone(), session.clone()));
        let mut area = ScrollArea::vertical().id_salt((project, session)).auto_shrink(false);
        area = area.stick_to_bottom(self.marked.is_none() && !shown.turns.is_empty());
        if is_new {
            self.drawn = Some((project.clone(), session.clone()));
            // An empty chat is read from the beginning.
            area = area.vertical_scroll_offset(if shown.turns.is_empty() { 0.0 } else { f32::MAX / 4.0 });
        }
        area.show(ui, |ui| {
            Frame::none().inner_margin(Margin { left: margin, right: margin, top: 20.0, bottom: 40.0 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(why) = &shown.trouble {
                    ui.colored_label(self.sky.bad, why);
                }
                let is_waiting = shown.later.iter().any(|one| one.project == *project && one.session == *session);
                if shown.turns.is_empty() && !is_waiting && shown.trouble.is_none() && shown.is_read {
                    match starters::show(ui, &self.sky, self.texts, &shown.voices) {
                        Some(starters::Act::Begin(mode)) => self.begin(ui.ctx(), mode, shown),
                        Some(starters::Act::Use(who)) => self.answer_with(ui.ctx(), who, shown),
                        None => {}
                    }
                }
                let mut seek = None;
                for turn in &shown.turns {
                    let group: Vec<&Turn> = shown.turns.iter().filter(|other| turn.duel.is_some() && other.duel == turn.duel).collect();
                    let is_first = group.first().is_none_or(|first| first.id == turn.id);
                    let place = match &turn.duel {
                        Some(_) if !is_first => continue,
                        Some(duel) if group.len() > 1 => self.duel(ui, duel, &group, shown, &locals),
                        _ => self.turn(ui, turn, shown, &locals),
                    };
                    let is_wanted = |turn: &Turn| self.go_to.as_deref() == Some(&turn.id);
                    if is_wanted(turn) || group.iter().any(|turn| is_wanted(turn)) {
                        seek = Some(place);
                    }
                }
                for one in shown.later.iter().filter(|one| one.project == *project && one.session == *session) {
                    self.waiting(ui, one);
                }
                // Asked at the end: a block of code scrolls too, and would keep the request for itself.
                if let Some(place) = seek {
                    ui.scroll_to_rect(place.expand(14.0), Some(Align::TOP));
                    self.go_to = None;
                }
            });
        });
    }

    /// Ask a question again in a new chat, once the user knows that it spends quota again.
    fn retry(&mut self, turn: &Turn, to: Vec<String>, shown: &Shown) {
        let place = shown.open.clone().unwrap_or_default();
        let question = again(turn, to, &place);
        if !costs(shown, &question.to) {
            return self.ask_again(question);
        }
        let names: Vec<String> = question.to.iter().map(|name| score::name_of(name)).collect();
        let title = self.texts.with("retry_with", &[("providers", &names.join(self.texts.get("list_and")))]);
        let preview = self.texts.get("retry_confirm_preview").to_owned();
        self.cost = Some(Cost { place, asked: Asked::Retry(question), title, preview });
    }

    fn ask_again(&mut self, question: Question) {
        self.notice = None;
        let sent = question.clone();
        self.act(About::Question(Box::new(question)), move |home| acts::retry(home, &sent));
    }

    /// Write a message again, in the field of the chat.
    fn edit(&mut self, ui: &Ui, turn: &Turn, shown: &Shown) {
        let Some(place) = shown.open.clone() else { return };
        self.notice = None;
        self.drafts.entry(place.clone()).or_default().edit(turn, &shown.voices);
        let task = turn.id.clone();
        self.act(About::Draft(place), move |home| acts::attached_to(home, &task));
        look::focus(ui.ctx(), composer::field());
    }

    fn branch(&mut self, turn: &Turn, shown: &Shown) {
        let Some((project, session)) = shown.open.clone() else { return };
        let task = turn.id.clone();
        self.act(About::Branch(project.clone()), move |home| acts::branch(home, &project, &session, &task));
    }
}

/// Who can do something now with some data. The one of the job only goes to local models.
fn ready<'a>(voices: &'a [Voice], data: &str) -> Vec<&'a Voice> {
    let is_ready = |voice: &&Voice| voice.trouble.is_none() && !(voice.is_paid && data == "work");
    let mut ready: Vec<&Voice> = voices.iter().filter(is_ready).collect();
    ready.sort_by_key(|voice| voice.is_paid);
    ready
}

/// Whether the user has said which of the answers is good.
fn is_decided(turn: &Turn) -> bool {
    turn.answers.iter().filter_map(|answer| answer.verdict.as_ref()).any(|verdict| verdict.is_good)
}

/// Everybody who was asked, once.
fn asked_to(turn: &Turn) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for answer in &turn.answers {
        if !names.contains(&answer.provider) {
            names.push(answer.provider.clone());
        }
    }
    names
}

/// The question of a turn, for a new chat with what was said before it.
fn again(turn: &Turn, to: Vec<String>, (project, session): &(String, String)) -> Question {
    Question {
        project: project.clone(),
        session: session.clone(),
        text: turn.asked.clone(),
        to,
        effort: composer::effort_of(&turn.sent.effort),
        terms: Terms { data: composer::data_of(&turn.sent.data), connections: composer::taken(&turn.sent), ..Terms::default() },
        instead_of: Some(turn.id.clone()),
        ..Question::default()
    }
}

/// What Chorastra decided about a question, a line for each thing.
fn decided(texts: &Texts, turn: &Turn) -> String {
    let sent = &turn.sent;
    let name = |answer: &Answer| {
        let who = score::name_of(&answer.provider);
        if answer.model.is_empty() { who } else { format!("{who} ({})", answer.model) }
    };
    let mut lines = vec![turn.answers.iter().map(name).collect::<Vec<_>>().join(" + ")];
    if !sent.rules.is_empty() {
        lines.push(texts.with("orq_by_rule", &[("rules", &sent.rules.join("; "))]));
    }
    if let Some((turns, tokens, memory)) = &sent.history {
        let memory = if memory.is_empty() { String::new() } else { format!(" {memory}") };
        lines.push(texts.with("orq_history", &[("budget", &memory), ("count", &turns.to_string()), ("tokens", &tokens.to_string())]));
    }
    lines.extend(sent.notes_of.as_ref().map(|project| texts.with("orq_memory", &[("project", project)])));
    lines.extend(sent.pieces.map(|count| texts.with("orq_context", &[("count", &count.to_string())])));
    if !sent.data.is_empty() {
        lines.push(texts.with("orq_data", &[("data", &sent.data)]));
    }
    if !sent.effort.is_empty() {
        lines.push(texts.with("orq_effort", &[("effort", &sent.effort)]));
    }
    let [input, cached, output] = [0, 1, 2].map(|at| turn.answers.iter().map(|answer| answer.tokens[at]).sum::<f64>());
    if input + output > 0.0 {
        let key = if cached > 0.0 { "orq_io_cached" } else { "orq_io" };
        let [input, cached, output] = [input, cached, output].map(|count| score::thousands(texts, count));
        lines.push(texts.with(key, &[("input", &input), ("cached", &cached), ("output", &output)]));
    }
    lines.join("\n")
}

/// Who can review the answers of a question: everybody who is there, but not whoever gave the only answer.
fn readers<'a>(turn: &Turn, voices: &'a [Voice]) -> Vec<&'a Voice> {
    let is_ready = turn.is_question && turn.step.is_none() && !turn.is_inherited && !turn.is_working();
    let done: Vec<&Answer> = turn.answers.iter().filter(|answer| answer.state == State::Done && !answer.said.is_empty()).collect();
    let is_own = |voice: &Voice| turn.answers.len() == 1 && turn.answers[0].provider == voice.name;
    let is_enough = is_ready && !done.is_empty() && (done.len() > 1 || turn.answers.len() == 1);
    let is_allowed = |voice: &Voice| !(voice.is_paid && turn.sent.data == "work");
    voices.iter().filter(|voice| is_enough && voice.trouble.is_none() && is_allowed(voice) && !is_own(voice)).collect()
}

/// A chat is named after the moment it starts, until it has a title.
fn new_name() -> String {
    crate::clock::plain_minute(crate::clock::now()).unwrap_or_default()
}

/// The name of a chat that starts now.
pub fn new_chat(project: &str, shown: &Shown) -> String {
    free_name(&new_name(), project, shown.chats.iter().chain(&shown.away))
}

/// The name, with a number when the project already has a chat with it.
fn free_name<'a>(name: &str, project: &str, chats: impl Iterator<Item = &'a Chat> + Clone) -> String {
    let is_taken = |name: &str| chats.clone().any(|chat| chat.project == project && chat.session == name);
    let numbered = (2..).map(|number| format!("{name} {number}"));
    std::iter::once(name.to_owned()).chain(numbered).find(|name| !is_taken(name)).unwrap_or_default()
}

/// Whether the project and the title have every word, in any order.
fn has(chat: &Chat, wanted: &str) -> bool {
    let all = format!("{} {}", chat.project, chat.title).to_lowercase();
    wanted.to_lowercase().split_whitespace().all(|word| all.contains(word))
}

/// The field that looks for a chat.
fn search() -> egui::Id {
    egui::Id::new("find-chats")
}

fn is_open(shown: &Shown, chat: &Chat) -> bool {
    shown.open.as_ref().is_some_and(|(project, session)| *project == chat.project && *session == chat.session)
}

/// The mark of the program, drawn point by point: the ring, the heart and the moon.
fn icon() -> Arc<IconData> {
    const SIZE: u32 = 64;
    let mut rgba = Vec::with_capacity((SIZE * SIZE * 4) as usize);
    for place in 0..SIZE * SIZE {
        let (x, y) = ((place % SIZE) as f32 + 0.5, (place / SIZE) as f32 + 0.5);
        let (center, moon) = ((x - 29.0).hypot(y - 35.0), (x - 49.0).hypot(y - 15.0));
        let (color, inside) = if moon < 14.0 {
            (SKIES[0].star, 10.0 - moon)
        } else if center < 13.0 {
            (SKIES[0].ink, 8.5 - center)
        } else {
            (SKIES[0].ink, 3.2 - (center - 24.0).abs())
        };
        rgba.extend([color.r(), color.g(), color.b(), ((inside + 0.5).clamp(0.0, 1.0) * 255.0) as u8]);
    }
    Arc::new(IconData { rgba, width: SIZE, height: SIZE })
}

#[cfg(test)]
#[path = "picture.rs"]
mod picture;

#[cfg(test)]
mod tests {
    use eframe::egui::{Context, Event, Key, Modifiers, RawInput, Rect, pos2};

    use super::*;
    use crate::data::Voice;

    fn chat(project: &str, title: &str) -> Chat {
        Chat { project: project.into(), session: title.into(), title: title.into(), ..Chat::default() }
    }

    #[test]
    fn typing_after_the_shortcut_leaves_the_chats_with_every_word() {
        let home = std::env::temp_dir().join(format!("chorastra-native-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        let ctx = Context::default();
        look::letters(&ctx);
        let shown = Shown { chats: vec![chat("garden", "Watering plan"), chat("choir", "Plan of concerts")], ..Shown::default() };
        let mut frame = |events: Vec<Event>| {
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 600.0)));
            let _ = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| {
                window.shortcuts(ctx, &shown);
                CentralPanel::default().show(ctx, |ui| window.side(ui, &shown));
            });
            window.wanted.clone()
        };
        let modifiers = Modifiers::COMMAND | Modifiers::SHIFT;
        let search = Event::Key { key: Key::F, physical_key: None, pressed: true, repeat: false, modifiers };
        frame(vec![]);
        frame(vec![search]);
        let wanted = frame(vec![Event::Text("PLAN gard".into())]);
        assert_eq!(wanted, "PLAN gard");
        let found: Vec<&str> = shown.chats.iter().filter(|chat| has(chat, &wanted)).map(|chat| chat.project.as_str()).collect();
        assert_eq!(found, ["garden"]);
        let escape = Event::Key { key: Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        assert_eq!(frame(vec![escape]), "");
    }

    /// The old title is marked, so what is written replaces it, up to the last letter before Enter.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that keeps the titles"]
    fn a_title_is_written_over_the_old_one() {
        let home = std::env::temp_dir().join(format!("chorastra-native-title-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let mut window = Window::new(Reader::start(home.clone(), || {}), Texts::of("en"), SKIES[0], Kept::default());
        let ctx = Context::default();
        look::letters(&ctx);
        let shown = Shown { chats: vec![chat("garden", "Watering plan")], ..Shown::default() };
        window.arrange(&ctx, &shown.chats[0], Filing::Rename, &shown);
        let mut frame = |events: Vec<Event>| {
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 600.0)));
            let _ = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| window.head(ui, &shown, "garden", shown.chats.first()));
            });
        };
        let enter = Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE };
        frame(vec![]);
        frame(vec![]);
        frame(vec![Event::Text("Seed".into())]);
        frame(vec![Event::Text("s".into()), enter]);
        let answer = window.pending.pop().unwrap().answer.recv().unwrap();
        assert!(answer.is_ok() && window.renaming.is_none());
        let db = crate::db::Db::open(&home.join("chorastra.db"), 1000).unwrap();
        assert_eq!(db.query("SELECT title FROM session_meta", &[]).unwrap()[0][0].text(), "Seeds");
        drop((db, window));
        let _ = std::fs::remove_dir_all(home);
    }

    /// The chat that is open gives its place to another one of its project, and can come back.
    #[test]
    fn putting_away_the_open_chat_opens_another() {
        let home = std::env::temp_dir().join(format!("chorastra-native-away-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        let chats = vec![chat("choir", "Concerts"), chat("garden", "Watering"), chat("garden", "Seeds")];
        let shown = Shown { open: Some(("garden".into(), "Watering".into())), chats, ..Shown::default() };
        window.page = Some(Page::new("garden", String::new()));
        window.arrange(&Context::default(), &shown.chats[1], Filing::Away(Away::Trash), &shown);
        assert!(window.page.is_none() && window.put_away.as_ref().is_some_and(|chat| chat.away == Some(Away::Trash)));
        let opened = || window.reader.shown().open.clone();
        let wait = || std::thread::sleep(std::time::Duration::from_millis(50));
        assert!((0..600).any(|_| opened().is_some_and(|(_, session)| session == "Seeds") || (wait(), false).1));
        window.wanted = "other".into();
        window.arrange(&Context::default(), &shown.chats[0], Filing::Rename, &shown);
        assert!(window.wanted.is_empty() && window.renaming.is_some_and(|(_, title)| title == "Concerts"));
    }

    /// The text of a message becomes a template of its project, which only needs a name.
    #[test]
    fn what_was_written_in_the_page_is_kept_when_it_closes() {
        let home = std::env::temp_dir().join(format!("chorastra-native-page-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        window.open_page("garden");
        let page = window.page.as_mut().unwrap();
        page.receive(project::Rules::default(), &[]);
        page.write_template("water");
        window.pending.clear();
        window.close_page();
        assert!(window.page.is_none() && window.pending.is_empty());
    }

    #[test]
    fn a_new_chat_does_not_take_the_name_of_another() {
        let chats = [chat("garden", "2026-12-30 10:15"), chat("garden", "2026-12-30 10:15 2"), chat("choir", "2026-12-30 10:16")];
        assert_eq!(free_name("2026-12-30 10:15", "garden", chats.iter()), "2026-12-30 10:15 3");
        assert_eq!(free_name("2026-12-30 10:16", "garden", chats.iter()), "2026-12-30 10:16");
    }

    #[test]
    fn whoever_answered_does_not_review_itself() {
        let voice = |name: &str| Voice { name: name.into(), ..Voice::default() };
        let voices = [voice("claude"), voice("mine"), Voice { trouble: Some("model_pref_offline"), ..voice("off") }];
        let one = crate::data::one_turn("claude");
        let names = |turn: &Turn| readers(turn, &voices).iter().map(|voice| voice.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&one), ["mine"]);
        let two = Turn { answers: vec![one.answers[0].clone(), one.answers[0].clone()], ..one.clone() };
        assert_eq!(names(&two), ["claude", "mine"]);
        assert!(names(&Turn { step: Some((1, 2)), ..one.clone() }).is_empty() && names(&Turn { is_inherited: true, ..one }).is_empty());
    }

    /// A message that was sent again takes its settings to the new chat, and leaves in the first one what was being written there.
    #[test]
    fn what_was_being_written_comes_back_when_a_message_is_changed() {
        let home = std::env::temp_dir().join(format!("chorastra-native-again-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        let place = ("garden".to_owned(), "one".to_owned());
        let voices = [Voice { name: "mine".into(), ..Voice::default() }];
        let draft = window.drafts.entry(place.clone()).or_default();
        draft.text = "half a thought".into();
        draft.edit(&crate::data::one_turn("mine"), &voices);
        assert_eq!((draft.text.as_str(), draft.to.as_slice()), ("how", ["mine".to_owned()].as_slice()));
        let question = draft.question("garden", "one", &voices).unwrap();
        assert_eq!(question.instead_of.as_deref(), Some("T-1"));
        draft.stop_editing();
        assert_eq!((draft.text.as_str(), draft.to.len()), ("half a thought", 0));
        draft.edit(&crate::data::one_turn("mine"), &voices);
        window.take(&egui::Context::default(), Ok(Reply::Branch("one-r2".into())), About::Question(Box::new(question)), &Shown::default());
        let new = &window.drafts[&("garden".to_owned(), "one-r2".to_owned())];
        assert_eq!((new.text.as_str(), new.to.len(), new.editing.is_none()), ("", 1, true));
        assert_eq!(window.drafts[&place].text, "half a thought");
    }

    /// The cards of an empty chat change how the message works, and leave alone what the user wrote.
    #[test]
    fn a_card_sets_the_way_of_working() {
        let home = std::env::temp_dir().join(format!("chorastra-native-cards-{}", std::process::id()));
        let texts = Texts::of("en");
        let mut window = Window::new(Reader::start(home, || {}), texts, SKIES[0], Kept::default());
        let voice = |name: &str, is_paid| Voice { name: name.into(), is_paid, is_agent: true, ..Voice::default() };
        let place = ("garden".to_owned(), "one".to_owned());
        let voices = vec![voice("claude", true), voice("mine", false), voice("other", false)];
        let shown = Shown { open: Some(place.clone()), voices, is_read: true, ..Shown::default() };
        let ctx = Context::default();
        window.begin(&ctx, "audit", &shown);
        let draft = &window.drafts[&place];
        assert_eq!((draft.mode(), draft.text.as_str()), ("audit", texts.get("starter_audit_text")));
        assert_eq!(draft.terms.auditor.as_ref().unwrap().0, "other");
        window.begin(&ctx, "council", &shown);
        let draft = window.drafts.get_mut(&place).unwrap();
        assert_eq!((draft.mode(), draft.to.len(), draft.text.as_str()), ("council", 2, texts.get("starter_council_text")));
        draft.text = "mine".into();
        window.begin(&ctx, "plan", &shown);
        assert_eq!((window.drafts[&place].mode(), window.drafts[&place].text.as_str()), ("plan", "mine"));
        window.take(&egui::Context::default(), Ok(Reply::Folder("field".into())), About::Begin(place.clone(), "duel"), &shown);
        assert_eq!((window.drafts[&place].mode(), window.drafts[&place].to.len()), ("agente", 2));
        window.answer_with(&ctx, "mine".into(), &shown);
        assert_eq!((window.drafts[&place].mode(), window.drafts[&place].to.as_slice()), ("chat", ["mine".to_owned()].as_slice()));
    }

    /// What is written in a new chat waits for the next one of its project, until it is sent.
    #[test]
    fn what_was_not_sent_is_there_the_next_time() {
        let home = std::env::temp_dir().join(format!("chorastra-native-kept-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        let open = |session: &str| Shown { open: Some(("garden".into(), session.into())), is_read: true, ..Shown::default() };
        let window = || Window::new(Reader::start(home.clone(), || {}), Texts::of("en"), SKIES[0], Kept::read(&home));
        let write = |window: &mut Window, session: &str, text: &str| {
            window.drafts.get_mut(&("garden".into(), session.into())).unwrap().text = text.into();
            window.written_at = Instant::now().checked_sub(KEEPING).unwrap();
        };
        let ctx = Context::default();
        // Another program can have the file for a moment, and then it is written a little later.
        let keep = |window: &mut Window, shown: &Shown| {
            window.keep_drafts(&ctx, shown);
            while window.kept.is_late {
                std::thread::sleep(KEEPING);
                window.keep_drafts(&ctx, shown);
            }
        };
        let mut first = window();
        keep(&mut first, &open("new"));
        write(&mut first, "new", "half a thought");
        keep(&mut first, &open("new"));
        let mut next = window();
        keep(&mut next, &open("newer"));
        assert_eq!(next.drafts[&("garden".into(), "newer".into())].text, "half a thought");
        // Once the chat exists, what is written in it is only its own.
        write(&mut next, "newer", "more");
        keep(&mut next, &Shown { chats: vec![chat("garden", "newer")], ..open("newer") });
        let last = window();
        assert!(last.kept.draft("garden", "").is_none() && last.kept.has_draft("garden", "newer"));
        drop((first, next, last));
        let _ = std::fs::remove_dir_all(home);
    }

    /// The whole window, as it is drawn: a click in the message gives it the keyboard, and Escape stops nothing by itself.
    #[test]
    fn a_click_reaches_what_is_under_it() {
        let home = std::env::temp_dir().join(format!("chorastra-native-click-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        window.is_welcomed = true;
        let ctx = Context::default();
        look::letters(&ctx);
        let open = Some(("garden".into(), "one".into()));
        let shown = Shown {
            open,
            chats: vec![chat("garden", "one")],
            turns: vec![crate::data::one_turn("mine")],
            is_read: true,
            ..Shown::default()
        };
        let mut frame = |events: Vec<Event>| {
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(1240.0, 820.0)));
            let _ = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| window.draw(ctx, &shown));
            (ctx.memory(|memory| memory.has_focus(composer::field())), window.sheet.is_some())
        };
        let click =
            |at, pressed| Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        // The card takes its place once its height is known.
        for _ in 0..4 {
            frame(vec![]);
        }
        let at = ctx.read_response(composer::field()).unwrap().rect.center();
        frame(vec![Event::PointerMoved(at)]);
        frame(vec![click(at, true)]);
        frame(vec![click(at, false)]);
        assert_eq!(frame(vec![]), (true, false));
    }

    #[test]
    fn the_keys_of_the_window_do_what_they_say() {
        let home = std::env::temp_dir().join(format!("chorastra-native-keys-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        let ctx = Context::default();
        look::letters(&ctx);
        let mut press = |modifiers, key| {
            let event = Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers };
            let _ = ctx.run(RawInput { events: vec![event], modifiers, ..RawInput::default() }, |ctx| {
                window.sheet(ctx, &Shown::default());
                window.shortcuts(ctx, &Shown::default());
            });
            let sheet = match &window.sheet {
                Some(Sheet::Palette(_)) => "palette",
                Some(Sheet::Keys) => "keys",
                None => "",
            };
            let hall = match &window.hall {
                Some(Hall::Today) => "today",
                Some(Hall::Welcome) => "welcome",
                _ => "",
            };
            let hall = if window.page.as_ref().is_some_and(Page::is_of_rules) { "settings" } else { hall };
            (sheet, hall, window.kept.is_on(NO_SIDE))
        };
        assert_eq!(press(Modifiers::COMMAND, Key::K), ("palette", "", false));
        assert_eq!(press(Modifiers::NONE, Key::Escape), ("", "", false));
        assert_eq!(press(Modifiers::NONE, Key::F1), ("keys", "", false));
        assert_eq!(press(Modifiers::NONE, Key::F1), ("", "", false));
        assert_eq!(press(Modifiers::ALT, Key::T), ("", "today", false));
        assert_eq!(press(Modifiers::COMMAND, Key::Comma), ("", "settings", false));
        assert_eq!(press(Modifiers::COMMAND, Key::B), ("", "settings", true));
        assert_eq!(press(Modifiers::ALT, Key::N), ("", "", true));
    }

    #[test]
    fn only_known_local_models_are_free() {
        let voice = |name: &str, is_paid| Voice { name: name.into(), is_paid, ..Voice::default() };
        let shown = Shown { voices: vec![voice("claude", true), voice("mine", false)], ..Shown::default() };
        let costs = |names: &[&str]| costs(&shown, &names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>());
        assert!(!costs(&["mine"]));
        assert!(costs(&[]) && costs(&["claude"]) && costs(&["mine", "claude"]) && costs(&["unknown"]));
    }

    #[test]
    fn approving_the_plan_of_a_paid_agent_asks_first() {
        let home = std::env::temp_dir().join(format!("chorastra-native-plan-{}", std::process::id()));
        let mut window = Window::new(Reader::start(home, || {}), Texts::of("en"), SKIES[0], Kept::default());
        let shown = Shown { open: Some(("garden".into(), "one".into())), ..Shown::default() };
        window.approve("T-1".into(), vec![2], &["claude".into()], &shown);
        assert!(
            window.pending.is_empty()
                && window
                    .cost
                    .is_some_and(|cost| matches!(&cost.asked, Asked::Approval(task, without) if task == "T-1" && without == &[2]))
        );
    }

    #[test]
    fn only_a_paste_without_text_is_an_image() {
        let key = |pressed| Event::Key { key: Key::V, physical_key: None, pressed, repeat: false, modifiers: Modifiers::COMMAND };
        let mut pasting = Pasting::default();
        assert!(!pasting.is_image(&[key(true)]) && !pasting.is_image(&[key(false)]));
        assert!(!pasting.is_image(&[Event::Paste("text".into())]) && !pasting.is_image(&[key(false)]));
        assert!(pasting.is_image(&[key(false)]));
    }

    /// Write a question in a chat that does not exist yet, send it with Enter, and wait for the answer of the simulated model.
    #[test]
    #[ignore = "CHORASTRA_TEST_COMMAND has to name the program that sends"]
    fn a_question_written_in_the_window_is_answered() {
        let home = std::env::temp_dir().join(format!("chorastra-native-send-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let mut window = Window::new(Reader::start(home.clone(), || {}), Texts::of("en"), SKIES[0], Kept::default());
        let ctx = Context::default();
        look::letters(&ctx);
        let mut frame = |events: Vec<Event>| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let shown = window.reader.shown();
            window.hear(&ctx, &shown);
            let place = shown.open.clone().unwrap_or_default();
            window.drafts.entry(place.clone()).or_default().to = vec!["fake".into()];
            let screen_rect = Some(Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 700.0)));
            let output = ctx.run(RawInput { events, screen_rect, focused: true, ..RawInput::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| window.chat(ui, &shown));
            });
            assert!(look::is_focus_drawn(&output));
            (shown, window.drafts[&place].text.clone(), window.notice.clone())
        };
        // Without any chat, the window starts the first one, and its field has the keyboard.
        ctx.enable_accesskit();
        assert!((0..600).any(|_| frame(vec![]).0.open.as_ref().is_some_and(|(project, _)| project == "general")));
        frame(vec![]);
        frame(vec![]);
        assert_eq!(frame(vec![Event::Text("how?".into())]).1, "how?");
        frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        let (shown, left, notice) =
            (0..400).map(|_| frame(vec![])).find(|(shown, ..)| shown.turns.iter().any(|turn| !turn.is_working())).unwrap();
        assert_eq!((shown.turns.len(), shown.chats.len(), left.as_str(), notice), (1, 1, "", None));
        assert!(shown.turns[0].answers[0].state == State::Done && !shown.turns[0].answers[0].said.is_empty());
        let _ = std::fs::remove_dir_all(home);
    }
}
