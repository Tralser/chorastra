//! The window: the chats at the left, and at the right the score of the open one with its conversation below.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Button, CentralPanel, CursorIcon, Frame, IconData, Key, Label, Margin, Modifiers, Rect, RichText, Rounding, ScrollArea,
    Sense, SidePanel, Stroke, TextEdit, TopBottomPanel, Ui, Vec2, ViewportBuilder, WidgetInfo, WidgetType, pos2, vec2,
};

use eframe::egui::text::{CCursor, CCursorRange};
use eframe::egui::text_edit::TextEditState;
use serde_json::Value;

use crate::acts::{self, Change, Opinion, Question, Reply, Terms, When};
use crate::agenda;
use crate::ahead::{self, Ahead, Shrinking};
use crate::compaction::CompactionState;
use crate::composer::{self, Act, Composer, Draft, audited};
use crate::data::{Answer, Away, Chat, Later, Plan, Reader, Shown, State, Turn, Verdict, Voice};
use crate::groups::{self, Pick};
use crate::home;
use crate::kept::Kept;
use crate::look::{self, SKIES, Sky};
use crate::menus::Menus;
use crate::messages::Texts;
use crate::palette::{self, Palette};
use crate::planning::{self, Planning};
use crate::project::{self, Page, View};
use crate::quotas::{self, Quotas};
use crate::reviews::{Decision, Review};
use crate::score::Score;
use crate::settings::{self, Part, Settings};
use crate::starters;
use crate::threads::{self, Threads};
use crate::{prose, score, song, system};

/// Lines longer than this tire the eye.
const COLUMN: f32 = 740.0;

/// From so many turns on, a summary of the first ones is worth it.
const LONG_CHAT: i64 = 8;

/// How the window keeps that the side or the score are folded.
const NO_SIDE: &str = "no_side";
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
    /// Who has to read it, and with which model.
    Review(String, String),
    /// Keep it in the notes of the project.
    Note,
    /// Who has to do what it says.
    Implement(String),
    Retry(Vec<String>),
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
    Quotas(Quotas),
    Settings(Box<Settings>),
}

/// What was pressed in the name of a project.
enum Pressed {
    Name,
    New,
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
    Approval(String),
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
    /// What goes with the message that is being written, and whether all of it is shown.
    ahead: Ahead,
    is_ahead_open: bool,
    /// The summary of the chat that is open.
    shrinking: ((String, String), Shrinking),
    summaries: Arc<CompactionState>,
    kept: Kept,
    /// What was kept of each message that is not sent, and when.
    written: HashMap<(String, String), Kepts>,
    written_at: Instant,
    sheet: Option<Sheet>,
    /// What each model did in the open chat, beside it.
    threads: Option<Threads>,
    /// The chat that is heard, since when, and how many columns it has.
    singing: Option<((String, String), Instant, usize)>,
    /// A new user was already shown where to begin.
    is_welcomed: bool,
}

pub fn open() -> eframe::Result {
    let home = crate::config::home();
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
        reader.bell.tells.store(kept.is_on(settings::TELLS), Ordering::Relaxed);
        reader.bell.sings.store(kept.is_on(settings::SINGS), Ordering::Relaxed);
        Ok(Box::new(Window::new(reader, texts, sky, kept)))
    };
    eframe::run_native("chorastra-native", options, Box::new(made))
}

impl eframe::App for Window {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let shown = self.reader.shown();
        self.draw(ctx, &shown);
    }
}

impl Window {
    fn draw(&mut self, ctx: &egui::Context, shown: &Shown) {
        self.reader.is_hidden.store(ctx.input(|input| input.viewport().minimized.unwrap_or_default()), Ordering::Relaxed);
        let is_here = ctx.input(|input| input.viewport().focused.unwrap_or(input.focused));
        self.reader.bell.is_here.store(is_here, Ordering::Relaxed);
        if is_here {
            system::remember_window();
        }
        if let Some((project, session)) = self.reader.bell.answered() {
            self.visit(&project, &session);
        }
        if shown.is_read && !std::mem::replace(&mut self.is_welcomed, true) && shown.chats.is_empty() && shown.away.is_empty() {
            self.open_settings(true);
        }
        self.hear(shown);
        self.gather(ctx, shown);
        self.keep_drafts(ctx, shown);
        self.sheet(ctx, shown);
        self.shortcuts(ctx, shown);
        let is_stop = self.is_stop(ctx);
        let side = Frame::none().fill(self.sky.side).inner_margin(Margin { left: 14.0, right: 8.0, top: 16.0, bottom: 12.0 });
        // A low window has no room for the three of them.
        let is_beside = self.is_ahead_open || self.threads.is_some();
        let has_room = !is_beside || ctx.screen_rect().width() > 1080.0;
        let left = SidePanel::left("chats");
        let place = (self.page.is_none() && self.hall.is_none() && is_beside).then(|| shown.open.clone()).flatten();
        if let Some(place) = &place {
            let frame = Frame::none().fill(self.sky.surface).inner_margin(Margin { left: 18.0, right: 12.0, top: 14.0, bottom: 12.0 });
            let panel = SidePanel::right("ahead").frame(frame).default_width(330.0).width_range(280.0..=480.0);
            panel.show_separator_line(false).show(ctx, |ui| match self.threads.take() {
                Some(threads) => self.threads(ui, threads, place, shown),
                None => self.around(ui, place, shown),
            });
        }
        if self.kept.is_on(NO_SIDE) {
            let strip = Frame::none().fill(self.sky.side).inner_margin(Margin { left: 9.0, right: 4.0, top: 16.0, bottom: 12.0 });
            let strip = SidePanel::left("strip").frame(strip).exact_width(50.0).resizable(false).show_separator_line(false);
            strip.show(ctx, |ui| self.strip(ui));
        } else if has_room || place.is_none() {
            left.frame(side)
                .default_width(282.0)
                .width_range(220.0..=420.0)
                .show_separator_line(false)
                .show(ctx, |ui| self.side(ui, shown));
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
            is_ahead_open: false,
            shrinking: Default::default(),
            summaries: Arc::default(),
            kept,
            written: HashMap::new(),
            written_at: Instant::now(),
            sheet: None,
            threads: None,
            singing: None,
            is_welcomed: false,
        }
    }

    /// All that goes with the message that is being written, and what it costs.
    fn around(&mut self, ui: &mut Ui, place: &(String, String), shown: &Shown) {
        if self.shrinking.0 != *place {
            self.shrinking = (place.clone(), Shrinking::default());
        }
        let act = self.ahead.show(ui, &self.sky, self.texts, &mut self.shrinking.1, shown.turns.len());
        match act {
            Some(ahead::Act::Close) => self.is_ahead_open = false,
            Some(ahead::Act::GoTo(turn)) => self.show_turn(turn),
            Some(ahead::Act::Toggle(part)) => {
                let left_out = &mut self.drafts.entry(place.clone()).or_default().terms.left_out;
                match left_out.iter().position(|one| *one == part) {
                    Some(at) => drop(left_out.remove(at)),
                    None => left_out.push(part),
                }
            }
            Some(ahead::Act::Compact(action)) => self.compact(place, action),
            None => {}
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
    fn hear(&mut self, shown: &Shown) {
        let mut waiting = Vec::new();
        for Pending { answer, about } in std::mem::take(&mut self.pending) {
            match answer.try_recv() {
                Ok(said) => self.take(said, about, shown),
                Err(TryRecvError::Empty) => waiting.push(Pending { answer, about }),
                Err(TryRecvError::Disconnected) => {}
            }
        }
        self.pending.append(&mut waiting);
    }

    fn take(&mut self, said: acts::Answer, about: About, shown: &Shown) {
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
            (Ok(Reply::Said(said)), About::Other | About::Draft(_)) => self.say(said),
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
                if let Some(Hall::Settings(settings)) = &mut self.hall {
                    settings.receive(part, found);
                }
            }
            (said, About::Home(project, what)) => self.settle(&project, what, said),
            (said, About::Quotas) => {
                if let Some(Hall::Quotas(quotas)) = &mut self.hall {
                    quotas.is_reading = false;
                    quotas.said = match said {
                        Ok(Reply::Said(said)) => Some(said).filter(|said| !said.is_empty()).map(Ok),
                        Ok(_) => None,
                        Err(why) => Some(Err(why)),
                    };
                }
            }
            (said, About::Spent) => {
                if let Some(Hall::Quotas(quotas)) = &mut self.hall {
                    quotas.spent = match said {
                        Ok(Reply::Told(spent)) => Some(Ok(spent)),
                        Ok(_) => None,
                        Err(why) => Some(Err(why)),
                    };
                }
            }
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
        if let Decision::Close = decision {
            self.reviews.remove(task);
            return;
        }
        let doing = if matches!(decision, Decision::Test { .. }) { "running_tests" } else { "loading" };
        self.reviews.entry(id.clone()).or_default().wait(doing);
        self.act(About::Review(id.clone()), move |home| match decision {
            Decision::Test { is_applied, accepted } => acts::test(home, &id, is_applied, accepted),
            Decision::Commit { message, is_confirmed } => acts::commit(home, &id, &message, is_confirmed),
            Decision::Apply(chosen) => acts::apply(home, &id, &chosen),
            Decision::Discard => acts::discard(home, &id),
            Decision::Undo { is_confirmed } => acts::undo(home, &id, is_confirmed),
            Decision::Close | Decision::Repair { .. } => Ok(Reply::Done),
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
        let session = free_name(&new_name(), project, shown.chats.iter().chain(&shown.away));
        self.go(ctx, project, &session);
        look::focus(ctx, composer::field());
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
        let mut page = Page::new(project);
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
        match said {
            Err(why) => page.home.fail(why),
            Ok(Reply::Text(text)) => page.home.read(text),
            Ok(Reply::Folder(folder)) => {
                page.home.folder = Some(folder);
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
        let what = match &act {
            home::Act::Version(_) | home::Act::Change(_) => "loading",
            home::Act::Choose(_) | home::Act::Check => "init_checking",
            home::Act::Prepare(_) => "init_applying",
            home::Act::Preview | home::Act::Export(..) => "bundle_exporting",
            home::Act::Import(_) => "bundle_importing",
        };
        page.home.wait(what);
        self.act(About::Home(name.clone(), what), move |home| match act {
            home::Act::Change(change) => acts::change(home, &name, change),
            home::Act::Version(version) => acts::brief_before(home, &name, &version),
            home::Act::Choose(owner) => {
                Ok(system::choose(system::Wanted::Folder, owner).into_iter().next().map_or(Reply::Done, Reply::Folder))
            }
            home::Act::Check => acts::folder(home, &folder, None),
            home::Act::Prepare(chosen) => acts::folder(home, &folder, Some(chosen)),
            home::Act::Preview => acts::preview(home, &name),
            home::Act::Export(left_out, owner) => acts::pack(home, &name, &left_out, owner),
            home::Act::Import(owner) => acts::unpack(home, &name, owner),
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
        if !is_free || !is_pressed || focused.is_some_and(|id| id != composer::field()) {
            return false;
        }
        if focused.is_none() && (self.threads.is_some() || self.is_ahead_open) {
            (self.threads, self.is_ahead_open) = (None, false);
            return false;
        }
        let place = self.reader.shown().open.clone().unwrap_or_default();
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
            self.open_settings(false);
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
        if let Some(place) = shown.open.as_ref().filter(|place| !self.written.contains_key(*place)) {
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
            if chat.is_empty() && shown.open.as_ref() != Some(place) {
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

    /// The side without its chats, with the way to bring them back.
    fn strip(&mut self, ui: &mut Ui) {
        let (place, button) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
        let name = self.texts.get("key_panel");
        button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
        let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
        ui.painter().rect_filled(place, Rounding::same(8.0), self.sky.line(0.12 * near));
        look::draw_mark(ui.painter(), place.center() + vec2(-2.0, 2.0), 11.0, self.sky.ink, self.sky.star, self.sky.side);
        let button = button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("{} (Ctrl B)", composer::capital(name)));
        if button.clicked() {
            self.kept.keep(NO_SIDE, false);
        }
    }

    /// What each model did, beside the chat.
    fn threads(&mut self, ui: &mut Ui, mut threads: Threads, place: &(String, String), shown: &Shown) {
        let (locals, parts) = (score::locals(shown), score::cast(self.texts, shown));
        let act = threads.show(ui, (&self.sky, self.texts, &locals), shown, &parts);
        self.threads = Some(threads);
        match act {
            Some(threads::Act::Close) => self.threads = None,
            Some(threads::Act::GoTo(turn)) => self.show_turn(turn),
            Some(threads::Act::Orchestrate(who)) => self.orchestrate(&who, shown),
            Some(threads::Act::Answer(who)) => self.answer_with(ui.ctx(), who, shown),
            Some(threads::Act::Project) => self.open_page(&place.0),
            Some(threads::Act::Export) => {
                let ((project, session), owner) = (place.clone(), system::owner());
                self.act(About::Other, move |home| acts::export(home, &project, &session, owner));
            }
            None => {}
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

    /// Who orchestrates, and the score itself: to hear it and to fold it.
    fn conduct(&mut self, ui: &mut Ui, shown: &Shown, parts: &[score::Part]) {
        let (sky, texts) = (self.sky, self.texts);
        let is_folded = self.kept.is_on(FOLDED);
        let icon = |ui: &mut Ui, name: &str, draw: &dyn Fn(&egui::Painter, egui::Pos2, egui::Color32)| {
            let (place, button) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
            button.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
            let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
            ui.painter().rect_filled(place, Rounding::same(7.0), sky.line(0.12 * near));
            draw(ui.painter(), place.center(), if near > 0.5 { sky.ink } else { sky.muted });
            button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(name).clicked()
        };
        let fold = |painter: &egui::Painter, at: egui::Pos2, color| {
            let up = if is_folded { -2.5 } else { 2.5 };
            let points = vec![at + vec2(-5.0, up), at + vec2(0.0, -up), at + vec2(5.0, up)];
            painter.add(egui::Shape::line(points, Stroke::new(1.8_f32, color)));
        };
        if icon(ui, texts.get(if is_folded { "unfold_score" } else { "fold_score" }), &fold) {
            self.kept.keep(FOLDED, !is_folded);
        }
        let place = shown.open.clone().unwrap_or_default();
        // It goes on for a moment after its last column.
        let is_over = |(own, since, count): &((String, String), Instant, usize)| {
            *own != place || since.elapsed().as_secs_f32() > *count as f32 * score::BEAT
        };
        if self.singing.as_ref().is_some_and(is_over)
            && let Some((own, ..)) = self.singing.take()
            && own != place
        {
            system::play(Vec::new());
        }
        let melody = if is_folded { Vec::new() } else { score::melody(parts, &shown.turns) };
        if self.singing.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
            let stop = |painter: &egui::Painter, at, color| {
                painter.rect_filled(Rect::from_center_size(at, Vec2::splat(9.0)), Rounding::same(1.5), color);
            };
            if icon(ui, texts.get("listen_stop"), &stop) {
                self.singing = None;
                system::play(Vec::new());
            }
        } else if !melody.is_empty() {
            let play = |painter: &egui::Painter, at: egui::Pos2, color| {
                let points = vec![at + vec2(-4.0, -6.0), at + vec2(6.0, 0.0), at + vec2(-4.0, 6.0)];
                painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
            };
            if icon(ui, texts.get("listen_details"), &play) {
                self.singing = Some((place, Instant::now(), score::length(&melody)));
                system::play(song::song(&melody));
            }
        }
        let Some(first) = shown.crew.first() else { return };
        let label = format!("{} {}", texts.get("orchestrator"), score::name_of(first));
        let button = Button::new(RichText::new(label).font(look::text(14.5)).color(sky.muted)).frame(false);
        let mut chosen = None;
        let menu = egui::menu::menu_custom_button(ui, button, |ui| {
            self.menus().wear(ui);
            for voice in shown.voices.iter().filter(|voice| voice.trouble.is_none()) {
                let left = voice.known_left().filter(|_| voice.is_paid).map_or(String::new(), |left| format!("{left:.0} %"));
                if self.menus().choice(ui, &score::name_of(&voice.name), &left, voice.name == *first) {
                    chosen = Some(Some(voice.name.clone()));
                }
            }
            ui.separator();
            if self.menus().item(ui, texts.get("relay_and_executors"), "") {
                chosen = Some(None);
            }
            if chosen.is_some() {
                ui.close_menu();
            }
        });
        menu.response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(texts.get("orchestrator_desc"));
        match chosen {
            Some(Some(who)) if who != *first => self.orchestrate(&who, shown),
            Some(None) => {
                self.open_page(&shown.open.clone().unwrap_or_default().0);
                if let Some(page) = &mut self.page {
                    page.show_rules();
                }
            }
            _ => {}
        }
    }

    /// Who works, in a line, when the score is folded.
    fn doing(&self, parts: &[score::Part]) -> String {
        let working = parts.iter().filter(|part| part.state == Some(State::Working)).map(|part| score::name_of(&part.name));
        let working: Vec<String> = working.collect();
        if working.is_empty() {
            return composer::capital(self.texts.get("idle"));
        }
        self.texts.with("working_summary", &[("providers", &working.join(", "))])
    }

    /// The settings of the whole program. A new user comes here first.
    fn open_settings(&mut self, is_first: bool) {
        self.open_hall(Hall::Settings(Box::new(Settings::new(is_first))));
        self.set_up(None);
        self.settle_copies(None);
        self.check_health(None);
    }

    fn wait_in_settings(&mut self, part: Part) {
        if let Some(Hall::Settings(settings)) = &mut self.hall {
            settings.wait(part);
        }
    }

    fn set_up(&mut self, change: Option<Value>) {
        self.wait_in_settings(Part::Setup);
        let access = Arc::clone(&self.reader.access);
        self.act(About::Settings(Part::Setup), move |home| acts::set_up(home, &access, change));
    }

    fn settle_copies(&mut self, change: Option<Value>) {
        self.wait_in_settings(Part::Copies);
        self.act(About::Settings(Part::Copies), move |home| acts::copies(home, change));
    }

    fn check_health(&mut self, decided: Option<(i64, bool)>) {
        self.wait_in_settings(Part::Health);
        self.act(About::Settings(Part::Health), move |home| acts::health(home, decided));
    }

    fn set_program(&mut self, ctx: &egui::Context, act: settings::Act, shown: &Shown) {
        match act {
            settings::Act::SetUp(change) => self.set_up(change),
            settings::Act::Copy(change) => {
                if let Some(Hall::Settings(settings)) = &mut self.hall {
                    settings.promise(if change["action"] == "now" { "backup_done" } else { "backup_restored" });
                }
                self.settle_copies(Some(change));
            }
            settings::Act::Health => self.check_health(None),
            settings::Act::Memory(id, is_kept) => self.check_health(Some((id, is_kept))),
            settings::Act::Sky(sky) => self.wear(ctx, sky),
            settings::Act::Keep(name, is_on) => {
                self.kept.keep(name, is_on);
                let bell = &self.reader.bell;
                let place = if name == settings::SINGS { &bell.sings } else { &bell.tells };
                place.store(is_on, Ordering::Relaxed);
                if is_on && name == settings::SINGS {
                    system::play(crate::song::song(&[(2, 0.0)])); // so that it is known how it sounds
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
            settings::Act::Close => self.hall = None,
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
        let is_left = ui.memory(|memory| memory.focused().is_none()) && ui.input(|input| input.key_pressed(Key::Escape));
        let locals = score::locals(shown);
        match &mut self.hall {
            Some(Hall::Today) => match agenda::show(ui, &self.sky, self.texts, shown, &locals) {
                Some(agenda::Act::Open { place: (project, session), task, is_review }) => {
                    self.visit(&project, &session);
                    if !task.is_empty() {
                        self.marked = Some(task.clone());
                        self.go_to = Some(task.clone());
                    }
                    if is_review {
                        self.reviews.entry(task.clone()).or_default().wait("loading");
                        self.act(About::Review(task.clone()), move |home| acts::changes(home, &task));
                    }
                }
                Some(agenda::Act::Project(project)) => self.open_page(&project),
                Some(agenda::Act::Dismiss(tasks)) => self.act(About::Other, move |home| acts::dismiss(home, &tasks)),
                Some(agenda::Act::Close) => self.hall = None,
                None => {}
            },
            Some(Hall::Quotas(quotas)) => match quotas.show(ui, &self.sky, self.texts, shown, &locals) {
                Some(quotas::Act::Check) => {
                    (quotas.is_reading, quotas.said) = (true, None);
                    self.act(About::Quotas, acts::check_quotas);
                }
                Some(quotas::Act::Confirm(provider, label)) => {
                    self.act(About::Quotas, move |home| acts::confirm_account(home, &provider, label));
                }
                Some(quotas::Act::Command(id, known)) => self.open_palette(ui.ctx(), Some((id, known))),
                Some(quotas::Act::Read(days)) => self.act(About::Spent, move |home| acts::spent(home, days)),
                Some(quotas::Act::Use(name)) => {
                    self.answer_with(ui.ctx(), name, shown);
                    self.hall = None;
                }
                Some(quotas::Act::Close) => self.hall = None,
                None => {}
            },
            Some(Hall::Settings(settings)) => {
                let view = View { sky: &self.sky, texts: self.texts, shown, locals: &locals };
                if let Some(act) = settings.show(ui, &view, |name| self.kept.is_on(name)) {
                    self.set_program(&ui.ctx().clone(), act, shown);
                }
            }
            None => {}
        }
        if is_left {
            self.hall = None;
        }
    }

    /// The way to today, with how many things wait there.
    fn today(&mut self, ui: &mut Ui, shown: &Shown) {
        let (sky, texts) = (self.sky, self.texts);
        let is_open = self.page.is_none() && matches!(self.hall, Some(Hall::Today));
        let (place, button) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 32.0), Sense::click());
        let (name, count) = (texts.get("today"), shown.today.count());
        button.widget_info(|| {
            let told = format!("{name}, {}", agenda::count(texts, &shown.today));
            WidgetInfo::selected(WidgetType::SelectableLabel, true, is_open, told)
        });
        let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
        let painter = ui.painter();
        painter.rect_filled(place, Rounding::same(7.0), sky.line(if is_open { 0.14 } else { 0.07 * near }));
        let sun = place.left_center() + vec2(12.0, 0.0);
        painter.circle_filled(sun, 3.6, sky.star);
        painter.circle_stroke(sun, 7.5, Stroke::new(1.0_f32, sky.star.gamma_multiply(0.6)));
        painter.text(place.left_center() + vec2(30.0, 0.0), egui::Align2::LEFT_CENTER, name, look::strong(15.0), sky.ink);
        if count > 0 {
            let at = place.right_center() - vec2(16.0, 0.0);
            painter.circle_filled(at, 10.0, sky.star);
            painter.text(at, egui::Align2::CENTER_CENTER, count, look::strong(12.5), sky.side);
        }
        if button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(texts.get("today_title")).clicked() {
            self.open_hall(Hall::Today);
        }
    }

    /// What is left of each plan, as moons that open the page of the quotas.
    fn moons(&mut self, ui: &mut Ui, shown: &Shown, locals: &[String]) {
        let paid: Vec<&Voice> = shown.voices.iter().filter(|voice| voice.is_paid && voice.name != "agy-claude").take(3).collect();
        if paid.is_empty() {
            return;
        }
        let (sky, texts) = (self.sky, self.texts);
        let (place, button) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 34.0), Sense::click());
        let words = |voice: &Voice| voice.known_left().map_or("—".to_owned(), |left| format!("{left:.0} %"));
        button.widget_info(|| {
            let told: Vec<String> = paid.iter().map(|voice| format!("{} {}", score::name_of(&voice.name), words(voice))).collect();
            WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", texts.get("quotas"), told.join(", ")))
        });
        let near = ui.ctx().animate_bool(button.id, button.hovered() || button.has_focus());
        let is_open = self.page.is_none() && matches!(self.hall, Some(Hall::Quotas(_)));
        ui.painter().rect_filled(place, Rounding::same(7.0), sky.line(if is_open { 0.14 } else { 0.07 * near }));
        let step = place.width() / paid.len() as f32;
        for (at, voice) in paid.iter().enumerate() {
            let moon = place.left_center() + vec2(14.0 + at as f32 * step, 0.0);
            let color = if voice.is_away() { sky.faint } else { sky.voice(&voice.name, locals) };
            look::draw_moon(ui.painter(), moon, 8.0, voice.known_left(), color);
            let is_low = voice.known_left().is_some_and(|left| left <= 10.0);
            let color = if is_low { sky.bad } else { sky.muted };
            ui.painter().text(moon + vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, words(voice), look::text(13.5), color);
        }
        if button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(texts.get("quota_details")).clicked() && !is_open {
            self.open_hall(Hall::Quotas(Quotas::default()));
        }
    }

    fn page(&mut self, ui: &mut Ui, shown: &Shown) {
        let Some(page) = &mut self.page else { return };
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        let is_left = ui.memory(|memory| memory.focused().is_none()) && ui.input(|input| input.key_pressed(Key::Escape));
        let act = page.show(ui, &self.sky, self.texts, shown, &score::locals(shown), margin);
        let project = page.project.clone();
        match act {
            Some(project::Act::Change(change)) => self.change(&project, change),
            Some(project::Act::File(chat, away)) => self.put(&chat, away),
            Some(project::Act::Home(act)) => self.at_home(&project, act),
            Some(project::Act::Settings) => self.open_settings(false),
            Some(project::Act::Close) => self.close_page(),
            None if is_left => self.close_page(),
            None => {}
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
                self.wanted.clear(); // its title is written in the list, so it has to be there
                self.renaming = Some(((chat.project.clone(), chat.session.clone()), chat.title.clone()));
            }
            Filing::Export => {
                let (project, session, owner) = (chat.project.clone(), chat.session.clone(), system::owner());
                self.act(About::Other, move |home| acts::export(home, &project, &session, owner));
            }
            Filing::Compact => {
                let place = (chat.project.clone(), chat.session.clone());
                self.go(ctx, &chat.project, &chat.session);
                (self.is_ahead_open, self.threads) = (true, None);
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

    /// The field for the title of a chat. Enter or leaving it keeps the title, and Escape does not.
    fn rename(&mut self, ui: &mut Ui, chat: &Chat) {
        let Some((_, title)) = &mut self.renaming else { return };
        let label = self.texts.get("chat_title_label");
        let field = TextEdit::singleline(title).char_limit(80).margin(Margin::symmetric(8.0, 5.0));
        let field = ui.add(field.desired_width(ui.available_width() - 6.0));
        field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &title) });
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
            field.scroll_to_me(None);
            // The whole title is marked, so that writing replaces it.
            let mut state = TextEditState::load(ui.ctx(), field.id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::two(CCursor::new(0), CCursor::new(title.chars().count()))));
            state.store(ui.ctx(), field.id);
        }
        if field.lost_focus() {
            let title = title.trim().to_owned();
            self.renaming = None;
            if !title.is_empty() && title != chat.title && !ui.input(|input| input.key_pressed(Key::Escape)) {
                self.file(chat, serde_json::json!({"title": title}));
            }
        }
    }

    /// What was just put away, and how to bring it back.
    fn restore(&mut self, ui: &mut Ui) {
        let Some(chat) = self.put_away.clone() else { return };
        let label = if chat.away == Some(Away::Trash) { "chat_is_in_trash" } else { "chat_is_archived" };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(6.0);
                if ui.button(self.texts.get("restore")).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.put(&chat, None);
                }
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    let said = RichText::new(self.texts.with(label, &[("name", &chat.title)])).font(look::text(13.5));
                    ui.add(Label::new(said.color(self.sky.muted)).truncate());
                });
            });
        });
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
        // Whoever the user chooses is the one of the next chats too, and to leave it to Chorastra forgets them.
        let is_chosen = if now.0 == before.0 { now.1 != before.1 } else { now.0 == "audit" };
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
        let draft = self.drafts.entry(place.clone()).or_default();
        match act {
            Some(Act::Send) => match draft.question(project, session, &shown.voices).and_then(|one| audited(one, self.ahead.chosen())) {
                Ok(question) => {
                    // A local model spends no quota, so there is nothing to accept.
                    let auditor = question.terms.auditor.iter().map(|(name, _)| name);
                    let is_accepted = !costs(shown, &question.to.iter().chain(auditor).cloned().collect::<Vec<_>>());
                    self.send(question, is_accepted);
                    look::focus(ui.ctx(), composer::field());
                }
                Err(key) => self.notice = Some(self.texts.get(key).to_owned()),
            },
            Some(Act::Postpone(when)) => {
                match draft.question(project, session, &shown.voices).and_then(|one| audited(one, self.ahead.chosen())) {
                    Ok(question) => self.postpone(question, when),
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
                        Asked::Approval(task) => self.act(About::Other, move |home| acts::approve(home, &task)),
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
            Some(Act::Context) => (self.is_ahead_open, self.threads) = (!self.is_ahead_open || self.threads.is_some(), None),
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
        let is_worth = self.is_ahead_open || !draft.text.trim().is_empty();
        let wanted = (is_worth && shown.is_read).then(|| draft.about(project, session, shown, self.ahead.chosen()));
        if let Some(wanted) = self.ahead.follow(ui, wanted) {
            self.act(About::Ahead(wanted.clone()), move |home| acts::ahead(home, &wanted));
        }
    }

    /// The field for the name of a new project, or the button that opens it.
    fn new_project(&mut self, ui: &mut Ui, shown: &Shown) {
        let Some(name) = &mut self.naming else {
            let new = RichText::new(self.texts.get("new_project")).font(look::text(14.5)).color(self.sky.muted);
            if ui.add(Button::new(new).frame(false)).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.naming = Some(String::new());
            }
            return;
        };
        let label = self.texts.get("new_project_name");
        let field = TextEdit::singleline(name)
            .hint_text(RichText::new(label).color(self.sky.faint))
            .margin(Margin::symmetric(10.0, 7.0))
            .desired_width(ui.available_width() - 6.0);
        let field = ui.add(field);
        field.widget_info(|| WidgetInfo { label: Some(label.to_owned()), ..WidgetInfo::text_edit(true, "", &name) });
        if !field.has_focus() && !field.lost_focus() {
            field.request_focus();
        }
        let project = name.trim().to_owned();
        let is_name = crate::chats::is_name(&project);
        if !project.is_empty() && !is_name {
            ui.colored_label(self.sky.bad, self.texts.get("err_project_session"));
        }
        if field.lost_focus() {
            let is_enter = ui.input(|input| input.key_pressed(Key::Enter));
            if is_enter && is_name {
                self.naming = None;
                self.start_chat(ui.ctx(), &project, shown);
            } else if !is_enter {
                self.naming = None;
            }
        }
    }

    fn side(&mut self, ui: &mut Ui, shown: &Shown) {
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
            look::draw_mark(ui.painter(), place.center() + vec2(-2.0, 2.0), 11.0, self.sky.ink, self.sky.star, self.sky.side);
            ui.label(RichText::new("Chorastra").font(look::display(30.0)));
        });
        self.today(ui, shown);
        ui.add_space(6.0);
        let hint = RichText::new(self.texts.get("classic_search")).color(self.sky.faint);
        let find = TextEdit::singleline(&mut self.wanted)
            .id(search())
            .hint_text(hint)
            .margin(Margin::symmetric(10.0, 7.0))
            .desired_width(ui.available_width() - 6.0);
        let find = ui.add(find);
        find.widget_info(|| WidgetInfo {
            label: Some(self.texts.get("classic_search").to_owned()),
            ..WidgetInfo::text_edit(true, "", &self.wanted)
        });
        look::take_focus(&find);
        if (find.has_focus() || find.lost_focus()) && ui.input(|input| input.key_pressed(Key::Escape)) {
            self.wanted.clear();
        }
        ui.add_space(6.0);
        let chats: Vec<&Chat> = shown.chats.iter().filter(|chat| has(chat, &self.wanted)).collect();
        self.walk(ui, &chats, shown);
        self.new_project(ui, shown);
        ui.add_space(4.0);
        let skies = if self.put_away.is_some() { 122.0 } else { 84.0 };
        ScrollArea::vertical().max_height(ui.available_height() - skies).auto_shrink(false).show(ui, |ui| {
            if chats.is_empty() && !shown.chats.is_empty() {
                ui.label(RichText::new(self.texts.get("cli_search_empty")).color(self.sky.muted));
            }
            let mut projects: Vec<&str> = Vec::new();
            for chat in &chats {
                if !projects.contains(&chat.project.as_str()) {
                    projects.push(&chat.project);
                }
            }
            // A project whose chats were all put away can still bring them back.
            for chat in shown.away.iter().filter(|_| self.wanted.trim().is_empty()) {
                if !projects.contains(&chat.project.as_str()) {
                    projects.push(&chat.project);
                }
            }
            for project in projects {
                match self.project(ui, project) {
                    Some(Pressed::New) => self.start_chat(ui.ctx(), project, shown),
                    Some(Pressed::Name) => self.open_page(project),
                    None => {}
                }
                let mut own: Vec<&&Chat> = chats.iter().filter(|chat| chat.project == project).collect();
                own.sort_by_key(|chat| !chat.pinned);
                for chat in own {
                    if self.renaming.as_ref().is_some_and(|((project, session), _)| *project == chat.project && *session == chat.session) {
                        self.rename(ui, chat);
                        continue;
                    }
                    let entry = self.entry(ui, chat, self.page.is_none() && self.hall.is_none() && is_open(shown, chat), shown);
                    if entry.clicked() {
                        self.go(ui.ctx(), &chat.project, &chat.session);
                    }
                    if chat.turns == 0 {
                        continue; // only its message that waits is there
                    }
                    let mut filing = None;
                    entry.context_menu(|ui| filing = self.menu(ui, chat));
                    if let Some(filing) = filing {
                        self.arrange(ui.ctx(), chat, filing, shown);
                    }
                }
                ui.add_space(8.0);
            }
        });
        ui.with_layout(egui::Layout::bottom_up(Align::Min), |ui| {
            ui.horizontal(|ui| {
                for sky in SKIES {
                    self.sky_button(ui, sky);
                }
                ui.add_space(6.0);
                let is_open = self.page.is_none() && matches!(self.hall, Some(Hall::Settings(_)));
                let color = if is_open { self.sky.ink } else { self.sky.muted };
                let label = RichText::new(self.texts.get("settings")).font(look::text(14.5)).color(color);
                let button = ui.add(Button::new(label).frame(false)).on_hover_cursor(CursorIcon::PointingHand);
                if button.on_hover_text(self.texts.get("program_settings")).clicked() && !is_open {
                    self.open_settings(false);
                }
                let all = Button::new(RichText::new("Ctrl K").font(look::text(13.0)).color(self.sky.faint)).frame(false);
                let (all, name) = (ui.add(all).on_hover_cursor(CursorIcon::PointingHand), self.texts.get("command_palette"));
                all.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
                if all.on_hover_text(name).clicked() {
                    self.open_palette(ui.ctx(), None);
                }
            });
            self.moons(ui, shown, &score::locals(shown));
            self.restore(ui);
        });
    }

    /// Ctrl with the arrows goes to the chat above or below.
    fn walk(&mut self, ui: &Ui, chats: &[&Chat], shown: &Shown) {
        let step = |key| ui.input_mut(|input| input.consume_key(Modifiers::COMMAND, key));
        let way = isize::from(step(Key::ArrowDown)) - isize::from(step(Key::ArrowUp));
        if way == 0 {
            return;
        }
        let now = chats.iter().position(|chat| is_open(shown, chat));
        let next = now.map_or(Some(0), |now| now.checked_add_signed(way));
        if let Some(chat) = next.and_then(|next| chats.get(next)) {
            self.go(ui.ctx(), &chat.project, &chat.session);
        }
    }

    /// The name of a project, that opens its page, and the button for a new chat in it.
    fn project(&self, ui: &mut Ui, project: &str) -> Option<Pressed> {
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
            look::draw_constellation(ui.painter(), project, place, self.sky.star, 1.0);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                let plus = Button::new(RichText::new("+").font(look::strong(18.0)).color(self.sky.muted)).frame(false);
                let about = self.texts.get("new_chat");
                let plus = ui.add(plus).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(about);
                plus.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{about}, {project}")));
                let name = ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| self.project_name(ui, project, self.sky.ink));
                if name.inner { Some(Pressed::Name) } else { plus.clicked().then_some(Pressed::New) }
            })
            .inner
        })
        .inner
    }

    /// The name of a project, and whether its page was asked for.
    fn project_name(&self, ui: &mut Ui, project: &str, color: egui::Color32) -> bool {
        let about = self.texts.get("project_settings_short");
        let name = Button::new(RichText::new(project).font(look::strong(15.0)).color(color)).frame(false).truncate();
        let name = ui.add(name).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(about);
        name.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{about}, {project}")));
        name.clicked()
    }

    fn entry(&self, ui: &mut Ui, chat: &Chat, open: bool, shown: &Shown) -> egui::Response {
        let (place, response) = ui.allocate_exact_size(vec2(ui.available_width() - 6.0, 29.0), Sense::click());
        response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, open, &chat.title));
        let near = ui.ctx().animate_bool(response.id, response.hovered());
        if open || near > 0.0 {
            ui.painter().rect_filled(place, Rounding::same(7.0), self.sky.line(if open { 0.14 } else { 0.07 * near }));
        }
        if response.has_focus() {
            ui.painter().rect_stroke(place, Rounding::same(7.0), Stroke::new(1.5_f32, self.sky.star));
        }
        let (mut end, color) = (place.right_center() - vec2(10.0, 0.0), if open { self.sky.muted } else { self.sky.faint });
        let own = (chat.project.clone(), chat.session.clone());
        // One that was not opened yet has what was kept of it.
        let is_begun = match self.drafts.get(&own).filter(|_| self.written.contains_key(&own)) {
            Some(draft) => !draft.text.trim().is_empty(),
            None => self.kept.has_draft(&own.0, &own.1),
        };
        if !open && is_begun {
            let draft = self.texts.get("draft");
            end.x = ui.painter().text(end, egui::Align2::RIGHT_CENTER, draft, look::text(13.0), self.sky.star).left();
        } else if chat.turns > 0 {
            end.x = ui.painter().text(end, egui::Align2::RIGHT_CENTER, chat.turns, look::text(13.0), color).left();
        }
        if shown.today.is_busy(&chat.project, &chat.session) {
            let breath = 0.5 + 0.5 * (ui.input(|input| input.time) * 2.6).sin() as f32;
            ui.painter().circle_filled(end - vec2(10.0, 0.0), 6.5, self.sky.star.gamma_multiply(0.15 + 0.2 * breath));
            ui.painter().circle_filled(end - vec2(10.0, 0.0), 3.0, self.sky.star);
            ui.ctx().request_repaint_after(Duration::from_millis(60));
            end.x -= 18.0;
        }
        if chat.is_waiting {
            look::draw_clock(ui.painter(), end - vec2(10.0, 0.0), 5.0, self.sky.star);
            end.x -= 16.0;
        }
        let mut title = egui::text::LayoutJob::simple_singleline(
            chat.title.clone(),
            look::text(14.5),
            if open { self.sky.ink } else { self.sky.muted },
        );
        title.wrap = egui::text::TextWrapping::truncate_at_width((end.x - place.left() - 40.0).max(20.0));
        let title = ui.fonts(|fonts| fonts.layout_job(title));
        let at = pos2(place.left() + 30.0, place.center().y - title.size().y / 2.0);
        let whole = !title.elided;
        ui.painter().galley(at, title, self.sky.ink);
        if chat.pinned {
            ui.painter().circle_filled(pos2(place.left() + 16.0, place.center().y), 3.0, self.sky.star);
        }
        let response = response.on_hover_cursor(CursorIcon::PointingHand);
        if whole { response } else { response.on_hover_text(&chat.title) }
    }

    fn sky_button(&mut self, ui: &mut Ui, sky: Sky) {
        let (place, response) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
        let name = self.texts.get(&format!("sky_{}", sky.name));
        let worn = self.sky == sky;
        response.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, worn, name));
        let painter = ui.painter();
        painter.circle_filled(place.center(), 10.0, sky.ground);
        painter.circle_filled(place.center() + vec2(3.0, -3.0), 3.0, sky.star);
        let edge =
            if worn || response.has_focus() { Stroke::new(2.0_f32, self.sky.star) } else { Stroke::new(1.0_f32, self.sky.line(0.4)) };
        painter.circle_stroke(place.center(), 11.5, edge);
        if response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(name).clicked() {
            self.wear(ui.ctx(), sky);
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
        let title = known.map_or(self.texts.get("new_chat"), |chat| &chat.title);
        let locals = score::locals(shown);
        let parts = score::cast(self.texts, shown);
        let is_folded = self.kept.is_on(FOLDED);
        let margin = ((ui.available_width() - COLUMN) / 2.0).max(26.0);
        let below = Frame::none().fill(self.sky.ground).inner_margin(Margin { left: margin, right: margin, top: 10.0, bottom: 16.0 });
        TopBottomPanel::bottom("composer").frame(below).show_separator_line(false).show_inside(ui, |ui| {
            self.compose(ui, shown, project, session, &locals);
        });
        Frame::none().inner_margin(Margin { left: 26.0, right: 20.0, top: 14.0, bottom: 0.0 }).show(ui, |ui| {
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 40.0), egui::Layout::right_to_left(Align::Center), |ui| {
                if self.project_name(ui, project, self.sky.muted) {
                    self.open_page(project);
                }
                if let Some(chat) = known.filter(|chat| chat.turns > 0)
                    && let Some(filing) = self.menus().dots(ui, "chat_options", 18.0, |ui| self.menu(ui, chat)).flatten()
                {
                    self.arrange(ui.ctx(), chat, filing, shown);
                }
                self.conduct(ui, shown, &parts);
                ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                    ui.add(Label::new(RichText::new(title).font(look::display(31.0))).truncate());
                });
            });
            if is_folded {
                ui.label(RichText::new(self.doing(&parts)).font(look::text(14.0)).color(self.sky.muted));
                ui.add_space(4.0);
            }
        });
        // In a low window the conversation needs the room more than the score.
        let has_room = !is_folded && ui.available_height() > 2.0 * score::HEIGHT;
        let sung = self.singing.as_ref().map(|(_, since, _)| (since.elapsed().as_secs_f32() / score::BEAT) as usize);
        let (turns, chosen) = (&shown.turns[..], self.marked.as_deref());
        let score = Score { sky: &self.sky, texts: self.texts, project, parts: &parts, turns, locals: &locals, chosen, sung };
        match has_room.then(|| score::show(ui, &score)).flatten() {
            // The same column again lets go of the turn, and the chat follows its end as before.
            Some(score::Act::Turn(turn)) => {
                self.marked = if self.marked.as_deref() == Some(&turn) { None } else { Some(turn) };
                self.go_to.clone_from(&self.marked);
            }
            Some(score::Act::Voice(who)) => self.threads = Some(Threads { who: Some(who) }),
            Some(score::Act::All) => self.threads = Some(Threads::default()),
            None => {}
        }
        let edge = ui.cursor().top();
        ui.painter().hline(ui.max_rect().x_range(), edge, Stroke::new(1.0_f32, self.sky.line(0.12)));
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
                        Some(duel) if group.len() > 1 => self.duel(ui, duel, &group, project, &locals),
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

    fn turn(&mut self, ui: &mut Ui, turn: &Turn, shown: &Shown, locals: &[String]) -> Rect {
        let heading = |ui: &mut Ui, label: &str| ui.label(RichText::new(label).font(look::strong(14.0)).color(self.sky.muted)).rect;
        let place = match (turn.step, &turn.review) {
            // The user did not write what a step asks, nor what a review does.
            (Some((step, total)), _) => {
                heading(ui, &self.texts.with("step_of_total", &[("step", &step.to_string()), ("total", &total.to_string())]))
            }
            (None, Some(review)) => {
                let (key, color) = match (review.is_critique, review.passes) {
                    (true, Some(true)) => ("audit_verdict_pass", self.sky.star),
                    (true, Some(false)) => ("audit_verdict_issues", self.sky.bad),
                    (true, None) => ("role_critique", self.sky.muted),
                    (false, _) => ("role_synthesize", self.sky.muted),
                };
                ui.label(RichText::new(self.texts.get(key)).font(look::strong(14.0)).color(color)).rect
            }
            (None, None) => {
                let ready = ready(&shown.voices, &turn.sent.data);
                let (place, again) = self.asked(ui, turn, &ready);
                match again {
                    Some(Again::Edit) => self.edit(ui, turn, shown),
                    Some(Again::Elsewhere) => self.branch(turn, shown),
                    Some(Again::Template) => {
                        self.open_page(&shown.open.clone().unwrap_or_default().0);
                        if let Some(page) = &mut self.page {
                            page.write_template(&turn.asked);
                        }
                    }
                    Some(Again::Retry(to)) => self.retry(turn, to, shown),
                    None => {}
                }
                place
            }
        };
        if self.marked.as_deref() == Some(&turn.id) {
            ui.painter().rect_stroke(place, Rounding::same(16.0), Stroke::new(1.5_f32, self.sky.star));
        }
        ui.add_space(10.0);
        let open = shown.open.clone().unwrap_or_default();
        let is_waiting = self.pending.iter().any(|pending| matches!(&pending.about, About::Opinion(_, asked) if asked.task == turn.id));
        let readers = if is_waiting { Vec::new() } else { readers(turn, &shown.voices) };
        let own = if turn.answers.len() == 1 { &readers[..] } else { &[] };
        let ready = ready(&shown.voices, &turn.sent.data);
        let round = Round { turn, locals, readers: own, ready: &ready };
        if turn.answers.len() > 1
            && !turn.is_working()
            && !is_decided(turn)
            && turn.answers.iter().any(|answer| answer.state == State::Done)
        {
            let help = RichText::new(self.texts.get("council_help")).font(look::text(14.0)).color(self.sky.muted);
            ui.add(Label::new(help).wrap());
            ui.add_space(4.0);
        }
        for (at, answer) in turn.answers.iter().enumerate() {
            match self.answer(ui, answer, &format!("{}-{at}", turn.id), &round) {
                Some(Heard::Verdict(is_good)) => {
                    let attempt = (turn.answers.len() > 1).then(|| answer.id.clone());
                    let task = turn.id.clone();
                    self.act(About::Other, move |home| acts::judge(home, &task, attempt.as_deref(), is_good));
                }
                Some(Heard::Review(by, model)) => {
                    let is_accepted = !costs(shown, std::slice::from_ref(&by));
                    self.consult(open.clone(), Opinion { task: turn.id.clone(), by, model, is_critique: true }, is_accepted);
                }
                Some(Heard::Note) => {
                    let (project, asked, said) = (open.0.clone(), turn.asked.clone(), answer.said.clone());
                    self.act(About::Other, move |home| acts::keep_note(home, &project, &asked, &said));
                }
                Some(Heard::Implement(by)) => {
                    let design: String = answer.said.trim().chars().take(3500).collect();
                    let text = self.texts.with("implement_handoff_prompt", &[("design", &design)]);
                    self.drafts.entry(open.clone()).or_default().prepare(&by, &text, &turn.sent.data);
                    self.say(self.texts.with("implement_ready_hint", &[("provider", &score::name_of(&by))]));
                    look::focus(ui.ctx(), composer::field());
                }
                Some(Heard::Retry(to)) => self.retry(turn, to, shown),
                Some(Heard::Pass(to)) => {
                    self.drafts.entry(open.clone()).or_default().prepare(&to, &turn.asked, &turn.sent.data);
                    look::focus(ui.ctx(), composer::field());
                }
                Some(Heard::Wait(who)) => {
                    let question = Question { instead_of: None, ..again(turn, vec![who.clone()], &open) };
                    self.postpone(question, When::Renewed(who));
                }
                None => {}
            }
        }
        if turn.answers.len() > 1 && !readers.is_empty() {
            self.consult_all(ui, turn, &readers, shown);
        }
        if let Some(why) = &turn.sent.audit_trouble {
            ui.colored_label(self.sky.bad, why);
        } else if turn.sent.is_audit_pending && !turn.is_working() {
            ui.horizontal(|ui| {
                ui.add_space(28.0);
                ui.label(RichText::new(self.texts.get("audit_pending")).font(look::text(14.0)).color(self.sky.muted));
            });
        }
        // An answer that passed has nothing to correct.
        if let Some(review) = turn.review.as_ref().filter(|review| review.is_critique && review.passes != Some(true)) {
            self.fix(ui, turn, &review.turn, shown);
        }
        if let Some(plan) = &turn.plan {
            self.plan(ui, turn, plan, shown, locals);
        }
        if turn.is_agent && !turn.is_working() {
            self.outcome(ui, turn, shown);
        }
        self.proposals(ui, turn);
        ui.add_space(20.0);
        place
    }

    /// Several agents that did the same task, each one in its copy.
    fn duel(&mut self, ui: &mut Ui, duel: &str, group: &[&Turn], project: &str, locals: &[String]) -> Rect {
        let first = group[0];
        let (place, _) = self.asked(ui, first, &[]);
        if group.iter().any(|turn| self.marked.as_deref() == Some(&turn.id)) {
            ui.painter().rect_stroke(place, Rounding::same(16.0), Stroke::new(1.5_f32, self.sky.star));
        }
        ui.add_space(10.0);
        // It is read again when one of them ends, is chosen or is applied.
        let known: Vec<String> = group.iter().map(|turn| format!("{}{:?}{}", turn.is_working(), turn.fate, is_decided(turn))).collect();
        let known = known.join(" ");
        let entry = self.duels.entry(duel.to_owned()).or_default();
        if entry.0 != known {
            entry.0 = known;
            let (id, project) = (duel.to_owned(), project.to_owned());
            self.act(About::Duel(duel.to_owned()), move |home| acts::standing(home, &id, &project));
        }
        let view = groups::View { sky: &self.sky, texts: self.texts, locals };
        let standing = self.duels.get(duel).and_then(|(_, standing)| standing.as_ref());
        match groups::duel(ui, &view, group, standing) {
            Some(Pick::Review(task)) => self.look_at(&task),
            Some(Pick::Choose(task)) => {
                self.look_at(&task);
                self.act(About::Other, move |home| acts::judge(home, &task, None, true));
            }
            Some(Pick::SetTests) => {
                self.open_page(project);
                if let Some(page) = &mut self.page {
                    page.show_rules();
                }
            }
            None => {}
        }
        for turn in group.iter().filter(|turn| !turn.is_working()) {
            if self.reviews.contains_key(&turn.id) {
                let answer = turn.answers.last();
                let who = answer.map(|answer| (score::name_of(&answer.provider), self.sky.voice(&answer.provider, locals)));
                if let Some((who, color)) = who {
                    ui.add_space(8.0);
                    ui.label(RichText::new(who).font(look::strong(15.0)).color(color));
                }
                self.changes(ui, turn);
            }
            self.proposals(ui, turn);
        }
        ui.add_space(20.0);
        place
    }

    /// Read the changes of an agent, to review them.
    fn look_at(&mut self, task: &str) {
        let task = task.to_owned();
        self.reviews.entry(task.clone()).or_default().wait("loading");
        self.act(About::Review(task.clone()), move |home| acts::changes(home, &task));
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

    /// A message that has not gone out, and what the user can do with it.
    fn waiting(&mut self, ui: &mut Ui, one: &Later) {
        let (sky, texts) = (self.sky, self.texts);
        let mut wanted = None;
        let frame = Frame::none().stroke(Stroke::new(1.0_f32, sky.line(0.3))).rounding(Rounding::same(16.0));
        frame.inner_margin(Margin::symmetric(18.0, 13.0)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(Label::new(RichText::new(&one.text).font(look::text(16.0))).wrap().selectable(true));
            if let Some(why) = one.trouble.as_ref().filter(|why| !why.is_empty()) {
                ui.add(Label::new(RichText::new(why).font(look::text(14.0)).color(sky.bad)).wrap().selectable(true));
            }
            ui.horizontal(|ui| {
                let (place, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
                let is_failed = one.trouble.is_some();
                look::draw_clock(ui.painter(), place.center(), 6.0, if is_failed { sky.bad } else { sky.star });
                let when = score::coming(texts, one.at, crate::clock::now());
                let when = if is_failed { texts.get("later_failed").to_owned() } else { texts.with("later_goes_out", &[("when", &when)]) };
                let when = ui.label(RichText::new(when).font(look::strong(13.5)).color(if is_failed { sky.bad } else { sky.muted }));
                if !is_failed {
                    when.on_hover_text(texts.get("later_open_note"));
                }
                ui.add_space(6.0);
                let labels = if is_failed { ["later_retry", "later_remove"] } else { ["later_now", "later_cancel"] };
                for (label, is_wanted) in labels.into_iter().zip([true, false]) {
                    let button = Button::new(RichText::new(texts.get(label)).font(look::text(13.5)).color(sky.muted)).frame(false);
                    if ui.add(button).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        wanted = Some(is_wanted);
                    }
                }
            });
        });
        ui.add_space(12.0);
        if let Some(is_wanted) = wanted {
            let (id, sender) = (one.id, Arc::clone(&self.reader.later));
            self.act(About::Other, move |home| acts::settle(home, id, is_wanted, &sender));
        }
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

    /// To have several answers compared, reviewed at once, or put together.
    fn consult_all(&mut self, ui: &mut Ui, turn: &Turn, readers: &[&Voice], shown: &Shown) {
        let done = turn.answers.iter().filter(|answer| answer.state == State::Done).count();
        let chosen = ui.horizontal(|ui| {
            ui.add_space(28.0);
            if done > 1 && self.quiet(ui, "council_compare_zero").clicked() && self.compared.remove(&turn.id).is_none() {
                let task = turn.id.clone();
                self.compared.insert(task.clone(), None);
                self.act(About::Compared(task.clone()), move |home| acts::compare(home, &task));
            }
            let critic = self.menus().pick(ui, "review_with", "review_with_hint", readers, true).map(|by| (by, true));
            critic.or(self.menus().pick(ui, "combine_with", "combine_with_hint", readers, true).map(|by| (by, false)))
        });
        if let Some(found) = self.compared.get(&turn.id) {
            groups::compared(ui, &groups::View { sky: &self.sky, texts: self.texts, locals: &[] }, found.as_ref());
        }
        // What came of asking, which may be far below.
        let about = shown.turns.iter().filter_map(|other| Some((other, other.review.as_ref().filter(|review| review.turn == turn.id)?)));
        let mut wanted = None;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(28.0);
            for (other, review) in about {
                let who = other.answers.first().map(|answer| score::name_of(&answer.provider)).unwrap_or_default();
                let label = if review.is_critique { "council_linked_critique" } else { "council_linked_synthesis" };
                let label = RichText::new(self.texts.with(label, &[("who", &who)])).font(look::text(13.0)).color(self.sky.star);
                let link = ui.add(Button::new(label).frame(false)).on_hover_cursor(CursorIcon::PointingHand);
                if link.on_hover_text(self.texts.get("go_to_turn")).clicked() {
                    wanted = Some(other.id.clone());
                }
            }
        });
        if let Some(wanted) = wanted {
            self.show_turn(wanted);
        }
        if let Some(((by, model), is_critique)) = chosen.inner {
            let is_accepted = !costs(shown, std::slice::from_ref(&by));
            let place = shown.open.clone().unwrap_or_default();
            self.consult(place, Opinion { task: turn.id.clone(), by, model, is_critique }, is_accepted);
        }
    }

    /// Ask whoever gave the only answer to correct it. The review is already in the chat, so it is not sent twice.
    fn fix(&mut self, ui: &mut Ui, review: &Turn, source: &str, shown: &Shown) {
        let source = shown.turns.iter().find(|turn| turn.id == source);
        let Some([answer]) = source.map(|turn| turn.answers.as_slice()) else { return };
        if !review.answers.iter().any(|answer| answer.state == State::Done) {
            return;
        }
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            let fix = Button::new(RichText::new(self.texts.get("fix_answer")).font(look::strong(14.5)));
            if ui.add(fix).on_hover_text(self.texts.get("fix_answer_hint")).clicked() {
                let draft = self.drafts.entry(shown.open.clone().unwrap_or_default()).or_default();
                draft.stop_editing();
                draft.set_plan(false);
                draft.folder = None;
                draft.to = vec![answer.provider.clone()];
                draft.model.clear();
                draft.text = [draft.text.trim(), self.texts.get("fix_answer_prompt")].join("\n\n").trim().to_owned();
                draft.own();
                look::focus(ui.ctx(), composer::field());
            }
        });
    }

    /// A button that stays quiet until somebody looks for it.
    fn quiet(&self, ui: &mut Ui, label: &str) -> egui::Response {
        let label = RichText::new(self.texts.get(label)).font(look::text(13.0)).color(self.sky.muted);
        ui.add(Button::new(label).frame(false)).on_hover_cursor(CursorIcon::PointingHand)
    }

    /// What the models want to be remembered from this turn.
    fn proposals(&mut self, ui: &mut Ui, turn: &Turn) {
        if turn.proposals.is_empty() {
            return;
        }
        let (sky, texts) = (self.sky, self.texts);
        Frame::none().inner_margin(Margin { left: 28.0, top: 8.0, ..Margin::ZERO }).show(ui, |ui| {
            ui.label(RichText::new(texts.get("memo_proposes")).font(look::text(13.5)).color(sky.muted));
            for note in &turn.proposals {
                if let Some(is_kept) = note.is_kept {
                    let fate = texts.get(if is_kept { "remembered" } else { "discarded_masc" });
                    let said = RichText::new(format!("{} ({fate})", note.text)).font(look::text(14.0)).color(sky.muted);
                    ui.add(Label::new(said).wrap().selectable(true));
                } else if let Some(is_kept) = project::proposal(ui, &sky, texts, &project::kind_of(texts, &note.kind), &note.text) {
                    let id = note.id;
                    self.act(About::Other, move |home| acts::remember(home, id, is_kept));
                }
            }
        });
    }

    fn plan(&mut self, ui: &mut Ui, turn: &Turn, plan: &Plan, shown: &Shown, locals: &[String]) {
        let place = shown.open.clone().unwrap_or_default();
        let folder = self.drafts.get(&place).and_then(|draft| draft.folder.clone());
        if self.started.as_ref().is_some_and(|(task, at)| *task == turn.id && (plan.is_running || at.elapsed() > STARTING)) {
            self.started = None;
        }
        let is_waiting = self.started.as_ref().is_some_and(|(task, _)| *task == turn.id)
            || self.pending.iter().any(|pending| matches!(&pending.about, About::Run(_, run) if run.task == turn.id));
        if is_waiting {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        let (sky, texts) = (self.sky, self.texts);
        let decision = Frame::none().inner_margin(Margin { left: 28.0, ..Margin::ZERO }).show(ui, |ui| {
            if plan.steps.is_empty() {
                let note = if plan.is_empty { "plan_no_steps_lead" } else { "plan_preparing_note" };
                if plan.is_empty || turn.is_working() {
                    ui.add(Label::new(RichText::new(texts.get(note)).color(sky.muted)).wrap());
                }
                return None;
            }
            let is_open = plan.is_last && !plan.is_running && !is_waiting && !turn.is_working();
            let has_folder = plan.has_folder || folder.is_some();
            let card = planning::Card { sky: &sky, texts, plan, locals, is_open, has_folder };
            self.plans.entry(turn.id.clone()).or_default().show(ui, &card)
        });
        let task = turn.id.clone();
        match decision.inner {
            Some(planning::Decision::Run(steps)) => {
                let run = acts::Run { task, steps, folder, is_costly: false };
                self.notice = None;
                self.act(About::Run(place, run.clone()), move |home| acts::run(home, &run, false));
            }
            Some(planning::Decision::Rewrite(step, text)) => {
                self.act(About::Other, move |home| acts::rewrite(home, &task, step, serde_json::json!({"text": text})));
            }
            Some(planning::Decision::SetEdits(step, edits)) => {
                let kind = if edits { "edit" } else { "text" };
                self.act(About::Other, move |home| acts::rewrite(home, &task, step, serde_json::json!({"type": kind})));
            }
            None => {}
        }
    }

    /// A question, and what the user wants to do again with it.
    fn asked(&self, ui: &mut Ui, turn: &Turn, ready: &[&Voice]) -> (Rect, Option<Again>) {
        let mut again = None;
        let asked = Frame::none().fill(self.sky.surface).rounding(Rounding::same(16.0)).inner_margin(Margin::symmetric(18.0, 13.0)).show(
            ui,
            |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(&turn.asked).font(look::text(16.0))).wrap().selectable(true));
                ui.horizontal(|ui| {
                    ui.label(RichText::new(score::when(turn.at)).font(look::text(12.5)).color(self.sky.muted));
                    if !turn.is_question || turn.is_working() {
                        return;
                    }
                    ui.add_space(6.0);
                    let quiet = |text: &str| Button::new(RichText::new(text).font(look::text(13.0)).color(self.sky.muted)).frame(false);
                    let edit = ui.add(quiet(self.texts.get("edit_short"))).on_hover_cursor(CursorIcon::PointingHand);
                    if edit.on_hover_text(self.texts.get("edit_again_hint")).clicked() {
                        again = Some(Again::Edit);
                    }
                    let options = self.texts.get("message_options");
                    let menu = egui::menu::menu_custom_button(ui, quiet("⋯"), |ui| {
                        self.menus().wear(ui);
                        let elsewhere = ui.button(self.texts.get("go_on_elsewhere")).on_hover_text(self.texts.get("go_on_elsewhere_hint"));
                        let template = ui.button(self.texts.get("template_from_message"));
                        let pressed = [(elsewhere, Again::Elsewhere), (template, Again::Template)];
                        let chosen =
                            pressed.into_iter().find(|(button, _)| button.clone().on_hover_cursor(CursorIcon::PointingHand).clicked());
                        if chosen.is_some() {
                            ui.close_menu();
                        }
                        let mut chosen = chosen.map(|(_, choice)| choice);
                        ui.separator();
                        if self.menus().item(ui, self.texts.get("retry_short"), "") {
                            chosen = Some(Again::Retry(asked_to(turn)));
                            ui.close_menu();
                        }
                        let other = ui.menu_button(self.texts.get("retry_with_other"), |ui| self.menus().list(ui, ready, false));
                        other.inner.flatten().map(|(name, _)| Again::Retry(vec![name])).or(chosen)
                    });
                    menu.response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, options));
                    menu.response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(options);
                    again = menu.inner.flatten().or(again.take());
                });
            },
        );
        (asked.response.rect, again)
    }

    fn approve(&mut self, task: String, agents: &[String], shown: &Shown) {
        if costs(shown, agents) {
            let [title, preview] = ["approve_agent_plan", "approve_agent_plan_preview"].map(|key| self.texts.get(key).to_owned());
            self.cost = Some(Cost { place: shown.open.clone().unwrap_or_default(), asked: Asked::Approval(task), title, preview });
        } else {
            self.act(About::Other, move |home| acts::approve(home, &task));
        }
    }

    /// What an agent left: its changes, and what became of them.
    fn outcome(&mut self, ui: &mut Ui, turn: &Turn, shown: &Shown) {
        let texts = self.texts;
        if turn.is_proposal {
            if turn.fate.is_some() {
                return;
            }
            ui.horizontal(|ui| {
                ui.add_space(28.0);
                let approve = Button::new(RichText::new(texts.get("approve_agent_plan")).font(look::strong(14.5)));
                if ui.add(approve).on_hover_text(texts.get("approve_agent_plan_preview")).clicked() {
                    let agents: Vec<String> = turn.answers.iter().map(|answer| answer.provider.clone()).collect();
                    self.approve(turn.id.clone(), &agents, shown);
                }
            });
            return;
        }
        self.changes(ui, turn);
    }

    /// The changes of an agent, and what the user decides about them.
    fn changes(&mut self, ui: &mut Ui, turn: &Turn) {
        let (sky, texts) = (self.sky, self.texts);
        let review = self.reviews.get_mut(&turn.id);
        let decision = Frame::none().inner_margin(Margin { left: 28.0, ..Margin::ZERO }).show(ui, |ui| {
            if let Some(review) = review {
                return review.show(ui, &sky, texts, &turn.id, &turn.asked).map(Some);
            }
            ui.horizontal(|ui| {
                let look = Button::new(RichText::new(texts.get("review_changes")).font(look::strong(14.5)));
                let is_wanted = turn.fate != Some("discarded") && ui.add(look).clicked();
                if let Some(fate) = turn.fate {
                    ui.label(RichText::new(texts.get(fate)).color(sky.muted));
                }
                is_wanted.then_some(None)
            })
            .inner
        });
        match decision.inner {
            Some(Some(Decision::Repair { folder, code, said, is_applied })) => {
                let place = self.reader.shown().open.clone().unwrap_or_default();
                let output = if said.is_empty() { texts.get("agent_repair_no_output") } else { &said };
                let fields = [("task", turn.asked.as_str()), ("rc", &code.to_string()), ("output", output)];
                let text = texts.with("agent_repair_prompt", &fields);
                let answer = turn.answers.last();
                let draft = self.drafts.entry(place).or_default();
                draft.prepare(answer.map(|answer| answer.provider.as_str()).unwrap_or_default(), &text, &turn.sent.data);
                draft.folder = Some(PathBuf::from(folder));
                draft.goes_on = (!is_applied).then(|| turn.id.clone());
                draft.model = answer.map(|answer| answer.model.clone()).unwrap_or_default();
                self.say(texts.get(if is_applied { "agent_repair_ready_hint" } else { "agent_repair_same_copy_hint" }));
                look::focus(ui.ctx(), composer::field());
            }
            Some(Some(decision)) => self.review(&turn.id, decision),
            Some(None) => self.look_at(&turn.id),
            None => {}
        }
    }

    /// An answer, and what the user has just said of it.
    fn answer(&self, ui: &mut Ui, answer: &Answer, id: &str, round: &Round) -> Option<Heard> {
        let Round { turn, locals, readers, ready } = *round;
        let mut heard = None;
        let color = self.sky.voice(&answer.provider, locals);
        let is_done = answer.state == State::Done;
        ui.horizontal(|ui| {
            let (place, _) = ui.allocate_exact_size(vec2(20.0, 22.0), Sense::hover());
            score::draw_note(ui.painter(), &self.sky, place.center(), answer.state, color, 0.85);
            ui.label(RichText::new(score::name_of(&answer.provider)).font(look::strong(15.0)).color(color));
            let mut about = vec![answer.model.clone()];
            match answer.state {
                State::Working => {
                    about.push(self.texts.get("working").to_owned());
                    let since = self.reader.shown().today.working.iter().find(|busy| busy.task == turn.id).and_then(|busy| busy.since);
                    about.extend(since.map(|since| score::duration(crate::clock::now() - since)));
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                State::Failed => about.push(self.texts.get(answer.ending).to_owned()),
                State::Done => {
                    about.extend(answer.seconds.map(score::duration));
                    let tokens = answer.tokens[0] + answer.tokens[2];
                    let told = || self.texts.with("tokens_count", &[("count", &score::thousands(tokens))]);
                    about.extend((tokens > 0.0).then(told));
                }
            }
            about.retain(|word| !word.is_empty());
            let about = ui.label(RichText::new(about.join(", ")).font(look::text(13.0)).color(self.sky.muted));
            if is_done {
                about.on_hover_text(decided(self.texts, turn));
            }
            if is_done && !answer.said.is_empty() && self.quiet(ui, "copy_code").clicked() {
                ui.output_mut(|output| output.copied_text.clone_from(&answer.said));
            }
            if is_done && turn.plan.is_none() {
                heard = if turn.answers.len() > 1 { self.best(ui, turn, answer) } else { self.verdict(ui, answer.verdict.as_ref()) }
                    .map(Heard::Verdict);
            }
            if is_done && turn.is_question && !answer.said.is_empty() {
                heard = self.more(ui, turn, readers, ready).or(heard.take());
            }
        });
        let below = Frame::none().inner_margin(Margin { left: 28.0, bottom: 12.0, ..Margin::ZERO }).show(ui, |ui| {
            if answer.ending == "stopped" {
                // The user knows why.
            } else if answer.state == State::Failed {
                self.trouble(ui, id, answer);
            } else {
                self.said(ui, id, &answer.said, turn.answers.len() > 1);
            }
            if answer.state != State::Failed || !turn.is_question || turn.answers.len() > 1 {
                return None;
            }
            ui.horizontal(|ui| {
                let retry = self.quiet(ui, "retry_short").clicked().then(|| Heard::Retry(asked_to(turn)));
                let others: Vec<&Voice> = ready.iter().filter(|voice| voice.name != answer.provider).copied().collect();
                if !answer.can_pass {
                    return retry;
                }
                let pass = self.menus().pick(ui, "handoff_continue_btn", "", &others, false).map(|(name, _)| Heard::Pass(name));
                let known = self.reader.shown();
                let own = known.voices.iter().find(|voice| voice.name == answer.provider && voice.is_paid);
                let label = self.texts.with("later_renews", &[("provider", &score::name_of(&answer.provider))]);
                let back = own.and_then(|voice| voice.renews).filter(|_| answer.ending == "out_of_quota");
                let wait = back.is_some_and(|at| {
                    let button = Button::new(RichText::new(label).font(look::text(13.0)).color(self.sky.muted)).frame(false);
                    let when = score::coming(self.texts, at, crate::clock::now());
                    ui.add(button).on_hover_cursor(CursorIcon::PointingHand).on_hover_text(when).clicked()
                });
                retry.or(pass).or(wait.then(|| Heard::Wait(answer.provider.clone())))
            })
            .inner
        });
        below.inner.or(heard)
    }

    /// What went wrong: what to do about it, with what the program said one press away.
    fn trouble(&self, ui: &mut Ui, id: &str, answer: &Answer) {
        let said = |ui: &mut Ui, text: &str, color| {
            ui.add(Label::new(RichText::new(text).color(color)).wrap().selectable(true));
        };
        let Some(help) = answer.help else { return said(ui, &answer.said, self.sky.bad) };
        said(ui, self.texts.get(help), self.sky.bad);
        if !answer.said.is_empty() {
            let name = RichText::new(self.texts.get("technical_detail")).font(look::text(13.5)).color(self.sky.muted);
            let detail = egui::CollapsingHeader::new(name).id_salt((id, "detail"));
            detail.show(ui, |ui| said(ui, &answer.said, self.sky.muted));
        }
    }

    /// The text of an answer. With several, a long one shows its beginning until the user wants the rest.
    fn said(&self, ui: &mut Ui, id: &str, said: &str, is_one_of_many: bool) {
        const LONG: usize = 900;
        let end = said.char_indices().nth(LONG).filter(|_| is_one_of_many).map(|(at, _)| said[..at].rfind('\n').unwrap_or(at));
        let Some(end) = end else { return prose::show(ui, &self.sky, self.texts, id, said) };
        let place = egui::Id::new((id, "whole"));
        let is_whole = ui.data(|data| data.get_temp(place).unwrap_or(false));
        prose::show(ui, &self.sky, self.texts, id, if is_whole { said } else { &said[..end] });
        let more = self.quiet(ui, if is_whole { "show_less" } else { "show_full" });
        if more.on_hover_text(self.texts.get("show_full_tooltip")).clicked() {
            ui.data_mut(|data| data.insert_temp(place, !is_whole));
        }
    }

    /// Everything else that can be done with an answer, behind one button.
    fn more(&self, ui: &mut Ui, turn: &Turn, readers: &[&Voice], ready: &[&Voice]) -> Option<Heard> {
        let menu = self.menus().dots(ui, "turn_options", 13.0, |ui| {
            let mut heard = None;
            if turn.answers.len() == 1 && self.menus().item(ui, self.texts.get("promote_to_note"), "") {
                heard = Some(Heard::Note);
                ui.close_menu();
            }
            if !readers.is_empty() {
                let review = ui.menu_button(self.texts.get("review_with"), |ui| self.menus().list(ui, readers, true));
                heard = review.inner.flatten().map(|(by, model)| Heard::Review(by, model)).or(heard);
            }
            if !ready.is_empty() {
                let implement = ui.menu_button(self.texts.get("implement_with"), |ui| self.menus().list(ui, ready, false));
                heard = implement.inner.flatten().map(|(by, _)| Heard::Implement(by)).or(heard);
            }
            heard
        });
        menu.flatten()
    }

    /// Which of several answers is the best one. Once it is said there is nothing else to ask.
    fn best(&self, ui: &mut Ui, turn: &Turn, answer: &Answer) -> Option<bool> {
        if let Some(verdict) = &answer.verdict {
            let (label, color) = if verdict.is_good { ("picked_best", self.sky.star) } else { ("discarded", self.sky.muted) };
            ui.label(RichText::new(self.texts.get(label)).font(look::strong(13.0)).color(color));
            return None;
        }
        let is_open = !is_decided(turn) && !turn.is_working();
        (is_open && self.quiet(ui, "best_answer").on_hover_text(self.texts.get("best_answer_tooltip")).clicked()).then_some(true)
    }

    fn verdict(&self, ui: &mut Ui, known: Option<&Verdict>) -> Option<bool> {
        let small = |text: &str| RichText::new(text).font(look::text(13.0)).color(self.sky.muted);
        if let Some(Verdict { is_good, by }) = known {
            let said = match (is_good, by) {
                (true, None) => self.texts.get("verdict_accepted").to_owned(),
                (false, None) => self.texts.get("verdict_rejected").to_owned(),
                (true, Some(by)) => self.texts.with("verdict_accepted_by", &[("by", by)]),
                (false, Some(by)) => self.texts.with("verdict_rejected_by", &[("by", by)]),
            };
            ui.label(small(&said).color(if *is_good { self.sky.star } else { self.sky.bad }));
            return None;
        }
        let mut say = |key: &str| {
            let button = ui.add(Button::new(small(self.texts.get(key))).frame(false));
            button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(self.texts.get("helpful_hint")).clicked()
        };
        let (is_good, is_bad) = (say("helpful"), say("not_helpful"));
        (is_good || is_bad).then_some(is_good)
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
        terms: Terms { data: composer::data_of(&turn.sent.data), ..Terms::default() },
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
        let [input, cached, output] = [input, cached, output].map(score::thousands);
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
                CentralPanel::default().show(ctx, |ui| window.side(ui, &shown));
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
        window.page = Some(Page::new("garden"));
        window.arrange(&Context::default(), &shown.chats[1], Filing::Away(Away::Trash), &shown);
        assert!(window.page.is_none() && window.put_away.as_ref().is_some_and(|chat| chat.away == Some(Away::Trash)));
        let opened = || window.reader.shown().open.clone();
        let wait = || std::thread::sleep(std::time::Duration::from_millis(50));
        assert!((0..100).any(|_| opened().is_some_and(|(_, session)| session == "Seeds") || (wait(), false).1));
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
        window.take(Ok(Reply::Branch("one-r2".into())), About::Question(Box::new(question)), &Shown::default());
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
        window.take(Ok(Reply::Folder("field".into())), About::Begin(place.clone(), "duel"), &shown);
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
        let at = pos2(700.0, 710.0);
        frame(vec![]);
        frame(vec![]);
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
                Some(Hall::Settings(_)) => "settings",
                _ => "",
            };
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
        window.approve("T-1".into(), &["claude".into()], &shown);
        assert!(window.pending.is_empty() && window.cost.is_some_and(|cost| matches!(cost.asked, Asked::Approval(task) if task == "T-1")));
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
        std::fs::create_dir_all(&home).unwrap();
        let mut window = Window::new(Reader::start(home.clone(), || {}), Texts::of("en"), SKIES[0], Kept::default());
        let ctx = Context::default();
        look::letters(&ctx);
        let mut frame = |events: Vec<Event>| {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let shown = window.reader.shown();
            window.hear(&shown);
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
        assert!((0..100).any(|_| frame(vec![]).0.open.as_ref().is_some_and(|(project, _)| project == "general")));
        frame(vec![]);
        frame(vec![]);
        assert_eq!(frame(vec![Event::Text("how?".into())]).1, "how?");
        frame(vec![Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE }]);
        let (shown, left, notice) =
            (0..400).map(|_| frame(vec![])).find(|(shown, ..)| shown.turns.iter().any(|turn| !turn.is_working())).unwrap();
        assert_eq!((shown.turns.len(), shown.chats.len(), left.as_str(), notice), (1, 1, "", None));
        assert!(shown.turns[0].answers[0].state == State::Done && !shown.turns[0].answers[0].said.is_empty());
        std::fs::remove_dir_all(home).unwrap();
    }
}
